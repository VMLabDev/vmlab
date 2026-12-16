//! Client for the container micro-VM's ctl channel — the `vmlab.ctl.0`
//! virtio-serial port carrying newline-delimited JSON (see
//! `guest/cinit-proto`). QEMU owns the socket (`server=on,wait=off`); the
//! host connects as a client, like the vmlab-agent client does.
//!
//! A background reader task parses incoming lines into
//! [`vmlab_cinit_proto::CtlEvent`]s, fans them out on a broadcast channel,
//! and keeps a small state cache (last DHCP IP, started, exited) so callers
//! can await milestones without replaying the event stream. EOF — QEMU gone —
//! closes the channel gracefully: the reader exits and pending waiters get a
//! "channel closed" error. The reader owns every sender, the broadcast one
//! too, so a subscriber sees the end of the stream even while it holds a
//! [`CtlHandle`] of its own.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::{Mutex, RwLock, broadcast, watch};

use vmlab_cinit_proto::{CtlCommand, CtlEvent, MAX_COMMAND_LINE, PROTO_VERSION};

/// Broadcast capacity: cinit emits a handful of events over a container's
/// whole life, so 64 gives slow subscribers plenty of slack.
const EVENT_CAPACITY: usize = 64;
const MAX_CTL_LINE: usize = 64 * 1024;
/// How long one command may wait for the writer and for the peer to take its
/// bytes. A command is one short line and the socket buffer holds many, so a
/// write that waits at all means the guest has stopped reading.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Handle to one container's ctl channel. Cheap to clone (`Arc` inner);
/// dropping every handle does not tear the reader down — that ends on EOF
/// when QEMU exits.
#[derive(Clone)]
// Consumed by labd::container, which is not wired into the daemon yet.
pub struct CtlHandle {
    inner: Arc<CtlInner>,
}

struct CtlInner {
    writer: Mutex<CtlWriter>,
    /// The event stream, for [`CtlHandle::subscribe`]. Weak on purpose: the
    /// reader task holds the one sender, so the stream closes when the
    /// reader ends. A sender here would be kept alive by every handle, and a
    /// subscriber that holds a handle would wait for ever on the stream it
    /// keeps open itself (review containers-2 G1).
    events: broadcast::WeakSender<CtlEvent>,
    /// The first boot announcement sets the protocol for this connection.
    boot: watch::Receiver<Option<u32>>,
    /// Last `net_up` IP reported by the guest.
    last_ip: RwLock<Option<String>>,
    /// Flips true on the `started` event.
    started: watch::Receiver<bool>,
    /// Set to the exit code on the `exited` event. The senders live in the
    /// reader task, so EOF closes these channels and wakes waiters.
    exited: watch::Receiver<Option<i32>>,
}

/// The write side, and whether a write on it was abandoned part way.
struct CtlWriter {
    half: OwnedWriteHalf,
    /// A write ran out of time. Part of its line may be on the wire, so
    /// another command would be read as the rest of that line.
    cut_short: bool,
}

