use crate::demo::{APPS, Demo, NETWORKS};
use crate::{
    demo::Traffic,
    graph::{graph, values},
};
use gpui::{prelude::*, *};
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

#[derive(Default)]
pub struct Dashboard {
    pub demo: Demo,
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
        let narrow = window.viewport_size().width < px(980.);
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
                    self.page == i,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.page = i;
                    s.editing = None;
                    cx.notify()
                })),
            );
        }
        let live = !self.hide_rates && self.page != 3;
        let mut body = div()
            .id("body")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .p_6()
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
                    .child(
                        div()
                            .text_color(rgb(ACCENT))
                            .child("●   Demo   ·   Simulated traffic"),
                    ),
            );
        if live && self.page != 5 {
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
        if matches!(self.page, 0 | 2 | 3) {
            let mut cards = div().flex().gap_3().mb_6();
            for (n, name) in NETWORKS.iter().enumerate() {
                let up = self.demo.online[n];
                let speed = self.demo.network_rate(n);
                let mut total = Traffic::default();
                for row in self.demo.totals {
                    total += row[n];
                }
                cards = cards.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(0x2b3036))
                        .bg(rgb(PANEL))
                        .p_4()
                        .child(div().text_lg().child(*name))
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
                        .when(self.page == 3, |d| d.child(values(total, false)))
                        .when(self.page != 3, |d| {
                            d.child(
                                control(
                                    ("net", n),
                                    if up { "Disconnect" } else { "Connect" },
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        s.demo.online[n] = !up;
                                        cx.notify()
                                    },
                                )),
                            )
                        }),
                );
            }
            body = body.child(cards);
        }
        if self.page == 5 {
            body = body.child(
                control(
                    "rates",
                    if self.hide_rates {
                        "Show live traffic"
                    } else {
                        "Hide live traffic"
                    },
                    true,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.hide_rates = !s.hide_rates;
                    cx.notify()
                })),
            );
        } else if self.page != 2 {
            body = body.child(div().mb_3().text_color(rgb(MUTED)).child(match self.page {
                3 => "SESSION TOTALS   ·   ↓ Downloaded    ↑ Uploaded",
                4 => "STRICT ASSIGNMENTS",
                _ => "ACTIVE APPLICATIONS",
            }));
            for (a, name) in APPS.iter().enumerate() {
                let rule = self.demo.rules[a];
                if self.page == 4 && rule.is_none() {
                    continue;
                }
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .mb_1()
                    .bg(rgb(PANEL))
                    .hover(|d| d.bg(rgb(0x1e2328)))
                    .child(
                        div()
                            .w(px(95.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(*name)
                            .when(self.page != 3 && self.demo.route(a).is_none(), |d| {
                                d.child(div().text_xs().text_color(rgb(0xf87171)).child("Blocked"))
                            }),
                    )
                    .when(!live, |d| d.child(div().flex_1()));
                if self.page == 3 {
                    let mut total = Traffic::default();
                    for sample in self.demo.totals[a] {
                        total += sample
                    }
                    row = row.child(div().w(px(215.)).child(values(total, false)));
                } else {
                    row = row.child(
                        control(
                            ("app", a),
                            format!("{}  ▾", rule.map_or("System default", |i| NETWORKS[i])),
                            self.editing == Some(a),
                        )
                        .w(px(148.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.editing = if s.editing == Some(a) { None } else { Some(a) };
                            cx.notify()
                        })),
                    );
                    if live {
                        let rate = self.demo.rate(a);
                        row = row.child(div().flex_1().min_w(px(88.)).child(graph(
                            &self.demo.apps[a],
                            rate,
                            if self.page == 1 { 70. } else { 36. },
                        )));
                        row = row.child(div().w(px(189.)).child(values(rate, true)));
                    }
                }
                body = body.child(row);
                if self.editing == Some(a) {
                    let mut menu = div().flex().flex_wrap().gap_1().mb_3();
                    for (i, label) in NETWORKS.into_iter().chain(["System default"]).enumerate() {
                        let choice = (i < NETWORKS.len()).then_some(i);
                        menu = menu.child(control(("option", i), label, rule == choice).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.demo.rules[a] = choice;
                                s.editing = None;
                                cx.notify()
                            }),
                        ));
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
    }
}
