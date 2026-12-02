//! The leader of the boot lockstep (DESIGN.md O4): a QEMU that boots a real
//! firmware with the plugin, and the stream that the follower reads. The
//! follower is the whole machine of `vmlab-hv-vmm`
//! (`examples/a64_boot_lockstep.rs`). What is here needs no machine: the
//! argv of the leader as a value, its records with the device reads, and
//! which results of an instruction the follower takes from the leader.
//!
//! With a guest disk (K4 of 3e, card #1187) the leader boots a template to
//! agent ready: it gets the disk on virtio-blk and the agent port on
//! virtio-serial, and its stream carries every load from RAM. The follower
//! has none of those devices. What a device of the leader wrote into RAM
//! reaches the follower through the loads, and through the encodings of the
//! instructions that the guest runs from such memory.
//!
//! QEMU is a black box here (S6). Nothing in this module is part of a
//! product path.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{STREAM_HEADER_BYTES, STREAM_MAGIC, Trace, parse};
use crate::sysreg;

/// A device read of the leader: the physical address, the size in bytes and
/// the value, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRead {
    pub address: u64,
    pub size: u32,
    pub value: u128,
}

/// One record of the stream of a boot.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    Trace(Trace),
    Read(DeviceRead),
    /// A load from RAM, with its physical address (`reads=all`).
    Load(DeviceRead),
}

/// Parse the record at the start of `bytes`, as `oracle::parse` does, with
/// the device reads that `reads=io` adds.
pub fn parse_record(
    bytes: &[u8],
    vectors: bool,
    system: usize,
) -> Result<Option<(Record, usize)>, String> {
    let device = bytes.len() >= 4 && bytes[..4] == 4u32.to_le_bytes();
    let load = bytes.len() >= 4 && bytes[..4] == 5u32.to_le_bytes();
    if device || load {
        if bytes.len() < 32 {
            return Ok(None);
        }
        let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        let size = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let read = DeviceRead {
            address: word(8),
            size,
            value: u128::from(word(16)) | u128::from(word(24)) << 64,
        };
        let record = if device {
            Record::Read(read)
        } else {
            Record::Load(read)
        };
        return Ok(Some((record, 32)));
    }
    Ok(parse(bytes, vectors, system)?.map(|(trace, len)| (Record::Trace(trace), len)))
}

/// The `-cpu` of a K4 leader: QEMU's `cortex-a53` without its PMU. The
/// follower adopts the leader's ID registers (`Adopt::Identity`), and the
/// product CPU has no PMU (DESIGN.md V5). With a PMU in `ID_AA64DFR0_EL1`
/// the guest's kernel writes `PMUSERENR_EL0`, which our CPU does not have
/// (card #1214). `pmu=off` clears PMUVer and PerfMon in QEMU's ID
/// registers and drops the PMU node from its device tree, so both sides
/// take the no-PMU path.
pub const K4_LEADER_CPU: &str = "cortex-a53,pmu=off";

/// Whether the read `value` of the ID register `encoding` says that the
/// CPU has a PMU: PMUVer of `ID_AA64DFR0_EL1` (bits 8 to 11) or PerfMon of
/// `ID_DFR0_EL1` (bits 24 to 27) other than 0 (none) and 15 (not the
/// architected one). Other registers say nothing about a PMU.
pub fn reports_pmu(encoding: u16, value: u64) -> bool {
    let field = match encoding {
        // ID_AA64DFR0_EL1.
        0xc028 => value >> 8 & 15,
        // ID_DFR0_EL1.
        0xc00a => value >> 24 & 15,
        _ => return false,
    };
    !matches!(field, 0 | 15)
}

/// What the leader of a boot is started with.
#[derive(Clone, Debug)]
pub struct Options {
    pub qemu: String,
    pub plugin: PathBuf,
    /// The directory of the FIFO and of the serial log of the leader.
    pub directory: PathBuf,
    pub cpu: String,
    pub ram_mib: u32,
    /// The two flash banks: the firmware code, and a copy of its variables
    /// that the leader may write.
    pub code: PathBuf,
    pub vars: PathBuf,
    /// The names of the system registers in each instruction record.
    pub system: Vec<String>,
    /// A window of a boot (`oracle::window`): the leader starts from a state
    /// of our machine and not from the firmware. `code` and `vars` are then
    /// not used.
    pub window: Option<WindowImage>,
    /// The disk of a guest that the leader boots to agent ready (K4).
    pub guest: Option<GuestDisk>,
    /// A GICv3 without an ITS in place of the GICv2 (phase-aarch64-v8x
    /// DESIGN.md V13): `gic-version=3,its=off`.
    pub gicv3: bool,
    /// A kernel that QEMU's `raspi4b` or `raspi3b` boots in place of the
    /// firmware of `virt` (phase raspi RO2). `cpu`, `ram_mib`, `code` and `vars` are
    /// then not used: the board fixes them.
    pub raspi: Option<RaspiKernel>,
}

/// The direct kernel boot of a raspi leader: the kernel, the device tree of
/// the firmware that QEMU edits, and the command line. The CPU is held at
/// EL1 with no PMU (`has_el2=off`, `pmu=off`), as vmlab-hv enters the
/// kernel (phase raspi RK2), so the two runs meet at the kernel's first
/// instruction.
#[derive(Clone, Debug)]
pub struct RaspiKernel {
    pub kernel: PathBuf,
    pub dtb: PathBuf,
    pub append: String,
    /// QEMU's machine: `raspi4b` (group B2, card RC1) or `raspi3b` (group
    /// B1, card RC10).
    pub board: String,
    /// An SD card image that the leader boots its root from (card RC11),
    /// raw, which QEMU never writes (`snapshot=on`).
    pub sd: Option<PathBuf>,
}

