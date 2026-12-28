mod observed;
mod plans;
mod setup;
mod troubleshoot;
mod usage;
use super::*;
use crate::diagnostics::{self, Kind};
use crate::discovery::{
    applications::{Application, Identity},
    networks::Interface,
};
use crate::ipc::feed::{self, Source, Update};
use gpui_component::input::{Input, InputEvent};
pub(crate) use plans::Plans;
use std::time::Duration;

struct Link {
    info: Interface,
    rates: Option<[f64; 2]>,
    history: crate::demo::History,
    available: usize,
}

fn rates(previous: [u64; 2], current: [u64; 2], elapsed: Duration) -> Option<[f64; 2]> {
    if elapsed.is_zero() {
        return None;
    }
    Some([
        current[0].checked_sub(previous[0])? as f64 / elapsed.as_secs_f64(),
        current[1].checked_sub(previous[1])? as f64 / elapsed.as_secs_f64(),
    ])
}

fn sample([rx, tx]: [f64; 2]) -> Traffic {
    Traffic {
        down: rx.round() as u64,
        up: tx.round() as u64,
    }
}

fn speed(bytes: f64) -> String {
    if bytes < 1000. {
        format!("{bytes:.0} B/s")
    } else if bytes < 1e6 {
        format!("{:.1} KB/s", bytes / 1000.)
    } else {
        format!("{:.2} MB/s", bytes / 1e6)
    }
}

pub struct Device {
    plans: Entity<Plans>,
    links: Vec<Link>,
    apps: Vec<Application>,
    search: Entity<InputState>,
    tab: usize,
    tray: bool,
    checks: Vec<crate::setup::Check>,
    journal: troubleshoot::Journal,
    usage: usage::Usage,
    installed: bool,
    internal: bool,
    observed: Option<observed::Snapshot>,
    scanning: bool,
    expanded: Option<Identity>,
    sampled: Option<Duration>,
    source: Option<Source>,
    show_connection: bool,
    updates: u64,
    feed_error: Option<String>,
    _feed: Task<()>,
    link_error: Option<String>,
    app_error: Option<String>,
    limit: usize,
}

