//! The boot lockstep against QEMU (DESIGN.md O4). `just tcg-a64-boot-lockstep`
//! in `hv/` builds the plugin and runs this.
//!
//! Usage:
//!   a64_boot_lockstep --plugin <a64lock.so> --dir <scratch directory>
//!       --code <AAVMF_CODE.fd> --vars <AAVMF_VARS.fd>
//!       [--qemu <binary>] [--ram-mib N] [--until <text>]
//!       [--max-instructions N] [--resync N] [--ignore <register>]...
//!       [--system core|all] [--key <text>=<bytes>]...
//!       [--disk <template disk.qcow2>] [--silence <seconds>] [--gic 2|3]
//!
//! With `--gic 3` both machines have a GICv3 without an ITS
//! (phase-aarch64-v8x DESIGN.md V13): the leader `gic-version=3,its=off`
//! and ours `"gic": "v3-noits"`. What the CPU interface reads of the pending
//! interrupts (`ICC_IAR*`, `ICC_HPPIR*`, `ICC_RPR_EL1`) is led by the
//! leader as the timer and interrupt status reads are.
//!
//! QEMU boots the firmware at `-smp 1` with the plugin, and our whole `virt`
//! machine follows its stream from the reset. Both start from the same
//! firmware and the same variables (each side gets its own copy), the device
//! tree and the fw_cfg files of the leader, and the same memory map. The
//! files are read from a second QEMU of the same machine over qtest, before
//! the leader starts: its ACPI tables name the PCI functions that it has. Before every
//! instruction the follower compares X0 to X30, SP, PC, PSTATE, V0 to V31,
//! FPSR, FPCR and system registers, and after it the memory writes. The
//! system registers are those of an exception and of the translation
//! (`CORE`), or with `--system all` every one of `oracle::compared`, which
//! makes the leader three times slower.
//!
//! The leader leads for what is not a function of the CPU state:
//! - an interrupt is taken where the stream says. The follower says so when
//!   our interrupt controller does not have it pending there;
//! - a device read takes the value that the leader read. Our device answers
//!   too, and a different answer is a device finding, not a CPU difference;
//! - a read of the counter, of a timer or of the pending interrupts takes
//!   the value of the leader, and our clock follows the counter;
//! - a read of an ID register that differs is a line of the allow-list;
//! - the answer to `HVC` and `SMC` is compared, and a different one is a
//!   finding about the machine.
//!
//! This AAVMF starts no shell by itself. Without a disk it waits for a key,
//! and its boot menu has the shell as the second entry. So the leader gets
//! keys on its serial port: each `--key` is sent when the serial log of the
//! leader holds its text, after the keys before it (`\e` is escape, `\r`
//! return). Without `--key` the keys are those that lead to the shell
//! (`TO_THE_SHELL`), and the last key is sent again from time to time until
//! the run ends. Our machine gets no key of its own: it reads the PL011
//! of the leader, as it reads every device.
//!
//! The run ends when our serial log holds `--until` (default `Shell>`), at
//! `--max-instructions`, or at the first CPU difference with exit code 1.
//! With `--resync N` a CPU difference is printed, our CPU takes the state of
//! the leader, and the run goes on until N differences: one run then shows
//! more than the first defect. The last instructions before a difference go
//! to `last-instructions.txt` in the scratch directory.
//!
//! The run also ends when the leader writes nothing for `--silence` seconds
//! (default 60), or when its QEMU exits. The report says which of the two:
//! the QEMU's exit status, or that it still ran. A guest that waits for a
//! timer with an idle CPU waits in host time (`-icount sleep=on`), so a
//! guest boot needs a longer silence than a firmware boot.
//!
//! The CPU runs the JIT, as the CPU of every machine does unless
//! `VMLAB_HV_JIT=0` (3e DESIGN.md K4): each instruction is a compiled block
//! of one. The report says how many ran compiled.
//!
//! With `--disk` (K4 of 3e, card #1187) the run is a guest boot to agent
//! ready. The leader boots an overlay over the template on virtio-blk, with
//! the agent port `vmlab.agent.0` on virtio-serial, and gets no keys unless
//! `--key` gives them. Our machine has none of those devices: what they
//! answer is a device read that our CPU takes from the leader, and what they
//! write into RAM (DMA) the follower takes from the stream too, which then
//! holds every load from RAM:
//! - before an instruction, each load of the leader from RAM whose bytes are
//!   not those of our RAM writes them into our RAM (a RAM adoption);
//! - before an instruction, an encoding at the physical address of the PC
//!   that is not the leader's is written there (a fetch adoption): code that
//!   a device of the leader read from the disk, such as a program run from
//!   the page cache.
//!
//! A load that crosses a page has one physical address in the stream, that
//! of its first byte: the bytes in the first page are adopted there, and
//! those in the second page at the physical address that our CPU's
//! translation gives the second page. When that changed our RAM, our CPU
//! runs the load again (card #1570: an `LDP` of `/sbin/init`'s loader read
//! a page that only the leader's SD card had written).
//!
//! The stores of every instruction are still compared, so our RAM differs
//! from the leader's only where a device of the leader wrote, and an
//! adoption cannot hide a store of ours that was wrong. A load of ours from
//! another address than the leader's still reads our bytes there, and that
//! is a CPU difference. The harness sends the agent's `hello` on the agent
//! socket of the leader, and the run ends when the agent answers it: agent
//! ready. `--until` is then not used unless it is given.
//!
//! With `--raspi-kernel` (phase raspi RO2, card RC1) the run is a kernel
//! boot of the Pi 4B: QEMU's `raspi4b` boots the kernel with `--raspi-dtb`
//! (the tree of the firmware) and `--append` (its command line), held at
//! EL1 with no PMU, and our Pi 4B machine follows with the tree that QEMU
//! hands its guest, loaded as it is (RF8), on QEMU's CPU (`QEMU_CORTEX_A72`)
//! and QEMU's counter of 62.5 MHz. QEMU starts its CPU 0 in a stub of its
//! own, and ours enters the kernel: the compare starts at the kernel's
//! first instruction, where our CPU takes the registers of the leader that
//! the boot protocol leaves open. Give a tree with one CPU node: the
//! stream is the one of CPU 0, and the kernel releases every CPU of the
//! tree from the spin table, even with `maxcpus=1`, after which the stream
//! of the leader carried the state of its CPU 1 (`just raspi-lockstep`
//! removes the others with `fdtput`). As with `--disk`, the follower takes
//! from the stream what the leader's devices wrote into RAM: the answers
//! of the mailbox, whose values differ by design (the firmware date, the
//! clocks of a Pi 4B, `docs/hwref/raspi4b-devices-oracle.json`). The run ends at the first read of the leader
//! from a device that our machine does not have (`raspi::models`), or when
//! our serial log holds `--until`.
//!
//! `--raspi-board pi3b` (card RC10) runs the same boot on the Pi 3B: QEMU's
//! `raspi3b` with its Cortex-A53 at EL1 leads, and our Pi 3B with 1 GiB
//! follows on `QEMU_CORTEX_A53`. `--counter-hz` gives the counter of the
//! leader, 62.5 MHz by default.
//!
//! `--raspi-sd <raw image>` (card RC11) puts an SD card in the leader, which
//! boots its root from it (`snapshot=on`: QEMU never writes the image). Our
//! machine has no disk: what SDHOST and the DMA engine of the leader
//! answer is a device read, and what they write into RAM is adopted, as
//! with `--disk`. `--past-missing 1` goes past a read of a device that our
//! machine lacks: its answer is taken from the leader as every device read
//! is, each such page is named once, and the run ends at `--until`.
//!
//! `--tlb-trace <text>` (card #1570) keeps, from the moment our serial log
//! holds the text, every `TLBI`, every write of TTBR0_EL1, TTBR1_EL1,
//! TCR_EL1 and CONTEXTIDR_EL1, every `ERET` and every exception of our CPU,
//! and the last 8 Mi stores of eight bytes. At each CPU difference while it
//! keeps them, the follower writes to `--tlb-trace-out` (default
//! `tlb-trace.txt` in the scratch directory) the walk of our PC in our RAM,
//! the entry of our TLB for it, every kept store to a descriptor of that
//! walk, and the kept events.
//!
//! An exception that the leader takes at the fetch of an instruction (an
//! instruction abort) has no record of that instruction: the record after
//! the one before is at the vector. Our CPU then takes it in a step of its
//! own before the compare, as the window lockstep does (card #1570, D1 of
//! RO2: the first fetch of `/sbin/init`'s loader, whose page was not
//! mapped yet).
//!
//! QEMU is the test oracle only (S6). Nothing here is a product path.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vmlab_hv_devices::gic;
use vmlab_hv_proto::machine::{MachineDescription, RaspiBoard};
use vmlab_hv_tcg::Memory;
use vmlab_hv_tcg_aarch64::exec::Access;
use vmlab_hv_tcg_aarch64::oracle::boot::{self, Adopt, DeviceRead, Leader, Record};
use vmlab_hv_tcg_aarch64::oracle::{
    Core, Trace, Vectors, apply_system, compared, normalise, system_difference, system_of,
};
use vmlab_hv_tcg_aarch64::timer::Clock;
use vmlab_hv_tcg_aarch64::{Cpu, Stop, decode, sysreg};
use vmlab_hv_vmm::NoDevices;
use vmlab_hv_vmm::vcpu::{Conduit, Hypercall, HypercallOutcome, Kick, VcpuHost};
use vmlab_hv_vmm::vm::ExitReason;
use vmlab_hv_vmm::{raspi, virt};

