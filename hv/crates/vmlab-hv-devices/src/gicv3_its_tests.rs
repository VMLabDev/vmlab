//! The ITS as a guest drives it: its registers, each command, the tables
//! flat and two-level, the messages of a PCI function, and its snapshot.

use std::sync::Arc;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use super::*;
use crate::IrqLine;
use crate::gic::CpuLines;
use crate::gicv3::{Distributor, Redistributors, icc};

const CPUS: usize = 4;
const MEMORY: u64 = 0x100_0000;
/// Where the guest of these tests keeps its tables.
const QUEUE: u64 = 0x1_0000;
const DEVICES: u64 = 0x2_0000;
const COLLECTIONS: u64 = 0x4_0000;
const ITT: u64 = 0x5_0000;
const PROPERTIES: u64 = 0x10_0000;
/// The pending table of CPU `n` is 64 KiB from this.
const PENDING: u64 = 0x20_0000;

/// The IRQ line of each CPU.
#[derive(Default)]
struct Levels(Mutex<[bool; CPUS]>);

struct Line(Arc<Levels>, usize);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.0.lock()[self.1] = high;
    }
}

struct Nothing;

impl IrqLine for Nothing {
    fn set_level(&self, _: bool) {}
}

struct Guest {
    gic: Arc<Mutex<Gicv3>>,
    its: Its,
    memory: GuestMemory,
    levels: Arc<Levels>,
    /// The next free slot of the command queue.
    writer: u64,
}

impl Guest {
    /// A controller of four CPUs with an ITS whose tables are set up and
    /// enabled, each CPU with its LPIs on and group 1 open.
    fn new(indirect: bool) -> Self {
        let levels = Arc::new(Levels::default());
        let lines = (0..CPUS)
            .map(|cpu| CpuLines {
                irq: Arc::new(Line(levels.clone(), cpu)),
                fiq: Arc::new(Nothing),
            })
            .collect();
        let gic = Gicv3::new("gicv3", lines, 64);
        let memory = GuestMemory::from_ranges(&[(GuestAddress(0), MEMORY as usize)]).unwrap();
        let its = Its::new("its", gic.clone(), memory.clone());
        let mut guest = Self {
            gic,
            its,
            memory,
            levels,
            writer: 0,
        };
        // The LPI configuration: every LPI enabled at priority 0xa0, and
        // 16 ID bits.
        guest.fill(PROPERTIES, 0x1_0000 - 0x2000, 0xa1);
        for cpu in 0..CPUS {
            let redistributor = cpu as u64 * 0x2_0000;
            guest.redistributor(redistributor + 0x70, PROPERTIES | 15);
            guest.redistributor(
                redistributor + 0x78,
                (PENDING + cpu as u64 * 0x1_0000) | (1 << 62),
            );
            guest.redistributor(redistributor, 1);
            let mut gic = guest.gic.lock();
            gic.system_register(cpu, 1, icc::PMR, Some(0xf0));
            gic.system_register(cpu, 1, icc::IGRPEN1, Some(1));
        }
        Distributor(guest.gic.clone()).write(0, &2u32.to_le_bytes());
        // The device table: flat, one 4 KiB page (512 devices), or
        // two-level with the page of devices 0 to 511 at its first entry.
        if indirect {
            guest
                .memory
                .write_obj(1u64 << 63 | 0x3_0000, GuestAddress(DEVICES))
                .unwrap();
            guest.register(0x100, 1 << 63 | 1 << 62 | DEVICES);
        } else {
            guest.register(0x100, 1 << 63 | DEVICES);
        }
        guest.register(0x108, 1 << 63 | COLLECTIONS);
        guest.register(0x80, 1 << 63 | QUEUE);
        guest.register(0x88, 0);
        guest.its.write(0, &1u32.to_le_bytes());
        guest
    }

    fn fill(&self, at: u64, bytes: u64, value: u8) {
        self.memory
            .write_slice(&vec![value; bytes as usize], GuestAddress(at))
            .unwrap();
    }

    fn redistributor(&self, offset: u64, value: u64) {
        Redistributors(self.gic.clone()).write(offset, &value.to_le_bytes());
    }

    fn register(&mut self, offset: u64, value: u64) {
        self.its.write(offset, &value.to_le_bytes());
    }

    fn read(&mut self, offset: u64) -> u64 {
        let mut data = [0; 8];
        self.its.read(offset, &mut data);
        u64::from_le_bytes(data)
    }

