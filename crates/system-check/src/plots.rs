//! Line plots: the plots page, and the curves other pages use.

use std::ops::Range;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::Line;
use ratatui::widgets::{Axis, Block, Chart, Dataset, GraphType, Paragraph};

use crate::history::{FANS, History, LOADS, NAMES, TEMPERATURES};

const COLORS: [Color; 7] = [
    Color::Red,
    Color::Cyan,
    Color::Yellow,
    Color::Green,
    Color::Magenta,
    Color::Blue,
    Color::White,
];

/// The lowest and highest value of the axis: round steps around the readings,
/// so that small changes can be seen.
pub fn bounds(values: impl Iterator<Item = f64>, step: f64) -> [f64; 2] {
    let (low, high) = values.fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
    if low > high {
        return [0.0, step];
    }
    let low = (low / step).floor() * step;
    // At least two steps, or a steady value would jump about with every degree.
    let high = ((high / step).floor() + 1.0) * step;
    [low, high.max(low + 2.0 * step)]
}

/// One value for each column, oldest first, read off the straight lines between
/// the readings.
fn columns(points: &[(f64, f64)], width: u16, (span, gap): (f64, f64)) -> Vec<Option<f64>> {
    let last = f64::from(width.saturating_sub(1).max(1));
    (0..width)
        .map(|x| {
            let at = span * (f64::from(x) / last - 1.0);
            let after = points.iter().position(|(t, _)| *t >= at)?;
            let (t1, v1) = points[after];
            if t1 == at {
                return Some(v1);
            }
            let (t0, v0) = points[after.checked_sub(1)?];
            (t1 - t0 <= gap).then(|| v0 + (v1 - v0) * (at - t0) / (t1 - t0))
        })
        .collect()
}

/// Draws a line with box characters, which every console font has.
fn trace(
    buffer: &mut Buffer,
    area: Rect,
    points: &[(f64, f64)],
    [low, high]: [f64; 2],
    color: Color,
    time: (f64, f64),
) {
    if area.is_empty() {
        return;
    }
    let row = |value: f64| {
        let share = ((value - low) / (high - low)).clamp(0.0, 1.0);
        area.bottom() - 1 - (share * f64::from(area.height - 1)).round() as u16
    };
    let mut put = |x, y, symbol| {
        buffer[(x, y)].set_symbol(symbol).set_fg(color);
    };
    let mut before: Option<u16> = None;
    for (x, value) in (area.left()..).zip(columns(points, area.width, time)) {
        let now = value.map(row);
        match (before, now) {
            (Some(from), Some(to)) if from != to => {
                // Rows count downwards, so a smaller one is a rise.
                let rise = to < from;
                put(x, from, if rise { "┘" } else { "┐" });
                put(x, to, if rise { "┌" } else { "└" });
                for y in from.min(to) + 1..from.max(to) {
                    put(x, y, "│");
                }
            }
            (_, Some(to)) => put(x, to, "─"),
            (_, None) => {}
        }
        before = now;
    }
}

/// The lines themselves, in braille where the terminal can show it.
pub fn curves(
    f: &mut Frame,
    area: Rect,
    series: &[(Vec<(f64, f64)>, Color)],
    range: [f64; 2],
    braille: bool,
    time: (f64, f64),
) {
    if !braille {
        for (points, color) in series {
            trace(f.buffer_mut(), area, points, range, *color, time);
        }
        return;
    }
    let datasets = series
        .iter()
        .map(|(points, color)| {
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(*color))
                .data(points)
        })
        .collect();
    let chart = Chart::new(datasets)
        .x_axis(Axis::default().bounds([-time.0, 0.0]))
        .y_axis(Axis::default().bounds(range));
    f.render_widget(chart, area);
}

fn ago(span: f64) -> String {
    if span < 3600.0 {
        format!("-{:.0} min", span / 60.0)
    } else {
        format!("-{:.0} h", span / 3600.0)
    }
}

