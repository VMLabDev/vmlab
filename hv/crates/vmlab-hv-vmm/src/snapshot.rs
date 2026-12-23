//! Snapshot orchestration (D14, D31, D32): the machine state the hypervisor
//! saves beside a qcow2 internal snapshot, and the save/load/delete
//! operations behind the control commands.
//!
//! The vmstate stream itself lives in [`format`]. This module owns what a
//! built machine registers for snapshots: the writable disks (every one
//! takes the internal snapshot; the one marked `vmstate: true` carries RAM
//! and device state) and every device with guest-visible state, in machine
//! order.
//!
//! Save quiesces the machine, captures device sections (a vhost-user-fs
//! device quiesces its daemon in its own save), the in-kernel irqchip, PIT
//! and clock, the PCI root's BAR state, every vCPU, and then streams RAM
//! into the vmstate disk's vmstate area — run-length coded, so nothing
//! large is buffered on the host. Load first reads the snapshot's vmstate in
//! place and checks it whole (header, machine digest, sections, the RAM
//! layout and the framing of every RAM record), so a load that must refuse
//! does so before it writes the rollback checkpoint or switches a disk.
//! Then it reverts every writable disk, streams RAM back in bounded pieces,
//! restores kernel state, then devices, and leaves the machine in the run
//! state the snapshot recorded.

mod audit;
pub(crate) mod cpu;
pub mod format;
mod tsc;

use std::sync::Arc;
use std::time::Duration;

use kvm_bindings::{
    KVM_IRQCHIP_IOAPIC, KVM_IRQCHIP_PIC_MASTER, KVM_IRQCHIP_PIC_SLAVE, Msrs, kvm_clock_data,
    kvm_fpu, kvm_irqchip, kvm_lapic_state, kvm_mp_state, kvm_msr_entry, kvm_pit_state2, kvm_regs,
    kvm_sregs, kvm_vcpu_events,
};
use kvm_ioctls::VcpuFd;
use parking_lot::Mutex;
use serde::Serialize;
use serde::de::DeserializeOwned;
use vm_memory::{Bytes, GuestAddress, GuestMemoryBackend, GuestMemoryRegion};
use vmlab_disk::Error as DiskError;
use vmlab_hv_devices::{PciSnapshot, Snapshot};

use crate::snapshot::format::{FormatError, Input as _};
use crate::vm::VmHandle;

/// How long a snapshot waits for every vCPU to leave KVM_RUN.
const QUIESCE_TIMEOUT: Duration = Duration::from_secs(10);
const IRQ_WIRING: &str = "irq-wiring";

#[derive(serde::Serialize, serde::Deserialize)]
struct TscState {
    host_tsc: u64,
    /// `host_tsc` as KVM scaled it for the guest on the host of the snapshot,
    /// without the offset. Older snapshots lack it.
    #[serde(default)]
    scaled_tsc: Option<u64>,
    clock: u64,
    khz: u32,
    offsets: Vec<(u8, u64)>,
}

pub(super) fn tsc_offset(
    fd: &VcpuFd,
    value: &mut u64,
    write: bool,
) -> Result<(), kvm_ioctls::Error> {
    use std::os::fd::AsRawFd;
    let attr = kvm_bindings::kvm_device_attr {
        group: kvm_bindings::KVM_VCPU_TSC_CTRL,
        attr: u64::from(kvm_bindings::KVM_VCPU_TSC_OFFSET),
        addr: value as *mut u64 as u64,
        ..Default::default()
    };
    // Linux _IOW(KVMIO, 0xe1/e2, struct kvm_device_attr), 24-byte header.
    // kvm-ioctls does not wrap GET_DEVICE_ATTR on an x86 vCPU.
    let request = if write { 0x4018_aee1 } else { 0x4018_aee2 };
    // SAFETY: fd is live, attr points to value for the duration of the ioctl.
    if unsafe { libc::ioctl(fd.as_raw_fd(), request as libc::c_ulong, &attr) } < 0 {
        Err(kvm_ioctls::Error::last())
    } else {
        Ok(())
    }
}

/// The clock of a VM in ns, with the host TSC at the same instant.
#[derive(Clone, Copy)]
struct ClockPair {
    clock: u64,
    host_tsc: u64,
}

/// The pair as KVM reports it, which it does only under its master clock.
fn reported_pair(clock: &kvm_clock_data) -> Option<ClockPair> {
    (clock.flags & kvm_bindings::KVM_CLOCK_HOST_TSC != 0).then_some(ClockPair {
        clock: clock.clock,
        host_tsc: clock.host_tsc,
    })
}

/// The pair for a VM without the master clock: the host TSC read before and
/// after `KVM_GET_CLOCK`, from the shortest of a few tries. The error is under
/// the length of one ioctl and the same for every vCPU, so the differences
/// between the vCPUs stay exact. `None` when the host TSC is not stable. A
/// scratch VM answers that, because this VM can be without the master clock
/// for a reason of its own: unequal TSC offsets, or a guest on the first
/// version of the kvmclock MSRs (`pvclock_update_vm_gtod_copy`).
fn measured_pair(kvm: &crate::kvm::KvmVm) -> Result<Option<ClockPair>, kvm_ioctls::Error> {
    use crate::diagnostics::flight::ordered_tsc;
    if !crate::host::stable_tsc(&kvm.kvm) {
        return Ok(None);
    }
    let mut best: Option<(u64, ClockPair)> = None;
    for _ in 0..5 {
        let before = ordered_tsc();
        let clock = kvm.vm.get_clock()?.clock;
        let span = ordered_tsc().wrapping_sub(before);
        if best.is_none_or(|(shortest, _)| span < shortest) {
            let host_tsc = before.wrapping_add(span / 2);
            best = Some((span, ClockPair { clock, host_tsc }));
        }
    }
    Ok(best.map(|(_, pair)| pair))
}

/// The exact TSC offsets of the vCPUs, or `None` where KVM has no offset
/// interface or nothing relates the offsets to the clock: the load then
/// writes IA32_TSC. KVM reports no host TSC while the offsets differ between
/// the vCPUs, as after the load of a guest that moved one of them, so the
/// pair is measured there. Setting the offsets equal for the capture would
/// need `KVM_SET_CLOCK` as well, and that moves the clock of the guest.
fn save_tsc(
    kvm: &crate::kvm::KvmVm,
    vcpus: &[(u8, Arc<Mutex<VcpuFd>>)],
    clock: &kvm_clock_data,
) -> Result<Option<TscState>, kvm_ioctls::Error> {
    let mut khz = 0;
    let mut offsets = Vec::with_capacity(vcpus.len());
    for (id, fd) in vcpus {
        let fd = fd.lock();
        let mut offset = 0;
        match tsc_offset(&fd, &mut offset, false) {
            Ok(()) => offsets.push((*id, offset)),
            Err(error) if error.errno() == libc::ENXIO => return Ok(None),
            Err(error) => return Err(error),
        }
        khz = fd.get_tsc_khz()?;
    }
    let unequal = offsets.windows(2).any(|pair| pair[0].1 != pair[1].1);
    let pair = match reported_pair(clock) {
        None if unequal => measured_pair(kvm)?,
        reported => reported,
    };
    let (Some(pair), Some((_, first))) = (pair, vcpus.first()) else {
        return Ok(None);
    };
    let scaling = tsc::Scaling::of_vcpu(&kvm.kvm, &first.lock())?;
    Ok(scaling.map(|scaling| TscState {
        host_tsc: pair.host_tsc,
        scaled_tsc: Some(scaling.apply(pair.host_tsc)),
        clock: pair.clock,
        khz,
        offsets,
    }))
}

/// Why a snapshot operation failed, mapped onto control error codes.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Incompatible(String),
    #[error("{0}")]
    Internal(String),
}

impl SnapshotError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, SnapshotError::NotFound(_))
    }

    fn from_disk(op: &str, disk: &str, err: DiskError) -> Self {
        match err {
            DiskError::SnapshotNotFound(name) => {
                SnapshotError::NotFound(format!("disk `{disk}` has no snapshot {name:?}"))
            }
            DiskError::Unsupported(reason) => {
                SnapshotError::Unsupported(format!("disk `{disk}`: {reason}"))
            }
            other => SnapshotError::Internal(format!("{op} on disk `{disk}`: {other}")),
        }
    }

    fn from_format(err: FormatError) -> Self {
        Self::from(err)
    }
}

impl From<FormatError> for SnapshotError {
    fn from(err: FormatError) -> Self {
        match err {
            FormatError::VersionMismatch { .. } | FormatError::DigestMismatch { .. } => {
                SnapshotError::Incompatible(err.to_string())
            }
            FormatError::NotVmstate(msg) => SnapshotError::Incompatible(msg),
            FormatError::Corrupt(msg) => SnapshotError::Internal(msg),
        }
    }
}

/// One keyed section of the vmstate stream.
type Section = (String, Vec<u8>);

// ---- the registry ------------------------------------------------------

/// One disk of the machine, with the shared image handle. The block device
/// runs on the same handle (through [`crate::factory::SharedDisk`]), so
/// guest I/O and snapshot operations serialise on one open image.
#[cfg_attr(test, derive(Clone))]
pub struct DiskNode {
    pub id: String,
    pub writable: bool,
    /// The disk whose snapshot carries RAM and device state.
    pub vmstate: bool,
    pub image: crate::factory::SharedImage,
}

