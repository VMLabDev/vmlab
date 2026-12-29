//! A unix socket that serves exactly one connection and then goes away.
//!
//! The lab daemon hands an interactive terminal (`machine.tty_open`) to its
//! caller as a socket path instead of a stream. Its lifetime is bind, accept
//! once, serve, unlink, because it exists for exactly one process that was
//! just told where to connect. Nothing may outlive that process, and an open
//! nobody ever connects to must not leave a socket behind either.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use nix::unistd::Uid;
use rustix::fs::{Mode, fchmod};
use socket2::{Domain, SockAddr, Socket, Type};
use tokio::net::{UnixListener, UnixStream};

/// How long the socket waits for its one client. Long enough for the process
/// that was handed the path to get there, short enough that an abandoned
/// open does not leave a socket behind.
pub const ACCEPT_GRACE: Duration = Duration::from_secs(60);

pub(crate) fn bind_private(path: &std::path::Path) -> std::io::Result<UnixListener> {
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    // Linux derives the pathname mode from the socket at bind time.
    // Set it before publication without changing the daemon's umask.
    fchmod(&socket, Mode::RUSR | Mode::WUSR)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SockAddr::unix(path)?)?;
    socket.listen(128)?;
    UnixListener::from_std(socket.into())
}

async fn accept_owner(listener: &UnixListener, owner: u32) -> std::io::Result<UnixStream> {
    loop {
        let (stream, _) = listener.accept().await?;
        if stream.peer_cred().is_ok_and(|cred| cred.uid() == owner) {
            return Ok(stream);
        }
    }
}

/// Bind `sock_path`, hand the first owner connection to `serve`, and unlink the
/// socket when that returns.
///
/// Returns as soon as the socket exists — the caller's reply carries the
/// path, so it must not wait for a client that has not been told where to
/// connect yet. `on_nobody` runs when the grace elapses with nobody there,
/// for a caller holding a resource that then has nothing to serve.
pub async fn serve_one<F, Fut, N, NFut>(sock_path: PathBuf, serve: F, on_nobody: N) -> Result<()>
where
    F: FnOnce(UnixStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
    N: FnOnce() -> NFut + Send + 'static,
    NFut: Future<Output = ()> + Send,
{
    let _ = std::fs::remove_file(&sock_path);
    if let Some(parent) = sock_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let listener =
        bind_private(&sock_path).with_context(|| format!("binding {}", sock_path.display()))?;
    let owner = Uid::effective().as_raw();
    tokio::spawn(async move {
        match tokio::time::timeout(ACCEPT_GRACE, accept_owner(&listener, owner)).await {
            Ok(Ok(stream)) => serve(stream).await,
            _ => on_nobody().await,
        }
        let _ = std::fs::remove_file(&sock_path);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn foreign_peer_is_closed_without_claiming_the_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("term.sock");
        let listener = bind_private(&path).unwrap();
        let mut client = UnixStream::connect(&path).await.unwrap();
        let other = Uid::effective().as_raw() ^ 1;
        let mut buf = [0];
        tokio::select! {
            result = accept_owner(&listener, other) => panic!("unexpected accept: {result:?}"),
            result = client.read(&mut buf) => assert_eq!(result.unwrap(), 0),
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("peer was not closed"),
        }
    }
}
