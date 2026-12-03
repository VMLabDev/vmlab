//! vmlab-hv as the firmware stage of a Raspberry Pi (phase raspi, RF1 to
//! RF7, `hv/docs/plans/phase-raspi/DESIGN.md`).
//!
//! A real board runs `start.elf` on the VideoCore, which reads `config.txt`
//! from the boot partition, loads the kernel, the initial RAM disk and the
//! device tree, edits the tree, and starts the ARM cores. [`prepare`] does
//! that work in Rust, pure over a [`DiskImage`] and a [`Board`]: its result
//! is a value ([`Prepared`]: the bytes to load with their addresses, the
//! entry of the first core, and a log of what it honoured and what it
//! ignored), which the machine puts into RAM at power-on and again at each
//! reset (RF9), because a guest update writes a new kernel to the boot
//! partition (ADR-0003: a decision as a value).
//!
//! Sources read: RS3 (the device trees of `raspberrypi/firmware` as data,
//! and the public documentation of `config.txt`, of the boot sequence and of
//! revision codes), the Linux arm64 boot protocol (`booting.rst`: the image
//! header, its `text_offset` and `image_size`, where the tree and the
//! initial RAM disk may be), the Devicetree Specification 0.4 (`/chosen`,
//! `/memory`, `/aliases`, `status`). What the firmware adds to the command
//! line is *from memory* of `/proc/cmdline` on a Pi, as the comment there
//! says.

pub mod config;
pub mod fat;
#[doc(hidden)]
pub mod fuzzing;
pub mod overlay;
#[doc(hidden)]
pub mod testing;
pub mod tree;

use std::fmt::Write as _;

use vmlab_disk::DiskImage;

use config::{Config, Placement};
use tree::Tree;

/// The model filters of `config.txt` that the stage knows (RF3). A filter
/// holds when it is one of the board's own.
pub const MODEL_FILTERS: &[&str] = &[
    "pi1", "pi2", "pi3", "pi3+", "pi4", "pi400", "pi5", "pi500", "cm4", "cm4s", "cm5", "pi0",
    "pi0w", "pi02",
];

/// Where the kernel is loaded: its `text_offset` is added (as RF8 does).
pub const KERNEL_BASE: u64 = 0x20_0000;
/// The page of the stub of the secondary CPUs, which the tree reserves.
pub const STUB_PAGE: (u64, u64) = (0, 0x1000);
/// The largest kernel after unpacking, initial RAM disk, tree and text file.
pub const MAX_KERNEL: u64 = 128 << 20;
pub const MAX_INITRAMFS: u64 = 512 << 20;
pub const MAX_DTB: u64 = 2 << 20;
const MAX_TEXT: u64 = 1 << 20;

/// A board of the phase that has a machine: the three boards of group B2
/// (RC1, RC7), the six of group B1 (RC10, RC13) and the three of group B3:
/// the Pi 5 (RC14), the Pi 500 and the CM5 (RC17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Pi4b,
    Pi400,
    Cm4,
    Pi3b,
    Pi3bplus,
    Pi3aplus,
    Cm3,
    Cm3plus,
    Zero2w,
    /// The Pi 5: its secondary CPUs start through PSCI, not a spin table
    /// (RK6), and its kernel is `kernel_2712.img` before `kernel8.img`
    /// (RF4).
    Pi5,
    /// The Pi 500 and the CM5: the Pi 5's stage with their own tree,
    /// filters and board type (card RC17).
    Pi500,
    Cm5,
}

