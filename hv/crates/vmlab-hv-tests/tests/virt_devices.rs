//! #1226 at S1, without a host asset: the xHCI, the virtio-snd and the AHCI
//! CD-ROM of the emulated aarch64 `virt` machine, driven by a guest.
//!
//! The guest is a program of a few words that runs scripts of device
//! accesses: it waits for a script in a mailbox in its RAM, performs each
//! load, store and poll of it, writes back what it loaded, and prints a dot
//! on the PL011 when the script is done. The test writes the scripts and
//! the DMA structures (rings, contexts, command tables) into the guest's
//! RAM over the debug port of the control socket while the machine is
//! paused, and reads the results back the same way. So the devices see a
//! driver in the guest, through the PCI host, the BARs and DMA, and the
//! test sees the guest's view and the host's (the recorded audio, the
//! control socket's `eject_media` and `change_media`).
//!
//! Sources: the xHCI 1.2 specification, VIRTIO 1.2 (4.1, 2.7, 5.14),
//! AHCI 1.3.1, SATA ATAPI and MMC-6 / SPC-4 for the commands, and the Arm
//! A64 encodings of the guest's instructions. Waits end on what the guest
//! or the host does, or on the end of the process, never on a wall clock.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Capability, Command as Control, ErrorCode, Outcome};
use vmlab_hv_proto::debug::{AddressSpace, DebugRequest, DebugResponse};
use vmlab_hv_tests::process::ManagedChild;

/// The base of RAM of `virt`, and where the program is loaded.
const RAM_BASE: u64 = 0x4000_0000;
/// The PL011 the guest prints a dot on after each script.
const UART: u64 = 0x0900_0000;
/// The ECAM of the PCI host, bus 0.
const ECAM: u64 = 0x40_1000_0000;
/// The 32-bit memory window of the PCI host, where the test puts BARs.
const MMIO32: u64 = 0x1000_0000;
/// The mailbox: the script number asked for at 0, the one done at 4, and
/// the script from 0x40, one 32-byte operation after another.
const MAILBOX: u64 = RAM_BASE + (16 << 20);
const OPS: u64 = MAILBOX + 0x40;
/// Where the test puts DMA structures and buffers.
const DMA: u64 = RAM_BASE + (32 << 20);
const RAM_MIB: u64 = 128;

/// One access of a script.
#[derive(Clone, Copy, Debug)]
enum Op {
    Store8(u64, u8),
    Store16(u64, u16),
    Store32(u64, u32),
    Load8(u64),
    Load16(u64),
    Load32(u64),
    /// Load 32 bits at the address until `value & mask == expected`.
    Poll32 {
        address: u64,
        mask: u32,
        expected: u32,
    },
}

impl Op {
    fn encode(self) -> [u64; 4] {
        match self {
            Op::Store8(a, v) => [1, a, u64::from(v), 0],
            Op::Store16(a, v) => [2, a, u64::from(v), 0],
            Op::Store32(a, v) => [3, a, u64::from(v), 0],
            Op::Load8(a) => [4, a, 0, 0],
            Op::Load16(a) => [5, a, 0, 0],
            Op::Load32(a) => [6, a, 0, 0],
            Op::Poll32 {
                address,
                mask,
                expected,
            } => [7, address, u64::from(expected), u64::from(mask)],
        }
    }

    fn loads(self) -> bool {
        matches!(self, Op::Load8(_) | Op::Load16(_) | Op::Load32(_))
    }
}

/// A64 encodings of the guest's instructions.
mod a64 {
    pub fn movz(rd: u32, imm: u16, hw: u32) -> u32 {
        0xd280_0000 | hw << 21 | u32::from(imm) << 5 | rd
    }
    pub fn movk(rd: u32, imm: u16, hw: u32) -> u32 {
        0xf280_0000 | hw << 21 | u32::from(imm) << 5 | rd
    }
    pub fn load(rd: u32, value: u64) -> [u32; 4] {
        [
            movz(rd, value as u16, 0),
            movk(rd, (value >> 16) as u16, 1),
            movk(rd, (value >> 32) as u16, 2),
            movk(rd, (value >> 48) as u16, 3),
        ]
    }
    /// `LDR Wt, [Xn, #imm]`.
    pub fn ldr_w(rt: u32, rn: u32, imm: u32) -> u32 {
        0xb940_0000 | (imm / 4) << 10 | rn << 5 | rt
    }
    /// `LDR Xt, [Xn, #imm]`.
    pub fn ldr_x(rt: u32, rn: u32, imm: u32) -> u32 {
        0xf940_0000 | (imm / 8) << 10 | rn << 5 | rt
    }
    /// `STR Wt, [Xn, #imm]`.
    pub fn str_w(rt: u32, rn: u32, imm: u32) -> u32 {
        0xb900_0000 | (imm / 4) << 10 | rn << 5 | rt
    }
    /// `STR Xt, [Xn, #imm]`.
    pub fn str_x(rt: u32, rn: u32, imm: u32) -> u32 {
        0xf900_0000 | (imm / 8) << 10 | rn << 5 | rt
    }
    pub fn strb(rt: u32, rn: u32) -> u32 {
        0x3900_0000 | rn << 5 | rt
    }
    pub fn strh(rt: u32, rn: u32) -> u32 {
        0x7900_0000 | rn << 5 | rt
    }
    pub fn ldrb(rt: u32, rn: u32) -> u32 {
        0x3940_0000 | rn << 5 | rt
    }
    pub fn ldrh(rt: u32, rn: u32) -> u32 {
        0x7940_0000 | rn << 5 | rt
    }
    /// `CMP Wn, Wm`.
    pub fn cmp_w(rn: u32, rm: u32) -> u32 {
        0x6b00_001f | rm << 16 | rn << 5
    }
    /// `CMP Xn, Xm`.
    pub fn cmp_x(rn: u32, rm: u32) -> u32 {
        0xeb00_001f | rm << 16 | rn << 5
    }
    /// `CMP Xn, #imm`.
    pub fn cmp_imm(rn: u32, imm: u32) -> u32 {
        0xf100_001f | imm << 10 | rn << 5
    }
    /// `AND Xd, Xn, Xm`.
    pub fn and(rd: u32, rn: u32, rm: u32) -> u32 {
        0x8a00_0000 | rm << 16 | rn << 5 | rd
    }
    /// `ADD Xd, Xn, #imm`.
    pub fn add(rd: u32, rn: u32, imm: u32) -> u32 {
        0x9100_0000 | imm << 10 | rn << 5 | rd
    }
    pub const EQ: u32 = 0;
    pub const NE: u32 = 1;
}

