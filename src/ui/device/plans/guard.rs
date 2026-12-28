use super::*;

#[derive(Default)]
pub(super) enum Guard {
    #[default]
    Idle,
    Review(i64),
    Starting,
    Running(Vec<String>, async_channel::Sender<()>),
    Stopping,
    Ended(String),
}

impl Plans {
    fn guard_links(&self) -> Result<Vec<String>, &'static str> {
        if self.save_error {
            return Err("Reload saved choices before enabling the guard.");
        }
        let Some(default) = &self.default_link else {
            return Err("Choose a default first to avoid blocking unassigned apps.");
        };
        let mut links = vec![default.name.clone()];
        for plan in self.drafts.values() {
            let backup = match &plan.policy {
                Policy::Backup(link) => Some(link),
                Policy::Fallback => {
                    return Err(
                        "Choose strict routing or a named backup instead of system fallback.",
                    );
                }
                Policy::Strict => None,
            };
            for target in std::iter::once(&plan.primary).chain(backup) {
                if !links.contains(&target.name) {
                    links.push(target.name.clone());
                }
            }
        }
        if links.len() > 2 {
            return Err("Guard supports up to two networks including backups.");
        }
        Ok(links)
    }

    fn start_guard(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.guard, Guard::Review(rev) if rev == self.revision) {
            return;
        }
        let Ok(links) = self.guard_links() else {
            return;
        };
        let (tx, rx) = async_channel::unbounded();
        let (stop, cancelled) = async_channel::bounded(1);
        self.guard = Guard::Starting;
        cx.notify();
        if let Err(e) = std::thread::Builder::new()
            .name("lane-guard".into())
            .spawn(move || {
                let names = links.iter().map(Into::into).collect();
                let result = crate::routing_session::guard(names, cancelled, || {
                    let _ = tx.send_blocking(Guard::Running(links, stop));
                });
                let message = match result {
                    Ok(()) => "Guard stopped · Cleanup confirmed".to_owned(),
                    Err(e) => format!("Guard unavailable · {e}"),
                };
                let _ = tx.send_blocking(Guard::Ended(message));
            })
        {
            self.guard = Guard::Ended(e.to_string());
            return;
        }
        cx.spawn(async move |weak, cx| {
            while let Ok(update) = rx.recv().await {
                if weak
                    .update(cx, |plans, cx| {
                        plans.guard = update;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Device {
    pub(super) fn guard_panel(&self, cx: &Context<Self>) -> Div {
        let plans = self.plans.read(cx);
        let mut row = div()
            .mt_2()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Desktop guard"),
            );
        match &plans.guard {
            Guard::Starting => {
                return row.child("Waiting for administrator approval and initial policy…");
            }
            Guard::Stopping => return row.child("Stopping · Waiting for cleanup confirmation…"),
            Guard::Running(links, _) => {
                let changed = plans
                    .guard_links()
                    .map_or(true, |current| current.iter().any(|n| !links.contains(n)));
                row = row
                    .child(
                        control("guard-stop", "Stop guard", true).on_click(cx.listener(
                            |s, _, _, cx| {
                                s.plans.update(cx, |plans, cx| {
                                    if let Guard::Running(_, stop) = &plans.guard {
                                        stop.close();
                                        plans.guard = Guard::Stopping;
                                        cx.notify();
                                    }
                                });
                            },
                        )),
                    )
                    .child(links.join(" + "));
                if changed {
                    row = row.child(
                        div()
                            .text_color(rgb(0xfbbf24))
                            .child("Choices changed · Review links and restart the guard."),
                    );
                }
                return row;
            }
            Guard::Ended(reason) => row = row.child(reason.clone()),
            _ => {}
        }
        if super::super::enforcement::status().is_some() {
            return row.child(
                "A session was reported by another controller. Check it before starting a new one.",
            );
        }
        if !std::path::Path::new("/run/lane-routing.sock").exists() {
            return row.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Optional system helper unavailable"),
            );
        }
        let links = match plans.guard_links() {
            Ok(links) => links,
            Err(reason) => return row.child(reason),
        };
        if matches!(plans.guard, Guard::Review(rev) if rev == plans.revision) {
            return row.child(format!("Use {} until stopped. Unclassified desktop apps lose external TCP and UDP access. Shared DNS is outside the guard.", links.join(" + ")))
                .child(control("guard-enable", "Authorize guard", true).on_click(cx.listener(|s, _, _, cx| {
                    s.plans.update(cx, Plans::start_guard);
                })))
                .child(control("guard-cancel", "Cancel", false).on_click(cx.listener(|s, _, _, cx| {
                    s.plans.update(cx, |plans, cx| { plans.guard = Guard::Idle; cx.notify(); });
                })));
        }
        row.child(
            control("guard-review", "Review guard", false).on_click(cx.listener(|s, _, _, cx| {
                s.plans.update(cx, |plans, cx| {
                    plans.guard = Guard::Review(plans.revision);
                    cx.notify();
                });
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Identity, Plans, Policy, Target};
    fn target(name: &str) -> Target {
        Target {
            name: name.into(),
            index: Some(3),
        }
    }
    #[test]
    fn review_includes_backups_and_refuses_ambiguous_policies() {
        let mut plans = Plans::default();
        assert!(plans.guard_links().is_err());
        plans.set_default(Some(target("wifi")));
        let id = Identity::Steam(123);
        plans.assign(id.clone(), "game".into(), target("wired"));
        assert_eq!(plans.guard_links().unwrap(), ["wifi", "wired"]);
        for policy in [Policy::Backup(target("third")), Policy::Fallback] {
            plans.drafts.get_mut(&id).unwrap().policy = policy;
            assert!(plans.guard_links().is_err());
        }
        plans.drafts.get_mut(&id).unwrap().policy = Policy::Backup(target("wifi"));
        assert_eq!(plans.guard_links().unwrap().len(), 2);
        plans.save_error = true;
        assert!(plans.guard_links().is_err());
    }
}
