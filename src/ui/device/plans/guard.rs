use super::*;
use crate::routing_session::{approved, configure};

#[derive(Default)]
pub(super) enum Guard {
    #[default]
    Idle,
    Review(i64),
    Waiting,
    Starting(&'static str),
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

    pub(crate) fn load_for_tray(cx: &mut Context<Self>) -> Self {
        let mut plans = Self::load();
        if approved().is_some() && super::super::enforcement::status().is_none() {
            plans.guard = Guard::Waiting;
            cx.spawn(async move |weak, cx| {
                // Give the desktop time to acquire a gateway after login.
                for _ in 0..45 {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let waiting = weak.update(cx, |plans, cx| {
                        if !matches!(plans.guard, Guard::Waiting) {
                            return false;
                        }
                        if let Ok(links) = plans.resume_links() {
                            plans.launch_guard(links, true, cx);
                            return false;
                        }
                        true
                    });
                    if !matches!(waiting, Ok(true)) {
                        return;
                    }
                }
                let _ = weak.update(cx, |plans, cx| {
                    if matches!(plans.guard, Guard::Waiting) {
                        plans.guard = Guard::Ended(
                            "Automatic start paused · Check the default link and saved approval."
                                .into(),
                        );
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        plans
    }

    fn eligible(
        &self,
        approved: Vec<String>,
        links: &[Interface],
    ) -> Result<Vec<String>, &'static str> {
        let required = self.guard_links()?;
        if !required.iter().all(|n| approved.contains(n)) {
            return Err("Review changed networks before starting the guard.");
        }
        let ready: Vec<_> = approved
            .into_iter()
            .filter(|name| {
                links.iter().any(|link| {
                    link.name == *name
                        && link.up
                        && link.running
                        && (link.default_v4 || link.default_v6)
                })
            })
            .collect();
        let valid_default = self.default_link.as_ref().is_some_and(|target| {
            ready.contains(&target.name)
                && links
                    .iter()
                    .any(|l| l.index.is_some() && Target::from(l) == *target)
        });
        if !valid_default {
            return Err("Check the saved default interface before resuming.");
        }
        Ok(ready)
    }

    fn resume_links(&self) -> Result<Vec<String>, &'static str> {
        let saved = approved().ok_or("No saved guard approval.")?;
        self.eligible(
            saved,
            &crate::discovery::networks::discover().map_err(|_| "Cannot read networks.")?,
        )
    }

    fn change_approval(&mut self, save: bool, cx: &mut Context<Self>) {
        let names = if save {
            if !matches!(self.guard, Guard::Review(rev) if rev == self.revision) {
                return;
            }
            let Ok(links) = self.guard_links() else {
                return;
            };
            Some(links.into_iter().map(Into::into).collect::<Vec<_>>())
        } else {
            None
        };
        self.guard = Guard::Starting(if save {
            "Waiting for one-time administrator approval…"
        } else {
            "Revoking approval…"
        });
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { configure(names.as_deref()) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |plans, cx| {
                plans.guard = Guard::Ended(match result {
                    Ok(()) if save => {
                        "Approved · Start now or wait for the next tray startup.".into()
                    }
                    Ok(()) => "Approval revoked · Automatic start off".into(),
                    Err(e) => e.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn start_guard(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.guard, Guard::Review(rev) if rev == self.revision) {
            return;
        }
        let Ok(links) = self.guard_links() else {
            return;
        };
        self.launch_guard(links, false, cx);
    }

    fn launch_guard(&mut self, links: Vec<String>, resume: bool, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded();
        let (stop, cancelled) = async_channel::bounded(1);
        self.guard = Guard::Starting(if resume {
            "Starting approved guard…"
        } else {
            "Waiting for administrator approval and initial policy…"
        });
        cx.notify();
        if let Err(e) = std::thread::Builder::new()
            .name("lane-guard".into())
            .spawn(move || {
                let names = links.iter().map(Into::into).collect();
                let result = crate::routing_session::guard(names, resume, cancelled, || {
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
            Guard::Starting(message) => return row.child(*message),
            Guard::Waiting => {
                return row
                    .child("Waiting for the approved default network…")
                    .child(control("cancel-resume", "Skip this start", false).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.plans.update(cx, |plans, cx| {
                                if matches!(plans.guard, Guard::Waiting) {
                                    plans.guard = Guard::Idle;
                                    cx.notify();
                                }
                            });
                        }),
                    ));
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
        if let Some(saved) = approved() {
            row =
                row.child(format!("Auto-start with tray · {}", saved.join(" + ")))
                    .child(control("guard-revoke", "Revoke approval", false).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.plans
                                .update(cx, |plans, cx| plans.change_approval(false, cx));
                        }),
                    ));
            if !matches!(plans.guard, Guard::Review(_))
                && plans
                    .guard_links()
                    .is_ok_and(|links| links.iter().all(|n| saved.contains(n)))
            {
                return row.child(control("guard-resume", "Start guard", true).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.plans.update(cx, |plans, cx| match plans.resume_links() {
                            Ok(links) => plans.launch_guard(links, true, cx),
                            Err(e) => {
                                plans.guard = Guard::Ended(e.into());
                                cx.notify();
                            }
                        });
                    }),
                ));
            }
        }
        let links = match plans.guard_links() {
            Ok(links) => links,
            Err(reason) => return row.child(reason),
        };
        if matches!(plans.guard, Guard::Review(rev) if rev == plans.revision) {
            return row.child(format!("Use {} until stopped. Unclassified desktop apps lose external TCP and UDP access. Shared DNS is outside the guard.", links.join(" + ")))
                .child(control("guard-save", "Approve for tray startup", true).on_click(cx.listener(|s, _, _, cx| {
                    s.plans.update(cx, |plans,cx| plans.change_approval(true,cx));
                })))
                .child(control("guard-enable", "Start once", false).on_click(cx.listener(|s, _, _, cx| {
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
    use super::{Identity, Interface, Plans, Policy, Target};
    fn target(name: &str) -> Target {
        Target {
            name: name.into(),
            index: Some(3),
        }
    }
    #[test]
    fn resume_requires_an_approved_available_default_with_the_saved_index() {
        let mut plans = Plans::default();
        plans.set_default(Some(target("wifi")));
        let links = [Interface {
            name: "wifi".into(),
            index: Some(3),
            up: true,
            running: true,
            default_v4: true,
            ..Default::default()
        }];
        let saved = vec!["wifi".to_owned(), "usb".to_owned()];
        assert_eq!(plans.eligible(saved.clone(), &links).unwrap(), ["wifi"]);
        assert!(plans.eligible(vec!["usb".into()], &links).is_err());
        assert!(plans.eligible(saved.clone(), &[]).is_err());
        plans.default_link.as_mut().unwrap().index = Some(8);
        assert!(plans.eligible(saved, &links).is_err());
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
