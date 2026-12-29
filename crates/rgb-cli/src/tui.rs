//! Interactive terminal interface.

use std::io::IsTerminal;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};
use rgb_core::{Effect, Error, Lighting, Result, Rgb, Speed, Zone, log};

use crate::modules::Module;
use crate::prefs::Prefs;
use temps::Temps;
use usage::UsagePanel;

mod temps;
mod usage;

const TEMPERATURE_INTERVAL: Duration = Duration::from_secs(2);
const USAGE_INTERVAL: Duration = Duration::from_secs(1);
/// How long to wait for input before looking for new readings.
const TICK: Duration = Duration::from_millis(250);

/// `check` is the result of the hardware check, shown until something happens.
pub fn run(modules: Vec<Module>, check: String) -> Result<()> {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return Err(Error::Unsupported(
            "the interactive view needs a terminal; see 'rgb --help' for commands".into(),
        ));
    }
    let prefs = Prefs::default_path().map_or_else(|| Ok(Prefs::default()), Prefs::load)?;
    let mut app = App::new(modules, prefs);
    // A failure to read a device matters more than the summary.
    if app.status.is_ok() {
        app.status = Ok(check);
    }
    app.temps.set_access(rgb_sensors::access());
    let readings = rgb_sensors::watch(TEMPERATURE_INTERVAL);
    let usage = rgb_sensors::watch_usage(USAGE_INTERVAL);
    let mut terminal = ratatui::try_init()?;
    let result = {
        let _mouse = MouseCapture::start();
        app.main_loop(&mut terminal, &readings, &usage)
    };
    ratatui::restore();
    result
}

/// Turns mouse reporting off again when dropped, also after a panic.
struct MouseCapture;

impl MouseCapture {
    fn start() -> Self {
        // Without a mouse everything still works from the keyboard.
        let _ = execute!(std::io::stdout(), EnableMouseCapture);
        MouseCapture
    }
}

