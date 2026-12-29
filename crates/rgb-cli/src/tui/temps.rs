//! The temperature panel, with its right-click menu and threshold dialog.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use rgb_core::{Result, Rgb};
use rgb_sensors::{Access, Reading};

use super::{DIM, color_name, moved, next_color, swatch};
use crate::prefs::{Levels, Prefs};

struct Sensor {
    id: String,
    name: String,
    /// `None` while the sensor is not answering.
    now: Option<f32>,
    min: f32,
    max: f32,
}

enum Popup {
    /// The right-click menu of a sensor, opened at a screen position.
    Menu {
        sensor: usize,
        at: Position,
        item: usize,
    },
    Thresholds {
        sensor: usize,
        draft: Levels,
        /// Index into [`FIELDS`].
        field: usize,
        /// A limit while it is being typed.
        typing: Option<String>,
        error: Option<&'static str>,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Limit(usize),
    Color(usize),
    Save,
    Cancel,
}

const FIELDS: [Field; 7] = [
    Field::Limit(0),
    Field::Color(0),
    Field::Limit(1),
    Field::Color(1),
    Field::Color(2),
    Field::Save,
    Field::Cancel,
];

const LIMIT_RANGE: std::ops::RangeInclusive<i16> = -50..=200;
const DIALOG: (u16, u16) = (46, 9);

/// Where things were last drawn, for finding what the mouse points at.
#[derive(Default)]
struct Hits {
    panel: Rect,
    rows: Vec<(Rect, usize)>,
    checkbox: Rect,
    popup: Rect,
    items: Vec<(Rect, usize)>,
}

fn hit(items: &[(Rect, usize)], at: Position) -> Option<usize> {
    items.iter().find(|(r, _)| r.contains(at)).map(|(_, i)| *i)
}

pub struct Temps {
    sensors: Vec<Sensor>,
    prefs: Prefs,
    show_hidden: bool,
    /// Index into the visible sensors.
    selected: usize,
    scroll: usize,
    popup: Option<Popup>,
    hits: Hits,
    received: bool,
    /// Why some sensors are missing.
    note: Option<&'static str>,
}

impl Temps {
    pub fn new(prefs: Prefs) -> Self {
        Temps {
            sensors: Vec::new(),
            prefs,
            show_hidden: false,
            selected: 0,
            scroll: 0,
            popup: None,
            hits: Hits::default(),
            received: false,
            note: None,
        }
    }

    pub fn set_access(&mut self, access: Access) {
        self.note = match access {
            Access::Full => None,
            Access::NeedsAdmin => Some("Run as admin for CPU and motherboard sensors"),
            Access::NoDriver => Some("Install PawnIO for CPU and motherboard sensors"),
        };
    }

    /// Takes in a new set of readings. Sensors keep their place in the list.
    pub fn update(&mut self, readings: Vec<Reading>) {
        self.received = true;
        for s in &mut self.sensors {
            s.now = None;
        }
        for r in readings {
            match self.sensors.iter_mut().find(|s| s.id == r.id) {
                Some(s) => {
                    s.now = Some(r.celsius);
                    s.min = s.min.min(r.celsius);
                    s.max = s.max.max(r.celsius);
                }
                None => self.sensors.push(Sensor {
                    id: r.id,
                    name: r.name,
                    now: Some(r.celsius),
                    min: r.celsius,
                    max: r.celsius,
                }),
            }
        }
    }

    pub fn popup_open(&self) -> bool {
        self.popup.is_some()
    }

    /// Whether the panel or its popup was last drawn at this position.
    pub fn contains(&self, at: Position) -> bool {
        self.popup.is_some() || self.hits.panel.contains(at)
    }

    fn hidden(&self, sensor: usize) -> bool {
        self.prefs.get(&self.sensors[sensor].id).hidden
    }

    fn visible(&self) -> Vec<usize> {
        (0..self.sensors.len())
            .filter(|s| self.show_hidden || !self.hidden(*s))
            .collect()
    }

