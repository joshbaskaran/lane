mod guard;
mod preferences;
mod sessions;
use super::*;
use crate::launch::usable;
use crate::routing::{Decision, Policy};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader},
    process::Command,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Target {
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

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Plan {
    name: String,
    primary: Target,
    policy: Policy<Target>,
}

#[derive(Default)]
pub(crate) struct Plans {
    guard: guard::Guard,
    revision: i64,
    save_error: bool,
    default_link: Option<Target>,
    drafts: BTreeMap<Identity, Plan>,
    sessions: BTreeMap<Identity, sessions::Session>,
    review: Option<(Identity, Plan)>,
    check: Check,
    report: Report,
    show_details: bool,
}

#[derive(Default)]
enum Check {
    #[default]
    Idle,
    Running,
    Finished(bool),
}

#[derive(Default)]
struct Report {
    passed: Vec<String>,
    errors: Vec<String>,
}

impl Report {
    fn record(&mut self, line: String) {
        if let Some(detail) = line.strip_prefix("PASS  ") {
            self.passed.push(detail.to_owned());
        } else if !line.is_empty() {
            self.errors.push(line);
        }
    }

    fn finish(&mut self, result: io::Result<std::process::ExitStatus>) -> Check {
        match result {
            Ok(status) if status.success() && !self.passed.is_empty() && self.errors.is_empty() => {
                return Check::Finished(true);
            }
            Ok(status) if self.errors.is_empty() => {
                self.errors.push(format!("No complete result ({status})"))
            }
            Err(error) => self.errors.push(error.to_string()),
            _ => {}
        }
        Check::Finished(false)
    }
}

// Merge both output streams so a verbose failure cannot fill a second pipe.
fn run_lab(output: async_channel::Sender<String>) -> io::Result<std::process::ExitStatus> {
    let (reader, writer) = io::pipe()?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("validate-routing")
        .stderr(writer.try_clone()?)
        .stdout(writer)
        .spawn()?;
    let read = BufReader::new(reader).lines().try_for_each(|line| {
        let _ = output.send_blocking(line?);
        Ok::<_, io::Error>(())
    });
    let status = child.wait()?;
    read?;
    Ok(status)
}

impl Plans {
    fn saved_label(&self) -> String {
        if self.save_error {
            return "Unsaved · Reopen Lane to reload preferences".into();
        }
        let count = self.count();
        let noun = if count == 1 {
            "exception"
        } else {
            "exceptions"
        };
        if self.revision == 0 {
            return "No saved policy".into();
        }
        format!("Saved revision {}  ·  {count} {noun}", self.revision)
    }

    fn set_default(&mut self, target: Option<Target>) {
        if self.default_link != target {
            self.default_link = target;
            self.review = None;
        }
    }

    fn effective(&self, key: &Identity, name: &str) -> Option<Plan> {
        self.drafts.get(key).cloned().or_else(|| {
            Some(Plan {
                primary: self.default_link.clone()?,
                name: name.to_owned(),
                policy: Policy::Strict,
            })
        })
    }

    pub(super) fn primary(&self, key: &Identity) -> Option<&str> {
        self.drafts
            .get(key)
            .map(|p| p.primary.name.as_str())
            .or_else(|| self.default_link.as_ref().map(|t| t.name.as_str()))
    }
    pub(super) fn primary_index(&self, key: &Identity) -> Option<u32> {
        self.drafts
            .get(key)
            .map(|plan| &plan.primary)
            .or(self.default_link.as_ref())
            .and_then(|target| target.index)
    }

    pub(super) fn overridden(&self, key: &Identity) -> bool {
        self.drafts.contains_key(key)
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
        self.review = None;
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
        self.report = Report::default();
        cx.notify();
        let (tx, rx) = async_channel::unbounded();
        let task = cx.background_executor().spawn(async move { run_lab(tx) });
        cx.spawn(async move |weak, cx| {
            while let Ok(line) = rx.recv().await {
                let _ = weak.update(cx, |state, cx| {
                    state.report.record(line);
                    cx.notify();
                });
            }
            let result = task.await;
            let _ = weak.update(cx, |state, cx| {
                state.check = state.report.finish(result);
                use crate::diagnostics::{Kind, record};
                record(
                    if matches!(state.check, Check::Finished(true)) {
                        Kind::LabPassed
                    } else {
                        Kind::LabFailed
                    },
                    None,
                    None,
                );
                cx.notify()
            });
        })
        .detach();
    }
}

impl Plan {
    fn preview(&self, links: &[Link], v6: bool, outage: bool) -> Option<Decision<Target>> {
        let interfaces = links
            .iter()
            .map(|l| &l.info)
            .filter(|link| !outage || link.name != self.primary.name);
        self.resolve(interfaces, v6)
    }

    fn resolve<'a>(
        &self,
        interfaces: impl Iterator<Item = &'a Interface> + Clone,
        v6: bool,
    ) -> Option<Decision<Target>> {
        for target in std::iter::once(&self.primary).chain(match &self.policy {
            Policy::Backup(backup) => Some(backup),
            _ => None,
        }) {
            if let Some(link) = interfaces.clone().find(|l| l.name == target.name) {
                if target.index != link.index {
                    return Some(Decision::Block);
                }
                if link.up && link.running && link.addresses_unavailable {
                    return None;
                }
            }
        }
        let policy = match &self.policy {
            Policy::Strict => Policy::Strict,
            Policy::Fallback => Policy::Fallback,
            Policy::Backup(b) => Policy::Backup(b.name.as_str()),
        };
        // Pick the launch network once. A missing family never silently
        // switches to the backup while the primary is still usable.
        match crate::launch::select(interfaces, &self.primary.name, policy) {
            Ok(link) if link.addresses.iter().any(|ip| usable(ip, v6)) => {
                Some(Decision::Route(Target::from(link)))
            }
            _ => Some(Decision::Block),
        }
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
    pub(super) fn default_picker(&self, cx: &Context<Self>) -> Div {
        let current = self.plans.read(cx).default_link.as_ref();
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Default network"),
            )
            .child(
                control("no-default", "Off", current.is_none()).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.plans.update(cx, |plans, cx| {
                            plans.set_default(None);
                            plans.save();
                            cx.notify();
                        });
                    },
                )),
            );
        let mut found = false;
        for (i, link) in self.links.iter().enumerate() {
            let n = &link.info;
            if n.kind == "Loopback" || (n.internal && !self.internal) {
                continue;
            }
            let target = Target::from(n);
            let selected = current == Some(&target);
            found |= selected;
            let label = if n.up && n.running {
                n.name.clone()
            } else {
                format!("{} · Down", n.name)
            };
            row = row.child(control(("default-network", i), label, selected).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.plans.update(cx, |plans, cx| {
                        plans.set_default(Some(target.clone()));
                        plans.save();
                        cx.notify();
                    });
                }),
            ));
        }
        if let Some(target) = current.filter(|_| !found) {
            row = row.child(
                div()
                    .text_color(rgb(0xfbbf24))
                    .child(format!("{} · Missing or hidden", target.name)),
            );
        }
        let plans = self.plans.read(cx);
        div()
            .p_3()
            .mb_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .text_xs()
            .child(row)
            .child(
                div()
                    .mt_2()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(if plans.save_error { 0xfbbf24 } else { ACCENT }))
                            .child(plans.saved_label()),
                    )
                    .child(div().text_color(rgb(MUTED)).child(
                        super::enforcement::status().unwrap_or_else(|| {
                            "Lane launches · No confirmed app routing session".into()
                        }),
                    )),
            )
            .child(self.guard_panel(cx))
    }

    pub(super) fn editor(&self, key: &Identity, name: &str, cx: &Context<Self>) -> Div {
        let plans = self.plans.read(cx);
        let custom = plans.overridden(key);
        let resolved = plans.effective(key, name);
        let plan = resolved.as_ref();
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
                    .child(div().text_color(rgb(0xfbbf24)).child(if plan.is_none() {
                        "No network selected"
                    } else if !custom {
                        "Following default"
                    } else {
                        "Lane launch  ·  App override"
                    })),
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
                        plans.assign(id.clone(), title.clone(), target.clone());
                        plans.save();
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
                "Choose a link to preview a launch. No process will start until you confirm.",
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
            let mut edited = plan.clone();
            edited.policy = policy.clone();
            choices = choices.child(
                control(("behavior", i), label, plan.policy == policy).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.plans.update(cx, |state, _| {
                            if state.effective(&id, &edited.name).is_some_and(|current| {
                                current.primary == edited.primary && current.policy != edited.policy
                            }) {
                                state.review = None;
                                state.drafts.insert(id.clone(), edited.clone());
                                state.save();
                            }
                        });
                        cx.notify()
                    },
                )),
            );
        }
        let id = key.clone();
        body = body
            .child(div().mt_3().child("When the primary is unavailable"))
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
                .child("Launch preview · One interface for both families. DNS and reachability are unverified."),
        )
        .child(div().mt_1().text_sm().text_color(rgb(MUTED)).child(
            match plan.policy {
                Policy::Strict => "Strict blocks on link loss. Use this for VPNs. Silent tunnel failures may go undetected.",
                Policy::Backup(_) => "Switches automatically and returns to primary. Connections may need to reopen. Backup can leave a VPN.",
                Policy::Fallback => "System default is selected only at startup. Later default changes are ignored." },
        ))
        .child(self.launch_panel(key, plan, cx))
        .when(custom, |body| body.child(
            control("remove-plan", if plans.default_link.is_some() {"Use default"} else {"Remove draft"}, false)
                .mt_3()
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.plans.update(cx, |state, _| {
                        state.drafts.remove(&id);
                        state.save();
                        state.review = None;
                    });
                    cx.notify();
                })),
        ))
    }

    pub(super) fn lab(&self, cx: &mut Context<Self>) -> Div {
        let plans = self.plans.read(cx);
        let passed = plans.report.passed.len();
        let (label, color, summary) = match plans.check {
            Check::Idle => (
                "Run isolated checks",
                ACCENT,
                "Test routing, open connections and DNS in disposable Linux namespaces.".to_owned(),
            ),
            Check::Running if passed == 0 => (
                "Checking…",
                MUTED,
                "Setting up isolated networks…".to_owned(),
            ),
            Check::Running => (
                "Checking…",
                MUTED,
                format!("{passed} passed  ·  Checking remaining policies…"),
            ),
            Check::Finished(true) => (
                "Run again",
                ACCENT,
                format!("All {passed} checks passed  ·  IPv4 and IPv6"),
            ),
            Check::Finished(false) => (
                "Retry",
                0xfbbf24,
                format!("Stopped early  ·  {passed} passed"),
            ),
        };
        let mut actions = div().flex().gap_2().items_center();
        if matches!(plans.check, Check::Finished(_)) && passed > 0 {
            let toggle = if plans.show_details {
                "Hide checks"
            } else {
                "Show checks"
            };
            actions = actions.child(control("lab-details", toggle, plans.show_details).on_click(
                cx.listener(|s, _, _, cx| {
                    s.plans.update(cx, |state, cx| {
                        state.show_details = !state.show_details;
                        cx.notify();
                    });
                }),
            ));
        }
        actions = actions.child(
            control("run-lab", label, false)
                .text_color(rgb(color))
                .on_click(cx.listener(|s, _, _, cx| s.plans.update(cx, Plans::run))),
        );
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
                    .child(actions),
            )
            .child(div().text_color(rgb(color)).mt_2().child(summary))
            .child(
                div()
                    .mt_2()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Lab only · Your apps, DNS settings and routes stay unchanged."),
            );
        for error in &plans.report.errors {
            card = card.child(
                div()
                    .mt_2()
                    .text_sm()
                    .text_color(rgb(0xfbbf24))
                    .child(error.clone()),
            );
        }
        if matches!(plans.check, Check::Running)
            && let Some(last) = plans.report.passed.last()
        {
            card = card.child(
                div()
                    .mt_2()
                    .text_sm()
                    .text_color(rgb(ACCENT))
                    .child(format!("✓  {last}")),
            );
        }
        if let Check::Finished(success) = plans.check {
            if success && !plans.show_details {
                let mut observations = div().mt_3().p_3().rounded_md().bg(rgb(0x202c30));
                for (label, detail) in [
                    (
                        "Processes",
                        "Lane verified the controller before setup and detected process exit.",
                    ),
                    (
                        "Routes",
                        "Strict blocking survived controller loss. Localhost still worked.",
                    ),
                    (
                        "Same IP",
                        "Queued TCP data arrived when the route returned.",
                    ),
                    (
                        "New IP",
                        "The old source was blocked. Reconnecting used the new address.",
                    ),
                    (
                        "DNS",
                        "Apps could reach only their selected link’s resolver on ports 53 and 853.",
                    ),
                    (
                        "Encrypted",
                        "Separate DNS tests verified TLS and HTTPS recovery without plaintext fallback.",
                    ),
                ] {
                    observations = observations.child(lab_observation(label, detail));
                }
                card = card.child(observations);
            }
            if plans.show_details {
                for line in &plans.report.passed {
                    card = card.child(
                        div()
                            .mt_2()
                            .text_sm()
                            .text_color(rgb(ACCENT))
                            .child(format!("✓  {line}")),
                    );
                }
            }
        }
        let mut body = div()
            .child(self.session_list(cx))
            .child(card)
            .child(
                div()
                    .text_lg()
                    .child(format!("Assignment drafts  ·  {}", plans.count())),
            )
            .child(div().text_color(rgb(MUTED)).mt_1().mb_3().child(
                "Editing a draft never changes a running app. Preferences survive restarts.",
            ));
        body = body.child(
            control("choose-app", "Choose an application  ›", true)
                .mb_3()
                .on_click(cx.listener(|s, _, _, cx| {
                    s.tab = 1;
                    s.installed = true;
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

    #[test]
    fn partial_checks_and_empty_output_cannot_report_success() {
        use super::{Check, Report};
        use std::{os::unix::process::ExitStatusExt, process::ExitStatus};
        let mut report = Report::default();
        report.record("PASS  IPv4".into());
        report.record("Lane: missing tool".into());
        assert_eq!(report.passed, ["IPv4"]);
        assert_eq!(report.errors, ["Lane: missing tool"]);
        assert!(matches!(
            report.finish(Ok(ExitStatus::from_raw(256))),
            Check::Finished(false)
        ));
        let mut empty = Report::default();
        assert!(matches!(
            empty.finish(Ok(ExitStatus::from_raw(0))),
            Check::Finished(false)
        ));
        let mut complete = Report::default();
        complete.record("PASS  IPv6".into());
        assert!(matches!(
            complete.finish(Ok(ExitStatus::from_raw(0))),
            Check::Finished(true)
        ));
    }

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
    fn revision_label_distinguishes_unsaved_edits() {
        let mut plans = Plans::default();
        assert_eq!(plans.saved_label(), "No saved policy");
        plans.revision = 4;
        plans.assign(
            Identity::Steam(42),
            "Game".into(),
            Target {
                name: "test".into(),
                index: Some(2),
            },
        );
        assert_eq!(plans.saved_label(), "Saved revision 4  ·  1 exception");
        plans.save_error = true;
        assert!(plans.saved_label().starts_with("Unsaved"));
    }

    #[test]
    fn default_tracks_new_apps_and_keeps_explicit_choices() {
        let mut plans = Plans::default();
        let a = Identity::Executable("/usr/bin/a".into());
        let b = Identity::Executable("/usr/bin/b".into());
        let wifi = Target {
            name: "wifi".into(),
            index: Some(2),
        };
        let vpn = Target {
            name: "vpn".into(),
            index: Some(3),
        };
        plans.set_default(Some(wifi.clone()));
        let first = plans.effective(&a, "A").unwrap();
        assert_eq!(first.policy, Policy::Strict);
        assert_eq!(plans.count(), 0);
        plans.assign(b.clone(), "B".into(), wifi.clone());
        plans.review = Some((a.clone(), first));
        plans.set_default(Some(vpn.clone()));
        assert!(plans.review.is_none());
        assert_eq!(plans.effective(&a, "A").unwrap().primary, vpn);
        assert_eq!(plans.primary(&b), Some("wifi"));
        plans.drafts.remove(&b);
        assert_eq!(plans.primary(&b), Some("vpn"));
        plans.set_default(None);
        assert!(plans.effective(&a, "A").is_none());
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
        assert_eq!(plan.preview(&links, true, false), Some(Decision::Block));
        assert_eq!(
            plan.preview(&links, true, true),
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
