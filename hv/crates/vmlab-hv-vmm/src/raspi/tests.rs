//! The Pi 4B, Pi 3B and Pi 5 machines without host assets: small kernels, written here as
//! words with the header of an arm64 image, booted with a device tree file
//! as RF8 boots one.

use std::path::Path;

use vmlab_hv_proto::control::ShutdownReason;
use vmlab_hv_proto::machine::{Boot, MachineDescription, RaspiBoard};
use vmlab_hv_tcg_aarch64::oracle::asm;

use super::{b1, b3, map};
use crate::factory::NoDevices;
use crate::vm::ExitReason;

const OFF: ExitReason = ExitReason::Shutdown(ShutdownReason::GuestShutdown);
const PASSWORD: u64 = 0x5a00_0000;
/// Free RAM for the test's own data.
const DATA: u64 = 0x0400_0000;
const SEV: u32 = 0xd503_209f;
const WFE: u32 = 0xd503_205f;
const MIDR_EL1: u16 = 0xc000;
const CURRENT_EL: u16 = 0xc212;
const CNTFRQ_EL0: u16 = 0xdf00;

fn strb(rt: u32, rn: u32) -> u32 {
    0x3900_0000 | rn << 5 | rt
}

fn ldr32(rt: u32, rn: u32) -> u32 {
    0xb940_0000 | rn << 5 | rt
}

fn str32(rt: u32, rn: u32) -> u32 {
    0xb900_0000 | rn << 5 | rt
}

fn str64(rt: u32, rn: u32) -> u32 {
    0xf900_0000 | rn << 5 | rt
}

/// `CBZ Xt` to an offset in instructions.
fn cbz(rt: u32, offset: i32) -> u32 {
    0xb400_0000 | (offset as u32 & 0x7_ffff) << 5 | rt
}

/// A kernel: the arm64 image header, then code at offset 0x40.
struct Program {
    words: Vec<u32>,
    failures: Vec<usize>,
    /// The PL011 and the power manager of the board.
    uart: u64,
    pm: u64,
}

impl Program {
    fn new() -> Self {
        let mut words = vec![asm::b(16), asm::NOP, 0, 0, 0x10_0000, 0, 0, 0];
        words.extend([0; 6]);
        words.extend([0x644d_5241, 0]);
        Self {
            words,
            failures: Vec::new(),
            uart: map::UART0,
            pm: map::PM,
        }
    }

    /// A kernel for the Pi 3B, whose peripherals are at the B1 base.
    fn b1() -> Self {
        Self {
            uart: b1::UART0,
            pm: b1::PM,
            ..Self::new()
        }
    }

    fn push(&mut self, words: impl IntoIterator<Item = u32>) -> &mut Self {
        self.words.extend(words);
        self
    }

    /// Write `text` to the PL011. X1 and X2 are used.
    fn print(&mut self, text: &str) -> &mut Self {
        self.push(asm::load(1, self.uart));
        for byte in text.bytes() {
            self.push([asm::movz(2, u16::from(byte), 0), strb(2, 1)]);
        }
        self
    }

    /// Write the 32-bit `value` at `address`. X3 and X4 are used.
    fn store(&mut self, address: u64, value: u64) -> &mut Self {
        self.push(asm::load(3, address));
        self.push(asm::load(4, value));
        self.push([str32(4, 3)])
    }

    /// Read the 32-bit word at `address` into X`rt`. X3 is used.
    fn load(&mut self, rt: u32, address: u64) -> &mut Self {
        self.push(asm::load(3, address));
        self.push([ldr32(rt, 3)])
    }

    /// Go to the failure exit unless X`rt` is `value`. X9 is used.
    fn expect(&mut self, rt: u32, value: u64) -> &mut Self {
        self.push(asm::load(9, value));
        self.push([asm::eor(rt, rt, 9)]);
        self.failures.push(self.words.len());
        self.push([0]);
        self
    }

    /// End the machine through the power manager: a halt (partition 63)
    /// is a power-off, else a reset.
    fn power(&mut self, halt: bool) -> &mut Self {
        let pm = self.pm;
        if halt {
            self.store(pm + 0x20, PASSWORD | 0x555);
        }
        self.store(pm + 0x24, PASSWORD | 10);
        self.store(pm + 0x1c, PASSWORD | 0x20);
        let at = self.words.len() as i32;
        self.push([WFE, asm::b(at - self.words.len() as i32 - 1)])
    }

    fn finish(mut self) -> Vec<u32> {
        self.power(true);
        let failure = self.words.len();
        self.print("!");
        self.power(true);
        for at in std::mem::take(&mut self.failures) {
            let rt = self.words[at - 1] & 31;
            self.words[at] = asm::cbnz(rt, (failure - at) as i32);
        }
        self.words
    }
}

fn description(dir: &Path, vcpus: u32, memory_mib: u64, words: &[u32]) -> MachineDescription {
    let kernel = dir.join("kernel8.img");
    std::fs::write(&kernel, asm::bytes(words)).unwrap();
    let dtb = dir.join("tree.dtb");
    // The machine reads only the magic of the tree: the kernel parses it.
    std::fs::write(&dtb, [0xd0, 0x0d, 0xfe, 0xed, 0, 0, 0, 0x40]).unwrap();
    serde_json::from_value(serde_json::json!({
        "name": "pi", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": vcpus, "memory_mib": memory_mib,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.join("serial.log"),
    }))
    .unwrap()
}

/// Run the machine to its end: why it ended, and its serial log.
fn run(desc: &MachineDescription) -> (ExitReason, String) {
    let vm = crate::build(desc, &NoDevices, false).unwrap();
    let reason = vm.wait();
    let log = std::fs::read(&desc.serial_log).unwrap();
    (reason, String::from_utf8_lossy(&log).into_owned())
}

#[test]
fn the_kernel_starts_at_el1_on_a_cortex_a72_with_the_tree_in_x0() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    program.push([asm::add(19, 0, 0)]);
    program.expect(19, map::DTB);
    program.push(asm::load(19, map::DTB));
    program.push([ldr32(5, 19)]);
    program.expect(5, 0xedfe_0dd0);
    program.push([asm::mrs(5, CURRENT_EL)]);
    program.expect(5, 4);
    program.push([asm::mrs(5, MIDR_EL1)]);
    program.expect(5, 0x410f_d083);
    program.push([asm::mrs(5, CNTFRQ_EL0)]);
    program.expect(5, super::COUNTER_FREQUENCY);
    // A peripheral that the machine does not model reads 0 (T3): the
    // HEVC decoder (RQ1).
    program.load(5, 0xfeb0_0000);
    program.expect(5, 0);
    program.print("pi4b\n");
    let desc = description(dir.path(), 1, 1024, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "pi4b\n");
    assert_eq!(reason, OFF);
}

#[test]
fn the_mailbox_answers_the_board_revision_through_guest_ram() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // A buffer of one tag: GET_BOARD_REVISION.
    for (index, word) in [32u64, 0, 0x0001_0002, 4, 0, 0, 0, 0].iter().enumerate() {
        program.store(DATA + 4 * index as u64, *word);
    }
    let message = 0xc000_0000 | DATA | 8;
    program.load(5, map::MAILBOX + 0x38);
    program.expect(5, 0x4000_0000);
    program.store(map::MAILBOX + 0x20, message);
    program.load(5, map::MAILBOX + 0x18);
    program.expect(5, 0);
    program.load(5, map::MAILBOX);
    program.expect(5, message);
    program.load(5, map::MAILBOX + 0x18);
    program.expect(5, 0x4000_0000);
    program.load(5, DATA + 4);
    program.expect(5, 0x8000_0000);
    program.load(5, DATA + 16);
    program.expect(5, 0x8000_0004);
    // A Pi 4B 1.5 with 2 GiB, Sony UK.
    program.load(5, DATA + 20);
    program.expect(5, 0x00b0_3115);
    program.print("mailbox\n");
    let desc = description(dir.path(), 1, 2048, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "mailbox\n");
    assert_eq!(reason, OFF);
}

#[test]
fn a_secondary_cpu_leaves_the_stub_at_its_release_address() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // CPU 2's entry, put in its release address; CPU 1 stays in the stub.
    let entry_load = program.words.len();
    program.push(asm::load(5, 0));
    program.push(asm::load(6, map::RELEASE + 16));
    program.push([str64(5, 6), SEV]);
    // Wait for CPU 2's flag.
    program.push(asm::load(6, DATA));
    let wait = program.words.len();
    program.push([ldr32(7, 6)]);
    program.push([cbz(7, wait as i32 - program.words.len() as i32)]);
    program.print("cpu0\n");
    let mut words = program.finish();
    // CPU 2: X0 and X1 are 0, then print and raise the flag.
    let entry = map::KERNEL + 4 * words.len() as u64;
    words[entry_load..entry_load + 4].copy_from_slice(&asm::load(5, entry));
    let mut secondary = Program {
        words: Vec::new(),
        failures: Vec::new(),
        ..Program::new()
    };
    secondary.push([asm::add(20, 0, 0)]);
    secondary.expect(20, 0);
    secondary.push([asm::add(20, 1, 0)]);
    secondary.expect(20, 0);
    secondary.print("cpu2\n");
    secondary.store(DATA, 1);
    let at = secondary.words.len() as i32;
    secondary.push([WFE, asm::b(at - secondary.words.len() as i32 - 1)]);
    let base = words.len();
    let failure = secondary.words.len();
    secondary.print("?");
    let at = secondary.words.len() as i32;
    secondary.push([WFE, asm::b(at - secondary.words.len() as i32 - 1)]);
    for at in std::mem::take(&mut secondary.failures) {
        let rt = secondary.words[at - 1] & 31;
        secondary.words[at] = asm::cbnz(rt, (failure - at) as i32);
    }
    words.extend(&secondary.words);
    assert_eq!(map::KERNEL + 4 * base as u64, entry);
    let desc = description(dir.path(), 4, 1024, &words);
    let (reason, log) = run(&desc);
    assert_eq!(log, "cpu2\ncpu0\n");
    assert_eq!(reason, OFF);
}