impl Drop for MouseCapture {
    fn drop(&mut self) {
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// Every device, set to the same thing.
    All,
    Device(usize, usize),
    Zone(usize, usize, usize),
    /// A module without usable hardware.
    Inactive(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pane {
    Modules,
    Effects,
    Settings,
    Temps,
}

const PANES: [Pane; 4] = [Pane::Modules, Pane::Effects, Pane::Settings, Pane::Temps];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Setting {
    Color,
    Color2,
    Speed,
    Brightness,
}

const SETTINGS: [Setting; 4] = [
    Setting::Color,
    Setting::Color2,
    Setting::Speed,
    Setting::Brightness,
];

struct App {
    modules: Vec<Module>,
    /// Last known zones, indexed by module and then device.
    zones: Vec<Vec<Vec<Zone>>>,
    rows: Vec<Row>,
    row: usize,
    pane: Pane,
    setting: usize,
    edit: Lighting,
    /// Text being typed for a colour.
    input: Option<String>,
    status: std::result::Result<String, String>,
    temps: Temps,
    usage: UsagePanel,
    quit: bool,
}

impl App {
    fn new(modules: Vec<Module>, prefs: Prefs) -> Self {
        let mut app = App {
            modules,
            zones: Vec::new(),
            rows: Vec::new(),
            row: 0,
            pane: Pane::Modules,
            setting: 0,
            edit: Lighting::solid(Rgb::new(255, 0, 0)),
            input: None,
            status: Ok("Ready".into()),
            temps: Temps::new(prefs),
            usage: UsagePanel::new(),
            quit: false,
        };
        app.refresh();
        app.load_selected();
        app
    }

    fn main_loop(
        &mut self,
        terminal: &mut ratatui::DefaultTerminal,
        readings: &Receiver<Vec<rgb_sensors::Reading>>,
        usage: &Receiver<rgb_sensors::Usage>,
    ) -> Result<()> {
        let mut redraw = true;
        while !self.quit {
            for r in readings.try_iter() {
                self.temps.update(r);
                redraw = true;
            }
            for u in usage.try_iter() {
                self.usage.update(u);
                redraw = true;
            }
            if redraw {
                terminal.draw(|f| self.draw(f))?;
                redraw = false;
            }
            if event::poll(TICK)? {
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
                    Event::Mouse(mouse) => {
                        // Movement arrives constantly and changes nothing.
                        if mouse.kind == MouseEventKind::Moved {
                            continue;
                        }
                        self.mouse(mouse);
                    }
                    Event::Resize(..) => {}
                    _ => continue,
                }
                redraw = true;
            }
        }
        Ok(())
    }

    /// Re-reads all devices. Read failures go to the status line.
    fn refresh(&mut self) {
        self.zones.clear();
        self.rows = vec![Row::All];
        for (m, module) in self.modules.iter().enumerate() {
            let mut per_device = Vec::new();
            for (d, device) in module.devices.iter().enumerate() {
                let zones = device.zones().unwrap_or_else(|e| {
                    self.status = Err(format!("{}: {e}", device.name()));
                    Vec::new()
                });
                self.rows.push(Row::Device(m, d));
                self.rows
                    .extend((0..zones.len()).map(|z| Row::Zone(m, d, z)));
                per_device.push(zones);
            }
            if module.devices.is_empty() {
                self.rows.push(Row::Inactive(m));
            }
            self.zones.push(per_device);
        }
        self.row = self.row.min(self.rows.len() - 1);
    }

    fn selected(&self) -> Row {
        self.rows[self.row]
    }

    /// Effects that work for everything the selected row covers.
    fn effects(&self) -> Vec<Effect> {
        match self.selected() {
            Row::All => {
                let mut devices = self.modules.iter().flat_map(|m| &m.devices).peekable();
                if devices.peek().is_none() {
                    return Vec::new();
                }
                let devices: Vec<_> = devices.collect();
                Effect::ALL
                    .iter()
                    .copied()
                    .filter(|e| devices.iter().all(|d| d.effects().contains(e)))
                    .collect()
            }
            Row::Device(m, d) => self.modules[m].devices[d].effects().to_vec(),
            Row::Zone(m, d, z) => self.zones[m][d][z].effects.to_vec(),
            Row::Inactive(_) => Vec::new(),
        }
    }

    /// Starts editing from what the selected row is showing now.
    fn load_selected(&mut self) {
        let zone = match self.selected() {
            Row::All => self.zones.iter().flatten().flatten().next(),
            Row::Device(m, d) => self.zones[m][d].first(),
            Row::Zone(m, d, z) => self.zones[m][d].get(z),
            Row::Inactive(_) => None,
        };
        if let Some(lighting) = zone.and_then(|z| z.lighting) {
            self.edit = lighting;
        }
        let effects = self.effects();
        if let Some(first) = effects.first()
            && !effects.contains(&self.edit.effect)
        {
            self.set_effect(*first);
        }
    }

    fn set_effect(&mut self, effect: Effect) {
        self.edit.effect = effect;
        // A solid colour has no built-in default.
        if effect == Effect::Static && self.edit.color.is_none() {
            self.edit.color = Some(Rgb::new(255, 255, 255));
        }
    }

    fn uses(&self, setting: Setting) -> bool {
        let animated = self.edit.effect != Effect::Static;
        match setting {
            Setting::Color | Setting::Brightness => true,
            Setting::Color2 => animated && self.edit.color.is_some(),
            Setting::Speed => animated,
        }
    }

    fn key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return;
        }
        if self.input.is_some() {
            return self.input_key(key.code);
        }
        if self.temps.popup_open() {
            let result = self.temps.key(key.code);
            return self.report(result);
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Tab => self.next_pane(1),
            KeyCode::BackTab => self.next_pane(PANES.len() - 1),
            KeyCode::Char('h') => self.temps.toggle_hidden(),
            KeyCode::Enter if self.pane == Pane::Temps => self.temps.open_menu(),
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Left if self.pane == Pane::Settings => self.adjust(-1),
            KeyCode::Right if self.pane == Pane::Settings => self.adjust(1),
            KeyCode::Enter => self.apply(self.edit),
            KeyCode::Char('c') => {
                // The second colour is only typed when it is highlighted.
                let second = self.pane == Pane::Settings
                    && SETTINGS[self.setting] == Setting::Color2
                    && self.uses(Setting::Color2);
                if !second {
                    self.setting = 0;
                }
                self.pane = Pane::Settings;
                self.input = Some(String::new());
            }
            KeyCode::Char('o') => self.apply(Lighting::solid(Rgb::BLACK)),
            KeyCode::Char('r') => {
                self.status = Ok("Refreshed".into());
                self.refresh();
                self.load_selected();
            }
            _ => {}
        }
    }

