//! The overview page: the main figures, and what needs attention.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use crate::checks::Level;
use crate::console::{Click, State};
use crate::history::{FANS, History, NAMES};
use crate::plots;

/// Where a temperature turns yellow and red, which differs by part.
const CPU_LIMITS: (f64, f64) = (75.0, 90.0);
const GPU_LIMITS: (f64, f64) = (70.0, 83.0);
const BOARD_LIMITS: (f64, f64) = (50.0, 70.0);

/// A temperature with a word, so the colour is never the only sign.
fn temperature(value: Option<f64>, (warm, hot): (f64, f64)) -> Span<'static> {
    match value {
        None => "--".dim(),
        Some(t) if t >= hot => format!("{t:.0} °C  !! hot").red().bold(),
        Some(t) if t >= warm => format!("{t:.0} °C  ▲ warm").yellow(),
        Some(t) => format!("{t:.0} °C  ok").green(),
    }
}

fn bar(percent: Option<f64>, width: usize) -> String {
    let Some(p) = percent else {
        return "--".into();
    };
    let filled = (p.clamp(0.0, 100.0) / 100.0 * width as f64).round() as usize;
    format!("{}{} {p:.0}%", "█".repeat(filled), "░".repeat(width - filled))
}

fn highest(history: &History, figure: usize) -> Option<f64> {
    history
        .points(figure)
        .into_iter()
        .map(|(_, v)| v)
        .reduce(f64::max)
}

fn panel(f: &mut Frame, area: Rect, title: &str, lines: Vec<Line>) {
    let block = Block::bordered().title(title.to_string());
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(text.block(block), area);
}

/// A panel for a processor: temperature, its recent course, and load.
fn processor(
    f: &mut Frame,
    area: Rect,
    title: &str,
    state: &State,
    (temp, load): (usize, usize),
    limits: (f64, f64),
    extra: Vec<Line>,
) {
    let block = Block::bordered().title(title.to_string());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [now, course, rest] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(4),
        Constraint::Min(0),
    ])
    .areas(inner);
    let history = &state.history;
    f.render_widget(Line::from(temperature(history.latest(temp), limits)), now);

    // The newest figures, scaled from room temperature to the red limit.
    let points = history.points(temp);
    let range = plots::bounds(points.iter().map(|(_, t)| *t), 10.0);
    let time = (history.span, history.gap);
    plots::curves(f, course, &[(points, Color::Cyan)], range, state.braille, time);

    let top = highest(history, temp).map_or("--".into(), |t| format!("{t:.0} °C"));
    let lines = vec![
        Line::from(format!("load {}", bar(history.latest(load), 10))),
        Line::from(format!("max {top}   graph: last 5 min")).dim(),
    ];
    let lines: Vec<Line> = lines.into_iter().chain(extra).collect();
    f.render_widget(Paragraph::new(lines), rest);
}

fn memory(f: &mut Frame, area: Rect, state: &State) {
    let mut lines = Vec::new();
    if let Some(ram) = state.usage.ram {
        const GB: f64 = (1u64 << 30) as f64;
        lines.push(Line::from(format!(
            "{:.1} / {:.0} GB in use",
            ram.used as f64 / GB,
            ram.total as f64 / GB
        )));
    }
    if let Some(settings) = &state.settings {
        if let Some(module) = settings.firmware.modules.first() {
            lines.push(Line::from(format!("{} MT/s", module.speed)));
        }
        let findings = settings.sections.iter().filter(|(name, _)| *name == "Memory");
        let look = findings
            .flat_map(|(_, f)| f)
            .filter(|f| f.level == Level::Look)
            .count();
        lines.push(if look > 0 {
            Line::from(format!("▲ {look} to look at, see Checks")).yellow()
        } else {
            Line::from("ok").green()
        });
    } else {
        lines.push(Line::from("Checking settings...").dim());
    }
    panel(f, area, "Memory", lines);
}

fn fans(f: &mut Frame, area: Rect, state: &State) {
    let mut lines: Vec<Line> = FANS
        .filter_map(|i| {
            let rpm = state.history.latest(i).filter(|rpm| *rpm > 0.0)?;
            // Enough to tell speeds apart at a glance.
            let length = (rpm / 250.0).ceil().min(16.0) as usize;
            Some(Line::from(vec![
                Span::raw(format!("{:<7}{rpm:>5.0} RPM  ", NAMES[i])),
                "■".repeat(length).cyan(),
            ]))
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from("No turning fans read.").dim());
    }
    panel(f, area, "Fans", lines);
}