    /// Queue one command and run the queue.
    fn command(&mut self, words: [u64; 4]) {
        for (index, word) in words.iter().enumerate() {
            self.memory
                .write_obj(*word, GuestAddress(QUEUE + self.writer + index as u64 * 8))
                .unwrap();
        }
        self.writer = (self.writer + 32) % 0x1000;
        let writer = self.writer;
        self.register(0x88, writer);
    }

    fn mapd(&mut self, device: u32, itt: u64, valid: bool) {
        self.command([
            0x08 | u64::from(device) << 32,
            7,
            u64::from(valid) << 63 | itt,
            0,
        ]);
    }

    fn mapc(&mut self, collection: u16, cpu: usize) {
        self.command([
            0x09,
            0,
            1 << 63 | (cpu as u64) << 16 | u64::from(collection),
            0,
        ]);
    }

    fn mapti(&mut self, device: u32, event: u32, intid: u32, collection: u16) {
        self.command([
            0x0a | u64::from(device) << 32,
            u64::from(event) | u64::from(intid) << 32,
            u64::from(collection),
            0,
        ]);
    }

    fn device_command(&mut self, code: u64, device: u32, event: u32, word2: u64) {
        self.command([code | u64::from(device) << 32, u64::from(event), word2, 0]);
    }

    fn irq(&self, cpu: usize) -> bool {
        self.levels.0.lock()[cpu]
    }

    fn acknowledge(&self, cpu: usize) -> u64 {
        let mut gic = self.gic.lock();
        let intid = gic.system_register(cpu, 1, icc::IAR1, None).unwrap();
        if intid != 1023 {
            gic.system_register(cpu, 1, icc::EOIR1, Some(intid));
        }
        intid
    }

    /// Device 2 event 20 is LPI 8195 on collection 3 of CPU 3, as the
    /// `its-trigger` test of kvm-unit-tests maps it.
    fn map_one(&mut self) {
        self.mapd(2, ITT, true);
        self.mapc(3, 3);
        self.mapti(2, 20, 8195, 3);
    }
}

#[test]
fn the_registers_reset_as_qemus() {
    let mut guest = Guest::new(false);
    guest.its.reset().unwrap();
    assert_eq!(guest.read(0) as u32, 0x8000_0000);
    assert_eq!(guest.read(0) >> 32, 0x43b, "IIDR");
    assert_eq!(guest.read(0x8), 0x1f_0001_efb1);
    assert_eq!(guest.read(0x100), 0x0107_0000_0000_0200);
    assert_eq!(guest.read(0x108), 0x0407_0000_0000_0200);
    assert_eq!(guest.read(0x110), 0);
    let mut id = [0; 4];
    guest.its.read(0xffe8, &mut id);
    assert_eq!(id[0], 0x3b, "PIDR2 says GICv3");
    // The writable bits of a BASER are QEMU's.
    guest.register(0x100, u64::MAX);
    assert_eq!(guest.read(0x100), 0xf9e7_ffff_ffff_ffff);
    guest.register(0x110, u64::MAX);
    assert_eq!(guest.read(0x110), 0);
}

#[test]
fn an_int_reaches_the_cpu_of_its_collection_once() {
    let mut guest = Guest::new(false);
    guest.map_one();
    guest.device_command(0x03, 2, 20, 0);
    assert!(guest.irq(3));
    assert!(!guest.irq(0));
    assert_eq!(guest.acknowledge(3), 8195);
    assert!(!guest.irq(3));
    assert_eq!(guest.acknowledge(3), 1023);
    // The running priority dropped with the end of interrupt.
    assert_eq!(
        guest.gic.lock().system_register(3, 1, icc::RPR, None),
        Some(0xff)
    );
}

#[test]
fn a_message_of_a_function_is_translated_by_its_device_id() {
    let mut guest = Guest::new(false);
    guest.map_one();
    let sink = guest.its.sink(0x0809_0040, 2);
    sink.signal(MsiMessage {
        address: 0x0809_0040,
        data: 20,
    });
    assert!(guest.gic.lock().lpi_pending(3, 8195));
    assert_eq!(guest.acknowledge(3), 8195);
    // Another address, another event or another device reach nothing.
    sink.signal(MsiMessage {
        address: 0x0802_0040,
        data: 20,
    });
    sink.signal(MsiMessage {
        address: 0x0809_0040,
        data: 21,
    });
    guest.its.sink(0x0809_0040, 3).signal(MsiMessage {
        address: 0x0809_0040,
        data: 20,
    });
    assert!(!guest.irq(3));
    // A CPU's write to GITS_TRANSLATER is of DeviceID 0.
    guest.mapd(0, ITT + 0x1000, true);
    guest.mapti(0, 1, 8200, 3);
    guest.its.write(TRANSLATER, &1u32.to_le_bytes());
    assert_eq!(guest.acknowledge(3), 8200);
}

