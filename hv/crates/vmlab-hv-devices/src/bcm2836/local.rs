//! The ARM-local interrupt controller of the BCM2836 family (DESIGN.md RD3,
//! RG2; compatible `brcm,bcm2836-l1-intc`), at 0x4000_0000 on the BCM2837
//! of group B1. It drives the IRQ and the FIQ line of each of the four
//! cores from these sources:
//!
//! - the four timer lines of each core's generic timer (secure physical,
//!   non-secure physical, hypervisor, virtual: source bits 0 to 3), each
//!   enabled for the IRQ or the FIQ of its core in that core's timer
//!   control register (`0x40 + 4 n`, bits 0 to 3 and 4 to 7);
//! - four 32-bit mailboxes per core (bits 4 to 7), which the cores write to
//!   send each other IPIs: a write at `0x80 + 0x10 n + 4 m` sets bits of
//!   mailbox m of core n, a write at `0xc0 + 0x10 n + 4 m` clears them,
//!   and a mailbox that is not 0 interrupts when its core's mailbox control
//!   register (`0x50 + 4 n`) enables it;
//! - the IRQ and the FIQ of the legacy controller (bit 8), each to the core
//!   that the GPU route register (`0x0c`, bits 1:0 and 3:2) names;
//! - the local timer (bit 11), a 28-bit reload counter at 38.4 MHz routed
//!   by `0x24` to the IRQ (0 to 3) or the FIQ (4 to 7) of one core.
//!
//! Where a source is enabled for both, its FIQ wins. The IRQ and FIQ
//! source registers (`0x60 + 4 n`, `0x70 + 4 n`) read what drives each line.
//!
//! What QEMU's `raspi3b` answers (RS6, `docs/hwref/raspi3b-intc-oracle.json`)
//! settled the rest, and this model follows it: the control register
//! (`0x00`), the prescaler (`0x08`), the PMU route (`0x10`, `0x14`) and the
//! core timer (`0x1c`, `0x20`) read 0 and keep no write; the GPU route
//! keeps its low four bits; a write of the local timer's control register
//! restarts its count and clears its flag; an access that is not a whole
//! word reads 0 and writes nothing. Linux's `irq-bcm2836` writes the
//! control register and the prescaler once and reads neither, and reads
//! the counter through `CNTPCT_EL0`, not here. The PMU source (bit 9) and
//! the AXI counters are absent: the CPU has no PMU (RK2).
//!
//! Sources read: RS1 *from memory* ("BCM2836 ARM-local peripherals", the
//! QA7 document: the register map and the meaning of each bit), RS3 (the
//! tree `bcm2710-rpi-3-b.dtb`: the timer's lines 0, 1, 3, 2 and the legacy
//! controller on line 8), RS6 (QEMU's `raspi3b` over qtest). No QEMU source
//! was read for this file.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::pl031::Clock;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block.
pub const SIZE: u64 = 0x100;
/// The number of cores.
pub const CORES: usize = 4;

const GPU_ROUTE: u64 = 0x0c;
const LOCAL_TIMER_ROUTE: u64 = 0x24;
const LOCAL_TIMER_CONTROL: u64 = 0x34;
const LOCAL_TIMER_FLAGS: u64 = 0x38;
const TIMER_CONTROL: u64 = 0x40;
const MAILBOX_CONTROL: u64 = 0x50;
const IRQ_SOURCE: u64 = 0x60;
const FIQ_SOURCE: u64 = 0x70;
const MAILBOX_SET: u64 = 0x80;
const MAILBOX_CLEAR: u64 = 0xc0;

/// The timer lines of a core, by their source bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    SecurePhysical = 0,
    NonSecurePhysical = 1,
    Hypervisor = 2,
    Virtual = 3,
}

/// The source bits of the IRQ and FIQ source registers.
const GPU_BIT: u32 = 1 << 8;
const LOCAL_TIMER_BIT: u32 = 1 << 11;