#[test]
fn a_reset_through_the_power_manager_boots_the_machine_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // RAM keeps its contents across the reset: the second boot finds the
    // mark of the first.
    program.load(5, DATA);
    let branch = program.words.len();
    program.push([0]);
    program.print("first\n");
    program.store(DATA, 1);
    program.power(false);
    let second = program.words.len();
    program.words[branch] = asm::cbnz(5, (second - branch) as i32);
    program.print("second\n");
    let desc = description(dir.path(), 1, 1024, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "first\nsecond\n");
    assert_eq!(reason, OFF);
}

#[test]
fn what_a_pi_4b_does_not_have_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::new().finish();
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let desc = description(dir.path(), 1, 3072, &words);
    assert!(
        refused(&desc).contains("no size of a Pi 4B"),
        "{}",
        refused(&desc)
    );
    let desc = description(dir.path(), 5, 1024, &words);
    assert!(refused(&desc).contains("1 to 4 vCPUs"));
    let mut desc = description(dir.path(), 1, 1024, &words);
    if let Boot::Kernel { dtb, .. } = &mut desc.boot {
        *dtb = None;
    }
    assert!(refused(&desc).contains("needs `dtb`"));
    let mut desc = description(dir.path(), 1, 1024, &words);
    if let Boot::Kernel { cmdline, .. } = &mut desc.boot {
        *cmdline = "console=ttyAMA0".into();
    }
    assert!(refused(&desc).contains("loads the tree as it is"));
    // The display is the framebuffer of the firmware, at no PCI address.
    let mut desc = description(dir.path(), 1, 1024, &words);
    desc.display = serde_json::from_value(serde_json::json!({
        "device": "virtio-gpu", "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
    }))
    .unwrap();
    assert!(refused(&desc).contains("`bcm2835-fb` at pci 00:00.0"));
    if let Some(display) = &mut desc.display {
        display.device = vmlab_hv_proto::machine::DisplayDevice::Bcm2835Fb;
        display.pci.device = 2;
    }
    assert!(refused(&desc).contains("`bcm2835-fb` at pci 00:00.0"));
    // `agx` is the GPU of the apple machine (card GZ2 of phase asahi).
    if let Some(display) = &mut desc.display {
        display.pci.device = 0;
        display.gpu = Some(vmlab_hv_proto::machine::GpuMode::Agx);
        display.render_node = Some("/dev/dri/renderD129".into());
    }
    assert!(refused(&desc).contains("no GPU acceleration"));
    // A 32-bit kernel.
    let mut desc = description(dir.path(), 1, 1024, &words);
    std::fs::write(dir.path().join("kernel8.img"), [0u8; 256]).unwrap();
    assert!(refused(&desc).contains("no arm64 image"));
    // A dtb on another machine.
    desc.machine = vmlab_hv_proto::machine::Machine::Virt;
    desc.memory_mib = 64;
    assert!(refused(&desc).contains("takes no dtb"));
}

#[test]
fn a_gzip_kernel_is_unpacked() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    program.print("gzip\n");
    let desc = description(dir.path(), 1, 1024, &program.finish());
    let Boot::Kernel { kernel, .. } = &desc.boot else {
        unreachable!()
    };
    let raw = std::fs::read(kernel).unwrap();
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&raw).unwrap();
    std::fs::write(kernel, packed.finish().unwrap()).unwrap();
    let (reason, log) = run(&desc);
    assert_eq!(log, "gzip\n");
    assert_eq!(reason, OFF);
}

#[test]
fn the_map_says_which_devices_the_machine_has() {
    assert!(super::models(map::UART0 + 0x18));
    assert!(super::models(map::MAILBOX + 0x38));
    assert!(super::models(map::GICC + 0x1000));
    // The EMMC2 is there (RC2), and the DWC2 (card #1562); RAM is no
    // device, nor the HEVC decoder (RQ1).
    assert!(super::models(map::EMMC2 + 0x24));
    assert!(super::models(map::DWC2 + 0x440));
    // GENET (RC6), its MDIO controller at 0xe14 and its DMA rings too.
    assert!(super::models(map::GENET + 0xe14));
    assert!(super::models(map::GENET + 0x4c00));
    // The PCIe host and its window are there (RC5).
    assert!(super::models(map::PCIE + 0x4068));
    assert!(super::models(map::PCIE_WINDOW + 0x1000));
    assert!(!super::models(0xfeb0_0000));
    assert!(!super::models(0x1000));
}

/// A raw SD card image of `size` bytes in `dir`, as the disk of `desc`.
fn with_card(desc: &mut MachineDescription, dir: &Path, size: u64) -> std::path::PathBuf {
    let image = dir.join("sd.img");
    let file = std::fs::File::create(&image).unwrap();
    file.set_len(size).unwrap();
    desc.disks = vec![
        serde_json::from_value(serde_json::json!({
            "bus": "sd", "id": "sd0", "path": image, "format": "raw", "read_only": false,
        }))
        .unwrap(),
    ];
    image
}

#[test]
fn the_emmc2_has_the_card_of_the_machine_and_none_without_one() {
    let dir = tempfile::tempdir().unwrap();
    // With a card: inserted and writable; and what the capabilities say.
    let mut program = Program::new();
    program
        .load(5, map::EMMC2 + 0x24)
        .expect(5, 0x01ff_0000)
        .load(5, map::EMMC2 + 0x40)
        .expect(5, 0x0569_34b4)
        .print("card\n");
    let mut desc = description(dir.path(), 1, 1024, &program.finish());
    with_card(&mut desc, dir.path(), 64 << 20);
    let (reason, log) = run(&desc);
    assert_eq!(log, "card\n");
    assert_eq!(reason, OFF);
    // Without: the slot is empty, as QEMU's EMMC2 is.
    let mut program = Program::new();
    program
        .load(5, map::EMMC2 + 0x24)
        .expect(5, 0x01fa_0000)
        .print("empty\n");
    let dir = tempfile::tempdir().unwrap();
    let desc = description(dir.path(), 1, 1024, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "empty\n");
    assert_eq!(reason, OFF);
}

#[test]
fn the_disk_of_a_pi_4b_is_one_sd_card() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::new().finish();
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let mut desc = description(dir.path(), 1, 1024, &words);
    with_card(&mut desc, dir.path(), 1 << 20);
    desc.disks[0].bus = vmlab_hv_proto::machine::DiskBus::Virtio;
    assert!(
        refused(&desc).contains("is its SD card"),
        "{}",
        refused(&desc)
    );
    desc.disks[0].bus = vmlab_hv_proto::machine::DiskBus::Sd;
    desc.disks.push(desc.disks[0].clone());
    assert!(refused(&desc).contains("one disk"));
    desc.disks.pop();
    // The card carries the machine's state in an online snapshot (RC7).
    desc.disks[0].vmstate = true;
    assert_eq!(refused(&desc), "");
    desc.disks[0].vmstate = false;
    // An SD card is no disk of another machine.
    let mut virt = desc.clone();
    virt.machine = vmlab_hv_proto::machine::Machine::Virt;
    virt.boot = Boot::Kernel {
        kernel: dir.path().join("kernel8.img"),
        initrd: None,
        cmdline: String::new(),
        dtb: None,
    };
    virt.memory_mib = 64;
    assert!(!refused(&virt).is_empty());
    // Use a separate empty image so we never truncate a live card.
    let empty = tempfile::tempdir().unwrap();
    with_card(&mut desc, empty.path(), 0);
    assert!(refused(&desc).contains("0 bytes"), "{}", refused(&desc));
}

#[test]
fn a_shared_line_is_high_while_any_input_is() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use vmlab_hv_devices::IrqLine;
    #[derive(Default)]
    struct Level(AtomicBool);
    impl IrqLine for Level {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }
    let output = std::sync::Arc::new(Level::default());
    let inputs = super::shared(output.clone(), 2);
    inputs[0].set_level(true);
    inputs[1].set_level(true);
    inputs[0].set_level(false);
    assert!(output.0.load(Ordering::SeqCst));
    inputs[1].set_level(false);
    assert!(!output.0.load(Ordering::SeqCst));
}

#[test]
fn the_genet_is_there_without_a_nic_and_reports_version_5() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // SYS_REV_CTRL: GENET 5.0, EPHY 0.
    program.load(5, map::GENET);
    program.expect(5, 0x0600_0000);
    // UMAC_MAC0 holds the station of the board: the OUI of Raspberry Pi.
    program.load(5, map::GENET + 0x80c);
    program.expect(5, 0xdca6_327a);
    // An MDIO read of the PHY's first identifier word is done at once.
    program.store(
        map::GENET + 0xe14,
        (1 << 29) | (1 << 27) | (1 << 21) | (2 << 16),
    );
    program.load(5, map::GENET + 0xe14);
    program.expect(5, (1 << 27) | (1 << 21) | (2 << 16) | 0x766d);
    program.print("genet\n");
    let desc = description(dir.path(), 1, 1024, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "genet\n");
    assert_eq!(reason, OFF);
}