#[test]
fn a_disabled_lpi_stays_pending_until_its_configuration_enables_it() {
    let mut guest = Guest::new(false);
    guest.map_one();
    guest.fill(PROPERTIES + 3, 1, 0xa0);
    guest.device_command(0x0c, 2, 20, 0); // INV
    guest.device_command(0x03, 2, 20, 0);
    assert!(!guest.irq(3));
    assert!(guest.gic.lock().lpi_pending(3, 8195));
    guest.fill(PROPERTIES + 3, 1, 0xa1);
    guest.command([0x0d, 0, 3, 0]); // INVALL of collection 3
    assert_eq!(guest.acknowledge(3), 8195);
}

#[test]
fn the_priority_of_an_lpi_orders_it_against_an_spi() {
    let mut guest = Guest::new(false);
    guest.map_one();
    // SPI 40 at priority 0x80 to CPU 3, pending: it beats the LPI at 0xa0.
    {
        let mut distributor = Distributor(guest.gic.clone());
        distributor.write(0x0084, &(1u32 << 8).to_le_bytes()); // group 1
        distributor.write(0x0104, &(1u32 << 8).to_le_bytes()); // enable
        distributor.write(0x0428, &0x80u32.to_le_bytes());
        distributor.write(0x6000 + 40 * 8, &3u64.to_le_bytes());
        distributor.write(0x0204, &(1u32 << 8).to_le_bytes()); // pending
    }
    guest.device_command(0x03, 2, 20, 0);
    assert_eq!(guest.acknowledge(3), 40);
    assert_eq!(guest.acknowledge(3), 8195);
}

#[test]
fn clear_discard_and_an_unmapped_device_take_the_interrupt() {
    let mut guest = Guest::new(false);
    guest.map_one();
    guest.fill(PROPERTIES + 3, 1, 0xa0);
    guest.device_command(0x03, 2, 20, 0);
    guest.device_command(0x04, 2, 20, 0); // CLEAR
    assert!(!guest.gic.lock().lpi_pending(3, 8195));
    guest.device_command(0x03, 2, 20, 0);
    guest.device_command(0x0f, 2, 20, 0); // DISCARD
    assert!(!guest.gic.lock().lpi_pending(3, 8195));
    guest.fill(PROPERTIES + 3, 1, 0xa1);
    guest.device_command(0x03, 2, 20, 0);
    assert!(!guest.irq(3), "a discarded event has no translation");
    guest.mapti(2, 20, 8195, 3);
    guest.mapd(2, ITT, false);
    guest.device_command(0x03, 2, 20, 0);
    assert!(!guest.irq(3), "no LPI after the device is unmapped");
}

#[test]
fn movi_and_movall_move_the_pending_lpi() {
    let mut guest = Guest::new(false);
    guest.map_one();
    guest.mapc(1, 1);
    guest.fill(PROPERTIES + 3, 1, 0xa0);
    guest.device_command(0x03, 2, 20, 0);
    guest.device_command(0x01, 2, 20, 1); // MOVI to collection 1
    assert!(guest.gic.lock().lpi_pending(1, 8195));
    assert!(!guest.gic.lock().lpi_pending(3, 8195));
    // MOVALL from CPU 1 to CPU 2.
    guest.command([0x0e, 0, 1 << 16, 2 << 16]);
    assert!(guest.gic.lock().lpi_pending(2, 8195));
    guest.fill(PROPERTIES + 3, 1, 0xa1);
    guest.gic.lock().invalidate(2);
    assert_eq!(guest.acknowledge(2), 8195);
    // The translation names collection 1 now.
    guest.device_command(0x03, 2, 20, 0);
    assert_eq!(guest.acknowledge(1), 8195);
}

#[test]
fn a_two_level_device_table_translates_as_a_flat_one() {
    let mut guest = Guest::new(true);
    guest.map_one();
    guest.device_command(0x03, 2, 20, 0);
    assert_eq!(guest.acknowledge(3), 8195);
    // A device whose level 1 entry is not valid maps nothing.
    guest.mapd(600, ITT, true);
    guest.mapti(600, 1, 8300, 3);
    guest.device_command(0x03, 600, 1, 0);
    assert!(!guest.irq(3));
}

