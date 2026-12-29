use std::cell::RefCell;

use rgb_core::Rgb;

use super::*;

/// A board with 3 LEDs of its own on two channels, and 2 addressable headers.
#[derive(Default)]
struct Fake {
    sent: RefCell<Vec<Report>>,
}

impl Port for Fake {
    fn send(&self, report: &Report) -> Result<()> {
        self.sent.borrow_mut().push(*report);
        Ok(())
    }

    fn drain(&self) -> Result<()> {
        Ok(())
    }

    fn receive(&self) -> Result<Option<Report>> {
        let sent = self.sent.borrow();
        let last = sent.last().unwrap();
        let mut reply = protocol::message(0, &[]);
        match last[1] {
            0x82 => {
                reply[1] = 0x02;
                reply[2..6].copy_from_slice(b"TEST");
            }
            0xB0 => {
                reply[1] = 0x30;
                reply[4 + 0x02] = 2;
                reply[4 + 0x1B] = 3;
            }
            0xB1 => {
                let channel = sent[sent.len() - 2][2];
                reply[1] = 0x31;
                reply[2] = channel;
                reply[3] = [0x10, 0x10, 0x20, 0x21, 0][usize::from(channel)];
            }
            _ => return Ok(None),
        }
        Ok(Some(reply))
    }
}

fn board() -> Motherboard<Fake> {
    let board = Motherboard::open(Fake::default(), "PRIME Z690-A").unwrap();
    board.port.port().sent.borrow_mut().clear();
    board
}

#[test]
fn opening_changes_nothing() {
    let board = Motherboard::open(Fake::default(), "PRIME Z690-A").unwrap();
    for report in board.port.port().sent.borrow().iter() {
        assert!([0x82, 0xB0, 0x31, 0xB1].contains(&report[1]));
    }
    let ids: Vec<_> = board.zones().unwrap().iter().map(|z| z.id).collect();
    assert_eq!(ids, ["onboard", "argb1", "argb2"]);
}

#[test]
fn sets_only_the_leds_of_the_chosen_zone() {
    let board = board();
    let red = Lighting::solid(Rgb::new(200, 0, 0));
    let half = Lighting {
        brightness: 50,
        ..red
    };
    board.apply(&[("argb2", half)], false).unwrap();
    let sent = board.port.port().sent.borrow();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[1][..6], [0xEC, 0x35, 3, 0, 0, 1]);
    // LED 4: after the three on the board and the first header.
    assert_eq!(sent[2][..4], [0xEC, 0x36, 0, 1 << 4]);
    assert_eq!(sent[2][5 + 3 * 4..8 + 3 * 4], [100, 0, 0]);
    assert_eq!(sent[2].iter().skip(5).filter(|b| **b != 0).count(), 1);
}

#[test]
fn tells_every_board_channel_the_effect() {
    let board = board();
    let red = Lighting::solid(Rgb::new(255, 0, 0));
    board.apply(&[("onboard", red)], false).unwrap();
    let sent = board.port.port().sent.borrow();
    let told: Vec<_> = sent.iter().filter(|r| r[1] == 0x35).map(|r| r[2]).collect();
    assert_eq!(told, [0, 1]);
}

#[test]
fn saves_only_when_asked() {
    let board = board();
    let red = Lighting::solid(Rgb::new(255, 0, 0));
    board.apply(&[("onboard", red)], false).unwrap();
    assert!(board.port.port().sent.borrow().iter().all(|r| r[1] != 0x3F));
    board.apply(&[("onboard", red)], true).unwrap();
    assert_eq!(board.port.port().sent.borrow().last(), Some(&protocol::commit()));
}

#[test]
fn an_unsupported_effect_sends_nothing() {
    let board = board();
    let fire = Lighting {
        effect: Effect::Fire,
        ..Lighting::solid(Rgb::BLACK)
    };
    let ok = Lighting::solid(Rgb::BLACK);
    assert!(board.apply(&[("onboard", ok), ("argb1", fire)], true).is_err());
    assert!(board.port.port().sent.borrow().is_empty());
}

#[test]
fn dangerous_commands_are_refused() {
    let board = board();
    let channels = board.channels.clone();
    let red = Lighting::solid(Rgb::new(255, 0, 0));
    let good = protocol::set(&channels[0], &red).unwrap();

    let mut shutdown = good[0];
    shutdown[4] = 1;
    let mut unknown_mode = good[0];
    unknown_mode[5] = 0xFF;
    let mut absent_leds = good[2];
    absent_leds[2] = 0x80;
    let bad = [
        protocol::message(0x99, &[]),
        protocol::message(0x52, &[0x53, 0x01]),
        protocol::commit(),
        shutdown,
        unknown_mode,
        absent_leds,
    ];
    for report in bad {
        // A harmless message in the same batch is held back too.
        assert!(board.port.change(&[good[0], report], &channels, false).is_err());
        assert!(board.port.ask(&report).is_err());
    }
    assert!(board.port.port().sent.borrow().is_empty());
}

#[test]
fn only_verified_boards_are_opened() {
    let host = |vendor: &str, board: &str| Host {
        board_vendor: vendor.into(),
        board: board.into(),
    };
    assert!(check(&host("ASUSTeK COMPUTER INC.", "PRIME Z690-A")).is_ok());
    assert!(check(&host("ASUSTeK COMPUTER INC.", "PRIME Z790-A")).is_err());
    assert!(check(&host("Other", "PRIME Z690-A")).is_err());
}
