use super::*;
use crate::{
    demo::Breakdown,
    graph::{DOWN, UP, amount},
};

#[derive(Default)]
pub(super) struct Usage {
    seconds: Option<usize>,
    days: Option<i64>,
    app: Option<usize>,
    network: Option<usize>,
    sort: Sort,
}
#[derive(Default, Clone, Copy, PartialEq)]
enum Sort {
    #[default]
    Total,
    Download,
    Upload,
}
impl Sort {
    fn metric(self, t: Traffic) -> u64 {
        match self {
            Self::Total => t.down + t.up,
            Self::Download => t.down,
            Self::Upload => t.up,
        }
    }
}
#[derive(Default)]
struct Summary {
    apps: [Traffic; APPS.len()],
    networks: [Traffic; NETWORKS.len()],
    total: Traffic,
}
impl Usage {
    fn summarize(&self, data: Breakdown) -> Summary {
        let mut result = Summary::default();
        for (a, row) in data.into_iter().enumerate() {
            if self.app.is_some_and(|i| i != a) {
                continue;
            }
            for (n, t) in row.into_iter().enumerate() {
                if self.network.is_some_and(|i| i != n) {
                    continue;
                }
                result.apps[a] += t;
                result.networks[n] += t;
                result.total += t;
            }
        }
        result
    }
}
impl Dashboard {
    pub(super) fn analytics(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.usage;
        let days = state.days.map(|d| d.min(self.retention));
        let summary = state.summarize(match days {
            Some(count) => self.store.usage(count),
            None => self.demo.usage(state.seconds),
        });
        let mut periods = div().flex().flex_wrap().gap_2();
        for (i, (seconds, label)) in [
            (None, "This session"),
            (Some(60), "Last minute"),
            (Some(10), "Last 10 s"),
        ]
        .into_iter()
        .enumerate()
        {
            periods = periods.child(
                control(
                    ("period", i),
                    label,
                    days.is_none() && state.seconds == seconds,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.usage.seconds = seconds;
                    s.usage.days = None;
                    cx.notify()
                })),
            );
        }
        for count in [1, 7, 30, 90] {
            if count > self.retention {
                continue;
            }
            let label = if count == 1 {
                "Today".into()
            } else {
                format!("{count} days")
            };
            periods = periods.child(
                control(("days", count as usize), label, days == Some(count)).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.usage.days = Some(count);
                        cx.notify()
                    }),
                ),
            );
        }
        let mut totals = div().flex().gap_3().my_4();
        for (label, value, color) in [
            (
                "Total traffic",
                summary.total.down + summary.total.up,
                ACCENT,
            ),
            ("Downloaded", summary.total.down, DOWN),
            ("Uploaded", summary.total.up, UP),
        ] {
            totals = totals.child(
                div()
                    .flex_1()
                    .rounded_lg()
                    .p_4()
                    .bg(rgb(PANEL))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(label))
                    .child(
                        div()
                            .mt_2()
                            .text_xl()
                            .text_color(rgb(color))
                            .child(amount(value, false)),
                    ),
            );
        }
        let mut order = div()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .child("Rank by");
        for (i, (sort, label)) in [
            (Sort::Total, "Total"),
            (Sort::Download, "Download"),
            (Sort::Upload, "Upload"),
        ]
        .into_iter()
        .enumerate()
        {
            order = order.child(control(("sort", i), label, state.sort == sort).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.usage.sort = sort;
                    cx.notify()
                }),
            ));
        }
        let mut body = div().child(periods).child(totals);
        if let Some(count) = days {
            let status = if self.record {
                "Daily totals · UTC"
            } else {
                "History paused · UTC"
            };
            let mut chart = div()
                .bg(rgb(PANEL))
                .rounded_lg()
                .p_4()
                .mb_4()
                .child(div().text_xs().text_color(rgb(MUTED)).child(status));
            let today = crate::storage::today();
            let daily: Vec<_> = (today + 1 - count..=today)
                .map(|day| {
                    state
                        .summarize(self.store.days.get(&day).copied().unwrap_or_default())
                        .total
                })
                .collect();
            let peak = daily
                .iter()
                .map(|t| t.down + t.up)
                .max()
                .unwrap_or_default();
            if peak == 0 {
                chart = chart.child(div().mt_2().child("No saved traffic for this selection."));
            } else if count > 1 {
                let mut bars = div().flex().gap(px(2.)).h(px(94.)).my_2();
                for t in daily {
                    bars = bars.child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .flex_col()
                            .justify_end()
                            .bg(rgb(0x202428))
                            .child(div().bg(rgb(UP)).h(relative(t.up as f32 / peak as f32)))
                            .child(div().bg(rgb(DOWN)).h(relative(t.down as f32 / peak as f32))),
                    );
                }
                chart = chart.child(bars).child(
                    div()
                        .flex()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{} days ago", count - 1))
                        .child(format!("Peak day  ·  {}", amount(peak, false)))
                        .child("Today"),
                );
            }
            body = body.child(chart);
        } else if !self.hide_rates {
            let mut history = [Traffic::default(); crate::demo::WINDOW];
            for (dest, sample) in history.iter_mut().rev().zip(self.demo.recent().rev()) {
                *dest = state.summarize(*sample).total;
            }
            let mut now = Breakdown::default();
            for (a, row) in now.iter_mut().enumerate() {
                if let Some(n) = self.demo.route(a) {
                    row[n] = self.demo.rate(a);
                }
            }
            let current = state.summarize(now).total;
            body = body.child(
                div()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .p_4()
                    .mb_4()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("Live traffic  ·  Last minute  ·  Independent scales"),
                            )
                            .child(values(current, true)),
                    )
                    .child(graph(&history, current, 88.)),
            );
        }
        body = body.child(order).child(
            div()
                .text_xs()
                .mt_3()
                .text_color(rgb(MUTED))
                .child("Select a row to filter both breakdowns. Select it again to clear."),
        );
        for networks in [true, false] {
            let (title, rows, selected): (&str, &[Traffic], _) = if networks {
                ("Networks", &summary.networks, state.network)
            } else {
                ("Applications", &summary.apps, state.app)
            };
            let mut ranked: Vec<_> = rows
                .iter()
                .copied()
                .enumerate()
                .filter(|(i, _)| selected.is_none_or(|n| *i == n))
                .collect();
            ranked.sort_by_key(|(_, t)| std::cmp::Reverse(state.sort.metric(*t)));
            body = body.child(
                div()
                    .mt_4()
                    .mb_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            );
            for (i, t) in ranked {
                let label = if networks {
                    self.profiles[i].name.clone()
                } else {
                    APPS[i].to_owned()
                };
                let color = if networks {
                    self.profiles[i].color
                } else {
                    ACCENT
                };
                let fraction =
                    state.sort.metric(t) as f32 / state.sort.metric(summary.total).max(1) as f32;
                let active = selected == Some(i);
                body = body.child(
                    div()
                        .id((if networks { "usage-net" } else { "usage-app" }, i))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded_md()
                        .mb_1()
                        .p_3()
                        .bg(rgb(if active { 0x173934 } else { PANEL }))
                        .hover(|d| d.bg(rgb(0x253033)))
                        .child(div().w(px(154.)).truncate().child(format!(
                            "{}{}",
                            if active { "×  " } else { "" },
                            label
                        )))
                        .child(
                            div()
                                .flex_1()
                                .h(px(6.))
                                .rounded_md()
                                .bg(rgb(0x30363a))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_md()
                                        .bg(rgb(color))
                                        .w(relative(fraction)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(format!("{:.1}%", fraction * 100.)),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .text_xs()
                                .child(amount(state.sort.metric(t), false)),
                        )
                        .child(div().w(px(162.)).child(values(t, false)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let target = if networks {
                                &mut s.usage.network
                            } else {
                                &mut s.usage.app
                            };
                            *target = (!active).then_some(i);
                            cx.notify();
                        })),
                );
            }
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use super::Usage;
    use crate::demo::Demo;
    #[test]
    fn filters_intersect_without_double_counting() {
        let mut demo = Demo::default();
        demo.advance();
        let usage = Usage {
            app: Some(0),
            network: Some(1),
            ..Default::default()
        };
        let summary = usage.summarize(demo.totals);
        assert_eq!(summary.total, demo.totals[0][1]);
        assert_eq!(summary.apps[0], summary.networks[1]);
        assert_eq!(summary.apps[1].down, 0);
    }
}
