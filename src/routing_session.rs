//! Explicit foreground system helper session. No automatic service installation.
use nix::{
    sys::socket::{getsockopt, sockopt::PeerCredentials},
    unistd::Uid,
};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    process::ExitCode,
    time::Duration,
};

fn frame(args: &[OsString]) -> Option<String> {
    if !(1..=2).contains(&args.len()) || args.len() == 2 && args[0] == args[1] {
        return None;
    }
    let mut line = String::from("v1 lease");
    for arg in args {
        let name = arg.to_str()?;
        if name == "lo"
            || name.len() > 15
            || !name.as_bytes().first()?.is_ascii_alphanumeric()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return None;
        }
        line.push(' ');
        line.push_str(name);
    }
    line.push('\n');
    Some(line)
}

fn start_ticks(stat: &[u8]) -> Option<u64> {
    let fields = stat.rsplit(|b| *b == b')').next()?;
    std::str::from_utf8(fields)
        .ok()?
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

fn snapshot(guarded: bool) -> io::Result<String> {
    let policy = crate::ui::device::Plans::saved_preview()?;
    let mut rows = Vec::new();
    for app in policy.applications {
        let [mode, ipv4, ipv6] = match app.session_choice() {
            // Keep the PID in the inventory so it cannot silently share
            // another application's assignment while its link is unknown.
            Err(_) if guarded => [0, 0, 0],
            result => result?,
        };
        for pid in app.pids {
            let stat = match std::fs::read(format!("/proc/{pid}/stat")) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => other?,
            };
            let ticks =
                start_ticks(&stat).ok_or_else(|| io::Error::other("Invalid process start time"))?;
            rows.push([u64::from(pid), ticks, mode, ipv4, ipv6]);
        }
    }
    let request = format!("{}\n", serde_json::to_string(&rows)?);
    if rows.len() > 512 || request.len() >= 32768 {
        return Err(io::Error::other(
            "Too many processes for one routing session.",
        ));
    }
    Ok(request)
}

fn exchange(
    mut stream: UnixStream,
    request: &str,
    mut output: impl Write,
    mut scan: impl FnMut() -> io::Result<String>,
    active_callback: impl FnOnce(),
) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.set_read_timeout(Some(Duration::from_secs(90)))?;
    stream.write_all(request.as_bytes())?;
    let guarded = request.starts_with("v4 guard ") || request.starts_with("v4 resume ");
    let apps = guarded || request.starts_with("v3 apps ");
    let version = if guarded {
        "v4"
    } else if apps {
        "v3"
    } else {
        "v1"
    };
    let prompt_bytes = format!("{version} snapshot\n");
    let mut inventory = || match scan() {
        Err(e) if guarded => {
            eprintln!("Lane: discovery failed ({e}). Blocking desktop app traffic until recovery.");
            Ok("null\n".to_owned())
        }
        result => result,
    };
    let denied = || {
        io::Error::other(
            "Session not confirmed. Check Polkit authorization and lane-routing.service logs.",
        )
    };
    if apps {
        let mut prompt = [0; 12];
        stream.read_exact(&mut prompt).map_err(|_| denied())?;
        if prompt != prompt_bytes.as_bytes() {
            return Err(denied());
        }
        stream.write_all(inventory()?.as_bytes())?;
    }
    let mut active = [0; 10];
    if stream.read_exact(&mut active).is_err() || active != format!("{version} active\n").as_bytes()
    {
        return Err(denied());
    }
    active_callback();
    if guarded {
        writeln!(
            output,
            "Desktop guard active. Unclassified external TCP and UDP in app.slice are blocked. Ctrl+C restores ordinary routing."
        )?;
    } else if apps {
        writeln!(
            output,
            "Application routing follows saved choices for up to 60 seconds. Checking scopes every 2 seconds. Ctrl+C ends the session."
        )?;
    } else {
        writeln!(
            output,
            "Marked routing active for up to 60 seconds. Ctrl+C ends the session. Ordinary applications are unchanged."
        )?;
    }
    output.flush()?;
    loop {
        let mut message = [0; 12];
        stream.read_exact(&mut message).map_err(|_| io::Error::other(
            "Cleanup unconfirmed. Check lane-routing.service or start lane-routing-rollback.service as administrator.",
        ))?;
        if message == format!("{version} restored\n").as_bytes() {
            break;
        }
        if !apps || message != prompt_bytes.as_bytes() {
            return Err(io::Error::other(
                "Unexpected helper response. Cleanup unconfirmed.",
            ));
        }
        stream.write_all(inventory()?.as_bytes())?;
    }
    writeln!(output, "Lane session routes removed.")
}

