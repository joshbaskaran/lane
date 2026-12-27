use super::*;
use crate::routing::{Decision, Policy};
use std::{collections::BTreeMap, net::IpAddr, process::Command};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    name: String,
    index: Option<u32>,
}
impl From<&Interface> for Target {
    fn from(n: &Interface) -> Self {
        Self {
            name: n.name.clone(),
            index: n.index,
        }
    }
}

#[derive(Clone)]
struct Plan {
    name: String,
    primary: Target,
    policy: Policy<Target>,
}

#[derive(Default)]
pub(crate) struct Plans {
    drafts: BTreeMap<Identity, Plan>,
    check: Check,
    show_details: bool,
}

#[derive(Default)]
enum Check {
    #[default]
    Idle,
    Running,
    Finished {
        success: bool,
        lines: Vec<String>,
    },
}

impl Plans {
    pub(super) fn primary(&self, key: &Identity) -> Option<&str> {
        self.drafts.get(key).map(|p| p.primary.name.as_str())
    }
    pub(super) fn assigned(&self, n: &Interface) -> Vec<(Identity, String)> {
        let target = Target::from(n);
        self.drafts
            .iter()
            .filter(|(_, plan)| plan.primary == target)
            .map(|(id, plan)| (id.clone(), plan.name.clone()))
            .collect()
    }

    pub(super) fn count(&self) -> usize {
        self.drafts.len()
    }
    fn assign(&mut self, key: Identity, name: String, primary: Target) {
        if self
            .drafts
            .get(&key)
            .is_some_and(|plan| plan.primary == primary)
        {
            return;
        }
        self.drafts.insert(
            key,
            Plan {
                name,
                primary,
                policy: Policy::Strict,
            },
        );
    }
    fn run(&mut self, cx: &mut Context<Self>) {
        if matches!(self.check, Check::Running) {
            return;
        }
        self.check = Check::Running;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async {
                    let result = std::env::current_exe()
                        .and_then(|exe| Command::new(exe).arg("validate-routing").output());
                    match result {
                        Ok(output) => {
                            let mut lines: Vec<_> = String::from_utf8_lossy(&output.stdout)
                                .lines()
                                .map(str::to_owned)
                                .collect();
                            if !output.status.success() {
                                let error = String::from_utf8_lossy(&output.stderr);
                                lines.push(if error.trim().is_empty() {
                                    output.status.to_string()
                                } else {
                                    error.trim().to_string()
                                });
                            }
                            Check::Finished {
                                success: output.status.success(),
                                lines,
                            }
                        }
                        Err(e) => Check::Finished {
                            success: false,
                            lines: vec![e.to_string()],
                        },
                    }
                })
                .await;
            let _ = weak.update(cx, |state, cx| {
                state.check = result;
                cx.notify()
            });
        })
        .detach();
    }
}

fn usable(ip: &IpAddr, v6: bool) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(addr) => !v6 && !addr.is_link_local(),
        IpAddr::V6(addr) => v6 && !addr.is_unicast_link_local(),
    }
}

impl Plan {
    fn preview(&self, links: &[Link], v6: bool, outage: bool) -> Option<Decision<Target>> {
        let state = |target: &Target| {
            if outage && target == &self.primary {
                return Some(false);
            }
            let Some(n) = links
                .iter()
                .map(|l| &l.info)
                .find(|n| n.name == target.name && n.index == target.index)
            else {
                return Some(false);
            };
            if !n.up || !n.running {
                return Some(false);
            }
            if n.addresses_unavailable {
                return None;
            }
            Some(n.addresses.iter().any(|ip| usable(ip, v6)))
        };
        if !state(&self.primary)?
            && let Policy::Backup(ref backup) = self.policy
        {
            state(backup)?;
        }
        Some(
            self.policy
                .resolve(&self.primary, |target| state(target) == Some(true)),
        )
    }
}