fn drives(f: &mut Frame, area: Rect, state: &State) {
    let lines = match &state.settings {
        None => vec![Line::from("Checking...").dim()],
        Some(settings) => settings
            .volumes
            .iter()
            .filter(|v| v.size > 0)
            .map(|v| {
                let used = (v.size.saturating_sub(v.free)) as f64 / v.size as f64 * 100.0;
                let line = format!("{}: {}  {} GB free", v.letter, bar(Some(used), 14), v.free >> 30);
                if used > 85.0 && v.free < 200 << 30 {
                    Line::from(line).yellow()
                } else {
                    Line::from(line)
                }
            })
            .collect(),
    };
    panel(f, area, "Drives", lines);
}

fn attention(f: &mut Frame, area: Rect, state: &State) {
    let found: Vec<_> = state.findings().filter(|(_, f)| f.level == Level::Look).collect();
    let new = state.alerts.iter().filter(|a| a.time > state.seen).count();
    let mut title = format!("Needs attention ({})", found.len());
    if new > 0 {
        title += &format!(" · {new} new since last time");
    }
    // What happened in the background comes first, as it is easy to miss.
    let mut lines: Vec<Line> = state
        .alerts
        .iter()
        .take(5)
        .map(|a| {
            // Without the year and seconds.
            let when = a.time.get(5..16).unwrap_or(&a.time);
            if a.time > state.seen {
                Line::from(format!("new  {when}  {}", a.text)).red().bold()
            } else {
                Line::from(format!("was  {when}  {}", a.text)).dim()
            }
        })
        .collect();
    if state.settings.is_none() {
        lines.push(Line::from("Checking settings...").dim());
    } else {
        lines.extend(
            found
                .iter()
                .map(|(_, f)| Line::from(format!("▲ {}", f.text)).yellow()),
        );
    }
    if lines.is_empty() {
        lines = vec![Line::from("Nothing found.").green()];
    }
    panel(f, area, &title, lines);
}

/// Whether the clocks are held back. Heat is worth a look; a power limit is how
/// processors normally behave at full load.
fn slowed(heat: bool, power: bool, was_hot: bool) -> Line<'static> {
    if heat {
        Line::from("▲ slowed by heat now").yellow()
    } else if was_hot {
        Line::from("▲ slowed by heat earlier").yellow()
    } else if power {
        Line::from("at its power limit")
    } else {
        Line::from("not slowed down").green()
    }
}

fn clock(mhz: Option<f32>) -> String {
    mhz.map_or("-- MHz".into(), |mhz| format!("{mhz:.0} MHz"))
}

fn cpu_details(state: &State) -> Vec<Line<'static>> {
    let board = temperature(state.history.latest(2), BOARD_LIMITS);
    let status = match state.throttle {
        Some(t) => slowed(t.heat, t.power, t.heat_earlier),
        None => Line::from("throttling: needs admin").dim(),
    };
    vec![
        Line::from(format!("clock {}", clock(state.usage.cpu_mhz))),
        status,
        Line::from(vec!["board ".dim(), board]),
    ]
}

fn card_details(state: &State) -> Vec<Line<'static>> {
    let Some(card) = state.card else {
        return Vec::new();
    };
    let watts = card.watts.map_or("-- W".into(), |w| format!("{w:.0} W"));
    let fan = card.fan_percent.map_or("--".into(), |p| format!("{p:.0}%"));
    vec![
        Line::from(format!("clock {}", clock(card.core_mhz))),
        slowed(card.heat(), card.power(), state.card_was_hot),
        Line::from(format!("{watts} · fan {fan}")),
    ]
}

pub fn draw(f: &mut Frame, area: Rect, state: &State) {
    let [top, middle, bottom] = Layout::vertical([
        Constraint::Length(12),
        Constraint::Length(7),
        Constraint::Min(0),
    ])
    .areas(area);
    let [cpu, gpu, ram] = Layout::horizontal([Constraint::Fill(1); 3]).areas(top);
    let [fan, drive] = Layout::horizontal([Constraint::Fill(1); 2]).areas(middle);

    processor(f, cpu, "CPU", state, (0, 4), CPU_LIMITS, cpu_details(state));
    processor(f, gpu, "GPU", state, (1, 5), GPU_LIMITS, card_details(state));
    // Each panel leads to the page that says more.
    for (area, page) in [(cpu, 1), (gpu, 1), (fan, 1), (ram, 2), (drive, 2), (bottom, 2)] {
        state.target(area, Click::Page(page));
    }
    memory(f, ram, state);
    fans(f, fan, state);
    drives(f, drive, state);
    attention(f, bottom, state);
}
