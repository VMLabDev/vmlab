//! `vmlab-hv`'s control protocol as the seam's [`Control`]: the lifecycle
//! commands, the two things only its event stream can answer — did the guest
//! power itself off, is it asleep — and the capabilities its handshake
//! advertised (ADR-0020).
//!
//! The synchronous client uses separate connections for general commands
//! and host USB commands, so a blocking claim or release cannot hold up
//! lifecycle requests. A dedicated thread reads another connection for
//! events, which the server broadcasts to every connection. The command
//! connection's buffered copies of those events are dropped; the event
//! connection sees every one in order.
//!
//! Kept apart from spawning so it can be driven by a fake server built on
//! `vmlab_hv_proto::server::Server` — no hypervisor binary, no KVM.

use std::collections::BTreeSet;
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use tokio::sync::watch;
use vmlab_hv_proto::client::{Client, ClientError};
use vmlab_hv_proto::control::{
    Capability, Command, ErrorCode, Event, Outcome, RunState, ShutdownReason,
};

use super::super::{Balloon, Control, Debugger, Frames, Hotplug, Input, Media, Process, Snapshots};
use super::display::HvDisplay;
use crate::labd::state::DESCRIPTION_HINT;

/// One running `vmlab-hv`, through its control socket.
pub(crate) struct HvControl {
    commands: Arc<Mutex<Client>>,
    capabilities: Vec<Capability>,
    guest_shutdown: Arc<AtomicBool>,
    /// How many times the guest has reset in place.
    resets: watch::Sender<u64>,
    guest_resets: Arc<super::super::GuestResets>,
    asleep: watch::Sender<bool>,
    /// Flips to `true` once the event connection has closed — the
    /// hypervisor has gone and every event it sent has been read.
    events_closed: watch::Receiver<bool>,
    /// The machine's display socket, for a machine launched with a display.
    display: Option<Arc<HvDisplay>>,
    hotplug: Option<Arc<HvHotplug>>,
}

impl HvControl {
    /// Connect and start reading events. Fails when the
    /// socket does not answer the handshake — not there yet, or a server
    /// speaking another protocol version.
    pub(crate) async fn connect(socket: &Path) -> Result<Self> {
        let path = socket.to_path_buf();
        let (commands, events, usb) = tokio::task::spawn_blocking(move || {
            let commands = Client::connect(&path)?;
            let events = Client::connect(&path)?;
            let usb = commands
                .capabilities()
                .contains(&Capability::Hotplug)
                .then(|| Client::connect(&path))
                .transpose()?;
            Ok::<_, ClientError>((commands, events, usb))
        })
        .await
        .context("vmlab-hv control connect task")?
        .with_context(|| format!("vmlab-hv control socket {}", socket.display()))?;

        let capabilities = commands
            .capabilities()
            .iter()
            .filter(|capability| {
                if let Capability::Unknown(name) = capability {
                    tracing::debug!(capability = name, "ignoring unknown vmlab-hv capability");
                    false
                } else {
                    true
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        tracing::debug!(
            hv_version = commands.hv_version(),
            ?capabilities,
            "vmlab-hv control connected"
        );
        let guest_shutdown = Arc::new(AtomicBool::new(false));
        let resets = watch::Sender::new(0u64);
        let guest_resets = Arc::new(super::super::GuestResets::default());
        let asleep = watch::Sender::new(false);
        let deleted = watch::Sender::new(BTreeSet::new());
        let (closed_tx, events_closed) = watch::channel(false);
        {
            let flag = guest_shutdown.clone();
            let reset = resets.clone();
            let guest = guest_resets.clone();
            let sleep = asleep.clone();
            let gone = deleted.clone();
            std::thread::Builder::new()
                .name("vmlab-hv-events".into())
                .spawn(move || {
                    let mut events = events;
                    // Ends with the stream: the hypervisor exited, or a
                    // message it should never send.
                    while let Ok(Some(event)) = events.wait_event() {
                        if let Event::DeviceDeleted { id } = &event {
                            gone.send_modify(|ids| {
                                ids.insert(id.clone());
                            });
                        }
                        if let Event::Reset = event {
                            guest.observe();
                        }
                        observe(&event, &flag, &reset, &sleep);
                    }
                    closed_tx.send_replace(true);
                })
                .context("spawning the vmlab-hv event reader")?;
        }
        Ok(Self {
            commands: Arc::new(Mutex::new(commands)),
            capabilities,
            guest_shutdown,
            resets,
            guest_resets,
            asleep,
            events_closed,
            display: None,
            hotplug: usb.map(|client| {
                Arc::new(HvHotplug {
                    commands: Arc::new(Mutex::new(client)),
                    deleted,
                })
            }),
        })
    }

    /// The machine has a display, served on `socket`: the frames and input
    /// capabilities are its, where the handshake advertises them.
    pub(crate) fn set_display(&mut self, socket: std::path::PathBuf) {
        self.display = Some(Arc::new(HvDisplay::new(socket)));
    }

    /// Turns `true` once every event the hypervisor sent has been read,
    /// which is after it exits.
    pub(crate) fn drained(&self) -> watch::Receiver<bool> {
        self.events_closed.clone()
    }

    pub(crate) async fn attach_net(&self, attachment: super::NetAttachment) -> Result<()> {
        if !self.capabilities.contains(&Capability::NetFds) {
            return Err(anyhow!(
                "vmlab-hv does not advertise passed TAP descriptors (net_fds)"
            ));
        }
        let command = Command::NetAttach {
            mac: attachment.mac,
            queue_pairs: attachment.queue_pairs,
            vhost: attachment.vhost,
        };
        let commands = self.commands.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let mut client = commands.lock().unwrap_or_else(|p| p.into_inner());
            let borrowed: Vec<_> = attachment.fds.iter().map(AsFd::as_fd).collect();
            let outcome = client.call_with_fds(command, &borrowed);
            client.take_events();
            outcome
        })
        .await
        .context("vmlab-hv TAP attach task")??;
        refused("net_attach", outcome).map(drop)
    }

    async fn call(&self, command: Command) -> Result<Option<RunState>> {
        call(&self.commands, command).await
    }
}

/// What one event says: a guest that powered itself off, a guest that
/// reset in place, and whether it is asleep. vmlab-hv ends on a reset only
/// where the description opts in (`exit_on_reset`), which vmlab never does;
/// such an end would count as the guest's own, as QEMU's `-no-reboot` does.
fn observe(
    event: &Event,
    guest_shutdown: &AtomicBool,
    resets: &watch::Sender<u64>,
    asleep: &watch::Sender<bool>,
) {
    if let Event::Shutdown {
        reason: ShutdownReason::GuestShutdown | ShutdownReason::GuestReset,
    } = event
    {
        guest_shutdown.store(true, Ordering::SeqCst);
    }
    if let Event::Reset = event {
        resets.send_modify(|n| *n += 1);
    }
    // One table for both hypervisors: the events mean what QEMU's do.
    let name = match event {
        Event::Shutdown { .. } => "SHUTDOWN",
        Event::Reset => "RESET",
        Event::Stopped => "STOP",
        Event::Resumed => "RESUME",
        Event::Suspend => "SUSPEND",
        Event::Wakeup => "WAKEUP",
        Event::DeviceDeleted { .. } => "DEVICE_DELETED",
        Event::BalloonChanged { .. } => return,
        Event::Exiting { .. } | Event::DiagnosticsDumped { .. } | Event::DebugStopped { .. } => {
            return;
        }
        Event::Unknown { name } => {
            tracing::debug!(event = name, "ignoring unknown vmlab-hv event");
            return;
        }
    };
    if let Some(now) = super::super::sleep_transition(name) {
        asleep.send_if_modified(|was| std::mem::replace(was, now) != now);
    }
}

/// Send one command on the blocking pool and return its outcome as sent.
async fn send(client: &Arc<Mutex<Client>>, command: Command) -> Result<Outcome> {
    let client = client.clone();
    let what = command_name(&command);
    tokio::task::spawn_blocking(move || {
        let mut client = client.lock().unwrap_or_else(|p| p.into_inner());
        let outcome = client.call(command);
        // The event connection reads these; this one's copies go.
        client.take_events();
        outcome
    })
    .await
    .context("vmlab-hv control task")?
    .map_err(|e| anyhow!(e).context(format!("vmlab-hv `{what}`")))
}

/// Send one command and turn its outcome into a result.
async fn call(client: &Arc<Mutex<Client>>, command: Command) -> Result<Option<RunState>> {
    let what = command_name(&command);
    refused(&what, send(client, command).await?)
}

/// An outcome as a result, a refusal naming the command and its code.
fn refused(what: &str, outcome: Outcome) -> Result<Option<RunState>> {
    match outcome {
        Outcome::Debug { .. } => Err(anyhow!("unexpected debugger reply to `{what}`")),
        Outcome::BalloonStats { .. } => Err(anyhow!("unexpected balloon reply to `{what}`")),
        Outcome::Ok { status } => Ok(status),
        Outcome::Error { code, message } => Err(anyhow!(
            "vmlab-hv refused `{what}`: {message} ({})",
            serde_json::to_value(&code)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| format!("{code:?}"))
        )),
    }
}

