//! The assembled machine: shared state, the run-state machine, the exit
//! path, and the handle the control server drives it with.

use std::sync::Arc;

use kvm_ioctls::VcpuFd;
use parking_lot::{Condvar, Mutex};
use vmlab_hv_proto::control::{Event, RunState, ShutdownReason};

use vmlab_hv_devices::usb::{UsbDevice, UsbSpeed};

use crate::bus::{IoBus, MmioBus};
use crate::error::VmmError;
use crate::kvm::KvmVm;
use crate::layout::{IO_ALLOC_BASE, MMIO32_BASE, MMIO32_SIZE};
use crate::memory::GuestRam;
use crate::pci::PciRoot;
use crate::pm::{PmDevice, SleepSignal, SleepState};
use crate::vcpu::VcpuThread;

/// One host USB device the control protocol attached: the id vmlab chose
/// and the root port it landed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbAttachment {
    pub id: String,
    pub port: u8,
    pub hostbus: u16,
    pub hostaddr: u16,
    pub hostport: String,
}

/// Where a CD-ROM the description named sits, for `eject_media`.
pub(crate) enum OpticalSlot {
    Ahci {
        controller: Arc<Mutex<vmlab_hv_devices::ahci::Ahci>>,
        port: usize,
    },
    Ide {
        controller: Arc<Mutex<vmlab_hv_devices::ide::Ide>>,
        channel: usize,
        unit: usize,
    },
}

/// Why the machine stopped for good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitReason {
    Shutdown(ShutdownReason),
    HostSignal(i32),
    Error(String),
    ErrorChain(Vec<String>),
}

impl ExitReason {
    pub fn process_reason(&self) -> vmlab_hv_proto::control::ProcessExitReason {
        use vmlab_hv_proto::control::ProcessExitReason as P;
        match self {
            Self::Shutdown(ShutdownReason::GuestShutdown) => P::GuestPoweroff,
            Self::Shutdown(ShutdownReason::GuestReset) => P::GuestReset,
            Self::Shutdown(ShutdownReason::HostRequest) => P::Quit,
            Self::Shutdown(ShutdownReason::GuestPanic) => P::GuestPanic,
            Self::HostSignal(signal) => P::HostSignal { signal: *signal },
            Self::Error(_) | Self::ErrorChain(_) => P::RuntimeError,
        }
    }

    pub fn error_chain(&self) -> Vec<String> {
        match self {
            Self::Error(message) => vec![crate::diagnostics::report::scrub(message)],
            Self::ErrorChain(errors) => errors
                .iter()
                .map(|e| crate::diagnostics::report::scrub(e))
                .collect(),
            _ => vec![],
        }
    }

    pub(crate) fn runtime(context: String, error: &dyn std::error::Error) -> Self {
        let mut errors = vec![context, error.to_string()];
        let mut cause = error.source();
        while let Some(error) = cause {
            errors.push(error.to_string());
            cause = error.source();
        }
        Self::ErrorChain(errors)
    }

    fn cleanup_error(&mut self, context: &str, error: &dyn std::error::Error) {
        let mut errors = self.error_chain();
        errors.extend(Self::runtime(context.into(), error).error_chain());
        *self = Self::ErrorChain(errors);
    }
}

/// Broadcasts machine events to the control connections.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Default)]
struct MemoryGate {
    blocked: bool,
    in_kvm: usize,
}

pub(crate) struct KvmRunGuard<'a>(&'a VmShared);
impl Drop for KvmRunGuard<'_> {
    fn drop(&mut self) {
        self.0.memory_gate.lock().in_kvm -= 1;
        self.0.memory_cv.notify_all();
    }
}

struct MemoryUpdateGuard<'a> {
    shared: &'a VmShared,
    _writer: parking_lot::MutexGuard<'a, ()>,
}
impl Drop for MemoryUpdateGuard<'_> {
    fn drop(&mut self) {
        self.shared.memory_gate.lock().blocked = false;
        self.shared.memory_cv.notify_all();
    }
}

/// The KVM VM of a machine. A machine that runs on the emulator has none:
/// what reaches for it there is a defect, and says so.
pub(crate) struct KvmHandle(Option<Arc<KvmVm>>);

impl KvmHandle {
    /// The KVM VM, when the machine has one.
    pub(crate) fn get(&self) -> Option<&Arc<KvmVm>> {
        self.0.as_ref()
    }
}

impl std::ops::Deref for KvmHandle {
    type Target = Arc<KvmVm>;

    fn deref(&self) -> &Arc<KvmVm> {
        self.0.as_ref().expect("an emulated machine has no KVM VM")
    }
}

/// Everything the vCPU threads and the control threads share.
pub struct VmShared {
    pub(crate) debugger: crate::debug::Debugger,
    coalesced_vga: std::sync::OnceLock<crate::coalesced::CoalescedVga>,
    pub(crate) msr_policy: Mutex<vmlab_hv_proto::machine::MsrPolicy>,
    pub(crate) ignored_msrs: Mutex<std::collections::BTreeSet<u32>>,
    pub(crate) exit_rings: Vec<std::sync::OnceLock<Arc<crate::diagnostics::flight::ExitRing>>>,
    finalized: std::sync::atomic::AtomicBool,
    pub(crate) vfio: Mutex<Vec<Arc<Mutex<crate::vfio::AssignedDevice>>>>,
    pub(crate) display: Mutex<Option<Arc<vmlab_hv_display::DisplayServer>>>,
    pub(crate) display_generation: std::sync::atomic::AtomicU64,
    vga_mapping: Mutex<Option<u64>>,
    last_frame: Mutex<std::time::Instant>,
    memory_gate: Mutex<MemoryGate>,
    memory_cv: Condvar,
    memory_writer: Mutex<()>,
    pub(crate) kvm: KvmHandle,
    /// The aarch64 `virt` machine, when this is one: its emulated vCPUs,
    /// PSCI, the power button and the reset.
    pub(crate) virt: std::sync::OnceLock<Arc<crate::virt::Virt>>,
    /// The riscv64 `virt` machine, when this is one (phase 3b).
    pub(crate) riscv: std::sync::OnceLock<Arc<crate::riscv_virt::RiscvVirt>>,
    io_bus: IoBus,
    /// The chipset's fixed MMIO. Its regions do not change after the build,
    /// so the dispatch takes no bus lock: a device call that waits (a TPM
    /// command) holds only its own device.
    mmio_bus: MmioBus,
    pub(crate) pci_root: Arc<Mutex<PciRoot>>,
    pm: Arc<Mutex<PmDevice>>,
    sleep_signal: Arc<SleepSignal>,
    /// Window checks for PCI BAR dispatch: (mmio32, mmio64) as (base, end).
    pci_windows: ((u64, u64), (u64, u64)),
    state: Mutex<RunState>,
    state_cv: Condvar,
    exit: Mutex<Option<ExitReason>>,
    exit_announced: std::sync::atomic::AtomicBool,
    exit_cv: Condvar,
    kicks: Mutex<Vec<libc::pthread_t>>,
    /// The vCPUs that run in the process and take no signal.
    wakers: Mutex<Vec<(u8, Arc<crate::vcpu::Waker>)>>,
    event_sink: Mutex<Option<EventSink>>,
    /// vCPU file descriptors, shared with the snapshot path: the owning
    /// thread holds each mutex across KVM_RUN, snapshots take it while the
    /// thread is parked.
    pub(crate) vcpus: Mutex<Vec<(u8, Arc<Mutex<VcpuFd>>)>>,
    /// KVM's statistics of the VM (`None`) and of each vCPU, opened before
    /// the vCPUs first run; diagnostic reports read them.
    pub(crate) kvm_stats: Mutex<Vec<(Option<u8>, crate::kvm_stats::KvmStats)>>,
    /// How many vCPU threads are parked (out of KVM_RUN and waiting on
    /// `state_cv`); a snapshot waits for this to reach the vCPU count.
    parked: Mutex<usize>,
    parked_cv: Condvar,
    /// Guest RAM, shared with the snapshot path and later vhost-user.
    pub(crate) ram: Mutex<Option<Arc<GuestRam>>>,
    /// What snapshot orchestration needs: machine digest, writable disks,
    /// and every device with guest-visible state.
    snapshot: Mutex<Option<Arc<crate::snapshot::SnapshotRegistry>>>,
    /// Serialises snapshot operations against run-state changes and each
    /// other: save/load hold it across the whole operation, `pause` and
    /// `resume` take it briefly.
    snapshot_op: Mutex<()>,
    pub(crate) mch: Mutex<Option<Arc<Mutex<crate::q35::Mch>>>>,
    pub(crate) serials: Mutex<Vec<Arc<Mutex<vmlab_hv_devices::serial::Serial>>>>,
    serial_clock: Mutex<(std::time::Instant, bool)>,
    pub(crate) chipset: Mutex<Option<Arc<crate::chipset::Chipset>>>,
    pub(crate) irq_wiring: std::sync::OnceLock<crate::chipset::IrqWiring>,
    pub(crate) vga: Mutex<Option<crate::display::Video>>,
    /// What the guest plays, for the display server.
    pub(crate) sound: Mutex<Option<Arc<vmlab_hv_devices::audio::tap::Tap>>>,
    pub(crate) virtual_display: Mutex<Option<Arc<Mutex<vmlab_hv_devices::vdisplay::Device>>>>,
    /// The window device of the apps console (version 2 of the layout).
    pub(crate) window_display: Mutex<Option<Arc<Mutex<vmlab_hv_devices::vdisplay::Device>>>>,
    /// Feeds the window device's slots to the display server.
    pub(crate) window_pump: Mutex<Option<crate::display::WindowPump>>,
    pub(crate) balloon: std::sync::OnceLock<crate::control::BalloonControl>,
    /// The serial log, whose last bytes the end of the VM waits for.
    pub(crate) serial_log: std::sync::OnceLock<crate::serial_log::SerialLog>,
    pub(crate) xhci: Mutex<Option<Arc<Mutex<vmlab_hv_devices::usb::XhciController>>>>,
    /// The DWC2 of a Raspberry Pi of group B1, whose hub carries the USB
    /// keyboard and tablet (raspi RC12).
    pub(crate) dwc2: Mutex<Option<Arc<Mutex<vmlab_hv_devices::usb::dwc2::Dwc2>>>>,
    /// Whether the machine's description asked for the `usbx` passthrough
    /// controller (`usb = true`): only such machines accept hot-plug.
    pub(crate) usb_hotplug: std::sync::atomic::AtomicBool,
    /// Host USB devices attached through the control protocol.
    pub(crate) usb_attachments: Mutex<Vec<UsbAttachment>>,
    /// The machine's CD-ROM drives, by disk id.
    pub(crate) optical: Mutex<Vec<(String, OpticalSlot)>>,
    pub(crate) pflash: Mutex<Option<Arc<Mutex<vmlab_hv_devices::pflash::Pflash>>>>,
    pub(crate) tpm: Mutex<Option<Arc<Mutex<vmlab_hv_devices::tpm::TpmTis>>>>,
    pub(crate) smi_fwcfg: Mutex<Option<Arc<Mutex<crate::smm::SmiFwCfg>>>>,
    pending_smis: Mutex<std::collections::BTreeSet<u8>>,
    smi_delivery: Condvar,
    reset_description: Mutex<Option<vmlab_hv_proto::machine::MachineDescription>>,
    reset_state: Mutex<Option<crate::reset::ResetState>>,
    reset_pending: std::sync::atomic::AtomicBool,
    legacy_reset_control: Mutex<u8>,
}

