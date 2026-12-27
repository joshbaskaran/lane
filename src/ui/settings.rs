use super::*;
use crate::{demo::Policy, storage::Preferences};

impl Dashboard {
    pub fn advance(&mut self) {
        if self.device.is_some() {
            return;
        }
        self.demo.advance();
        if let Some(sample) = self.demo.recent().next_back() {
            self.store.tick(*sample);
        }
    }
    pub(super) fn save(&mut self) {
        let (rules, policies) = self.demo.saved_rules();
        self.store.save(Preferences {
            compact: self.compact,
            hide_rates: self.hide_rates,
            profiles: self.profiles.clone(),
            rules,
            policies,
            record: self.record,
            retention: self.retention,
        });
    }
    pub(super) fn settings(&self, cx: &mut Context<Self>) -> Div {
        let mut periods = div().flex().gap_2().flex_wrap();
        for days in [7, 30, 90] {
            periods = periods.child(
                control(
                    ("keep", days as usize),
                    format!("{days} days"),
                    self.retention == days,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.retention = days;
                    s.save();
                    cx.notify()
                })),
            );
        }
        let record_label = if self.record {
            "Recording  ·  Pause history"
        } else {
            "Paused  ·  Resume history"
        };
        let warning =
            "Shortening retention deletes older records immediately. Days start at midnight UTC.";
        let description = "Daily totals stay on this device. Pausing keeps existing history and live session counters.";
        let mut privacy = section("Usage history", description)
            .child(
                control("record", record_label, self.record).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.record = !s.record;
                        s.save();
                        cx.notify()
                    },
                )),
            )
            .child(div().mt_2().child("Retention"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(warning))
            .child(periods);
        if self.confirm_clear {
            privacy = privacy
                .child(div().child("Delete all saved usage? This cannot be undone."))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            control("confirm-clear", "Delete history", false)
                                .text_color(rgb(0xf87171))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.store.clear();
                                    s.confirm_clear = false;
                                    cx.notify()
                                })),
                        )
                        .child(control("cancel", "Cancel", false).on_click(cx.listener(
                            |s, _, _, cx| {
                                s.confirm_clear = false;
                                cx.notify()
                            },
                        ))),
                );
        } else {
            privacy = privacy.child(
                control("clear-history", "Clear saved usage…", false).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.confirm_clear = true;
                        cx.notify()
                    },
                )),
            );
        }
        div()
            .child(
                section(
                    "Appearance",
                    "Lane remembers your sidebar and traffic visibility on this device.",
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            control(
                                "rates",
                                if self.hide_rates {
                                    "Show live traffic"
                                } else {
                                    "Hide live traffic"
                                },
                                false,
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.hide_rates = !s.hide_rates;
                                s.save();
                                cx.notify()
                            })),
                        )
                        .child(
                            control(
                                "sidebar",
                                if self.compact {
                                    "Expand sidebar"
                                } else {
                                    "Compact sidebar"
                                },
                                false,
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.compact = !s.compact;
                                s.save();
                                cx.notify()
                            })),
                        ),
                ),
            )
            .child(privacy)
    }

    pub(super) fn policy_label(&self, a: usize) -> &'static str {
        match self.demo.policies[a] {
            Policy::Strict => "Strict",
            Policy::Fallback => "Fallback",
            Policy::Backup(_) => "Priority",
        }
    }
    pub(super) fn policy_choices(&self, a: usize, primary: usize, cx: &mut Context<Self>) -> Div {
        let mut choices = div()
            .mt_3()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .child("If the primary network disconnects");
        let mut options = vec![
            (Policy::Strict, "Strict · Block traffic".to_owned()),
            (Policy::Fallback, "Fallback · Use system default".to_owned()),
        ];
        for (n, name) in self.names().enumerate() {
            if n != primary {
                options.push((
                    Policy::Backup(n),
                    format!("Priority · Try {name}, then block"),
                ));
            }
        }
        for (i, (policy, label)) in options.into_iter().enumerate() {
            choices = choices.child(
                control(("policy", i), label, self.demo.policies[a] == policy).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.demo.policies[a] = policy;
                        s.save();
                        cx.notify()
                    }),
                ),
            );
        }
        let duration = if self.demo.temporary[a] {
            "This session only"
        } else {
            "Remember assignment"
        };
        choices
            .child(
                control("remember", duration, !self.demo.temporary[a])
                    .mt_2()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.demo.temporary[a] = !s.demo.temporary[a];
                        s.save();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(if self.demo.temporary[a] {
                        "System default on next launch."
                    } else {
                        "Click to use this rule for this session only."
                    }),
            )
    }
    pub(super) fn rule_list(&self, cx: &mut Context<Self>) -> Div {
        let mut list = section(
            "Application routing",
            "Select an app to edit its saved demo rule. Choosing a new primary network starts in Strict mode.",
        );
        for (a, name) in APPS.iter().enumerate() {
            let target =
                self.demo.rules[a].map_or("System default", |i| self.profiles[i].name.as_str());
            let label = if self.demo.rules[a].is_some() {
                self.policy_label(a)
            } else {
                "Automatic"
            };
            let duration = if self.demo.temporary[a] {
                "   ·   Temporary"
            } else {
                ""
            };
            let route = self
                .demo
                .route(a)
                .map_or("Blocked", |n| self.profiles[n].name.as_str());
            list = list.child(
                control(
                    ("rule", a),
                    format!("{name}   ·   {target}"),
                    self.selected == Some(a),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{label}   ·   Current route: {route}{duration}")),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.selected = Some(a);
                    cx.notify()
                })),
            );
        }
        list
    }
}
fn section(title: &'static str, subtitle: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .mb_4()
        .bg(rgb(PANEL))
        .rounded_lg()
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(div().text_color(rgb(MUTED)).child(subtitle))
}
