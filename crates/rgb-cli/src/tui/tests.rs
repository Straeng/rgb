use super::*;
use ratatui::{Terminal, backend::TestBackend};
use rgb_core::Device;
use std::{cell::RefCell, rc::Rc};

type Log = Rc<RefCell<Vec<(String, Lighting, bool)>>>;

struct Fake {
    name: &'static str,
    effects: &'static [Effect],
    lighting: RefCell<Lighting>,
    log: Log,
    fail: bool,
}

impl Device for Fake {
    fn id(&self) -> &str {
        self.name
    }
    fn name(&self) -> &str {
        self.name
    }
    fn effects(&self) -> &'static [Effect] {
        self.effects
    }
    fn zones(&self) -> Result<Vec<Zone>> {
        let lighting = *self.lighting.borrow();
        Ok(["a", "b"]
            .map(|id| Zone {
                id,
                state: lighting.effect.name().into(),
                lighting: Some(lighting),
                effects: if id == "a" {
                    self.effects
                } else {
                    &[Effect::Static]
                },
            })
            .into())
    }
    fn apply(&self, changes: &[(&str, Lighting)], save: bool) -> Result<()> {
        if self.fail {
            return Err(Error::Unsupported("broken".into()));
        }
        for (zone, l) in changes {
            let target = format!("{}/{zone}", self.name);
            self.log.borrow_mut().push((target, *l, save));
            *self.lighting.borrow_mut() = *l;
        }
        Ok(())
    }
    fn snapshot(&self) -> Result<Vec<u8>> {
        unimplemented!()
    }
    fn restore(&self, _: &[u8]) -> Result<()> {
        unimplemented!()
    }
}

fn module(name: &'static str, effects: &'static [Effect], log: &Log, fail: bool) -> Module {
    Module {
        name,
        error: None,
        devices: vec![Box::new(Fake {
            name,
            effects,
            fail,
            lighting: RefCell::new(Lighting::solid(Rgb::new(255, 0, 0))),
            log: log.clone(),
        })],
    }
}

/// Two devices: "one" can do everything, "two" lacks fire.
fn app(fail_first: bool) -> (App, Log) {
    let log = Log::default();
    let two: &[Effect] = &[Effect::Static, Effect::Breathing];
    let modules = vec![
        module("one", Effect::ALL, &log, fail_first),
        module("two", two, &log, false),
    ];
    (App::new(modules, Prefs::default()), log)
}

fn press(app: &mut App, keys: &[KeyCode]) {
    for k in keys {
        app.key(KeyEvent::from(*k));
    }
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, &[KeyCode::Char(c)]);
    }
}

fn targets(log: &Log) -> Vec<String> {
    log.borrow().iter().map(|(t, ..)| t.clone()).collect()
}

fn screen(app: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    t.backend().to_string()
}

use KeyCode::{Down, Enter, Esc, Right, Tab};

#[test]
fn all_applies_to_every_device_without_saving() {
    let (mut app, log) = app(false);
    press(&mut app, &[Tab, Down, Enter]);
    assert_eq!(targets(&log), ["one/a", "one/b", "two/a", "two/b"]);
    assert!(
        log.borrow()
            .iter()
            .all(|(_, l, save)| l.effect == Effect::Breathing && !save)
    );
}

#[test]
fn single_device_and_single_zone_can_be_targeted() {
    let (mut app, log) = app(false);
    press(&mut app, &[Down, Enter]);
    assert_eq!(targets(&log), ["one/a", "one/b"]);
    log.borrow_mut().clear();
    press(&mut app, &[Down, Down, Enter]);
    assert_eq!(targets(&log), ["one/b"]);
}

#[test]
fn only_effects_supported_by_the_whole_selection_are_offered() {
    let (mut app, _) = app(false);
    assert_eq!(app.effects(), [Effect::Static, Effect::Breathing]);
    press(&mut app, &[Down]);
    assert_eq!(app.effects(), Effect::ALL);
    press(&mut app, &[Down, Down]);
    assert_eq!(app.effects(), [Effect::Static]);
}

#[test]
fn colors_can_be_typed_or_stepped() {
    let (mut app, log) = app(false);
    typed(&mut app, "cnope");
    press(&mut app, &[Enter]);
    assert!(app.status.is_err() && app.input.is_some());
    press(&mut app, &[Esc]);
    assert!(!app.quit, "Esc only leaves the text field");
    typed(&mut app, "c0a0b0c");
    press(&mut app, &[Enter, Enter]);
    assert_eq!(log.borrow()[0].1.color, Some(Rgb::new(10, 11, 12)));
    press(&mut app, &[Right, Right]);
    assert_eq!(app.edit.color, Some(Rgb::new(255, 100, 0)));
}