impl VmShared {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        kvm: KvmVm,
        io_bus: IoBus,
        mmio_bus: MmioBus,
        pci_root: Arc<Mutex<PciRoot>>,
        pm: Arc<Mutex<PmDevice>>,
        sleep_signal: Arc<SleepSignal>,
        mmio64_base: u64,
    ) -> Arc<Self> {
        let mmio64_end = pci_root.lock().mmio64_end();
        Self::with(
            Some(kvm),
            io_bus,
            mmio_bus,
            pci_root,
            pm,
            sleep_signal,
            (
                (MMIO32_BASE, MMIO32_BASE + MMIO32_SIZE),
                (mmio64_base, mmio64_end),
            ),
        )
    }

    /// The shared state of a machine without KVM: its vCPUs run on the
    /// emulator. `pci_windows` are the two ranges that hold BARs, each as
    /// (base, end).
    pub(crate) fn emulated(
        io_bus: IoBus,
        mmio_bus: MmioBus,
        pci_root: Arc<Mutex<PciRoot>>,
        pci_windows: ((u64, u64), (u64, u64)),
    ) -> Arc<Self> {
        // The ACPI PM block is a part of the x86 machines. This one sits on
        // no bus, and nothing presses its button.
        struct NoLine;
        impl vmlab_hv_devices::IrqLine for NoLine {
            fn set_level(&self, _high: bool) {}
        }
        let sleep_signal = Arc::new(SleepSignal::default());
        let pm = Arc::new(Mutex::new(PmDevice::new(
            Arc::new(NoLine),
            sleep_signal.sink(),
        )));
        Self::with(
            None,
            io_bus,
            mmio_bus,
            pci_root,
            pm,
            sleep_signal,
            pci_windows,
        )
    }

    fn with(
        kvm: Option<KvmVm>,
        io_bus: IoBus,
        mmio_bus: MmioBus,
        pci_root: Arc<Mutex<PciRoot>>,
        pm: Arc<Mutex<PmDevice>>,
        sleep_signal: Arc<SleepSignal>,
        pci_windows: ((u64, u64), (u64, u64)),
    ) -> Arc<Self> {
        Arc::new(VmShared {
            debugger: crate::debug::Debugger::default(),
            coalesced_vga: std::sync::OnceLock::new(),
            msr_policy: Mutex::new(Default::default()),
            ignored_msrs: Mutex::new(Default::default()),
            exit_rings: (0..256).map(|_| std::sync::OnceLock::new()).collect(),
            finalized: std::sync::atomic::AtomicBool::new(false),
            vfio: Mutex::new(Vec::new()),
            display: Mutex::new(None),
            display_generation: std::sync::atomic::AtomicU64::new(0),
            vga_mapping: Mutex::new(None),
            kvm_stats: Mutex::new(Vec::new()),
            last_frame: Mutex::new(std::time::Instant::now()),
            memory_gate: Mutex::new(MemoryGate::default()),
            memory_cv: Condvar::new(),
            memory_writer: Mutex::new(()),
            kvm: KvmHandle(kvm.map(Arc::new)),
            virt: std::sync::OnceLock::new(),
            riscv: std::sync::OnceLock::new(),
            io_bus,
            mmio_bus,
            pci_root,
            pm,
            sleep_signal,
            pci_windows,
            state: Mutex::new(RunState::Paused),
            state_cv: Condvar::new(),
            exit: Mutex::new(None),
            exit_announced: std::sync::atomic::AtomicBool::new(false),
            exit_cv: Condvar::new(),
            kicks: Mutex::new(Vec::new()),
            wakers: Mutex::new(Vec::new()),
            event_sink: Mutex::new(None),
            vcpus: Mutex::new(Vec::new()),
            parked: Mutex::new(0),
            parked_cv: Condvar::new(),
            ram: Mutex::new(None),
            snapshot: Mutex::new(None),
            snapshot_op: Mutex::new(()),
            mch: Mutex::new(None),
            serials: Mutex::new(Vec::new()),
            serial_clock: Mutex::new((std::time::Instant::now(), false)),
            chipset: Mutex::new(None),
            irq_wiring: std::sync::OnceLock::new(),
            vga: Mutex::new(None),
            sound: Mutex::new(None),
            virtual_display: Mutex::new(None),
            window_display: Mutex::new(None),
            window_pump: Mutex::new(None),
            balloon: std::sync::OnceLock::new(),
            serial_log: std::sync::OnceLock::new(),
            xhci: Mutex::new(None),
            dwc2: Mutex::new(None),
            usb_hotplug: std::sync::atomic::AtomicBool::new(false),
            usb_attachments: Mutex::new(Vec::new()),
            optical: Mutex::new(Vec::new()),
            pflash: Mutex::new(None),
            tpm: Mutex::new(None),
            smi_fwcfg: Mutex::new(None),
            pending_smis: Mutex::new(std::collections::BTreeSet::new()),
            smi_delivery: Condvar::new(),
            reset_description: Mutex::new(None),
            reset_state: Mutex::new(None),
            reset_pending: std::sync::atomic::AtomicBool::new(false),
            legacy_reset_control: Mutex::new(0),
        })
    }

    /// Set the sink machine events are broadcast through (the control
    /// server). Must be set before vCPUs start.
    pub fn set_event_sink(&self, sink: EventSink) {
        *self.event_sink.lock() = Some(sink);
    }

    pub(crate) fn emit(&self, event: Event) {
        if let Some(sink) = self.event_sink.lock().as_ref() {
            sink(event);
        }
    }

    pub(crate) fn finalized(&self) -> bool {
        self.finalized.load(std::sync::atomic::Ordering::Acquire)
    }

    fn final_event(&self, reason: vmlab_hv_proto::control::ProcessExitReason, errors: Vec<String>) {
        self.emit(Event::Exiting {
            code: reason.exit_code(),
            reason,
            error_chain: errors,
        });
    }

    fn try_final_event(
        &self,
        reason: vmlab_hv_proto::control::ProcessExitReason,
        errors: Vec<String>,
    ) {
        if let Some(sink) = self.event_sink.try_lock().and_then(|s| s.clone()) {
            sink(Event::Exiting {
                code: reason.exit_code(),
                reason,
                error_chain: errors,
            });
        }
    }

    pub(crate) fn set_reset_description(&self, desc: vmlab_hv_proto::machine::MachineDescription) {
        *self.reset_description.lock() = Some(desc);
    }

    #[track_caller]
    pub(crate) fn request_reset(&self) {
        log::debug!("reset requested at {}", std::panic::Location::caller());
        if self
            .reset_description
            .lock()
            .as_ref()
            .is_none_or(|desc| desc.exit_on_reset)
        {
            self.request_exit(ExitReason::Shutdown(ShutdownReason::GuestReset));
            return;
        }
        self.reset_pending
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.kick_all();
        self.state_cv.notify_all();
    }

    /// Whether a guest reset waits for the events thread. It is machine
    /// state: a snapshot records it and a load replaces it.
    pub(crate) fn reset_pending(&self) -> bool {
        self.reset_pending.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Replace the pending guest reset with the one a snapshot recorded. The
    /// caller holds the snapshot-op lock and has every vCPU parked.
    pub(crate) fn restore_reset_pending(&self, pending: bool) {
        self.reset_pending
            .store(pending, std::sync::atomic::Ordering::SeqCst);
    }

    fn service_reset(&self) {
        let Some(_op) = self.snapshot_op.try_lock() else {
            return;
        };
        self.service_reset_locked();
    }

    /// Run a pending guest reset. The caller holds the snapshot-op lock.
    pub(crate) fn service_reset_locked(&self) {
        if !self.reset_pending.load(std::sync::atomic::Ordering::SeqCst) || self.exited() {
            return;
        }
        let result = (|| {
            let was = self.stop_for_snapshot(std::time::Duration::from_secs(10))?;
            self.reset_pending
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if self.exited() {
                return Ok(());
            }
            if let Some(virt) = self.virt.get() {
                virt.reset(self)?;
            } else if let Some(riscv) = self.riscv.get() {
                riscv.reset(self)?;
            } else {
                let mut reset = self.reset_state.lock();
                reset
                    .as_mut()
                    .ok_or("machine has no reset state")?
                    .reset(self, self.reset_description.lock().as_ref())?;
            }
            if !self.exited() {
                self.emit(Event::Reset);
                self.finish_snapshot(if was == RunState::Paused {
                    crate::snapshot::format::RUN_PAUSED
                } else {
                    crate::snapshot::format::RUN_RUNNING
                });
            }
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            self.request_exit(ExitReason::Error(format!("system reset: {error}")));
        }
    }

    /// The ACPI PM block of a direct-kernel machine as a snapshot section.
    /// A firmware machine has none: its block is the LPC's, and `pm` is on no
    /// bus there.
    pub(crate) fn save_direct_kernel_pm(&self) -> Result<Option<(String, Vec<u8>)>, String> {
        use vmlab_hv_devices::Snapshot;
        if self.chipset.lock().is_some() {
            return Ok(None);
        }
        let pm = self.pm.lock();
        let state = pm.save_state().map_err(|e| e.to_string())?;
        Ok(Some((pm.state_id(), state)))
    }

    /// Put a saved PM block back. A firmware machine ignores the section.
    pub(crate) fn restore_direct_kernel_pm(&self, state: &[u8]) -> Result<(), String> {
        use vmlab_hv_devices::Snapshot;
        if self.chipset.lock().is_some() {
            return Ok(());
        }
        self.pm
            .lock()
            .restore_state(state)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn reset_platform(&self) {
        use vmlab_hv_devices::Resettable;
        let _ = self.pm.lock().reset();
        self.sleep_signal.take();
        self.pending_smis.lock().clear();
        *self.legacy_reset_control.lock() = 0;
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.power.lock().take();
            chipset.error.lock().take();
        }
    }

    pub(crate) fn legacy_reset_control(&self) -> Option<u8> {
        self.chipset
            .lock()
            .is_none()
            .then(|| *self.legacy_reset_control.lock())
    }

    pub(crate) fn restore_legacy_reset_control(&self, value: u8) {
        if self.chipset.lock().is_none() {
            *self.legacy_reset_control.lock() = value;
        }
    }

    // ---- host USB passthrough ------------------------------------------

    /// Whether the machine is a Raspberry Pi (phase raspi).
    pub(crate) fn is_raspi(&self) -> bool {
        self.virt.get().is_some_and(|virt| virt.raspi.is_some())
    }

    /// Unplug or plug back the USB network adapter of an Apple machine's
    /// type C port (card #1555), confirming an unplug with
    /// `device_deleted`. `None` on another machine.
    pub(crate) fn typec_plug(
        &self,
        id: &str,
        plugged: bool,
    ) -> Option<Result<(), (vmlab_hv_proto::control::ErrorCode, String)>> {
        let apple = self.virt.get()?.apple.as_ref()?;
        let result = apple.typec_plug(id, plugged);
        if result.is_ok() && !plugged {
            self.emit(Event::DeviceDeleted { id: id.to_owned() });
        }
        Some(result)
    }

    /// Whether hot-plug commands may run: the description asked for the
    /// `usbx` controller.
    pub(crate) fn usb_hotplug(&self) -> bool {
        self.usb_hotplug.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The first free root port for a device of `speed`: SuperSpeed
    /// devices belong on ports 1..4, others on 5..8.
    fn free_usb_port(
        &self,
        speed: UsbSpeed,
        controller: &vmlab_hv_devices::usb::XhciController,
    ) -> Option<u8> {
        let attached: std::collections::HashSet<u8> =
            self.usb_attachments.lock().iter().map(|a| a.port).collect();
        let candidates: &[u8] = if speed == UsbSpeed::Super {
            &[1, 2, 3, 4]
        } else {
            &[5, 6, 7, 8]
        };
        candidates
            .iter()
            .copied()
            .find(|&port| !attached.contains(&port) && controller.port_free(port))
    }

    /// Attach a host device built by `open`. The controller picks the root
    /// port by protocol; the id is vmlab's qdev id. Returns the guest port.
    pub(crate) fn attach_usb(
        &self,
        id: &str,
        hostbus: u16,
        hostaddr: u16,
        hostport: &str,
        open: &dyn Fn() -> Result<Box<dyn UsbDevice>, String>,
    ) -> Result<u8, (vmlab_hv_proto::control::ErrorCode, String)> {
        use vmlab_hv_proto::control::ErrorCode;
        if self.exited() {
            return Err((ErrorCode::InvalidState, "machine has exited".into()));
        }
        if !self.usb_hotplug() {
            return Err((
                ErrorCode::Unsupported,
                "this machine has no USB passthrough controller: set usb = true and restart it"
                    .into(),
            ));
        }
        if self.usb_attachments.lock().iter().any(|a| a.id == id) {
            return Err((
                ErrorCode::Unsupported,
                format!("a USB device with id {id:?} is already attached"),
            ));
        }
        let Some(controller_arc) = self.xhci.lock().clone() else {
            return Err((ErrorCode::Internal, "the USB controller is gone".into()));
        };
        // Open and take over the host device before touching the guest's
        // view: a claim failure returns the device to the host inside the
        // backend and never reaches the controller. The open blocks (the
        // claim waits for the host driver to let go), so it runs before
        // the controller lock is taken: the guest, the poll and
        // `device_del` all need that lock (review usb.md F4).
        let device = open().map_err(|message| (ErrorCode::Internal, message))?;
        let speed = device.speed();
        let mut device = Some(device);
        let mut controller = controller_arc.lock();
        let attached = (|| {
            // Exit can drain the controller while the host open blocks.
            if self.exited() {
                return Err((ErrorCode::InvalidState, "machine has exited".into()));
            }
            // Again, under the lock: another attach of the same id can
            // have finished while this one was opening.
            if self.usb_attachments.lock().iter().any(|a| a.id == id) {
                return Err((
                    ErrorCode::Unsupported,
                    format!("a USB device with id {id:?} is already attached"),
                ));
            }
            let Some(port) = self.free_usb_port(speed, &controller) else {
                return Err((
                    ErrorCode::Unsupported,
                    "no free USB root port for this device".into(),
                ));
            };
            let device = device.take().expect("the device is attached once");
            controller
                .attach(port, device)
                .map_err(|e| (ErrorCode::Internal, e.to_string()))?;
            self.usb_attachments.lock().push(UsbAttachment {
                id: id.to_owned(),
                port,
                hostbus,
                hostaddr,
                hostport: hostport.to_owned(),
            });
            Ok(port)
        })();
        drop(controller);
        // A refused device goes back to the host here, after the lock: the
        // drop of a host backend makes usbdevfs calls that block.
        drop(device);
        attached
    }

    /// Whether the machine has a CD-ROM drive for `eject_media`.
    pub(crate) fn has_optical(&self) -> bool {
        !self.optical.lock().is_empty()
    }

    /// Empty the CD-ROM with disk id `id` whatever the guest locked, leaving
    /// its tray closed. An already empty drive is success.
    pub(crate) fn eject_media(
        &self,
        id: &str,
    ) -> Result<(), (vmlab_hv_proto::control::ErrorCode, String)> {
        use vmlab_hv_proto::control::ErrorCode;
        let optical = self.optical.lock();
        let Some((_, slot)) = optical.iter().find(|(drive, _)| drive == id) else {
            return Err((
                ErrorCode::DeviceNotFound,
                format!("no CD-ROM with id {id:?}"),
            ));
        };
        let ejected = match slot {
            OpticalSlot::Ahci { controller, port } => controller.lock().force_eject_media(*port),
            OpticalSlot::Ide {
                controller,
                channel,
                unit,
            } => controller.lock().force_eject_media(*channel, *unit),
        };
        ejected
            .map(drop)
            .map_err(|e| (ErrorCode::Internal, format!("CD-ROM {id:?}: {e}")))
    }

    /// Put the read-only raw image at `path` into the CD-ROM with disk id
    /// `id` whatever the guest locked, in place of its medium. The guest
    /// sees the media change. An image that does not open, or is no
    /// CD-ROM medium, leaves the drive as it was.
    pub(crate) fn change_media(
        &self,
        id: &str,
        path: &std::path::Path,
    ) -> Result<(), (vmlab_hv_proto::control::ErrorCode, String)> {
        use vmlab_hv_proto::control::ErrorCode;
        let optical = self.optical.lock();
        let Some((_, slot)) = optical.iter().find(|(drive, _)| drive == id) else {
            return Err((
                ErrorCode::DeviceNotFound,
                format!("no CD-ROM with id {id:?}"),
            ));
        };
        let image = vmlab_disk::open(path, vmlab_disk::Format::Raw, true)
            .map_err(|e| e.to_string())
            .and_then(|image| {
                vmlab_hv_devices::ata::validate_cdrom_media(image.as_ref())
                    .map(|()| image)
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| {
                (
                    ErrorCode::InvalidArgument,
                    format!("CD-ROM {id:?}: medium {}: {e}", path.display()),
                )
            })?;
        let changed = match slot {
            OpticalSlot::Ahci { controller, port } => {
                let mut controller = controller.lock();
                controller
                    .force_eject_media(*port)
                    .and_then(|_| controller.insert_media(*port, image))
            }
            OpticalSlot::Ide {
                controller,
                channel,
                unit,
            } => {
                let mut controller = controller.lock();
                controller
                    .force_eject_media(*channel, *unit)
                    .and_then(|_| controller.insert_media(*channel, *unit, image))
            }
        };
        changed.map_err(|e| (ErrorCode::Internal, format!("CD-ROM {id:?}: {e}")))
    }

    /// Detach the device with qdev id `id`, returning it to the host: the
    /// backend's drop releases the interfaces and rebinds the host driver.
    pub(crate) fn detach_usb(&self, id: &str) -> Result<u8, vmlab_hv_proto::control::ErrorCode> {
        let Some(controller) = self.xhci.lock().clone() else {
            return Err(vmlab_hv_proto::control::ErrorCode::Internal);
        };
        let mut controller = controller.lock();
        let mut attachments = self.usb_attachments.lock();
        let Some(index) = attachments.iter().position(|a| a.id == id) else {
            return Err(vmlab_hv_proto::control::ErrorCode::DeviceNotFound);
        };
        let port = attachments.remove(index).port;
        let detached = controller.detach(port);
        drop(attachments);
        drop(controller);
        // Either the detach handed back the backend, whose drop rebinds the
        // host driver, or the port was already empty (host unplug drained
        // it); either way the device is back on the host.
        drop(detached);
        self.emit(Event::DeviceDeleted { id: id.to_owned() });
        Ok(port)
    }

    /// Return only passthrough devices, without per-device events. Control
    /// handles and PCI bus references may outlive the machine's exit.
    fn return_usb_on_exit(&self) {
        let Some(controller) = self.xhci.lock().clone() else {
            return;
        };
        let detached: Vec<_> = {
            let mut controller = controller.lock();
            self.usb_attachments
                .lock()
                .drain(..)
                .map(|attachment| controller.detach(attachment.port))
                .collect()
        };
        // HostUsbDevice::drop can block while reconnecting the host driver.
        drop(detached);
    }

    /// Detach attachments whose host device went away, emitting
    /// `device_deleted` for each. Called from the poll path.
    pub(crate) fn detach_lost_usb(&self) {
        let lost: Vec<UsbAttachment> = {
            let Some(controller) = self.xhci.lock().clone() else {
                return;
            };
            let ports = controller.lock().lost_ports();
            if ports.is_empty() {
                return;
            }
            self.usb_attachments
                .lock()
                .iter()
                .filter(|a| ports.contains(&a.port))
                .cloned()
                .collect()
        };
        for attachment in lost {
            let _ = self.detach_usb(&attachment.id);
        }
    }

    // ---- vCPU registry -------------------------------------------------

    pub(crate) fn register_vcpu(&self, tid: libc::pthread_t) {
        self.kicks.lock().push(tid);
    }

    pub(crate) fn unregister_vcpu(&self, tid: libc::pthread_t) {
        self.kicks.lock().retain(|t| *t != tid);
    }

    pub(crate) fn register_kick(&self, id: u8, kick: crate::vcpu::Kick) {
        match kick {
            crate::vcpu::Kick::Signal(tid) => self.register_vcpu(tid),
            crate::vcpu::Kick::Wake(waker) => self.wakers.lock().push((id, waker)),
        }
    }

    pub(crate) fn unregister_kick(&self, id: u8, kick: &crate::vcpu::Kick) {
        match kick {
            crate::vcpu::Kick::Signal(tid) => self.unregister_vcpu(*tid),
            crate::vcpu::Kick::Wake(_) => self.wakers.lock().retain(|(vcpu, _)| *vcpu != id),
        }
    }

    fn kick_all(&self) {
        let tids = self.kicks.lock();
        for &tid in tids.iter() {
            // SAFETY: pthread_kill(3) with a registered signal number on a
            // thread id from the registry; stale ids cannot exist because
            // unregister runs before the thread exits.
            unsafe {
                libc::pthread_kill(tid, libc::SIGUSR1);
            }
        }
        drop(tids);
        for (_, waker) in self.wakers.lock().iter() {
            waker.kick();
        }
    }

    // ---- run state -----------------------------------------------------

    pub fn status(&self) -> RunState {
        if self.exit.lock().is_some() {
            return RunState::ShuttingDown;
        }
        *self.state.lock()
    }

    /// Whether a vCPU thread may enter KVM_RUN.
    pub(crate) fn should_run(&self) -> bool {
        if self.exit.lock().is_some() {
            return false;
        }
        *self.state.lock() == RunState::Running
            && !self.reset_pending.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn should_run_vcpu(&self, id: u8) -> bool {
        if self.exit.lock().is_some() {
            return false;
        }
        !self.reset_pending.load(std::sync::atomic::Ordering::SeqCst)
            && self.powered(id)
            && ((*self.state.lock() == RunState::Running && self.debugger.allowed(id))
                || self.debugger.stepping(id))
    }

    /// Whether the vCPU `id` is on. A CPU of `virt` is off until PSCI turns
    /// it on, and after it turned itself off.
    fn powered(&self, id: u8) -> bool {
        self.virt.get().is_none_or(|virt| virt.powered(id))
    }

    /// Wake the parked vCPUs for them to look at the machine state again.
    pub(crate) fn wake_parked(&self) {
        let _state = self.state.lock();
        self.state_cv.notify_all();
    }

    /// How many vCPUs the machine has.
    fn vcpu_count(&self) -> usize {
        match (self.virt.get(), self.riscv.get()) {
            (Some(virt), _) => virt.vcpus(),
            (None, Some(riscv)) => riscv.vcpus(),
            (None, None) => self.vcpus.lock().len(),
        }
    }

    /// The chipset's fixed MMIO, for a machine that decodes its own map.
    pub(crate) fn mmio_bus(&self) -> &MmioBus {
        &self.mmio_bus
    }

    /// Whether `addr` is in a range that holds PCI BARs.
    pub(crate) fn pci_window(&self, addr: u64) -> bool {
        let ((b32, e32), (b64, e64)) = self.pci_windows;
        (b32 <= addr && addr < e32) || (b64 <= addr && addr < e64)
    }

    pub(crate) fn debug_wake(&self) {
        self.state_cv.notify_all();
    }

    /// Called by the exiting vCPU without taking the snapshot-operation lock.
    pub(crate) fn debug_stop(&self) {
        self.debugger.cancel_step();
        *self.state.lock() = RunState::Paused;
        self.clock_running(false);
        self.kick_all();
        self.state_cv.notify_all();
        self.emit(Event::Stopped);
    }

    /// Block until the machine runs again or exits; called by parked vCPU
    /// threads. Parking is counted in `parked` so a snapshot can wait for
    /// every vCPU to leave KVM_RUN before it reads machine state.
    pub(crate) fn park(&self, id: u8) {
        use vmlab_hv_tcg_aarch64::track;
        let _stands = track::enter(track::What::Parked, 0);
        {
            let mut parked = self.parked.lock();
            *parked += 1;
            self.parked_cv.notify_all();
        }
        let mut state = self.state.lock();
        while (((*state != RunState::Running || !self.debugger.allowed(id))
            && !self.debugger.stepping(id))
            || self.reset_pending.load(std::sync::atomic::Ordering::SeqCst)
            || !self.powered(id))
            && self.exit.lock().is_none()
        {
            self.state_cv.wait(&mut state);
        }
        drop(state);
        let mut parked = self.parked.lock();
        *parked -= 1;
        self.parked_cv.notify_all();
    }

    /// Wait until every vCPU thread has parked, or the machine exits.
    /// Errors after `timeout` so a wedged guest cannot hang the caller.
    pub(crate) fn wait_quiesced(&self, timeout: std::time::Duration) -> Result<(), String> {
        let deadline = std::time::Instant::now() + timeout;
        let mut parked = self.parked.lock();
        loop {
            let total = self.vcpu_count();
            if self.exit.lock().is_some() || *parked >= total {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "only {parked} of {total} vCPUs quiesced within {timeout:?}"
                ));
            }
            // A signal delivered just before KVM_RUN can be consumed before
            // the ioctl blocks. Retry while waiting for every vCPU to park.
            self.kick_all();
            self.parked_cv
                .wait_for(&mut parked, std::time::Duration::from_millis(1));
        }
    }

    /// Register what snapshots need; the builder calls this once.
    pub(crate) fn set_snapshot_registry(&self, registry: Arc<crate::snapshot::SnapshotRegistry>) {
        *self.snapshot.lock() = Some(registry);
    }

    /// The machine's snapshot registry, when the machine is built.
    pub(crate) fn snapshot_registry(&self) -> Option<Arc<crate::snapshot::SnapshotRegistry>> {
        self.snapshot.lock().clone()
    }

    /// Flush every writable disk: cached qcow2 metadata (L2 tables, refcount
    /// blocks) goes to the file, then the file is synced. The stop paths call
    /// this after the vCPUs are joined. Without it, writes made after the
    /// guest's last FLUSH leave their data clusters in the file but unmapped
    /// (VML-107). Returns the disks that failed, with the error.
    pub(crate) fn flush_disks(&self) -> Vec<(String, vmlab_disk::Error)> {
        let Some(registry) = self.snapshot_registry() else {
            return Vec::new();
        };
        registry
            .disks
            .iter()
            .filter(|disk| disk.writable)
            .filter_map(|disk| {
                disk.image
                    .lock()
                    .flush()
                    .err()
                    .map(|error| (disk.id.clone(), error))
            })
            .collect()
    }

    /// Guest RAM, when the machine is assembled.
    pub(crate) fn ram(&self) -> Option<Arc<GuestRam>> {
        self.ram.lock().clone()
    }

    /// Take the snapshot-operation lock; save and load hold it across the
    /// whole operation so run-state changes cannot interleave.
    pub(crate) fn begin_snapshot(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.snapshot_op.lock()
    }

    /// Whether a snapshot operation (or another holder of its lock) has the
    /// machine now. A load puts the clock back before the devices, so a
    /// device polled in between counts from a time that is not its own.
    pub(crate) fn snapshot_busy(&self) -> bool {
        self.snapshot_op.is_locked()
    }

    /// Pause the vCPUs and wait until every one has left KVM_RUN. Returns
    /// the run state the machine had, for the header and for
    /// [`VmShared::finish_snapshot`]. The caller holds the snapshot-op
    /// lock.
    pub(crate) fn stop_for_snapshot(
        &self,
        timeout: std::time::Duration,
    ) -> Result<RunState, String> {
        let was = {
            let mut state = self.state.lock();
            match *state {
                RunState::ShuttingDown => return Err("the machine is shutting down".into()),
                RunState::Running => {
                    *state = RunState::Paused;
                    RunState::Running
                }
                was => was,
            }
        };
        if was == RunState::Running {
            self.clock_running(false);
            self.kick_all();
            self.state_cv.notify_all();
            self.emit(Event::Stopped);
        }
        self.wait_quiesced(timeout)
            .map_err(|e| format!("pausing for a snapshot: {e}"))?;
        // The system counter of a sleeping Apple M1 goes on (card #3118):
        // it stands still for the snapshot.
        if was == RunState::Suspended
            && let Some(virt) = self.virt.get()
        {
            virt.clock_running(false);
        }
        Ok(was)
    }

    /// Leave the machine in the run state a snapshot recorded: paused
    /// snapshots stay paused, running ones resume, suspended ones hang back
    /// in S3. The caller holds the snapshot-op lock.
    pub(crate) fn finish_snapshot(&self, run_code: u8) {
        self.display_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.sync_pirqs();
        }
        match run_code {
            crate::snapshot::format::RUN_RUNNING => {
                let mut state = self.state.lock();
                if *state == RunState::Paused {
                    *state = RunState::Running;
                    drop(state);
                    self.clock_running(true);
                    self.state_cv.notify_all();
                    self.emit(Event::Resumed);
                }
            }
            crate::snapshot::format::RUN_SUSPENDED => {
                let mut state = self.state.lock();
                if *state == RunState::Paused {
                    *state = RunState::Suspended;
                    drop(state);
                    self.state_cv.notify_all();
                }
            }
            _ => {}
        }
        if self.status() == RunState::Suspended
            && let Some(virt) = self.virt.get()
        {
            virt.clock_sleeps();
        }
    }

    /// The PCI root's BAR state: programmed addresses and mid-sizing
    /// flags, per slot, in registration order.
    pub(crate) fn save_pci_bars(&self) -> Vec<(u8, Vec<(u64, bool)>)> {
        self.pci_root.lock().save_bar_states()
    }

    /// Restore the PCI root's BAR state from its snapshot section.
    pub(crate) fn restore_pci_bars(&self, bytes: &[u8]) -> Result<(), String> {
        let states: Vec<(u8, Vec<(u64, bool)>)> =
            serde_json::from_slice(bytes).map_err(|e| format!("pci-root state: {e}"))?;
        self.pci_root.lock().restore_bar_states(&states)?;
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.sync_pirqs();
        }
        Ok(())
    }

    /// Whether the machine has an exit reason.
    pub(crate) fn exited(&self) -> bool {
        self.exit.lock().is_some()
    }

    /// Block until the machine exits; returns the reason.
    pub(crate) fn wait_exit(&self) -> ExitReason {
        let mut exit = self.exit.lock();
        loop {
            if self
                .exit_announced
                .load(std::sync::atomic::Ordering::Acquire)
                && let Some(reason) = exit.clone()
            {
                return reason;
            }
            self.exit_cv.wait(&mut exit);
        }
    }

    /// Stop the machine for good, from any thread, exactly once.
    pub(crate) fn request_exit(&self, reason: ExitReason) {
        {
            let mut exit = self.exit.lock();
            if exit.is_some() {
                return;
            }
            *exit = Some(reason.clone());
        }
        *self.state.lock() = RunState::ShuttingDown;
        self.clock_running(false);
        self.state_cv.notify_all();
        self.kick_all();
        match reason {
            ExitReason::Shutdown(shutdown) => self.emit(Event::Shutdown { reason: shutdown }),
            ExitReason::HostSignal(_) => self.emit(Event::Shutdown {
                reason: ShutdownReason::HostRequest,
            }),
            _ => {}
        }
        // Waiters must not finalize before the legacy event is delivered.
        // Take the condition's mutex while publishing to avoid a lost wakeup.
        let _exit = self.exit.lock();
        self.exit_announced
            .store(true, std::sync::atomic::Ordering::Release);
        self.exit_cv.notify_all();
    }

    pub(crate) fn take_guest_sleep(&self) -> Option<SleepState> {
        let sleep = self.sleep_signal.take()?;
        match sleep {
            // The PM device folds S4 into S5 already; treat it the same if
            // it ever surfaces.
            SleepState::S4 | SleepState::S5 => {
                self.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown))
            }
            SleepState::S3 => {
                self.suspend_guest_when(|| true);
            }
        }
        Some(sleep)
    }

    /// The guest of a running machine went to sleep with its RAM kept, when
    /// `down` says so; emits `suspend`. `down` takes off what the sleep
    /// takes off, with the state locked: no pause comes between that and the
    /// state, or a later resume would find a running machine with nothing
    /// that runs or wakes (card #3105).
    pub(crate) fn suspend_guest_when(&self, down: impl FnOnce() -> bool) -> bool {
        let mut state = self.state.lock();
        if *state != RunState::Running || !down() {
            return false;
        }
        *state = RunState::Suspended;
        drop(state);
        self.clock_sleeps();
        self.kick_all();
        self.state_cv.notify_all();
        self.emit(Event::Suspend);
        true
    }

    /// A device of the machine wakes the sleeping guest; emits `wakeup`.
    pub(crate) fn wake_guest(&self) {
        let mut state = self.state.lock();
        if *state == RunState::Suspended {
            *state = RunState::Running;
            drop(state);
            self.woken();
        }
    }

    /// The state went from suspended to running: the machine follows.
    fn woken(&self) {
        self.clock_running(true);
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.lpc.lock().wakeup();
        }
        if let Some(virt) = self.virt.get() {
            virt.wake(self);
        }
        self.state_cv.notify_all();
        self.emit(Event::Wakeup);
    }

    // ---- dispatch (called from vCPU threads) ---------------------------

    pub(crate) fn io_read(&self, port: u16, data: &mut [u8]) {
        if Self::crosses_rtc_boundary(port, data.len()) {
            for (i, byte) in data.iter_mut().enumerate() {
                self.dispatch_io_read(port + i as u16, std::slice::from_mut(byte));
            }
            return;
        }
        if matches!(port, 0x2f8..=0x2ff | 0x3f8..=0x3ff) {
            self.advance_serials(None);
        }
        self.dispatch_io_read(port, data);
    }

    // Firmware RTC decode sits ahead of IoBus. Route each lane of a
    // crossing access independently so the RTC never sees an out-of-range offset.
    fn crosses_rtc_boundary(port: u16, len: usize) -> bool {
        let end = usize::from(port) + len;
        (port < 0x70 && end > 0x70) || ((0x70..0x78).contains(&port) && end > 0x78)
    }

    /// Whether an I/O BAR may answer `port`. The guest can place one
    /// anywhere `PCI0._CRS` offers, which includes ports below the
    /// allocator's base. There a fixed device on the port bus keeps its
    /// ports, so a BAR moved over one does not take them.
    fn pci_decodes_port(&self, port: u16) -> bool {
        // The legacy POST and alternate I/O delay ports stay on the ISA side
        // even on a machine without an ISA bridge.
        port >= IO_ALLOC_BASE || (!matches!(port, 0x80 | 0x84) && !self.io_bus.covers(port))
    }

    fn dispatch_io_read(&self, port: u16, data: &mut [u8]) {
        if matches!(port, 0x1f0 | 0x170) {
            self.io_bus.read_fifo(port, data);
            return;
        }
        if self.chipset.lock().is_none() && data.len() == 1 && matches!(port, 0xcf9 | 0x64) {
            data[0] = if port == 0xcf9 {
                *self.legacy_reset_control.lock()
            } else {
                0
            };
            return;
        }
        if matches!(port, 0x3b0..=0x3df | 0x1ce..=0x1d0)
            && let Some(vga) = self.vga.lock().as_ref()
        {
            vga.io_read(port, data);
            return;
        }
        if let Some(chipset) = self.chipset.lock().as_ref()
            && chipset.io_read(port, data)
        {
            return;
        }
        if self.pci_decodes_port(port) && PciRoot::read_io(&self.pci_root, port, data) {
            return;
        }
        self.io_bus.read(port, data);
    }

    pub(crate) fn io_write(&self, port: u16, data: &[u8]) {
        if Self::crosses_rtc_boundary(port, data.len()) {
            for (i, byte) in data.iter().enumerate() {
                self.dispatch_io_write(port + i as u16, std::slice::from_ref(byte));
            }
            return;
        }
        self.dispatch_io_write(port, data);
    }

    fn dispatch_io_write(&self, port: u16, data: &[u8]) {
        if matches!(port, 0x2f8..=0x2ff | 0x3f8..=0x3ff) {
            self.advance_serials(None);
        }
        if matches!(port, 0x1f0 | 0x170) {
            self.io_bus.write_fifo(port, data);
            return;
        }
        if self.chipset.lock().is_none() && data.len() == 1 {
            if port == 0xcf9 {
                let mut control = self.legacy_reset_control.lock();
                let reset = *control & 4 == 0 && data[0] & 4 != 0;
                *control = data[0] & 0x0e;
                drop(control);
                if reset {
                    self.request_reset();
                }
                return;
            }
            if port == 0x64 && data[0] == 0xfe {
                self.request_reset();
                return;
            }
        }
        // KVM services guest PIT programming inside KVM_RUN. Drain those
        // runs before the chipset reads and replaces the PIT state.
        let pit_update = port == 0x61 && self.chipset.lock().is_some();
        let memory_mapping_update = ((0xcfc..=0xcff).contains(&port)
            || (matches!(port, 0x60 | 0x64 | 0x92)
                && self
                    .ram
                    .lock()
                    .as_ref()
                    .is_some_and(|ram| ram.a20.is_some())))
            && self.mch.lock().is_some();
        let _memory_update = (pit_update || memory_mapping_update).then(|| self.memory_update());
        if matches!(port, 0x3b0..=0x3df | 0x1ce..=0x1d0)
            && let Some(vga) = self.vga.lock().as_ref()
        {
            vga.io_write(port, data);
            return;
        }
        let handled = self
            .chipset
            .lock()
            .as_ref()
            .is_some_and(|chipset| chipset.io_write(port, data));
        if handled {
            if memory_mapping_update && let Err(error) = self.sync_vga_mapping() {
                self.request_exit(ExitReason::Error(error.to_string()));
            }
            self.poll_chipset();
            return;
        }
        if self.pci_decodes_port(port) && PciRoot::write_io(&self.pci_root, port, data) {
            let error = if self.mapped_bars() {
                PciRoot::take_error(&self.pci_root)
            } else {
                None
            };
            if let Some(error) = error {
                self.request_exit(ExitReason::Error(error));
            }
            self.take_guest_sleep();
            return;
        }
        self.io_bus.write(port, data);
        if self.mapped_bars()
            && let Some(error) = PciRoot::take_error(&self.pci_root)
        {
            self.request_exit(ExitReason::Error(error));
        }
        if memory_mapping_update && let Err(error) = self.sync_vga_mapping() {
            self.request_exit(ExitReason::Error(error.to_string()));
        }
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.sync_pirqs();
        }
        if let Some(mch) = self.mch.lock().as_ref()
            && let Some(error) = mch.lock().error.take()
        {
            self.request_exit(ExitReason::Error(error));
        }
        self.take_guest_sleep();
    }

    pub(crate) fn mmio_read(&self, addr: u64, data: &mut [u8]) {
        let addr = self.cpu_address(addr);
        let ecam = self.ecam_offset(addr);
        if ecam.is_none() {
            self.advance_chipset();
        }
        if (0xa0000..0xc0000).contains(&addr)
            && let Some(vga) = self.vga.lock().as_ref()
        {
            vga.legacy_read(addr - 0xa0000, data);
            return;
        }
        if let Some(offset) = ecam {
            use vmlab_hv_devices::BusDevice;
            crate::pci::PciEcam::new(self.pci_root.clone()).read(offset, data);
            return;
        }
        if self.in_pci_window(addr) && PciRoot::read_mmio(&self.pci_root, addr, data) {
            return;
        }
        self.mmio_bus.read(addr, data);
    }
    pub(crate) fn mmio_write(&self, addr: u64, data: &[u8]) {
        let addr = self.cpu_address(addr);
        let ecam = self.ecam_offset(addr);
        let indirect = ecam.is_some_and(|offset| self.virtio_config_io(offset, data.len()));
        if !indirect {
            self.advance_chipset();
        }
        if (0xa0000..0xc0000).contains(&addr)
            && let Some(vga) = self.vga.lock().as_ref()
        {
            vga.legacy_write(addr - 0xa0000, data);
            return;
        }
        if let Some(offset) = ecam {
            let _memory_update = (!indirect).then(|| self.memory_update());
            use vmlab_hv_devices::BusDevice;
            crate::pci::PciEcam::new(self.pci_root.clone()).write(offset, data);
            if self.mapped_bars()
                && let Some(error) = PciRoot::take_error(&self.pci_root)
            {
                self.request_exit(ExitReason::Error(error));
            }
            if _memory_update.is_some()
                && let Err(error) = self.sync_vga_mapping()
            {
                self.request_exit(ExitReason::Error(error.to_string()));
            }
            if !indirect && let Some(chipset) = self.chipset.lock().as_ref() {
                chipset.sync_pirqs();
            }
            return;
        }
        if self.in_pci_window(addr) && PciRoot::write_mmio(&self.pci_root, addr, data) {
            let error = if self.vfio.lock().is_empty() {
                None
            } else {
                PciRoot::take_error(&self.pci_root)
            };
            if let Some(error) = error {
                self.request_exit(ExitReason::Error(error));
            }
            return;
        }
        // An HPET general-configuration write can replace KVM's PIT state.
        let _pit_update = (addr < 0xfed00018
            && addr.saturating_add(data.len() as u64) > 0xfed00010
            && self.chipset.lock().is_some())
        .then(|| self.memory_update());
        self.mmio_bus.write(addr, data);
    }

    pub(crate) fn flash_address(&self, addr: u64) -> bool {
        (vmlab_hv_devices::pflash::BASE..1 << 32).contains(&addr) && self.pflash.lock().is_some()
    }

    pub(crate) fn write_flash(&self, addr: u64, data: &[u8], in_smm: bool) {
        if let Some(flash) = self.pflash.lock().as_ref()
            && let Err(e) =
                flash
                    .lock()
                    .write_access(addr - vmlab_hv_devices::pflash::BASE, data, in_smm)
        {
            self.request_exit(ExitReason::Error(e.to_string()));
        }
    }

    /// Whether PCI decode may claim `addr`. With an MCH the guest places BARs
    /// anywhere, but the chipset's fixed MMIO (the PAM range, the HPET, the
    /// TPM, the flash) decodes first, as it does on the real board: a ROM or
    /// BAR programmed over it does not take the access.
    fn in_pci_window(&self, addr: u64) -> bool {
        if self.mch.lock().is_some() {
            return !self.mmio_bus.covers(addr);
        }
        let ((b32, e32), (b64, e64)) = self.pci_windows;
        (b32 <= addr && addr < e32) || (b64 <= addr && addr < e64) || !self.vfio.lock().is_empty()
    }

    pub(crate) fn sync_vga_mapping(&self) -> Result<(), VmmError> {
        use vm_memory::{GuestAddress, GuestMemoryBackend};
        let Some(vga) = self
            .vga
            .lock()
            .clone()
            .filter(|vga| vga.has_linear_framebuffer())
        else {
            return Ok(());
        };
        // The PCI hole starts where this machine's low RAM stops: at 2 GiB
        // on q35, and at up to 3 GiB on pc. A framebuffer BAR that the guest
        // places over RAM is not mapped: KVM refuses overlapping slots, and
        // the BAR callbacks serve it as they serve any unmapped placement.
        let ram_regions = self
            .ram
            .lock()
            .as_ref()
            .map(|ram| ram.layout().regions.clone())
            .unwrap_or_default();
        let addresses = self.pci_root.lock().addresses();
        let id = vga.pci_id();
        let address = addresses.into_iter().find(|&(slot, function)| {
            PciRoot::read_config(&self.pci_root, 0, slot, function, 0) == id
        });
        let framebuffer = vga.framebuffer_bar();
        let (base, blob_base) = address.map_or((None, None), |(slot, function)| {
            let root = self.pci_root.lock();
            (
                root.memory_bar(slot, function, framebuffer),
                root.memory_bar(slot, function, 2),
            )
        });
        let base = base.filter(|base| {
            *base >= 0x80000000
                && *base + vga.framebuffer_size() as u64 <= 0xfec00000
                && ram_regions.iter().all(|&(ram_base, ram_size)| {
                    *base + vga.framebuffer_size() as u64 <= ram_base
                        || *base >= ram_base + ram_size
                })
        });
        let blob_base = blob_base.filter(|base| *base >= (1 << 32));
        vga.set_aperture_base(blob_base)?;
        let base = base.filter(|base| {
            self.cpu_address(1 << 20) == 1 << 20
                && self.ecam_offset(*base).is_none()
                && self
                    .ecam_offset(*base + vga.framebuffer_size() as u64 - 1)
                    .is_none()
        });
        let mut mapped = self.vga_mapping.lock();
        if *mapped == base {
            return Ok(());
        }
        let memory = vga.linear_framebuffer();
        let host = memory
            .get_host_address(GuestAddress(0))
            .map_err(|e| VmmError::Memory(e.to_string()))? as u64;
        for address_space in [0, 1 << 16] {
            if mapped.is_some() {
                let region = kvm_bindings::kvm_userspace_memory_region {
                    slot: address_space | 128,
                    ..Default::default()
                };
                // SAFETY: the caller has excluded all vCPUs through memory_update.
                unsafe { self.kvm.vm.set_user_memory_region(region) }
                    .map_err(|e| VmmError::ioctl("removing VGA framebuffer", e))?;
            }
            if let Some(base) = base {
                let region = kvm_bindings::kvm_userspace_memory_region {
                    slot: address_space | 128,
                    guest_phys_addr: base,
                    memory_size: vga.framebuffer_size() as u64,
                    userspace_addr: host,
                    flags: kvm_bindings::KVM_MEM_LOG_DIRTY_PAGES,
                };
                // SAFETY: VGA owns this page-aligned mapping for the VM lifetime;
                // all host accesses use volatile guest-memory operations.
                unsafe { self.kvm.vm.set_user_memory_region(region) }
                    .map_err(|e| VmmError::ioctl("mapping VGA framebuffer", e))?;
            }
        }
        *mapped = base;
        Ok(())
    }

    pub(crate) fn vga_framebuffer_dirty(&self) -> bool {
        self.vga_mapping.lock().is_some()
            && [128, (1 << 16) | 128].into_iter().any(|slot| {
                self.kvm
                    .vm
                    .get_dirty_log(slot, self.vga.lock().as_ref().unwrap().framebuffer_size())
                    .map_or(true, |bits| bits.into_iter().any(|word| word != 0))
            })
    }

    fn ecam_offset(&self, addr: u64) -> Option<u64> {
        let mch = self.mch.lock();
        let (base, size) = mch.as_ref()?.lock().ecam_window()?;
        addr.checked_sub(base).filter(|offset| *offset < size)
    }

    fn virtio_config_io(&self, offset: u64, len: usize) -> bool {
        // The captured transitional transports use 0x88..0x98 for indirect
        // BAR I/O. These accesses cannot change PAM, SMRAM or VGA mappings.
        // All other configuration writes retain the memory-update barrier.
        let register = (offset & 0xfff) as usize;
        if !(0x88..0x98).contains(&register) || len > 0x98 - register {
            return false;
        }
        let id = PciRoot::read_config(
            &self.pci_root,
            (offset >> 20) as u8,
            ((offset >> 15) & 31) as u8,
            ((offset >> 12) & 7) as u8,
            0,
        );
        matches!(id, 0x1000_1af4 | 0x1001_1af4 | 0x1003_1af4)
    }

    /// The guest sleeps: every clock of the machine stops, but what the
    /// sleep of an Apple M1 keeps on.
    fn clock_sleeps(&self) {
        self.clock_running_with(false, crate::virt::Virt::clock_sleeps);
    }

    fn clock_running(&self, running: bool) {
        self.clock_running_with(running, |virt| virt.clock_running(running));
    }

    fn clock_running_with(&self, running: bool, virt_clock: impl FnOnce(&crate::virt::Virt)) {
        if let Some(virt) = self.virt.get() {
            virt_clock(virt);
        }
        if let Some(riscv) = self.riscv.get() {
            riscv.clock_running(running);
        }
        self.advance_serials(Some(running));
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.set_running(running);
        }
    }

    fn advance_chipset(&self) {
        if let Some(chipset) = self.chipset.lock().as_ref() {
            chipset.advance();
        }
    }

    fn cpu_address(&self, addr: u64) -> u64 {
        if self
            .ram
            .lock()
            .as_ref()
            .and_then(|ram| ram.a20.as_ref())
            .is_some_and(|a20| !a20.lock().enabled())
        {
            addr & !(1 << 20)
        } else {
            addr
        }
    }

    fn advance_serials(&self, running: Option<bool>) {
        let mut clock = self.serial_clock.lock();
        let now = std::time::Instant::now();
        let ns = if clock.1 {
            now.duration_since(clock.0).as_nanos().min(u64::MAX as u128) as u64
        } else {
            0
        };
        for serial in self.serials.lock().iter() {
            serial.lock().advance(ns);
        }
        clock.0 = now;
        if let Some(running) = running {
            clock.1 = running;
        }
    }

    /// Whether a PCI function maps its BARs into KVM, so that a BAR move can
    /// fail and leave an error to take.
    fn mapped_bars(&self) -> bool {
        !self.vfio.lock().is_empty()
            || self.virtual_display.lock().is_some()
            || self.window_display.lock().is_some()
    }

    fn poll_display(&self) {
        let Some(mut last) = self.last_frame.try_lock() else {
            return;
        };
        if last.elapsed() < std::time::Duration::from_millis(16) {
            return;
        }
        if let Some(display) = self.display.lock().as_ref() {
            let poll = self.virtual_display.lock().is_some()
                || self
                    .vga
                    .lock()
                    .as_ref()
                    .is_none_or(|vga| vga.poll_scanout(display.watched()));
            if poll {
                // A source that fails keeps the last valid frame. The warning
                // has a limit on its rate: this runs every 16 ms.
                display.publish_or_warn();
            }
            if self.virtual_display.lock().is_none()
                && let Some(vga) = self.vga.lock().as_ref()
                && let Err(e) = display.set_cursor(vga.cursor())
            {
                log::warn!("display cursor: {e}");
            }
            if let Some(chipset) = self.chipset.lock().as_ref() {
                display.set_leds(chipset.ps2.lock().leds() as u32);
            }
            if let Some(pump) = self.window_pump.lock().as_mut() {
                pump.run(display);
            }
        }
        *last = std::time::Instant::now();
    }

    /// Make batched flash writes durable outside the vCPUs and the event
    /// loop: a host sync can take tens of milliseconds under I/O load, and
    /// firmware programs thousands of NOR words while it boots.
    fn sync_flash_batch(&self) {
        let Some(flash) = self.pflash.lock().clone() else {
            return;
        };
        let handle = flash.lock().take_due_sync();
        let result = match handle {
            Ok(Some(file)) => file.sync_data().map_err(|error| {
                flash.lock().sync_failed();
                error.to_string()
            }),
            Ok(None) => Ok(()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = result {
            self.request_exit(ExitReason::Error(format!("pflash flush: {error}")));
        }
    }

    /// The pause of the events thread between two turns: a millisecond, in
    /// which it serves the packets of a USB sound stream at their times.
    fn wait_for_events(&self) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(1);
        loop {
            let due = self.serve_iso().filter(|due| *due < end);
            let mut state = self.state.lock();
            let woken = self.state_cv.wait_until(&mut state, due.unwrap_or(end));
            if due.is_none() || !woken.timed_out() {
                return;
            }
        }
    }

    /// Serve the timed isochronous packets whose time has come, and give the
    /// time of the next one.
    fn serve_iso(&self) -> Option<std::time::Instant> {
        if self.status() != RunState::Running || self.snapshot_busy() {
            return None;
        }
        let serve = |xhci: &Arc<Mutex<vmlab_hv_devices::usb::XhciController>>| {
            let mut xhci = xhci.lock();
            let due = xhci.iso_due()?;
            if due > std::time::Instant::now() {
                return Some(due);
            }
            xhci.poll();
            // One that this poll left waits for the turn of the thread.
            xhci.iso_due()
                .filter(|due| *due > std::time::Instant::now())
        };
        let own = self.xhci.lock().as_ref().and_then(serve);
        let virt = self.virt.get().map_or(&[][..], |virt| virt.xhci());
        virt.iter().filter_map(serve).chain(own).min()
    }

    fn poll_chipset(&self) {
        self.drain_coalesced_vga();
        self.advance_serials(None);
        if self.status() == RunState::Running
            && let Some(xhci) = self.xhci.lock().as_ref()
        {
            xhci.lock().poll();
        }
        self.detach_lost_usb();
        if let Some(virt) = self.virt.get()
            && let Err(error) = virt.poll(self)
        {
            self.request_exit(ExitReason::Error(error));
        }
        if let Some(riscv) = self.riscv.get()
            && let Err(error) = riscv.poll(self)
        {
            self.request_exit(ExitReason::Error(error));
        }
        let chipset = self.chipset.lock().clone();
        let Some(chipset) = chipset else { return };
        chipset.advance();
        let action = chipset.power.lock().take();
        use vmlab_hv_devices::chipset::lpc::PowerAction;
        match action {
            Some(PowerAction::PowerOff | PowerAction::Hibernate) => {
                self.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown))
            }
            Some(PowerAction::Reset) => self.request_reset(),
            Some(PowerAction::Suspend) => {
                *self.state.lock() = RunState::Suspended;
                self.clock_running(false);
                self.kick_all();
                self.emit(Event::Suspend);
            }
            None => {}
        }
        if let Some(error) = chipset.error.lock().take() {
            self.request_exit(ExitReason::Error(error));
        }
    }

    pub(crate) fn take_smi(&self) -> bool {
        self.chipset.lock().as_ref().is_some_and(|c| {
            c.smi_pending
                .swap(false, std::sync::atomic::Ordering::SeqCst)
        })
    }

    pub(crate) fn dispatch_smi(&self, issuer: u8) -> bool {
        let broadcast = self
            .smi_fwcfg
            .lock()
            .as_ref()
            .is_some_and(|cfg| cfg.lock().broadcast());
        let targets: Vec<_> = self
            .vcpus
            .lock()
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| broadcast || *id == 0)
            .collect();
        self.pending_smis.lock().extend(targets.iter().copied());
        // The issuer injects its own SMI when this returns. Only another
        // target has to leave KVM_RUN, so an SMI for the issuer alone kicks
        // nobody: SeaBIOS raises one for every 16-bit disk call.
        if targets.iter().any(|id| *id != issuer) {
            self.kick_all();
        }
        targets.contains(&issuer)
    }

    pub(crate) fn take_pending_smi(&self, id: u8) -> bool {
        let removed = self.pending_smis.lock().remove(&id);
        self.smi_delivery.notify_all();
        removed
    }

    pub(crate) fn has_pending_smi(&self, id: u8) -> bool {
        self.pending_smis.lock().contains(&id)
    }

    pub(crate) fn wait_smi_delivery(&self) {
        // Queue the broadcast on every KVM vCPU before any target runs its
        // handler. Retry kicks that raced with entry into KVM_RUN.
        let mut pending = self.pending_smis.lock();
        while !pending.is_empty() && self.should_run() {
            self.kick_all();
            self.smi_delivery
                .wait_for(&mut pending, std::time::Duration::from_millis(1));
        }
    }

    pub(crate) fn save_pending_smis(&self) -> Vec<u8> {
        self.pending_smis.lock().iter().copied().collect()
    }

    pub(crate) fn restore_pending_smis(&self, targets: Vec<u8>) -> Result<(), String> {
        let vcpus = self.vcpus.lock();
        if targets
            .iter()
            .any(|target| !vcpus.iter().any(|(id, _)| id == target))
        {
            return Err("snapshot SMI targets an absent vCPU".into());
        }
        *self.pending_smis.lock() = targets.into_iter().collect();
        Ok(())
    }

    /// Drain KVM_RUN and exclude new runs while updating state shared with
    /// KVM, such as PAM memslots or the kernel PIT.
    fn memory_update(&self) -> MemoryUpdateGuard<'_> {
        let writer = self.memory_writer.lock();
        let mut gate = self.memory_gate.lock();
        gate.blocked = true;
        self.kick_all();
        while gate.in_kvm != 0 {
            // A signal can arrive just before KVM_RUN. Reassert the kick
            // while a CPU remains in flight, including APs waiting for SIPI.
            self.memory_cv
                .wait_for(&mut gate, std::time::Duration::from_millis(1));
            self.kick_all();
        }
        MemoryUpdateGuard {
            shared: self,
            _writer: writer,
        }
    }

    pub(crate) fn enter_kvm(&self) -> KvmRunGuard<'_> {
        let mut gate = self.memory_gate.lock();
        while gate.blocked {
            self.memory_cv.wait(&mut gate);
        }
        gate.in_kvm += 1;
        KvmRunGuard(self)
    }

    pub(crate) fn drain_coalesced_vga(&self) {
        let Some(coalesced) = self.coalesced_vga.get().filter(|ring| ring.pending()) else {
            return;
        };
        let vga = self.vga.lock();
        let Some(vga) = vga.as_ref() else {
            self.request_exit(ExitReason::Error("coalesced VGA device is absent".into()));
            return;
        };
        if let Err(error) = coalesced.drain(|offset, bytes| vga.legacy_write(offset, bytes)) {
            self.request_exit(ExitReason::Error(error.to_string()));
        }
    }
}