impl Device {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let plans = cx.new(|_| Plans::load());
        Self::with_plans(window, cx, plans)
    }

    pub(crate) fn with_plans(
        window: &mut Window,
        cx: &mut Context<Self>,
        plans: Entity<Plans>,
    ) -> Self {
        cx.observe(&plans, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search names, executable paths or IDs")
        });
        cx.subscribe(&search, |s, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                s.limit = 40;
                s.expanded = None;
                cx.notify();
            }
        })
        .detach();
        let task = cx.spawn(async move |weak, cx| {
            let error = match feed::start() {
                Ok(receiver) => {
                    while let Ok(update) = receiver.recv().await {
                        if weak
                            .update(cx, |view, cx| {
                                view.apply(update, cx);
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    "Discovery stopped. Reopen this view to retry.".to_owned()
                }
                Err(e) => format!("Cannot start discovery. {e}"),
            };
            let _ = weak.update(cx, |view, cx| {
                diagnostics::record(Kind::DiscoveryStopped, None, None);
                view.feed_error = Some(error);
                cx.notify()
            });
        });
        Self {
            plans,
            links: vec![],
            apps: vec![],
            search,
            tab: 0,
            tray: false,
            checks: crate::setup::checks(),
            journal: Default::default(),
            usage: usage::Usage::new(),
            installed: false,
            internal: false,
            observed: None,
            scanning: false,
            expanded: None,
            sampled: None,
            source: None,
            show_connection: false,
            updates: 0,
            feed_error: None,
            _feed: task,
            link_error: None,
            app_error: None,
            limit: 40,
        }
    }

    pub(crate) fn tray_page(&mut self, tab: Option<usize>, cx: &mut Context<Self>) {
        self.tray = tab.is_some();
        if let Some(tab) = tab {
            self.tab = tab;
            if tab == 5 {
                self.journal.refresh();
            }
        }
        cx.notify();
    }

    fn apply(&mut self, update: Update, cx: &App) {
        let snapshot = update.snapshot;
        // Local and service sample times use different monotonic origins.
        if self.source.as_ref().map(std::mem::discriminant)
            != Some(std::mem::discriminant(&update.source))
        {
            self.usage.history.reset();
            diagnostics::record(
                if matches!(update.source, Source::Service { .. }) {
                    Kind::ServiceOnline
                } else {
                    Kind::DirectDiscovery
                },
                None,
                None,
            );
            self.updates = 0;
            self.links.clear();
            self.sampled = None;
        }
        if self.tab == 5 {
            self.journal.refresh();
        }
        self.updates += 1;
        self.source = Some(update.source);
        self.app_error = snapshot.apps.as_ref().err().cloned();
        self.apps = snapshot.apps.unwrap_or_default();
        let result = snapshot.links;
        let time = snapshot.elapsed;
        self.link_error = result.as_ref().err().cloned();
        self.links = result
            .unwrap_or_default()
            .into_iter()
            .map(|info| {
                let previous = self
                    .links
                    .iter()
                    .find(|l| l.info.name == info.name && l.info.index == info.index);
                let rates = previous.and_then(|old| {
                    rates(
                        old.info.counters?,
                        info.counters?,
                        time.checked_sub(self.sampled?)?,
                    )
                });
                let mut history = [Traffic::default(); crate::demo::WINDOW];
                let mut available = 0;
                if rates.is_some()
                    && let Some(old) = previous
                    && let Some(last) = old.rates
                {
                    history = old.history;
                    history.rotate_left(1);
                    history[crate::demo::WINDOW - 1] = sample(last);
                    available = (old.available + 1).min(crate::demo::WINDOW);
                }
                Link {
                    info,
                    rates,
                    history,
                    available,
                }
            })
            .collect();
        if self.sampled.is_some_and(|last| time <= last) {
            self.usage.history.reset();
        }
        self.sampled = Some(time);
        self.record_usage(cx);
    }

    fn networks(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .mb_4()
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Receive above  ·  Transmit below  ·  Independent scales"),
                )
                .child(
                    control(
                        "internal",
                        if self.internal {
                            "Hide internal"
                        } else {
                            "Show internal"
                        },
                        self.internal,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.internal = !s.internal;
                        cx.notify()
                    })),
                ),
        );
        if let Some(error) = &self.link_error {
            return body.child(format!("Interface discovery failed. {error}"));
        }
        body = body.child(self.default_picker(cx));
        let mut visible = 0usize;
        for link in &self.links {
            let n = &link.info;
            if n.internal && !self.internal {
                continue;
            }
            visible += 1;
            let (status, color) = if !n.up {
                ("Down", MUTED)
            } else if !n.running {
                ("No carrier", 0xfbbf24)
            } else if n.addresses.is_empty() && !n.addresses_unavailable {
                ("No IP address", MUTED)
            } else {
                ("Link up", ACCENT)
            };
            let route = match (n.default_v4, n.default_v6) {
                (true, true) => "  ·  Default IPv4 + IPv6",
                (true, false) => "  ·  Default IPv4",
                (false, true) => "  ·  Default IPv6",
                _ => "",
            };
            let mut card = div()
                .rounded_lg()
                .border_1()
                .border_color(rgb(0x2b3036))
                .bg(rgb(PANEL))
                .mb_3()
                .p_4()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(n.name.clone()),
                        )
                        .child(div().text_color(rgb(color)).child(format!("●  {status}"))),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .text_xs()
                        .mb_2()
                        .child(format!("{}{route}", n.kind)),
                );
            if n.addresses_unavailable {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("IP addresses unavailable"),
                );
            }
            for ip in &n.addresses {
                card = card.child(div().text_sm().child(format!(
                    "{}    {ip}",
                    if ip.is_ipv4() { "IPv4" } else { "IPv6" }
                )));
            }
            if let Some(now) = link.rates
                && link.available > 0
            {
                card = card.child(div().mt_2().child(crate::graph::sampled_graph(
                    &link.history,
                    sample(now),
                    54.,
                    link.available,
                )));
            }
            card = card.child(if let Some([rx, tx]) = link.rates {
                div()
                    .flex()
                    .gap_5()
                    .mt_3()
                    .child(
                        div()
                            .text_color(rgb(crate::graph::DOWN))
                            .child(format!("↓ {}", speed(rx))),
                    )
                    .child(
                        div()
                            .text_color(rgb(crate::graph::UP))
                            .child(format!("↑ {}", speed(tx))),
                    )
            } else {
                div()
                    .mt_2()
                    .text_color(rgb(MUTED))
                    .text_xs()
                    .child(if n.counters.is_some() {
                        "Measuring traffic…"
                    } else {
                        "Counters unavailable"
                    })
            });
            let assigned = self.plans.read(cx).assigned(n);
            if !assigned.is_empty() {
                let mut chips = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .mt_3()
                    .gap_2()
                    .text_xs()
                    .child(div().text_color(rgb(MUTED)).child("Draft assignments"));
                for (i, (key, name)) in assigned.into_iter().enumerate() {
                    chips = chips.child(
                        control(("linked-draft", i), format!("{name}  ›"), false).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.tab = 2;
                                s.expanded = Some(key.clone());
                                cx.notify();
                            }),
                        ),
                    );
                }
                card = card.child(chips);
            }
            body = body.child(div().id(("link-card", visible)).child(card));
        }
        if visible == 0 {
            body = body.child(if self.links.is_empty() {
                "No interfaces available."
            } else {
                "Only internal interfaces found. Choose Show internal to inspect them."
            });
        }
        body
    }

    fn applications(&self, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let results: Vec<_> = self
            .apps
            .iter()
            .filter(|app| {
                (if self.installed {
                    app.installed
                } else {
                    !app.pids.is_empty()
                }) && (app.name.to_lowercase().contains(&query)
                    || app.identity.label().to_lowercase().contains(&query))
            })
            .collect();
        let mut body =
            div().child(self.default_picker(cx)).child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .mb_4()
                    .child(div().min_w_0().flex_1().child(Input::new(&self.search)))
                    .child(
                        control("running", "Running", !self.installed).on_click(cx.listener(
                            |s, _, _, cx| {
                                s.installed = false;
                                s.limit = 40;
                                cx.notify()
                            },
                        )),
                    )
                    .child(control("installed", "Installed", self.installed).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.installed = true;
                            s.limit = 40;
                            cx.notify()
                        }),
                    )),
            );
        if let Some(error) = &self.app_error {
            return body.child(format!("Application discovery failed. {error}"));
        }
        body = body.child(div().mb_3().text_color(rgb(MUTED)).text_xs().child(format!(
            "{} {}  ·  Current user  ·  Select an installed app to configure a new launch",
            results.len(),
            if results.len() == 1 {
                "result"
            } else {
                "results"
            }
        )));
        if results.is_empty() {
            return body.child("No matching applications. Try another search or filter.");
        }
        for (i, app) in results.iter().take(self.limit).enumerate() {
            let identity = app.identity.clone();
            let active = self.expanded.as_ref() == Some(&identity);
            let draft = self.plans.read(cx).primary(&identity);
            let count = app.pids.len();
            let status =
                self.plans
                    .read(cx)
                    .active_label(&identity)
                    .unwrap_or_else(|| match count {
                        0 => "Not detected".into(),
                        1 => "1 process".into(),
                        _ => format!("{count} processes"),
                    });
            body = body.child(
                div()
                    .id(("device-app", i))
                    .cursor_pointer()
                    .rounded_md()
                    .mb_1()
                    .p_3()
                    .bg(rgb(if active { 0x173934 } else { PANEL }))
                    .hover(|d| d.bg(rgb(0x253033)))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(app.name.clone()),
                            )
                            .when_some(draft, |d, n| {
                                d.child(div().text_xs().text_color(rgb(0xfbbf24)).child(
                                    if self.plans.read(cx).overridden(&identity) {
                                        format!("Override  ·  {n}")
                                    } else {
                                        format!("Default  ·  {n}")
                                    },
                                ))
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(if count > 0 { ACCENT } else { MUTED }))
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .when(!active, |d| d.truncate())
                            .child(identity.label()),
                    )
                    .when(active && count > 0, |d| {
                        d.child(div().mt_2().text_xs().child(format!(
                                "PIDs   {}",
                                app.pids
                                    .iter()
                                    .map(u32::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.observed = None;
                        s.expanded = (!active).then(|| identity.clone());
                        cx.notify()
                    })),
            );
            if active {
                if count > 0 {
                    body = body.child(self.socket_check(&app.identity, &app.pids, cx));
                }
                body = body.child(self.editor(&app.identity, &app.name, cx));
            }
        }
        if results.len() > self.limit {
            body = body.child(control("more", "Show more", false).on_click(cx.listener(
                |s, _, _, cx| {
                    s.limit += 40;
                    cx.notify()
                },
            )));
        }
        body
    }
}

