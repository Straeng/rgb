//! The problems page: the busiest programs and the errors Windows has recorded.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use crate::console::{Click, Sort, State};
use crate::events::{self, Event};
use crate::processes::Program;

/// Driver work above this share of the processor is unusual.
const DRIVER_LIMIT: f32 = 5.0;
const ROWS: u16 = 8;

/// Bytes a second in a unit that keeps the number short.
pub fn rate(bytes: f64) -> String {
    match bytes {
        b if b >= 1e6 => format!("{:.1} MB/s", b / 1e6),
        b if b >= 1e3 => format!("{:.0} kB/s", b / 1e3),
        b => format!("{b:.0} B/s"),
    }
}

/// Columns: what they sort by, heading and width.
const COLUMNS: [(Sort, &str, u16); 4] = [
    (Sort::Cpu, "CPU", 8),
    (Sort::Memory, "Memory", 11),
    (Sort::Disk, "Disk", 11),
    (Sort::Network, "Network", 11),
];
const NAME: u16 = 28;

fn programs(f: &mut Frame, area: Rect, state: &State) {
    let mut heading = vec![Span::from(format!("{:<w$}", "Program", w = usize::from(NAME))).dim()];
    let mut x = area.x + 1 + NAME;
    for (sort, title, width) in COLUMNS {
        // The sorted column is marked, and clicking a heading picks it.
        let text = if sort == state.sort {
            format!("▼ {title}")
        } else {
            title.to_string()
        };
        let text = format!("{text:>w$}", w = usize::from(width));
        heading.push(if sort == state.sort {
            text.cyan().bold()
        } else {
            text.underlined()
        });
        state.target(Rect::new(x, area.y + 1, width, 1).intersection(area), Click::Sort(sort));
        x += width;
    }

    let mut sorted: Vec<_> = state.programs.iter().collect();
    let value = |p: &Program| match state.sort {
        Sort::Cpu => f64::from(p.cpu),
        Sort::Memory => p.memory as f64,
        Sort::Disk => p.disk,
        Sort::Network => p.network.unwrap_or(0.0),
    };
    sorted.sort_by(|a, b| value(b).total_cmp(&value(a)));

    let mut lines = vec![Line::from(heading)];
    lines.extend(sorted.into_iter().take(ROWS.into()).map(|p| {
        let name: String = p.name.chars().take(usize::from(NAME) - 6).collect();
        let name = if p.processes > 1 {
            format!("{name} ×{}", p.processes)
        } else {
            name
        };
        let network = p.network.map_or("--".into(), rate);
        Line::from(format!(
            "{name:<w$}{:>7.1}%{:>8} MB{:>11}{network:>11}",
            p.cpu,
            p.memory >> 20,
            rate(p.disk),
            w = usize::from(NAME),
        ))
    }));

    let total = match (state.usage.received, state.usage.sent) {
        (Some(down), Some(up)) => format!("Network ↓ {}  ↑ {}", rate(down), rate(up)),
        _ => String::new(),
    };
    let mut block = Block::bordered()
        .title("Busiest programs")
        .title(Line::from(total).right_aligned());
    if state.programs.first().is_some_and(|p| p.network.is_none()) {
        block = block.title_bottom(Line::from(" Run as admin for network per program. ").dim());
    }
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn name(event: &Event) -> String {
    if event.program.is_empty() {
        format!("{} {}", event.source, event.id)
    } else {
        format!("{}: {}", event.source, event.program)
    }
}

pub fn draw(f: &mut Frame, area: Rect, state: &State) {
    let [top, drivers, list, detail] = Layout::vertical([
        Constraint::Length(ROWS + 3),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(7),
    ])
    .areas(area);
    programs(f, top, state);

    let line = match state.trouble.as_ref().and_then(|t| t.drivers) {
        None => Line::from(" Driver time: --").dim(),
        Some((dpc, interrupt)) => {
            let text = format!(" Driver time: {dpc:.0}% deferred, {interrupt:.0}% interrupts");
            if dpc + interrupt > DRIVER_LIMIT {
                Line::from(format!("{text}  ▲ high, a driver may be at fault")).yellow()
            } else {
                Line::from(format!("{text}  ok")).green()
            }
        }
    };
    f.render_widget(line, drivers);

    let events = state.trouble.as_ref().map_or(&[][..], |t| &t.events);
    let title = match &state.trouble {
        None => "Errors in the last 7 days (reading...)".to_string(),
        Some(_) => format!("Errors in the last 7 days ({} kinds)", events.len()),
    };
    let items = events.iter().map(|e| {
        ListItem::new(format!("{:>4} × {}   last {}", e.count, name(e), e.last))
    });
    let widget = List::new(items)
        .block(Block::bordered().title(title))
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut selected = ListState::default().with_selected(Some(state.selected));
    f.render_stateful_widget(widget, list, &mut selected);
    state.rows(list, selected.offset(), events.len(), |_| 1);

    let mut text = Vec::new();
    if let Some(event) = events.get(state.selected) {
        if let Some(meaning) = events::meaning(event) {
            text.push(Line::from(meaning).yellow());
        }
        text.push(Line::from(event.message.clone()));
    }
    let full = Paragraph::new(text)
        .wrap(Wrap { trim: true })
        .block(Block::bordered().title("Details"));
    f.render_widget(full, detail);
}
