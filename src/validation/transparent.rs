//! Classification by launch namespace. Only entered from the disposable lab.
mod outage;
mod running;
use super::{LINKS, Lab, fail, sent};
use nix::sched::{CloneFlags, setns, unshare};
use std::{
    fs::File,
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
};

struct Launch {
    net: File,
    process: Child,
}

impl Drop for Launch {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.wait();
    }
}

impl Launch {
    fn start() -> io::Result<Self> {
        unshare(CloneFlags::CLONE_NEWNET)?;
        let net = File::open("/proc/self/ns/net")?;
        let lab = Lab::empty()?;
        lab.links()?;
        // Keep a working default behind a terminal rule so a leak is observable.
        for family in ["-4", "-6"] {
            lab.ip(&[family, "rule", "add", "pref", "90", "lookup", "103"])?;
            lab.ip(&[family, "rule", "add", "pref", "91", "unreachable"])?;
            lab.ip(&[family, "route", "add", "default", "dev", LINKS[1]])?;
        }
        let process = Command::new("/usr/bin/setpriv")
            .args([
                "--bounding-set=-all",
                "--no-new-privs",
                "/usr/bin/bash",
                "--noprofile",
                "--norc",
            ])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self { net, process })
    }

    fn route(&self, family: &str, link: Option<usize>) -> io::Result<()> {
        setns(&self.net, CloneFlags::CLONE_NEWNET)?;
        match link {
            Some(index) => Lab.ip(&[
                family,
                "route",
                "replace",
                "default",
                "dev",
                LINKS[index],
                "table",
                "103",
            ])?,
            None => Lab.ip(&[family, "route", "del", "default", "table", "103"])?,
        };
        Ok(())
    }

    fn probe(&mut self, family: &str, expected: Option<usize>, descendant: bool) -> io::Result<()> {
        let target = if family == "-4" {
            "203.0.113.1"
        } else {
            "2001:db8:ff::1"
        };
        let send = format!("printf lane >/dev/udp/{target}/9050");
        let send = if descendant {
            format!("( {send} )")
        } else {
            send
        };
        self.verify_send(&send, expected)
    }

    fn command(&mut self, send: &str) -> io::Result<u8> {
        let input = self
            .process
            .stdin
            .as_mut()
            .ok_or_else(|| fail("Missing client input"))?;
        writeln!(input, "{{ {send}; }} 2>/dev/null && printf y || printf n")?;
        let mut reply = [0];
        self.process
            .stdout
            .as_mut()
            .ok_or_else(|| fail("Missing client output"))?
            .read_exact(&mut reply)?;
        Ok(reply[0])
    }

    fn verify_send(&mut self, send: &str, expected: Option<usize>) -> io::Result<()> {
        setns(&self.net, CloneFlags::CLONE_NEWNET)?;
        let before = counters()?;
        let reply = self.command(send)?;
        let after = counters()?;
        if !matches_probe(expected, reply, before, after) {
            return Err(fail(format!(
                "{send} expected link {expected:?}, client response {reply:?}, TX {before:?} → {after:?}"
            )));
        }
        Ok(())
    }
}

fn counters() -> io::Result<[u64; 2]> {
    Ok([sent(LINKS[0])?, sent(LINKS[1])?])
}

fn matches_probe(expected: Option<usize>, reply: u8, before: [u64; 2], after: [u64; 2]) -> bool {
    let mut wanted = before;
    if let Some(index) = expected {
        wanted[index] += 1;
    }
    after == wanted && reply == if expected.is_some() { b'y' } else { b'n' }
}

pub(super) fn run() -> io::Result<()> {
    let mut selected = Launch::start()?;
    let mut peer = Launch::start()?;
    for family in ["-4", "-6"] {
        peer.route(family, Some(1))?;
        selected.route(family, Some(0))?;
    }
    for (family, other) in [("-4", "-6"), ("-6", "-4")] {
        for link in [Some(0), Some(1), None, Some(0)] {
            selected.route(family, link)?;
            selected.probe(family, link, false)?;
            selected.probe(family, link, true)?;
            peer.probe(family, Some(1), false)?;
            selected.probe(other, Some(0), false)?;
        }
    }
    outage::check(&mut selected, &mut peer).map_err(|e| fail(format!("Controller loss: {e}")))?;
    running::check(&mut selected, &mut peer).map_err(|e| fail(format!("Running socket check: {e}")))
}

#[test]
fn require_exact_egress_and_consistent_client_result() {
    let check = |expected, reply, after| matches_probe(expected, reply, [5, 9], after);
    assert!(check(Some(0), b'y', [6, 9]));
    assert!(!check(Some(0), b'y', [5, 10]));
    assert!(!check(Some(0), b'y', [6, 10]));
    assert!(!check(Some(0), b'n', [6, 9]));
    assert!(check(None, b'n', [5, 9]));
    assert!(!check(None, b'y', [5, 9]));
    assert!(!check(None, b'n', [5, 10]));
}
