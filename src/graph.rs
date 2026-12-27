use crate::demo::{History, Traffic, WINDOW};
use gpui::{prelude::*, *};

pub const DOWN: u32 = 0x60a5fa;
pub const UP: u32 = 0xb197fc;

pub fn amount(kb: u64, live: bool) -> String {
    let (value, unit) = match kb {
        0..1000 => (kb.to_string(), "KB"),
        1000..1_000_000 => (format!("{:.1}", kb as f64 / 1000.), "MB"),
        _ => (format!("{:.2}", kb as f64 / 1e6), "GB"),
    };
    format!("{value} {unit}{}", if live { "/s" } else { "" })
}

pub fn values(t: Traffic, live: bool) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .justify_between()
        .text_xs()
        .child(
            div()
                .text_color(rgb(DOWN))
                .child(format!("↓ {}", amount(t.down, live))),
        )
        .child(
            div()
                .text_color(rgb(UP))
                .child(format!("↑ {}", amount(t.up, live))),
        )
}

// Separate half-height scales keep small uploads visible during large downloads.
pub fn graph(history: &History, current: Traffic, height: f32) -> impl IntoElement {
    sampled_graph(history, current, height, WINDOW)
}

pub fn sampled_graph(
    history: &History,
    current: Traffic,
    height: f32,
    available: usize,
) -> impl IntoElement {
    let start = WINDOW.saturating_sub(available);
    let samples = *history;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mid = bounds.center().y;
            let half = bounds.size.height * 0.46;
            let mut axis = PathBuilder::stroke(px(1.));
            axis.move_to(point(bounds.left(), mid));
            axis.line_to(point(bounds.right(), mid));
            if let Ok(path) = axis.build() {
                window.paint_path(path, rgb(0x384048));
            }
            for (color, sign) in [(DOWN, -1.), (UP, 1.)] {
                let series = || {
                    samples[start..]
                        .iter()
                        .chain([&current])
                        .map(|t| if color == DOWN { t.down } else { t.up })
                };
                let peak = series().max().unwrap_or_default() as f32;
                if peak == 0. {
                    continue;
                }
                let mut area = PathBuilder::fill();
                let origin = bounds.left() + bounds.size.width * (start as f32 / WINDOW as f32);
                area.move_to(point(origin, mid));
                let mut line = PathBuilder::stroke(px(1.6));
                for (i, value) in series().enumerate() {
                    let x =
                        bounds.left() + bounds.size.width * ((i + start) as f32 / WINDOW as f32);
                    let p = point(x, mid + half * (sign * value as f32 / peak));
                    area.line_to(p);
                    if i == 0 {
                        line.move_to(p)
                    } else {
                        line.line_to(p)
                    }
                }
                area.line_to(point(bounds.right(), mid));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, rgba((color << 8) | 0x22));
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, rgb(color));
                }
            }
        },
    )
    .w_full()
    .h(px(height))
}

#[cfg(test)]
mod tests {
    use super::amount;
    #[test]
    fn distinguishes_rates_and_totals() {
        assert_eq!(amount(0, true), "0 KB/s");
        assert_eq!(amount(24600, true), "24.6 MB/s");
        assert_eq!(amount(1200000, false), "1.20 GB");
    }
}