/// A running machine: the shared state plus the vCPU threads.
pub struct Vm {
    shared: Arc<VmShared>,
    vcpus: Vec<VcpuThread>,
    /// Guest RAM, kept for snapshot orchestration and later vhost-user.
    pub ram: Arc<GuestRam>,
    timer: Option<std::thread::JoinHandle<()>>,
    display_worker: Option<std::thread::JoinHandle<()>>,
}

impl Vm {
    pub(crate) fn from_parts(
        shared: Arc<VmShared>,
        vcpu_fds: Vec<(u8, VcpuFd)>,
        ram: GuestRam,
    ) -> Result<Self, VmmError> {
        let ram = Arc::new(ram);
        *shared.ram.lock() = Some(ram.clone());
        if ram.a20.is_none()
            && shared.vga.lock().is_some()
            && let Some((_, vcpu)) = vcpu_fds.first()
            && let Some(coalesced) = crate::coalesced::CoalescedVga::new(&shared.kvm, vcpu)?
        {
            shared
                .coalesced_vga
                .set(coalesced)
                .map_err(|_| VmmError::Other("coalesced VGA already initialized".into()))?;
        }
        if let Some(kvm) = shared.kvm.get() {
            use std::os::fd::AsRawFd;
            let sources = std::iter::once((None, kvm.vm.as_raw_fd()))
                .chain(vcpu_fds.iter().map(|(id, fd)| (Some(*id), fd.as_raw_fd())));
            let mut stats = shared.kvm_stats.lock();
            for (id, fd) in sources {
                match crate::kvm_stats::KvmStats::open(fd) {
                    Ok(file) => stats.push((id, file)),
                    Err(e) => log::debug!("KVM statistics of {id:?} unavailable: {e}"),
                }
            }
        }
        let fds: Vec<(u8, Arc<Mutex<VcpuFd>>)> = vcpu_fds
            .into_iter()
            .map(|(id, fd)| (id, Arc::new(Mutex::new(fd))))
            .collect();
        *shared.vcpus.lock() = fds.clone();
        *shared.reset_state.lock() = Some(
            crate::reset::ResetState::capture(&shared)
                .map_err(|e| VmmError::Other(format!("capturing power-on state: {e}")))?,
        );
        // Own each thread immediately, including during partial construction.
        let mut machine = Self {
            shared,
            vcpus: Vec::new(),
            ram,
            timer: None,
            display_worker: None,
        };
        for (id, fd) in fds {
            machine.vcpus.push(
                VcpuThread::spawn(id, fd, machine.shared.clone())
                    .map_err(|e| VmmError::Other(format!("spawning vCPU threads: {e}")))?,
            );
        }
        machine.timer = {
            let weak = Arc::downgrade(&machine.shared);
            Some(
                std::thread::Builder::new()
                    .name("machine-events".into())
                    .spawn(move || {
                        while let Some(shared) = weak.upgrade() {
                            if shared.exited() {
                                break;
                            }
                            shared.poll_chipset();
                            shared.service_reset();
                            shared.wait_for_events();
                        }
                    })
                    .map_err(|e| VmmError::Other(format!("spawning chipset timer: {e}")))?,
            )
        };
        machine.spawn_display_worker()?;
        if machine.shared.pflash.lock().is_some() {
            let weak = Arc::downgrade(&machine.shared);
            std::thread::Builder::new()
                .name("pflash-sync".into())
                .spawn(move || {
                    while let Some(shared) = weak.upgrade() {
                        if shared.exited() {
                            break;
                        }
                        shared.sync_flash_batch();
                        drop(shared);
                        std::thread::sleep(std::time::Duration::from_millis(4));
                    }
                })
                .map_err(|e| VmmError::Other(format!("spawning flash sync: {e}")))?;
        }
        Ok(machine)
    }

