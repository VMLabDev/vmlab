//! The seam of the vCPU loop without KVM: a scripted backend for the loop
//! itself, the memory adapter of the emulator, and a test VM of one emulated
//! aarch64 vCPU with a GICv2 and a PL011 on its bus (card C9 of phase 3d).

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_devices::GuestMemory;
use vmlab_hv_devices::gic::{self, CpuInterface, Distributor, Gic};
use vmlab_hv_devices::pl011::{self, Pl011};
use vmlab_hv_devices::serial::SerialOut;
use vmlab_hv_proto::control::ShutdownReason;
use vmlab_hv_tcg::{Error, Memory};
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::timer::Clock;

use super::emulated::{EmulatedVcpu, TimerLines};
use super::guest_bus::GuestBus;
use super::{
    Conduit, Exit, Hypercall, HypercallOutcome, Kick, VcpuBackend, VcpuHost, VcpuState, VcpuThread,
    Waker, run_vcpu,
};
use crate::bus::MmioBus;
use crate::vm::ExitReason;

const RAM: u64 = 0x4000_0000;
const RAM_SIZE: usize = 2 << 20;
const GICD: u64 = 0x0800_0000;
const GICC: u64 = 0x0801_0000;
const UART: u64 = 0x0900_0000;
/// The vector table, and its entries for the level that the guest runs at.
const VECTORS: u64 = RAM + 0x800;
const VECTOR_SYNC: u64 = 0x200;
const VECTOR_IRQ: u64 = 0x280;
const MESSAGE: u64 = RAM + 0x1000;

const PSCI_VERSION: u64 = 0x8400_0000;
const PSCI_SYSTEM_OFF: u64 = 0x8400_0008;
const PSCI_NOT_SUPPORTED: u64 = -1i64 as u64;

const TIMEOUT: Duration = Duration::from_secs(20);

fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The machine of the tests: a run state, a bus and PSCI's power-off.
#[derive(Default)]
struct TestHost {
    bus: OnceLock<MmioBus>,
    paused: Mutex<bool>,
    resumed: Condvar,
    exit: Mutex<Option<ExitReason>>,
    parked: AtomicUsize,
    kicks: Mutex<Vec<(u8, Kick)>>,
    resets: AtomicUsize,
    calls: Mutex<Vec<Hypercall>>,
    /// What `check` reports, once.
    broken: Mutex<Option<ExitReason>>,
}

impl TestHost {
    fn kick_all(&self) {
        for (_, kick) in self.kicks.lock().iter() {
            kick.kick();
        }
    }

    fn pause(&self) {
        *self.paused.lock() = true;
        self.kick_all();
    }

    fn resume(&self) {
        *self.paused.lock() = false;
        self.resumed.notify_all();
    }

    fn exit(&self) -> Option<ExitReason> {
        self.exit.lock().clone()
    }

    fn wait_exit(&self) -> ExitReason {
        wait_until("the machine to exit", || self.exit().is_some());
        self.exit().unwrap()
    }
}

impl VcpuHost for TestHost {
    fn should_run(&self, _id: u8) -> bool {
        !*self.paused.lock() && self.exit.lock().is_none()
    }

    fn exited(&self) -> bool {
        self.exit.lock().is_some()
    }

    fn park(&self, _id: u8) {
        self.parked.fetch_add(1, Ordering::SeqCst);
        let mut paused = self.paused.lock();
        while *paused && self.exit.lock().is_none() {
            self.resumed
                .wait_for(&mut paused, Duration::from_millis(10));
        }
        drop(paused);
        self.parked.fetch_sub(1, Ordering::SeqCst);
    }

    fn register(&self, id: u8, kick: Kick) {
        self.kicks.lock().push((id, kick));
    }

    fn unregister(&self, id: u8, _kick: &Kick) {
        self.kicks.lock().retain(|(vcpu, _)| *vcpu != id);
    }

    fn mmio_read(&self, address: u64, data: &mut [u8]) -> bool {
        match self.bus.get().filter(|bus| bus.covers(address)) {
            Some(bus) => {
                bus.read(address, data);
                true
            }
            None => {
                data.fill(0xff);
                false
            }
        }
    }

    fn mmio_write(&self, address: u64, data: &[u8]) -> bool {
        match self.bus.get().filter(|bus| bus.covers(address)) {
            Some(bus) => {
                bus.write(address, data);
                true
            }
            None => false,
        }
    }

    fn hypercall(&self, _id: u8, call: &Hypercall) -> HypercallOutcome {
        self.calls.lock().push(*call);
        if call.conduit == Conduit::Smc {
            return HypercallOutcome::Refused;
        }
        HypercallOutcome::Return(match call.arguments[0] {
            PSCI_VERSION => [0x0001_0001, 0, 0, 0],
            PSCI_SYSTEM_OFF => {
                self.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown));
                [0; 4]
            }
            _ => [PSCI_NOT_SUPPORTED, 0, 0, 0],
        })
    }

    fn request_exit(&self, reason: ExitReason) {
        self.exit.lock().get_or_insert(reason);
        self.resumed.notify_all();
        self.kick_all();
    }

    fn request_reset(&self) {
        self.resets.fetch_add(1, Ordering::SeqCst);
    }

    fn check(&self) -> Option<ExitReason> {
        self.broken.lock().take()
    }
}

// ---- the loop, with a backend that follows a script ------------------------

#[derive(Default)]
struct Scripted {
    exits: VecDeque<Exit>,
    pending: bool,
    /// What the loop called, in order.
    calls: Vec<String>,
    waker: Arc<Waker>,
}

impl VcpuBackend for Scripted {
    fn run(&mut self, running: bool) -> Exit {
        self.calls.push(format!("run({running})"));
        self.pending = false;
        let exit = self
            .exits
            .pop_front()
            .unwrap_or(Exit::Fail(ExitReason::Error("the script is over".into())));
        self.pending = matches!(exit, Exit::MmioRead { .. });
        exit
    }

    fn pending(&self) -> bool {
        self.pending
    }

    fn finish_mmio_read(&mut self, data: &[u8]) {
        self.calls.push(format!("read {data:02x?}"));
    }

    fn finish_hypercall(&mut self, outcome: HypercallOutcome) {
        self.calls.push(format!("{outcome:x?}"));
    }

    fn wait(&mut self) {
        self.calls.push("wait".into());
    }

    fn kick(&self) -> Kick {
        Kick::Wake(self.waker.clone())
    }

    fn state(&mut self) -> Result<VcpuState, String> {
        Err("a script has no registers".into())
    }

    fn set_state(&mut self, _state: &VcpuState) -> Result<(), String> {
        Err("a script has no registers".into())
    }
}

/// A device of four bytes that reads what was written.
struct Latch([u8; 4]);

impl vmlab_hv_devices::BusDevice for Latch {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = self.0[(offset as usize + index) % 4];
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        for (index, byte) in data.iter().enumerate() {
            self.0[(offset as usize + index) % 4] = *byte;
        }
    }
}

fn host_with_latch() -> Arc<TestHost> {
    let host = Arc::new(TestHost::default());
    let mut bus = MmioBus::new();
    bus.register(0x1000, 4, Arc::new(Mutex::new(Latch([0; 4]))))
        .unwrap();
    assert!(host.bus.set(bus).is_ok());
    host
}

#[test]
fn the_loop_serves_each_exit_and_ends_with_the_machine() {
    let host = host_with_latch();
    let mut vcpu = Scripted {
        exits: VecDeque::from([
            Exit::Again,
            Exit::MmioWrite {
                address: 0x1000,
                data: [0x11, 0x22, 0x33, 0x44, 0, 0, 0, 0],
                len: 4,
            },
            Exit::MmioRead {
                address: 0x1002,
                len: 2,
            },
            Exit::Hypercall(Hypercall {
                conduit: Conduit::Hvc,
                immediate: 0,
                arguments: [PSCI_VERSION, 0, 0, 0, 0, 0, 0, 0],
            }),
            Exit::Hypercall(Hypercall {
                conduit: Conduit::Smc,
                immediate: 7,
                arguments: [0; 8],
            }),
            Exit::Halt,
            Exit::Reset,
            Exit::Shutdown,
        ]),
        ..Scripted::default()
    };
    run_vcpu(3, &mut vcpu, &*host);
    assert_eq!(
        vcpu.calls,
        [
            "run(true)",
            "run(true)",
            "run(true)",
            "read [33, 44]",
            "run(true)",
            "Return([10001, 0, 0, 0])",
            "run(true)",
            "Refused",
            "run(true)",
            "wait",
            "run(true)",
            "run(true)",
        ]
    );
    assert_eq!(host.resets.load(Ordering::SeqCst), 1);
    assert_eq!(
        host.exit(),
        Some(ExitReason::Shutdown(ShutdownReason::GuestShutdown))
    );
    assert_eq!(host.calls.lock().len(), 2);
    // The kick was registered for the run and is gone after it.
    assert!(host.kicks.lock().is_empty());
}

#[test]
fn the_loop_finishes_an_open_access_before_it_parks() {
    let host = host_with_latch();
    host.pause();
    let mut vcpu = Scripted {
        exits: VecDeque::from([Exit::Again]),
        // The last run before the pause left a read open.
        pending: true,
        ..Scripted::default()
    };
    let resume = host.clone();
    let resumer = std::thread::spawn(move || {
        wait_until("the vCPU to park", || {
            resume.parked.load(Ordering::SeqCst) == 1
        });
        resume.resume();
    });
    run_vcpu(0, &mut vcpu, &*host);
    resumer.join().unwrap();
    // Not running: one run to finish the access, then the park. Running
    // again: the script is over, which fails the machine.
    assert_eq!(vcpu.calls, ["run(false)", "run(true)"]);
    assert_eq!(
        host.exit(),
        Some(ExitReason::Error("the script is over".into()))
    );
}

#[test]
fn the_loop_ends_when_a_device_reports_that_the_machine_cannot_go_on() {
    let host = host_with_latch();
    *host.broken.lock() = Some(ExitReason::Error("a device gave up".into()));
    let mut vcpu = Scripted {
        exits: VecDeque::from([Exit::Again, Exit::Again]),
        ..Scripted::default()
    };
    run_vcpu(0, &mut vcpu, &*host);
    assert_eq!(vcpu.calls, ["run(true)"]);
    assert_eq!(
        host.exit(),
        Some(ExitReason::Error("a device gave up".into()))
    );
}

// ---- the memory of an emulated CPU ------------------------------------------

fn ram() -> GuestMemory {
    GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_SIZE)]).unwrap()
}

#[test]
fn ram_is_ram_and_every_other_address_is_the_bus() {
    let host = host_with_latch();
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host.clone(), 1).unwrap();
    assert!(
        GuestBus::new(memory.clone(), host, 1).is_err(),
        "one memory takes one adapter"
    );

    bus.write(RAM + 0x10, &[1, 2, 3, 4]).unwrap();
    let mut bytes = [0; 4];
    bus.read(RAM + 0x10, &mut bytes).unwrap();
    assert_eq!(bytes, [1, 2, 3, 4]);
    // The devices see the same bytes.
    memory
        .read_slice(&mut bytes, GuestAddress(RAM + 0x10))
        .unwrap();
    assert_eq!(bytes, [1, 2, 3, 4]);
    assert_eq!(
        bus.ram_bounds(RAM + 5),
        Some((RAM, RAM + RAM_SIZE as u64 - 1))
    );
    assert_eq!(bus.ram_bounds(RAM - 1), None);

    // The device on the bus, in parts of at most eight bytes.
    bus.write(0x1000, &[0xaa, 0xbb, 0xcc, 0xdd]).unwrap();
    bus.read(0x1001, &mut bytes[..2]).unwrap();
    assert_eq!(bytes[..2], [0xbb, 0xcc]);
    // No device and no RAM: the access fault of the address.
    assert!(matches!(
        bus.read(0x2000, &mut bytes),
        Err(Error::Memory(0x2000))
    ));
    assert!(matches!(
        bus.write(0x2000, &bytes),
        Err(Error::Memory(0x2000))
    ));
    // Over the end of RAM: a fault, and no bus access for the rest.
    let end = RAM + RAM_SIZE as u64;
    assert!(bus.read(end - 2, &mut bytes).is_err());
    assert!(bus.write(end - 2, &bytes).is_err());
    assert!(!bus.code_bytes(end - 2, &mut bytes));
    assert!(bus.code_stamp(end - 2, 4).is_none());
    assert!(bus.code_stamp(0x1000, 4).is_none());
}

#[test]
fn a_store_moves_the_stamps_only_where_a_cpu_holds_code() {
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host_with_latch(), 1).unwrap();
    assert!(bus.writes_straight());
    let start = bus.generation();
    let code = bus.code_stamp(RAM, 8).unwrap();
    let crossing = bus.code_stamp(RAM + 0xffe, 4).unwrap();
    assert_eq!((crossing.first_page, crossing.last_page), (0, 1));
    assert_eq!(crossing.mapping, RAM);

    // A CPU store into a page that no CPU holds code of: no generation, no
    // stamp, and the bytes are there.
    bus.write(RAM + 0x3000, &[7; 16]).unwrap();
    assert_eq!(bus.generation(), start);
    assert_eq!(bus.own_generation(), Some(0));
    let mut bytes = [0; 4];
    bus.read(RAM + 0x3000, &mut bytes).unwrap();
    assert_eq!(bytes, [7; 4]);
    // A bus write counts, and stamps no page.
    bus.write(0x1000, &[1]).unwrap();
    assert_eq!(bus.generation(), start + 1);
    assert_eq!(bus.own_generation(), Some(1));
    assert_eq!(bus.code_stamp(RAM, 8), Some(code));
    // Neither ended code (card #1284).
    assert_eq!(bus.code_ends(), Some(0));

    // A translator watches the first page: a store there moves its stamp,
    // makes the word even, and the translator sees that.
    let word = bus.watch_code(RAM).unwrap();
    assert_eq!(word & 1, 1);
    assert_eq!(bus.watch_code(RAM + 4), Some(word));
    let page = bus.host_page(RAM).unwrap();
    assert_eq!(page.watch().unwrap().load(Ordering::SeqCst), word);
    bus.write(RAM + 0x10, &[3]).unwrap();
    assert_eq!(bus.generation(), start + 2);
    assert_eq!(bus.own_generation(), Some(2));
    assert_ne!(bus.code_stamp(RAM, 8), Some(code));
    assert!(!bus.watch_holds(RAM, word));
    assert_eq!(bus.code_ends(), Some(1));
    // Unwatched again: the next store moves nothing.
    let code = bus.code_stamp(RAM, 8).unwrap();
    bus.write(RAM + 0x10, &[4]).unwrap();
    assert_eq!(bus.code_stamp(RAM, 8), Some(code));
    assert_eq!(bus.code_ends(), Some(1));
    // A CPU that wrote straight and found the word odd after its write.
    let word = bus.watch_code(RAM).unwrap();
    bus.wrote_straight(RAM + 0x20, 8);
    assert_ne!(bus.code_stamp(RAM, 8), Some(code));
    assert!(!bus.watch_holds(RAM, word));
    assert_eq!(bus.code_ends(), Some(2));

    // A device writes into the second page, through vm-memory: always a
    // stamp, and it ends a watch there.
    let word = bus.watch_code(RAM + 0x1000).unwrap();
    let before = bus.generation();
    memory
        .write_slice(&[9; 4], GuestAddress(RAM + 0x1800))
        .unwrap();
    assert_eq!(bus.generation(), before + 1);
    assert_ne!(bus.code_stamp(RAM + 0xffe, 4), Some(crossing));
    assert!(!bus.watch_holds(RAM + 0x1000, word));
    assert!(bus.code_bytes(RAM + 0x1800, &mut bytes));
    assert_eq!(bytes, [9; 4]);
    // The device's write is not this CPU's, and it ended code.
    assert_eq!(bus.own_generation(), Some(3));
    assert_eq!(bus.code_ends(), Some(3));
    // A device write into a page without code moves the generation and
    // ends nothing.
    memory
        .write_slice(&[1; 4], GuestAddress(RAM + 0x5000))
        .unwrap();
    assert_eq!(bus.generation(), before + 2);
    assert_eq!(bus.code_ends(), Some(3));
}