#[test]
fn one_failing_device_does_not_stop_the_others() {
    let (mut app, log) = app(true);
    press(&mut app, &[Enter]);
    assert_eq!(targets(&log), ["two/a", "two/b"]);
    assert!(app.status.as_ref().unwrap_err().contains("one: broken"));
}

#[test]
fn inactive_modules_are_shown_and_do_nothing() {
    let missing = Module {
        name: "gone",
        devices: Vec::new(),
        error: None,
    };
    let mut app = App::new(vec![missing], Prefs::default());
    assert!(screen(&mut app, 90, 20).contains("gone  inactive: no hardware found"));
    press(&mut app, &[Enter, Down, Tab, Down, Enter, Tab, Right]);
    assert!(app.status.is_err());
}

#[test]
fn draws_at_any_size() {
    let (mut app, _) = app(false);
    let text = screen(&mut app, 100, 24);
    for want in [
        "All modules (synchronized)",
        "one · active",
        "breathing",
        "Brightness",
    ] {
        assert!(text.contains(want), "missing {want}:\n{text}");
    }
    typed(&mut app, "c");
    for (w, h) in [(1, 1), (10, 5), (40, 10), (300, 80)] {
        screen(&mut app, w, h);
    }
}

fn reading(id: &str, celsius: f32) -> rgb_sensors::Reading {
    rgb_sensors::Reading {
        id: id.into(),
        name: format!("{id} sensor"),
        celsius,
    }
}

/// An app showing "cpu" (30, then 70 degrees) and "disk" (50 degrees).
fn app_with_temps() -> App {
    let (mut app, _) = app(false);
    app.temps
        .update(vec![reading("cpu", 30.0), reading("disk", 50.0)]);
    app.temps
        .update(vec![reading("cpu", 70.0), reading("disk", 50.0)]);
    app
}

