//! The QEMU qtest oracle for the devices of the riscv64 `virt` machine
//! (`docs/hwref/riscv-virt-devices-oracle.json`, recorded by
//! `scripts/riscv-virt-devices-oracle.py`, phase 3b DESIGN.md O4, card C6):
//! the PLIC, the CLINT, the goldfish RTC, the SiFive test device, the 16550
//! over MMIO and the empty virtio-mmio slots. Each test replays the
//! recorded accesses of one run on our model and compares every read,
//! every interrupt level and edge, every byte of serial output, and what
//! the test device asked of the machine.
//!
//! One kind of read is not compared with its recorded value: QEMU's
//! software interrupt register of the CLINT reads the interrupt bit of the
//! hart's CPU, which the interception of the lines keeps clear, so it
//! recorded zero. The replay compares the register with the recorded level
//! of the hart's line instead, which is what the hart sees on a real boot.
//!
//! Below the replays: two PCI functions on one INTx line through the PLIC
//! (DESIGN.md R4).

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

use crate::pl031::Clock;
use crate::qtest_oracle::Comparison;
use crate::riscv::clint::{self, Clint, ClintRegisters, HartLines};
use crate::riscv::goldfish_rtc::{self, GoldfishRtc};
use crate::riscv::plic::{self, Plic, PlicRegisters};
use crate::riscv::sifive_test::{self, Action, SifiveTest};
use crate::riscv::uart::{self, Uart};
use crate::riscv::virtio_mmio::{self, EmptySlot};
use crate::serial::{Serial, SerialOut};
use crate::{BusDevice, IrqLine};

const ORACLE: &str = include_str!("../../../docs/hwref/riscv-virt-devices-oracle.json");

const TEST: u64 = 0x0010_0000;
const RTC: u64 = 0x0010_1000;
const CLINT: u64 = 0x0200_0000;
const PLIC: u64 = 0x0c00_0000;
const UART: u64 = 0x1000_0000;
const VIRTIO: u64 = 0x1000_1000;

/// The clock of the oracle: `-rtc base=2020-01-01T00:00:00,clock=vm`.
const EPOCH_NS: u64 = 1_577_836_800 * 1_000_000_000;
const UART_SOURCE: u32 = 10;
const RTC_SOURCE: u32 = 11;
/// The harts of the runs on `accel=tcg`.
const HARTS: usize = 2;

/// The levels and the edges of the lines that the oracle intercepted.
#[derive(Default)]
struct Lines {
    high: Mutex<Vec<u32>>,
    edges: Mutex<Vec<(u32, bool)>>,
}

struct Line(Arc<Lines>, u32);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        let mut levels = self.0.high.lock();
        let was = levels.contains(&self.1);
        if was == high {
            return;
        }
        if high {
            levels.push(self.1);
            levels.sort_unstable();
        } else {
            levels.retain(|line| *line != self.1);
        }
        self.0.edges.lock().push((self.1, high));
    }
}

#[derive(Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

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

/// The devices at their addresses on `virt`, with the lines that the run
/// intercepted.
struct Machine {
    lines: Arc<Lines>,
    clock: Arc<TestClock>,
    output: Output,
    plic: Arc<Mutex<Plic>>,
    plic_registers: PlicRegisters,
    clint: ClintRegisters,
    rtc: GoldfishRtc,
    test: SifiveTest,
    uart: Uart,
    slots: Vec<EmptySlot>,
    backlog: VecDeque<u8>,
}

