//! Real endpoints across two disposable paths.
mod dns;
use super::{LINKS, Lab, fail, sent};
use nix::sched::{CloneFlags, setns, unshare};
use nix::sys::{
    socket::{setsockopt, sockopt::ReceiveTimeout},
    time::{TimeVal, TimeValLike},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::fd::AsRawFd,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(4);
const QUIET: Duration = Duration::from_millis(350);

fn namespace() -> io::Result<File> {
    unshare(CloneFlags::CLONE_NEWNET)?;
    Lab::empty()?.ip(&["link", "set", "lo", "up"])?;
    File::open("/proc/self/ns/net")
}

fn topology() -> io::Result<(File, File)> {
    let server = namespace()?;
    let client = namespace()?;
    let path = format!("/proc/{}/fd/{}", std::process::id(), server.as_raw_fd());
    for link in LINKS {
        Lab.ip(&[
            "link", "add", link, "type", "veth", "peer", "name", "remote",
        ])?;
        Lab.ip(&["link", "set", "remote", "netns", &path])?;
        setns(&server, CloneFlags::CLONE_NEWNET)?;
        Lab.ip(&["link", "set", "remote", "name", link])?;
        setns(&client, CloneFlags::CLONE_NEWNET)?;
    }
    for (net, mac) in [
        (&server, "02:00:00:00:00:02"),
        (&client, "02:00:00:00:00:01"),
    ] {
        setns(net, CloneFlags::CLONE_NEWNET)?;
        for link in LINKS {
            Lab.ip(&["link", "set", link, "address", mac, "addrgenmode", "none"])?;
            Lab.ip(&["link", "set", link, "up"])?;
        }
    }
    Ok((client, server))
}

fn endpoint(net: &File, family: &str, local: &str, peer: &str, mac: &str) -> io::Result<()> {
    setns(net, CloneFlags::CLONE_NEWNET)?;
    Lab.ip(&[family, "addr", "add", local, "dev", "lo", "nodad"])?;
    for link in LINKS {
        Lab.ip(&[
            family,
            "neigh",
            "replace",
            peer,
            "lladdr",
            mac,
            "nud",
            "permanent",
            "dev",
            link,
        ])?;
    }
    Ok(())
}

fn route(net: &File, family: &str, local: &str, peer: &str, link: &str) -> io::Result<()> {
    setns(net, CloneFlags::CLONE_NEWNET)?;
    Lab.ip(&[
        family, "route", "replace", peer, "dev", link, "src", local, "table", "103",
    ])?;
    Ok(())
}

fn exchange(
    tx: &mut TcpStream,
    rx: &mut TcpStream,
    udp: &UdpSocket,
    sink: &UdpSocket,
    index: usize,
) -> io::Result<()> {
    let before = sent(LINKS[index])?;
    let payload = [index as u8];
    tx.write_all(&payload)?;
    let mut data = [0];
    rx.read_exact(&mut data)?;
    if data != payload || sent(LINKS[index])? <= before {
        return Err(fail("Unexpected TCP delivery path"));
    }
    let before = sent(LINKS[index])?;
    udp.send(&payload)?;
    if sink.recv(&mut data)? != 1 || data != payload || sent(LINKS[index])? <= before {
        return Err(fail("Unexpected UDP delivery path"));
    }
    Ok(())
}

fn blocked<T>(result: io::Result<T>, kind: io::ErrorKind) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == kind => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(fail("Unexpected success during strict outage")),
    }
}