    /// Rendering a frame can exceed the guest's PCM I/O timeout, so the
    /// display has its own thread, off the one that advances audio and the
    /// platform timers. The binary attaches the display server after the
    /// machine is built.
    fn spawn_display_worker(&mut self) -> Result<(), VmmError> {
        if self.shared.vga.lock().is_none()
            && self.shared.virtual_display.lock().is_none()
            && self.shared.display.lock().is_none()
        {
            return Ok(());
        }
        let weak = Arc::downgrade(&self.shared);
        self.display_worker = Some(
            std::thread::Builder::new()
                .name("display-frames".into())
                .spawn(move || {
                    while let Some(shared) = weak.upgrade() {
                        if shared.exited() {
                            break;
                        }
                        shared.poll_display();
                        let mut state = shared.state.lock();
                        shared
                            .state_cv
                            .wait_for(&mut state, std::time::Duration::from_millis(16));
                    }
                })
                .map_err(|e| VmmError::Other(format!("spawning display worker: {e}")))?,
        );
        Ok(())
    }

    /// A machine whose vCPUs run on the emulator. Each backend is shared
    /// with the machine, which reaches a vCPU while its thread is parked:
    /// PSCI turns one on, and a reset puts each back.
    pub(crate) fn from_emulated<B>(
        shared: Arc<VmShared>,
        vcpus: Vec<(u8, Arc<Mutex<B>>)>,
        ram: GuestRam,
    ) -> Result<Self, VmmError>
    where
        B: crate::vcpu::VcpuBackend + Send + 'static,
    {
        let ram = Arc::new(ram);
        *shared.ram.lock() = Some(ram.clone());
        let mut machine = Self {
            shared,
            vcpus: Vec::new(),
            ram,
            timer: None,
            display_worker: None,
        };
        machine.spawn_display_worker()?;
        for (id, vcpu) in vcpus {
            machine.vcpus.push(
                VcpuThread::spawn_backend(id, vcpu, machine.shared.clone())
                    .map_err(|e| VmmError::Other(format!("spawning vCPU threads: {e}")))?,
            );
        }
        let weak = Arc::downgrade(&machine.shared);
        machine.timer = Some(
            std::thread::Builder::new()
                .name("machine-events".into())
                .spawn(move || {
                    while let Some(shared) = weak.upgrade() {
                        if shared.exited() {
                            break;
                        }
                        shared.poll_chipset();
                        shared.service_reset();
                        shared.wait_for_events();
                    }
                })
                .map_err(|e| VmmError::Other(format!("spawning machine events: {e}")))?,
        );
        Ok(machine)
    }