/// Phase asahi GZ10b (GU2): an armed page logs the first write into it, of
/// a CPU straight or stamped, of a device, or of an atomic, and only the
/// first until it is armed again. The GPU bit ends no code and leaves the
/// translator's word as it holds, and a write into a page with both bits
/// does both.
#[test]
fn a_gpu_watch_logs_the_first_write_into_each_armed_page() {
    for cpus in [1, 2] {
        let memory = ram();
        let mut bus = GuestBus::new(memory.clone(), host_with_latch(), cpus).unwrap();
        let watch = bus.page_watch();
        let sorted = || {
            let mut pages = watch.take();
            pages.sort_unstable();
            pages
        };
        // Outside RAM, or over its end: refused. Nothing armed: no log.
        assert!(!watch.arm(0x1000, 4));
        assert!(!watch.arm(RAM + RAM_SIZE as u64 - 8, 16));
        assert!(watch.arm(RAM, 0));
        bus.write(RAM + 0x3000, &[1; 8]).unwrap();
        assert_eq!(sorted(), Vec::<u64>::new());

        // Three pages: a range that starts inside the first and ends inside
        // the third.
        assert!(watch.arm(RAM + 0x3800, 0x1900));
        let generation = bus.generation();
        // A CPU store into the second page: logged once, the bytes there.
        bus.write(RAM + 0x4010, &[2; 8]).unwrap();
        bus.write(RAM + 0x4020, &[3; 8]).unwrap();
        assert_eq!(sorted(), vec![RAM + 0x4000]);
        let mut bytes = [0; 8];
        bus.read(RAM + 0x4010, &mut bytes).unwrap();
        assert_eq!(bytes, [2; 8]);
        // A store over the end of the first page into the second logs the
        // first only: the second is disarmed.
        bus.write(RAM + 0x3ffc, &[4; 8]).unwrap();
        assert_eq!(sorted(), vec![RAM + 0x3000]);
        // A device writes the third page through vm-memory.
        memory
            .write_slice(&[5; 4], GuestAddress(RAM + 0x5000))
            .unwrap();
        assert_eq!(sorted(), vec![RAM + 0x5000]);
        // A page outside the range was never armed.
        bus.write(RAM + 0x6000, &[6; 8]).unwrap();
        assert_eq!(sorted(), Vec::<u64>::new());
        // No write ended code.
        assert_eq!(bus.ended_code(), 0);
        assert_eq!(bus.code_ends().unwrap_or(0), 0);
        assert!(bus.generation() > generation);

        // An atomic and a compare and store are writes too; a compare that
        // fails writes nothing.
        assert!(watch.arm(RAM + 0x7000, 8));
        assert!(
            !bus.compare_and_store(RAM + 0x7000, &[9; 8], &[1; 8])
                .unwrap()
        );
        assert_eq!(sorted(), Vec::<u64>::new());
        bus.atomic(RAM + 0x7000, 8, vmlab_hv_tcg::Rmw::Add, 1)
            .unwrap();
        assert_eq!(sorted(), vec![RAM + 0x7000]);

        // The GPU bit beside a code watch: arming it keeps the
        // translator's word as it holds, and a write ends both.
        let Some(word) = bus.watch_code(RAM + 0x8000) else {
            continue;
        };
        assert!(watch.arm(RAM + 0x8000, 4));
        assert!(bus.watch_holds(RAM + 0x8000, word));
        assert_eq!(bus.watch_code(RAM + 0x8000), Some(word | 2));
        bus.write(RAM + 0x8004, &[7]).unwrap();
        assert!(!bus.watch_holds(RAM + 0x8000, word));
        assert_eq!(sorted(), vec![RAM + 0x8000]);
        assert_eq!(bus.code_ends(), Some(1));
        // A translator that arms the page again gets a new word, and the
        // GPU arm after it changes nothing that it holds.
        let again = bus.watch_code(RAM + 0x8000).unwrap();
        assert_ne!(again, word);
        assert!(watch.arm(RAM + 0x8000, 4));
        assert!(bus.watch_holds(RAM + 0x8000, again));
        // A CPU that wrote straight and found a bit set after its write.
        bus.wrote_straight(RAM + 0x8008, 8);
        assert_eq!(sorted(), vec![RAM + 0x8000]);
        assert_eq!(bus.code_ends(), Some(2));
    }
}

/// Card #3215: one call arms every page of each range, as a call for each
/// range does: a write into any of them is logged, one beside them is not, and
/// a range outside RAM is refused wherever it stands in the list.
#[test]
fn a_gpu_watch_arms_many_ranges_with_one_call() {
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
    let watch = bus.page_watch();
    assert!(watch.arm_all(&[]));
    assert!(watch.arm_all(&[(RAM + 0x3000, 0x1000), (RAM, 0), (RAM + 0x7800, 0x1000)]));
    for page in [0x2000, 0x3000, 0x4000, 0x7000, 0x8000, 0x9000] {
        bus.write(RAM + page + 0x10, &[1; 8]).unwrap();
    }
    let mut pages = watch.take();
    pages.sort_unstable();
    assert_eq!(pages, [RAM + 0x3000, RAM + 0x7000, RAM + 0x8000]);
    for out in [0x1000, RAM + RAM_SIZE as u64 - 8] {
        assert!(!watch.arm_all(&[(RAM + 0x3000, 8), (out, 16)]));
        assert!(!watch.arm_all(&[(out, 16), (RAM + 0x3000, 8)]));
    }
}

/// Phase asahi GZ10b (GU2): compiled code stores into a page that the GPU
/// model armed after the store's fast TLB entry was filled. The inlined
/// store tests the GPU bit as it tests the code bit, so the page is logged
/// at the first store, and the store's bytes are in RAM.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_compiled_store_into_an_armed_page_is_logged() {
    const MAIN: u64 = RAM + 0x10_0000;
    const DATA: u64 = RAM + 0x12_0000;
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), 1).unwrap();
    if !bus.writes_straight() {
        return;
    }
    let watch = bus.page_watch();
    let main = [
        0xf900_0041,    // 0 str x1, [x2]
        sub64(3, 3, 1), // 1
        cbnz32(3, -2),  // 2
        asm::hvc(0),    // 3
    ];
    memory
        .write_slice(&asm::bytes(&main), GuestAddress(MAIN))
        .unwrap();
    let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, State::reset(MAIN));
    cpu.set_jit(true).unwrap();
    let call = |cpu: &mut vmlab_hv_tcg_aarch64::Cpu<GuestBus>, value: u64| {
        cpu.state.set_pc(MAIN);
        cpu.state.set_x(1, value);
        cpu.state.set_x(2, DATA + 8);
        cpu.state.set_x(3, 1000);
        match cpu.run(1 << 20) {
            vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate: 0, .. } => {}
            other => panic!("{other:?}"),
        }
    };
    // Compiled, and the store's entry in the fast TLB filled, unarmed.
    call(&mut cpu, 1);
    call(&mut cpu, 2);
    assert!(watch.take().is_empty());
    let before = cpu.jit_counts();
    assert!(watch.arm(DATA, 16));
    call(&mut cpu, 3);
    let after = cpu.jit_counts();
    assert!(after.compiled_runs > before.compiled_runs, "{after:?}");
    assert_eq!(watch.take(), vec![DATA]);
    let mut bytes = [0; 8];
    memory
        .read_slice(&mut bytes, GuestAddress(DATA + 8))
        .unwrap();
    assert_eq!(u64::from_le_bytes(bytes), 3);
    // Disarmed by that store: the next run logs nothing.
    call(&mut cpu, 4);
    assert!(watch.take().is_empty());
    assert_eq!(cpu.memory.code_ends(), Some(0));
}

/// macos-m1 card #3131, I4: the memory names the page of each write that
/// ended code, of a device as of a CPU, in order, and one of a page without
/// code not. It keeps a bounded count of them and says when a CPU asks for
/// more.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_write_into_code_names_its_page() {
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
    let page = |n: u64| RAM + 0x2_0000 + n * 0x1000;
    let since = |bus: &GuestBus, count| {
        let mut pages = Vec::new();
        bus.code_ended_since(count, &mut pages)
            .map(|now| (now, pages))
    };
    for n in 0..4 {
        bus.watch_code(page(n)).unwrap();
    }
    assert_eq!(since(&bus, 0), Some((0, vec![])));
    // A device over two pages, a CPU, and a page without code.
    memory
        .write_slice(&[1; 16], GuestAddress(page(2) - 8))
        .unwrap();
    bus.write(page(3) + 0x100, &[2; 8]).unwrap();
    bus.write(page(7), &[2; 8]).unwrap();
    memory.write_slice(&[1; 16], GuestAddress(page(8))).unwrap();
    let all = vec![page(1), page(2), page(3)];
    assert_eq!(since(&bus, 0), Some((3, all)));
    assert_eq!(since(&bus, 2), Some((3, vec![page(3)])));
    // The code of a page ends once.
    bus.write(page(3), &[3; 8]).unwrap();
    assert_eq!(bus.code_ends(), Some(3));
    for _ in 0..20_000 {
        bus.watch_code(page(0)).unwrap();
        memory.write_slice(&[1; 8], GuestAddress(page(0))).unwrap();
    }
    assert_eq!(since(&bus, 0), None);
    assert_eq!(since(&bus, 20_001), Some((20_003, vec![page(0); 2])));
    // The count of another memory.
    assert_eq!(since(&bus, 20_004), None);
}

/// Phase asahi GZ10b, the proof of S2: the GPU model's texture cache on the
/// watch of an emulated CPU's memory. A CPU store into a page of a cached
/// texture drops its image, and the next lookup converts the new bytes; a
/// store elsewhere keeps it.
#[test]
fn a_cpu_store_into_a_texture_drops_its_cached_image() {
    use vmlab_hv_devices::apple::agx::texcache::{Key, TextureCache};
    const TEXTURE: u64 = RAM + 0x2_0000;
    const LEN: usize = 0x3000;
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host_with_latch(), 1).unwrap();
    let watch = bus.page_watch();
    let mut cache = TextureCache::new(1 << 20);
    let key = Key {
        context: 1,
        descriptor: [3; 24],
    };
    let ranges = [(TEXTURE, LEN as u64)];
    memory
        .write_slice(&[1; LEN], GuestAddress(TEXTURE))
        .unwrap();
    let read = |memory: &GuestMemory| {
        let mut bytes = vec![0; LEN];
        memory
            .read_slice(&mut bytes, GuestAddress(TEXTURE))
            .unwrap();
        Ok(bytes)
    };
    let image = cache
        .get_or_convert(&*watch, key, &ranges, || read(&memory))
        .unwrap();
    assert!(image.host.iter().all(|&b| b == 1));
    // A store next to the texture, and a lookup: kept.
    bus.write(TEXTURE + LEN as u64, &[9; 8]).unwrap();
    cache
        .get_or_convert(&*watch, key, &ranges, || panic!("converted again"))
        .unwrap();
    // A CPU store into its middle page: dropped, converted again.
    bus.write(TEXTURE + 0x1800, &[2; 8]).unwrap();
    let image = cache
        .get_or_convert(&*watch, key, &ranges, || read(&memory))
        .unwrap();
    assert_eq!(image.host[0x1800..0x1808], [2; 8]);
    assert_eq!(cache.counts().written, 1);
    assert_eq!(cache.counts().conversions, 2);
    // Armed again by that conversion: a store into the first page drops it.
    bus.write(TEXTURE, &[4]).unwrap();
    assert_eq!(cache.sync(&*watch), 1);
    assert!(cache.is_empty());
}

/// Card #1284: a write that ends no translated code, of a device into a
/// page without code or of another CPU to a device, leaves the links of
/// compiled code as they are. Before, it moved the generation of the
/// memory, and the next exception, exception return or run of every CPU
/// started a new epoch and unlinked every jump. After a device write into
/// the code the new code runs, and the links of other pages stay (macos-m1
/// card #3131).
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_write_that_ends_no_code_keeps_the_links_of_compiled_code() {
    const MAIN: u64 = RAM + 0x10_0000;
    const FUNCTION: u64 = RAM + 0x11_0000;
    const DATA: u64 = RAM + 0x12_0000;
    const CALLS: u64 = 200;
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
    let mut other = bus.clone();
    let main = [
        asm::blr(2),    // 0 the function
        sub64(3, 3, 1), // 1
        cbnz32(3, -2),  // 2
        asm::hvc(0),    // 3
    ];
    memory
        .write_slice(&asm::bytes(&main), GuestAddress(MAIN))
        .unwrap();
    let function = |value: u16| asm::bytes(&[asm::movz(1, value, 0), asm::RET]);
    memory
        .write_slice(&function(1), GuestAddress(FUNCTION))
        .unwrap();
    let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, State::reset(MAIN));
    cpu.set_jit(true).unwrap();
    cpu.set_code_pages(true);
    let call = |cpu: &mut vmlab_hv_tcg_aarch64::Cpu<GuestBus>| {
        cpu.state.set_pc(MAIN);
        cpu.state.set_x(2, FUNCTION);
        cpu.state.set_x(3, CALLS);
        match cpu.run(1 << 20) {
            vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate: 0, .. } => {}
            other => panic!("{other:?}"),
        }
    };
    call(&mut cpu);
    call(&mut cpu);
    assert_eq!(cpu.state.x(1), 1);
    let before = cpu.jit_counts();
    assert!(cpu.jit_links() > 0, "{before:?}");
    if !cpu.memory.writes_straight() {
        // A host without the barrier stamps every write and keeps the
        // generation: nothing to see here.
        return;
    }
    let generation = cpu.memory.generation();
    memory.write_slice(&[7; 64], GuestAddress(DATA)).unwrap();
    other.write(0x1000, &[1]).unwrap();
    assert!(cpu.memory.generation() > generation);
    call(&mut cpu);
    let after = cpu.jit_counts();
    assert_eq!(
        (after.epochs_moved, after.unlinks),
        (before.epochs_moved, before.unlinks),
        "{after:?}"
    );
    assert!(cpu.jit_links() > 0);
    // The device writes the function anew: its blocks end, the links of the
    // caller stay, and the new code runs.
    memory
        .write_slice(&function(2), GuestAddress(FUNCTION))
        .unwrap();
    call(&mut cpu);
    let last = cpu.jit_counts();
    assert_eq!(last.epochs_moved, before.epochs_moved + 1, "{last:?}");
    assert_eq!(last.pages_ended, before.pages_ended + 1, "{last:?}");
    assert_eq!(last.unlinks, before.unlinks, "{last:?}");
    assert_eq!(cpu.state.x(1), 2);
}