/// One snapshottable device, registered at build time.
#[cfg_attr(test, derive(Clone))]
pub enum DeviceNode {
    /// A single-section device: the UART.
    Plain(Arc<Mutex<dyn Snapshot>>),
    /// Storage that survives a reset and was absent from older snapshots.
    PersistentStorage(Arc<Mutex<dyn Snapshot>>),
    /// A device whose reset differs from restoring its initial snapshot.
    Resettable(Arc<Mutex<dyn ResetSnapshot>>),
    /// A device added after older snapshots were written.
    NewResettable(Arc<Mutex<dyn ResetSnapshot>>),
    /// A PCI function with layered state: the function (a virtio transport)
    /// is saved and restored before the device it wraps.
    Virtio(Arc<Mutex<dyn PciSnapshot>>),
}

pub trait ResetSnapshot: Snapshot + vmlab_hv_devices::Resettable {}
impl<T: Snapshot + vmlab_hv_devices::Resettable> ResetSnapshot for T {}

impl DeviceNode {
    /// The sections this node contributes, in save order: `(key, bytes)`.
    pub fn save(&self) -> Result<Vec<Section>, String> {
        match self {
            DeviceNode::Resettable(dev) | DeviceNode::NewResettable(dev) => {
                let dev = dev.lock();
                Ok(vec![(
                    dev.state_id(),
                    dev.save_state().map_err(|e| e.to_string())?,
                )])
            }
            DeviceNode::Plain(dev) | DeviceNode::PersistentStorage(dev) => {
                let dev = dev.lock();
                let state = dev
                    .save_state()
                    .map_err(|e| format!("{}: {e}", dev.state_id()))?;
                Ok(vec![(dev.state_id(), state)])
            }
            DeviceNode::Virtio(dev) => {
                let dev = dev.lock();
                let id = dev.snapshot_id();
                let function = dev
                    .save_function_state()
                    .map_err(|e| format!("virtio-pci/{id}: {e}"))?;
                let wrapped = dev
                    .save_wrapped_state()
                    .map_err(|e| format!("virtio-dev/{id}: {e}"))?;
                Ok(vec![
                    (format!("virtio-pci/{id}"), function),
                    (format!("virtio-dev/{id}"), wrapped),
                ])
            }
        }
    }

    /// Restore this node's sections from a saved map. Missing keys are an
    /// error for devices that were present when the snapshot was taken.
    pub fn restore(&self, sections: &SavedSections) -> Result<(), String> {
        match self {
            DeviceNode::NewResettable(dev) => {
                let mut dev = dev.lock();
                let key = dev.state_id();
                match sections.get(&key) {
                    Some(state) => dev.restore_state(state),
                    None => {
                        log::info!("snapshot lacks section {key}; resetting device");
                        dev.reset()
                    }
                }
                .map_err(|e| format!("{key}: {e}"))
            }
            DeviceNode::Resettable(dev) => {
                let mut dev = dev.lock();
                let key = dev.state_id();
                let state = sections
                    .get(&key)
                    .ok_or_else(|| format!("snapshot lacks section {key:?}"))?;
                dev.restore_state(state).map_err(|e| format!("{key}: {e}"))
            }
            DeviceNode::Plain(dev) | DeviceNode::PersistentStorage(dev) => {
                let mut dev = dev.lock();
                let key = dev.state_id();
                match sections.get(&key) {
                    Some(state) => dev.restore_state(state).map_err(|e| format!("{key}: {e}")),
                    None if matches!(self, DeviceNode::PersistentStorage(_)) => {
                        log::info!(
                            "snapshot lacks storage section {key}; keeping current contents"
                        );
                        Ok(())
                    }
                    None => Err(format!("snapshot lacks section {key:?}")),
                }
            }
            DeviceNode::Virtio(dev) => {
                let mut dev = dev.lock();
                let id = dev.snapshot_id();
                let function_key = format!("virtio-pci/{id}");
                let wrapped_key = format!("virtio-dev/{id}");
                let function = sections
                    .get(&function_key)
                    .ok_or_else(|| format!("snapshot lacks section {function_key:?}"))?;
                let wrapped = sections
                    .get(&wrapped_key)
                    .ok_or_else(|| format!("snapshot lacks section {wrapped_key:?}"))?;
                dev.restore_function_state(function)
                    .map_err(|e| format!("{function_key}: {e}"))?;
                dev.restore_wrapped_state(wrapped)
                    .map_err(|e| format!("{wrapped_key}: {e}"))
            }
        }
    }
}

/// Device sections of one snapshot, keyed as [`DeviceNode::save`] writes
/// them. Unknown keys are kept but ignored on restore (best effort within a
/// major version, D32).
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub struct SavedSections {
    map: std::collections::BTreeMap<String, Vec<u8>>,
}

impl SavedSections {
    pub(crate) fn get(&self, key: &str) -> Option<&[u8]> {
        self.map.get(key).map(|v| v.as_slice())
    }

    pub(crate) fn insert(&mut self, key: String, value: Vec<u8>) {
        self.map.insert(key, value);
    }
}

/// What a built machine registers for snapshot orchestration.
pub struct SnapshotRegistry {
    /// Digest of the serialised machine description; a restore of a
    /// different machine refuses (D32).
    pub digest: [u8; 32],
    pub disks: Vec<DiskNode>,
    pub nodes: Vec<DeviceNode>,
}

struct QuiescedDevices<'a>(&'a SnapshotRegistry);

impl<'a> QuiescedDevices<'a> {
    fn new(registry: &'a SnapshotRegistry) -> Self {
        for node in &registry.nodes {
            match node {
                DeviceNode::Plain(device) | DeviceNode::PersistentStorage(device) => {
                    device.lock().quiesce()
                }
                DeviceNode::Resettable(device) | DeviceNode::NewResettable(device) => {
                    device.lock().quiesce()
                }
                DeviceNode::Virtio(device) => device.lock().quiesce(),
            }
        }
        Self(registry)
    }
}

impl Drop for QuiescedDevices<'_> {
    fn drop(&mut self) {
        for node in &self.0.nodes {
            match node {
                DeviceNode::Plain(device) | DeviceNode::PersistentStorage(device) => {
                    device.lock().resume_snapshot()
                }
                DeviceNode::Resettable(device) | DeviceNode::NewResettable(device) => {
                    device.lock().resume_snapshot()
                }
                DeviceNode::Virtio(device) => device.lock().resume_snapshot(),
            }
        }
    }
}

/// The registry of a machine that can snapshot.
fn registry(handle: &VmHandle) -> Result<Arc<SnapshotRegistry>, SnapshotError> {
    handle
        .shared()
        .snapshot_registry()
        .ok_or_else(|| SnapshotError::Internal("machine has no snapshot registry".into()))
}

/// The one writable disk marked `vmstate: true`.
fn vmstate_disk(reg: &SnapshotRegistry) -> Result<&DiskNode, SnapshotError> {
    let marked: Vec<&DiskNode> = reg
        .disks
        .iter()
        .filter(|d| d.vmstate && d.writable)
        .collect();
    match marked.len() {
        1 => Ok(marked[0]),
        0 => Err(SnapshotError::Unsupported(
            "online snapshots need one writable disk marked vmstate: true; this machine has none"
                .into(),
        )),
        n => Err(SnapshotError::Unsupported(format!(
            "online snapshots need one writable disk marked vmstate: true; this machine has {n}"
        ))),
    }
}

fn writable_disks(reg: &SnapshotRegistry) -> impl Iterator<Item = &DiskNode> {
    reg.disks.iter().filter(|d| d.writable)
}

// The colon keeps this namespace outside the lab's snapshot name grammar.
// Older, unmarked checkpoint names could also be user snapshots.
const ROLLBACK_PREFIX: &str = "vmlab-hv-rollback-:";

/// Reclaim interrupted loads before the guest can write to its disks.
/// Each disk is independent because a process can die midway through capture
/// or deletion of the checkpoint.
pub(crate) fn remove_stale_checkpoints(disks: &[DiskNode]) -> Result<(), SnapshotError> {
    for disk in disks.iter().filter(|disk| disk.writable) {
        let mut image = disk.image.lock();
        let snapshots = image
            .snapshots()
            .map_err(|err| SnapshotError::from_disk("snapshots", &disk.id, err))?;
        for snapshot in snapshots {
            if snapshot.name.starts_with(ROLLBACK_PREFIX) {
                image
                    .snapshot_delete(&snapshot.name)
                    .map_err(|err| SnapshotError::from_disk("snapshot_delete", &disk.id, err))?;
            }
        }
    }
    Ok(())
}

// ---- save --------------------------------------------------------------

/// `snapshot_save {name}`: quiesce, capture, stream into the vmstate disk,
/// write the internal snapshot on every writable disk, and leave the machine
/// in the run state it had.
///
/// `Unsupported` says nothing of the snapshot is on any disk: every refusal
/// ahead of the stop is one, and a capture that fails that way was undone in
/// full (an undo that fails is `Internal`). vmlab keeps no pending entry for
/// it, so a new refusal that leaves something behind must not use it.
pub fn save(handle: &VmHandle, name: &str) -> Result<(), SnapshotError> {
    if name.starts_with(ROLLBACK_PREFIX) {
        return Err(SnapshotError::Unsupported(
            "snapshot name is reserved for internal rollback checkpoints".into(),
        ));
    }
    let _op = handle.shared().begin_snapshot();
    save_locked(handle, name)
}

