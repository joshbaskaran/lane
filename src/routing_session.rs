//! Explicit, bounded system helper session. No automatic service installation.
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

fn application_frame(header: &str) -> io::Result<String> {
    let policy = crate::ui::device::Plans::saved_preview()?;
    let mut rows = Vec::new();
    for app in policy.applications {
        let [mode, ipv4, ipv6] = app.session_choice()?;
        for pid in app.pids {
            let stat = std::fs::read(format!("/proc/{pid}/stat"))?;
            let ticks =
                start_ticks(&stat).ok_or_else(|| io::Error::other("Invalid process start time"))?;
            rows.push([u64::from(pid), ticks, mode, ipv4, ipv6]);
        }
    }
    if !rows.iter().any(|row| row[2] != 0) {
        return Err(io::Error::other(
            "No running apps have saved network choices.",
        ));
    }
    let links = header.trim_end().trim_start_matches("v1 lease ");
    let request = format!("v2 apps {links}|{}\n", serde_json::to_string(&rows)?);
    if rows.len() > 512 || request.len() >= 32768 {
        return Err(io::Error::other(
            "Too many processes for one routing session.",
        ));
    }
    Ok(request)
}

fn exchange(mut stream: UnixStream, request: &str, mut output: impl Write) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.set_read_timeout(Some(Duration::from_secs(90)))?;
    stream.write_all(request.as_bytes())?;
    let apps = request.starts_with("v2 apps ");
    let version = if apps { "v2" } else { "v1" };
    let mut active = [0; 10];
    if stream.read_exact(&mut active).is_err() || active != format!("{version} active\n").as_bytes()
    {
        return Err(io::Error::other(
            "Session not confirmed. Check Polkit authorization and lane-routing.service logs.",
        ));
    }
    if apps {
        writeln!(
            output,
            "Application routing active for eligible scopes for up to 60 seconds. Ctrl+C ends the session."
        )?;
    } else {
        writeln!(
            output,
            "Marked routing active for up to 60 seconds. Ctrl+C ends the session. Ordinary applications are unchanged."
        )?;
    }
    output.flush()?;
    let mut restored = [0; 12];
    if stream.read_exact(&mut restored).is_err()
        || restored != format!("{version} restored\n").as_bytes()
    {
        return Err(io::Error::other(
            "Cleanup unconfirmed. Check lane-routing.service or start lane-routing-rollback.service as administrator.",
        ));
    }
    writeln!(output, "Lane session routes removed.")
}

fn connect(request: &str) -> io::Result<()> {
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
    exchange(socket, request, io::stdout().lock())
}

pub fn run(args: &[OsString]) -> ExitCode {
    let apps = args.first().is_some_and(|arg| arg == "--apps");
    let Some(request) = frame(&args[usize::from(apps)..]) else {
        eprintln!("Usage: lane routing-session [--apps] IFACE [SECOND_IFACE]");
        return ExitCode::from(2);
    };
    let request = if apps {
        application_frame(&request)
    } else {
        Ok(request)
    };
    match request.and_then(|line| connect(&line)) {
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
    fn application_session_needs_matching_confirmation() -> io::Result<()> {
        assert!(start_ticks(&std::fs::read("/proc/self/stat")?).is_some());
        for version in ["v1", "v2"] {
            let (client, mut server) = UnixStream::pair()?;
            server.write_all(format!("{version} active\n{version} restored\n").as_bytes())?;
            let mut output = Vec::new();
            let result = exchange(client, "v2 apps eth0|[[23,42,2,3,0]]\n", &mut output);
            assert_eq!(result.is_ok(), version == "v2");
            assert_eq!(output.starts_with(b"Application routing"), version == "v2");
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
            let result = exchange(client, request, Vec::new());
            assert_eq!(result.is_ok(), reply.contains("restored"));
            let mut actual = String::new();
            server.read_to_string(&mut actual)?;
            assert_eq!(actual, request);
        }
        Ok(())
    }
}