/// A machine of two CPUs that run on the thread of the test, each with the
/// JIT, for the invalidation by page (macos-m1 card #3131). The code at
/// `MAIN` calls the function in X2 `CALLS` times. Each of the two
/// functions is a loop in a page of its own, so that it has links.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod by_page {
    use super::*;
    use vmlab_hv_tcg_aarch64::{Cpu, Stop};

    const MAIN: u64 = RAM + 0x10_0000;
    const FIRST: u64 = RAM + 0x11_0000;
    const SECOND: u64 = RAM + 0x12_0000;
    /// Code that stores W8 at X4 and calls X2 once.
    const PATCH: u64 = RAM + 0x13_0000;
    const CALLS: u64 = 200;

    /// `X1 = value`, after a loop of a few rounds.
    fn function(value: u16) -> Vec<u8> {
        asm::bytes(&[
            asm::movz(1, value, 0), // 0
            asm::movz(5, 3, 0),     // 1
            sub64(5, 5, 1),         // 2
            asm::cbnz(5, -1),       // 3
            asm::RET,               // 4
        ])
    }

    fn machine(by_page: bool) -> (GuestMemory, Vec<Cpu<GuestBus>>) {
        let memory = ram();
        let bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
        assert!(bus.writes_straight());
        let main = [asm::blr(2), sub64(3, 3, 1), asm::cbnz(3, -2), asm::hvc(0)];
        let patch = [str32(8, 4, 0), asm::blr(2), asm::hvc(0)];
        for (at, code) in [
            (MAIN, asm::bytes(&main)),
            (FIRST, function(1)),
            (SECOND, function(2)),
            (PATCH, asm::bytes(&patch)),
        ] {
            memory.write_slice(&code, GuestAddress(at)).unwrap();
        }
        let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(2));
        let cpus = (0..2)
            .map(|id| {
                let mut cpu = Cpu::new(bus.clone(), State::reset(MAIN));
                cpu.set_jit(true).unwrap();
                cpu.set_chaining(true).unwrap();
                // The loop of a function is blocks with links between them.
                cpu.set_superblocks(false);
                cpu.set_code_pages(by_page);
                cpu.shootdown = Some((shootdown.clone(), id));
                cpu
            })
            .collect();
        (memory, cpus)
    }

    fn go(cpu: &mut Cpu<GuestBus>, at: u64, function: u64) -> u64 {
        cpu.state.set_pc(at);
        cpu.state.set_x(2, function);
        cpu.state.set_x(3, CALLS);
        match cpu.run(1 << 20) {
            Stop::Hypercall { immediate: 0, .. } => cpu.state.x(1),
            other => panic!("{other:?}"),
        }
    }

    /// I1: a store of a CPU into the page of one function cuts the links to
    /// that page, on the CPU that stores and on the other one, and leaves
    /// those of the other function. Without the invalidation by page it cuts
    /// every link.
    #[test]
    fn a_store_into_code_leaves_the_links_of_other_pages() {
        for by_page in [true, false] {
            let (_, mut cpus) = machine(by_page);
            let mut links = Vec::new();
            for cpu in &mut cpus {
                go(cpu, MAIN, SECOND);
                go(cpu, MAIN, SECOND);
                let others = cpu.jit_links();
                assert!(others > 0);
                assert_eq!(go(cpu, MAIN, FIRST), 1);
                assert_eq!(go(cpu, MAIN, FIRST), 1);
                assert!(cpu.jit_links() > others);
                links.push((others, cpu.jit_links()));
            }
            // CPU 0 patches the first instruction of FIRST, and calls it.
            cpus[0].state.set_x(4, FIRST);
            cpus[0].state.set_x(8, u64::from(asm::movz(1, 7, 0)));
            let before = cpus[0].jit_counts();
            assert_eq!(go(&mut cpus[0], PATCH, SECOND), 2);
            // CPU 1 takes the mail when it runs next: an `HVC` alone.
            assert_eq!(go(&mut cpus[1], PATCH + 8, SECOND), 1);
            for (cpu, (others, all)) in cpus.iter_mut().zip(links) {
                let counts = cpu.jit_counts();
                assert_eq!(counts.epochs_whole > 1, !by_page, "{counts:?}");
                if by_page {
                    assert_eq!(counts.pages_ended, 1, "{counts:?}");
                    assert_eq!(counts.code_unlinks, (all - others) as u64, "{counts:?}");
                    assert!(cpu.jit_links() >= others, "{counts:?}");
                } else {
                    assert_eq!(counts.code_unlinks, all as u64, "{counts:?}");
                }
                // The code of now.
                assert_eq!(go(cpu, MAIN, FIRST), 7);
                assert_eq!(go(cpu, MAIN, SECOND), 2);
            }
            let after = cpus[0].jit_counts();
            assert_eq!(after.machine.code_mails, before.machine.code_mails + 1);
        }
    }

    /// I3: CPU 0 compiled the code, and CPU 1, which holds none of it,
    /// stores there. The watch word tells CPU 1 that its store hits code: the
    /// store ends its run. Then CPU 1 stores into the block that it runs,
    /// which CPU 0 compiled first, and the rest of that block is the new one.
    #[test]
    fn a_store_into_the_block_that_runs_ends_it_when_another_cpu_compiled_it() {
        let (memory, mut cpus) = machine(true);
        assert_eq!(go(&mut cpus[0], MAIN, FIRST), 1);
        // An `HVC` alone: CPU 1 is up to date, with no block of FIRST.
        go(&mut cpus[1], PATCH + 8, SECOND);
        let before = cpus[1].jit_counts();
        cpus[1].state.set_x(4, FIRST);
        cpus[1].state.set_x(8, u64::from(asm::movz(1, 7, 0)));
        assert_eq!(go(&mut cpus[1], PATCH, SECOND), 2);
        let after = cpus[1].jit_counts();
        assert_eq!(after.exits_retry, before.exits_retry + 1, "{after:?}");
        assert_eq!(after.machine.code_mails, 1, "{after:?}");
        assert_eq!(after.epochs_written, before.epochs_written + 1, "{after:?}");
        assert_eq!(go(&mut cpus[0], MAIN, FIRST), 7);

        // str w8, [x4] ; movz x1, #1 ; hvc: the store writes over the `movz`.
        let block = RAM + 0x14_0000;
        memory
            .write_slice(
                &asm::bytes(&[str32(8, 4, 0), asm::movz(1, 1, 0), asm::hvc(0)]),
                GuestAddress(block),
            )
            .unwrap();
        for (id, value) in [(0usize, 1u16), (1, 9), (0, 5)] {
            let cpu = &mut cpus[id];
            cpu.state.set_x(4, block + 4);
            cpu.state.set_x(8, u64::from(asm::movz(1, value, 0)));
            assert_eq!(go(cpu, block, SECOND), u64::from(value), "cpu {id}");
        }
    }

    /// I4: a write of a device into code ends the blocks of its pages on
    /// every CPU and leaves the rest. A CPU that missed more pages than the
    /// memory keeps looks at every block again, and is right too.
    #[test]
    fn a_device_write_ends_the_block_on_every_cpu() {
        let (memory, mut cpus) = machine(true);
        for cpu in &mut cpus {
            go(cpu, MAIN, SECOND);
            go(cpu, MAIN, FIRST);
        }
        memory
            .write_slice(&function(3), GuestAddress(FIRST))
            .unwrap();
        for cpu in &mut cpus {
            let (before, links) = (cpu.jit_counts(), cpu.jit_links());
            assert_eq!(go(cpu, MAIN, SECOND), 2);
            let after = cpu.jit_counts();
            let cut = after.code_unlinks - before.code_unlinks;
            assert!(cut > 0 && cut < links as u64, "{after:?}");
            assert_eq!(after.compiled, before.compiled, "{after:?}");
            assert_eq!(after.pages_ended, before.pages_ended + 1, "{after:?}");
            assert_eq!(after.epochs_whole, before.epochs_whole, "{after:?}");
            assert_eq!(go(cpu, MAIN, FIRST), 3);
        }
        // A page of code that ends more often than the memory keeps.
        let mut bus = cpus[0].memory.clone();
        for value in 0..20_000u16 {
            bus.watch_code(FIRST).unwrap();
            memory
                .write_slice(&function(value), GuestAddress(FIRST))
                .unwrap();
        }
        for cpu in &mut cpus {
            let whole = cpu.jit_counts().epochs_whole;
            assert_eq!(go(cpu, MAIN, FIRST), 19_999);
            assert_eq!(go(cpu, MAIN, SECOND), 2);
            assert_eq!(cpu.jit_counts().epochs_whole, whole + 1);
        }
    }
}

/// `Memory::atomic` of the bus (phase-aarch64-v8x Y4): the host's own
/// operation for 1 to 8 bytes, the loop of the default for 16, each giving
/// the old value and leaving what `Rmw::apply` makes of it. A write into a
/// page of translated code ends that code, a compare that fails does not.
#[test]
fn an_atomic_of_the_bus_gives_the_old_value_and_leaves_the_new_one() {
    use vmlab_hv_tcg::Rmw;
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
    let at = RAM + 0x6000;
    let ops = [
        Rmw::Add,
        Rmw::Clear,
        Rmw::Xor,
        Rmw::Set,
        Rmw::SignedMax,
        Rmw::SignedMin,
        Rmw::UnsignedMax,
        Rmw::UnsignedMin,
        Rmw::Swap,
        Rmw::Compare {
            expected: 0x8070_6050_4030_2010,
        },
        Rmw::Compare { expected: 1 },
    ];
    let start: u128 = 0x00f0_e0d0_c0b0_a090_8070_6050_4030_2010;
    for len in [1usize, 2, 4, 8, 16] {
        for op in ops {
            for operand in [0x7fu128, 0x8000_0000_0000_0081, u128::MAX >> 1] {
                memory
                    .write_slice(&start.to_le_bytes()[..len], GuestAddress(at))
                    .unwrap();
                let mask = if len == 16 {
                    u128::MAX
                } else {
                    (1 << (len * 8)) - 1
                };
                let old = bus.atomic(at, len, op, operand & mask).unwrap();
                assert_eq!(old, start & mask, "{len} {op:?}");
                let mut now = [0u8; 16];
                bus.read(at, &mut now[..len]).unwrap();
                let expected = op.apply(start, operand & mask, len).unwrap_or(start & mask);
                assert_eq!(
                    u128::from_le_bytes(now),
                    expected,
                    "{len} {op:?} {operand:#x}"
                );
            }
        }
    }
    // A page of translated code.
    assert!(bus.watch_code(at).is_some());
    let ended = bus.ended_code();
    bus.atomic(at, 8, Rmw::Compare { expected: 3 }, 4).unwrap();
    assert_eq!(bus.ended_code(), ended);
    bus.atomic(at, 8, Rmw::Add, 1).unwrap();
    assert_eq!(bus.ended_code(), ended + 1);
}

#[test]
fn an_exclusive_store_is_a_compare_and_exchange_and_a_stamp_still_fails_it() {
    let memory = ram();
    let mut bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
    assert!(bus.transaction_lock().is_some());
    let mut other = bus.clone();
    let at = RAM + 0x4000;
    let mut bytes = [0; 8];

    // A store of another CPU to other bytes, straight: the value of the
    // load is still there, and the exchange writes.
    let reservation = bus.load_reserved(at, &mut bytes).unwrap();
    other.write(at + 0x20, &[1]).unwrap();
    assert_eq!(bus.reservation_generation(at, 8), reservation);
    assert!(bus.compare_and_store(at, &bytes, &[5; 8]).unwrap());
    // Another CPU changed the reserved bytes: the exchange fails, writes
    // nothing, and the other CPU's value stays.
    bus.load_reserved(at, &mut bytes).unwrap();
    assert_eq!(bytes, [5; 8]);
    other.write(at + 4, &[6]).unwrap();
    assert!(!bus.compare_and_store(at, &bytes, &[7; 8]).unwrap());
    bus.read(at, &mut bytes).unwrap();
    assert_eq!(bytes, [5, 5, 5, 5, 6, 5, 5, 5]);
    // Each size has its exchange, 16 bytes too.
    let mut wide = [0u8; 16];
    bus.read(at, &mut wide).unwrap();
    assert!(bus.compare_and_store(at, &wide, &[8; 16]).unwrap());
    assert!(!bus.compare_and_store(at, &wide, &[9; 16]).unwrap());
    for len in [1, 2, 4, 8] {
        let mut now = [0u8; 8];
        bus.read(at, &mut now[..len]).unwrap();
        let new = [len as u8; 8];
        assert!(bus.compare_and_store(at, &now[..len], &new[..len]).unwrap());
        assert!(!bus.compare_and_store(at, &now[..len], &new[..len]).unwrap());
    }

    // A device write moves the stamp of the page, which fails the
    // reservation before the exchange.
    let reservation = bus.load_reserved(at, &mut bytes).unwrap();
    memory.write_slice(&[2], GuestAddress(at + 0x40)).unwrap();
    assert_ne!(bus.reservation_generation(at, 8), reservation);

    // One CPU takes no lock.
    let single = GuestBus::new(ram(), host_with_latch(), 1).unwrap();
    assert!(single.transaction_lock().is_none());
}

/// How a host writes guest RAM in `a_host_write_into_translated_code_ends_it`.
#[derive(Clone, Copy, Debug)]
enum HostWrite {
    /// vm-memory's own copy, as a device writes a used ring or a reply.
    Bytes,
    /// A copy through the raw pointer of a slice and its `mark_dirty`, as
    /// the receive path of virtio-net writes a frame.
    Pointer,
    /// `pread` from a file straight into the slice and its `mark_dirty`, as
    /// the in-process virtio-fs answers a `FUSE_READ`.
    File,
}

/// Write `bytes` into guest RAM at `at` as a host does (`HostWrite`).
fn host_write(memory: &GuestMemory, at: u64, bytes: &[u8], how: HostWrite) {
    use vm_memory::GuestMemoryBackend;
    use vm_memory::bitmap::Bitmap;
    match how {
        HostWrite::Bytes => memory.write_slice(bytes, GuestAddress(at)).unwrap(),
        HostWrite::Pointer => {
            let slice = memory.get_slice(GuestAddress(at), bytes.len()).unwrap();
            let guard = slice.ptr_guard_mut();
            // SAFETY: the slice is guest RAM, writable for its length, and
            // the source is a disjoint host buffer of the same length.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), guard.as_ptr(), bytes.len()) };
            slice.bitmap().mark_dirty(0, bytes.len());
        }
        HostWrite::File => {
            use std::os::fd::AsRawFd;
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(bytes).unwrap();
            let slice = memory.get_slice(GuestAddress(at), bytes.len()).unwrap();
            let guard = slice.ptr_guard_mut();
            let target = guard.as_ptr().cast();
            // SAFETY: the slice is guest RAM, writable for its length.
            let read = unsafe { libc::pread(file.as_raw_fd(), target, bytes.len(), 0) };
            assert_eq!(read, bytes.len() as isize);
            slice.bitmap().mark_dirty(0, bytes.len());
        }
    }
}

/// A host write into guest RAM ends the code that a CPU translated there
/// (#1227): the in-process virtio-fs, a TAP NIC served in userspace and
/// every other device write through the bitmap of the region, which moves
/// the write generations. The CPU calls a function many times, so that its
/// code is translated (and compiled, with the JIT), the host writes another
/// function over it, and the next call returns the value of the new one.
fn a_host_write_into_translated_code_ends_it(jit: bool) {
    const MAIN: u64 = RAM + 0x10_0000;
    const FUNCTION: u64 = RAM + 0x11_0000;
    const CALLS: u64 = 200;
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), 1).unwrap();
    let main = [
        asm::blr(2),    // 0 the function
        sub64(3, 3, 1), // 1
        cbnz32(3, -2),  // 2
        asm::hvc(0),    // 3
    ];
    memory
        .write_slice(&asm::bytes(&main), GuestAddress(MAIN))
        .unwrap();
    let function = |value: u16| asm::bytes(&[asm::movz(1, value, 0), asm::RET]);
    memory
        .write_slice(&function(1), GuestAddress(FUNCTION))
        .unwrap();
    let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, State::reset(MAIN));
    cpu.set_jit(jit).unwrap();
    let mut value = 1;
    for how in [HostWrite::Bytes, HostWrite::Pointer, HostWrite::File] {
        cpu.state.set_pc(MAIN);
        cpu.state.set_x(2, FUNCTION);
        cpu.state.set_x(3, CALLS);
        match cpu.run(1 << 20) {
            vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate: 0, .. } => {}
            other => panic!("{how:?}: {other:?}"),
        }
        assert_eq!(cpu.state.x(1), value, "{how:?}: the code before the write");
        value += 1;
        host_write(&memory, FUNCTION, &function(value as u16), how);
        cpu.state.set_pc(MAIN);
        cpu.state.set_x(3, 1);
        match cpu.run(1 << 20) {
            vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate: 0, .. } => {}
            other => panic!("{how:?}: {other:?}"),
        }
        assert_eq!(
            cpu.state.x(1),
            value,
            "{how:?}: the CPU ran the code from before the host write: {:?}",
            cpu.jit_counts()
        );
    }
    if jit {
        assert!(cpu.jit_counts().compiled_runs > 0, "{:?}", cpu.jit_counts());
    }
}

#[test]
fn a_host_write_into_translated_code_ends_it_in_the_interpreter() {
    a_host_write_into_translated_code_ends_it(false);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_host_write_into_translated_code_ends_it_in_compiled_code() {
    a_host_write_into_translated_code_ends_it(true);
}

/// `LDAXR Wt, [Xn]`.
fn ldaxr32(rt: u32, rn: u32) -> u32 {
    0x885f_fc00 | rn << 5 | rt
}

/// `LDXR Wt, [Xn]`.
fn ldxr32(rt: u32, rn: u32) -> u32 {
    0x885f_7c00 | rn << 5 | rt
}

/// `STXR Ws, Wt, [Xn]`.
fn stxr32(rs: u32, rt: u32, rn: u32) -> u32 {
    0x8800_7c00 | rs << 16 | rn << 5 | rt
}

/// `STLR Wt, [Xn]`.
fn stlr32(rt: u32, rn: u32) -> u32 {
    0x889f_fc00 | rn << 5 | rt
}

/// `CBNZ Wt, offset` in instructions.
fn cbnz32(rt: u32, offset: i32) -> u32 {
    0x3500_0000 | ((offset as u32) & 0x7ffff) << 5 | rt
}

/// `ADD Wd, Wn, #imm`.
fn add32(rd: u32, rn: u32, imm: u32) -> u32 {
    0x1100_0000 | imm << 10 | rn << 5 | rd
}

/// `SUB Xd, Xn, #imm`.
fn sub64(rd: u32, rn: u32, imm: u32) -> u32 {
    0xd100_0000 | imm << 10 | rn << 5 | rd
}

/// `WFE` on the vCPU loop (card #1607): a vCPU that waits in `WFE` sleeps
/// in `wait` until a kick of the machine, `SEV` of another vCPU, or the
/// plain store of another vCPU that ends its exclusive mark, which its
/// sleep looks at again after each short sleep. The waiter runs `SEVL ;
/// WFE ; LDAXR w1, [x2] ; CBZ w1, back to the WFE ; HVC`.
#[test]
fn a_vcpu_in_wfe_sleeps_until_a_kick_an_event_or_a_store_of_another_vcpu() {
    const CODE: u64 = RAM + 0x10_0000;
    const DATA: u64 = RAM + 0x2000;
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(2));
    let waiter = [
        0xd503_20bf, // sevl
        0xd503_205f, // wfe
        ldaxr32(1, 2),
        0x34ff_ffc1, // cbz w1, -8
        asm::hvc(0),
    ];
    // The other vCPU: `SEV ; HVC`, then `STR w3, [x2] ; HVC`.
    let other = [0xd503_209f, asm::hvc(0), str32(3, 2, 0), asm::hvc(0)];
    memory
        .write_slice(&asm::bytes(&waiter), GuestAddress(CODE))
        .unwrap();
    memory
        .write_slice(&asm::bytes(&other), GuestAddress(CODE + 0x100))
        .unwrap();
    let vcpu = |id: u8, at: u64| {
        let mut state = State::reset(at);
        state.set_x(2, DATA);
        state.set_x(3, 1);
        let mut vcpu = EmulatedVcpu::new(id, bus.clone(), state, Clock::host(0, 62_500_000));
        vcpu.set_shootdown(shootdown.clone());
        vcpu
    };
    let mut first = vcpu(0, CODE);
    let mut second = vcpu(1, CODE + 0x100);
    let kick = first.kick();
    // Sleep in `wait` on a thread of its own, and hand the vCPU back.
    let sleep = |mut vcpu: EmulatedVcpu| {
        std::thread::spawn(move || {
            vcpu.wait();
            vcpu
        })
    };
    // A kick also ends the next run at its first block: run again then.
    fn run(vcpu: &mut EmulatedVcpu) -> Exit {
        loop {
            match vcpu.run(true) {
                Exit::Again => {}
                exit => return exit,
            }
        }
    }
    assert!(matches!(run(&mut first), Exit::Halt));
    assert_eq!(first.cpu().state.pc(), CODE + 8);
    // A kick ends the sleep, and the vCPU waits again.
    let thread = sleep(first);
    kick.kick();
    let mut first = thread.join().unwrap();
    assert!(matches!(run(&mut first), Exit::Halt));
    assert_eq!(first.cpu().state.pc(), CODE + 8);
    // `SEV` of the other vCPU ends it; the word is clear, so it waits again.
    let thread = sleep(first);
    assert!(matches!(run(&mut second), Exit::Hypercall(_)));
    let mut first = thread.join().unwrap();
    assert!(matches!(run(&mut first), Exit::Halt));
    assert_eq!(first.cpu().state.pc(), CODE + 8);
    // The store of the other vCPU ends the mark of the waiter, which
    // leaves its loop with the word.
    let thread = sleep(first);
    assert!(matches!(run(&mut second), Exit::Hypercall(_)));
    let mut first = thread.join().unwrap();
    assert!(matches!(run(&mut first), Exit::Hypercall(_)));
    assert_eq!(first.cpu().state.x(1), 1);
}

