//! Fixed wire-format DNS exchanges. Never consult the system resolver.
use super::*;
use io::ErrorKind::{NetworkUnreachable, WouldBlock};
use std::net::IpAddr;

// One recursive A query for lane.test. The fixture replies NXDOMAIN.
const QUERY: &[u8] =
    b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x04lane\x04test\x00\x00\x01\x00\x01";

fn frame(message: &[u8]) -> Vec<u8> {
    let mut bytes = (message.len() as u16).to_be_bytes().to_vec();
    bytes.extend_from_slice(message);
    bytes
}

fn read_frame(stream: &mut TcpStream, expected: &[u8]) -> io::Result<()> {
    let mut data = vec![0; expected.len()];
    stream.read_exact(&mut data)?;
    if data != expected {
        return Err(fail("Unexpected DNS TCP frame"));
    }
    Ok(())
}

struct Resolver {
    address: SocketAddr,
    udp: UdpSocket,
    tcp: TcpListener,
}

struct Session {
    udp: UdpSocket,
    tx: TcpStream,
    rx: TcpStream,
}

impl Resolver {
    fn bind(ip: &str) -> io::Result<Self> {
        let address = SocketAddr::new(ip.parse().map_err(io::Error::other)?, 53);
        let udp = UdpSocket::bind(address)?;
        udp.set_read_timeout(Some(WAIT))?;
        let tcp = TcpListener::bind(address)?;
        setsockopt(
            &tcp,
            ReceiveTimeout,
            &TimeVal::seconds(WAIT.as_secs() as i64),
        )?;
        Ok(Self { address, udp, tcp })
    }

