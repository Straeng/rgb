//! The usage panel: bars for processor, graphics card and memory.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;
use rgb_sensors::{Memory, Usage};

use super::DIM;

/// From this width on, the four bars are placed two by two.
const WIDE: u16 = 100;
const BAR_STYLE: Style = Style::new().fg(Color::Cyan).bg(Color::DarkGray);
/// Bars shorter than this make way for the text beside them.
const MIN_BAR: usize = 12;

struct Gauge {
    name: &'static str,
    now: Option<f32>,
    /// Lowest and highest percentage since the program started.
    range: Option<(f32, f32)>,
    memory: Option<Memory>,
}

impl Gauge {
    fn set(&mut self, percent: Option<f32>) {
        self.now = percent;
        if let Some(p) = percent {
            let (min, max) = self.range.unwrap_or((p, p));
            self.range = Some((min.min(p), max.max(p)));
        }
    }

    fn set_memory(&mut self, memory: Option<Memory>) {
        self.memory = memory;
        self.set(
            memory
                .filter(|m| m.total > 0)
                .map(|m| (m.used as f64 / m.total as f64 * 100.0) as f32),
        );
    }

    fn line(&self, width: usize) -> Line<'static> {
        let now = self.now.map_or("  --".into(), |p| format!("{p:>3.0}%"));
        let range = self.range.map_or(String::new(), |(min, max)| {
            format!("  min {min:>3.0}%  max {max:>3.0}%")
        });
        let mut size = self.memory.map_or(String::new(), |m| {
            const GB: f64 = (1u64 << 30) as f64;
            format!("{:.1}/{:.1} GB", m.used as f64 / GB, m.total as f64 / GB)
        });
        // Name, percentage and range, then the size if there is room.
        let fixed = 6 + 5 + 20;
        let mut bar = width.saturating_sub(fixed + 15);
        if bar < MIN_BAR {
            bar = width.saturating_sub(fixed);
            size.clear();
        } else {
            size = format!("{size:>15}");
        }
        Line::from(vec![
            Span::raw(format!("{:<6}", self.name)),
            Span::raw(filled(self.now.unwrap_or(0.0), bar)).style(BAR_STYLE),
            Span::raw(format!(" {now}")).bold(),
            Span::raw(size),
            Span::raw(range).style(DIM),
        ])
    }
}

/// A bar `width` cells long, drawn in steps of an eighth of a cell.
fn filled(percent: f32, width: usize) -> String {
    const PARTS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let eighths = (percent.clamp(0.0, 100.0) / 100.0 * (width * 8) as f32).round() as usize;
    (0..width)
        .map(|cell| match eighths.saturating_sub(cell * 8) {
            part @ 0..8 => PARTS[part],
            _ => '█',
        })
        .collect()
}

pub struct UsagePanel([Gauge; 4]);

impl UsagePanel {
    pub fn new() -> Self {
        UsagePanel(["CPU", "GPU", "RAM", "VRAM"].map(|name| Gauge {
            name,
            now: None,
            range: None,
            memory: None,
        }))
    }

    pub fn update(&mut self, usage: Usage) {
        let [cpu, gpu, ram, vram] = &mut self.0;
        cpu.set(usage.cpu);
        gpu.set(usage.gpu);
        ram.set_memory(usage.ram);
        vram.set_memory(usage.vram);
    }

    /// Rows wanted on a screen of this width.
    pub fn height(width: u16) -> u16 {
        if width >= WIDE { 4 } else { 6 }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect) {
        let block = Block::bordered().title("Usage").border_style(DIM);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let columns = if area.width >= WIDE { 2 } else { 1 };
        let gap = 3 * (columns - 1);
        let width = inner.width.saturating_sub(gap) / columns;
        for (i, gauge) in (0u16..).zip(&self.0) {
            let at = Rect {
                x: inner.x + (i % columns) * (width + gap),
                y: inner.y + i / columns,
                width,
                height: 1,
            };
            f.render_widget(gauge.line(width as usize), at.intersection(inner));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_fill_in_proportion() {
        assert_eq!(filled(0.0, 4), "    ");
        assert_eq!(filled(50.0, 4), "██  ");
        assert_eq!(filled(100.0, 4), "████");
        assert_eq!(filled(150.0, 2), "██");
        assert_eq!(filled(37.5, 1), "▍");
        assert_eq!(filled(50.0, 0), "");
    }
}
