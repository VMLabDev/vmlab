//! Host USB passthrough, the lab daemon's half (PRD §5.2.1).
//!
//! A machine attaches, detaches and tracks its own devices
//! ([`Machine::usb_attach`](super::machine::Machine::usb_attach) and
//! friends); what lives here is what spans the lab: resolving a selector
//! against the host, asking who else holds a device, the `usb.*` events, and
//! the watch that notices a device unplugged from the host while a VM holds
//! it.
//!
//! When vmlab-hv detects a lost host device, it detaches it and emits
//! `device_deleted`. The daemon checks its own attachment records against
//! sysfs every two seconds while any device is attached. If a device is
//! missing or its number has changed, the daemon sends `device_del`.
//! The adapter treats `DeviceNotFound` as success if vmlab-hv already
//! removed the device. On success the daemon drops the record and emits
//! `usb.detached` with reason `unplugged`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde_json::json;

use super::lab::LabRuntime;
use crate::usb::{self, Attachment, HostDevice, Listed, Selector};

/// How often the unplug watch reads sysfs while anything is attached.
const WATCH_INTERVAL: Duration = Duration::from_secs(2);
/// How long the supervisor gets to say who holds what.
const HOLDERS_WAIT: Duration = Duration::from_secs(5);

/// The lab-wide state of USB passthrough.
pub struct UsbHost {
    /// Where the host's devices are listed — `/sys/bus/usb/devices`, or a
    /// fake tree under test.
    pub(super) sysfs: PathBuf,
    /// Where their nodes live — `/dev/bus/usb`.
    pub(super) dev: PathBuf,
    /// The host's mount table — `/proc/self/mountinfo`. An attach reads it
    /// to refuse a device whose filesystem the host has mounted.
    pub(super) mounts: PathBuf,
    /// Serialises attach, detach, restore release and unplug sweeps from
    /// target selection through event publication. Never wait for RPCs to
    /// the supervisor here, since it queries this lab too.
    op: tokio::sync::Mutex<()>,
    /// The unplug watch is running.
    watching: AtomicBool,
    /// Socket for other labs' holders. Absent in isolated tests.
    pub(super) supervisor: Option<PathBuf>,
    /// Reserve in this process's table rather than with `flock(2)`: the
    /// lab tests, which see a release at once (see [`Reservation`]).
    #[cfg(test)]
    in_process: bool,
}

impl Default for UsbHost {
    fn default() -> Self {
        UsbHost {
            sysfs: usb::SYSFS_ROOT.into(),
            dev: usb::DEV_ROOT.into(),
            mounts: usb::MOUNT_TABLE.into(),
            op: tokio::sync::Mutex::new(()),
            watching: AtomicBool::new(false),
            supervisor: Some(crate::paths::supervisor_socket()),
            #[cfg(test)]
            in_process: false,
        }
    }
}

impl UsbHost {
    #[cfg(test)]
    pub(super) fn fake(sysfs: PathBuf, dev: PathBuf) -> Self {
        UsbHost {
            sysfs,
            dev,
            // No test attaches a mounted disk through the daemon: the
            // refusal is proven in `usb/tests.rs`.
            mounts: "/dev/null".into(),
            supervisor: None,
            in_process: true,
            ..UsbHost::default()
        }
    }

    /// Reserve the device node `node` for one machine, shared across labs
    /// and selectors: a supervisor listing can miss a simultaneous attach in
    /// another daemon.
    fn reserve(&self, node: &Path, device: &HostDevice) -> Result<Reservation> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(node)
            .map_err(|e| anyhow!("opening {} for USB reservation: {e}", node.display()))?;
        #[cfg(test)]
        if self.in_process {
            return Reservation::in_process(file, node, device);
        }
        Reservation::lock(file, node, device)
    }

    fn scan(&self) -> Result<Vec<HostDevice>> {
        usb::scan(&self.sysfs).map_err(|e| anyhow!("reading {}: {e}", self.sysfs.display()))
    }
}

