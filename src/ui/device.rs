use super::*;
use crate::discovery::{
    applications::{Application, Catalog, Identity},
    networks::{self, Interface},
};
use gpui_component::input::{Input, InputEvent};
use std::{
    io,
    time::{Duration, Instant},
};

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
    links: Vec<Link>,
    apps: Vec<Application>,
    search: Entity<InputState>,
    tab: usize,
    installed: bool,
    internal: bool,
    expanded: Option<Identity>,
    sampled: Option<Instant>,
    link_error: Option<String>,
    app_error: Option<String>,
    limit: usize,
}

impl Device {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        cx.spawn(async move |weak, cx| {
            let mut catalog = None;
            let mut round = 0;
            loop {
                if weak.upgrade().is_none() {
                    break;
                }
                let (time, links, apps, cache) = cx
                    .background_executor()
                    .spawn(async move {
                        let links = networks::discover();
                        let time = Instant::now();
                        let cache = catalog.unwrap_or_else(Catalog::load);
                        let apps = cache.running();
                        (time, links, apps, cache)
                    })
                    .await;
                round = (round + 1) % 10;
                catalog = (round != 0).then_some(cache);
                if weak
                    .update(cx, |s, cx| {
                        s.update_links(time, links);
                        s.app_error = apps.as_ref().err().map(ToString::to_string);
                        s.apps = apps.unwrap_or_default();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        })
        .detach();
        Self {
            links: vec![],
            apps: vec![],
            search,
            tab: 0,
            installed: false,
            internal: false,
            expanded: None,
            sampled: None,
            link_error: None,
            app_error: None,
            limit: 40,
        }
    }

    fn update_links(&mut self, time: Instant, result: io::Result<Vec<Interface>>) {
        self.link_error = result.as_ref().err().map(ToString::to_string);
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
                        time.duration_since(self.sampled?),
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
        self.sampled = Some(time);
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
        let mut visible = 0;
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
            body = body.child(card);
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
            div().child(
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
            "{} results  ·  Current user  ·  Select a row for process IDs",
            results.len()
        )));
        if results.is_empty() {
            return body.child("No matching applications. Try another search or filter.");
        }
        for (i, app) in results.iter().take(self.limit).enumerate() {
            let identity = app.identity.clone();
            let active = self.expanded.as_ref() == Some(&identity);
            let count = app.pids.len();
            let status = match count {
                0 => "Not detected".into(),
                1 => "1 process".into(),
                _ => format!("{count} processes"),
            };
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
                        s.expanded = (!active).then(|| identity.clone());
                        cx.notify()
                    })),
            );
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
        let mut tabs = div().flex().items_center().gap_2().my_4();
        for (i, label) in ["Networks", "Applications"].into_iter().enumerate() {
            tabs = tabs.child(control(("device-tab", i), label, self.tab == i).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.tab = i;
                    cx.notify()
                }),
            ));
        }
        if self.sampled.is_some() {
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
                        div()
                            .text_color(rgb(ACCENT))
                            .text_xs()
                            .child("●  Live  ·  Read only"),
                    ),
            )
            .child(div().mt_1().text_color(rgb(MUTED)).child(
                "Local Linux data refreshes every few seconds. Routing controls are disabled.",
            ))
            .child(tabs)
            .child(
                div()
                    .id(("inventory", self.tab))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(if self.sampled.is_none() {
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