    fn socket(&self) -> io::Result<UdpSocket> {
        let socket = UdpSocket::bind(if self.address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.set_read_timeout(Some(WAIT))?;
        Ok(socket)
    }

    fn query(&self, source: &str, link: &str) -> io::Result<Session> {
        let expected: IpAddr = source.parse().map_err(io::Error::other)?;
        let mut answer = QUERY.to_vec();
        answer[2..4].copy_from_slice(&[0x81, 0x83]);
        let before = sent(link)?;
        let udp = self.socket()?;
        udp.connect(self.address)?;
        udp.send(QUERY)?;
        let mut buf = [0; 512];
        let (len, from) = self.udp.recv_from(&mut buf)?;
        if from.ip() != expected || &buf[..len] != QUERY || sent(link)? <= before {
            return Err(fail("Unexpected UDP DNS source, path or query"));
        }
        self.udp.send_to(&answer, from)?;
        let len = udp.recv(&mut buf)?;
        if buf[..len] != answer {
            return Err(fail("Unexpected UDP DNS response"));
        }
        let before = sent(link)?;
        let mut tx = TcpStream::connect_timeout(&self.address, WAIT)?;
        let (mut rx, from) = self.tcp.accept()?;
        if from.ip() != expected || sent(link)? <= before {
            return Err(fail("Unexpected TCP DNS source or path"));
        }
        for stream in [&tx, &rx] {
            stream.set_read_timeout(Some(WAIT))?;
            stream.set_write_timeout(Some(WAIT))?;
        }
        let request = frame(QUERY);
        tx.write_all(&request)?;
        read_frame(&mut rx, &request)?;
        let reply = frame(&answer);
        rx.write_all(&reply)?;
        read_frame(&mut tx, &reply)?;
        Ok(Session { udp, tx, rx })
    }

    fn denied(&self) -> io::Result<()> {
        blocked(
            self.socket()?.send_to(QUERY, self.address),
            NetworkUnreachable,
        )?;
        blocked(
            TcpStream::connect_timeout(&self.address, WAIT),
            NetworkUnreachable,
        )?;
        self.assert_idle()
    }

    fn assert_idle(&self) -> io::Result<()> {
        self.udp.set_nonblocking(true)?;
        self.tcp.set_nonblocking(true)?;
        blocked(self.udp.recv(&mut [0; 512]), WouldBlock)?;
        blocked(self.tcp.accept(), WouldBlock)?;
        self.udp.set_nonblocking(false)?;
        self.tcp.set_nonblocking(false)?;
        Ok(())
    }
}

pub(super) fn run(family: &str, old: &str, peer: &str) -> io::Result<()> {
    let (new, alternate) = if family == "-4" {
        ("192.0.2.11", "192.0.2.21")
    } else {
        ("2001:db8::11", "2001:db8::21")
    };
    let (client, server) = topology()?;
    endpoint(&server, family, peer, old, "02:00:00:00:00:01")?;
    endpoint(&server, family, alternate, new, "02:00:00:00:00:01")?;
    let loopback = if family == "-4" { "127.0.0.1" } else { "::1" };
    let other_stub = Resolver::bind(loopback)?;
    other_stub.query(loopback, "lo")?;
    let resolver = Resolver::bind(peer)?;
    let fallback = Resolver::bind(alternate)?;
    endpoint(&client, family, old, peer, "02:00:00:00:00:02")?;
    endpoint(&client, family, new, alternate, "02:00:00:00:00:02")?;
    let local_stub = Resolver::bind(loopback)?;
    for net in [&server, &client] {
        setns(net, CloneFlags::CLONE_NEWNET)?;
        Lab.ip(&[family, "rule", "add", "pref", "90", "lookup", "103"])?;
    }
    route(&server, family, peer, old, LINKS[0])?;
    route(&server, family, peer, new, LINKS[1])?;
    route(&client, family, old, peer, LINKS[0])?;
    Lab.ip(&[
        family, "route", "add", alternate, "dev", LINKS[1], "src", new,
    ])?;
    // Positive control before enabling the strict rule.
    drop(fallback.query(new, LINKS[1])?);
    Lab.ip(&[family, "rule", "add", "pref", "91", "unreachable"])?;
    fallback.denied()?;
    let mut prior = resolver.query(old, LINKS[0])?;

    // A preferred source affects new sockets. Reject the previous source
    // before switching, even while it is still assigned to loopback.
    Lab.ip(&[
        family,
        "rule",
        "add",
        "pref",
        "89",
        "from",
        old,
        "unreachable",
    ])?;
    route(&client, family, new, peer, LINKS[1])?;
    let before = [sent(LINKS[0])?, sent(LINKS[1])?];
    blocked(prior.udp.send(QUERY), NetworkUnreachable)?;
    prior.tx.write_all(&frame(QUERY))?;
    prior.rx.set_read_timeout(Some(QUIET))?;
    blocked(prior.rx.read(&mut [0]), WouldBlock)?;
    if [sent(LINKS[0])?, sent(LINKS[1])?] != before {
        return Err(fail("Old source escaped after reassignment"));
    }
    let active = resolver.query(new, LINKS[1])?;
    Lab.ip(&[family, "addr", "del", old, "dev", "lo"])?;
    Lab.ip(&[family, "route", "flush", "table", "103"])?;
    blocked(active.udp.send(QUERY), NetworkUnreachable)?;
    // Local DNS still works during an upstream outage. The identically
    // addressed listener in the other namespace must receive nothing.
    local_stub.query(loopback, "lo")?;
    other_stub.assert_idle()?;
    resolver.denied()?;
    fallback.denied()?;
    let shared = |phase: &str| -> io::Result<()> {
        setns(&server, CloneFlags::CLONE_NEWNET)?;
        let path = format!("/proc/{}/fd/{}", std::process::id(), client.as_raw_fd());
        let result = std::process::Command::new("/usr/bin/python3")
            .env_clear()
            .args([
                "-IS",
                "-c",
                include_str!("resolver.py"),
                &path,
                new,
                peer,
                alternate,
                phase,
            ])
            .output()
            .map_err(|e| {
                fail(format!(
                    "Cannot run /usr/bin/python3 for shared DNS checks: {e}"
                ))
            })?;
        setns(&client, CloneFlags::CLONE_NEWNET)?;
        if !result.status.success() {
            return Err(fail(format!(
                "Shared resolver {phase}: {}",
                String::from_utf8_lossy(&result.stderr).trim()
            )));
        }
        resolver.assert_idle()?;
        fallback.assert_idle()
    };
    shared("outage")?;
    route(&client, family, new, peer, LINKS[1])?;
    resolver.query(new, LINKS[1])?;
    shared("recovery")?;
    fallback.denied()?;
    blocked(prior.rx.read(&mut [0]), WouldBlock)
}

#[test]
fn dns_tcp_length_excludes_prefix() {
    let request = frame(QUERY);
    assert_eq!(&request[..2], &[0, 27]);
    assert_eq!(&request[2..], QUERY);
}