/// Stop G1441 (macos-m1 card #3222): a slice ends at the last whole block that
/// fits, and one that ends at a count that the machine asked for ends there.
#[test]
fn a_slice_ends_at_a_whole_block_but_at_the_exact_count_that_a_watch_asks_for() {
    const CODE: u64 = RAM + 0x10_0000;
    const SLICE: u64 = 1 << 20;
    /// Asks for the end of a slice at the first count, and keeps the count
    /// after each slice.
    struct Watch(u64, Mutex<Vec<u64>>);
    impl super::emulated::InstructionWatch for Watch {
        fn deadline(&self) -> Option<u64> {
            let last = self.1.lock().last().copied().unwrap_or(0);
            (last < self.0).then_some(self.0)
        }
        fn ran(&self, instructions: u64) {
            self.1.lock().push(instructions);
        }
    }
    let memory = ram();
    // Four times `add x0, x0, #1`, then `b` back: a block of five.
    let program = [
        0x9100_0400,
        0x9100_0400,
        0x9100_0400,
        0x9100_0400,
        0x17ff_fffc,
    ];
    memory
        .write_slice(&asm::bytes(&program), GuestAddress(CODE))
        .unwrap();
    let bus = GuestBus::new(memory, host_with_latch(), 1).unwrap();
    let mut vcpu = EmulatedVcpu::new(0, bus, State::reset(CODE), Clock::host(0, 62_500_000));
    // In the second slice, and no multiple of the block.
    let asked = SLICE + 100_001;
    let watch = Arc::new(Watch(asked, Mutex::new(Vec::new())));
    vcpu.set_instruction_watch(watch.clone());
    for _ in 0..3 {
        assert!(matches!(vcpu.run(true), Exit::Again));
    }
    let ran = watch.1.lock().clone();
    // The first and the third slice end at a block head, up to 63
    // instructions before 2^20 of them.
    let whole = |count: u64| (SLICE - 63..=SLICE).contains(&count);
    assert!(whole(ran[0]) && ran[0].is_multiple_of(5), "{ran:?}");
    assert_eq!(ran[1], asked, "{ran:?}");
    assert!(whole(ran[2] - ran[1]), "{ran:?}");
    assert_eq!(vcpu.cpu().state.pc(), CODE + ran[2] % 5 * 4, "{ran:?}");
}

/// Two CPUs on two threads (card S3): each takes a spinlock with
/// `LDAXR`/`STXR`, adds one to a counter with plain loads and stores, and
/// gives the lock back with a plain `STLR`, which writes straight; then adds
/// one to a second counter with `LDXR`/`STXR` alone, and makes a plain store
/// of its own beside them in the same page. An exclusive store that
/// succeeded over a store of the other CPU would lose an increment.
#[test]
fn two_cpus_count_under_a_spinlock_and_with_exclusives_and_lose_nothing() {
    // The interpreter, and the JIT with chaining (3e card J7), each on a
    // machine of two CPUs that tell each other through their mailboxes.
    for jit in [false, true] {
        count_on_cpus(2, jit);
    }
}

/// The same at four CPUs, with exclusives that take no lock of the machine
/// (card #1232).
#[test]
fn four_cpus_count_under_a_spinlock_and_with_exclusives_and_lose_nothing() {
    for jit in [false, true] {
        count_on_cpus(4, jit);
    }
}

fn count_on_cpus(cpus: u64, jit: bool) {
    const ROUNDS: u64 = 200_000;
    const CODE: u64 = RAM + 0x10_0000;
    const DATA: u64 = RAM + 0x2000;
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), cpus as usize).unwrap();
    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    assert!(
        bus.writes_straight(),
        "the host has membarrier and cmpxchg16b"
    );
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(
        cpus as usize,
    ));
    let program = [
        ldaxr32(5, 1),      // 0 lock: w5 = [x1]
        cbnz32(5, -1),      // 1 held: again
        stxr32(6, 7, 1),    // 2 [x1] = 1
        cbnz32(6, -3),      // 3 lost: again
        ldr32(8, 3, 0),     // 4 w8 = [x3]
        add32(8, 8, 1),     // 5
        str32(8, 3, 0),     // 6 [x3] = w8
        stlr32(31, 1),      // 7 [x1] = 0
        ldxr32(11, 10),     // 8 w11 = [x10]
        add32(11, 11, 1),   // 9
        stxr32(12, 11, 10), // 10
        cbnz32(12, -3),     // 11 lost: again from 8
        str32(2, 9, 0),     // 12 [x9] = w2, beside the counters
        sub64(2, 2, 1),     // 13
        asm::cbnz(2, -14),  // 14
        asm::hvc(0),        // 15
    ];
    memory
        .write_slice(&asm::bytes(&program), GuestAddress(CODE))
        .unwrap();
    let threads: Vec<_> = (0..cpus)
        .map(|id| {
            let bus = bus.clone();
            let shootdown = shootdown.clone();
            std::thread::spawn(move || {
                let mut state = State::reset(CODE);
                state.set_x(1, DATA);
                state.set_x(2, ROUNDS);
                state.set_x(3, DATA + 0x40);
                state.set_x(7, 1);
                state.set_x(9, DATA + 0x100 + 8 * id);
                state.set_x(10, DATA + 0x80);
                let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, state);
                cpu.set_jit(jit).unwrap();
                cpu.shootdown = Some((shootdown, id as usize));
                loop {
                    match cpu.run(100_000) {
                        vmlab_hv_tcg_aarch64::Stop::Budget => {}
                        vmlab_hv_tcg_aarch64::Stop::Hypercall { .. } => break,
                        other => panic!("cpu {id}: {other:?}"),
                    }
                }
                assert_eq!(cpu.jit_enabled(), jit);
                cpu.state.x(2)
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 0);
    }
    let word = |at: u64| {
        let mut bytes = [0u8; 4];
        memory.read_slice(&mut bytes, GuestAddress(at)).unwrap();
        u32::from_le_bytes(bytes)
    };
    assert_eq!(word(DATA), 0, "the lock is free");
    assert_eq!(
        word(DATA + 0x40),
        (cpus * ROUNDS) as u32,
        "under the lock, {cpus} CPUs, jit {jit}"
    );
    assert_eq!(
        word(DATA + 0x80),
        (cpus * ROUNDS) as u32,
        "exclusive increments, {cpus} CPUs, jit {jit}"
    );
}

/// `LDAXR Xt, [Xn]`.
fn ldaxr64(rt: u32, rn: u32) -> u32 {
    0xc85f_fc00 | rn << 5 | rt
}

/// `STLXR Ws, Xt, [Xn]`.
fn stlxr64(rs: u32, rt: u32, rn: u32) -> u32 {
    0xc800_fc00 | rs << 16 | rn << 5 | rt
}

/// `LDXP Xt1, Xt2, [Xn]`.
fn ldxp64(rt: u32, rt2: u32, rn: u32) -> u32 {
    0xc87f_0000 | rt2 << 10 | rn << 5 | rt
}

/// `STXP Ws, Xt1, Xt2, [Xn]`.
fn stxp64(rs: u32, rt: u32, rt2: u32, rn: u32) -> u32 {
    0xc820_0000 | rs << 16 | rt2 << 10 | rn << 5 | rt
}

/// Card #1232: four CPUs on four threads count with exclusives alone, which
/// take no lock of the machine: a 64-bit counter with `LDAXR`/`STLXR`, and a
/// pair of 64-bit counters with `LDXP`/`STXP`, the 16-byte exchange of the
/// host. Every increment is a read-modify-write that can race, and the
/// counts are exact.
#[test]
fn four_cpus_count_with_exclusive_words_and_pairs_to_the_exact_count() {
    for jit in [false, true] {
        count_atomically_on_four_cpus(jit);
    }
}

fn count_atomically_on_four_cpus(jit: bool) {
    const CPUS: u64 = 4;
    const ROUNDS: u64 = 200_000;
    const CODE: u64 = RAM + 0x10_0000;
    const DATA: u64 = RAM + 0x2000;
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), CPUS as usize).unwrap();
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(
        CPUS as usize,
    ));
    let program = [
        ldaxr64(5, 1),      // 0 x5 = [x1]
        asm::add(5, 5, 1),  // 1
        stlxr64(6, 5, 1),   // 2 [x1] = x5
        cbnz32(6, -3),      // 3 lost: again
        ldxp64(7, 8, 3),    // 4 x7, x8 = [x3]
        asm::add(7, 7, 1),  // 5
        asm::add(8, 8, 2),  // 6
        stxp64(6, 7, 8, 3), // 7 [x3] = x7, x8
        cbnz32(6, -4),      // 8 lost: again from 4
        sub64(2, 2, 1),     // 9
        asm::cbnz(2, -10),  // 10
        asm::hvc(0),        // 11
    ];
    memory
        .write_slice(&asm::bytes(&program), GuestAddress(CODE))
        .unwrap();
    let threads: Vec<_> = (0..CPUS)
        .map(|id| {
            let bus = bus.clone();
            let shootdown = shootdown.clone();
            std::thread::spawn(move || {
                let mut state = State::reset(CODE);
                state.set_x(1, DATA);
                state.set_x(2, ROUNDS);
                state.set_x(3, DATA + 0x40);
                let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, state);
                cpu.set_jit(jit).unwrap();
                cpu.shootdown = Some((shootdown, id as usize));
                loop {
                    match cpu.run(100_000) {
                        vmlab_hv_tcg_aarch64::Stop::Budget => {}
                        vmlab_hv_tcg_aarch64::Stop::Hypercall { .. } => break,
                        other => panic!("cpu {id}: {other:?}"),
                    }
                }
                cpu.state.x(2)
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 0);
    }
    let double = |at: u64| {
        let mut bytes = [0u8; 8];
        memory.read_slice(&mut bytes, GuestAddress(at)).unwrap();
        u64::from_le_bytes(bytes)
    };
    assert_eq!(double(DATA), CPUS * ROUNDS, "the word, jit {jit}");
    assert_eq!(
        double(DATA + 0x40),
        CPUS * ROUNDS,
        "the pair's low, jit {jit}"
    );
    assert_eq!(
        double(DATA + 0x48),
        2 * CPUS * ROUNDS,
        "the pair's high, jit {jit}"
    );
}

/// `LDR Xt, [Xn]`.
fn ldr64(rt: u32, rn: u32) -> u32 {
    0xf940_0000 | rn << 5 | rt
}

/// `STR Xt, [Xn]`.
fn str64(rt: u32, rn: u32) -> u32 {
    0xf900_0000 | rn << 5 | rt
}

/// `CMP Xn, Xm`.
fn cmp64(rn: u32, rm: u32) -> u32 {
    0xeb00_001f | rm << 16 | rn << 5
}

/// `B.EQ` (`ne` false) or `B.NE` to an offset in instructions.
fn b_cond(ne: bool, offset: i32) -> u32 {
    0x5400_0000 | ((offset as u32) & 0x7ffff) << 5 | u32::from(ne)
}

/// `AND Xd, Xn, #0xffff`.
fn and_low16(rd: u32, rn: u32) -> u32 {
    0x9240_3c00 | rn << 5 | rd
}

/// `ORR Xd, Xn, Xm, LSL #shift`; `MOV Xd, Xm` with `rn` 31.
fn orr64(rd: u32, rn: u32, rm: u32, shift: u32) -> u32 {
    0xaa00_0000 | rm << 16 | shift << 10 | rn << 5 | rd
}

/// 3e card J7: two CPUs on two threads, with the JIT and chaining. The
/// writer stores a new `MOVZ X1, #round` into a function that the runner
/// has translated and calls, and then publishes the round. The runner spins
/// in a chained loop on the round, calls the function when it moves, and
/// stops with `HVC #1` when the function gives an older value: a block of
/// the old code ran after the store. Then it acknowledges the round, which
/// the writer waits for. `VMLAB_HV_J7_ROUNDS` sets the rounds (10 million
/// for the proof of the card).
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_cpu_in_chained_code_runs_the_code_that_another_cpu_stored() {
    run_stored_code(Stored::new(1));
}

/// The same with seven runners, the eight CPUs of macos-m1 (card #3131, I1).
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn seven_cpus_in_chained_code_run_the_code_that_another_cpu_stored() {
    run_stored_code(Stored::new(7));
}

/// The same with one store of blocks for the eight CPUs (card #3145, I1).
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn seven_cpus_that_share_their_blocks_run_the_code_that_another_cpu_stored() {
    run_stored_code(Stored {
        region: Some(64 << 20),
        ..Stored::new(7)
    });
}

/// The same with a region that is much too small, so that parts of it are
/// dropped all the time (card #3146, D1 to D5). Each is overwritten before it
/// is used again.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn seven_cpus_with_a_small_shared_region_run_the_code_that_another_cpu_stored() {
    run_stored_code(Stored {
        region: Some(1 << 20),
        ..Stored::new(7)
    });
}

/// Two CPUs compile, each a function of its own, in one page, and a third one
/// writes both functions and then stores into the page without a pause
/// (card #3146, I8). The page is new again after each store that ended its
/// code, and only the CPU that finds it new tells the others.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn two_cpus_compile_in_a_new_page_while_a_third_one_stores_into_it() {
    run_stored_code(Stored {
        region: Some(256 << 10),
        apart: true,
        ..Stored::new(2)
    });
}

/// The same where the word that changes is in a block that a linked jump of the
/// same page leads to (card #3194): a write cuts no link, and no runner comes
/// from the new code to the old one.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn seven_cpus_run_the_code_that_another_cpu_stored_behind_a_shared_link() {
    for region in [64 << 20, 1 << 20] {
        run_stored_code(Stored {
            region: Some(region),
            linked: true,
            ..Stored::new(7)
        });
    }
}

/// Stops G1791 (card #3288) and G2330 (card #3577): a CPU that takes a block of
/// the shared store before it translated one of its own leaves it through a
/// fault. That lifts the block again, with the instructions of the block: an
/// atomic is none of those of the smallest CPU. A machine makes its CPUs as the
/// smallest one, and gives each its model when it starts.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_cpu_that_translated_nothing_leaves_a_shared_block_through_a_fault() {
    const CODE: u64 = RAM + 0x10_0000;
    const DATA: u64 = RAM + 0x2000;
    let program = [ldadd64(1, 2, 10), ldar64(3, 8), asm::hvc(0)];
    for started in [false, true] {
        let memory = ram();
        for (at, words) in [
            (CODE, &program[..]),
            (VECTORS + VECTOR_SYNC, &[asm::hvc(7)][..]),
        ] {
            memory
                .write_slice(&asm::bytes(words), GuestAddress(at))
                .unwrap();
        }
        let bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
        let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(2));
        let mapping = vmlab_hv_tcg::Memory::host_mapping(&bus).unwrap();
        let store = vmlab_hv_tcg_aarch64::exec::SharedCode::new(64 << 20, 2, mapping).unwrap();
        // The second CPU loads from an address that is not aligned.
        for (id, address, call) in [(0, DATA, 0), (1, DATA + 4, 7)] {
            let mut state = State::reset_as(CODE, &vmlab_hv_tcg_aarch64::sysreg::V8_5);
            state.system.regs[vmlab_hv_tcg_aarch64::sysreg::reg::VBAR_EL1] = VECTORS;
            state.set_x(1, 5);
            state.set_x(8, address);
            state.set_x(10, DATA);
            let first = if started {
                State::reset(0)
            } else {
                state.clone()
            };
            let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus.clone(), first);
            cpu.set_jit(true).unwrap();
            cpu.shootdown = Some((shootdown.clone(), id));
            assert!(cpu.share_code(&store, id).unwrap());
            if started {
                cpu.start(state);
            }
            let stop = cpu.run(100);
            assert!(
                matches!(stop, vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate, .. } if immediate == call),
                "cpu {id}, started {started}: {stop:?}"
            );
            assert_eq!(cpu.state.x(2), 5 * id as u64);
        }
        assert_eq!(double(&memory, DATA), 10);
    }
}

