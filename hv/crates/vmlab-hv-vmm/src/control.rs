//! The control-socket side: mapping protocol commands onto a machine and
//! serving the socket with the protocol crate's server.

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;

use vmlab_hv_devices::virtio::balloon::{BALLOON_PAGE, Balloon};
use vmlab_hv_devices::virtio::pci::VirtioPciDevice;
use vmlab_hv_proto::control::{Capability, Command, ErrorCode, Outcome, RunState};
use vmlab_hv_proto::server::Server;

use crate::error::VmmError;
use crate::vm::{VmHandle, VmShared};

/// The same transport the guest and snapshot registry use.
pub(crate) struct BalloonControl {
    node: Arc<parking_lot::Mutex<VirtioPciDevice>>,
    memory_mib: u64,
}

impl BalloonControl {
    pub(crate) fn install(
        vm: &Arc<VmShared>,
        node: Arc<parking_lot::Mutex<VirtioPciDevice>>,
        memory_mib: u64,
    ) {
        let weak = Arc::downgrade(vm);
        Self::device(&mut node.lock()).on_actual_change(move |pages| {
            if let Some(vm) = weak.upgrade() {
                vm.emit(vmlab_hv_proto::control::Event::BalloonChanged {
                    actual_bytes: Self::remaining(memory_mib, pages),
                });
            }
        });
        assert!(vm.balloon.set(Self { node, memory_mib }).is_ok());
    }

    fn device(node: &mut VirtioPciDevice) -> &mut Balloon {
        (node.device_mut() as &mut dyn std::any::Any)
            .downcast_mut()
            .expect("balloon transport")
    }

    fn remaining(memory_mib: u64, pages: u32) -> u64 {
        (memory_mib << 20).saturating_sub(u64::from(pages) * BALLOON_PAGE)
    }

    fn set_target(&self, target_mib: u64) -> Outcome {
        let pages = self
            .memory_mib
            .checked_sub(target_mib)
            .and_then(|mib| u32::try_from(mib * ((1 << 20) / BALLOON_PAGE)).ok());
        let Some(pages) = pages else {
            return Outcome::Error {
                code: ErrorCode::InvalidArgument,
                message: "target_mib exceeds guest RAM or balloon capacity".into(),
            };
        };
        Self::device(&mut self.node.lock()).set_target_pages(pages);
        Outcome::Ok { status: None }
    }

    fn stats(&self) -> Outcome {
        let mut node = self.node.lock();
        let balloon = Self::device(&mut node);
        balloon.request_stats();
        // A guest can supply a full MiB of binary tuples. Allow 32 bytes
        // per JSON pair and reserve space for the reply envelope.
        if balloon.stats().len() > (vmlab_hv_proto::codec::MAX_LINE_BYTES - 512) / 32 {
            return Outcome::Error {
                code: ErrorCode::Internal,
                message: "balloon statistics exceed the control message limit".into(),
            };
        }
        Outcome::BalloonStats {
            target_mib: Self::remaining(self.memory_mib, balloon.target_pages()) >> 20,
            actual_bytes: Self::remaining(self.memory_mib, balloon.actual_pages()),
            released_bytes: balloon.released_bytes(),
            stats: balloon.stats().to_vec(),
        }
    }
}

/// Maps control [`Command`]s to the machine. Protocol mechanics (handshake,
/// framing, reply ids) live in `vmlab-hv-proto`'s server; this is the VMM's
/// policy.
pub struct ControlHandler {
    network: vmlab_hv_devices::virtio::net::NetBackendRegistry,
    vm: VmHandle,
    /// Builds the backend for one attach: the real path opens the usbdevfs
    /// node; tests substitute a fake device.
    usb_opener: UsbOpener,
}

/// What an attach opens: (hostbus, hostaddr, hostport) to a USB backend.
pub type UsbOpener = Arc<
    dyn Fn(u16, u16, &str) -> Result<Box<dyn vmlab_hv_devices::usb::UsbDevice>, String>
        + Send
        + Sync,
>;

/// Verify the opened USB node before taking over its interfaces.
fn open_usb_host(
    bus: u16,
    dev: u16,
    port: &str,
) -> Result<Box<dyn vmlab_hv_devices::usb::UsbDevice>, String> {
    let host =
        vmlab_hv_devices::usb::HostUsbDevice::open(format!("{bus:03}-{dev:03}"), bus, dev, port)
            .map_err(|e| e.to_string())?;
    Ok(Box::new(host))
}

impl ControlHandler {
    pub fn new(vm: VmHandle) -> Self {
        ControlHandler {
            network: Default::default(),
            vm,
            usb_opener: Arc::new(open_usb_host),
        }
    }

    /// A handler whose attach path builds its devices through `opener`.
    pub fn with_usb_opener(vm: VmHandle, opener: UsbOpener) -> Self {
        ControlHandler {
            network: Default::default(),
            vm,
            usb_opener: opener,
        }
    }

