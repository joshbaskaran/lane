use super::*;
use crate::{
    graph::{DOWN, UP, amount},
    history::History,
};

pub(super) struct Usage {
    pub history: History,
    period: i64,
    confirm: bool,
    limits: bool,
}
impl Usage {
    pub fn new() -> Self {
        Self {
            history: History::open(),
            period: 1,
            confirm: false,
            limits: false,
        }
    }
}

fn size(n: u64) -> String {
    if n < 1000 {
        format!("{n} B")
    } else {
        amount(n / 1000, false)
    }
}

impl Device {
    pub(super) fn record_usage(&mut self, cx: &App) {
        let history = &mut self.usage.history;
        let mut readings = vec![];
        if history.enabled() {
            readings.extend(self.plans.read(cx).readings());
            readings.extend(
                self.links
                    .iter()
                    .filter_map(|l| crate::history::background::interface(&l.info)),
            );
        }
        history.sample(readings);
    }

    fn limit_panel(&self, cx: &mut Context<Self>) -> Div {
        let history = &self.usage.history;
        let names = self
            .links
            .iter()
            .filter(|l| !l.info.internal)
            .map(|l| &l.info.name)
            .chain(history.limits().keys())
            .collect::<std::collections::BTreeSet<_>>();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .child("Daily alerts · Download + upload since midnight UTC")
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Only recorded bytes count. Alerts appear in This device and never change routing.",
            ));
        for (i, name) in names.into_iter().enumerate() {
            let selected = history.limits().get(name).copied().unwrap_or_default();
            let mut row = div().flex().flex_wrap().items_center().gap_2().child(
                div()
                    .flex_1()
                    .child(format!("{}  ·  {}", name, size(history.used(name)))),
            );
            for (j, (mb, title)) in [
                (0, "Off"),
                (100, "100 MB"),
                (1000, "1 GB"),
                (5000, "5 GB"),
                (10000, "10 GB"),
            ]
            .into_iter()
            .enumerate()
            {
                let link = name.clone();
                row = row.child(
                    control(("daily-limit", i * 5 + j), title, selected == mb).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.usage.history.limit(link.clone(), mb);
                            cx.notify();
                        }),
                    ),
                );
            }
            panel = panel.child(row);
        }
        panel
    }

    pub(super) fn usage_panel(&self, cx: &mut Context<Self>) -> Div {
        let history = &self.usage.history;
        let mut body = div().flex().flex_col().gap_3();
        if let Some(e) = &history.error {
            return body.child(
                div()
                    .text_color(rgb(0xff9c91))
                    .child(format!("History unavailable · {e}")),
            );
        }
        let enabled = history.enabled();
        let keep = history.keep();
        let mut settings = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                control(
                    "record-live",
                    if enabled {
                        "Pause recording"
                    } else {
                        "Start recording"
                    },
                    enabled,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.usage.history.settings(!enabled, keep);
                    s.usage.confirm = false;
                    cx.notify();
                })),
            )
            .child(div().ml_2().text_color(rgb(MUTED)).child("Keep"));
        for n in [7, 30, 90] {
            settings = settings.child(
                control(("keep-live", n as usize), format!("{n} days"), n == keep).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.usage.history.settings(enabled, n);
                        s.usage.period = s.usage.period.min(n);
                        s.usage.confirm = false;
                        cx.notify();
                    }),
                ),
            );
        }
        settings = settings.child(div().flex_1()).child(
            control(
                "clear-live",
                if self.usage.confirm {
                    "Delete totals and alerts"
                } else {
                    "Delete history"
                },
                false,
            )
            .on_click(cx.listener(|s, _, _, cx| {
                if s.usage.confirm {
                    s.usage.history.clear();
                }
                s.usage.confirm = !s.usage.confirm;
                cx.notify();
            })),
        );
        if self.usage.confirm {
            settings = settings.child(control("cancel-clear-live", "Cancel", false).on_click(
                cx.listener(|s, _, _, cx| {
                    s.usage.confirm = false;
                    cx.notify();
                }),
            ));
        }
        let status = if self.feed_error.is_some() || self.link_error.is_some() {
            "Updates interrupted"
        } else if enabled {
            "Recording locally"
        } else {
            "Recording off"
        };
        let notice = "Saves interface and GUI launch names with daily byte totals. Shorter retention deletes older days.";
        let background = history.background();
        let hint = match (background, enabled, &self.source) {
            (false, ..) => "Closing This device stops recording.",
            (_, false, _) => "Recording paused in this window and the service.",
            (_, true, Some(Source::Service { .. })) => {
                "The user service records interfaces when this view closes."
            }
            _ => "Background recording needs the Lane user service.",
        };
        body = body.child(
            div()
                .bg(rgb(PANEL))
                .rounded_lg()
                .p_4()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(status))
                .child(div().mt_1().mb_3().text_color(rgb(MUTED)).child(notice))
                .child(settings)
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            control(
                                "background-usage",
                                if background {
                                    "Background on"
                                } else {
                                    "Background off"
                                },
                                background,
                            )
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    s.usage.history.set_background(!background);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(hint)),
                ),
        );
        let outside = history.outside();
        let text = if history.tcp_failed() {
            "TCP counters unavailable. Check iproute2 and /proc access."
        } else {
            "Records TCP bytes by executable, including local connections."
        };
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    control(
                        "outside-apps",
                        if outside {
                            "Other apps on"
                        } else {
                            "Other apps off"
                        },
                        outside,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.usage.history.set_outside(!outside);
                        cx.notify();
                    })),
                )
                .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(text)),
        );
        let mut ranges = div().flex().gap_2().items_center().flex_wrap();
        for n in [1, 7, 30, 90].into_iter().filter(|n| *n <= keep) {
            ranges = ranges.child(
                control(
                    ("period-live", n as usize),
                    if n == 1 {
                        "Today".into()
                    } else {
                        format!("{n} days")
                    },
                    n == self.usage.period,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.usage.period = n;
                    cx.notify();
                })),
            );
        }
        body = body.child(
            ranges.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("UTC · Includes today"),
            ),
        );
        body = body.child(
            div().flex().child(
                control(
                    "usage-limits",
                    if self.usage.limits {
                        "Hide daily alerts"
                    } else {
                        "Daily alerts"
                    },
                    self.usage.limits,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.usage.limits = !s.usage.limits;
                    cx.notify();
                })),
            ),
        );
        if self.usage.limits {
            body = body.child(self.limit_panel(cx));
        }
        let totals = history.totals(self.usage.period);
        if totals.is_empty() {
            let empty = if enabled {
                "No bytes recorded in this period yet."
            } else {
                "Start recording to save real network totals on this device. Demo history stays separate."
            };
            return body.child(div().p_4().rounded_lg().bg(rgb(PANEL)).child(empty));
        }
        body = body
            .child("Network interfaces")
            .child(div().text_color(rgb(MUTED)).child(
            "Includes unattributed traffic. A VPN and its underlying link can carry the same data.",
        ));
        if totals
            .keys()
            .any(|key| key.kind == "Tunnel" && key.app.is_empty())
        {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("VPN overhead unavailable · No matched inner and outer byte counters."),
            );
        }
        for group in ["Device", "Launch", "TCP"] {
            let apps = group != "Device";
            if group == "Launch" {
                let note = "Private interface traffic by executable and network. These bytes overlap network totals.";
                body = body
                    .child("Lane applications")
                    .child(div().text_color(rgb(MUTED)).child(note));
            }
            let mut rows = totals
                .iter()
                .filter(|(key, _)| {
                    if apps {
                        key.kind == group && !key.app.is_empty()
                    } else {
                        key.app.is_empty()
                    }
                })
                .collect::<Vec<_>>();
            rows.sort_by_key(|(_, b)| std::cmp::Reverse(b[0].saturating_add(b[1])));
            if group == "TCP" {
                if !outside && rows.is_empty() {
                    continue;
                }
                let note = "Established TCP only. Short or shared connections may be missing.";
                body = body
                    .child("Other applications · TCP")
                    .child(div().text_color(rgb(MUTED)).child(note));
            }
            if rows.is_empty() {
                body = body.child(div().p_3().bg(rgb(PANEL)).rounded_lg().child(
                    if group == "TCP" {
                        "No measured TCP connections in this period."
                    } else if apps {
                        "No measured GUI launches in this period."
                    } else {
                        "No measured interfaces in this period."
                    },
                ));
            }
            for (key, &[rx, tx]) in rows {
                let (title, subtitle) = if apps {
                    (&key.app, &key.link)
                } else {
                    (&key.link, &key.kind)
                };
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded_lg()
                        .bg(rgb(PANEL))
                        .p_4()
                        .child(
                            div().flex_1().child(title.clone()).child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(subtitle.clone()),
                            ),
                        )
                        .child(div().text_color(rgb(DOWN)).child(format!("↓ {}", size(rx))))
                        .child(div().text_color(rgb(UP)).child(format!("↑ {}", size(tx)))),
                );
            }
        }
        body
    }
}