#[test]
fn commands_wait_while_the_its_is_disabled() {
    let mut guest = Guest::new(false);
    guest.its.write(0, &0u32.to_le_bytes());
    guest.map_one();
    guest.device_command(0x03, 2, 20, 0);
    assert_eq!(guest.read(0x90), 0, "nothing was read");
    guest.its.write(0, &1u32.to_le_bytes());
    assert_eq!(guest.read(0x90), 4 * 32);
    assert_eq!(guest.acknowledge(3), 8195);
}

#[test]
fn the_pending_table_is_read_when_lpis_turn_on_and_written_when_they_turn_off() {
    let mut guest = Guest::new(false);
    guest.map_one();
    guest.fill(PROPERTIES + 3, 1, 0xa0);
    guest.device_command(0x03, 2, 20, 0);
    let redistributor = 3 * 0x2_0000;
    guest.redistributor(redistributor, 0);
    let table = PENDING + 3 * 0x1_0000;
    let byte: u8 = guest
        .memory
        .read_obj(GuestAddress(table + 8195 / 8))
        .unwrap();
    assert_eq!(byte, 1 << (8195 % 8));
    assert!(!guest.gic.lock().lpi_pending(3, 8195));
    // Without PTZ the table is read back.
    guest.redistributor(redistributor + 0x78, table);
    guest.redistributor(redistributor, 1);
    assert!(guest.gic.lock().lpi_pending(3, 8195));
}

#[test]
fn the_its_and_the_pending_lpis_survive_a_snapshot() {
    let mut guest = Guest::new(false);
    guest.map_one();
    guest.fill(PROPERTIES + 3, 1, 0xa0);
    guest.device_command(0x03, 2, 20, 0);
    let its = guest.its.save_state().unwrap();
    let gic = guest.gic.lock().save_state().unwrap();
    guest.its.reset().unwrap();
    guest.gic.lock().reset().unwrap();
    assert!(!guest.gic.lock().lpi_pending(3, 8195));
    guest.its.restore_state(&its).unwrap();
    guest.gic.lock().restore_state(&gic).unwrap();
    assert!(guest.gic.lock().lpi_pending(3, 8195));
    assert_eq!(guest.read(0x88), guest.writer);
    guest.fill(PROPERTIES + 3, 1, 0xa1);
    guest.gic.lock().invalidate(3);
    assert_eq!(guest.acknowledge(3), 8195);
    // Another magic, and a BASER of another type, are refused.
    assert!(guest.its.restore_state(b"GIC3\x01{}").is_err());
    let bad = String::from_utf8(its[5..].to_vec())
        .unwrap()
        .replacen("\"baser\":[", "\"baser\":[1,", 1)
        .replacen(",0]", "]", 1);
    let mut bytes = b"GITS\x01".to_vec();
    bytes.extend(bad.as_bytes());
    assert!(guest.its.restore_state(&bytes).is_err());
}

#[test]
fn a_translation_to_an_unmapped_collection_survives_a_snapshot() {
    let mut guest = Guest::new(false);
    guest.mapd(2, ITT, true);
    guest.mapti(2, 20, 8195, 3);
    let state = guest.its.save_state().unwrap();

    // The device and translation tables are in the restored guest RAM.
    guest.its = Its::new("its", guest.gic.clone(), guest.memory.clone());
    guest.its.restore_state(&state).unwrap();
    guest.device_command(0x03, 2, 20, 0);
    assert_eq!(guest.acknowledge(3), 1023);

    guest.mapc(3, 3);
    guest.device_command(0x03, 2, 20, 0);
    assert_eq!(guest.acknowledge(3), 8195);
}

/// The events of device 2 that the threads of the lock tests use: event `e`
/// is LPI 8192 + `e` on collection `e % 4`, of CPU `e % 4`.
const EVENTS: u32 = 16;
/// The rounds of each thread of the lock tests. A deadlock shows as a
/// thread that never ends, and an inversion of the order as a panic of the
/// check of `lock_order.rs`, which needs no deadlock to happen.
const ROUNDS: u32 = 2_000;

impl Guest {
    fn map_events(&mut self) {
        self.mapd(2, ITT, true);
        for cpu in 0..CPUS {
            self.mapc(cpu as u16, cpu);
        }
        for event in 0..EVENTS {
            self.mapti(2, event, LPI_BASE + event, (event % CPUS as u32) as u16);
        }
    }
}