    pub fn with_network(
        vm: VmHandle,
        network: vmlab_hv_devices::virtio::net::NetBackendRegistry,
    ) -> Self {
        Self {
            vm,
            network,
            usb_opener: Arc::new(open_usb_host),
        }
    }

    pub fn handle_with_fds(&self, command: Command, fds: Vec<OwnedFd>) -> Outcome {
        if let Command::NetAttach {
            mac,
            queue_pairs,
            vhost,
        } = command
        {
            if self.vm.status() != RunState::Paused {
                return Outcome::Error {
                    code: ErrorCode::InvalidState,
                    message: "net_attach requires a paused machine before NIC activation".into(),
                };
            }
            return match self.network.install(&mac, queue_pairs, vhost, fds) {
                Ok(()) => Outcome::Ok { status: None },
                Err(error) => Outcome::Error {
                    code: if error.kind() == std::io::ErrorKind::NotFound {
                        ErrorCode::DeviceNotFound
                    } else {
                        ErrorCode::InvalidArgument
                    },
                    message: error.to_string(),
                },
            };
        }
        if !fds.is_empty() {
            return Outcome::Error {
                code: ErrorCode::InvalidArgument,
                message: "this command does not accept descriptors".into(),
            };
        }
        self.handle(command)
    }

    pub fn handle(&self, command: Command) -> Outcome {
        match command {
            Command::NetAttach { .. } => self.handle_with_fds(command, Vec::new()),
            Command::Debug { request } => crate::debug::handle(self.vm.shared(), request),
            Command::Unsupported => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "unsupported request".into(),
            },
            Command::SetLogFilter { filter } => match self.vm.set_log_filter(&filter) {
                Ok(()) => Outcome::Ok { status: None },
                Err(message) => Outcome::Error {
                    code: ErrorCode::InvalidArgument,
                    message,
                },
            },
            Command::DumpDiagnostics => match self.vm.dump_diagnostics() {
                Ok(()) => Outcome::Ok { status: None },
                Err(message) => Outcome::Error {
                    code: ErrorCode::Internal,
                    message,
                },
            },
            Command::SetBalloonTarget { .. } | Command::BalloonStats => {
                let Some(balloon) = self.vm.shared().balloon.get() else {
                    return Outcome::Error {
                        code: ErrorCode::Unsupported,
                        message: "machine has no balloon".into(),
                    };
                };
                if let Command::SetBalloonTarget { target_mib } = command {
                    balloon.set_target(target_mib)
                } else {
                    balloon.stats()
                }
            }
            Command::Status => Outcome::Ok {
                status: Some(self.vm.status()),
            },
            Command::Resume if !self.network.ready() => Outcome::Error {
                code: ErrorCode::InvalidState,
                message: "TAP network descriptors must be installed before resume".into(),
            },
            Command::Resume => match self.vm.resume() {
                Ok(state) => Outcome::Ok {
                    status: Some(state),
                },
                Err(message) => Outcome::Error {
                    code: ErrorCode::InvalidState,
                    message,
                },
            },
            Command::Pause => match self.vm.pause() {
                Ok(state) => Outcome::Ok {
                    status: Some(state),
                },
                Err(message) => Outcome::Error {
                    code: ErrorCode::InvalidState,
                    message,
                },
            },
            Command::Powerdown => match self.vm.powerdown() {
                Ok(state) => Outcome::Ok {
                    status: Some(state),
                },
                Err(message) => Outcome::Error {
                    code: ErrorCode::InvalidState,
                    message,
                },
            },
            Command::Quit => {
                self.vm.quit();
                Outcome::Ok {
                    status: Some(RunState::ShuttingDown),
                }
            }
            Command::DeviceAdd {
                id,
                driver,
                bus,
                hostbus,
                hostaddr,
                hostport,
            } => {
                // The adapter of an Apple machine's type C port (card #1555).
                if driver == crate::apple::TYPEC_DRIVER {
                    return match self.vm.typec_plug(&id, true) {
                        Some(Ok(())) => Outcome::Ok { status: None },
                        Some(Err((code, message))) => Outcome::Error { code, message },
                        None => Outcome::Error {
                            code: ErrorCode::Unsupported,
                            message: format!("{driver:?} is a device of the apple machine"),
                        },
                    };
                }
                if driver != "usb-host" {
                    return Outcome::Error {
                        code: ErrorCode::Unsupported,
                        message: format!("device_add supports usb-host, not {driver:?}"),
                    };
                }
                if let Some(bus) = bus.as_deref()
                    && bus != "usbx.0"
                {
                    return Outcome::Error {
                        code: ErrorCode::Unsupported,
                        message: format!("device_add supports the usbx.0 bus, not {bus:?}"),
                    };
                }
                let (hostbus, hostaddr) = match (u16::try_from(hostbus), u16::try_from(hostaddr)) {
                    (Ok(bus), Ok(addr)) => (bus, addr),
                    _ => {
                        return Outcome::Error {
                            code: ErrorCode::Unsupported,
                            message: format!(
                                "hostbus {hostbus} or hostaddr {hostaddr} out of range"
                            ),
                        };
                    }
                };
                let opener = self.usb_opener.clone();
                match self.vm.attach_usb(&id, hostbus, hostaddr, &hostport, &|| {
                    (opener)(hostbus, hostaddr, &hostport)
                }) {
                    Ok(_port) => Outcome::Ok { status: None },
                    Err((code, message)) => Outcome::Error { code, message },
                }
            }
            Command::DeviceDel { id } => match self.vm.typec_plug(&id, false) {
                // The adapter of an Apple machine's type C port (card #1555).
                Some(Ok(())) => Outcome::Ok { status: None },
                Some(Err((code, message))) => Outcome::Error { code, message },
                None => match self.vm.detach_usb(&id) {
                    Ok(_port) => Outcome::Ok { status: None },
                    Err(code) => Outcome::Error {
                        code,
                        message: format!("no attached USB device with id {id:?}"),
                    },
                },
            },
            Command::EjectMedia { id } => match self.vm.eject_media(&id) {
                Ok(()) => Outcome::Ok { status: None },
                Err((code, message)) => Outcome::Error { code, message },
            },
            Command::ChangeMedia { id, path } => match self.vm.change_media(&id, &path) {
                Ok(()) => Outcome::Ok { status: None },
                Err((code, message)) => Outcome::Error { code, message },
            },
            Command::SnapshotSave { name } => {
                snapshot_outcome(self.vm.status(), crate::snapshot::save(&self.vm, &name))
            }
            Command::SnapshotLoad { name } => {
                snapshot_outcome(self.vm.status(), crate::snapshot::load(&self.vm, &name))
            }
            Command::SnapshotDelete { name } => {
                snapshot_outcome(self.vm.status(), crate::snapshot::delete(&self.vm, &name))
            }
        }
    }
}

