use super::*;
use crate::discovery::{INTERVAL, Scanner};
use std::{
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener},
    },
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::Instant,
};

const MAX_CLIENTS: usize = 16;
type Packet = Arc<Vec<u8>>;
type Feed = SyncSender<Packet>;

// One discovery pass and one serialization per interval, regardless of client count.
// With no listeners, sleep until the next request instead of polling /proc.
fn collect(requests: Receiver<Feed>) -> io::Result<()> {
    let mut scanner = Scanner::default();
    let mut clients: Vec<Feed> = Vec::new();
    loop {
        if clients.is_empty() {
            let Ok(first) = requests.recv() else {
                return Ok(());
            };
            clients.push(first);
        }
        let packet = Arc::new(encode(&scanner.sample())?);
        clients.retain(|client| match client.try_send(packet.clone()) {
            Ok(()) | Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => false,
        });
        let deadline = Instant::now() + INTERVAL;
        while !clients.is_empty() {
            match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(client) => {
                    if client.try_send(packet.clone()).is_ok() {
                        clients.push(client);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }
}

fn handle(mut stream: UnixStream, started: Instant, requests: SyncSender<Feed>) -> io::Result<()> {
    authorize(&stream)?;
    let request: Request = receive(&mut stream, REQUEST_LIMIT)?;
    stream.write_all(&encode(&Status {
        version: VERSION,
        release: env!("CARGO_PKG_VERSION").to_string(),
        uptime: started.elapsed(),
    })?)?;
    if request.version != VERSION || request.operation == Operation::Status {
        return Ok(());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    requests
        .try_send(tx)
        .map_err(|_| io::Error::other("Discovery worker unavailable"))?;
    while let Ok(packet) = rx.recv_timeout(TIMEOUT) {
        stream.write_all(&packet)?;
        if request.operation == Operation::Snapshot {
            break;
        }
    }
    Ok(())
}

pub fn serve() -> io::Result<()> {
    if Uid::effective().is_root() || Uid::current() != Uid::effective() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Run lane daemon as your normal desktop user",
        ));
    }
    let addr = SocketAddr::from_abstract_name(endpoint().as_bytes())?;
    let listener = UnixListener::bind_addr(&addr).map_err(|e| {
        if e.kind() == io::ErrorKind::AddrInUse {
            io::Error::new(e.kind(), "Lane service is already running for this user")
        } else {
            e
        }
    })?;
    crate::history::background::start()?;
    let started = Instant::now();
    let (tx, rx) = mpsc::sync_channel(MAX_CLIENTS);
    let collector = thread::Builder::new()
        .name("lane-sampler".into())
        .spawn(move || collect(rx))?;
    let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
    eprintln!("Lane discovery service ready (read-only, protocol {VERSION})");
    for connection in listener.incoming() {
        let stream = connection?;
        if collector.is_finished() {
            return Err(io::Error::other("Lane discovery worker stopped"));
        }
        workers.retain(|worker| !worker.is_finished());
        if workers.len() >= MAX_CLIENTS {
            continue;
        }
        let tx = tx.clone();
        workers.push(
            thread::Builder::new()
                .name("lane-client".into())
                .spawn(move || {
                    // A malformed message or disconnected reader affects only this connection.
                    let _ = handle(stream, started, tx);
                })?,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incompatible_version_gets_status_without_inventory() -> io::Result<()> {
        let (mut client, server) = UnixStream::pair()?;
        let (tx, rx) = mpsc::sync_channel(1);
        client.write_all(&encode(&Request {
            version: VERSION + 1,
            operation: Operation::Subscribe,
        })?)?;
        handle(server, Instant::now(), tx)?;
        let status: Status = receive(&mut client, REQUEST_LIMIT)?;
        assert_eq!(status.version, VERSION);
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn subscription_delivers_multiple_ordered_frames() -> io::Result<()> {
        let (mut client, server) = UnixStream::pair()?;
        authorize(&client)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let handler = thread::spawn(move || handle(server, Instant::now(), tx));
        client.write_all(&encode(&Request {
            version: VERSION,
            operation: Operation::Subscribe,
        })?)?;
        let _: Status = receive(&mut client, REQUEST_LIMIT)?;
        let feed = rx.recv_timeout(TIMEOUT).unwrap();
        for i in 1..=2 {
            let elapsed = Duration::from_secs(i);
            let snap = Snapshot {
                elapsed,
                links: Ok(Vec::new()),
                apps: Ok(Vec::new()),
            };
            feed.send(Arc::new(encode(&snap)?)).unwrap();
            assert_eq!(
                receive::<Snapshot>(&mut client, MAX_FRAME)?.elapsed,
                elapsed
            );
        }
        drop(feed);
        handler.join().unwrap()
    }
}
