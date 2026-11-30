//! The QEMU qtest oracle for the peripherals of the Pi 4B (phase raspi
//! RO1; `docs/hwref/raspi4b-devices-oracle.json`, recorded by
//! `scripts/raspi-devices-oracle.py` from QEMU 11.1.3's `raspi4b`): the
//! system timer, the mailbox with its property channel and its framebuffer
//! tags (RC4), the power manager,
//! the aux block with the mini UART, the GPIO block and the clock manager.
//! The test replays each recorded access on our models and compares every
//! read, of a register or of the guest RAM that holds a property buffer,
//! and every byte that the mini UART sent.
//!
//! The recording has no interrupt levels: QEMU reported no edge on the
//! intercepted inputs of its GIC for these devices, so the lines are
//! compared by the unit tests of each device and by the boots of the
//! machine instead.
//!
//! What may differ is in `ALLOWED`, each with its reason.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use super::aux::Aux;
use super::framebuffer::Framebuffer;
use super::mailbox::Mailbox;
use super::pm::PowerManager;
use super::property::{self, BoardInfo, Property};
use super::regfile::{self, Kind, RegisterFile};
use super::systimer::SystemTimer;
use crate::pl031::Clock;
use crate::qtest_oracle::Comparison;
use crate::serial::SerialOut;
use crate::{BusDevice, GuestMemory, IrqLine};

const ORACLE: &str = include_str!("../../../../docs/hwref/raspi4b-devices-oracle.json");

const SYSTIMER: u64 = 0xfe00_3000;
const MAILBOX: u64 = 0xfe00_b880;
const PM: u64 = 0xfe10_0000;
const CPRMAN: u64 = 0xfe10_1000;
const GPIO: u64 = 0xfe20_0000;
const AUX: u64 = 0xfe21_5000;
const RAM: u64 = 0x0100_0000;
const RAM_SIZE: u64 = 0x1_0000;

/// The reads where our answer is not QEMU's: the run, the note of the
/// section, the address, and why.
const ALLOWED: &[(&str, &str, u64, &str)] = &[
    (
        "mailbox",
        "tag 0x00000001",
        RAM + 0x14,
        "the firmware revision is the date of the firmware whose tree the \
         machine reads (RM1), QEMU's a fixed number",
    ),
    (
        "mailbox",
        "tag 0x00020001",
        RAM + 0x10,
        "QEMU answers the power state of a device with a length of 0; the \
         firmware gives the device and its state (RD1)",
    ),
    (
        "mailbox",
        "tag 0x00020001",
        RAM + 0x18,
        "QEMU keeps no power state; the firmware reads back what was set (RD1)",
    ),
    (
        "mailbox",
        "tag 0x00030002",
        RAM + 0x18,
        "the clock rates of a Pi 4B (UART 48 MHz, ARM 1.5 GHz, core 500 MHz); \
         QEMU answers the rates of its older boards",
    ),
    (
        "mailbox",
        "tag 0x00030004",
        RAM + 0x18,
        "the top rate of the ARM clock of a Pi 4B, 1.5 GHz; QEMU 700 MHz",
    ),
    (
        "mailbox",
        "tag 0x00030007",
        RAM + 0x18,
        "the bottom rate of the ARM clock of a Pi 4B, 600 MHz; QEMU 700 MHz",
    ),
    (
        "mailbox",
        "tag 0x00030006",
        RAM + 0x18,
        "a board at rest reads 45 degrees; QEMU 25",
    ),
    (
        "mailbox",
        "tag 0x0003000a",
        RAM + 0x18,
        "the limit of a Pi 4B is 85 degrees; QEMU 99",
    ),
    (
        "framebuffer",
        "the first mode, tag 0x00040003",
        RAM + 0x14,
        "the first mode is 1024 x 768 (RD7); QEMU's 640 x 480",
    ),
    (
        "framebuffer",
        "the first mode, tag 0x00040003",
        RAM + 0x18,
        "the first mode is 1024 x 768 (RD7); QEMU's 640 x 480",
    ),
    (
        "framebuffer",
        "the first mode, tag 0x00040004",
        RAM + 0x14,
        "the first mode is 1024 x 768 (RD7); QEMU's 640 x 480",
    ),
    (
        "framebuffer",
        "the first mode, tag 0x00040004",
        RAM + 0x18,
        "the first mode is 1024 x 768 (RD7); QEMU's 640 x 480",
    ),
    (
        "framebuffer",
        "the allocation",
        RAM + 0x14,
        "the buffer is at the start of gpu_mem with the uncached bus alias \
         (0xfc00_0000); QEMU's 1 MiB into its VideoCore memory with no alias",
    ),
    (
        "framebuffer",
        "several tags in one buffer, as bcm2708_fb sends its mode",
        RAM + 0x60,
        "the buffer is at the start of gpu_mem with the uncached bus alias \
         (0xfc00_0000); QEMU's 1 MiB into its VideoCore memory with no alias",
    ),
    (
        "mailbox",
        "tag 0x00060001",
        RAM + 0x14,
        "the DMA channels of the board's tree (`brcm,dma-channel-mask` \
         0x7f5); QEMU 0x3c",
    ),
];