    /// A handle for the control server and tests.
    pub fn handle(&self) -> VmHandle {
        VmHandle(self.shared.clone())
    }

    /// Install weak diagnostic callbacks so crash reporting does not keep a VM alive.
    pub fn attach_diagnostics(&self) {
        let state = Arc::downgrade(&self.shared);
        let sink = state.clone();
        crate::diagnostics::report::set_state_reader(
            Arc::new(move || {
                state.upgrade().map_or(serde_json::Value::Null, |s| {
                    crate::diagnostics::vm_state(&s)
                })
            }),
            Some(Arc::new(move |reason, errors| {
                if let Some(shared) = sink.upgrade() {
                    shared.try_final_event(reason, errors);
                }
            })),
        );
    }

    /// Start or resume the vCPUs (the `resume` command, or first start).
    pub fn start(&mut self) {
        let _ = self.handle().resume();
    }

    /// Block until the machine exits, joining the vCPU threads; returns why.
    pub fn wait(mut self) -> ExitReason {
        let mut reason = self.shared.wait_exit();
        self.join_workers();
        self.shared.return_usb_on_exit();
        for (id, error) in self.shared.flush_disks() {
            reason.cleanup_error(&format!("disk {id} flush at VM exit"), &error);
        }
        if let Some(flash) = self.shared.pflash.lock().as_ref()
            && let Err(error) = flash.lock().flush()
        {
            reason.cleanup_error("pflash flush at VM exit", &error);
        }
        if let Some(virt) = self.shared.virt.get() {
            virt.report_boot_counts();
            if let Err(error) = virt.flush() {
                reason.cleanup_error("flash flush at VM exit", &VmmError::Other(error));
            }
        }
        if let Some(riscv) = self.shared.riscv.get() {
            riscv.report_end();
        }
        if let Some(riscv) = self.shared.riscv.get()
            && let Err(error) = riscv.flush()
        {
            reason.cleanup_error("flash flush at VM exit", &VmmError::Other(error));
        }
        for device in self.shared.vfio.lock().iter() {
            if let Err(error) = device.lock().reset() {
                reason.cleanup_error("VFIO reset at VM exit", &VmmError::Other(error));
            }
        }
        if let Some(tpm) = self.shared.tpm.lock().as_ref()
            && let Err(error) = tpm.lock().shutdown()
        {
            reason.cleanup_error("TPM shutdown", &error);
        }
        // After the disks of the guest: it waits as long as the disk of the
        // log takes.
        if let Some(log) = self.shared.serial_log.get() {
            log.finish();
        }
        let state = crate::diagnostics::vm_state(&self.shared);
        // Keep the last joined state after the VM handle goes out of scope.
        crate::diagnostics::report::set_state_reader(Arc::new(move || state.clone()), None);
        self.shared
            .final_event(reason.process_reason(), reason.error_chain());
        self.shared
            .finalized
            .store(true, std::sync::atomic::Ordering::Release);
        reason
    }

