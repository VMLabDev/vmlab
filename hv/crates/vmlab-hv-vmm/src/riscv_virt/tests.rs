//! The riscv64 `virt` machine without KVM and without host assets: what it
//! puts in place before the first instruction against what QEMU 11.1.3
//! puts there (`docs/hwref/riscv-virt-machine.json`, recorded by
//! `scripts/riscv-virt-machine-probe.py`), and small M-mode programs in
//! place of OpenSBI that check what the reset ROM hands them, write the
//! UART, reset the machine and power it off through the test device.
//!
//! The tests wait for each guest to end itself, with no time limit.

use std::collections::BTreeMap;
use std::path::Path;

use vmlab_hv_proto::control::ShutdownReason;
use vmlab_hv_proto::machine::{
    Boot, Display, DisplayDevice, FirmwareKind, MachineDescription, PciAddress,
};

use super::{fw_cfg, map, rom, tree};
use crate::factory::NoDevices;
use crate::vm::ExitReason;

const RECORDING: &str = include_str!("../../../../docs/hwref/riscv-virt-machine.json");

fn recording() -> serde_json::Value {
    serde_json::from_str(RECORDING).unwrap()
}

fn base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut bits = 0u32;
    let mut count = 0;
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        let value = ALPHABET.iter().position(|c| *c == byte).unwrap() as u32;
        bits = bits << 6 | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

fn hex(text: &str) -> u64 {
    u64::from_str_radix(text.trim_start_matches("0x"), 16).unwrap()
}

/// The runs of the recording: (memory in MiB, harts, the run).
fn runs() -> Vec<(u64, u8, serde_json::Value)> {
    recording()["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["memory_mib"].as_u64().unwrap(),
                run["harts"].as_u64().unwrap() as u8,
                run.clone(),
            )
        })
        .collect()
}

#[test]
fn the_reset_rom_and_the_place_of_the_tree_are_qemus() {
    for (memory, harts, run) in runs() {
        let size = run["dtb_size"].as_u64().unwrap() as usize;
        let dtb = rom::dtb_address(memory << 20, size);
        assert_eq!(
            dtb,
            hex(run["dtb_address"].as_str().unwrap()),
            "{memory} MiB"
        );
        let words: Vec<u32> = run["rom_words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|word| hex(word.as_str().unwrap()) as u32)
            .collect();
        let ours = rom::words(dtb, map::RAM_BASE, map::FLASH_BASE);
        assert_eq!(ours[..], words[..ours.len()], "{memory} MiB, {harts} harts");
        assert!(words[ours.len()..].iter().all(|word| *word == 0));
        let info = hex(run["fw_dynamic_info_address"].as_str().unwrap());
        assert_eq!(info, rom::RESET_VECTOR + 0x28);
    }
}

#[test]
fn system_uuid_matches_numeric_item_in_smbios_order() {
    let uuid = vmlab_hv_firmware::smbios::machine_uuid("vmlab:lab/web");
    let (_, tables) = fw_cfg::smbios(1, 512 << 20, uuid);
    let expected = vmlab_hv_firmware::smbios::swap_uuid_fields(uuid);
    assert_eq!(tables[8..24], expected);
    assert_eq!(fw_cfg::numeric_items(1, uuid)[0].1, uuid);
}

#[test]
fn the_fw_cfg_items_are_qemus() {
    for (memory, harts, run) in runs() {
        let fw_cfg_run = &run["fw_cfg"];
        let files = fw_cfg::files(harts, memory << 20, &[], [0; 16]).unwrap();
        let recorded = fw_cfg_run["files"].as_array().unwrap();
        assert_eq!(files.len(), recorded.len());
        for ((name, data), file) in files.iter().zip(recorded) {
            assert_eq!(name, file["name"].as_str().unwrap());
            assert_eq!(
                *data,
                base64(file["data"].as_str().unwrap()),
                "{name} at {memory} MiB, {harts} harts"
            );
        }
        for (key, data) in fw_cfg::numeric_items(harts, [0; 16]) {
            let recorded = fw_cfg_run["numeric"][format!("{key:#06x}")]
                .as_str()
                .unwrap();
            let recorded: Vec<u8> = (0..recorded.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&recorded[at..at + 2], 16).unwrap())
                .collect();
            assert_eq!(data, recorded, "item {key:#x}");
        }
    }
}

/// A tree as path → property → bytes.
type Nodes = BTreeMap<String, BTreeMap<String, Vec<u8>>>;