impl Model {
    /// The model filters of `config.txt` that hold on this board (*from
    /// memory* of the "Conditional filters" of the documentation): `[pi4]`
    /// holds on the whole BCM2711 family, `[pi400]` and `[cm4]` on their
    /// own board; `[pi3]` on the 3B, the 3B+, the 3A+, the CM3 and the
    /// CM3+, `[pi3+]` on the 3B+ and the 3A+; the Zero 2 W sees `[pi02]`
    /// and `[pi0]`; `[pi5]` holds on the whole BCM2712 family, `[pi500]`
    /// and `[cm5]` on their own board.
    pub fn filters(self) -> &'static [&'static str] {
        match self {
            Model::Pi4b => &["pi4"],
            Model::Pi400 => &["pi4", "pi400"],
            Model::Cm4 => &["pi4", "cm4"],
            Model::Pi3b | Model::Cm3 | Model::Cm3plus => &["pi3"],
            Model::Pi3bplus | Model::Pi3aplus => &["pi3", "pi3+"],
            Model::Zero2w => &["pi0", "pi02"],
            Model::Pi5 => &["pi5"],
            Model::Pi500 => &["pi5", "pi500"],
            Model::Cm5 => &["pi5", "cm5"],
        }
    }

    /// The type field of the revision code (`[board-type=]`, the
    /// documentation of revision codes): 0x11 for the 4B, 0x13 for the 400,
    /// 0x14 for the CM4; 0x08 for the 3B, 0x0d for the 3B+, 0x0e for the
    /// 3A+, 0x0a for the CM3, 0x10 for the CM3+, 0x12 for the Zero 2 W; 0x17
    /// for the 5, 0x18 for the CM5, 0x19 for the 500.
    pub fn board_type(self) -> u32 {
        match self {
            Model::Pi4b => 0x11,
            Model::Pi400 => 0x13,
            Model::Cm4 => 0x14,
            Model::Pi3b => 0x08,
            Model::Pi3bplus => 0x0d,
            Model::Pi3aplus => 0x0e,
            Model::Cm3 => 0x0a,
            Model::Cm3plus => 0x10,
            Model::Zero2w => 0x12,
            Model::Pi5 => 0x17,
            Model::Cm5 => 0x18,
            Model::Pi500 => 0x19,
        }
    }

    /// The device tree that the firmware loads without `device_tree`. The
    /// 3A+ loads the tree of the 3B+, and the CM3+ that of the CM3 (RM1):
    /// the boot partition of Raspberry Pi OS has no tree of their own. The
    /// CM5 loads the tree of a CM5 with eMMC on its IO board, as the design
    /// names it (RM1); its SD card is the card in the slot of that eMMC.
    pub fn tree(self) -> &'static str {
        match self {
            Model::Pi4b => "bcm2711-rpi-4-b.dtb",
            Model::Pi400 => "bcm2711-rpi-400.dtb",
            Model::Cm4 => "bcm2711-rpi-cm4.dtb",
            Model::Pi3b => "bcm2710-rpi-3-b.dtb",
            Model::Pi3bplus | Model::Pi3aplus => "bcm2710-rpi-3-b-plus.dtb",
            Model::Cm3 | Model::Cm3plus => "bcm2710-rpi-cm3.dtb",
            Model::Zero2w => "bcm2710-rpi-zero-2-w.dtb",
            Model::Pi5 => "bcm2712-rpi-5-b.dtb",
            Model::Pi500 => "bcm2712-rpi-500.dtb",
            Model::Cm5 => "bcm2712-rpi-cm5-cm5io.dtb",
        }
    }

    /// Whether the board is of group B2, the BCM2711.
    pub fn is_b2(self) -> bool {
        matches!(self, Model::Pi4b | Model::Pi400 | Model::Cm4)
    }

    /// Whether the board is of group B3, the BCM2712.
    pub fn is_b3(self) -> bool {
        matches!(self, Model::Pi5 | Model::Pi500 | Model::Cm5)
    }

    /// The kernels that the firmware tries without `kernel`, in order: a
    /// Pi 5 takes `kernel_2712.img`, the kernel with 16K pages, when the
    /// partition has it (RF4, the boot documentation of the Pi 5).
    pub fn kernels(self) -> &'static [&'static str] {
        if self.is_b3() {
            &["kernel_2712.img", "kernel8.img"]
        } else {
            &["kernel8.img"]
        }
    }

    /// Whether the secondary CPUs wait in the spin table of the tree (B1
    /// and B2), whose stub page the tree reserves (RK6). The Pi 5 starts
    /// them through PSCI on `SMC`.
    pub fn spin_table(self) -> bool {
        !self.is_b3()
    }

    /// The unit names of the console's PL011 and of the agent's UART
    /// (RF6): the same on the boards of B2 and of B1, whose trees name both
    /// at the same bus addresses. On the Pi 5 the console is the debug PL011
    /// of the SoC; the agent's UART is the PL011 `uart0` of RP1
    /// (`serial@30000`, card RC16).
    fn uarts(self) -> (&'static str, Option<&'static str>) {
        if self.is_b3() {
            ("serial@7d001000", Some("serial@30000"))
        } else {
            ("serial@7e201000", Some("serial@7e215040"))
        }
    }

    /// The units that the stage turns off because nothing answers behind
    /// them and their driver waits (RF6, RD4): the Pi 5's SPI to the
    /// bootloader's flash (`spi10`), whose `spidev` child times out on each
    /// transfer, and RP1's PIO and firmware driver. The latter queries
    /// the firmware version through RP1's mailbox during probe.
    fn idle_units(self) -> &'static [&'static str] {
        if self.is_b3() {
            &["spi@7d004000", "pio@178000", "rp1_firmware"]
        } else {
            &[]
        }
    }

    /// The number of the CPU whose `reg` (its MPIDR) is `reg`: the Pi 5
    /// numbers its CPUs at affinity level 1 (0x000 to 0x300), B2 at level 0.
    fn cpu_number(self, reg: u32) -> u32 {
        if self.is_b3() { (reg >> 8) & 0xff } else { reg }
    }

    /// The device of the alias `serial1` on the command line: the mini
    /// UART on B2 and B1, and on the Pi 5 the PL011 of RP1, the second PL011.
    fn serial1(self) -> &'static str {
        if self.is_b3() { "ttyAMA1" } else { "ttyS0" }
    }

    /// The default `gpu_mem` in MiB (*from memory* of the `config.txt`
    /// documentation: 76 on a Pi 4, the 400 and the CM4 among them, 64 on
    /// the boards of B1). The
    /// Pi 5's firmware keeps no such split; the stage keeps 64 MiB at the
    /// top of the first gigabyte for the framebuffer of RC17.
    fn gpu_mem(self) -> u64 {
        if self.is_b2() { 76 } else { 64 }
    }
}

