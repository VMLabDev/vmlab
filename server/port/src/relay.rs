//! The bytes of one connection, between TLS and the link daemon. Nothing in
//! here knows what they mean (U7).

use std::future::pending;
use std::pin::pin;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::limits;

/// Copies in both directions until both have ended. When one has ended, the
/// other one gets [`limits::LAST_BYTES`]. When the sender of `cut` goes away,
/// all ends at once.
pub async fn relay<C, D>(client: C, daemon: D, cut: oneshot::Receiver<()>)
where
    C: AsyncRead + AsyncWrite,
    D: AsyncRead + AsyncWrite,
{
    let (from_client, to_client) = tokio::io::split(client);
    let (from_daemon, to_daemon) = tokio::io::split(daemon);
    let work = async {
        let mut up = pin!(pass(from_client, to_daemon, None));
        // A client that takes nothing is gone. The link daemon has found that
        // out before, and the service must not keep the connection for it.
        let mut down = pin!(pass(from_daemon, to_client, Some(limits::STUCK)));
        tokio::select! {
            () = &mut up => {
                let _ = timeout(limits::LAST_BYTES, down).await;
            }
            () = &mut down => {
                let _ = timeout(limits::LAST_BYTES, up).await;
            }
        }
    };
    tokio::select! {
        _ = cut => {}
        () = work => {}
    }
}

/// One direction, until the end of the data or an error. `within` is the time
/// that the reader at the far side has for each piece.
async fn pass<R, W>(mut from: R, mut to: W, within: Option<Duration>)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buffer = vec![0; limits::RELAY];
    loop {
        // An end of TLS without its last message is an error here and an end
        // for the link daemon. Its frames tell it if something is missing.
        let count = from.read(&mut buffer).await.unwrap_or(0);
        let write = async {
            if count == 0 {
                let _ = to.shutdown().await;
                return false;
            }
            to.write_all(&buffer[..count]).await.is_ok() && to.flush().await.is_ok()
        };
        let too_late = async {
            match within {
                Some(time) => tokio::time::sleep(time).await,
                None => pending().await,
            }
        };
        let more = tokio::select! {
            biased;
            more = write => more,
            () = too_late => false,
        };
        if !more {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{DuplexStream, duplex};
    use tokio::time::Instant;

    use super::*;

    struct Ends {
        client: DuplexStream,
        daemon: DuplexStream,
        cut: oneshot::Sender<()>,
        task: tokio::task::JoinHandle<()>,
    }

    fn start() -> Ends {
        let (client, near) = duplex(1024);
        let (far, daemon) = duplex(1024);
        let (cut, wait) = oneshot::channel();
        Ends {
            client,
            daemon,
            cut,
            task: tokio::spawn(relay(near, far, wait)),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn all_bytes_arrive_in_both_directions_and_the_end_too() {
        let ends = start();
        let data: Vec<u8> = (0..1_000_000u32).map(|n| (n / 7) as u8).collect();
        let side = |stream: DuplexStream| {
            let data = data.clone();
            async move {
                let (mut read, mut write) = tokio::io::split(stream);
                let send = async {
                    write.write_all(&data).await.unwrap();
                    write.shutdown().await.unwrap();
                };
                let mut got = Vec::new();
                let (_, count) = tokio::join!(send, read.read_to_end(&mut got));
                count.unwrap();
                assert!(got == data);
            }
        };
        tokio::join!(side(ends.client), side(ends.daemon));
        ends.task.await.unwrap();
        drop(ends.cut);
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_stays_after_the_end_is_closed() {
        let mut ends = start();
        ends.daemon.write_all(b"bye").await.unwrap();
        drop(ends.daemon);
        let begin = Instant::now();
        let mut rest = Vec::new();
        ends.client.read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest, b"bye");
        ends.task.await.unwrap();
        assert!(begin.elapsed() <= limits::LAST_BYTES + Duration::from_millis(10));
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_takes_nothing_is_closed() {
        let mut ends = start();
        ends.daemon.write_all(&[0; 4096]).await.unwrap();
        // The link daemon has given up, but its data does not fit.
        drop(ends.daemon);
        let begin = Instant::now();
        ends.task.await.unwrap();
        let limit = limits::STUCK + limits::LAST_BYTES + Duration::from_millis(10);
        assert!(begin.elapsed() <= limit, "{:?}", begin.elapsed());
        drop(ends.client);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cut_ends_both_sides_at_once() {
        let mut ends = start();
        ends.client.write_all(b"x").await.unwrap();
        assert_eq!(ends.daemon.read_u8().await.unwrap(), b'x');
        let begin = Instant::now();
        drop(ends.cut);
        assert!(ends.client.read_u8().await.is_err());
        assert!(ends.daemon.read_u8().await.is_err());
        ends.task.await.unwrap();
        assert_eq!(begin.elapsed(), Duration::ZERO);
    }
}
