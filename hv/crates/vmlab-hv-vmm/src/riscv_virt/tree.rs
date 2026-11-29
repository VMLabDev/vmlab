//! The device tree of the riscv64 `virt` machine (phase 3b, DESIGN.md V1).
//! OpenSBI gets it in `a1` from the reset ROM, reads its devices from it,
//! and hands it on to EDK2, which hands it to the kernel.
//!
//! Node for node the tree that QEMU 11.1.3 writes for `-machine
//! virt,acpi=off` (recorded by `scripts/riscv-virt-machine-probe.py` into
//! `docs/hwref/riscv-virt-machine.json`), with the differences that the
//! design approves: the ISA strings and the MMU type of the hart that
//! vmlab-hv has (DESIGN.md G2), and no `riscv,pmu` node, because Sscofpmf
//! is absent. `/chosen` carries a fresh `rng-seed`, as QEMU's does.
//!
//! Sources read (DESIGN.md, "Sources and licences"): L10, the tree of a
//! running QEMU; L11, the Devicetree Specification 0.4 and the binding
//! documents of the Linux tree for `riscv,cpus`, `riscv,cpu-intc`,
//! `sifive,plic-1.0.0`, `sifive,clint0`, `google,goldfish-rtc`,
//! `ns16550a`, `syscon-poweroff`, `syscon-reboot`, `qemu,fw-cfg-mmio`,
//! `cfi-flash`, `virtio,mmio` and `pci-host-ecam-generic`. No QEMU source
//! was read.

use super::map;
use crate::virt::fdt::Fdt;

/// The ISA of the hart (DESIGN.md G2): RV64GC with Zba, Zbb and Zbs, and
/// the names that the kernel asks for of what it has.
pub const ISA: &str =
    "rv64imafdc_zicntr_zicsr_zifencei_zihintpause_zihpm_zmmul_zaamo_zalrsc_zca_zcd_zba_zbb_zbs";
/// The same ISA as the list of `riscv,isa-extensions`.
pub const ISA_EXTENSIONS: &[&str] = &[
    "i",
    "m",
    "a",
    "f",
    "d",
    "c",
    "zicntr",
    "zicsr",
    "zifencei",
    "zihintpause",
    "zihpm",
    "zmmul",
    "zaamo",
    "zalrsc",
    "zca",
    "zcd",
    "zba",
    "zbb",
    "zbs",
];
/// Sv48, and Sv39 under it (DESIGN.md G2).
pub const MMU_TYPE: &str = "riscv,sv48";

/// The interrupt numbers of the hart's local interrupt controller.
const IRQ_M_SOFTWARE: u32 = 3;
const IRQ_M_TIMER: u32 = 7;
const IRQ_S_EXTERNAL: u32 = 9;
const IRQ_M_EXTERNAL: u32 = 11;

/// What of a machine its device tree depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    pub harts: u8,
    pub ram_size: u64,
    /// The bytes of `rng-seed` in `/chosen`.
    pub rng_seed: [u8; 32],
}

/// The phandles as QEMU numbers them: the harts from the last, each
/// followed by its interrupt controller, then the PLIC and the test device.
struct Phandles {
    harts: u32,
}

impl Phandles {
    fn cpu(&self, hart: u32) -> u32 {
        2 * (self.harts - 1 - hart) + 1
    }

    fn intc(&self, hart: u32) -> u32 {
        self.cpu(hart) + 1
    }

    fn plic(&self) -> u32 {
        2 * self.harts + 1
    }

    fn test(&self) -> u32 {
        2 * self.harts + 2
    }
}

fn reg(fdt: &mut Fdt, base: u64, size: u64) {
    fdt.cells64("reg", &[base, size]);
}