/// The unit names of the two USB hosts of the BCM2711 that `otg_mode`
/// chooses between on a CM4 (RS3: `bcm2711-rpi-cm4.dtb` has both disabled,
/// the SoC's xHCI under `/scb` and the DWC2 under `/soc`).
pub const SOC_XHCI: &str = "xhci@7e9c0000";
pub const DWC2: &str = "usb@7e980000";

/// What the firmware knows of the board it runs on.
#[derive(Debug, Clone)]
pub struct Board {
    pub model: Model,
    pub memory_mib: u64,
    pub vcpus: u32,
    pub revision: u32,
    pub serial: u64,
    pub mac: [u8; 6],
    /// Where the RAM is: (base, size), as the machine maps it. The first
    /// region starts at 0.
    pub ram: Vec<(u64, u64)>,
    /// `kaslr-seed` and `rng-seed`, from the host's entropy.
    pub seed: [u8; 72],
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("the SD card image: {0}")]
    Partition(String),
    #[error("the boot partition: {0}")]
    Fat(String),
    #[error("the boot partition has no {0}")]
    NotFound(String),
    #[error("{file} on the boot partition is larger than {limit} bytes")]
    TooLarge { file: String, limit: u64 },
    #[error("the device tree: {0}")]
    Tree(String),
    #[error("the kernel: {0}")]
    Kernel(String),
    #[error("the boot images do not fit: {0}")]
    Layout(String),
}

/// What the stage honoured and what it ignored, line by line (RF1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Log {
    pub honoured: Vec<String>,
    pub ignored: Vec<String>,
}

impl Log {
    pub fn honoured(&mut self, line: String) {
        self.honoured.push(line);
    }

    pub fn ignored(&mut self, line: String) {
        self.ignored.push(line);
    }
}

/// The result of the stage.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// (address, bytes): the kernel, the initial RAM disk and the tree.
    pub loads: Vec<(u64, Vec<u8>)>,
    /// Where the first CPU enters the kernel, and the tree's address (X0).
    pub entry: u64,
    pub dtb: u64,
    /// The edited tree, as loaded.
    pub tree: Tree,
    /// The command line of the kernel, which the mailbox reports too.
    pub cmdline: String,
    /// The memory of the ARM below the VideoCore's, and the VideoCore's:
    /// (base, size) each, as the mailbox reports them.
    pub arm_memory: (u32, u32),
    pub vc_memory: (u32, u32),
    /// `framebuffer_width`, `_height` and `_depth` when they are set (RC4).
    pub framebuffer: (Option<u32>, Option<u32>, Option<u32>),
    /// `enable_uart` as it is set.
    pub enable_uart: Option<bool>,
    pub log: Log,
}

/// An arm64 kernel image: a gzip file is unpacked (RF4), and the image
/// header gives its load offset and the memory it takes. A 32-bit kernel is
/// refused, with the name of the file.
pub fn kernel_image(raw: Vec<u8>, name: &str) -> Result<(Vec<u8>, u64, u64), Error> {
    let image = if raw.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut unpacked = Vec::new();
        flate2::read::GzDecoder::new(&raw[..])
            .take(MAX_KERNEL + 1)
            .read_to_end(&mut unpacked)
            .map_err(|e| Error::Kernel(format!("unpacking {name}: {e}")))?;
        unpacked
    } else {
        raw
    };
    if image.len() as u64 > MAX_KERNEL {
        return Err(Error::Kernel(format!(
            "{name} is larger than {MAX_KERNEL} bytes"
        )));
    }
    if image.get(0x38..0x3c) != Some(b"ARM\x64") {
        return Err(Error::Kernel(format!(
            "{name} is no arm64 image: a 32-bit kernel does not run here"
        )));
    }
    let offset = u64::from_le_bytes(image[8..16].try_into().unwrap());
    let size = u64::from_le_bytes(image[16..24].try_into().unwrap());
    let size = size.max(image.len() as u64);
    Ok((image, offset, size))
}