#[derive(Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Quiet;

impl IrqLine for Quiet {
    fn set_level(&self, _high: bool) {}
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

/// The devices at their addresses on `raspi4b`, with QEMU's 2 GiB.
struct Machine {
    clock: Arc<TestClock>,
    memory: GuestMemory,
    output: Output,
    systimer: SystemTimer,
    mailbox: Mailbox,
    pm: PowerManager,
    aux: Aux,
    gpio: RegisterFile,
    cprman: RegisterFile,
    backlog: VecDeque<u8>,
}

impl Machine {
    fn new() -> Self {
        let clock = Arc::new(TestClock::default());
        let quiet = || -> Arc<dyn IrqLine> { Arc::new(Quiet) };
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_SIZE as usize)]).unwrap();
        let output = Output::default();
        let board = BoardInfo {
            firmware_revision: 1_795_632_315,
            revision: property::revision_code(2048, 3, 0x11, 5),
            serial: 1,
            mac: [0; 6],
            arm_memory: (0, 0x3c00_0000),
            vc_memory: (0x3c00_0000, 0x0400_0000),
            cmdline: String::new(),
            clocks: property::PI4B_CLOCKS,
            dma_channels: 0x7f5,
            expander_outputs: property::PI4B_EXPANDER,
            power_off_pin: None,
            rtc: false,
        };
        Self {
            systimer: SystemTimer::new(clock.clone(), std::array::from_fn(|_| quiet())),
            mailbox: Mailbox::new(
                memory.clone(),
                0x3fff_ffff,
                quiet(),
                Property::with_framebuffer(
                    board,
                    Arc::new(Mutex::new(Framebuffer::new(
                        memory.clone(),
                        0x3fff_ffff,
                        0xc000_0000,
                        (0x3c00_0000, 0x0400_0000),
                        super::framebuffer::DEFAULT_SIZE,
                    ))),
                ),
            ),
            pm: PowerManager::new(clock.clone()),
            aux: Aux::new(SerialOut::new(Box::new(output.clone())), quiet()),
            gpio: RegisterFile::new(Kind::Gpio, 0x100, regfile::GPIO_RESET),
            cprman: RegisterFile::new(Kind::Cprman, 0x2000, regfile::CPRMAN_RESET),
            clock,
            memory,
            output,
            backlog: VecDeque::new(),
        }
    }

    fn device(&mut self, address: u64) -> Option<(&mut dyn BusDevice, u64)> {
        let at = |base: u64, size: u64| (base..base + size).contains(&address);
        Some(if at(SYSTIMER, super::systimer::SIZE) {
            (&mut self.systimer, address - SYSTIMER)
        } else if at(MAILBOX, super::mailbox::SIZE) {
            (&mut self.mailbox, address - MAILBOX)
        } else if at(PM, super::pm::SIZE) {
            (&mut self.pm, address - PM)
        } else if at(CPRMAN, 0x2000) {
            (&mut self.cprman, address - CPRMAN)
        } else if at(GPIO, 0x100) {
            (&mut self.gpio, address - GPIO)
        } else if at(AUX, super::aux::SIZE) {
            (&mut self.aux, address - AUX)
        } else {
            return None;
        })
    }

    fn read(&mut self, address: u64, width: usize) -> u64 {
        let mut data = [0; 8];
        if (RAM..RAM + RAM_SIZE).contains(&address) {
            self.memory
                .read_slice(&mut data[..width], GuestAddress(address))
                .unwrap();
        } else if let Some((device, offset)) = self.device(address) {
            device.read(offset, &mut data[..width]);
        }
        u64::from_le_bytes(data)
    }

    fn write(&mut self, address: u64, width: usize, value: u64) {
        if let Some((device, offset)) = self.device(address) {
            device.write(offset, &value.to_le_bytes()[..width]);
        }
    }

    fn deliver(&mut self) {
        while let Some(&byte) = self.backlog.front() {
            if self.aux.receive(&[byte]) == 0 {
                break;
            }
            self.backlog.pop_front();
        }
    }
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
    let mut machine = Machine::new();
    let mut compare = Comparison::new(configuration);
    let mut section = String::new();
    for step in run["steps"].as_array().unwrap() {
        let number = |key: &str| step[key].as_u64().unwrap();
        match step["op"].as_str().unwrap() {
            "note" => {
                section = step["text"].as_str().unwrap().to_string();
                compare.section(&section);
            }
            "read" => {
                let address = number("address");
                let value = machine.read(address, number("width") as usize);
                let allowed = ALLOWED.iter().any(|(run, note, at, _)| {
                    *run == configuration && *note == section && *at == address
                });
                if !allowed {
                    compare.check(&format!("read {address:#x}"), value, number("value"));
                }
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
            "ram" => {
                for (index, word) in step["words"].as_array().unwrap().iter().enumerate() {
                    let word = word.as_u64().unwrap() as u32;
                    machine
                        .memory
                        .write_slice(
                            &word.to_le_bytes(),
                            GuestAddress(number("address") + 4 * index as u64),
                        )
                        .unwrap();
                }
            }
            "step" => {
                machine.clock.0.fetch_add(number("ns"), Ordering::SeqCst);
                machine.systimer.tick();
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
            other => panic!("unknown oracle op {other}"),
        }
    }
    compare.finish()
}

#[test]
fn the_system_timer_answers_as_qemu() {
    assert!(replay("systimer") > 30);
}

#[test]
fn the_mailbox_and_its_tags_answer_as_qemu() {
    assert!(replay("mailbox") > 200);
}

#[test]
fn the_framebuffer_tags_answer_as_qemu() {
    assert!(replay("framebuffer") > 300);
}

#[test]
fn the_power_manager_answers_as_qemu() {
    assert!(replay("pm") > 10);
}

#[test]
fn the_mini_uart_answers_as_qemu() {
    assert!(replay("aux") > 40);
}

#[test]
fn the_gpio_block_answers_as_qemu() {
    assert!(replay("gpio") > 50);
}

#[test]
fn the_clock_manager_answers_as_qemu() {
    assert!(replay("cprman") > 2000);
}

#[test]
fn every_allowed_difference_has_a_reason_and_a_recorded_read() {
    for (run, note, address, why) in ALLOWED {
        assert!(!why.is_empty());
        // The allowed read is in the recording.
        let oracle: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
        let steps = oracle["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|candidate| candidate["configuration"] == *run)
            .unwrap()["steps"]
            .as_array()
            .unwrap()
            .clone();
        let mut section = "";
        let found = steps.iter().any(|step| {
            if step["op"] == "note" {
                section = step["text"].as_str().unwrap();
            }
            section == *note && step["op"] == "read" && step["address"] == *address
        });
        assert!(found, "{run} / {note} / {address:#x}");
    }
}
