//! A launch is distinct from its editable draft. Only the monitor holding
//! the unreaped child can terminate its private process group.
use super::*;
use crate::launch::policy::{Pin, Selection};
use std::os::{fd::OwnedFd, unix::net::UnixDatagram};

use crate::discovery::applications::Catalog;
use rustix::process::{Pid, Signal, kill_process_group};
use std::{
    ffi::OsString,
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::Path,
    process::Stdio,
    sync::mpsc,
    time::Duration,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Attachment {
    Connecting,
    Primary(String),
    Backup(String),
    Blocked,
}

impl Attachment {
    fn report(selection: &Selection, pin: Option<Pin>) -> Self {
        match pin {
            Some(p) if Some(&p) == selection.primary.as_ref() => Self::Primary(p.name),
            Some(p) if Some(&p) == selection.backup.as_ref() => Self::Backup(p.name),
            _ => Self::Blocked,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Connecting => "Connecting…".into(),
            Self::Primary(name) => format!("Primary · {name}"),
            Self::Backup(name) => format!("Backup · {name}"),
            Self::Blocked => "Blocked".into(),
        }
    }

    fn detail(&self) -> &'static str {
        match self {
            Self::Connecting => "Preparing private network…",
            Self::Primary(_) => "Interface attached · Internet access unverified.",
            Self::Backup(_) => "Backup attached · Existing connections may need to reconnect.",
            Self::Blocked => {
                "App still open · Waiting for an approved link. A replacement requires a new launch."
            }
        }
    }

    fn color(&self) -> u32 {
        match self {
            Self::Connecting => MUTED,
            Self::Primary(_) => 0x80d8c0,
            Self::Backup(_) => 0xf3c978,
            Self::Blocked => 0xff9c91,
        }
    }
}

pub(super) enum Session {
    Starting,
    Active {
        attachment: Attachment,
        meter: Option<(u64, [u64; 2])>,
        rate: Option<[f64; 2]>,
        stop: mpsc::Sender<()>,
        confirm: bool,
    },
    Ended(String),
}

fn invalid(reason: &str) -> io::Error {
    io::Error::other(reason)
}

fn supported(path: &Path) -> bool {
    path.starts_with("/usr/bin")
        && path
            .to_str()
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_graphic()))
        && path.canonicalize().is_ok_and(|p| p == path)
        && path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o6022 == 0)
}

fn checked_launch(key: &Identity, plan: &Plan) -> io::Result<crate::launch::Prepared> {
    let Identity::Executable(path) = key else {
        return Err(invalid("Only native executables are supported"));
    };
    if !supported(path) {
        return Err(invalid(
            "Expected an installed system executable under /usr/bin",
        ));
    }
    // Never trust a discovery service label or stale process list to launch a program.
    let catalog = Catalog::load();
    if !catalog.system_launcher(key, &plan.name) {
        return Err(invalid(
            "No matching system desktop entry. Use lane launch for custom programs.",
        ));
    }
    if !catalog
        .running()?
        .iter()
        .any(|a| a.installed && a.identity == *key && a.name == plan.name && a.pids.is_empty())
    {
        return Err(invalid(
            "Close existing instances and check that the installed app is still available.",
        ));
    }
    let mut args = vec![OsString::from(&plan.primary.name)];
    match &plan.policy {
        Policy::Strict => {}
        Policy::Backup(b) => args.extend(["--backup".into(), b.name.clone().into()]),
        Policy::Fallback => args.push("--fallback".into()),
    }
    args.extend(["--".into(), path.as_os_str().to_owned()]);
    let launch = crate::launch::prepare(&args)?;
    for target in std::iter::once(&plan.primary).chain(match &plan.policy {
        Policy::Backup(b) => Some(b),
        _ => None,
    }) {
        if [&launch.selection.primary, &launch.selection.backup]
            .into_iter()
            .flatten()
            .any(|pin| pin.name == target.name && target.index != Some(pin.index))
        {
            return Err(invalid(
                "Network identity changed. Select the interface again.",
            ));
        }
    }
    Ok(launch)
}

fn monitor(
    key: &Identity,
    plan: &Plan,
    events: &async_channel::Sender<Session>,
) -> io::Result<String> {
    let Identity::Executable(path) = key else {
        return Err(invalid("Expected a native executable"));
    };
    supervise(checked_launch(key, plan)?, events, Some(path))
}