/// `a + b` for an address of the boot images, refused past the last byte.
/// The kernel header, `initramfs <address>` and the files' sizes come from
/// the SD card, which the guest can write before a reset (RC3 review F3).
fn add(a: u64, b: u64, what: &str) -> Result<u64, Error> {
    a.checked_add(b)
        .ok_or_else(|| Error::Layout(format!("{what}: {a:#x} + {b:#x} is past any address")))
}

/// `at` rounded up to a multiple of `align`, refused past the last byte.
fn align_up(at: u64, align: u64, what: &str) -> Result<u64, Error> {
    at.checked_next_multiple_of(align)
        .ok_or_else(|| Error::Layout(format!("{what}: {at:#x} is past any address")))
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Run the firmware stage over the SD card image.
pub fn prepare(disk: &mut dyn DiskImage, board: &Board) -> Result<Prepared, Error> {
    let mut fat = fat::Fat::open(disk)?;
    let mut log = Log::default();
    let config = match fat.read_file("config.txt", MAX_TEXT)? {
        Some(bytes) => {
            let mut read = |name: &str| fat.read_file(name, MAX_TEXT).ok().flatten().map(text);
            // `read` borrows `fat`; the text is read first.
            let source = text(bytes);
            config::parse(&source, board, &mut read, &mut log)
        }
        None => {
            log.honoured("config.txt: absent, the defaults apply".into());
            Config::default()
        }
    };
    for (key, value) in &config.values {
        log.honoured(format!("config.txt: {key}={value}"));
    }
    stage(&mut fat, board, &config, log)
}

fn stage(
    fat: &mut fat::Fat<'_>,
    board: &Board,
    config: &Config,
    mut log: Log,
) -> Result<Prepared, Error> {
    if config.flag("arm_64bit") == Some(false) {
        return Err(Error::Kernel(
            "config.txt says arm_64bit=0: a 32-bit kernel does not run here".into(),
        ));
    }
    let prefix = config.get("os_prefix").unwrap_or_default().to_string();
    let prefixed = |name: &str| format!("{prefix}{name}");

    // The kernel (RF4).
    let kernel_name = match config.get("kernel") {
        Some(name) => prefixed(name),
        None => {
            let mut found = None;
            for name in board.model.kernels() {
                if fat.find(&prefixed(name))?.is_some() {
                    found = Some(prefixed(name));
                    break;
                }
            }
            match found {
                Some(name) => name,
                None => {
                    let thirty_two: Vec<String> = ["kernel7l.img", "kernel7.img", "kernel.img"]
                        .iter()
                        .map(|n| prefixed(n))
                        .filter(|n| fat.find(n).ok().flatten().is_some())
                        .collect();
                    return Err(Error::Kernel(format!(
                        "the boot partition has no 64-bit kernel {}{}",
                        prefixed(board.model.kernels()[0]),
                        if thirty_two.is_empty() {
                            String::new()
                        } else {
                            format!(
                                ": {} is a 32-bit kernel, which does not run here",
                                thirty_two.join(", ")
                            )
                        }
                    )));
                }
            }
        }
    };
    let raw = fat
        .read_file(&kernel_name, MAX_KERNEL)?
        .ok_or_else(|| Error::Kernel(format!("the boot partition has no {kernel_name}")))?;
    let (kernel, offset, kernel_size) = kernel_image(raw, &kernel_name)?;
    log.honoured(format!("kernel: {kernel_name}"));
    let kernel_at = add(KERNEL_BASE, offset, "the kernel's text_offset")?;
    let kernel_end = add(kernel_at, kernel_size, "the kernel's image_size")?;

    // The initial RAM disk: `initramfs`, else `auto_initramfs`.
    let initramfs = match &config.initramfs {
        Some((name, placement)) => Some((prefixed(name), placement.clone(), true)),
        None if config.flag("auto_initramfs") == Some(true) => {
            let base = kernel_name.rsplit('/').next().unwrap_or(&kernel_name);
            base.strip_prefix("kernel")
                .and_then(|rest| rest.strip_suffix(".img"))
                .map(|suffix| {
                    (
                        prefixed(&format!("initramfs{suffix}")),
                        Placement::FollowKernel,
                        false,
                    )
                })
        }
        None => None,
    };
    let mut initrd = None;
    if let Some((name, placement, required)) = initramfs {
        match fat.read_file(&name, MAX_INITRAMFS)? {
            Some(bytes) => {
                let at = match placement {
                    Placement::FollowKernel => {
                        align_up(kernel_end, 0x1000, "the initial RAM disk")?
                    }
                    Placement::Address(address) => address,
                };
                log.honoured(format!("initramfs: {name} at {at:#x}"));
                initrd = Some((at, bytes));
            }
            None if required => {
                return Err(Error::NotFound(format!("{name}, which config.txt names")));
            }
            None => log.honoured(format!("auto_initramfs: no {name}, none is loaded")),
        }
    }

    // The tree.
    let tree_name = prefixed(config.get("device_tree").unwrap_or(board.model.tree()));
    if config.get("device_tree") == Some("") {
        return Err(Error::Tree(
            "config.txt says device_tree= : a boot without a device tree does not run here".into(),
        ));
    }
    let blob = fat
        .read_file(&tree_name, MAX_DTB)?
        .ok_or_else(|| Error::NotFound(tree_name.clone()))?;
    let mut tree = Tree::parse(&blob)?;
    log.honoured(format!("device tree: {tree_name}"));

    // `dtparam` and `dtoverlay` (RF7), before the stage's own edits, as
    // the firmware of a board applies them.
    let overlay_dir = prefixed(config.get("overlay_prefix").unwrap_or("overlays/"));
    let mut read = |name: &str| fat.read_file(name, MAX_DTB).ok().flatten();
    overlay::apply_all(
        &mut tree,
        &config.overlays,
        &overlay_dir,
        &mut read,
        &mut log,
    );

    let cmdline_name = prefixed(config.get("cmdline").unwrap_or("cmdline.txt"));
    let cmdline_txt = match fat.read_file(&cmdline_name, MAX_TEXT)? {
        Some(bytes) => {
            log.honoured(format!("command line: {cmdline_name}"));
            text(bytes)
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string()
        }
        None => {
            log.ignored(format!("command line: no {cmdline_name}"));
            String::new()
        }
    };

    // Memory: `total_mem` caps the RAM, `gpu_mem` takes the top of the
    // first gigabyte (RF5).
    let total = config
        .number("total_mem")
        .map_or(board.memory_mib, |cap| cap.min(board.memory_mib));
    let gpu_key = match total {
        0..=256 => "gpu_mem_256",
        257..=512 => "gpu_mem_512",
        _ => "gpu_mem_1024",
    };
    let gpu_mem = config
        .number(gpu_key)
        .or_else(|| config.number("gpu_mem"))
        .unwrap_or(board.model.gpu_mem())
        .clamp(16, 512);
    // `total_mem` is capped by the board's memory, so the shift fits; a
    // `total_mem` below `gpu_mem` leaves the ARM no memory, and is refused.
    let total_bytes = total
        .checked_mul(1 << 20)
        .ok_or_else(|| Error::Layout(format!("total_mem={total} is past any memory")))?;
    let first_gb = total_bytes.min(1 << 30);
    let vc_base = first_gb.checked_sub(gpu_mem << 20).ok_or_else(|| {
        Error::Layout(format!(
            "total_mem={total} leaves no memory to the ARM below gpu_mem={gpu_mem}"
        ))
    })?;
    let memory = memory_regions(board, total_bytes, vc_base);

    let framebuffer = (
        config.number("framebuffer_width").map(|v| v as u32),
        config.number("framebuffer_height").map(|v| v as u32),
        config.number("framebuffer_depth").map(|v| v as u32),
    );

    // The command line: the tree's, then the firmware's, then the file's.
    let mut cmdline = String::new();
    let tree_args = tree
        .node("/chosen")
        .and_then(|c| c.string("bootargs"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut push = |part: &str| {
        if !part.is_empty() {
            if !cmdline.is_empty() {
                cmdline.push(' ');
            }
            cmdline.push_str(part);
        }
    };
    push(&tree_args);
    // RF6 enables the mini UART for the agent, and an 8250 port is what
    // the kernel registers it as: the trees of the boards whose mini UART is
    // the console have `8250.nr_uarts=1` in their `bootargs`, those of the
    // CM3 and the CM3+ do not, and without it the kernel has no port for it
    // (`unable to register 8250 port`, card RC13). The Pi 5 has no mini
    // UART: its agent's is RP1's PL011 (RC16).
    if !board.model.is_b3()
        && board.model.uarts().1.is_some()
        && !tree_args.contains("8250.nr_uarts=")
        && !cmdline_txt.contains("8250.nr_uarts=")
    {
        push("8250.nr_uarts=1");
        log.honoured(
            "command line: 8250.nr_uarts=1, the port of the agent's mini UART (RF6)".into(),
        );
    }
    if config.flag("disable_commandline_tags") == Some(true) {
        log.honoured(
            "disable_commandline_tags=1: the firmware adds nothing to the command line".into(),
        );
    } else {
        // What the firmware of a Pi adds after the tree's own arguments,
        // *from memory* of `/proc/cmdline` on one: the framebuffer size when
        // it is set, and where the VideoCore's memory is. The DMA pool and
        // the count of 8250 ports are in the tree's `bootargs` already.
        let mut firmware = String::new();
        if let (Some(w), Some(h)) = (framebuffer.0, framebuffer.1) {
            let _ = write!(firmware, "bcm2708_fb.fbwidth={w} bcm2708_fb.fbheight={h} ");
        }
        let _ = write!(
            firmware,
            "vc_mem.mem_base={vc_base:#x} vc_mem.mem_size={first_gb:#x}"
        );
        push(&firmware);
    }
    push(&cmdline_txt);

    // Where everything goes: the RAM disk after the kernel, the tree after
    // both on a 2 MiB boundary.
    let mut end = kernel_end;
    if let Some((at, bytes)) = &initrd {
        let initrd_end = add(*at, bytes.len() as u64, "the initial RAM disk")?;
        if *at < kernel_end && initrd_end > kernel_at {
            return Err(Error::Layout(format!(
                "the initial RAM disk at {at:#x} overlaps the kernel"
            )));
        }
        end = end.max(initrd_end);
    }
    let dtb_at = align_up(end, 2 << 20, "the device tree")?;

    let cmdline = serial_consoles(&cmdline, board.model, &mut log);
    edit(
        &mut tree,
        board,
        &memory,
        &cmdline,
        initrd.as_ref(),
        &mut log,
    )?;
    usb_host(&mut tree, board, config.flag("otg_mode"), &mut log);
    let blob = tree.to_blob();
    if blob.len() as u64 > MAX_DTB {
        return Err(Error::Tree("the edited tree is larger than 2 MiB".into()));
    }
    let dtb_end = add(dtb_at, blob.len() as u64, "the device tree")?;
    if dtb_end > vc_base {
        return Err(Error::Layout(format!(
            "the kernel, the initial RAM disk and the tree end at {dtb_end:#x}, past the ARM's \
             memory at {vc_base:#x}"
        )));
    }

    let mut loads = vec![(kernel_at, kernel)];
    if let Some(initrd) = initrd {
        loads.push(initrd);
    }
    loads.push((dtb_at, blob));
    Ok(Prepared {
        loads,
        entry: kernel_at,
        dtb: dtb_at,
        tree,
        cmdline,
        arm_memory: (0, vc_base as u32),
        vc_memory: (vc_base as u32, (gpu_mem << 20) as u32),
        framebuffer,
        enable_uart: config.flag("enable_uart"),
        log,
    })
}

/// `console=serial0` and `console=serial1` name the device of the alias, as
/// the firmware of a Pi writes them (*from memory*): after RF6 `serial0` is
/// the PL011, `ttyAMA0`, and `serial1` the mini UART, `ttyS0` (the PL011 of
/// RP1, `ttyAMA1`, on a Pi 5). The kernel knows no console of the name
/// `serial0`.
fn serial_consoles(cmdline: &str, model: Model, log: &mut Log) -> String {
    let words: Vec<String> = cmdline
        .split_whitespace()
        .map(|word| {
            let Some(rest) = word.strip_prefix("console=") else {
                return word.to_string();
            };
            let (name, options) = rest
                .split_once(',')
                .map_or((rest, None), |(n, o)| (n, Some(o)));
            let device = match name {
                "serial0" => "ttyAMA0",
                "serial1" => model.serial1(),
                _ => return word.to_string(),
            };
            log.honoured(format!("command line: console={name} is console={device}"));
            match options {
                Some(options) => format!("console={device},{options}"),
                None => format!("console={device}"),
            }
        })
        .collect();
    words.join(" ")
}

/// The RAM of the ARM as `/memory` gives it: the first gigabyte below the
/// VideoCore's memory, then the rest of the RAM that the machine maps, up
/// to `total` bytes.
fn memory_regions(board: &Board, total: u64, vc_base: u64) -> Vec<(u64, u64)> {
    let mut out = vec![(0, vc_base)];
    let mut left = total;
    for (base, size) in &board.ram {
        let size = (*size).min(left);
        left -= size;
        let (start, stop) = (*base.max(&(1 << 30)), base + size);
        if stop > start {
            out.push((start, stop - start));
        }
    }
    out
}

fn cells(value: u64, count: u32) -> Vec<u32> {
    match count {
        1 => vec![value as u32],
        _ => vec![(value >> 32) as u32, value as u32],
    }
}

/// Find the node whose name is `unit`, anywhere in the tree.
fn find_unit(tree: &Tree, unit: &str) -> Option<String> {
    tree.paths(|node| node.name == unit).into_iter().next()
}

/// The edits of the tree (RF5, RF6, RK2, RK6, RK7).
fn edit(
    tree: &mut Tree,
    board: &Board,
    memory: &[(u64, u64)],
    cmdline: &str,
    initrd: Option<&(u64, Vec<u8>)>,
    log: &mut Log,
) -> Result<(), Error> {
    let (address_cells, size_cells) = tree.root.address_cells();
    // `/memory@0`: the RAM of the ARM. Any other memory node goes.
    let others: Vec<String> = tree
        .paths(|node| node.name.starts_with("memory@") && node.name != "memory@0")
        .into_iter()
        .filter(|path| path.matches('/').count() == 1)
        .collect();
    for path in others {
        tree.remove(&path);
    }
    // A region larger than one size cell holds is cut into pieces of 2
    // GiB, as the trees of an 8 GiB board have them.
    let mut split = Vec::new();
    for (base, size) in memory {
        let chunk = if size_cells == 1 && *size > u64::from(u32::MAX) {
            0x8000_0000
        } else {
            u64::MAX
        };
        let (mut base, mut left) = (*base, *size);
        while left > 0 {
            let size = left.min(chunk);
            split.push((base, size));
            base += size;
            left -= size;
        }
    }
    let reg: Vec<u32> = split
        .iter()
        .flat_map(|(base, size)| {
            let mut cell = cells(*base, address_cells);
            cell.extend(cells(*size, size_cells));
            cell
        })
        .collect();
    let node = tree.root.child_or_new("memory@0");
    node.set_string("device_type", "memory");
    node.set_cells("reg", &reg);

    // `/chosen`.
    let chosen = tree.root.child_or_new("chosen");
    chosen.set_string("bootargs", cmdline);
    match initrd {
        Some((at, bytes)) => {
            chosen.set("linux,initrd-start", at.to_be_bytes().to_vec());
            // Checked by the layout before the edits.
            chosen.set(
                "linux,initrd-end",
                at.saturating_add(bytes.len() as u64).to_be_bytes().to_vec(),
            );
        }
        None => {
            chosen.remove("linux,initrd-start");
            chosen.remove("linux,initrd-end");
        }
    }
    chosen.set("kaslr-seed", board.seed[..8].to_vec());
    chosen.set("rng-seed", board.seed[8..].to_vec());
    if chosen.property("stdout-path").is_none() {
        chosen.set_string("stdout-path", "serial0:115200n8");
    }

    // The identity of the board.
    tree.root
        .set_string("serial-number", &format!("{:016x}", board.serial));
    let system = tree.root.child_or_new("system");
    system.set_cells("linux,revision", &[board.revision]);
    system.set_cells(
        "linux,serial",
        &[(board.serial >> 32) as u32, board.serial as u32],
    );
    if let Some(path) = tree.alias("ethernet0")
        && let Some(node) = tree.node_mut(&path)
    {
        node.set("local-mac-address", board.mac.to_vec());
    }

    // The page of the stub of the secondary CPUs (RK6), on a board whose
    // CPUs wait in a spin table.
    if board.model.spin_table() && !tree.reservations.contains(&STUB_PAGE) {
        tree.reservations.insert(0, STUB_PAGE);
    }
    // The CPUs that have no vCPU (RK7), and the PMU the CPU lacks (RK2).
    let cpus: Vec<String> = tree
        .paths(|node| node.name.starts_with("cpu@"))
        .into_iter()
        .filter(|path| path.starts_with("/cpus/"))
        .collect();
    for path in cpus {
        let id = tree
            .node(&path)
            .and_then(|n| n.property("reg"))
            // The last cell of `reg`; a `reg` shorter than a cell, which a
            // guest's tree can have, is CPU 0.
            .and_then(|r| r.get(r.len().checked_sub(4)?..))
            .and_then(|r| <[u8; 4]>::try_from(r).ok())
            .map(|r| board.model.cpu_number(u32::from_be_bytes(r)))
            .unwrap_or(0);
        if id >= board.vcpus {
            tree.remove(&path);
            log.honoured(format!(
                "tree: {path} removed, the machine has {} vCPUs",
                board.vcpus
            ));
        }
    }
    let pmus: Vec<String> = tree
        .paths(|node| {
            node.compatible()
                .any(|c| c.starts_with("arm,") && c.ends_with("-pmu"))
        })
        .into_iter()
        .filter(|path| path.matches('/').count() == 1)
        .collect();
    for path in pmus {
        tree.remove(&path);
        log.honoured(format!("tree: {path} removed, the CPU has no PMU"));
    }

    // RF6: no radio; the PL011 is serial0 and the console, the mini UART
    // serial1 and the agent's port.
    let mut radios =
        tree.paths(|node| node.name.starts_with("bluetooth") || node.name.starts_with("wifi@"));
    // The UART of the radio goes with it where it is no console: the
    // Bluetooth UART of the Pi 5 (`brcm,bcm7271-uart`, RD4), whose driver
    // has nothing to talk to. On B2 the radio's UART is the PL011, the
    // console, which is turned on again below.
    let uarts: Vec<String> = radios
        .iter()
        .filter(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|n| n.starts_with("bluetooth"))
        })
        .filter_map(|path| path.rsplit_once('/').map(|(parent, _)| parent.to_string()))
        .filter(|parent| !parent.is_empty())
        .collect();
    // The SD host of the radio goes with it, as the overlay `disable-wifi`
    // does: with no card behind it its driver waits on each command.
    let hosts: Vec<String> = radios
        .iter()
        .filter(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|n| n.starts_with("wifi@"))
        })
        .filter_map(|path| path.rsplit_once('/').map(|(parent, _)| parent.to_string()))
        .filter(|parent| !parent.is_empty())
        .collect();
    radios.extend(hosts);
    radios.extend(uarts);
    for path in radios {
        if let Some(node) = tree.node_mut(&path) {
            node.set_string("status", "disabled");
        }
    }
    for unit in board.model.idle_units() {
        if let Some(path) = find_unit(tree, unit)
            && let Some(node) = tree.node_mut(&path)
        {
            node.set_string("status", "disabled");
            log.honoured(format!("tree: {path} is off: nothing answers behind it"));
        }
    }
    let (console, agent) = board.model.uarts();
    let console = find_unit(tree, console)
        .ok_or_else(|| Error::Tree(format!("the tree has no {console}, the console's PL011")))?;
    let agent = agent
        .map(|agent| {
            find_unit(tree, agent)
                .ok_or_else(|| Error::Tree(format!("the tree has no {agent}, the agent's UART")))
        })
        .transpose()?;
    for path in std::iter::once(&console).chain(agent.as_ref()) {
        if let Some(node) = tree.node_mut(path) {
            node.set_string("status", "okay");
        }
    }
    let aliases = tree.root.child_or_new("aliases");
    // The other aliases of the console go: the PL011 takes the line of
    // `serial0`, `ttyAMA0` (the Pi 5's tree names its debug PL011
    // `serial10` and `uart10`, and its `stdout-path` too).
    let others: Vec<String> = aliases
        .properties
        .iter()
        .filter(|(name, value)| {
            (name.starts_with("serial") || name.starts_with("uart"))
                && name != "serial0"
                && name != "serial1"
                && value.strip_suffix(&[0]).unwrap_or(value) == console.as_bytes()
        })
        .map(|(name, _)| name.clone())
        .collect();
    for name in &others {
        aliases.remove(name);
    }
    aliases.set_string("serial0", &console);
    let chosen = tree.root.child_or_new("chosen");
    if others.iter().any(|name| {
        chosen
            .string("stdout-path")
            .is_some_and(|s| s.split(':').next() == Some(name))
    }) {
        chosen.set_string("stdout-path", "serial0:115200n8");
    }
    match &agent {
        Some(agent) => {
            tree.root
                .child_or_new("aliases")
                .set_string("serial1", agent);
            tree.root
                .child_or_new("chosen")
                .set_string("vmlab,agent-uart", agent);
            log.honoured(format!(
                "tree: no radio; serial0 is {console}, the console; serial1 is {agent}, the \
                 agent's port"
            ));
        }
        None => log.honoured(format!(
            "tree: no radio; serial0 is {console}, the console; the board has no agent's UART"
        )),
    }
    Ok(())
}