impl CtlHandle {
    /// Connect to the ctl socket and start the reader task. Single attempt —
    /// retry-on-startup policy belongs to the caller (QEMU creates the
    /// socket when it starts, so [`crate::labd::container`] retries like it
    /// does for QMP).
    pub async fn connect(path: &Path) -> Result<CtlHandle> {
        let stream = UnixStream::connect(path)
            .await
            .with_context(|| format!("connecting ctl socket {}", path.display()))?;
        let (read_half, write_half) = stream.into_split();

        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let (boot_tx, boot_rx) = watch::channel(None);
        let (started_tx, started_rx) = watch::channel(false);
        let (exited_tx, exited_rx) = watch::channel(None);
        let inner = Arc::new(CtlInner {
            writer: Mutex::new(CtlWriter {
                half: write_half,
                cut_short: false,
            }),
            events: events.downgrade(),
            boot: boot_rx,
            last_ip: RwLock::new(None),
            started: started_rx,
            exited: exited_rx,
        });

        let reader_inner = inner.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(read_half);
            // Ok(None) is EOF; Err is a dead socket. Both end the channel.
            // A bad line does not: it is skipped like a line that is not JSON.
            while let Ok(Some(line)) = read_ctl_line(&mut reader).await {
                let line = match line {
                    CtlLine::Text(line) => line,
                    CtlLine::Skipped(why) => {
                        tracing::warn!("ctl: skipped an event line: {why}");
                        continue;
                    }
                };
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let ev: CtlEvent = match serde_json::from_str(line) {
                    Ok(ev) => ev,
                    Err(e) => {
                        tracing::warn!("ctl: unparseable event line {line:?}: {e}");
                        continue;
                    }
                };
                match &ev {
                    CtlEvent::Boot { proto_version } => {
                        // A matching replay still prompts the watcher to resend
                        // the spec. A conflicting replay cannot renegotiate.
                        if boot_tx.borrow().is_none() {
                            boot_tx.send_replace(Some(*proto_version));
                            if *proto_version != PROTO_VERSION {
                                tracing::error!("ctl: {}", protocol_mismatch(*proto_version));
                                break;
                            }
                        } else if *proto_version != PROTO_VERSION {
                            tracing::warn!("ctl: ignoring late boot with proto v{proto_version}");
                            continue;
                        }
                    }
                    CtlEvent::NetUp { ip } => {
                        let Ok(ip) = ip.parse::<std::net::Ipv4Addr>() else {
                            continue;
                        };
                        *reader_inner.last_ip.write().await = Some(ip.to_string());
                    }
                    CtlEvent::Started { .. } | CtlEvent::Idle => {
                        let _ = started_tx.send(true);
                    }
                    CtlEvent::Exited { code } => {
                        let _ = exited_tx.send(Some(*code));
                    }
                    CtlEvent::Health { .. } => {}
                }
                let _ = events.send(ev);
            }
            // EOF: dropping the senders here closes the channels, which is
            // how waiters and subscribers learn the guest is gone. The event
            // stream closes first, so whoever is woken by a closed watch
            // finds the stream closed already.
            drop(events);
            drop((boot_tx, started_tx, exited_tx));
        });

        Ok(CtlHandle { inner })
    }

    /// Wait for cinit to identify its protocol before sending the first spec.
    pub async fn wait_boot(&self, timeout: Duration) -> Result<()> {
        let mut rx = self.inner.boot.clone();
        let version = tokio::time::timeout(timeout, rx.wait_for(Option::is_some))
            .await
            .map_err(|_| anyhow!("guest init did not announce boot within {timeout:?}"))?
            .map_err(|_| anyhow!("ctl channel closed before guest init announced boot"))?
            .expect("boot announcement arrived");
        if version != PROTO_VERSION {
            return Err(protocol_mismatch(version));
        }
        Ok(())
    }

    fn check_protocol(&self) -> Result<()> {
        if let Some(version) = *self.inner.boot.borrow()
            && version != PROTO_VERSION
        {
            return Err(protocol_mismatch(version));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn close_writer(&self) {
        self.inner
            .writer
            .lock()
            .await
            .half
            .shutdown()
            .await
            .unwrap();
    }

    /// Send one command as a JSON line, within [`SEND_TIMEOUT`] for the wait
    /// on the writer and the write together.
    ///
    /// The peer decides when these bytes are taken: a guest that leaves its
    /// ctl port unread fills the socket buffer, and a write then never ends.
    /// Without a deadline that write would hold the writer for ever and
    /// every later command, a stop among them, would wait behind it (review
    /// F2). A write that is cut short may have put half a line on the wire,
    /// so the channel takes no command after one.
    pub async fn send(&self, cmd: &CtlCommand) -> Result<()> {
        let mut line = serde_json::to_string(cmd)?;
        line.push('\n');
        anyhow::ensure!(
            line.len() <= MAX_COMMAND_LINE,
            "ctl command exceeds {MAX_COMMAND_LINE} bytes"
        );
        let deadline = tokio::time::Instant::now() + SEND_TIMEOUT;
        let mut writer = tokio::time::timeout_at(deadline, self.inner.writer.lock())
            .await
            .map_err(|_| {
                anyhow!("ctl channel busy for {SEND_TIMEOUT:?}: the guest is not reading it")
            })?;
        self.check_protocol()?;
        if writer.cut_short {
            return Err(anyhow!(
                "ctl channel no longer usable: the guest stopped reading it"
            ));
        }
        let half = &mut writer.half;
        let written = tokio::time::timeout_at(deadline, async {
            half.write_all(line.as_bytes()).await?;
            half.flush().await
        })
        .await;
        match written {
            Ok(result) => result.context("writing ctl command"),
            Err(_) => {
                writer.cut_short = true;
                Err(anyhow!(
                    "ctl command not taken within {SEND_TIMEOUT:?}: the guest is not reading its ctl port"
                ))
            }
        }
    }

    /// Subscribe to the raw event stream (from now on — no replay). The
    /// stream reports `Closed` once the reader has ended, to a subscriber
    /// that came before the end and to one that comes after it.
    pub fn subscribe(&self) -> broadcast::Receiver<CtlEvent> {
        match self.inner.events.upgrade() {
            Some(events) => events.subscribe(),
            // The reader is gone: a receiver whose only sender is dropped.
            None => broadcast::channel(1).1,
        }
    }

    /// Last IP the guest reported via `net_up`, if any yet.
    pub async fn ip(&self) -> Option<String> {
        self.inner.last_ip.read().await.clone()
    }

    /// Wait until the container process has started (the `started` event).
    #[allow(dead_code)] // unused today; kept for ctl-channel API completeness
    pub async fn wait_started(&self, timeout: Duration) -> Result<()> {
        let mut rx = self.inner.started.clone();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            self.check_protocol()?;
            if *rx.borrow() {
                return Ok(());
            }
            tokio::time::timeout_at(deadline, rx.changed())
                .await
                .map_err(|_| anyhow!("container did not start within {timeout:?}"))?
                .map_err(|_| {
                    self.check_protocol().err().unwrap_or_else(|| {
                        anyhow!("ctl channel closed before the container started")
                    })
                })?;
        }
    }

    /// Wait for the container's exit code (the `exited` event).
    pub async fn wait_exited(&self, timeout: Duration) -> Result<i32> {
        let mut rx = self.inner.exited.clone();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            self.check_protocol()?;
            if let Some(code) = *rx.borrow() {
                return Ok(code);
            }
            tokio::time::timeout_at(deadline, rx.changed())
                .await
                .map_err(|_| anyhow!("container did not exit within {timeout:?}"))?
                .map_err(|_| {
                    self.check_protocol().err().unwrap_or_else(|| {
                        anyhow!("ctl channel closed before the container exited")
                    })
                })?;
        }
    }
}

