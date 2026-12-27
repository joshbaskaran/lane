//! Inspect only the fixture's direct, unreaped children and fixed UDP slot.
//! Descriptors are never used to read, write or change the child's socket.
use super::*;
use rustix::{
    net::sockopt::socket_cookie,
    process::{Pid, PidfdFlags, PidfdGetfdFlags, pidfd_getfd, pidfd_open},
};
use std::{
    fs,
    os::{fd::OwnedFd, unix::fs::MetadataExt},
};

struct Observation {
    process: OwnedFd,
    cookie: u64,
    image: File,
    path: std::path::PathBuf,
}

fn slot(process: &OwnedFd) -> io::Result<File> {
    Ok(pidfd_getfd(process, 9, PidfdGetfdFlags::empty())?.into())
}

impl Observation {
    fn capture(app: &Launch) -> io::Result<Self> {
        let process = pidfd_open(Pid::from_child(&app.process), PidfdFlags::empty())?;
        let socket = slot(&process)?;
        setns(&app.net, CloneFlags::CLONE_NEWNET)?;
        // Check the pinned socket against this group's UDP table. The process
        // namespace alone would miss a socket inherited from another group.
        let inode = socket.metadata()?.ino().to_string();
        if !fs::read_to_string("/proc/net/udp")?
            .lines()
            .skip(1)
            .any(|line| line.split_whitespace().nth(9) == Some(inode.as_str()))
        {
            return Err(fail("Expected an open UDP socket in the launch namespace"));
        }
        let path = std::path::PathBuf::from(format!("/proc/{}/exe", app.process.id()));
        Ok(Self {
            image: File::open(&path)?,
            path,
            process,
            cookie: socket_cookie(socket)?,
        })
    }

    fn current(&self) -> io::Result<bool> {
        match slot(&self.process) {
            Ok(socket) => {
                // The child stays unreaped during inspection and the open
                // image pins its inode even if the file is unlinked.
                let image = self.image.metadata()?;
                let now = fs::metadata(&self.path)?;
                Ok(socket_cookie(socket)? == self.cookie
                    && (image.dev(), image.ino()) == (now.dev(), now.ino()))
            }
            Err(e) if matches!(e.raw_os_error(), Some(nix::libc::ESRCH | nix::libc::EBADF)) => {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }
}

pub(super) fn check(selected: &mut Launch, peer: &mut Launch) -> io::Result<()> {
    const OPEN: &str = "exec 9>/dev/udp/203.0.113.1/9050";
    const SEND: &str = "printf lane >&9";
    for app in [&mut *selected, &mut *peer] {
        if app.command(OPEN)? != b'y' {
            return Err(fail("Bash could not open persistent socket"));
        }
    }
    let first = Observation::capture(selected)?;
    let other = Observation::capture(peer)?;
    if first.cookie == other.cookie {
        return Err(fail("Expected distinct application sockets"));
    }
    for link in [Some(0), Some(1), None, Some(0)] {
        selected.route("-4", link)?;
        selected.verify_send(SEND, link)?;
        peer.verify_send(SEND, Some(1))?;
        if !first.current()? || !other.current()? {
            return Err(fail("Unexpected socket replacement"));
        }
    }
    if selected.command(OPEN)? != b'y' || first.current()? {
        return Err(fail("Replacement socket retained a stale identity"));
    }
    let next = Observation::capture(selected)?;
    // Bash preserves explicit descriptor 9 across exec. Wait for cat to
    // echo our marker so a pre-exec snapshot cannot pass this check.
    let input = selected
        .process
        .stdin
        .as_mut()
        .ok_or_else(|| fail("Missing child input"))?;
    input.write_all(b"exec /usr/bin/cat\ny")?;
    let mut marker = [0];
    selected
        .process
        .stdout
        .as_mut()
        .ok_or_else(|| fail("Missing child output"))?
        .read_exact(&mut marker)?;
    let replaced = Observation::capture(selected)?;
    if marker != *b"y" || replaced.cookie != next.cookie || next.current()? {
        return Err(fail(
            "Executable change did not invalidate socket attribution",
        ));
    }
    drop(selected.process.stdin.take());
    selected.process.wait()?;
    if replaced.current()? || !other.current()? {
        return Err(fail("Incorrect socket identity after exit"));
    }
    peer.verify_send(SEND, Some(1))
}

#[test]
fn cookie_follows_the_socket_across_duplicate_handles() -> io::Result<()> {
    use std::os::unix::net::UnixStream;
    let (first, second) = UnixStream::pair()?;
    let duplicate = first.try_clone()?;
    assert_eq!(socket_cookie(&first)?, socket_cookie(duplicate)?);
    assert_ne!(socket_cookie(first)?, socket_cookie(second)?);
    Ok(())
}