/// What keeps a host USB device to the one machine holding it: an open file
/// description of its node with `flock(2)` taken on it, kept with the
/// machine's tracking record and released when that record is dropped.
///
/// A process that forks while the lock is held shares the description, so
/// the lock outlives the drop until the child execs. In the daemon that is
/// a moment; in the test binary, whose other tests spawn children on other
/// threads, it made a re-attach right after a detach fail now and then
/// (#2670). The lab tests reserve in a table of this process instead, keyed
/// by the node path under each test's own directory, so a release is seen
/// at once and no test meets another's reservation.
pub struct Reservation {
    _file: std::fs::File,
    #[cfg(test)]
    _entry: Option<TableEntry>,
}

impl Reservation {
    fn lock(file: std::fs::File, node: &Path, device: &HostDevice) -> Result<Self> {
        match file.try_lock() {
            Ok(()) => Ok(Reservation {
                _file: file,
                #[cfg(test)]
                _entry: None,
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(held(device)),
            Err(e) => Err(anyhow!("reserving {}: {e}", node.display())),
        }
    }

    #[cfg(test)]
    fn in_process(file: std::fs::File, node: &Path, device: &HostDevice) -> Result<Self> {
        if !TABLE.lock().unwrap().insert(node.to_path_buf()) {
            return Err(held(device));
        }
        Ok(Reservation {
            _file: file,
            _entry: Some(TableEntry(node.to_path_buf())),
        })
    }

    /// A reservation of nothing, for tests that drive a machine directly.
    #[cfg(test)]
    pub(crate) fn unshared(file: std::fs::File) -> Self {
        Reservation {
            _file: file,
            _entry: None,
        }
    }
}

fn held(device: &HostDevice) -> anyhow::Error {
    anyhow!(
        "{} is already attached or being attached by another machine",
        device.describe()
    )
}

/// The nodes reserved in this process when [`UsbHost::in_process`] is set.
#[cfg(test)]
static TABLE: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

#[cfg(test)]
struct TableEntry(PathBuf);

#[cfg(test)]
impl Drop for TableEntry {
    fn drop(&mut self) {
        TABLE.lock().unwrap().remove(&self.0);
    }
}

fn attachment_event(a: &Attachment, reason: Option<&str>) -> serde_json::Value {
    let mut ev = json!({
        "vm": a.machine,
        "port": a.device.port,
        "id": a.device.id(),
        "product": a.device.product,
        "qdev_id": a.qdev_id,
    });
    if let Some(reason) = reason {
        ev["reason"] = json!(reason);
    }
    ev
}

impl LabRuntime {
    /// Read local holders last. The supervisor may have seen a device
    /// this lab has since released, or missed a new attachment.
    async fn usb_held(&self, others: Vec<Listed>) -> Vec<(String, String)> {
        let mut held = Vec::new();
        for m in self.machines() {
            for a in m.usb_attached().await {
                held.push((a.device.port, format!("{}/{}", self.name, a.machine)));
            }
        }
        for row in others {
            if let Some(holder) = row.attached_to
                && let Some((lab, _)) = holder.split_once('/')
                && lab != self.name
            {
                held.push((row.device.port, holder));
            }
        }
        held
    }

    async fn usb_supervisor_listing(&self) -> Vec<Listed> {
        let Some(socket) = &self.usb.supervisor else {
            return Vec::new();
        };
        let others = tokio::time::timeout(HOLDERS_WAIT, async {
            let client = crate::proto::client::SupClient::connect(socket)
                .await
                .ok()?;
            client.send(crate::proto::SupRequest::UsbList {}).await.ok()
        })
        .await
        .ok()
        .flatten();
        others
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// The host's devices, each with the machine holding it — what
    /// `lab.usb_devices()` returns to a script.
    pub async fn usb_devices(&self) -> Result<Vec<Listed>> {
        let host = self.usb.scan()?;
        let others = self.usb_supervisor_listing().await;
        Ok(usb::listing(host, &self.usb_held(others).await))
    }

    /// Attach the host device `selector` names to `machine` (§5.2.1).
    ///
    /// The refusals, in the order they are met: a container; a VM not
    /// running, or booted without `usb = true`; a selector naming no device,
    /// or several; a device another machine holds; a HID keyboard or mouse
    /// without `force`; a device with a filesystem the host has mounted
    /// without `force`; a device node this process cannot open.
    pub async fn usb_attach(
        self: &Arc<Self>,
        machine: &str,
        selector: &str,
        force: bool,
    ) -> Result<Attachment> {
        let m = self.machine(machine)?;
        m.usb_ready().await?;
        let sel = Selector::parse(selector).map_err(|e| anyhow!(e))?;
        let others = self.usb_supervisor_listing().await;
        let _op = self.usb.op.lock().await;
        let host = self.usb.scan()?;
        let held = self.usb_held(others).await;
        // An unreadable mount table refuses nothing: the lookup is a guard
        // for the host, and a host without /proc has no mounts to lose here.
        let mount_table = std::fs::read_to_string(&self.usb.mounts).unwrap_or_default();
        let plan = usb::plan_attach(
            &sel,
            &host,
            &held,
            force,
            &self.usb.dev,
            |dev| usb::host_mounts(&self.usb.sysfs, dev, &mount_table),
            usb::node_accessible,
        )
        .map_err(|e| anyhow!(e))?;
        // A supervisor listing can miss a simultaneous attach in another
        // daemon. Lock the node itself, shared across labs and selectors.
        // Keep this open file description with the VM's tracking record.
        let node = plan.device.node(&self.usb.dev);
        let reservation = self.usb.reserve(&node, &plan.device)?;
        let attachment = m.usb_attach(&plan, reservation).await?;
        self.events
            .emit("usb.attached", attachment_event(&attachment, None));
        self.usb_watch();
        Ok(attachment)
    }

    /// Detach what `selector` names from `machine`, or — `None` — every
    /// device it holds. Answers with what was detached.
    pub async fn usb_detach(
        &self,
        machine: &str,
        selector: Option<&str>,
    ) -> Result<Vec<Attachment>> {
        let m = self.machine(machine)?;
        let _op = self.usb.op.lock().await;
        let attached = m.usb_attached().await;
        let targets: Vec<Attachment> = match selector {
            None => attached,
            Some(s) => {
                let sel = Selector::parse(s).map_err(|e| anyhow!(e))?;
                vec![
                    usb::resolve_attached(&sel, machine, &attached)
                        .map_err(|e| anyhow!(e))?
                        .clone(),
                ]
            }
        };
        let mut done = Vec::new();
        for t in targets {
            let gone = m.usb_detach(&t.qdev_id).await?;
            self.events
                .emit("usb.detached", attachment_event(&gone, None));
            done.push(gone);
        }
        Ok(done)
    }

    /// What `machine` holds — or, `None`, every machine in the lab. A
    /// container holds nothing, so asking one is an empty answer rather
    /// than a refusal: the supervisor asks every machine of every lab.
    pub async fn usb_attached(&self, machine: Option<&str>) -> Result<Vec<Attachment>> {
        match machine {
            Some(name) => Ok(self.machine(name)?.usb_attached().await),
            None => {
                let mut all = Vec::new();
                for m in self.machines() {
                    all.extend(m.usb_attached().await);
                }
                Ok(all)
            }
        }
    }

    /// Drop every device `machine` holds before something rewinds or
    /// replaces its device state — an online restore, whose guest never
    /// saw them. A device that will not detach is said and left; the
    /// restore that follows is what the caller asked for.
    pub(super) async fn usb_release_for(&self, machine: &str, reason: &str) {
        let Ok(m) = self.machine(machine) else {
            return;
        };
        let _op = self.usb.op.lock().await;
        for a in m.usb_attached().await {
            match m.usb_detach(&a.qdev_id).await {
                Ok(gone) => self
                    .events
                    .emit("usb.detached", attachment_event(&gone, Some(reason))),
                Err(e) => tracing::warn!("{machine}: {e:#}"),
            }
        }
    }

    /// One pass of the unplug watch: drop every attachment whose device has
    /// left the host (or come back as a new plug-in). Answers whether
    /// anything is still attached.
    pub(super) async fn usb_sweep(&self) -> bool {
        let _op = self.usb.op.lock().await;
        // The VMM may have lost a device even if sysfs still lists the
        // same address. Its confirmation also stands if the scan fails.
        for m in self.machines() {
            for gone in m.usb_take_deleted().await {
                self.events
                    .emit("usb.detached", attachment_event(&gone, Some("unplugged")));
            }
        }
        let host = match self.usb.scan() {
            Ok(host) => host,
            Err(e) => {
                tracing::warn!("usb watch: {e:#}");
                return true;
            }
        };
        let mut remaining = false;
        for m in self.machines() {
            let attached = m.usb_attached().await;
            let departed: Vec<Attachment> = usb::departed(&attached, &host)
                .into_iter()
                .cloned()
                .collect();
            remaining |= attached.len() > departed.len();
            for a in departed {
                // A detach that failed may have left the hypervisor holding
                // the device, so the attachment stays tracked, nothing is
                // announced, and the next pass asks again.
                match m.usb_detach(&a.qdev_id).await {
                    Ok(gone) => self
                        .events
                        .emit("usb.detached", attachment_event(&gone, Some("unplugged"))),
                    Err(e) => {
                        remaining = true;
                        tracing::warn!("{}: removing unplugged {}: {e:#}", a.machine, a.qdev_id);
                    }
                }
            }
        }
        remaining
    }

    /// Start the unplug watch unless it runs. It ends itself once nothing is
    /// attached, so a lab that never attaches anything never reads sysfs.
    fn usb_watch(self: &Arc<Self>) {
        if self.usb.watching.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(WATCH_INTERVAL).await;
                let Some(lab) = me.upgrade() else { return };
                if lab.usb_sweep().await {
                    continue;
                }
                lab.usb.watching.store(false, Ordering::SeqCst);
                // An attach that landed between the sweep and the store saw
                // the watch running and did not start one: take it back.
                if lab.usb_attached(None).await.is_ok_and(|a| !a.is_empty())
                    && !lab.usb.watching.swap(true, Ordering::SeqCst)
                {
                    continue;
                }
                return;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device of the fake sysfs and a node for it under `dir`.
    fn device_and_node(dir: &Path) -> (HostDevice, PathBuf) {
        let sys = usb::tests::fake_sysfs();
        let device = usb::scan(sys.path())
            .unwrap()
            .into_iter()
            .find(|d| d.port == "1-9")
            .unwrap();
        let node = device.node(dir);
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, b"").unwrap();
        (device, node)
    }

    /// The production reservation: a second `flock(2)` on the node is
    /// refused while the first holds it, by the same words a lab says. Only
    /// the refusal is asserted; a release is the kernel's, seen at once only
    /// where no other thread forks (see [`Reservation`]).
    #[test]
    fn a_locked_node_refuses_a_second_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let (device, node) = device_and_node(dir.path());
        let host = UsbHost::default();
        let first = host.reserve(&node, &device).unwrap();
        let err = host.reserve(&node, &device).err().unwrap();
        assert!(err.to_string().contains("already attached"), "{err}");
        drop(first);
    }

    /// The tests' reservation: one holder per node, released by the drop,
    /// and a node under another directory is a node of its own.
    #[test]
    fn the_in_process_table_holds_until_the_drop_and_per_node() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let (device, node) = device_and_node(dir.path());
        let (_, other_node) = device_and_node(other.path());
        let host = UsbHost::fake(PathBuf::new(), dir.path().to_path_buf());
        let first = host.reserve(&node, &device).unwrap();
        let err = host.reserve(&node, &device).err().unwrap();
        assert!(err.to_string().contains("already attached"), "{err}");
        let elsewhere = host.reserve(&other_node, &device).unwrap();
        drop(first);
        let again = host.reserve(&node, &device).unwrap();
        drop((again, elsewhere));
    }
}
