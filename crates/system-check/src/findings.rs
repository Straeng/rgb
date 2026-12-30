//! The checks page: every finding under its heading, wrapped to fit.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState};

use crate::checks::Level;
use crate::console::{Click, State};

/// Width of the mark in front of each finding.
const MARK: usize = 8;

/// Breaks text between words into lines of at most `width` characters. A longer
/// word gets a line of its own.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.into()),
        }
    }
    lines
}

pub fn draw(f: &mut Frame, area: Rect, state: &State) {
    let width = usize::from(area.width).saturating_sub(2 + MARK).max(1);
    let mut items = Vec::new();
    let mut section = "";
    // Headings are rows of their own, so the list position differs from the
    // number of the finding.
    let mut selected = None;
    // For each row of the list: its height, and the finding it is if any.
    let mut rows = Vec::new();
    for (n, (name, finding)) in state.findings().enumerate() {
        if name != section {
            section = name;
            items.push(ListItem::new(Line::from(name).bold()));
            rows.push((1, None));
        }
        if n == state.selected {
            selected = Some(items.len());
        }
        let lines: Vec<_> = wrap(&finding.text, width)
            .into_iter()
            .enumerate()
            .map(|(row, text)| {
                let mark = match (row, &finding.level) {
                    (0, Level::Ok) => "ok      ".green(),
                    (0, Level::Look) => "▲ LOOK  ".yellow(),
                    _ => Span::raw(" ".repeat(MARK)),
                };
                Line::from(vec![mark, text.into()])
            })
            .collect();
        rows.push((lines.len() as u16, Some(n)));
        items.push(ListItem::new(lines));
    }
    let title = if state.settings.is_some() {
        "Checks"
    } else {
        "Checks (reading...)"
    };
    let widget = List::new(items)
        .block(Block::bordered().title(title))
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut position = ListState::default().with_selected(selected);
    f.render_stateful_widget(widget, area, &mut position);
    let mut y = area.y + 1;
    for (height, finding) in rows.into_iter().skip(position.offset()) {
        if let Some(n) = finding {
            let row = Rect::new(area.x, y, area.width, height).intersection(area);
            state.target(row, Click::Row(n));
        }
        y += height;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_between_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a abcdefgh b", 4), ["a", "abcdefgh", "b"]);
        assert!(wrap("", 10).is_empty());
    }
}