fn parse(blob: &[u8]) -> Nodes {
    let word = |at: usize| u32::from_be_bytes(blob[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(word(0), 0xd00d_feed);
    let (structure, strings) = (word(8), word(12));
    let name = |offset: usize| {
        let start = strings + offset;
        let end = start + blob[start..].iter().position(|b| *b == 0).unwrap();
        String::from_utf8(blob[start..end].to_vec()).unwrap()
    };
    let mut nodes = Nodes::new();
    let mut path: Vec<String> = Vec::new();
    let mut at = structure;
    loop {
        let token = word(at);
        at += 4;
        match token {
            1 => {
                let end = at + blob[at..].iter().position(|b| *b == 0).unwrap();
                path.push(String::from_utf8(blob[at..end].to_vec()).unwrap());
                at = (end + 4) & !3;
                nodes.entry(path.join("/")).or_default();
            }
            2 => {
                path.pop();
            }
            3 => {
                let (len, offset) = (word(at), word(at + 4));
                at += 8;
                let value = blob[at..at + len].to_vec();
                at = (at + len + 3) & !3;
                let previous = nodes
                    .get_mut(&path.join("/"))
                    .unwrap()
                    .insert(name(offset), value);
                assert!(previous.is_none());
            }
            4 => {}
            9 => break,
            other => panic!("token {other}"),
        }
    }
    nodes
}

fn strings(list: &[&str]) -> Vec<u8> {
    list.iter()
        .flat_map(|text| text.bytes().chain([0]))
        .collect()
}

/// O4: our tree against QEMU's, at every size of the recording. The
/// differences that the design approves (V1, G2) are taken out: the ISA
/// strings and the MMU type of each hart, the `riscv,pmu` node, and the
/// random `rng-seed`.
#[test]
fn the_device_tree_is_qemus_with_the_approved_differences() {
    for (memory, harts, run) in runs() {
        let mut theirs = parse(&base64(run["dtb"].as_str().unwrap()));
        let mut ours = parse(&tree::build(&tree::Tree {
            harts,
            ram_size: memory << 20,
            rng_seed: [7; 32],
        }));
        assert!(theirs.remove("/pmu").is_some());
        for nodes in [&mut theirs, &mut ours] {
            let seed = nodes
                .get_mut("/chosen")
                .unwrap()
                .remove("rng-seed")
                .unwrap();
            assert_eq!(seed.len(), 32);
        }
        for hart in 0..harts {
            let path = format!("/cpus/cpu@{hart:x}");
            let theirs = theirs.get_mut(&path).unwrap();
            let ours = ours.get_mut(&path).unwrap();
            assert_eq!(ours.remove("riscv,isa").unwrap(), strings(&[tree::ISA]));
            assert_eq!(
                ours.remove("riscv,isa-extensions").unwrap(),
                strings(tree::ISA_EXTENSIONS)
            );
            assert_eq!(ours["mmu-type"], strings(&[tree::MMU_TYPE]));
            // QEMU's hart has the same instructions under more names.
            let isa = theirs.remove("riscv,isa").unwrap();
            assert!(isa.starts_with(b"rv64imafdc_zic64b_"), "{isa:?}");
            theirs.remove("riscv,isa-extensions").unwrap();
        }
        assert_eq!(
            ours.keys().collect::<Vec<_>>(),
            theirs.keys().collect::<Vec<_>>(),
            "{memory} MiB, {harts} harts"
        );
        for (path, properties) in &theirs {
            assert_eq!(
                &ours[path], properties,
                "{path} at {memory} MiB, {harts} harts"
            );
        }
    }
}

// ---- small M-mode programs in place of OpenSBI ------------------------------

const ZERO: u32 = 0;
const T0: u32 = 5;
const T1: u32 = 6;
const T2: u32 = 7;
const A0: u32 = 10;
const A1: u32 = 11;
const A2: u32 = 12;
const S0: u32 = 8;

fn i_type(opcode: u32, funct3: u32, rd: u32, rs1: u32, imm: i32) -> u32 {
    ((imm as u32 & 0xfff) << 20) | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x13, 0, rd, rs1, imm)
}

fn addiw(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x1b, 0, rd, rs1, imm)
}

fn lui(rd: u32, imm: u32) -> u32 {
    imm << 12 | rd << 7 | 0x37
}

fn auipc(rd: u32, imm: u32) -> u32 {
    imm << 12 | rd << 7 | 0x17
}

fn lw(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x03, 2, rd, rs1, imm)
}

fn ld(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x03, 3, rd, rs1, imm)
}

fn store(funct3: u32, rs2: u32, rs1: u32, imm: i32) -> u32 {
    let imm = imm as u32;
    ((imm >> 5) & 0x7f) << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | (imm & 0x1f) << 7 | 0x23
}

fn sb(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store(0, rs2, rs1, imm)
}

fn sw(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store(2, rs2, rs1, imm)
}

fn bne(rs1: u32, rs2: u32, offset: i32) -> u32 {
    let imm = offset as u32;
    ((imm >> 12) & 1) << 31
        | ((imm >> 5) & 0x3f) << 25
        | rs2 << 20
        | rs1 << 15
        | 1 << 12
        | ((imm >> 1) & 0xf) << 8
        | ((imm >> 11) & 1) << 7
        | 0x63
}

fn jal(rd: u32, offset: i32) -> u32 {
    let imm = offset as u32;
    ((imm >> 20) & 1) << 31
        | ((imm >> 1) & 0x3ff) << 21
        | ((imm >> 11) & 1) << 20
        | ((imm >> 12) & 0xff) << 12
        | rd << 7
        | 0x6f
}

const WFI: u32 = 0x1050_0073;

/// A program as words, with forward branches to the failure at its end.
#[derive(Default)]
struct Program {
    words: Vec<u32>,
    /// The words that branch to the failure.
    to_failure: Vec<usize>,
}

