use crate::ipc;
use std::{io, process::ExitCode};

pub const HELP: &str =
    "Usage: lane [--demo | --live | daemon | status | networks | applications | validate-routing | launch ...]
  --demo         Simulate routing and usage (default)
  --live         Inspect this device and review rootless launches
  daemon         Run the read-only discovery service in the foreground
  status         Check the current user's service
  networks       List service interfaces
  applications   List running application groups from the service
  launch IFACE [--backup IFACE | --fallback] -- /absolute/program [ARGS...]
                 Start a new process on one network (experimental)
  validate-routing  Test policy routing in a disposable network namespace";

pub fn run(command: &str) -> ExitCode {
    match execute(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if matches!(command, "daemon" | "validate-routing") {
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
fn execute(command: &str) -> io::Result<()> {
    use io::Write;
    if command == "daemon" {
        return ipc::serve();
    }
    let mut out = io::stdout().lock();
    match command {
        "validate-routing" => crate::validation::run(&mut out),
        "status" => {
            let status = ipc::status()?;
            writeln!(
                out,
                "Lane {} · read-only service online · protocol {} · uptime {}s",
                status.release,
                status.version,
                status.uptime.as_secs()
            )
        }
        "networks" => {
            for n in ipc::snapshot()?.links.map_err(io::Error::other)? {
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
        "applications" => {
            for app in ipc::snapshot()?
                .apps
                .map_err(io::Error::other)?
                .into_iter()
                .filter(|a| !a.pids.is_empty())
            {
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