type Error = Box<dyn std::error::Error>;

/// The system registers that every run compares: those of an exception,
/// of the translation and of the timers, and the two stack pointers.
const CORE: [&str; 20] = [
    "ESR_EL1",
    "FAR_EL1",
    "ELR_EL1",
    "SPSR_EL1",
    "VBAR_EL1",
    "SCTLR_EL1",
    "TCR_EL1",
    "TTBR0_EL1",
    "TTBR1_EL1",
    "MAIR_EL1",
    "CPACR_EL1",
    "CONTEXTIDR_EL1",
    "TPIDR_EL0",
    "TPIDR_EL1",
    "CNTKCTL_EL1",
    "CNTV_CTL_EL0",
    "CNTV_CVAL_EL0",
    "CNTP_CTL_EL0",
    "SP_EL0",
    "SP_EL1",
];

/// The keys that take AAVMF from its boot manager to its shell, each with
/// the text that the serial log of the leader holds before it is sent.
const TO_THE_SHELL: [(&str, &str); 4] = [
    ("Press any key to enter the Boot Manager Menu", "x"),
    ("EFI Internal Shell", "\\e[B"),
    ("EFI Internal Shell", "\\r"),
    ("any other key to continue", "\\r"),
];
/// The instructions between two keys: the menu draws what a key changed.
const KEY_GAP: u64 = 1 << 21;
/// The last key is sent again after this many instructions, for as long as
/// the run goes on. The shell empties its input when it starts its wait
/// for a key, so a key that came a moment early is lost, and the wait is
/// five seconds of the instruction clock: five billion instructions.
const KEY_REPEAT: u64 = 1 << 24;

/// The instructions that the follower keeps for the report of a difference.
const KEPT: usize = 4096;
/// How long the leader may write nothing before the run gives up, unless
/// `--silence` says.
const SILENCE: Duration = Duration::from_secs(60);

/// What our devices answered differently from those of the leader, by the
/// page of the address.
#[derive(Default)]
struct DeviceFindings {
    pages: BTreeMap<u64, (u64, String)>,
    reads: u64,
}

impl DeviceFindings {
    fn note(&mut self, address: u64, what: String) {
        let entry = self.pages.entry(address >> 12).or_insert((0, what));
        entry.0 += 1;
    }
}

/// The machine as our CPU sees it, with the device reads of the leader.
struct LockHost {
    inner: Arc<dyn VcpuHost>,
    /// The device reads of the instruction that runs now.
    reads: Mutex<VecDeque<DeviceRead>>,
    findings: Mutex<DeviceFindings>,
    exit: Mutex<Option<ExitReason>>,
    reset: AtomicBool,
}

impl VcpuHost for LockHost {
    fn should_run(&self, id: u8) -> bool {
        self.inner.should_run(id)
    }

    fn exited(&self) -> bool {
        self.inner.exited()
    }

    fn park(&self, id: u8) {
        self.inner.park(id);
    }

    fn register(&self, id: u8, kick: Kick) {
        self.inner.register(id, kick);
    }

    fn unregister(&self, id: u8, kick: &Kick) {
        self.inner.unregister(id, kick);
    }

    fn mmio_read(&self, address: u64, data: &mut [u8]) -> bool {
        let mut ours = [0u8; 8];
        let ours = &mut ours[..data.len()];
        let decoded = self.inner.mmio_read(address, ours);
        let leader = {
            let mut reads = self.reads.lock();
            match reads.front() {
                Some(read) if read.address == address && read.size as usize == data.len() => {
                    reads.pop_front()
                }
                _ => None,
            }
        };
        let mut findings = self.findings.lock();
        let Some(leader) = leader else {
            // The leader read memory here, not a device: a flash bank in
            // its array mode. Our answer stands.
            data.copy_from_slice(ours);
            return decoded;
        };
        findings.reads += 1;
        let bytes = leader.value.to_le_bytes();
        data.copy_from_slice(&bytes[..data.len()]);
        if !decoded {
            findings.note(
                address,
                format!("{address:#x}: the leader has a device and we have none"),
            );
        } else if ours != data {
            findings.note(
                address,
                format!(
                    "{address:#x}: we read {:x?} and the leader {:x?}",
                    ours, data
                ),
            );
        }
        true
    }

    fn mmio_write(&self, address: u64, data: &[u8]) -> bool {
        self.inner.mmio_write(address, data)
    }

    fn hypercall(&self, id: u8, call: &Hypercall) -> HypercallOutcome {
        self.inner.hypercall(id, call)
    }

    fn request_exit(&self, reason: ExitReason) {
        *self.exit.lock() = Some(reason);
    }

    fn request_reset(&self) {
        self.reset.store(true, Ordering::SeqCst);
    }

    fn check(&self) -> Option<ExitReason> {
        self.inner.check()
    }
}

/// The registers of one instruction record.
struct Before {
    encoding: u32,
    core: Core,
    vectors: Vectors,
    system: Vec<u64>,
}

struct Arguments {
    qemu: String,
    plugin: PathBuf,
    directory: PathBuf,
    code: PathBuf,
    vars: PathBuf,
    ram_mib: u32,
    until: String,
    max_instructions: u64,
    resync: u64,
    ignore: Vec<String>,
    all: bool,
    /// Read the stream of the leader and run nothing: how fast it is.
    leader_only: bool,
    keys: Vec<(String, Vec<u8>)>,
    /// The template disk of a K4 run (`--disk`).
    disk: Option<PathBuf>,
    /// How long the leader may write nothing (`--silence`).
    silence: Duration,
    /// A kernel boot of the Pi 4B (`--raspi-kernel`, `--raspi-dtb`,
    /// `--append`).
    raspi: Option<boot::RaspiKernel>,
    /// Our board of a raspi run (`--raspi-board`).
    raspi_board: RaspiBoard,
    /// The counter frequency of the leader of a raspi run (`--counter-hz`).
    counter_hz: u64,
    /// A GICv3 on both sides (`--gic 3`).
    gicv3: bool,
    /// Go past a read of a device that our raspi machine lacks, taking the
    /// leader's answer as for every device, and list each such page
    /// (`--past-missing 1`, card RC11).
    past_missing: bool,
    /// Keep the trace of the translation from the moment our serial log
    /// holds this text (`--tlb-trace`, card #1570), and write it here
    /// (`--tlb-trace-out`).
    tlb_trace: Option<String>,
    tlb_trace_out: Option<PathBuf>,
}

/// Why the stream of the leader ended: its QEMU exited, or it still runs
/// and wrote nothing for `silence`.
fn leader_end(leader: &mut Leader, silence: Duration) -> Result<String, Error> {
    Ok(match leader.exited()? {
        Some(status) => format!("the QEMU of the leader exited ({status})"),
        None => format!(
            "the QEMU of the leader still ran and wrote nothing for {} s",
            silence.as_secs()
        ),
    })
}

/// The bytes of a key argument: `\e` is escape and `\r` return.
fn key_bytes(text: &str) -> Vec<u8> {
    text.replace("\\e", "\x1b")
        .replace("\\r", "\r")
        .into_bytes()
}

