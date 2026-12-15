//! Host serial ports can carry privileged guest commands on either transport.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use nix::sys::socket::{
    AddressFamily, Backlog, SockFlag, SockType, UnixAddr, bind, getsockopt, listen, socket, sockopt,
};
use nix::sys::stat::{Mode, fchmod};
use nix::unistd::Uid;

pub(crate) struct SerialListener {
    listener: UnixListener,
    owner: Uid,
}

impl SerialListener {
    pub(crate) fn bind(path: &Path) -> io::Result<Self> {
        let fd = socket(
            AddressFamily::Unix,
            SockType::Stream,
            SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
            None,
        )?;
        // Linux takes the pathname mode from the socket at bind time. Avoid
        // a public interval and leave the process-wide umask alone.
        fchmod(&fd, Mode::S_IRUSR | Mode::S_IWUSR)?;
        bind(fd.as_raw_fd(), &UnixAddr::new(path)?)?;
        listen(&fd, Backlog::MAXCONN)?;
        Ok(Self {
            listener: fd.into(),
            owner: Uid::effective(),
        })
    }

    // Try only one peer per poll so a queue of rejected clients cannot
    // monopolize the device. Never expose a stream before checking its UID.
    pub(crate) fn accept(&self) -> io::Result<UnixStream> {
        let (stream, _) = self.listener.accept()?;
        if getsockopt(&stream, sockopt::PeerCredentials)?.uid() != self.owner.as_raw() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        stream.set_nonblocking(true)?;
        Ok(stream)
    }
}

impl AsRawFd for SerialListener {
    fn as_raw_fd(&self) -> RawFd {
        self.listener.as_raw_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejecting_a_different_uid_leaves_the_port_available() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.sock");
        let mut listener = SerialListener::bind(&path).unwrap();
        let owner = listener.owner;
        // Exercise the real kernel credential check without changing test UIDs.
        listener.owner = Uid::from_raw(owner.as_raw() ^ 1);
        let _other = UnixStream::connect(&path).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        listener.owner = owner;
        let _client = UnixStream::connect(&path).unwrap();
        listener.accept().unwrap();
    }
}
