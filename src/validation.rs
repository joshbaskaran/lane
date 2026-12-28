//! Runs only in the single-threaded CLI process, before starting GPUI or IPC.
//! No host interface names, targets or commands are accepted.
mod clients;
mod failover;
mod launch;
mod resolved;
mod streams;
mod transparent;
use crate::routing::{Decision, Policy};
use nix::{
    sched::{CloneFlags, unshare},
    sys::socket::{setsockopt, sockopt::Mark},
    unistd::{Gid, Uid},
};
use std::{
    fs,
    io::{self, Write},
    net::{IpAddr, UdpSocket},
    process::Command,
};

struct Lab;
const LINKS: [&str; 2] = ["lane-a", "lane-b"];
const TABLES: [&str; 2] = ["101", "102"];

// The mark identifies a cooperating test client, independently of its target.
const CLIENTS: [(u32, usize, Policy); 4] = [
    (11, 0, Policy::Strict),
    (12, 1, Policy::Strict),
    (13, 0, Policy::Fallback),
    (14, 0, Policy::Backup(1)),
];

fn fail(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

impl Lab {
    fn enter() -> io::Result<Self> {
        let uid = Uid::current();
        let gid = Gid::current();
        if uid.is_root() || uid != Uid::effective() || gid != Gid::effective() {
            return Err(fail("Run validation as your normal, unprivileged user."));
        }
        let original = fs::read_link("/proc/self/ns/net")?;
        unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNET).map_err(|e| {
            fail(format!(
                "Cannot create disposable user and network namespaces ({e}). Validation stopped."
            ))
        })?;
        if original == fs::read_link("/proc/self/ns/net")? {
            return Err(fail("Network namespace did not change"));
        }
        fs::write("/proc/self/setgroups", "deny")?;
        fs::write("/proc/self/uid_map", format!("0 {uid} 1\n"))?;
        fs::write("/proc/self/gid_map", format!("0 {gid} 1\n"))?;
        Self::empty()
    }

    fn empty() -> io::Result<Self> {
        let lab = Lab;
        let links = lab.ip(&["-o", "link", "show"])?;
        if links.lines().count() != 1 || !links.contains(": lo:") {
            return Err(fail(
                "Expected an empty network namespace with only loopback",
            ));
        }
        Ok(lab)
    }

    fn ip(&self, args: &[&str]) -> io::Result<String> {
        let output = Command::new("/usr/bin/ip")
            .args(args)
            .env_clear()
            .output()
            .map_err(|e| fail(format!("Cannot run /usr/bin/ip (iproute2): {e}")))?;
        if !output.status.success() {
            return Err(fail(format!(
                "Isolated ip {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn links(&self) -> io::Result<()> {
        for name in LINKS {
            self.ip(&["link", "add", name, "type", "dummy"])?;
            self.ip(&["link", "set", name, "up"])?;
        }
        for family in ["-4", "-6"] {
            for (index, name) in LINKS.iter().enumerate() {
                self.configure(family, index, name)?;
            }
        }
        Ok(())
    }

    fn setup(&self) -> io::Result<()> {
        self.links()?;
        for family in ["-4", "-6"] {
            for (mark, primary, policy) in CLIENTS {
                let mark = mark.to_string();
                self.ip(&[
                    family,
                    "rule",
                    "add",
                    "pref",
                    "100",
                    "fwmark",
                    &mark,
                    "lookup",
                    TABLES[primary],
                ])?;
                if let Policy::Backup(backup) = policy {
                    self.ip(&[
                        family,
                        "rule",
                        "add",
                        "pref",
                        "101",
                        "fwmark",
                        &mark,
                        "lookup",
                        TABLES[backup],
                    ])?;
                }
                if policy != Policy::Fallback {
                    self.ip(&[
                        family,
                        "rule",
                        "add",
                        "pref",
                        "102",
                        "fwmark",
                        &mark,
                        "unreachable",
                    ])?;
                }
            }
            // A usable main-table route makes unintended fallback observable.
            self.ip(&[family, "route", "add", "default", "dev", LINKS[1]])?;
        }
        Ok(())
    }
    fn configure(&self, family: &str, index: usize, name: &str) -> io::Result<()> {
        let addr = source(family, index);
        let prefix = if family == "-4" { 32 } else { 128 };
        let cidr = format!("{addr}/{prefix}");
        let mut args = vec![family, "addr", "replace", &cidr, "dev", name];
        if family == "-6" {
            args.push("nodad");
        }
        self.ip(&args)?;
        self.ip(&[
            family,
            "route",
            "replace",
            "default",
            "dev",
            name,
            "table",
            TABLES[index],
        ])?;
        Ok(())
    }
}

fn source(family: &str, index: usize) -> IpAddr {
    if family == "-4" {
        IpAddr::from([192, 0, 2, index as u8 + 1])
    } else {
        IpAddr::from([0x2001, 0xdb8, index as u16 + 1, 0, 0, 0, 0, 1])
    }
}

fn sent(name: &str) -> io::Result<u64> {
    let data = fs::read_to_string("/proc/net/dev")?;
    data.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.trim() == name)
        .and_then(|(_, values)| values.split_whitespace().nth(9)?.parse().ok())
        .ok_or_else(|| fail(format!("Missing TX counter for {name}")))
}

fn probe(family: &str, mark: u32, expected: Option<usize>) -> io::Result<()> {
    let (bind, dest) = if family == "-4" {
        ("0.0.0.0:0", "203.0.113.1:9050")
    } else {
        ("[::]:0", "[2001:db8:ff::1]:9050")
    };
    let socket = UdpSocket::bind(bind)?;
    setsockopt(&socket, Mark, &mark)?;
    let connected = socket.connect(dest);
    let Some(index) = expected else {
        return match connected {
            Err(e) if e.kind() == io::ErrorKind::NetworkUnreachable => Ok(()),
            other => Err(fail(format!(
                "Expected {family} mark {mark} to be unreachable, got {other:?}"
            ))),
        };
    };
    connected?;
    let actual = socket.local_addr()?.ip();
    if actual != source(family, index) {
        return Err(fail(format!(
            "Unexpected {family} source for mark {mark}: {actual}"
        )));
    }
    let before = sent(LINKS[index])?;
    socket.send(b"lane isolated probe")?;
    if sent(LINKS[index])? <= before {
        return Err(fail(format!(
            "No {family} egress observed on {}",
            LINKS[index]
        )));
    }
    Ok(())
}

fn check_clients(family: &str, available: [bool; 2]) -> io::Result<()> {
    probe(family, 0, Some(1))?;
    for (mark, primary, policy) in CLIENTS {
        let expected = match policy.resolve(&primary, |i| available[*i]) {
            Decision::Route(n) => Some(n),
            Decision::System => Some(1),
            Decision::Block => None,
        };
        probe(family, mark, expected)?;
    }
    Ok(())
}

pub fn run(out: &mut impl Write) -> io::Result<()> {
    let lab = Lab::enter()?;
    lab.setup()?;
    let parent = std::os::unix::fs::MetadataExt::ino(&fs::metadata("/proc/self/ns/net")?);
    for (family, mode) in [
        ("4", "normal"),
        ("6", "normal"),
        ("4", "disconnect"),
        ("6", "disconnect"),
        ("4", "orphan"),
        ("6", "orphan"),
    ] {
        let result = Command::new("/usr/bin/timeout")
            .env_clear()
            .args([
                "15",
                "/usr/bin/unshare",
                "-npf",
                "--mount-proc",
                "/usr/bin/python3",
                "-IS",
                "-c",
                include_str!("validation/shared.py"),
                &parent.to_string(),
                family,
                mode,
            ])
            .arg(std::env::current_exe()?)
            .output()?;
        if !result.status.success() {
            return Err(fail(format!(
                "Shared desktop lab (IPv{family}, {mode}, {}): {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            )));
        }
    }
    writeln!(
        out,
        "PASS  Shared desktop · IPv4 + IPv6 TCP and UDP default, executable override, loss and rollback"
    )?;
    writeln!(
        out,
        "PASS  Shared desktop · concurrent packets, shared descriptors, port reuse and controller loss"
    )?;
    writeln!(
        out,
        "PASS  Routing helper · capability limits, activation checks, sender verification and controller exit with inherited socket"
    )?;
    writeln!(
        out,
        "PASS  Identity routing · shared Proton and Wine loader, native client and duplicate name rejection"
    )?;
    writeln!(
        out,
        "PASS  Saved policies · default, exceptions, strict loss, backup, recovery and stale revision rejection"
    )?;
    writeln!(
        out,
        "PASS  Per-app DNS · resolver restrictions on TCP and UDP ports 53 and 853 across failover"
    )?;
    writeln!(out, "PASS  Disposable namespace · two dummy links")?;
    clients::run()?;
    writeln!(
        out,
        "PASS  Marked UDP · A → B → A while the peer stayed on B"
    )?;
    for family in ["-4", "-6"] {
        check_clients(family, [true, true])?;
        // Move just one client, then roll back without disturbing its peers.
        lab.ip(&[
            family, "rule", "add", "pref", "90", "fwmark", "11", "lookup", TABLES[1],
        ])?;
        probe(family, 11, Some(1))?;
        probe(family, 14, Some(0))?;
        lab.ip(&[family, "rule", "del", "pref", "90"])?;
        probe(family, 11, Some(0))?;
    }
    writeln!(
        out,
        "PASS  IPv4 + IPv6 · independent clients, reassignment and rollback"
    )?;
    lab.ip(&["-6", "route", "del", "default", "table", TABLES[0]])?;
    check_clients("-6", [false, true])?;
    check_clients("-4", [true, true])?;
    lab.ip(&["-6", "route", "del", "default", "table", TABLES[1]])?;
    check_clients("-6", [false, false])?;
    writeln!(
        out,
        "PASS  Missing IPv6 routes · no unapproved default fallback"
    )?;
    lab.configure("-6", 1, LINKS[1])?;
    lab.ip(&["link", "set", LINKS[0], "down"])?;
    for family in ["-4", "-6"] {
        check_clients(family, [false, true])?;
    }
    writeln!(
        out,
        "PASS  Link loss · strict rejection, fallback and backup"
    )?;
    lab.ip(&["link", "set", LINKS[0], "up"])?;
    for family in ["-4", "-6"] {
        lab.configure(family, 0, LINKS[0])?;
        check_clients(family, [true, true])?;
    }
    writeln!(out, "PASS  Recovery · primary restored for new UDP sockets")?;
    transparent::run().map_err(|e| fail(format!("Launch isolation: {e}")))?;
    writeln!(
        out,
        "PASS  Unmarked UDP · app and child switched, blocked and recovered on IPv4 + IPv6"
    )?;
    writeln!(
        out,
        "PASS  Running clients · socket reuse, executable change and exit detected"
    )?;
    writeln!(
        out,
        "PASS  Controller loss · strict routing held · localhost and explicit LAN access verified"
    )?;
    streams::run(out)?;
    launch::run().map_err(|e| fail(format!("Launch policy: {e}")))?;
    writeln!(
        out,
        "PASS  Rootless firewall · private addresses and unlisted DNS blocked on IPv4 + IPv6"
    )?;
    failover::run().map_err(|e| fail(format!("Dual uplink and WireGuard test: {e}")))?;
    writeln!(
        out,
        "PASS  Two synthetic uplinks · named backup and return · WireGuard replacement rejected"
    )?;
    resolved::run()?;
    writeln!(
        out,
        "PASS  systemd-resolved · separate IPC and caches · fresh answers after restart"
    )
}
