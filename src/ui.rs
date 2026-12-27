mod applications;
pub(crate) mod device;
pub(crate) mod networks;
mod settings;
mod usage;
use crate::demo::{APPS, Demo, NETWORKS};
use crate::filter::Filter;
use crate::{
    demo::Traffic,
    graph::{graph, values},
};
use gpui::{prelude::*, *};
use gpui_component::input::InputState;
const PAGES: [&str; 6] = [
    "Overview",
    "Applications",
    "Networks",
    "Usage",
    "Rules",
    "Settings",
];
const PANEL: u32 = 0x181b1e;
const ACCENT: u32 = 0x2dd4bf;
const MUTED: u32 = 0x9ba4ae;

pub struct Dashboard {
    pub demo: Demo,
    device: Option<Entity<device::Device>>,
    plans: Entity<device::Plans>,
    store: crate::storage::Store,
    record: bool,
    retention: i64,
    confirm_clear: bool,
    selected: Option<usize>,
    profiles: [networks::Profile; 3],
    inspector: Option<usize>,
    rename: Entity<InputState>,
    name_error: Option<&'static str>,
    usage: usage::Usage,
    search: Entity<InputState>,
    filter: Filter,
    network: Option<usize>,
    page: usize,
    compact: bool,
    hide_rates: bool,
    editing: Option<usize>,
}