/// Map a snapshot operation onto a protocol outcome.
fn snapshot_outcome(
    status: RunState,
    result: Result<(), crate::snapshot::SnapshotError>,
) -> Outcome {
    match result {
        Ok(()) => Outcome::Ok {
            status: Some(status),
        },
        Err(e) => Outcome::Error {
            code: match &e {
                crate::snapshot::SnapshotError::Unsupported(_) => ErrorCode::Unsupported,
                crate::snapshot::SnapshotError::NotFound(_) => ErrorCode::SnapshotNotFound,
                crate::snapshot::SnapshotError::Incompatible(_) => ErrorCode::SnapshotIncompatible,
                crate::snapshot::SnapshotError::Internal(_) => ErrorCode::Internal,
            },
            message: e.to_string(),
        },
    }
}

/// Bind the control socket and start serving it on its own thread. Machine
/// events are broadcast to every connected client through the returned
/// wiring; the caller keeps the machine handle.
pub fn serve(path: &Path, vm: &VmHandle) -> Result<std::thread::JoinHandle<()>, VmmError> {
    serve_with_network(path, vm, Default::default())
}

pub fn serve_with_network(
    path: &Path,
    vm: &VmHandle,
    network: vmlab_hv_devices::virtio::net::NetBackendRegistry,
) -> Result<std::thread::JoinHandle<()>, VmmError> {
    if path.exists() {
        return Err(VmmError::Control(format!(
            "control socket path {} already exists",
            path.display()
        )));
    }
    let listener = UnixListener::bind(path)
        .map_err(|e| VmmError::Control(format!("binding {}: {e}", path.display())))?;

    let weak = Arc::downgrade(vm.shared());
    let mut capabilities = vec![Capability::NetFds];
    // Snapshots and the debug port of an emulated machine come with card
    // C14 of phase 3d.
    if let Some(kvm) = vm.shared().kvm.get() {
        capabilities.insert(0, Capability::Snapshots);
        if kvm.kvm.check_extension(kvm_ioctls::Cap::SetGuestDebug) {
            capabilities.push(Capability::Debug);
        }
    }
    if crate::diagnostics::report::configured() {
        capabilities.push(Capability::Diagnostics);
    }
    if vm.shared().vga.lock().is_some() {
        capabilities.extend([Capability::Display, Capability::Input]);
    } else if vm.shared().is_raspi()
        && (vm.shared().xhci.lock().is_some() || vm.shared().dwc2.lock().is_some())
    {
        // The keyboard and tablet of the VL805 or of the DWC2's hub, with
        // no screen (RC4, RC12).
        capabilities.push(Capability::Input);
    }
    if vm.shared().usb_hotplug() {
        capabilities.push(Capability::Hotplug);
    }
    if vm.shared().balloon.get().is_some() {
        capabilities.push(Capability::Balloon);
    }
    if vm.shared().has_optical() {
        capabilities.push(Capability::Media);
    }
    let server: Server<_> = Server::with_hotplug(
        env!("CARGO_PKG_VERSION"),
        capabilities,
        move |command, fds| match weak.upgrade() {
            Some(shared) => {
                ControlHandler::with_network(VmHandle::from_shared(shared), network.clone())
                    .handle_with_fds(command, fds)
            }
            None => Outcome::Error {
                code: ErrorCode::InvalidState,
                message: "machine has exited".into(),
            },
        },
    );
    let broadcaster = server.clone();
    vm.set_event_sink(Arc::new(move |event| broadcaster.broadcast(event)));

    let weak = Arc::downgrade(vm.shared());
    std::thread::Builder::new()
        .name("control-serve".to_string())
        .spawn(move || {
            let _ = crate::diagnostics::signal::ensure_alt_stack();
            if let Err(e) = server.serve_until(listener, || {
                weak.upgrade().is_none_or(|shared| shared.finalized())
            }) {
                log::error!("control: accept loop ended: {e}");
                if let Some(shared) = weak.upgrade() {
                    VmHandle::from_shared(shared)
                        .runtime_error(format!("control accept loop: {e}"));
                }
            }
        })
        .map_err(|e| VmmError::Control(format!("spawning control thread: {e}")))
}

