//! The interactive console: collects readings and shows one page at a time.

use std::cell::RefCell;
use std::io::{Result, Write, stdout};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::widgets::Tabs;
use rgb_sensors::{Access, Throttle, Usage};

use crate::checks::Finding;
use crate::events::{self, Trouble};
use crate::gather::{self, Settings};
use crate::history::{self, History};
use crate::journal::{self, Alert, Journal};
use crate::gpu::{self, Live};
use crate::processes::{Program, Watcher};
use crate::report;
use crate::{findings, overview, plots, problems, versions};

const INTERVAL: Duration = Duration::from_secs(2);
/// Alerts shown from the watcher's log.
const ALERTS: usize = 20;

/// What the plots page can show: the readings since the console opened, or the
/// last hours as the watcher recorded them.
const RANGES: [(f64, &str); 4] = [
    (history::SPAN, "live, the last 5 minutes"),
    (3600.0, "recorded, the last hour"),
    (6.0 * 3600.0, "recorded, the last 6 hours"),
    (24.0 * 3600.0, "recorded, the last 24 hours"),
];
/// How often a recording being shown is read again.
const REREAD: Duration = Duration::from_secs(30);

const PAGES: [&str; 5] = [
    "1 Overview",
    "2 Plots",
    "3 Checks",
    "4 Problems",
    "5 Versions",
];
/// Wider than this, panels only stretch apart.
const MAX_WIDTH: u16 = 130;

/// What a click on a part of the screen does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Click {
    Page(usize),
    /// Selects a row of the list on this page.
    Row(usize),
    Sort(Sort),
    /// The same as pressing the key.
    Key(KeyCode),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Sort {
    #[default]
    Cpu,
    Memory,
    Disk,
    Network,
}

#[derive(Default)]
pub struct State {
    /// Where the last frame put things that can be clicked.
    targets: RefCell<Vec<(Rect, Click)>>,
    /// What the list of programs is sorted by.
    pub sort: Sort,
    /// Off, the mouse selects and copies text as usual.
    mouse: bool,
    /// Set when the user asks for a report, until it is being made.
    report_wanted: bool,
    /// What became of the last report, shown at the bottom.
    message: String,
    pub history: History,
    /// Which of `RANGES` the plots show, and the recording if it is one.
    range: usize,
    recorded: History,
    /// From the background watcher, newest first.
    pub alerts: Vec<Alert>,
    /// The time of the newest alert shown before this run.
    pub seen: String,
    pub usage: Usage,
    pub card: Option<Live>,
    /// Whether the graphics card has been slowed by heat while this has run.
    pub card_was_hot: bool,
    pub throttle: Option<Throttle>,
    /// `None` until they have been read.
    pub settings: Option<Settings>,
    pub programs: Vec<Program>,
    /// `None` until Windows has answered.
    pub trouble: Option<Trouble>,
    pub page: usize,
    /// The row selected on the checks or problems page.
    pub selected: usize,
    paused: bool,
    /// Whether plots use braille, which the classic console cannot show.
    pub braille: bool,
    recording: bool,
    note: &'static str,
}

impl State {
    pub fn findings(&self) -> impl Iterator<Item = (&'static str, &Finding)> {
        self.settings
            .iter()
            .flat_map(|s| &s.sections)
            .flat_map(|(name, found)| found.iter().map(|f| (*name, f)))
    }

    pub fn target(&self, area: Rect, click: Click) {
        self.targets.borrow_mut().push((area, click));
    }

    /// Makes the visible rows of a bordered list clickable.
    pub fn rows(&self, list: Rect, first: usize, count: usize, height: impl Fn(usize) -> u16) {
        let inner = list.height.saturating_sub(2);
        let mut y = 0;
        for n in first..count {
            if y >= inner {
                break;
            }
            let row = Rect::new(list.x, list.y + 1 + y, list.width, height(n));
            self.target(row.intersection(list), Click::Row(n));
            y += height(n);
        }
    }