/// [`save`] for a caller that holds the snapshot-op lock.
pub(crate) fn save_locked(handle: &VmHandle, name: &str) -> Result<(), SnapshotError> {
    let shared = handle.shared();
    if !shared.vfio.lock().is_empty() {
        return Err(SnapshotError::Unsupported(
            "online snapshots are unavailable with assigned VFIO devices".into(),
        ));
    }
    if let Some(xhci) = shared.xhci.lock().as_ref()
        && xhci.lock().has_host_devices()
    {
        return Err(SnapshotError::Unsupported(
            "online snapshots are refused while host USB devices are attached (D9): detach them              first"
                .into(),
        ));
    }
    if shared
        .vga
        .lock()
        .as_ref()
        .is_some_and(|vga| vga.accelerated())
    {
        return Err(SnapshotError::Unsupported(
            "online snapshots are unavailable with an accelerated GPU".into(),
        ));
    }
    // Refuse what cannot work before touching the run state.
    let reg = registry(handle)?;
    let vmstate_disk = vmstate_disk(&reg)?;
    if name.is_empty() || name.len() > 1023 {
        return Err(SnapshotError::Unsupported(
            "snapshot name must be 1..=1023 bytes".into(),
        ));
    }
    for disk in writable_disks(&reg) {
        let snapshots = disk
            .image
            .lock()
            .snapshots()
            .map_err(|e| SnapshotError::from_disk("snapshots", &disk.id, e))?;
        if snapshots.iter().any(|snapshot| snapshot.name == name) {
            return Err(SnapshotError::Unsupported(format!(
                "disk `{}`: snapshot {name:?} already exists",
                disk.id
            )));
        }
    }
    let was = shared
        .stop_for_snapshot(QUIESCE_TIMEOUT)
        .map_err(SnapshotError::Internal)?;

    let devices = QuiescedDevices::new(&reg);
    let captured = capture_and_write(shared, &reg, vmstate_disk, name, was);
    drop(devices);
    // The machine goes back to the run state it had, error or not.
    shared.finish_snapshot(run_code(was));
    captured
}

/// The section that records a guest reset waiting for the events thread.
const RESET_PENDING: &str = "reset-pending";
pub(crate) const LEGACY_RESET_CONTROL: &str = "legacy-reset-control";
const LEGACY_RESET_CONTROL_VERSION: u8 = 1;

fn decode_legacy_reset_control(state: Option<&[u8]>) -> Result<u8, SnapshotError> {
    match state {
        None => Ok(0),
        Some(&[LEGACY_RESET_CONTROL_VERSION, value]) if value & !0x0e == 0 => Ok(value),
        Some(_) => Err(SnapshotError::from_format(FormatError::Corrupt(
            "invalid legacy reset control state".into(),
        ))),
    }
}

/// The stopped part of a save: sections, RAM stream, disk snapshots.
fn capture_and_write(
    shared: &crate::vm::VmShared,
    reg: &SnapshotRegistry,
    vmstate_disk: &DiskNode,
    name: &str,
    was: vmlab_hv_proto::control::RunState,
) -> Result<(), SnapshotError> {
    let mut sections = Vec::new();
    // Devices first: their save quiesces any host-side worker (a
    // vhost-user-fs device stops its daemon here) before RAM is read.
    for node in &reg.nodes {
        sections.extend(node.save().map_err(SnapshotError::Internal)?);
    }
    match (shared.virt.get(), shared.riscv.get()) {
        // An emulated machine: its CPUs, GIC, timers and the devices that
        // are no PCI function (phase 3d, F6).
        (Some(virt), _) => {
            virt.save_sections(&mut sections)
                .map_err(SnapshotError::Internal)?;
            sections.push(("pci-root".into(), to_json(&shared.save_pci_bars())?));
        }
        // The riscv64 machine: its harts, the PLIC, the CLINT with the
        // clock, and its other devices (phase 3b, E3h).
        (None, Some(riscv)) => {
            riscv
                .save_sections(&mut sections)
                .map_err(SnapshotError::Internal)?;
            sections.push(("pci-root".into(), to_json(&shared.save_pci_bars())?));
        }
        (None, None) => save_kernel_state(shared, &mut sections)?,
    }
    // A guest reset the events thread has not run yet is machine state. The
    // vCPUs are parked on it and the chipset already latched the request, so
    // a snapshot without it restores a guest that waits for a reset forever.
    sections.push((RESET_PENDING.into(), to_json(&shared.reset_pending())?));
    if shared.virt.get().is_none()
        && shared.riscv.get().is_none()
        && let Some(pm) = shared
            .save_direct_kernel_pm()
            .map_err(SnapshotError::Internal)?
    {
        sections.push(pm);
    }
    if shared.virt.get().is_none()
        && shared.riscv.get().is_none()
        && let Some(value) = shared.legacy_reset_control()
    {
        sections.push((
            LEGACY_RESET_CONTROL.into(),
            vec![LEGACY_RESET_CONTROL_VERSION, value],
        ));
    }
    audit::write(shared, "save");
    let head = format::encode_header_sections(
        run_code(was),
        env!("CARGO_PKG_VERSION"),
        &reg.digest,
        &sections,
    );

    let ram = shared
        .ram()
        .ok_or_else(|| SnapshotError::Internal("machine has no RAM".into()))?;
    let mut active_vmstate = 0;
    let mut created = Vec::new();
    let result = (|| {
        // Stream into the vmstate area, RAM last and run-length coded.
        {
            let mut image = vmstate_disk.image.lock();
            let mut write = |bytes: &[u8]| -> Result<(), SnapshotError> {
                let offset = active_vmstate;
                // A failing write can still have mapped part of this range.
                active_vmstate += bytes.len() as u64;
                image
                    .write_vmstate(offset, bytes)
                    .map_err(|e| SnapshotError::from_disk("write_vmstate", &vmstate_disk.id, e))
            };
            write(&head)?;
            stream_ram_out(&ram, &mut write)?;
        }

        for disk in writable_disks(reg) {
            let size = if disk.vmstate { active_vmstate } else { 0 };
            disk.image
                .lock()
                .snapshot_create(name, size, 0)
                .map_err(|e| SnapshotError::from_disk("snapshot_create", &disk.id, e))?;
            created.push(disk);
            if disk.vmstate {
                active_vmstate = 0;
            }
        }
        Ok(())
    })();
    let Err(error) = result else {
        return Ok(());
    };

    let mut cleanup = Vec::new();
    for disk in created.into_iter().rev() {
        if let Err(err) = disk.image.lock().snapshot_delete(name) {
            cleanup.push(SnapshotError::from_disk("snapshot_delete", &disk.id, err).to_string());
        }
    }
    if active_vmstate != 0
        && let Err(err) = vmstate_disk.image.lock().discard_vmstate(active_vmstate)
    {
        cleanup
            .push(SnapshotError::from_disk("discard_vmstate", &vmstate_disk.id, err).to_string());
    }
    if cleanup.is_empty() {
        Err(error)
    } else {
        Err(SnapshotError::Internal(format!(
            "{error}; cleanup of snapshot {name:?} failed: {}",
            cleanup.join("; ")
        )))
    }
}

fn ram_regions(ram: &crate::memory::GuestRam) -> Vec<(u64, u64)> {
    ram.mem
        .iter()
        .map(|region| (region.start_addr().0, region.len()))
        .collect()
}

/// Walk guest RAM page by page, emitting run-length records.
fn stream_ram_out(
    ram: &crate::memory::GuestRam,
    write: &mut dyn FnMut(&[u8]) -> Result<(), SnapshotError>,
) -> Result<(), SnapshotError> {
    // Firmware adds writable PAM and SMRAM mappings after the boot layout
    // is built. Capture the complete memory view, not just initial RAM slots.
    let regions = ram_regions(ram);
    let mut region_header = Vec::new();
    format::push_u32(&mut region_header, regions.len() as u32);
    for &(base, len) in &regions {
        format::push_u64(&mut region_header, base);
        format::push_u64(&mut region_header, len);
    }
    write(&region_header)?;
    let mut enc = format::RamEncoder::new();
    let mut page = vec![0u8; format::PAGE_SIZE as usize];
    for (base, len) in &regions {
        let (base, len) = (*base, *len);
        if len % format::PAGE_SIZE != 0 {
            return Err(SnapshotError::Internal(format!(
                "RAM region {base:#x}+{len:#x} is not page aligned"
            )));
        }
        let mut chunk = Vec::new();
        let mut off = 0;
        while off < len {
            ram.mem
                .read_slice(&mut page, GuestAddress(base + off))
                .map_err(|e| SnapshotError::Internal(format!("reading guest page: {e}")))?;
            enc.page(&page, &mut chunk);
            if !chunk.is_empty() {
                write(&chunk)?;
                chunk.clear();
            }
            off += format::PAGE_SIZE;
        }
        enc.finish_region(&mut chunk);
        if !chunk.is_empty() {
            write(&chunk)?;
        }
    }
    Ok(())
}

/// Reject a changed TSC frequency before restoring guest state.
fn validate_cpu_frequencies(
    shared: &crate::vm::VmShared,
    sections: &SavedSections,
) -> Result<(), SnapshotError> {
    for (id, fd) in shared.vcpus.lock().iter() {
        let key = format!("vcpu{id}/tsc-khz");
        if let Some(bytes) = sections.get(&key) {
            let saved: u32 = from_json(bytes, &key)?;
            let current = fd
                .lock()
                .get_tsc_khz()
                .map_err(|e| SnapshotError::Internal(format!("KVM_GET_TSC_KHZ: {e}")))?;
            if saved != current {
                return Err(SnapshotError::Incompatible(format!(
                    "snapshot TSC frequency {saved} kHz differs from destination {current} kHz"
                )));
            }
        }
    }
    Ok(())
}