impl Program {
    fn push(&mut self, words: impl IntoIterator<Item = u32>) -> &mut Self {
        self.words.extend(words);
        self
    }

    /// `rd` = the sign extension of `value`.
    fn li(&mut self, rd: u32, value: i32) -> &mut Self {
        let low = (value << 20) >> 20;
        let high = (value.wrapping_sub(low) as u32) >> 12;
        self.push([lui(rd, high), addiw(rd, rd, low)])
    }

    /// Go to the failure when `rs` is not `value` (sign-extended).
    fn expect(&mut self, rs: u32, value: i32) -> &mut Self {
        self.li(T2, value);
        // A placeholder that names the two registers, made a branch by
        // `finish`.
        self.to_failure.push(self.words.len());
        self.push([rs | T2 << 20])
    }

    /// Write `text` to the UART.
    fn print(&mut self, text: &str) -> &mut Self {
        self.li(T0, map::UART_BASE as i32);
        for byte in text.bytes() {
            self.push([addi(T1, ZERO, i32::from(byte)), sb(T1, T0, 0)]);
        }
        self
    }

    /// A write of `value` to the test device.
    fn test_device(&mut self, value: i32) -> &mut Self {
        self.li(T0, map::TEST_BASE as i32);
        self.li(T1, value);
        self.push([sw(T1, T0, 0)])
    }

    /// The program, with its failure: "FAIL" and a power-off.
    fn finish(mut self) -> Vec<u8> {
        let failure = self.words.len();
        for at in std::mem::take(&mut self.to_failure) {
            let word = self.words[at];
            let (rs1, rs2) = (word & 31, word >> 20);
            self.words[at] = bne(rs1, rs2, 4 * (failure - at) as i32);
        }
        self.print("FAIL\n").test_device(0x5555);
        self.push([jal(ZERO, 0)]);
        self.words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect()
    }
}

fn description(dir: &Path, harts: u32, sbi: &[u8]) -> MachineDescription {
    let code = dir.join("code.fd");
    std::fs::write(&code, [0x73, 0, 0x10, 0x10]).unwrap();
    let vars = dir.join("vars.fd");
    std::fs::write(&vars, vec![0xffu8; 256 << 10]).unwrap();
    let sbi_path = dir.join("fw_dynamic.bin");
    std::fs::write(&sbi_path, sbi).unwrap();
    let mut desc: MachineDescription = serde_json::from_value(serde_json::json!({
        "name": "riscv", "arch": "riscv64", "accel": "tcg", "machine": "virt",
        "vcpus": harts, "memory_mib": 64,
        "boot": {"kind": "kernel", "kernel": "", "initrd": null, "cmdline": ""},
        "disks": [], "nics": [], "ports": [],
        "serial_log": dir.join("serial.log"),
    }))
    .unwrap();
    desc.boot = Boot::Firmware {
        boot_menu: false,
        firmware: FirmwareKind::RiscvVirt,
        code,
        vars: Some(vars),
        secure_boot: false,
        bootorder: Vec::new(),
        sbi: Some(sbi_path),
    };
    desc
}

/// Run the machine to its end: why it ended, and its serial log.
fn run(desc: &MachineDescription) -> (ExitReason, String) {
    let vm = crate::build(desc, &NoDevices, false).unwrap();
    let reason = vm.wait();
    let log = std::fs::read(&desc.serial_log).unwrap();
    (reason, String::from_utf8_lossy(&log).into_owned())
}

const OFF: ExitReason = ExitReason::Shutdown(ShutdownReason::GuestShutdown);

/// The registers that the reset ROM hands the SBI firmware, checked by the
/// firmware: `a0` the hart, `a1` the tree, `a2` the `fw_dynamic_info`
/// record that names the first flash bank in S-mode. Every other hart
/// waits in `wfi`.
fn handover(program: &mut Program) {
    // The other harts wait: `wfi` with nothing enabled, for ever.
    program.push([bne(A0, ZERO, 4 * 0x3f0)]);
    program
        .push([lw(T1, A1, 0)])
        .expect(T1, 0xedfe_0dd0_u32 as i32);
    program.push([ld(T1, A2, 0)]).expect(T1, 0x4942_534f);
    program.push([ld(T1, A2, 8)]).expect(T1, 2);
    program
        .push([ld(T1, A2, 16)])
        .expect(T1, map::FLASH_BASE as i32);
    program.push([ld(T1, A2, 24)]).expect(T1, 1);
}

/// Pad the program so that the `wfi` loop of the other harts sits at the
/// word that `handover` branches to.
fn with_parking(program: Vec<u8>) -> Vec<u8> {
    let mut bytes = program;
    assert!(bytes.len() <= 4 * 0x3f0);
    bytes.resize(4 * 0x3f0, 0);
    bytes.extend_from_slice(&WFI.to_le_bytes());
    bytes.extend_from_slice(&jal(ZERO, -4).to_le_bytes());
    bytes
}