    /// Rows wanted on screen, including borders and the heading.
    pub fn height(&self) -> u16 {
        self.visible().len().max(1) as u16 + 3
    }

    pub fn step(&mut self, by: isize) {
        self.selected = moved(self.selected, by, self.visible().len());
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
    }

    /// Opens the menu for the selected sensor.
    pub fn open_menu(&mut self) {
        if let Some(sensor) = self.visible().get(self.selected).copied() {
            let row = self.hits.rows.iter().find(|(_, s)| *s == sensor);
            let at = row.map_or(self.hits.panel, |(r, _)| *r);
            self.popup = Some(Popup::Menu {
                sensor,
                at: Position::new(at.x + 4, at.y + 1),
                item: 0,
            });
        }
    }

    pub fn key(&mut self, code: KeyCode) -> Result<()> {
        match &mut self.popup {
            None => {}
            Some(Popup::Menu { item, .. }) => match code {
                KeyCode::Up => *item = 0,
                KeyCode::Down => *item = 1,
                KeyCode::Enter => return self.choose(),
                KeyCode::Esc => self.popup = None,
                _ => {}
            },
            Some(Popup::Thresholds { .. }) => return self.dialog_key(code),
        }
        Ok(())
    }

    /// Carries out the highlighted menu item.
    fn choose(&mut self) -> Result<()> {
        let Some(Popup::Menu { sensor, item, .. }) = self.popup else {
            return Ok(());
        };
        self.popup = None;
        let id = &self.sensors[sensor].id;
        let mut pref = self.prefs.get(id);
        if item == 0 {
            pref.hidden = !pref.hidden;
            self.prefs.set(id, pref)
        } else {
            self.popup = Some(Popup::Thresholds {
                sensor,
                draft: pref.levels,
                field: 0,
                typing: None,
                error: None,
            });
            Ok(())
        }
    }

