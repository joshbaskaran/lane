//! Per-user, read-only Linux discovery protocol.
pub mod feed;
mod server;
use crate::discovery::Snapshot;
use nix::{
    sys::socket::{
        self, AddressFamily, SockFlag, SockType, UnixAddr, getsockopt, sockopt::PeerCredentials,
    },
    unistd::Uid,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
pub use server::serve;
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::Duration,
};

const VERSION: u16 = 2;
const MAX_FRAME: usize = 8 * 1024 * 1024;
const REQUEST_LIMIT: usize = 1024;
const TIMEOUT: Duration = Duration::from_secs(8);

fn endpoint() -> String {
    format!("lane.discovery.{}", Uid::current())
}

fn authorize(stream: &UnixStream) -> io::Result<()> {
    let peer =
        getsockopt(stream, PeerCredentials).map_err(|e| io::Error::from_raw_os_error(e as i32))?;
    check_user(peer.uid(), Uid::current().as_raw())?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))
}

fn check_user(peer: u32, current: u32) -> io::Result<()> {
    if peer != current {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Lane peer belongs to another user",
        ));
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
enum Operation {
    Status,
    Snapshot,
    Subscribe,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u16,
    operation: Operation,
}

#[derive(Serialize, Deserialize)]
pub struct Status {
    pub version: u16,
    pub release: String,
    pub uptime: Duration,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn encode(message: &impl Serialize) -> io::Result<Vec<u8>> {
    let payload = serde_json::to_vec(message).map_err(io::Error::other)?;
    if payload.len() > MAX_FRAME {
        return Err(invalid("Lane message exceeds the size limit"));
    }
    let mut bytes = Vec::with_capacity(payload.len() + 4);
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

fn receive<T: DeserializeOwned>(reader: &mut impl Read, max: usize) -> io::Result<T> {
    let mut prefix = [0; 4];
    reader.read_exact(&mut prefix)?;
    let len = u32::from_be_bytes(prefix) as usize;
    if len == 0 || len > max {
        return Err(invalid("Invalid Lane frame length"));
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|e| invalid(format!("Invalid Lane message: {e}")))
}

fn connect(operation: Operation) -> io::Result<(UnixStream, Status)> {
    // Do not block indefinitely if the local listener has no room in its queue.
    let fd = socket::socket(
        AddressFamily::Unix,
        SockType::Stream,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
        None,
    )?;
    socket::connect(
        fd.as_raw_fd(),
        &UnixAddr::new_abstract(endpoint().as_bytes())?,
    )?;
    let mut stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    authorize(&stream)?;
    stream.write_all(&encode(&Request {
        operation,
        version: VERSION,
    })?)?;
    let status: Status = receive(&mut stream, REQUEST_LIMIT)?;
    if status.version != VERSION {
        return Err(invalid(format!(
            "Service protocol {} is incompatible with client protocol {VERSION}",
            status.version
        )));
    }
    Ok((stream, status))
}

pub fn status() -> io::Result<Status> {
    connect(Operation::Status).map(|(_, status)| status)
}

pub fn snapshot() -> io::Result<Snapshot> {
    let (mut stream, _) = connect(Operation::Snapshot)?;
    receive(&mut stream, MAX_FRAME)
}

pub struct Subscription {
    stream: UnixStream,
    pub status: Status,
}
impl Subscription {
    pub fn open() -> io::Result<Self> {
        let (stream, status) = connect(Operation::Subscribe)?;
        Ok(Self { stream, status })
    }
    pub fn next(&mut self) -> io::Result<Snapshot> {
        receive(&mut self.stream, MAX_FRAME)
    }
}

pub fn explanation(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::NotFound
        | io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset => "Service offline".into(),
        io::ErrorKind::PermissionDenied => "Service access denied".into(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "Service timed out".into(),
        _ => format!("Service unavailable ({err})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_same_user_can_exchange_inventory() {
        assert!(check_user(1000, 1000).is_ok());
        assert_eq!(
            check_user(1001, 1000).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn preserves_non_utf8_executable_paths() {
        use crate::discovery::applications::Identity;
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let identity = Identity::Executable(OsString::from_vec(vec![b'/', 0xff]).into());
        let frame = encode(&identity).unwrap();
        assert_eq!(
            receive::<Identity>(&mut frame.as_slice(), MAX_FRAME).unwrap(),
            identity
        );
    }

    #[test]
    fn rejects_bad_lengths_and_incomplete_messages() {
        for length in [0u32, 1025, u32::MAX] {
            assert!(receive::<Request>(&mut &length.to_be_bytes()[..], REQUEST_LIMIT).is_err());
        }
        let packet = encode(&Request {
            version: VERSION,
            operation: Operation::Status,
        })
        .unwrap();
        assert!(receive::<Request>(&mut &packet[..packet.len() - 1], REQUEST_LIMIT).is_err());
    }
    #[test]
    fn reads_exactly_one_frame_at_a_time() {
        let mut bytes = encode(&Operation::Status).unwrap();
        bytes.extend(encode(&Operation::Subscribe).unwrap());
        let mut input = bytes.as_slice();
        assert!(receive::<Operation>(&mut input, REQUEST_LIMIT).unwrap() == Operation::Status);
        assert!(receive::<Operation>(&mut input, REQUEST_LIMIT).unwrap() == Operation::Subscribe);
        assert!(input.is_empty());
    }
}