#[cfg(test)]
mod balloon_tests {
    use parking_lot::Mutex;
    use virtio_queue::{Queue, QueueT};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_devices::{GuestMemory, VirtioInterrupt};
    use vmlab_hv_proto::client::Client;
    use vmlab_hv_proto::control::Event;

    use super::*;
    use crate::bus::{IoBus, MmioBus};
    use crate::pci::PciRoot;

    fn machine() -> VmHandle {
        VmHandle::from_shared(VmShared::emulated(
            IoBus::new(),
            MmioBus::new(),
            Arc::new(Mutex::new(PciRoot::new(1 << 32))),
            ((0, 0), (0, 0)),
        ))
    }

    struct Interrupt;
    impl VirtioInterrupt for Interrupt {
        fn notify_queue(&self, _: u16) {}
        fn notify_config(&self) {}
    }

    #[test]
    fn balloon_over_the_control_socket() {
        let vm = machine();
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let node = Arc::new(Mutex::new(VirtioPciDevice::new(
            "balloon0",
            Box::new(Balloon::new("balloon0", 0)),
            mem.clone(),
            None,
            None,
        )));
        BalloonControl::install(vm.shared(), node.clone(), 1024);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let server = serve(&path, &vm).unwrap();
        let mut client = Client::connect(path).unwrap();
        assert!(client.has_capability(Capability::Balloon));
        let set = |target_mib| Command::SetBalloonTarget { target_mib };
        assert_eq!(client.call(set(768)).unwrap(), Outcome::Ok { status: None });
        assert!(matches!(
            client.call(set(1025)).unwrap(),
            Outcome::Error {
                code: ErrorCode::InvalidArgument,
                ..
            }
        ));
        assert_eq!(
            client.call(Command::BalloonStats).unwrap(),
            Outcome::BalloonStats {
                target_mib: 768,
                actual_bytes: 1024 << 20,
                released_bytes: 0,
                stats: vec![],
            }
        );
        assert!(client.take_events().is_empty());

        // Offer one free-memory sample on queue 2, descriptor 0.
        let mut stats = Queue::new(16).unwrap();
        stats.set_desc_table_address(Some(0x1000), Some(0));
        stats.set_avail_ring_address(Some(0x2000), Some(0));
        stats.set_used_ring_address(Some(0x3000), Some(0));
        stats.set_ready(true);
        mem.write_obj(0x4000u64.to_le(), GuestAddress(0x1000))
            .unwrap();
        mem.write_obj(10u32.to_le(), GuestAddress(0x1008)).unwrap();
        mem.write_obj(1u16.to_le(), GuestAddress(0x2002)).unwrap();
        mem.write_obj(4u16.to_le(), GuestAddress(0x4000)).unwrap();
        mem.write_obj(4096u64.to_le(), GuestAddress(0x4002))
            .unwrap();
        {
            let mut transport = node.lock();
            let device = transport.device_mut();
            device.ack_features(device.features());
            let queues = vec![Queue::new(16).unwrap(), Queue::new(16).unwrap(), stats];
            device
                .activate(mem.clone(), Arc::new(Interrupt), queues)
                .unwrap();
            device.queue_notify(2);
            for _ in 0..2 {
                device.write_config(4, &1u32.to_le_bytes());
            }
        }
        let actual_bytes = (1024 << 20) - BALLOON_PAGE;
        assert_eq!(
            client.call(Command::BalloonStats).unwrap(),
            Outcome::BalloonStats {
                target_mib: 768,
                actual_bytes,
                released_bytes: 0,
                stats: vec![(4, 4096)],
            }
        );
        assert_eq!(mem.read_obj::<u16>(GuestAddress(0x3002)).unwrap(), 1);
        assert_eq!(
            client.take_events(),
            vec![Event::BalloonChanged { actual_bytes }]
        );
        drop(client);
        drop(vm);
        server.join().unwrap();
    }