fn arguments() -> Result<Arguments, Error> {
    let mut parsed = Arguments {
        qemu: "qemu-system-aarch64".into(),
        plugin: PathBuf::new(),
        directory: PathBuf::new(),
        code: PathBuf::new(),
        vars: PathBuf::new(),
        ram_mib: 1024,
        until: "Shell>".into(),
        max_instructions: u64::MAX,
        resync: 0,
        past_missing: false,
        ignore: Vec::new(),
        all: false,
        leader_only: false,
        keys: Vec::new(),
        disk: None,
        silence: SILENCE,
        raspi: None,
        raspi_board: RaspiBoard::Pi4b,
        counter_hz: 62_500_000,
        gicv3: false,
        tlb_trace: None,
        tlb_trace_out: None,
    };
    let (mut raspi_kernel, mut raspi_dtb, mut append) = (None, None, String::new());
    let mut raspi_sd = None;
    let mut raspi_board = String::from("pi4b");
    let mut keys_given = false;
    let mut until_given = false;
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| format!("{name} needs a value"))?;
        match name.as_str() {
            "--qemu" => parsed.qemu = value,
            "--plugin" => parsed.plugin = value.into(),
            "--dir" => parsed.directory = value.into(),
            "--code" => parsed.code = value.into(),
            "--vars" => parsed.vars = value.into(),
            "--ram-mib" => parsed.ram_mib = value.parse()?,
            "--until" => {
                until_given = true;
                parsed.until = value;
            }
            "--disk" => parsed.disk = Some(value.into()),
            "--raspi-kernel" => raspi_kernel = Some(PathBuf::from(value)),
            "--raspi-dtb" => raspi_dtb = Some(PathBuf::from(value)),
            "--raspi-sd" => raspi_sd = Some(PathBuf::from(value)),
            "--past-missing" => parsed.past_missing = value == "1",
            "--tlb-trace" => parsed.tlb_trace = Some(value),
            "--tlb-trace-out" => parsed.tlb_trace_out = Some(value.into()),
            "--append" => append = value,
            "--raspi-board" => raspi_board = value,
            "--counter-hz" => parsed.counter_hz = value.parse()?,
            "--max-instructions" => parsed.max_instructions = value.parse()?,
            "--resync" => parsed.resync = value.parse()?,
            "--silence" => parsed.silence = Duration::from_secs(value.parse()?),
            "--ignore" => parsed.ignore.push(value),
            "--gic" => {
                parsed.gicv3 = match value.as_str() {
                    "2" => false,
                    "3" => true,
                    _ => return Err("--gic is 2 or 3".into()),
                }
            }
            "--system" => parsed.all = value == "all",
            "--leader-only" => parsed.leader_only = value == "1",
            "--key" => {
                keys_given = true;
                // An empty value: the leader gets no key.
                if let Some((text, bytes)) = value.split_once('=') {
                    parsed.keys.push((text.to_string(), key_bytes(bytes)));
                }
            }
            _ => return Err(format!("unknown argument {name}").into()),
        }
    }
    if parsed.disk.is_some() && !until_given {
        parsed.until = String::new();
    }
    if let Some(kernel) = raspi_kernel {
        let (board, leader, ram_mib) = match raspi_board.as_str() {
            "pi4b" => (RaspiBoard::Pi4b, "raspi4b", 2048),
            "pi3b" => (RaspiBoard::Pi3b, "raspi3b", 1024),
            _ => return Err("--raspi-board is pi4b or pi3b".into()),
        };
        parsed.raspi = Some(boot::RaspiKernel {
            kernel,
            dtb: raspi_dtb.ok_or("--raspi-kernel needs --raspi-dtb")?,
            append,
            board: leader.into(),
            sd: raspi_sd,
        });
        parsed.raspi_board = board;
        parsed.ram_mib = ram_mib;
        if !until_given {
            parsed.until = "VFS: Unable to mount root fs".into();
        }
        // The kernel needs no key, and no firmware.
        return if parsed.plugin.as_os_str().is_empty() || parsed.directory.as_os_str().is_empty() {
            Err("give --plugin and --dir".into())
        } else {
            Ok(parsed)
        };
    }
    if !keys_given && parsed.disk.is_none() {
        parsed.keys = TO_THE_SHELL
            .iter()
            .map(|(text, bytes)| (text.to_string(), key_bytes(bytes)))
            .collect();
    }
    for (name, path) in [
        ("--plugin", &parsed.plugin),
        ("--dir", &parsed.directory),
        ("--code", &parsed.code),
        ("--vars", &parsed.vars),
    ] {
        if path.as_os_str().is_empty() {
            return Err(format!("give {name}").into());
        }
    }
    Ok(parsed)
}

/// The bytes that a list of writes leaves, by address.
fn written(writes: impl Iterator<Item = (u64, u128, usize)>) -> BTreeMap<u64, u8> {
    let mut bytes = BTreeMap::new();
    for (address, value, size) in writes {
        for (index, byte) in value.to_le_bytes()[..size.min(16)].iter().enumerate() {
            bytes.insert(address.wrapping_add(index as u64), *byte);
        }
    }
    bytes
}

fn name_of(encoding: u32) -> String {
    decode(encoding).map_or_else(
        || "an undefined word".to_string(),
        |decoded| decoded.record.name().to_string(),
    )
}

/// What the follower took into its RAM from the loads and the fetches of
/// the leader (`--disk`): memory that a device of the leader wrote.
#[derive(Default)]
struct RamAdoptions {
    loads: u64,
    bytes: u64,
    fetches: u64,
    /// The adoptions by page of 4 KiB.
    pages: BTreeMap<u64, u64>,
}

/// The physical page of the PC, kept while the virtual page and the
/// translation registers of the records stay the same, and dropped at a
/// `TLBI`: a TLB of one entry, for the fetch adoption.
#[derive(Default)]
struct FetchPage {
    entry: Option<(u64, u64, u64)>,
}

/// A value that changes with the translation registers of a record and the
/// exception level.
fn translation_key(before: &Before) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    before.system.hash(&mut hasher);
    (before.core.cpsr & 0xc).hash(&mut hasher);
    hasher.finish()
}

/// `TLBI` of any kind: `SYS` with CRn 8.
fn is_tlbi(word: u32) -> bool {
    word & 0xfff8_f000 == 0xd508_8000
}

/// The RAM of our machine.
/// Whether `size` bytes at `address` are in the RAM `(base, bytes)`.
fn in_ram(address: u64, size: u64, ram: (u64, u64)) -> bool {
    address >= ram.0
        && address
            .checked_add(size)
            .is_some_and(|end| end <= ram.0 + ram.1)
}

/// Write the bytes of each RAM load of the leader into our RAM where ours
/// are other bytes.
fn adopt_loads<M: Memory>(
    cpu: &mut Cpu<M>,
    loads: &[DeviceRead],
    ram_bytes: (u64, u64),
    adopted: &mut RamAdoptions,
) {
    for load in loads {
        // The bytes in the page of the address: those of a second page
        // are at another physical address (`adopt_crossing`).
        let size = (load.size as usize)
            .min(16)
            .min(in_page(load.address, load.size));
        if size == 0 || !in_ram(load.address, size as u64, ram_bytes) {
            continue;
        }
        let theirs = &load.value.to_le_bytes()[..size];
        let mut ours = [0u8; 16];
        if cpu.memory.read(load.address, &mut ours[..size]).is_err() || ours[..size] == *theirs {
            continue;
        }
        if cpu.memory.write(load.address, theirs).is_ok() {
            adopted.loads += 1;
            adopted.bytes += size as u64;
            *adopted.pages.entry(load.address >> 12).or_default() += 1;
        }
    }
}

/// The bytes of an access of `size` bytes at `address` that are in the
/// page of `address`.
fn in_page(address: u64, size: u32) -> usize {
    (0x1000 - (address & 0xfff) as usize).min(size as usize)
}

/// Write the bytes of a load of the leader that crosses a page into our RAM
/// where they are in the second page: at the physical address of the page
/// after the one of our CPU's load whose first byte has the leader's
/// physical address. Whether our RAM changed.
fn adopt_crossing<M: Memory>(
    cpu: &mut Cpu<M>,
    loads: &[DeviceRead],
    accesses: &[Access],
    ram_bytes: (u64, u64),
    adopted: &mut RamAdoptions,
) -> bool {
    let mut changed = false;
    for load in loads {
        let size = (load.size as usize).min(16);
        let first = in_page(load.address, load.size);
        if first >= size {
            continue;
        }
        let Some(ours) = accesses.iter().find(|access| {
            !access.write
                && usize::from(access.bytes) == size
                && cpu.physical_address(access.address) == Some(load.address)
        }) else {
            continue;
        };
        let Some(second) = cpu.physical_address((ours.address | 0xfff).wrapping_add(1)) else {
            continue;
        };
        let theirs = &load.value.to_le_bytes()[first..size];
        if !in_ram(second, theirs.len() as u64, ram_bytes) {
            continue;
        }
        let mut now = [0u8; 16];
        let now = &mut now[..theirs.len()];
        if cpu.memory.read(second, now).is_err() || now == theirs {
            continue;
        }
        if cpu.memory.write(second, theirs).is_ok() {
            adopted.loads += 1;
            adopted.bytes += theirs.len() as u64;
            *adopted.pages.entry(second >> 12).or_default() += 1;
            changed = true;
        }
    }
    changed
}