    fn dialog_key(&mut self, code: KeyCode) -> Result<()> {
        let Some(Popup::Thresholds {
            draft,
            field,
            typing,
            error,
            ..
        }) = &mut self.popup
        else {
            return Ok(());
        };
        *error = None;
        match (code, FIELDS[*field]) {
            (KeyCode::Esc, _) | (KeyCode::Enter, Field::Cancel) => self.popup = None,
            (KeyCode::Enter, _) => return self.save_levels(),
            (KeyCode::Up | KeyCode::BackTab, _) => self.go_to_field(-1),
            (KeyCode::Down | KeyCode::Tab, _) => self.go_to_field(1),
            (KeyCode::Char(c), Field::Limit(_)) if c.is_ascii_digit() || c == '-' => {
                let text = typing.get_or_insert_default();
                if text.len() < 4 {
                    text.push(c);
                }
            }
            (KeyCode::Backspace, Field::Limit(i)) => {
                typing
                    .get_or_insert_with(|| draft.limits[i].to_string())
                    .pop();
            }
            (KeyCode::Left | KeyCode::Right, at) => {
                let by = if code == KeyCode::Left { -1 } else { 1 };
                match at {
                    Field::Limit(i) => {
                        if self.accept_typed()
                            && let Some(Popup::Thresholds { draft, .. }) = &mut self.popup
                        {
                            draft.limits[i] = (draft.limits[i] + by as i16)
                                .clamp(*LIMIT_RANGE.start(), *LIMIT_RANGE.end());
                        }
                    }
                    Field::Color(i) => {
                        if let Some(c) = next_color(Some(draft.colors[i]), by, false) {
                            draft.colors[i] = c;
                        }
                    }
                    Field::Save | Field::Cancel => self.go_to_field(by),
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn go_to_field(&mut self, by: isize) {
        if self.accept_typed()
            && let Some(Popup::Thresholds { field, .. }) = &mut self.popup
        {
            *field = moved(*field, by, FIELDS.len());
        }
    }

    /// Moves a typed limit into the draft; false if it is not a usable number.
    fn accept_typed(&mut self) -> bool {
        let Some(Popup::Thresholds {
            draft,
            field,
            typing,
            error,
            ..
        }) = &mut self.popup
        else {
            return false;
        };
        let (Some(text), Field::Limit(i)) = (&*typing, FIELDS[*field]) else {
            return true;
        };
        match text.parse() {
            Ok(n) if LIMIT_RANGE.contains(&n) => {
                draft.limits[i] = n;
                *typing = None;
                true
            }
            _ => {
                *error = Some("Enter a number from -50 to 200");
                false
            }
        }
    }

    fn save_levels(&mut self) -> Result<()> {
        if !self.accept_typed() {
            return Ok(());
        }
        let Some(Popup::Thresholds {
            sensor,
            draft,
            error,
            ..
        }) = &mut self.popup
        else {
            return Ok(());
        };
        if draft.limits[0] >= draft.limits[1] {
            *error = Some("The first limit must be below the second");
            return Ok(());
        }
        let id = &self.sensors[*sensor].id;
        let mut pref = self.prefs.get(id);
        pref.levels = *draft;
        self.popup = None;
        self.prefs.set(id, pref)
    }

    pub fn mouse(&mut self, event: MouseEvent) -> Result<()> {
        let at = Position::new(event.column, event.row);
        let by = match event.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::Down(button) => return self.click(button, at),
            _ => return Ok(()),
        };
        if self.popup.is_none() {
            self.step(by);
        }
        Ok(())
    }

    fn click(&mut self, button: MouseButton, at: Position) -> Result<()> {
        if self.popup.is_some() && self.hits.popup.contains(at) {
            if button == MouseButton::Left
                && let Some(i) = hit(&self.hits.items, at)
            {
                return self.click_popup(i);
            }
            return Ok(());
        }
        // Clicking elsewhere closes a menu, but does not throw away edits.
        if let Some(Popup::Thresholds { .. }) = self.popup {
            return Ok(());
        }
        let menu_was_open = self.popup.take().is_some();
        if let Some(sensor) = hit(&self.hits.rows, at) {
            let row = self.visible().iter().position(|s| *s == sensor);
            self.selected = row.unwrap_or(self.selected);
            if button == MouseButton::Right {
                self.popup = Some(Popup::Menu {
                    sensor,
                    at,
                    item: 0,
                });
            }
        } else if button == MouseButton::Left && !menu_was_open && self.hits.checkbox.contains(at) {
            self.toggle_hidden();
        }
        Ok(())
    }

    fn click_popup(&mut self, i: usize) -> Result<()> {
        if let Some(Popup::Menu { item, .. }) = &mut self.popup {
            *item = i;
            return self.choose();
        }
        // Cancelling must work even with an unusable number typed in.
        if FIELDS[i] == Field::Cancel {
            self.popup = None;
            return Ok(());
        }
        if !self.accept_typed() {
            return Ok(());
        }
        if let Some(Popup::Thresholds { field, draft, .. }) = &mut self.popup {
            *field = i;
            match FIELDS[i] {
                // Wraps around, as there is only one direction to click.
                Field::Color(c) => {
                    let at = Rgb::NAMED.iter().position(|(_, n)| *n == draft.colors[c]);
                    let next = at.map_or(0, |at| (at + 1) % Rgb::NAMED.len());
                    draft.colors[c] = Rgb::NAMED[next].1;
                }
                Field::Save => return self.save_levels(),
                Field::Limit(_) | Field::Cancel => {}
            }
        }
        Ok(())
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, focused: bool) {
        let visible = self.visible();
        self.selected = self.selected.min(visible.len().saturating_sub(1));
        self.hits = Hits {
            panel: area,
            ..Hits::default()
        };

        let border = if focused {
            Style::new().fg(Color::Cyan)
        } else {
            DIM
        };
        let block = Block::bordered().title("Temperatures").border_style(border);
        let inner = block.inner(area);
        f.render_widget(block, area);

        let hidden = (0..self.sensors.len()).filter(|s| self.hidden(*s)).count();
        let mark = if self.show_hidden { 'x' } else { ' ' };
        let label = format!("[{mark}] show hidden ({hidden})");
        let width = label.len() as u16;
        if area.width > width + 16 && area.height > 0 {
            let at = Rect::new(area.right() - width - 2, area.y, width, 1);
            f.render_widget(Line::from(label), at);
            self.hits.checkbox = at;
        }

        if inner.height < 2 || inner.width == 0 {
            return;
        }
        if let Some(note) = self.note {
            let at = Rect::new(inner.x + 1, area.bottom() - 1, inner.width - 1, 1);
            f.render_widget(Line::from(note).yellow(), at);
        }
        let [head, body] = [
            Rect { height: 1, ..inner },
            Rect {
                y: inner.y + 1,
                height: inner.height - 1,
                ..inner
            },
        ];
        // Marker, then three columns of 9 on the right.
        let name_width = (inner.width as usize).saturating_sub(2 + 3 * 9).min(48);
        f.render_widget(
            Line::from(format!(
                "  {:<name_width$}{:>9}{:>9}{:>9}",
                "", "Current", "Min", "Max"
            ))
            .style(DIM),
            head,
        );
        if visible.is_empty() {
            let why = if !self.received {
                "  Reading sensors..."
            } else if hidden > 0 {
                "  All sensors are hidden"
            } else {
                "  No temperature sensors found"
            };
            f.render_widget(Line::from(why).style(DIM), body);
            return;
        }

        let rows = body.height as usize;
        // Keep the selection on screen and do not scroll past the end.
        self.scroll = self
            .scroll
            .clamp((self.selected + 1).saturating_sub(rows), self.selected)
            .min(visible.len().saturating_sub(rows));
        let below = visible.len().saturating_sub(self.scroll + rows);
        if self.scroll > 0 || below > 0 {
            let text = format!("↑ {} ↓ {below} more", self.scroll);
            let width = text.chars().count() as u16;
            if area.width > width + 4 {
                let at = Rect::new(area.right() - width - 2, area.bottom() - 1, width, 1);
                f.render_widget(Line::from(text), at);
            }
        }
        for (y, (at, sensor)) in visible
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(rows)
            .enumerate()
        {
            let area = Rect::new(body.x, body.y + y as u16, body.width, 1);
            let selected = at == self.selected;
            let line = self.row(*sensor, name_width, selected);
            let style = if focused && selected {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            f.render_widget(line.style(style), area);
            self.hits.rows.push((area, *sensor));
        }
    }

    fn row(&self, sensor: usize, name_width: usize, selected: bool) -> Line<'_> {
        let s = &self.sensors[sensor];
        let pref = self.prefs.get(&s.id);
        let value = |t: Option<f32>| {
            let Some(t) = t else {
                return Span::raw(format!("{:>9}", "--")).style(DIM);
            };
            let mut c = pref.levels.color(t);
            if pref.hidden {
                c = faded(c);
            }
            Span::raw(format!("{t:>6.0} °C")).fg(Color::Rgb(c.r, c.g, c.b))
        };
        let name: String = s.name.chars().take(name_width).collect();
        let name = Span::raw(format!(
            "{}{name:<name_width$}",
            if selected { "> " } else { "  " }
        ));
        Line::from(vec![
            if pref.hidden { name.style(DIM) } else { name },
            value(s.now),
            value(Some(s.min)),
            value(Some(s.max)),
        ])
    }

    /// Drawn last, on top of everything else.
    pub fn draw_popup(&mut self, f: &mut Frame) {
        self.hits.items.clear();
        match &self.popup {
            None => {}
            Some(Popup::Menu { sensor, at, item }) => {
                let hide = if self.hidden(*sensor) {
                    "Unhide"
                } else {
                    "Hide"
                };
                let area = place(f.area(), *at, 18, 4);
                let inner = frame(f, area, "");
                for (i, text) in [hide, "Thresholds..."].into_iter().enumerate() {
                    let line = Line::from(format!(" {text:<15}"));
                    let row = line_at(inner, i as u16);
                    f.render_widget(highlight(line, i == *item), row);
                    self.hits.items.push((row, i));
                }
                self.hits.popup = area;
            }
            Some(Popup::Thresholds {
                sensor,
                draft,
                field,
                typing,
                error,
            }) => {
                let screen = f.area();
                let centre = Position::new(
                    screen.width.saturating_sub(DIALOG.0) / 2,
                    screen.height.saturating_sub(DIALOG.1) / 2,
                );
                let area = place(screen, centre, DIALOG.0, DIALOG.1);
                let title = format!("Thresholds: {}", self.sensors[*sensor].name);
                let inner = frame(f, area, &title);

                let limit = |i: usize| match typing {
                    Some(t) if FIELDS[*field] == Field::Limit(i) => format!("{t}_"),
                    _ => draft.limits[i].to_string(),
                };
                f.render_widget(Line::from(" Below"), line_at(inner, 0));
                f.render_widget(Line::from(" Below"), line_at(inner, 1));
                let rest = format!(" {} °C and above", limit(1));
                f.render_widget(Line::from(rest), line_at(inner, 2));
                for (i, kind) in FIELDS.into_iter().enumerate() {
                    let (x, y, width, line) = match kind {
                        Field::Limit(n) => {
                            let text = format!("{:>5} °C ", limit(n));
                            (8, n, 9, Line::from(text))
                        }
                        Field::Color(n) => {
                            let c = draft.colors[n];
                            let name = Span::raw(format!(" {:<9}", color_name(c)));
                            let spans = vec![Span::raw(" "), swatch(Some(c)), name];
                            (22, n, 13, Line::from(spans))
                        }
                        Field::Save => (1, 4, 8, Line::from("[ Save ]")),
                        Field::Cancel => (11, 4, 10, Line::from("[ Cancel ]")),
                    };
                    let row = line_at(inner, y as u16);
                    let area = Rect::new(row.x + x, row.y, width, row.height).intersection(row);
                    f.render_widget(highlight(line, i == *field), area);
                    self.hits.items.push((area, i));
                }
                let note = match error {
                    Some(e) => Line::from(format!(" {e}")).red(),
                    None => Line::from(" ↑↓ field  ←→ change  0-9 type  Enter save").style(DIM),
                };
                f.render_widget(note, line_at(inner, 6));
                self.hits.popup = area;
            }
        }
    }
}

/// Halfway to grey, but still recognisable.
fn faded(c: Rgb) -> Rgb {
    let mix = |v: u8| ((u16::from(v) + 2 * 80) / 3) as u8;
    Rgb::new(mix(c.r), mix(c.g), mix(c.b))
}

fn highlight(line: Line<'_>, on: bool) -> Line<'_> {
    if on { line.reversed() } else { line }
}

/// A rectangle near `at` that stays inside the screen.
fn place(screen: Rect, at: Position, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(screen.width), height.min(screen.height));
    Rect {
        x: at.x.min(screen.width - width),
        y: at.y.min(screen.height - height),
        width,
        height,
    }
}

fn frame(f: &mut Frame, area: Rect, title: &str) -> Rect {
    let block = Block::bordered()
        .title(title)
        .border_style(Style::new().fg(Color::Cyan));
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new("").block(block), area);
    inner
}

/// One line inside `area`; empty if it does not fit.
fn line_at(area: Rect, line: u16) -> Rect {
    Rect {
        y: area.y + line,
        height: 1,
        ..area
    }
    .intersection(area)
}
