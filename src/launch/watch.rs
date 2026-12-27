//! One persistent guest. Replace only the forwarding process, always
//! removing the old tap before giving a new uplink access to the guest.
use super::{
    policy::{Pin, Selection},
    *,
};
use crate::diagnostics::{Kind, record};
use std::{
    fs,
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(400);

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(cmd: &mut Command) -> io::Result<Worker> {
    let parent = std::process::id();
    // SAFETY: only async-signal-safe Linux system calls between fork and
    // exec. Close the race with supervisor death before prctl.
    unsafe {
        cmd.pre_exec(move || {
            if nix::libc::prctl(nix::libc::PR_SET_PDEATHSIG, nix::libc::SIGKILL) != 0 {
                return Err(io::Error::last_os_error());
            }
            if nix::libc::getppid() as u32 != parent {
                return Err(io::Error::from_raw_os_error(nix::libc::ESRCH));
            }
            Ok(())
        });
    }
    cmd.spawn().map(Worker)
}

fn tap_ready(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/net/dev")).is_ok_and(|text| {
        text.lines()
            .any(|line| line.trim_start().starts_with("lane0:"))
    })
}

struct Forward {
    worker: Worker,
    pin: Pin,
    addresses: Vec<IpAddr>,
}

fn attach(guest: &Worker, link: &Interface, alias: IpAddr, server: IpAddr) -> io::Result<Forward> {
    let pin = Pin::capture(link).ok_or_else(|| fail("Missing link identity"))?;
    if nix::net::if_::if_nametoindex(link.name.as_str()) != Ok(pin.index) {
        return Err(fail("Network identity changed"));
    }
    let pid = guest.0.id();
    let mut cmd = helper(link);
    cmd.args([
        "--no-netns-quit",
        "--dns-forward",
        &alias.to_string(),
        "--dns-host",
        &server.to_string(),
    ])
    .arg(pid.to_string())
    .stdin(Stdio::null())
    .stdout(Stdio::null());
    let mut worker = spawn(&mut cmd)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !tap_ready(pid) {
        if let Some(status) = worker.0.try_wait()? {
            return Err(fail(format!("pasta stopped ({status})")));
        }
        if Instant::now() >= deadline {
            return Err(fail("Private interface did not appear"));
        }
        thread::sleep(Duration::from_millis(20));
    }
    if nix::net::if_::if_nametoindex(link.name.as_str()) != Ok(pin.index) {
        return Err(fail("Network changed during attachment"));
    }
    Ok(Forward {
        worker,
        pin,
        addresses: link.addresses.clone(),
    })
}