/// The in-kernel and per-vCPU state, as sections.
pub(crate) fn save_kernel_state(
    shared: &crate::vm::VmShared,
    sections: &mut Vec<Section>,
) -> Result<(), SnapshotError> {
    let vm = &shared.kvm.vm;
    let io = |e: kvm_ioctls::Error| SnapshotError::Internal(format!("KVM ioctl: {e}"));

    sections.push((
        "ignored-msrs".into(),
        to_json(&*shared.ignored_msrs.lock())?,
    ));
    if let Some(wiring) = shared.irq_wiring.get() {
        sections.push((IRQ_WIRING.into(), to_json(&wiring.save())?));
    }

    for (id, chip) in [
        ("pic-master", KVM_IRQCHIP_PIC_MASTER),
        ("pic-slave", KVM_IRQCHIP_PIC_SLAVE),
        ("ioapic", KVM_IRQCHIP_IOAPIC),
    ] {
        let mut irqchip = kvm_irqchip {
            chip_id: chip,
            ..Default::default()
        };
        vm.get_irqchip(&mut irqchip).map_err(io)?;
        sections.push((id.into(), to_json(&irqchip)?));
    }

    let pit: kvm_pit_state2 = vm.get_pit2().map_err(io)?;
    sections.push(("pit".into(), to_json(&pit)?));
    let clock: kvm_clock_data = vm.get_clock().map_err(io)?;
    sections.push(("kvmclock".into(), to_json(&clock)?));

    sections.push(("pci-root".into(), to_json(&shared.save_pci_bars())?));
    sections.push(("pending-smis".into(), to_json(&shared.save_pending_smis())?));

    let msr_indices = shared.kvm.kvm.get_msr_index_list().map_err(io)?;
    let vcpus = shared.vcpus.lock().clone();
    let tsc = save_tsc(&shared.kvm, &vcpus, &clock).map_err(io)?;
    for (id, fd) in &vcpus {
        let fd = fd.lock();
        let p = |s: &str| format!("vcpu{id}/{s}");
        sections.push((
            p("cpuid"),
            to_json(
                fd.get_cpuid2(kvm_bindings::KVM_MAX_CPUID_ENTRIES)
                    .map_err(io)?
                    .as_slice(),
            )?,
        ));
        sections.push((p("tsc-khz"), to_json(&fd.get_tsc_khz().map_err(io)?)?));
        sections.push((p("regs"), to_json(&fd.get_regs().map_err(io)?)?));
        sections.push((p("sregs"), to_json(&fd.get_sregs().map_err(io)?)?));
        sections.push((p("fpu"), encode_fpu(&fd.get_fpu().map_err(io)?)));
        if let Some(pdptrs) = cpu::save_pdptrs(&shared.kvm.kvm, &fd)? {
            sections.push((p("pdptrs"), to_json(&pdptrs)?));
        }
        let (xsave, xsave_extended) = cpu::save_xsave(vm, &fd)?;
        sections.push((p("xsave"), xsave));
        if !xsave_extended.is_empty() {
            sections.push((p("xsave-extended"), xsave_extended));
        }
        if let Some(nested) = cpu::save_nested(&shared.kvm.kvm, &fd)? {
            sections.push((p("nested"), nested));
        }
        sections.push((p("xcrs"), to_json(&fd.get_xcrs().map_err(io)?)?));
        sections.push((p("debugregs"), to_json(&fd.get_debug_regs().map_err(io)?)?));
        let hyperv = crate::hyperv::snapshot_msr_indices(&shared.kvm.kvm, &fd)
            .map_err(|e| SnapshotError::Internal(e.to_string()))?;
        let mut indices: Vec<_> = msr_indices
            .as_slice()
            .iter()
            .copied()
            .filter(|index| !(0x4000_0000..0x4000_0200).contains(index) || !hyperv.is_empty())
            .collect();
        indices.extend(hyperv.iter().copied());
        indices.sort_unstable();
        indices.dedup();
        sections.push((p("msrs"), encode_msrs(&fd, &indices, &hyperv)?));
        sections.push((p("lapic"), encode_lapic(&fd.get_lapic().map_err(io)?)));
        sections.push((p("events"), to_json(&fd.get_vcpu_events().map_err(io)?)?));
        sections.push((p("mp_state"), to_json(&fd.get_mp_state().map_err(io)?)?));
    }
    if let Some(tsc) = tsc {
        sections.push(("tsc-offsets".into(), to_json(&tsc)?));
    }
    Ok(())
}

// ---- load --------------------------------------------------------------

/// `snapshot_load {name}`: quiesce, validate the snapshot's vmstate in place
/// (major version, machine digest, sections, RAM layout and framing), write
/// the rollback checkpoint, revert every writable disk, stream RAM back,
/// restore kernel then devices, and leave the machine in the run state the
/// snapshot recorded.
pub fn load(handle: &VmHandle, name: &str) -> Result<(), SnapshotError> {
    let _op = handle.shared().begin_snapshot();
    load_locked(handle, name)
}

/// [`load`] for a caller that holds the snapshot-op lock.
pub(crate) fn load_locked(handle: &VmHandle, name: &str) -> Result<(), SnapshotError> {
    let shared = handle.shared();
    if !shared.vfio.lock().is_empty() {
        return Err(SnapshotError::Unsupported(
            "online snapshots are unavailable with assigned VFIO devices".into(),
        ));
    }
    if let Some(xhci) = shared.xhci.lock().as_ref()
        && xhci.lock().has_host_devices()
    {
        return Err(SnapshotError::Unsupported(
            "online snapshots are refused while host USB devices are attached (D9): detach them              first"
                .into(),
        ));
    }
    if shared
        .vga
        .lock()
        .as_ref()
        .is_some_and(|vga| vga.accelerated())
    {
        return Err(SnapshotError::Unsupported(
            "online snapshots are unavailable with an accelerated GPU".into(),
        ));
    }
    // Refuse what cannot work before touching the run state.
    let reg = registry(handle)?;
    let vmstate_disk = vmstate_disk(&reg)?;
    let checkpoint = load_checkpoint_name(&reg, name)?;
    let was = shared
        .stop_for_snapshot(QUIESCE_TIMEOUT)
        .map_err(SnapshotError::Internal)?;

    let devices = QuiescedDevices::new(&reg);
    let (run_code, restored) = match validate(shared, &reg, vmstate_disk, name) {
        // Nothing is written or switched yet: the machine goes back to the
        // run state it had.
        Err(error) => (run_code(was), Err(error)),
        Ok(state) => {
            restore_with_rollback(shared, &reg, vmstate_disk, name, state, &checkpoint, was)
        }
    };
    drop(devices);
    // Failed loads either restored the checkpoint or requested exit.
    shared.finish_snapshot(run_code);
    restored
}

fn snapshot_target<'a>(
    snapshots: &'a [vmlab_disk::SnapshotInfo],
    disk: &str,
    name: &str,
) -> Result<&'a vmlab_disk::SnapshotInfo, SnapshotError> {
    let mut matches = snapshots.iter().filter(|snapshot| snapshot.name == name);
    let target = matches.next().ok_or_else(|| {
        SnapshotError::NotFound(format!("disk `{disk}` has no snapshot {name:?}"))
    })?;
    if matches.next().is_some() {
        return Err(SnapshotError::Incompatible(format!(
            "ambiguous snapshot name {name:?} on disk `{disk}`"
        )));
    }
    Ok(target)
}

/// Check every disk before stopping the guest, and reserve a collision-free
/// name for a checkpoint made with the normal snapshot capture path.
fn load_checkpoint_name(reg: &SnapshotRegistry, name: &str) -> Result<String, SnapshotError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut names = std::collections::BTreeSet::new();
    for disk in writable_disks(reg) {
        let snapshots = disk
            .image
            .lock()
            .snapshots()
            .map_err(|e| SnapshotError::from_disk("snapshots", &disk.id, e))?;
        let target = snapshot_target(&snapshots, &disk.id, name)?;
        if disk.vmstate && target.vm_state_size == 0 {
            return Err(SnapshotError::Incompatible(format!(
                "snapshot {name:?} on disk `{}` carries no machine state (an offline snapshot)",
                disk.id
            )));
        }
        for snapshot in snapshots {
            names.insert(snapshot.name);
            names.insert(snapshot.id);
        }
    }
    loop {
        let checkpoint = format!(
            "{ROLLBACK_PREFIX}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        if !names.contains(&checkpoint) {
            return Ok(checkpoint);
        }
    }
}

