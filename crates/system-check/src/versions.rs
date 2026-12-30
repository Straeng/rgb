//! The versions page: firmware and drivers, and where newer ones are published.
//! Nothing is looked up online, so no claim is made about what is newest.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use crate::console::State;
use crate::windows::Version;

/// Where to look for a newer one.
pub fn source(version: &Version) -> &'static str {
    let name = version.name.to_ascii_lowercase();
    match version.kind.as_str() {
        "BIOS" => "The board maker's support page for this model.",
        "Microcode" => "Comes with BIOS and Windows updates.",
        "Windows" => "Settings, Windows Update.",
        "Drive firmware" if name.contains("kingston") => {
            "Kingston SSD Manager: https://www.kingston.com/support. Back up first."
        }
        "Drive firmware" => "The drive maker's own tool. Back up first.",
        _ if name.contains("nvidia") => "https://www.nvidia.com/drivers",
        _ if name.contains("amd") || name.contains("radeon") => "https://www.amd.com/support",
        _ => "The board maker's support page, or Windows Update.",
    }
}

pub fn draw(f: &mut Frame, area: Rect, state: &State) {
    let [list, detail] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(5)]).areas(area);
    let versions = state.settings.as_ref().map_or(&[][..], |s| &s.versions);
    let items = versions.iter().map(|v| {
        let name: String = v.name.chars().take(48).collect();
        ListItem::new(format!(
            "{:<15} {name:<48} {:<16} {}",
            v.kind, v.version, v.date
        ))
    });
    let title = if state.settings.is_some() {
        "Versions"
    } else {
        "Versions (reading...)"
    };
    let widget = List::new(items)
        .block(Block::bordered().title(title))
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut selected = ListState::default().with_selected(Some(state.selected));
    f.render_stateful_widget(widget, list, &mut selected);
    state.rows(list, selected.offset(), versions.len(), |_| 1);

    let mut text = Vec::new();
    if let Some(version) = versions.get(state.selected) {
        text.push(Line::from(format!("{}  {}", version.name, version.version)));
        text.push(Line::from(format!("Newer ones: {}", source(version))).dim());
    }
    let full = Paragraph::new(text)
        .wrap(Wrap { trim: true })
        .block(Block::bordered().title("Where to look"));
    f.render_widget(full, detail);
}