#[test]
fn the_nic_of_a_pi_4b_is_one_genet_on_the_stream_attachment() {
    use vmlab_hv_proto::machine::{Nic, NicAttachment, NicModel, PciAddress};
    let dir = tempfile::tempdir().unwrap();
    let words = Program::new().finish();
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let nic = Nic {
        model: NicModel::Genet,
        rom: None,
        pci: None,
        mac: "dc:a6:32:00:00:02".into(),
        mtu: None,
        attachment: NicAttachment::Stream {
            socket: dir.path().join("switch.sock"),
        },
    };
    let mut desc = description(dir.path(), 1, 1024, &words);
    desc.nics = vec![nic.clone()];
    assert_eq!(refused(&desc), "", "one GENET on a stream is a Pi 4B's NIC");
    desc.nics = vec![nic.clone(), nic.clone()];
    assert!(refused(&desc).contains("one NIC"), "{}", refused(&desc));
    desc.nics = vec![Nic {
        model: NicModel::E1000,
        ..nic.clone()
    }];
    assert!(
        refused(&desc).contains("is its GENET"),
        "{}",
        refused(&desc)
    );
    desc.nics = vec![Nic {
        pci: Some(PciAddress {
            bus: 0,
            device: 3,
            function: 0,
        }),
        ..nic.clone()
    }];
    assert!(
        refused(&desc).contains("no PCI address"),
        "{}",
        refused(&desc)
    );
    desc.nics = vec![Nic {
        attachment: NicAttachment::Tap { queue_pairs: 1 },
        ..nic.clone()
    }];
    assert!(
        refused(&desc).contains("stream attachment"),
        "{}",
        refused(&desc)
    );
    desc.nics = vec![Nic {
        mac: "not a mac".into(),
        ..nic.clone()
    }];
    assert!(!refused(&desc).is_empty());
}

/// RC5: the guest takes the PCIe host out of reset, finds the VL805 on
/// the root port's secondary bus through the index and the data window,
/// places its BAR in the outbound window of the tree, and reads its
/// capability registers through the CPU's side of that window.
#[test]
fn the_vl805_answers_behind_the_pcie_host() {
    let dir = tempfile::tempdir().unwrap();
    let host = map::PCIE;
    let mut program = Program::new();
    program
        // In reset: a root complex, the link down.
        .load(5, host + 0x4068)
        .expect(5, 0x80)
        .load(5, host)
        .expect(5, 0x2711_14e4)
        .store(host + 0x9210, 0)
        .load(5, host + 0x4068)
        .expect(5, 0xb0)
        // Bus 1 behind the root port, its device 0 selected.
        .store(host + 0x18, 0x0001_0100)
        .store(host + 0x9000, 1 << 20)
        .load(5, host + 0x8000)
        .expect(5, 0x3483_1106)
        // BAR 0 at PCI 0xc000_0000, memory decoding on.
        .store(host + 0x8010, 0xc000_0000)
        .store(host + 0x8014, 0)
        .store(host + 0x8004, 6)
        // The window of the tree: CPU 0x6_0000_0000, 1 GiB, at PCI
        // 0xc000_0000.
        .store(host + 0x400c, 0xc000_0000)
        .store(host + 0x4010, 0)
        .store(host + 0x4070, 0x3ff0_0000)
        .store(host + 0x4080, 6)
        .store(host + 0x4084, 6)
        // CAPLENGTH and HCIVERSION of the xHCI.
        .load(5, map::PCIE_WINDOW)
        .expect(5, 0x0100_0040)
        .print("vl805\n");
    let desc = description(dir.path(), 1, 1024, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "vl805\n");
    assert_eq!(reason, OFF);
}

/// A description of a Pi 3B with `words` as its kernel.
fn b1_description(dir: &Path, vcpus: u32, words: &[u32]) -> MachineDescription {
    let mut desc = description(dir, vcpus, 1024, words);
    desc.machine = vmlab_hv_proto::machine::Machine::Raspi(RaspiBoard::Pi3b);
    desc
}

#[test]
fn the_pi_3b_starts_at_el1_on_a_cortex_a53_with_its_counter_at_19_2_mhz() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::b1();
    program.push([asm::add(19, 0, 0)]);
    program.expect(19, map::DTB);
    program.push([asm::mrs(5, CURRENT_EL)]);
    program.expect(5, 4);
    program.push([asm::mrs(5, MIDR_EL1)]);
    program.expect(5, 0x410f_d034);
    program.push([asm::mrs(5, CNTFRQ_EL0)]);
    program.expect(5, super::B1_COUNTER_FREQUENCY);
    // The DWC2 (RC12) answers its identity; the RNG (RC13) has a word in
    // its FIFO.
    program.load(5, b1::DWC2 + 0x40);
    program.expect(5, 0x4f54_294a);
    program.load(5, b1::RNG + 4);
    program.expect(5, 0x0100_0000);
    // The mailbox at the B1 base answers the revision of a Pi 3B 1.2 with
    // 1 GiB made by Sony UK.
    for (index, word) in [32u64, 0, 0x0001_0002, 4, 0, 0, 0, 0].iter().enumerate() {
        program.store(DATA + 4 * index as u64, *word);
    }
    let message = 0xc000_0000 | DATA | 8;
    program.store(b1::MAILBOX + 0x20, message);
    program.load(5, b1::MAILBOX);
    program.expect(5, message);
    program.load(5, DATA + 20);
    program.expect(5, 0x00a0_2082);
    program.print("pi3b\n");
    let desc = b1_description(dir.path(), 1, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "pi3b\n");
    assert_eq!(reason, OFF);
}

const CNTV_TVAL_EL0: u16 = 0xdf18;
const CNTV_CTL_EL0: u16 = 0xdf19;
/// `MSR DAIFClr, #2`: unmask IRQs.
const UNMASK_IRQ: u32 = 0xd503_42ff;
const LOCAL_IRQ_SOURCE: u64 = b1::LOCAL + 0x60;

/// Wait until the IRQ handler has written the source of core 0 to DATA + 8,
/// then expect each of `(address, value)` that it read, and clear it.
fn wait_irq(program: &mut Program, expected: &[(u64, u64)]) {
    program.push(asm::load(6, DATA + 8));
    let wait = program.words.len();
    program.push([ldr32(7, 6)]);
    program.push([cbz(7, wait as i32 - program.words.len() as i32)]);
    for (index, (_, value)) in expected.iter().enumerate() {
        program.load(5, DATA + 8 + 4 * index as u64);
        program.expect(5, *value);
    }
    program.store(DATA + 8, 0);
}

#[test]
fn the_two_controllers_carry_a_timer_a_peripheral_and_an_ipi_to_the_cpu() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::b1();
    // The vector table is 2 KiB into the kernel.
    program.push(asm::load(5, map::KERNEL + 0x800));
    program.push([asm::msr(asm::reg::VBAR_EL1, 5), asm::ISB, UNMASK_IRQ]);
    // The virtual timer of core 0, enabled for its IRQ in the local
    // controller (source bit 3).
    program.store(b1::LOCAL + 0x40, 1 << 3);
    program.push(asm::load(5, 100));
    program.push([asm::msr(CNTV_TVAL_EL0, 5)]);
    program.push(asm::load(5, 1));
    program.push([asm::msr(CNTV_CTL_EL0, 5)]);
    wait_irq(&mut program, &[(LOCAL_IRQ_SOURCE, 1 << 3)]);
    // Compare 1 of the system timer, GPU interrupt 1 of the legacy
    // controller, whose IRQ is the GPU source of core 0 (bit 8).
    program.store(b1::ARMCTRL + 0x10, 1 << 1);
    program.load(5, b1::SYSTEM_TIMER + 4);
    program.push([asm::add(5, 5, 100)]);
    program.push(asm::load(3, b1::SYSTEM_TIMER + 0x10));
    program.push([str32(5, 3)]);
    wait_irq(
        &mut program,
        &[
            (LOCAL_IRQ_SOURCE, 1 << 8),
            (b1::ARMCTRL, 1 << 8),
            (b1::ARMCTRL + 4, 1 << 1),
        ],
    );
    // An IPI to itself: mailbox 0 of core 0 (bit 4).
    program.store(b1::LOCAL + 0x50, 1);
    program.store(b1::LOCAL + 0x80, 1 << 5);
    wait_irq(&mut program, &[(LOCAL_IRQ_SOURCE, 1 << 4)]);
    program.print("irqs\n");
    let mut words = program.finish();
    // The table: an IRQ from EL1 with SP_EL0 (0x080) or SP_EL1 (0x280)
    // goes to the handler after it.
    assert!(words.len() <= 0x800 / 4);
    words.resize(0x800 / 4, asm::NOP);
    let table = words.len();
    words.resize(table + 0x800 / 4, asm::NOP);
    let handler = words.len();
    for offset in [0x080, 0x280] {
        let at = table + offset / 4;
        words[at] = asm::b((handler - at) as i32);
    }
    let mut code = Program {
        words: Vec::new(),
        failures: Vec::new(),
        ..Program::b1()
    };
    // Note what drove the IRQ, then quiet every source. The source of
    // core 0 last, at DATA + 8: the main program waits on it.
    for (address, at) in [
        (b1::ARMCTRL, DATA + 12),
        (b1::ARMCTRL + 4, DATA + 16),
        (LOCAL_IRQ_SOURCE, DATA + 8),
    ] {
        code.load(5, address);
        code.push(asm::load(3, at));
        code.push([str32(5, 3)]);
    }
    code.push([asm::msr(CNTV_CTL_EL0, 31)]);
    code.store(b1::SYSTEM_TIMER, 0xf);
    code.store(b1::LOCAL + 0xc0, 0xffff_ffff);
    code.push([asm::ISB, asm::ERET]);
    words.extend(code.words);
    let desc = b1_description(dir.path(), 1, &words);
    let (reason, log) = run(&desc);
    assert_eq!(log, "irqs\n");
    assert_eq!(reason, OFF);
}

