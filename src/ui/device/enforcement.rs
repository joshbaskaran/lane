//! Only trust a fresh aggregate heartbeat from the root-owned helper.
use nix::unistd::Uid;
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, time::Duration};

#[derive(serde::Deserialize)]
struct Report {
    uid: u32,
    guarded: bool,
    scopes: usize,
    unsupported: usize,
    #[serde(default)]
    blocked: usize,
    #[serde(default)]
    degraded: bool,
}

fn label(report: Report, user: u32, age: Duration) -> Option<String> {
    if report.uid != user {
        return None;
    }
    if age > Duration::from_secs(7) {
        return Some("Routing status stale · Check the system helper".into());
    }
    if report.guarded && report.degraded {
        return Some(
            "Guard active · Policy unavailable · Desktop app traffic blocked until recovery".into(),
        );
    }
    let mode = if report.guarded {
        "Guard active"
    } else {
        "Temporary routing"
    };
    let mut message = format!("{mode} · {} assigned scopes", report.scopes);
    if report.guarded {
        message.push_str(&format!(" · {} without an assignment", report.blocked));
    }
    message.push_str(&format!(" · {} unsupported processes", report.unsupported));
    Some(message)
}

pub(super) fn status() -> Option<String> {
    let file = File::open("/run/lane-routing-status/current").ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.len() > 512 {
        return None;
    }
    let age = meta.modified().ok()?.elapsed().ok()?;
    let report = serde_json::from_reader(file.take(512)).ok()?;
    label(report, Uid::current().as_raw(), age)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fresh_same_user_reports_show_active() {
        let report = || Report {
            uid: 42,
            guarded: true,
            scopes: 2,
            unsupported: 3,
            blocked: 1,
            degraded: false,
        };
        let degraded = Report {
            degraded: true,
            ..report()
        };
        assert!(
            label(degraded, 42, Duration::ZERO)
                .unwrap()
                .contains("until recovery")
        );
        assert!(
            label(report(), 42, Duration::ZERO)
                .unwrap()
                .contains("1 without")
        );
        assert!(label(report(), 12, Duration::ZERO).is_none());
        assert!(
            label(report(), 42, Duration::from_secs(9))
                .unwrap()
                .contains("stale")
        );
        assert!(
            label(report(), 42, Duration::ZERO)
                .unwrap()
                .contains("3 unsupported")
        );
    }
}
