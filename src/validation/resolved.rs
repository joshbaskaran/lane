//! Separate mount trees prevent access to host resolver sockets and settings.
use super::fail;
use std::{io, process::Command, thread};

fn group(answer: &str) -> io::Result<()> {
    let result = Command::new("/usr/bin/timeout")
        .args([
            "20",
            "/usr/bin/bwrap",
            "--unshare-user",
            "--uid",
            "0",
            "--gid",
            "0",
            "--unshare-net",
            "--unshare-pid",
            "--unshare-ipc",
            "--unshare-uts",
            "--hostname",
            "lane-lab",
            "--die-with-parent",
            "--clearenv",
            "--cap-add",
            "CAP_SETPCAP",
            "--cap-add",
            "CAP_SETUID",
            "--cap-add",
            "CAP_SETGID",
            "--cap-add",
            "CAP_NET_RAW",
            "--cap-add",
            "CAP_NET_BIND_SERVICE",
            "--cap-add",
            "CAP_NET_ADMIN",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/bin",
            "/bin",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/run",
            "--tmpfs",
            "/etc",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/etc/systemd",
            "--dir",
            "/run/systemd/resolve",
            "--dir",
            "/sys",
            "--setenv",
            "SYSTEMD_LOG_LEVEL",
            "warning",
            "--",
            "/usr/bin/python3",
            "-IS",
            "-c",
            include_str!("resolved.py"),
            answer,
        ])
        .env_clear()
        .output()?;
    if !result.status.success() {
        return Err(fail(format!(
            "Private systemd-resolved ({}) {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        )));
    }
    Ok(())
}

pub(super) fn run() -> io::Result<()> {
    thread::scope(|scope| {
        let first = scope.spawn(|| group("41"));
        let second = group("81");
        first
            .join()
            .map_err(|_| fail("Resolver worker stopped"))??;
        second
    })
}