fn protocol_mismatch(version: u32) -> anyhow::Error {
    anyhow!(
        "guest init speaks proto v{version}, host expects v{PROTO_VERSION} — rebuild the guest asset"
    )
}

/// One read of the ctl stream.
#[derive(Debug, PartialEq)]
enum CtlLine {
    /// A whole line of text, its newline included.
    Text(String),
    /// A line the reader dropped, and why. The stream is at the start of the
    /// next line.
    Skipped(&'static str),
}

/// Read one line. `Ok(None)` is EOF and `Err` a dead socket. A line that is
/// longer than [`MAX_CTL_LINE`] (excluding LF) or not UTF-8 is dropped
/// through its newline, in bounded memory, so one bad line costs that line
/// and not the channel (review F11).
async fn read_ctl_line(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
) -> std::io::Result<Option<CtlLine>> {
    let mut bytes = Vec::new();
    let n = (&mut *reader)
        .take((MAX_CTL_LINE + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if n > MAX_CTL_LINE && bytes.last() != Some(&b'\n') {
        discard_through_newline(reader).await?;
        return Ok(Some(CtlLine::Skipped("longer than the line cap")));
    }
    Ok(Some(match String::from_utf8(bytes) {
        Ok(line) => CtlLine::Text(line),
        Err(_) => CtlLine::Skipped("not UTF-8"),
    }))
}

/// Consume the rest of the current line, holding no more of it than the
/// reader's own buffer. EOF ends it too: the next read reports that.
async fn discard_through_newline(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
) -> std::io::Result<()> {
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return Ok(());
        }
        match buf.iter().position(|b| *b == b'\n') {
            Some(at) => {
                reader.consume(at + 1);
                return Ok(());
            }
            None => {
                let len = buf.len();
                reader.consume(len);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::net::UnixListener;

    const LONG: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(200);

    /// Bind the socket (as QEMU would) and hand the accepted connection to
    /// `serve`, mirroring the vmlab-agent client's mock-server tests.
    async fn spawn_mock<F, Fut>(serve: F) -> (tempfile::TempDir, PathBuf)
    where
        F: FnOnce(UnixStream) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send,
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("ctl.sock");
        let listener = UnixListener::bind(&path).expect("bind mock ctl socket");
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            serve(stream).await;
        });
        (dir, path)
    }

    async fn write_line(stream: &mut UnixStream, ev: &CtlEvent) {
        let mut line = serde_json::to_string(ev).unwrap();
        line.push('\n');
        stream.write_all(line.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn unterminated_ctl_line_is_dropped_at_cap() {
        let input = vec![b'x'; MAX_CTL_LINE + 1];
        let mut reader = BufReader::new(input.as_slice());
        assert!(matches!(
            read_ctl_line(&mut reader).await.unwrap(),
            Some(CtlLine::Skipped(_))
        ));
        assert_eq!(read_ctl_line(&mut reader).await.unwrap(), None);
    }

    /// The cap excludes the newline, and a dropped line takes
    /// nothing of the next one with it.
    #[tokio::test]
    async fn a_dropped_line_leaves_the_next_line_whole() {
        for len in [MAX_CTL_LINE - 1, MAX_CTL_LINE, MAX_CTL_LINE + 1, 200_000] {
            let mut input = vec![b'x'; len];
            input.extend_from_slice(b"\nnext\n");
            let mut reader = BufReader::new(input.as_slice());
            let first = read_ctl_line(&mut reader).await.unwrap().unwrap();
            assert_eq!(
                matches!(first, CtlLine::Text(_)),
                len <= MAX_CTL_LINE,
                "a line of {len} bytes and a newline"
            );
            assert_eq!(
                read_ctl_line(&mut reader).await.unwrap(),
                Some(CtlLine::Text("next\n".into())),
                "after a line of {len} bytes"
            );
        }
    }

    #[tokio::test]
    async fn invalid_net_up_ip_is_not_cached() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::NetUp {
                    ip: "127.0.0.1; hostile".into(),
                },
            )
            .await;
            write_line(&mut stream, &CtlEvent::Started { pid: 1 }).await;
        })
        .await;
        let ctl = CtlHandle::connect(&path).await.unwrap();
        ctl.wait_started(LONG).await.unwrap();
        assert!(ctl.inner.last_ip.read().await.is_none());
    }

    #[tokio::test]
    async fn late_mismatch_is_skipped_and_matching_boot_is_replayed() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            for proto_version in [PROTO_VERSION, PROTO_VERSION - 1, PROTO_VERSION] {
                write_line(&mut stream, &CtlEvent::Boot { proto_version }).await;
            }
            write_line(&mut stream, &CtlEvent::Idle).await;
            let mut line = String::new();
            BufReader::new(&mut stream)
                .read_line(&mut line)
                .await
                .unwrap();
            let cmd: CtlCommand = serde_json::from_str(&line).unwrap();
            assert_eq!(cmd, CtlCommand::Resync);
            write_line(&mut stream, &CtlEvent::Exited { code: 7 }).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        let mut rx = ctl.subscribe();
        ctl.wait_started(LONG).await.unwrap();
        ctl.wait_boot(LONG).await.unwrap();
        ctl.send(&CtlCommand::Resync).await.unwrap();
        assert_eq!(ctl.wait_exited(LONG).await.unwrap(), 7);
        let boot = CtlEvent::Boot {
            proto_version: PROTO_VERSION,
        };
        assert_eq!(rx.try_recv(), Ok(boot.clone()));
        assert_eq!(rx.try_recv(), Ok(boot));
        assert_eq!(rx.try_recv(), Ok(CtlEvent::Idle));
        assert_eq!(rx.try_recv(), Ok(CtlEvent::Exited { code: 7 }));
    }

    #[tokio::test]
    async fn events_update_state_and_broadcast() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::Boot {
                    proto_version: PROTO_VERSION,
                },
            )
            .await;
            write_line(
                &mut stream,
                &CtlEvent::NetUp {
                    ip: "10.0.0.9".into(),
                },
            )
            .await;
            write_line(&mut stream, &CtlEvent::Started { pid: 7 }).await;

            // Expect a stop command, then report the exit.
            {
                let (read_half, _write_half) = stream.split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let cmd: CtlCommand = serde_json::from_str(line.trim()).unwrap();
                assert_eq!(cmd, CtlCommand::Stop { grace_secs: 3 });
            }
            write_line(&mut stream, &CtlEvent::Exited { code: 0 }).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        let mut rx = ctl.subscribe();

        ctl.wait_boot(LONG).await.unwrap();
        ctl.wait_started(LONG).await.unwrap();
        assert_eq!(ctl.ip().await.as_deref(), Some("10.0.0.9"));

        ctl.send(&CtlCommand::Stop { grace_secs: 3 }).await.unwrap();
        assert_eq!(ctl.wait_exited(LONG).await.unwrap(), 0);

        // The broadcast stream carries every event in order.
        assert_eq!(
            rx.recv().await.unwrap(),
            CtlEvent::Boot {
                proto_version: PROTO_VERSION,
            }
        );
        assert_eq!(
            rx.recv().await.unwrap(),
            CtlEvent::NetUp {
                ip: "10.0.0.9".into()
            }
        );
        assert_eq!(rx.recv().await.unwrap(), CtlEvent::Started { pid: 7 });
        assert_eq!(rx.recv().await.unwrap(), CtlEvent::Exited { code: 0 });
    }

    #[tokio::test(start_paused = true)]
    async fn a_version_mismatch_is_named_in_the_ctl_error() {
        let guest_version = PROTO_VERSION - 1;
        let (_dir, path) = spawn_mock(move |mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::Boot {
                    proto_version: guest_version,
                },
            )
            .await;
            write_line(&mut stream, &CtlEvent::Started { pid: 7 }).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        let error = ctl.wait_started(LONG).await.unwrap_err().to_string();
        assert!(
            error.contains(&format!("guest init speaks proto v{guest_version}")),
            "{error}"
        );
        assert!(
            error.contains(&format!("host expects v{PROTO_VERSION}")),
            "{error}"
        );
        assert_eq!(ctl.wait_boot(LONG).await.unwrap_err().to_string(), error);
        assert_eq!(
            ctl.send(&CtlCommand::Resync).await.unwrap_err().to_string(),
            error
        );
    }

    #[tokio::test]
    async fn garbage_lines_are_skipped() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            stream.write_all(b"not json at all\n\n").await.unwrap();
            write_line(&mut stream, &CtlEvent::Started { pid: 1 }).await;
            // Keep the connection open until the client is done.
            tokio::time::sleep(Duration::from_secs(1)).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        ctl.wait_started(LONG).await.unwrap();
    }

    /// Review F11: one byte that is not UTF-8 costs that line, not the
    /// channel.
    #[tokio::test]
    async fn a_line_that_is_not_utf8_is_skipped() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            stream.write_all(b"\xff\n").await.unwrap();
            write_line(&mut stream, &CtlEvent::Started { pid: 1 }).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        ctl.wait_started(LONG).await.unwrap();
    }

    /// Review F11: a line past the cap is dropped up to its newline, and the
    /// event after it is still seen.
    #[tokio::test]
    async fn a_line_that_is_too_long_is_skipped() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            let mut long = vec![b'x'; 70_000];
            long.push(b'\n');
            stream.write_all(&long).await.unwrap();
            write_line(&mut stream, &CtlEvent::Started { pid: 1 }).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        ctl.wait_started(LONG).await.unwrap();
    }

    #[tokio::test]
    async fn oversized_spec_is_rejected_before_writing() {
        let (_dir, path) = spawn_mock(|_stream| async move {
            std::future::pending::<()>().await;
        })
        .await;
        let ctl = CtlHandle::connect(&path).await.unwrap();
        let spec = serde_json::from_value(serde_json::json!({
            "hostname": "large",
            "env": [["PAD", "x".repeat(MAX_COMMAND_LINE)]],
        }))
        .unwrap();
        let err = ctl.send(&CtlCommand::Spec { spec }).await.unwrap_err();
        assert!(err.to_string().contains("ctl command exceeds"), "{err:#}");
        ctl.send(&CtlCommand::Resync).await.unwrap();
    }

    /// Review F2: a peer that floods `boot` and never reads fills the socket
    /// buffer under the watcher's answers. The blocked answer must not hold
    /// the writer for ever, or a stop behind it never reaches its next rung.
    /// The clock is paused, so it moves only when every task is blocked: the
    /// test has no wall-clock limit of its own.
    #[tokio::test(start_paused = true)]
    async fn a_ctl_peer_that_never_reads_does_not_block_a_stop() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::Boot {
                    proto_version: PROTO_VERSION,
                },
            )
            .await;
            // Keep the socket open and never read it.
            std::future::pending::<()>().await;
        })
        .await;
        let ctl = CtlHandle::connect(&path).await.unwrap();

        // The watcher's answer to every `boot`: the whole spec.
        let spec: vmlab_cinit_proto::ContainerSpec = serde_json::from_value(serde_json::json!({
            "hostname": "silent",
            "env": [["PAD", "x".repeat(16 * 1024)]],
        }))
        .unwrap();
        let answer = CtlCommand::Spec {
            spec: Box::new(spec),
        };
        let watcher = {
            let ctl = ctl.clone();
            tokio::spawn(async move {
                let mut sent = 0u32;
                while ctl.send(&answer).await.is_ok() {
                    sent += 1;
                }
                sent
            })
        };

        // Paused time passes only once the watcher is stuck in a write.
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(
            !watcher.is_finished(),
            "the watcher is blocked in its write"
        );

        let stop = {
            let ctl = ctl.clone();
            tokio::spawn(async move { ctl.send(&CtlCommand::Stop { grace_secs: 3 }).await })
        };
        let err = stop.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("ctl"), "{err:#}");

        // The watcher's own write gave up too, after some answers went out.
        assert!(watcher.await.unwrap() > 0);
        // A write that was cut short leaves half a line on the wire, so the
        // channel takes no further command.
        let err = ctl.send(&CtlCommand::Resync).await.unwrap_err();
        assert!(format!("{err:#}").contains("no longer usable"), "{err:#}");
    }

    #[tokio::test]
    async fn eof_closes_waiters_gracefully() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::Boot {
                    proto_version: PROTO_VERSION,
                },
            )
            .await;
            // QEMU dies: the socket closes without `exited`.
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        let err = ctl.wait_exited(LONG).await.unwrap_err();
        assert!(err.to_string().contains("closed"), "{err}");
        let err = ctl.wait_started(LONG).await.unwrap_err();
        assert!(err.to_string().contains("closed"), "{err}");
    }

    /// Review containers-2 G1: the ctl watcher subscribes and keeps a handle
    /// for its answers to `boot`. The stream it waits on must close when the
    /// reader ends, or the watcher, its handle and the socket outlive the
    /// run. It waits on the reader's end, which closes the `exited` watch.
    /// The clock runs: a paused one jumps to the next timer whenever the
    /// runtime waits on the socket, so `LONG` could expire before the mock's
    /// close is read.
    #[tokio::test]
    async fn a_subscriber_that_holds_the_handle_sees_the_channel_close() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::Boot {
                    proto_version: PROTO_VERSION,
                },
            )
            .await;
            // QEMU dies: the socket closes.
        })
        .await;

        // As the watcher does: a subscription, and the handle kept alive.
        let handle = CtlHandle::connect(&path).await.unwrap();
        let mut rx = handle.subscribe();

        let err = handle.wait_exited(LONG).await.unwrap_err();
        assert!(err.to_string().contains("ctl channel closed"), "{err}");

        assert_eq!(
            rx.try_recv(),
            Ok(CtlEvent::Boot {
                proto_version: PROTO_VERSION,
            })
        );
        assert_eq!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Closed),
            "the stream is closed while the subscriber still holds the handle"
        );
        // A subscriber that comes after the end is told the same.
        assert_eq!(
            handle.subscribe().try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        );
    }

    #[tokio::test]
    async fn wait_times_out_when_nothing_happens() {
        let (_dir, path) = spawn_mock(|mut stream| async move {
            write_line(
                &mut stream,
                &CtlEvent::Boot {
                    proto_version: PROTO_VERSION,
                },
            )
            .await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        })
        .await;

        let ctl = CtlHandle::connect(&path).await.unwrap();
        let err = ctl.wait_started(SHORT).await.unwrap_err();
        assert!(err.to_string().contains("did not start"), "{err}");
        assert!(ctl.ip().await.is_none());
    }
}
