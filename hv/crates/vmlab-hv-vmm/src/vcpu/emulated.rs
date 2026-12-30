//! The emulator backend of a vCPU (DESIGN.md of phase 3d, F1): the aarch64
//! core of `vmlab-hv-tcg-aarch64` behind the same loop as KVM. A machine
//! that is described with `accel: tcg` runs its vCPUs on it. The riscv64
//! core is the second, in [`riscv64`] (phase 3b, card C6).
//!
//! The core runs on a [`GuestBus`], so a load or a store of a device
//! register is a bus access inside the instruction and no exit. The exits
//! are the hypercall (PSCI is the machine's), the halt of `WFI`, and what
//! stops the core for good.
//!
//! The core has two interrupt inputs, IRQ and FIQ, as levels. The interrupt
//! controller of the machine drives them through [`EmulatedVcpu::lines`],
//! from any thread. The core looks at them between two slices of
//! instructions, so an interrupt waits for the end of a slice at most. The
//! outputs of its generic timer go to the lines of [`TimerLines`], which the
//! machine wires to the controller.

pub mod riscv64;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use vmlab_hv_devices::IrqLine;
use vmlab_hv_tcg_aarch64::exec::{Lines, SharedCode, Unknown, machine_jit_from_environment};
use vmlab_hv_tcg_aarch64::timer::Clock;
use vmlab_hv_tcg_aarch64::track::{self, Track, What};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

use super::guest_bus::GuestBus;
use super::{Conduit, Exit, Hypercall, HypercallOutcome, Kick, VcpuBackend, VcpuState, Waker};
use crate::vm::ExitReason;

/// The most instructions of one slice (#1217). A slice ends sooner at the
/// deadline of the timer of the CPU, after a write of a timer register, and
/// at a kick: an interrupt that another thread raises, mail of another vCPU
/// and a pause kick the core, which leaves its compiled code at the next
/// block head and takes them there, inside the slice. It ends at the last
/// whole block that fits, unless something asked for a shorter one, which
/// ends at its exact instruction (macos-m1 card #3222).
const SLICE: u64 = 1 << 20;
/// The slice while the trace log is on.
const DEBUG_SLICE: u64 = 64;
/// With the JIT on, a line of its counts after this many instructions.
const JIT_REPORT: u64 = 1_000_000_000;
/// The registers that the line of `VMLAB_HV_REGISTER_COUNTS` names at most.
const REGISTER_LINES: usize = 60;
/// The code region that the vCPUs of a machine share (`share_code`): as far
/// as a jump reaches. Host memory is taken only where code was written.
const SHARED_CODE_BYTES: usize = 2 << 30;

/// The bytes of the region of `share_code`: `VMLAB_HV_JIT_SHARED_MIB` sets a
/// smaller one, for the checks of a region that is full all the time (macos-m1
/// card #3146).
fn shared_code_bytes() -> usize {
    std::env::var("VMLAB_HV_JIT_SHARED_MIB")
        .ok()
        .and_then(|mib| mib.parse::<usize>().ok())
        .filter(|mib| *mib > 0)
        .and_then(|mib| mib.checked_mul(1 << 20))
        .map_or(SHARED_CODE_BYTES, |bytes| bytes.min(SHARED_CODE_BYTES))
}

/// Where the compiled code of the vCPUs of a machine is (`share_code`), for
/// the line of the log at its start (card #3201).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeForm {
    /// In one region of `bytes` for `vcpus` vCPUs.
    Shared { vcpus: usize, bytes: usize },
    /// In a region of `bytes` of each vCPU, and why it is not shared where
    /// that was asked for.
    Own { bytes: usize, why: Option<String> },
    /// No vCPU compiles.
    Interpreter,
}

impl CodeForm {
    /// Write the line.
    pub fn log(&self) {
        match self {
            Self::Shared { vcpus, bytes } => log::info!(
                "compiled code: shared, one region of {} MiB for {vcpus} vCPUs",
                bytes >> 20
            ),
            Self::Own { bytes, why: None } => log::info!(
                "compiled code: private, a region of {} MiB for each vCPU",
                bytes >> 20
            ),
            Self::Own {
                bytes,
                why: Some(why),
            } => log::warn!(
                "compiled code: private, a region of {} MiB for each vCPU: {why}",
                bytes >> 20
            ),
            Self::Interpreter => log::info!("compiled code: none, the vCPUs run the interpreter"),
        }
    }
}

/// The longest sleep of a halted vCPU whose timer has no deadline. A wake
/// ends the sleep at once, so this bounds only a wake that was lost.
const IDLE: Duration = Duration::from_millis(100);

/// How a vCPU waits in `WFE` with an exclusive mark (card #1607). An
/// exclusive store or an atomic of another vCPU wakes it at once, a plain
/// store (`STLR`, the unlock of a Linux spinlock) does not. So the vCPU
/// first looks at its mark again and again for `MARK_SPIN`, outside its
/// run loop, which hands a lock over about as fast as the spin of the
/// guest did; then it sleeps and looks after each sleep, from
/// `MARK_POLL_FIRST` doubling to `MARK_POLL_LONGEST`, so that a long wait
/// wakes the host CPU little.
const MARK_SPIN: Duration = Duration::from_micros(50);
const MARK_POLL_FIRST: Duration = Duration::from_micros(20);
const MARK_POLL_LONGEST: Duration = Duration::from_millis(1);

/// One interrupt input of the core: a level that any thread sets. The core
/// reads it before every block (`Cpu::lines`).
pub struct CpuLine {
    lines: Arc<Lines>,
    fiq: bool,
    waker: Arc<Waker>,
}