fn draw(app: &mut App) -> ratatui::buffer::Buffer {
    let mut t = Terminal::new(TestBackend::new(100, 30)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    t.backend().buffer().clone()
}

/// Where `text` is on screen.
fn find(app: &mut App, text: &str) -> Option<(u16, u16)> {
    let buf = draw(app);
    (0..buf.area.height).find_map(|y| {
        let cells: Vec<_> = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        let x = (0..cells.len()).find(|x| cells[*x..].concat().starts_with(text))?;
        Some((x as u16, y))
    })
}

fn click(app: &mut App, button: MouseButton, text: &str) {
    let (column, row) = find(app, text).unwrap_or_else(|| panic!("{text} is not on screen"));
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(button),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn color_of(app: &mut App, text: &str) -> Color {
    let at = find(app, text).unwrap_or_else(|| panic!("{text} is not on screen"));
    draw(app)[at].fg
}

use ratatui::crossterm::event::MouseButton::{self, Left, Right as RightButton};

#[test]
fn temperatures_show_current_min_and_max_in_their_level_colour() {
    let mut app = app_with_temps();
    assert!(find(&mut app, "70 °C    30 °C    70 °C").is_some());
    assert_eq!(color_of(&mut app, "70 °C    30"), Color::Rgb(255, 0, 0));
    assert_eq!(color_of(&mut app, "30 °C"), Color::Rgb(0, 255, 0));
    assert_eq!(color_of(&mut app, "50 °C"), Color::Rgb(255, 255, 0));
    // A sensor that stops answering keeps its place and extremes.
    app.temps.update(vec![reading("disk", 51.0)]);
    assert!(find(&mut app, "--    30 °C    70 °C").is_some());
}

#[test]
fn right_click_hides_and_the_checkbox_brings_back() {
    let mut app = app_with_temps();
    click(&mut app, RightButton, "cpu sensor");
    click(&mut app, Left, "Hide");
    assert!(find(&mut app, "cpu sensor").is_none());
    assert!(find(&mut app, "disk sensor").is_some());

    click(&mut app, Left, "[ ] show hidden (1)");
    assert_eq!(color_of(&mut app, "cpu sensor"), Color::DarkGray);
    assert_ne!(color_of(&mut app, "70 °C"), Color::Rgb(255, 0, 0));
    assert_eq!(color_of(&mut app, "disk sensor"), Color::Reset);

    click(&mut app, RightButton, "cpu sensor");
    click(&mut app, Left, "Unhide");
    click(&mut app, Left, "[x] show hidden (0)");
    assert_eq!(color_of(&mut app, "cpu sensor"), Color::Reset);
}

#[test]
fn thresholds_are_set_per_sensor() {
    let mut app = app_with_temps();
    click(&mut app, RightButton, "cpu sensor");
    click(&mut app, Left, "Thresholds...");
    // First limit 20, its colour unchanged, second limit 80 in orange.
    typed(&mut app, "20");
    press(&mut app, &[Down, Down]);
    typed(&mut app, "80");
    press(&mut app, &[Down, KeyCode::Left, Enter]);
    assert!(!app.temps.popup_open());
    let orange = Color::Rgb(255, 100, 0);
    assert_eq!(color_of(&mut app, "70 °C    30"), orange);
    assert_eq!(color_of(&mut app, "30 °C"), orange);
    assert_eq!(color_of(&mut app, "50 °C"), Color::Rgb(255, 255, 0));
}

#[test]
fn bad_thresholds_are_refused_and_can_be_cancelled() {
    let mut app = app_with_temps();
    click(&mut app, RightButton, "cpu sensor");
    click(&mut app, Left, "Thresholds...");
    typed(&mut app, "-");
    press(&mut app, &[Enter]);
    assert!(find(&mut app, "Enter a number from -50 to 200").is_some());
    press(&mut app, &[KeyCode::Backspace]);
    typed(&mut app, "90");
    press(&mut app, &[Enter]);
    assert!(find(&mut app, "The first limit must be below").is_some());
    click(&mut app, Left, "[ Cancel ]");
    assert!(!app.temps.popup_open() && !app.quit);
    assert_eq!(color_of(&mut app, "30 °C"), Color::Rgb(0, 255, 0));
}

#[test]
fn temperatures_work_from_the_keyboard() {
    let mut app = app_with_temps();
    draw(&mut app);
    press(&mut app, &[Tab, Tab, Tab, Down, Enter, Enter]);
    assert!(find(&mut app, "disk sensor").is_none());
    press(&mut app, &[KeyCode::Char('h')]);
    assert!(find(&mut app, "disk sensor").is_some());
    press(&mut app, &[Enter, Esc]);
    assert!(!app.temps.popup_open() && !app.quit);
}

#[test]
fn temperature_popups_draw_at_any_size() {
    for item in 0..2 {
        let mut app = app_with_temps();
        draw(&mut app);
        press(&mut app, &[Tab, Tab, Tab, Enter]);
        for (w, h) in [(1, 1), (10, 5), (40, 10), (300, 80)] {
            screen(&mut app, w, h);
        }
        if item == 1 {
            press(&mut app, &[Down, Enter]);
            assert!(app.temps.popup_open());
            for (w, h) in [(1, 1), (10, 5), (40, 10), (300, 80)] {
                screen(&mut app, w, h);
            }
        }
    }
}

#[test]
fn a_long_list_scrolls_to_the_selection() {
    let (mut app, _) = app(false);
    let many = (0..40)
        .map(|i| reading(&format!("s{i:02}"), 40.0))
        .collect();
    app.temps.update(many);
    app.pane = Pane::Temps;
    assert!(find(&mut app, "s39").is_none());
    assert!(find(&mut app, "↑ 0 ↓ 31 more").is_some());
    press(&mut app, &[Down; 39]);
    assert!(find(&mut app, "> s39").is_some() && find(&mut app, "s00").is_none());
}

#[test]
fn missing_sensors_are_explained_only_when_something_can_be_done() {
    use rgb_sensors::Access;
    let mut app = app_with_temps();
    app.temps.set_access(Access::NeedsAdmin);
    assert!(find(&mut app, "Run as admin for CPU").is_some());
    app.temps.set_access(Access::NoDriver);
    assert!(find(&mut app, "Install PawnIO for CPU").is_some());
    app.temps.set_access(Access::Full);
    assert!(find(&mut app, "for CPU and motherboard").is_none());
}

#[test]
fn usage_shows_bars_at_the_top_and_keeps_min_and_max() {
    use rgb_sensors::{Memory, Usage};
    let gb = |n: u64| n << 30;
    let usage = |cpu, used| Usage {
        cpu_mhz: None,
        received: None,
        sent: None,
        cpu: Some(cpu),
        gpu: None,
        ram: Some(Memory {
            used: gb(used),
            total: gb(32),
        }),
        vram: None,
    };
    let (mut app, _) = app(false);
    for u in [usage(50.0, 8), usage(5.0, 24), usage(100.0, 16)] {
        app.usage.update(u);
    }
    let text = screen(&mut app, 140, 30);
    for want in [
        "100%",
        "min   5%  max 100%",
        "16.0/32.0 GB",
        "min  25%  max  75%",
    ] {
        assert!(text.contains(want), "missing {want}:\n{text}");
    }
    // GPU and VRAM could not be read.
    assert_eq!(text.matches("--").count(), 2);
    let row = |app: &mut App, text| find(app, text).unwrap().1;
    assert!(row(&mut app, "CPU") < row(&mut app, "All modules"));

    // Stacked on a narrow screen, left out on a very low one.
    assert!(screen(&mut app, 80, 24).contains("max  75%"));
    assert!(!screen(&mut app, 80, 18).contains("Usage"));
}