fn connect() -> io::Result<UnixStream> {
    if Uid::current().is_root() || Uid::effective() != Uid::current() {
        return Err(io::Error::other("Run Lane as your regular desktop user."));
    }
    let socket = UnixStream::connect("/run/lane-routing.sock").map_err(|e| {
        io::Error::other(format!(
            "Optional system helper unavailable ({e}). No session started."
        ))
    })?;
    let peer = getsockopt(&socket, PeerCredentials)?;
    if peer.uid() != 0 {
        return Err(io::Error::other("Expected a root-owned system helper."));
    }
    Ok(socket)
}

/// This is a startup hint only. The system service independently validates
/// the peer, active desktop session and root-owned approval on every resume.
pub(crate) fn approved() -> Option<Vec<String>> {
    use std::os::unix::fs::MetadataExt;
    let path = format!("/var/lib/lane-routing/{}.json", Uid::current().as_raw());
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.len() > 128 {
        return None;
    }
    let names: Vec<String> = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    frame(&names.iter().map(Into::into).collect::<Vec<_>>())?;
    Some(names)
}

pub(crate) fn configure(links: Option<&[OsString]>) -> io::Result<()> {
    let (request, reply) = match links {
        Some(names) => (
            frame(names)
                .ok_or_else(|| io::Error::other("Invalid guard interfaces"))?
                .replacen("v1 lease ", "v4 remember ", 1),
            "v4 saved\n",
        ),
        None => ("v4 revoke\n".into(), "v4 revoked\n"),
    };
    let mut socket = connect()?;
    socket.set_read_timeout(Some(Duration::from_secs(75)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    socket.write_all(request.as_bytes())?;
    let mut ack = vec![0; reply.len()];
    if socket.read_exact(&mut ack).is_err() || ack != reply.as_bytes() {
        return Err(io::Error::other(
            "Approval change unconfirmed. Stop any active session and check lane-routing.service.",
        ));
    }
    Ok(())
}

/// The UI owns the sender. Closing its last handle stops at the next poll.
/// Keep reading until the helper explicitly confirms journal cleanup.
pub(crate) fn guard(
    links: Vec<OsString>,
    resume: bool,
    stop: async_channel::Receiver<()>,
    ready: impl FnOnce(),
) -> io::Result<()> {
    let request = frame(&links)
        .ok_or_else(|| io::Error::other("Invalid guard interfaces"))?
        .replacen(
            "v1 lease ",
            if resume { "v4 resume " } else { "v4 guard " },
            1,
        );
    run_guard(connect()?, &request, stop, ready, || snapshot(true))
}

fn run_guard(
    socket: UnixStream,
    request: &str,
    stop: async_channel::Receiver<()>,
    ready: impl FnOnce(),
    mut scan: impl FnMut() -> io::Result<String>,
) -> io::Result<()> {
    exchange(
        socket,
        request,
        io::sink(),
        || {
            if stop.is_closed() {
                return Ok("v4 stop\n".into());
            }
            scan()
        },
        ready,
    )
}

pub fn run(args: &[OsString]) -> ExitCode {
    let remember = args.first().is_some_and(|a| a == "--remember");
    let revoke = args.first().is_some_and(|a| a == "--revoke");
    if remember || revoke {
        if (remember && frame(&args[1..]).is_none()) || (revoke && args.len() != 1) {
            eprintln!("Usage: lane routing-session --remember IFACE [SECOND_IFACE] | --revoke");
            return ExitCode::from(2);
        }
        return match configure(remember.then_some(&args[1..])) {
            Ok(()) => {
                println!(
                    "{}",
                    if remember {
                        "Guard approved for tray startup."
                    } else {
                        "Guard approval revoked."
                    }
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Lane: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let apps = args.first().is_some_and(|arg| arg == "--apps");
    let guarded = args.first().is_some_and(|arg| arg == "--guard");
    let Some(request) = frame(&args[usize::from(apps || guarded)..]) else {
        eprintln!("Usage: lane routing-session [--apps|--guard] IFACE [SECOND_IFACE]");
        return ExitCode::from(2);
    };
    let request = if guarded {
        request.replacen("v1 lease ", "v4 guard ", 1)
    } else if apps {
        request.replacen("v1 lease ", "v3 apps ", 1)
    } else {
        request
    };
    match connect().and_then(|socket| {
        exchange(
            socket,
            &request,
            io::stdout().lock(),
            || snapshot(guarded),
            || {},
        )
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Lane: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ui_stop_waits_for_confirmed_cleanup() -> io::Result<()> {
        for confirmed in [false, true] {
            let (client, mut server) = UnixStream::pair()?;
            let (stop, cancelled) = async_channel::bounded(1);
            let mut ready = false;
            server.write_all(b"v4 snapshot\nv4 active\nv4 snapshot\n")?;
            if confirmed {
                server.write_all(b"v4 restored\n")?;
            }
            server.shutdown(std::net::Shutdown::Write)?;
            let result = run_guard(
                client,
                "v4 guard eth0\n",
                cancelled,
                || {
                    ready = true;
                    stop.close();
                },
                || Ok("[]\n".into()),
            );
            assert!(ready);
            assert_eq!(result.is_ok(), confirmed);
            let mut sent = String::new();
            server.read_to_string(&mut sent)?;
            assert_eq!(sent, "v4 guard eth0\n[]\nv4 stop\n");
        }
        Ok(())
    }
    #[test]
    fn guarded_scan_failure_keeps_controller_alive() -> io::Result<()> {
        let (client, mut server) = UnixStream::pair()?;
        server.write_all(b"v4 snapshot\nv4 active\nv4 snapshot\nv4 restored\n")?;
        let mut initial = true;
        exchange(
            client,
            "v4 guard eth0\n",
            Vec::new(),
            || {
                if std::mem::take(&mut initial) {
                    Err(io::Error::other("discovery unavailable"))
                } else {
                    Ok("[[23,42,2,1,0]]\n".into())
                }
            },
            || {},
        )?;
        let mut sent = String::new();
        server.read_to_string(&mut sent)?;
        assert_eq!(sent, "v4 guard eth0\nnull\n[[23,42,2,1,0]]\n");
        Ok(())
    }
    #[test]
    fn application_session_needs_matching_confirmation() -> io::Result<()> {
        assert!(start_ticks(&std::fs::read("/proc/self/stat")?).is_some());
        for version in ["v1", "v3"] {
            let (client, mut server) = UnixStream::pair()?;
            server.write_all(
                format!("v3 snapshot\n{version} active\nv3 snapshot\n{version} restored\n")
                    .as_bytes(),
            )?;
            let mut output = Vec::new();
            let mut count = 0;
            let result = exchange(
                client,
                "v3 apps eth0\n",
                &mut output,
                || {
                    count += 1;
                    Ok(format!("[[23,42,2,{count},0]]\n"))
                },
                || {},
            );
            if version == "v3" {
                let mut sent = String::new();
                server.read_to_string(&mut sent)?;
                assert_eq!(sent, "v3 apps eth0\n[[23,42,2,1,0]]\n[[23,42,2,2,0]]\n");
            }
            assert_eq!(result.is_ok(), version == "v3");
            assert_eq!(output.starts_with(b"Application routing"), version == "v3");
        }
        Ok(())
    }
    #[test]
    fn allow_only_distinct_interface_names() {
        assert_eq!(
            frame(&["enp2s0".into(), "wlan0".into()]).as_deref(),
            Some("v1 lease enp2s0 wlan0\n")
        );
        for name in ["", "lo", "bad\nname", "--help", "1234567890123456", "a b"] {
            assert!(frame(&[name.into()]).is_none());
        }
        assert!(frame(&["eth0".into(), "eth0".into()]).is_none());
    }
    #[test]
    fn completion_needs_explicit_restore_acknowledgement() -> io::Result<()> {
        for reply in ["v1 active\nv1 restored\n", "v1 active\n", "denied\n"] {
            let (client, mut server) = UnixStream::pair()?;
            server.write_all(reply.as_bytes())?;
            server.shutdown(std::net::Shutdown::Write)?;
            let request = "v1 lease eth0\n";
            let result = exchange(client, request, Vec::new(), || snapshot(false), || {});
            assert_eq!(result.is_ok(), reply.contains("restored"));
            let mut actual = String::new();
            server.read_to_string(&mut actual)?;
            assert_eq!(actual, request);
        }
        Ok(())
    }
}
