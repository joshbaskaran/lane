use super::*;
use diagnostics::{Action, Snapshot};

#[derive(Default)]
pub(super) struct Journal {
    snapshot: Snapshot,
    error: Option<String>,
    message: Option<String>,
    confirm: bool,
    failures: bool,
    more: usize,
}
impl Journal {
    pub fn refresh(&mut self) {
        match diagnostics::snapshot() {
            Ok(snapshot) => {
                self.snapshot = snapshot;
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn change(&mut self, action: Action) {
        self.confirm = false;
        self.message = None;
        match diagnostics::change(action) {
            Ok(()) => self.refresh(),
            Err(e) => self.message = Some(format!("Could not update diagnostics · {e}")),
        }
    }
}

fn warning(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Blocked
            | Kind::DnsUnavailable
            | Kind::ForwarderFailed
            | Kind::LaunchFailed
            | Kind::AppFailed
            | Kind::LabFailed
            | Kind::DiscoveryStopped
    )
}
fn guidance(kind: Kind) -> &'static str {
    match kind {
        Kind::Blocked => "Check the approved links. A replacement device requires a new launch.",
        Kind::DnsUnavailable => {
            "Check per-link DNS with resolvectl. Lane declines incompatible DNS security settings."
        }
        Kind::ForwarderFailed => "Check pasta and TUN in Setup, then run the isolated checks.",
        Kind::LaunchFailed => {
            "Check the selected network, executable and launch requirements in Setup."
        }
        Kind::AppFailed => {
            "Close existing instances and try a native app that runs without desktop delegation."
        }
        Kind::LabFailed => "Open Routing lab and expand the results to see which stage failed.",
        Kind::DiscoveryStopped => "Reopen This device to restart discovery.",
        _ => "",
    }
}

fn clock(stamp: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        stamp / 3600 % 24,
        stamp / 60 % 60,
        stamp % 60
    )
}

impl Device {
    pub(super) fn troubleshoot(&self, cx: &mut Context<Self>) -> Div {
        let journal = &self.journal;
        let state = &journal.snapshot;
        let enabled = state.enabled;
        let mut body = div().flex().flex_col().gap_3();
        let status = if self.feed_error.is_some() || self.link_error.is_some() {
            "Discovery interrupted"
        } else if matches!(self.source, Some(Source::Service { .. })) {
            "User service online"
        } else if self.source.is_some() {
            "Direct discovery"
        } else {
            "Connecting…"
        };
        let summary = format!(
            "{}  ·  {} active launches  ·  {}",
            status,
            self.plans.read(cx).active_count(),
            if crate::setup::ready(&self.checks) {
                "Launch tools found"
            } else {
                "Check Setup for missing tools"
            }
        );
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(summary))
                .child(
                    control("trouble-refresh", "Refresh", false).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.journal.refresh();
                            s.checks = crate::setup::checks();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    control("trouble-lab", "Routing lab", false).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.tab = 2;
                            cx.notify();
                        },
                    )),
                ),
        );
        if let Some(error) = &journal.error {
            return body.child(
                div()
                    .text_color(rgb(0xff9c91))
                    .child(format!("Cannot read diagnostics · {error}")),
            );
        }
        let mut buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                control(
                    "diagnostic-toggle",
                    if enabled {
                        "Pause logging"
                    } else {
                        "Enable logging"
                    },
                    enabled,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.journal.change(if enabled {
                        Action::Disable
                    } else {
                        Action::Enable
                    });
                    cx.notify();
                })),
            )
            .child(
                control("report-export", "Export redacted JSON", false).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.journal.message = Some(
                            match diagnostics::snapshot().and_then(|snapshot| snapshot.export()) {
                                Ok(path) => format!("Saved locally · {}", path.display()),
                                Err(e) => format!("Export failed · {e}"),
                            },
                        );
                        cx.notify();
                    },
                )),
            );
        if !state.events.is_empty() {
            buttons = buttons.child(div().flex_1()).child(
                control(
                    "diagnostic-clear",
                    if journal.confirm {
                        "Confirm clear"
                    } else {
                        "Clear log"
                    },
                    false,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    if s.journal.confirm {
                        s.journal.change(Action::Clear);
                    } else {
                        s.journal.confirm = true;
                    }
                    cx.notify();
                })),
            );
            if journal.confirm {
                buttons = buttons.child(control("diagnostic-cancel", "Cancel", false).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.journal.confirm = false;
                        cx.notify();
                    }),
                ));
            }
        }
        let title = if enabled {
            "Local diagnostics on"
        } else {
            "Local diagnostics off"
        };
        body=body.child(div().bg(rgb(PANEL)).rounded_lg().p_4()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().my_2().text_color(rgb(MUTED)).child("Keeps the last 500 events with times, executable names and interfaces. Reports replace names with numbers and use relative times. Nothing is uploaded."))
            .child(buttons));
        if let Some(message) = &journal.message {
            body = body.child(div().text_color(rgb(ACCENT)).child(message.clone()));
        }
        let failures = journal.failures;
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Event timeline  ·  UTC"),
                )
                .child(
                    control("diagnostic-filter", "Issues only", failures).on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.journal.failures = !failures;
                            s.journal.more = 0;
                            cx.notify();
                        },
                    )),
                ),
        );
        let events = state
            .events
            .iter()
            .filter(|e| !failures || warning(e.kind))
            .collect::<Vec<_>>();
        if events.is_empty() {
            return body.child(div().p_4().rounded_lg().bg(rgb(PANEL)).child(if failures {
                "No issues in the saved events."
            } else if enabled {
                "Launch an app or run the isolated checks to record events."
            } else {
                "Enable logging before reproducing an issue."
            }));
        }
        let limit = 15 + journal.more;
        let day = crate::storage::today();
        for e in events.iter().take(limit) {
            let color = if warning(e.kind) { 0xf3c978 } else { ACCENT };
            let age = day - e.time as i64 / 86400;
            let time = match age {
                0 => clock(e.time),
                1 => format!("Yesterday {}", clock(e.time)),
                n if n > 0 => format!("{n}d ago {}", clock(e.time)),
                _ => "Check clock".into(),
            };
            let context = [e.app.as_str(), e.link.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("  ·  ");
            let row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(145.))
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(time),
                )
                .child(div().text_color(rgb(color)).child(e.kind.label()))
                .child(div().flex_1().truncate().text_right().child(context));
            body = body.child(div().rounded_lg().p_3().bg(rgb(PANEL)).child(row).when(
                warning(e.kind),
                |d| {
                    d.child(
                        div()
                            .mt_1()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(guidance(e.kind)),
                    )
                },
            ));
        }
        if events.len() > limit {
            body = body.child(
                control("diagnostic-more", "Show older events", false).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.journal.more += 25;
                        cx.notify();
                    },
                )),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, clock, guidance, warning};
    #[test]
    fn utc_clock_wraps_and_all_issues_have_guidance() {
        assert_eq!(clock(86400 + 61), "00:01:01");
        for kind in [
            Kind::Blocked,
            Kind::LaunchFailed,
            Kind::DnsUnavailable,
            Kind::ForwarderFailed,
            Kind::AppFailed,
            Kind::LabFailed,
            Kind::DiscoveryStopped,
        ] {
            assert!(warning(kind) && !guidance(kind).is_empty());
        }
    }
}