    /// False when the program should end.
    fn mouse_event(&mut self, event: MouseEvent) -> bool {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        match event.kind {
            MouseEventKind::ScrollUp => self.key(key(KeyCode::Up)),
            MouseEventKind::ScrollDown => self.key(key(KeyCode::Down)),
            MouseEventKind::Down(MouseButton::Left) => {
                let at = Position::new(event.column, event.row);
                let targets = self.targets.borrow();
                let click = targets.iter().rev().find(|(area, _)| area.contains(at));
                let click = click.map(|(_, click)| *click);
                drop(targets);
                match click {
                    Some(Click::Page(page)) => self.show(page),
                    Some(Click::Row(row)) => self.selected = row,
                    Some(Click::Sort(sort)) => self.sort = sort,
                    Some(Click::Key(code)) => return self.key(key(code)),
                    None => {}
                }
                true
            }
            _ => true,
        }
    }

    fn show(&mut self, page: usize) {
        self.page = page;
        self.selected = 0;
    }

    /// False when the program should end.
    fn key(&mut self, key: KeyEvent) -> bool {
        let interrupt =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            _ if interrupt => return false,
            KeyCode::Char(c @ '1'..='5') => self.show(c as usize - '1' as usize),
            KeyCode::Tab => self.show((self.page + 1) % PAGES.len()),
            KeyCode::Char('p') => self.paused = !self.paused,
            KeyCode::Char('g') => self.braille = !self.braille,
            KeyCode::Char('m') => self.mouse = !self.mouse,
            KeyCode::Char('r') => self.report_wanted = true,
            KeyCode::Char('s') => {
                self.sort = match self.sort {
                    Sort::Cpu => Sort::Memory,
                    Sort::Memory => Sort::Disk,
                    Sort::Disk => Sort::Network,
                    Sort::Network => Sort::Cpu,
                };
            }
            KeyCode::Char('h') => self.range = (self.range + 1) % RANGES.len(),
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                let rows = match self.page {
                    3 => self.trouble.as_ref().map_or(0, |t| t.events.len()),
                    4 => self.settings.as_ref().map_or(0, |s| s.versions.len()),
                    _ => self.findings().count(),
                };
                let last = rows.saturating_sub(1);
                self.selected = (self.selected + 1).min(last);
            }
            _ => {}
        }
        true
    }
}

/// What is read on other threads, as it is slow.
struct Background {
    settings: Receiver<Settings>,
    trouble: Receiver<Trouble>,
    card: Receiver<Live>,
    programs: Receiver<Vec<Program>>,
}

fn background(card: Receiver<Live>) -> Background {
    let (send_settings, settings) = channel();
    std::thread::spawn(move || send_settings.send(gather::settings()));
    let (send_trouble, trouble) = channel();
    std::thread::spawn(move || send_trouble.send(events::query().unwrap_or_default()));
    let (send_programs, programs) = channel();
    std::thread::spawn(move || {
        let mut watcher = Watcher::open();
        while send_programs.send(watcher.read()).is_ok() {
            std::thread::sleep(INTERVAL);
        }
    });
    Background {
        settings,
        trouble,
        card,
        programs,
    }
}