impl RaspiKernel {
    /// The CPU of the board's QEMU machine.
    fn cpu(&self) -> &'static str {
        match self.board.as_str() {
            "raspi3b" | "raspi3ap" => "cortex-a53",
            _ => "cortex-a72",
        }
    }

    /// The machine of the leader, and the kernel of the boot.
    fn machine(&self, options: &str) -> Vec<String> {
        let cpu = self.cpu();
        let machine = format!("{}{options}", self.board);
        let has_el2 = format!("{cpu}-arm-cpu.has_el2=off");
        let pmu = format!("{cpu}-arm-cpu.pmu=off");
        [
            "-machine",
            &machine,
            "-global",
            &has_el2,
            "-global",
            &pmu,
            "-accel",
            "tcg",
            "-icount",
            "shift=0,sleep=off",
            "-display",
            "none",
            "-monitor",
            "none",
            "-kernel",
            &self.kernel.display().to_string(),
            "-dtb",
            &self.dtb.display().to_string(),
            "-append",
            &self.append,
        ]
        .into_iter()
        .map(String::from)
        .chain(self.sd.iter().flat_map(|sd| {
            [
                "-drive".to_string(),
                format!("if=sd,index=0,format=raw,snapshot=on,file={}", sd.display()),
            ]
        }))
        .collect()
    }
}

/// The guest of a K4 run: a qcow2 disk that the leader may write (an
/// overlay over a template), on virtio-blk, and the agent port
/// `vmlab.agent.0` on virtio-serial, as the bench boots a template.
#[derive(Clone, Debug)]
pub struct GuestDisk {
    pub disk: PathBuf,
}

/// What the leader of a window starts from: the RAM of our machine at the
/// start of the window, in the parts that `window::Layout::loads` gives,
/// each loaded at its address, and the image of the prelude that puts the
/// registers in place. On `virt` the prelude is the flash and copies the
/// first `window::LOW` bytes of RAM, where QEMU puts its device tree first;
/// on a Raspberry Pi it is loaded into RAM at `window::RASPI_PRELUDE`, and
/// every CPU resets into it there.
#[derive(Clone, Debug)]
pub struct WindowImage {
    pub ram: Vec<(PathBuf, u64)>,
    pub prelude: PathBuf,
    pub layout: super::window::Layout,
}

impl WindowImage {
    /// `-device loader` for each part of RAM.
    fn loaders(&self) -> Vec<String> {
        self.ram
            .iter()
            .flat_map(|(file, address)| {
                [
                    "-device".to_string(),
                    format!(
                        "loader,file={},addr={address:#x},force-raw=on",
                        file.display()
                    ),
                ]
            })
            .collect()
    }

    /// The leader of a Raspberry Pi window (phase raspi RO2, card #1526):
    /// the board's QEMU machine with no firmware and no kernel, its CPUs
    /// with no EL3, so that they reset at EL2, and no PMU, as vmlab-hv's
    /// (RK2), and every CPU's reset address at the prelude.
    fn raspi_machine(&self, cpu: &str) -> Vec<String> {
        let mut argv: Vec<String> = [
            "-machine".to_string(),
            self.layout.name().to_string(),
            "-global".to_string(),
            format!("{cpu}-arm-cpu.has_el3=off"),
            "-global".to_string(),
            format!("{cpu}-arm-cpu.pmu=off"),
            "-global".to_string(),
            format!("{cpu}-arm-cpu.rvbar={:#x}", self.layout.prelude_at()),
        ]
        .into_iter()
        .chain(
            [
                "-accel",
                "tcg",
                "-icount",
                "shift=0,sleep=off",
                "-display",
                "none",
                "-monitor",
                "none",
                "-device",
            ]
            .map(String::from),
        )
        .collect();
        argv.push(format!(
            "loader,file={},addr={:#x},force-raw=on",
            self.prelude.display(),
            self.layout.prelude_at()
        ));
        argv.extend(self.loaders());
        argv
    }
}

impl Options {
    /// The machine of the leader: a `virt` machine with one CPU and no
    /// device that the user did not name, the random seed of its device
    /// tree off, and a clock that counts instructions (DESIGN.md M4).
    fn machine(&self) -> Vec<String> {
        self.machine_with(false)
    }