fn start_guest(program: &OsStr, tail: &[OsString], alias: IpAddr) -> io::Result<Worker> {
    let parent = network_id()?;
    let mut cmd = Command::new("/usr/bin/unshare");
    cmd.env_remove("XDG_DATA_HOME");
    cmd.args(["--map-root-user", "--net", "--"])
        .arg(std::env::current_exe()?)
        .arg("__lane_child")
        .arg(parent.to_string())
        .arg(alias.to_string())
        .arg(program)
        .args(tail);
    if std::env::var_os("LANE_REPORT").is_some() {
        cmd.env_remove("LANE_REPORT").stdout(Stdio::null());
    }
    let mut guest = spawn(&mut cmd)?;
    let path = format!("/proc/{}/ns/net", guest.0.id());
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if fs::metadata(&path).is_ok_and(|m| m.ino() != parent) {
            return Ok(guest);
        }
        if guest.0.try_wait()?.is_some() || Instant::now() >= deadline {
            return Err(fail("Could not create guest namespace"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

// Only the supervisor writes to the GUI datagram socket. The launch
// continues independently if the window closes and the receiver disappears.
fn tap_bytes(text: &str) -> Option<[u64; 2]> {
    let line = text
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("lane0:"))?;
    let mut fields = line.split_whitespace();
    Some([fields.next()?.parse().ok()?, fields.nth(7)?.parse().ok()?])
}

fn report(guest: &Worker, current: Option<&Forward>, epoch: u32) {
    if std::env::var_os("LANE_REPORT").is_some()
        && let Ok(bytes) = serde_json::to_vec(&policy::Report {
            pin: current.map(|a| a.pin.clone()),
            bytes: current
                .and_then(|_| fs::read_to_string(format!("/proc/{}/net/dev", guest.0.id())).ok())
                .and_then(|text| tap_bytes(&text)),
            epoch,
        })
    {
        use std::io::Write;
        let _ = io::stdout().lock().write_all(&bytes);
        let _ = io::stdout().flush();
    }
}

pub(super) fn run(args: &[OsString]) -> io::Result<ExitCode> {
    let [raw, program, tail @ ..] = args else {
        return Err(fail("Missing launch selection"));
    };
    if Uid::current().is_root()
        || Uid::current() != Uid::effective()
        || Gid::current() != Gid::effective()
    {
        return Err(fail("Run as a normal user"));
    }
    let policy: Selection =
        serde_json::from_str(raw.to_str().unwrap_or("")).map_err(io::Error::other)?;
    let event = |kind, link: Option<&str>| record(kind, Some(Path::new(program)), link);
    event(
        Kind::Starting,
        policy.primary.as_ref().map(|p| p.name.as_str()),
    );
    let links = discover().inspect_err(|_| event(Kind::LaunchFailed, None))?;
    let link = policy.choose(&links).ok_or_else(|| {
        event(Kind::LaunchFailed, None);
        fail("Network unavailable before launch")
    })?;
    let attached = |link: &Interface, restored: bool| {
        let kind = if policy.primary.as_ref().is_some_and(|pin| pin.matches(link)) {
            if restored {
                Kind::Restored
            } else {
                Kind::Primary
            }
        } else {
            Kind::Backup
        };
        event(kind, Some(&link.name));
    };
    let server =
        dns_servers(link).inspect_err(|_| event(Kind::DnsUnavailable, Some(&link.name)))?[0];
    // Keep the guest resolver file immutable. Every new forwarder maps the
    // same documentation address to the new link's own resolver.
    let alias = if server.is_ipv4() {
        "192.0.2.53"
    } else {
        "2001:db8::53"
    }
    .parse::<IpAddr>()
    .map_err(io::Error::other)?;
    let mut guest =
        start_guest(program, tail, alias).inspect_err(|_| event(Kind::LaunchFailed, None))?;
    let mut current = Some(
        attach(&guest, link, alias, server)
            .inspect_err(|_| event(Kind::ForwarderFailed, Some(&link.name)))?,
    );
    attached(link, false);
    let mut last_failure = None;
    let mut epoch = 0;
    report(&guest, current.as_ref(), epoch);
    eprintln!("Lane: attached to {}", link.name);
    loop {
        thread::sleep(POLL);
        if let Some(status) = guest.0.try_wait()? {
            event(
                if status.success() {
                    Kind::Exited
                } else {
                    Kind::AppFailed
                },
                None,
            );
            return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
        }
        let links = discover().unwrap_or_default();
        let next = policy.choose(&links);
        if let (Some(active), Some(link)) = (&mut current, next)
            && active.pin.matches(link)
            && active.addresses == link.addresses
            && active.worker.0.try_wait()?.is_none()
        {
            report(&guest, current.as_ref(), epoch);
            continue;
        }
        if let Some(previous) = current.take() {
            let name = previous.pin.name;
            drop(previous.worker);
            event(Kind::Blocked, Some(&name));
            epoch += 1;
            report(&guest, None, epoch);
            eprintln!("Lane: blocked · uplink lost or changed");
        }
        let Some(link) = next else {
            continue;
        };
        let mut reason = Kind::DnsUnavailable;
        let result = dns_servers(link).and_then(|servers| {
            let server = servers
                .into_iter()
                .find(|s| s.is_ipv4() == alias.is_ipv4())
                .ok_or_else(|| fail("No compatible DNS server"))?;
            reason = Kind::ForwarderFailed;
            attach(&guest, link, alias, server)
        });
        match result {
            Ok(active) => {
                current = Some(active);
                last_failure = None;
                attached(link, true);
                report(&guest, current.as_ref(), epoch);
                eprintln!("Lane: attached to {}", link.name);
            }
            Err(e) => {
                let failure = (reason, link.name.clone());
                if last_failure.as_ref() != Some(&failure) {
                    event(reason, Some(&link.name));
                    last_failure = Some(failure);
                }
                eprintln!("Lane: blocked · {e}");
                thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

#[test]
fn counters_only_use_guest_tap_and_byte_columns() {
    assert_eq!(
        tap_bytes("lo: 100 2 3 4 5 6 7 8 999\n lane0: 1024 2 3 4 5 6 7 8 777 9"),
        Some([1024, 777])
    );
    assert_eq!(tap_bytes("lane01: 1024 2 3 4 5 6 7 8 777"), None);
    assert_eq!(tap_bytes("lane0: 44"), None);
}
