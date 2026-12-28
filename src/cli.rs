use crate::ipc;
use std::{io, process::ExitCode};

pub const HELP: &str = "Usage: lane [--demo | --live | --tray | COMMAND [--json] | --version]
  --demo         Simulate routing and usage (default)
  --live         Inspect this device and review rootless launches
  --tray         Open This device and keep a desktop tray menu on close
  diagnostics [on|off|clear|--json]  Manage the private log or print a redacted report
  doctor         Check launch requirements without changing the system
  usage          Show recorded bytes for today (UTC)
  daemon         Run discovery and optional background recording
  status         Check the current user's service
  networks       List service interfaces
  applications   List running application groups from the service
  identify       Inspect current application groups directly without the daemon
  policy         Preview saved network choices for running groups without applying them
  --json         Supported by doctor, usage, status, networks, applications, identify and policy
  launch IFACE [--backup IFACE | --fallback] -- /absolute/program [ARGS...]
                 Start a new process on one network (experimental)
  routing-session IFACE [SECOND_IFACE]  Request 60s of marked routing (optional system helper)
  routing-session --apps IFACE [SECOND_IFACE]  Follow saved app choices for 60s (experimental)
  routing-session --remember IFACE [SECOND_IFACE]  Approve automatic guard at tray startup
  routing-session --revoke  Forget saved guard approval after stopping
  routing-session --guard IFACE [SECOND_IFACE]  Block unclassified desktop apps until Ctrl+C (experimental)
  validate-routing  Test policy routing in a disposable network namespace";

pub fn options(command: &str, tail: &[std::ffi::OsString]) -> Option<bool> {
    match command {
        "doctor" | "usage" | "status" | "networks" | "applications" | "identify" | "policy"
            if tail == ["--json"] =>
        {
            Some(true)
        }
        "doctor" | "usage" | "status" | "networks" | "applications" | "identify" | "policy"
        | "daemon" | "validate-routing"
            if tail.is_empty() =>
        {
            Some(false)
        }
        _ => None,
    }
}

fn emit(mut out: impl io::Write, data: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut out, data)?;
    writeln!(out)
}

pub fn run(command: &str, json: bool) -> ExitCode {
    match execute(command, json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if matches!(
                command,
                "daemon" | "validate-routing" | "identify" | "policy" | "doctor" | "usage"
            ) {
                eprintln!("Lane: {e}");
            } else {
                eprintln!(
                    "Lane: {}. Check 'lane daemon' for this user.",
                    ipc::explanation(&e)
                );
            }
            ExitCode::FAILURE
        }
    }
}
fn execute(command: &str, json: bool) -> io::Result<()> {
    use io::Write;
    if command == "daemon" {
        return ipc::serve();
    }
    let mut out = io::stdout().lock();
    match command {
        "doctor" => {
            let checks = crate::setup::checks();
            let ready = crate::setup::ready(&checks);
            if json {
                emit(
                    &mut out,
                    &serde_json::json!({"requirements_present":ready,"checks":checks}),
                )?;
            } else {
                for c in checks {
                    writeln!(
                        out,
                        "{:<10} {}  {}",
                        if c.available {
                            "Found"
                        } else if c.required {
                            "Missing"
                        } else {
                            "Optional"
                        },
                        c.name,
                        if c.available { "" } else { c.guidance }
                    )?;
                }
                writeln!(
                    out,
                    "Run lane validate-routing to test isolated routing. Link DNS and internet access are unverified."
                )?;
            }
            if ready {
                Ok(())
            } else {
                Err(io::Error::other("Missing launch requirements"))
            }
        }
        "usage" => {
            let rows =
                crate::history::recorded_today().map_err(|e| io::Error::other(e.to_string()))?;
            if json {
                return emit(out, &rows);
            }
            writeln!(
                out,
                "Today (UTC)  ·  Recorded bytes  ·  Overlapping measurements"
            )?;
            writeln!(out, "Network\tSource\tApplication\tDownload\tUpload")?;
            for r in rows {
                writeln!(
                    out,
                    "{}\t{}\t{}\t{}\t{}",
                    r.network.escape_debug(),
                    r.source.escape_debug(),
                    r.application.escape_debug(),
                    r.down,
                    r.up
                )?;
            }
            Ok(())
        }
        "validate-routing" => crate::validation::run(&mut out),
        "status" => {
            let status = ipc::status()?;
            if json {
                return emit(out, &status);
            }
            writeln!(
                out,
                "Lane {} · read-only service online · protocol {} · uptime {}s",
                status.release,
                status.version,
                status.uptime.as_secs()
            )
        }
        "networks" => {
            let links = ipc::snapshot()?.links.map_err(io::Error::other)?;
            if json {
                return emit(out, &links);
            }
            for n in links {
                writeln!(
                    out,
                    "{}\t{}\t{}",
                    n.name.escape_debug(),
                    n.kind.escape_debug(),
                    if n.up && n.running { "up" } else { "down" }
                )?;
            }
            Ok(())
        }
        "policy" => {
            let report = crate::ui::device::Plans::saved_preview()?;
            if json {
                return emit(out, &report);
            }
            writeln!(
                out,
                "Saved policy preview · revision {} · no changes applied",
                report.revision
            )?;
            writeln!(out, "Application\tSource\tIPv4\tIPv6")?;
            for app in report.applications {
                writeln!(
                    out,
                    "{}\t{}\t{}\t{}",
                    app.name.escape_debug(),
                    app.source,
                    app.ipv4,
                    app.ipv6
                )?;
            }
            Ok(())
        }
        "applications" | "identify" => {
            let inventory = if command == "identify" {
                crate::discovery::applications::Catalog::load().running()?
            } else {
                ipc::snapshot()?.apps.map_err(io::Error::other)?
            };
            let apps: Vec<_> = inventory
                .into_iter()
                .filter(|a| !a.pids.is_empty())
                .collect();
            if json {
                return emit(out, &apps);
            }
            for app in apps {
                writeln!(
                    out,
                    "{}\t{}\t{}",
                    app.name.escape_debug(),
                    app.pids.len(),
                    app.identity.label().escape_debug()
                )?;
            }
            Ok(())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unknown command",
        )),
    }
}

#[test]
fn json_is_only_for_queries() {
    let flag = ["--json".into()];
    assert_eq!(options("usage", &flag), Some(true));
    assert_eq!(options("doctor", &[]), Some(false));
    assert_eq!(options("daemon", &flag), None);
    assert_eq!(options("status", &["bad".into()]), None);
}