    /// The machine, with its guest devices. A QEMU that runs no guest (the
    /// dump of the device tree, the fw_cfg files) opens the disk read-only
    /// and its agent port on no socket.
    fn machine_with(&self, leader: bool) -> Vec<String> {
        if let Some(raspi) = &self.raspi {
            return raspi.machine("");
        }
        if let Some(window) = &self.window
            && let Some(cpu) = window.layout.board_cpu()
        {
            return window.raspi_machine(cpu);
        }
        // A window starts the CPU at EL2, so that its prelude can write every
        // register of EL1 and leave with `ERET` (`oracle::window`).
        // A guest boot waits for its disk, which QEMU serves in host time.
        // With `sleep=off` the clock of an idle CPU jumps to its next timer
        // at once, so every wait for the disk ends a timeout of the guest
        // (systemd killed journald after 6,000 guest seconds, card #1187).
        // With `sleep=on` an idle CPU waits in host time, and a guest second
        // is still 1e9 instructions while it runs.
        let icount = if self.guest.is_some() {
            "shift=0,sleep=on"
        } else {
            "shift=0,sleep=off"
        };
        let machine = match (self.window.is_some(), self.gicv3) {
            (true, false) => "virt,dtb-randomness=off,virtualization=on",
            (true, true) => "virt,dtb-randomness=off,virtualization=on,gic-version=3,its=off",
            (false, false) => "virt,dtb-randomness=off",
            (false, true) => "virt,dtb-randomness=off,gic-version=3,its=off",
        };
        let flash = match &self.window {
            Some(window) => ["-bios".into(), window.prelude.display().to_string()]
                .into_iter()
                .chain(window.loaders())
                .collect(),
            None => vec![
                "-drive".into(),
                format!(
                    "if=pflash,format=raw,readonly=on,file={}",
                    self.code.display()
                ),
                "-drive".into(),
                format!("if=pflash,format=raw,file={}", self.vars.display()),
            ],
        };
        [
            "-machine",
            machine,
            "-cpu",
            &self.cpu,
            "-accel",
            "tcg",
            "-smp",
            "1",
            "-m",
            &self.ram_mib.to_string(),
            "-icount",
            icount,
            "-rtc",
            "base=2020-01-01T00:00:00,clock=vm",
            "-nodefaults",
            "-display",
            "none",
            "-monitor",
            "none",
        ]
        .into_iter()
        .map(String::from)
        .chain(flash)
        .chain(self.guest_devices(leader))
        .collect()
    }

    fn guest_devices(&self, leader: bool) -> Vec<String> {
        let Some(guest) = &self.guest else {
            return Vec::new();
        };
        let agent = if leader {
            format!(
                "socket,id=agent,path={},server=on,wait=off",
                self.agent_socket().display()
            )
        } else {
            "null,id=agent".into()
        };
        vec![
            "-blockdev".into(),
            format!(
                "driver=qcow2,node-name=disk0,file.driver=file,file.filename={}{}",
                guest.disk.display(),
                if leader { "" } else { ",read-only=on" }
            ),
            "-device".into(),
            "virtio-blk-pci,drive=disk0".into(),
            "-chardev".into(),
            agent,
            "-device".into(),
            "virtio-serial-pci".into(),
            "-device".into(),
            "virtserialport,chardev=agent,name=vmlab.agent.0".into(),
        ]
    }

    /// The socket of the agent port of the leader (with a guest disk).
    pub fn agent_socket(&self) -> PathBuf {
        self.directory.join("leader-agent.sock")
    }

    pub fn fifo(&self) -> PathBuf {
        self.directory.join("a64boot.fifo")
    }

    pub fn serial(&self) -> PathBuf {
        self.directory.join("leader-serial.log")
    }

    /// The socket of the serial port of the leader: what a client sends
    /// there, the guest receives as keys.
    pub fn serial_socket(&self) -> PathBuf {
        self.directory.join("leader-serial.sock")
    }

    /// The argv of the leader, after the name of the program.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = self.machine_with(true);
        argv.extend([
            "-chardev".into(),
            format!(
                "socket,id=serial,path={},server=on,wait=off,logfile={}",
                self.serial_socket().display(),
                self.serial().display()
            ),
            "-serial".into(),
            "chardev:serial".into(),
            "-plugin".into(),
            format!(
                "{},out={},vectors=on,reads={},pipe=1048576{}",
                self.plugin.display(),
                self.fifo().display(),
                // A guest's disk and a raspi's mailbox write RAM that the
                // follower takes from the loads of the leader.
                if self.guest.is_some() || self.raspi.is_some() {
                    "all"
                } else {
                    "io"
                },
                if self.system.is_empty() {
                    String::new()
                } else {
                    format!(",sysregs={}", self.system.join(":"))
                }
            ),
        ]);
        argv
    }

    /// The argv of a QEMU that writes the device tree of the same machine
    /// to `path` and ends.
    pub fn dump_argv(&self, path: &Path) -> Vec<String> {
        if let Some(raspi) = &self.raspi {
            return raspi.machine(&format!(",dumpdtb={}", path.display()));
        }
        let mut argv = self.machine();
        let gic = if self.gicv3 {
            ",gic-version=3,its=off"
        } else {
            ""
        };
        argv[1] = format!("virt,dtb-randomness=off{gic},dumpdtb={}", path.display());
        argv
    }
}

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// The device tree that the leader gives its firmware.
pub fn dump_device_tree(options: &Options) -> io::Result<Vec<u8>> {
    let path = options.directory.join("leader.dtb");
    let status = Command::new(&options.qemu)
        .args(options.dump_argv(&path))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(other(format!(
            "QEMU did not write its device tree: {status}"
        )));
    }
    std::fs::read(&path)
}

/// fw_cfg of `virt`: the data register, and the selector register after it
/// (QEMU's interface document `docs/specs/fw_cfg.rst`, S7).
const FW_CFG_DATA: u64 = 0x0902_0000;
const FW_CFG_SELECTOR: u64 = FW_CFG_DATA + 8;
/// The item that holds the directory of the files.
const FW_CFG_DIRECTORY: u16 = 0x19;