    fn next_pane(&mut self, by: usize) {
        let at = PANES.iter().position(|p| *p == self.pane).unwrap_or(0);
        self.pane = PANES[(at + by) % PANES.len()];
    }

    /// The mouse works in the temperature panel only.
    fn mouse(&mut self, event: MouseEvent) {
        let at = Position::new(event.column, event.row);
        if self.input.is_some() || !self.temps.contains(at) {
            return;
        }
        if matches!(event.kind, MouseEventKind::Down(_)) {
            self.pane = Pane::Temps;
        }
        let result = self.temps.mouse(event);
        self.report(result);
    }

    fn report(&mut self, result: Result<()>) {
        if let Err(e) = result {
            self.status = Err(format!("Could not save temperature settings: {e}"));
        }
    }

    fn input_key(&mut self, code: KeyCode) {
        let Some(text) = &mut self.input else { return };
        match code {
            KeyCode::Esc => self.input = None,
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) if text.len() < 12 && !c.is_control() => text.push(c),
            KeyCode::Enter => match text.trim().parse::<Rgb>() {
                Ok(color) => {
                    if SETTINGS[self.setting] == Setting::Color2 {
                        self.edit.color2 = Some(color);
                    } else {
                        self.edit.color = Some(color);
                    }
                    self.input = None;
                    self.status = Ok("Press Enter to apply".into());
                }
                Err(e) => self.status = Err(e.to_string()),
            },
            _ => {}
        }
    }

    fn step(&mut self, by: isize) {
        match self.pane {
            Pane::Modules => {
                self.row = moved(self.row, by, self.rows.len());
                self.load_selected();
            }
            Pane::Effects => {
                let effects = self.effects();
                if let Some(at) = effects.iter().position(|e| *e == self.edit.effect) {
                    self.set_effect(effects[moved(at, by, effects.len())]);
                }
            }
            Pane::Settings => self.setting = moved(self.setting, by, SETTINGS.len()),
            Pane::Temps => self.temps.step(by),
        }
    }

    fn adjust(&mut self, by: isize) {
        let setting = SETTINGS[self.setting];
        if !self.uses(setting) {
            return;
        }
        let edit = &mut self.edit;
        match setting {
            Setting::Color => {
                edit.color = next_color(edit.color, by, edit.effect != Effect::Static)
            }
            Setting::Color2 => edit.color2 = next_color(edit.color2, by, true),
            Setting::Speed => {
                let at = Speed::ALL.iter().position(|s| *s == edit.speed);
                edit.speed = Speed::ALL[moved(at.unwrap_or(0), by, Speed::ALL.len())];
            }
            Setting::Brightness => {
                edit.brightness = (edit.brightness as isize + by * 10).clamp(0, 100) as u8;
            }
        }
    }

    fn apply(&mut self, lighting: Lighting) {
        let targets: Vec<(usize, usize, Option<usize>)> = match self.selected() {
            Row::All => (0..self.modules.len())
                .flat_map(|m| (0..self.modules[m].devices.len()).map(move |d| (m, d, None)))
                .collect(),
            Row::Device(m, d) => vec![(m, d, None)],
            Row::Zone(m, d, z) => vec![(m, d, Some(z))],
            Row::Inactive(_) => Vec::new(),
        };
        if targets.is_empty() {
            self.status = Err("There is no active device to control".into());
            return;
        }
        let mut errors = Vec::new();
        for (m, d, only) in targets {
            let device = &self.modules[m].devices[d];
            let changes: Vec<_> = self.zones[m][d]
                .iter()
                .enumerate()
                .filter(|(z, _)| only.is_none_or(|o| o == *z))
                .map(|(_, zone)| (zone.id, lighting))
                .collect();
            let result = if changes.is_empty() {
                Err(Error::Unsupported("no zones available; press r".into()))
            } else {
                device.apply(&changes, false)
            };
            if let Err(e) = result {
                errors.push(format!("{}: {e}", device.name()));
            }
        }
        self.status = if errors.is_empty() {
            Ok(format!("Applied to {}", self.label(self.selected())))
        } else {
            Err(errors.join("; "))
        };
        match &self.status {
            Ok(message) => log::line(format_args!("view: {message}")),
            Err(message) => log::line(format_args!("view: error: {message}")),
        }
        self.refresh();
        self.load_selected();
    }

    fn label(&self, row: Row) -> String {
        match row {
            Row::All => "all modules".into(),
            Row::Device(m, d) => self.modules[m].devices[d].name().into(),
            Row::Zone(m, d, z) => self.zones[m][d][z].id.into(),
            Row::Inactive(m) => self.modules[m].name.into(),
        }
    }

    fn draw(&mut self, f: &mut Frame) {
        let screen = f.area();
        // On a very low screen the controls matter more than the usage.
        let usage_height = if screen.height < 20 {
            0
        } else {
            UsagePanel::height(screen.width)
        };
        // The temperatures get the rows they need, up to half of what is left,
        // but the lighting controls keep at least 10 where possible.
        let left = screen.height.saturating_sub(usage_height + 2);
        let limit = (left / 2).min(left.saturating_sub(10).max(4));
        let temps_height = self.temps.height().min(limit);
        let [usage, body, temps, status, help] = Layout::vertical([
            Constraint::Length(usage_height),
            Constraint::Min(0),
            Constraint::Length(temps_height),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(screen);
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
                .areas(body);
        let [effects, settings] =
            Layout::vertical([Constraint::Min(4), Constraint::Length(6)]).areas(right);

        if usage_height > 0 {
            self.usage.draw(f, usage);
        }
        self.draw_modules(f, left);
        self.draw_effects(f, effects);
        self.draw_settings(f, settings);
        self.temps.draw(f, temps, self.pane == Pane::Temps);

        let line = match (&self.input, &self.status) {
            (Some(text), Err(e)) => Line::from(format!(" Colour: {text}_   {e}")).red(),
            (Some(text), _) => Line::from(format!(" Colour: {text}_   (name or hex, e.g. ff6400)")),
            (None, Ok(s)) => Line::from(format!(" {s}")).green(),
            (None, Err(s)) => Line::from(format!(" {s}")).red(),
        };
        f.render_widget(line, status);
        let keys = if self.input.is_some() {
            " Enter accept  Esc cancel"
        } else if self.pane == Pane::Temps {
            " Tab pane  ↑↓ select  Enter or right-click menu  h show hidden  r refresh  q quit"
        } else {
            " Tab pane  ↑↓ select  ←→ change  Enter apply  c type colour  o off  r refresh  q quit"
        };
        f.render_widget(Line::from(keys).style(DIM), help);
        self.temps.draw_popup(f);
    }

    fn draw_modules(&self, f: &mut Frame, area: Rect) {
        let items = self.rows.iter().map(|row| {
            ListItem::new(match *row {
                Row::All => Line::from("All modules (synchronized)").bold(),
                Row::Device(m, d) => Line::from(vec![
                    Span::raw("● ").green(),
                    Span::raw(self.modules[m].devices[d].name().to_string()).bold(),
                    Span::raw(format!("  {} · active", self.modules[m].name)).style(DIM),
                ]),
                Row::Zone(m, d, z) => {
                    let zone = &self.zones[m][d][z];
                    Line::from(vec![
                        Span::raw("  "),
                        swatch(zone.lighting.and_then(|l| l.color)),
                        Span::raw(format!(" {:<10} ", zone.id)),
                        Span::raw(zone.state.clone()).style(DIM),
                    ])
                }
                Row::Inactive(m) => {
                    let module = &self.modules[m];
                    let why = module.error.as_deref().unwrap_or("no hardware found");
                    Line::from(format!("○ {}  inactive: {why}", module.name)).style(DIM)
                }
            })
        });
        self.draw_list(f, area, "Modules", Pane::Modules, items, Some(self.row));
    }

    fn draw_effects(&self, f: &mut Frame, area: Rect) {
        let effects = self.effects();
        let at = effects.iter().position(|e| *e == self.edit.effect);
        let items = effects.iter().map(|e| ListItem::new(e.name()));
        self.draw_list(f, area, "Effect", Pane::Effects, items, at);
    }

    fn draw_settings(&self, f: &mut Frame, area: Rect) {
        let items = SETTINGS.iter().map(|s| {
            let (name, color, value) = match s {
                Setting::Color => {
                    let c = self.edit.color;
                    ("Colour", c, c.map_or("built-in".into(), color_name))
                }
                Setting::Color2 => {
                    let c = self.edit.color2;
                    ("Colour 2", c, c.map_or("same".into(), color_name))
                }
                Setting::Speed => ("Speed", None, self.edit.speed.name().into()),
                Setting::Brightness => ("Brightness", None, format!("{}%", self.edit.brightness)),
            };
            if !self.uses(*s) {
                return ListItem::new(Line::from(format!("{name:<11} not used")).style(DIM));
            }
            let mut spans = vec![Span::raw(format!("{name:<11} "))];
            if color.is_some() {
                spans.extend([swatch(color), Span::raw(" ")]);
            }
            spans.push(Span::raw(value));
            ListItem::new(Line::from(spans))
        });
        self.draw_list(
            f,
            area,
            "Settings",
            Pane::Settings,
            items,
            Some(self.setting),
        );
    }

    fn draw_list<'a>(
        &self,
        f: &mut Frame,
        area: Rect,
        title: &'a str,
        pane: Pane,
        items: impl Iterator<Item = ListItem<'a>>,
        selected: Option<usize>,
    ) {
        let focused = self.pane == pane;
        let border = if focused {
            Style::new().fg(Color::Cyan)
        } else {
            DIM
        };
        let list = List::new(items)
            .block(Block::bordered().title(title).border_style(border))
            .highlight_symbol("> ")
            .highlight_style(if focused {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            });
        let mut state = ListState::default().with_selected(selected);
        if area.height < 3 {
            f.render_widget(Paragraph::new(title), area);
        } else {
            f.render_stateful_widget(list, area, &mut state);
        }
    }
}