/// The wire name of a command, for messages.
fn command_name(command: &Command) -> String {
    serde_json::to_value(command)
        .ok()
        .and_then(|v| v.get("command")?.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{command:?}"))
}

#[async_trait::async_trait]
impl Balloon for HvControl {
    async fn set_target(&self, target_mib: u64) -> Result<()> {
        self.call(Command::SetBalloonTarget { target_mib })
            .await
            .map(drop)
    }

    async fn stats(&self) -> Result<crate::status::BalloonStatus> {
        match send(&self.commands, Command::BalloonStats).await? {
            Outcome::BalloonStats {
                target_mib,
                actual_bytes,
                released_bytes,
                stats,
            } => Ok(crate::status::BalloonStatus {
                target_mib,
                actual_bytes,
                released_bytes,
                stats,
            }),
            other => {
                refused("balloon_stats", other)?;
                Err(anyhow!("missing balloon stats"))
            }
        }
    }
}

#[async_trait::async_trait]
impl Control for HvControl {
    fn balloon(&self) -> Option<&dyn Balloon> {
        self.capabilities
            .contains(&Capability::Balloon)
            .then_some(self)
    }

    fn debugger(&self) -> Option<Arc<dyn Debugger>> {
        self.capabilities
            .contains(&Capability::Debug)
            .then(|| Arc::new(HvDebugger(self.commands.clone())) as Arc<dyn Debugger>)
    }
    async fn resume(&self) -> Result<()> {
        self.call(Command::Resume).await.map(drop)
    }

    async fn pause(&self) -> Result<()> {
        self.call(Command::Pause).await.map(drop)
    }

    async fn powerdown(&self) -> Result<()> {
        self.call(Command::Powerdown).await.map(drop)
    }

    /// The hypervisor may exit before its reply reaches us; the connection
    /// closing is then the answer, and it is the one asked for.
    async fn quit(&self) -> Result<()> {
        match self.call(Command::Quit).await {
            Ok(_) => Ok(()),
            Err(e)
                if e.chain().any(|c| {
                    matches!(
                        c.downcast_ref::<ClientError>(),
                        Some(ClientError::Closed | ClientError::Io(_))
                    )
                }) =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn guest_shutdown(&self) -> bool {
        self.guest_shutdown.load(Ordering::SeqCst)
    }

    fn guest_resets(&self) -> Option<&super::super::GuestResets> {
        Some(&self.guest_resets)
    }

    fn reset_watch(&self) -> Option<watch::Receiver<u64>> {
        Some(self.resets.subscribe())
    }

    fn sleep_watch(&self) -> Option<watch::Receiver<bool>> {
        Some(self.asleep.subscribe())
    }

    /// vmlab-hv has no command of its own for it: `resume` on a machine in
    /// S3 wakes the guest, and it reports `wakeup`.
    async fn wakeup(&self) -> Result<()> {
        self.call(Command::Resume).await.map(drop)
    }

    fn snapshots(&self) -> Option<Arc<dyn Snapshots>> {
        self.capabilities
            .contains(&Capability::Snapshots)
            .then(|| Arc::new(HvSnapshots(self.commands.clone())) as Arc<dyn Snapshots>)
    }

    /// Scripted input rides the display socket (phase 2b), not a control
    /// command.
    fn input(&self) -> Option<Arc<dyn Input>> {
        self.capabilities
            .contains(&Capability::Input)
            .then(|| self.display.clone())
            .flatten()
            .map(|d| d as Arc<dyn Input>)
    }

    fn frames(&self) -> Option<Arc<dyn Frames>> {
        self.capabilities
            .contains(&Capability::Display)
            .then(|| self.display.clone())
            .flatten()
            .map(|d| d as Arc<dyn Frames>)
    }

    /// Host USB passthrough (phase 2f), on a machine launched with the
    /// `usbx` controller.
    fn hotplug(&self) -> Option<Arc<dyn Hotplug>> {
        self.hotplug.clone().map(|usb| usb as Arc<dyn Hotplug>)
    }

    async fn typec_plug(&self, port: u8, plugged: bool) -> Result<()> {
        let id = format!("typec{port}");
        let command = if plugged {
            Command::DeviceAdd {
                id,
                driver: "typec-adapter".into(),
                bus: None,
                hostbus: 0,
                hostaddr: 0,
                hostport: String::new(),
            }
        } else {
            Command::DeviceDel { id }
        };
        // The VMM changes the port synchronously before replying.
        call(&self.commands, command).await.map(drop)
    }

    /// Removable media, on a machine launched with a CD-ROM.
    fn media(&self) -> Option<Arc<dyn Media>> {
        self.capabilities
            .contains(&Capability::Media)
            .then(|| Arc::new(HvMedia(self.commands.clone())) as Arc<dyn Media>)
    }
}

/// The **media** capability as `eject_media` on the install CD-ROM, the
/// drive the description names [`super::describe::INSTALL_CDROM_ID`].
/// vmlab-hv takes the medium out whatever the guest locked and leaves the
/// tray closed, as QEMU's forced `eject` plus `blockdev-close-tray` do.
struct HvMedia(Arc<Mutex<Client>>);

#[async_trait::async_trait]
impl Media for HvMedia {
    async fn eject_install_cdrom(&self) -> Result<()> {
        call(
            &self.0,
            Command::EjectMedia {
                id: super::describe::INSTALL_CDROM_ID.into(),
            },
        )
        .await
        .map(drop)
    }
}

struct HvDebugger(Arc<Mutex<Client>>);

#[async_trait::async_trait]
impl Debugger for HvDebugger {
    async fn request(
        &self,
        request: vmlab_hv_proto::debug::DebugRequest,
    ) -> Result<vmlab_hv_proto::debug::DebugResponse> {
        match send(&self.0, Command::Debug { request }).await? {
            Outcome::Debug { response } => Ok(response),
            Outcome::Error { code, message } => {
                let code = match code {
                    ErrorCode::InvalidArgument => crate::proto::ErrorCode::InvalidArgument,
                    ErrorCode::InvalidState => crate::proto::ErrorCode::Conflict,
                    ErrorCode::Unsupported => crate::proto::ErrorCode::Unsupported,
                    _ => crate::proto::ErrorCode::Failed,
                };
                Err(crate::proto::CommandError::new(code, message).into())
            }
            _ => Err(anyhow!("unexpected debugger response")),
        }
    }
}

/// The **hot-plug** capability as `device_add` and `device_del`, the
/// latter confirmed by the `device_deleted` event once the device is back on
/// the host — QEMU's `DEVICE_DELETED`, and waited for the same way.
struct HvHotplug {
    commands: Arc<Mutex<Client>>,
    deleted: watch::Sender<BTreeSet<String>>,
}

#[async_trait::async_trait]
impl Hotplug for HvHotplug {
    fn deleted(&self, id: &str) -> bool {
        self.deleted.borrow().contains(id)
    }

    /// The plan's arguments are QEMU's `usb-host` ones, which the protocol
    /// carries field for field.
    async fn attach_usb(&self, plan: &crate::usb::AttachPlan) -> Result<()> {
        let mut command = plan.args.clone();
        command["command"] = "device_add".into();
        let command: Command = serde_json::from_value(command)
            .context("the attach plan is not a vmlab-hv `device_add`")?;
        // A port reuses its id. Clear the previous generation before sending
        // the add, as the new device can disappear before the reply arrives.
        self.deleted.send_modify(|ids| {
            ids.remove(&plan.device.qdev_id());
        });
        call(&self.commands, command).await.map(drop)
    }

    async fn detach(&self, id: &str, wait: Duration) -> Result<()> {
        if self.deleted(id) {
            return Ok(());
        }
        let mut gone = self.deleted.subscribe();
        let outcome = send(&self.commands, Command::DeviceDel { id: id.into() }).await?;
        match outcome {
            // vmlab-hv has already dropped it — unplugged, or never there.
            Outcome::Error {
                code: ErrorCode::DeviceNotFound,
                ..
            } => return Ok(()),
            other => refused("device_del", other).map(drop)?,
        }
        tokio::time::timeout(wait, gone.wait_for(|ids| ids.contains(id)))
            .await
            .map_err(|_| {
                anyhow!(
                    "vmlab-hv did not report `{id}` gone within {}s of `device_del`",
                    wait.as_secs()
                )
            })?
            .map_err(|_| anyhow!("vmlab-hv exited before reporting `{id}` gone"))?;
        Ok(())
    }
}

/// The **snapshots** capability as the protocol's commands. The hypervisor
/// knows which disks it snapshots and which carries the vmstate — the
/// description said (`vmstate: true`) — so the names the seam passes are the
/// ones it was launched with and need not travel.
struct HvSnapshots(Arc<Mutex<Client>>);

#[async_trait::async_trait]
impl Snapshots for HvSnapshots {
    /// vmlab-hv answers `snapshot_save` with `unsupported` for what it
    /// refuses before it stops the guest, and for a capture that failed that
    /// way and that it undid in full; a capture whose undo failed is
    /// `internal` (`vmlab-hv-vmm`'s `snapshot::save`).
    async fn save(&self, name: &str, _vmstate: &str, _devices: &[&str]) -> Result<()> {
        let command = Command::SnapshotSave {
            name: name.to_string(),
        };
        let what = command_name(&command);
        let outcome = send(&self.0, command).await?;
        let nothing_written = matches!(
            &outcome,
            Outcome::Error {
                code: ErrorCode::Unsupported,
                ..
            }
        );
        refused(&what, outcome).map(drop).map_err(|error| {
            if nothing_written {
                super::super::SaveRefused(format!("{error:#}")).into()
            } else {
                error
            }
        })
    }

    async fn load(&self, name: &str, _vmstate: &str, _devices: &[&str]) -> Result<()> {
        let command = Command::SnapshotLoad {
            name: name.to_string(),
        };
        let what = command_name(&command);
        let mut outcome = send(&self.0, command).await?;
        // The wire code also covers other incompatibilities. Only the text
        // of vmlab-hv's FormatError::DigestMismatch distinguishes this one.
        if let Outcome::Error {
            code: ErrorCode::SnapshotIncompatible,
            message,
        } = &mut outcome
            && message.starts_with("machine description digest ")
        {
            message.push_str(". ");
            message.push_str(DESCRIPTION_HINT);
        }
        refused(&what, outcome).map(drop)
    }

    async fn delete(&self, name: &str, _devices: &[&str]) -> Result<()> {
        let command = Command::SnapshotDelete {
            name: name.to_string(),
        };
        match send(&self.0, command).await? {
            Outcome::Error {
                code: ErrorCode::SnapshotNotFound,
                message,
            } => Err(crate::proto::CommandError::not_found(message).into()),
            outcome => refused("snapshot_delete", outcome).map(drop),
        }
    }
}

/// The hypervisor process, whose exit is only reported once its events have
/// been read: a guest that powers off sends `shutdown` and then exits, and
/// [`super::super::classify_exit`] asks [`Control::guest_shutdown`] the moment
/// the exit is seen — so the event has to have landed first.
pub(crate) struct HvProcess {
    pub(crate) proc: Arc<dyn Process>,
    pub(crate) drained: watch::Receiver<bool>,
}

/// How long an exited hypervisor's event stream gets to close behind it.
const DRAIN_PATIENCE: Duration = Duration::from_secs(2);

#[async_trait::async_trait]
impl Process for HvProcess {
    fn is_running(&self) -> bool {
        self.proc.is_running()
    }

    fn exit_status(&self) -> Option<String> {
        self.proc.exit_status()
    }

    async fn wait_exit(&self, timeout: Duration) -> Result<String> {
        let status = self.proc.wait_exit(timeout).await?;
        let mut drained = self.drained.clone();
        let _ = tokio::time::timeout(DRAIN_PATIENCE, drained.wait_for(|closed| *closed)).await;
        Ok(status)
    }

    async fn kill(&self) {
        self.proc.kill().await;
    }

    fn pid(&self) -> Option<u32> {
        self.proc.pid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use vmlab_hv_proto::control::ErrorCode;
    use vmlab_hv_proto::server::Server;

    /// A fake vmlab-hv control socket: every command it receives, and a
    /// handle to broadcast events with.
    struct FakeHv {
        _dir: tempfile::TempDir,
        socket: PathBuf,
        seen: mpsc::Receiver<Command>,
        events: Box<dyn Fn(Event) + Send>,
    }

    fn fake_hv(
        capabilities: Vec<Capability>,
        answer: impl Fn(&Command) -> Outcome + Send + 'static,
    ) -> FakeHv {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control.sock");
        let (tx, seen) = mpsc::channel();
        let server = Server::new("fake-hv 0.0.0", capabilities, move |command: Command| {
            let outcome = answer(&command);
            let _ = tx.send(command);
            outcome
        });
        let broadcaster = server.clone();
        let listener = UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || server.serve(listener));
        FakeHv {
            _dir: dir,
            socket,
            seen,
            events: Box::new(move |e| broadcaster.broadcast(e)),
        }
    }

    fn ok(_: &Command) -> Outcome {
        Outcome::Ok { status: None }
    }

    #[tokio::test]
    async fn balloon_commands_require_the_capability_and_read_the_latest_sample() {
        let absent = fake_hv(vec![], ok);
        let control = HvControl::connect(&absent.socket).await.unwrap();
        assert!(control.balloon().is_none());
        let hv = fake_hv(vec![Capability::Balloon], |cmd| match cmd {
            Command::SetBalloonTarget { target_mib: 512 } => ok(cmd),
            Command::BalloonStats => Outcome::BalloonStats {
                target_mib: 512,
                actual_bytes: 768 << 20,
                released_bytes: 4096,
                stats: vec![(4, 123)],
            },
            _ => Outcome::Error {
                code: ErrorCode::InvalidArgument,
                message: "bad target".into(),
            },
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let device = control.balloon().unwrap();
        device.set_target(512).await.unwrap();
        let sample = device.stats().await.unwrap();
        assert_eq!(sample.target_mib, 512);
        assert_eq!(sample.actual_bytes, 768 << 20);
        assert_eq!(sample.released_bytes, 4096);
        assert_eq!(sample.stats, [(4, 123)]);
        assert!(device.set_target(9999).await.is_err());
    }

    #[tokio::test]
    async fn tap_attachment_transfers_owned_descriptors_in_pair_order() {
        use std::os::unix::net::UnixDatagram;
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, seen) = mpsc::channel();
        let server = Server::with_fds("fake-hv", vec![Capability::NetFds], move |command, fds| {
            let mut markers = Vec::new();
            for fd in fds {
                let mut marker = [0; 4];
                let count = rustix::io::read(&fd, &mut marker).unwrap();
                markers.push(marker[..count].to_vec());
            }
            tx.send((command, markers)).unwrap();
            Outcome::Ok { status: None }
        });
        std::thread::spawn(move || server.serve(listener));
        let mut fds = Vec::new();
        let mut peers = Vec::new();
        for marker in [b"tap0", b"tap1", b"vho0", b"vho1"] {
            let (fd, peer) = UnixDatagram::pair().unwrap();
            peer.send(marker).unwrap();
            fds.push(fd.into());
            peers.push(peer);
        }
        let control = HvControl::connect(&socket).await.unwrap();
        control
            .attach_net(super::super::NetAttachment {
                mac: "52:54:00:00:00:01".into(),
                queue_pairs: 2,
                vhost: true,
                fds,
            })
            .await
            .unwrap();
        let (command, markers) = seen.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            command,
            Command::NetAttach {
                mac: "52:54:00:00:00:01".into(),
                queue_pairs: 2,
                vhost: true
            }
        );
        assert_eq!(
            markers,
            [
                b"tap0".to_vec(),
                b"tap1".to_vec(),
                b"vho0".to_vec(),
                b"vho1".to_vec()
            ]
        );
        for peer in peers {
            assert!(
                peer_closed_within(&peer, Duration::from_secs(10)).await,
                "a descriptor the attach handed over is still open"
            );
        }
    }

    /// Whether every other copy of `peer`'s other end has closed within
    /// `bound`, which is when a send fails. Not at once in the test binary: a
    /// test on another thread that spawns a process forks a child holding a
    /// copy of every descriptor until it execs (`O_CLOEXEC` closes them only
    /// at the exec), and on a loaded host that can take a while (VML-34).
    async fn peer_closed_within(peer: &std::os::unix::net::UnixDatagram, bound: Duration) -> bool {
        peer.set_nonblocking(true).unwrap();
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            match peer.send(b"closed") {
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return true,
                _ if tokio::time::Instant::now() >= deadline => return false,
                _ => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    }

    #[tokio::test]
    async fn tap_attachment_requires_the_advertised_capability() {
        let hv = fake_hv(vec![], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let (fd, peer) = std::os::unix::net::UnixDatagram::pair().unwrap();
        let error = control
            .attach_net(super::super::NetAttachment {
                mac: "52:54:00:00:00:01".into(),
                queue_pairs: 1,
                vhost: false,
                fds: vec![fd.into()],
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("net_fds"));
        assert!(
            peer_closed_within(&peer, Duration::from_secs(10)).await,
            "a descriptor rejected without net_fds is still open"
        );
        assert!(hv.seen.try_recv().is_err());
    }

    #[tokio::test]
    async fn debug_feature_is_optional_and_preserves_typed_errors() {
        use vmlab_hv_proto::debug::{DebugRequest, DebugResponse};
        let unavailable = fake_hv(vec![], ok);
        let control = HvControl::connect(&unavailable.socket).await.unwrap();
        assert!(control.debugger().is_none());
        let available = fake_hv(vec![Capability::Debug], |command| match command {
            Command::Debug {
                request: DebugRequest::Pause,
            } => Outcome::Debug {
                response: DebugResponse::Done,
            },
            _ => Outcome::Error {
                code: ErrorCode::InvalidArgument,
                message: "invalid debugger argument".into(),
            },
        });
        let control = HvControl::connect(&available.socket).await.unwrap();
        let debugger = control.debugger().unwrap();
        assert_eq!(
            debugger.request(DebugRequest::Pause).await.unwrap(),
            DebugResponse::Done
        );
        let error = debugger
            .request(DebugRequest::ReadRegisters { vcpu: 255 })
            .await
            .unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<crate::proto::CommandError>()
                .unwrap()
                .code,
            crate::proto::ErrorCode::InvalidArgument
        );
        assert!(matches!(
            available.seen.try_iter().collect::<Vec<_>>().as_slice(),
            [Command::Debug { .. }, Command::Debug { .. }]
        ));
    }

    #[tokio::test]
    async fn a_debug_outcome_cannot_acknowledge_a_lifecycle_command() {
        let hv = fake_hv(vec![], |_| Outcome::Debug {
            response: vmlab_hv_proto::debug::DebugResponse::Done,
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let error = control.resume().await.unwrap_err().to_string();
        assert!(
            error.contains("unexpected debugger reply to `resume`"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn diagnostics_in_the_handshake_preserves_lifecycle_capabilities() {
        let hv = fake_hv(vec![Capability::Diagnostics, Capability::Snapshots], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        assert!(control.capabilities.contains(&Capability::Diagnostics));
        assert!(control.snapshots().is_some());
        control.resume().await.unwrap();
        assert_eq!(
            hv.seen.try_iter().collect::<Vec<_>>(),
            vec![Command::Resume]
        );
    }

    #[tokio::test]
    async fn unknown_capabilities_and_events_do_not_change_state_or_end_the_stream() {
        let hv = fake_hv(
            vec![
                Capability::Unknown("future_capability".into()),
                Capability::Snapshots,
            ],
            ok,
        );
        let control = HvControl::connect(&hv.socket).await.unwrap();
        assert_eq!(control.capabilities, vec![Capability::Snapshots]);
        assert!(control.snapshots().is_some());
        assert!(control.frames().is_none() && control.input().is_none());
        assert!(control.hotplug().is_none());
        control.pause().await.unwrap();
        (hv.events)(Event::Unknown {
            name: "future_event".into(),
        });
        (hv.events)(Event::DebugStopped {
            stop: vmlab_hv_proto::debug::DebugStop {
                sequence: 1,
                vcpu: 0,
                pc: 0xfff0,
                reason: vmlab_hv_proto::debug::StopReason::Pause,
            },
        });
        (hv.events)(Event::Reset);
        eventually("reset after unknown event", || {
            *control.resets.borrow() == 1
        })
        .await;
        assert!(!control.guest_shutdown());
        assert!(!*control.asleep.borrow());
        assert!(!*control.events_closed.borrow());
        control.resume().await.unwrap();
    }

    #[tokio::test]
    async fn an_unknown_error_code_is_reported_as_a_generic_refusal() {
        let hv = fake_hv(vec![], |_| Outcome::Error {
            code: ErrorCode::Unknown("future_error".into()),
            message: "operation refused".into(),
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let err = format!("{:#}", control.resume().await.unwrap_err());
        assert!(err.contains("`resume`"), "{err}");
        assert!(err.contains("future_error"), "{err}");
        assert!(err.contains("operation refused"), "{err}");
    }

    #[tokio::test]
    async fn the_lifecycle_commands_reach_the_hypervisor() {
        let hv = fake_hv(vec![], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        control.resume().await.unwrap();
        control.pause().await.unwrap();
        control.powerdown().await.unwrap();
        control.quit().await.unwrap();
        let seen: Vec<_> = hv.seen.try_iter().collect();
        assert_eq!(
            seen,
            vec![
                Command::Resume,
                Command::Pause,
                Command::Powerdown,
                Command::Quit
            ]
        );
    }

    #[tokio::test]
    async fn a_refusal_names_the_command_and_the_code() {
        let hv = fake_hv(vec![], |_| Outcome::Error {
            code: ErrorCode::InvalidState,
            message: "machine is not paused".into(),
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let err = format!("{:#}", control.resume().await.unwrap_err());
        assert!(err.contains("`resume`"), "{err}");
        assert!(err.contains("machine is not paused"), "{err}");
        assert!(err.contains("invalid_state"), "{err}");
    }

    async fn incompatible_load(message: &'static str) -> String {
        let hv = fake_hv(vec![Capability::Snapshots], move |_| Outcome::Error {
            code: ErrorCode::SnapshotIncompatible,
            message: message.into(),
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let snaps = control.snapshots().unwrap();
        let err = snaps.load("s", "disk0", &["disk0"]).await.unwrap_err();
        err.to_string()
    }

    #[tokio::test]
    async fn restore_digest_mismatch_shows_the_list_hint() {
        let reason = "machine description digest ab does not match this machine (cd)";
        let err = incompatible_load(reason).await;
        assert!(err.contains(reason), "{err}");
        assert!(err.contains("snapshot_incompatible"), "{err}");
        assert!(err.contains(DESCRIPTION_HINT), "{err}");
        assert!(err.contains("fastpath = \"off\""), "{err}");
        assert!(err.contains("all labs in your account"), "{err}");
    }

    #[tokio::test]
    async fn restore_keeps_other_incompatibilities_unchanged() {
        let reason = "snapshot TSC frequency 100 kHz differs from destination 200 kHz";
        assert_eq!(
            incompatible_load(reason).await,
            format!("vmlab-hv refused `snapshot_load`: {reason} (snapshot_incompatible)")
        );
    }

    /// The capability is the handshake's word, not an assumption.
    #[tokio::test]
    async fn snapshots_are_offered_only_when_advertised() {
        let without = fake_hv(vec![], ok);
        let control = HvControl::connect(&without.socket).await.unwrap();
        assert!(control.snapshots().is_none());
        assert!(control.input().is_none() && control.frames().is_none());
        assert!(control.hotplug().is_none() && control.media().is_none());

        let with = fake_hv(vec![Capability::Snapshots], |c| match c {
            Command::SnapshotLoad { name } if name == "gone" => Outcome::Error {
                code: ErrorCode::SnapshotNotFound,
                message: "no snapshot `gone`".into(),
            },
            _ => Outcome::Ok { status: None },
        });
        let control = HvControl::connect(&with.socket).await.unwrap();
        let snaps = control.snapshots().expect("advertised");
        snaps.save("s1", "scratch", &["scratch"]).await.unwrap();
        snaps.load("s1", "scratch", &["scratch"]).await.unwrap();
        snaps.delete("s1", &["scratch"]).await.unwrap();
        let err = format!(
            "{:#}",
            snaps
                .load("gone", "scratch", &["scratch"])
                .await
                .unwrap_err()
        );
        assert!(err.contains("snapshot_not_found"), "{err}");
        let seen: Vec<_> = with.seen.try_iter().collect();
        assert_eq!(
            seen,
            vec![
                Command::SnapshotSave { name: "s1".into() },
                Command::SnapshotLoad { name: "s1".into() },
                Command::SnapshotDelete { name: "s1".into() },
                Command::SnapshotLoad {
                    name: "gone".into()
                },
            ]
        );
    }

    async fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
        for _ in 0..200 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what} never happened");
    }

    /// Only the guest's own shutdown counts: a host-requested one is the
    /// stop ladder's, and `classify_exit` must not read it as the guest's.
    #[tokio::test]
    async fn a_guest_shutdown_event_sets_the_flag_and_a_host_one_does_not() {
        let hv = fake_hv(vec![], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        // A request round-trip first, so both connections are registered
        // for broadcasts.
        control.pause().await.unwrap();
        (hv.events)(Event::Shutdown {
            reason: ShutdownReason::HostRequest,
        });
        (hv.events)(Event::Stopped);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!control.guest_shutdown());
        (hv.events)(Event::Shutdown {
            reason: ShutdownReason::GuestShutdown,
        });
        eventually("guest shutdown flag", || control.guest_shutdown()).await;
    }

    #[tokio::test]
    async fn suspend_and_wakeup_drive_the_sleep_watch() {
        let hv = fake_hv(vec![], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        control.pause().await.unwrap();
        let mut asleep = control.sleep_watch().expect("a watch");
        assert!(!*asleep.borrow());
        (hv.events)(Event::Suspend);
        tokio::time::timeout(Duration::from_secs(5), asleep.wait_for(|a| *a))
            .await
            .unwrap()
            .unwrap();
        (hv.events)(Event::Wakeup);
        tokio::time::timeout(Duration::from_secs(5), asleep.wait_for(|a| !*a))
            .await
            .unwrap()
            .unwrap();
        // A reset leaves the guest running whatever state it was in.
        (hv.events)(Event::Suspend);
        tokio::time::timeout(Duration::from_secs(5), asleep.wait_for(|a| *a))
            .await
            .unwrap()
            .unwrap();
        (hv.events)(Event::Reset);
        tokio::time::timeout(Duration::from_secs(5), asleep.wait_for(|a| !*a))
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_socket_with_nobody_listening_does_not_connect() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            HvControl::connect(&dir.path().join("control.sock"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn failed_press_does_not_join_the_next_button_mask() {
        let display = crate::hvdisplay::fake::spawn(8, 4);
        let input = HvDisplay::new(display.path.clone());
        display.vanish();
        assert!(input.button("left", true).await.is_err());
        display.reappear();
        input.button("right", true).await.unwrap();
        eventually("right press", || !display.inputs.lock().unwrap().is_empty()).await;
        assert_eq!(
            *display.inputs.lock().unwrap(),
            [vmlab_hv_display::Message::Buttons { mask: 4 }]
        );
    }

    #[tokio::test]
    async fn dropping_a_chord_still_releases_the_key() {
        let display = crate::hvdisplay::fake::spawn(8, 4);
        let input = HvDisplay::new(display.path.clone());
        tokio::select! {
            biased;
            _ = input.send_keys(&["shift"]) => panic!("chord completed before cancellation"),
            _ = std::future::ready(()) => {}
        }
        eventually("key release", || display.inputs.lock().unwrap().len() >= 2).await;
        assert_eq!(
            *display.inputs.lock().unwrap(),
            [true, false].map(|down| vmlab_hv_display::Message::Key {
                qcode: "shift".into(),
                down,
            })
        );
    }

    /// Frames and input ride the display socket, where the handshake
    /// advertises them and the machine has one.
    #[tokio::test]
    async fn frames_and_input_ride_the_display_socket() {
        use vmlab_hv_display::Message;
        let display = crate::hvdisplay::fake::spawn(8, 4);
        let hv = fake_hv(vec![Capability::Display, Capability::Input], ok);

        // Advertised, but no display: nothing to offer.
        let bare = HvControl::connect(&hv.socket).await.unwrap();
        assert!(bare.frames().is_none() && bare.input().is_none());

        let mut control = HvControl::connect(&hv.socket).await.unwrap();
        control.set_display(display.path.clone());
        let img = control
            .frames()
            .expect("advertised")
            .capture()
            .await
            .unwrap();
        assert_eq!((img.width(), img.height()), (8, 4));
        assert_eq!(img.get_pixel(3, 2).0, [3, 2, 3 ^ 2]);

        let input = control.input().expect("advertised");
        input.send_keys(&["ctrl", "alt", "delete"]).await.unwrap();
        display.show(16, 9, crate::hvdisplay::fake::pattern(16, 9), vec![]);
        display.placeholder();
        input.pointer_to(4, 2).await.unwrap();
        // The server's input queue merges a pointer move into one the guest
        // has not taken yet, so let the first reach the sink before the next.
        eventually("the first pointer move", || {
            display.inputs.lock().unwrap().len() >= 7
        })
        .await;
        // A match from the earlier capture retains its centre after resize.
        input
            .pointer_in_frame(4, 2, img.width(), img.height())
            .await
            .unwrap();
        input.button("left", true).await.unwrap();
        input.button("right", true).await.unwrap();
        input.button("left", false).await.unwrap();
        let key = |q: &str, down| Message::Key {
            qcode: q.into(),
            down,
        };
        let want = vec![
            key("ctrl", true),
            key("alt", true),
            key("delete", true),
            key("delete", false),
            key("alt", false),
            key("ctrl", false),
            Message::PointerAbs {
                x: 4,
                y: 2,
                width: 16,
                height: 9,
            },
            Message::PointerAbs {
                x: 4,
                y: 2,
                width: 8,
                height: 4,
            },
            Message::Buttons { mask: 1 },
            Message::Buttons { mask: 5 },
            Message::Buttons { mask: 4 },
        ];
        eventually("every input", || {
            display.inputs.lock().unwrap().len() >= want.len()
        })
        .await;
        assert_eq!(*display.inputs.lock().unwrap(), want);

        // Not advertised: not offered, display or none.
        let without = fake_hv(vec![], ok);
        let mut control = HvControl::connect(&without.socket).await.unwrap();
        control.set_display(display.path.clone());
        assert!(control.frames().is_none() && control.input().is_none());
    }

    /// The install CD-ROM's eject is `eject_media` on `cd0`, offered only
    /// when the handshake advertises `media`, and a refusal names the
    /// command and its code.
    #[tokio::test]
    async fn the_install_cdrom_eject_rides_eject_media() {
        let hv = fake_hv(vec![Capability::Media], |c| match c {
            Command::EjectMedia { id } if id == "cd0" => Outcome::Ok { status: None },
            _ => Outcome::Error {
                code: ErrorCode::DeviceNotFound,
                message: "no CD-ROM with that id".into(),
            },
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let media = control.media().expect("advertised");
        media.eject_install_cdrom().await.unwrap();
        assert_eq!(
            hv.seen.recv_timeout(Duration::from_secs(5)).unwrap(),
            Command::EjectMedia { id: "cd0".into() }
        );

        let refusing = fake_hv(vec![Capability::Media], |_| Outcome::Error {
            code: ErrorCode::DeviceNotFound,
            message: "no CD-ROM with id \"cd0\"".into(),
        });
        let control = HvControl::connect(&refusing.socket).await.unwrap();
        let err = format!(
            "{:#}",
            control
                .media()
                .unwrap()
                .eject_install_cdrom()
                .await
                .unwrap_err()
        );
        assert!(err.contains("eject_media"), "{err}");
        assert!(err.contains("device_not_found"), "{err}");
    }

    #[tokio::test]
    async fn powerdown_does_not_wait_for_host_usb_release() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let entered = started.clone();
        let (release, blocked) = mpsc::channel();
        let blocked = Mutex::new(blocked);
        let server =
            Server::with_hotplug("fake-hv", vec![Capability::Hotplug], move |command, _| {
                match command {
                    Command::DeviceDel { .. } => {
                        entered.notify_one();
                        blocked.lock().unwrap().recv().unwrap();
                        Outcome::Error {
                            code: ErrorCode::DeviceNotFound,
                            message: "already gone".into(),
                        }
                    }
                    Command::Powerdown => Outcome::Ok { status: None },
                    other => panic!("unexpected {other:?}"),
                }
            });
        std::thread::spawn(move || server.serve(listener));
        let control = HvControl::connect(&socket).await.unwrap();
        let usb = control.hotplug().unwrap();
        let bound = Duration::from_secs(5);
        let detach = tokio::spawn(async move { usb.detach("usbhost-1", bound).await });
        tokio::time::timeout(bound, started.notified())
            .await
            .unwrap();
        let result = tokio::time::timeout(bound, control.powerdown()).await;
        release.send(()).unwrap();
        detach.await.unwrap().unwrap();
        result.expect("powerdown blocked behind USB").unwrap();
    }

    /// USB passthrough (phase 2f): an attach plan is `device_add` field for
    /// field, a detach is `device_del` that returns once `device_deleted`
    /// names the device — not on another device's — and a device vmlab-hv
    /// no longer has is already detached.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usb_attach_and_detach_ride_device_add_and_device_deleted() {
        let hv = fake_hv(vec![Capability::Hotplug], |c| match c {
            Command::DeviceDel { id } if id == "usbhost-gone" => Outcome::Error {
                code: ErrorCode::DeviceNotFound,
                message: "no device `usbhost-gone`".into(),
            },
            _ => Outcome::Ok { status: None },
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        let hotplug = control.hotplug().expect("advertised");
        let plan = crate::usb::AttachPlan {
            device: crate::usb::HostDevice {
                port: "3-1.2".into(),
                bus: 3,
                devnum: 5,
                vendor_id: "1234".into(),
                product_id: "5678".into(),
                manufacturer: None,
                product: None,
                serial: None,
                speed: "480".into(),
                class: 0,
                interfaces: Vec::new(),
            },
            args: serde_json::json!({
                "driver": "usb-host", "id": "usbhost-3-1.2", "bus": "usbx.0",
                "hostbus": 3, "hostaddr": 5, "hostport": "1.2",
            }),
        };
        // A spontaneous deletion survives until the next attach, even
        // when the watch obtains a fresh capability handle.
        let mut resets = control.reset_watch().unwrap();
        (hv.events)(Event::DeviceDeleted {
            id: plan.device.qdev_id(),
        });
        (hv.events)(Event::Reset);
        tokio::time::timeout(Duration::from_secs(5), resets.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(control.hotplug().unwrap().deleted(&plan.device.qdev_id()));
        hotplug.attach_usb(&plan).await.unwrap();
        assert!(!hotplug.deleted(&plan.device.qdev_id()));
        assert_eq!(
            hv.seen.recv_timeout(Duration::from_secs(5)).unwrap(),
            Command::DeviceAdd {
                id: "usbhost-3-1.2".into(),
                driver: "usb-host".into(),
                bus: Some("usbx.0".into()),
                hostbus: 3,
                hostaddr: 5,
                hostport: "1.2".into(),
            }
        );

        let detach = {
            let hotplug = hotplug.clone();
            tokio::spawn(async move {
                hotplug
                    .detach("usbhost-3-1.2", Duration::from_secs(5))
                    .await
            })
        };
        assert_eq!(
            hv.seen.recv_timeout(Duration::from_secs(5)).unwrap(),
            Command::DeviceDel {
                id: "usbhost-3-1.2".into()
            }
        );
        (hv.events)(Event::DeviceDeleted {
            id: "usbhost-other".into(),
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !detach.is_finished(),
            "another device's event is not this one"
        );
        (hv.events)(Event::DeviceDeleted {
            id: "usbhost-3-1.2".into(),
        });
        tokio::time::timeout(Duration::from_secs(5), detach)
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        hotplug
            .detach("usbhost-gone", Duration::from_secs(5))
            .await
            .unwrap();
        let err = hotplug
            .detach("usbhost-slow", Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("did not report"), "{err:#}");
    }

    #[tokio::test]
    async fn typec_adapter_commands_work_without_host_usb_hotplug() {
        let hv = fake_hv(vec![], |command| match command {
            Command::DeviceDel { id } if id == "typec1" => Outcome::Error {
                code: ErrorCode::DeviceNotFound,
                message: "no USB network adapter on typec1".into(),
            },
            _ => Outcome::Ok { status: None },
        });
        let control = HvControl::connect(&hv.socket).await.unwrap();
        assert!(control.hotplug().is_none());
        control.typec_plug(0, false).await.unwrap();
        assert_eq!(
            hv.seen.try_recv().unwrap(),
            Command::DeviceDel {
                id: "typec0".into()
            }
        );
        control.typec_plug(0, true).await.unwrap();
        assert_eq!(
            hv.seen.try_recv().unwrap(),
            Command::DeviceAdd {
                id: "typec0".into(),
                driver: "typec-adapter".into(),
                bus: None,
                hostbus: 0,
                hostaddr: 0,
                hostport: String::new(),
            }
        );
        let err = control.typec_plug(1, false).await.unwrap_err();
        assert!(err.to_string().contains("no USB network adapter on typec1"));
    }

    /// Each in-place `reset` grows the reset count by one, and neither ends
    /// the machine nor counts as the guest powering off.
    #[tokio::test]
    async fn a_reset_event_counts_an_in_place_reset() {
        let hv = fake_hv(vec![], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        control.pause().await.unwrap();
        let mut resets = control.reset_watch().expect("a watch");
        assert_eq!(*resets.borrow(), 0);
        (hv.events)(Event::Reset);
        tokio::time::timeout(Duration::from_secs(5), resets.wait_for(|n| *n == 1))
            .await
            .unwrap()
            .unwrap();
        (hv.events)(Event::Reset);
        tokio::time::timeout(Duration::from_secs(5), resets.wait_for(|n| *n == 2))
            .await
            .unwrap()
            .unwrap();
        assert!(!control.guest_shutdown());
    }

    /// A wake is vmlab-hv's `resume`, which takes a guest out of S3.
    #[tokio::test]
    async fn wakeup_is_a_resume() {
        let hv = fake_hv(vec![], ok);
        let control = HvControl::connect(&hv.socket).await.unwrap();
        control.wakeup().await.unwrap();
        assert_eq!(
            hv.seen.try_iter().collect::<Vec<_>>(),
            vec![Command::Resume]
        );
    }
}