/// A QEMU of the machine of the leader that runs no guest: its devices
/// answer over the qtest protocol.
struct Qtest {
    child: Child,
    reader: io::BufReader<std::os::unix::net::UnixStream>,
}

impl Qtest {
    fn start(options: &Options) -> io::Result<Self> {
        let socket = options.directory.join("qtest.sock");
        match std::fs::remove_file(&socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // The same machine without a CPU that runs: no accelerator and no
        // instruction clock.
        let mut argv = Vec::new();
        let mut machine = options.machine().into_iter();
        while let Some(word) = machine.next() {
            match word.as_str() {
                "-accel" | "-icount" => {
                    machine.next();
                }
                _ => argv.push(word),
            }
        }
        argv.extend([
            "-accel".into(),
            "qtest".into(),
            "-qtest".into(),
            format!("unix:{},server=on,wait=off", socket.display()),
            "-qtest-log".into(),
            "/dev/null".into(),
        ]);
        let mut child = Command::new(&options.qemu)
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let stream = loop {
            match std::os::unix::net::UnixStream::connect(&socket) {
                Ok(stream) => break stream,
                Err(error) if Instant::now() > deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        Ok(Self {
            child,
            reader: io::BufReader::new(stream),
        })
    }

    /// Send the commands, and give the value of each answer.
    fn answers(&mut self, commands: &[String]) -> io::Result<Vec<u64>> {
        use std::io::{BufRead, Write};
        let mut text = String::new();
        for command in commands {
            text.push_str(command);
            text.push('\n');
        }
        self.reader.get_mut().write_all(text.as_bytes())?;
        let mut values = Vec::with_capacity(commands.len());
        while values.len() < commands.len() {
            let mut line = String::new();
            if self.reader.read_line(&mut line)? == 0 {
                return Err(other("QEMU closed its qtest socket"));
            }
            let mut words = line.split_whitespace();
            match words.next() {
                Some("OK") => values.push(match words.next() {
                    Some(value) => u64::from_str_radix(value.trim_start_matches("0x"), 16)
                        .map_err(|_| other(format!("qtest answered {line:?}")))?,
                    None => 0,
                }),
                // A line that QEMU sends by itself, such as an interrupt.
                Some("IRQ") | None => {}
                Some(_) => return Err(other(format!("qtest answered {line:?}"))),
            }
        }
        Ok(values)
    }

    /// The first `length` bytes of the fw_cfg item `selector`.
    fn item(&mut self, selector: u16, length: usize) -> io::Result<Vec<u8>> {
        // The selector register is big-endian, and qtest writes the word
        // in the byte order of the guest.
        self.answers(&[format!(
            "writew {FW_CFG_SELECTOR:#x} {:#x}",
            selector.swap_bytes()
        )])?;
        let mut data = Vec::with_capacity(length);
        while data.len() < length {
            let count = (length - data.len()).min(256);
            let commands = vec![format!("readb {FW_CFG_DATA:#x}"); count];
            data.extend(self.answers(&commands)?.into_iter().map(|byte| byte as u8));
        }
        Ok(data)
    }
}

impl Drop for Qtest {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The names and the sizes of the files of a fw_cfg directory, with the
/// selector of each: 64 bytes for a file, after a count.
pub fn directory_entries(directory: &[u8]) -> Vec<(String, u16, usize)> {
    directory
        .as_chunks::<64>()
        .0
        .iter()
        .map(|entry| {
            let size = u32::from_be_bytes(entry[..4].try_into().unwrap()) as usize;
            let selector = u16::from_be_bytes(entry[4..6].try_into().unwrap());
            let name = entry[8..].split(|byte| *byte == 0).next().unwrap_or(&[]);
            (String::from_utf8_lossy(name).into_owned(), selector, size)
        })
        .collect()
}

/// The fw_cfg files that the leader gives its firmware, in directory order.
/// The follower gets the same files: what the firmware reads through DMA
/// lands in memory without a device read that the follower could take from
/// the leader.
pub fn capture_fw_cfg(options: &Options) -> io::Result<Vec<(String, Vec<u8>)>> {
    let mut qtest = Qtest::start(options)?;
    let count = qtest.item(FW_CFG_DIRECTORY, 4)?;
    let count = u32::from_be_bytes(count.try_into().unwrap()) as usize;
    if count > 4096 {
        return Err(other(format!("a fw_cfg directory of {count} files")));
    }
    let directory = qtest.item(FW_CFG_DIRECTORY, 4 + 64 * count)?;
    let mut files = Vec::with_capacity(count);
    for (name, selector, size) in directory_entries(&directory[4..]) {
        files.push((name, qtest.item(selector, size)?));
    }
    Ok(files)
}

/// A running leader and its stream.
pub struct Leader {
    child: Child,
    stream: std::fs::File,
    system: usize,
    pending: Vec<u8>,
    parsed: usize,
    ahead: VecDeque<Record>,
}

impl Leader {
    /// Start QEMU. It runs at once and blocks when the FIFO is full, so it
    /// is never more than a FIFO ahead of its follower.
    pub fn start(options: &Options) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let fifo = options.fifo();
        match std::fs::remove_file(&fifo) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if !Command::new("mkfifo").arg(&fifo).status()?.success() {
            return Err(other("mkfifo failed"));
        }
        // A reader must exist before the plugin opens the FIFO for writing.
        let stream = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc_o_nonblock())
            .open(&fifo)?;
        let child = Command::new(&options.qemu)
            .args(options.argv())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut leader = Self {
            child,
            stream,
            system: options.system.len(),
            pending: Vec::new(),
            parsed: 0,
            ahead: VecDeque::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while leader.pending.len() < STREAM_HEADER_BYTES {
            if !leader.fill()? {
                if Instant::now() > deadline {
                    return Err(other("QEMU did not load the lockstep plugin in 30 seconds"));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let header = &leader.pending[..STREAM_HEADER_BYTES];
        let flags = header[8];
        let system = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        if &header[..8] != STREAM_MAGIC || flags & 5 != 5 || system != leader.system {
            return Err(other(
                "the plugin stream does not carry the vectors, the device reads and the registers",
            ));
        }
        leader.parsed = STREAM_HEADER_BYTES;
        Ok(leader)
    }

    /// Read what the FIFO holds. `false`: nothing.
    fn fill(&mut self) -> io::Result<bool> {
        if self.parsed > 1 << 20 {
            self.pending.drain(..self.parsed);
            self.parsed = 0;
        }
        let mut buffer = [0u8; 1 << 16];
        match self.stream.read(&mut buffer) {
            Ok(0) => Ok(false),
            Ok(count) => {
                self.pending.extend_from_slice(&buffer[..count]);
                Ok(true)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// The next record, waiting at most `timeout` for it. `None`: the
    /// leader ended, or wrote nothing in that time.
    pub fn next(&mut self, timeout: Duration) -> io::Result<Option<Record>> {
        if let Some(record) = self.ahead.pop_front() {
            return Ok(Some(record));
        }
        let mut deadline = None;
        let mut idle = 0u32;
        loop {
            if let Some((record, len)) =
                parse_record(&self.pending[self.parsed..], true, self.system).map_err(other)?
            {
                self.parsed += len;
                return Ok(Some(record));
            }
            if self.fill()? {
                idle = 0;
                deadline = None;
                continue;
            }
            idle += 1;
            if idle < 2000 {
                std::hint::spin_loop();
                continue;
            }
            if self.child.try_wait()?.is_some() && !self.fill()? {
                return Ok(None);
            }
            let deadline = *deadline.get_or_insert_with(|| Instant::now() + timeout);
            if Instant::now() > deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_micros(50));
        }
    }

    /// The exit status of the QEMU of the leader, `None` while it runs.
    pub fn exited(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    /// Put a record back: the next `next` gives it again.
    pub fn unread(&mut self, record: Record) {
        self.ahead.push_front(record);
    }
}

impl Drop for Leader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `O_NONBLOCK` of Linux, without a dependency for one constant.
fn libc_o_nonblock() -> i32 {
    0o4000
}

/// A result of an instruction that is not a function of the CPU state: the
/// follower takes it from the leader (DESIGN.md O4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adopt {
    /// `MRS` of the system counter into this register. The clock of the
    /// follower takes the value.
    Counter(usize),
    /// `MRS` of a register whose value follows from the time or from the
    /// interrupt lines: a timer value, a timer control with its status bit,
    /// the pending interrupts, and what the CPU interface of a GICv3 says of
    /// them (`ICC_IAR0_EL1`, `ICC_IAR1_EL1`, `ICC_HPPIR0_EL1`,
    /// `ICC_HPPIR1_EL1`, `ICC_RPR_EL1`): the leader leads the interrupts.
    Timed(usize),
    /// `MRS` of an ID register into this register: the CPU of the leader is
    /// not the CPU of the product (DESIGN.md G2), and a difference is a
    /// line of the allow-list.
    Identity(usize, u16),
    /// X0 to X3 after `HVC` or `SMC`: the firmware interface of the machine
    /// answered, and a difference is a finding about the machine.
    Call,
}

/// What the follower takes from the leader after the instruction `word`.
pub fn adoption(word: u32) -> Option<Adopt> {
    // HVC and SMC, with any immediate.
    if word & 0xffe0_001f == 0xd400_0002 || word & 0xffe0_001f == 0xd400_0003 {
        return Some(Adopt::Call);
    }
    // MRS Xt, <register>.
    if word & 0xffe0_0000 != 0xd520_0000 {
        return None;
    }
    let rt = (word & 31) as usize;
    if rt == 31 {
        return None;
    }
    let encoding = ((word >> 5) & 0xffff) as u16;
    let (op1, crn, crm) = (encoding >> 11 & 7, encoding >> 7 & 15, encoding >> 3 & 15);
    match encoding {
        // CNTPCT_EL0 and CNTVCT_EL0.
        0xdf01 | 0xdf02 => Some(Adopt::Counter(rt)),
        // CNTP_TVAL_EL0, CNTP_CTL_EL0, CNTV_TVAL_EL0, CNTV_CTL_EL0, and
        // ISR_EL1.
        0xdf10 | 0xdf11 | 0xdf18 | 0xdf19 | 0xc608 => Some(Adopt::Timed(rt)),
        // The CPU interface of a GICv3: the acknowledges, the highest
        // pending interrupts and the running priority.
        0xc640 | 0xc642 | 0xc660 | 0xc662 | 0xc65b => Some(Adopt::Timed(rt)),
        // The ID space: op0 3, CRn 0, and op1 0 (MIDR to the feature
        // registers), 1 (the cache registers) or 3 (CTR_EL0, DCZID_EL0).
        _ if encoding >> 14 == 3 && crn == 0 && matches!(op1, 0 | 1 | 3) && crm < 8 => {
            Some(Adopt::Identity(rt, encoding))
        }
        _ => None,
    }
}

/// The name of a system register for a report.
pub fn register_name(encoding: u16) -> String {
    sysreg::name(encoding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::asm;

    #[test]
    fn a_device_read_is_a_record_of_its_own() {
        let mut bytes = Vec::new();
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(0x0900_0018u64.to_le_bytes());
        bytes.extend(0x90u64.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        assert_eq!(parse_record(&bytes[..31], true, 0), Ok(None));
        assert_eq!(
            parse_record(&bytes, true, 0),
            Ok(Some((
                Record::Read(DeviceRead {
                    address: 0x0900_0018,
                    size: 4,
                    value: 0x90
                }),
                32
            )))
        );
        // A discontinuity goes through the parser of the instruction
        // lockstep.
        let mut bytes = Vec::new();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(0x1000u64.to_le_bytes());
        bytes.extend(0x2280u64.to_le_bytes());
        assert_eq!(
            parse_record(&bytes, true, 0),
            Ok(Some((
                Record::Trace(Trace::Discontinuity {
                    kind: 1,
                    from_pc: 0x1000,
                    to_pc: 0x2280
                }),
                24
            )))
        );
    }

    #[test]
    fn a_load_from_ram_is_a_record_of_its_own() {
        let mut bytes = Vec::new();
        bytes.extend(5u32.to_le_bytes());
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(0x4123_4560u64.to_le_bytes());
        bytes.extend(0x1122u64.to_le_bytes());
        bytes.extend(0x3344u64.to_le_bytes());
        assert_eq!(parse_record(&bytes[..31], true, 0), Ok(None));
        assert_eq!(
            parse_record(&bytes, true, 0),
            Ok(Some((
                Record::Load(DeviceRead {
                    address: 0x4123_4560,
                    size: 16,
                    value: 0x1122 | 0x3344u128 << 64
                }),
                32
            )))
        );
    }

    #[test]
    fn the_leader_of_a_guest_boot_has_its_disk_and_agent_port_and_every_load() {
        let options = Options {
            qemu: "qemu-system-aarch64".into(),
            plugin: "/p/a64lock.so".into(),
            directory: "/d".into(),
            cpu: "cortex-a53".into(),
            ram_mib: 2048,
            code: "/f/code.fd".into(),
            vars: "/d/vars.fd".into(),
            system: vec![],
            gicv3: false,
            window: None,
            guest: Some(GuestDisk {
                disk: "/d/disk.qcow2".into(),
            }),
            raspi: None,
        };
        let argv = options.argv().join(" ");
        assert!(argv.contains("-icount shift=0,sleep=on"));
        assert!(argv.contains(
            "-blockdev driver=qcow2,node-name=disk0,file.driver=file,file.filename=/d/disk.qcow2 \
             -device virtio-blk-pci,drive=disk0 \
             -chardev socket,id=agent,path=/d/leader-agent.sock,server=on,wait=off \
             -device virtio-serial-pci -device virtserialport,chardev=agent,name=vmlab.agent.0"
        ));
        assert!(argv.ends_with(
            "-plugin /p/a64lock.so,out=/d/a64boot.fifo,vectors=on,reads=all,pipe=1048576"
        ));
        // The QEMU that writes the device tree has the same devices, runs
        // no guest, and so neither writes the disk nor opens the socket.
        let dump = options.dump_argv(Path::new("/d/x.dtb")).join(" ");
        assert!(dump.contains("file.filename=/d/disk.qcow2,read-only=on"));
        assert!(dump.contains("-chardev null,id=agent"));
        assert!(!dump.contains("leader-agent.sock"));
    }

    #[test]
    fn a_fw_cfg_directory_names_its_files() {
        let mut directory = Vec::new();
        for (name, selector, size) in [("bootorder", 0x21u16, 0u32), ("etc/acpi/rsdp", 0x22, 36)] {
            directory.extend(size.to_be_bytes());
            directory.extend(selector.to_be_bytes());
            directory.extend([0; 2]);
            let mut field = [0u8; 56];
            field[..name.len()].copy_from_slice(name.as_bytes());
            directory.extend(field);
        }
        assert_eq!(
            directory_entries(&directory),
            [
                ("bootorder".to_string(), 0x21, 0),
                ("etc/acpi/rsdp".to_string(), 0x22, 36)
            ]
        );
    }

    #[test]
    fn what_is_not_a_function_of_the_cpu_state_is_adopted() {
        assert_eq!(adoption(asm::mrs(3, 0xdf02)), Some(Adopt::Counter(3)));
        assert_eq!(adoption(asm::mrs(4, 0xdf01)), Some(Adopt::Counter(4)));
        assert_eq!(adoption(asm::mrs(5, 0xdf19)), Some(Adopt::Timed(5)));
        assert_eq!(adoption(asm::mrs(5, 0xc608)), Some(Adopt::Timed(5)));
        // MIDR_EL1, ID_AA64DFR0_EL1, CLIDR_EL1, CTR_EL0.
        for encoding in [0xc000, 0xc028, 0xc801, 0xd801] {
            assert_eq!(
                adoption(asm::mrs(7, encoding)),
                Some(Adopt::Identity(7, encoding))
            );
        }
        assert_eq!(adoption(asm::hvc(0)), Some(Adopt::Call));
        assert_eq!(adoption(0xd400_0003), Some(Adopt::Call));
        // SCTLR_EL1, an MSR, a read into the zero register, an SVC, and
        // CNTFRQ_EL0, which is a stored register.
        assert_eq!(adoption(asm::mrs(1, asm::reg::SCTLR_EL1)), None);
        assert_eq!(adoption(asm::msr(0xdf02, 1)), None);
        assert_eq!(adoption(asm::mrs(31, 0xdf02)), None);
        assert_eq!(adoption(asm::svc(0)), None);
        assert_eq!(adoption(asm::mrs(1, 0xdf00)), None);
        assert_eq!(register_name(0xdf02), "CNTVCT_EL0");
    }

    #[test]
    fn the_k4_leader_and_the_product_cpu_both_report_no_pmu() {
        use crate::sysreg::{QEMU_CORTEX_A53, System, V8_0};
        let product = System::reset(&V8_0);
        let a53 = System::reset(&QEMU_CORTEX_A53);
        for (name, encoding) in [("ID_AA64DFR0_EL1", 0xc028), ("ID_DFR0_EL1", 0xc00a)] {
            let row = sysreg::position(name);
            assert!(!reports_pmu(encoding, product.regs[row]), "{name}");
            // QEMU's cortex-a53 with its PMU, which K4 does not run.
            assert!(reports_pmu(encoding, a53.regs[row]), "{name}");
        }
        // What QEMU 11.1 reports for `cortex-a53,pmu=off` (card #1214).
        assert!(!reports_pmu(0xc028, 0x1030_5006));
        assert!(!reports_pmu(0xc00a, 0x0000_0006));
        assert!(!reports_pmu(0xc028, 0xf00));
        assert!(!reports_pmu(0xc000, 0x410f_d034));
        let options = Options {
            qemu: "qemu-system-aarch64".into(),
            plugin: "/p/a64lock.so".into(),
            directory: "/d".into(),
            cpu: K4_LEADER_CPU.into(),
            ram_mib: 2048,
            code: "/f/code.fd".into(),
            vars: "/d/vars.fd".into(),
            system: vec![],
            gicv3: false,
            window: None,
            guest: Some(GuestDisk {
                disk: "/d/disk.qcow2".into(),
            }),
            raspi: None,
        };
        let argv = options.argv().join(" ");
        assert!(argv.contains(" -cpu cortex-a53,pmu=off "));
        let dump = options.dump_argv(Path::new("/d/x.dtb")).join(" ");
        assert!(dump.contains(" -cpu cortex-a53,pmu=off "));
    }

    #[test]
    fn the_leader_is_a_bare_virt_machine_with_a_counted_clock() {
        let options = Options {
            qemu: "qemu-system-aarch64".into(),
            plugin: "/p/a64lock.so".into(),
            directory: "/d".into(),
            cpu: "cortex-a53".into(),
            ram_mib: 1024,
            code: "/f/code.fd".into(),
            vars: "/d/vars.fd".into(),
            system: vec!["ESR_EL1".into(), "FAR_EL1".into()],
            gicv3: false,
            window: None,
            guest: None,
            raspi: None,
        };
        let argv = options.argv().join(" ");
        assert!(argv.starts_with(
            "-machine virt,dtb-randomness=off -cpu cortex-a53 -accel tcg -smp 1 -m 1024 \
             -icount shift=0,sleep=off -rtc base=2020-01-01T00:00:00,clock=vm -nodefaults"
        ));
        assert!(argv.contains("-drive if=pflash,format=raw,readonly=on,file=/f/code.fd"));
        assert!(argv.contains("-drive if=pflash,format=raw,file=/d/vars.fd"));
        assert!(argv.contains(
            "-chardev socket,id=serial,path=/d/leader-serial.sock,server=on,wait=off,logfile=/d/leader-serial.log -serial chardev:serial"
        ));
        assert!(argv.ends_with(
            "-plugin /p/a64lock.so,out=/d/a64boot.fifo,vectors=on,reads=io,pipe=1048576,sysregs=ESR_EL1:FAR_EL1"
        ));
        let dump = options.dump_argv(Path::new("/d/x.dtb")).join(" ");
        assert!(dump.contains("-machine virt,dtb-randomness=off,dumpdtb=/d/x.dtb -cpu"));
        assert!(!dump.contains("-plugin"));
        // A GICv3 without an ITS (phase-aarch64-v8x V13), also in the dump.
        let gicv3 = Options {
            gicv3: true,
            ..options
        };
        assert!(
            gicv3.argv().join(" ").starts_with(
                "-machine virt,dtb-randomness=off,gic-version=3,its=off -cpu cortex-a53"
            )
        );
        assert!(
            gicv3
                .dump_argv(Path::new("/d/x.dtb"))
                .join(" ")
                .contains("-machine virt,dtb-randomness=off,gic-version=3,its=off,dumpdtb=")
        );
        // What the CPU interface reads of the pending interrupts is led.
        for encoding in [0xc640u32, 0xc642, 0xc660, 0xc662, 0xc65b] {
            assert_eq!(
                adoption(0xd520_0000 | encoding << 5 | 3),
                Some(Adopt::Timed(3))
            );
        }
        assert_eq!(adoption(0xd520_0000 | 0xc230 << 5 | 3), None);
    }

    #[test]
    fn a_raspi_leader_boots_its_kernel_at_el1_with_no_pmu() {
        let options = Options {
            qemu: "qemu-system-aarch64".into(),
            plugin: "/p/a64lock.so".into(),
            directory: "/d".into(),
            cpu: String::new(),
            ram_mib: 0,
            code: PathBuf::new(),
            vars: PathBuf::new(),
            system: vec![],
            window: None,
            gicv3: false,
            guest: None,
            raspi: Some(RaspiKernel {
                kernel: "/k/Image".into(),
                dtb: "/k/fw.dtb".into(),
                append: "console=ttyAMA0".into(),
                board: "raspi4b".into(),
                sd: None,
            }),
        };
        let argv = options.argv().join(" ");
        assert!(argv.starts_with(
            "-machine raspi4b -global cortex-a72-arm-cpu.has_el2=off \
             -global cortex-a72-arm-cpu.pmu=off -accel tcg -icount shift=0,sleep=off"
        ));
        assert!(argv.contains("-kernel /k/Image -dtb /k/fw.dtb -append console=ttyAMA0 -chardev"));
        assert!(argv.contains(",reads=all,"));
        let dump = options.dump_argv(Path::new("/d/x.dtb")).join(" ");
        assert!(dump.starts_with("-machine raspi4b,dumpdtb=/d/x.dtb -global"));
        assert!(!dump.contains("-plugin"));
        // The Pi 3B's leader holds its Cortex-A53 at EL1 (card RC10).
        let mut b1 = options.clone();
        b1.raspi.as_mut().unwrap().board = "raspi3b".into();
        assert!(b1.argv().join(" ").starts_with(
            "-machine raspi3b -global cortex-a53-arm-cpu.has_el2=off \
             -global cortex-a53-arm-cpu.pmu=off"
        ));
        // With its SD card (card RC11), which QEMU does not write.
        b1.raspi.as_mut().unwrap().sd = Some("/i/sd.img".into());
        assert!(
            b1.argv()
                .join(" ")
                .contains("-drive if=sd,index=0,format=raw,snapshot=on,file=/i/sd.img")
        );
    }

    #[test]
    fn the_leader_of_a_window_starts_at_el2_from_the_prelude_with_our_ram() {
        let options = Options {
            qemu: "qemu-system-aarch64".into(),
            plugin: "/p/a64lock.so".into(),
            directory: "/d".into(),
            cpu: "cortex-a53".into(),
            ram_mib: 2048,
            code: PathBuf::new(),
            vars: PathBuf::new(),
            system: vec![],
            gicv3: false,
            window: Some(WindowImage {
                ram: vec![("/w/window-3.ram".into(), 0x4010_0000)],
                prelude: "/d/prelude.bin".into(),
                layout: super::super::window::Layout::Virt,
            }),
            guest: None,
            raspi: None,
        };
        let argv = options.argv().join(" ");
        assert!(argv.starts_with(
            "-machine virt,dtb-randomness=off,virtualization=on -cpu cortex-a53 -accel tcg -smp 1 -m 2048"
        ));
        assert!(argv.contains(
            "-bios /d/prelude.bin -device loader,file=/w/window-3.ram,addr=0x40100000,force-raw=on"
        ));
        assert!(!argv.contains("pflash"));
    }

    #[test]
    fn the_leader_of_a_raspberry_pi_window_resets_every_cpu_at_el2_into_the_prelude_in_ram() {
        use super::super::window::Layout;
        let options = Options {
            qemu: "qemu-system-aarch64".into(),
            plugin: "/p/a64lock.so".into(),
            directory: "/d".into(),
            cpu: "cortex-a53".into(),
            ram_mib: 2048,
            code: PathBuf::new(),
            vars: PathBuf::new(),
            system: vec![],
            gicv3: false,
            window: Some(WindowImage {
                ram: vec![
                    ("/w/low.bin".into(), 0),
                    ("/w/high.bin".into(), 0x3f00_0000),
                ],
                prelude: "/d/prelude.bin".into(),
                layout: Layout::Raspi4b,
            }),
            guest: None,
            raspi: None,
        };
        let argv = options.argv().join(" ");
        assert!(argv.starts_with(
            "-machine raspi4b -global cortex-a72-arm-cpu.has_el3=off \
             -global cortex-a72-arm-cpu.pmu=off -global cortex-a72-arm-cpu.rvbar=0x3ef00000 \
             -accel tcg -icount shift=0,sleep=off"
        ));
        assert!(argv.contains(
            "-device loader,file=/d/prelude.bin,addr=0x3ef00000,force-raw=on \
             -device loader,file=/w/low.bin,addr=0x0,force-raw=on \
             -device loader,file=/w/high.bin,addr=0x3f000000,force-raw=on"
        ));
        assert!(!argv.contains("-bios") && !argv.contains("-kernel") && !argv.contains("-m "));
        assert!(argv.contains(",reads=io,"));
        let mut b1 = options.clone();
        b1.window.as_mut().unwrap().layout = Layout::Raspi3b;
        assert!(
            b1.argv()
                .join(" ")
                .starts_with("-machine raspi3b -global cortex-a53-arm-cpu.has_el3=off")
        );
    }
}
