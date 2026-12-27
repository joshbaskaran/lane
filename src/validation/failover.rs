//! Keep both synthetic uplinks active and an independent peer sending while
//! injecting carrier, address and VPN loss inside one anonymous namespace.
use super::{Lab, fail, sent};
use crate::{discovery::networks::discover, launch::policy::Selection, routing::Policy};
use nix::{
    sched::{CloneFlags, unshare},
    sys::socket::{setsockopt, sockopt::BindToDevice},
};
use std::{ffi::OsString, io, net::UdpSocket};

const ETH: &str = "lab-eth";
const WIFI: &str = "lab-wifi";
const VPN: &str = "lab-wg";

fn check(selection: &Selection, expected: Option<&str>) -> io::Result<()> {
    let links = discover()?;
    let selected = selection.choose(&links).map(|link| link.name.as_str());
    if selected != expected {
        return Err(fail(format!(
            "Expected {expected:?}, selected {selected:?}"
        )));
    }
    if let Some(name) = selected
        && name != VPN
    {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        setsockopt(&socket, BindToDevice, &OsString::from(name))?;
        let before = sent(name)?;
        socket.send_to(b"lane", "203.0.113.1:9050")?;
        if sent(name)? <= before {
            return Err(fail("Missing selected link traffic"));
        }
    }
    Ok(())
}

pub(super) fn run() -> io::Result<()> {
    unshare(CloneFlags::CLONE_NEWNET)?;
    let lab = Lab::empty()?;
    for (i, link) in [ETH, WIFI, VPN].iter().enumerate() {
        lab.ip(&[
            "link",
            "add",
            link,
            "type",
            if *link == VPN { "wireguard" } else { "dummy" },
        ])?;
        lab.ip(&["link", "set", link, "up"])?;
        lab.ip(&["addr", "add", &format!("192.0.2.{}/32", i + 1), "dev", link])?;
        lab.ip(&[
            "route",
            "add",
            "default",
            "dev",
            link,
            "metric",
            &(i + 1).to_string(),
        ])?;
    }
    let links = discover()?;
    let policy = |name: &str, mode| -> io::Result<Selection> {
        let link = links
            .iter()
            .find(|l| l.name == name)
            .ok_or_else(|| fail("Missing lab link"))?;
        Ok(Selection::capture(&links, name, mode, link))
    };
    let active = policy(ETH, Policy::Backup(WIFI))?;
    let peer = policy(WIFI, Policy::Strict)?;
    let tunnel = policy(VPN, Policy::Strict)?;
    check(&active, Some(ETH))?;
    check(&peer, Some(WIFI))?;
    check(&tunnel, Some(VPN))?;
    lab.ip(&["link", "set", ETH, "down"])?;
    check(&active, Some(WIFI))?;
    check(&peer, Some(WIFI))?;
    // Keep a real socket pinned to the old tunnel as it disappears.
    let pinned = UdpSocket::bind("0.0.0.0:0")?;
    setsockopt(&pinned, BindToDevice, &OsString::from(VPN))?;
    lab.ip(&["link", "del", VPN])?;
    let before = sent(WIFI)?;
    check(&tunnel, None)?;
    lab.ip(&["link", "add", VPN, "type", "dummy"])?;
    lab.ip(&["link", "set", VPN, "up"])?;
    lab.ip(&["addr", "add", "192.0.2.3/32", "dev", VPN])?;
    check(&tunnel, None)?;
    if pinned.send_to(b"strict", "203.0.113.1:9050").is_ok() {
        return Err(fail("Orphaned VPN socket unexpectedly sent a packet"));
    }
    if sent(WIFI)? != before {
        return Err(fail("Unexpected Wi-Fi fallback"));
    }
    lab.ip(&["link", "set", ETH, "up"])?;
    lab.ip(&["route", "replace", "default", "dev", ETH, "metric", "1"])?;
    check(&active, Some(ETH))?;
    check(&peer, Some(WIFI))?;
    lab.ip(&["link", "set", ETH, "down"])?;
    lab.ip(&["link", "set", WIFI, "down"])?;
    check(&active, None)
}