impl CpuLine {
    fn atomic(&self) -> &AtomicBool {
        if self.fiq {
            &self.lines.fiq
        } else {
            &self.lines.irq
        }
    }

    /// The level of the line now.
    pub fn level(&self) -> bool {
        self.atomic().load(Ordering::SeqCst)
    }
}

impl IrqLine for CpuLine {
    fn set_level(&self, high: bool) {
        if self.atomic().swap(high, Ordering::SeqCst) != high && high {
            // Compiled code that chains leaves at its next block head, and
            // the loop takes the interrupt (3e DESIGN.md H10c).
            self.lines.kick();
            self.waker.notify();
        }
    }
}

/// The two interrupt inputs of one emulated vCPU.
#[derive(Clone)]
pub struct CpuLines {
    pub irq: Arc<CpuLine>,
    pub fiq: Arc<CpuLine>,
}

/// Where the outputs of the generic timer of one vCPU go: on the `virt`
/// machine the physical timer is PPI 30 and the virtual timer PPI 27.
#[derive(Clone)]
pub struct TimerLines {
    pub physical: Arc<dyn IrqLine>,
    pub virtual_: Arc<dyn IrqLine>,
}

pub struct EmulatedVcpu {
    id: u8,
    cpu: Cpu<GuestBus>,
    waker: Arc<Waker>,
    lines: CpuLines,
    timer: Option<TimerLines>,
    /// The lines of the two timers of EL2 on a machine whose CPU has EL2
    /// (phase asahi E7, card Z5): the physical, then the virtual.
    hyp_timer: Option<[Arc<dyn IrqLine>; 2]>,
    /// The levels that the timer lines were given last: the physical, the
    /// virtual, and the two of EL2.
    timer_levels: [Option<bool>; 4],
    /// The address of the hypercall that waits for its answer.
    hypercall: Option<u64>,
    /// What the guest asked for and the CPU does not have, as logged.
    logged: usize,
    /// The instruction count that the last pause logged.
    paused_at: u64,
    /// The system counter of the machine and its frequency. The counter of
    /// the CPU is set from it before each slice, so that it stands still
    /// while the machine is paused.
    counter: Option<(Counter, u64)>,
    /// The instruction count at which `log_jit` writes next.
    jit_report: u64,
    /// The windows of the boot lockstep that this vCPU still writes
    /// (`VMLAB_HV_A64_WINDOWS`, card C13b).
    windows: Option<super::windows::Windows>,
    /// What the machine follows of the instructions (card Z6).
    watch: Option<Arc<dyn InstructionWatch>>,
    /// What the machine does to the state of a CPU that waits in `WFI`
    /// (phase asahi N28, card Z22): a new state for one that loses its own.
    wait: Option<WaitHook>,
    /// The last halt was a `WFE`, which waits for an event too (card
    /// #1607).
    event_wait: bool,
    /// What the waits in `WFE` did, for the log (`log_jit`).
    wfe: WfeCounts,
    /// What this vCPU does when it runs no guest code (macos-m1 card #3655).
    track: Option<&'static Track>,
}

/// The waits of a vCPU in `WFE` (card #1607): how many, how many of them
/// with an exclusive mark, how many ended while the vCPU still spun, and
/// the host time in them.
#[derive(Clone, Copy, Debug, Default)]
struct WfeCounts {
    waits: u64,
    marked: u64,
    spun: u64,
    ns: u64,
}

/// What a machine does to the state of a vCPU that a `WFI` stopped: `Some`
/// is the state it goes on in when it wakes, the deep sleep of the Apple M1
/// without state retention (phase asahi N28, card Z22).
pub type WaitHook = Arc<dyn Fn(&State) -> Option<State> + Send + Sync>;

