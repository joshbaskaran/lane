//! Sample existing TCP sockets. Only matched byte counters and executable
//! basenames leave the scanner. Ignore ambiguous owners and forwarding helpers.
use super::*;
use std::{fs, io, os::unix::fs::MetadataExt, process::Command};

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Socket {
    cookie: u64,
    inode: u64,
    pid: u32,
    exe: u64,
    name: String,
}
type Snapshot = BTreeMap<Socket, [u64; 2]>;

fn field<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    line.split_ascii_whitespace()
        .find_map(|s| s.strip_prefix(prefix))
}

fn parse(line: &str) -> Option<(Socket, [u64; 2])> {
    let uid = nix::unistd::Uid::current().as_raw();
    if uid == 0
        || field(line, "uid:")?.parse::<u32>().ok()? != uid
        || line.matches(",pid=").count() != 1
    {
        return None;
    }
    let (_, owner) = line.split_once(",pid=")?;
    let (pid, owner) = owner.split_once(",fd=")?;
    let pid = pid.parse::<u32>().ok()?;
    let fd = owner.split_once(')')?.0.parse::<u32>().ok()?;
    let inode = field(line, "ino:")?.parse::<u64>().ok()?;
    let cookie = u64::from_str_radix(field(line, "sk:")?, 16).ok()?;
    if cookie == 0 || inode == 0 {
        return None;
    }
    let base = format!("/proc/{pid}");
    if fs::metadata(&base).ok()?.uid() != uid {
        return None;
    }
    let exe = format!("{base}/exe");
    let id = fs::metadata(&exe).ok()?.ino();
    let path = fs::read_link(&exe).ok()?;
    let name = path.file_name()?.to_str()?.to_owned();
    if matches!(
        name.as_str(),
        "pasta" | "passt" | "pasta.avx2" | "passt.avx2"
    ) || name.chars().any(char::is_control)
    {
        return None;
    }
    if fs::read_link(format!("{base}/fd/{fd}")).ok()?.to_str()? != format!("socket:[{inode}]")
        || fs::metadata(exe).ok()?.ino() != id
    {
        return None;
    }
    // ss omits zero fields. Only accept TCP_INFO records with a data counter.
    let (_, info) = line.rsplit_once("<->")?;
    let rx = field(info, "bytes_received:");
    let tx = field(info, "bytes_sent:");
    if rx.is_none() && tx.is_none() {
        return None;
    }
    Some((
        Socket {
            cookie,
            inode,
            pid,
            exe: id,
            name,
        },
        [
            rx.unwrap_or("0").parse().ok()?,
            tx.unwrap_or("0").parse().ok()?,
        ],
    ))
}

fn scan() -> io::Result<Snapshot> {
    let result = Command::new("/usr/bin/ss")
        .env_clear()
        .args(["-HOnteip", "state", "established"])
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other("TCP statistics unavailable"));
    }
    Ok(String::from_utf8_lossy(&result.stdout)
        .lines()
        .filter_map(parse)
        .collect())
}

#[derive(Default)]
pub(super) struct Sampler {
    pending: Option<mpsc::Receiver<io::Result<Snapshot>>>,
    previous: Snapshot,
    pub failed: bool,
}
impl Sampler {
    fn compare(&mut self, current: Snapshot) -> BTreeMap<String, [u64; 2]> {
        let mut changes = BTreeMap::new();
        for (key, bytes) in &current {
            let Some(last) = self.previous.get(key) else {
                continue;
            };
            if bytes == last || bytes[0] < last[0] || bytes[1] < last[1] {
                continue;
            }
            let sum = changes.entry(key.name.clone()).or_insert([0u64; 2]);
            for i in 0..2 {
                sum[i] = sum[i].saturating_add(bytes[i] - last[i]);
            }
        }
        self.previous = current;
        changes
    }

    pub fn poll(&mut self) -> BTreeMap<String, [u64; 2]> {
        let mut changes = BTreeMap::new();
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return changes,
                Ok(Ok(snapshot)) => {
                    self.failed = false;
                    changes = self.compare(snapshot);
                }
                _ => {
                    self.failed = true;
                    self.previous.clear();
                }
            }
        }
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let _ = thread::Builder::new()
            .name("lane-tcp".into())
            .spawn(move || {
                let _ = sender.send(scan());
            });
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn socket(cookie: u64) -> Socket {
        Socket {
            cookie,
            inode: 2,
            pid: 3,
            exe: 4,
            name: "editor".into(),
        }
    }
    #[test]
    fn count_each_socket_before_grouping_and_skip_replacements() {
        let mut sampler = Sampler::default();
        assert!(
            sampler
                .compare([(socket(1), [10, 50]), (socket(2), [5, 10])].into())
                .is_empty()
        );
        let delta = sampler.compare(
            [
                (socket(1), [20, 50]),
                (socket(2), [10, 11]),
                (socket(3), [200, 200]),
            ]
            .into(),
        );
        assert_eq!(delta["editor"], [15, 1]);
        assert!(
            sampler
                .compare([(socket(3), [100, 250]), (socket(4), [500, 500])].into())
                .is_empty()
        );
    }
    #[test]
    fn verify_own_socket_and_ignore_shared_descriptors() -> io::Result<()> {
        use std::os::fd::AsRawFd;
        if nix::unistd::Uid::current().is_root() {
            return Ok(());
        }
        let (s, _peer) = std::os::unix::net::UnixStream::pair()?;
        let fd = s.as_raw_fd();
        let inode = fs::metadata(format!("/proc/self/fd/{fd}"))?.ino();
        let line = format!(
            "users:((\"x\",pid={},fd={fd})) uid:{} ino:{inode} sk:ab <-> bytes_sent:42",
            std::process::id(),
            nix::unistd::Uid::current()
        );
        assert_eq!(parse(&line).unwrap().1, [0, 42]);
        assert!(parse(&format!("{line},pid=2,fd=1")).is_none());
        assert!(parse(&line.replace(&format!("ino:{inode}"), "ino:1")).is_none());
        Ok(())
    }
}