/// Card #3577: CPUs that start again and again leave a block of the shared
/// store through a fault while another CPU writes over its code. A guest may do
/// that: the exit is that of the code that ran, whatever the memory holds by
/// then, and no CPU stops.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn cpus_that_start_leave_shared_code_that_changes_through_a_fault() {
    const CODE: u64 = RAM + 0x10_0000;
    const WRITER: u64 = RAM + 0x11_0000;
    const DATA: u64 = RAM + 0x2000;
    const RUNNERS: usize = 7;
    const ROUNDS: u64 = 2_000;
    let memory = ram();
    // The writer changes the second word between `movz x4, #1` and
    // `movz x5, #2`.
    let program = [
        ldadd64(1, 2, 10),
        asm::movz(4, 1, 0),
        ldar64(3, 8),
        asm::hvc(0),
    ];
    let writer = [str32(6, 9, 4), str32(7, 9, 4), 0x17ff_fffe];
    for (at, words) in [
        (CODE, &program[..]),
        (WRITER, &writer[..]),
        (VECTORS + VECTOR_SYNC, &[asm::hvc(7)][..]),
    ] {
        memory
            .write_slice(&asm::bytes(words), GuestAddress(at))
            .unwrap();
    }
    let bus = GuestBus::new(memory.clone(), host_with_latch(), RUNNERS + 1).unwrap();
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(RUNNERS + 1));
    let mapping = vmlab_hv_tcg::Memory::host_mapping(&bus).unwrap();
    let store =
        vmlab_hv_tcg_aarch64::exec::SharedCode::new(64 << 20, RUNNERS + 1, mapping).unwrap();
    let cpu = |id: usize| {
        let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus.clone(), State::reset(0));
        cpu.set_jit(true).unwrap();
        cpu.shootdown = Some((shootdown.clone(), id));
        assert!(cpu.share_code(&store, id).unwrap());
        cpu
    };
    let model = &vmlab_hv_tcg_aarch64::sysreg::V8_5;
    let done = std::sync::atomic::AtomicUsize::new(0);
    let old = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut state = State::reset_as(WRITER, model);
            state.set_x(6, asm::movz(5, 2, 0).into());
            state.set_x(7, asm::movz(4, 1, 0).into());
            state.set_x(9, CODE);
            let mut cpu = cpu(0);
            cpu.start(state);
            while done.load(std::sync::atomic::Ordering::Relaxed) < RUNNERS {
                let stop = cpu.run(100);
                assert!(
                    matches!(stop, vmlab_hv_tcg_aarch64::Stop::Budget),
                    "{stop:?}"
                );
            }
        });
        let runners: Vec<_> = (1..=RUNNERS)
            .map(|id| {
                let (cpu, done) = (&cpu, &done);
                scope.spawn(move || {
                    // Also when an assertion fails: the writer waits for it.
                    struct Done<'a>(&'a std::sync::atomic::AtomicUsize);
                    impl Drop for Done<'_> {
                        fn drop(&mut self) {
                            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    let _done = Done(done);
                    let mut cpu = cpu(id);
                    let mut old = 0;
                    for round in 0..ROUNDS {
                        let mut state = State::reset_as(CODE, model);
                        state.system.regs[vmlab_hv_tcg_aarch64::sysreg::reg::VBAR_EL1] = VECTORS;
                        state.set_x(1, 1);
                        state.set_x(8, DATA + 4);
                        state.set_x(10, DATA);
                        cpu.start(state);
                        let stop = cpu.run(100);
                        assert!(
                            matches!(
                                stop,
                                vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate: 7, .. }
                            ),
                            "cpu {id}, round {round}: {stop:?}"
                        );
                        let ran = [cpu.state.x(4), cpu.state.x(5)];
                        assert!(
                            matches!(ran, [1, 0] | [0, 2]),
                            "cpu {id}, round {round}: {ran:?}"
                        );
                        old += u64::from(ran == [1, 0]);
                    }
                    old
                })
            })
            .collect();
        let old = runners.into_iter().map(|runner| runner.join().unwrap());
        old.sum::<u64>()
    });
    let all = RUNNERS as u64 * ROUNDS;
    eprintln!("{old} of {all} exits of the first code");
    assert!(old > 0 && old < all, "the code did not change: {old}");
    // Each run did its atomic one time.
    assert_eq!(double(&memory, DATA), all);
}

/// How `run_stored_code` runs.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
struct Stored {
    runners: usize,
    /// The CPUs share a region of so many bytes.
    region: Option<usize>,
    /// Each runner has a function of its own in the page, and the writer
    /// stores into the page while it waits for them.
    apart: bool,
    /// The word that the writer stores is in a second block of the function,
    /// behind a jump that is linked.
    linked: bool,
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
impl Stored {
    fn new(runners: usize) -> Self {
        Self {
            runners,
            region: None,
            apart: false,
            linked: false,
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn run_stored_code(how: Stored) {
    let Stored {
        runners,
        region,
        apart,
        linked,
    } = how;
    // Where the function of the runner `id`, from 1 on, is in the page.
    let place = move |id: usize| if apart { 0x100 * (id as u64 - 1) } else { 0 };
    const BESIDE: u64 = 0x800;
    const WRITER: u64 = RAM + 0x10_0000;
    const RUNNER: u64 = RAM + 0x11_0000;
    const FUNCTION: u64 = RAM + 0x12_0000;
    const DATA: u64 = RAM + 0x2000;
    let rounds: u64 = std::env::var("VMLAB_HV_J7_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(20_000);
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), runners + 1).unwrap();
    assert!(bus.writes_straight());
    let mut writer = vec![
        asm::add(3, 3, 1), // the next round
        and_low16(7, 3),
        orr64(8, 6, 7, 5), // movz x1, #round
    ];
    // Into the functions, and publish the round.
    let functions = if apart { runners } else { 1 };
    writer.extend((1..=functions).map(|id| str32(8, 4, place(id) as u32)));
    writer.push(str64(3, 10));
    for runner in 0..runners as u32 {
        // Wait for its acknowledgement, 64 bytes from the one before.
        let wait = writer.len() as i32;
        if apart {
            writer.push(str64(3, 15));
        }
        writer.extend([ldr64(9, 11) | (runner * 8) << 10, cmp64(9, 3)]);
        writer.push(b_cond(true, wait - writer.len() as i32));
    }
    writer.push(cmp64(3, 14));
    writer.push(b_cond(true, -(writer.len() as i32)));
    writer.push(asm::hvc(0));
    let runner = [
        ldr64(5, 10),        // 0 wait for a round
        cmp64(5, 12),        // 1
        b_cond(false, -2),   // 2
        orr64(12, 31, 5, 0), // 3
        asm::blr(2),         // 4 the function
        and_low16(13, 5),    // 5
        cmp64(1, 13),        // 6
        b_cond(true, 5),     // 7 old code ran
        str64(5, 11),        // 8 acknowledge
        cmp64(5, 14),        // 9
        b_cond(true, -10),   // 10
        asm::hvc(0),         // 11
        asm::hvc(1),         // 12
    ];
    // With a jump before it: `b .+4`.
    let function = [0x1400_0001, asm::movz(1, 0, 0), asm::RET];
    let function = &function[usize::from(!linked)..];
    let mut programs = vec![(WRITER, &writer[..]), (RUNNER, &runner[..])];
    programs.extend((1..=functions).map(|id| (FUNCTION + place(id), function)));
    for (at, words) in programs {
        memory
            .write_slice(&asm::bytes(words), GuestAddress(at))
            .unwrap();
    }
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(runners + 1));
    let store = region.map(|bytes| {
        let mapping = vmlab_hv_tcg::Memory::host_mapping(&bus).unwrap();
        let store =
            vmlab_hv_tcg_aarch64::exec::SharedCode::new(bytes, runners + 1, mapping).unwrap();
        store.poison_parts();
        store
    });
    // A CPU that stops ends the other: the writer waits for an
    // acknowledgement that a runner that stopped does not give.
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let threads: Vec<_> = (0..=runners)
        .map(|id| {
            let start = if id == 0 { WRITER } else { RUNNER };
            let bus = bus.clone();
            let shootdown = shootdown.clone();
            let stopped = stopped.clone();
            let store = store.clone();
            std::thread::spawn(move || {
                let mut state = State::reset(start);
                state.set_x(2, FUNCTION + place(id.max(1)));
                state.set_x(4, FUNCTION + 4 * u64::from(linked));
                state.set_x(15, FUNCTION + BESIDE);
                state.set_x(6, u64::from(asm::movz(1, 0, 0)));
                state.set_x(10, DATA);
                state.set_x(11, DATA + 0x40 * id.max(1) as u64);
                state.set_x(14, rounds);
                let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, state);
                cpu.set_jit(true).unwrap();
                cpu.set_jit_counting(true);
                cpu.set_chaining(true).unwrap();
                if linked {
                    // Else the jump is joined, and the function is one block.
                    cpu.set_superblocks(false);
                }
                cpu.shootdown = Some((shootdown, id));
                if let Some(store) = store {
                    assert!(cpu.share_code(&store, id).unwrap());
                }
                let stop = loop {
                    if stopped.load(Ordering::SeqCst) {
                        break None;
                    }
                    match cpu.run(1 << 20) {
                        vmlab_hv_tcg_aarch64::Stop::Budget => {}
                        vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate, .. } => {
                            break Some(immediate);
                        }
                        other => {
                            stopped.store(true, Ordering::SeqCst);
                            panic!("cpu {id}: {other:?}");
                        }
                    }
                };
                // A CPU that came to its last round leaves the others to
                // come to theirs.
                if stop != Some(0) {
                    stopped.store(true, Ordering::SeqCst);
                }
                (stop, cpu.state.x(5), cpu.state.x(1), cpu.jit_counts())
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    for (id, (.., counts)) in results.iter().enumerate() {
        println!(
            "cpu {id}: {:?}, code pages {}, code mail {}, refused {}, interpreted {}, raced {}",
            counts.shared,
            counts.machine.waits.code_page,
            counts.machine.waits.code_mail,
            counts.refused,
            counts.interpreted_runs,
            counts.unpublished
        );
    }
    for (id, (stop, round, value, counts)) in results.iter().enumerate().skip(1) {
        // A runner that another one ended has no stop of its own.
        assert_ne!(
            *stop,
            Some(1),
            "runner {id} ran old code in round {round}: x1 {value:#x}, {counts:?}"
        );
    }
    for (stop, round, _, counts) in &results[1..] {
        assert_eq!((*stop, *round), (Some(0), rounds), "{counts:?}");
        // The loops ran as compiled code that chains.
        assert!(counts.chained + counts.jump_hits > rounds, "{counts:?}");
        assert_eq!(counts.shared.on, region.is_some());
        // A store ends one page, and none of them the whole cache.
        if vmlab_hv_tcg_aarch64::exec::pages_from_environment() {
            assert_eq!(counts.epochs_whole, 0, "{counts:?}");
        }
    }
    assert_eq!(results[0].0, Some(0));
    if linked {
        let links: u64 = results.iter().map(|result| result.3.links).sum();
        assert!(links > rounds / 10, "{links} links");
    }
    if region.is_some_and(|bytes| bytes <= 1 << 20) {
        let shared = results.iter().map(|result| result.3.shared);
        let dropped = shared.map(|shared| shared.dropped).max();
        assert!(dropped > Some(0), "{dropped:?} parts dropped");
    }
    if apart {
        // One post for each time that the page was new: at first, and after
        // each store that ended its code. The other posts are of the pages
        // of the two programs.
        let machine = |id: usize| results[id].3.machine;
        let posted: u64 = (0..=runners).map(|id| machine(id).code_pages).sum();
        let ended = machine(0).code_mails;
        assert!(ended > rounds / 2, "{ended} ends");
        assert!(posted <= ended + 3, "{posted} posts for {ended} ends");
    }
}

/// `LDADD Xs, Xt, [Xn]`.
fn ldadd64(rs: u32, rt: u32, rn: u32) -> u32 {
    0xf820_0000 | rs << 16 | rn << 5 | rt
}

/// `CASA Ws, Wt, [Xn]`.
fn casa32(rs: u32, rt: u32, rn: u32) -> u32 {
    0x88e0_7c00 | rs << 16 | rn << 5 | rt
}

/// `SWPL Ws, Wt, [Xn]`.
fn swpl32(rs: u32, rt: u32, rn: u32) -> u32 {
    0xb860_8000 | rs << 16 | rn << 5 | rt
}

/// The stress test of T6 of phase-aarch64-v8x (card Y4): `threads` CPUs of
/// `vmlab-v8.5` on as many host threads, each `rounds` times adding one to
/// a counter with `LDADD`, taking a lock made of `CASA`, adding one to a
/// second counter with a plain load and store under it, and giving the
/// lock back with a `SWPL` that must find its own token there. A CPU that
/// finds another token stops with `HVC #1`. Both counters end at `threads *
/// rounds` and the lock at zero. `VMLAB_HV_Y4_ROUNDS` sets the rounds (10
/// million for the proof of the card).
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn lse_stress(threads: usize, jit: bool) {
    const CODE: u64 = RAM + 0x10_0000;
    const COUNTER: u64 = RAM + 0x2000;
    const LOCK: u64 = RAM + 0x2040;
    const GUARDED: u64 = RAM + 0x2080;
    let rounds: u64 = std::env::var("VMLAB_HV_Y4_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(20_000);
    let memory = ram();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), threads).unwrap();
    let program = [
        asm::movz(1, 1, 0),         // 0
        ldadd64(1, 2, 10),          // 1 the counter
        asm::movz(4, 0, 0),         // 2 the lock: expect 0
        casa32(4, 15, 11),          // 3 and put the token
        asm::cbnz(4, -2),           // 4 held: again
        ldr64(5, 12),               // 5 the guarded counter
        asm::add(5, 5, 1),          // 6
        str64(5, 12),               // 7
        swpl32(31, 6, 11),          // 8 give the lock back
        cmp64(6, 15),               // 9 with our token in it
        b_cond(true, 5),            // 10
        0xf100_0400 | 14 << 5 | 14, // 11 subs x14, x14, #1
        b_cond(true, -12),          // 12
        asm::hvc(0),                // 13
        asm::NOP,                   // 14
        asm::hvc(1),                // 15 another token
    ];
    memory
        .write_slice(&asm::bytes(&program), GuestAddress(CODE))
        .unwrap();
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(threads));
    let start = Arc::new(std::sync::Barrier::new(threads));
    let workers: Vec<_> = (0..threads)
        .map(|id| {
            let bus = bus.clone();
            let shootdown = shootdown.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                let mut state = State::reset_as(CODE, &vmlab_hv_tcg_aarch64::sysreg::V8_5);
                state.set_x(10, COUNTER);
                state.set_x(11, LOCK);
                state.set_x(12, GUARDED);
                state.set_x(14, rounds);
                state.set_x(15, id as u64 + 1);
                let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, state);
                if jit {
                    cpu.set_jit(true).unwrap();
                    cpu.set_jit_counting(true);
                    cpu.set_chaining(true).unwrap();
                }
                cpu.shootdown = Some((shootdown, id));
                start.wait();
                let stop = loop {
                    match cpu.run(1 << 20) {
                        vmlab_hv_tcg_aarch64::Stop::Budget => {}
                        vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate, .. } => {
                            break immediate;
                        }
                        other => panic!("cpu {id}: {other:?}"),
                    }
                };
                (stop, cpu.state.x(14), cpu.state.x(6), cpu.jit_counts())
            })
        })
        .collect();
    for (id, worker) in workers.into_iter().enumerate() {
        let (stop, left, found, counts) = worker.join().unwrap();
        assert_eq!(stop, 0, "cpu {id} found the token {found} in the lock");
        assert_eq!(left, 0, "cpu {id}");
        // Three atomics for each round, and one more for each failed CASA.
        // Compiled code makes them itself where their page hits (card #3217).
        let atomics = counts.machine.atomics;
        assert_eq!(atomics >= 3 * rounds, !jit, "cpu {id}: {counts:?}");
        if jit {
            assert!(atomics < rounds / 100, "cpu {id}: {counts:?}");
            assert!(counts.chained > 0, "cpu {id}: {counts:?}");
        }
    }
    let mut word = [0u8; 8];
    let total = threads as u64 * rounds;
    let mut read = |at: u64| {
        memory.read_slice(&mut word, GuestAddress(at)).unwrap();
        u64::from_le_bytes(word)
    };
    assert_eq!(read(COUNTER), total);
    assert_eq!(read(GUARDED), total);
    assert_eq!(read(LOCK), 0);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn lse_atomics_lose_no_increment_and_keep_the_lock_on_two_cpus_of_the_interpreter() {
    lse_stress(2, false);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn lse_atomics_lose_no_increment_and_keep_the_lock_on_four_cpus_of_the_interpreter() {
    lse_stress(4, false);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn lse_atomics_lose_no_increment_and_keep_the_lock_on_two_cpus_of_the_jit() {
    lse_stress(2, true);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn lse_atomics_lose_no_increment_and_keep_the_lock_on_four_cpus_of_the_jit() {
    lse_stress(4, true);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn lse_atomics_lose_no_increment_and_keep_the_lock_on_eight_cpus_of_the_jit() {
    lse_stress(8, true);
}

// ---- the doubts of card #3288 -----------------------------------------------
//
// What a guest with several CPUs could see of an atomic that compiled code
// makes (card #3217) in another way than of one that the thunk makes: the
// order of the accesses around it, a permission that another CPU takes away,
// and the exclusives and the pairs of other CPUs on the same bytes.

/// The rounds of the tests of card #3288, from `VMLAB_HV_ATOMIC_ROUNDS`.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn atomic_rounds() -> u64 {
    std::env::var("VMLAB_HV_ATOMIC_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(20_000)
}

/// The instructions of a CPU, and the registers that it starts with.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
type Program = (Vec<u32>, Vec<(usize, u64)>);

/// Run a CPU of `vmlab-v8.5` for each program and its registers, all at once,
/// with `jit` or in the interpreter, and give what each ended with. `setup`
/// changes the state that each starts from. A program ends with `HVC #0`, and `HVC #1`
/// says that it saw what it must not see.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn atomics_on_cpus(
    memory: &GuestMemory,
    cpus: Vec<Program>,
    jit: bool,
    setup: fn(&mut State),
) -> Vec<(State, vmlab_hv_tcg_aarch64::exec::JitCounts)> {
    const CODE: u64 = RAM + 0x10_0000;
    let count = cpus.len();
    let bus = GuestBus::new(memory.clone(), host_with_latch(), count).unwrap();
    assert!(bus.writes_straight());
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(count));
    let start = Arc::new(std::sync::Barrier::new(count));
    // A CPU that saw a wrong value ends the others, which can wait for it.
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let threads: Vec<_> = cpus
        .into_iter()
        .enumerate()
        .map(|(id, (program, registers))| {
            let code = CODE + 0x1000 * id as u64;
            memory
                .write_slice(&asm::bytes(&program), GuestAddress(code))
                .unwrap();
            let (bus, shootdown) = (bus.clone(), shootdown.clone());
            let (start, stopped) = (start.clone(), stopped.clone());
            std::thread::spawn(move || {
                let mut state = State::reset_as(code, &vmlab_hv_tcg_aarch64::sysreg::V8_5);
                for (register, value) in registers {
                    state.set_x(register, value);
                }
                setup(&mut state);
                state.refresh();
                let mut cpu = vmlab_hv_tcg_aarch64::Cpu::new(bus, state);
                if jit {
                    cpu.set_jit(true).unwrap();
                    cpu.set_jit_counting(true);
                    cpu.set_chaining(true).unwrap();
                }
                cpu.shootdown = Some((shootdown, id));
                start.wait();
                let stop = loop {
                    if stopped.load(Ordering::SeqCst) {
                        break None;
                    }
                    match cpu.run(1 << 20) {
                        vmlab_hv_tcg_aarch64::Stop::Budget => {}
                        vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate, .. } => {
                            break Some(immediate);
                        }
                        other => {
                            stopped.store(true, Ordering::SeqCst);
                            panic!("cpu {id}: {other:?}");
                        }
                    }
                };
                if stop != Some(0) {
                    stopped.store(true, Ordering::SeqCst);
                }
                let counts = cpu.jit_counts();
                (stop, cpu.state, counts)
            })
        })
        .collect();
    let ended: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    for (id, (stop, state, _)) in ended.iter().enumerate() {
        let registers: Vec<_> = (0..12).map(|n| state.x(n)).collect();
        assert_ne!(*stop, Some(1), "cpu {id} saw a wrong value: {registers:x?}");
    }
    ended
        .into_iter()
        .map(|(stop, state, counts)| {
            assert_eq!(stop, Some(0));
            (state, counts)
        })
        .collect()
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn double(memory: &GuestMemory, at: u64) -> u64 {
    let mut word = [0u8; 8];
    memory.read_slice(&mut word, GuestAddress(at)).unwrap();
    u64::from_le_bytes(word)
}

/// `LDAR Xt, [Xn]`.
fn ldar64(rt: u32, rn: u32) -> u32 {
    0xc8df_fc00 | rn << 5 | rt
}

/// `SWPAL Xs, Xt, [Xn]`.
fn swpal64(rs: u32, rt: u32, rn: u32) -> u32 {
    0xf8e0_8000 | rs << 16 | rn << 5 | rt
}

/// `B.LO` to an offset in instructions.
fn b_lo(offset: i32) -> u32 {
    0x5400_0003 | ((offset as u32) & 0x7ffff) << 5
}

/// `STLR Xt, [Xn]`.
fn stlr64(rt: u32, rn: u32) -> u32 {
    0xc89f_fc00 | rn << 5 | rt
}

/// The rounds of store buffering in which neither CPU saw the flag of the
/// other: each of two CPUs writes its flag of a round with `store`, of X8 to
/// the address in X10, and then loads the flag of the other with acquire.
/// `store` is the instruction of the store and what comes between it and the
/// load.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn blind_rounds(store: &[u32], jit: bool) -> usize {
    const ROUNDS: u64 = 20_000;
    const TURNS: [u64; 2] = [RAM + 0x2000, RAM + 0x2040];
    const FLAGS: [u64; 2] = [RAM + 0x3_0000, RAM + 0x6_0000];
    const LOADED: [u64; 2] = [RAM + 0x9_0000, RAM + 0xc_0000];
    // `ADD Xd, Xn, Xm, LSL #3`.
    let index = |rd: u32, rn: u32, rm: u32| 0x8b00_0c00 | rm << 16 | rn << 5 | rd;
    let mut program = vec![
        asm::add(6, 6, 1), // 0 the next round
        index(10, 0, 6),   // 1
        index(11, 1, 6),   // 2
        index(12, 2, 6),   // 3
        str64(6, 4),       // 4 my turn
        ldr64(7, 5),       // 5 wait for the other
        cmp64(7, 6),       // 6
        b_lo(-2),          // 7
    ];
    program.extend(store); // x8 to [x10]
    program.extend([ldar64(9, 11), str64(9, 12), cmp64(6, 3)]);
    program.push(b_cond(true, -(program.len() as i32)));
    program.push(asm::hvc(0));
    let memory = ram();
    let cpus = [0, 1].map(|me| {
        let other = 1 - me;
        let registers = vec![
            (0, FLAGS[me]),
            (1, FLAGS[other]),
            (2, LOADED[me]),
            (3, ROUNDS),
            (4, TURNS[me]),
            (5, TURNS[other]),
            (8, 1),
        ];
        (program.clone(), registers)
    });
    atomics_on_cpus(&memory, cpus.into(), jit, |_| {});
    (1..=ROUNDS)
        .filter(|round| LOADED.iter().all(|at| double(&memory, at + round * 8) == 0))
        .count()
}

/// Store buffering with an atomic with release, `SWPL X8, X13, [X10]`: it is
/// in the order of the program with a later load with acquire, so one of the
/// two CPUs sees a flag.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn an_atomic_with_release_is_seen_before_a_later_load_with_acquire() {
    for jit in [true, false, true, false] {
        let swpl = swpal64(8, 13, 10) & !(1 << 23);
        assert_eq!(blind_rounds(&[swpl], jit), 0, "jit {jit}");
    }
}