    fn join_workers(&mut self) {
        // A vCPU may be waiting for a viewer's direct-buffer release.
        // Disconnect readers before joining CPUs so quit cannot wait on a client.
        if let Some(display) = self.shared.display.lock().as_ref() {
            display.shutdown();
        }
        // A kick can arrive between the state check and KVM_RUN. Reassert it
        // until every CPU has left, including CPUs blocked in guest HLT.
        while self.vcpus.iter().any(|cpu| !cpu.is_finished()) {
            self.shared.kick_all();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for cpu in self.vcpus.drain(..) {
            cpu.join();
        }
        if let Some(timer) = self.timer.take() {
            let _ = timer.join();
        }
        if let Some(display) = self.display_worker.take() {
            let _ = display.join();
        }
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        let finished = self.shared.finalized();
        self.handle().quit();
        self.join_workers();
        self.shared
            .finalized
            .store(true, std::sync::atomic::Ordering::Release);
        if !finished {
            for (id, error) in self.shared.flush_disks() {
                log::error!("disk {id} flush while dropping VM: {error}");
            }
        }
        if !finished
            && let Some(flash) = self.shared.pflash.lock().as_ref()
            && let Err(error) = flash.lock().flush()
        {
            log::error!("pflash flush while dropping VM: {error}");
        }
        if !finished
            && let Some(virt) = self.shared.virt.get()
            && let Err(error) = virt.flush()
        {
            log::error!("flash flush while dropping VM: {error}");
        }
        if !finished
            && let Some(riscv) = self.shared.riscv.get()
            && let Err(error) = riscv.flush()
        {
            log::error!("flash flush while dropping VM: {error}");
        }
        if let Some(display) = self.shared.display.lock().as_ref() {
            display.shutdown();
        }
    }
}

/// The control-server-facing view of a machine. Cheap to clone.
#[derive(Clone)]
pub struct VmHandle(Arc<VmShared>);

impl VmHandle {
    pub(crate) fn from_shared(shared: Arc<VmShared>) -> Self {
        Self(shared)
    }
    pub fn serve_display(
        &self,
        native: &std::path::Path,
        rfb: &std::path::Path,
    ) -> Result<(), VmmError> {
        crate::display::serve(&self.0, native, rfb)
    }
    /// The shared machine state, for snapshot orchestration in this crate.
    pub(crate) fn shared(&self) -> &Arc<VmShared> {
        &self.0
    }

    pub fn status(&self) -> RunState {
        self.0.status()
    }

    /// `pause`: stop issuing guest execution; emits `stopped`.
    pub fn pause(&self) -> Result<RunState, String> {
        let _op = self.0.snapshot_op.lock();
        self.0.debugger.cancel_step();
        let mut state = self.0.state.lock();
        match *state {
            RunState::Running => {
                *state = RunState::Paused;
                drop(state);
                self.0.clock_running(false);
                self.0.kick_all();
                self.0.state_cv.notify_all();
                self.0.emit(Event::Stopped);
                Ok(RunState::Paused)
            }
            RunState::Paused | RunState::Suspended => Ok(*state),
            RunState::ShuttingDown => Err("the machine is shutting down".to_string()),
        }
    }

    /// `resume`: start execution; emits `resumed` (or `wakeup` from S3).
    pub fn resume(&self) -> Result<RunState, String> {
        #[cfg(feature = "testing")]
        if std::env::var_os("VMLAB_HV_TEST_RUNTIME_ERROR").is_some() {
            self.runtime_error("deliberate runtime error at resume (testing feature)".into());
            return Err("deliberate runtime error at resume (testing feature)".into());
        }
        let _op = self.0.snapshot_op.lock();
        crate::debug::prepare_continue(&self.0)?;
        let mut state = self.0.state.lock();
        if self.0.exit.lock().is_some() {
            return Err("the machine is shutting down".to_string());
        }
        let was = *state;
        match was {
            RunState::Paused | RunState::Suspended => {
                *state = RunState::Running;
                drop(state);
                if was == RunState::Suspended {
                    self.0.woken();
                } else {
                    self.0.clock_running(true);
                    self.0.state_cv.notify_all();
                    self.0.emit(Event::Resumed);
                }
                Ok(RunState::Running)
            }
            RunState::Running => Ok(RunState::Running),
            RunState::ShuttingDown => Err("the machine is shutting down".to_string()),
        }
    }

    /// `powerdown`: press the ACPI power button.
    pub fn powerdown(&self) -> Result<RunState, String> {
        if self.0.exit.lock().is_some() {
            return Err("the machine is shutting down".to_string());
        }
        if let Some(virt) = self.0.virt.get() {
            virt.power_button();
        } else if self.0.riscv.get().is_some() {
            return Err("the riscv64 virt machine has no power button".to_string());
        } else if let Some(chipset) = self.0.chipset.lock().as_ref() {
            chipset.lpc.lock().power_button();
        } else {
            self.0.pm.lock().press_power_button();
        }
        Ok(self.status())
    }

    /// `quit`: stop the machine immediately as a host request.
    pub fn quit(&self) {
        self.0
            .request_exit(ExitReason::Shutdown(ShutdownReason::HostRequest));
    }

    pub fn host_signal(&self, signal: i32) {
        self.0.request_exit(ExitReason::HostSignal(signal));
    }

    pub fn runtime_error(&self, message: String) {
        self.0.request_exit(ExitReason::Error(message));
    }

    pub(crate) fn set_log_filter(&self, filter: &str) -> Result<(), String> {
        crate::diagnostics::report::set_log_filter(filter)?;
        // A halted vCPU must leave KVM_RUN to apply its new sync-register mask.
        self.0.kick_all();
        Ok(())
    }

    pub(crate) fn dump_diagnostics(&self) -> Result<(), String> {
        let path = crate::diagnostics::report::dump_report()?;
        self.0.emit(Event::DiagnosticsDumped {
            path: path.to_string_lossy().into_owned(),
        });
        log::info!("diagnostic report: {}", path.display());
        Ok(())
    }

    /// Block until the machine exits.
    pub fn wait_exit(&self) -> ExitReason {
        self.0.wait_exit()
    }

    /// Wire the event sink (used by the launcher).
    pub fn set_event_sink(&self, sink: EventSink) {
        self.0.set_event_sink(sink);
    }

    /// `device_add` for a `usb-host`: attach the host device at
    /// `hostbus`/`hostaddr` and return the guest root port.
    pub fn attach_usb(
        &self,
        id: &str,
        hostbus: u16,
        hostaddr: u16,
        hostport: &str,
        open: &dyn Fn() -> Result<Box<dyn UsbDevice>, String>,
    ) -> Result<u8, (vmlab_hv_proto::control::ErrorCode, String)> {
        self.0.attach_usb(id, hostbus, hostaddr, hostport, open)
    }

    /// `device_del` and `device_add` of the adapter of an Apple machine's
    /// type C port (card #1555); `None` on another machine.
    pub fn typec_plug(
        &self,
        id: &str,
        plugged: bool,
    ) -> Option<Result<(), (vmlab_hv_proto::control::ErrorCode, String)>> {
        self.0.typec_plug(id, plugged)
    }

    /// `device_del`: detach the device with qdev id `id` back to the host.
    pub fn detach_usb(&self, id: &str) -> Result<u8, vmlab_hv_proto::control::ErrorCode> {
        self.0.detach_usb(id)
    }

    /// `eject_media`: empty the CD-ROM with disk id `id`, even while the
    /// guest locks it, and leave the tray closed.
    pub fn eject_media(
        &self,
        id: &str,
    ) -> Result<(), (vmlab_hv_proto::control::ErrorCode, String)> {
        self.0.eject_media(id)
    }