const DIM: Style = Style::new().fg(Color::DarkGray);

fn moved(at: usize, by: isize, len: usize) -> usize {
    at.saturating_add_signed(by).min(len.saturating_sub(1))
}

/// Steps through the named colours, optionally preceded by "none".
fn next_color(current: Option<Rgb>, by: isize, allow_none: bool) -> Option<Rgb> {
    let options: Vec<Option<Rgb>> = allow_none
        .then_some(None)
        .into_iter()
        .chain(Rgb::NAMED.iter().map(|(_, c)| Some(*c)))
        .collect();
    match options.iter().position(|c| *c == current) {
        Some(at) => options[moved(at, by, options.len())],
        // A typed colour is not in the list, so start at the first named one.
        None => Some(Rgb::NAMED[0].1),
    }
}

fn color_name(color: Rgb) -> String {
    Rgb::NAMED
        .iter()
        .find(|(_, c)| *c == color)
        .map_or_else(|| color.to_string(), |(name, _)| name.to_string())
}

fn swatch(color: Option<Rgb>) -> Span<'static> {
    match color {
        Some(c) => Span::raw("██").style(Style::new().fg(Color::Rgb(c.r, c.g, c.b))),
        None => Span::raw("··").style(DIM),
    }
}

#[cfg(test)]
mod tests;