#[test]
fn the_pi_3b_refuses_what_it_does_not_have() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b1().finish();
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let mut desc = b1_description(dir.path(), 1, &words);
    desc.memory_mib = 2048;
    assert!(
        refused(&desc).contains("no size of a Pi 3B: 1024"),
        "{}",
        refused(&desc)
    );
    // The Pi 3B boots through its firmware stage (RC13): a card with no
    // boot partition is the stage's refusal, not the board's.
    let mut desc = b1_description(dir.path(), 1, &words);
    let image = with_card(&mut desc, dir.path(), 1 << 20);
    desc.boot = Boot::BoardFirmware {};
    assert!(
        refused(&desc).contains("the firmware stage: "),
        "{}",
        refused(&desc)
    );
    // The 3A+ and the Zero 2 W are made with 512 MiB, the other boards of
    // B1 with 1 GiB (Q6).
    for (board, name, sizes) in [
        (RaspiBoard::Pi3bplus, "Pi 3B+", "1024"),
        (RaspiBoard::Pi3aplus, "Pi 3A+", "512"),
        (RaspiBoard::Cm3, "CM3", "1024"),
        (RaspiBoard::Cm3plus, "CM3+", "1024"),
        (RaspiBoard::Zero2w, "Zero 2 W", "512"),
    ] {
        let mut desc = b1_description(dir.path(), 1, &words);
        desc.machine = vmlab_hv_proto::machine::Machine::Raspi(board);
        desc.memory_mib = sizes.parse().unwrap();
        super::validate(&desc).unwrap();
        desc.memory_mib = 2048;
        assert!(
            refused(&desc).contains(&format!("no size of a {name}: {sizes}")),
            "{}",
            refused(&desc)
        );
    }
    let mut desc = b1_description(dir.path(), 1, &words);
    with_card(&mut desc, dir.path(), 1 << 20);
    desc.disks.push(desc.disks[0].clone());
    assert!(
        refused(&desc).contains("has one disk"),
        "{}",
        refused(&desc)
    );
    drop(image);
}

#[test]
fn the_pi_3b_map_says_which_devices_the_machine_has() {
    let pi3b = |address| super::models_on(RaspiBoard::Pi3b, address);
    assert!(pi3b(b1::UART0 + 0x18));
    assert!(pi3b(b1::ARMCTRL + 0x24));
    assert!(pi3b(b1::LOCAL + 0xfc));
    assert!(pi3b(b1::MAILBOX + 0x38));
    assert!(pi3b(b1::SDHOST + 0x40));
    assert!(pi3b(b1::DMA + 0xe00));
    // The DWC2 and the MPHI (RC12).
    assert!(pi3b(b1::DWC2 + 0x440));
    assert!(pi3b(b1::MPHI + 0x50));
    // The RNG and the thermal sensor (RC13); the VideoCore's HVS is not.
    assert!(pi3b(b1::RNG + 0x10));
    assert!(pi3b(b1::THERMAL + 4));
    assert!(!pi3b(0x3f40_0000));
    assert!(!pi3b(map::UART0));
}

/// SDHOST's registers on the Pi 3B (card RC11).
mod sdhost_reg {
    pub const CMD: u64 = 0x00;
    pub const ARG: u64 = 0x04;
    pub const RSP0: u64 = 0x10;
    pub const HSTS: u64 = 0x20;
    pub const EDM: u64 = 0x34;
    pub const HCFG: u64 = 0x38;
    pub const HBCT: u64 = 0x3c;
    pub const DATA: u64 = 0x40;
    pub const HBLC: u64 = 0x50;
    pub const NEW: u64 = 0x8000;
    pub const NO_RESPONSE: u64 = 0x400;
    pub const LONG: u64 = 0x200;
    pub const BUSY: u64 = 0x800;
    pub const READ: u64 = 0x40;
}

#[test]
fn sdhost_reads_the_card_of_the_pi_3b_through_a_dma_channel() {
    use sdhost_reg::*;
    let dir = tempfile::tempdir().unwrap();
    let sd = b1::SDHOST;
    let command = |program: &mut Program, index: u64, argument: u64, flags: u64| {
        program.store(sd + ARG, argument);
        program.store(sd + CMD, index | flags | NEW);
    };
    let rca = 0xb368u64 << 16;
    let mut program = Program::b1();
    // The card to `tran`, as Linux's `sdhost-bcm2835` brings it there.
    program.store(sd + HCFG, 1 << 10);
    command(&mut program, 0, 0, NO_RESPONSE);
    command(&mut program, 8, 0x1aa, 0);
    program.load(5, sd + RSP0).expect(5, 0x1aa);
    command(&mut program, 55, 0, 0);
    command(&mut program, 41, 0x40ff_8000, 0);
    command(&mut program, 2, 0, LONG);
    command(&mut program, 3, 0, 0);
    command(&mut program, 7, rca, BUSY);
    program.load(5, sd + HSTS).expect(5, 0x400);
    program.store(sd + HSTS, 0x7f8);
    // Two blocks from block 0 by CMD18, through channel 4 paced by DREQ
    // 13: all but the last three words, which the driver drains by PIO.
    program.store(sd + HBCT, 512).store(sd + HBLC, 2);
    command(&mut program, 18, 0, READ);
    let block = 0x10_0000u64;
    let bus = 0xc000_0000u64;
    let words = [
        1 | 1 << 3 | 1 << 4 | 1 << 10 | 13 << 16,
        u64::from(b1::SDHOST_DATA_BUS),
        bus | 0x11_0000,
        1024 - 12,
        0,
        0,
    ];
    for (index, word) in words.iter().enumerate() {
        program.store(block + 4 * index as u64, *word);
    }
    program
        .store(b1::DMA + 0x400, 1 << 31)
        .store(b1::DMA + 0x404, bus | block)
        .store(b1::DMA + 0x400, 1)
        .load(5, b1::DMA + 0x400)
        .expect(5, 0b1_0110)
        .load(5, 0x11_0000)
        .expect(5, 0x1234_5678)
        .load(5, sd + EDM)
        .expect(5, 0xc631)
        .load(5, sd + DATA)
        .load(5, sd + DATA)
        .load(5, sd + DATA)
        .expect(5, 0xcafe_f00d);
    // CMD12 ends the read with busy.
    command(&mut program, 12, 0, BUSY);
    program.load(5, sd + HSTS).expect(5, 0x400).print("sd\n");
    let mut desc = b1_description(dir.path(), 1, &program.finish());
    let image = with_card(&mut desc, dir.path(), 64 << 20);
    {
        use std::os::unix::fs::FileExt;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&image)
            .unwrap();
        file.write_all_at(&0x1234_5678u32.to_le_bytes(), 0).unwrap();
        file.write_all_at(&0xcafe_f00du32.to_le_bytes(), 1020)
            .unwrap();
    }
    let (reason, log) = run(&desc);
    assert_eq!(log, "sd\n");
    assert_eq!(reason, OFF);
}

// ---- The firmware stage (RF, card RC3) ---------------------------------

use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_firmware::raspi::testing::{FatKind, Table, build, pi4_tree};

/// Write an SD card image whose boot partition holds `kernel`, the tree of
/// a Pi 4B and `cmdline`, and a description that boots it through the
/// firmware stage.
fn sd_card(dir: &Path, kernel: &[u32], cmdline: &str) -> std::path::PathBuf {
    let path = dir.join("sd.img");
    let kernel = asm::bytes(kernel);
    let tree = pi4_tree();
    let image = build(
        &[
            ("kernel8.img", &kernel),
            ("bcm2711-rpi-4-b.dtb", &tree),
            ("cmdline.txt", cmdline.as_bytes()),
        ],
        FatKind::Fat32,
        Table::Mbr,
    );
    std::fs::write(&path, image).unwrap();
    path
}

fn firmware_description(dir: &Path, vcpus: u32, image: &Path) -> MachineDescription {
    serde_json::from_value(serde_json::json!({
        "name": "pi", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": vcpus, "memory_mib": 1024,
        "boot": {"kind": "board_firmware"},
        "disks": [{"bus": "sd", "id": "sd", "path": image, "format": "raw", "read_only": true}],
        "nics": [], "ports": [],
        "serial_log": dir.join("serial.log"),
    }))
    .unwrap()
}

#[test]
fn the_firmware_stage_boots_the_kernel_of_the_sd_card_with_its_tree() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // X0 is the address of the edited tree: its first word is the magic.
    program.push([ldr32(5, 0)]).expect(5, 0xedfe_0dd0);
    program.print("tree\n");
    let image = sd_card(dir.path(), &program.finish(), "root=/dev/mmcblk0p2");
    let (reason, log) = run(&firmware_description(dir.path(), 2, &image));
    assert_eq!(log, "tree\n");
    assert_eq!(reason, OFF);
}

