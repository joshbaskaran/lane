//! Exercise the same nft batch used by a real launch, with no host uplink.
use super::{Lab, fail, sent};
use nix::sched::{CloneFlags, unshare};
use std::{io, net::UdpSocket};

fn check(bind: &str, target: &str, allowed: bool) -> io::Result<()> {
    let socket = UdpSocket::bind(bind)?;
    let before = sent("lane0")?;
    match socket.send_to(b"lane", target) {
        Ok(4) if allowed && sent("lane0")? > before => Ok(()),
        Err(e)
            if !allowed
                && e.kind() == io::ErrorKind::PermissionDenied
                && sent("lane0")? == before =>
        {
            Ok(())
        }
        result => Err(fail(format!(
            "Unexpected private firewall result for {target}: {result:?}"
        ))),
    }
}

pub(super) fn run() -> io::Result<()> {
    unshare(CloneFlags::CLONE_NEWNET)?;
    let lab = Lab::empty()?;
    lab.ip(&["link", "add", "lane0", "type", "dummy"])?;
    lab.ip(&["link", "set", "lane0", "up"])?;
    for (family, ip) in [("-4", "192.0.2.10/32"), ("-6", "2001:db8::10/128")] {
        lab.ip(&[family, "addr", "add", ip, "dev", "lane0", "nodad"])?;
        lab.ip(&[family, "route", "add", "default", "dev", "lane0"])?;
    }
    crate::launch::child::filter(&[
        "192.0.2.53".parse().map_err(io::Error::other)?,
        "2001:db8::53".parse().map_err(io::Error::other)?,
    ])?;
    for (bind, approved, other, private, regular) in [
        (
            "0.0.0.0:0",
            "192.0.2.53:53",
            "192.0.2.54:53",
            "10.0.0.1:443",
            "203.0.113.1:443",
        ),
        (
            "[::]:0",
            "[2001:db8::53]:53",
            "[2001:db8::54]:53",
            "[fd00::1]:443",
            "[2001:db8::1]:443",
        ),
    ] {
        check(bind, approved, true)?;
        check(bind, other, false)?;
        check(bind, private, false)?;
        check(bind, regular, true)?;
    }
    Ok(())
}