thread_local! {
    /// The vCPU whose instructions this thread runs now (card Z22): a
    /// device access names the CPU that made it by it.
    static CURRENT: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// The vCPU whose instructions the calling thread runs, inside a run of
/// `EmulatedVcpu`: a device access asks it, for the error registers and the
/// SError of the core that made the access (phase asahi N29, card Z22).
pub fn current() -> Option<u8> {
    CURRENT.with(std::cell::Cell::get)
}

/// What a machine follows of the instructions of a vCPU (phase asahi N13,
/// card Z6, the Apple PMU): the count at which it wants a slice to end,
/// and the count after each slice.
pub trait InstructionWatch: Send + Sync {
    /// The instruction count of the CPU at which the slice should end.
    fn deadline(&self) -> Option<u64>;
    /// The CPU has run `instructions` instructions since it was made.
    fn ran(&self, instructions: u64);
}

/// The system counter of a machine as an anchor: its count at an instant
/// of host time, from which it counts on at the machine's frequency.
///
/// Every vCPU of a machine gets the same anchor while the machine's clock
/// runs, so that each reads the same function of host time. A count and a
/// host time read one after the other on each vCPU's own thread would put
/// a vCPU behind the others by as long as its thread was off the host CPU
/// between the two reads, for the rest of its slice: the kernel of macOS
/// compares times taken on two CPUs and panics when the later one is the
/// smaller (phase macos-m1, MC7d, stop Y18).
pub type Counter = Arc<dyn Fn() -> (u64, std::time::Instant) + Send + Sync>;

impl EmulatedVcpu {
    /// The VM calls this after joining its vCPU workers.
    pub(crate) fn report_boot_counts(&self, instructions: bool) {
        if instructions {
            eprintln!("boot instructions: {} {}", self.id, self.cpu.instructions);
            // The guarded level and the TLB (phase macos-m1, card MC6, MR5).
            if self.cpu.gxf_entries != 0 {
                eprintln!(
                    "boot gxf: {} entries {} exits {} flushes {} of {} tlb flushes",
                    self.id,
                    self.cpu.gxf_entries,
                    self.cpu.gxf_exits,
                    self.cpu.gxf_flushes,
                    self.cpu.tlb_flushes()
                );
            }
            // The page compression of the Apple cores (card #3485).
            if self.cpu.pages_compressed + self.cpu.pages_expanded != 0 {
                eprintln!(
                    "boot pages: {} compressed {} expanded {} refused {}",
                    self.id,
                    self.cpu.pages_compressed,
                    self.cpu.pages_expanded,
                    self.cpu.pages_refused
                );
            }
        }
        if let Some(counts) = &self.cpu.block_counts {
            eprintln!("boot block counts: {} {counts:?}", self.id);
        }
    }

    /// The instructions that the CPU has run.
    pub fn instructions(&self) -> u64 {
        self.cpu.instructions
    }

    /// The vCPU `id` in the reset state `state`, on `memory`, with the
    /// system counter of `clock`.
    pub fn new(id: u8, memory: GuestBus, state: State, clock: Clock) -> Self {
        let shared = Arc::new(Lines::default());
        // A pause or a snapshot ends the slice at the next block, also in
        // compiled code that chains.
        let waker = Arc::new(Waker::with_kick({
            let shared = shared.clone();
            move || shared.leave()
        }));
        let line = |fiq| {
            Arc::new(CpuLine {
                lines: shared.clone(),
                fiq,
                waker: waker.clone(),
            })
        };
        let lines = CpuLines {
            irq: line(false),
            fiq: line(true),
        };
        let mut cpu = Cpu::new(memory, state);
        // The CPU of a machine compiles the blocks of the guest to host code
        // unless `VMLAB_HV_JIT=0` (3e DESIGN.md T1, Q2, card J8).
        if cpu.jit_error.is_none()
            && !cpu.jit_enabled()
            && machine_jit_from_environment()
            && let Err(error) = cpu.set_jit(true)
        {
            cpu.jit_error = Some(error.to_string());
        }
        if let Some(error) = &cpu.jit_error {
            log::warn!(
                "vcpu {id}: the JIT does not start, and the CPU runs the interpreter: {error}"
            );
        } else if cpu.jit_check_enabled() {
            let runs = match cpu.jit_check_runs() {
                u32::MAX => "every run".to_string(),
                runs => format!("the first {runs} runs"),
            };
            log::info!(
                "vcpu {id}: the JIT is on, and VMLAB_HV_JIT_CHECK checks {runs} of each compiled block against the interpreter (K3)"
            );
        } else if cpu.jit_enabled() {
            log::info!("vcpu {id}: the JIT is on");
        } else {
            log::info!(
                "vcpu {id}: VMLAB_HV_JIT turns the JIT off, and the CPU runs the interpreter"
            );
        }
        cpu.clock = clock;
        cpu.lines = Some(shared);
        // The guest trace of a debug run (card MC6b).
        if let Some(spec) = crate::guest_trace::spec() {
            let trace = crate::guest_trace::Trace::new(spec.clone(), crate::guest_trace::regions());
            match cpu.set_trace(Some(trace)) {
                Ok(()) => log::info!(
                    "vcpu {id}: the guest trace is on: one block per dispatch, every access kept"
                ),
                Err(error) => log::warn!("vcpu {id}: the guest trace does not start: {error}"),
            }
        }
        if std::env::var_os("VMLAB_HV_BOOT_BLOCK_COUNTS").is_some() {
            cpu.block_counts = Some(Default::default());
        }
        // The registers whose access ends a block, by name, in the log of the
        // JIT (card #3123).
        if std::env::var_os("VMLAB_HV_REGISTER_COUNTS").is_some() {
            cpu.count_registers(true);
        }
        Self {
            id,
            cpu,
            waker,
            lines,
            timer: None,
            hyp_timer: None,
            timer_levels: [None; 4],
            hypercall: None,
            logged: 0,
            paused_at: 0,
            counter: None,
            jit_report: JIT_REPORT,
            windows: super::windows::Windows::from_environment(id),
            watch: None,
            wait: None,
            event_wait: false,
            wfe: WfeCounts::default(),
            track: None,
        }
    }

    /// Give all of `vcpus`, the vCPUs of one machine on `memory`, one store
    /// and one region of compiled code (macos-m1 card #3145). A vCPU that
    /// cannot use it keeps its own, and all of them do when the host does not
    /// give the region. Gives the line for the log that names the form.
    pub fn share_code(vcpus: &[Arc<parking_lot::Mutex<Self>>], memory: &GuestBus) -> CodeForm {
        Self::share_code_of(vcpus, memory, |mapping| {
            SharedCode::new(shared_code_bytes(), vcpus.len(), mapping)
        })
    }

    /// The form of `vcpus` that share no compiled code.
    pub fn own_code(vcpus: &[Arc<parking_lot::Mutex<Self>>]) -> CodeForm {
        let mut regions = vcpus
            .iter()
            .filter_map(|vcpu| vcpu.lock().cpu.jit_code_bytes());
        match regions.next() {
            Some(bytes) => CodeForm::Own { bytes, why: None },
            None => CodeForm::Interpreter,
        }
    }

    /// `share_code` with the store that `make` gives.
    pub(super) fn share_code_of(
        vcpus: &[Arc<parking_lot::Mutex<Self>>],
        memory: &GuestBus,
        make: impl FnOnce((u64, u64)) -> std::io::Result<Arc<SharedCode>>,
    ) -> CodeForm {
        let own = Self::own_code(vcpus);
        let CodeForm::Own { bytes, .. } = own else {
            return own;
        };
        let refused = |why: String| CodeForm::Own {
            bytes,
            why: Some(why),
        };
        let Some(mapping) = vmlab_hv_tcg::Memory::host_mapping(memory) else {
            return refused("the host has no straight writes".into());
        };
        let store = match make(mapping) {
            Ok(store) => store,
            Err(error) => {
                return refused(format!("the host does not give the shared region: {error}"));
            }
        };
        // K3 also looks for a vCPU that runs code of a dropped part.
        if vmlab_hv_tcg_aarch64::exec::jit_check_from_environment() {
            store.poison_parts();
        }
        let mut sharing = 0;
        for (id, vcpu) in vcpus.iter().enumerate() {
            match vcpu.lock().cpu.share_code(&store, id) {
                Ok(true) => sharing += 1,
                Ok(false) => log::info!("vcpu {id}: keeps compiled code of its own"),
                Err(error) => log::warn!("vcpu {id}: keeps compiled code of its own: {error}"),
            }
        }
        match sharing {
            0 => own,
            vcpus => CodeForm::Shared {
                vcpus,
                bytes: store.capacity(),
            },
        }
    }

    /// Join the vCPU to the TLB mailboxes of its machine as CPU `id`, so
    /// that the Inner Shareable TLB maintenance of one vCPU reaches it.
    pub fn set_shootdown(&mut self, shootdown: Arc<vmlab_hv_tcg_aarch64::shootdown::Shootdown>) {
        // `SEV` of another vCPU, and its store that ends this vCPU's
        // exclusive mark, wake this one's wait in `WFE` (card #1607).
        let waker = self.waker.clone();
        shootdown.set_wake(usize::from(self.id), Arc::new(move || waker.notify()));
        self.cpu.shootdown = Some((shootdown, usize::from(self.id)));
    }

    /// Take the system counter from `counter`, at `frequency` counts per
    /// second, in place of the clock that the vCPU was made with.
    pub fn set_counter(&mut self, counter: Counter, frequency: u64) {
        self.counter = Some((counter, frequency));
        self.sync_counter();
    }

    fn sync_counter(&mut self) {
        if let Some((counter, frequency)) = &self.counter {
            let (base, origin) = counter();
            self.cpu.clock = Clock::Host {
                origin,
                base,
                frequency: *frequency,
            };
        }
    }

    /// The core, for a harness that steps it and for the machine that
    /// resets it. The thread of the vCPU is parked.
    pub fn cpu(&mut self) -> &mut Cpu<GuestBus> {
        &mut self.cpu
    }

    /// Put the CPU into `state`, as a reset of the machine does.
    pub fn reset(&mut self, state: State) {
        self.cpu.replace_state(state);
        self.started();
    }

    /// Put the CPU into `state`, as PSCI `CPU_ON` and the wake of a core that
    /// lost its state do while others run.
    pub fn start(&mut self, state: State) {
        self.cpu.start(state);
        self.started();
    }

    fn started(&mut self) {
        self.cpu.irq = false;
        self.cpu.fiq = false;
        self.hypercall = None;
        self.timer_levels = [None; 4];
        self.sync_counter();
    }

    /// The interrupt inputs, for the interrupt controller of the machine.
    pub fn lines(&self) -> CpuLines {
        self.lines.clone()
    }

    /// Give the machine the instruction count after each slice, and end a
    /// slice where it asks (card Z6).
    pub fn set_instruction_watch(&mut self, watch: Arc<dyn InstructionWatch>) {
        self.watch = Some(watch);
    }

    /// Write what the vCPU does outside guest code to `track`.
    pub fn set_track(&mut self, track: &'static Track) {
        self.track = Some(track);
    }

    /// Give the machine a CPU that a `WFI` stops (card Z22).
    pub fn set_wait_hook(&mut self, hook: WaitHook) {
        self.wait = Some(hook);
    }

    /// The lines of the core, for what the machine raises besides IRQ and
    /// FIQ: an SError (card Z22).
    pub fn core_lines(&self) -> Arc<Lines> {
        self.lines.irq.lines.clone()
    }

    /// What makes the slice that runs end at its next block, from any
    /// thread, the vCPU's own included (card Z6).
    pub fn slice_end(&self) -> Arc<dyn Fn() + Send + Sync> {
        let lines = self.lines.irq.lines.clone();
        Arc::new(move || lines.leave())
    }

    /// Wire the outputs of the generic timer.
    pub fn set_timer_lines(&mut self, lines: TimerLines) {
        self.timer = Some(lines);
        self.timer_levels = [None; 4];
    }

    /// Wire the outputs of the two timers of EL2: the physical, then the
    /// virtual (phase asahi E7, card Z5).
    pub fn set_hyp_timer_lines(&mut self, physical: Arc<dyn IrqLine>, virtual_: Arc<dyn IrqLine>) {
        self.hyp_timer = Some([physical, virtual_]);
        self.timer_levels = [None; 4];
    }

    /// Give the timer lines the levels of the timers now.
    pub fn drive_timer(&mut self) {
        let Some(timer) = &self.timer else {
            return;
        };
        let levels = self.cpu.timer_lines();
        for (slot, (line, level)) in [
            (&timer.physical, levels.physical),
            (&timer.virtual_, levels.virtual_),
        ]
        .into_iter()
        .enumerate()
        {
            if self.timer_levels[slot] != Some(level) {
                self.timer_levels[slot] = Some(level);
                line.set_level(level);
            }
        }
        if let Some([physical, virtual_]) = &self.hyp_timer {
            for (slot, (line, level)) in [
                (physical, levels.hyp_physical),
                (virtual_, levels.hyp_virtual),
            ]
            .into_iter()
            .enumerate()
            {
                if self.timer_levels[2 + slot] != Some(level) {
                    self.timer_levels[2 + slot] = Some(level);
                    line.set_level(level);
                }
            }
        }
    }

    /// How long until a timer line rises, when one can.
    fn timer_wait(&self) -> Option<Duration> {
        let deadline = self.cpu.timer_deadline()?;
        // The owner of a manual clock moves it and kicks.
        matches!(self.cpu.clock, Clock::Host { frequency, .. } if frequency > 0)
            .then(|| self.ticks_until(deadline))
    }

    fn interrupted(&self) -> bool {
        self.lines.irq.level() || self.lines.fiq.level()
    }

    /// Write what the guest asked for and this CPU does not have to the
    /// log, each once (DESIGN.md G3f).
    /// With the JIT on, every `JIT_REPORT` instructions: how many ran in
    /// the interpreter (H2b) and what the emitter made, for the bench rows.
    fn log_jit(&mut self) {
        if self.cpu.instructions < self.jit_report || !self.cpu.jit_enabled() {
            return;
        }
        self.jit_report = self.cpu.instructions + JIT_REPORT;
        let jit = self.cpu.jit_counts();
        log::info!(
            "vcpu {}: JIT: {} instructions, {} of them in the interpreter in {} blocks; {} blocks compiled, {} refused, {} bytes of code, {} resets of the region, {} ms of compiling; fallbacks: {} runs of refused blocks, {} at the budget; exits: {} at the end, {} exceptions, {} stores into code, {} stops; K3: {} blocks checked, {} instructions; chaining: {} chained, {} jump cache hits, {} unlinked, {} jump cache misses, {} runs entered; {} links, {} unlinks, {} fills, {} clears of the jump cache; fast TLB: {} accesses, {} misses, {} flushes, {} scans, {} ms flushing; machine: {} exclusive loads, {} exclusive stores, {} atomics, {} code mails, {} code pages, {} ms waiting; compiles: {} first, {} after a drop of the region, {} after an invalidation, {} after an eviction, {} drops for the memory; translations: {} blocks, {} ms; records: {}, {} bytes, {} lifted again, {} ms; returns: {} jump cache misses served in code, {} at a block that the loop ends, {} with nothing to chain to, {} at the budget, {} kicked; {} changes of the address space kept the jump cache; superblocks: {} joins, {} side exits; terminals: {} served in code, {} served then left; epochs: {} after a store into code, {} after another write, {} unlinks for dropped blocks, {} terminals left to an epoch; code: {} links cut for writes into it, {} pages ended, {} blocks ended, {} whole epochs, {} blocks run once; by kind, returned/served: {}",
            self.id,
            self.cpu.instructions,
            jit.interpreted_instructions,
            jit.interpreted_runs,
            jit.compiled,
            jit.refused,
            jit.bytes,
            jit.resets,
            jit.compile_ns / 1_000_000,
            jit.refused_runs,
            jit.exits_budget,
            jit.exits_end,
            jit.exits_exception,
            jit.exits_retry,
            jit.exits_stop,
            jit.checked_runs,
            jit.checked_instructions,
            jit.chained.saturating_sub(jit.unlinked),
            jit.jump_hits,
            jit.unlinked,
            jit.lookups,
            jit.compiled_runs,
            jit.links,
            jit.unlinks,
            jit.fills,
            jit.clears,
            jit.tlb_accesses,
            jit.tlb_misses,
            jit.tlb_flushes,
            jit.tlb_scans,
            jit.tlb_flush_ns / 1_000_000,
            jit.machine.exclusive_loads,
            jit.machine.exclusive_stores,
            jit.machine.atomics,
            jit.machine.code_mails,
            jit.machine.code_pages,
            jit.machine.wait_ns / 1_000_000,
            jit.compiles_first,
            jit.compiles_region,
            jit.compiles_invalidated,
            jit.compiles_evicted,
            jit.memory_resets,
            jit.translations,
            jit.translation_ns / 1_000_000,
            jit.records,
            jit.record_bytes,
            jit.lifted_again,
            jit.lift_again_ns / 1_000_000,
            jit.jump_served,
            jit.returns_terminal,
            jit.returns_done,
            jit.returns_budget,
            jit.returns_kicked,
            jit.jump_spaces,
            jit.joins,
            jit.side_exits,
            jit.terminal_served.iter().sum::<u64>(),
            jit.returns_trapped,
            jit.epochs_written,
            jit.epochs_moved,
            jit.unlinks_dropped,
            jit.terminal_epoch,
            jit.code_unlinks,
            jit.pages_ended,
            jit.blocks_ended,
            jit.epochs_whole,
            jit.unpublished,
            vmlab_hv_tcg_aarch64::exec::TERMINAL_KIND_NAMES
                .iter()
                .zip(jit.terminal_returns.iter().zip(&jit.terminal_served))
                .map(|(name, (returned, served))| format!("{name} {returned}/{served}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        log::info!(
            "vcpu {}: links: {} jumps compiled that can be linked, {} of them not inside eight aligned bytes, {} bytes of alignment",
            self.id,
            jit.linkable,
            jit.crossing,
            jit.padding
        );
        log::info!(
            "vcpu {}: hot code: {} guest instructions compiled, {} bytes: {}; chained, jump cache hits and accesses {}",
            self.id,
            jit.guest,
            jit.hot.iter().sum::<u64>(),
            vmlab_hv_tcg_aarch64::exec::HOT_PARTS
                .iter()
                .zip(&jit.hot)
                .map(|(part, bytes)| format!("{part} {bytes}"))
                .collect::<Vec<_>>()
                .join(", "),
            if jit.counting {
                "counted"
            } else {
                "not counted (VMLAB_HV_JIT_COUNTS=1 counts them)"
            },
        );
        if jit.shared.on {
            let shared = &jit.shared;
            log::info!(
                "vcpu {}: shared code: {} lookups, {} misses of the jump cache answered without one, {} blocks published, {} of them for code that changed; {} different blocks on all vCPUs, emptied {} times; waits for a claim: {}; {} MiB of records, {} of {} parts free, {} wait for a vCPU, {} dropped; dropped by this one: {}; waits for a free part: {}; {} serializing instructions; links: {} made and {} put off by this one, {} cut with their part, {} serializing calls for all",
                self.id,
                shared.lookups,
                shared.near,
                shared.published,
                shared.replaced,
                shared.distinct,
                shared.emptied,
                shared.claims,
                shared.record_bytes >> 20,
                shared.free,
                shared.parts,
                shared.leaving,
                shared.dropped,
                shared.cuts,
                shared.stops,
                shared.serialized,
                jit.links,
                shared.links_put_off,
                shared.links_cut,
                shared.synced,
            );
        }
        if self.wfe.waits > 0 {
            log::info!(
                "vcpu {}: WFE: {} waits, {} with an exclusive mark, {} ended while it spun, {} ms",
                self.id,
                self.wfe.waits,
                self.wfe.marked,
                self.wfe.spun,
                self.wfe.ns / 1_000_000
            );
        }
        if let Some(asked) = self.cpu.asked() {
            let lines = asked.sorted();
            log::info!(
                "vcpu {}: registers, thunk/loop: {}",
                self.id,
                lines
                    .iter()
                    .take(REGISTER_LINES)
                    .map(|(what, el, thunk, by_loop)| format!("{what} EL{el} {thunk}/{by_loop}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if jit.pan_changes > 0 {
            log::info!(
                "vcpu {}: PAN: {} changes, {} drops of the fast TLB",
                self.id,
                jit.pan_changes,
                jit.pan_drops
            );
        }
        let tlbi = &jit.machine.tlbi;
        if tlbi.total() > 0 {
            log::info!(
                "vcpu {}: TLBI: {} of everything, {} of a page, {} of a range, {} of an ASID, {} of a regime, {} of them from another CPU; jump cache: {} drops of pages, {} of them looked at the entries, {} entries dropped, {} drops of an address space",
                self.id,
                tlbi.all,
                tlbi.page,
                tlbi.range,
                tlbi.asid,
                tlbi.regime,
                tlbi.mailed,
                jit.jump_drops.asked,
                jit.jump_drops.looks,
                jit.jump_drops.dropped,
                jit.jump_drops.spaces,
            );
        }
        let waits = &jit.machine.waits;
        if waits.code_page.count + waits.code_mail.count + waits.all.count > 0
            || waits.page.count + waits.asid.count > 0
        {
            log::info!(
                "vcpu {}: broadcasts: TLBI of everything {}, of a page {}, of an ASID {}; code pages {}; code mails {}; device accesses {} ({} long, {} us long, longest {} us)",
                self.id,
                waits.all,
                waits.page,
                waits.asid,
                waits.code_page,
                waits.code_mail,
                self.cpu.memory.device.accesses,
                self.cpu.memory.device.long,
                self.cpu.memory.device.long_ns / 1_000,
                self.cpu.memory.device.max_ns / 1_000,
            );
        }
    }

    /// The lines of the guest trace (card MC6b), to the log of the run.
    fn log_trace(&mut self) {
        for line in self.cpu.take_trace_reports() {
            log::warn!("vcpu {}: guest trace: {line}", self.id);
        }
    }

    fn log_unknown(&mut self) {
        if self.cpu.unknown.len() == self.logged {
            return;
        }
        // The set is ordered by value, not by time: say the whole of it
        // when it grew. It is bounded, and it grows a few times in a boot.
        self.logged = self.cpu.unknown.len();
        let unknown: Vec<String> = self.cpu.unknown.iter().map(Unknown::to_string).collect();
        log::warn!(
            "vcpu {}: the guest took the Undefined Instruction exception for: {}",
            self.id,
            unknown.join("; ")
        );
        // The end of a panic is such an instruction (card #3695).
        if let Some(track) = self.track {
            track.ask();
        }
    }

    /// Run one instruction for the debug port, or take the interrupt that
    /// comes before it, on the thread that asks: the thread of the vCPU is
    /// parked. A hypercall is served by `host` at once, and a `WFI` ends
    /// the step after it.
    pub fn debug_step(&mut self, host: &dyn super::VcpuHost) -> Result<(), String> {
        self.sync_counter();
        self.drive_timer();
        self.cpu.irq = self.lines.irq.level();
        self.cpu.fiq = self.lines.fiq.level();
        CURRENT.with(|current| current.set(Some(self.id)));
        let result = self.cpu.step();
        CURRENT.with(|current| current.set(None));
        self.drive_timer();
        self.log_unknown();
        self.log_trace();
        match result {
            Ok(()) | Err(Stop::Halt | Stop::WaitEvent | Stop::Budget) => Ok(()),
            Err(Stop::Hypercall {
                conduit,
                immediate,
                pc,
            }) => {
                let call = Hypercall {
                    conduit: match conduit {
                        vmlab_hv_tcg_aarch64::Conduit::Hvc => Conduit::Hvc,
                        vmlab_hv_tcg_aarch64::Conduit::Smc => Conduit::Smc,
                    },
                    immediate,
                    arguments: std::array::from_fn(|n| self.cpu.state.x(n)),
                };
                self.hypercall = Some(pc);
                let outcome = host.hypercall(self.id, &call);
                self.finish_hypercall(outcome);
                Ok(())
            }
            Err(Stop::Unimplemented { pc, record }) => Err(format!(
                "vcpu {}: the emulator has no instruction {record:?} yet, at {pc:#x}",
                self.id
            )),
            Err(Stop::Host(error)) => Err(format!("vcpu {}: {error}", self.id)),
        }
    }

    /// `WFE` with the event register clear (card #1607): sleep outside the
    /// run loop, where a broadcast of another vCPU does not wait for this
    /// one, until a line is high, a kick (a pause, a stop, the debug port),
    /// or an event: `SEV` of another vCPU, the end of the exclusive mark,
    /// or the event stream of the timer. A timer line that rises raises
    /// the line through the interrupt controller.
    fn wait_event(&mut self) {
        let started = std::time::Instant::now();
        let watching = self.cpu.holds_mark();
        let _stands = track::enter(What::Event, u64::from(watching));
        self.wfe.waits += 1;
        if watching {
            self.wfe.marked += 1;
            self.cpu.watch_mark(true);
            if self.spin_on_mark(started) {
                self.wfe.spun += 1;
                self.cpu.watch_mark(false);
                self.wfe.ns += started.elapsed().as_nanos() as u64;
                return;
            }
        }
        let shootdown = self.cpu.shootdown.clone();
        let mut poll = MARK_POLL_FIRST;
        loop {
            self.sync_counter();
            self.drive_timer();
            if self.interrupted() || self.waker.kicked() || self.cpu.take_event() {
                break;
            }
            let mut sleep = self.timer_wait().unwrap_or(IDLE).min(IDLE);
            if let Some(stream) = self.cpu.event_stream_deadline() {
                sleep = sleep.min(self.ticks_until(stream));
            }
            if watching {
                sleep = sleep.min(poll);
                poll = (poll * 2).min(MARK_POLL_LONGEST);
            }
            let lines = &self.lines;
            let waker = &self.waker;
            waker.wait(sleep, || {
                waker.kicked()
                    || lines.irq.level()
                    || lines.fiq.level()
                    || shootdown
                        .as_ref()
                        .is_some_and(|(shootdown, id)| shootdown.has_event(*id))
            });
        }
        if watching {
            self.cpu.watch_mark(false);
        }
        self.wfe.ns += started.elapsed().as_nanos() as u64;
    }

    /// Look at the mark, the lines and a kick until one of them ends the
    /// wait or `MARK_SPIN` passed: whether the wait ended.
    fn spin_on_mark(&mut self, started: std::time::Instant) -> bool {
        loop {
            if self.interrupted() || self.waker.kicked() || self.cpu.take_event() {
                return true;
            }
            if started.elapsed() >= MARK_SPIN {
                return false;
            }
            for _ in 0..64 {
                std::hint::spin_loop();
            }
        }
    }

    /// The host time until the system counter reaches `count`. A manual
    /// clock does not move by itself: its owner kicks.
    fn ticks_until(&self, count: u64) -> Duration {
        match self.cpu.clock {
            Clock::Host { frequency, .. } if frequency > 0 => {
                let ticks = count.saturating_sub(self.cpu.clock.count());
                let nanos = u128::from(ticks) * 1_000_000_000 / u128::from(frequency);
                Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64)
            }
            _ => IDLE,
        }
    }

    fn fail(&self, what: String) -> Exit {
        Exit::Fail(ExitReason::Error(format!("vcpu {}: {what}", self.id)))
    }
}

impl VcpuBackend for EmulatedVcpu {
    fn run(&mut self, running: bool) -> Exit {
        track::attach(self.track);
        // What it allocates is on huge pages, when the machine has a pool.
        vmlab_hv_tcg_aarch64::small::stay_here();
        // No exit of this backend leaves an access open.
        if !running {
            return Exit::Again;
        }
        self.waker.clear();
        self.sync_counter();
        self.drive_timer();
        self.cpu.irq = self.lines.irq.level();
        self.cpu.fiq = self.lines.fiq.level();
        // The debug log names the last exception of each slice. With the
        // trace log on, the slices are short, so that it names nearly
        // every one.
        let debug = log::log_enabled!(log::Level::Debug);
        // Short slices cost most of the speed of the CPU, so they follow
        // what the stderr log writes, not what the recorder keeps.
        let short = crate::diagnostics::report::stderr_enabled(log::Level::Trace, module_path!());
        let before = self.cpu.exceptions;
        let mut slice = if short { DEBUG_SLICE } else { SLICE };
        // The windows of the lockstep are written at the end of a slice: one
        // ends where the next window is due.
        if let Some(windows) = &self.windows
            && let Some(left) = windows.left(self.cpu.instructions)
        {
            slice = slice.min(left.max(1));
        }
        if let Some(watch) = &self.watch
            && let Some(deadline) = watch.deadline()
        {
            slice = slice.min(deadline.saturating_sub(self.cpu.instructions).max(1));
        }
        CURRENT.with(|current| current.set(Some(self.id)));
        // A slice that something above made shorter ends at its exact
        // instruction: the window, the overflow of the PMU, the trace log.
        let stop = if slice < SLICE {
            self.cpu.run(slice)
        } else {
            self.cpu.run_blocks(slice)
        };
        CURRENT.with(|current| current.set(None));
        if let Some(watch) = &self.watch {
            watch.ran(self.cpu.instructions);
        }
        if debug
            && self.cpu.exceptions != before
            && let Some(taken) = self.cpu.taken
        {
            use vmlab_hv_tcg_aarch64::sysreg::reg;
            let regs = &self.cpu.state.system.regs;
            log::debug!(
                "vcpu {}: exception {} of the guest: {:?} from {:#x} to {:#x}, ESR_EL1 {:#x}, FAR_EL1 {:#x}, ELR_EL1 {:#x}, after {} instructions and {} translated blocks in {} ms",
                self.id,
                self.cpu.exceptions,
                taken.cause,
                taken.from,
                taken.to,
                regs[reg::ESR_EL1],
                regs[reg::FAR_EL1],
                regs[reg::ELR_EL1],
                self.cpu.instructions,
                self.cpu.translations,
                self.cpu.translation_ns / 1_000_000
            );
        }
        self.drive_timer();
        self.log_unknown();
        self.log_trace();
        self.log_jit();
        if matches!(stop, Stop::Budget)
            && let Some(windows) = &mut self.windows
            && windows.due(self.cpu.instructions)
            && let Err(error) = windows.write(&self.cpu)
        {
            log::warn!("vcpu {}: a window was not written: {error}", self.id);
            self.windows = None;
        }
        match stop {
            Stop::Budget => Exit::Again,
            Stop::Halt => {
                if let Some(state) = self.wait.as_ref().and_then(|hook| hook(&self.cpu.state)) {
                    self.start(state);
                }
                Exit::Halt
            }
            Stop::WaitEvent => {
                self.event_wait = true;
                Exit::Halt
            }
            Stop::Hypercall {
                conduit,
                immediate,
                pc,
            } => {
                self.hypercall = Some(pc);
                Exit::Hypercall(Hypercall {
                    conduit: match conduit {
                        vmlab_hv_tcg_aarch64::Conduit::Hvc => Conduit::Hvc,
                        vmlab_hv_tcg_aarch64::Conduit::Smc => Conduit::Smc,
                    },
                    immediate,
                    arguments: std::array::from_fn(|n| self.cpu.state.x(n)),
                })
            }
            Stop::Unimplemented { pc, record } => self.fail(format!(
                "the emulator has no instruction {record:?} yet, at {pc:#x}"
            )),
            Stop::Host(error) => self.fail(error),
        }
    }

    /// Say what the CPU ran up to the pause, once for each pause after
    /// instructions ran: the boot bench pauses the machine at agent ready
    /// and divides the instructions by the time (`hv/bench`, boot MIPS).
    fn parking(&mut self) {
        if self.cpu.instructions == self.paused_at {
            return;
        }
        self.paused_at = self.cpu.instructions;
        log::info!(
            "vcpu {}: paused after {} instructions, {} translated blocks in {} ms",
            self.id,
            self.cpu.instructions,
            self.cpu.translations,
            self.cpu.translation_ns / 1_000_000
        );
    }

    fn finish_hypercall(&mut self, outcome: HypercallOutcome) {
        let Some(pc) = self.hypercall.take() else {
            return;
        };
        match outcome {
            HypercallOutcome::Return(values) => {
                for (n, value) in values.into_iter().enumerate() {
                    self.cpu.state.set_x(n, value);
                }
            }
            HypercallOutcome::Refused => self.cpu.refuse_hypercall(pc),
        }
    }

    /// `WFI`: sleep until an interrupt line is high, a timer line rises, or
    /// a kick. The lines are levels, so a wake that comes first is seen.
    fn wait(&mut self) {
        if std::mem::take(&mut self.event_wait) {
            self.wait_event();
            return;
        }
        let _stands = track::enter(What::Halt, 0);
        loop {
            self.sync_counter();
            self.drive_timer();
            if self.interrupted() || self.waker.kicked() {
                return;
            }
            let timer = self.timer_wait();
            let lines = &self.lines;
            let waker = &self.waker;
            waker.wait(timer.unwrap_or(IDLE).min(IDLE), || {
                waker.kicked() || lines.irq.level() || lines.fiq.level()
            });
        }
    }

    fn kick(&self) -> Kick {
        Kick::Wake(self.waker.clone())
    }

    fn state(&mut self) -> Result<VcpuState, String> {
        Ok(VcpuState::Aarch64(Box::new(self.cpu.state.clone())))
    }

    fn set_state(&mut self, state: &VcpuState) -> Result<(), String> {
        let VcpuState::Aarch64(state) = state else {
            return Err("an emulated aarch64 vCPU takes the state of an aarch64 CPU".into());
        };
        // A restore and a write of the debug port: the caches of the CPU
        // are built again from the new state and the memory as it is now.
        self.cpu.replace_state((**state).clone());
        self.hypercall = None;
        self.timer_levels = [None; 4];
        self.sync_counter();
        Ok(())
    }
}