impl Machine {
    fn new(configuration: &str) -> Self {
        let lines = Arc::new(Lines::default());
        let line = |number| -> Arc<dyn IrqLine> { Arc::new(Line(lines.clone(), number)) };
        let ignored = || -> Arc<dyn IrqLine> { Arc::new(Line(Arc::default(), 0)) };
        // QEMU's outputs of the PLIC: the S-mode line of each hart, then
        // the M-mode line of each. Its contexts: M then S of each hart.
        let plic_outputs = (0..HARTS)
            .flat_map(|hart| {
                if configuration.starts_with("plic") {
                    [line((HARTS + hart) as u32), line(hart as u32)]
                } else {
                    [ignored(), ignored()]
                }
            })
            .collect();
        let plic = Plic::new(plic_outputs);
        let clint_lines = (0..HARTS)
            .map(|hart| HartLines {
                software: if configuration == "clint-swi" {
                    line(hart as u32)
                } else {
                    ignored()
                },
                timer: if configuration == "clint-mtimer" {
                    line(hart as u32)
                } else {
                    ignored()
                },
            })
            .collect();
        let clock = Arc::new(TestClock::default());
        let output = Output::default();
        // The runs of the UART and the RTC intercepted the inputs of the
        // PLIC: their lines are compared, not the PLIC's outputs.
        let uart = Uart::new(Serial::new(
            "uart",
            SerialOut::new(Box::new(output.clone())),
            line(UART_SOURCE),
        ));
        Self {
            plic_registers: PlicRegisters(plic.clone()),
            plic,
            clint: ClintRegisters(Clint::new(clock.clone(), clint_lines)),
            rtc: GoldfishRtc::new(EPOCH_NS, clock.clone(), line(RTC_SOURCE)),
            test: SifiveTest::new(),
            uart,
            slots: (0..virtio_mmio::SLOTS).map(|_| EmptySlot).collect(),
            lines,
            clock,
            output,
            backlog: VecDeque::new(),
        }
    }

    fn device(&mut self, address: u64) -> Option<(&mut dyn BusDevice, u64)> {
        let at = |base: u64, size: u64| (base..base + size).contains(&address);
        Some(if at(TEST, sifive_test::SIZE) {
            (&mut self.test, address - TEST)
        } else if at(RTC, goldfish_rtc::SIZE) {
            (&mut self.rtc, address - RTC)
        } else if at(CLINT, clint::SIZE) {
            (&mut self.clint, address - CLINT)
        } else if at(PLIC, plic::SIZE) {
            (&mut self.plic_registers, address - PLIC)
        } else if at(UART, uart::SIZE) {
            (&mut self.uart, address - UART)
        } else {
            let offset = address.checked_sub(VIRTIO)?;
            let slot = offset / virtio_mmio::STRIDE;
            if slot >= virtio_mmio::SLOTS || offset % virtio_mmio::STRIDE >= virtio_mmio::SIZE {
                return None;
            }
            (
                &mut self.slots[slot as usize],
                offset % virtio_mmio::STRIDE,
            )
        })
    }

    fn read(&mut self, address: u64, width: usize) -> u64 {
        let mut data = [0; 8];
        // The UART's window is eight bytes: QEMU reads zero past it, and
        // an access across its end reaches the UART up to the end.
        if let Some((device, offset)) = self.device(address) {
            device.read(offset, &mut data[..width]);
        }
        u64::from_le_bytes(data)
    }

    fn write(&mut self, address: u64, width: usize, value: u64) {
        if let Some((device, offset)) = self.device(address) {
            device.write(offset, &value.to_le_bytes()[..width]);
        }
    }

    /// Give the UART what it has room for. QEMU does this from its main
    /// loop, so a byte that waited is in the FIFO at the next access.
    fn deliver(&mut self) {
        while let Some(&byte) = self.backlog.front() {
            if self.uart.input(&[byte]) == 0 {
                break;
            }
            self.backlog.pop_front();
        }
    }
}

/// The software interrupt register of hart `hart` of the CLINT.
fn msip_hart(address: u64, width: u64) -> Option<usize> {
    let offset = address.checked_sub(CLINT)?;
    (offset < 4 * HARTS as u64 && offset.is_multiple_of(4) && width >= 4)
        .then_some((offset / 4) as usize)
}