/// Card #3201: the shared store of compiled code is of the `apple-m1` alone.
#[test]
fn the_vcpus_of_a_raspi_keep_compiled_code_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    program.print("own\n");
    let image = sd_card(dir.path(), &program.finish(), "root=/dev/mmcblk0p2");
    let desc = firmware_description(dir.path(), 2, &image);
    let assembled = super::assemble(&desc, super::Options::default()).unwrap();
    assert_eq!(assembled.vcpus.len(), 2);
    for vcpu in &assembled.vcpus {
        assert!(!vcpu.lock().cpu().shares_code());
    }
}

#[test]
fn a_reset_runs_the_firmware_stage_again_on_the_kernel_the_card_has_then() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Program::new();
    first.print("first\n");
    let first = first.finish();
    let image = sd_card(dir.path(), &first, "root=first");
    let desc = firmware_description(dir.path(), 1, &image);
    let assembled = super::assemble(&desc, super::Options::default()).unwrap();
    let kernel_at = |assembled: &crate::virt::Assembled, len: usize| {
        let mut bytes = vec![0u8; len];
        assembled
            .ram
            .mem
            .read_slice(
                &mut bytes,
                GuestAddress(vmlab_hv_firmware::raspi::KERNEL_BASE),
            )
            .unwrap();
        bytes
    };
    let cmdline = |assembled: &crate::virt::Assembled| {
        let virt = assembled.shared.virt.get().unwrap();
        let raspi = virt.raspi.as_ref().unwrap();
        raspi.mailbox.lock().property().board().cmdline.clone()
    };
    assert_eq!(kernel_at(&assembled, first.len() * 4), asm::bytes(&first));
    assert!(
        cmdline(&assembled).ends_with(" root=first"),
        "{}",
        cmdline(&assembled)
    );

    // A guest update writes a new kernel and a new command line.
    let mut second = Program::new();
    second.print("second, a longer kernel\n");
    let second = second.finish();
    sd_card(dir.path(), &second, "root=second");
    assembled.reset().unwrap();
    assert_eq!(kernel_at(&assembled, second.len() * 4), asm::bytes(&second));
    assert!(
        cmdline(&assembled).ends_with(" root=second"),
        "{}",
        cmdline(&assembled)
    );

    // A card that the stage cannot read fails the reset, by its reason.
    std::fs::write(&image, vec![0u8; 1 << 20]).unwrap();
    let error = assembled.reset().unwrap_err();
    assert!(error.contains("no partition table"), "{error}");
}

#[test]
fn a_reset_by_the_guest_boots_through_the_firmware_stage_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    program.load(5, DATA);
    let branch = program.words.len();
    program.push([0]);
    program.print("first\n");
    program.store(DATA, 1);
    program.power(false);
    let second = program.words.len();
    program.words[branch] = asm::cbnz(5, (second - branch) as i32);
    program.print("second\n");
    let image = sd_card(dir.path(), &program.finish(), "");
    let (reason, log) = run(&firmware_description(dir.path(), 1, &image));
    assert_eq!(log, "first\nsecond\n");
    assert_eq!(reason, OFF);
}

#[test]
fn a_firmware_boot_needs_its_one_sd_card() {
    let dir = tempfile::tempdir().unwrap();
    let image = sd_card(dir.path(), &Program::new().finish(), "");
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let mut desc = firmware_description(dir.path(), 1, &image);
    desc.disks.clear();
    assert!(refused(&desc).contains("one disk"), "{}", refused(&desc));
    let mut desc = firmware_description(dir.path(), 1, &image);
    desc.disks.push(desc.disks[0].clone());
    assert!(refused(&desc).contains("one disk"));
    let mut desc = firmware_description(dir.path(), 1, &image);
    desc.disks[0].path = Some(dir.path().join("gone.img"));
    assert!(refused(&desc).contains("does not exist"));
    // The firmware stage is a raspi machine's.
    let mut desc = firmware_description(dir.path(), 1, &image);
    desc.machine = vmlab_hv_proto::machine::Machine::Virt;
    desc.memory_mib = 64;
    // An SD card is no disk of `virt` (RC2): without it the boot is refused.
    desc.disks.clear();
    assert!(
        refused(&desc).contains("board_firmware"),
        "{}",
        refused(&desc)
    );
    // A kernel the stage refuses fails the build, by its name.
    std::fs::write(
        &image,
        build(
            &[
                ("kernel8.img", &[0u8; 256]),
                ("bcm2711-rpi-4-b.dtb", &pi4_tree()),
            ],
            FatKind::Fat16,
            Table::Gpt,
        ),
    )
    .unwrap();
    let desc = firmware_description(dir.path(), 1, &image);
    assert!(
        refused(&desc).contains("kernel8.img is no arm64 image"),
        "{}",
        refused(&desc)
    );
}

// ---- RC7: the Pi 400 and the CM4 -------------------------------------------

/// `desc` as a machine of `board`.
fn on_board(mut desc: MachineDescription, board: RaspiBoard) -> MachineDescription {
    desc.machine = vmlab_hv_proto::machine::Machine::Raspi(board);
    desc
}

/// A program that reads the board's revision through the mailbox and
/// checks it.
fn revision_program(expected: u64) -> Vec<u32> {
    let mut program = Program::new();
    for (index, word) in [32u64, 0, 0x0001_0002, 4, 0, 0, 0, 0].iter().enumerate() {
        program.store(DATA + 4 * index as u64, *word);
    }
    program.store(map::MAILBOX + 0x20, 0xc000_0000 | DATA | 8);
    program.load(5, map::MAILBOX);
    program.load(5, DATA + 20);
    program.expect(5, expected);
    program.print("revision\n");
    program.finish()
}

#[test]
fn the_pi_400_and_the_cm4_report_their_revisions_and_ram_sizes() {
    let dir = tempfile::tempdir().unwrap();
    // A Pi 400 1.0 with 4 GiB, Sony UK; a CM4 1.0 with 1 and 8 GiB.
    for (board, memory_mib, revision) in [
        (RaspiBoard::Pi400, 4096, 0x00c0_3130),
        (RaspiBoard::Cm4, 1024, 0x00a0_3140),
        (RaspiBoard::Cm4, 8192, 0x00d0_3140),
    ] {
        // The serial log of each run in a directory of its own.
        let dir = tempfile::tempdir().unwrap();
        let words = revision_program(revision);
        let desc = on_board(description(dir.path(), 2, memory_mib, &words), board);
        let (reason, log) = run(&desc);
        assert_eq!(log, "revision\n", "{board:?} {memory_mib}");
        assert_eq!(reason, OFF);
    }
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let words = Program::new().finish();
    let desc = on_board(description(dir.path(), 1, 2048, &words), RaspiBoard::Pi400);
    assert!(
        refused(&desc).contains("no size of a Pi 400: 4096"),
        "{}",
        refused(&desc)
    );
    let desc = on_board(description(dir.path(), 1, 3072, &words), RaspiBoard::Cm4);
    assert!(
        refused(&desc).contains("no size of a CM4: 1024, 2048, 4096, 8192"),
        "{}",
        refused(&desc)
    );
}

/// RG4: the CM4's USB host is the SoC's xHCI behind its MMIO front end,
/// at the address of `xhci@7e9c0000`; the Pi 4B has none there.
#[test]
fn the_cm4_has_the_socs_xhci_where_its_tree_says_and_the_pi_4b_has_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // CAPLENGTH and HCIVERSION, then HCSPARAMS1: eight ports.
    program
        .load(5, map::SOC_XHCI)
        .expect(5, 0x0100_0040)
        .load(5, map::SOC_XHCI + 4);
    program.push(asm::load(6, 0xff00_0000));
    program.push([asm::and(5, 5, 6)]);
    program.expect(5, 0x0800_0000).print("xhci\n");
    let desc = on_board(
        description(dir.path(), 1, 2048, &program.finish()),
        RaspiBoard::Cm4,
    );
    assert!(super::models_on(RaspiBoard::Cm4, map::SOC_XHCI + 0x40));
    assert!(!super::models_on(RaspiBoard::Pi4b, map::SOC_XHCI + 0x40));
    let vm = crate::build(&desc, &NoDevices, false).unwrap();
    assert!(
        vm.handle().shared().xhci.lock().is_some(),
        "the keyboard and the tablet are on it"
    );
    let reason = vm.wait();
    let log = std::fs::read_to_string(&desc.serial_log).unwrap();
    assert_eq!(log, "xhci\n");
    assert_eq!(reason, OFF);

    // On a Pi 4B the address is tier T3 and reads 0.
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    program.load(5, map::SOC_XHCI).expect(5, 0).print("t3\n");
    let (reason, log) = run(&description(dir.path(), 1, 2048, &program.finish()));
    assert_eq!(log, "t3\n");
    assert_eq!(reason, OFF);
}

/// Card #1562: the SoC's DWC2 of group B2, at `usb@7e980000` of the tree,
/// answers the identity of the model of RC12, has its root port powered and
/// empty on a Pi 4B, and drives SPI 73 of the GIC (interrupt ID 105) while
/// the connection change it has from reset is unmasked and its global
/// interrupt is enabled.
#[test]
fn the_dwc2_of_the_pi_4b_answers_and_raises_spi_73() {
    let dir = tempfile::tempdir().unwrap();
    let id = 32 + u64::from(map::DWC2_SPI);
    let pending = map::GICD + 0x200 + id / 32 * 4;
    let mut program = Program::new();
    program
        .load(5, map::DWC2 + 0x40)
        .expect(5, 0x4f54_294a)
        .load(5, map::DWC2 + 0x440)
        .expect(5, 0x1000)
        .load(5, pending)
        .expect(5, 0)
        .store(map::DWC2 + 0x18, 1 << 28)
        .store(map::DWC2 + 0x08, 1)
        .load(5, pending)
        .expect(5, 1 << (id % 32))
        .store(map::DWC2 + 0x08, 0)
        .load(5, pending)
        .expect(5, 0)
        .print("dwc2\n");
    let desc = description(dir.path(), 1, 2048, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "dwc2\n");
    assert_eq!(reason, OFF);
}