fn delete_checkpoint(reg: &SnapshotRegistry, checkpoint: &str) -> Result<(), SnapshotError> {
    let mut errors = Vec::new();
    for disk in writable_disks(reg) {
        match disk.image.lock().snapshot_delete(checkpoint) {
            Ok(()) | Err(DiskError::SnapshotNotFound(_)) => {}
            Err(error) => errors.push(format!("disk `{}`: {error}", disk.id)),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(SnapshotError::Internal(format!(
            "deleting rollback checkpoint {checkpoint:?}: {}",
            errors.join("; ")
        )))
    }
}

fn restore_with_rollback(
    shared: &crate::vm::VmShared,
    reg: &SnapshotRegistry,
    vmstate_disk: &DiskNode,
    name: &str,
    state: ValidState,
    checkpoint: &str,
    was: vmlab_hv_proto::control::RunState,
) -> (u8, Result<(), SnapshotError>) {
    if let Err(error) = capture_and_write(shared, reg, vmstate_disk, checkpoint, was) {
        return (run_code(was), Err(error));
    }
    let restored = restore(shared, reg, vmstate_disk, name, state);
    if let Err(error) = &restored
        && let Err(rollback) = validate(shared, reg, vmstate_disk, checkpoint)
            .and_then(|state| restore(shared, reg, vmstate_disk, checkpoint, state))
    {
        let message = format!(
            "{error}; rollback failed: {rollback}; stopping VM, checkpoint {checkpoint:?} retained"
        );
        shared.request_exit(crate::vm::ExitReason::Error(message.clone()));
        return (run_code(was), Err(SnapshotError::Internal(message)));
    }
    let final_run_code = restored.as_ref().copied().unwrap_or_else(|_| run_code(was));
    let result = match (restored, delete_checkpoint(reg, checkpoint)) {
        (result, Ok(())) => result.map(|_| ()),
        (Ok(_), Err(cleanup)) => Err(SnapshotError::Internal(format!(
            "snapshot {name:?} loaded, but {cleanup}"
        ))),
        (Err(error), Err(cleanup)) => Err(SnapshotError::Internal(format!("{error}; {cleanup}"))),
    };
    (final_run_code, result)
}

/// Bytes of device and vCPU sections a vmstate stream may carry beside RAM.
/// The largest section today is a display's video memory.
const VMSTATE_SECTION_ALLOWANCE: u64 = 1 << 30;

/// The largest vmstate stream a machine with `ram_bytes` of RAM can have
/// saved: every page as data, the worst case of one 9-byte record header for
/// each page (18 bytes for a zero page and a data page in turn), and the
/// section allowance.
fn vmstate_size_limit(ram_bytes: u64) -> u64 {
    ram_bytes
        .saturating_add((ram_bytes / format::PAGE_SIZE).saturating_mul(9))
        .saturating_add(VMSTATE_SECTION_ALLOWANCE)
}

/// Refuse a vmstate size over what this machine can have saved.
/// `vmstate_size` is the snapshot table's word, so it bounds every read of
/// the stream and nothing is sized by it.
fn check_vmstate_size(name: &str, vmstate_size: u64, ram_bytes: u64) -> Result<(), SnapshotError> {
    let limit = vmstate_size_limit(ram_bytes);
    if vmstate_size > limit {
        return Err(SnapshotError::Incompatible(format!(
            "snapshot {name:?} records {vmstate_size} bytes of machine state, more than the \
             {limit} bytes this machine can have saved"
        )));
    }
    Ok(())
}

/// A snapshot's vmstate, checked whole before a load writes or switches
/// anything: what the switched disk is then read for, and the sections.
struct ValidState {
    header: format::Header,
    sections: SavedSections,
    legacy_reset_control: u8,
    regions: Vec<(u64, u64)>,
    /// The recorded size of the stream.
    size: u64,
    /// Where the RAM part of the stream starts.
    ram_offset: u64,
}

/// The vmstate a load reads, on the vmstate disk. Before the switch it is
/// the snapshot's, read in place; after it, the switched disk's own.
fn vmstate_stream<'a>(
    disk: &'a DiskNode,
    snapshot: Option<&'a str>,
    start: u64,
    len: u64,
) -> format::StreamReader<impl FnMut(u64, &mut [u8]) -> Result<(), SnapshotError> + 'a> {
    let read = move |offset: u64, buf: &mut [u8]| {
        let mut image = disk.image.lock();
        match snapshot {
            Some(name) => image
                .read_snapshot_vmstate(name, offset, buf)
                .map_err(|e| SnapshotError::from_disk("read_snapshot_vmstate", &disk.id, e)),
            None => image
                .read_vmstate(offset, buf)
                .map_err(|e| SnapshotError::from_disk("read_vmstate", &disk.id, e)),
        }
    };
    format::StreamReader::new(read, start, len)
}

/// Check snapshot `name`'s vmstate against this machine without applying
/// the snapshot: its size, the header and the machine digest, every
/// section, the TSC frequency, the RAM layout and the framing of every RAM
/// record to the end of the stream. The page data is not read.
fn validate(
    shared: &crate::vm::VmShared,
    reg: &SnapshotRegistry,
    vmstate_disk: &DiskNode,
    name: &str,
) -> Result<ValidState, SnapshotError> {
    let snapshots = vmstate_disk
        .image
        .lock()
        .snapshots()
        .map_err(|e| SnapshotError::from_disk("snapshots", &vmstate_disk.id, e))?;
    let size = snapshot_target(&snapshots, &vmstate_disk.id, name)?.vm_state_size;
    if size == 0 {
        return Err(SnapshotError::Incompatible(format!(
            "snapshot {name:?} on disk `{}` carries no machine state (an offline snapshot)",
            vmstate_disk.id
        )));
    }
    let ram = shared
        .ram()
        .ok_or_else(|| SnapshotError::Internal("machine has no RAM".into()))?;
    let ram_bytes: u64 = ram_regions(&ram).iter().map(|&(_, len)| len).sum();
    check_vmstate_size(name, size, ram_bytes)?;

    let mut reader = vmstate_stream(vmstate_disk, Some(name), 0, size);
    let header = format::read_header(&mut reader)?;
    check_digest(&header, reg)?;
    let mut sections = SavedSections::default();
    for _ in 0..header.section_count {
        let (id, body) = format::read_section(&mut reader)?;
        sections.insert(id, body);
    }
    validate_cpu_frequencies(shared, &sections)?;
    if let Some(mch) = shared.mch.lock().as_ref() {
        mch.lock()
            .validate_smram(&sections)
            .map_err(|e| SnapshotError::Incompatible(e.to_string()))?;
    }
    let legacy_reset_control = decode_legacy_reset_control(sections.get(LEGACY_RESET_CONTROL))?;

    // The region list and the complete stream, before memory is replaced.
    // Legacy snapshots contain only the original boot layout.
    let ram_offset = reader.position();
    let regions = format::validate_ram_regions(&mut reader)?;
    if reader.remaining() != 0 {
        return Err(SnapshotError::from_format(FormatError::Corrupt(
            "trailing bytes after RAM".into(),
        )));
    }
    let expected = ram_regions(&ram);
    if regions != expected && regions != ram.layout().regions {
        return Err(SnapshotError::Incompatible(format!(
            "snapshot RAM layout {regions:#x?} does not match this machine's {expected:#x?}"
        )));
    }
    Ok(ValidState {
        header,
        sections,
        legacy_reset_control,
        regions,
        size,
        ram_offset,
    })
}

/// A snapshot of another machine description refuses (D32).
fn check_digest(header: &format::Header, reg: &SnapshotRegistry) -> Result<(), SnapshotError> {
    if header.digest != reg.digest {
        return Err(SnapshotError::from_format(FormatError::DigestMismatch {
            saved: format::hex(&header.digest),
            current: format::hex(&reg.digest),
        }));
    }
    Ok(())
}

/// The stopped part of a load, after [`validate`]: revert the disks, stream
/// RAM back, restore everything. Returns the recorded run state on success.
fn restore(
    shared: &crate::vm::VmShared,
    reg: &SnapshotRegistry,
    vmstate_disk: &DiskNode,
    name: &str,
    state: ValidState,
) -> Result<u8, SnapshotError> {
    let ValidState {
        header,
        sections,
        legacy_reset_control,
        regions,
        size,
        ram_offset,
    } = state;
    // Revert every writable disk: switching the vmstate disk to its
    // snapshot is what makes the vmstate area readable through
    // `read_vmstate`. The applied info carries the recorded vmstate size,
    // which must be the one validated.
    for disk in writable_disks(reg) {
        let mut image = disk.image.lock();
        let info = image
            .snapshot_apply(name)
            .map_err(|e| SnapshotError::from_disk("snapshot_apply", &disk.id, e))?;
        if disk.vmstate && info.vm_state_size != size {
            return Err(SnapshotError::Internal(format!(
                "snapshot {name:?} on disk `{}` records {} bytes of machine state after the \
                 switch, {size} before it",
                disk.id, info.vm_state_size
            )));
        }
    }
    let ram = shared
        .ram()
        .ok_or_else(|| SnapshotError::Internal("machine has no RAM".into()))?;

    // Zero records are sparse in the stream. An in-place load drops every
    // page of the saved regions before it applies the data, so a page the
    // snapshot holds no data for reads zeros and costs the host nothing.
    for &(base, len) in &regions {
        crate::memory::drop_pages(&ram.mem, base, len)
            .map_err(|e| SnapshotError::Internal(format!("clearing restored RAM: {e}")))?;
    }

    // RAM streams from the switched disk in pieces of one data record at
    // most; nothing holds the whole stream.
    let mut reader = vmstate_stream(vmstate_disk, None, ram_offset, size);
    let streamed = format::decode_ram_regions(&mut reader, |base, run| {
        ram.mem
            .write_slice(run, GuestAddress(base))
            .map_err(|e| format!("writing guest page {base:#x}: {e}"))
    })?;
    if streamed != regions || reader.remaining() != 0 {
        return Err(SnapshotError::Internal(format!(
            "snapshot {name:?} streamed RAM that differs from what was validated"
        )));
    }

    if let Some(virt) = shared.virt.get() {
        virt.restore_sections(&sections)
            .map_err(SnapshotError::Internal)?;
        return restore_emulated(shared, reg, &sections, header.run_state);
    }
    if let Some(riscv) = shared.riscv.get() {
        riscv
            .restore_sections(&sections)
            .map_err(SnapshotError::Internal)?;
        return restore_emulated(shared, reg, &sections, header.run_state);
    }
    // Replacing RAM also replaces page tables. Removing the slots forces
    // KVM to invalidate translations even when the restored CR3 is unchanged.
    if let Some(a20) = &ram.a20 {
        a20.lock()
            .invalidate()
            .map_err(|e| SnapshotError::Internal(e.to_string()))?;
    } else {
        for slot in 0..ram.layout().regions.len() {
            let region = kvm_bindings::kvm_userspace_memory_region {
                slot: slot as u32,
                ..Default::default()
            };
            // SAFETY: all vCPUs are parked and this only removes a RAM slot.
            unsafe { shared.kvm.vm.set_user_memory_region(region) }
                .map_err(|e| SnapshotError::Internal(format!("invalidating restored RAM: {e}")))?;
        }
    }
    crate::memory::register_memslots(&shared.kvm.vm, &ram)
        .map_err(|e| SnapshotError::Internal(format!("registering restored RAM: {e}")))?;
    audit::write(shared, "ram-restored");
    if sections.get(IRQ_WIRING).is_none() {
        // Older images can only reconstruct assertions from device restore.
        // Drop inputs from the machine being replaced before devices drive them.
        restore_irq_wiring(shared, &sections)?;
    }
    restore_kernel_state(shared, &sections)?;
    for node in &reg.nodes {
        node.restore(&sections).map_err(SnapshotError::Internal)?;
    }
    let pci_bars = sections
        .get("pci-root")
        .ok_or_else(|| SnapshotError::Internal("snapshot lacks section \"pci-root\"".into()))?;
    shared
        .restore_pci_bars(pci_bars)
        .map_err(SnapshotError::Internal)?;
    shared
        .sync_vga_mapping()
        .map_err(|e| SnapshotError::Internal(e.to_string()))?;
    audit::write(shared, "load");
    // Device restore can block long enough for in-kernel timers to expire.
    // Keep the initial kernel restore for devices that depend on its clock,
    // then refresh it at the resume boundary so restore work is not charged
    // to the guest. This also clears timer interrupts raised while stopped.
    if sections.get(IRQ_WIRING).is_some() {
        restore_irq_wiring(shared, &sections)?;
    }
    restore_kernel_state(shared, &sections)?;
    // The loaded machine replaces the running one, and with it any reset the
    // running guest had asked for. A snapshot from before this section
    // existed recorded none.
    let reset_pending = sections
        .get(RESET_PENDING)
        .map(|bytes| from_json(bytes, RESET_PENDING))
        .transpose()?
        .unwrap_or(false);
    shared.restore_reset_pending(reset_pending);
    shared.restore_legacy_reset_control(legacy_reset_control);
    // The guest enables the power button event once, at boot. A snapshot
    // from before this section existed leaves the block as it is.
    if let Some(pm) = sections.get(crate::pm::PM_STATE_ID) {
        shared
            .restore_direct_kernel_pm(pm)
            .map_err(SnapshotError::Internal)?;
    }
    Ok(header.run_state)
}