fn control(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .rounded_md()
        .px_3()
        .py_2()
        .bg(rgb(if active { 0x173934 } else { 0x202428 }))
        .text_color(rgb(if active { ACCENT } else { 0xd7dce0 }))
        .hover(|s| s.bg(rgb(0x304043)))
        .child(label.into())
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let available = window.viewport_size().width
            - px(if self.selected.is_some() || self.inspector.is_some() {
                294.
            } else {
                0.
            });
        let narrow = available < px(890.);
        let tight = available < px(780.);
        let compact = self.compact || narrow;
        let mut nav = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_shrink_0()
            .border_r_1()
            .border_color(rgb(0x292e33))
            .bg(rgb(PANEL))
            .p_3()
            .w(px(if compact { 72. } else { 192. }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb_4()
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Lane"),
                        )
                    })
                    .when(narrow, |d| {
                        d.child(div().px_3().text_color(rgb(ACCENT)).child("◈"))
                    })
                    .when(!narrow, |d| {
                        d.child(
                            control("collapse", if compact { "»" } else { "«" }, true).on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.compact = !s.compact;
                                    s.save();
                                    cx.notify()
                                }),
                            ),
                        )
                    }),
            );
        for (i, label) in PAGES.iter().enumerate() {
            nav = nav.child(
                control(
                    ("page", i),
                    if compact {
                        ["◫", "▦", "◎", "↕", "≡", "⚙"][i]
                    } else {
                        label
                    },
                    self.device.is_none() && self.page == i,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.device = None;
                    s.page = i;
                    s.confirm_clear = false;
                    s.inspector = None;
                    s.selected = None;
                    s.editing = None;
                    cx.notify()
                })),
            );
        }
        nav = nav.child(
            div()
                .mt_3()
                .border_t_1()
                .border_color(rgb(0x30363a))
                .pt_3()
                .child(
                    control(
                        "device",
                        if compact { "◉" } else { "◉   This device" },
                        self.device.is_some(),
                    )
                    .on_click(cx.listener(|s, _, window, cx| {
                        s.selected = None;
                        s.inspector = None;
                        s.editing = None;
                        if s.device.is_none() {
                            s.device =
                                Some(cx.new(|cx| {
                                    device::Device::with_plans(window, cx, s.plans.clone())
                                }));
                        }
                        cx.notify();
                    })),
                ),
        );
        if let Some(device) = &self.device {
            return div()
                .size_full()
                .flex()
                .bg(rgb(0x111315))
                .text_color(rgb(0xf1f3f5))
                .text_sm()
                .child(nav)
                .child(div().flex_1().min_w_0().h_full().child(device.clone()));
        }
        let live = !self.hide_rates && self.page != 3;
        let mut body = div()
            .id(("body", self.page))
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .p(if tight { px(14.) } else { px(24.) })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .mb_5()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(PAGES[self.page]),
                    )
                    .child(div().text_color(rgb(ACCENT)).text_xs().child(if tight {
                        "●  Demo"
                    } else {
                        "●   Demo   ·   Simulated traffic"
                    })),
            );
        if live && self.page < 3 && !tight {
            body = body.child(
                div()
                    .flex()
                    .gap_4()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .mb_3()
                    .child("Last 60 seconds")
                    .child(
                        div()
                            .text_color(rgb(crate::graph::DOWN))
                            .child("↓ Download above"),
                    )
                    .child(
                        div()
                            .text_color(rgb(crate::graph::UP))
                            .child("↑ Upload below"),
                    )
                    .child("Independent scales"),
            );
        }
        if matches!(self.page, 0 | 2) {
            let mut cards = div().flex().when(tight, |d| d.flex_col()).gap_3().mb_6();
            for (n, profile) in self.profiles.iter().enumerate() {
                let up = self.demo.online[n];
                let speed = self.demo.network_rate(n);
                cards = cards.child(
                    div()
                        .when(!tight, |d| d.flex_1())
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(0x2b3036))
                        .bg(rgb(PANEL))
                        .p_4()
                        .child(self.network_title(n, profile, cx))
                        .child(
                            div()
                                .text_color(rgb(if up { ACCENT } else { 0xf87171 }))
                                .child(if up { "●  Connected" } else { "○  Offline" }),
                        )
                        .when(live, |d| {
                            d.child(graph(
                                &self.demo.networks[n],
                                speed,
                                if self.page == 2 { 140. } else { 64. },
                            ))
                            .child(values(speed, true))
                        })
                        .child(
                            control(("net", n), if up { "Disconnect" } else { "Connect" }, false)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.demo.online[n] = !up;
                                    cx.notify()
                                })),
                        ),
                );
            }
            body = body.child(cards);
        }
        if let Some(error) = &self.store.error {
            body = body.child(
                div()
                    .text_color(rgb(0xf87171))
                    .mb_3()
                    .child(format!("Changes are only in memory. {error}")),
            );
        }
        if self.page == 3 {
            body = body.child(self.analytics(cx));
        } else if self.page == 5 {
            body = body.child(self.settings(cx));
        } else if self.page == 4 {
            body = body.child(self.rule_list(cx));
        } else if self.page != 2 {
            let results = if self.page == 1 {
                self.matches(cx)
            } else {
                (0..APPS.len()).collect()
            };
            if self.page == 1 {
                body = body.child(self.toolbar(results.len(), cx));
            } else {
                body = body.child(
                    div()
                        .mb_3()
                        .text_color(rgb(MUTED))
                        .child("ACTIVE APPLICATIONS"),
                );
            }
            if results.is_empty() {
                body = body.child(
                    div()
                        .rounded_lg()
                        .bg(rgb(PANEL))
                        .p_6()
                        .text_color(rgb(MUTED))
                        .child("No matching applications. Clear the filters or try another name."),
                );
            }
            for a in results {
                let name = APPS[a];
                let rule = self.demo.rules[a];
                let selected = self.selected == Some(a);
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .mb_1()
                    .bg(rgb(if selected { 0x173934 } else { PANEL }))
                    .hover(|d| d.bg(rgb(0x253033)))
                    .child(
                        div()
                            .id(("details-button", a))
                            .cursor_pointer()
                            .hover(|d| d.text_color(rgb(ACCENT)))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.inspector = None;
                                s.selected = if selected { None } else { Some(a) };
                                s.editing = None;
                                cx.notify();
                            }))
                            .w(px(105.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{}  ›", name))
                            .when(self.demo.route(a).is_none(), |d| {
                                d.child(div().text_xs().text_color(rgb(0xf87171)).child("Blocked"))
                            }),
                    )
                    .when(!live || tight, |d| d.child(div().flex_1()));
                row = row.child(
                    control(
                        ("app", a),
                        format!(
                            "{}  ▾",
                            rule.map_or("System default", |i| self.profiles[i].name.as_str())
                        ),
                        self.editing == Some(a),
                    )
                    .w(px(148.))
                    .truncate()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.editing = if s.editing == Some(a) { None } else { Some(a) };
                        cx.notify()
                    })),
                );
                if live && !tight {
                    let rate = self.demo.rate(a);
                    row = row.child(div().flex_1().min_w(px(88.)).child(graph(
                        &self.demo.apps[a],
                        rate,
                        if self.page == 1 { 70. } else { 36. },
                    )));
                    row = row.child(div().w(px(189.)).child(values(rate, true)));
                }
                body = body.child(row);
                if tight && live {
                    let rate = self.demo.rate(a);
                    body = body.child(
                        div()
                            .px_3()
                            .pb_3()
                            .mb_2()
                            .child(graph(&self.demo.apps[a], rate, 40.))
                            .child(values(rate, true)),
                    );
                }
                if self.editing == Some(a) {
                    let mut menu = div().flex().flex_wrap().gap_1().mb_3();
                    for (i, label) in self.names().chain(["System default"]).enumerate() {
                        let choice = (i < NETWORKS.len()).then_some(i);
                        menu = menu.child(
                            control(("option", i), label.to_string(), rule == choice).on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.demo.assign(a, choice);
                                    s.save();
                                    s.editing = None;
                                    cx.notify()
                                }),
                            ),
                        );
                    }
                    body = body.child(menu);
                }
            }
        }
        div()
            .size_full()
            .flex()
            .bg(rgb(0x111315))
            .text_color(rgb(0xf1f3f5))
            .text_sm()
            .child(nav)
            .child(body)
            .when_some(self.inspector, |d, n| d.child(self.network_panel(n, cx)))
            .when_some(self.selected, |d, a| d.child(self.details(a, cx)))
    }
}
