use super::*;

impl Device {
    pub(super) fn setup_panel(&self, cx: &mut Context<Self>) -> Div {
        let missing = self
            .checks
            .iter()
            .filter(|r| r.required && !r.available)
            .count();
        let mut requirements = div().p_4().bg(rgb(PANEL)).rounded_lg().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("01    Check launch requirements"),
                )
                .child(
                    control("setup-refresh", "Check again", false).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.checks = crate::setup::checks();
                            cx.notify();
                        },
                    )),
                ),
        );
        requirements = requirements.child(
            div()
                .mt_1()
                .text_color(rgb(if missing == 0 { ACCENT } else { 0xf3c978 }))
                .child(if missing == 0 {
                    "Required tools and device found".into()
                } else {
                    format!("{missing} missing requirements · You can still inspect this device")
                }),
        );
        let mut found = div().mt_2().flex().flex_wrap().gap_2();
        for check in &self.checks {
            if check.available {
                found = found.child(
                    div()
                        .text_xs()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .bg(rgb(0x173934))
                        .text_color(rgb(ACCENT))
                        .child(check.name.trim_start_matches("/usr/bin/")),
                );
            } else {
                requirements = requirements.child(div().mt_2().child(format!(
                    "{}  ·  {}  ·  {}",
                    if check.required {
                        "Missing"
                    } else {
                        "Optional"
                    },
                    check.name,
                    check.guidance
                )));
            }
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(requirements.child(found));
        for (tab, title, note, action) in [
            (
                2,
                "02    Test isolated routing",
                "Run disposable checks before a real launch. These leave host routes unchanged and do not test your internet connection.",
                "Routing lab",
            ),
            (
                1,
                "03    Launch a closed app",
                "Pick an installed native app and review its network. Use Strict for a VPN. A named backup can send traffic outside the VPN.",
                "Installed apps",
            ),
            (
                3,
                "04    Choose what to save",
                "Recording is optional. For background usage, run lane daemon under your account and enable recording and Background.",
                "Usage settings",
            ),
        ] {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .bg(rgb(PANEL))
                    .rounded_lg()
                    .child(
                        div()
                            .flex_1()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().mt_1().text_color(rgb(MUTED)).child(note)),
                    )
                    .child(
                        control(("setup-step", tab), action, false).on_click(cx.listener(
                            move |s, _, _, cx| {
                                s.tab = tab;
                                if tab == 1 {
                                    s.installed = true;
                                    s.expanded = None;
                                    s.limit = 40;
                                }
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        body
    }
}