/// The local timer's control register: the reload value, enable, interrupt
/// enable, and the flag that reads in bit 31.
const RELOAD: u32 = 0x0fff_ffff;
const TIMER_ENABLE: u32 = 1 << 28;
const INTERRUPT_ENABLE: u32 = 1 << 29;
const FLAG: u32 = 1 << 31;
/// A write to the flags register: clear the flag, reload the count.
const CLEAR_FLAG: u32 = 1 << 31;
const RELOAD_NOW: u32 = 1 << 30;
/// The local timer counts down at twice the 19.2 MHz crystal.
const LOCAL_TIMER_HZ: u64 = 38_400_000;

/// The lines that one core's controller drives.
pub struct CoreLines {
    pub irq: Arc<dyn IrqLine>,
    pub fiq: Arc<dyn IrqLine>,
}

#[derive(Default, Clone, Copy)]
struct Core {
    timer_control: u32,
    mailbox_control: u32,
    mailboxes: [u32; 4],
    /// The levels of the four timer lines, by source bit.
    timers: u32,
    irq: bool,
    fiq: bool,
}

pub struct LocalController {
    clock: Arc<dyn Clock>,
    lines: Vec<CoreLines>,
    cores: [Core; CORES],
    gpu_route: u32,
    gpu_irq: bool,
    gpu_fiq: bool,
    timer_route: u32,
    /// Bits 0 to 29 of the local timer's control register.
    timer_control: u32,
    timer_flag: bool,
    /// The time of the machine at which the count last started.
    timer_start_ns: u64,
}

impl LocalController {
    /// A controller whose core n drives `lines[n]`. A machine with fewer
    /// cores gives fewer lines: the others drive nothing.
    pub fn new(clock: Arc<dyn Clock>, lines: Vec<CoreLines>) -> Self {
        Self {
            clock,
            lines,
            cores: [Core::default(); CORES],
            gpu_route: 0,
            gpu_irq: false,
            gpu_fiq: false,
            timer_route: 0,
            timer_control: 0,
            timer_flag: false,
            timer_start_ns: 0,
        }
    }

    /// The input of timer line `timer` of core `core`.
    pub fn timer_line(this: &Arc<Mutex<Self>>, core: usize, timer: Timer) -> Arc<dyn IrqLine> {
        Arc::new(Input {
            controller: this.clone(),
            which: Which::Timer(core, timer as u32),
        })
    }

    /// The input of the legacy controller's IRQ.
    pub fn gpu_irq_line(this: &Arc<Mutex<Self>>) -> Arc<dyn IrqLine> {
        Arc::new(Input {
            controller: this.clone(),
            which: Which::GpuIrq,
        })
    }

    /// The input of the legacy controller's FIQ.
    pub fn gpu_fiq_line(this: &Arc<Mutex<Self>>) -> Arc<dyn IrqLine> {
        Arc::new(Input {
            controller: this.clone(),
            which: Which::GpuFiq,
        })
    }

    fn set_input(&mut self, which: Which, high: bool) {
        match which {
            Which::Timer(core, bit) => {
                if let Some(core) = self.cores.get_mut(core) {
                    if high {
                        core.timers |= 1 << bit;
                    } else {
                        core.timers &= !(1 << bit);
                    }
                }
            }
            Which::GpuIrq => self.gpu_irq = high,
            Which::GpuFiq => self.gpu_fiq = high,
        }
        self.update();
    }

    /// The length of one count of the local timer, in nanoseconds; `None`
    /// while it does not count.
    fn timer_period_ns(&self) -> Option<u64> {
        let reload = u64::from(self.timer_control & RELOAD);
        (self.timer_control & TIMER_ENABLE != 0 && reload != 0)
            .then(|| (reload * 1_000_000_000).div_ceil(LOCAL_TIMER_HZ))
    }