/// Rebuild the cached and physical input levels before installing the final
/// KVM irqchip image, so re-driving a line cannot change its saved pending bits.
pub(crate) fn restore_irq_wiring(
    shared: &crate::vm::VmShared,
    sections: &SavedSections,
) -> Result<(), SnapshotError> {
    if let Some(wiring) = shared.irq_wiring.get() {
        let state = sections
            .get(IRQ_WIRING)
            .map(|bytes| from_json(bytes, IRQ_WIRING))
            .transpose()?
            .unwrap_or_default();
        wiring.restore(state).map_err(SnapshotError::Internal)?;
    }
    Ok(())
}

/// The rest of a load on an emulated machine, after RAM and the machine
/// (the aarch64 or the riscv64 `virt`): the virtio functions and the BARs.
/// Its CPUs built their caches again from the restored state and RAM
/// (`Cpu::replace_state`, `Rv64Vcpu::set_state`), so no translation of the
/// running guest survives.
fn restore_emulated(
    shared: &crate::vm::VmShared,
    reg: &SnapshotRegistry,
    sections: &SavedSections,
    run_state: u8,
) -> Result<u8, SnapshotError> {
    for node in &reg.nodes {
        node.restore(sections).map_err(SnapshotError::Internal)?;
    }
    let pci_bars = sections
        .get("pci-root")
        .ok_or_else(|| SnapshotError::Internal("snapshot lacks section \"pci-root\"".into()))?;
    shared
        .restore_pci_bars(pci_bars)
        .map_err(SnapshotError::Internal)?;
    let reset_pending = sections
        .get(RESET_PENDING)
        .map(|bytes| from_json(bytes, RESET_PENDING))
        .transpose()?
        .unwrap_or(false);
    shared.restore_reset_pending(reset_pending);
    Ok(run_state)
}

// ---- delete ------------------------------------------------------------

/// `snapshot_delete {name}`: remove the internal snapshot from every
/// writable disk that holds it.
pub fn delete(handle: &VmHandle, name: &str) -> Result<(), SnapshotError> {
    let _op = handle.shared().begin_snapshot();
    delete_from(&registry(handle)?.disks, name)
}

/// A disk that lacks the name is skipped, as the offline delete skips it: a
/// disk added after the capture never held it. `snapshot_not_found` is the
/// answer only when no writable disk held the name, so it never follows a
/// deletion. Every disk is attempted before another error is reported.
pub(crate) fn delete_from(disks: &[DiskNode], name: &str) -> Result<(), SnapshotError> {
    let mut first_err = None;
    let mut missing = None;
    let mut deleted = false;
    // Detect duplicates on later disks before deleting anything on earlier ones.
    for disk in disks.iter().filter(|disk| disk.writable) {
        let snapshots = disk
            .image
            .lock()
            .snapshots()
            .map_err(|e| SnapshotError::from_disk("snapshots", &disk.id, e))?;
        if let Err(err) = snapshot_target(&snapshots, &disk.id, name)
            && !err.is_not_found()
        {
            return Err(err);
        }
    }
    for disk in disks.iter().filter(|disk| disk.writable) {
        let mut image = disk.image.lock();
        match image.snapshot_delete(name) {
            Ok(()) => deleted = true,
            Err(e) => {
                let err = SnapshotError::from_disk("snapshot_delete", &disk.id, e);
                if err.is_not_found() {
                    missing.get_or_insert(err);
                } else {
                    first_err.get_or_insert(err);
                }
            }
        }
    }
    match (first_err, missing) {
        (Some(err), _) => Err(err),
        (None, Some(err)) if !deleted => Err(err),
        _ => Ok(()),
    }
}

// ---- run-state codes ---------------------------------------------------

use vmlab_hv_proto::control::RunState;

fn run_code(state: RunState) -> u8 {
    match state {
        RunState::Running => format::RUN_RUNNING,
        RunState::Suspended => format::RUN_SUSPENDED,
        RunState::Paused | RunState::ShuttingDown => format::RUN_PAUSED,
    }
}

// ---- codec helpers -----------------------------------------------------

fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, SnapshotError> {
    serde_json::to_vec(value).map_err(|e| SnapshotError::Internal(format!("encoding state: {e}")))
}

fn from_json<T: DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T, SnapshotError> {
    serde_json::from_slice(bytes)
        .map_err(|e| SnapshotError::Internal(format!("decoding {what}: {e}")))
}

fn encode_fpu(fpu: &kvm_fpu) -> Vec<u8> {
    let mut out = Vec::with_capacity(416);
    for reg in &fpu.fpr {
        out.extend_from_slice(reg);
    }
    out.extend_from_slice(&fpu.fcw.to_le_bytes());
    out.extend_from_slice(&fpu.fsw.to_le_bytes());
    out.push(fpu.ftwx);
    out.push(fpu.pad1);
    out.extend_from_slice(&fpu.last_opcode.to_le_bytes());
    out.extend_from_slice(&fpu.last_ip.to_le_bytes());
    out.extend_from_slice(&fpu.last_dp.to_le_bytes());
    for reg in &fpu.xmm {
        out.extend_from_slice(reg);
    }
    out.extend_from_slice(&fpu.mxcsr.to_le_bytes());
    out.extend_from_slice(&fpu.pad2.to_le_bytes());
    out
}

fn decode_fpu(bytes: &[u8]) -> Result<kvm_fpu, SnapshotError> {
    let bad = || SnapshotError::Internal("bad fpu state".into());
    let mut r = format::Reader::new(bytes);
    let mut fpu = kvm_fpu::default();
    for reg in &mut fpu.fpr {
        *reg = r.take(16).map_err(|_| bad())?.try_into().unwrap();
    }
    fpu.fcw = u16::from_le_bytes(r.take(2).map_err(|_| bad())?.try_into().unwrap());
    fpu.fsw = u16::from_le_bytes(r.take(2).map_err(|_| bad())?.try_into().unwrap());
    fpu.ftwx = r.u8().map_err(|_| bad())?;
    fpu.pad1 = r.u8().map_err(|_| bad())?;
    fpu.last_opcode = u16::from_le_bytes(r.take(2).map_err(|_| bad())?.try_into().unwrap());
    fpu.last_ip = u64::from_le_bytes(r.take(8).map_err(|_| bad())?.try_into().unwrap());
    fpu.last_dp = u64::from_le_bytes(r.take(8).map_err(|_| bad())?.try_into().unwrap());
    for reg in &mut fpu.xmm {
        *reg = r.take(16).map_err(|_| bad())?.try_into().unwrap();
    }
    fpu.mxcsr = u32::from_le_bytes(r.take(4).map_err(|_| bad())?.try_into().unwrap());
    fpu.pad2 = u32::from_le_bytes(r.take(4).map_err(|_| bad())?.try_into().unwrap());
    if !r.done() {
        return Err(bad());
    }
    Ok(fpu)
}

fn encode_msrs(fd: &VcpuFd, indices: &[u32], required: &[u32]) -> Result<Vec<u8>, SnapshotError> {
    let mut entries = Vec::new();
    for &index in indices {
        let mut msr = Msrs::from_entries(&[kvm_msr_entry {
            index,
            ..Default::default()
        }])
        .map_err(|e| SnapshotError::Internal(format!("building MSR {index:#x}: {e}")))?;
        // The system-wide list includes MSRs unavailable under this vCPU's
        // CPUID policy. Probe separately so one short read cannot drop the tail.
        if fd
            .get_msrs(&mut msr)
            .map_err(|e| SnapshotError::Internal(format!("KVM_GET_MSRS {index:#x}: {e}")))?
            == 1
        {
            entries.push(msr.as_slice()[0]);
        } else if required.contains(&index) {
            return Err(SnapshotError::Internal(format!(
                "KVM_GET_MSRS: required Hyper-V MSR {index:#x} is unavailable"
            )));
        }
    }
    let mut out = Vec::with_capacity(4 + entries.len() * 12);
    format::push_u32(&mut out, entries.len() as u32);
    for entry in &entries {
        format::push_u32(&mut out, entry.index);
        format::push_u64(&mut out, entry.data);
    }
    Ok(out)
}