/// The same with a store with release, `STLR X8, [X10]` (stop G1790). An x86
/// host gives the forbidden outcome when nothing fences: the store waits in
/// the store buffer while the load goes ahead.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_store_with_release_is_seen_before_a_later_load_with_acquire() {
    for jit in [true, false, true, false] {
        assert_eq!(blind_rounds(&[stlr64(8, 10)], jit), 0, "jit {jit}");
    }
}

/// The same with a plain store and a `DSB` of the store-only kind after it
/// (card #3410): it holds back later loads too, in each of its four forms.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_store_before_a_store_only_dsb_is_seen_before_a_later_load() {
    let mut blind = Vec::new();
    for (name, crm) in [("ishst", 10), ("st", 14), ("oshst", 2), ("nshst", 6)] {
        // `DSB #crm`.
        let dsb = 0xd503_309f | crm << 8;
        for jit in [true, false, true, false] {
            blind.push((name, jit, blind_rounds(&[str64(8, 10), dsb], jit)));
        }
    }
    assert!(blind.iter().all(|(.., rounds)| *rounds == 0), "{blind:?}");
}

/// Message passing: one CPU stores a number and then adds to a flag with
/// release, and seven read the flag with an atomic with acquire and then load
/// the number, which is never behind the flag.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn a_store_before_an_atomic_with_release_is_seen_after_one_with_acquire() {
    let rounds = 10 * atomic_rounds();
    let writer = vec![
        asm::add(6, 6, 1),            // 0
        str64(6, 11),                 // 1 the number
        ldadd64(1, 31, 10) | 1 << 22, // 2 ldaddl x1, xzr, [x10]
        cmp64(6, 3),                  // 3
        b_cond(true, -4),             // 4
        asm::hvc(0),                  // 5
    ];
    let reader = vec![
        ldadd64(31, 7, 10) | 1 << 23, // 0 ldadda xzr, x7, [x10]
        ldr64(8, 11),                 // 1
        cmp64(8, 7),                  // 2
        b_lo(4),                      // 3
        cmp64(7, 3),                  // 4
        b_cond(true, -5),             // 5
        asm::hvc(0),                  // 6
        asm::hvc(1),                  // 7
    ];
    let memory = ram();
    let registers = vec![(1, 1), (3, rounds), (10, RAM + 0x2000), (11, RAM + 0x2040)];
    let cpus = (0..8)
        .map(|id| {
            let program = if id == 0 { &writer } else { &reader };
            (program.clone(), registers.clone())
        })
        .collect();
    atomics_on_cpus(&memory, cpus, true, |_| {});
    assert_eq!(double(&memory, RAM + 0x2000), rounds);
}

/// Eight CPUs change one pair of words at once, two with each kind of access:
/// an exclusive pair of instructions on one word, `LDADD` on each word, `CASP`
/// on both, and an exclusive pair of instructions on both. No change is lost.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn atomics_exclusives_and_pairs_on_the_same_words_lose_nothing() {
    const PAIR: u64 = RAM + 0x2000;
    let rounds = atomic_rounds();
    // `CASPAL Xs, Xs+1, Xt, Xt+1, [Xn]`.
    let caspal = |rs: u32, rt: u32, rn: u32| 0x4860_fc00 | rs << 16 | rn << 5 | rt;
    let programs = [
        vec![
            ldaxr64(5, 1),
            asm::add(5, 5, 1),
            stlxr64(6, 5, 1),
            cbnz32(6, -3),
            sub64(2, 2, 1),
            asm::cbnz(2, -5),
            asm::hvc(0),
        ],
        vec![
            ldadd64(10, 5, 1),
            ldadd64(10, 5, 3),
            sub64(2, 2, 1),
            asm::cbnz(2, -3),
            asm::hvc(0),
        ],
        vec![
            ldr64(4, 1),        // 0
            ldr64(5, 3),        // 1
            orr64(8, 31, 4, 0), // 2
            orr64(9, 31, 5, 0), // 3
            asm::add(6, 4, 1),  // 4
            asm::add(7, 5, 1),  // 5
            caspal(4, 6, 1),    // 6
            cmp64(4, 8),        // 7
            b_cond(true, -6),   // 8 another value: again with it
            cmp64(5, 9),        // 9
            b_cond(true, -8),   // 10
            sub64(2, 2, 1),     // 11
            asm::cbnz(2, -12),  // 12
            asm::hvc(0),        // 13
        ],
        vec![
            ldxp64(7, 8, 1),
            asm::add(7, 7, 1),
            asm::add(8, 8, 2),
            stxp64(6, 7, 8, 1),
            cbnz32(6, -4),
            sub64(2, 2, 1),
            asm::cbnz(2, -6),
            asm::hvc(0),
        ],
    ];
    let memory = ram();
    let registers = vec![(1, PAIR), (2, rounds), (3, PAIR + 8), (10, 1)];
    let cpus = (0..8)
        .map(|id| (programs[id % 4].clone(), registers.clone()))
        .collect();
    atomics_on_cpus(&memory, cpus, true, |_| {});
    // Two CPUs of each kind: 1 + 1 + 1 + 1 and 0 + 1 + 1 + 2 a round.
    assert_eq!(double(&memory, PAIR), 8 * rounds);
    assert_eq!(double(&memory, PAIR + 8), 8 * rounds);
}

/// Seven CPUs add to a counter in a page while another one takes the right to
/// write from it and gives it back, by an atomic on the descriptor and a `TLBI`
/// of the page. From the `DSB` after the `TLBI` on, no atomic of another CPU
/// reaches the page: the counter stands still. An atomic that faults has
/// changed nothing, and its handler runs it again: the count is exact.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn no_atomic_writes_a_page_after_another_cpu_took_the_right_from_it() {
    let (mut faulted, mut inline) = check_page_rights((atomic_rounds() / 10).max(1));
    // Scheduling decides how many attempts fall in each window. Keep the
    // full stress run, then use short runs only for missing coverage.
    let deadline = Instant::now() + TIMEOUT;
    while !faulted || !inline {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for both paths: faulted {faulted}, inline {inline}"
        );
        let (fault, fast) = check_page_rights(10);
        faulted |= fault;
        inline |= fast;
    }
}

/// Check every protected window and the final sum, and report whether a
/// worker faulted and whether a worker made an atomic outside the thunk.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn check_page_rights(rounds: u64) -> (bool, bool) {
    const TABLES: u64 = RAM + 0x18_0000;
    const DATA: u64 = RAM + 0x2000;
    const STOP: u64 = RAM + 0x3000;
    /// Where the page of the counter is mapped, away from the RAM.
    const VA: u64 = 1 << 39;
    const LEAF: u64 = TABLES + 0x5000;
    const DSB_ISH: u32 = 0xd503_3b9f;
    /// AF, inner shareable, a page; and AP[2], no write.
    const PAGE: u64 = DATA | 1 << 10 | 3 << 8 | 3;
    const NO_WRITE: u64 = PAGE | 1 << 7;
    let memory = ram();
    for (at, entry) in [
        // The RAM at its own address, as one block.
        (TABLES, (TABLES + 0x1000) | 3),
        (TABLES + 0x1008, (TABLES + 0x2000) | 3),
        (TABLES + 0x2000, RAM | 1 << 10 | 3 << 8 | 1),
        // The page of the counter.
        (TABLES + 8, (TABLES + 0x3000) | 3),
        (TABLES + 0x3000, (TABLES + 0x4000) | 3),
        (TABLES + 0x4000, LEAF | 3),
        (LEAF, PAGE),
    ] {
        memory
            .write_slice(&u64::to_le_bytes(entry), GuestAddress(at))
            .unwrap();
    }
    // A fault: count it, and run the instruction again.
    memory
        .write_slice(
            &asm::bytes(&[asm::add(20, 20, 1), asm::ERET]),
            GuestAddress(VECTORS + VECTOR_SYNC),
        )
        .unwrap();
    // `TLBI VAE1IS, X3`.
    let shoot = [DSB_ISH, 0xd508_8323, DSB_ISH, asm::ISB];
    let wait = |rounds: u16| [asm::movz(7, rounds, 0), sub64(7, 7, 1), asm::cbnz(7, -1)];
    let mut owner = vec![swpal64(2, 4, 0)];
    owner.extend(shoot);
    owner.push(ldr64(5, 10));
    owner.extend(wait(200));
    owner.extend([ldr64(6, 10), cmp64(5, 6)]);
    let wrong = owner.len();
    owner.push(asm::NOP);
    owner.push(swpal64(1, 4, 0));
    owner.extend(shoot);
    owner.extend(wait(200));
    owner.push(sub64(14, 14, 1));
    owner.push(asm::cbnz(14, -(owner.len() as i32)));
    owner.extend([str64(15, 11), asm::hvc(0), asm::hvc(1)]);
    owner[wrong] = b_cond(true, (owner.len() - 1 - wrong) as i32);
    let worker = vec![
        ldadd64(1, 2, 10),
        ldadd64(1, 31, 10),
        asm::add(21, 21, 2),
        ldr64(3, 11),
        asm::cbnz(3, 2),
        asm::b(-5),
        asm::hvc(0),
    ];
    let mut cpus = vec![(
        owner,
        vec![
            (0, LEAF),
            (1, PAGE),
            (2, NO_WRITE),
            (3, VA >> 12),
            (10, VA + 0x40),
            (11, STOP),
            (14, rounds),
            (15, 1),
        ],
    )];
    cpus.resize(8, (worker, vec![(1, 1), (10, VA + 0x40), (11, STOP)]));
    let ended = atomics_on_cpus(&memory, cpus, true, |state| {
        use vmlab_hv_tcg_aarch64::sysreg::{reg, sctlr};
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::TTBR0_EL1] = TABLES;
        regs[reg::TTBR1_EL1] = TABLES;
        regs[reg::TCR_EL1] = 16 | 16 << 16 | 2 << 30 | 2 << 32;
        regs[reg::MAIR_EL1] = 0xff;
        regs[reg::SCTLR_EL1] |= sctlr::M;
    });
    let workers = &ended[1..];
    let sum = |of: fn(&(State, vmlab_hv_tcg_aarch64::exec::JitCounts)) -> u64| -> u64 {
        workers.iter().map(of).sum()
    };
    let added = sum(|(state, _)| state.x(21));
    let faults = sum(|(state, _)| state.x(20));
    let thunk = sum(|(_, counts)| counts.machine.atomics);
    println!("{added} atomics, {thunk} of the thunk, {faults} faults");
    assert_eq!(double(&memory, DATA + 0x40), added);
    // The thunk counts attempts before checking permission. Each fault
    // retries the instruction, so it adds one attempt but no increment.
    (faults > 0, added + faults > thunk)
}