fn supervise(
    mut launch: crate::launch::Prepared,
    events: &async_channel::Sender<Session>,
    program: Option<&Path>,
) -> io::Result<String> {
    let (stop, requests) = mpsc::channel();
    let (reports, writer) = UnixDatagram::pair()?;
    reports.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    let mut child = launch
        .command
        .process_group(0)
        .stdin(Stdio::null())
        .env("LANE_REPORT", "1")
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .stderr(Stdio::null())
        .spawn()?;
    let session = u64::from(child.id()) << 32;
    let mut previous = None;
    let mut send = |attachment, meter: Option<(u64, [u64; 2])>| {
        let now = std::time::Instant::now();
        let rate = meter.and_then(|(id, bytes)| {
            let (old_id, old, at) = previous?;
            let elapsed = now.duration_since(at);
            if old_id != id || elapsed < Duration::from_millis(100) {
                return None;
            }
            rates(old, bytes, elapsed)
        });
        previous = meter.map(|(id, b)| (id, b, now));
        let _ = events.send_blocking(Session::Active {
            attachment,
            meter,
            rate,
            stop: stop.clone(),
            confirm: false,
        });
    };
    send(Attachment::Connecting, None);
    loop {
        let mut buf = [0; 512];
        while let Ok(size) = reports.recv(&mut buf) {
            if let Ok(report) =
                serde_json::from_slice::<crate::launch::policy::Report>(&buf[..size])
            {
                send(
                    Attachment::report(&launch.selection, report.pin),
                    report.bytes.map(|b| (session | u64::from(report.epoch), b)),
                );
            }
        }
        if let Some(status) = child.try_wait()? {
            return Ok(if status.success() {
                "Session ended".into()
            } else {
                format!("Launch ended ({status}). Check application and network support.")
            });
        }
        match requests.recv_timeout(Duration::from_millis(300)) {
            Ok(()) => {
                // Only this worker reaps the child. Its group ID cannot be recycled here.
                kill_process_group(Pid::from_child(&child), Signal::TERM)?;
                if program.is_some() {
                    crate::diagnostics::record(
                        crate::diagnostics::Kind::StopRequested,
                        program,
                        None,
                    );
                }
                child.wait()?;
                return Ok("Session stopped".into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                child.wait()?;
                return Ok("Session ended".into());
            }
        }
    }
}

impl Plans {
    pub(in crate::ui::device) fn readings(
        &self,
    ) -> impl Iterator<Item = crate::history::Reading> + '_ {
        self.sessions.iter().filter_map(|(key, state)| {
            let Session::Active {
                attachment: Attachment::Primary(link) | Attachment::Backup(link),
                meter: Some((generation, bytes)),
                ..
            } = state
            else {
                return None;
            };
            let Identity::Executable(path) = key else {
                return None;
            };
            Some(crate::history::Reading {
                key: crate::history::Key {
                    link: link.clone(),
                    kind: "Launch".into(),
                    app: path.file_name()?.to_str()?.into(),
                },
                generation: *generation,
                bytes: *bytes,
            })
        })
    }

    pub(in crate::ui::device) fn active_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|s| matches!(s, Session::Active { .. }))
            .count()
    }
    pub(in crate::ui::device) fn active_label(&self, key: &Identity) -> Option<String> {
        match self.sessions.get(key)? {
            Session::Starting => Some("Starting…".into()),
            Session::Active { attachment, .. } => Some(attachment.label()),
            Session::Ended(_) => None,
        }
    }

    fn start(&mut self, key: Identity, plan: Plan, cx: &mut Context<Self>) {
        if self.active_label(&key).is_some()
            || self.effective(&key, &plan.name).as_ref() != Some(&plan)
            || self.review.take() != Some((key.clone(), plan.clone()))
        {
            return;
        }
        self.sessions.insert(key.clone(), Session::Starting);
        cx.notify();
        let (events, updates) = async_channel::unbounded();
        let id = key.clone();
        // A long-running application must not occupy GPUI's worker pool.
        if let Err(e) = std::thread::Builder::new()
            .name("lane-launch".into())
            .spawn(move || {
                let message = monitor(&id, &plan, &events)
                    .unwrap_or_else(|e| format!("Launch stopped · {e}"));
                let _ = events.send_blocking(Session::Ended(message));
            })
        {
            self.sessions.insert(key, Session::Ended(e.to_string()));
            return;
        }
        cx.spawn(async move |weak, cx| {
            while let Ok(mut update) = updates.recv().await {
                if weak
                    .update(cx, |s, cx| {
                        if let (
                            Some(Session::Active {
                                confirm: previous, ..
                            }),
                            Session::Active { confirm, .. },
                        ) = (s.sessions.get(&key), &mut update)
                        {
                            *confirm = *previous;
                        }
                        s.sessions.insert(key.clone(), update);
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
    pub(super) fn launch_panel(&self, key: &Identity, plan: &Plan, cx: &Context<Self>) -> Div {
        let state = self.plans.read(cx);
        let mut panel = div().mt_3().p_3().rounded_md().bg(rgb(0x202c30));
        if let Some(status) = state.active_label(key) {
            return panel.child(format!("{status} · Manage this session in Routing lab."));
        }
        if let Some(Session::Ended(message)) = state.sessions.get(key) {
            panel = panel.child(div().mb_2().child(message.clone()));
        }
        let Some(app) = self.apps.iter().find(|a| a.identity == *key && a.installed) else {
            return panel.child("Select a native app under Installed to launch it with Lane.");
        };
        let Identity::Executable(path) = key else {
            return panel.child("Launch through your game client. Desktop routing requires an active session and a supported app scope.");
        };
        if !path.starts_with("/usr/bin") {
            return panel.child("For custom executables use lane launch in a terminal.");
        }
        if !app.pids.is_empty() {
            return panel.child("Close the running app first. Lane will never close it for you.");
        }
        let id = key.clone();
        let draft = plan.clone();
        if state
            .review
            .as_ref()
            .is_some_and(|(k, p)| k == key && p == plan)
        {
            let confirm = control("confirm-launch", "Start application", true).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.plans
                        .update(cx, |state, cx| state.start(id.clone(), draft.clone(), cx));
                }),
            );
            let cancel =
                control("cancel-launch", "Cancel", false).on_click(cx.listener(|s, _, _, cx| {
                    s.plans.update(cx, |state, cx| {
                        state.review = None;
                        cx.notify();
                    });
                }));
            let policy = match &plan.policy {
                Policy::Strict => format!("{} only", plan.primary.name),
                Policy::Backup(link) => format!("{} or backup {}", plan.primary.name, link.name),
                Policy::Fallback => format!("{} or the startup default", plan.primary.name),
            };
            let warning = "Experimental · Real network and file access. Restricted LAN and desktop services. Private DNS settings.";
            panel
                .child(format!(
                    "Start {} without arguments?  ·  {policy}",
                    path.display()
                ))
                .child(div().mt_2().mb_2().child(warning))
                .child(div().flex().gap_2().child(confirm).child(cancel))
        } else {
            panel.child(
                control("review-launch", "Review real launch  ›", true).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.plans.update(cx, |state, cx| {
                            state.review = Some((id.clone(), draft.clone()));
                            cx.notify();
                        });
                    },
                )),
            )
        }
    }

    pub(super) fn session_list(&self, cx: &Context<Self>) -> Div {
        let plans = self.plans.read(cx);
        let mut body = div();
        for (i, (key, session)) in plans.sessions.iter().enumerate() {
            let Session::Active {
                attachment,
                rate,
                confirm,
                ..
            } = session
            else {
                continue;
            };
            let id = key.clone();
            let mut row = div()
                .mb_3()
                .p_3()
                .bg(rgb(PANEL))
                .rounded_lg()
                .flex()
                .items_center()
                .gap_2();
            if *confirm {
                let cancel_id = id.clone();
                row = row.child(control(("keep-session", i), "Cancel", false).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.plans.update(cx, |state, cx| {
                            if let Some(Session::Active { confirm, .. }) =
                                state.sessions.get_mut(&cancel_id)
                            {
                                *confirm = false;
                                cx.notify();
                            }
                        });
                    }),
                ));
            }
            let detail = if *confirm {
                "Unsaved work may be lost. Click again to stop."
            } else {
                attachment.detail()
            };
            body =
                body.child(
                    row.child(
                        div()
                            .flex_1()
                            .child(
                                div().flex().gap_2().child(key.label()).child(
                                    div()
                                        .text_color(rgb(attachment.color()))
                                        .child(attachment.label()),
                                ),
                            )
                            .child(div().text_xs().text_color(rgb(MUTED)).child(detail))
                            .when_some(*rate, |d, [rx, tx]| {
                                d.child(div().mt_1().text_xs().text_color(rgb(ACCENT)).child(
                                    format!("Private link   ↓ {}    ↑ {}", speed(rx), speed(tx)),
                                ))
                            }),
                    )
                    .child(
                        control(
                            ("end-session", i),
                            if *confirm { "Confirm stop" } else { "Stop…" },
                            false,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.plans.update(cx, |state, cx| {
                                if let Some(Session::Active { confirm, stop, .. }) =
                                    state.sessions.get_mut(&id)
                                {
                                    if *confirm {
                                        let _ = stop.send(());
                                    }
                                    *confirm = !*confirm;
                                    cx.notify();
                                }
                            });
                        })),
                    ),
                );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Attachment, Pin, Selection};
    use super::{Catalog, Identity, Path, Plans, Session, Target, mpsc, supported};

    #[test]
    fn backup_readings_follow_the_attached_link_and_discard_paths() {
        let mut plans = Plans::default();
        let (stop, _) = mpsc::channel();
        let key = Identity::Executable("/usr/bin/editor".into());
        plans.sessions.insert(
            key.clone(),
            Session::Active {
                attachment: Attachment::Backup("wifi".into()),
                meter: Some((42, [123, 456])),
                rate: None,
                stop,
                confirm: false,
            },
        );
        let reading = plans.readings().next().unwrap();
        assert_eq!(reading.key.app, "editor");
        assert_eq!(reading.key.link, "wifi");
        assert_eq!(reading.bytes, [123, 456]);
        plans.sessions.insert(key, Session::Ended("closed".into()));
        assert_eq!(plans.readings().count(), 0);
    }

    #[test]
    fn reports_only_label_pinned_links() {
        let pin = Pin {
            name: "wifi".into(),
            index: 4,
        };
        let policy = Selection {
            primary: None,
            backup: Some(pin.clone()),
        };
        assert_eq!(
            Attachment::report(&policy, Some(pin.clone())).label(),
            "Backup · wifi"
        );
        assert_eq!(Attachment::report(&policy, None), Attachment::Blocked);
        assert_eq!(
            Attachment::report(&policy, Some(Pin { index: 5, ..pin })),
            Attachment::Blocked
        );
    }

    #[test]
    fn stop_reaps_only_the_managed_group() {
        let (events, updates) = async_channel::unbounded();
        let mut command = std::process::Command::new("/usr/bin/sleep");
        command.arg("5");
        let launch = crate::launch::Prepared {
            command,
            selection: Selection {
                primary: None,
                backup: None,
            },
        };
        let worker = std::thread::spawn(move || super::supervise(launch, &events, None));
        let Session::Active {
            stop, attachment, ..
        } = updates.recv_blocking().unwrap()
        else {
            panic!("missing launch event")
        };
        assert_eq!(attachment, Attachment::Connecting);
        stop.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap(), "Session stopped");
    }

    #[test]
    fn active_session_is_independent_of_draft_changes() {
        let key = Identity::Desktop("fixture".into());
        let mut state = Plans::default();
        let (stop, _) = mpsc::channel();
        state.sessions.insert(
            key.clone(),
            Session::Active {
                attachment: Attachment::Primary("wifi".into()),
                meter: Some((41, [52, 63])),
                rate: None,
                stop,
                confirm: false,
            },
        );
        state.assign(
            key.clone(),
            "Example".into(),
            Target {
                name: "eth0".into(),
                index: Some(5),
            },
        );
        let reading = state.readings().next();
        // Desktop display labels are never used as executable identities.
        assert!(reading.is_none());
        assert_eq!(state.active_count(), 1);
        assert_eq!(state.primary(&key), Some("eth0"));
        assert_eq!(state.active_label(&key).as_deref(), Some("Primary · wifi"));
        state.drafts.remove(&key);
        assert!(state.active_label(&key).is_some());
        state
            .sessions
            .insert(key.clone(), Session::Ended("closed".into()));
        assert!(state.active_label(&key).is_none());
        assert_eq!(state.active_count(), 0);
    }

    #[test]
    fn refuse_service_only_identities_and_user_paths() {
        assert!(!supported(Path::new("/tmp/example")));
        assert!(!supported(Path::new("/usr/bin/../bin/true")));
        assert!(
            !Catalog::default()
                .system_launcher(&Identity::Executable("/usr/bin/true".into()), "Example")
        );
    }
}