/// Card #1562: the CM4's one USB port, with the IO board's hub and the
/// keyboard and the tablet behind it, is on the host that the tree of the
/// boot turns on. Ubuntu's `dtoverlay=dwc2,dr_mode=host` puts it on the
/// DWC2, whose root port then has a device; Raspberry Pi OS's `otg_mode=1`
/// on the SoC's xHCI; a tree with neither keeps it on the xHCI. A reset
/// runs the stage again and moves it with the new tree.
#[test]
fn the_cm4s_usb_port_is_on_the_host_that_its_tree_turns_on() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("sd.img");
    let mut program = Program::new();
    // The root port of the DWC2: powered, a device connected.
    program.load(5, map::DWC2 + 0x440);
    program.push(asm::load(6, 0x1001));
    program.push([asm::and(5, 5, 6)]);
    program.expect(5, 0x1001).print("port\n");
    let kernel = asm::bytes(&program.finish());
    let tree = pi4_tree();
    let overlay = vmlab_hv_firmware::raspi::testing::dwc2_overlay();
    let card = |config: &str| {
        let bytes = build(
            &[
                ("kernel8.img", &kernel),
                ("bcm2711-rpi-cm4.dtb", &tree),
                ("overlays/dwc2.dtbo", &overlay),
                ("config.txt", config.as_bytes()),
            ],
            FatKind::Fat32,
            Table::Mbr,
        );
        std::fs::write(&image, bytes).unwrap();
    };
    let hosts = |assembled: &crate::virt::Assembled| {
        (
            assembled.shared.xhci.lock().is_some(),
            assembled.shared.dwc2.lock().is_some(),
        )
    };
    card("dtoverlay=dwc2,dr_mode=host\n");
    let desc = on_board(firmware_description(dir.path(), 1, &image), RaspiBoard::Cm4);
    let assembled = super::assemble(&desc, super::Options::default()).unwrap();
    assert_eq!(hosts(&assembled), (false, true), "dtoverlay=dwc2: the DWC2");
    card("otg_mode=1\n");
    assembled.reset().unwrap();
    assert_eq!(hosts(&assembled), (true, false), "otg_mode=1: the xHCI");
    card("");
    assembled.reset().unwrap();
    assert_eq!(hosts(&assembled), (true, false), "neither: the xHCI");
    drop(assembled);

    // The guest of Ubuntu's tree finds the hub on the DWC2's root port.
    card("dtoverlay=dwc2,dr_mode=host\n");
    let (reason, log) = run(&desc);
    assert_eq!(log, "port\n");
    assert_eq!(reason, OFF);
}

/// The `gpio-poweroff` of the Pi 400: a rise of pin 5 of the firmware's
/// expander, `GLOBAL_SHUTDOWN`, ends the machine as a power-off.
#[test]
fn the_power_off_pin_of_a_pi_400_ends_the_machine() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::new();
    // SET_GPIO_STATE of pin 128 + 5 to 1.
    for (index, word) in [32u64, 0, 0x0003_8041, 8, 8, 133, 1, 0].iter().enumerate() {
        program.store(DATA + 4 * index as u64, *word);
    }
    program.print("off\n");
    program.store(map::MAILBOX + 0x20, 0xc000_0000 | DATA | 8);
    // Wait here: the machine ends from outside the CPU.
    let at = program.words.len() as i32;
    program.push([WFE, asm::b(at - program.words.len() as i32 - 1)]);
    let desc = on_board(
        description(dir.path(), 1, 4096, &program.finish()),
        RaspiBoard::Pi400,
    );
    let (reason, log) = run(&desc);
    assert_eq!(log, "off\n");
    assert_eq!(reason, OFF);
}

/// RC12: the DWC2's interrupt is GPU interrupt 9 of the legacy controller
/// and the MPHI's is GPU interrupt 32: the root port's connection, with the
/// port interrupt unmasked, and a write of the MPHI's OUTDDB show in the
/// pending registers 1 and 2.
#[test]
fn the_dwc2_and_the_mphi_raise_their_gpu_interrupts() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::b1();
    program
        .store(b1::ARMCTRL + 0x10, 1 << 9)
        .store(b1::ARMCTRL + 0x14, 1)
        // The hub on the root port, connected and powered, at high speed.
        .load(5, b1::DWC2 + 0x440)
        .expect(5, 0x1003)
        .load(5, b1::ARMCTRL + 0x04)
        .expect(5, 0)
        .store(b1::DWC2 + 0x18, 1 << 24)
        .store(b1::DWC2 + 0x08, 1)
        .load(5, b1::ARMCTRL + 0x04)
        .expect(5, 1 << 9)
        .store(b1::DWC2 + 0x440, (1 << 12) | (1 << 1))
        .load(5, b1::ARMCTRL + 0x04)
        .expect(5, 0)
        .store(b1::MPHI + 0x2c, 1 << 29)
        .load(5, b1::ARMCTRL + 0x08)
        .expect(5, 1)
        .store(b1::MPHI + 0x50, 1 << 16)
        .load(5, b1::ARMCTRL + 0x08)
        .expect(5, 0);
    program.print("usb\n");
    let desc = b1_description(dir.path(), 1, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "usb\n");
    assert_eq!(reason, OFF);
}

#[test]
fn the_nic_of_a_pi_3b_is_a_usb_function() {
    use vmlab_hv_proto::machine::{Nic, NicAttachment, NicModel};
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b1().finish();
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let nic = Nic {
        model: NicModel::Lan9514,
        rom: None,
        pci: None,
        mac: "b8:27:eb:00:00:02".into(),
        mtu: None,
        attachment: NicAttachment::Stream {
            socket: dir.path().join("switch.sock"),
        },
    };
    let mut desc = b1_description(dir.path(), 1, &words);
    desc.nics = vec![nic.clone()];
    assert_eq!(refused(&desc), "", "the LAN9514 is a Pi 3B's NIC");
    for model in [NicModel::Genet, NicModel::Lan7800] {
        desc.nics = vec![Nic {
            model,
            ..nic.clone()
        }];
        assert!(refused(&desc).contains("LAN9514"), "{}", refused(&desc));
    }
    // The 3B+'s NIC is its LAN7800 (RC13); the boards without a wired
    // network take the LAN9514's network function as a USB adapter (Q4).
    let lan7800 = Nic {
        model: NicModel::Lan7800,
        ..nic.clone()
    };
    for (board, fits) in [
        (RaspiBoard::Pi3bplus, &lan7800),
        (RaspiBoard::Pi3aplus, &nic),
        (RaspiBoard::Cm3, &nic),
        (RaspiBoard::Cm3plus, &nic),
        (RaspiBoard::Zero2w, &nic),
    ] {
        let mut desc = b1_description(dir.path(), 1, &words);
        desc.machine = vmlab_hv_proto::machine::Machine::Raspi(board);
        desc.memory_mib = super::ram_sizes(board)[0];
        desc.nics = vec![fits.clone()];
        assert_eq!(refused(&desc), "", "{board:?}");
        let other = if fits.model == NicModel::Lan7800 {
            &nic
        } else {
            &lan7800
        };
        desc.nics = vec![other.clone()];
        assert!(!refused(&desc).is_empty(), "{board:?}");
    }
    let mut desc = b1_description(dir.path(), 1, &words);
    desc.nics = vec![Nic {
        attachment: NicAttachment::Tap { queue_pairs: 1 },
        ..nic.clone()
    }];
    assert!(refused(&desc).contains("stream attachment"));
    // The Pi 4B's NIC is its GENET.
    let mut desc = description(dir.path(), 1, 1024, &words);
    desc.nics = vec![nic.clone()];
    assert!(
        refused(&desc).contains("is its GENET"),
        "{}",
        refused(&desc)
    );
}

/// An initial RAM disk of a direct boot loads at `map::INITRD`, and the
/// tree that the kernel gets says where it is.
#[test]
fn an_initrd_loads_beside_the_tree_that_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b1().finish();
    let mut desc = b1_description(dir.path(), 1, &words);
    std::fs::write(dir.path().join("tree.dtb"), pi4_tree()).unwrap();
    let initrd = dir.path().join("initrd");
    std::fs::write(&initrd, vec![0x5a; 4096]).unwrap();
    if let Boot::Kernel { initrd: slot, .. } = &mut desc.boot {
        *slot = Some(initrd.clone());
    }
    super::validate(&desc).unwrap();
    let images = super::images(&desc, RaspiBoard::Pi3b).unwrap();
    let (_, bytes) = images
        .loads
        .iter()
        .find(|(at, _)| *at == map::INITRD)
        .expect("the initrd is loaded");
    assert_eq!(bytes.len(), 4096);
    let (_, dtb) = images.loads.iter().find(|(at, _)| *at == map::DTB).unwrap();
    let tree = vmlab_hv_firmware::raspi::tree::Tree::parse(dtb).unwrap();
    let chosen = tree.node("/chosen").unwrap();
    assert_eq!(
        chosen.property("linux,initrd-start").unwrap(),
        map::INITRD.to_be_bytes()
    );
    assert_eq!(
        chosen.property("linux,initrd-end").unwrap(),
        (map::INITRD + 4096).to_be_bytes()
    );
    std::fs::remove_file(&initrd).unwrap();
    assert!(super::validate(&desc).is_err());
}