#[test]
fn the_reset_rom_hands_the_sbi_firmware_the_tree_and_the_next_stage() {
    for harts in [1, 2] {
        let dir = tempfile::tempdir().unwrap();
        let mut program = Program::default();
        handover(&mut program);
        program.print("OK\n").test_device(0x5555);
        program.push([jal(ZERO, 0)]);
        let desc = description(dir.path(), harts, &with_parking(program.finish()));
        let (reason, log) = run(&desc);
        assert_eq!(log, "OK\n", "{harts} harts");
        assert_eq!(reason, OFF);
    }
}

#[test]
fn the_test_device_resets_the_machine_in_place_and_fails_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut program = Program::default();
    handover(&mut program);
    // A counter 1 MiB past this instruction, in RAM that a reset keeps.
    program.push([auipc(S0, 0x100)]);
    program.push([lw(T1, S0, 0), addi(T1, T1, 1), sw(T1, S0, 0)]);
    program.print("boot\n");
    // The first boot resets; the second fails the machine with code 3.
    program.push([lw(T1, S0, 0), addi(T2, ZERO, 1)]);
    let branch = program.words.len();
    program.push([0]);
    program.test_device(0x7777);
    program.push([jal(ZERO, 0)]);
    let second = program.words.len();
    program.words[branch] = bne(T1, T2, 4 * (second - branch) as i32);
    program.test_device(0x3333 | 3 << 16);
    program.push([jal(ZERO, 0)]);
    let desc = description(dir.path(), 1, &with_parking(program.finish()));
    let (reason, log) = run(&desc);
    assert_eq!(log, "boot\nboot\n");
    assert_eq!(
        reason,
        ExitReason::Error("the guest failed with 3 through the test device".into())
    );
}

#[test]
fn a_description_that_is_not_a_riscv64_virt_machine_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let base = description(dir.path(), 1, &[0x73, 0, 0x10, 0x10]);
    super::validate(&base).unwrap();
    type Change = Box<dyn Fn(&mut MachineDescription)>;
    let cases: Vec<(Change, &str)> = vec![
        (Box::new(|d| d.vcpus = 9), "vcpus in 1..=8"),
        (
            Box::new(|d| {
                d.balloon = Some(vmlab_hv_proto::machine::Balloon {
                    pci: None,
                    target_mib: None,
                })
            }),
            "`balloon` is not a part of the riscv64 virt",
        ),
        (Box::new(|d| d.memory_mib = 32), "out of range"),
        (
            Box::new(|d| d.accel = vmlab_hv_proto::machine::Accel::Kvm),
            "accel must be tcg",
        ),
        (
            Box::new(|d| d.cpu_model = Some("max".into())),
            "`cpu_model`",
        ),
        (
            Box::new(|d| {
                if let Boot::Firmware { sbi, .. } = &mut d.boot {
                    *sbi = None;
                }
            }),
            "SBI firmware",
        ),
        (
            Box::new(|d| {
                if let Boot::Firmware { firmware, .. } = &mut d.boot {
                    *firmware = FirmwareKind::Aavmf;
                }
            }),
            "riscv_virt",
        ),
        // The display is a 2D virtio-gpu (#1442); a keyboard rides the
        // xHCI of the tablet, and USB passthrough stays out (R3).
        (
            Box::new(|d| {
                d.display = Some(Display {
                    device: DisplayDevice::VirtioVga,
                    ..display(at(6))
                })
            }),
            "2D virtio-gpu",
        ),
        (
            Box::new(|d| {
                d.display = Some(Display {
                    rom: Some("/rom".into()),
                    ..display(at(6))
                })
            }),
            "no ROM",
        ),
        // `agx` is the GPU of the apple machine (card GZ2 of phase asahi).
        (
            Box::new(|d| {
                d.display = Some(Display {
                    gpu: Some(vmlab_hv_proto::machine::GpuMode::Agx),
                    render_node: Some("/dev/dri/renderD129".into()),
                    render_device: None,
                    ..display(at(6))
                })
            }),
            "no GPU acceleration",
        ),
        (Box::new(|d| d.usb_keyboard = true), "usb_keyboard"),
        (Box::new(|d| d.usb = Some(at(7))), "`usb`"),
    ];
    for (change, expected) in cases {
        let mut desc = base.clone();
        change(&mut desc);
        let error = super::validate(&desc).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
}

fn at(device: u8) -> PciAddress {
    PciAddress {
        bus: 0,
        device,
        function: 0,
    }
}

/// The display of a riscv64 `virt` machine: a 2D virtio-gpu at `pci`.
fn display(pci: PciAddress) -> Display {
    Display {
        device: DisplayDevice::VirtioGpu,
        gpu: None,
        vram_bytes: vmlab_hv_proto::machine::default_gpu_vram_bytes(),
        render_node: None,
        render_device: None,
        pci,
        rom: None,
        socket: None,
        vnc_socket: None,
    }
}

