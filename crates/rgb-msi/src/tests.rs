use super::*;
use rgb_core::{Effect, Rgb};
use std::cell::RefCell;

/// State read from a real MS-7D30: "fire" everywhere, JRGB1 and JPIPE1
/// following the onboard zone.
const CAPTURED: &str = "\
5205FF000028FF0000800005FF000028\
FF0000800001FF00002AFF0000800026\
C800002AFF640000006426C800002AFF\
640000006426C800002AFF640002280A\
01FF000028006400800026C80000AAFF\
6400110001FF00002800FF00800001FF\
00002800FF00800001FF00002800FF00\
800001FF00002800FF00800000000000\
28000000800001FF00002AFF00008000\
01FF00002800FF00800501FF00002800\
FF00800501FF00002800FF00800501FF\
00002800FF00800500";

fn captured() -> Vec<u8> {
    (0..CAPTURED.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&CAPTURED[i..i + 2], 16).unwrap())
        .collect()
}

struct Fake {
    state: RefCell<Packet>,
    writes: RefCell<Vec<Vec<u8>>>,
}

impl Port for Fake {
    fn read(&self) -> Result<Packet> {
        Ok(self.state.borrow().clone())
    }
    fn write(&self, packet: &Packet) -> Result<()> {
        self.writes.borrow_mut().push(packet.bytes().to_vec());
        *self.state.borrow_mut() = Packet::parse(packet.bytes())?;
        Ok(())
    }
}

fn board() -> Motherboard<Fake> {
    Motherboard {
        board: &BOARDS[0],
        port: Fake {
            state: RefCell::new(Packet::parse(&captured()).unwrap()),
            writes: RefCell::default(),
        },
    }
}

fn state(b: &Motherboard<Fake>, id: &str) -> String {
    b.zones()
        .unwrap()
        .into_iter()
        .find(|z| z.id == id)
        .unwrap()
        .state
}

/// Indices that differ between the captured state and the board's state.
fn changed(b: &Motherboard<Fake>) -> Vec<usize> {
    let (old, new) = (captured(), b.snapshot().unwrap());
    (0..LEN).filter(|i| old[*i] != new[*i]).collect()
}

const RED: Lighting = Lighting {
    effect: Effect::Static,
    color: Some(Rgb::new(255, 0, 0)),
    color2: None,
    speed: rgb_core::Speed::Medium,
    brightness: 100,
};

#[test]
fn decodes_captured_state() {
    let b = board();
    assert_eq!(captured().len(), LEN);
    assert_eq!(state(&b, "jrainbow1"), "fire, built-in colours, 100%");
    assert_eq!(state(&b, "jrgb1"), "follows onboard");
    assert_eq!(state(&b, "jpipe1"), "follows onboard");
}

#[test]
fn changes_only_the_requested_zone() {
    let b = board();
    b.apply(&[("jrainbow2", RED)], false).unwrap();
    assert_eq!(state(&b, "jrainbow2"), "static, #ff0000, 100%");
    assert!(
        changed(&b).iter().all(|i| (42..=50).contains(i)),
        "{:?}",
        changed(&b)
    );
}

#[test]
fn save_flag_is_set_only_on_request_and_only_on_the_final_write() {
    let b = board();
    b.apply(&[("jrainbow1", RED)], false).unwrap();
    assert!(b.port.writes.borrow().iter().all(|w| w[LEN - 1] == 0));
    b.port.writes.borrow_mut().clear();
    b.apply(&[("jrainbow1", RED)], true).unwrap();
    let flags: Vec<u8> = b.port.writes.borrow().iter().map(|w| w[LEN - 1]).collect();
    assert_eq!(flags, [0, 1]);
}

#[test]
fn setting_a_following_zone_detaches_it() {
    let b = board();
    b.apply(&[("jrgb1", RED)], false).unwrap();
    assert_eq!(state(&b, "jrgb1"), "static, #ff0000, 100%");
    assert_eq!(state(&b, "jpipe1"), "follows onboard");
}

#[test]
fn animations_on_basic_zones_need_onboard() {
    let b = board();
    let wave = Lighting {
        effect: Effect::RainbowWave,
        color: None,
        ..RED
    };
    assert!(b.apply(&[("jrgb1", wave)], false).is_err());
    assert!(
        b.port.writes.borrow().is_empty(),
        "a rejected request must not write"
    );
    b.apply(&[("jrgb1", wave), ("onboard", wave)], false)
        .unwrap();
    assert_eq!(state(&b, "jrgb1"), "follows onboard");
}

#[test]
fn restore_round_trips_and_rejects_garbage() {
    let b = board();
    let before = b.snapshot().unwrap();
    let all: Vec<_> = ZONES_7D30.iter().map(|z| (z.id, RED)).collect();
    b.apply(&all, false).unwrap();
    assert!(
        b.zones()
            .unwrap()
            .iter()
            .all(|z| z.state == "static, #ff0000, 100%")
    );
    let mut saved = before.clone();
    saved[LEN - 1] = 1;
    b.restore(&saved).unwrap();
    assert_eq!(b.snapshot().unwrap(), before);
    assert!(b.port.writes.borrow().iter().all(|w| w[LEN - 1] == 0));
    assert!(b.restore(&before[1..]).is_err());
    assert!(b.restore(&[0; LEN]).is_err());
}

#[test]
fn reported_lighting_matches_what_was_set() {
    let b = board();
    let want = Lighting {
        effect: Effect::Breathing,
        color2: Some(Rgb::new(0, 0, 255)),
        speed: rgb_core::Speed::Low,
        brightness: 30,
        ..RED
    };
    b.apply(&[("jrainbow1", want), ("jrgb1", want)], false)
        .unwrap();
    for id in ["jrainbow1", "jrgb1"] {
        let zone = b.zones().unwrap().into_iter().find(|z| z.id == id).unwrap();
        assert_eq!(zone.lighting, Some(want));
        assert!(zone.effects.contains(&Effect::Breathing));
    }
}
