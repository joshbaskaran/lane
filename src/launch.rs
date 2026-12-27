//! Rootless launch. The discovery daemon never receives a command or argv.
pub(crate) mod child;
pub(crate) mod policy;
mod watch;
use crate::{
    discovery::networks::{Interface, discover},
    routing::{Decision, Policy},
};
use nix::unistd::{Gid, Uid};
use std::{
    ffi::{OsStr, OsString},
    io,
    net::IpAddr,
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::Path,
    process::{Command, ExitCode},
};

fn fail(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn name(s: &OsStr) -> io::Result<&str> {
    s.to_str()
        .filter(|v| {
            !v.is_empty()
                && v.len() < 16
                && !v.starts_with('-')
                && v.bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"_:-.".contains(&ch))
        })
        .ok_or_else(|| fail("Expected a Linux interface name"))
}

fn family(link: &Interface, v6: bool) -> bool {
    link.up
        && link.running
        && !link.internal
        && !link.addresses_unavailable
        && link.addresses.iter().any(|ip| usable(ip, v6))
}

pub(crate) fn usable(ip: &IpAddr, v6: bool) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(addr) => !v6 && !addr.is_link_local(),
        IpAddr::V6(addr) => v6 && !addr.is_unicast_link_local(),
    }
}

pub(crate) fn select<'a>(
    links: impl Iterator<Item = &'a Interface> + Clone,
    primary: &str,
    policy: Policy<&str>,
) -> io::Result<&'a Interface> {
    let find = |n: &str| {
        links
            .clone()
            .find(|l| l.name == n && (family(l, false) || family(l, true)))
    };
    match policy.resolve(&primary, |n| find(n).is_some()) {
        Decision::Route(n) => find(n),
        Decision::System => {
            let mut defaults = links.clone().filter(|l| {
                (l.default_v4 && family(l, false)) || (l.default_v6 && family(l, true))
            });
            let first = defaults.next();
            if defaults.next().is_some() {
                return Err(fail(
                    "Ambiguous default networks. Choose a backup explicitly.",
                ));
            }
            first
        }
        Decision::Block => None,
    }
    .ok_or_else(|| {
        fail(format!(
            "No eligible network for {primary}. Application was not started."
        ))
    })
}

fn resolvers(text: &str, link: &Interface) -> Vec<IpAddr> {
    text.split_once(": ")
        .map(|(_, s)| s)
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|s| s.parse::<IpAddr>().ok())
        .filter(|ip| usable(ip, ip.is_ipv6()) && family(link, ip.is_ipv6()))
        .take(3)
        .collect()
}

fn network_id() -> io::Result<u64> {
    Ok(std::fs::metadata("/proc/self/ns/net")?.ino())
}