/// A virtio-balloon runs on the KVM machines only: a raspi refuses it by
/// name (card #2293).
#[test]
fn a_balloon_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b1().finish();
    let mut desc = b1_description(dir.path(), 1, &words);
    super::validate(&desc).unwrap();
    desc.balloon = Some(vmlab_hv_proto::machine::Balloon {
        pci: None,
        target_mib: None,
    });
    let error = super::validate(&desc).unwrap_err().to_string();
    assert!(error.contains("`balloon` is not a part of the"), "{error}");
}

// ---- RC13: the six boards of group B1 --------------------------------------

/// Each board of B1 tells its own revision code through the mailbox (the
/// documentation of revision codes, each made by Sony UK), runs on the
/// Cortex-A53 at 19.2 MHz, and decodes the map of RD3.
#[test]
fn each_board_of_b1_has_its_revision_code_cpu_and_map() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b1().finish();
    for (board, memory, revision) in [
        (RaspiBoard::Pi3b, 1024, 0x00a0_2082),
        (RaspiBoard::Pi3bplus, 1024, 0x00a0_20d3),
        (RaspiBoard::Pi3aplus, 512, 0x0090_20e0),
        (RaspiBoard::Cm3, 1024, 0x00a0_20a0),
        (RaspiBoard::Cm3plus, 1024, 0x00a0_2100),
        (RaspiBoard::Zero2w, 512, 0x0090_2120),
    ] {
        let mut desc = b1_description(dir.path(), 1, &words);
        desc.machine = vmlab_hv_proto::machine::Machine::Raspi(board);
        desc.memory_mib = memory;
        assert_eq!(super::ram_sizes(board), [memory]);
        let info = super::board_info(&desc, board);
        assert_eq!(info.revision, revision, "{board:?}");
        assert_eq!(&info.mac[..3], &[0xb8, 0x27, 0xeb]);
        assert!(!super::is_b2(board));
        assert_eq!(super::counter_frequency(board), super::B1_COUNTER_FREQUENCY);
        assert!(std::ptr::eq(
            super::cpu_model(board),
            &vmlab_hv_tcg_aarch64::sysreg::CORTEX_A53
        ));
        assert!(super::models_on(board, b1::DWC2));
        assert!(!super::models_on(board, map::GICD));
    }
}

// ---- The Pi 5 (group B3, card RC14) -----------------------------------------

const MPIDR_EL1: u16 = 0xc005;
const SMC: u32 = 0xd400_0003;

impl Program {
    /// A kernel for the Pi 5, whose console is the debug PL011.
    fn b3() -> Self {
        Self {
            uart: b3::UART10,
            pm: b3::PM,
            ..Self::new()
        }
    }

    /// A PSCI call on `SMC` with the function and three arguments; X0
    /// holds the answer.
    fn smc(&mut self, function: u64, arguments: [u64; 3]) -> &mut Self {
        self.push(asm::load(0, function));
        for (register, value) in (1..).zip(arguments) {
            self.push(asm::load(register, value));
        }
        self.push([SMC])
    }

    /// Give the mailbox a buffer at `DATA` of one tag with `values` in a
    /// value buffer of eight bytes, and wait for its answer.
    fn tag(&mut self, mailbox: u64, tag: u64, values: [u64; 2]) -> &mut Self {
        let buffer = [32, 0, tag, 8, 0, values[0], values[1], 0];
        for (index, word) in buffer.iter().enumerate() {
            self.store(DATA + 4 * index as u64, *word);
        }
        // The Pi 5's `/soc` has no `dma-ranges`: the bus address of the
        // buffer is its physical address.
        let message = DATA | 8;
        self.store(mailbox + 0x20, message);
        self.load(5, mailbox);
        self.expect(5, message)
    }
}

fn pi5_description(dir: &Path, vcpus: u32, memory_mib: u64, words: &[u32]) -> MachineDescription {
    on_board(description(dir, vcpus, memory_mib, words), RaspiBoard::Pi5)
}

#[test]
fn the_pi_5_starts_its_a76_at_el1_and_its_second_cpu_through_psci() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::b3();
    program.push([asm::add(19, 0, 0)]);
    program.expect(19, map::DTB);
    program.push([asm::mrs(5, CURRENT_EL)]);
    program.expect(5, 4);
    program.push([asm::mrs(5, MIDR_EL1)]);
    program.expect(5, 0x414f_d0b1);
    // CPU 0 at affinity level 1, with the MT bit of the A76.
    program.push([asm::mrs(5, MPIDR_EL1)]);
    program.expect(5, 0x8100_0000);
    program.push([asm::mrs(5, CNTFRQ_EL0)]);
    program.expect(5, super::COUNTER_FREQUENCY);
    // The mailbox answers the revision of a Pi 5 1.0 with 2 GiB, Sony UK,
    // and the RTC tag the time.
    program.tag(b3::MAILBOX, 0x0001_0002, [0, 0]);
    program.load(5, DATA + 20);
    program.expect(5, 0x00b0_4170);
    program.tag(b3::MAILBOX, 0x0003_0087, [0, 0]);
    program.load(5, DATA + 16);
    program.expect(5, 0x8000_0008);
    // The RNG200 and the SD card's SDHCI are there; RP1's window reads
    // all ones while the host maps nothing (RC15).
    program.load(5, b3::SDIO1 + 0xfc);
    program.push([asm::add(20, 5, 0)]);
    program.load(5, b3::PCIE_WINDOW);
    program.expect(5, 0xffff_ffff);
    // PSCI on SMC: VERSION is 1.1, CPU 0x100 starts at its entry with its
    // context in X0, and AFFINITY_INFO then says it is on.
    program.smc(0x8400_0000, [0; 3]);
    program.expect(0, 0x1_0001);
    let entry_load = program.words.len();
    program.smc(0xc400_0003, [0x100, 0, 0x5150]);
    program.expect(0, 0);
    // A CPU the board does not have is an invalid parameter.
    program.smc(0xc400_0003, [0x400, 0, 0]);
    program.expect(0, (-2i64) as u64);
    program.push(asm::load(6, DATA + 0x100));
    let wait = program.words.len();
    program.push([ldr32(7, 6)]);
    program.push([cbz(7, wait as i32 - program.words.len() as i32)]);
    program.smc(0xc400_0004, [0x100, 0, 0]);
    program.expect(0, 0);
    program.print("pi5\n");
    // SYSTEM_OFF ends the machine.
    program.smc(0x8400_0008, [0; 3]);
    let mut words = program.finish();
    // The second CPU: its context, its MPIDR, then the flag.
    let entry = map::KERNEL + 4 * words.len() as u64;
    words[entry_load + 8..entry_load + 12].copy_from_slice(&asm::load(2, entry));
    let mut secondary = Program {
        words: Vec::new(),
        failures: Vec::new(),
        ..Program::b3()
    };
    secondary.push([asm::add(20, 0, 0)]);
    secondary.expect(20, 0x5150);
    secondary.push([asm::mrs(5, CURRENT_EL)]);
    secondary.expect(5, 4);
    secondary.push([asm::mrs(5, MPIDR_EL1)]);
    secondary.expect(5, 0x8100_0100);
    secondary.print("cpu1\n");
    secondary.store(DATA + 0x100, 1);
    let at = secondary.words.len() as i32;
    secondary.push([WFE, asm::b(at - secondary.words.len() as i32 - 1)]);
    let failure = secondary.words.len();
    secondary.print("?");
    let at = secondary.words.len() as i32;
    secondary.push([WFE, asm::b(at - secondary.words.len() as i32 - 1)]);
    for at in std::mem::take(&mut secondary.failures) {
        let rt = secondary.words[at - 1] & 31;
        secondary.words[at] = asm::cbnz(rt, (failure - at) as i32);
    }
    words.extend(&secondary.words);
    let desc = pi5_description(dir.path(), 2, 2048, &words);
    let (reason, log) = run(&desc);
    assert_eq!(log, "cpu1\npi5\n");
    assert_eq!(reason, OFF);
}

#[test]
fn psci_system_reset_restarts_the_pi_5() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::b3();
    // RAM keeps its contents across the reset: the second boot finds the
    // mark of the first.
    program.load(5, DATA);
    let branch = program.words.len();
    program.push([0]);
    program.print("first\n");
    program.store(DATA, 1);
    program.smc(0x8400_0009, [0; 3]);
    let second = program.words.len();
    program.words[branch] = asm::cbnz(5, (second - branch) as i32);
    program.print("second\n");
    let desc = pi5_description(dir.path(), 1, 2048, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "first\nsecond\n");
    assert_eq!(reason, OFF);
}

#[test]
fn what_a_pi_5_does_not_have_yet_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b3().finish();
    let refused = |desc: &MachineDescription| {
        crate::build(desc, &NoDevices, true)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };
    let desc = pi5_description(dir.path(), 1, 1024, &words);
    assert!(
        refused(&desc).contains("no size of a Pi 5: 2048, 4096, 8192, 16384"),
        "{}",
        refused(&desc)
    );
    // Its NIC is RP1's Cadence GEM (RC16).
    let mut desc = pi5_description(dir.path(), 1, 2048, &words);
    desc.nics = serde_json::from_value(serde_json::json!([{
        "model": "genet", "mac": "52:54:00:12:34:56",
        "attachment": {"kind": "stream", "socket": dir.path().join("net.sock")},
    }]))
    .unwrap();
    assert!(refused(&desc).contains("Cadence GEM"), "{}", refused(&desc));
    // The Pi 500 is made with 8 GiB only (RC17).
    let desc = on_board(
        pi5_description(dir.path(), 1, 4096, &words),
        RaspiBoard::Pi500,
    );
    assert!(
        refused(&desc).contains("no size of a Pi 500: 8192"),
        "{}",
        refused(&desc)
    );
}