/// Write the encoding of the leader at the physical address of the PC when
/// ours is another one.
fn adopt_fetch<M: Memory>(
    cpu: &mut Cpu<M>,
    before: &Before,
    page: &mut FetchPage,
    ram_bytes: (u64, u64),
    adopted: &mut RamAdoptions,
) {
    let pc = before.core.pc;
    let key = translation_key(before);
    let physical = match page.entry {
        Some((virtual_page, entry_key, physical_page))
            if virtual_page == pc >> 12 && entry_key == key =>
        {
            physical_page << 12 | (pc & 0xfff)
        }
        _ => {
            page.entry = None;
            let Some(physical) = cpu.physical_address(pc) else {
                return;
            };
            page.entry = Some((pc >> 12, key, physical >> 12));
            physical
        }
    };
    if !in_ram(physical, 4, ram_bytes) {
        return;
    }
    let mut ours = [0u8; 4];
    if cpu.memory.read(physical, &mut ours).is_err() || u32::from_le_bytes(ours) == before.encoding
    {
        return;
    }
    if cpu
        .memory
        .write(physical, &before.encoding.to_le_bytes())
        .is_ok()
    {
        adopted.fetches += 1;
        *adopted.pages.entry(physical >> 12).or_default() += 1;
    }
}

/// The stores of eight bytes that `TlbTrace` keeps, the last ones.
const STORES_KEPT: usize = 1 << 23;

/// The trace of the translation of our CPU (`--tlb-trace`, card #1570):
/// what changes a translation or the address space, and the stores that
/// can be a descriptor, from a point of the boot on.
struct TlbTrace {
    /// Kept from now on.
    on: bool,
    /// Events: the instruction count, the PC and what happened.
    events: Vec<(u64, u64, String)>,
    /// Stores of eight bytes: the instruction count, the PC, the physical
    /// address (the virtual one where our TLB has no entry for it) and the
    /// value.
    stores: VecDeque<(u64, u64, u64, u64)>,
    /// The dumps written so far.
    dumps: u32,
}

impl TlbTrace {
    fn new() -> Self {
        Self {
            on: false,
            events: Vec::new(),
            stores: VecDeque::new(),
            dumps: 0,
        }
    }

    /// Note what the instruction `encoding` at `pc` did, with the registers
    /// `x` before it, as our CPU `cpu` left it after it.
    fn note<M: Memory>(
        &mut self,
        count: u64,
        pc: u64,
        encoding: u32,
        x: &[u64; 31],
        cpu: &Cpu<M>,
        accesses: &[Access],
    ) {
        if !self.on {
            return;
        }
        let rt = (encoding & 31) as usize;
        let value = if rt == 31 { 0 } else { x[rt] };
        let regs = &cpu.state.system.regs;
        if is_tlbi(encoding) {
            self.events
                .push((count, pc, format!("{} {value:#x}", name_of(encoding))));
        } else if let Some(name) = match encoding & !31 {
            0xd518_2000 => Some("TTBR0_EL1"),
            0xd518_2020 => Some("TTBR1_EL1"),
            0xd518_2040 => Some("TCR_EL1"),
            0xd518_d020 => Some("CONTEXTIDR_EL1"),
            _ => None,
        } {
            self.events
                .push((count, pc, format!("MSR {name}, {value:#x}")));
        } else if encoding == 0xd69f_03e0 {
            self.events.push((
                count,
                pc,
                format!(
                    "ERET to {:#x}, PSTATE {:#x}",
                    cpu.state.pc(),
                    cpu.state.cpsr()
                ),
            ));
        }
        if let Some(taken) = cpu.taken {
            self.events.push((count, pc, Self::exception(&taken, regs)));
        }
        for access in accesses.iter().filter(|access| access.write) {
            // The physical address, from the entry that the store used.
            let address = cpu
                .tlb_entry(access.address)
                .1
                .map_or(access.address, |entry| {
                    entry.phys | (access.address & 0xfff)
                });
            let halves = match access.bytes {
                8 => 1,
                16 => 2,
                _ => 0,
            };
            for half in 0..halves {
                if self.stores.len() == STORES_KEPT {
                    self.stores.pop_front();
                }
                self.stores.push_back((
                    count,
                    pc,
                    address + half * 8,
                    (access.value >> (half * 64)) as u64,
                ));
            }
        }
    }

    /// An exception of our CPU, as an event.
    fn exception(taken: &vmlab_hv_tcg_aarch64::exec::Taken, regs: &[u64]) -> String {
        format!(
            "exception from {:#x} to {:#x}: {:?}, ESR_EL1 {:#x}, FAR_EL1 {:#x}",
            taken.from,
            taken.to,
            taken.cause,
            regs[sysreg::reg::ESR_EL1],
            regs[sysreg::reg::FAR_EL1]
        )
    }

    /// Note an exception that our CPU took in a step of its own: an
    /// interrupt where the leader took one, or a fault at a fetch.
    fn note_taken<M: Memory>(&mut self, count: u64, cpu: &Cpu<M>) {
        if let (true, Some(taken)) = (self.on, cpu.taken) {
            self.events.push((
                count,
                taken.from,
                Self::exception(&taken, &cpu.state.system.regs),
            ));
        }
    }

    /// The dump at a CPU difference: the walk of our PC in our RAM, our
    /// TLB entry for it, the kept stores to the descriptors of that walk,
    /// and every kept event. What is short goes to standard output too.
    fn dump<M: Memory>(&mut self, cpu: &mut Cpu<M>, count: u64, found: &[String]) -> String {
        self.dumps += 1;
        let pc = cpu.state.pc();
        let regs = &cpu.state.system.regs;
        let mut text = format!(
            "== dump {} at the CPU difference after {count} instructions\n\
             our PC {pc:#x}, PSTATE {:#x}, TTBR0_EL1 {:#x}, TTBR1_EL1 {:#x}, TCR_EL1 {:#x}\n",
            self.dumps,
            cpu.state.cpsr(),
            regs[sysreg::reg::TTBR0_EL1],
            regs[sysreg::reg::TTBR1_EL1],
            regs[sysreg::reg::TCR_EL1],
        );
        for line in found {
            text.push_str(&format!("  ours / leader: {line}\n"));
        }
        let (asid, entry) = cpu.tlb_entry(pc);
        text.push_str(&format!(
            "our TLB looks up with ASID {asid:#x}; its entry for the PC: {entry:x?}\n"
        ));
        if let Some(fast) = cpu.fast_tlb() {
            for level in [0, 1] {
                text.push_str(&format!(
                    "  fast TLB, level {level}, read: {:x?}\n",
                    fast.lookup(level, false, pc, 4)
                ));
            }
        }
        let (descriptors, physical) = cpu.walk_trace(pc);
        text.push_str(&format!(
            "the walk of the PC in our RAM now: {physical:x?}\n"
        ));
        for (level, (address, value)) in descriptors.iter().enumerate() {
            text.push_str(&format!(
                "  descriptor {level} at {address:#x}: {value:#x}\n"
            ));
        }
        for (address, _) in &descriptors {
            let kept: Vec<_> = self
                .stores
                .iter()
                .filter(|store| store.2 == *address)
                .collect();
            text.push_str(&format!(
                "kept stores to {address:#x} (of {} kept, the first after {} instructions): {}\n",
                self.stores.len(),
                self.stores.front().map_or(0, |store| store.0),
                kept.len()
            ));
            for (at, pc, _, value) in kept {
                text.push_str(&format!("  after {at} at {pc:#x}: {value:#x}\n"));
            }
        }
        let short = text.clone();
        text.push_str(&format!("events ({}):\n", self.events.len()));
        for (at, pc, what) in &self.events {
            text.push_str(&format!("{at} {pc:#x} {what}\n"));
        }
        print!("{short}");
        text
    }
}