/// Card #3672: eight CPUs post to each other at the same time, and each is out
/// of its run loop while it waits. Each takes the right to write from a page
/// of its own and gives it back, and between that adds to the pages of all
/// eight. From the `DSB` after its `TLBI` on, no CPU writes its page. An atomic
/// that faults runs again, so that the counts are exact.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn no_page_is_written_after_its_right_went_while_every_cpu_posts() {
    const CPUS: u64 = 8;
    const ROUNDS: u64 = 2000;
    const TABLES: u64 = RAM + 0x18_0000;
    const DATA: u64 = RAM + 0x4_0000;
    const VA: u64 = 1 << 39;
    const LEAF: u64 = TABLES + 0x5000;
    const DSB_ISH: u32 = 0xd503_3b9f;
    /// AF, inner shareable, a page; and AP[2], no write.
    const PAGE: u64 = 1 << 10 | 3 << 8 | 3;
    const NO_WRITE: u64 = PAGE | 1 << 7;
    let page = |id: u64| DATA + 0x1000 * id;
    let memory = ram();
    let mut entries = vec![
        // The RAM at its own address, as one block.
        (TABLES, (TABLES + 0x1000) | 3),
        (TABLES + 0x1008, (TABLES + 0x2000) | 3),
        (TABLES + 0x2000, RAM | 1 << 10 | 3 << 8 | 1),
        // The pages of the counters.
        (TABLES + 8, (TABLES + 0x3000) | 3),
        (TABLES + 0x3000, (TABLES + 0x4000) | 3),
        (TABLES + 0x4000, LEAF | 3),
    ];
    entries.extend((0..CPUS).map(|id| (LEAF + 8 * id, page(id) | PAGE)));
    for (at, entry) in entries {
        memory
            .write_slice(&u64::to_le_bytes(entry), GuestAddress(at))
            .unwrap();
    }
    // A fault: count it, and run the instruction again.
    memory
        .write_slice(
            &asm::bytes(&[asm::add(20, 20, 1), asm::ERET]),
            GuestAddress(VECTORS + VECTOR_SYNC),
        )
        .unwrap();
    // `TLBI VAE1IS, X3`.
    let shoot = [DSB_ISH, 0xd508_8323, DSB_ISH, asm::ISB];
    let mut program = vec![swpal64(2, 4, 0)];
    program.extend(shoot);
    program.push(ldr64(5, 10));
    program.extend([asm::movz(7, 100, 0), sub64(7, 7, 1), asm::cbnz(7, -1)]);
    program.extend([ldr64(6, 10), cmp64(5, 6)]);
    let wrong = program.len();
    program.push(asm::NOP);
    program.push(swpal64(1, 4, 0));
    program.extend(shoot);
    program.extend([
        asm::movz(7, CPUS as u16, 0),
        orr64(12, 31, 11, 0),
        ldadd64(9, 31, 12),
        asm::add(12, 12, 0x800),
        asm::add(12, 12, 0x800),
        sub64(7, 7, 1),
        asm::cbnz(7, -4),
        sub64(14, 14, 1),
    ]);
    program.push(asm::cbnz(14, -(program.len() as i32)));
    program.extend([asm::hvc(0), asm::hvc(1)]);
    program[wrong] = b_cond(true, (program.len() - 1 - wrong) as i32);
    let cpus = (0..CPUS)
        .map(|id| {
            let va = VA + 0x1000 * id;
            let registers = vec![
                (0, LEAF + 8 * id),
                (1, page(id) | PAGE),
                (2, page(id) | NO_WRITE),
                (3, va >> 12),
                (9, 1),
                (10, va + 0x40),
                (11, VA + 0x40),
                (14, ROUNDS),
            ];
            (program.clone(), registers)
        })
        .collect();
    let ended = atomics_on_cpus(&memory, cpus, true, |state| {
        use vmlab_hv_tcg_aarch64::sysreg::{reg, sctlr};
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::TTBR0_EL1] = TABLES;
        regs[reg::TTBR1_EL1] = TABLES;
        regs[reg::TCR_EL1] = 16 | 16 << 16 | 2 << 30 | 2 << 32;
        regs[reg::MAIR_EL1] = 0xff;
        regs[reg::SCTLR_EL1] |= sctlr::M;
    });
    let faults: u64 = ended.iter().map(|(state, _)| state.x(20)).sum();
    let waited: u64 = ended
        .iter()
        .map(|(_, counts)| counts.machine.waits.page.waited)
        .sum();
    println!("{faults} faults, {waited} posts that waited");
    assert!(waited > 0);
    for id in 0..CPUS {
        assert_eq!(double(&memory, page(id) + 0x40), CPUS * ROUNDS, "page {id}");
    }
}

// ---- the test VM ------------------------------------------------------------

/// `STRB Wt, [Xn]`.
fn strb(rt: u32, rn: u32) -> u32 {
    0x3900_0000 | rn << 5 | rt
}

/// `LDRB Wt, [Xn], #1`.
fn ldrb_next(rt: u32, rn: u32) -> u32 {
    0x3840_1400 | rn << 5 | rt
}

/// `STR Wt, [Xn, #offset]`.
fn str32(rt: u32, rn: u32, offset: u32) -> u32 {
    0xb900_0000 | (offset / 4) << 10 | rn << 5 | rt
}

/// `LDR Wt, [Xn, #offset]`.
fn ldr32(rt: u32, rn: u32, offset: u32) -> u32 {
    0xb940_0000 | (offset / 4) << 10 | rn << 5 | rt
}

fn smc(immediate: u32) -> u32 {
    0xd400_0003 | immediate << 5
}

const WFI: u32 = 0xd503_207f;
/// `MSR DAIFClr, #2`: take IRQs.
const IRQ_ON: u32 = 0xd503_42ff;
const CNTVCT_EL0: u16 = 0xdf02;
const CNTV_CTL_EL0: u16 = 0xdf19;
const CNTV_CVAL_EL0: u16 = 0xdf1a;

#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Output {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock()).into_owned()
    }
}

/// One emulated vCPU with RAM, a GICv2 and a PL011, at the addresses of the
/// `virt` machine. The PL011 is on SPI 1 and the timers on PPI 30 and 27.
struct TestVm {
    host: Arc<TestHost>,
    output: Output,
    gic: Arc<Mutex<Gic>>,
    vcpu: Arc<Mutex<EmulatedVcpu>>,
    thread: Option<VcpuThread>,
}

impl TestVm {
    /// A machine that runs `program` from the start of RAM, with `sync` and
    /// `irq` at their vectors and `message` in its data.
    fn start(program: &[u32], sync: &[u32], irq: &[u32], message: &[u8]) -> Self {
        let host = Arc::new(TestHost::default());
        let memory = ram();
        for (address, words) in [
            (RAM, program),
            (VECTORS + VECTOR_SYNC, sync),
            (VECTORS + VECTOR_IRQ, irq),
        ] {
            assert!(words.len() * 4 <= 0x80 || address == RAM && words.len() * 4 <= 0x800);
            memory
                .write_slice(&asm::bytes(words), GuestAddress(address))
                .unwrap();
        }
        memory.write_slice(message, GuestAddress(MESSAGE)).unwrap();
        let bus = GuestBus::new(memory, host.clone(), 1).unwrap();
        let mut vcpu = EmulatedVcpu::new(0, bus, State::reset(RAM), Clock::host(0, 1_000_000));
        let lines = vcpu.lines();
        let gic = Gic::new(
            "gic",
            vec![gic::CpuLines {
                irq: lines.irq,
                fiq: lines.fiq,
            }],
            64,
        );
        vcpu.set_timer_lines(TimerLines {
            physical: Gic::ppi_line(&gic, 0, 30),
            virtual_: Gic::ppi_line(&gic, 0, 27),
        });
        let output = Output::default();
        let uart = Pl011::new(
            "pl011",
            SerialOut::new(Box::new(output.clone())),
            Gic::spi_line(&gic, 1),
        );
        let mut devices = MmioBus::new();
        devices
            .register(
                GICD,
                gic::DISTRIBUTOR_SIZE,
                Arc::new(Mutex::new(Distributor(gic.clone()))),
            )
            .unwrap();
        devices
            .register(
                GICC,
                gic::CPU_INTERFACE_SIZE,
                Arc::new(Mutex::new(CpuInterface(gic.clone()))),
            )
            .unwrap();
        devices
            .register(UART, pl011::SIZE, Arc::new(Mutex::new(uart)))
            .unwrap();
        assert!(host.bus.set(devices).is_ok());
        let vcpu = Arc::new(Mutex::new(vcpu));
        let thread = VcpuThread::spawn_backend(0, vcpu.clone(), host.clone()).unwrap();
        Self {
            host,
            output,
            gic,
            vcpu,
            thread: Some(thread),
        }
    }