    #[test]
    fn no_balloon_refuses_both_commands() {
        let vm = machine();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let server = serve(&path, &vm).unwrap();
        let mut client = Client::connect(path).unwrap();
        assert!(!client.has_capability(Capability::Balloon));
        let set = Command::SetBalloonTarget { target_mib: 512 };
        for command in [set, Command::BalloonStats] {
            assert!(matches!(
                client.call(command).unwrap(),
                Outcome::Error {
                    code: ErrorCode::Unsupported,
                    ..
                }
            ));
        }
        drop(client);
        drop(vm);
        server.join().unwrap();
    }
}

#[cfg(test)]
mod usb_tests {
    use std::sync::Arc;
    use std::sync::Mutex as StdMutex;

    use vmlab_hv_devices::MsiMessage;
    use vmlab_hv_devices::usb::{SetupPacket, UsbDevice, UsbSpeed, UsbTransfer, XhciController};
    use vmlab_hv_proto::control::{Command, Event, Outcome};

    use super::*;
    use crate::bus::{IoBus, MmioBus};
    use crate::kvm::KvmVm;
    use crate::memory::GuestRam;
    use crate::pci::PciRoot;
    use crate::pm::{PmDevice, SleepSignal};
    use crate::vm::VmShared;

    struct NullIrq;
    impl vmlab_hv_devices::IrqLine for NullIrq {
        fn set_level(&self, _high: bool) {}
    }

    /// A host-backed device that reports itself lost when its flag is set.
    struct FakeHostDevice {
        lost: Arc<StdMutex<bool>>,
    }

    impl UsbDevice for FakeHostDevice {
        fn speed(&self) -> UsbSpeed {
            UsbSpeed::High
        }
        fn reset(&mut self) {}
        fn control(&mut self, _setup: SetupPacket, _data: &[u8]) -> UsbTransfer {
            UsbTransfer::Ack(Vec::new())
        }
        fn transfer(&mut self, _endpoint: u8, _data: &[u8], _max_length: usize) -> UsbTransfer {
            UsbTransfer::Nak
        }
        fn is_lost(&self) -> bool {
            *self.lost.lock().unwrap()
        }
        fn is_host_backed(&self) -> bool {
            true
        }
    }

    impl vmlab_hv_devices::Snapshot for FakeHostDevice {
        fn state_id(&self) -> String {
            "fake-host".into()
        }
        fn save_state(&self) -> Result<Vec<u8>, vmlab_hv_devices::DeviceError> {
            Err(vmlab_hv_devices::DeviceError::State(
                "host device snapshots refused".into(),
            ))
        }
        fn restore_state(&mut self, _bytes: &[u8]) -> Result<(), vmlab_hv_devices::DeviceError> {
            Err(vmlab_hv_devices::DeviceError::State(
                "host device snapshots refused".into(),
            ))
        }
    }

    #[derive(Default)]
    struct Sinks(StdMutex<Vec<MsiMessage>>);
    impl vmlab_hv_devices::MsiSink for Sinks {
        fn signal(&self, message: MsiMessage) {
            self.0.lock().unwrap().push(message);
        }
    }

    /// One machine: a shared VM with an xHCI and the hot-plug flag set, a
    /// control handler with a fake opener, and an event collector.
    struct Fixture {
        handler: ControlHandler,
        handle: crate::vm::VmHandle,
        events: Arc<StdMutex<Vec<Event>>>,
        lost: Arc<StdMutex<bool>>,
        shared: Arc<VmShared>,
        _vm: crate::vm::Vm,
    }