/// DESIGN.md V4: commands of the ITS, messages of a function, writes of
/// `GITS_TRANSLATER`, SPI lines, redistributor accesses and the CPU
/// interfaces of four vCPUs, all at once. Each thread takes the locks of
/// the ITS and the controller through the paths that a machine does, and
/// each one ends: no deadlock, and no lock taken out of order.
#[test]
fn its_commands_messages_and_cpu_interfaces_run_at_once_without_deadlock() {
    let mut guest = Guest::new(false);
    guest.map_events();
    // SPI 40 to 43, of group 1 and enabled, each to its CPU.
    {
        let mut distributor = Distributor(guest.gic.clone());
        distributor.write(0x0084, &(0xfu32 << 8).to_le_bytes());
        distributor.write(0x0104, &(0xfu32 << 8).to_le_bytes());
        for spi in 0..CPUS as u64 {
            distributor.write(0x6000 + (40 + spi) * 8, &spi.to_le_bytes());
        }
    }
    let gic = guest.gic.clone();
    let its = guest.its.clone();
    std::thread::scope(|scope| {
        // The command queue: one writer, as a guest driver has.
        scope.spawn(|| {
            for round in 0..ROUNDS {
                let event = round % EVENTS;
                let collection = u64::from((round + 1) % CPUS as u32);
                // INT, MOVI, CLEAR, INV, INVALL, MOVALL and SYNC in turn.
                match round % 7 {
                    0 => guest.device_command(0x03, 2, event, 0),
                    1 => guest.device_command(0x01, 2, event, collection),
                    2 => guest.device_command(0x04, 2, event, 0),
                    3 => guest.device_command(0x0c, 2, event, 0),
                    4 => guest.command([0x0d, 0, collection, 0]),
                    5 => guest.command([0x0e, 0, collection << 16, (collection ^ 1) << 16]),
                    _ => guest.command([0x05, 0, collection << 16, 0]),
                }
            }
        });
        // A PCI function's messages.
        let sink = its.sink(0x0809_0040, 2);
        scope.spawn(move || {
            for round in 0..ROUNDS {
                sink.signal(MsiMessage {
                    address: 0x0809_0040,
                    data: round % EVENTS,
                });
            }
        });
        // Each vCPU: its CPU interface, its SPI, its redistributor and the
        // registers of the ITS.
        for cpu in 0..CPUS {
            let gic = gic.clone();
            let mut its = its.clone();
            scope.spawn(move || {
                let spi = Gicv3::spi_line(&gic, 8 + cpu);
                let mut redistributors = Redistributors(gic.clone());
                for round in 0..ROUNDS {
                    spi.set_level(round % 2 == 0);
                    {
                        let mut gic = Gicv3::lock(&gic);
                        let intid = gic.system_register(cpu, 1, icc::IAR1, None).unwrap();
                        if intid != 1023 {
                            gic.system_register(cpu, 1, icc::EOIR1, Some(intid));
                        }
                    }
                    let mut data = [0; 4];
                    redistributors.read(cpu as u64 * 0x2_0000 + 0x8, &mut data);
                    its.read(0x90, &mut data);
                    its.write(TRANSLATER, &(round % EVENTS).to_le_bytes());
                }
                spi.set_level(false);
            });
        }
    });
    // Every command was read, and the controller still works: with every
    // event cleared and each CPU drained, an INT reaches the CPU that the
    // event's collection names.
    assert_eq!(guest.read(0x90), guest.writer);
    for event in 0..EVENTS {
        guest.mapti(2, event, LPI_BASE + event, (event % CPUS as u32) as u16);
        guest.device_command(0x04, 2, event, 0);
    }
    for cpu in 0..CPUS {
        while guest.acknowledge(cpu) != 1023 {}
        assert!(!guest.irq(cpu));
    }
    guest.device_command(0x03, 2, 5, 0);
    assert_eq!(guest.acknowledge(1), LPI_BASE as u64 + 5);
}

/// The check of the order in a debug build: a thread that holds the
/// controller and reaches the ITS panics before it can deadlock.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "the lock of Its taken while this thread holds Controller")]
fn the_its_reached_under_the_controller_lock_panics() {
    let mut guest = Guest::new(false);
    let gic = guest.gic.clone();
    let _controller = Gicv3::lock(&gic);
    guest.read(0x90);
}