    /// Set the local timer's flag when its count has run out since it
    /// started, and start the next count from where the last one ended.
    pub fn tick(&mut self) {
        let Some(period) = self.timer_period_ns() else {
            return;
        };
        let now = self.clock.now_ns();
        let elapsed = now.saturating_sub(self.timer_start_ns);
        if elapsed >= period {
            self.timer_start_ns += elapsed / period * period;
            if !self.timer_flag {
                self.timer_flag = true;
                self.update();
            }
        }
    }

    /// The IRQ and the FIQ sources of core `n`.
    fn sources(&self, n: usize) -> (u32, u32) {
        let core = &self.cores[n];
        // A source enabled for both goes to the FIQ.
        let split = |pending: u32, control: u32| {
            let fiq = pending & (control >> 4) & 0xf;
            let irq = pending & control & 0xf & !fiq;
            (irq, fiq)
        };
        let (mut irq, mut fiq) = split(core.timers, core.timer_control);
        let boxes = (0..4)
            .filter(|&m| core.mailboxes[m] != 0)
            .fold(0, |bits, m| bits | 1 << m);
        let (box_irq, box_fiq) = split(boxes, core.mailbox_control);
        irq |= box_irq << 4;
        fiq |= box_fiq << 4;
        if self.gpu_irq && (self.gpu_route & 3) as usize == n {
            irq |= GPU_BIT;
        }
        if self.gpu_fiq && (self.gpu_route >> 2 & 3) as usize == n {
            fiq |= GPU_BIT;
        }
        if self.timer_flag && self.timer_control & INTERRUPT_ENABLE != 0 {
            let route = self.timer_route as usize;
            if route == n {
                irq |= LOCAL_TIMER_BIT;
            } else if route == n + 4 {
                fiq |= LOCAL_TIMER_BIT;
            }
        }
        (irq, fiq)
    }