/// Bytes of one saved MSR: a `u32` index and a `u64` value.
const MSR_ENTRY_BYTES: usize = 12;

fn decode_msrs(bytes: &[u8]) -> Result<Vec<kvm_msr_entry>, SnapshotError> {
    let bad = || SnapshotError::Internal("bad msr state".into());
    let mut r = format::Reader::new(bytes);
    let count = r.u32().map_err(|_| bad())? as usize;
    // The count comes from the file: it must be what the section holds.
    if count.checked_mul(MSR_ENTRY_BYTES) != Some(r.remaining().len()) {
        return Err(SnapshotError::Internal(format!(
            "bad msr state: {count} entries in {} bytes",
            r.remaining().len()
        )));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(kvm_msr_entry {
            index: r.u32().map_err(|_| bad())?,
            reserved: 0,
            data: r.u64().map_err(|_| bad())?,
        });
    }
    if !r.done() {
        return Err(bad());
    }
    Ok(entries)
}

/// The VMX capability MSRs, IA32_VMX_BASIC to IA32_VMX_VMFUNC: KVM's
/// `KVM_FIRST_EMULATED_VMX_MSR` to `KVM_LAST_EMULATED_VMX_MSR`.
const VMX_CAPABILITY_MSRS: std::ops::RangeInclusive<u32> = 0x480..=0x491;

const FEATURE_CONTROL: u32 = 0x3a;

/// Take the MSRs out of the saved list that go in before the nested state.
///
/// The VMX capability MSRs: KVM's `vmx_set_vmx_msr` answers EBUSY to a write
/// of one, also of the value it has already, while the vCPU is in VMX
/// operation (after VMXON). A guest hypervisor that runs keeps it there.
///
/// IA32_FEATURE_CONTROL: the VMX state relies on it, and a write of 0 by the
/// host takes the vCPU out of VMX operation (`vmx_set_msr`).
///
/// The other MSRs stay behind the nested state: entering the nested guest
/// loads some of them from its VMCS, and the saved values are those of the
/// guest that ran.
fn take_msrs_before_nested(entries: &mut Vec<kvm_msr_entry>) -> Vec<kvm_msr_entry> {
    let (before, rest) = entries.drain(..).partition(|entry| {
        entry.index == FEATURE_CONTROL || VMX_CAPABILITY_MSRS.contains(&entry.index)
    });
    *entries = rest;
    before
}

/// `KVM_SET_MSRS` with every entry taken, or an error that names the one KVM
/// refused.
fn restore_msrs(fd: &VcpuFd, vcpu: u8, entries: &[kvm_msr_entry]) -> Result<(), SnapshotError> {
    let msrs = Msrs::from_entries(entries)
        .map_err(|e| SnapshotError::Internal(format!("building the MSR list: {e}")))?;
    let written = fd
        .set_msrs(&msrs)
        .map_err(|e| SnapshotError::Internal(format!("KVM_SET_MSRS: {e}")))?;
    all_msrs_taken(vcpu, entries, written)
}

/// `KVM_SET_MSRS` writes the entries in order, stops at the first one it
/// refuses and answers how many it wrote. So that count is the position of the
/// refused entry.
fn all_msrs_taken(
    vcpu: u8,
    entries: &[kvm_msr_entry],
    written: usize,
) -> Result<(), SnapshotError> {
    match entries.get(written) {
        None => Ok(()),
        Some(refused) => Err(SnapshotError::Internal(format!(
            "vcpu {vcpu}: KVM refused MSR {:#x} (restored {written} of {} MSRs)",
            refused.index,
            entries.len()
        ))),
    }
}

fn encode_lapic(lapic: &kvm_lapic_state) -> Vec<u8> {
    lapic.regs.iter().map(|&b| b as u8).collect()
}

fn decode_lapic(bytes: &[u8]) -> Result<kvm_lapic_state, SnapshotError> {
    if bytes.len() != 1024 {
        return Err(SnapshotError::Internal("bad lapic state".into()));
    }
    let mut lapic = kvm_lapic_state::default();
    for (reg, byte) in lapic.regs.iter_mut().zip(bytes) {
        *reg = *byte as std::os::raw::c_char;
    }
    Ok(lapic)
}

/// Give every vCPU the TSC offset of the first one, until the load writes the
/// saved offsets. KVM reports the host TSC of its clock
/// (`KVM_CLOCK_HOST_TSC`) only while it uses its master clock, and
/// `KVM_SET_CLOCK` turns that off when the offsets last written differ between
/// the vCPUs (`pvclock_update_vm_gtod_copy`). They differ after the load of a
/// guest that moved the TSC of one vCPU, and a load restores this state twice.
fn match_tsc_offsets(
    vcpus: &[(u8, std::sync::Arc<Mutex<VcpuFd>>)],
) -> Result<(), kvm_ioctls::Error> {
    let Some((_, first)) = vcpus.first() else {
        return Ok(());
    };
    let mut offset = 0;
    tsc_offset(&first.lock(), &mut offset, false)?;
    for (_, fd) in vcpus {
        tsc_offset(&fd.lock(), &mut offset, true)?;
    }
    Ok(())
}

/// Restore the in-kernel and per-vCPU state from the saved sections, in the
/// order the kernel expects: irqchip, timers, clock, then each vCPU.
pub(crate) fn restore_kernel_state(
    shared: &crate::vm::VmShared,
    sections: &SavedSections,
) -> Result<(), SnapshotError> {
    validate_cpu_frequencies(shared, sections)?;
    let vm = &shared.kvm.vm;
    let io = |e: kvm_ioctls::Error| SnapshotError::Internal(format!("KVM ioctl: {e}"));
    let missing = |key: &str| SnapshotError::Internal(format!("snapshot lacks section {key:?}"));
    if let Some(bytes) = sections.get("ignored-msrs") {
        let saved: std::collections::BTreeSet<u32> = from_json(bytes, "ignored-msrs")?;
        crate::macos::restore_logged(&mut shared.ignored_msrs.lock(), saved);
    }
    let pending = sections
        .get("pending-smis")
        .map(|bytes| from_json(bytes, "pending-smis"))
        .transpose()?
        .unwrap_or_default();
    shared
        .restore_pending_smis(pending)
        .map_err(SnapshotError::Internal)?;

    for (id, chip) in [
        ("pic-master", KVM_IRQCHIP_PIC_MASTER),
        ("pic-slave", KVM_IRQCHIP_PIC_SLAVE),
        ("ioapic", KVM_IRQCHIP_IOAPIC),
    ] {
        let state: kvm_irqchip = from_json(sections.get(id).ok_or_else(|| missing(id))?, id)?;
        // The saved union came from the same ioctl with this chip_id; the
        // copy is by value.
        let restored = kvm_irqchip {
            chip_id: chip,
            chip: state.chip,
            pad: Default::default(),
        };
        vm.set_irqchip(&restored).map_err(io)?;
    }

    let pit: kvm_pit_state2 = from_json(sections.get("pit").ok_or_else(|| missing("pit"))?, "pit")?;
    vm.set_pit2(&pit).map_err(io)?;
    let vcpus = shared.vcpus.lock().clone();
    let tsc: Option<TscState> = sections
        .get("tsc-offsets")
        .map(|bytes| from_json(bytes, "tsc-offsets"))
        .transpose()?;
    if tsc.is_some() {
        match_tsc_offsets(&vcpus).map_err(io)?;
    }
    let mut clock: kvm_clock_data = from_json(
        sections
            .get("kvmclock")
            .ok_or_else(|| missing("kvmclock"))?,
        "kvmclock",
    )?;
    // Restore the captured instant. KVM_CLOCK_REALTIME would add host time
    // elapsed since capture, defeating clock rollback on online restore.
    clock.flags = 0;
    vm.set_clock(&clock).map_err(io)?;

    let tsc = match tsc {
        None => None,
        Some(saved) => {
            let pair = match reported_pair(&vm.get_clock().map_err(io)?) {
                None => measured_pair(&shared.kvm).map_err(io)?,
                reported => reported,
            };
            let unstable = || {
                SnapshotError::Unsupported(
                    "restoring TSC offsets requires a stable host TSC".into(),
                )
            };
            let pair = pair.ok_or_else(unstable)?;
            let saved_scaled = match saved.offsets.first() {
                None => saved.host_tsc,
                Some((id, offset)) => {
                    let key = format!("vcpu{id}/msrs");
                    let msrs = decode_msrs(sections.get(&key).ok_or_else(|| missing(&key))?)?;
                    let guest_tsc = msrs.iter().find(|entry| entry.index == tsc::IA32_TSC);
                    tsc::saved_scaled_tsc(&saved, *offset, guest_tsc.map(|entry| entry.data))
                }
            };
            // The vCPUs have one frequency, so one scaling.
            let scaling = match vcpus.first() {
                None => tsc::Scaling::NONE,
                Some((_, fd)) => tsc::Scaling::of_vcpu(&shared.kvm.kvm, &fd.lock())
                    .map_err(io)?
                    .ok_or_else(unstable)?,
            };
            let elapsed = i128::from(pair.clock) - i128::from(saved.clock);
            Some((saved, saved_scaled, scaling.apply(pair.host_tsc), elapsed))
        }
    };

    for (id, fd) in &vcpus {
        let fd = fd.lock();
        let p = |s: &str| format!("vcpu{id}/{s}");
        let get = |s: &str| -> Result<&[u8], SnapshotError> {
            sections.get(&p(s)).ok_or_else(|| missing(&p(s)))
        };
        if let Some(bytes) = sections.get(&p("cpuid")) {
            let entries: Vec<kvm_bindings::kvm_cpuid_entry2> = from_json(bytes, "cpuid")?;
            let cpuid = kvm_bindings::CpuId::from_entries(&entries)
                .map_err(|e| SnapshotError::Incompatible(format!("invalid snapshot CPUID: {e}")))?;
            fd.set_cpuid2(&cpuid).map_err(cpuid_error)?;
        }
        // Out of any live nested state before anything else goes in: KVM
        // refuses a waiting-for-SIPI state in VMX root, and leaving a
        // nested guest later would overwrite the restored registers.
        let nested_format = cpu::leave_nested(&shared.kvm.kvm, &fd)?;
        let nested = cpu::nested_to_restore(sections.get(&p("nested")), nested_format)?;
        let mut entries = decode_msrs(get("msrs")?)?;
        let mp_state: kvm_mp_state = from_json(get("mp_state")?, "mp_state")?;
        fd.set_mp_state(mp_state).map_err(io)?;
        // After KVM_SET_CPUID2, because KVM refuses them on a vCPU without VMX.
        restore_msrs(&fd, *id, &take_msrs_before_nested(&mut entries))?;
        let sregs: kvm_sregs = from_json(get("sregs")?, "sregs")?;
        let pdptrs = sections
            .get(&p("pdptrs"))
            .map(|bytes| from_json(bytes, "pdptrs"))
            .transpose()?;
        // EFER.SVME and CR4 first: the nested state is checked against them.
        cpu::restore_sregs(&shared.kvm.kvm, &fd, &sregs, pdptrs)?;
        if let Some(nested) = &nested {
            cpu::restore_nested(&fd, nested)?;
        }
        let regs: kvm_regs = from_json(get("regs")?, "regs")?;
        fd.set_regs(&regs).map_err(io)?;
        if let Some(bytes) = sections.get(&p("xcrs")) {
            fd.set_xcrs(&from_json(bytes, "xcrs")?).map_err(io)?;
        }
        if let Some(bytes) = sections.get(&p("debugregs")) {
            fd.set_debug_regs(&from_json(bytes, "debugregs")?)
                .map_err(io)?;
        }
        let fpu = decode_fpu(get("fpu")?)?;
        fd.set_fpu(&fpu).map_err(io)?;
        cpu::restore_xsave(
            vm,
            &fd,
            get("xsave")?,
            sections.get(&p("xsave-extended")).unwrap_or_default(),
        )?;
        let deadline = entries.iter().find(|entry| entry.index == 0x6e0).copied();
        entries.retain(|entry| entry.index != 0x6e0);
        if let Some((tsc, saved_scaled, destination_scaled, elapsed)) = &tsc {
            if fd.get_tsc_khz().map_err(io)? != tsc.khz {
                return Err(SnapshotError::Unsupported(
                    "snapshot TSC frequency differs from this vCPU".into(),
                ));
            }
            let offset = tsc
                .offsets
                .iter()
                .find(|(cpu, _)| cpu == id)
                .ok_or_else(|| {
                    SnapshotError::Internal(format!("snapshot lacks vcpu{id} TSC offset"))
                })?
                .1;
            // KVM's legacy IA32_TSC write heuristic can ignore rollback when
            // successive loads are less than a second apart. The offset API
            // applies an exact value. Use one clock pair for every vCPU so
            // the saved inter-vCPU offsets and reference-time relation survive.
            let mut restored = tsc::restored_offset(
                offset,
                *saved_scaled,
                *destination_scaled,
                *elapsed,
                tsc.khz,
            );
            tsc_offset(&fd, &mut restored, true).map_err(io)?;
            entries.retain(|entry| entry.index != tsc::IA32_TSC);
        }
        restore_msrs(&fd, *id, &entries)?;
        let lapic = decode_lapic(get("lapic")?)?;
        fd.set_lapic(&lapic).map_err(io)?;
        // The LVT timer must be in deadline mode before the MSR is written.
        // SET_LAPIC can also cancel a previously armed deadline.
        if let Some(deadline) = deadline {
            restore_msrs(&fd, *id, &[deadline])?;
        }
        let events: kvm_vcpu_events = from_json(get("events")?, "events")?;
        fd.set_vcpu_events(&events).map_err(io)?;
    }
    Ok(())
}

