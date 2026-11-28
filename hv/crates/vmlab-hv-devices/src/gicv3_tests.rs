//! The GICv3 against the QEMU oracle (DESIGN.md V10) and its CPU interface
//! as the vCPUs reach it.

use std::sync::Arc;

use parking_lot::Mutex;

use super::*;
use crate::qtest_oracle::Comparison;

const ORACLE: &str = include_str!("../../../docs/hwref/virt-gicv3-oracle.json");
const GICD: u64 = 0x0800_0000;
const GICR: u64 = 0x080a_0000;
/// The first input of the private interrupts of CPU 0 in QEMU's numbering.
const PPI_BASE: usize = 256;

/// The levels that a line was given, by its number.
#[derive(Default)]
struct Levels(Mutex<Vec<u32>>);

struct Line(Arc<Levels>, u32);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        let mut levels = self.0.0.lock();
        levels.retain(|line| *line != self.1);
        if high {
            levels.push(self.1);
            levels.sort_unstable();
        }
    }
}

/// A controller of `cpus` CPUs whose output lines are numbered as QEMU's
/// `sysbus-irq` of the GICv3: IRQ of CPU `n` is `n`, FIQ is `cpus + n`.
fn controller(cpus: usize) -> (Arc<Mutex<Gicv3>>, Arc<Levels>) {
    let levels = Arc::new(Levels::default());
    let lines = (0..cpus)
        .map(|cpu| CpuLines {
            irq: Arc::new(Line(levels.clone(), cpu as u32)),
            fiq: Arc::new(Line(levels.clone(), (cpus + cpu) as u32)),
        })
        .collect();
    (Gicv3::new("gicv3", lines, 256), levels)
}