impl Render for Device {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = div().flex().flex_wrap().items_center().gap_2().my_4();
        let alerts = self.usage.history.warnings();
        let active = self.plans.read(cx).active_count();
        for (i, label) in [
            "Networks",
            "Applications",
            "Routing lab",
            "Usage",
            "Setup",
            "Troubleshoot",
        ]
        .into_iter()
        .enumerate()
        {
            let title = if i == 2 && active > 0 {
                format!("Routing lab  ·  {active} active")
            } else {
                label.to_owned()
            };
            tabs = tabs.child(control(("device-tab", i), title, self.tab == i).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.tab = i;
                    if i == 5 {
                        s.journal.refresh();
                    }
                    cx.notify()
                }),
            ));
        }
        if self.sampled.is_some() && self.tab < 2 {
            let count = self.apps.iter().filter(|app| !app.pids.is_empty()).count();
            let links = self
                .links
                .iter()
                .filter(|l| self.internal || !l.info.internal)
                .count();
            tabs = tabs
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{links} visible links   ·   {count} running groups"
                )));
        }
        let (badge, detail, help) = match &self.source {
            _ if self.feed_error.is_some() => (
                "●  Updates stopped",
                "Discovery unavailable".to_owned(),
                "Reopen This device to retry.",
            ),
            Some(Source::Service { release, version }) => (
                "●  Service online",
                format!("Lane {release}   ·   Protocol {version}"),
                "Your user service shares live updates with this window. If it stops, Lane switches to direct discovery.",
            ),
            Some(Source::Direct { reason }) => (
                "●  Direct discovery",
                reason.clone(),
                "Lane is reading this device directly and retries automatically. Run lane daemon as your desktop user to share discovery.",
            ),
            None => (
                "Connecting…",
                "Looking for the Lane service".to_string(),
                "Direct discovery is available when the service is offline.",
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x111315))
            .text_color(rgb(0xf1f3f5))
            .text_sm()
            .p_6()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("This device"),
                    )
                    .child(
                        control(
                            "connection",
                            if self.show_connection {
                                format!("{badge}  ▴")
                            } else {
                                format!("{badge}  ▾")
                            },
                            self.feed_error.is_none()
                                && matches!(self.source, Some(Source::Service { .. })),
                        )
                        .text_xs()
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.show_connection = !s.show_connection;
                            cx.notify()
                        })),
                    ),
            )
            .child(div().mt_1().text_color(rgb(MUTED)).child(if self.tray {
                "Tray active   ·   Close to keep Lane in the tray   ·   Quit from the tray menu"
            } else {
                "Live inventory   ·   Rootless launches   ·   Host routes unchanged"
            }))
            .when(self.show_connection, |d| {
                d.child(
                    div()
                        .mt_3()
                        .p_3()
                        .rounded_lg()
                        .bg(rgb(PANEL))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .justify_between()
                                .items_center()
                                .child(div().font_weight(FontWeight::MEDIUM).child(detail))
                                .child(
                                    div().text_color(rgb(ACCENT)).text_xs().child(format!(
                                        "{} updates   ·   Local only",
                                        self.updates
                                    )),
                                ),
                        )
                        .child(div().text_xs().mt_1().text_color(rgb(MUTED)).child(help)),
                )
            })
            .child(tabs)
            .when(!alerts.is_empty(), |d| {
                d.child(div().mb_2().text_color(rgb(0xf3c978)).child(format!(
                    "Daily usage alert · {} reached the selected limit",
                    alerts.join(", ")
                )))
            })
            .child(
                div()
                    .id(("inventory", self.tab))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(if self.tab == 5 {
                        self.troubleshoot(cx)
                    } else if self.tab == 4 {
                        self.setup_panel(cx)
                    } else if self.tab == 3 {
                        self.usage_panel(cx)
                    } else if self.tab == 2 {
                        self.lab(cx)
                    } else if let Some(error) = &self.feed_error {
                        div().text_color(rgb(0xf87171)).child(error.clone())
                    } else if self.sampled.is_none() {
                        div().child("Reading local interfaces and applications…")
                    } else if self.tab == 0 {
                        self.networks(cx)
                    } else {
                        self.applications(cx)
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, rates};
    #[test]
    fn measures_elapsed_time_and_ignores_counter_resets() {
        assert_eq!(
            rates([100, 200], [200, 600], Duration::from_secs(2)),
            Some([50., 200.])
        );
        assert_eq!(rates([100, 200], [10, 300], Duration::from_secs(2)), None);
        assert_eq!(rates([0, 0], [1, 1], Duration::ZERO), None);
    }
}