pub fn run(csv: Option<&Path>) -> Result<()> {
    let mut csv = csv.map(history::open_csv).transpose()?;
    let temperatures = rgb_sensors::watch(INTERVAL);
    let fans = rgb_sensors::watch_fans(INTERVAL);
    let usage = rgb_sensors::watch_usage(INTERVAL);
    let throttle = rgb_sensors::watch_throttle(INTERVAL);
    // Ends the graphics card tool when dropped.
    let (card, _card_tool) = gpu::watch(INTERVAL);
    let background = background(card);
    let mut state = State {
        recording: csv.is_some(),
        mouse: true,
        // Set by Windows Terminal.
        braille: std::env::var_os("WT_SESSION").is_some(),
        note: match rgb_sensors::access() {
            Access::Full => "",
            Access::NeedsAdmin => "  Run as admin for CPU, board and fans.",
            Access::NoDriver => "  Install PawnIO for CPU, board and fans.",
        },
        ..State::default()
    };

    if let Some(journal) = Journal::open() {
        state.alerts = journal.alerts(ALERTS);
        state.seen = journal.mark("seen").unwrap_or_default();
        if let Some(newest) = state.alerts.first() {
            let _ = journal.set_mark("seen", &newest.time);
        }
    }

    let mut terminal = ratatui::try_init()?;
    let start = Instant::now();
    // Set while a report is being made.
    let mut saving: Option<Receiver<std::result::Result<String, String>>> = None;
    let mut capturing = false;
    // The range last read, and when.
    let mut read = (0, start);
    let (mut temps, mut speeds) = (Vec::new(), Vec::new());
    let mut next = start + INTERVAL;
    let result = loop {
        temps = temperatures.try_iter().last().unwrap_or(temps);
        speeds = fans.try_iter().last().unwrap_or(speeds);
        if let Some(u) = usage.try_iter().last() {
            state.usage = u;
        }
        if let Some(c) = background.card.try_iter().last() {
            state.card_was_hot |= c.heat();
            state.card = Some(c);
        }
        if let Some(t) = throttle.try_iter().last()
            && !state.paused
        {
            state.throttle = t;
        }
        if let Ok(s) = background.settings.try_recv() {
            state.settings = Some(s);
        }
        if let Ok(t) = background.trouble.try_recv() {
            state.trouble = Some(t);
        }
        if let Some(p) = background.programs.try_iter().last()
            && !state.paused
        {
            state.programs = p;
        }
        if Instant::now() >= next {
            next += INTERVAL;
            let at = start.elapsed().as_secs_f64();
            let values = history::figures(&temps, &state.usage, &speeds);
            // Pausing freezes the screen; a recording goes on.
            if !state.paused {
                state.history.push(at, values);
            }
            if let Some(file) = &mut csv
                && let Err(e) = writeln!(file, "{}", history::csv_row(at, &values))
            {
                break Err(e);
            }
        }
        if state.range > 0 && (read.0 != state.range || read.1.elapsed() >= REREAD) {
            let rows = Journal::open().map(|j| j.rows()).unwrap_or_default();
            let now = journal::seconds(&journal::now()).unwrap_or_default();
            state.recorded = History::recorded(&rows, now, RANGES[state.range].0);
            read = (state.range, Instant::now());
        }
        if std::mem::take(&mut state.report_wanted) && saving.is_none() {
            let (send, receive) = channel();
            std::thread::spawn(move || send.send(report::save(None)));
            saving = Some(receive);
            state.message = "Making the report...".into();
        }
        if let Some(Ok(result)) = saving.as_ref().map(Receiver::try_recv) {
            state.message = result.unwrap_or_else(|e| e);
            saving = None;
        }
        if capturing != state.mouse {
            capturing = state.mouse;
            let done = if capturing {
                execute!(stdout(), EnableMouseCapture)
            } else {
                execute!(stdout(), DisableMouseCapture)
            };
            if let Err(e) = done {
                break Err(e);
            }
        }
        if let Err(e) = terminal.draw(|f| draw(f, &state)) {
            break Err(e);
        }
        let event = event::poll(Duration::from_millis(250))
            .and_then(|ready| ready.then(event::read).transpose());
        match event {
            Ok(Some(Event::Key(key))) if key.kind != KeyEventKind::Release => {
                if !state.key(key) {
                    break Ok(());
                }
            }
            Ok(Some(Event::Mouse(mouse))) => {
                if !state.mouse_event(mouse) {
                    break Ok(());
                }
            }
            Ok(_) => {}
            Err(e) => break Err(e),
        }
    };
    if capturing {
        let _ = execute!(stdout(), DisableMouseCapture);
    }
    ratatui::restore();
    result
}

fn centred(screen: Rect) -> Rect {
    let width = screen.width.min(MAX_WIDTH);
    Rect {
        x: screen.x + (screen.width - width) / 2,
        width,
        ..screen
    }
}

