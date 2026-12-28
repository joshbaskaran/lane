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

fn exchange(mut stream: UnixStream, request: &str, mut output: impl Write) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.set_read_timeout(Some(Duration::from_secs(90)))?;
    stream.write_all(request.as_bytes())?;
    let mut active = [0; 10];
    if stream.read_exact(&mut active).is_err() || &active != b"v1 active\n" {
        return Err(io::Error::other(
            "Session not confirmed. Check Polkit authorization and lane-routing.service logs.",
        ));
    }
    writeln!(
        output,
        "Marked routing active for up to 60 seconds. Ctrl+C ends the session. Ordinary applications are unchanged."
    )?;
    output.flush()?;
    let mut restored = [0; 12];
    if stream.read_exact(&mut restored).is_err() || &restored != b"v1 restored\n" {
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
    let Some(request) = frame(args) else {
        eprintln!("Usage: lane routing-session IFACE [SECOND_IFACE]");
        return ExitCode::from(2);
    };
    match connect(&request) {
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