    fn kvm_or_skip() -> Option<KvmVm> {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping: /dev/kvm is not available");
            return None;
        }
        match KvmVm::new() {
            Ok(vm) => Some(vm),
            Err(e) => {
                eprintln!("skipping: cannot create KVM VM: {e}");
                None
            }
        }
    }

    fn fixture() -> Option<Fixture> {
        let kvm = kvm_or_skip()?;
        let layout = crate::layout::MemLayout::new(16).ok()?;
        let ram = GuestRam::anonymous(layout.clone()).ok()?;
        crate::memory::register_memslots(&kvm.vm, &ram).ok()?;
        let pci_root = Arc::new(parking_lot::Mutex::new(PciRoot::new(layout.mmio64_base)));
        let sleep_signal = Arc::new(SleepSignal::default());
        let pm = Arc::new(parking_lot::Mutex::new(PmDevice::new(
            Arc::new(NullIrq),
            sleep_signal.sink(),
        )));
        let shared = VmShared::new(
            kvm,
            IoBus::new(),
            MmioBus::new(),
            pci_root,
            pm,
            sleep_signal,
            layout.mmio64_base,
        );
        let controller = Arc::new(parking_lot::Mutex::new(XhciController::new(
            "xhci",
            ram.device_mem.clone(),
            Arc::new(Sinks::default()),
            None,
        )));
        *shared.xhci.lock() = Some(controller);
        shared
            .usb_hotplug
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let events: Arc<StdMutex<Vec<Event>>> = Arc::default();
        shared.set_event_sink({
            let events = events.clone();
            Arc::new(move |event| events.lock().unwrap().push(event))
        });
        let vm = crate::vm::Vm::from_parts(shared.clone(), Vec::new(), ram).ok()?;
        let lost: Arc<StdMutex<bool>> = Arc::default();
        let opener_lost = lost.clone();
        let handler = ControlHandler::with_usb_opener(
            vm.handle(),
            Arc::new(move |bus, dev, port| {
                assert_eq!((bus, dev, port), (1, 5, "2"));
                Ok(Box::new(FakeHostDevice {
                    lost: opener_lost.clone(),
                }) as Box<dyn UsbDevice>)
            }),
        );
        Some(Fixture {
            handler,
            handle: vm.handle(),
            events,
            lost,
            shared: vm.handle().shared().clone(),
            _vm: vm,
        })
    }

    fn device_add(id: &str, driver: &str, bus: Option<&str>) -> Command {
        Command::DeviceAdd {
            id: id.to_owned(),
            driver: driver.to_owned(),
            bus: bus.map(str::to_owned),
            hostbus: 1,
            hostaddr: 5,
            hostport: "2".to_owned(),
        }
    }

    #[test]
    fn exit_returns_host_devices_while_control_handles_survive() {
        use crate::vm::{ExitReason, Vm};
        use vmlab_hv_proto::client::Client;
        use vmlab_hv_proto::control::ShutdownReason;

        for reason in [
            ExitReason::Shutdown(ShutdownReason::HostRequest),
            ExitReason::Shutdown(ShutdownReason::GuestShutdown),
            ExitReason::HostSignal(libc::SIGTERM),
        ] {
            let layout = crate::layout::MemLayout::new(16).unwrap();
            let ram = GuestRam::anonymous(layout.clone()).unwrap();
            let shared = VmShared::emulated(
                IoBus::new(),
                MmioBus::new(),
                Arc::new(parking_lot::Mutex::new(PciRoot::new(layout.mmio64_base))),
                ((0, 0), (0, 0)),
            );
            let controller = Arc::new(parking_lot::Mutex::new(XhciController::new(
                "xhci",
                ram.device_mem.clone(),
                Arc::new(Sinks::default()),
                None,
            )));
            *shared.xhci.lock() = Some(controller.clone());
            shared
                .usb_hotplug
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let vm = Vm::from_emulated::<crate::vcpu::emulated::EmulatedVcpu>(
                shared.clone(),
                Vec::new(),
                ram,
            )
            .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("control.sock");
            let server = serve(&path, &vm.handle()).unwrap();
            let mut client = Client::connect(path).unwrap();
            assert!(client.has_capability(Capability::Hotplug));

            // Only the backends own strong references to this flag after attach.
            let lost = Arc::new(StdMutex::new(false));
            let live = Arc::downgrade(&lost);
            let handler = ControlHandler::with_usb_opener(
                vm.handle(),
                Arc::new(move |_, _, _| Ok(Box::new(FakeHostDevice { lost: lost.clone() }))),
            );
            for id in ["one", "two"] {
                assert_eq!(
                    handler.handle(device_add(id, "usb-host", None)),
                    Outcome::Ok { status: None }
                );
            }
            drop(handler);
            assert_eq!(live.strong_count(), 2);
            let handle = vm.handle();
            match reason {
                ExitReason::Shutdown(ShutdownReason::HostRequest) => {
                    assert_eq!(
                        client.call(Command::Quit).unwrap(),
                        Outcome::Ok {
                            status: Some(RunState::ShuttingDown)
                        }
                    );
                }
                ExitReason::HostSignal(signal) => handle.host_signal(signal),
                _ => shared.request_exit(reason.clone()),
            }
            assert_eq!(vm.wait(), reason);
            server.join().unwrap();
            assert_eq!(live.strong_count(), 0, "{reason:?}");
            assert!(shared.usb_attachments.lock().is_empty());
            assert!(controller.lock().port_free(6));
            assert_eq!(
                handle.attach_usb("late", 1, 5, "2", &|| panic!("opened after exit")),
                Err((ErrorCode::InvalidState, "machine has exited".into()))
            );
        }
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn attach_and_detach_round_trip_with_events() {
        let Some(f) = fixture() else { return };
        // The device lands on a USB2 root port past the tablet.
        match f
            .handler
            .handle(device_add("usbhost-1-5", "usb-host", Some("usbx.0")))
        {
            Outcome::Ok { .. } => {}
            other => panic!("attach failed: {other:?}"),
        }
        let attachments = f.shared.usb_attachments.lock().clone();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].id, "usbhost-1-5");
        assert_eq!(attachments[0].port, 6);
        assert_eq!(attachments[0].hostport, "2");
        assert!(
            f.shared
                .xhci
                .lock()
                .as_ref()
                .unwrap()
                .lock()
                .has_host_devices()
        );

        // Duplicate ids and unknown drivers/buses are refused.
        assert!(matches!(
            f.handler
                .handle(device_add("usbhost-1-5", "usb-host", Some("usbx.0"))),
            Outcome::Error {
                code: ErrorCode::Unsupported,
                ..
            }
        ));
        assert!(matches!(
            f.handler.handle(device_add("x", "vfio-pci", None)),
            Outcome::Error {
                code: ErrorCode::Unsupported,
                ..
            }
        ));
        assert!(matches!(
            f.handler
                .handle(device_add("x", "usb-host", Some("other.0"))),
            Outcome::Error {
                code: ErrorCode::Unsupported,
                ..
            }
        ));

        // An online snapshot is refused while the device is attached (D9):
        // the refusal comes before any registry or run-state work.
        let saved = crate::snapshot::save(&f.handle, "nope");
        assert!(matches!(
            saved,
            Err(crate::snapshot::SnapshotError::Unsupported(ref message))
                if message.contains("host USB")
        ));

        // Detach: the reply is ok and a device_deleted event follows.
        assert!(matches!(
            f.handler.handle(Command::DeviceDel {
                id: "usbhost-1-5".into()
            }),
            Outcome::Ok { .. }
        ));
        assert!(f.shared.usb_attachments.lock().is_empty());
        assert!(
            !f.shared
                .xhci
                .lock()
                .as_ref()
                .unwrap()
                .lock()
                .has_host_devices()
        );
        assert_eq!(
            *f.events.lock().unwrap(),
            vec![Event::DeviceDeleted {
                id: "usbhost-1-5".into()
            }]
        );
        // Unknown ids say so.
        assert!(matches!(
            f.handler.handle(Command::DeviceDel { id: "ghost".into() }),
            Outcome::Error {
                code: ErrorCode::DeviceNotFound,
                ..
            }
        ));
    }

    /// `eject_media` empties the named CD-ROM on AHCI or IDE and leaves its
    /// tray closed; an empty drive ejects again, and an unknown id is
    /// `device_not_found`.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn eject_media_empties_a_cdrom_on_either_bus() {
        use vmlab_hv_devices::ahci::Ahci;
        use vmlab_hv_devices::ide::Ide;
        let Some(f) = fixture() else { return };
        assert!(!f.shared.has_optical());
        let dir = tempfile::tempdir().unwrap();
        let iso = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, vec![0x5a; 4096]).unwrap();
            vmlab_disk::open(&path, vmlab_disk::Format::Raw, true).unwrap()
        };
        let mem = f.shared.ram.lock().clone().unwrap().mem.clone();
        let ahci = Arc::new(parking_lot::Mutex::new(Ahci::new(
            "ahci",
            mem.clone(),
            Arc::new(NullIrq),
            Arc::new(Sinks::default()),
        )));
        ahci.lock().attach_cdrom(2, Some(iso("a.iso"))).unwrap();
        let ide = Arc::new(parking_lot::Mutex::new(Ide::new(
            "ide",
            mem,
            [Arc::new(NullIrq), Arc::new(NullIrq)],
        )));
        ide.lock().attach_cdrom(1, 0, Some(iso("b.iso"))).unwrap();
        *f.shared.optical.lock() = vec![
            (
                "cd0".into(),
                crate::vm::OpticalSlot::Ahci {
                    controller: ahci.clone(),
                    port: 2,
                },
            ),
            (
                "cd1".into(),
                crate::vm::OpticalSlot::Ide {
                    controller: ide.clone(),
                    channel: 1,
                    unit: 0,
                },
            ),
        ];
        assert!(f.shared.has_optical());
        let empty = vmlab_hv_devices::ahci::MediaState {
            present: false,
            tray_open: false,
            locked: false,
        };
        let eject = |id: &str| f.handler.handle(Command::EjectMedia { id: id.into() });
        assert!(ahci.lock().media_state(2).unwrap().present);
        assert!(matches!(eject("cd0"), Outcome::Ok { .. }));
        assert_eq!(ahci.lock().media_state(2).unwrap(), empty);
        assert!(ide.lock().media_state(1, 0).unwrap().present);
        assert!(matches!(eject("cd1"), Outcome::Ok { .. }));
        assert_eq!(ide.lock().media_state(1, 0).unwrap(), empty);
        assert!(matches!(eject("cd0"), Outcome::Ok { .. }));
        assert!(matches!(
            eject("disk0"),
            Outcome::Error { code: ErrorCode::DeviceNotFound, ref message } if message.contains("disk0")
        ));
        // `change_media` fills either drive with a new medium, and leaves
        // a drive as it was when the image is no CD-ROM medium.
        let change = |id: &str, name: &str| {
            f.handler.handle(Command::ChangeMedia {
                id: id.into(),
                path: dir.path().join(name),
            })
        };
        std::fs::write(dir.path().join("c.iso"), vec![0x33; 4096]).unwrap();
        std::fs::write(dir.path().join("odd.iso"), vec![0x33; 1000]).unwrap();
        let present = vmlab_hv_devices::ahci::MediaState {
            present: true,
            ..empty
        };
        assert!(matches!(change("cd0", "c.iso"), Outcome::Ok { .. }));
        assert_eq!(ahci.lock().media_state(2).unwrap(), present);
        assert!(matches!(change("cd1", "c.iso"), Outcome::Ok { .. }));
        assert_eq!(ide.lock().media_state(1, 0).unwrap(), present);
        assert!(matches!(
            change("cd0", "odd.iso"),
            Outcome::Error {
                code: ErrorCode::InvalidArgument,
                ..
            }
        ));
        assert_eq!(ahci.lock().media_state(2).unwrap(), present);
        assert!(matches!(
            change("cd2", "c.iso"),
            Outcome::Error {
                code: ErrorCode::DeviceNotFound,
                ..
            }
        ));
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn a_machine_without_hotplug_refuses_attaches() {
        let Some(f) = fixture() else { return };
        f.shared
            .usb_hotplug
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            f.handler.handle(device_add("usbhost-1-5", "usb-host", Some("usbx.0"))),
            Outcome::Error { code: ErrorCode::Unsupported, ref message } if message.contains("usb = true")
        ));
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn concurrent_detaches_emit_one_event() {
        let Some(f) = fixture() else { return };
        assert!(matches!(
            f.handler
                .handle(device_add("usbhost-1-5", "usb-host", Some("usbx.0"))),
            Outcome::Ok { .. }
        ));
        let controller = f.shared.xhci.lock().clone().unwrap();
        let held = controller.lock();
        let start = Arc::new(std::sync::Barrier::new(17));
        let workers: Vec<_> = (0..16)
            .map(|_| {
                let shared = f.shared.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    shared.detach_usb("usbhost-1-5")
                })
            })
            .collect();
        start.wait();
        std::thread::sleep(std::time::Duration::from_millis(25));
        drop(held);
        let detached = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(Result::is_ok)
            .count();
        let events = f.events.lock().unwrap().clone();
        assert_eq!(detached, 1);
        assert_eq!(
            events,
            vec![Event::DeviceDeleted {
                id: "usbhost-1-5".into()
            }]
        );
    }

    /// Review usb.md F4: opening a host device claims its interfaces, and
    /// the claim waits for the host driver to let go. That wait must not
    /// hold the controller: the guest, the poll and `device_del` all need
    /// its lock.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn opening_a_host_device_does_not_hold_the_controller() {
        let Some(f) = fixture() else { return };
        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = StdMutex::new(release_rx);
        let lost = f.lost.clone();
        let handler = ControlHandler::with_usb_opener(
            f.handle.clone(),
            Arc::new(move |_bus, _dev, _port| {
                // The open is in progress until the test releases it.
                entered_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
                Ok(Box::new(FakeHostDevice { lost: lost.clone() }) as Box<dyn UsbDevice>)
            }),
        );
        let attach = std::thread::spawn(move || {
            handler.handle(device_add("usbhost-1-5", "usb-host", Some("usbx.0")))
        });
        entered_rx.recv().unwrap();
        let controller = f.shared.xhci.lock().clone().unwrap();
        // The machine's own 1 ms poll takes this lock for a moment, so one
        // `try_lock` can meet it. The open is held back until `release_tx`
        // sends, so an open that holds the lock holds it for the whole limit:
        // that fails the test and does not hang it.
        let free = controller
            .try_lock_for(std::time::Duration::from_secs(10))
            .is_some();
        if free {
            // What the 1 ms poll runs: it returns while the open still waits.
            f.shared.detach_lost_usb();
        }
        release_tx.send(()).unwrap();
        let outcome = attach.join().unwrap();
        assert!(free, "the open ran with the xHCI lock held");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        assert_eq!(f.shared.usb_attachments.lock().len(), 1);
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn a_lost_host_device_detaches_with_an_event() {
        let Some(f) = fixture() else { return };
        assert!(matches!(
            f.handler
                .handle(device_add("usbhost-1-5", "usb-host", Some("usbx.0"))),
            Outcome::Ok { .. }
        ));
        // The host device disappears.
        *f.lost.lock().unwrap() = true;
        f.shared.detach_lost_usb();
        // The event worker can win the detach and still be publishing its
        // notification when this poll returns.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let events = loop {
            let events = f.events.lock().unwrap().clone();
            if !events.is_empty() {
                break events;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no device_deleted event"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(f.shared.usb_attachments.lock().is_empty());
        assert_eq!(
            events,
            vec![Event::DeviceDeleted {
                id: "usbhost-1-5".into()
            }]
        );
    }
}
