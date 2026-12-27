//! A short-lived route controller models an interrupted policy update.
use super::*;
use std::{net::UdpSocket, time::Duration};

fn interrupt() -> io::Result<()> {
    // The strict terminal rules are already in place. Stop the controller
    // after route withdrawal and before it can install replacements.
    let mut child = Command::new("/usr/bin/bash")
        .args([
            "--noprofile",
            "--norc",
            "-ec",
            r#"
            /usr/bin/ip -4 route del default table 103
            /usr/bin/ip -6 route del default table 103
            printf y
            read -r resume
            /usr/bin/ip -4 route add default dev lane-a table 103
            /usr/bin/ip -6 route add default dev lane-a table 103
        "#,
        ])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut ready = [0];
    let result = child
        .stdout
        .take()
        .ok_or_else(|| fail("Missing controller pipe"))
        .and_then(|mut pipe| pipe.read_exact(&mut ready));
    let killed = child.kill();
    let status = child.wait()?;
    result?;
    killed?;
    if status.success() || ready != *b"y" {
        return Err(fail("Expected interrupted route update"));
    }
    Ok(())
}

pub(super) fn check(selected: &mut Launch, peer: &mut Launch) -> io::Result<()> {
    setns(&selected.net, CloneFlags::CLONE_NEWNET)?;
    Lab.ip(&["link", "set", "lo", "up"])?;
    interrupt()?;
    for (family, local, lan, nearby) in [
        ("-4", "127.0.0.1:0", "192.168.50.1", "192.168.50.2"),
        ("-6", "[::1]:0", "fd00:50::1", "fd00:50::2"),
    ] {
        selected.probe(family, None, false)?;
        let receiver = UdpSocket::bind(local)?;
        receiver.set_read_timeout(Some(Duration::from_secs(2)))?;
        let address = receiver.local_addr()?;
        let send = format!("printf lane >/dev/udp/{}/{}", address.ip(), address.port());
        let mut buf = [0; 8];
        if selected.command(&send)? != b'y' || receiver.recv(&mut buf)? != 4 || &buf[..4] != b"lane"
        {
            return Err(fail("Loopback delivery failed during controller loss"));
        }

        let send = format!("printf lane >/dev/udp/{lan}/9050");
        selected.verify_send(&send, None)?;
        // Only one synthetic LAN host is opted in. A neighboring destination
        // must stay blocked even with a working main default.
        Lab.ip(&[
            family, "rule", "add", "pref", "89", "to", lan, "lookup", "main",
        ])?;
        selected.verify_send(&send, Some(1))?;
        selected.verify_send(&format!("printf lane >/dev/udp/{nearby}/9050"), None)?;
        Lab.ip(&[family, "rule", "del", "pref", "89"])?;
        selected.verify_send(&send, None)?;
        peer.probe(family, Some(1), false)?;
        selected.route(family, Some(0))?;
        selected.probe(family, Some(0), false)?;
    }
    Ok(())
}