pub fn draw(f: &mut Frame, area: Rect, history: &History, braille: bool) {
    let [temps, loads, fans] = Layout::vertical([
        Constraint::Fill(2),
        Constraint::Fill(1),
        Constraint::Fill(2),
    ])
    .areas(area);
    let range = |figures: Range<usize>, step| {
        let values = figures.flat_map(|i| history.points(i)).map(|(_, v)| v);
        bounds(values.filter(|v| *v > 0.0), step)
    };
    let temperatures = range(TEMPERATURES, 10.0);
    plot(f, temps, "Temperatures (°C)", history, TEMPERATURES, temperatures, braille);
    plot(f, loads, "Load (%)", history, LOADS, [0.0, 100.0], braille);
    plot(f, fans, "Fans (RPM)", history, FANS, range(FANS, 500.0), braille);
}

fn plot(
    f: &mut Frame,
    area: Rect,
    title: &str,
    history: &History,
    figures: Range<usize>,
    range: [f64; 2],
    braille: bool,
) {
    // Figures never seen, and fans that never turn, would only add clutter.
    let found: Vec<_> = figures
        .map(|i| (i, history.points(i)))
        .filter(|(_, points)| points.iter().any(|(_, v)| *v > 0.0))
        .collect();
    // The title also serves as the key, which always fits.
    let mut heading = vec![format!("{title}  ").into()];
    for (i, _) in &found {
        let now = history
            .latest(*i)
            .map_or("--".into(), |v| format!("{v:.0}"));
        heading.push(format!("■ {} {now}  ", NAMES[*i]).fg(COLORS[*i % COLORS.len()]));
    }
    let series: Vec<_> = found
        .into_iter()
        .map(|(i, points)| (points, COLORS[i % COLORS.len()]))
        .collect();

    let block = Block::bordered()
        .title(Line::from(heading))
        .title_bottom(Line::from(ago(history.span)).dim())
        .title_bottom(Line::from("now").right_aligned().dim());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [axis, lines] =
        Layout::horizontal([Constraint::Length(6), Constraint::Min(0)]).areas(inner);
    let [low, high] = range;
    let label = |value: f64| Line::from(format!("{value:.0} ")).dim();
    let [top, _, middle, _, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(axis);
    for (place, value) in [(top, high), (middle, (low + high) / 2.0), (bottom, low)] {
        f.render_widget(Paragraph::new(label(value)).alignment(Alignment::Right), place);
    }
    curves(f, lines, &series, range, braille, (history.span, history.gap));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_a_step_up_and_down() {
        let area = Rect::new(0, 0, 5, 3);
        let mut buffer = Buffer::empty(area);
        let points: Vec<_> = [0.0, 0.0, 2.0, 2.0, 0.0]
            .iter()
            .enumerate()
            .map(|(i, v)| (-300.0 + i as f64 * 300.0 / 4.0, *v))
            .collect();
        // Far apart here, so join them regardless of the gap rule.
        let dense: Vec<_> = (0..=300)
            .map(|s| {
                let at = f64::from(s) - 300.0;
                let nearest = ((at + 300.0) / (300.0 / 4.0)).round() as usize;
                (at, points[nearest].1)
            })
            .collect();
        trace(&mut buffer, area, &dense, [0.0, 2.0], Color::Red, (300.0, 10.0));
        let rows: Vec<String> = (0..3)
            .map(|y| (0..5).map(|x| buffer[(x, y)].symbol().to_string()).collect())
            .collect();
        assert_eq!(rows, ["  ┌─┐", "  │ │", "──┘ └"]);
    }

    #[test]
    fn leaves_gaps_empty_and_rounds_the_axis() {
        let points = [(-300.0, 1.0), (0.0, 2.0)];
        assert_eq!(columns(&points, 3, (300.0, 10.0)), [Some(1.0), None, Some(2.0)]);
        assert_eq!(bounds([41.0, 58.0].into_iter(), 10.0), [40.0, 60.0]);
        assert_eq!(bounds([40.0].into_iter(), 10.0), [40.0, 60.0]);
        assert_eq!(bounds([].into_iter(), 10.0), [0.0, 10.0]);
    }
}