    fn wait_output(&self, text: &str) {
        let deadline = Instant::now() + TIMEOUT;
        while self.output.text() != text {
            assert!(
                Instant::now() < deadline && self.host.exit().is_none(),
                "the guest wrote {:?}, not {text:?}, and the machine says {:?}",
                self.output.text(),
                self.host.exit()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The thread of the vCPU ends with the machine.
    fn join(&mut self) {
        let thread = self.thread.take().unwrap();
        wait_until("the vCPU thread to end", || thread.is_finished());
        thread.join();
    }
}

impl Drop for TestVm {
    fn drop(&mut self) {
        self.host
            .request_exit(ExitReason::Shutdown(ShutdownReason::HostRequest));
        if let Some(thread) = self.thread.take() {
            thread.join();
        }
    }
}

/// The start of every program with interrupts: the vector table, the
/// distributor and the CPU interface on, every priority let through. It
/// leaves the distributor in X0, the CPU interface in X2 and the UART in X4.
fn interrupt_setup() -> Vec<u32> {
    let mut words = Vec::new();
    words.extend(asm::load(0, VECTORS));
    words.push(asm::msr(asm::reg::VBAR_EL1, 0));
    words.extend(asm::load(0, GICD));
    words.push(asm::movz(1, 1, 0));
    words.push(str32(1, 0, 0x000));
    words.extend(asm::load(2, GICC));
    words.push(str32(1, 2, 0x00));
    words.push(asm::movz(3, 0xff, 0));
    words.push(str32(3, 2, 0x04));
    words.extend(asm::load(4, UART));
    words
}

/// `HVC` of PSCI's SYSTEM_OFF, and a loop for what comes back.
fn power_off() -> Vec<u32> {
    let mut words = asm::load(0, PSCI_SYSTEM_OFF).to_vec();
    words.extend([asm::hvc(0), asm::b(0)]);
    words
}

/// The interrupt handler of the tests: write the interrupt ID plus `add`
/// as a character, run `between`, end the interrupt, power off.
fn report_interrupt(add: u32, between: &[u32]) -> Vec<u32> {
    let mut words = vec![ldr32(6, 2, 0x0c), asm::add(5, 6, add), strb(5, 4)];
    words.extend_from_slice(between);
    words.push(str32(6, 2, 0x10));
    words.extend(power_off());
    words
}

#[test]
fn one_emulated_vcpu_writes_to_the_pl011_and_powers_off() {
    let message = b"hello from an emulated vCPU\n\0";
    let mut program = Vec::new();
    program.extend(asm::load(0, UART));
    program.extend(asm::load(1, MESSAGE));
    program.extend([
        ldrb_next(2, 1),
        asm::cbnz(2, 2),
        asm::b(3),
        strb(2, 0),
        asm::b(-4),
    ]);
    program.extend(power_off());
    let mut vm = TestVm::start(&program, &[], &[], message);
    assert_eq!(
        vm.host.wait_exit(),
        ExitReason::Shutdown(ShutdownReason::GuestShutdown)
    );
    vm.join();
    assert_eq!(vm.output.text(), "hello from an emulated vCPU\n");
    let calls = vm.host.calls.lock().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].conduit, Conduit::Hvc);
    assert_eq!(calls[0].arguments[0], PSCI_SYSTEM_OFF);
    // The state of the parked vCPU: behind the HVC, with the answer in X0.
    let VcpuState::Aarch64(state) = vm.vcpu.lock().state().unwrap() else {
        panic!("an emulated vCPU has aarch64 registers");
    };
    assert_eq!(state.pc(), RAM + 4 * (program.len() as u64 - 1));
    assert_eq!(state.x(0), 0);
}

#[test]
fn the_pl011_interrupts_the_vcpu_through_the_gic() {
    let mut program = interrupt_setup();
    program.extend([
        // SPI 1, the PL011: enable it, and its transmit interrupt.
        asm::movz(3, 1 << 1, 0),
        str32(3, 0, 0x104),
        asm::movz(3, 0x20, 0),
        str32(3, 4, 0x38),
        asm::movz(3, u16::from(b'a'), 0),
        strb(3, 4),
        IRQ_ON,
        WFI,
        asm::b(-1),
    ]);
    // INTID 33 is '!'. The handler clears the transmit interrupt, which its
    // own byte raised again, before the end of the interrupt.
    let handler = report_interrupt(0, &[asm::movz(3, 0x20, 0), str32(3, 4, 0x44)]);
    let mut vm = TestVm::start(&program, &[], &handler, &[]);
    assert_eq!(
        vm.host.wait_exit(),
        ExitReason::Shutdown(ShutdownReason::GuestShutdown)
    );
    vm.join();
    assert_eq!(vm.output.text(), "a!");
}

#[test]
fn a_halted_vcpu_parks_for_a_pause_and_wakes_for_an_interrupt() {
    let mut program = interrupt_setup();
    program.extend([
        // SPI 2: a line that the test drives.
        asm::movz(3, 1 << 2, 0),
        str32(3, 0, 0x104),
        IRQ_ON,
        asm::movz(3, u16::from(b'w'), 0),
        strb(3, 4),
        WFI,
        asm::b(-1),
    ]);
    // INTID 34, plus 0x20, is 'B'.
    let handler = report_interrupt(0x20, &[]);
    let mut vm = TestVm::start(&program, &[], &handler, &[]);
    vm.wait_output("w");
    // Let it reach the WFI. Halted, it holds no interrupt and writes no more.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(vm.output.text(), "w");
    assert!(vm.host.exit().is_none());

    // A pause kicks it out of the halt, and its registers can be read.
    vm.host.pause();
    wait_until("the vCPU to park", || {
        vm.host.parked.load(Ordering::SeqCst) == 1
    });
    let VcpuState::Aarch64(mut state) = vm.vcpu.lock().state().unwrap() else {
        panic!("an emulated vCPU has aarch64 registers");
    };
    let wfi = RAM + 4 * (program.len() as u64 - 2);
    assert!(
        (wfi..=wfi + 4).contains(&state.pc()),
        "the vCPU is at {:#x}",
        state.pc()
    );
    assert_eq!(state.x(4), UART);
    // A debug port writes a register of the parked vCPU: the handler adds
    // its character to X6, which it loads first, so the write shows in X7.
    state.set_x(7, 0x1234);
    vm.vcpu
        .lock()
        .set_state(&VcpuState::Aarch64(state))
        .unwrap();
    // The interrupt arrives while the machine is paused: nothing runs.
    Gic::spi_line(&vm.gic, 2).set_level(true);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(vm.output.text(), "w");
    vm.host.resume();
    assert_eq!(
        vm.host.wait_exit(),
        ExitReason::Shutdown(ShutdownReason::GuestShutdown)
    );
    vm.join();
    assert_eq!(vm.output.text(), "wB");
    let VcpuState::Aarch64(state) = vm.vcpu.lock().state().unwrap() else {
        panic!("an emulated vCPU has aarch64 registers");
    };
    assert_eq!(state.x(7), 0x1234);
    assert_eq!(state.x(6), 34);
}

/// Card #1217: a slice is up to a million instructions, and an interrupt
/// that another thread raises while the vCPU spins in compiled code is taken
/// inside the slice: the line kicks the core, which leaves its chained run
/// at the next block head. The guest spins with no timer armed, so nothing
/// else ends its slices early.
#[test]
fn an_interrupt_raised_by_another_thread_is_taken_inside_a_slice_of_a_spinning_vcpu() {
    let mut program = interrupt_setup();
    program.extend([
        // SPI 2: a line that the test drives.
        asm::movz(3, 1 << 2, 0),
        str32(3, 0, 0x104),
        IRQ_ON,
        asm::movz(3, u16::from(b's'), 0),
        strb(3, 4),
        // A loop of two instructions, which compiles and chains.
        asm::add(7, 7, 1),
        asm::b(-1),
    ]);
    // INTID 34, plus 0x20, is 'B'.
    let handler = report_interrupt(0x20, &[]);
    let mut vm = TestVm::start(&program, &[], &handler, &[]);
    vm.wait_output("s");
    Gic::spi_line(&vm.gic, 2).set_level(true);
    assert_eq!(
        vm.host.wait_exit(),
        ExitReason::Shutdown(ShutdownReason::GuestShutdown)
    );
    vm.join();
    assert_eq!(vm.output.text(), "sB");
    let VcpuState::Aarch64(state) = vm.vcpu.lock().state().unwrap() else {
        panic!("an emulated vCPU has aarch64 registers");
    };
    // The loop ran, and the interrupt came from inside it.
    assert!(state.x(7) > 0);
    let looped = RAM + 4 * (program.len() as u64 - 2);
    assert!(
        (looped..=looped + 4)
            .contains(&state.system.regs[vmlab_hv_tcg_aarch64::sysreg::reg::ELR_EL1]),
        "ELR_EL1 {:#x}",
        state.system.regs[vmlab_hv_tcg_aarch64::sysreg::reg::ELR_EL1]
    );
}

#[test]
fn the_virtual_timer_wakes_a_halted_vcpu_through_ppi_27() {
    let mut program = interrupt_setup();
    program.extend(asm::load(3, 1 << 27));
    program.extend([
        str32(3, 0, 0x100),
        // Two milliseconds from now, on the 1 MHz counter of the test.
        asm::mrs(5, CNTVCT_EL0),
        asm::add(5, 5, 2000),
        asm::msr(CNTV_CVAL_EL0, 5),
        asm::movz(3, 1, 0),
        asm::msr(CNTV_CTL_EL0, 3),
        IRQ_ON,
        WFI,
        asm::b(-1),
    ]);
    // INTID 27, plus 0x40, is '['. The handler masks the timer, whose line
    // is a level, before the end of the interrupt.
    let handler = report_interrupt(0x40, &[asm::movz(3, 3, 0), asm::msr(CNTV_CTL_EL0, 3)]);
    let started = Instant::now();
    let mut vm = TestVm::start(&program, &[], &handler, &[]);
    assert_eq!(
        vm.host.wait_exit(),
        ExitReason::Shutdown(ShutdownReason::GuestShutdown)
    );
    vm.join();
    assert_eq!(vm.output.text(), "[");
    assert!(started.elapsed() >= Duration::from_millis(2));
}

#[test]
fn a_refused_call_is_an_undefined_instruction_and_a_kick_ends_a_spinning_guest() {
    let mut program = interrupt_setup();
    program.extend(asm::load(0, PSCI_VERSION));
    program.extend([
        asm::hvc(0),
        // PSCI_VERSION came back in X0: 1.1 is 0x10001. Write its low byte
        // plus '0'.
        asm::add(5, 0, u32::from(b'0')),
        strb(5, 4),
        smc(0),
        asm::b(0),
    ]);
    // The machine has no SMC: the guest takes the exception, says so, and
    // spins.
    let sync = [asm::movz(3, u16::from(b'?'), 0), strb(3, 4), asm::b(0)];
    let mut vm = TestVm::start(&program, &sync, &[], &[]);
    vm.wait_output("1?");
    let calls = vm.host.calls.lock().clone();
    assert_eq!(
        calls.iter().map(|call| call.conduit).collect::<Vec<_>>(),
        [Conduit::Hvc, Conduit::Smc]
    );
    // It spins in a loop of one instruction. The end of the machine kicks it.
    assert!(!vm.thread.as_ref().unwrap().is_finished());
    vm.host
        .request_exit(ExitReason::Shutdown(ShutdownReason::HostRequest));
    vm.join();
}

/// `AND Xd, Xn, #0x3f`.
fn and_low6(rd: u32, rn: u32) -> u32 {
    0x9240_1400 | rn << 5 | rd
}

/// An address with no RAM and no device.
const NOTHING: u64 = 0x1000_0000;

// The core had two stops for these until it translated addresses (card C8),
// and the backend ended the machine on them. They are exceptions of the
// guest now: the machine runs on, and the guest sees the cause.
#[test]
fn a_data_abort_and_an_unaligned_access_are_exceptions_of_the_guest_and_no_exit() {
    use vmlab_hv_tcg_aarch64::sysreg::reg;

    let mut program = interrupt_setup();
    // The MMU is off, so data is Device memory: a load of four bytes at an
    // odd address is an alignment fault.
    program.extend(asm::load(7, MESSAGE + 1));
    program.push(ldr32(8, 7, 0));
    // Nothing is at this address: an external abort, for a load and a store.
    program.extend(asm::load(7, NOTHING));
    program.extend([ldr32(8, 7, 0), str32(8, 7, 4)]);
    program.extend(power_off());
    // Write the fault status code of ESR_EL1 plus 0x20 as a character, and
    // go on behind the instruction that faulted.
    let sync = [
        asm::mrs(5, asm::reg::ESR_EL1),
        and_low6(5, 5),
        asm::add(5, 5, 0x20),
        strb(5, 4),
        asm::mrs(6, asm::reg::ELR_EL1),
        asm::add(6, 6, 4),
        asm::blr(6),
    ];
    let mut vm = TestVm::start(&program, &sync, &[], &[]);
    assert_eq!(
        vm.host.wait_exit(),
        ExitReason::Shutdown(ShutdownReason::GuestShutdown)
    );
    vm.join();
    // 0x21 is the alignment fault and 0x10 the external abort.
    assert_eq!(vm.output.text(), "A00");
    // What the last one left: a data abort of the same level, of a store.
    let VcpuState::Aarch64(state) = vm.vcpu.lock().state().unwrap() else {
        panic!("an emulated vCPU has aarch64 registers");
    };
    let esr = state.system.regs[reg::ESR_EL1];
    assert_eq!(esr >> 26, 0x25, "ESR_EL1 is {esr:#x}");
    assert_eq!(esr & 0x7f, 0x40 | 0x10, "ESR_EL1 is {esr:#x}");
    assert_eq!(state.system.regs[reg::FAR_EL1], NOTHING + 4);
}

/// The exit codes of `panicking_vcpu_child` when the panic did not end it:
/// the thread of vCPU 1 is gone and vCPU 0 stands still, vCPU 0 goes on, or
/// the time limit is over.
const CHILD_WAITS: i32 = 40;
const CHILD_GOES_ON: i32 = 41;
const CHILD_TIMEOUT: i32 = 42;

/// A device whose read panics once vCPU 0 stands still.
struct PanicsOnRead {
    memory: GuestMemory,
    rounds: u64,
}

/// Wait until the count of rounds at `at` did not move for `quiet`.
fn wait_still(memory: &GuestMemory, at: u64, quiet: Duration, limit: Duration) -> bool {
    let started = Instant::now();
    let mut last = (rounds(memory, at), Instant::now());
    while last.1.elapsed() < quiet {
        if started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
        let now = rounds(memory, at);
        if now != last.0 {
            last = (now, Instant::now());
        }
    }
    true
}

fn rounds(memory: &GuestMemory, at: u64) -> u64 {
    let mut bytes = [0; 8];
    memory.read_slice(&mut bytes, GuestAddress(at)).unwrap();
    u64::from_le_bytes(bytes)
}

impl vmlab_hv_devices::BusDevice for PanicsOnRead {
    fn read(&mut self, _offset: u64, _data: &mut [u8]) {
        let still = wait_still(
            &self.memory,
            self.rounds,
            Duration::from_millis(100),
            TIMEOUT,
        );
        panic!("injected panic inside the run loop, vCPU 0 waits: {still}");
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}

/// The process of `a_panic_inside_the_run_loop_ends_the_process`: the panic
/// hook of `vmlab-hv`, and two vCPUs on their threads. vCPU 0 counts rounds
/// of `TLBI VMALLE1IS`, each of which waits for vCPU 1 to take its mail.
/// vCPU 1 panics in the device read of an exclusive load, which, unlike a
/// plain load, does not take the vCPU out of its run loop.
#[test]
fn panicking_vcpu_child() {
    const CODE: u64 = RAM + 0x10_0000;
    const ROUNDS: u64 = RAM + 0x2000;
    const DEVICE: u64 = 0x1000;
    let Some(directory) = std::env::var_os("VMLAB_HV_VCPU_PANIC_DIR") else {
        return;
    };
    // The limit of the process, also when nobody waits for it any more.
    // `_exit` waits for nothing.
    std::thread::spawn(|| {
        std::thread::sleep(3 * TIMEOUT);
        // SAFETY: `_exit` takes no pointer and ends the process.
        unsafe { libc::_exit(CHILD_TIMEOUT) };
    });
    crate::diagnostics::report::init_logging().unwrap();
    crate::diagnostics::report::configure(
        &std::path::PathBuf::from(directory).join("control.sock"),
        &serde_json::json!({"name": "vcpu-panic-test"}),
    )
    .unwrap();
    if std::env::var_os("VMLAB_HV_VCPU_PANIC_NO_HOOK").is_some() {
        let _ = std::panic::take_hook();
    }
    let memory = ram();
    let host = Arc::new(TestHost::default());
    let mut devices = MmioBus::new();
    devices
        .register(
            DEVICE,
            8,
            Arc::new(Mutex::new(PanicsOnRead {
                memory: memory.clone(),
                rounds: ROUNDS,
            })),
        )
        .unwrap();
    assert!(host.bus.set(devices).is_ok());
    let bus = GuestBus::new(memory.clone(), host.clone(), 2).unwrap();
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(2));
    let programs = [
        [
            asm::add(3, 3, 1),
            str64(3, 2),
            asm::sys(8 << 7 | 3 << 3, 31), // tlbi vmalle1is
            asm::b(-3),
        ],
        [ldaxr32(1, 2), asm::b(-1), asm::b(0), asm::b(0)],
    ];
    let start = |id: u8, data: u64| {
        let at = CODE + 0x1000 * u64::from(id);
        memory
            .write_slice(&asm::bytes(&programs[usize::from(id)]), GuestAddress(at))
            .unwrap();
        let mut state = State::reset(at);
        state.set_x(2, data);
        let mut vcpu = EmulatedVcpu::new(id, bus.clone(), state, Clock::host(0, 62_500_000));
        vcpu.set_shootdown(shootdown.clone());
        VcpuThread::spawn_backend(id, vcpu, host.clone()).unwrap()
    };
    let _first = start(0, ROUNDS);
    wait_until("vCPU 0 to run", || rounds(&memory, ROUNDS) > 100);
    let second = start(1, DEVICE);
    // The panic ends the process here. Without the hook its thread ends.
    while !second.is_finished() {
        std::thread::sleep(Duration::from_millis(1));
    }
    let waits = wait_still(&memory, ROUNDS, Duration::from_secs(1), TIMEOUT / 4);
    // SAFETY: as above.
    unsafe { libc::_exit(if waits { CHILD_WAITS } else { CHILD_GOES_ON }) };
}

fn panicking_vcpu(directory: &std::path::Path, jit: &str, hook: bool) -> std::process::Output {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "vcpu::emulated_tests::panicking_vcpu_child",
            "--nocapture",
        ])
        .env("VMLAB_HV_VCPU_PANIC_DIR", directory)
        .env("VMLAB_HV_JIT", jit)
        .env("VMLAB_HV_LOG", "off")
        .env_remove("VMLAB_HV_VCPU_PANIC_NO_HOOK");
    if !hook {
        child.env("VMLAB_HV_VCPU_PANIC_NO_HOOK", "1");
    }
    child.output().unwrap()
}

/// Card #3062: a vCPU that panics inside its run loop stays marked as
/// running, and another vCPU that posts it mail waits for it. The wait ends
/// with the process: the panic hook of `vmlab-hv` ends it on the thread
/// that panics, with the crash report and the exit code of a panic.
#[test]
fn a_panic_inside_the_run_loop_ends_the_process() {
    for jit in ["0", "1"] {
        let directory = tempfile::tempdir().unwrap();
        let output = panicking_vcpu(directory.path(), jit, true);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(3), "jit {jit}: {stderr}");
        let last: serde_json::Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
        assert_eq!(last["thread"], "vcpu-1", "jit {jit}");
        let report = std::fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|end| end == "json"))
            .expect("a crash report");
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
        assert_eq!(report["reason"]["kind"], "panic", "jit {jit}");
        let message = report["panic"]["message"].as_str().unwrap();
        assert!(
            message.contains("injected panic inside the run loop, vCPU 0 waits: true"),
            "jit {jit}: {message}"
        );
    }
}

/// The control of the test above, out of the merge bar because it shows
/// what no `vmlab-hv` does: without the hook only the thread ends, and the
/// other vCPU waits for it without end. In the interpreter: a panic cannot
/// unwind out of a call of compiled code, and aborts the process.
#[test]
#[ignore = "a control: what a process without the panic hook does"]
fn without_the_panic_hook_the_other_vcpu_waits() {
    let directory = tempfile::tempdir().unwrap();
    let output = panicking_vcpu(directory.path(), "0", false);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(CHILD_WAITS), "{stderr}");
}

/// Card #3201: when the host does not give the shared region, each vCPU keeps
/// the compiled code of its own that it has, the line of the log says why, and
/// the vCPUs run. With the region they run the same program and share it.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn vcpus_keep_code_of_their_own_when_the_host_gives_no_shared_region() {
    use super::emulated::CodeForm;
    let program = [
        asm::movz(0, 0, 0),
        asm::movz(1, 1000, 0),
        asm::add(0, 0, 1),
        0xf100_0421, // subs x1, x1, #1
        0x54ff_ffc1, // b.ne -8
        asm::hvc(0),
    ];
    for refused in [true, false] {
        let memory = ram();
        memory
            .write_slice(&asm::bytes(&program), GuestAddress(RAM))
            .unwrap();
        let bus = GuestBus::new(memory.clone(), host_with_latch(), 2).unwrap();
        let vcpus: Vec<_> = (0..2)
            .map(|id| {
                let state = State::reset(RAM);
                let mut vcpu = EmulatedVcpu::new(id, bus.clone(), state, Clock::Manual(0));
                vcpu.cpu().set_jit(true).unwrap();
                Arc::new(Mutex::new(vcpu))
            })
            .collect();
        let form = EmulatedVcpu::share_code_of(&vcpus, &bus, |mapping| {
            if refused {
                return Err(std::io::ErrorKind::OutOfMemory.into());
            }
            vmlab_hv_tcg_aarch64::exec::SharedCode::new(1 << 20, 2, mapping)
        });
        match &form {
            CodeForm::Own {
                bytes,
                why: Some(why),
            } if refused => {
                assert_eq!(Some(*bytes), vcpus[0].lock().cpu().jit_code_bytes());
                assert!(why.contains("shared region"), "{why}");
            }
            CodeForm::Shared { vcpus: 2, bytes } if !refused => assert_eq!(*bytes, 1 << 20),
            _ => panic!("refused {refused}: {form:?}"),
        }
        for vcpu in &vcpus {
            let mut vcpu = vcpu.lock();
            let cpu = vcpu.cpu();
            assert_eq!(cpu.shares_code(), !refused);
            assert!(matches!(
                cpu.run(1 << 20),
                vmlab_hv_tcg_aarch64::Stop::Hypercall { immediate: 0, .. }
            ));
            assert_eq!(cpu.state.x(0), 1000);
            assert!(cpu.jit_counts().compiled_runs > 0, "compiled code ran");
        }
    }
}