/// The blob of the tree.
pub fn build(tree: &Tree) -> Vec<u8> {
    let harts = u32::from(tree.harts);
    let phandle = Phandles { harts };
    let mut fdt = Fdt::new();
    fdt.begin("");
    fdt.cells("#address-cells", &[2]);
    fdt.cells("#size-cells", &[2]);
    fdt.string("compatible", "riscv-virtio");
    fdt.string("model", "riscv-virtio,qemu");

    for (name, value, compatible) in [
        ("poweroff", 0x5555, "syscon-poweroff"),
        ("reboot", 0x7777, "syscon-reboot"),
    ] {
        fdt.begin(name);
        fdt.cells("value", &[value]);
        fdt.cells("offset", &[0]);
        fdt.cells("regmap", &[phandle.test()]);
        fdt.string("compatible", compatible);
        fdt.end();
    }

    fdt.begin(&format!("platform-bus@{:x}", map::PLATFORM_BUS_BASE));
    fdt.cells("interrupt-parent", &[phandle.plic()]);
    fdt.cells(
        "ranges",
        &[
            0,
            0,
            map::PLATFORM_BUS_BASE as u32,
            map::PLATFORM_BUS_SIZE as u32,
        ],
    );
    fdt.cells("#address-cells", &[1]);
    fdt.cells("#size-cells", &[1]);
    fdt.strings_list("compatible", &["qemu,platform", "simple-bus"]);
    fdt.end();

    fdt.begin(&format!("memory@{:x}", map::RAM_BASE));
    fdt.string("device_type", "memory");
    reg(&mut fdt, map::RAM_BASE, tree.ram_size);
    fdt.end();

    fdt.begin("cpus");
    fdt.cells("#address-cells", &[1]);
    fdt.cells("#size-cells", &[0]);
    fdt.cells(
        "timebase-frequency",
        &[vmlab_hv_devices::riscv::clint::FREQUENCY as u32],
    );
    for hart in 0..harts {
        fdt.begin(&format!("cpu@{hart:x}"));
        fdt.cells("phandle", &[phandle.cpu(hart)]);
        fdt.string("device_type", "cpu");
        fdt.cells("reg", &[hart]);
        fdt.string("status", "okay");
        fdt.string("compatible", "riscv");
        fdt.strings_list("riscv,isa-extensions", ISA_EXTENSIONS);
        fdt.string("riscv,isa-base", "rv64i");
        fdt.string("riscv,isa", ISA);
        fdt.string("mmu-type", MMU_TYPE);
        fdt.begin("interrupt-controller");
        fdt.cells("#interrupt-cells", &[1]);
        fdt.flag("interrupt-controller");
        fdt.string("compatible", "riscv,cpu-intc");
        fdt.cells("phandle", &[phandle.intc(hart)]);
        fdt.end();
        fdt.end();
    }
    fdt.begin("cpu-map");
    fdt.begin("cluster0");
    for hart in 0..harts {
        fdt.begin(&format!("core{hart}"));
        fdt.cells("cpu", &[phandle.cpu(hart)]);
        fdt.end();
    }
    fdt.end();
    fdt.end();
    fdt.end();

    fdt.begin(&format!("fw-cfg@{:x}", map::FW_CFG_BASE));
    fdt.flag("dma-coherent");
    reg(
        &mut fdt,
        map::FW_CFG_BASE,
        vmlab_hv_firmware::fw_cfg::MMIO_SIZE,
    );
    fdt.string("compatible", "qemu,fw-cfg-mmio");
    fdt.end();

    fdt.begin(&format!("flash@{:x}", map::FLASH_BASE));
    fdt.cells("bank-width", &[4]);
    fdt.cells64(
        "reg",
        &[
            map::FLASH_BASE,
            map::FLASH_BANK,
            map::FLASH_BASE + map::FLASH_BANK,
            map::FLASH_BANK,
        ],
    );
    fdt.string("compatible", "cfi-flash");
    fdt.end();

    let serial = format!("/soc/serial@{:x}", map::UART_BASE);
    fdt.begin("aliases");
    fdt.string("serial0", &serial);
    fdt.end();

    fdt.begin("chosen");
    fdt.string("stdout-path", &serial);
    fdt.bytes("rng-seed", &tree.rng_seed);
    fdt.end();

    fdt.begin("soc");
    fdt.cells("#address-cells", &[2]);
    fdt.cells("#size-cells", &[2]);
    fdt.string("compatible", "simple-bus");
    fdt.flag("ranges");

    fdt.begin(&format!("rtc@{:x}", map::RTC_BASE));
    fdt.cells("interrupts", &[map::RTC_SOURCE as u32]);
    fdt.cells("interrupt-parent", &[phandle.plic()]);
    reg(&mut fdt, map::RTC_BASE, vmlab_hv_devices::riscv::goldfish_rtc::SIZE);
    fdt.string("compatible", "google,goldfish-rtc");
    fdt.end();

    fdt.begin(&format!("serial@{:x}", map::UART_BASE));
    fdt.cells("interrupts", &[map::UART_SOURCE as u32]);
    fdt.cells("interrupt-parent", &[phandle.plic()]);
    fdt.cells("clock-frequency", &[map::UART_CLOCK]);
    reg(&mut fdt, map::UART_BASE, map::UART_SIZE);
    fdt.string("compatible", "ns16550a");
    fdt.end();

    fdt.begin(&format!("test@{:x}", map::TEST_BASE));
    fdt.cells("phandle", &[phandle.test()]);
    reg(&mut fdt, map::TEST_BASE, vmlab_hv_devices::riscv::sifive_test::SIZE);
    fdt.strings_list("compatible", &["sifive,test1", "sifive,test0", "syscon"]);
    fdt.end();

    // The slots from the last, as QEMU writes them.
    for slot in (0..map::VIRTIO_MMIO_COUNT).rev() {
        let base = map::VIRTIO_MMIO_BASE + slot * map::VIRTIO_MMIO_STRIDE;
        fdt.begin(&format!("virtio_mmio@{base:x}"));
        fdt.cells("interrupts", &[map::VIRTIO_MMIO_SOURCE + slot as u32]);
        fdt.cells("interrupt-parent", &[phandle.plic()]);
        reg(&mut fdt, base, map::VIRTIO_MMIO_STRIDE);
        fdt.string("compatible", "virtio,mmio");
        fdt.end();
    }

    fdt.begin(&format!("interrupt-controller@{:x}", map::PLIC_BASE));
    fdt.cells("phandle", &[phandle.plic()]);
    fdt.cells("riscv,ndev", &[map::PLIC_SOURCES]);
    reg(&mut fdt, map::PLIC_BASE, vmlab_hv_devices::riscv::plic::SIZE);
    let contexts: Vec<u32> = (0..harts)
        .flat_map(|hart| {
            [
                phandle.intc(hart),
                IRQ_M_EXTERNAL,
                phandle.intc(hart),
                IRQ_S_EXTERNAL,
            ]
        })
        .collect();
    fdt.cells("interrupts-extended", &contexts);
    fdt.flag("interrupt-controller");
    fdt.strings_list("compatible", &["sifive,plic-1.0.0", "riscv,plic0"]);
    fdt.cells("#address-cells", &[0]);
    fdt.cells("#interrupt-cells", &[1]);
    fdt.end();

    fdt.begin(&format!("clint@{:x}", map::CLINT_BASE));
    let lines: Vec<u32> = (0..harts)
        .flat_map(|hart| {
            [
                phandle.intc(hart),
                IRQ_M_SOFTWARE,
                phandle.intc(hart),
                IRQ_M_TIMER,
            ]
        })
        .collect();
    fdt.cells("interrupts-extended", &lines);
    reg(&mut fdt, map::CLINT_BASE, vmlab_hv_devices::riscv::clint::SIZE);
    fdt.strings_list("compatible", &["sifive,clint0", "riscv,clint0"]);
    fdt.end();

    fdt.begin(&format!("pci@{:x}", map::ECAM_BASE));
    fdt.cells("interrupt-map-mask", &[0x1800, 0, 0, 7]);
    // Each of the four slots that the mask tells apart, with its four pins,
    // on the four INTx sources of the PLIC.
    let mut interrupts = Vec::new();
    for slot in 0..4u32 {
        for pin in 0..4u32 {
            interrupts.extend_from_slice(&[
                slot << 11,
                0,
                0,
                pin + 1,
                phandle.plic(),
                map::PCI_INTX_SOURCE as u32 + (slot + pin) % 4,
            ]);
        }
    }
    fdt.cells("interrupt-map", &interrupts);
    let window = |kind: u32, pci: u64, cpu: u64, size: u64| {
        [
            kind,
            (pci >> 32) as u32,
            pci as u32,
            (cpu >> 32) as u32,
            cpu as u32,
            (size >> 32) as u32,
            size as u32,
        ]
    };
    let mut ranges = Vec::new();
    ranges.extend(window(0x0100_0000, 0, map::PCI_PIO_BASE, map::PCI_PIO_SIZE));
    ranges.extend(window(
        0x0200_0000,
        map::PCI_MMIO32_BASE,
        map::PCI_MMIO32_BASE,
        map::PCI_MMIO32_SIZE,
    ));
    ranges.extend(window(
        0x0300_0000,
        map::PCI_MMIO64_BASE,
        map::PCI_MMIO64_BASE,
        map::PCI_MMIO64_SIZE,
    ));
    fdt.cells("ranges", &ranges);
    reg(&mut fdt, map::ECAM_BASE, map::ECAM_SIZE);
    fdt.flag("dma-coherent");
    fdt.cells("bus-range", &[0, 0xff]);
    fdt.cells("linux,pci-domain", &[0]);
    fdt.string("device_type", "pci");
    fdt.string("compatible", "pci-host-ecam-generic");
    fdt.cells("#size-cells", &[2]);
    fdt.cells("#interrupt-cells", &[1]);
    fdt.cells("#address-cells", &[3]);
    fdt.end();

    fdt.end();
    fdt.end();
    fdt.finish()
}