fn check(
    client: &File,
    server: &File,
    family: &str,
    local: &str,
    peer: &str,
    target: SocketAddr,
) -> io::Result<()> {
    endpoint(server, family, peer, local, "02:00:00:00:00:01")?;
    let listener = TcpListener::bind(target)?;
    let sink = UdpSocket::bind(target)?;
    sink.set_read_timeout(Some(WAIT))?;
    endpoint(client, family, local, peer, "02:00:00:00:00:02")?;
    for net in [server, client] {
        setns(net, CloneFlags::CLONE_NEWNET)?;
        Lab.ip(&[family, "rule", "add", "pref", "90", "lookup", "103"])?;
        Lab.ip(&[family, "rule", "add", "pref", "91", "unreachable"])?;
    }
    // A working main-table path would expose accidental fallback during failure.
    Lab.ip(&[family, "route", "add", peer, "dev", LINKS[0], "src", local])?;
    let switch = |index: usize| -> io::Result<()> {
        route(server, family, peer, local, LINKS[index])?;
        route(client, family, local, peer, LINKS[index])
    };
    switch(0)?;
    let mut tx = TcpStream::connect_timeout(&target, WAIT)?;
    tx.set_write_timeout(Some(WAIT))?;
    tx.set_nodelay(true)?;
    // The final handshake ACK may still be crossing the veth pair.
    setsockopt(
        &listener,
        ReceiveTimeout,
        &TimeVal::seconds(WAIT.as_secs() as i64),
    )?;
    let (mut rx, _) = listener.accept()?;
    rx.set_read_timeout(Some(WAIT))?;
    let udp = UdpSocket::bind((tx.local_addr()?.ip(), 0))?;
    udp.connect(target)?;
    exchange(&mut tx, &mut rx, &udp, &sink, 0)?;
    switch(1)?;
    exchange(&mut tx, &mut rx, &udp, &sink, 1)?;
    let _fresh = TcpStream::connect_timeout(&target, WAIT)?;
    let (_accepted, _) = listener.accept()?;

    // Withdraw the selected route explicitly. A down link can retain a
    // linkdown route, depending on the kernel's address-family settings.
    Lab.ip(&["link", "set", LINKS[1], "down"])?;
    Lab.ip(&[family, "route", "flush", "table", "103"])?;
    let before = sent(LINKS[0])?;
    blocked(
        TcpStream::connect_timeout(&target, WAIT),
        io::ErrorKind::NetworkUnreachable,
    )?;
    blocked(udp.send(b"x"), io::ErrorKind::NetworkUnreachable)?;
    // A successful TCP write only confirms that the kernel accepted data.
    tx.write_all(b"q")?;
    rx.set_read_timeout(Some(QUIET))?;
    let mut byte = [0];
    blocked(rx.read(&mut byte), io::ErrorKind::WouldBlock)?;
    if sent(LINKS[0])? != before {
        return Err(fail("Unexpected fallback traffic"));
    }
    switch(0)?;
    rx.set_read_timeout(Some(WAIT))?;
    rx.read_exact(&mut byte)?;
    if byte != *b"q" {
        return Err(fail("Missing queued TCP byte"));
    }
    exchange(&mut tx, &mut rx, &udp, &sink, 0)?;
    let _recovered = TcpStream::connect_timeout(&target, WAIT)?;
    listener.accept()?;
    Ok(())
}

pub(super) fn run(out: &mut impl Write) -> io::Result<()> {
    for (family, local, peer, label) in [
        ("-4", "192.0.2.10", "192.0.2.20", "IPv4"),
        ("-6", "2001:db8::10", "2001:db8::20", "IPv6"),
    ] {
        let (client, server) =
            topology().map_err(|e| fail(format!("Virtual Ethernet setup: {e}")))?;
        let target = SocketAddr::new(peer.parse().map_err(io::Error::other)?, 9050);
        check(&client, &server, family, local, peer, target)
            .map_err(|e| fail(format!("{label} socket continuity: {e}")))?;
        writeln!(
            out,
            "PASS  {label} · open TCP and UDP switched links · queued TCP arrived after recovery"
        )?;
        dns::run(family, local, peer)
            .map_err(|e| fail(format!("{label} address and DNS isolation: {e}")))?;
        writeln!(
            out,
            "PASS  {label} · new source verified · local DNS isolated · UDP and TCP fallback blocked"
        )?;
        writeln!(
            out,
            "PASS  {label} · shared glibc resolver · DoT + DoH recovery and TLS name checks"
        )?;
    }
    Ok(())
}

#[test]
fn outage_requires_the_expected_error() {
    use io::ErrorKind::*;
    assert!(blocked(Ok(0), WouldBlock).is_err());
    assert!(blocked::<()>(Err(TimedOut.into()), NetworkUnreachable).is_err());
    assert!(blocked::<()>(Err(NetworkUnreachable.into()), NetworkUnreachable).is_ok());
}
