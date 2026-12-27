//! Fixed cooperating clients. Only the supervisor chooses socket marks.
use super::{LINKS, fail, sent, source};
use nix::{
    sys::{
        socket::{
            ControlMessage, ControlMessageOwned, MsgFlags, recvmsg, sendmsg, setsockopt,
            sockopt::{Mark, PassCred},
        },
        wait::waitpid,
    },
    unistd::{ForkResult, Pid, fork},
};
use std::{
    fs,
    io::{self, IoSlice, IoSliceMut, Read, Write},
    net::UdpSocket,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{fs::MetadataExt, net::UnixStream},
    },
    time::Duration,
};

fn client(mut channel: UnixStream) -> io::Result<()> {
    let mut command = [0];
    while channel.read(&mut command)? != 0 {
        let (bind, target) = match command[0] {
            4 => ("0.0.0.0:0", "203.0.113.1:9050"),
            6 => ("[::]:0", "[2001:db8:ff::1]:9050"),
            _ => return Err(fail("Invalid probe family")),
        };
        let socket = UdpSocket::bind(bind)?;
        sendmsg::<()>(
            channel.as_raw_fd(),
            &[IoSlice::new(b"S")],
            &[ControlMessage::ScmRights(&[socket.as_raw_fd()])],
            MsgFlags::empty(),
            None,
        )?;
        channel.read_exact(&mut command)?;
        socket.connect(target)?;
        socket.send(b"lane isolated probe")?;
        channel.write_all(b"D")?;
    }
    Ok(())
}

struct Client {
    pid: Pid,
    channel: UnixStream,
}

impl Drop for Client {
    fn drop(&mut self) {
        // Shutdown also closes the write side of copies inherited by the peer.
        let _ = self.channel.shutdown(std::net::Shutdown::Both);
        let _ = waitpid(self.pid, None);
    }
}

fn verify(
    expected: i32,
    sender: Option<i32>,
    image: &fs::Metadata,
    actual: &fs::Metadata,
) -> io::Result<()> {
    if sender != Some(expected) || (image.dev(), image.ino()) != (actual.dev(), actual.ino()) {
        return Err(fail("Unexpected routing lab sender or executable"));
    }
    Ok(())
}

impl Client {
    fn start() -> io::Result<Self> {
        let (parent, child) = UnixStream::pair()?;
        parent.set_read_timeout(Some(Duration::from_secs(5)))?;
        setsockopt(&parent, PassCred, &true)?;
        // SAFETY: validate-routing runs before threads, IPC or GPUI start.
        match unsafe { fork() }? {
            ForkResult::Parent { child: pid } => Ok(Self {
                pid,
                channel: parent,
            }),
            ForkResult::Child => {
                drop(parent);
                let result = client(child);
                if let Err(error) = &result {
                    eprintln!("UDP client failed: {error}");
                }
                // SAFETY: never return into the supervisor or run inherited destructors.
                unsafe { nix::libc::_exit(i32::from(result.is_err())) }
            }
        }
    }

    fn socket(&self) -> io::Result<UdpSocket> {
        let mut byte = [0];
        let mut buffers = [IoSliceMut::new(&mut byte)];
        let mut space = nix::cmsg_space!(nix::libc::ucred, [i32; 1]);
        let msg = recvmsg::<()>(
            self.channel.as_raw_fd(),
            &mut buffers,
            Some(&mut space),
            MsgFlags::MSG_CMSG_CLOEXEC,
        )?;
        let mut sender = None;
        let mut descriptors = Vec::new();
        for control in msg.cmsgs()? {
            match control {
                ControlMessageOwned::ScmCredentials(cred) => sender = Some(cred.pid()),
                ControlMessageOwned::ScmRights(fds) => {
                    for fd in fds {
                        // SAFETY: recvmsg installed a fresh descriptor for each right.
                        descriptors.push(unsafe { OwnedFd::from_raw_fd(fd) });
                    }
                }
                _ => (),
            }
        }
        if msg.bytes != 1 || descriptors.len() != 1 {
            return Err(fail("Expected one client socket"));
        }
        // This direct child remains unreaped throughout the exchange. Its PID
        // cannot be recycled, and the running supervisor pins the expected inode.
        verify(
            self.pid.as_raw(),
            sender,
            &fs::metadata("/proc/self/exe")?,
            &fs::metadata(format!("/proc/{}/exe", self.pid))?,
        )?;
        Ok(UdpSocket::from(descriptors.remove(0)))
    }

    fn check(&mut self, family: &str, mark: u32, index: usize) -> io::Result<()> {
        self.channel
            .write_all(if family == "-4" { &[4] } else { &[6] })?;
        let socket = self.socket()?;
        setsockopt(&socket, Mark, &mark)?;
        let before = sent(LINKS[index])?;
        self.channel.write_all(b"G")?;
        let mut done = [0];
        self.channel.read_exact(&mut done)?;
        if done != *b"D"
            || socket.local_addr()?.ip() != source(family, index)
            || sent(LINKS[index])? <= before
        {
            return Err(fail(format!(
                "Client {} failed {family} egress on {}",
                self.pid, LINKS[index]
            )));
        }
        Ok(())
    }
}

pub(super) fn run() -> io::Result<()> {
    let mut selected = Client::start()?;
    let mut peer = Client::start()?;
    for family in ["-4", "-6"] {
        for (mark, index) in [(11, 0), (12, 1), (11, 0)] {
            selected.check(family, mark, index)?;
            peer.check(family, 12, 1)?;
        }
    }
    Ok(())
}

#[test]
fn reject_missing_sender_sibling_and_changed_image() {
    let image = fs::metadata("/proc/self/exe").unwrap();
    let other = fs::metadata("/usr/bin/env").unwrap();
    assert!(verify(10, Some(10), &image, &image).is_ok());
    assert!(verify(10, None, &image, &image).is_err());
    assert!(verify(10, Some(11), &image, &image).is_err());
    assert!(verify(10, Some(10), &image, &other).is_err());
}