    /// Drive each core's lines from its sources.
    fn update(&mut self) {
        for n in 0..CORES {
            let (irq, fiq) = self.sources(n);
            let (irq, fiq) = (irq != 0, fiq != 0);
            let core = &mut self.cores[n];
            let Some(lines) = self.lines.get(n) else {
                continue;
            };
            if core.irq != irq {
                core.irq = irq;
                lines.irq.set_level(irq);
            }
            if core.fiq != fiq {
                core.fiq = fiq;
                lines.fiq.set_level(fiq);
            }
        }
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        self.tick();
        let core = ((offset & 0xf) / 4) as usize;
        match offset {
            GPU_ROUTE => self.gpu_route,
            LOCAL_TIMER_ROUTE => self.timer_route,
            LOCAL_TIMER_CONTROL => self.timer_control | if self.timer_flag { FLAG } else { 0 },
            TIMER_CONTROL..=0x4f => self.cores[core].timer_control,
            MAILBOX_CONTROL..=0x5f => self.cores[core].mailbox_control,
            IRQ_SOURCE..=0x6f => self.sources(core).0,
            FIQ_SOURCE..=0x7f => self.sources(core).1,
            MAILBOX_CLEAR..=0xff => {
                let n = ((offset - MAILBOX_CLEAR) / 0x10) as usize;
                self.cores[n].mailboxes[core]
            }
            // The control register, the prescaler, the PMU route, the core
            // timer and the write side of the mailboxes read 0, as QEMU's.
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        self.tick();
        let core = ((offset & 0xf) / 4) as usize;
        match offset {
            GPU_ROUTE => self.gpu_route = value & 0xf,
            LOCAL_TIMER_ROUTE => self.timer_route = value & 7,
            LOCAL_TIMER_CONTROL => {
                self.timer_control = value & !(FLAG | RELOAD_NOW);
                self.timer_flag = false;
                self.timer_start_ns = self.clock.now_ns();
            }
            LOCAL_TIMER_FLAGS => {
                if value & CLEAR_FLAG != 0 {
                    self.timer_flag = false;
                }
                if value & RELOAD_NOW != 0 {
                    self.timer_start_ns = self.clock.now_ns();
                }
            }
            TIMER_CONTROL..=0x4f => self.cores[core].timer_control = value & 0xff,
            MAILBOX_CONTROL..=0x5f => self.cores[core].mailbox_control = value & 0xff,
            MAILBOX_SET..=0xbf => {
                let n = ((offset - MAILBOX_SET) / 0x10) as usize;
                self.cores[n].mailboxes[core] |= value;
            }
            MAILBOX_CLEAR..=0xff => {
                let n = ((offset - MAILBOX_CLEAR) / 0x10) as usize;
                self.cores[n].mailboxes[core] &= !value;
            }
            _ => {}
        }
        self.update();
    }
}

#[derive(Clone, Copy)]
enum Which {
    Timer(usize, u32),
    GpuIrq,
    GpuFiq,
}

/// One input of the controller.
struct Input {
    controller: Arc<Mutex<LocalController>>,
    which: Which,
}

impl IrqLine for Input {
    fn set_level(&self, high: bool) {
        self.controller.lock().set_input(self.which, high);
    }
}

impl BusDevice for LocalController {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = if data.len() == 4 && offset & 3 == 0 && offset < SIZE {
            self.read_register(offset)
        } else {
            0
        };
        super::put(value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if let (Ok(bytes), 0, true) = (<[u8; 4]>::try_from(data), offset & 3, offset < SIZE) {
            self.write_register(offset, u32::from_le_bytes(bytes));
        }
    }
}

impl Resettable for LocalController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        // The inputs keep their levels: their devices reset on their own.
        for core in &mut self.cores {
            let timers = core.timers;
            *core = Core {
                timers,
                irq: core.irq,
                fiq: core.fiq,
                ..Core::default()
            };
        }
        self.gpu_route = 0;
        self.timer_route = 0;
        self.timer_control = 0;
        self.timer_flag = false;
        self.timer_start_ns = self.clock.now_ns();
        self.update();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPILIC01";

/// One core in a snapshot.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedCore {
    timer_control: u32,
    mailbox_control: u32,
    mailboxes: [u32; 4],
    timers: u32,
}

/// The controller in a snapshot (RG7, card RC13): its registers, the
/// levels of its inputs at the save, and the local timer, whose start is a
/// time of the machine's clock, which the machine restores before its
/// devices.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    cores: Vec<SavedCore>,
    gpu_route: u32,
    gpu_irq: bool,
    gpu_fiq: bool,
    timer_route: u32,
    timer_control: u32,
    timer_flag: bool,
    timer_start_ns: u64,
}

