//! Bridge blocking socket reads to the GPUI task without occupying its executor.
use super::{Subscription, explanation};
use crate::discovery::{INTERVAL, Scanner, Snapshot};
use std::{io, thread};

pub enum Source {
    Service { release: String, version: u16 },
    Direct { reason: String },
}
pub struct Update {
    pub source: Source,
    pub snapshot: Snapshot,
}

#[derive(Default)]
struct Reader {
    subscription: Option<Subscription>,
    local: Scanner,
}
impl Reader {
    fn service_sample(
        &mut self,
        open: impl FnOnce() -> io::Result<Subscription>,
    ) -> io::Result<Update> {
        let subscription = match &mut self.subscription {
            Some(subscription) => subscription,
            None => self.subscription.insert(open()?),
        };
        let snapshot = subscription.next()?;
        let source = Source::Service {
            release: subscription.status.release.clone(),
            version: subscription.status.version,
        };
        Ok(Update { source, snapshot })
    }

    fn read(&mut self, open: impl FnOnce() -> io::Result<Subscription>) -> Update {
        self.service_sample(open).unwrap_or_else(|error| {
            self.subscription = None;
            Update {
                source: Source::Direct {
                    reason: explanation(&error),
                },
                snapshot: self.local.sample(),
            }
        })
    }
}

pub fn start() -> io::Result<async_channel::Receiver<Update>> {
    let (sender, receiver) = async_channel::bounded(1);
    thread::Builder::new()
        .name("lane-feed".into())
        .spawn(move || {
            let mut reader = Reader::default();
            while !sender.is_closed() {
                let update = reader.read(Subscription::open);
                if sender.send_blocking(update).is_err() {
                    break;
                }
                if reader.subscription.is_none() {
                    thread::sleep(INTERVAL);
                }
            }
        })?;
    Ok(receiver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{Status, VERSION, encode};
    use std::{io::Write, os::unix::net::UnixStream, time::Duration};

    fn one_update() -> io::Result<Subscription> {
        let (mut server, stream) = UnixStream::pair()?;
        server.write_all(&encode(&Snapshot {
            elapsed: Duration::from_secs(1),
            links: Ok(vec![]),
            apps: Ok(vec![]),
        })?)?;
        Ok(Subscription {
            stream,
            status: Status {
                version: VERSION,
                release: "test".into(),
                uptime: Duration::ZERO,
            },
        })
    }

    #[test]
    fn disconnect_falls_back_then_resubscribes() {
        let mut reader = Reader::default();
        assert!(matches!(
            reader.read(one_update).source,
            Source::Service { .. }
        ));
        let local = reader.read(|| panic!("existing stream should be reused"));
        assert!(matches!(local.source, Source::Direct { .. }));
        assert!(local.snapshot.apps.is_ok());
        assert!(matches!(
            reader.read(one_update).source,
            Source::Service { .. }
        ));
    }
}