/// A branch to a label, resolved when the program is done.
enum Word {
    Plain(u32),
    /// `B.cond`, `CBZ Xt` or `B`.
    Cond(u32, &'static str),
    Cbz(u32, &'static str),
    B(&'static str),
    Label(&'static str),
}

/// The script runner, as words.
fn program() -> Vec<u8> {
    use Word::*;
    use a64::*;
    let mut words: Vec<Word> = Vec::new();
    let plain = |items: Vec<u32>| items.into_iter().map(Plain).collect::<Vec<_>>();
    words.extend(plain(load(1, MAILBOX).to_vec()));
    words.extend(plain(load(9, UART).to_vec()));
    words.push(Label("wait"));
    words.extend(plain(vec![ldr_w(2, 1, 0), ldr_w(3, 1, 4), cmp_w(2, 3)]));
    words.push(Cond(EQ, "wait"));
    words.push(Plain(add(4, 1, 0x40)));
    words.push(Label("op"));
    words.extend(plain(vec![ldr_x(5, 4, 0), ldr_x(6, 4, 8), ldr_x(7, 4, 16)]));
    words.push(Cbz(5, "end"));
    for (kind, label) in [
        (1, "s8"),
        (2, "s16"),
        (3, "s32"),
        (4, "l8"),
        (5, "l16"),
        (6, "l32"),
    ] {
        words.push(Plain(cmp_imm(5, kind)));
        words.push(Cond(EQ, label));
    }
    words.push(Plain(ldr_x(8, 4, 24)));
    words.push(Label("poll"));
    words.extend(plain(vec![ldr_w(10, 6, 0), and(10, 10, 8), cmp_x(10, 7)]));
    words.push(Cond(NE, "poll"));
    words.push(B("next"));
    for (label, access) in [
        ("s8", strb(7, 6)),
        ("s16", strh(7, 6)),
        ("s32", str_w(7, 6, 0)),
    ] {
        words.push(Label(label));
        words.push(Plain(access));
        words.push(B("next"));
    }
    for (label, access) in [
        ("l8", ldrb(10, 6)),
        ("l16", ldrh(10, 6)),
        ("l32", ldr_w(10, 6, 0)),
    ] {
        words.push(Label(label));
        words.push(Plain(access));
        words.push(Plain(str_x(10, 4, 16)));
        words.push(B("next"));
    }
    words.push(Label("next"));
    words.push(Plain(add(4, 4, 32)));
    words.push(B("op"));
    words.push(Label("end"));
    words.extend(plain(vec![
        str_w(2, 1, 4),
        movz(11, u16::from(b'.'), 0),
        strb(11, 9),
    ]));
    words.push(B("wait"));

    let mut labels = std::collections::HashMap::new();
    let mut at = 0i32;
    for word in &words {
        match word {
            Label(name) => {
                labels.insert(*name, at);
            }
            _ => at += 1,
        }
    }
    let mut out = Vec::new();
    let mut at = 0i32;
    for word in &words {
        let offset = |name: &str| (labels[name] - at) as u32;
        let encoded = match word {
            Label(_) => continue,
            Plain(word) => *word,
            Cond(cond, name) => 0x5400_0000 | (offset(name) & 0x7ffff) << 5 | cond,
            Cbz(rt, name) => 0xb400_0000 | (offset(name) & 0x7ffff) << 5 | rt,
            B(name) => 0x1400_0000 | (offset(name) & 0x3ff_ffff),
        };
        out.extend(encoded.to_le_bytes());
        at += 1;
    }
    out
}

/// A `virt` machine running the script runner.
struct Guest {
    process: ManagedChild,
    client: Client,
    dir: tempfile::TempDir,
    scripts: u32,
    running: bool,
}

impl Drop for Guest {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Guest {
    /// Start `vmlab-hv` built with `testing` on a description with the
    /// script runner as its kernel, `extra` merged in, and `env` set.
    fn start(extra: serde_json::Value, env: &[(&str, PathBuf)]) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("hv-virt-dev-")
            .tempdir()
            .unwrap();
        let kernel = dir.path().join("kernel");
        std::fs::write(&kernel, program()).unwrap();
        let mut description = serde_json::json!({
            "name": "virt-devices", "arch": "aarch64", "accel": "tcg", "machine": "virt",
            "vcpus": 1, "memory_mib": RAM_MIB,
            "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": ""},
            "disks": [], "nics": [], "ports": [],
            "serial_log": dir.path().join("serial.log"),
        });
        for (key, value) in extra.as_object().unwrap() {
            description[key] = value.clone();
        }
        let machine = dir.path().join("machine.json");
        std::fs::write(&machine, serde_json::to_vec(&description).unwrap()).unwrap();
        let control = dir.path().join("control.sock");
        let log = std::fs::File::create(dir.path().join("hv.log")).unwrap();
        let mut command = Command::new(vmlab_hv_tests::hv_binary_with(&["testing"]));
        command
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control)
            .arg("--paused")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log));
        for (key, value) in env {
            command.env(key, value);
        }
        let mut process = ManagedChild::spawn(&mut command).unwrap();
        let client = loop {
            if let Ok(client) = Client::connect(&control) {
                break client;
            }
            assert!(
                process.try_wait().unwrap().is_none(),
                "vmlab-hv ended before its control socket: {}",
                std::fs::read_to_string(dir.path().join("hv.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        Self {
            process,
            client,
            dir,
            scripts: 0,
            running: false,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn diagnostics(&self) -> String {
        format!(
            "hv.log: {}\nserial: {:?}",
            std::fs::read_to_string(self.path("hv.log")).unwrap_or_default(),
            std::fs::read_to_string(self.path("serial.log")).unwrap_or_default()
        )
    }

    fn call(&mut self, command: Control) -> Outcome {
        let outcome = self.client.call(command).unwrap();
        if let Outcome::Error { .. } = &outcome {
            eprintln!("control error: {outcome:?}");
        }
        outcome
    }

    fn ok(&mut self, command: Control) {
        let outcome = self.call(command);
        assert!(
            matches!(outcome, Outcome::Ok { .. }),
            "{outcome:?}: {}",
            self.diagnostics()
        );
    }

    fn pause(&mut self) {
        if self.running {
            self.ok(Control::Pause);
            self.running = false;
        }
    }

    fn resume(&mut self) {
        if !self.running {
            self.ok(Control::Resume);
            self.running = true;
        }
    }

    fn debug(&mut self, request: DebugRequest) -> DebugResponse {
        match self.call(Control::Debug { request }) {
            Outcome::Debug { response } => response,
            other => panic!("{other:?}: {}", self.diagnostics()),
        }
    }

    /// Write `data` into guest RAM at `address`. Pauses the machine.
    fn write(&mut self, address: u64, data: &[u8]) {
        self.pause();
        for (index, chunk) in data.chunks(32 << 10).enumerate() {
            self.debug(DebugRequest::WriteMemory {
                space: AddressSpace::Physical,
                address: address + (index * (32 << 10)) as u64,
                data: chunk.to_vec(),
            });
        }
    }

    /// Read `length` bytes of guest RAM at `address`. Pauses the machine.
    fn read(&mut self, address: u64, length: usize) -> Vec<u8> {
        self.pause();
        let mut out = Vec::with_capacity(length);
        while out.len() < length {
            let part = (length - out.len()).min(32 << 10);
            let DebugResponse::Memory { data } = self.debug(DebugRequest::ReadMemory {
                space: AddressSpace::Physical,
                address: address + out.len() as u64,
                length: part,
            }) else {
                panic!("no memory");
            };
            out.extend(data);
        }
        out
    }

    fn write32(&mut self, address: u64, value: u32) {
        self.write(address, &value.to_le_bytes());
    }

    fn write64(&mut self, address: u64, value: u64) {
        self.write(address, &value.to_le_bytes());
    }

    fn read32(&mut self, address: u64) -> u32 {
        u32::from_le_bytes(self.read(address, 4).try_into().unwrap())
    }

    /// Run `ops` in the guest, and give back what each load read, in order.
    fn run(&mut self, ops: &[Op]) -> Vec<u64> {
        let mut bytes = Vec::with_capacity((ops.len() + 1) * 32);
        for op in ops.iter().map(|op| op.encode()).chain([[0; 4]]) {
            for field in op {
                bytes.extend(field.to_le_bytes());
            }
        }
        self.write(OPS, &bytes);
        self.scripts += 1;
        let number = self.scripts;
        self.write32(MAILBOX, number);
        self.resume();
        // The guest prints a dot when it has run the script.
        loop {
            let dots = std::fs::read(self.path("serial.log"))
                .unwrap_or_default()
                .len();
            if dots >= number as usize {
                break;
            }
            assert!(
                self.process.try_wait().unwrap().is_none(),
                "vmlab-hv ended in script {number} ({ops:x?}): {}",
                self.diagnostics()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        let results = self.read(OPS, ops.len() * 32);
        ops.iter()
            .enumerate()
            .filter(|(_, op)| op.loads())
            .map(|(index, _)| {
                u64::from_le_bytes(
                    results[index * 32 + 16..index * 32 + 24]
                        .try_into()
                        .unwrap(),
                )
            })
            .collect()
    }

    fn load32(&mut self, address: u64) -> u32 {
        self.run(&[Op::Load32(address)])[0] as u32
    }

    fn quit(mut self) {
        self.ok(Control::Quit);
        let status = self.process.wait().unwrap();
        assert!(status.success(), "{status}: {}", self.diagnostics());
    }
}

/// The config space address of `reg` of the function 00:`slot`.0.
fn config(slot: u8, reg: u64) -> u64 {
    ECAM + (u64::from(slot) << 15) + reg
}

/// A PCI function the guest has found and given its BARs.
struct Function {
    /// The memory BARs, by index: their guest-physical addresses.
    bars: [Option<u64>; 6],
}

/// Size each BAR of 00:`slot`.0, place the memory ones in the 32-bit
/// window from `base`, and turn on memory decoding and bus mastering.
fn enable(guest: &mut Guest, slot: u8, base: u64) -> Function {
    let mut probe = Vec::new();
    for bar in 0..6 {
        let at = config(slot, 0x10 + bar * 4);
        probe.extend([Op::Load32(at), Op::Store32(at, !0), Op::Load32(at)]);
    }
    let values = guest.run(&probe);
    let mut bars = [None; 6];
    let mut next = base;
    let mut assign = Vec::new();
    let mut bar = 0;
    while bar < 6 {
        let (original, sized) = (values[bar * 2] as u32, values[bar * 2 + 1] as u32);
        if original & 1 != 0 || sized == 0 {
            // An I/O BAR, which no driver here uses, or none.
            bar += 1;
            continue;
        }
        let wide = (original >> 1) & 3 == 2;
        let size = u64::from(!(sized & !0xf)) + 1;
        next = next.next_multiple_of(size.max(0x1000));
        assign.push(Op::Store32(
            config(slot, 0x10 + bar as u64 * 4),
            next as u32,
        ));
        if wide {
            assign.push(Op::Store32(config(slot, 0x14 + bar as u64 * 4), 0));
        }
        bars[bar] = Some(next);
        next += size;
        bar += if wide { 2 } else { 1 };
    }
    assign.push(Op::Store16(config(slot, 4), 0x6));
    guest.run(&assign);
    Function { bars }
}

fn pci_address(slot: u8) -> serde_json::Value {
    serde_json::json!({"bus": 0, "device": slot, "function": 0})
}

// ---------------------------------------------------------------- xHCI

const XHCI_SLOT: u8 = 3;

/// The xHCI driver of the test, on the DMA area.
struct Xhci {
    op: u64,
    runtime: u64,
    doorbells: u64,
    command: u64,
    command_cycle: u32,
    event: u64,
}

const X_DCBAA: u64 = DMA;
const X_ERST: u64 = DMA + 0x1000;
const X_EVENTS: u64 = DMA + 0x2000;
const X_COMMANDS: u64 = DMA + 0x4000;
const X_DEVICE: u64 = DMA + 0x5000;
const X_INPUT: u64 = DMA + 0x6000;
const X_EP0: u64 = DMA + 0x7000;
const X_BUFFER: u64 = DMA + 0x9000;

impl Xhci {
    fn trb(guest: &mut Guest, address: u64, parameter: u64, status: u32, control: u32) {
        let mut bytes = parameter.to_le_bytes().to_vec();
        bytes.extend(status.to_le_bytes());
        bytes.extend(control.to_le_bytes());
        guest.write(address, &bytes);
    }

    /// Wait for the next event, consume it, and give back its three words.
    fn event(&mut self, guest: &mut Guest) -> (u64, u32, u32) {
        guest.run(&[Op::Poll32 {
            address: self.event + 12,
            mask: 1,
            expected: 1,
        }]);
        let bytes = guest.read(self.event, 16);
        let parameter = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let status = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let control = u32::from_le_bytes(bytes[12..].try_into().unwrap());
        self.event += 16;
        guest.run(&[
            Op::Store32(self.runtime + 0x38, self.event as u32 | 8),
            Op::Store32(self.runtime + 0x3c, 0),
        ]);
        (parameter, status, control)
    }

    /// Run a command and give back its completion event.
    fn command(
        &mut self,
        guest: &mut Guest,
        kind: u32,
        parameter: u64,
        flags: u32,
    ) -> (u64, u32, u32) {
        Xhci::trb(
            guest,
            self.command,
            parameter,
            0,
            kind << 10 | flags | self.command_cycle,
        );
        self.command += 16;
        guest.run(&[Op::Store32(self.doorbells, 0)]);
        let event = self.event(guest);
        assert_eq!((event.2 >> 10) & 63, 33, "a command completion: {event:x?}");
        event
    }
}

/// #1226 G3: the guest resets and runs the xHCI of a `virt` machine whose
/// `usb` makes it the passthrough controller, sees the tablet and the
/// keyboard connected on its root ports, addresses the tablet and reads
/// its device descriptor. The control socket offers hot-plug.
#[test]
fn a_virt_guest_sees_a_usb_device_on_the_passthrough_xhci() {
    let mut guest = Guest::start(
        serde_json::json!({
            "tablet": pci_address(XHCI_SLOT), "usb": pci_address(XHCI_SLOT),
            "usb_keyboard": true,
        }),
        &[],
    );
    assert!(
        guest.client.has_capability(Capability::Hotplug),
        "{:?}",
        guest.client.capabilities()
    );
    let identity = guest.load32(config(XHCI_SLOT, 8));
    assert_eq!(identity >> 8, 0x0c_03_30, "an xHCI's class: {identity:#x}");
    let function = enable(&mut guest, XHCI_SLOT, MMIO32);
    let base = function.bars[0].expect("the xHCI's BAR 0");
    let caps = guest.run(&[
        Op::Load32(base),
        Op::Load32(base + 4),
        Op::Load32(base + 0x10),
        Op::Load32(base + 0x14),
        Op::Load32(base + 0x18),
    ]);
    let caplength = caps[0] & 0xff;
    let ports = (caps[1] >> 24) as u64;
    assert_eq!(caps[2] & 4, 0, "32-byte contexts");
    let mut xhci = Xhci {
        op: base + caplength,
        runtime: base + (caps[4] & !0x1f),
        doorbells: base + (caps[3] & !3),
        command: X_COMMANDS,
        command_cycle: 1,
        event: X_EVENTS,
    };
    let op = xhci.op;
    // Reset the controller, then give it its structures and run it.
    guest.run(&[
        Op::Store32(op, 2),
        Op::Poll32 {
            address: op,
            mask: 2,
            expected: 0,
        },
        Op::Poll32 {
            address: op + 4,
            mask: 1 << 11,
            expected: 0,
        },
    ]);
    guest.write(X_DCBAA, &[0; 0x1000]);
    guest.write(X_EVENTS, &[0; 0x2000]);
    guest.write(X_COMMANDS, &[0; 0x1000]);
    guest.write64(X_ERST, X_EVENTS);
    guest.write32(X_ERST + 8, 256);
    let runtime = xhci.runtime;
    guest.run(&[
        Op::Store32(op + 0x38, 64),
        Op::Store32(op + 0x30, X_DCBAA as u32),
        Op::Store32(op + 0x34, 0),
        Op::Store32(op + 0x18, X_COMMANDS as u32 | 1),
        Op::Store32(op + 0x1c, 0),
        Op::Store32(runtime + 0x28, 1),
        Op::Store32(runtime + 0x30, X_ERST as u32),
        Op::Store32(runtime + 0x34, 0),
        Op::Store32(runtime + 0x38, X_EVENTS as u32),
        Op::Store32(runtime + 0x3c, 0),
        Op::Store32(runtime + 0x20, 2),
        Op::Store32(op, 5),
        Op::Poll32 {
            address: op + 4,
            mask: 1,
            expected: 0,
        },
    ]);
    // The root ports: the keyboard and the tablet are connected.
    let status = guest.run(
        &(0..ports)
            .map(|port| Op::Load32(op + 0x400 + port * 0x10))
            .collect::<Vec<_>>(),
    );
    let connected: Vec<u64> = (0..ports)
        .filter(|port| status[*port as usize] & 1 != 0)
        .map(|port| port + 1)
        .collect();
    assert_eq!(connected.len(), 2, "two connected ports: {status:x?}");
    let tablet_port = *connected.last().unwrap();
    let speed = (status[tablet_port as usize - 1] >> 10) & 0xf;
    // Reset the tablet's port; the controller says it changed.
    guest.run(&[Op::Store32(op + 0x400 + (tablet_port - 1) * 0x10, 0x210)]);
    loop {
        let (parameter, _, control) = xhci.event(&mut guest);
        if (control >> 10) & 63 == 34 && parameter >> 24 == tablet_port {
            break;
        }
    }
    // Enable Slot, then Address Device with the tablet's port and speed.
    let (_, status, control) = xhci.command(&mut guest, 9, 0, 0);
    assert_eq!(status >> 24, 1, "Enable Slot succeeds");
    let slot = control >> 24;
    guest.write64(X_DCBAA + u64::from(slot) * 8, X_DEVICE);
    guest.write(X_DEVICE, &[0; 0x400]);
    guest.write(X_EP0, &[0; 0x1000]);
    let mut input = [0u8; 0x400];
    input[4..8].copy_from_slice(&3u32.to_le_bytes());
    input[0x20..0x24].copy_from_slice(&((speed as u32) << 20 | 1 << 27).to_le_bytes());
    input[0x24..0x28].copy_from_slice(&((tablet_port as u32) << 16).to_le_bytes());
    input[0x44..0x48].copy_from_slice(&(3u32 << 1 | 4 << 3 | 64 << 16).to_le_bytes());
    input[0x48..0x50].copy_from_slice(&(X_EP0 | 1).to_le_bytes());
    guest.write(X_INPUT, &input);
    let (_, status, _) = xhci.command(&mut guest, 11, X_INPUT, slot << 24);
    assert_eq!(status >> 24, 1, "Address Device succeeds");
    // GET_DESCRIPTOR (device) on endpoint 0: setup, data in, status out.
    let setup = u64::from_le_bytes([0x80, 6, 0, 1, 0, 0, 18, 0]);
    Xhci::trb(&mut guest, X_EP0, setup, 8, 2 << 10 | 1 << 6 | 3 << 16 | 1);
    Xhci::trb(&mut guest, X_EP0 + 16, X_BUFFER, 18, 3 << 10 | 1 << 16 | 1);
    Xhci::trb(&mut guest, X_EP0 + 32, 0, 0, 4 << 10 | 1 << 5 | 1);
    guest.write(X_BUFFER, &[0; 64]);
    guest.run(&[Op::Store32(xhci.doorbells + u64::from(slot) * 4, 1)]);
    let (_, status, control) = xhci.event(&mut guest);
    assert_eq!((control >> 10) & 63, 32, "a transfer event");
    assert_eq!(status >> 24, 1, "the transfer succeeds: {status:#x}");
    let descriptor = guest.read(X_BUFFER, 18);
    assert_eq!((descriptor[0], descriptor[1]), (18, 1), "{descriptor:x?}");
    assert_eq!(
        &descriptor[8..12],
        &[0x27, 0x06, 0x01, 0x00],
        "the tablet's vendor and product: {descriptor:x?}"
    );
    guest.quit();
}

// ----------------------------------------------------------- virtio-snd

const SND_SLOT: u8 = 4;
const Q_SIZE: u16 = 16;

/// A split virtqueue in the DMA area.
struct Queue {
    desc: u64,
    avail: u64,
    used: u64,
    notify: u64,
    next_avail: u16,
    next_desc: u16,
}

impl Queue {
    /// Put a chain of (address, length, device-writable) buffers on the
    /// queue and notify the device. Gives back the used index to wait for.
    fn submit(&mut self, guest: &mut Guest, index: u16, buffers: &[(u64, u32, bool)]) -> u16 {
        let head = self.next_desc;
        for (n, (address, length, writable)) in buffers.iter().enumerate() {
            let slot = (head + n as u16) % Q_SIZE;
            let last = n + 1 == buffers.len();
            let mut bytes = address.to_le_bytes().to_vec();
            bytes.extend(length.to_le_bytes());
            let flags = u16::from(!last) | if *writable { 2 } else { 0 };
            bytes.extend(flags.to_le_bytes());
            bytes.extend(((slot + 1) % Q_SIZE).to_le_bytes());
            guest.write(self.desc + u64::from(slot) * 16, &bytes);
        }
        self.next_desc = (head + buffers.len() as u16) % Q_SIZE;
        guest.write(
            self.avail + 4 + u64::from(self.next_avail % Q_SIZE) * 2,
            &head.to_le_bytes(),
        );
        self.next_avail = self.next_avail.wrapping_add(1);
        guest.write(self.avail + 2, &self.next_avail.to_le_bytes());
        guest.run(&[Op::Store16(self.notify, index)]);
        self.next_avail
    }

    /// Wait until the device has used `count` chains.
    fn wait(&self, guest: &mut Guest, count: u16) {
        guest.run(&[Op::Poll32 {
            address: self.used,
            mask: 0xffff_0000,
            expected: u32::from(count) << 16,
        }]);
    }
}

/// A control request on the control queue: its status.
fn snd_control(guest: &mut Guest, queue: &mut Queue, request: &[u8]) -> u32 {
    let (at, reply) = (DMA + 0x8000, DMA + 0x8100);
    guest.write(at, request);
    guest.write(reply, &[0; 16]);
    let count = queue.submit(
        guest,
        0,
        &[(at, request.len() as u32, false), (reply, 4, true)],
    );
    queue.wait(guest, count);
    guest.read32(reply)
}

fn pcm_request(code: u32, stream: u32) -> Vec<u8> {
    let mut bytes = code.to_le_bytes().to_vec();
    bytes.extend(stream.to_le_bytes());
    bytes
}

/// The tone the guest plays: a square wave, distinct in each channel.
fn tone(frames: usize) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(frames * 4);
    for frame in 0..frames {
        let level: i16 = if frame / 24 % 2 == 0 { 12_000 } else { -12_000 };
        pcm.extend(level.to_le_bytes());
        pcm.extend((level / 2).to_le_bytes());
    }
    pcm
}

/// #1226 G4: the guest drives the virtio-snd of a `virt` machine — it
/// negotiates VIRTIO 1, sets up its queues, sets the output stream to
/// 48 kHz stereo S16, prepares and starts it, and queues periods of a
/// tone — and the host's audio backend receives that tone, paced by the
/// machine's clock. With the microphone off no capture stream opens.
#[test]
fn a_virt_guest_plays_a_tone_that_the_host_receives() {
    let dir = tempfile::Builder::new()
        .prefix("hv-virt-snd-")
        .tempdir()
        .unwrap();
    let playback = dir.path().join("playback.pcm");
    let mut guest = Guest::start(
        serde_json::json!({"audio": {
            "device": "virtio_snd", "microphone": false, "pci": pci_address(SND_SLOT),
            "node_name": "vmlab.test.virt", "node_description": "virt virtio-snd",
        }}),
        &[("VMLAB_HV_TEST_AUDIO_PLAYBACK", playback.clone())],
    );
    let identity = guest.load32(config(SND_SLOT, 0));
    assert_eq!(identity, 0x1059_1af4, "a modern virtio-snd: {identity:#x}");
    let function = enable(&mut guest, SND_SLOT, MMIO32 + (16 << 20));
    // The vendor capabilities name the common, notify and device windows.
    let space = guest.run(
        &(0..64)
            .map(|reg| Op::Load32(config(SND_SLOT, reg * 4)))
            .collect::<Vec<_>>(),
    );
    let byte = |offset: usize| (space[offset / 4] >> ((offset % 4) * 8)) as u8;
    let word = |offset: usize| space[offset / 4] as u32;
    let (mut common, mut notify, mut multiplier) = (None, None, 0);
    let mut next = usize::from(byte(0x34));
    while next != 0 {
        if byte(next) == 0x09 {
            let window = function.bars[usize::from(byte(next + 4))].expect("a capability's BAR")
                + u64::from(word(next + 8));
            match byte(next + 3) {
                1 => common = Some(window),
                2 => {
                    notify = Some(window);
                    multiplier = word(next + 16);
                }
                _ => {}
            }
        }
        next = usize::from(byte(next + 1));
    }
    let (common, notify) = (common.expect("common cfg"), notify.expect("notify cfg"));
    // Reset, acknowledge, negotiate VERSION_1 alone.
    guest.run(&[
        Op::Store8(common + 0x14, 0),
        Op::Store8(common + 0x14, 1),
        Op::Store8(common + 0x14, 3),
        Op::Store32(common + 8, 1),
        Op::Store32(common + 0xc, 1),
        Op::Store32(common + 8, 0),
        Op::Store32(common + 0xc, 0),
        Op::Store8(common + 0x14, 0xb),
    ]);
    let status = guest.run(&[Op::Load8(common + 0x14)])[0];
    assert_eq!(status & 8, 8, "FEATURES_OK holds: {status:#x}");
    let mut queues = Vec::new();
    for index in 0..4u16 {
        let base = DMA + 0x10000 + u64::from(index) * 0x1000;
        guest.write(base, &[0; 0x1000]);
        let (desc, avail, used) = (base, base + 0x400, base + 0x800);
        let values = guest.run(&[
            Op::Store16(common + 0x16, index),
            Op::Load16(common + 0x18),
            Op::Load16(common + 0x1e),
        ]);
        assert!(
            values[0] >= u64::from(Q_SIZE),
            "queue {index} size {}",
            values[0]
        );
        guest.run(&[
            Op::Store16(common + 0x18, Q_SIZE),
            Op::Store32(common + 0x20, desc as u32),
            Op::Store32(common + 0x24, 0),
            Op::Store32(common + 0x28, avail as u32),
            Op::Store32(common + 0x2c, 0),
            Op::Store32(common + 0x30, used as u32),
            Op::Store32(common + 0x34, 0),
            Op::Store16(common + 0x1c, 1),
        ]);
        queues.push(Queue {
            desc,
            avail,
            used,
            notify: notify + values[1] * u64::from(multiplier),
            next_avail: 0,
            next_desc: 0,
        });
    }
    guest.run(&[Op::Store8(common + 0x14, 0xf)]);
    let (control, rest) = queues.split_at_mut(1);
    let (control, tx) = (&mut control[0], &mut rest[1]);
    // Stream 0 is the output: 48 kHz, two channels, S16, periods of 256
    // frames in a buffer of four.
    const PERIOD: u32 = 256 * 4;
    let mut params = pcm_request(0x0101, 0);
    params.extend((PERIOD * 4).to_le_bytes());
    params.extend(PERIOD.to_le_bytes());
    params.extend(0u32.to_le_bytes());
    params.extend([2, 5, 7, 0]);
    assert_eq!(
        snd_control(&mut guest, control, &params),
        0x8000,
        "SET_PARAMS"
    );
    assert_eq!(
        snd_control(&mut guest, control, &pcm_request(0x0102, 0)),
        0x8000,
        "PREPARE"
    );
    let pcm = tone(256 * 4);
    let header = DMA + 0x20000;
    guest.write(header, &0u32.to_le_bytes());
    let data = DMA + 0x21000;
    guest.write(data, &pcm);
    let statuses = DMA + 0x30000;
    guest.write(statuses, &[0xff; 64]);
    let mut count = 0;
    for period in 0..4u64 {
        count = tx.submit(
            &mut guest,
            2,
            &[
                (header, 4, false),
                (data + period * u64::from(PERIOD), PERIOD, false),
                (statuses + period * 8, 8, true),
            ],
        );
    }
    assert_eq!(
        snd_control(&mut guest, control, &pcm_request(0x0104, 0)),
        0x8000,
        "START"
    );
    tx.wait(&mut guest, count);
    let status = guest.read(statuses, 32);
    for period in 0..4 {
        assert_eq!(
            u32::from_le_bytes(status[period * 8..period * 8 + 4].try_into().unwrap()),
            0x8000,
            "period {period} played: {status:x?}"
        );
    }
    assert_eq!(
        snd_control(&mut guest, control, &pcm_request(0x0105, 0)),
        0x8000,
        "STOP"
    );
    assert_eq!(
        snd_control(&mut guest, control, &pcm_request(0x0103, 0)),
        0x8000,
        "RELEASE"
    );
    guest.quit();
    let heard = std::fs::read(&playback).unwrap_or_default();
    assert!(
        heard
            .windows(pcm.len())
            .any(|window| window == pcm.as_slice()),
        "the host did not receive the tone: {} bytes recorded",
        heard.len()
    );
    let events =
        std::fs::read_to_string(dir.path().join("playback.pcm.events")).unwrap_or_default();
    assert!(
        events
            .lines()
            .any(|line| line.starts_with("playback 48000 2")),
        "{events}"
    );
    assert!(
        !events.contains("capture"),
        "the microphone is off: {events}"
    );
}

// ---------------------------------------------------------- AHCI CD-ROM

const AHCI_SLOT: u8 = 2;

const A_LIST: u64 = DMA + 0x40000;
const A_FIS: u64 = DMA + 0x40400;
const A_TABLE: u64 = DMA + 0x40800;
const A_DATA: u64 = DMA + 0x41000;

/// The AHCI port 0 of the test.
struct Ahci {
    port: u64,
}

impl Ahci {
    /// Run the ATAPI command `cdb` with `length` bytes coming in by DMA,
    /// and give back the port's task file: the status in the low byte, the
    /// error in the next.
    fn packet(&self, guest: &mut Guest, cdb: [u8; 12], length: u32) -> u32 {
        let mut header = [0u8; 32];
        let prdtl: u32 = u32::from(length > 0);
        header[..4].copy_from_slice(&(5 | 1 << 5 | prdtl << 16).to_le_bytes());
        header[8..16].copy_from_slice(&A_TABLE.to_le_bytes());
        guest.write(A_LIST, &header);
        let mut table = [0u8; 0x100];
        table[0] = 0x27;
        table[1] = 0x80;
        table[2] = 0xa0;
        table[3] = u8::from(length > 0);
        table[5] = (length & 0xff) as u8;
        table[6] = (length >> 8) as u8;
        table[0x40..0x4c].copy_from_slice(&cdb);
        if length > 0 {
            table[0x80..0x88].copy_from_slice(&A_DATA.to_le_bytes());
            table[0x8c..0x90].copy_from_slice(&(length - 1).to_le_bytes());
        }
        guest.write(A_TABLE, &table);
        let port = self.port;
        // The port says the command is over with a D2H register FIS
        // (PxIS.DHRS), whether it succeeded or not.
        let done = guest.run(&[
            Op::Store32(port + 0x10, !0),
            Op::Store32(port + 0x38, 1),
            Op::Poll32 {
                address: port + 0x10,
                mask: 1,
                expected: 1,
            },
            Op::Load32(port + 0x20),
            Op::Load32(port + 0x10),
        ]);
        let (task, status) = (done[0] as u32, done[1] as u32);
        if task & 1 != 0 || status & (1 << 30) != 0 {
            // A task file error halts the command list: stop the port, as
            // AHCI 1.3.1 6.2.2 has a driver do, and start it again.
            guest.run(&[
                Op::Store32(port + 0x18, 1 << 4 | 1 << 2 | 1 << 1),
                Op::Poll32 {
                    address: port + 0x18,
                    mask: 1 << 15,
                    expected: 0,
                },
                Op::Store32(port + 0x30, !0),
                Op::Store32(port + 0x10, !0),
                Op::Store32(port + 0x18, 1 << 4 | 1 << 2 | 1 << 1 | 1),
            ]);
        } else {
            guest.run(&[Op::Poll32 {
                address: port + 0x38,
                mask: 1,
                expected: 0,
            }]);
        }
        task
    }

    /// TEST UNIT READY: the error register, 0 when the drive is ready.
    fn ready(&self, guest: &mut Guest) -> u32 {
        let task = self.packet(guest, [0; 12], 0);
        if task & 1 == 0 { 0 } else { (task >> 8) & 0xff }
    }

    /// READ(10) of the first block of the medium.
    fn first_block(&self, guest: &mut Guest) -> Vec<u8> {
        guest.write(A_DATA, &[0; 2048]);
        let task = self.packet(guest, [0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0], 2048);
        assert_eq!(task & 1, 0, "READ(10) fails: {task:#x}");
        guest.read(A_DATA, 2048)
    }
}

/// The error register of an ATAPI command that ends in a check condition:
/// the sense key in the high nibble, ABRT in bit 2.
fn sense(key: u32) -> u32 {
    key << 4 | 4
}

/// #1226 G6: the guest finds an ATAPI drive on the AHCI of a `virt`
/// machine, reads its medium, ejects it itself (START STOP UNIT), and
/// sees no medium. The host's `change_media` puts another one in, which
/// the guest is told of (a unit attention) and reads, even while the guest
/// prevents removal; `eject_media` takes it out again, and a medium that
/// is no CD-ROM medium is refused with the drive left as it was.
#[test]
fn a_virt_guest_ejects_and_changes_a_cdrom() {
    let dir = tempfile::Builder::new()
        .prefix("hv-virt-cd-")
        .tempdir()
        .unwrap();
    let first = dir.path().join("first.iso");
    std::fs::write(&first, vec![0xa1; 8 * 2048]).unwrap();
    let second = dir.path().join("second.iso");
    std::fs::write(&second, vec![0xb2; 8 * 2048]).unwrap();
    let odd = dir.path().join("odd.iso");
    std::fs::write(&odd, vec![0xc3; 1000]).unwrap();
    let mut guest = Guest::start(
        serde_json::json!({
            "ahci_pci": pci_address(AHCI_SLOT),
            "disks": [
                {"id": "cd0", "bus": "ahci", "port": 0, "cdrom": true, "path": first,
                 "format": "raw", "read_only": true},
                {"id": "cd1", "bus": "ahci", "port": 1, "cdrom": true,
                 "format": "raw", "read_only": true},
            ],
        }),
        &[],
    );
    assert!(guest.client.has_capability(Capability::Media));
    let identity = guest.load32(config(AHCI_SLOT, 8));
    assert_eq!(identity >> 8, 0x01_06_01, "an AHCI's class: {identity:#x}");
    let function = enable(&mut guest, AHCI_SLOT, MMIO32 + (32 << 20));
    let abar = function.bars[5].expect("the AHCI's BAR 5");
    let port = abar + 0x100;
    let found = guest.run(&[
        Op::Store32(abar + 4, 1 << 31),
        Op::Load32(port + 0x24),
        Op::Load32(port + 0x28),
        Op::Load32(port + 0x80 + 0x24),
    ]);
    assert_eq!(found[0], 0xeb14_0101, "an ATAPI signature on port 0");
    assert_eq!(found[1] & 0xf, 3, "a device on port 0: {:#x}", found[1]);
    assert_eq!(found[2], 0xeb14_0101, "an empty drive on port 1 too");
    guest.write(A_LIST, &[0; 0x400]);
    guest.write(A_FIS, &[0; 0x100]);
    guest.run(&[
        Op::Store32(port, A_LIST as u32),
        Op::Store32(port + 4, 0),
        Op::Store32(port + 8, A_FIS as u32),
        Op::Store32(port + 0xc, 0),
        Op::Store32(port + 0x30, !0),
        Op::Store32(port + 0x18, 1 << 4 | 1 << 2 | 1 << 1),
        Op::Store32(port + 0x18, 1 << 4 | 1 << 2 | 1 << 1 | 1),
    ]);
    let ahci = Ahci { port };
    // The first medium: ready, and its first block.
    assert_eq!(ahci.ready(&mut guest), 0);
    assert!(ahci.first_block(&mut guest).iter().all(|b| *b == 0xa1));
    // The guest ejects it: the tray opens, and there is no medium.
    let task = ahci.packet(&mut guest, [0x1b, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0], 0);
    assert_eq!(task & 1, 0, "START STOP UNIT (eject) fails: {task:#x}");
    let error = ahci.ready(&mut guest);
    let error = if error == sense(6) {
        ahci.ready(&mut guest)
    } else {
        error
    };
    assert_eq!(error, sense(2), "no medium after the guest's eject");
    // The host changes the medium: the guest hears of it, then reads it.
    guest.ok(Control::ChangeMedia {
        id: "cd0".into(),
        path: second.clone(),
    });
    assert_eq!(ahci.ready(&mut guest), sense(6), "a unit attention");
    assert_eq!(ahci.ready(&mut guest), 0);
    assert!(ahci.first_block(&mut guest).iter().all(|b| *b == 0xb2));
    // The guest prevents removal; the host changes the medium anyway.
    let task = ahci.packet(&mut guest, [0x1e, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0], 0);
    assert_eq!(task & 1, 0, "PREVENT ALLOW MEDIUM REMOVAL fails: {task:#x}");
    let locked = ahci.packet(&mut guest, [0x1b, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0], 0);
    assert_eq!(locked & 1, 1, "the guest cannot eject a medium it locked");
    guest.ok(Control::ChangeMedia {
        id: "cd0".into(),
        path: first.clone(),
    });
    assert_eq!(ahci.ready(&mut guest), sense(6), "a unit attention");
    assert!(ahci.first_block(&mut guest).iter().all(|b| *b == 0xa1));
    // A medium that is not a whole number of blocks is refused, and the
    // drive keeps the one it has; an unknown drive is not found.
    match guest.call(Control::ChangeMedia {
        id: "cd0".into(),
        path: odd.clone(),
    }) {
        Outcome::Error {
            code: ErrorCode::InvalidArgument,
            ..
        } => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(ahci.ready(&mut guest), 0);
    match guest.call(Control::ChangeMedia {
        id: "cd9".into(),
        path: second.clone(),
    }) {
        Outcome::Error {
            code: ErrorCode::DeviceNotFound,
            ..
        } => {}
        other => panic!("{other:?}"),
    }
    // The host ejects it: the guest sees no medium.
    guest.ok(Control::EjectMedia { id: "cd0".into() });
    assert_eq!(ahci.ready(&mut guest), sense(6), "a unit attention");
    assert_eq!(
        ahci.ready(&mut guest),
        sense(2),
        "no medium after the host's eject"
    );
    // The empty drive takes a medium too.
    guest.ok(Control::ChangeMedia {
        id: "cd1".into(),
        path: second,
    });
    guest.quit();
}

// ---------------------------------------------------------------- NVMe

const NVME_SLOT: u8 = 4;

const N_ASQ: u64 = DMA + 0x80000;
const N_ACQ: u64 = DMA + 0x81000;
const N_SQ: u64 = DMA + 0x82000;
const N_CQ: u64 = DMA + 0x83000;
const N_DATA: u64 = DMA + 0x84000;
const N_LIST: u64 = DMA + 0x90000;

/// The NVMe driver of the test: an admin queue pair and one I/O pair of
/// 16 entries, polled.
struct Nvme {
    regs: u64,
    tails: [u32; 2],
    heads: [u32; 2],
    phases: [u32; 2],
    cid: u16,
}

impl Nvme {
    /// Run one command on queue `qid` and give back its DW0 and status.
    fn command(
        &mut self,
        guest: &mut Guest,
        qid: usize,
        opcode: u8,
        nsid: u32,
        cdw: [u32; 3],
        prp1: u64,
        prp2: u64,
    ) -> (u32, u16) {
        self.cid += 1;
        let mut entry = [0u8; 64];
        entry[0] = opcode;
        entry[2..4].copy_from_slice(&self.cid.to_le_bytes());
        entry[4..8].copy_from_slice(&nsid.to_le_bytes());
        entry[24..32].copy_from_slice(&prp1.to_le_bytes());
        entry[32..40].copy_from_slice(&prp2.to_le_bytes());
        for (i, value) in cdw.iter().enumerate() {
            entry[40 + 4 * i..44 + 4 * i].copy_from_slice(&value.to_le_bytes());
        }
        let (sq, cq) = if qid == 0 {
            (N_ASQ, N_ACQ)
        } else {
            (N_SQ, N_CQ)
        };
        guest.write(sq + u64::from(self.tails[qid]) * 64, &entry);
        self.tails[qid] = (self.tails[qid] + 1) % 16;
        let completion = cq + u64::from(self.heads[qid]) * 16;
        guest.run(&[
            Op::Store32(self.regs + 0x1000 + 8 * qid as u64, self.tails[qid]),
            Op::Poll32 {
                address: completion + 12,
                mask: 1 << 16,
                expected: self.phases[qid] << 16,
            },
        ]);
        let bytes = guest.read(completion, 16);
        self.heads[qid] = (self.heads[qid] + 1) % 16;
        if self.heads[qid] == 0 {
            self.phases[qid] ^= 1;
        }
        guest.run(&[Op::Store32(
            self.regs + 0x1004 + 8 * qid as u64,
            self.heads[qid],
        )]);
        let cid = u16::from_le_bytes([bytes[12], bytes[13]]);
        assert_eq!(cid, self.cid, "the completion of command {}", self.cid);
        (
            u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            u16::from_le_bytes([bytes[14], bytes[15]]) >> 1,
        )
    }
}

/// Card Z10 of phase asahi at S1: a guest finds the NVMe function of a
/// `virt` machine on the PCI host, enables the controller, identifies it
/// and its namespace, makes an I/O queue pair, reads what the image holds,
/// writes over a PRP list and flushes, and the host finds the write in the
/// image file after the machine quits.
#[test]
fn a_virt_guest_reads_and_writes_an_nvme_disk() {
    let dir = tempfile::Builder::new()
        .prefix("hv-virt-nvme-")
        .tempdir()
        .unwrap();
    let image = dir.path().join("disk.raw");
    let pattern = |offset: usize| (offset / 512 * 7 + offset % 512) as u8;
    std::fs::write(&image, (0..1 << 20).map(pattern).collect::<Vec<u8>>()).unwrap();
    let mut guest = Guest::start(
        serde_json::json!({
            "disks": [
                {"id": "nvme-z10", "bus": "nvme", "pci": pci_address(NVME_SLOT),
                 "path": image, "format": "raw", "read_only": false},
            ],
        }),
        &[],
    );
    let identity = guest.run(&[
        Op::Load32(config(NVME_SLOT, 0)),
        Op::Load32(config(NVME_SLOT, 8)),
    ]);
    assert_eq!(identity[0], 0x0010_1b36, "an NVMe function's ids");
    assert_eq!(identity[1] >> 8, 0x01_08_02, "an NVMe function's class");
    let function = enable(&mut guest, NVME_SLOT, MMIO32 + (48 << 20));
    let regs = function.bars[0].expect("the controller's BAR 0");
    let cap = guest.run(&[Op::Load32(regs), Op::Load32(regs + 8)]);
    assert_eq!(cap[0] & 0xffff, 0x7ff, "MQES");
    assert_eq!(cap[1], 0x0001_0400, "NVMe 1.4");
    guest.write(N_ACQ, &[0; 0x1000]);
    guest.write(N_CQ, &[0; 0x1000]);
    guest.run(&[
        Op::Store32(regs + 0x24, 15 << 16 | 15),
        Op::Store32(regs + 0x28, N_ASQ as u32),
        Op::Store32(regs + 0x2c, 0),
        Op::Store32(regs + 0x30, N_ACQ as u32),
        Op::Store32(regs + 0x34, 0),
        Op::Store32(regs + 0x14, 0x0046_0001),
        Op::Poll32 {
            address: regs + 0x1c,
            mask: 3,
            expected: 1,
        },
    ]);
    let mut nvme = Nvme {
        regs,
        tails: [0; 2],
        heads: [0; 2],
        phases: [1; 2],
        cid: 0,
    };
    assert_eq!(
        nvme.command(&mut guest, 0, 0x06, 0, [1, 0, 0], N_DATA, 0),
        (0, 0),
        "identify the controller"
    );
    let controller = guest.read(N_DATA, 4096);
    assert_eq!(
        &controller[4..24],
        b"nvme-z10            ",
        "the serial number"
    );
    assert_eq!(controller[77], 7, "MDTS");
    assert_eq!(
        nvme.command(&mut guest, 0, 0x06, 1, [0, 0, 0], N_DATA, 0),
        (0, 0),
        "identify namespace 1"
    );
    let namespace = guest.read(N_DATA, 16);
    assert_eq!(
        u64::from_le_bytes(namespace[..8].try_into().unwrap()),
        2048,
        "the namespace's blocks"
    );
    assert_eq!(
        nvme.command(&mut guest, 0, 0x05, 0, [1 | 15 << 16, 0b11, 0], N_CQ, 0)
            .1,
        0,
        "create the I/O completion queue"
    );
    assert_eq!(
        nvme.command(
            &mut guest,
            0,
            0x01,
            0,
            [1 | 15 << 16, 1 << 16 | 1, 0],
            N_SQ,
            0
        )
        .1,
        0,
        "create the I/O submission queue"
    );
    // Read blocks 5 and 6: what the image holds.
    assert_eq!(
        nvme.command(&mut guest, 1, 0x02, 1, [5, 0, 1], N_DATA, 0),
        (0, 0)
    );
    assert_eq!(
        guest.read(N_DATA, 1024),
        (5 * 512..7 * 512).map(pattern).collect::<Vec<u8>>()
    );
    // Write 12 KiB at block 100 from three pages, the last two through a
    // PRP list, then flush.
    let written: Vec<u8> = (0..3 * 4096).map(|i| (i * 13 + 1) as u8).collect();
    guest.write(N_DATA, &written);
    let mut list = (N_DATA + 0x1000).to_le_bytes().to_vec();
    list.extend((N_DATA + 0x2000).to_le_bytes());
    guest.write(N_LIST, &list);
    assert_eq!(
        nvme.command(&mut guest, 1, 0x01, 1, [100, 0, 23], N_DATA, N_LIST),
        (0, 0)
    );
    assert_eq!(nvme.command(&mut guest, 1, 0x00, 1, [0; 3], 0, 0), (0, 0));
    // Past the end of the namespace: LBA Out of Range, Do Not Retry.
    assert_eq!(
        nvme.command(&mut guest, 1, 0x02, 1, [2047, 0, 1], N_DATA, 0)
            .1,
        0x4080
    );
    guest.quit();
    let disk = std::fs::read(&image).unwrap();
    assert_eq!(
        &disk[100 * 512..100 * 512 + written.len()],
        written.as_slice()
    );
    assert_eq!(
        disk[99 * 512..100 * 512],
        (99 * 512..100 * 512).map(pattern).collect::<Vec<u8>>()
    );
}