fn resolver_setting(setting: &str, interface: &str) -> io::Result<String> {
    let result = Command::new("/usr/bin/resolvectl")
        .env_clear()
        .env("LC_ALL", "C")
        .args([setting, interface])
        .output()
        .map_err(|e| fail(format!("Cannot run resolvectl: {e}")))?;
    if !result.status.success() {
        return Err(fail(format!("Cannot read {setting} for {interface}")));
    }
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

pub(crate) struct Prepared {
    pub command: Command,
    pub selection: policy::Selection,
}

pub(crate) fn prepare(args: &[OsString]) -> io::Result<Prepared> {
    if Uid::current().is_root()
        || Uid::current() != Uid::effective()
        || Gid::current() != Gid::effective()
    {
        return Err(fail("Run Lane as your regular desktop user"));
    }
    let (primary, policy, program, tail) = match args {
        [p, sep, app, tail @ ..] if sep == "--" => (name(p)?, Policy::Strict, app, tail),
        [p, opt, sep, app, tail @ ..] if opt == "--fallback" && sep == "--" => {
            (name(p)?, Policy::Fallback, app, tail)
        }
        [p, opt, b, sep, app, tail @ ..] if opt == "--backup" && sep == "--" && p != b => {
            (name(p)?, Policy::Backup(name(b)?), app, tail)
        }
        _ => {
            return Err(fail(
                "Usage: lane launch IFACE [--backup IFACE | --fallback] -- /absolute/program [ARGS...]",
            ));
        }
    };
    let path = Path::new(program);
    if !path.is_absolute() || !path.is_file() || path.metadata()?.mode() & 0o111 == 0 {
        return Err(fail("Choose an absolute path to an executable file"));
    }
    use crate::diagnostics::{Kind, record};
    let request = match policy {
        Policy::Strict => Kind::StrictRequested,
        Policy::Backup(_) => Kind::BackupRequested,
        Policy::Fallback => Kind::FallbackRequested,
    };
    record(request, Some(path), Some(primary));
    let links =
        discover().inspect_err(|_| record(Kind::LaunchFailed, Some(path), Some(primary)))?;
    let link = select(links.iter(), primary, policy).inspect_err(|_| {
        record(Kind::LaunchFailed, Some(path), Some(primary));
    })?;
    let interface = name(OsStr::new(&link.name))?;
    let selection = policy::Selection::capture(&links, primary, policy, link);
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("__lane_watch")
        .arg(serde_json::to_string(&selection).map_err(io::Error::other)?)
        .arg(program)
        .args(tail);
    command.env_clear().env("PATH", "/usr/bin:/bin");
    for key in [
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "TERM",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
        "WAYLAND_DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let index = link.index.ok_or_else(|| fail("Missing interface index"))?;
    if nix::net::if_::if_nametoindex(interface) != Ok(index) {
        return Err(fail("Interface changed during launch. Try again."));
    }
    Ok(Prepared { command, selection })
}

fn dns_servers(link: &Interface) -> io::Result<Vec<IpAddr>> {
    let interface = name(OsStr::new(&link.name))?;
    for setting in ["dnsovertls", "dnssec"] {
        if !resolver_setting(setting, interface)?
            .trim()
            .ends_with(": no")
        {
            return Err(fail(format!(
                "Cannot preserve {setting} on {interface}. Launch cancelled."
            )));
        }
    }
    let dns = resolver_setting("dns", interface)?;
    if dns.contains('#') {
        return Err(fail("Named TLS resolvers require encrypted DNS support"));
    }
    let servers = resolvers(&dns, link);
    if servers.is_empty() {
        return Err(fail(format!(
            "No usable link-specific DNS for {interface}. Refusing host DNS fallback."
        )));
    }
    Ok(servers)
}

fn helper(link: &Interface) -> Command {
    let interface = &link.name;
    let mut pasta = Command::new("/usr/bin/pasta");
    pasta.args([
        "-q",
        "-f",
        "--config-net",
        "-D",
        "none",
        "-S",
        "none",
        "--no-map-gw",
        "-t",
        "none",
        "-u",
        "none",
        "-T",
        "none",
        "-U",
        "none",
        "-i",
        interface,
        "--ns-ifname",
        "lane0",
    ]);
    let v4 = family(link, false);
    let v6 = family(link, true);
    if link.kind == "Tunnel" && v4 {
        // Point-to-point VPNs may keep the default in a separate policy table.
        // Supply a guest-only next hop. Host sockets remain bound to the tunnel.
        pasta.args(["--gateway", "192.0.2.1"]);
    }
    if v4 {
        pasta.args(["--outbound-if4", interface]);
    } else {
        pasta.arg("-6");
    }
    if v6 {
        pasta.args(["--outbound-if6", interface]);
    } else {
        pasta.arg("-4");
    }
    pasta.env_clear();
    pasta
}

pub fn execute(mode: &OsStr, args: &[OsString]) -> ExitCode {
    let result = if mode == "__lane_child" {
        child::execute(args)
    } else if mode == "__lane_watch" {
        watch::run(args)
    } else {
        prepare(args).and_then(|mut launch| Err(launch.command.exec()))
    };
    match result {
        Err(error) => {
            eprintln!("Lane: launch stopped: {error}");
            ExitCode::FAILURE
        }
        Ok(code) => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn links() -> [Interface; 2] {
        ["eth0", "wifi"].map(|name| Interface {
            name: name.into(),
            up: true,
            running: name == "wifi",
            default_v4: true,
            addresses: vec!["192.0.2.10".parse().unwrap()],
            ..Default::default()
        })
    }
    #[test]
    fn strict_never_uses_an_unlisted_network() {
        let mut links = links();
        assert!(select(links.iter(), "eth0", Policy::Strict).is_err());
        assert_eq!(
            select(links.iter(), "eth0", Policy::Backup("wifi"))
                .unwrap()
                .name,
            "wifi"
        );
        assert_eq!(
            select(links.iter(), "eth0", Policy::Fallback).unwrap().name,
            "wifi"
        );
        links[0].running = true;
        assert!(select(links.iter(), "gone", Policy::Fallback).is_err());
    }
    #[test]
    fn dns_uses_only_matching_link_families() {
        assert_eq!(
            resolvers(
                "Link 3 (wifi): 127.0.0.53 ::1 fe80::1 2001:db8::1 192.0.2.53",
                &links()[1]
            ),
            vec![IpAddr::from([192, 0, 2, 53])]
        );
    }
}