/// Why KVM did not take a snapshot's CPUID. A vCPU that has run refuses any
/// CPUID but its own, so a snapshot from before a change of the guest's CPU
/// loads only into a machine that has just been started for it.
fn cpuid_error(error: kvm_ioctls::Error) -> SnapshotError {
    if error.errno() == libc::EINVAL {
        return SnapshotError::Incompatible(
            "the snapshot was taken with another guest CPU than this running machine has; stop \
             the machine and restore the snapshot again"
                .into(),
        );
    }
    SnapshotError::Internal(format!("KVM_SET_CPUID2: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_cpuid_says_to_stop_the_machine_first() {
        let refused = cpuid_error(kvm_ioctls::Error::new(libc::EINVAL));
        assert!(matches!(refused, SnapshotError::Incompatible(_)));
        assert!(
            refused.to_string().contains("stop the machine"),
            "{refused}"
        );
        let other = cpuid_error(kvm_ioctls::Error::new(libc::ENOMEM));
        assert!(!matches!(other, SnapshotError::Incompatible(_)));
    }

    #[test]
    fn legacy_reset_control_state_validates_version_and_bits() {
        assert_eq!(decode_legacy_reset_control(None).unwrap(), 0);
        assert_eq!(decode_legacy_reset_control(Some(&[1, 0x0e])).unwrap(), 0x0e);
        for invalid in [&[1][..], &[2, 0], &[1, 0x10]] {
            assert!(decode_legacy_reset_control(Some(invalid)).is_err());
        }
    }

    #[test]
    fn decode_msrs_rejects_a_huge_entry_count() {
        // Card #612: the count sized a `Vec` before any entry was read.
        let error = decode_msrs(&u32::MAX.to_le_bytes()).unwrap_err();
        assert!(
            error.to_string().contains("4294967295 entries in 0 bytes"),
            "{error}"
        );
        // A count that disagrees with the section's length either way.
        let mut short = 2u32.to_le_bytes().to_vec();
        short.extend_from_slice(&[0; 12]);
        assert!(decode_msrs(&short).is_err());
        let mut long = 1u32.to_le_bytes().to_vec();
        long.extend_from_slice(&[0; 13]);
        assert!(decode_msrs(&long).is_err());
    }

    #[test]
    fn decode_msrs_reads_what_encode_wrote() {
        let mut bytes = 2u32.to_le_bytes().to_vec();
        for (index, data) in [(0x10u32, 7u64), (0xc000_0080, 0x501)] {
            bytes.extend_from_slice(&index.to_le_bytes());
            bytes.extend_from_slice(&data.to_le_bytes());
        }
        let entries = decode_msrs(&bytes).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[1].index, entries[1].data), (0xc000_0080, 0x501));
    }

    #[test]
    fn a_refused_msr_is_named_by_its_index() {
        let entries = [0x10, 0x480, 0x48d].map(|index| kvm_msr_entry {
            index,
            ..Default::default()
        });
        all_msrs_taken(0, &entries, 3).unwrap();
        all_msrs_taken(0, &[], 0).unwrap();
        let error = all_msrs_taken(2, &entries, 1).unwrap_err().to_string();
        assert!(
            error.contains("vcpu 2: KVM refused MSR 0x480 (restored 1 of 3 MSRs)"),
            "{error}"
        );
    }

    #[test]
    fn the_msrs_before_the_nested_state_are_taken_out_and_none_is_lost() {
        let entry = |index| kvm_msr_entry {
            index,
            data: u64::from(index) + 1,
            ..Default::default()
        };
        let indices = |entries: &[kvm_msr_entry]| -> Vec<u32> {
            assert!(entries.iter().all(|e| e.data == u64::from(e.index) + 1));
            entries.iter().map(|e| e.index).collect()
        };
        let mut entries = [0x10, 0x3a, 0x47f, 0x480, 0x48d, 0x491, 0x492, 0xc000_0081]
            .map(entry)
            .to_vec();
        let before = take_msrs_before_nested(&mut entries);
        assert_eq!(indices(&before), [0x3a, 0x480, 0x48d, 0x491]);
        assert_eq!(indices(&entries), [0x10, 0x47f, 0x492, 0xc000_0081]);
        assert!(take_msrs_before_nested(&mut entries).is_empty());
        assert_eq!(entries.len(), 4);
    }

    #[test]
    fn vmstate_section_allowance_covers_the_largest_display_state() {
        use vmlab_hv_devices::{display, virtio::gpu::Gpu};

        // Budget all three together so even the largest leaves room for other sections.
        let displays = Gpu::MAX_SNAPSHOT_BYTES + display::VRAM_SIZE + display::cirrus::VRAM_SIZE;
        let ram = 64 << 20;
        let ram_stream = ram + (ram / format::PAGE_SIZE) * 9;
        assert!(vmstate_size_limit(ram) > ram_stream + displays as u64);
    }

    #[test]
    fn load_rejects_a_vmstate_size_no_machine_of_this_size_can_have_saved() {
        // Card #612: the snapshot table's size sized the read buffer. Since
        // card #2560 it sizes nothing and only bounds the stream's reads.
        let ram = 64 << 20;
        for size in [u64::MAX, 1 << 40, vmstate_size_limit(ram) + 1] {
            let error = check_vmstate_size("crafted", size, ram).unwrap_err();
            assert!(matches!(error, SnapshotError::Incompatible(_)), "{error}");
        }
        check_vmstate_size("small", 4096, ram).unwrap();
        // Every page as data behind its own record still fits.
        assert!(vmstate_size_limit(ram) >= ram + (ram / format::PAGE_SIZE) * 9);
    }
}