/// RC17: the Pi 500 and the CM5 are the Pi 5's machine with their own
/// table: the RAM sizes, the revision code (Sony UK, BCM2712, types 0x19
/// and 0x18), the tree of the firmware stage, the debug PL011's line on
/// the Pi 500's D0 stepping, and the CM5's PHY address.
#[test]
fn the_pi_500_and_the_cm5_have_their_tables() {
    use vmlab_hv_firmware::raspi::Model;
    let dir = tempfile::tempdir().unwrap();
    let words = Program::b3().finish();
    for (board, memory, revision, model, tree) in [
        (
            RaspiBoard::Pi5,
            2048,
            0x00b0_4170,
            Model::Pi5,
            "bcm2712-rpi-5-b.dtb",
        ),
        (
            RaspiBoard::Pi500,
            8192,
            0x00d0_4190,
            Model::Pi500,
            "bcm2712-rpi-500.dtb",
        ),
        (
            RaspiBoard::Cm5,
            4096,
            0x00c0_4180,
            Model::Cm5,
            "bcm2712-rpi-cm5-cm5io.dtb",
        ),
    ] {
        assert!(super::is_b3(board) && !super::is_b2(board));
        assert_eq!(
            super::nic_model(board),
            Some(vmlab_hv_proto::machine::NicModel::CadenceGem)
        );
        assert_eq!(super::counter_frequency(board), super::COUNTER_FREQUENCY);
        assert!(super::models_on(board, b3::RNG));
        let desc = on_board(pi5_description(dir.path(), 1, memory, &words), board);
        let info = super::board_info(&desc, board);
        assert_eq!(info.revision, revision, "{board:?}");
        assert!(info.rtc);
        let staged = super::stage_board(&desc, board, &info, &[(0, memory << 20)]).unwrap();
        assert_eq!(staged.model, model);
        assert_eq!(staged.model.tree(), tree);
    }
    assert_eq!(super::ram_sizes(RaspiBoard::Pi500), [8192]);
    assert_eq!(super::ram_sizes(RaspiBoard::Cm5), [2048, 4096, 8192, 16384]);
}

#[test]
fn the_pi_5_map_says_which_devices_the_machine_has() {
    let pi5 = |address| super::models_on(RaspiBoard::Pi5, address);
    assert!(pi5(b3::UART10 + 0x18));
    assert!(pi5(b3::GICD + 0x4));
    assert!(pi5(b3::GICC + 0xc));
    assert!(pi5(b3::MAILBOX + 0x38));
    assert!(pi5(b3::SDIO1 + 0x24));
    assert!(pi5(b3::SDIO1_CFG + 0x44));
    assert!(pi5(b3::PM + 0x1c));
    assert!(pi5(b3::RNG + 0x20));
    assert!(pi5(b3::GPIO_AON + 0x4));
    assert!(pi5(b3::IOMMU[2] + 0x38));
    // The PCIe host, the MIPs and RP1's windows (RC15).
    assert!(pi5(b3::PCIE + 0x4068));
    assert!(pi5(b3::MIP0 + 0x40));
    assert!(pi5(b3::MIP1 + 0x40));
    assert!(pi5(b3::PCIE_WINDOW));
    assert!(pi5(b3::PCIE_WINDOW64 + 0x1000));
    // The SoC's DWC2 (card #1527).
    assert!(pi5(b3::DWC2 + 0x440));
    assert!(!pi5(map::UART0));
}

/// Card #1527: the SoC's DWC2 of group B3, at `usb@480000` of the tree,
/// answers the identity of the model of RC12, has its root port powered and
/// empty, and drives SPI 73 of the GIC (interrupt ID 105) while the
/// connection change it has from reset is unmasked and its global interrupt
/// is enabled.
#[test]
fn the_dwc2_of_the_pi_5_answers_and_raises_spi_73() {
    let dir = tempfile::tempdir().unwrap();
    let id = 32 + u64::from(b3::DWC2_SPI);
    let pending = b3::GICD + 0x200 + id / 32 * 4;
    let mut program = Program::b3();
    program
        .load(5, b3::DWC2 + 0x40)
        .expect(5, 0x4f54_294a)
        .load(5, b3::DWC2 + 0x440)
        .expect(5, 0x1000)
        .load(5, pending)
        .expect(5, 0)
        .store(b3::DWC2 + 0x18, 1 << 28)
        .store(b3::DWC2 + 0x08, 1)
        .load(5, pending)
        .expect(5, 1 << (id % 32))
        .store(b3::DWC2 + 0x08, 0)
        .load(5, pending)
        .expect(5, 0)
        .print("dwc2\n");
    let desc = pi5_description(dir.path(), 1, 2048, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "dwc2\n");
    assert_eq!(reason, OFF);
}

/// RC15: the guest of a Pi 5 maps RP1's window as the host's driver does,
/// releases PERST# through `PERSTB`, finds RP1 behind the root port of the
/// BCM2712, puts its BAR 1 at PCI 0 and reads RP1's chip ID at the CPU's
/// 0x1f_0000_0000, where the tree's `rp1` node puts it.
#[test]
fn rp1_answers_behind_the_pcie_host_of_the_pi_5() {
    let dir = tempfile::tempdir().unwrap();
    let host = b3::PCIE;
    let mut program = Program::b3();
    program
        .load(5, host)
        .expect(5, 0x2712_14e4)
        .load(5, host + 0x4068)
        .expect(5, 0x80)
        // Outbound window 0: CPU 0x1f_0000_0000, 4 GiB, at PCI 0.
        .store(host + 0x400c, 0)
        .store(host + 0x4010, 0)
        .store(host + 0x4070, 0xfff0_0000)
        .store(host + 0x4080, 0x1f)
        .store(host + 0x4084, 0x1f)
        // PERST# released: the link is up.
        .store(host + 0x4064, 4)
        .load(5, host + 0x4068)
        .expect(5, 0xb0)
        .store(host + 0x9000, 1 << 20)
        .load(5, host + 0x8000)
        .expect(5, 0x0001_1de4)
        // BAR 1 at PCI 0, BAR 0 above it, memory decoding on.
        .store(host + 0x8014, 0)
        .store(host + 0x8010, 0x41_0000)
        .store(host + 0x8004, 6)
        .load(5, b3::PCIE_WINDOW)
        .expect(5, 0x2000_1927)
        .print("rp1\n");
    let desc = pi5_description(dir.path(), 1, 2048, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "rp1\n");
    assert_eq!(reason, OFF);
}

/// RC16: behind RP1's BAR 1 the guest of a Pi 5 finds the Cadence GEM
/// (its module ID), the two DWC3 hosts (the ID of the core, and the xHCI's
/// capability registers at the start of the block) and the PL011 `uart0`
/// (its transmit FIFO empty), each where the tree's `rp1` node puts it.
#[test]
fn rp1_has_its_network_usb_and_agent_uart_on_the_pi_5() {
    let dir = tempfile::tempdir().unwrap();
    let host = b3::PCIE;
    let rp1 = b3::PCIE_WINDOW;
    let mut program = Program::b3();
    program
        // Outbound window 0, PERST# released, BAR 1 at PCI 0, memory on,
        // as in `rp1_answers_behind_the_pcie_host_of_the_pi_5`.
        .store(host + 0x400c, 0)
        .store(host + 0x4010, 0)
        .store(host + 0x4070, 0xfff0_0000)
        .store(host + 0x4080, 0x1f)
        .store(host + 0x4084, 0x1f)
        .store(host + 0x4064, 4)
        .store(host + 0x9000, 1 << 20)
        .store(host + 0x8014, 0)
        .store(host + 0x8010, 0x41_0000)
        .store(host + 0x8004, 6)
        .load(5, rp1 + 0x10_0000 + 0xfc)
        .expect(5, u64::from(vmlab_hv_devices::nic::gem::MODULE_ID))
        .load(5, rp1 + 0x20_c120)
        .expect(5, u64::from(vmlab_hv_devices::usb::dwc3::SNPSID))
        .load(5, rp1 + 0x30_c120)
        .expect(5, u64::from(vmlab_hv_devices::usb::dwc3::SNPSID))
        .load(5, rp1 + 0x20_0000)
        .expect(5, 0x0100_0040)
        .load(5, rp1 + 0x3_0018)
        .expect(5, 0x90)
        .print("rp1 peripherals\n");
    let desc = pi5_description(dir.path(), 1, 2048, &program.finish());
    let (reason, log) = run(&desc);
    assert_eq!(log, "rp1 peripherals\n");
    assert_eq!(reason, OFF);
}

/// Card #2948: the console of a guest does not wait for the disk that holds
/// its serial log.
#[test]
fn the_console_does_not_wait_for_a_disk_that_stands_still() {
    let dir = tempfile::tempdir().unwrap();
    crate::serial_log::stalled::make(&dir.path().join("serial.log"));
    let desc = description(dir.path(), 1, 2048, &Program::new().finish());
    let parts = super::assemble(&desc, super::Options::default()).unwrap();
    let bus = parts.shared.mmio_bus();
    crate::serial_log::stalled::check(&desc.serial_log, |byte| {
        bus.write(map::UART0, &[byte]);
    });
}