impl Snapshot for LocalController {
    fn state_id(&self) -> String {
        "raspi/local-intc".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        crate::bcm2835::save_state(
            MAGIC,
            &Saved {
                cores: self
                    .cores
                    .iter()
                    .map(|core| SavedCore {
                        timer_control: core.timer_control,
                        mailbox_control: core.mailbox_control,
                        mailboxes: core.mailboxes,
                        timers: core.timers,
                    })
                    .collect(),
                gpu_route: self.gpu_route,
                gpu_irq: self.gpu_irq,
                gpu_fiq: self.gpu_fiq,
                timer_route: self.timer_route,
                timer_control: self.timer_control,
                timer_flag: self.timer_flag,
                timer_start_ns: self.timer_start_ns,
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = crate::bcm2835::load_state(MAGIC, bytes, "raspi/local-intc")?;
        let fits = saved.cores.len() == CORES
            && saved.cores.iter().all(|core| {
                core.timer_control <= 0xff && core.mailbox_control <= 0xff && core.timers <= 0xf
            })
            && saved.gpu_route <= 0xf
            && saved.timer_route <= 7
            && saved.timer_control & (FLAG | RELOAD_NOW) == 0;
        if !fits {
            return Err(DeviceError::State(
                "raspi/local-intc: the state has bits or cores the controller lacks".into(),
            ));
        }
        for (core, saved) in self.cores.iter_mut().zip(&saved.cores) {
            core.timer_control = saved.timer_control;
            core.mailbox_control = saved.mailbox_control;
            core.mailboxes = saved.mailboxes;
            core.timers = saved.timers;
        }
        self.gpu_route = saved.gpu_route;
        self.gpu_irq = saved.gpu_irq;
        self.gpu_fiq = saved.gpu_fiq;
        self.timer_route = saved.timer_route;
        self.timer_control = saved.timer_control;
        self.timer_flag = saved.timer_flag;
        self.timer_start_ns = saved.timer_start_ns;
        // Drive each core's lines, whatever they were before the restore.
        for n in 0..CORES {
            let (irq, fiq) = self.sources(n);
            let (irq, fiq) = (irq != 0, fiq != 0);
            self.cores[n].irq = irq;
            self.cores[n].fiq = fiq;
            if let Some(lines) = self.lines.get(n) {
                lines.irq.set_level(irq);
                lines.fiq.set_level(fiq);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    #[derive(Default)]
    struct TestClock(AtomicU64);
    impl Clock for TestClock {
        fn now_ns(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    #[derive(Default)]
    struct Level(AtomicBool);
    impl IrqLine for Level {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    struct Bench {
        clock: Arc<TestClock>,
        controller: Arc<Mutex<LocalController>>,
        irq: Vec<Arc<Level>>,
        fiq: Vec<Arc<Level>>,
    }

    impl Bench {
        fn new() -> Self {
            let clock = Arc::new(TestClock::default());
            let irq: Vec<Arc<Level>> = (0..CORES).map(|_| Default::default()).collect();
            let fiq: Vec<Arc<Level>> = (0..CORES).map(|_| Default::default()).collect();
            let lines = (0..CORES)
                .map(|n| CoreLines {
                    irq: irq[n].clone(),
                    fiq: fiq[n].clone(),
                })
                .collect();
            Self {
                controller: Arc::new(Mutex::new(LocalController::new(clock.clone(), lines))),
                clock,
                irq,
                fiq,
            }
        }

        fn read(&self, offset: u64) -> u32 {
            let mut data = [0; 4];
            self.controller.lock().read(offset, &mut data);
            u32::from_le_bytes(data)
        }

        fn write(&self, offset: u64, value: u32) {
            self.controller.lock().write(offset, &value.to_le_bytes());
        }

        fn levels(&self) -> (Vec<bool>, Vec<bool>) {
            let get = |lines: &Vec<Arc<Level>>| {
                lines.iter().map(|l| l.0.load(Ordering::SeqCst)).collect()
            };
            (get(&self.irq), get(&self.fiq))
        }
    }

    #[test]
    fn a_timer_line_interrupts_its_core_when_enabled_and_its_fiq_wins() {
        let bench = Bench::new();
        let line = LocalController::timer_line(&bench.controller, 1, Timer::Virtual);
        line.set_level(true);
        assert_eq!(bench.read(IRQ_SOURCE + 4), 0);
        bench.write(TIMER_CONTROL + 4, 1 << 3);
        assert_eq!(bench.read(IRQ_SOURCE + 4), 1 << 3);
        assert_eq!(bench.levels().0, [false, true, false, false]);
        bench.write(TIMER_CONTROL + 4, 0x88);
        assert_eq!(bench.read(IRQ_SOURCE + 4), 0);
        assert_eq!(bench.read(FIQ_SOURCE + 4), 1 << 3);
        assert_eq!(
            bench.levels(),
            (vec![false; 4], vec![false, true, false, false])
        );
        line.set_level(false);
        assert_eq!(bench.levels(), (vec![false; 4], vec![false; 4]));
    }

    #[test]
    fn a_mailbox_is_set_by_bits_and_cleared_by_bits_and_carries_the_ipi() {
        let bench = Bench::new();
        bench.write(MAILBOX_CONTROL + 8, 1);
        bench.write(MAILBOX_SET + 0x20, 1 << 4);
        bench.write(MAILBOX_SET + 0x20, 1);
        assert_eq!(bench.read(MAILBOX_CLEAR + 0x20), 0x11);
        assert_eq!(bench.read(MAILBOX_SET + 0x20), 0);
        assert_eq!(bench.read(IRQ_SOURCE + 8), 1 << 4);
        assert_eq!(bench.levels().0, [false, false, true, false]);
        bench.write(MAILBOX_CLEAR + 0x20, 0x10);
        assert!(bench.levels().0[2]);
        bench.write(MAILBOX_CLEAR + 0x20, 1);
        assert_eq!(bench.levels().0, [false; 4]);
    }

    #[test]
    fn the_gpu_lines_follow_their_routes() {
        let bench = Bench::new();
        LocalController::gpu_irq_line(&bench.controller).set_level(true);
        LocalController::gpu_fiq_line(&bench.controller).set_level(true);
        assert_eq!(
            bench.levels(),
            (
                vec![true, false, false, false],
                vec![true, false, false, false]
            )
        );
        bench.write(GPU_ROUTE, 0xfe);
        assert_eq!(bench.read(GPU_ROUTE), 0xe);
        assert_eq!(bench.read(IRQ_SOURCE + 8), GPU_BIT);
        assert_eq!(bench.read(FIQ_SOURCE + 12), GPU_BIT);
        assert_eq!(
            bench.levels(),
            (
                vec![false, false, true, false],
                vec![false, false, false, true]
            )
        );
    }

    #[test]
    fn the_local_timer_counts_down_at_38_4_mhz_and_repeats() {
        let bench = Bench::new();
        bench.write(LOCAL_TIMER_ROUTE, 5);
        bench.write(
            LOCAL_TIMER_CONTROL,
            TIMER_ENABLE | INTERRUPT_ENABLE | 38_400,
        );
        bench.clock.0.store(999_000, Ordering::SeqCst);
        assert_eq!(bench.read(LOCAL_TIMER_CONTROL) & FLAG, 0);
        bench.clock.0.store(1_000_000, Ordering::SeqCst);
        bench.controller.lock().tick();
        assert_eq!(
            bench.levels(),
            (vec![false; 4], vec![false, true, false, false])
        );
        assert_eq!(bench.read(FIQ_SOURCE + 4), LOCAL_TIMER_BIT);
        bench.write(LOCAL_TIMER_FLAGS, CLEAR_FLAG);
        assert_eq!(bench.levels().1, [false; 4]);
        // The next count started when the last ended.
        bench.clock.0.store(1_999_000, Ordering::SeqCst);
        bench.controller.lock().tick();
        assert_eq!(bench.levels().1, [false; 4]);
        bench.clock.0.store(2_000_000, Ordering::SeqCst);
        bench.controller.lock().tick();
        assert_eq!(bench.levels().1, [false, true, false, false]);
        // Disabled, it keeps no flag and stops.
        bench.write(LOCAL_TIMER_CONTROL, 0);
        bench.clock.0.store(9_000_000, Ordering::SeqCst);
        assert_eq!(bench.read(LOCAL_TIMER_CONTROL), 0);
        assert_eq!(bench.levels().1, [false; 4]);
    }

    #[test]
    fn a_narrow_access_reads_zero_and_writes_nothing() {
        let bench = Bench::new();
        bench.controller.lock().write(GPU_ROUTE, &[3]);
        assert_eq!(bench.read(GPU_ROUTE), 0);
        bench.write(GPU_ROUTE, 3);
        let mut byte = [0xff];
        bench.controller.lock().read(GPU_ROUTE, &mut byte);
        assert_eq!(byte, [0]);
    }
}
