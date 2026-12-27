use super::*;
use gpui_component::input::Input;

const COLORS: [u32; 5] = [ACCENT, 0x60a5fa, 0xb197fc, 0xfbbf24, 0xfb7185];
const ICONS: [&str; 5] = ["▣", "◎", "◇", "⌂", "◈"];
const LINKS: [(&str, &str, &str, &str); 3] = [
    ("enp5s0", "192.168.1.24", "192.168.1.1", "192.168.1.1"),
    ("wlp3s0", "192.168.8.12", "192.168.8.1", "192.168.8.1"),
    ("wg0", "10.8.0.4", "10.8.0.1", "10.8.0.2"),
];

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Profile {
    pub name: String,
    pub color: u32,
    icon: String,
}
impl Profile {
    pub fn valid(profiles: &[Self]) -> bool {
        profiles.iter().enumerate().all(|(i, p)| {
            validate(profiles, i, &p.name).is_ok()
                && COLORS.contains(&p.color)
                && ICONS.contains(&p.icon.as_str())
        })
    }
    pub fn new(n: usize) -> Self {
        Self {
            name: NETWORKS[n].into(),
            color: COLORS[n],
            icon: ICONS[n].into(),
        }
    }
}

fn validate(profiles: &[Profile], n: usize, value: &str) -> Result<String, &'static str> {
    let name = value.trim();
    if name.is_empty() || name.chars().count() > 18 || name.chars().any(char::is_control) {
        return Err("Use 1–18 visible characters.");
    }
    if profiles
        .iter()
        .enumerate()
        .any(|(i, p)| i != n && p.name.to_lowercase() == name.to_lowercase())
        || NETWORKS
            .iter()
            .enumerate()
            .any(|(i, label)| i != n && name.eq_ignore_ascii_case(label))
        || ["System default", "All networks"]
            .iter()
            .any(|label| name.eq_ignore_ascii_case(label))
    {
        return Err("Choose a different network name.");
    }
    Ok(name.to_string())
}

impl Dashboard {
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.profiles.iter().map(|p| p.name.as_str())
    }

    pub(super) fn network_title(
        &self,
        n: usize,
        p: &Profile,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(("inspect", n))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xl()
                    .text_color(rgb(p.color))
                    .child(p.icon.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.name.clone()),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(LINKS[n].0)),
            )
            .child("›")
            .hover(|d| d.text_color(rgb(ACCENT)))
            .on_click(cx.listener(move |s, _, window, cx| {
                s.selected = None;
                s.editing = None;
                s.name_error = None;
                s.inspector = if s.inspector == Some(n) {
                    None
                } else {
                    Some(n)
                };
                s.rename.update(cx, |input, cx| {
                    input.set_value(s.profiles[n].name.clone(), window, cx)
                });
                cx.notify();
            }))
    }

    pub(super) fn network_panel(&self, n: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.profiles[n];
        let (interface, ip, gateway, dns) = LINKS[n];
        let mut panel = div()
            .id(("network-panel", n))
            .w(px(294.))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(p.color))
            .p_5()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_lg()
                            .text_color(rgb(p.color))
                            .child(p.name.clone()),
                    )
                    .child(
                        control("close-network", "Close", false).on_click(cx.listener(
                            |s, _, _, cx| {
                                s.inspector = None;
                                cx.notify()
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(format!("{}  ·  {}", NETWORKS[n], interface)),
            )
            .child(div().mt_4().mb_2().child("Personalize"))
            .child(Input::new(&self.rename))
            .when_some(self.name_error, |d, e| {
                d.child(div().text_xs().text_color(rgb(0xf87171)).child(e))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .mt_2()
                    .child(control("apply-name", "Rename", true).on_click(cx.listener(
                        move |s, _, _, cx| {
                            match validate(&s.profiles, n, &s.rename.read(cx).value()) {
                                Ok(name) => {
                                    s.profiles[n].name = name;
                                    s.save();
                                    s.name_error = None;
                                }
                                Err(error) => s.name_error = Some(error),
                            }
                            cx.notify()
                        },
                    )))
                    .child(
                        control("reset-profile", "Reset", false).on_click(cx.listener(
                            move |s, _, window, cx| {
                                s.profiles[n] = Profile::new(n);
                                s.save();
                                s.name_error = None;
                                s.rename.update(cx, |input, cx| {
                                    input.set_value(NETWORKS[n], window, cx)
                                });
                                cx.notify()
                            },
                        )),
                    ),
            );
        let mut colors = div().flex().justify_between().mt_3();
        let mut icons = div().flex().justify_between().mt_2();
        for (i, color) in COLORS.into_iter().enumerate() {
            colors = colors.child(
                control(
                    ("color", i),
                    if color == p.color { "◉" } else { "●" },
                    color == p.color,
                )
                .text_color(rgb(color))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.profiles[n].color = color;
                    s.save();
                    cx.notify()
                })),
            );
            let icon = ICONS[i];
            icons = icons.child(
                control(("icon", i), icon, p.icon == icon).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.profiles[n].icon = icon.into();
                        s.save();
                        cx.notify()
                    },
                )),
            );
        }
        panel =
            panel
                .child(colors)
                .child(icons)
                .child(div().mt_5().child(if self.demo.online[n] {
                    "Connected"
                } else {
                    "Offline"
                }));
        for (label, value) in [("IPv4", ip), ("Gateway", gateway), ("DNS", dns)] {
            panel = panel.child(
                div()
                    .mt_1()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(label)
                    .child(if self.demo.online[n] { value } else { "—" }),
            );
        }
        if !self.hide_rates {
            let rate = self.demo.network_rate(n);
            panel = panel
                .child(div().mt_4().child("Live traffic  ·  60 seconds"))
                .child(graph(&self.demo.networks[n], rate, 72.))
                .child(values(rate, true));
        }
        let mut total = Traffic::default();
        for row in self.demo.totals {
            total += row[n];
        }
        panel = panel
            .child(div().mt_4().mb_1().child("Session usage"))
            .child(values(total, false));
        let apps: Vec<_> = (0..APPS.len())
            .filter(|&a| self.demo.route(a) == Some(n) || self.demo.rules[a] == Some(n))
            .collect();
        panel = panel.child(
            div()
                .mt_4()
                .mb_2()
                .child(format!("Applications  ·  {}", apps.len())),
        );
        for a in apps {
            let status = if self.demo.route(a).is_none() {
                "Blocked"
            } else if self.demo.rules[a].is_some() {
                self.policy_label(a)
            } else {
                "Default"
            };
            panel = panel.child(
                control(
                    ("linked", a),
                    format!("{}  ·  {}  ›", APPS[a], status),
                    false,
                )
                .mb_1()
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.inspector = None;
                    s.selected = Some(a);
                    s.editing = None;
                    cx.notify()
                })),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::{Profile, validate};
    #[test]
    fn aliases_are_trimmed_unique_and_reset_safe() {
        let mut profiles = [Profile::new(0), Profile::new(1), Profile::new(2)];
        profiles[0].name = validate(&profiles, 0, "  Office ").unwrap();
        assert_eq!(profiles[0].name, "Office");
        for bad in [
            "office",
            "Ethernet",
            "System default",
            " ",
            "1234567890123456789",
        ] {
            assert!(validate(&profiles, 1, bad).is_err());
        }
    }
}