/// `otg_mode=1` on a CM4: the firmware turns on the SoC's xHCI in host
/// mode and leaves the DWC2 off (*from memory* of the documentation of
/// `otg_mode`, and the comment of the `[cm4]` section in the `config.txt`
/// of Raspberry Pi OS: "Enable host mode on the 2711 built-in XHCI USB
/// controller"). The machine has that xHCI behind an MMIO front end
/// (RC7, RG4). Without the key both stay as the tree has them, disabled,
/// and the CM4 has no USB host. On the other boards the key is named and
/// ignored: their USB host is the VL805, on group B1 the DWC2, on group B3
/// RP1's DWC3.
fn usb_host(tree: &mut Tree, board: &Board, otg_mode: Option<bool>, log: &mut Log) {
    let Some(otg) = otg_mode else {
        return;
    };
    if board.model != Model::Cm4 {
        log.ignored(format!(
            "config.txt: otg_mode={} is not applied: the USB host of this board is its {}",
            u8::from(otg),
            if board.model.is_b2() {
                "VL805"
            } else if board.model.is_b3() {
                "RP1's DWC3"
            } else {
                "DWC2"
            }
        ));
        return;
    }
    if !otg {
        return;
    }
    let Some(xhci) = find_unit(tree, SOC_XHCI) else {
        log.ignored(format!(
            "config.txt: otg_mode=1 is not applied: the tree has no {SOC_XHCI}"
        ));
        return;
    };
    if let Some(node) = tree.node_mut(&xhci) {
        node.set_string("status", "okay");
    }
    let dwc2 = find_unit(tree, DWC2);
    if let Some(node) = dwc2.as_ref().and_then(|path| tree.node_mut(path)) {
        node.set_string("status", "disabled");
    }
    log.honoured(format!(
        "tree: otg_mode=1: {xhci} is the USB host{}",
        dwc2.map(|path| format!(", {path} is off"))
            .unwrap_or_default()
    ));
}

#[cfg(test)]
mod tests;