/// Card #1442 (DESIGN.md V4, R2): the machine takes the display, a 2D
/// virtio-gpu, and the xHCI of the USB tablet and keyboard in the slots
/// the description names, each a function with pin INTA whose interrupt
/// line is the PLIC source of its slot, and serves its display sockets.
#[test]
fn the_display_and_the_xhci_of_the_tablet_and_keyboard_are_pci_functions_on_intx() {
    let dir = tempfile::tempdir().unwrap();
    let mut desc = description(dir.path(), 1, &[0x73, 0, 0x10, 0x10]);
    desc.display = Some(display(at(1)));
    desc.tablet = Some(at(2));
    desc.usb_keyboard = true;
    super::validate(&desc).unwrap();
    let vm = crate::build(&desc, &NoDevices, true).unwrap();
    let handle = vm.handle();
    let shared = handle.shared();
    assert!(shared.vga.lock().is_some(), "the virtio-gpu is the video");
    let xhci = shared.xhci.lock().clone().expect("the xHCI of the tablet");
    {
        let mut root = shared.pci_root.lock();
        // (slot, vendor:device, class code without the revision)
        for (slot, id, class) in [
            (1u8, 0x1050_1af4u32, 0x03_8000u32),
            (2, 0x000d_1b36, 0x0c_0330),
        ] {
            assert_eq!(root.config_read(0, slot, 0, 0), id, "slot {slot}");
            assert_eq!(root.config_read(0, slot, 0, 2) >> 8, class, "slot {slot}");
            // Pin INTA (the interrupt-map of the tree routes it by slot).
            assert_eq!(
                (root.config_read(0, slot, 0, 15) >> 8) & 0xff,
                1,
                "slot {slot}"
            );
        }
        assert_eq!(root.addresses(), vec![(0, 0), (1, 0), (2, 0)]);
    }
    // The tablet and the keyboard are on the root ports of the xHCI.
    use vmlab_hv_devices::usb::{KEYBOARD_PORT, TABLET_PORT};
    let controller = xhci.lock();
    assert!(!controller.port_free(KEYBOARD_PORT), "the keyboard");
    assert!(!controller.port_free(TABLET_PORT + 1), "the tablet");
    drop(controller);
    // The display sockets come up, as for the aarch64 machine.
    let native = dir.path().join("display.sock");
    let rfb = dir.path().join("vnc.sock");
    handle.serve_display(&native, &rfb).unwrap();
    assert!(native.exists() && rfb.exists());
    handle.quit();
    vm.wait();
}

fn sd(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store(3, rs2, rs1, imm)
}

/// `csrrw x0, csr, rs1`.
fn csrw(csr: u16, rs1: u32) -> u32 {
    i_type(0x73, 1, ZERO, rs1, i32::from(csr))
}

const MSCRATCH: u16 = 0x340;
/// The word that the counting guest counts in: 1 MiB into RAM.
const COUNTER: u64 = map::RAM_BASE + 0x10_0000;

/// The program of a hart that arms the CLINT's timer of its hart (so its
/// line is high), gives PLIC source 10 a priority, and then counts in RAM
/// for ever, with the count also in `mscratch`. With the PC of the load
/// that starts the loop.
fn counting_program() -> (Vec<u8>, u64) {
    let mut program = Program::default();
    // `s0` = COUNTER, from the PC of the first word.
    program.push([auipc(S0, 0x100)]);
    program
        .li(T0, (map::CLINT_BASE + 0x4000) as i32)
        .li(T1, 1)
        .push([sw(T1, T0, 0)]);
    program
        .li(T0, (map::PLIC_BASE + 4 * map::UART_SOURCE as u64) as i32)
        .li(T1, 5)
        .push([sw(T1, T0, 0)]);
    let looped = program.words.len();
    program.push([
        ld(T1, S0, 0),
        addi(T1, T1, 1),
        sd(T1, S0, 0),
        csrw(MSCRATCH, T1),
        jal(ZERO, -16),
    ]);
    (program.finish(), map::RAM_BASE + 4 * looped as u64)
}

type Harts = Vec<std::sync::Arc<parking_lot::Mutex<crate::vcpu::emulated::riscv64::Rv64Vcpu>>>;

/// A machine of one hart that runs `counting_program`, on the JIT or the
/// interpreter. Its vmstate disk is a qcow2 file in `dir`.
fn counting(dir: &Path, jit: bool) -> (crate::vm::Vm, Harts, u64) {
    let (program, looped) = counting_program();
    let (vm, harts) = snapshotting(dir, jit, &program);
    (vm, harts, looped)
}

/// A machine of one hart that runs `program`, on the JIT or the
/// interpreter. Its vmstate disk is a qcow2 file in `dir`.
fn snapshotting(dir: &Path, jit: bool, program: &[u8]) -> (crate::vm::Vm, Harts) {
    let desc = description(dir, 1, program);
    let parts = super::assemble(&desc, &NoDevices, super::Options::default()).unwrap();
    for vcpu in &parts.vcpus {
        vcpu.lock().cpu().set_jit(jit);
    }
    let path = dir.join("vmstate.qcow2");
    vmlab_disk::ops::create_qcow2(&path, 16 << 20, None, None).unwrap();
    let image: crate::factory::SharedImage = std::sync::Arc::new(parking_lot::Mutex::new(
        vmlab_disk::open(&path, vmlab_disk::Format::Qcow2, false).unwrap(),
    ));
    let registry = parts.shared.snapshot_registry().unwrap();
    parts
        .shared
        .set_snapshot_registry(std::sync::Arc::new(crate::snapshot::SnapshotRegistry {
            digest: registry.digest,
            disks: vec![crate::snapshot::DiskNode {
                id: "vmstate".into(),
                writable: true,
                vmstate: true,
                image,
            }],
            nodes: Vec::new(),
        }));
    let harts = parts.vcpus.clone();
    let numbered = parts
        .vcpus
        .into_iter()
        .enumerate()
        .map(|(id, vcpu)| (id as u8, vcpu))
        .collect();
    let vm = crate::vm::Vm::from_emulated(parts.shared, numbered, parts.ram).unwrap();
    (vm, harts)
}