    /// `change_media`: put the raw image at `path` into the CD-ROM with
    /// disk id `id`, in place of its medium, whatever the guest locked.
    pub fn change_media(
        &self,
        id: &str,
        path: &std::path::Path,
    ) -> Result<(), (vmlab_hv_proto::control::ErrorCode, String)> {
        self.0.change_media(id, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use vm_memory::{Bytes, GuestAddress};

    fn chipset_io_machine() -> Arc<VmShared> {
        let kvm = KvmVm::new().unwrap();
        let chipset = crate::chipset::Chipset::new(
            kvm.vm.clone(),
            &crate::layout::MemLayout::q35(64).unwrap(),
            0,
            false,
        )
        .unwrap();
        let mut mmio = MmioBus::new();
        mmio.register(0xfed00000, 0x400, chipset.hpet.clone())
            .unwrap();
        let sleep = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            kvm,
            IoBus::new(),
            mmio,
            Arc::new(Mutex::new(PciRoot::q35(1 << 32))),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), sleep.sink()))),
            sleep,
            1 << 32,
        );
        *shared.chipset.lock() = Some(chipset);
        shared
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn rtc_port_crossing_does_not_wrap_the_index() {
        if !std::path::Path::new("/dev/kvm").exists() {
            return;
        }
        let shared = chipset_io_machine();
        shared.io_write(0x70, &[0x38, 0x55]);
        shared.io_write(0x70, &[0x39, 0xaa]);
        shared.io_write(0x70, &[0x38]);
        shared.io_write(0x77, &[0, 0x39]);
        let mut data = [0];
        shared.io_read(0x71, &mut data);
        assert_eq!(data, [0x55]);
        let mut data = [0; 2];
        shared.io_read(0x77, &mut data);
        assert_eq!(data[1], 0xff);
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn pit_updates_wait_for_guest_programming() {
        if !std::path::Path::new("/dev/kvm").exists() {
            return;
        }
        let shared = chipset_io_machine();
        for write_hpet in [false, true] {
            let cpu = shared.enter_kvm();
            let dispatch = shared.clone();
            let writer = std::thread::spawn(move || {
                if write_hpet {
                    dispatch.mmio_write(0xfed00010, &[3]);
                } else {
                    dispatch.io_write(0x61, &[1]);
                }
            });
            // Model a vCPU that programs the counter just before leaving
            // KVM_RUN. Observe the barrier itself, without waiting on a clock.
            while !shared.memory_gate.lock().blocked && !writer.is_finished() {
                std::thread::yield_now();
            }
            let blocked = shared.memory_gate.lock().blocked;
            let mut pit = shared.kvm.vm.get_pit2().unwrap();
            pit.channels[2].count = if write_hpet { 456 } else { 123 };
            shared.kvm.vm.set_pit2(&pit).unwrap();
            drop(cpu);
            writer.join().unwrap();
            assert!(blocked);
            let updated = shared.kvm.vm.get_pit2().unwrap();
            assert_eq!(updated.channels[2].count, pit.channels[2].count);
            assert_eq!(updated.channels[2].gate, 1);
            if write_hpet {
                assert_ne!(updated.flags & kvm_bindings::KVM_PIT_FLAGS_HPET_LEGACY, 0);
            }
        }
    }

    #[test]
    fn runtime_error_chain_survives_cleanup_failures() {
        #[derive(Debug, thiserror::Error)]
        #[error("outer failure")]
        struct Failure(#[source] std::io::Error);
        let error = Failure(std::io::Error::other("inner failure"));
        let mut reason = ExitReason::runtime("runtime context".into(), &error);
        assert_eq!(
            reason.error_chain(),
            vec!["runtime context", "outer failure", "inner failure"]
        );
        reason.cleanup_error("device cleanup", &std::io::Error::other("cleanup failed"));
        assert_eq!(
            reason.error_chain(),
            vec![
                "runtime context",
                "outer failure",
                "inner failure",
                "device cleanup",
                "cleanup failed"
            ]
        );
        assert_eq!(reason.process_reason().exit_code(), 1);
    }

    struct NullIrq;
    impl vmlab_hv_devices::IrqLine for NullIrq {
        fn set_level(&self, _: bool) {}
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn exit_waiter_observes_the_legacy_shutdown_before_finalization() {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP exit-event ordering: /dev/kvm is unavailable");
            return;
        }
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            KvmVm::new().unwrap(),
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(1 << 32))),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        let (entered, receiving) = std::sync::mpsc::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let blocked = Mutex::new(blocked);
        shared.set_event_sink(Arc::new(move |event| {
            if matches!(event, Event::Shutdown { .. }) {
                entered.send(()).unwrap();
                blocked.lock().recv().unwrap();
            }
        }));
        let exiting = shared.clone();
        let exiter = std::thread::spawn(move || {
            exiting.request_exit(ExitReason::Shutdown(ShutdownReason::HostRequest))
        });
        receiving.recv_timeout(Duration::from_secs(2)).unwrap();
        let waiting = shared.clone();
        let (finished, completion) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || finished.send(waiting.wait_exit()).unwrap());
        let premature = completion.recv_timeout(Duration::from_millis(50)).ok();
        release.send(()).unwrap();
        exiter.join().unwrap();
        let reason = premature
            .clone()
            .unwrap_or_else(|| completion.recv_timeout(Duration::from_secs(2)).unwrap());
        waiter.join().unwrap();
        assert!(
            premature.is_none(),
            "exit finalization overtook the legacy shutdown event"
        );
        assert_eq!(reason, ExitReason::Shutdown(ShutdownReason::HostRequest));
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn virtio_config_window_does_not_park_other_vcpus() {
        use vmlab_hv_devices::{BarInfo, PciDevice};
        struct Probe;
        impl PciDevice for Probe {
            fn config_read(&mut self, _: usize) -> u32 {
                0x1001_1af4
            }
            fn config_write(&mut self, _: usize, _: u64, _: &[u8]) {}
            fn bars(&self) -> Vec<BarInfo> {
                vec![]
            }
            fn bar_read(&mut self, _: u8, _: u64, _: &mut [u8]) {}
            fn bar_write(&mut self, _: u8, _: u64, _: &[u8]) {}
        }
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP virtio configuration dispatch: /dev/kvm absent");
            return;
        }
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(2, 0, Arc::new(Mutex::new(Probe)))
            .unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            KvmVm::new().unwrap(),
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(root)),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        let pam = crate::q35::Pam::new(&vec![0xff; 0x40000], None, 0).unwrap();
        let mut mch = crate::q35::Mch::new(Arc::new(Mutex::new(pam)));
        vmlab_hv_devices::PciDevice::config_write(
            &mut mch,
            0x60 / 4,
            0,
            &0xb000_0001u32.to_le_bytes(),
        );
        *shared.mch.lock() = Some(Arc::new(Mutex::new(mch)));
        assert!(shared.virtio_config_io(0x10094, 2));
        assert!(!shared.virtio_config_io(0x94, 2));
        assert!(!shared.virtio_config_io(0x10087, 2));
        assert!(!shared.virtio_config_io(0x10097, 2));
        let permit = shared.enter_kvm();
        let dispatch = shared.clone();
        let (sent, received) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            dispatch.mmio_write(0xb001_0094, &0u16.to_le_bytes());
            sent.send(()).unwrap();
        });
        let without_parking = received.recv_timeout(Duration::from_millis(100)).is_ok();
        drop(permit);
        worker.join().unwrap();
        assert!(
            without_parking,
            "virtio configuration I/O waited for another vCPU"
        );
    }

    /// A `VmShared` with an MCH, the PAM on the MMIO bus, and one PCI
    /// function at 00:02.0 with a 4 KiB memory BAR and an option ROM. Returns
    /// the PAM and the count of accesses the function's BAR saw.
    fn q35_with_function(
        mut mmio_bus: MmioBus,
    ) -> (
        Arc<VmShared>,
        Arc<Mutex<crate::q35::Mch>>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vmlab_hv_devices::{BarInfo, BarKind, PciDevice};
        struct Probe(Arc<AtomicUsize>);
        impl PciDevice for Probe {
            // Register 1 is the command: memory decode stays enabled.
            fn config_read(&mut self, reg: usize) -> u32 {
                if reg == 1 { 2 } else { 0x1001_1af4 }
            }
            fn config_write(&mut self, _: usize, _: u64, _: &[u8]) {}
            fn bars(&self) -> Vec<BarInfo> {
                vec![BarInfo {
                    index: 0,
                    size: 4096,
                    kind: BarKind::Mmio32,
                }]
            }
            fn bar_read(&mut self, _: u8, _: u64, data: &mut [u8]) {
                self.0.fetch_add(1, Ordering::SeqCst);
                data.fill(0xee);
            }
            fn bar_write(&mut self, _: u8, _: u64, _: &[u8]) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let accesses = Arc::new(AtomicUsize::new(0));
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(2, 0, Arc::new(Mutex::new(Probe(accesses.clone()))))
            .unwrap();
        root.attach_option_rom(2, 0, &[0x55, 0xaa, 0x01]).unwrap();
        let pam = Arc::new(Mutex::new(
            crate::q35::Pam::new(&vec![0xff; 0x40000], None, 0).unwrap(),
        ));
        mmio_bus.register(0xc0000, 0x40000, pam.clone()).unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            KvmVm::new().unwrap(),
            IoBus::new(),
            mmio_bus,
            Arc::new(Mutex::new(root)),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        let mch = Arc::new(Mutex::new(crate::q35::Mch::new(pam)));
        *shared.mch.lock() = Some(mch.clone());
        (shared, mch, accesses)
    }

    /// Review vmm-core F12: PCI decode ran before the chipset's MMIO, so an
    /// expansion ROM enabled at 0xc0000 took the writes meant for a PAM
    /// shadow bank in write-only mode.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn rom_bar_does_not_hide_pam_shadow_writes() {
        use vmlab_hv_devices::{BusDevice, PciDevice};
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP ROM over the PAM range: /dev/kvm absent");
            return;
        }
        let (shared, mch, _) = q35_with_function(MmioBus::new());
        shared
            .pci_root
            .lock()
            .config_write(0, 2, 0, 0x30, &0x000c_0001u32.to_le_bytes());
        // PAM1 low nibble is bank 0 (0xc0000-0xc3fff): 2 is write-only.
        mch.lock().config_write(0x90 / 4, 1, &[0x02]);
        shared.mmio_write(0xc0000, &[0x42]);
        // Read the shadow back: 1 is read-only, served from the shadow.
        mch.lock().config_write(0x90 / 4, 1, &[0x01]);
        let mut byte = [0];
        mch.lock().pam.lock().read(0, &mut byte);
        assert_eq!(byte, [0x42], "the ROM took the PAM shadow write");
        shared.mmio_read(0xc0000, &mut byte);
        assert_eq!(byte, [0x42], "the ROM answered a PAM shadow read");
    }

    /// Review vmm-core F12, the BAR half: a memory BAR programmed over a
    /// chipset device (the HPET's address here) must not hide it, and the
    /// same BAR inside the PCI hole still reaches its function.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn bar_over_chipset_mmio_does_not_hide_the_chipset_device() {
        use std::sync::atomic::Ordering;
        use vmlab_hv_devices::BusDevice;
        struct Fixed;
        impl BusDevice for Fixed {
            fn read(&mut self, _: u64, data: &mut [u8]) {
                data.fill(0x5a);
            }
            fn write(&mut self, _: u64, _: &[u8]) {}
        }
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP BAR over chipset MMIO: /dev/kvm absent");
            return;
        }
        let mut mmio_bus = MmioBus::new();
        mmio_bus
            .register(0xfed0_0000, 0x400, Arc::new(Mutex::new(Fixed)))
            .unwrap();
        let (shared, _, accesses) = q35_with_function(mmio_bus);
        shared
            .pci_root
            .lock()
            .config_write(0, 2, 0, 0x10, &0xfed0_0000u32.to_le_bytes());
        let mut byte = [0];
        shared.mmio_read(0xfed0_0000, &mut byte);
        assert_eq!(byte, [0x5a], "the BAR answered for the chipset device");
        shared.mmio_write(0xfed0_0000, &[1]);
        assert_eq!(accesses.load(Ordering::SeqCst), 0);
        // Past the chipset device's 0x400 bytes the BAR still decodes.
        shared.mmio_read(0xfed0_0800, &mut byte);
        assert_eq!(byte, [0xee]);
        assert_eq!(accesses.load(Ordering::SeqCst), 1);
        shared
            .pci_root
            .lock()
            .config_write(0, 2, 0, 0x10, &0xc000_0000u32.to_le_bytes());
        shared.mmio_write(0xc000_0000, &[1]);
        assert_eq!(accesses.load(Ordering::SeqCst), 2);
    }

    /// Review vmm-core-2 F2: a chipset MMIO device call (a TPM command
    /// waiting for swtpm) must not stop another vCPU's access to a PCI BAR.
    /// The chipset device here stays inside its write until the BAR read of
    /// the second thread has come back. A dispatch that holds a bus lock
    /// across the device call never gets there, and the test does not finish.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn chipset_mmio_device_call_does_not_block_pci_bar_access() {
        use std::sync::atomic::Ordering;
        use std::sync::mpsc::{Receiver, Sender, channel};
        use vmlab_hv_devices::BusDevice;
        struct Busy {
            entered: Sender<()>,
            release: Receiver<()>,
        }
        impl BusDevice for Busy {
            fn read(&mut self, _: u64, _: &mut [u8]) {}
            fn write(&mut self, _: u64, _: &[u8]) {
                self.entered.send(()).unwrap();
                self.release.recv().unwrap();
            }
        }
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP PCI BAR access during a chipset device call: /dev/kvm absent");
            return;
        }
        let (entered, has_entered) = channel();
        let (release, released) = channel();
        let mut mmio_bus = MmioBus::new();
        // The TPM TIS address.
        mmio_bus
            .register(
                0xfed4_0000,
                0x5000,
                Arc::new(Mutex::new(Busy {
                    entered,
                    release: released,
                })),
            )
            .unwrap();
        let (shared, _, accesses) = q35_with_function(mmio_bus);
        shared
            .pci_root
            .lock()
            .config_write(0, 2, 0, 0x10, &0xc000_0000u32.to_le_bytes());
        let tpm_vcpu = shared.clone();
        let command = std::thread::spawn(move || tpm_vcpu.mmio_write(0xfed4_0018, &[0x20]));
        has_entered.recv().unwrap();
        let other_vcpu = shared.clone();
        let (sent, received) = channel();
        let bar = std::thread::spawn(move || {
            let mut byte = [0];
            other_vcpu.mmio_read(0xc000_0000, &mut byte);
            sent.send(byte).unwrap();
        });
        // The chipset device is still inside its write here.
        assert_eq!(received.recv().unwrap(), [0xee]);
        assert_eq!(accesses.load(Ordering::SeqCst), 1);
        release.send(()).unwrap();
        command.join().unwrap();
        bar.join().unwrap();
    }

    /// Review finding F8 of `docs/reviews/vmm-core.md`: low RAM of a pc
    /// machine reaches 3 GiB, so a framebuffer BAR at 2 GiB lies over RAM.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn pc_vga_bar_over_low_ram_is_not_mapped() {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP VGA BAR over low RAM: /dev/kvm absent");
            return;
        }
        let kvm = KvmVm::new().unwrap();
        let layout = crate::layout::MemLayout::pc(3072).unwrap();
        assert_eq!(layout.low_ram_top(), 0xc000_0000);
        let ram = GuestRam::anonymous(layout.clone()).unwrap();
        crate::memory::register_memslots(&kvm.vm, &ram).unwrap();
        // The root of a firmware machine, as the builder makes it for pc.
        let root = Arc::new(Mutex::new(PciRoot::q35(layout.mmio64_base)));
        let device = Arc::new(Mutex::new(
            vmlab_hv_devices::display::StandardVga::new("vga", &[0x55, 0xaa, 0]).unwrap(),
        ));
        let slot = 2u8;
        root.lock().add_device_at(slot, 0, device.clone()).unwrap();
        let vga = crate::display::Video::Standard(device);
        let mut io_bus = IoBus::new();
        io_bus
            .register(
                0xcf8,
                8,
                Arc::new(Mutex::new(crate::pci::PciConfigIo::new(root.clone()))),
            )
            .unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            kvm,
            io_bus,
            MmioBus::new(),
            root,
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            layout.mmio64_base,
        );
        let pam = crate::q35::Pam::new(&vec![0xff; 0x40000], None, 0).unwrap();
        *shared.mch.lock() = Some(Arc::new(Mutex::new(crate::q35::Mch::i440fx(
            Arc::new(Mutex::new(pam)),
            layout.ram,
        ))));
        let bar = 0x10 + 4 * vga.framebuffer_bar() as u32;
        *shared.vga.lock() = Some(vga.clone());
        *shared.ram.lock() = Some(Arc::new(ram));
        // What the guest does: BAR = `base`, then memory decode, through
        // the configuration ports.
        let place = |base: u32| {
            let address = 0x8000_0000 | u32::from(slot) << 11;
            shared.io_write(0xcf8, &(address | 4).to_le_bytes());
            shared.io_write(0xcfc, &0u16.to_le_bytes());
            shared.io_write(0xcf8, &(address | bar).to_le_bytes());
            shared.io_write(0xcfc, &base.to_le_bytes());
            shared.io_write(0xcf8, &(address | 4).to_le_bytes());
            shared.io_write(0xcfc, &2u16.to_le_bytes());
        };

        place(0x8000_0000);
        assert_eq!(
            shared
                .exit
                .lock()
                .as_ref()
                .map(|reason| format!("{reason:?}")),
            None,
            "a framebuffer BAR over low RAM ended the VM"
        );
        assert_eq!(*shared.vga_mapping.lock(), None);
        // The BAR callbacks still serve the framebuffer.
        shared.mmio_write(0x8000_0040, &[0x12, 0x34, 0x56, 0x78]);
        let mut stored = [0u8; 4];
        vga.linear_framebuffer()
            .read_slice(&mut stored, GuestAddress(0x40))
            .unwrap();
        assert_eq!(stored, [0x12, 0x34, 0x56, 0x78]);
        let mut read = [0u8; 4];
        shared.mmio_read(0x8000_0040, &mut read);
        assert_eq!(read, stored);

        // A placement in the PCI hole of this machine is mapped directly.
        place(0xc000_0000);
        assert!(shared.exit.lock().is_none());
        assert_eq!(*shared.vga_mapping.lock(), Some(0xc000_0000));
        // One that straddles the top of low RAM is not.
        place(0xbf00_0000 + (8 << 20));
        assert!(shared.exit.lock().is_none());
        assert_eq!(*shared.vga_mapping.lock(), None);
    }

    #[test]
    fn legacy_delay_ports_bypass_the_pci_root() {
        let root = Arc::new(Mutex::new(PciRoot::new(1 << 32)));
        let shared =
            VmShared::emulated(IoBus::new(), MmioBus::new(), root.clone(), ((0, 0), (0, 0)));
        // Check the decode decision before holding the lock so an incorrect
        // port range fails without blocking the dispatch below.
        for port in [0x80, 0x84] {
            assert!(!shared.pci_decodes_port(port));
        }
        let _root = root.lock();
        for port in [0x80, 0x84] {
            shared.io_write(port, &[0]);
            let mut data = [0];
            shared.io_read(port, &mut data);
            assert_eq!(data, [0xff]);
        }
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn io_bar_programmed_below_0x1000_is_dispatched() {
        use vmlab_hv_devices::{BarInfo, BarKind, BusDevice, PciDevice};
        type Log = Arc<Mutex<Vec<(u64, Vec<u8>)>>>;
        struct Function(Log, [u8; 4]);
        impl PciDevice for Function {
            fn config_read(&mut self, reg: usize) -> u32 {
                if reg == 1 {
                    u32::from_le_bytes(self.1)
                } else {
                    0
                }
            }
            fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
                if reg == 1 {
                    let offset = offset as usize;
                    self.1[offset..offset + data.len()].copy_from_slice(data);
                }
            }
            fn bars(&self) -> Vec<BarInfo> {
                vec![BarInfo {
                    index: 0,
                    size: 0x20,
                    kind: BarKind::Io,
                }]
            }
            fn bar_read(&mut self, _: u8, offset: u64, data: &mut [u8]) {
                data.fill(0x40 + offset as u8);
            }
            fn bar_write(&mut self, _: u8, offset: u64, data: &[u8]) {
                self.0.lock().push((offset, data.to_vec()));
            }
        }
        struct Fixed(Log);
        impl BusDevice for Fixed {
            fn read(&mut self, _: u64, data: &mut [u8]) {
                data.fill(0x77);
            }
            fn write(&mut self, offset: u64, data: &[u8]) {
                self.0.lock().push((offset, data.to_vec()));
            }
        }
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP I/O BAR below 0x1000: /dev/kvm absent");
            return;
        }
        let bar_log = Log::default();
        let fixed_log = Log::default();
        // The root of a firmware machine: a BAR decodes once the guest has
        // set I/O decode in the command register.
        let root = Arc::new(Mutex::new(PciRoot::q35(1 << 32)));
        let slot = 3u8;
        root.lock()
            .add_device_at(
                slot,
                0,
                Arc::new(Mutex::new(Function(bar_log.clone(), [0; 4]))),
            )
            .unwrap();
        let mut io_bus = IoBus::new();
        io_bus
            .register(
                0xcf8,
                8,
                Arc::new(Mutex::new(crate::pci::PciConfigIo::new(root.clone()))),
            )
            .unwrap();
        io_bus
            .register(0xe00, 8, Arc::new(Mutex::new(Fixed(fixed_log.clone()))))
            .unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            KvmVm::new().unwrap(),
            io_bus,
            MmioBus::new(),
            root,
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        // What the guest does: BAR = `base`, then I/O decode, through the
        // configuration ports.
        let place = |base: u32| {
            let address = 0x8000_0000 | u32::from(slot) << 11;
            shared.io_write(0xcf8, &(address | 4).to_le_bytes());
            shared.io_write(0xcfc, &0u16.to_le_bytes());
            shared.io_write(0xcf8, &(address | 0x10).to_le_bytes());
            shared.io_write(0xcfc, &base.to_le_bytes());
            shared.io_write(0xcf8, &(address | 4).to_le_bytes());
            shared.io_write(0xcfc, &1u16.to_le_bytes());
        };

        place(0x0d01);
        shared.io_write(0x0d04, &[1]);
        assert_eq!(
            *bar_log.lock(),
            vec![(4, vec![1])],
            "a write inside an I/O BAR at 0x0d00 did not reach the function"
        );
        let mut read = [0u8; 1];
        shared.io_read(0x0d05, &mut read);
        assert_eq!(read, [0x45]);
        // Outside the BAR nothing answers.
        shared.io_read(0x0d20, &mut read);
        assert_eq!(read, [0xff]);

        // A BAR moved over a fixed device does not take its ports.
        place(0x0e01);
        shared.io_write(0x0e04, &[2]);
        assert_eq!(*fixed_log.lock(), vec![(4, vec![2])]);
        assert_eq!(bar_log.lock().len(), 1);
        shared.io_read(0x0e04, &mut read);
        assert_eq!(read, [0x77]);
        // The rest of that BAR, past the fixed device, is the function's.
        shared.io_write(0x0e08, &[3]);
        assert_eq!(bar_log.lock().last(), Some(&(8, vec![3])));
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn ordinary_io_does_not_scan_pci_errors_without_vfio() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vmlab_hv_devices::{BarInfo, BarKind, PciDevice};
        struct Probe(Arc<AtomicUsize>);
        impl PciDevice for Probe {
            fn config_read(&mut self, _: usize) -> u32 {
                3
            }
            fn config_write(&mut self, _: usize, _: u64, _: &[u8]) {}
            fn bars(&self) -> Vec<BarInfo> {
                vec![BarInfo {
                    index: 0,
                    size: 4096,
                    kind: BarKind::Mmio32,
                }]
            }
            fn bar_read(&mut self, _: u8, _: u64, _: &mut [u8]) {}
            fn bar_write(&mut self, _: u8, _: u64, _: &[u8]) {}
            fn take_error(&mut self) -> Option<String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                None
            }
        }
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP VFIO I/O fast path: /dev/kvm absent");
            return;
        }
        let checks = Arc::new(AtomicUsize::new(0));
        let mut root = PciRoot::new(1 << 32);
        root.add_device(Arc::new(Mutex::new(Probe(checks.clone()))))
            .unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            KvmVm::new().unwrap(),
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(root)),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        for _ in 0..100 {
            shared.io_write(0x80, &[0]);
            shared.mmio_write(crate::layout::MMIO32_BASE, &[0]);
        }
        assert_eq!(checks.load(Ordering::SeqCst), 0);
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn smi_delivery_waits_for_all_targets_and_preserves_queued_targets_on_pause() {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping SMI delivery test: /dev/kvm is unavailable");
            return;
        }
        let kvm = KvmVm::new().unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            kvm,
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(1 << 32))),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        for pause in [false, true] {
            *shared.state.lock() = RunState::Running;
            *shared.pending_smis.lock() = [0, 1].into_iter().collect();
            let (sent, received) = std::sync::mpsc::channel();
            let waiter = shared.clone();
            let thread = std::thread::spawn(move || {
                waiter.wait_smi_delivery();
                sent.send(()).unwrap();
            });
            assert!(received.recv_timeout(Duration::from_millis(10)).is_err());
            assert!(shared.take_pending_smi(0));
            assert!(received.recv_timeout(Duration::from_millis(10)).is_err());
            if pause {
                *shared.state.lock() = RunState::Paused;
            } else {
                assert!(shared.take_pending_smi(1));
            }
            received.recv_timeout(Duration::from_secs(1)).unwrap();
            thread.join().unwrap();
            assert_eq!(
                shared.save_pending_smis(),
                if pause { vec![1] } else { vec![] }
            );
        }
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn smi_for_the_issuer_alone_kicks_no_vcpu() {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping SMI kick test: /dev/kvm is unavailable");
            return;
        }
        let kvm = KvmVm::new().unwrap();
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            kvm,
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(1 << 32))),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        *shared.vcpus.lock() = (0..2)
            .map(|id| {
                (
                    id,
                    Arc::new(Mutex::new(shared.kvm.create_vcpu(id).unwrap())),
                )
            })
            .collect();
        crate::vcpu::install_kick_handler();
        // A registered thread stands in for a vCPU blocked in KVM_RUN: a kick
        // interrupts its sleep. `kicked` reports whether one arrived.
        let kicked = |issuer: u8, expect_issuer_targeted: bool| {
            let (ready, started) = std::sync::mpsc::channel();
            let registry = shared.clone();
            let sleeper = std::thread::spawn(move || {
                // SAFETY: pthread_self(3) reads the calling thread's own id.
                let tid = unsafe { libc::pthread_self() };
                registry.register_vcpu(tid);
                ready.send(()).unwrap();
                let request = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 300_000_000,
                };
                // SAFETY: nanosleep(2) with a valid request and no remainder.
                let interrupted = unsafe { libc::nanosleep(&request, std::ptr::null_mut()) } != 0;
                registry.unregister_vcpu(tid);
                interrupted
            });
            started.recv().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(shared.dispatch_smi(issuer), expect_issuer_targeted);
            assert_eq!(shared.save_pending_smis(), vec![0]);
            assert!(shared.take_pending_smi(0));
            sleeper.join().unwrap()
        };
        // Without broadcast only vCPU 0 is a target. It injects its own SMI.
        assert!(!kicked(0, true));
        // Raised by vCPU 1, the SMI has to take vCPU 0 out of KVM_RUN.
        assert!(kicked(1, false));
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn display_publication_without_clients_is_rate_limited() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vmlab_hv_display::{DisplayServer, Frame, FrameSource, InputSink, Pixels};

        struct Probe(AtomicUsize);
        impl FrameSource for Probe {
            fn frame(&self) -> std::io::Result<Frame> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Frame {
                    flags: Default::default(),
                    generation: 0,
                    width: 1,
                    height: 1,
                    stride: 4,
                    drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                    modifier: 0,
                    timestamp_ns: 0,
                    damage: vec![],
                    pixels: Pixels::Shm(Arc::new(vec![0; 4])),
                })
            }
            fn readback(&self, _: &Frame) -> std::io::Result<Vec<u8>> {
                Ok(vec![0; 4])
            }
        }
        impl InputSink for Probe {
            fn input(&self, _: vmlab_hv_display::Message) {}
        }

        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping display publication test: /dev/kvm is unavailable");
            return;
        }
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            KvmVm::new().unwrap(),
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(1 << 32))),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            1 << 32,
        );
        let probe = Arc::new(Probe(AtomicUsize::new(0)));
        *shared.display.lock() = Some(Arc::new(
            DisplayServer::new(probe.clone(), probe.clone()).unwrap(),
        ));
        *shared.last_frame.lock() = std::time::Instant::now() - Duration::from_millis(16);
        shared.poll_display();
        assert_eq!(probe.0.load(Ordering::SeqCst), 2);
        // Keep the interval deterministic even if the test thread is descheduled.
        *shared.last_frame.lock() = std::time::Instant::now() + Duration::from_secs(1);
        shared.poll_display();
        assert_eq!(probe.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_apple_framebuffer_is_captured_only_for_a_client_that_wants_frames() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vmlab_hv_devices::apple::bootfb::{BootFramebuffer, Geometry};
        use vmlab_hv_display::{
            Capabilities, Client, DisplayServer, Frame, FrameSource, InputSink, Pixels,
        };

        struct Probe(AtomicUsize);
        impl FrameSource for Probe {
            fn frame(&self) -> std::io::Result<Frame> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Frame {
                    flags: Default::default(),
                    generation: 0,
                    width: 1,
                    height: 1,
                    stride: 4,
                    drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                    modifier: 0,
                    timestamp_ns: 0,
                    damage: vec![],
                    pixels: Pixels::Shm(Arc::new(vec![0; 4])),
                })
            }
            fn readback(&self, _: &Frame) -> std::io::Result<Vec<u8>> {
                Ok(vec![0; 4])
            }
        }
        impl InputSink for Probe {
            fn input(&self, _: vmlab_hv_display::Message) {}
        }

        let ram = GuestRam::anonymous(crate::layout::MemLayout::new(16).unwrap()).unwrap();
        let shared = VmShared::emulated(
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(1 << 32))),
            ((0, 0), (0, 0)),
        );
        let geometry = Geometry {
            base: 0,
            width: 1,
            height: 1,
            stride: 4,
        };
        *shared.vga.lock() = Some(crate::display::Video::Apple(Arc::new(Mutex::new(
            BootFramebuffer::new(ram.device_mem.clone(), geometry),
        ))));
        let probe = Arc::new(Probe(AtomicUsize::new(0)));
        let server = Arc::new(DisplayServer::new(probe.clone(), probe.clone()).unwrap());
        *shared.display.lock() = Some(server.clone());
        let captures_of_a_poll = || {
            let before = probe.0.load(Ordering::SeqCst);
            *shared.last_frame.lock() = std::time::Instant::now() - Duration::from_millis(16);
            shared.poll_display();
            probe.0.load(Ordering::SeqCst) - before
        };
        assert_eq!(captures_of_a_poll(), 0);

        let (peer, stream) = std::os::unix::net::UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || server.serve_native(peer));
        let client = Client::from_stream(stream, Capabilities(Capabilities::FRAMES)).unwrap();
        assert_eq!(captures_of_a_poll(), 1);
        drop(client);
        worker.join().unwrap().unwrap();
        assert_eq!(captures_of_a_poll(), 0);
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn slow_display_does_not_block_audio_clock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use vmlab_hv_devices::audio::AudioClock;
        use vmlab_hv_display::{DisplayServer, Frame, FrameSource, InputSink, Pixels};

        struct SlowFrame {
            block: AtomicBool,
            entered: mpsc::Sender<()>,
            release: Mutex<mpsc::Receiver<()>>,
        }
        impl FrameSource for SlowFrame {
            fn frame(&self) -> std::io::Result<Frame> {
                if self.block.swap(false, Ordering::SeqCst) {
                    self.entered.send(()).unwrap();
                    self.release
                        .lock()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                }
                Ok(Frame {
                    flags: Default::default(),
                    generation: 0,
                    width: 1,
                    height: 1,
                    stride: 4,
                    drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                    modifier: 0,
                    timestamp_ns: 0,
                    damage: vec![],
                    pixels: Pixels::Shm(Arc::new(vec![0; 4])),
                })
            }
            fn readback(&self, _: &Frame) -> std::io::Result<Vec<u8>> {
                Ok(vec![0; 4])
            }
        }
        impl InputSink for SlowFrame {
            fn input(&self, _: vmlab_hv_display::Message) {}
        }
        struct Clock(mpsc::Sender<()>);
        impl AudioClock for Clock {
            fn advance(&mut self, _: Duration) -> Result<(), vmlab_hv_devices::DeviceError> {
                self.0.send(()).unwrap();
                Ok(())
            }
            fn set_paused(&mut self, _: bool) {}
        }

        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping audio clock test: /dev/kvm is unavailable");
            return;
        }
        let kvm = KvmVm::new().unwrap();
        let layout = crate::layout::MemLayout::q35(16).unwrap();
        let ram = GuestRam::anonymous(layout.clone()).unwrap();
        crate::memory::register_memslots(&kvm.vm, &ram).unwrap();
        let chipset = crate::chipset::Chipset::new(kvm.vm.clone(), &layout, 0, false).unwrap();
        let (ticks, clock) = mpsc::channel();
        *chipset.audio.lock() = Some(Arc::new(Mutex::new(Clock(ticks))));
        let signal = Arc::new(SleepSignal::default());
        let shared = VmShared::new(
            kvm,
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(layout.mmio64_base))),
            Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink()))),
            signal,
            layout.mmio64_base,
        );
        *shared.chipset.lock() = Some(chipset);
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let source = Arc::new(SlowFrame {
            block: AtomicBool::new(false),
            entered: entered_tx,
            release: Mutex::new(release_rx),
        });
        *shared.vga.lock() = Some(crate::display::Video::Standard(Arc::new(Mutex::new(
            vmlab_hv_devices::display::StandardVga::new("vga", &[0x55, 0xaa, 0]).unwrap(),
        ))));
        let mut vm = Vm::from_parts(shared.clone(), vec![], ram).unwrap();
        // Match binary startup: attach the server after VM construction.
        *shared.display.lock() = Some(Arc::new(
            DisplayServer::new(source.clone(), source.clone()).unwrap(),
        ));
        source.block.store(true, Ordering::SeqCst);
        *shared.last_frame.lock() = std::time::Instant::now() - Duration::from_millis(16);
        vm.start();
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        while clock.try_recv().is_ok() {}
        let progress = clock.recv_timeout(Duration::from_millis(50));
        release.send(()).unwrap();
        drop(vm);
        assert!(progress.is_ok(), "frame rendering blocked the audio clock");
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn quiesce_recovers_a_kick_lost_before_entering_kvm() {
        lost_kick(false);
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn shutdown_recovers_a_kick_lost_before_entering_kvm() {
        lost_kick(true);
    }

    fn lost_kick(shutdown: bool) {
        if !std::path::Path::new("/dev/kvm").exists() {
            return;
        }
        let kvm = KvmVm::new().unwrap();
        let layout = crate::layout::MemLayout::new(16).unwrap();
        let ram = GuestRam::anonymous(layout.clone()).unwrap();
        crate::memory::register_memslots(&kvm.vm, &ram).unwrap();
        ram.mem
            .write_slice(&[0xfa, 0xf4, 0xeb, 0xfd], GuestAddress(0x8000))
            .unwrap();
        let signal = Arc::new(SleepSignal::default());
        let pm = Arc::new(Mutex::new(PmDevice::new(Arc::new(NullIrq), signal.sink())));
        let shared = VmShared::new(
            kvm,
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(layout.mmio64_base))),
            pm,
            signal,
            layout.mmio64_base,
        );
        let mut cpu = shared.kvm.create_vcpu(0).unwrap();
        crate::loader::init_real_mode(&mut cpu, 0x8000).unwrap();
        let mut vm = Vm::from_parts(shared.clone(), vec![(0, cpu)], ram).unwrap();
        vm.start();
        std::thread::sleep(Duration::from_millis(50));
        if shutdown {
            // Record quit without a pending signal, modeling an exit kick
            // consumed just before the blocked KVM_RUN.
            *shared.state.lock() = RunState::ShuttingDown;
            *shared.exit.lock() = Some(ExitReason::Shutdown(ShutdownReason::HostRequest));
            shared
                .exit_announced
                .store(true, std::sync::atomic::Ordering::Release);
            let start = std::time::Instant::now();
            vm.wait();
            assert!(start.elapsed() < Duration::from_millis(250));
            return;
        }
        // Model a kick consumed between the run-state check and KVM_RUN:
        // the vCPU is blocked in HLT, with a paused state and no pending signal.
        *shared.state.lock() = RunState::Paused;
        let result = shared.wait_quiesced(Duration::from_millis(250));
        vm.handle().quit();
        vm.wait();
        assert!(result.is_ok(), "{result:?}");
    }
}