fn replay(configuration: &str) -> usize {
    let oracle: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    assert!(
        oracle.get("error").is_none(),
        "the oracle recorded an error"
    );
    let run = oracle["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["configuration"] == configuration)
        .unwrap_or_else(|| panic!("no {configuration} run"));
    let mut machine = Machine::new(configuration);
    let mut compare = Comparison::new(configuration);
    let mut high: Vec<u32> = Vec::new();
    for step in run["steps"].as_array().unwrap() {
        let number = |key: &str| step[key].as_u64().unwrap();
        let op = step["op"].as_str().unwrap();
        if op == "note" {
            compare.section(step["text"].as_str().unwrap());
            continue;
        }
        machine.deliver();
        match op {
            "read" => {
                let (address, width) = (number("address"), number("width"));
                let value = machine.read(address, width as usize);
                let mut expected = number("value");
                if configuration == "clint-swi"
                    && let Some(hart) = msip_hart(address, width)
                {
                    // QEMU recorded the CPU's bit, which the interception
                    // keeps clear: the line is what the hart would read.
                    let level = |hart: usize| u64::from(high.contains(&(hart as u32)));
                    expected = level(hart);
                    if width == 8 && hart + 1 < HARTS {
                        expected |= level(hart + 1) << 32;
                    }
                }
                compare.check(&format!("read {address:#x}"), value, expected);
            }
            "write" => {
                machine.write(number("address"), number("width") as usize, number("value"));
                let sent: String = std::mem::take(&mut *machine.output.0.lock())
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                compare.check(
                    &format!("output of the write {:#x}", number("address")),
                    sent.as_str(),
                    step["tx"].as_str().unwrap_or(""),
                );
            }
            "line" => {
                let (input, level) = (number("input") as usize, step["high"].as_bool().unwrap());
                machine.plic.lock().set_input(input, level);
            }
            "step" => {
                let ns = number("ns");
                machine.clock.0.fetch_add(ns, Ordering::SeqCst);
                machine.rtc.tick();
                machine.clint.0.tick();
                machine.uart.advance(ns);
            }
            "rx" => {
                let text = step["hex"].as_str().unwrap();
                machine.backlog.extend(
                    (0..text.len())
                        .step_by(2)
                        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()),
                );
                machine.deliver();
            }
            "events" => {
                // QEMU's events for what the test device asked; a STOP
                // follows a power-off that `-no-shutdown` keeps open.
                let asked: Vec<&str> = match machine.test.take_action() {
                    None => vec![],
                    Some(Action::PowerOff | Action::Fail(_)) => vec!["SHUTDOWN"],
                    Some(Action::Reset) => vec!["RESET"],
                };
                let recorded: Vec<&str> = step["names"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|name| name.as_str().unwrap())
                    .filter(|name| *name != "STOP")
                    .collect();
                compare.check("what the machine was asked", asked, recorded);
            }
            other => panic!("unknown oracle op {other}"),
        }
        let numbers = |key: &str| -> Vec<serde_json::Value> {
            step.get(key)
                .and_then(|value| value.as_array())
                .cloned()
                .unwrap_or_default()
        };
        high = numbers("irq")
            .iter()
            .map(|line| line.as_u64().unwrap() as u32)
            .collect();
        compare.check(
            &format!("lines high after {op}"),
            machine.lines.high.lock().clone(),
            high.clone(),
        );
        let edges: Vec<(u32, bool)> = numbers("edges")
            .iter()
            .map(|edge| (edge[0].as_u64().unwrap() as u32, edge[1].as_bool().unwrap()))
            .collect();
        compare.check(
            &format!("edges of {op}"),
            std::mem::take(&mut *machine.lines.edges.lock()),
            edges,
        );
    }
    compare.finish()
}

#[test]
fn the_uart_over_mmio_answers_as_qemu() {
    assert!(replay("uart") > 400);
}

#[test]
fn the_goldfish_rtc_answers_as_qemu() {
    assert!(replay("rtc") > 400);
}

#[test]
fn the_test_device_asks_what_qemu_does() {
    assert!(replay("test") > 60);
}

#[test]
fn the_empty_virtio_mmio_slots_answer_as_qemu() {
    assert!(replay("virtio-mmio") > 600);
}

#[test]
fn the_software_interrupts_of_the_clint_answer_as_qemu() {
    assert!(replay("clint-swi") > 120);
}

#[test]
fn the_timer_of_the_clint_answers_as_qemu() {
    assert!(replay("clint-mtimer") > 150);
}

#[test]
fn the_plic_answers_as_qemu() {
    assert!(replay("plic") > 800);
}

#[test]
fn each_context_of_the_plic_answers_as_qemu() {
    assert!(replay("plic-contexts") > 60);
}
