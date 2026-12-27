use crate::demo::{APPS, Demo, NETWORKS};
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
const BLUE: u32 = 0x60a5fa;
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div()
            .flex()
            .flex_col()
            .gap_2()
            .bg(rgb(PANEL))
            .p_3()
            .w(px(if self.compact { 72. } else { 192. }))
            .child(
                control(
                    "collapse",
                    if self.compact {
                        "»"
                    } else {
                        "Lane                  «"
                    },
                    true,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.compact = !s.compact;
                    cx.notify()
                })),
            );
        for (i, label) in PAGES.iter().enumerate() {
            nav = nav.child(
                control(
                    ("page", i),
                    if self.compact { &label[..1] } else { label },
                    self.page == i,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.page = i;
                    s.editing = None;
                    cx.notify()
                })),
            );
        }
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
                            .child("DEMO   /   Simulated traffic"),
                    ),
            );
        if matches!(self.page, 0 | 2 | 3) {
            let mut cards = div().flex().gap_3().mb_6();
            for (n, name) in NETWORKS.iter().enumerate() {
                let up = self.demo.online[n];
                let speed: u64 = (0..APPS.len())
                    .filter(|a| self.demo.route(*a) == Some(n))
                    .map(|a| self.demo.rate(a))
                    .sum();
                let total: u64 = self.demo.downloaded.iter().map(|row| row[n]).sum();
                cards = cards.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .rounded_lg()
                        .bg(rgb(PANEL))
                        .p_4()
                        .child(div().text_lg().child(*name))
                        .child(
                            div()
                                .text_color(rgb(if up { ACCENT } else { 0xf87171 }))
                                .child(if up { "●  Connected" } else { "○  Offline" }),
                        )
                        .when(!self.hide_rates || self.page == 3, |d| {
                            d.child(div().text_color(rgb(BLUE)).child(if self.page == 3 {
                                format!("{:.2} MB", total as f64 / 1000.)
                            } else {
                                format!("↓ {speed} KB/s")
                            }))
                        })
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
                        "Show live speeds"
                    } else {
                        "Hide live speeds"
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
                3 => "DOWNLOADED THIS SESSION",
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
                    .child(div().flex_1().child(*name));
                if self.page == 3 {
                    let total: u64 = self.demo.downloaded[a].iter().sum();
                    row = row.child(format!("{:.2} MB", total as f64 / 1000.));
                } else {
                    row = row.child(
                        control(
                            ("app", a),
                            format!("{}  ▾", rule.map_or("System default", |i| NETWORKS[i])),
                            self.editing == Some(a),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.editing = if s.editing == Some(a) { None } else { Some(a) };
                            cx.notify()
                        })),
                    );
                    if self.demo.route(a).is_none() {
                        row = row.child(div().text_color(rgb(0xf87171)).child("Blocked"))
                    } else if !self.hide_rates {
                        row = row.child(
                            div()
                                .w(px(112.))
                                .text_color(rgb(BLUE))
                                .child(format!("↓ {} KB/s", self.demo.rate(a))),
                        )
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
