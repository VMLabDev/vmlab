use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;

use crate::serial_listener::SerialListener;

pub(super) struct SocketBackend {
    listener: SerialListener,
    client: Option<UnixStream>,
    path: PathBuf,
    identity: (u64, u64),
    pub(super) tx_limit: Option<usize>,
    pending: VecDeque<u8>,
}

impl SocketBackend {
    pub fn bind(path: &Path) -> io::Result<Self> {
        let listener = SerialListener::bind(path)?;
        let metadata = fs::symlink_metadata(path)?;
        Ok(Self {
            listener,
            client: None,
            path: path.to_path_buf(),
            identity: (metadata.dev(), metadata.ino()),
            tx_limit: None,
            pending: VecDeque::new(),
        })
    }

    fn accept(&mut self) {
        if self.client.is_none()
            && let Ok(client) = self.listener.accept()
        {
            self.client = Some(client);
        }
    }

    pub fn read_input(&mut self, bytes: &mut [u8]) -> usize {
        self.accept();
        self.drain_output();
        let Some(client) = self.client.as_mut() else {
            return 0;
        };
        // Look for a hangup with no room for input as well: a guest whose
        // receive FIFO is full, because nothing has opened the port yet,
        // would else keep a dead client, and every later one waits behind
        // it (card #2923).
        match readiness(client) {
            Readiness::Idle => return 0,
            Readiness::HungUp => {
                // QEMU's socket chardev disconnects on hangup and discards
                // what the guest has not read yet. The legacy agent relies
                // on it: a hello left by a host that gave up must not reach
                // COM1 later.
                self.disconnect();
                return 0;
            }
            Readiness::Input => {}
        }
        if bytes.is_empty() {
            return 0;
        }
        match client.read(bytes) {
            Ok(0) => {
                self.disconnect();
                0
            }
            Ok(count) => count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                0
            }
            Err(_) => {
                self.disconnect();
                0
            }
        }
    }

    fn write_output(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(limit) = self.tx_limit {
            self.accept();
            self.drain_output();
            if self.client.is_some() {
                let accepted = if self.pending.is_empty() {
                    self.send_buffered(bytes)
                } else {
                    0
                };
                let unsent = &bytes[accepted..];
                if self.client.is_some() {
                    let pending = self.pending.len() + unsent.len();
                    if pending > limit {
                        log::warn!(
                            "serial socket {}: disconnecting slow client, dropping {pending} bytes",
                            self.path.display()
                        );
                        self.disconnect();
                    } else {
                        self.pending.extend(unsent);
                    }
                }
            }
            return Ok(bytes.len());
        }
        self.accept();
        let Some(client) = self.client.as_mut() else {
            // An unattached serial cable discards output without stopping TX.
            return Ok(bytes.len());
        };
        match client.write(bytes) {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::NotConnected
                ) =>
            {
                self.disconnect();
                Ok(bytes.len())
            }
            result => result,
        }
    }

    fn disconnect(&mut self) {
        self.client = None;
        self.pending.clear();
    }

    fn drain_output(&mut self) {
        while !self.pending.is_empty() {
            let (bytes, _) = self.pending.as_slices();
            let count = match self.client.as_mut().unwrap().write(bytes) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.disconnect();
                    break;
                }
            };
            self.pending.drain(..count);
        }
    }

    fn send_buffered(&mut self, bytes: &[u8]) -> usize {
        match self.client.as_mut().unwrap().write(bytes) {
            Ok(count) => count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                0
            }
            Err(_) => {
                self.disconnect();
                0
            }
        }
    }
}

enum Readiness {
    Idle,
    Input,
    HungUp,
}

/// One poll in place of a speculative read: input waiting, nothing, or a
/// host end that has closed, whatever it left unread. A half-close is
/// not a hangup, as in QEMU, which watches for `G_IO_HUP` only.
fn readiness(client: &UnixStream) -> Readiness {
    let mut fd = libc::pollfd {
        fd: std::os::fd::AsRawFd::as_raw_fd(client),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd for the duration of the call, no wait.
    let ready = unsafe { libc::poll(&mut fd, 1, 0) };
    if ready <= 0 {
        Readiness::Idle
    } else if fd.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
        Readiness::HungUp
    } else {
        Readiness::Input
    }
}

impl Drop for SocketBackend {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path)
            && metadata.file_type().is_socket()
            && (metadata.dev(), metadata.ino()) == self.identity
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) struct SocketOut(pub Arc<Mutex<SocketBackend>>);

impl Write for SocketOut {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().write_output(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::HostSocket;

    const LIMIT: usize = 4096;

    #[test]
    fn agent_socket_is_private_in_a_shared_directory() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.path().join("agent.sock");
        let _backend = SocketBackend::bind(&path).unwrap();
        assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o600);
    }

    // Fill the kernel send queue before exercising the userspace backlog.
    fn blocked_console(path: &Path) -> (HostSocket, UnixStream, Vec<u8>) {
        let console = HostSocket::bind_buffered(path, LIMIT).unwrap();
        let client = UnixStream::connect(path).unwrap();
        client.set_nonblocking(true).unwrap();
        let mut backend = console.0.lock();
        backend.accept();
        let socket = backend.client.as_mut().unwrap();
        let mut prefix = Vec::new();
        loop {
            match socket.write(b"p") {
                Ok(1) => prefix.push(b'p'),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                result => panic!("filling the console socket: {result:?}"),
            }
        }
        drop(backend);
        (console, client, prefix)
    }

    #[test]
    fn buffered_console_delivers_every_byte_to_a_slow_reader() {
        let dir = tempfile::tempdir().unwrap();
        let (console, mut client, prefix) = blocked_console(&dir.path().join("console.sock"));
        let burst: Vec<u8> = (0..LIMIT).map(|index| (index % 251) as u8).collect();
        let mut output = console.output();
        output.write_all(&burst[..LIMIT / 2]).unwrap();
        output.write_all(&burst[LIMIT / 2..]).unwrap();
        assert_eq!(console.0.lock().pending.len(), LIMIT);

        // Advance the backend as the client makes room, in small reads.
        let mut received = Vec::new();
        let mut chunk = [0; 127];
        let mut expected = prefix;
        expected.extend(burst);
        while received.len() < expected.len() {
            console.read(&mut []);
            let count = client.read(&mut chunk).unwrap();
            assert!(
                count > 0,
                "console disconnected before delivering the burst"
            );
            received.extend_from_slice(&chunk[..count]);
        }
        assert_eq!(received, expected);
        assert!(console.0.lock().pending.is_empty());
        assert_eq!(
            client.read(&mut chunk).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn buffered_console_drops_the_backlog_and_overflowing_write_for_an_unread_client() {
        let dir = tempfile::tempdir().unwrap();
        let (console, mut client, prefix) = blocked_console(&dir.path().join("console.sock"));
        let mut output = console.output();
        output.write_all(&[b'q'; LIMIT]).unwrap();
        assert_eq!(console.0.lock().pending.len(), LIMIT);
        assert!(console.0.lock().client.is_some());

        let overflow = b"overflow";
        output.write_all(overflow).unwrap();
        assert!(console.0.lock().client.is_none());
        assert!(console.0.lock().pending.is_empty());
        let mut received = Vec::new();
        client.read_to_end(&mut received).unwrap();
        assert!(prefix.starts_with(&received));
        assert_eq!(
            prefix.len() + LIMIT + overflow.len() - received.len(),
            LIMIT + overflow.len()
        );
    }
}