fn draw(f: &mut Frame, state: &State) {
    let [title, tabs, body, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(centred(f.area()));
    state.targets.borrow_mut().clear();
    // The tabs are laid out as a space, the name, a space and a divider.
    let mut x = tabs.x;
    for (page, name) in PAGES.iter().enumerate() {
        let width = name.len() as u16 + 2;
        state.target(Rect::new(x, tabs.y, width, 1).intersection(tabs), Click::Page(page));
        x += width + 1;
    }
    let firmware = state.settings.as_ref().map(|s| &s.firmware);
    let mut heading = vec!["system-check".bold()];
    if let Some(firmware) = firmware {
        heading.push(format!("   {} · {}", firmware.board, firmware.cpu).dim());
    }
    if state.recording {
        heading.push("   ● REC".red());
    }
    if state.paused {
        heading.push("   PAUSED".yellow());
    }
    f.render_widget(Line::from(heading), title);
    f.render_widget(
        Tabs::new(PAGES)
            .select(state.page)
            .highlight_style(Style::new().fg(Color::Black).bg(Color::Cyan)),
        tabs,
    );
    match state.page {
        0 => overview::draw(f, body, state),
        1 => {
            let [shown, charts] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
            let history = if state.range == 0 {
                &state.history
            } else {
                &state.recorded
            };
            let mut what = format!(" {}   h: change", RANGES[state.range].1);
            if state.range > 0 && history.is_empty() {
                what += "   Nothing recorded then: is the watcher running?";
            }
            f.render_widget(Line::from(what).yellow(), shown);
            state.target(shown, Click::Key(KeyCode::Char('h')));
            plots::draw(f, charts, history, state.braille);
        }
        2 => findings::draw(f, body, state),
        3 => problems::draw(f, body, state),
        _ => versions::draw(f, body, state),
    }
    footer(f, help, state);
}

/// The keys, which can also be clicked.
fn footer(f: &mut Frame, area: Rect, state: &State) {
    let keys = [
        ("p pause", Some('p')),
        ("g line style", Some('g')),
        (if state.page == 3 { "s sort" } else { "" }, Some('s')),
        (if state.mouse { "m mouse off" } else { "m mouse on" }, Some('m')),
        ("r report", Some('r')),
        ("q quit", Some('q')),
    ];
    let mut spans = vec![Span::from(" ")];
    let mut x = area.x + 1;
    for (label, key) in keys.into_iter().filter(|(label, _)| !label.is_empty()) {
        let width = label.len() as u16;
        if let Some(key) = key {
            let at = Rect::new(x, area.y, width, 1).intersection(area);
            state.target(at, Click::Key(KeyCode::Char(key)));
        }
        spans.push(label.underlined());
        spans.push("  ".into());
        x += width + 2;
    }
    if state.message.is_empty() {
        spans.push(state.note.into());
    } else {
        spans.push(state.message.clone().yellow());
    }
    f.render_widget(Line::from(spans).dim(), area);
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::checks::{Level, finding};
    use crate::windows::Volume;

    fn state() -> State {
        let mut state = State {
            settings: Some(Settings {
                sections: vec![(
                    "Memory",
                    vec![
                        finding(Level::Look, "slow memory".into()),
                        finding(Level::Ok, "fine thing".into()),
                    ],
                )],
                volumes: vec![Volume {
                    letter: "C".into(),
                    free: 21 << 30,
                    size: 194 << 30,
                }],
                ..Default::default()
            }),
            card: Some(Live {
                watts: Some(38.0),
                core_mhz: Some(2505.0),
                reasons: 0x20,
                ..Live::default()
            }),
            throttle: Some(Throttle::default()),
            ..State::default()
        };
        state.history.push(1.0, history::sample());
        state.alerts = vec![Alert {
            time: "2026-12-30 14:05:00".into(),
            text: "Fan 2 has stopped.".into(),
        }];
        state
    }

    fn screen(state: &State, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, state)).unwrap();
        let cells = &terminal.backend().buffer().content;
        cells.iter().map(|c| c.symbol()).collect()
    }

    #[test]
    fn every_page_shows_its_figures() {
        let mut state = state();
        let overview = screen(&state, 100, 30);
        for wanted in [
            "55 °C  ok",
            "Fan 2    900 RPM",
            "21 GB free",
            "38 W",
            "1 new since last time",
            "new  12-30 14:05  Fan 2 has stopped.",
            "2505 MHz",
            "slowed by heat now",
            "not slowed down",
            "Needs attention (1)",
            "slow memory",
        ] {
            assert!(overview.contains(wanted), "{wanted}");
        }
        state.page = 1;
        assert!(screen(&state, 100, 30).contains("CPU °C 55"));
        state.key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        let recorded = screen(&state, 100, 30);
        assert!(recorded.contains("the last hour") && recorded.contains("Nothing recorded"));
        state.page = 2;
        let checks = screen(&state, 100, 30);
        assert!(checks.contains("fine thing"));
        assert_eq!(checks.matches("Memory").count(), 1, "one heading per section");
        state.page = 3;
        state.trouble = Some(Trouble {
            drivers: Some((1.0, 0.0)),
            events: vec![events::Event {
                count: 3,
                source: "Application Error".into(),
                id: 1000,
                program: "game.exe".into(),
                last: "2026-12-30".into(),
                message: "Faulting".into(),
            }],
        });
        let problems = screen(&state, 100, 30);
        for wanted in ["3 × Application Error: game.exe", "A program crashed.", "1% deferred"] {
            assert!(problems.contains(wanted), "{wanted}");
        }
    }

    #[test]
    fn uses_only_symbols_old_console_fonts_have() {
        let mut state = state();
        for at in 2..80 {
            state.history.push(f64::from(at), history::sample());
        }
        for page in 0..PAGES.len() {
            state.page = page;
            let drawn = screen(&state, 120, 40);
            let odd: Vec<_> = drawn
                .chars()
                .filter(|c| !c.is_ascii() && !"°·×■▲▼●↑↓─│┌┐└┘█▄▀░•".contains(*c))
                .collect();
            assert!(odd.is_empty(), "page {page}: {odd:?}");
        }
    }

    #[test]
    fn keys_change_page_and_stay_within_the_list() {
        let mut state = state();
        let mut press = |code| state.key(KeyEvent::new(code, KeyModifiers::NONE));
        assert!(press(KeyCode::Char('3')));
        for _ in 0..5 {
            press(KeyCode::Down);
        }
        assert!(!press(KeyCode::Char('q')));
        assert_eq!((state.page, state.selected), (2, 1));
    }

    #[test]
    fn draws_on_a_tiny_screen_and_before_anything_is_read() {
        for page in 0..PAGES.len() {
            let state = State {
                page,
                ..State::default()
            };
            screen(&state, 8, 4);
            screen(&state, 100, 30);
        }
    }

    fn click(state: &mut State, wanted: Click) -> bool {
        screen(state, 120, 40);
        let targets = state.targets.borrow();
        let area = targets.iter().find(|(_, c)| *c == wanted).map(|(a, _)| *a);
        drop(targets);
        let area = area.unwrap_or_else(|| panic!("nothing to click for {wanted:?}"));
        state.mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn tabs_rows_headings_and_keys_can_be_clicked() {
        let mut state = state();
        click(&mut state, Click::Page(2));
        assert_eq!(state.page, 2);
        click(&mut state, Click::Row(1));
        assert_eq!(state.selected, 1);
        click(&mut state, Click::Page(3));
        click(&mut state, Click::Sort(Sort::Disk));
        assert_eq!(state.sort, Sort::Disk);
        click(&mut state, Click::Key(KeyCode::Char('r')));
        assert!(state.report_wanted);
        assert!(!click(&mut state, Click::Key(KeyCode::Char('q'))));
    }

    #[test]
    fn clicked_rows_are_where_they_are_drawn() {
        let mut state = state();
        state.page = 2;
        screen(&state, 100, 30);
        let area = state
            .targets
            .borrow()
            .iter()
            .find(|(_, c)| *c == Click::Row(1))
            .map(|(area, _)| *area)
            .unwrap();
        let row = usize::from(area.y) * 100;
        let line: String = screen(&state, 100, 30).chars().skip(row).take(100).collect();
        assert!(line.contains("fine thing"), "{line}");
    }

    #[test]
    fn lists_versions_and_where_to_look() {
        let mut state = state();
        state.page = 4;
        state.settings.as_mut().unwrap().versions = vec![crate::windows::Version {
            kind: "Driver".into(),
            name: "NVIDIA GeForce".into(),
            version: "610.88".into(),
            date: "2026-07-22".into(),
        }];
        let page = screen(&state, 120, 30);
        assert!(page.contains("610.88") && page.contains("nvidia.com/drivers"));
    }
}