fn access(
    gic: &Arc<Mutex<Gicv3>>,
    cpus: usize,
    address: u64,
    width: usize,
    write: Option<u64>,
) -> u64 {
    let mut distributor = Distributor(gic.clone());
    let mut redistributors = Redistributors(gic.clone());
    let (device, offset): (&mut dyn BusDevice, u64) =
        if (GICD..GICD + DISTRIBUTOR_SIZE).contains(&address) {
            (&mut distributor, address - GICD)
        } else if (GICR..GICR + Redistributors::size(cpus)).contains(&address) {
            (&mut redistributors, address - GICR)
        } else {
            return 0;
        };
    let mut data = [0; 8];
    match write {
        Some(value) => device.write(offset, &value.to_le_bytes()[..width]),
        None => device.read(offset, &mut data[..width]),
    }
    u64::from_le_bytes(data)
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
    let argv: Vec<&str> = run["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|part| part.as_str().unwrap())
        .collect();
    let cpus: usize = argv[argv.iter().position(|part| *part == "-smp").unwrap() + 1]
        .parse()
        .unwrap();
    let (gic, levels) = controller(cpus);
    let mut compare = Comparison::new(configuration);
    for step in run["steps"].as_array().unwrap() {
        let number = |key: &str| step[key].as_u64().unwrap();
        let op = step["op"].as_str().unwrap();
        match op {
            "note" => {
                compare.section(step["text"].as_str().unwrap());
                continue;
            }
            "read" => {
                let value = access(
                    &gic,
                    cpus,
                    number("address"),
                    number("width") as usize,
                    None,
                );
                compare.check(
                    &format!("read {:#x}", number("address")),
                    value,
                    number("value"),
                );
            }
            "write" => {
                access(
                    &gic,
                    cpus,
                    number("address"),
                    number("width") as usize,
                    Some(number("value")),
                );
            }
            "line" => {
                let (input, high) = (number("input") as usize, step["high"].as_bool().unwrap());
                let mut gic = gic.lock();
                match input.checked_sub(PPI_BASE) {
                    Some(private) => gic.set_ppi(private / 32, private % 32, high),
                    None => gic.set_spi(input, high),
                }
            }
            other => panic!("unknown oracle op {other}"),
        }
        let high: Vec<u32> = step["irq"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_u64().unwrap() as u32)
            .collect();
        compare.check(
            &format!("lines high after {op}"),
            levels.0.lock().clone(),
            high,
        );
    }
    compare.finish()
}

#[test]
fn gicv3_answers_as_qemu() {
    assert!(replay("gicv3") > 450);
}

#[test]
fn every_redistributor_has_the_affinity_and_the_number_of_its_cpu() {
    assert!(replay("gicv3-17") > 30);
}

// ---- the CPU interface ---------------------------------------------------

fn read(gic: &Arc<Mutex<Gicv3>>, cpu: usize, encoding: u16) -> u64 {
    gic.lock().system_register(cpu, 1, encoding, None).unwrap()
}

fn write(gic: &Arc<Mutex<Gicv3>>, cpu: usize, encoding: u16, value: u64) {
    gic.lock()
        .system_register(cpu, 1, encoding, Some(value))
        .unwrap();
}

fn mmio(gic: &Arc<Mutex<Gicv3>>, address: u64, value: u32) {
    let cpus = gic.lock().cpus();
    access(gic, cpus, address, 4, Some(u64::from(value)));
}

/// What Linux does before it takes interrupts: both groups on in the
/// distributor, each redistributor awake, every CPU interface open.
fn open(gic: &Arc<Mutex<Gicv3>>) {
    let cpus = gic.lock().cpus();
    mmio(gic, GICD, 3);
    for cpu in 0..cpus {
        mmio(gic, GICR + cpu as u64 * REDISTRIBUTOR_STRIDE + 0x14, 0);
        write(gic, cpu, icc::PMR, 0xf0);
        write(gic, cpu, icc::IGRPEN0, 1);
        write(gic, cpu, icc::IGRPEN1, 1);
    }
}

fn sgi_frame(cpu: usize, offset: u64) -> u64 {
    GICR + cpu as u64 * REDISTRIBUTOR_STRIDE + SGI_FRAME + offset
}

#[test]
fn the_cpu_interface_resets_as_the_specification_and_the_model_say() {
    let (gic, _) = controller(1);
    assert_eq!(read(&gic, 0, icc::SRE), 7);
    assert_eq!(read(&gic, 0, icc::CTLR), 0x8c00);
    assert_eq!(read(&gic, 0, icc::PMR), 0);
    assert_eq!(read(&gic, 0, icc::BPR0), 2);
    assert_eq!(read(&gic, 0, icc::BPR1), 3);
    assert_eq!(read(&gic, 0, icc::RPR), 0xff);
    assert_eq!(read(&gic, 0, icc::IAR1), 1023);
    write(&gic, 0, icc::PMR, 0xff);
    assert_eq!(read(&gic, 0, icc::PMR), 0xf8);
    write(&gic, 0, icc::BPR1, 0);
    assert_eq!(read(&gic, 0, icc::BPR1), 3);
    write(&gic, 0, icc::CTLR, u64::MAX);
    assert_eq!(read(&gic, 0, icc::CTLR), 0x8c03);
    // With CBPR, BPR1 reads BPR0 + 1 and ignores a write.
    write(&gic, 0, icc::BPR0, 6);
    assert_eq!(read(&gic, 0, icc::BPR1), 7);
    write(&gic, 0, icc::BPR1, 5);
    write(&gic, 0, icc::CTLR, 0);
    assert_eq!(read(&gic, 0, icc::BPR1), 3);
    // A binary point keeps the low three bits of what a write leaves.
    write(&gic, 0, icc::BPR0, 9);
    assert_eq!(read(&gic, 0, icc::BPR0), 1);
    // Five preemption bits: one active priority register a group.
    assert_eq!(gic.lock().system_register(0, 1, icc::AP1R0 + 1, None), None);
    // EL0 has no CPU interface, and an MRS of a register that only an MSR
    // reaches is undefined.
    assert_eq!(gic.lock().system_register(0, 0, icc::PMR, None), None);
    assert_eq!(gic.lock().system_register(0, 1, icc::EOIR1, None), None);
    assert_eq!(gic.lock().system_register(0, 1, icc::IAR1, Some(0)), None);
    assert_eq!(gic.lock().system_register(0, 1, 0xc000, None), None);
}

#[test]
fn a_group_1_spi_is_taken_on_irq_and_ended() {
    let (gic, levels) = controller(2);
    open(&gic);
    // SPI 5 (INTID 37), group 1, priority 0xa0, routed to CPU 1.
    mmio(&gic, GICD + 0x84, 1 << 5);
    mmio(&gic, GICD + 0x424, 0xa0 << 8);
    mmio(&gic, GICD + 0x6000 + 37 * 8, 1);
    mmio(&gic, GICD + 0x104, 1 << 5);
    gic.lock().set_spi(5, true);
    assert_eq!(*levels.0.lock(), [1]);
    assert_eq!(read(&gic, 0, icc::HPPIR1), 1023);
    assert_eq!(read(&gic, 1, icc::HPPIR1), 37);
    assert_eq!(read(&gic, 1, icc::HPPIR0), 1023);
    assert_eq!(read(&gic, 1, icc::IAR0), 1023);
    assert_eq!(read(&gic, 1, icc::IAR1), 37);
    assert!(levels.0.lock().is_empty());
    assert_eq!(read(&gic, 1, icc::RPR), 0xa0);
    assert_eq!(read(&gic, 1, icc::AP1R0), 1 << (0xa0 >> 3));
    // A level line still high: active and pending, and it comes again
    // after the end of the interrupt.
    write(&gic, 1, icc::EOIR1, 37);
    assert_eq!(read(&gic, 1, icc::RPR), 0xff);
    assert_eq!(*levels.0.lock(), [1]);
    assert_eq!(read(&gic, 1, icc::IAR1), 37);
    gic.lock().set_spi(5, false);
    write(&gic, 1, icc::EOIR1, 37);
    assert!(levels.0.lock().is_empty());
    assert_eq!(read(&gic, 1, icc::IAR1), 1023);
}

#[test]
fn group_0_goes_to_fiq_and_the_mask_and_the_running_priority_hold_back() {
    let (gic, levels) = controller(1);
    open(&gic);
    // PPI 27, the virtual timer: group 0, priority 0x80.
    mmio(&gic, sgi_frame(0, 0x418), 0x80 << 24);
    mmio(&gic, sgi_frame(0, 0x100), 1 << 27);
    write(&gic, 0, icc::PMR, 0x80);
    gic.lock().set_ppi(0, 27, true);
    assert!(levels.0.lock().is_empty(), "the mask holds it back");
    assert_eq!(read(&gic, 0, icc::HPPIR0), 27);
    assert_eq!(read(&gic, 0, icc::IAR0), 1023);
    write(&gic, 0, icc::PMR, 0xf0);
    assert_eq!(*levels.0.lock(), [1], "group 0 is the FIQ line");
    assert_eq!(read(&gic, 0, icc::IAR0), 27);
    // An SGI of the same group priority waits for the end; a higher one
    // preempts.
    mmio(&gic, sgi_frame(0, 0x100), 1 << 1 | 1 << 2);
    mmio(&gic, sgi_frame(0, 0x400), 0x84 << 8 | 0x40 << 16);
    write(&gic, 0, icc::SGI0R, 1 << 24 | 1);
    assert!(levels.0.lock().is_empty());
    write(&gic, 0, icc::SGI0R, 2 << 24 | 1);
    assert_eq!(read(&gic, 0, icc::IAR0), 2);
    assert_eq!(read(&gic, 0, icc::RPR), 0x40);
    write(&gic, 0, icc::EOIR0, 2);
    gic.lock().set_ppi(0, 27, false);
    write(&gic, 0, icc::EOIR0, 27);
    assert_eq!(read(&gic, 0, icc::IAR0), 1);
    write(&gic, 0, icc::EOIR0, 1);
    assert_eq!(read(&gic, 0, icc::IAR0), 1023);
}

#[test]
fn eoi_mode_1_splits_the_priority_drop_from_the_deactivation() {
    let (gic, _) = controller(1);
    open(&gic);
    write(&gic, 0, icc::CTLR, 2);
    mmio(&gic, sgi_frame(0, 0x80), u32::MAX);
    mmio(&gic, sgi_frame(0, 0x100), 1 << 3);
    write(&gic, 0, icc::SGI1R, 3 << 24 | 1);
    assert_eq!(read(&gic, 0, icc::IAR1), 3);
    write(&gic, 0, icc::EOIR1, 3);
    assert_eq!(read(&gic, 0, icc::RPR), 0xff);
    let active = access(&gic, 1, sgi_frame(0, 0x300), 4, None);
    assert_eq!(active, 1 << 3);
    write(&gic, 0, icc::DIR, 3);
    assert_eq!(access(&gic, 1, sgi_frame(0, 0x300), 4, None), 0);
}

#[test]
fn an_sgi_reaches_the_cpus_that_its_affinity_and_target_list_name() {
    let (gic, levels) = controller(20);
    open(&gic);
    for cpu in 0..20 {
        mmio(&gic, sgi_frame(cpu, 0x80), u32::MAX);
        mmio(&gic, sgi_frame(cpu, 0x100), u32::MAX);
    }
    // Aff1 1, targets 0 and 3: CPUs 16 and 19.
    write(&gic, 0, icc::SGI1R, 5 << 24 | 1 << 16 | 0b1001);
    assert_eq!(*levels.0.lock(), [16, 19]);
    assert_eq!(read(&gic, 16, icc::IAR1), 5);
    assert_eq!(read(&gic, 19, icc::IAR1), 5);
    write(&gic, 16, icc::EOIR1, 5);
    write(&gic, 19, icc::EOIR1, 5);
    // Every CPU but the sender.
    write(&gic, 2, icc::SGI1R, 6 << 24 | 1 << 40);
    let expected: Vec<u32> = (0..20).filter(|cpu| *cpu != 2).collect();
    assert_eq!(*levels.0.lock(), expected);
    // A range of 16 that holds no CPU names none.
    for cpu in expected {
        assert_eq!(read(&gic, cpu as usize, icc::IAR1), 6);
        write(&gic, cpu as usize, icc::EOIR1, 6);
    }
    // The range selector is not used: bit 0 of the list is CPU 0 of the
    // cluster, as QEMU has it.
    write(&gic, 0, icc::SGI1R, 7 << 24 | 1 << 44 | 1);
    assert_eq!(*levels.0.lock(), [0]);
}

#[test]
fn an_spi_goes_to_the_cpu_of_its_affinity_whatever_the_routing_mode() {
    let (gic, levels) = controller(3);
    open(&gic);
    mmio(&gic, GICD + 0x84, 1 << 1);
    mmio(&gic, GICD + 0x104, 1 << 1);
    // 1 of N is not built: affinity 0.0.0.2 decides.
    mmio(&gic, GICD + 0x6000 + 33 * 8, 1 << 31 | 2);
    gic.lock().set_spi(1, true);
    assert_eq!(*levels.0.lock(), [2]);
    assert_eq!(read(&gic, 2, icc::IAR1), 33);
    assert!(levels.0.lock().is_empty());
    // A route to an affinity that no CPU has leaves the SPI with none.
    gic.lock().set_spi(1, false);
    write(&gic, 2, icc::EOIR1, 33);
    mmio(&gic, GICD + 0x6000 + 33 * 8, 7);
    gic.lock().set_spi(1, true);
    assert!(levels.0.lock().is_empty());
}

#[test]
fn an_sgi_register_reaches_only_the_sgis_of_its_group() {
    let (gic, _) = controller(1);
    open(&gic);
    mmio(&gic, sgi_frame(0, 0x80), 1 << 4);
    mmio(&gic, sgi_frame(0, 0x100), 1 << 4 | 1 << 5);
    let pending = |gic: &Arc<Mutex<Gicv3>>| access(gic, 1, sgi_frame(0, 0x200), 4, None);
    write(&gic, 0, icc::SGI0R, 4 << 24 | 1);
    write(&gic, 0, icc::SGI1R, 5 << 24 | 1);
    assert_eq!(pending(&gic), 0);
    write(&gic, 0, icc::ASGI1R, 5 << 24 | 1);
    write(&gic, 0, icc::SGI1R, 4 << 24 | 1);
    assert_eq!(pending(&gic), 1 << 4 | 1 << 5);
}

#[test]
fn an_end_drops_only_a_priority_of_its_own_group() {
    let (gic, _) = controller(1);
    open(&gic);
    mmio(&gic, sgi_frame(0, 0x80), 1 << 1);
    mmio(&gic, sgi_frame(0, 0x100), 1 << 1 | 1 << 2);
    mmio(&gic, sgi_frame(0, 0x400), 0x40 << 8 | 0x20 << 16);
    write(&gic, 0, icc::SGI1R, 1 << 24 | 1);
    assert_eq!(read(&gic, 0, icc::IAR1), 1);
    write(&gic, 0, icc::SGI0R, 2 << 24 | 1);
    assert_eq!(read(&gic, 0, icc::IAR0), 2);
    assert_eq!(read(&gic, 0, icc::RPR), 0x20);
    // Group 0 runs highest: an end of group 1 does nothing.
    write(&gic, 0, icc::EOIR1, 1);
    assert_eq!(read(&gic, 0, icc::RPR), 0x20);
    write(&gic, 0, icc::EOIR0, 2);
    assert_eq!(read(&gic, 0, icc::RPR), 0x40);
    write(&gic, 0, icc::EOIR1, 1);
    assert_eq!(read(&gic, 0, icc::RPR), 0xff);
    // Group 1 takes BPR1 - 1: priorities 0x40 and 0x44 are two group
    // priorities at BPR1 3, one at BPR0 3 with CBPR.
    mmio(&gic, sgi_frame(0, 0x400), 0x40 << 8 | 0x44 << 16);
    mmio(&gic, sgi_frame(0, 0x80), 1 << 1 | 1 << 2);
    write(&gic, 0, icc::SGI1R, 1 << 24 | 1);
    assert_eq!(read(&gic, 0, icc::IAR1), 1);
    write(&gic, 0, icc::SGI1R, 2 << 24 | 1);
    assert_eq!(read(&gic, 0, icc::HPPIR1), 2);
    assert_eq!(read(&gic, 0, icc::IAR1), 1023);
    write(&gic, 0, icc::BPR1, 7);
    write(&gic, 0, icc::IGRPEN1, 0);
    assert_eq!(read(&gic, 0, icc::HPPIR1), 1023);
}

#[test]
fn state_survives_a_snapshot_and_a_reset_clears_it() {
    let (gic, levels) = controller(2);
    open(&gic);
    mmio(&gic, sgi_frame(1, 0x80), u32::MAX);
    mmio(&gic, sgi_frame(1, 0x100), 1 << 9);
    write(&gic, 0, icc::SGI1R, 9 << 24 | 0b10);
    assert_eq!(read(&gic, 1, icc::IAR1), 9);
    write(&gic, 0, icc::SGI1R, 9 << 24 | 0b10);
    let saved = gic.lock().save_state().unwrap();
    let (copy, copy_levels) = controller(2);
    copy.lock().restore_state(&saved).unwrap();
    assert_eq!(copy.lock().save_state().unwrap(), saved);
    assert_eq!(read(&copy, 1, icc::RPR), 0);
    write(&copy, 1, icc::EOIR1, 9);
    assert_eq!(*copy_levels.0.lock(), [1]);
    // Another size, another controller, a binary point out of range.
    let (small, _) = controller(1);
    assert!(small.lock().restore_state(&saved).is_err());
    assert!(copy.lock().restore_state(b"GIC2\x01{}").is_err());
    let text = String::from_utf8(saved[5..].to_vec()).unwrap();
    let broken = format!("GIC3\x01{}", text.replacen("\"bpr0\":2", "\"bpr0\":8", 1));
    assert!(copy.lock().restore_state(broken.as_bytes()).is_err());

    gic.lock().reset().unwrap();
    assert!(levels.0.lock().is_empty());
    assert_eq!(read(&gic, 1, icc::RPR), 0xff);
    assert_eq!(
        access(&gic, 2, GICR + REDISTRIBUTOR_STRIDE + 0x14, 4, None),
        6
    );
}

#[test]
fn the_affinity_of_a_cpu_is_sixteen_to_a_cluster() {
    assert_eq!(affinity(0), 0);
    assert_eq!(affinity(15), 0xf);
    assert_eq!(affinity(16), 0x100);
    assert_eq!(affinity(31), 0x10f);
    assert_eq!(affinity(32), 0x200);
}