/// A frame of the guest agent protocol (guest/agent-proto, v2): the magic,
/// the length of the payload, the kind, the channel and the payload.
fn agent_frame(kind: u8, channel: u32, payload: &[u8]) -> Vec<u8> {
    let mut frame = b"VMLB".to_vec();
    frame.extend((payload.len() as u32).to_le_bytes());
    frame.push(kind);
    frame.extend(channel.to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// The first whole frame of the agent in `bytes`: its kind, channel and
/// payload.
fn first_agent_frame(bytes: &[u8]) -> Option<(u8, u32, &[u8])> {
    let start = bytes.windows(4).position(|window| window == b"VMLB")?;
    let frame = &bytes[start..];
    if frame.len() < 13 {
        return None;
    }
    let length = u32::from_le_bytes(frame[4..8].try_into().unwrap()) as usize;
    let channel = u32::from_le_bytes(frame[9..13].try_into().unwrap());
    let payload = frame.get(13..13 + length)?;
    Some((frame[8], channel, payload))
}

/// The `hello` of the host, which the agent answers when it is ready.
fn agent_hello() -> Vec<u8> {
    agent_frame(
        0,
        0,
        br#"{"cmd":"hello","proto_version":2,"token":"vmlab-k4"}"#,
    )
}

/// How often the hello goes again while the agent has not answered. The
/// agent does not answer a hello that reached the port before it opened it
/// (a plain QEMU boot of debian-13, card #1187: no answer to the first, an
/// answer to the one sent again on the same connection), so the run ends
/// up to this many instructions after the agent is ready: about a quarter of
/// a guest second.
const HELLO_REPEAT: u64 = 1 << 28;

fn main() -> Result<(), Error> {
    let arguments = arguments()?;
    match run(&arguments) {
        Ok(true) => Ok(()),
        Ok(false) => std::process::exit(1),
        Err(error) => Err(error),
    }
}

/// `true`: the run reached its end without a CPU difference.
fn run(arguments: &Arguments) -> Result<bool, Error> {
    let directory = &arguments.directory;
    // Each side writes its own copy of the variables.
    let leader_vars = directory.join("leader-vars.fd");
    let our_vars = directory.join("follower-vars.fd");
    if arguments.raspi.is_none() {
        std::fs::copy(&arguments.vars, &leader_vars)?;
        std::fs::copy(&arguments.vars, &our_vars)?;
    }
    let serial = directory.join("follower-serial.log");
    let _ = std::fs::remove_file(&serial);
    // The leader writes an overlay over the template, never the template.
    let guest = match &arguments.disk {
        Some(template) => {
            let overlay = directory.join("leader-disk.qcow2");
            let _ = std::fs::remove_file(&overlay);
            let status = std::process::Command::new("qemu-img")
                .args(["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b"])
                .arg(template)
                .arg(&overlay)
                .status()?;
            if !status.success() {
                return Err(format!("qemu-img create failed: {status}").into());
            }
            Some(boot::GuestDisk { disk: overlay })
        }
        None => None,
    };
    // The RAM of the machine: at 0 on a Raspberry Pi, above the flash on
    // `virt`.
    let ram_base = if arguments.raspi.is_some() {
        0
    } else {
        virt::map::RAM_BASE
    };
    let mut ram_bytes = (ram_base, u64::from(arguments.ram_mib) << 20);
    // The Pi 3B's peripherals are inside its 1 GiB, from 0x3f00_0000: a
    // load of the leader there is no RAM to adopt (card #1570).
    if arguments.raspi.is_some() && arguments.raspi_board == RaspiBoard::Pi3b {
        ram_bytes.1 = ram_bytes.1.min(raspi::b1::PERIPHERAL_BASE);
    }

    let compared: Vec<_> = compared()
        .into_iter()
        .filter(|register| arguments.all || CORE.contains(&register.qemu))
        .filter(|register| !arguments.ignore.iter().any(|name| name == register.qemu))
        .collect();
    let options = boot::Options {
        qemu: arguments.qemu.clone(),
        plugin: arguments.plugin.clone(),
        directory: directory.clone(),
        cpu: boot::K4_LEADER_CPU.into(),
        ram_mib: arguments.ram_mib,
        code: arguments.code.clone(),
        vars: leader_vars,
        system: compared
            .iter()
            .map(|register| register.qemu.to_string())
            .collect(),
        gicv3: arguments.gicv3,
        window: None,
        guest: guest.clone(),
        raspi: arguments.raspi.clone(),
    };
    let dtb = boot::dump_device_tree(&options)?;
    let host: Arc<Mutex<Option<Arc<LockHost>>>> = Arc::default();
    let slot = host.clone();
    let wrap = move |inner: Arc<dyn VcpuHost>| -> Arc<dyn VcpuHost> {
        let lock = Arc::new(LockHost {
            inner,
            reads: Mutex::default(),
            findings: Mutex::default(),
            exit: Mutex::default(),
            reset: AtomicBool::new(false),
        });
        *slot.lock() = Some(lock.clone());
        lock
    };
    let (description, parts) = match &arguments.raspi {
        Some(kernel) => {
            let tree = directory.join("follower.dtb");
            std::fs::write(&tree, &dtb)?;
            let description: MachineDescription = serde_json::from_value(serde_json::json!({
                "name": "lockstep", "arch": "aarch64", "accel": "tcg",
                "machine": {"raspi": arguments.raspi_board}, "vcpus": 1,
                "memory_mib": arguments.ram_mib,
                "boot": {"kind": "kernel", "kernel": kernel.kernel, "initrd": null,
                         "cmdline": "", "dtb": tree},
                "disks": [], "nics": [], "ports": [],
                "serial_log": serial,
            }))?;
            let parts = raspi::assemble(
                &description,
                raspi::Options {
                    host: Some(Box::new(wrap)),
                    // The CPU and the counter of the leader.
                    model: Some(match arguments.raspi_board {
                        // QEMU has no Pi 5 (RO5): `--raspi-board` does not take it.
                        board if raspi::is_b3(board) => {
                            unreachable!("QEMU has no board of B3 to lead")
                        }
                        board if raspi::is_b2(board) => &sysreg::QEMU_CORTEX_A72,
                        _ => &sysreg::QEMU_CORTEX_A53,
                    }),
                    counter_frequency: Some(arguments.counter_hz),
                },
            )?;
            (description, parts)
        }
        None => virt_follower(
            arguments,
            &options,
            &dtb,
            &serial,
            &our_vars,
            Box::new(wrap),
        )?,
    };
    let host = host.lock().clone().expect("the machine wrapped its host");
    run_with(
        arguments,
        options,
        description,
        parts,
        host,
        guest,
        ram_bytes,
        compared,
    )
}

/// The `virt` machine of a firmware boot, on the firmware inputs of the
/// leader.
fn virt_follower(
    arguments: &Arguments,
    options: &boot::Options,
    dtb: &[u8],
    serial: &std::path::Path,
    our_vars: &std::path::Path,
    wrap: virt::HostWrapper,
) -> Result<(MachineDescription, virt::Assembled), Error> {
    let fw_cfg_files = boot::capture_fw_cfg(options)?;
    let description: MachineDescription = serde_json::from_value(serde_json::json!({
        "name": "lockstep", "arch": "aarch64", "accel": "tcg", "machine": "virt",
        "vcpus": 1, "memory_mib": arguments.ram_mib,
        "boot": {"kind": "firmware", "firmware": "aavmf", "code": arguments.code, "vars": our_vars},
        "disks": [], "nics": [], "ports": [],
        "serial_log": serial,
        // The leader counts its time from here. The clock is read through
        // the device, so the value of the leader is what the guest sees.
        "rtc_base": "2020-01-01T00:00:00Z",
        "gic": if arguments.gicv3 { "v3-noits" } else { "v2" },
    }))?;
    let parts = virt::assemble(
        &description,
        &NoDevices,
        virt::Options {
            dtb: Some(dtb.to_vec()),
            host: Some(wrap),
            // The CPU of the leader, with its PMU in the ACPI tables.
            model: Some(&sysreg::QEMU_CORTEX_A53),
            performance_interrupt: Some(virt::map::QEMU_PMU_GSIV),
            // The firmware reads these through DMA, into memory.
            fw_cfg_files: Some(fw_cfg_files),
        },
    )?;
    Ok((description, parts))
}

/// The lockstep of the leader of `options` and our machine `parts`.
#[allow(clippy::too_many_arguments)]
fn run_with(
    arguments: &Arguments,
    options: boot::Options,
    description: MachineDescription,
    parts: virt::Assembled,
    host: Arc<LockHost>,
    guest: Option<boot::GuestDisk>,
    ram_bytes: (u64, u64),
    compared: Vec<vmlab_hv_tcg_aarch64::oracle::Compared>,
) -> Result<bool, Error> {
    let directory = &arguments.directory;
    // The registers of the interrupt controller that this thread sees are
    // those of the CPU 0.
    gic::set_current_cpu(0);
    let cell = parts.vcpus[0].clone();
    let mut vcpu = cell.lock();
    vcpu.cpu().clock = Clock::Manual(0);
    vcpu.cpu().log_accesses(true);
    // The leader leads the interrupts: our CPU takes one only where the
    // stream says, through `irq` and `fiq`. A CPU of a machine reads the
    // lines of its machine before every block (card C13), which took an
    // interrupt that our controller had pending where the leader took none
    // (K4 of 3e, card J8: at an `ISB` after `MSR DAIFClr`). The lines still
    // tell the GIC's level to the checks below.
    vcpu.cpu().lines = None;

    let mut leader = Leader::start(&options)?;
    let silence = arguments.silence;
    // The serial port of the leader, for its keys.
    let mut keyboard = {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match std::os::unix::net::UnixStream::connect(options.serial_socket()) {
                Ok(stream) => break stream,
                Err(error) if Instant::now() > deadline => return Err(error.into()),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    };
    // What the leader writes to its serial port is in its log file. A
    // thread empties the socket, so that the leader never waits for a
    // reader: it waits in the middle of a write once the socket is full,
    // and then writes no record while the follower waits for one (the
    // kernel of the Pi 4B, whose early console writes from the start,
    // stopped after 279 bytes).
    {
        use std::io::Read;
        let mut drain = keyboard.try_clone()?;
        std::thread::spawn(move || {
            let mut sink = [0u8; 4096];
            while matches!(drain.read(&mut sink), Ok(count) if count > 0) {}
        });
    }
    let mut key = 0;
    let mut key_at = 0u64;
    let next_instruction = |leader: &mut Leader,
                            reads: &mut Vec<DeviceRead>,
                            loads: &mut Vec<DeviceRead>,
                            writes: &mut Vec<(u64, u128, usize)>,
                            discontinuities: &mut Vec<(u32, u64, u64)>|
     -> Result<Option<Before>, Error> {
        loop {
            match leader.next(silence)? {
                None => return Ok(None),
                Some(Record::Read(read)) => reads.push(read),
                Some(Record::Load(load)) => loads.push(load),
                Some(Record::Trace(Trace::Write {
                    address,
                    size,
                    low,
                    high,
                })) => writes.push((
                    address,
                    u128::from(low) | u128::from(high) << 64,
                    size as usize,
                )),
                Some(Record::Trace(Trace::Discontinuity {
                    kind,
                    from_pc,
                    to_pc,
                })) => discontinuities.push((kind, from_pc, to_pc)),
                Some(Record::Trace(Trace::Instruction {
                    encoding,
                    core,
                    vectors,
                    system,
                })) => {
                    return Ok(Some(Before {
                        encoding,
                        core,
                        vectors: vectors.ok_or("the stream has no vector registers")?,
                        system,
                    }));
                }
            }
        }
    };

    let (mut reads, mut loads, mut writes, mut discontinuities) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut adopted = RamAdoptions::default();
    let mut fetch_page = FetchPage::default();
    let mut tlb_trace = TlbTrace::new();
    let tlb_trace_out = arguments
        .tlb_trace_out
        .clone()
        .unwrap_or_else(|| directory.join("tlb-trace.txt"));
    let mut tlb_dumps = String::new();
    // The agent port of the leader (`--disk`): the hello goes out at once
    // and waits in the socket until the agent opens its port.
    let mut agent = match &guest {
        Some(_) => {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut stream = loop {
                match std::os::unix::net::UnixStream::connect(options.agent_socket()) {
                    Ok(stream) => break stream,
                    Err(error) if Instant::now() > deadline => return Err(error.into()),
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            {
                use std::io::Write;
                stream.write_all(&agent_hello())?;
            }
            stream.set_nonblocking(true)?;
            Some(stream)
        }
        None => None,
    };
    let mut agent_bytes: Vec<u8> = Vec::new();
    let mut hello_at = 0u64;
    let mut agent_answer: Option<String> = None;
    let Some(mut current) = next_instruction(
        &mut leader,
        &mut reads,
        &mut loads,
        &mut writes,
        &mut discontinuities,
    )?
    else {
        return Err("the leader wrote no instruction".into());
    };
    // A raspi leader runs its own stub first: the runs meet at the kernel's
    // first instruction, where our CPU takes what the boot protocol leaves
    // open (X4, the return address, the flags) from the leader.
    if arguments.raspi.is_some() {
        let entry = vcpu.cpu().state.pc();
        let mut skipped = 0u64;
        while current.core.pc != entry {
            reads.clear();
            loads.clear();
            writes.clear();
            discontinuities.clear();
            current = next_instruction(
                &mut leader,
                &mut reads,
                &mut loads,
                &mut writes,
                &mut discontinuities,
            )?
            .ok_or("the leader never reached the kernel entry")?;
            skipped += 1;
        }
        println!(
            "the leader reached the kernel entry {entry:#x} after {skipped} instructions of its stub"
        );
        let mut found = Core::of(&vcpu.cpu().state).difference(&current.core);
        let mut theirs = current.system.clone();
        normalise(&mut theirs, &compared, &current.core);
        found.extend(system_difference(
            &compared,
            &system_of(&vcpu.cpu().state, &compared),
            &theirs,
        ));
        for line in &found {
            println!("  at the entry, taken from the leader: {line}");
        }
        let state = &mut vcpu.cpu().state;
        if !current.core.apply(state) {
            return Err(
                "a PSTATE of the leader at the kernel entry that our CPU does not have".into(),
            );
        }
        current.vectors.apply(state);
        apply_system(state, &compared, &theirs);
    }

    let start = Instant::now();
    let mut instructions = 0u64;
    if arguments.leader_only {
        while instructions < arguments.max_instructions
            && next_instruction(
                &mut leader,
                &mut reads,
                &mut loads,
                &mut writes,
                &mut discontinuities,
            )?
            .is_some()
        {
            instructions += 1;
            reads.clear();
            loads.clear();
            writes.clear();
            discontinuities.clear();
        }
        println!(
            "the leader alone: {instructions} instructions, {:.2} million a second; {}",
            instructions as f64 / start.elapsed().as_secs_f64() / 1e6,
            leader_end(&mut leader, silence)?
        );
        return Ok(true);
    }
    let mut differences = 0u64;
    let mut by_record: BTreeMap<String, u64> = BTreeMap::new();
    let mut interrupts = 0u64;
    let mut interrupts_not_pending = 0u64;
    let mut exceptions = 0u64;
    let mut calls = 0u64;
    let mut call_findings: BTreeMap<String, u64> = BTreeMap::new();
    let mut counters = 0u64;
    let mut timed = 0u64;
    let mut identity: BTreeMap<u16, (u64, u64, u64)> = BTreeMap::new();
    let mut resets = 0u64;
    let mut kept: VecDeque<(u64, u32)> = VecDeque::with_capacity(KEPT);
    let mut last_write_check = true;
    let mut reached = false;
    // The pages of the devices that our raspi machine lacks and the run went
    // past (`--past-missing`).
    let mut missing = std::collections::BTreeSet::new();
    let mut ended = "the stream of the leader ended";
    // Why the stream ended: the QEMU of the leader exited, or went silent.
    let mut stream_end = String::new();
    // Loads run again after a page of a crossing load was adopted.
    let mut crossings = 0u64;
    // Exceptions that the leader took at the fetch of an instruction.
    let mut fetch_aborts = 0u64;

    'run: loop {
        // The state before the instruction.
        let mut found = {
            let state = &vcpu.cpu().state;
            let mut found = Core::of(state).difference(&current.core);
            found.extend(Vectors::of(state).difference(&current.vectors));
            let mut theirs = current.system.clone();
            normalise(&mut theirs, &compared, &current.core);
            found.extend(system_difference(
                &compared,
                &system_of(state, &compared),
                &theirs,
            ));
            found
        };
        if !last_write_check {
            found.push("the memory writes of the instruction differ (above)".into());
            last_write_check = true;
        }
        if !found.is_empty() {
            differences += 1;
            let (pc, encoding) = kept.back().copied().unwrap_or((0, 0));
            *by_record.entry(name_of(encoding)).or_default() += 1;
            println!(
                "CPU difference {differences} after {instructions} instructions, after {} ({encoding:08x}) at {pc:#x}; ours / leader:",
                name_of(encoding)
            );
            for line in &found {
                println!("  {line}");
            }
            // The RAM loads of the leader in that instruction, and what our
            // RAM holds there now (card #1570).
            for load in &loads {
                let size = (load.size as usize).min(16);
                let mut ours = [0u8; 16];
                let read = vcpu
                    .cpu()
                    .memory
                    .read(load.address, &mut ours[..size])
                    .is_ok();
                println!(
                    "  the leader loaded {:#x} from {:#x} ({size} bytes); our RAM there now: {}",
                    load.value,
                    load.address,
                    if read {
                        format!("{:x?}", &ours[..size])
                    } else {
                        "not RAM".into()
                    }
                );
            }
            let mut text = String::new();
            for (pc, encoding) in &kept {
                text.push_str(&format!("{pc:#x} {encoding:08x} {}\n", name_of(*encoding)));
            }
            std::fs::write(directory.join("last-instructions.txt"), text)?;
            if tlb_trace.on {
                tlb_dumps.push_str(&tlb_trace.dump(vcpu.cpu(), instructions, &found));
                std::fs::write(&tlb_trace_out, &tlb_dumps)?;
                println!(
                    "the trace of the translation is in {}",
                    tlb_trace_out.display()
                );
            }
            if differences > arguments.resync {
                ended = "a CPU difference";
                break 'run;
            }
            let state = &mut vcpu.cpu().state;
            if !current.core.apply(state) {
                ended = "a PSTATE of the leader that our CPU does not have";
                break 'run;
            }
            current.vectors.apply(state);
            let mut theirs = current.system.clone();
            normalise(&mut theirs, &compared, &current.core);
            apply_system(state, &compared, &theirs);
        }
        if kept.len() == KEPT {
            kept.pop_front();
        }
        kept.push_back((current.core.pc, current.encoding));

        // What the leader did in this instruction, up to its next one.
        reads.clear();
        loads.clear();
        writes.clear();
        discontinuities.clear();
        let next = next_instruction(
            &mut leader,
            &mut reads,
            &mut loads,
            &mut writes,
            &mut discontinuities,
        )?;
        // A load of the leader from a device of our raspi machine is a read
        // of that device, whose answer is led as the leader's device reads
        // are: QEMU's raspi3b has no ASB at 0x3f00_a000 and reads 0 there
        // as memory, where our power manager's ASB answers its ID (card
        // #1565; the first difference of RO2's run 1 of card #1570).
        let led: Vec<DeviceRead> = if arguments.raspi.is_some() {
            loads
                .iter()
                .filter(|load| {
                    !in_ram(load.address, u64::from(load.size), ram_bytes)
                        && raspi::models_on(arguments.raspi_board, load.address)
                })
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        if !reads.is_empty() || !led.is_empty() {
            *host.reads.lock() = reads.iter().chain(&led).copied().collect();
        }
        // RO2 of phase raspi ends at the first device that this machine
        // does not have.
        if arguments.raspi.is_some() && arguments.past_missing {
            for read in &reads {
                if !raspi::models_on(arguments.raspi_board, read.address)
                    && missing.insert(read.address >> 12)
                {
                    println!(
                        "the leader reads {:#x} at {:#x}, a device that this machine lacks: \
                         its answer is taken, and the run goes on",
                        read.address, current.core.pc
                    );
                }
            }
        } else if arguments.raspi.is_some()
            && let Some(read) = reads
                .iter()
                .find(|read| !raspi::models_on(arguments.raspi_board, read.address))
        {
            println!(
                "the leader reads {:#x} at {:#x}, a device that this machine lacks",
                read.address, current.core.pc
            );
            reached = true;
            ended = "the first read of a device that this machine lacks";
            break 'run;
        }

        // What a device of the leader wrote into RAM, as far as this
        // instruction reads it.
        if guest.is_some() || arguments.raspi.is_some() {
            let cpu = vcpu.cpu();
            adopt_fetch(cpu, &current, &mut fetch_page, ram_bytes, &mut adopted);
            adopt_loads(cpu, &loads, ram_bytes, &mut adopted);
        }

        // A load of the leader that crosses a page: our CPU may run the
        // instruction again (`adopt_crossing`), from the state before it.
        let crossing = (guest.is_some() || arguments.raspi.is_some())
            && reads.is_empty()
            && writes.is_empty()
            && loads
                .iter()
                .any(|load| in_page(load.address, load.size) < (load.size as usize).min(16));
        let before_crossing = crossing.then(|| vcpu.cpu().state.clone());

        // Our instruction.
        let cpu = vcpu.cpu();
        cpu.irq = false;
        cpu.fiq = false;
        match cpu.step() {
            Ok(()) | Err(Stop::Halt | Stop::WaitEvent) => {}
            Err(Stop::Hypercall {
                conduit,
                immediate,
                pc,
            }) => {
                calls += 1;
                let call = Hypercall {
                    conduit: match conduit {
                        vmlab_hv_tcg_aarch64::Conduit::Hvc => Conduit::Hvc,
                        vmlab_hv_tcg_aarch64::Conduit::Smc => Conduit::Smc,
                    },
                    immediate,
                    arguments: std::array::from_fn(|n| cpu.state.x(n)),
                };
                match host.hypercall(0, &call) {
                    HypercallOutcome::Return(values) => {
                        for (n, value) in values.into_iter().enumerate() {
                            cpu.state.set_x(n, value);
                        }
                    }
                    HypercallOutcome::Refused => cpu.refuse_hypercall(pc),
                }
            }
            Err(Stop::Unimplemented { pc, record }) => {
                println!("our CPU has no instruction {record:?} yet, at {pc:#x}");
                differences += 1;
                ended = "an instruction that our CPU does not have";
                break 'run;
            }
            Err(stop) => return Err(format!("our CPU stopped: {stop:?}").into()),
        }
        if cpu.taken.is_some() {
            exceptions += 1;
        }
        if is_tlbi(current.encoding) {
            fetch_page.entry = None;
        }
        instructions += 1;
        let left = if reads.is_empty() && led.is_empty() {
            VecDeque::new()
        } else {
            std::mem::take(&mut *host.reads.lock())
        };
        if let Some(read) = left.front() {
            host.findings.lock().note(
                read.address,
                format!(
                    "{:#x}: the leader read a device in {} at {:#x} and we did not",
                    read.address,
                    name_of(current.encoding),
                    current.core.pc
                ),
            );
        }

        // The memory writes. The leader does not report every kind of
        // write (`DC ZVA`), so only an instruction that it reports is
        // compared.
        let mut accesses: Vec<Access> = cpu.take_accesses();
        if let Some(state) = before_crossing
            && cpu.taken.is_none()
            && !accesses.iter().any(|access| access.write)
            && adopt_crossing(cpu, &loads, &accesses, ram_bytes, &mut adopted)
        {
            crossings += 1;
            cpu.state = state;
            if let Err(stop) = cpu.step() {
                return Err(format!("our CPU stopped in a load run again: {stop:?}").into());
            }
            accesses = cpu.take_accesses();
        }
        tlb_trace.note(
            instructions,
            current.core.pc,
            current.encoding,
            &current.core.x,
            cpu,
            &accesses,
        );
        let same = accesses
            .iter()
            .filter(|access| access.write)
            .map(|access| (access.address, access.value, usize::from(access.bytes)))
            .eq(writes.iter().copied());
        if !writes.is_empty() && !same {
            let ours = written(
                accesses
                    .iter()
                    .filter(|access| access.write)
                    .map(|access| (access.address, access.value, usize::from(access.bytes))),
            );
            let theirs = written(writes.iter().copied());
            if ours != theirs {
                println!(
                    "memory writes of {} ({:08x}) at {:#x} differ: ours {:x?}, the leader {:x?}",
                    name_of(current.encoding),
                    current.encoding,
                    current.core.pc,
                    ours,
                    theirs
                );
                last_write_check = false;
            }
        }

        // The interrupts that the leader took after the instruction.
        for (kind, from, to) in discontinuities.iter().copied() {
            if kind != 1 {
                continue;
            }
            interrupts += 1;
            vcpu.drive_timer();
            let lines = vcpu.lines();
            let fiq = to & 0x180 == 0x100;
            let line = if fiq { &lines.fiq } else { &lines.irq };
            if !line.level() {
                // The timer of the leader fired: bring our clock to the
                // deadline of ours.
                if let Some(deadline) = vcpu.cpu().timer_deadline() {
                    vcpu.cpu().clock = Clock::Manual(deadline);
                    vcpu.drive_timer();
                }
            }
            if !line.level() {
                interrupts_not_pending += 1;
                if interrupts_not_pending <= 8 {
                    println!(
                        "the leader took an interrupt at {from:#x} that our interrupt controller does not have pending"
                    );
                }
            }
            let cpu = vcpu.cpu();
            cpu.irq = !fiq;
            cpu.fiq = fiq;
            let stepped = cpu.step();
            cpu.irq = false;
            cpu.fiq = false;
            let _ = cpu.take_accesses();
            tlb_trace.note_taken(instructions, cpu);
            if stepped.is_err() || cpu.taken.is_none_or(|taken| taken.to != to) {
                println!(
                    "the leader took an interrupt from {from:#x} to {to:#x}, and our CPU did not: {:?}, PSTATE {:#x}",
                    cpu.taken,
                    cpu.state.cpsr()
                );
            }
        }

        // The machine ended, or reset.
        if host.exit.lock().is_some() {
            ended = "the guest powered the machine off";
            break 'run;
        }
        if host.reset.swap(false, Ordering::SeqCst) {
            resets += 1;
            // The reset takes each vCPU.
            drop(vcpu);
            parts.reset().map_err(|e| format!("reset: {e}"))?;
            vcpu = cell.lock();
            vcpu.cpu().clock = Clock::Manual(0);
            vcpu.cpu().lines = None;
        }

        let Some(next) = next else {
            stream_end = format!("; {}", leader_end(&mut leader, silence)?);
            break 'run;
        };

        // What the leader leads.
        let cpu = vcpu.cpu();
        match boot::adoption(current.encoding) {
            Some(Adopt::Counter(rt)) => {
                counters += 1;
                cpu.state.set_x(rt, next.core.x[rt]);
                cpu.clock = Clock::Manual(next.core.x[rt]);
            }
            Some(Adopt::Timed(rt)) => {
                if cpu.state.x(rt) != next.core.x[rt] {
                    timed += 1;
                    cpu.state.set_x(rt, next.core.x[rt]);
                }
            }
            Some(Adopt::Identity(rt, encoding)) => {
                let (ours, theirs) = (cpu.state.x(rt), next.core.x[rt]);
                if ours != theirs && cpu.taken.is_none() {
                    if boot::reports_pmu(encoding, theirs) && !boot::reports_pmu(encoding, ours) {
                        println!(
                            "the leader reports a PMU in {} ({theirs:#x}) and our CPU none: the guest's PMU accesses will differ",
                            boot::register_name(encoding)
                        );
                    }
                    identity.entry(encoding).or_insert((ours, theirs, 0)).2 += 1;
                    cpu.state.set_x(rt, theirs);
                }
            }
            Some(Adopt::Call) => {
                let function = current.core.x[0];
                for n in 0..4 {
                    let (ours, theirs) = (cpu.state.x(n), next.core.x[n]);
                    if ours != theirs && cpu.state.pc() == next.core.pc {
                        *call_findings
                            .entry(format!(
                                "call {function:#x}: we answer x{n}={ours:#x} and the leader {theirs:#x}"
                            ))
                            .or_default() += 1;
                        cpu.state.set_x(n, theirs);
                    }
                }
            }
            None => {}
        }
        // The leader took an exception at the fetch of the next instruction
        // (an instruction abort): it has no record of its own, and the next
        // record is at the vector. Our CPU takes it in its next step, before
        // the compare (D1 of RO2, card #1570).
        if cpu.taken.is_none()
            && cpu.state.pc() != next.core.pc
            && discontinuities
                .iter()
                .any(|(kind, from, _)| *kind == 2 && *from == cpu.state.pc())
        {
            fetch_aborts += 1;
            cpu.irq = false;
            cpu.fiq = false;
            if let Err(stop) = cpu.step() {
                return Err(format!("our CPU stopped at a fetch: {stop:?}").into());
            }
            let _ = cpu.take_accesses();
            if cpu.taken.is_some() {
                exceptions += 1;
            }
            tlb_trace.note_taken(instructions, cpu);
        }
        current = next;

        if instructions.is_multiple_of(1 << 16) {
            if let Some((text, bytes)) = arguments.keys.get(key)
                && instructions >= key_at + KEY_GAP
                && String::from_utf8_lossy(&std::fs::read(options.serial()).unwrap_or_default())
                    .contains(text.as_str())
            {
                use std::io::Write;
                keyboard.write_all(bytes)?;
                println!(
                    "key {} of {} to the leader after {instructions} instructions",
                    key + 1,
                    arguments.keys.len()
                );
                key += 1;
                key_at = instructions;
            } else if key == arguments.keys.len()
                && instructions >= key_at + KEY_REPEAT
                && let Some((_, bytes)) = arguments.keys.last()
            {
                use std::io::Write;
                keyboard.write_all(bytes)?;
                key_at = instructions;
            }
            if let Some(stream) = agent.as_mut() {
                use std::io::{Read, Write};
                let mut buffer = [0u8; 4096];
                while let Ok(count) = stream.read(&mut buffer) {
                    if count == 0 {
                        break;
                    }
                    agent_bytes.extend_from_slice(&buffer[..count]);
                }
                if let Some((0, 0, payload)) = first_agent_frame(&agent_bytes) {
                    agent_answer = Some(String::from_utf8_lossy(payload).into_owned());
                    reached = true;
                    ended = "the agent answered its hello: agent ready";
                    break 'run;
                }
                if instructions >= hello_at + HELLO_REPEAT {
                    stream.set_nonblocking(false)?;
                    stream.write_all(&agent_hello())?;
                    stream.set_nonblocking(true)?;
                    hello_at = instructions;
                }
            }
            let log = std::fs::read(&description.serial_log).unwrap_or_default();
            if let Some(text) = &arguments.tlb_trace
                && !tlb_trace.on
                && String::from_utf8_lossy(&log).contains(text.as_str())
            {
                tlb_trace.on = true;
                println!("the trace of the translation starts after {instructions} instructions");
            }
            if !arguments.until.is_empty()
                && String::from_utf8_lossy(&log).contains(&arguments.until)
            {
                reached = true;
                ended = "our serial log holds the text";
                break 'run;
            }
            if instructions.is_multiple_of(1 << 26) {
                println!(
                    "{instructions} instructions, {:.2} million a second, {} bytes on our serial log",
                    instructions as f64 / start.elapsed().as_secs_f64() / 1e6,
                    log.len()
                );
            }
        }
        if instructions >= arguments.max_instructions {
            ended = "the instruction limit";
            break 'run;
        }
    }

    let seconds = start.elapsed().as_secs_f64();
    println!(
        "ended: {ended}, after {instructions} instructions in {seconds:.0} s ({:.2} million a second){stream_end}",
        instructions as f64 / seconds / 1e6
    );
    println!(
        "CPU differences: {differences}. Exceptions {exceptions} ({fetch_aborts} at a fetch), interrupts {interrupts} ({interrupts_not_pending} not pending in our controller), host calls {calls}, resets {resets}."
    );
    if crossings != 0 {
        println!(
            "Loads that crossed a page and ran again after the adoption of the second page: {crossings}."
        );
    }
    for (record, count) in &by_record {
        println!("  differences after {record}: {count}");
    }
    // K4 of 3e DESIGN.md: the CPU of the machine runs the JIT unless
    // `VMLAB_HV_JIT=0`, so every instruction ran as a compiled block of one.
    let jit = vcpu.cpu().jit_counts();
    println!(
        "JIT: {}. {} runs of compiled code ({} instructions), {} runs in the interpreter.",
        if vcpu.cpu().jit_enabled() {
            "on"
        } else {
            "off"
        },
        jit.compiled_runs,
        jit.compiled_instructions,
        jit.interpreted_runs
    );
    println!(
        "Adopted from the leader: {counters} counter reads, {timed} timer and interrupt status reads that differed."
    );
    if guest.is_some() || arguments.raspi.is_some() {
        println!(
            "RAM adopted from the leader (what its devices wrote): {} loads ({} bytes) and {} fetches, in {} pages.",
            adopted.loads,
            adopted.bytes,
            adopted.fetches,
            adopted.pages.len()
        );
        match &agent_answer {
            Some(answer) => println!("The agent answered: {answer}"),
            None if guest.is_some() => println!("The agent did not answer."),
            None => {}
        }
    }
    println!("ID registers that differ from the leader (the allow-list):");
    for (encoding, (ours, theirs, count)) in &identity {
        println!(
            "  {}: ours {ours:#x}, the leader {theirs:#x}, {count} reads",
            boot::register_name(*encoding)
        );
    }
    println!("Machine findings (the answer to a host call):");
    for (what, count) in &call_findings {
        println!("  {what} ({count} times)");
    }
    let findings = host.findings.lock();
    println!(
        "Device reads taken from the leader: {}. Device findings, by page ({} pages):",
        findings.reads,
        findings.pages.len()
    );
    for (page, (count, example)) in &findings.pages {
        println!(
            "  page {:#x}: {count} reads, the first: {example}",
            page << 12
        );
    }
    let log = std::fs::read(&description.serial_log).unwrap_or_default();
    let text = String::from_utf8_lossy(&log);
    let tail = text.len().saturating_sub(400);
    println!(
        "Our serial log, {} bytes, its end:\n{}",
        log.len(),
        &text[text.ceil_char_boundary(tail)..]
    );
    if !reached && arguments.max_instructions == u64::MAX && differences == 0 {
        if guest.is_some() {
            println!("the run did not reach agent ready");
        } else {
            println!("the run did not reach {:?}", arguments.until);
        }
        return Ok(false);
    }
    Ok(differences == 0)
}