fn count(handle: &crate::vm::VmHandle) -> u64 {
    use vm_memory::Bytes;
    handle
        .shared()
        .ram()
        .unwrap()
        .mem
        .read_obj::<u64>(vm_memory::GuestAddress(COUNTER))
        .unwrap()
}

/// Wait, with no time limit, until the guest counted past `at`.
fn counted_past(handle: &crate::vm::VmHandle, at: u64) {
    while count(handle) <= at {
        assert!(
            !handle.shared().exited(),
            "the machine ended at the count {}",
            count(handle)
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn hart_state(
    vcpu: &parking_lot::Mutex<crate::vcpu::emulated::riscv64::Rv64Vcpu>,
) -> vmlab_hv_tcg_rv64::State {
    use crate::vcpu::VcpuBackend;
    match vcpu.lock().state().unwrap() {
        crate::vcpu::VcpuState::Riscv64(state) => *state,
        _ => unreachable!(),
    }
}

/// The saved state of each device of the machine that is no PCI function.
fn device_states(handle: &crate::vm::VmHandle) -> Vec<(String, Vec<u8>)> {
    let mut sections = Vec::new();
    handle
        .shared()
        .riscv
        .get()
        .unwrap()
        .save_sections(&mut sections)
        .unwrap();
    sections.retain(|(key, _)| !key.starts_with("riscv-virt/hart"));
    sections
}

/// E3h and O6 below the control socket: a load puts RAM, the hart with its
/// CSRs, the clock, the PLIC, the CLINT, the RTC, the 16550, fw_cfg and the
/// variables bank back to the save, keeps the run state of the save, and
/// the hart runs on from there on translations, TLBs and compiled code
/// that it built again (D13). With the JIT and on the interpreter.
#[test]
fn a_snapshot_of_the_riscv64_machine_brings_its_harts_devices_and_ram_back() {
    for jit in [true, false] {
        a_snapshot_brings_the_machine_back(jit);
    }
}

fn a_snapshot_brings_the_machine_back(jit: bool) {
    use vmlab_hv_proto::control::RunState;
    let dir = tempfile::tempdir().unwrap();
    let (mut vm, harts, _) = counting(dir.path(), jit);
    let handle = vm.handle();
    vm.start();
    counted_past(&handle, 1000);
    handle.pause().unwrap();
    let hart_at_save = hart_state(&harts[0]);
    let at_save = count(&handle);
    let devices_at_save = device_states(&handle);
    // The pause can fall between the store and the CSR write.
    let mscratch = hart_at_save.csr.mscratch;
    assert!(
        mscratch == at_save || mscratch + 1 == at_save,
        "mscratch {mscratch} follows the count {at_save}"
    );
    // The CLINT holds the timer line of the hart high.
    assert_ne!(hart_at_save.csr.mip & vmlab_hv_tcg_rv64::csr::MTI, 0);
    let keys: Vec<&str> = devices_at_save
        .iter()
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(
        keys,
        [
            "riscv-virt/clock",
            "riscv-virt/host-bridge",
            "riscv-plic",
            "riscv-clint",
            "riscv-goldfish-rtc",
            "uart",
            "fw-cfg",
            "cfi-flash"
        ]
    );
    crate::snapshot::save(&handle, "counted").unwrap();
    assert_eq!(handle.status(), RunState::Paused);

    handle.resume().unwrap();
    counted_past(&handle, at_save + 100_000);
    handle.pause().unwrap();
    assert_ne!(
        device_states(&handle)[0],
        devices_at_save[0],
        "the clock ran"
    );
    crate::snapshot::load(&handle, "counted").unwrap();
    // The save was of a paused machine.
    assert_eq!(handle.status(), RunState::Paused);
    assert_eq!(count(&handle), at_save);
    assert_eq!(
        super::snapshot::SavedHart::of(&hart_state(&harts[0])),
        super::snapshot::SavedHart::of(&hart_at_save)
    );
    assert_eq!(device_states(&handle), devices_at_save);
    assert_eq!(harts[0].lock().cpu().mmu.len(), (0, 0));
    let compiled_at_load = harts[0].lock().cpu().jit_counts().runs;
    assert_eq!(
        compiled_at_load > 0,
        jit,
        "{compiled_at_load} runs of compiled code"
    );

    // The hart runs on from the save, on compiled code again with the JIT.
    handle.resume().unwrap();
    counted_past(&handle, at_save + 1000);
    handle.pause().unwrap();
    assert_eq!(
        harts[0].lock().cpu().jit_counts().runs > compiled_at_load,
        jit
    );
    handle.resume().unwrap();
    handle.quit();
    vm.wait();
}

/// `jalr rd, imm(rs1)`.
fn jalr(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x67, 0, rd, rs1, imm)
}

const MTVEC: u16 = 0x305;
const ECALL: u32 = 0x0000_0073;
/// The page that the stale-code guest jumps to: zero at the save.
const LATE_CODE: u64 = map::RAM_BASE + 0x8_0000;
/// The words after `COUNTER`: the traps the guest took, and the flag that
/// sends it to `LATE_CODE`.
const TRAPS: u64 = COUNTER + 8;
const GO: u64 = COUNTER + 16;

/// The program of a hart that takes every trap at one handler: the handler
/// counts the trap at `TRAPS`, waits for `GO`, clears it and jumps to
/// `LATE_CODE`. The program jumps there at once, where the zero page traps.
fn late_code_program() -> Vec<u8> {
    const S1: u32 = 9;
    let mut program = Program::default();
    // `s0` = COUNTER and `s1` = LATE_CODE, from the PC of the first words.
    program.push([auipc(S0, 0x100), auipc(S1, 0x80), addi(S1, S1, -4)]);
    // mtvec = the handler, 4 words on from this `auipc`.
    program.push([auipc(T0, 0), addi(T0, T0, 4 * 4), csrw(MTVEC, T0)]);
    program.push([jalr(ZERO, S1, 0)]);
    // The handler.
    program.push([ld(T1, S0, 8), addi(T1, T1, 1), sd(T1, S0, 8)]);
    program.push([
        ld(T1, S0, 16),
        bne(T1, ZERO, 8),
        jal(ZERO, -8),
        sd(ZERO, S0, 16),
        jalr(ZERO, S1, 0),
    ]);
    program.finish()
}

fn word(handle: &crate::vm::VmHandle, address: u64) -> u64 {
    use vm_memory::Bytes;
    let ram = handle.shared().ram().unwrap();
    ram.mem
        .read_obj::<u64>(vm_memory::GuestAddress(address))
        .unwrap()
}

fn set_word(handle: &crate::vm::VmHandle, address: u64, value: u64) {
    use vm_memory::Bytes;
    let ram = handle.shared().ram().unwrap();
    ram.mem
        .write_obj(value, vm_memory::GuestAddress(address))
        .unwrap();
}

/// Wait, with no time limit, until the guest took `traps` traps.
fn trapped(handle: &crate::vm::VmHandle, traps: u64) {
    while word(handle, TRAPS) < traps {
        assert!(!handle.shared().exited(), "the machine ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// R3 of the memory spike: a load drops the pages that the snapshot holds
/// no data for, and a dropped page ends the code translated from it. The
/// guest runs code from a page that was zero at the save; after the load
/// it jumps there again and must trap on the zeros, not count on code that
/// the page no longer holds. With the JIT and on the interpreter.
#[test]
fn a_load_on_the_riscv64_machine_runs_no_code_of_a_dropped_page() {
    for jit in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut vm, _harts) = snapshotting(dir.path(), jit, &late_code_program());
        let handle = vm.handle();
        vm.start();
        // The jump to the zero page trapped, and the handler waits.
        trapped(&handle, 1);
        handle.pause().unwrap();
        crate::snapshot::save(&handle, "zero-page").unwrap();

        // Code in the page: count, then trap back to the handler.
        let code: Vec<u8> = [ld(T1, S0, 0), addi(T1, T1, 1), sd(T1, S0, 0), ECALL]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        {
            use vm_memory::Bytes;
            let ram = handle.shared().ram().unwrap();
            ram.mem
                .write_slice(&code, vm_memory::GuestAddress(LATE_CODE))
                .unwrap();
        }
        set_word(&handle, GO, 1);
        handle.resume().unwrap();
        trapped(&handle, 2);
        handle.pause().unwrap();
        assert_eq!(word(&handle, COUNTER), 1, "jit {jit}: the late code ran");

        crate::snapshot::load(&handle, "zero-page").unwrap();
        assert_eq!(word(&handle, TRAPS), 1);
        assert_eq!(word(&handle, LATE_CODE), 0, "jit {jit}: the page is zero");
        set_word(&handle, GO, 1);
        handle.resume().unwrap();
        trapped(&handle, 2);
        handle.pause().unwrap();
        assert_eq!(
            word(&handle, COUNTER),
            0,
            "jit {jit}: the hart ran code of a dropped page"
        );
        handle.resume().unwrap();
        handle.quit();
        vm.wait();
    }
}

/// A load of a name that no disk has, and a load of a deleted snapshot,
/// change nothing: the guest counts on.
#[test]
fn a_snapshot_that_the_riscv64_machine_does_not_have_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut vm, _harts, _) = counting(dir.path(), true);
    let handle = vm.handle();
    vm.start();
    counted_past(&handle, 10);
    assert!(
        crate::snapshot::load(&handle, "none")
            .unwrap_err()
            .is_not_found()
    );
    crate::snapshot::save(&handle, "kept").unwrap();
    crate::snapshot::delete(&handle, "kept").unwrap();
    assert!(crate::snapshot::load(&handle, "kept").is_err());
    let at = count(&handle);
    counted_past(&handle, at + 10);
    handle.quit();
    vm.wait();
}

/// The debug port of the riscv64 machine: pause, the registers, a step,
/// a write of a register that the hart runs on, a CSR, memory by virtual
/// address, the refusals, and a detach that resumes. With the JIT and on
/// the interpreter.
#[test]
fn the_debug_port_reads_steps_and_writes_a_riscv64_hart() {
    for jit in [true, false] {
        the_debug_port_on(jit);
    }
}

fn the_debug_port_on(jit: bool) {
    use vmlab_hv_proto::control::{ErrorCode, Outcome, RunState};
    use vmlab_hv_proto::debug::{
        AddressSpace, Breakpoint, BreakpointKind, DebugRequest, DebugResponse,
    };
    let dir = tempfile::tempdir().unwrap();
    let (mut vm, _harts, looped) = counting(dir.path(), jit);
    let handle = vm.handle();
    vm.start();
    counted_past(&handle, 100);
    let debug = |request| match crate::debug::handle(handle.shared(), request) {
        Outcome::Debug { response } => response,
        other => panic!("{other:?}"),
    };
    let DebugResponse::Status { status } = debug(DebugRequest::Pause) else {
        panic!()
    };
    assert_eq!(status.state, RunState::Paused);
    assert_eq!(status.vcpus, vec![0]);
    let read = |debug: &dyn Fn(DebugRequest) -> DebugResponse| {
        let DebugResponse::Riscv64Registers { registers, .. } =
            debug(DebugRequest::ReadRegisters { vcpu: 0 })
        else {
            panic!()
        };
        registers
    };
    let before = read(&debug);
    assert_eq!(before.x[S0 as usize], COUNTER);
    assert_eq!(before.privilege, 3);
    assert_eq!(before.csr["mhartid"], 0);
    assert!(before.instructions > 100);
    let DebugResponse::Status { status } = debug(DebugRequest::Step { vcpu: 0 }) else {
        panic!()
    };
    assert_eq!(status.state, RunState::Paused);
    let stop = status.stop.unwrap();
    let after = read(&debug);
    assert_eq!(stop.pc, after.pc);
    assert_ne!(after.pc, before.pc);
    assert_eq!(after.instructions, before.instructions + 1);

    // The count goes on from a value that the debugger wrote: step to the
    // load, then set t1 after it.
    let mut steps = 0;
    while read(&debug).pc != looped {
        debug(DebugRequest::Step { vcpu: 0 });
        steps += 1;
        assert!(steps < 8, "the loop has five instructions");
    }
    debug(DebugRequest::Step { vcpu: 0 });
    debug(DebugRequest::SetRegisters {
        vcpu: 0,
        values: [("x6".to_string(), 1 << 40)].into(),
    });
    for _ in 0..3 {
        debug(DebugRequest::Step { vcpu: 0 });
    }
    assert_eq!(count(&handle), (1 << 40) + 1);
    assert_eq!(read(&debug).csr["mscratch"], (1 << 40) + 1);
    let DebugResponse::Memory { data } = debug(DebugRequest::ReadMemory {
        space: AddressSpace::Virtual { vcpu: 0 },
        address: COUNTER,
        length: 8,
    }) else {
        panic!()
    };
    assert_eq!(data, ((1u64 << 40) + 1).to_le_bytes());
    // A CSR takes what the hart holds of the value.
    debug(DebugRequest::SetRegisters {
        vcpu: 0,
        values: [("mepc".to_string(), 0x8000_0003)].into(),
    });
    assert_eq!(read(&debug).csr["mepc"], 0x8000_0002);
    assert!(matches!(
        crate::debug::handle(handle.shared(), DebugRequest::ReadRegisters { vcpu: 1 }),
        Outcome::Error { .. }
    ));
    assert!(matches!(
        crate::debug::handle(
            handle.shared(),
            DebugRequest::AddBreakpoint {
                breakpoint: Breakpoint {
                    address: looped,
                    kind: BreakpointKind::Execute,
                    length: 1,
                }
            }
        ),
        Outcome::Error {
            code: ErrorCode::Unsupported,
            ..
        }
    ));
    let DebugResponse::Status { status } = debug(DebugRequest::Detach { resume: true }) else {
        panic!()
    };
    assert_eq!(status.state, RunState::Running);
    counted_past(&handle, (1 << 40) + 100);
    handle.quit();
    vm.wait();
}

/// Card #2948: the console of a guest does not wait for the disk that holds
/// its serial log.
#[test]
fn the_console_does_not_wait_for_a_disk_that_stands_still() {
    let dir = tempfile::tempdir().unwrap();
    crate::serial_log::stalled::make(&dir.path().join("serial.log"));
    let desc = description(dir.path(), 1, &[0x6f, 0, 0, 0]);
    let parts = super::assemble(&desc, &NoDevices, super::Options::default()).unwrap();
    let bus = parts.shared.mmio_bus();
    crate::serial_log::stalled::check(&desc.serial_log, |byte| {
        bus.write(map::UART_BASE, &[byte]);
    });
}