fn lab_observation(label: &'static str, detail: &'static str) -> Div {
    div()
        .flex()
        .items_start()
        .mt_2()
        .gap_2()
        .text_sm()
        .child(div().w(px(76.)).text_color(rgb(ACCENT)).child(label))
        .child(div().flex_1().child(detail))
}

fn preview_label(result: Option<Decision<Target>>) -> Div {
    let (label, color) = match result {
        None => ("Unknown".to_string(), MUTED),
        Some(Decision::Block) => ("Would block".into(), 0xfbbf24),
        Some(Decision::System) => ("System default".into(), 0x60a5fa),
        Some(Decision::Route(n)) => (n.name, ACCENT),
    };
    div().flex_1().text_color(rgb(color)).child(label)
}

impl Device {
    pub(super) fn editor(&self, key: &Identity, name: &str, cx: &Context<Self>) -> Div {
        let plan = self.plans.read(cx).drafts.get(key);
        let mut body = div()
            .p_4()
            .rounded_lg()
            .mb_2()
            .bg(rgb(PANEL))
            .text_xs()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mb_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Primary network"),
                    )
                    .child(
                        div()
                            .text_color(rgb(0xfbbf24))
                            .child("Preview only  ·  Session draft"),
                    ),
            );
        let mut networks = div().flex().flex_wrap().gap_2();
        let mut targets = vec![];
        for link in &self.links {
            let n = &link.info;
            if n.kind == "Loopback" || (n.internal && !self.internal) {
                continue;
            }
            let target = Target::from(n);
            let active = plan.is_some_and(|p| p.primary == target);
            let label = if n.up && n.running {
                n.name.clone()
            } else {
                format!("{}  ·  Down", n.name)
            };
            let id = key.clone();
            let title = name.to_owned();
            targets.push(target.clone());
            networks = networks.child(control(("primary", targets.len()), label, active).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.plans.update(cx, |plans, _| {
                        plans.assign(id.clone(), title.clone(), target.clone())
                    });
                    cx.notify();
                }),
            ));
        }
        if targets.is_empty() {
            networks =
                networks.child("No eligible links. Check Networks for additional interfaces.");
        }
        body = body.child(networks);
        let Some(plan) = plan else {
            return body.child(div().mt_3().text_color(rgb(MUTED)).child(
                "Choose a link to preview a strict assignment. Host traffic is unchanged.",
            ));
        };
        if !targets.contains(&plan.primary) {
            body = body.child(
                div()
                    .mt_2()
                    .text_color(rgb(0xfbbf24))
                    .child(format!("{} is missing or hidden.", plan.primary.name)),
            );
        }
        let mut policies = vec![
            (Policy::Strict, "Strict".into()),
            (Policy::Fallback, "System fallback".into()),
        ];
        if let Policy::Backup(backup) = &plan.policy
            && !targets.contains(backup)
        {
            policies.push((
                Policy::Backup(backup.clone()),
                format!("Backup · {} (missing or hidden)", backup.name),
            ));
        }
        for target in targets {
            if target != plan.primary {
                let label = format!("Backup · {}", target.name);
                policies.push((Policy::Backup(target), label));
            }
        }
        let mut choices = div().flex().flex_wrap().gap_2().mt_2();
        for (i, (policy, label)) in policies.into_iter().enumerate() {
            let id = key.clone();
            choices = choices.child(
                control(("behavior", i), label, plan.policy == policy).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.plans.update(cx, |state, _| {
                            if let Some(p) = state.drafts.get_mut(&id) {
                                p.policy = policy.clone()
                            }
                        });
                        cx.notify()
                    },
                )),
            );
        }
        let id = key.clone();
        body = body
            .child(div().mt_3().child("If the primary is unavailable"))
            .child(choices)
            .child(
                div()
                    .mt_4()
                    .flex()
                    .gap_2()
                    .text_color(rgb(MUTED))
                    .child(div().flex_1().child("Scenario"))
                    .child(div().flex_1().child("IPv4"))
                    .child(div().flex_1().child("IPv6")),
            );
        for (outage, label) in [(false, "Current links"), (true, "Primary down")] {
            let preview = |v6| {
                if self.link_error.is_some() || self.sampled.is_none() || self.feed_error.is_some()
                {
                    None
                } else {
                    plan.preview(&self.links, v6, outage)
                }
            };
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .mt_2()
                    .child(div().flex_1().child(label))
                    .child(preview_label(preview(false)))
                    .child(preview_label(preview(true))),
            );
        }
        body.child(
            div()
                .mt_3()
                .text_color(rgb(MUTED))
                .child("New connections only · Reachability and DNS are unverified."),
        )
        .child(
            div()
                .mt_1()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("If your address changes, existing connections may need to reconnect."),
        )
        .child(
            control("remove-plan", "Remove draft", false)
                .mt_3()
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.plans.update(cx, |state, _| {
                        state.drafts.remove(&id);
                    });
                    cx.notify();
                })),
        )
    }

    pub(super) fn lab(&self, cx: &mut Context<Self>) -> Div {
        let plans = self.plans.read(cx);
        let (label, color) = match plans.check {
            Check::Idle => ("Run isolated checks", ACCENT),
            Check::Running => ("Checking…", MUTED),
            Check::Finished { success: true, .. } => ("Passed  ·  Run again", ACCENT),
            Check::Finished { success: false, .. } => ("Incomplete  ·  Retry", 0xfbbf24),
        };
        let summary = match &plans.check {
            Check::Idle => {
                "Check link switches, address changes and shared DNS over TLS and HTTPS.".to_owned()
            }
            Check::Running => "Checking IPv4 and IPv6 on disposable links…".to_owned(),
            Check::Finished { lines, success } => {
                let passed = lines
                    .iter()
                    .filter(|line| line.starts_with("PASS  "))
                    .count();
                let status = if *success {
                    "Complete"
                } else {
                    "Stopped early"
                };
                format!("{status}  ·  {passed} checks passed")
            }
        };
        let mut card = div()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(0x30363a))
            .rounded_lg()
            .p_4()
            .mb_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_lg().child("Isolated routing checks"))
                    .child(
                        control("run-lab", label, false)
                            .text_color(rgb(color))
                            .on_click(cx.listener(|s, _, _, cx| s.plans.update(cx, Plans::run))),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).mt_2().child(summary))
            .child(
                div()
                    .mt_2()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Lab only · No desktop apps are launched or rerouted."),
            );
        if let Check::Finished { lines, success } = &plans.check {
            if *success {
                card = card.child(
                    div()
                        .mt_3()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(0x202c30))
                        .child("What the lab observed")
                        .child(lab_observation("Same IP", "Open TCP queued data during the outage and delivered it after recovery."))
                        .child(lab_observation("New IP", "The lab blocked the old source. Reconnecting used the new address."))
                        .child(lab_observation("DNS", "Local test resolvers stayed separate. The alternate resolver was blocked."))
                        .child(lab_observation("Encrypted", "Two clients shared a test resolver. DNS over TLS and HTTPS resumed after recovery."))
                        .child(div().mt_2().text_sm().text_color(rgb(MUTED)).child("Your device’s resolver and apps were not tested.")),

                );
                let toggle = if plans.show_details {
                    "Hide individual checks"
                } else {
                    "Show individual checks"
                };
                card = card.child(control("lab-details", toggle, false).mt_2().on_click(
                    cx.listener(|s, _, _, cx| {
                        s.plans.update(cx, |state, cx| {
                            state.show_details = !state.show_details;
                            cx.notify();
                        });
                        cx.notify();
                    }),
                ));
            }
            if !success || plans.show_details {
                for line in lines {
                    let (text, color) = match line.strip_prefix("PASS  ") {
                        Some(text) => (format!("✓   {text}"), ACCENT),
                        None => (line.clone(), 0xfbbf24),
                    };
                    card = card.child(div().mt_2().text_sm().text_color(rgb(color)).child(text));
                }
            }
        }
        let mut body = div()
            .child(card)
            .child(
                div()
                    .text_lg()
                    .child(format!("Assignment drafts  ·  {}", plans.count())),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .mt_1()
                    .mb_3()
                    .child("Preview only · Drafts last until you close this window."),
            );
        body = body.child(
            control("choose-app", "Choose an application  ›", true)
                .mb_3()
                .on_click(cx.listener(|s, _, _, cx| {
                    s.tab = 1;
                    cx.notify()
                })),
        );
        for (i, (id, plan)) in plans.drafts.iter().enumerate() {
            let active = self.expanded.as_ref() == Some(id);
            let key = id.clone();
            let mode = match plan.policy {
                Policy::Strict => "Strict",
                Policy::Backup(_) => "Priority",
                Policy::Fallback => "Fallback",
            };
            body = body.child(
                control(
                    ("plan", i),
                    format!(
                        "{}    →    {}     ·     {mode}",
                        plan.name, plan.primary.name
                    ),
                    active,
                )
                .mb_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(id.label()),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.expanded = (!active).then(|| key.clone());
                    cx.notify()
                })),
            );
            if active {
                body = body.child(self.editor(id, &plan.name, cx));
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Identity, Interface, Link, Plan, Plans, Policy, Target, Traffic};

    fn link(name: &str, index: u32, ip: &str) -> Link {
        Link {
            info: Interface {
                name: name.into(),
                index: Some(index),
                up: true,
                running: true,
                addresses: vec![ip.parse().unwrap()],
                ..Default::default()
            },
            rates: None,
            history: [Traffic::default(); crate::demo::WINDOW],
            available: 0,
        }
    }

    #[test]
    fn same_display_name_does_not_merge_plans() {
        let mut plans = Plans::default();
        let a = Identity::Executable("/opt/a/browser".into());
        let b = Identity::Executable("/opt/b/browser".into());
        let first = Target {
            name: "eth0".into(),
            index: Some(1),
        };
        let second = Target {
            name: "wlan0".into(),
            index: Some(2),
        };
        plans.assign(a.clone(), "Browser".into(), first);
        plans.assign(b.clone(), "Browser".into(), second.clone());
        assert_eq!(plans.count(), 2);
        assert_eq!(plans.primary(&a), Some("eth0"));
        plans.drafts.get_mut(&a).unwrap().policy = Policy::Fallback;
        plans.assign(a.clone(), "Browser".into(), second);
        assert_eq!(plans.drafts[&a].policy, Policy::Strict);
        assert_eq!(plans.primary(&b), Some("wlan0"));
    }

    #[test]
    fn preview_distinguishes_families_outages_and_replaced_links() {
        let mut links = [link("eth0", 1, "192.0.2.2"), link("wifi", 2, "2001:db8::2")];
        let primary = Target::from(&links[0].info);
        let secondary = Target::from(&links[1].info);
        let plan = Plan {
            name: "Browser".into(),
            primary: primary.clone(),
            policy: Policy::Backup(secondary.clone()),
        };
        assert_eq!(
            plan.preview(&links, false, false),
            Some(Decision::Route(primary))
        );
        assert_eq!(
            plan.preview(&links, true, false),
            Some(Decision::Route(secondary))
        );
        assert_eq!(plan.preview(&links, false, true), Some(Decision::Block));
        links[0].info.addresses_unavailable = true;
        assert_eq!(plan.preview(&links, false, false), None);
        links[0].info.index = Some(3);
        assert_eq!(plan.preview(&links, false, false), Some(Decision::Block));
        links[1].info.addresses = vec!["fe80::1".parse().unwrap()];
        assert_eq!(plan.preview(&links, true, false), Some(Decision::Block));
    }
}
