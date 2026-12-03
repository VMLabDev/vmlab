//! S1 on the Pi 4B machine (phase raspi, card RC1): the kernel of Raspberry
//! Pi OS boots on the emulator with the device tree that QEMU's `raspi4b`
//! hands its guest, loaded as it is (RF8), prints its log on the PL011,
//! brings up its four CPUs through the spin table, attaches to the
//! firmware through the mailbox, and stops where a machine with no SD card
//! stops: it cannot mount its root. The machine is stopped with `quit` on
//! the control socket.
//!
//! The inputs are not committed: `just raspi-s1` in `hv/` fetches the
//! kernel of `raspberrypi/firmware` pinned by sha256, dumps QEMU's tree for
//! it, and runs this test with `VMLAB_HV_TEST_RASPI_KERNEL` and
//! `VMLAB_HV_TEST_RASPI_DTB`. Without them it skips with a printed reason.
//! It needs no KVM. It waits for the kernel with no time limit of its own:
//! it ends when the log has the line, or when the machine ends.
//!
//! The framebuffer of card RC4 (RD7) has two tests at the same seam. One
//! needs no inputs and runs in `just ci::check`: a small program of ours,
//! in the place of the kernel, sets a mode through the mailbox, fills it,
//! waits for a byte on the console, and sets a second mode; the native frame
//! protocol shows the first mode's colour, then resizes to the second. The
//! other boots the Raspberry Pi OS kernel with its console on the
//! framebuffer (`just raspi-s1` gives it `VMLAB_HV_TEST_RASPI_DTB_TTY`, the
//! tree with `console=tty1`) and reads the screen with `tesseract`: the text
//! console shows what the kernel printed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::hv_binary;

/// Where the kernel stops without a root device.
const ROOT_PANIC: &str = "VFS: Unable to mount root fs on unknown-block(0,0)";

/// Lines that the log has on the way, each a part that this machine
/// brings: the A72, the tree, the four CPUs, the mailbox.
const ON_THE_WAY: &[&str] = &[
    "Booting Linux on physical CPU 0x0000000000 [0x410fd083]",
    "Machine model: Raspberry Pi 4 Model B",
    "arch_timer: cp15 timer running at 54.00MHz",
    "smp: Brought up 1 node, 4 CPUs",
    "CPU: All CPU(s) started at EL1",
    "raspberrypi-firmware soc:firmware: Attached to firmware",
    "iproc-rng200 fe104000.rng: hwrng registered",
];

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn input(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the kernel of Raspberry Pi OS and a device tree (just raspi-s1)"
)]
fn the_raspberry_pi_os_kernel_logs_to_its_root_on_the_pi_4b() {
    let (Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_KERNEL"),
        input("VMLAB_HV_TEST_RASPI_DTB"),
    ) else {
        eprintln!(
            "skipping S1 raspi: set VMLAB_HV_TEST_RASPI_KERNEL and VMLAB_HV_TEST_RASPI_DTB \
             (just raspi-s1)"
        );
        return;
    };
    boot_to_the_root("pi4b", 2048, kernel, dtb, ON_THE_WAY);
}

/// What the Pi 3B's log has on the way (card RC10): the A53, the tree, the
/// counter of the B1 crystal, the four CPUs, and the mailbox, whose
/// interrupt reaches the CPU through both controllers.
const B1_ON_THE_WAY: &[&str] = &[
    "Booting Linux on physical CPU 0x0000000000 [0x410fd034]",
    "Machine model: Raspberry Pi 3 Model B",
    "arch_timer: cp15 timer running at 19.20MHz",
    "smp: Brought up 1 node, 4 CPUs",
    "CPU: All CPU(s) started at EL1",
    "raspberrypi-firmware soc:firmware: Attached to firmware",
];

/// S1 of the Pi 3B (card RC10): the same kernel boots on our Pi 3B with
/// four vCPUs and the tree that QEMU's `raspi3b` hands it, its timer
/// interrupts, its IPIs and its peripherals' interrupts carried by the
/// ARM-local and the legacy controller, to the same root panic. `just
/// raspi-s1` gives it `VMLAB_HV_TEST_RASPI3B_DTB`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the kernel of Raspberry Pi OS and a device tree (just raspi-s1)"
)]
fn the_raspberry_pi_os_kernel_logs_to_its_root_on_the_pi_3b() {
    let (Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_KERNEL"),
        input("VMLAB_HV_TEST_RASPI3B_DTB"),
    ) else {
        eprintln!(
            "skipping S1 raspi3b: set VMLAB_HV_TEST_RASPI_KERNEL and VMLAB_HV_TEST_RASPI3B_DTB \
             (just raspi-s1)"
        );
        return;
    };
    boot_to_the_root("pi3b", 1024, kernel, dtb, B1_ON_THE_WAY);
}

/// Boot `kernel` with `dtb` on `board` with four vCPUs to the root panic,
/// check the log for `on_the_way`, and stop the machine with `quit`.
fn boot_to_the_root(
    board: &str,
    memory_mib: u64,
    kernel: PathBuf,
    dtb: PathBuf,
    on_the_way: &[&str],
) {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-")
        .tempdir()
        .unwrap();
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": board, "arch": "aarch64", "accel": "tcg", "machine": {"raspi": board},
        "vcpus": 4, "memory_mib": memory_mib,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [], "nics": [], "ports": [],
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(hv_binary())
            .env("VMLAB_HV_BOOT_INSTRUCTIONS", "1")
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let diagnostics = || {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            std::fs::read_to_string(&serial_log).unwrap_or_default(),
            std::fs::read_to_string(&hv_log).unwrap_or_default()
        )
    };
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let log = loop {
        let log = std::fs::read_to_string(&serial_log).unwrap_or_default();
        if log.contains(ROOT_PANIC) {
            break log;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "the machine ended before the kernel reached its root\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    eprintln!(
        "the kernel reached its root in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in on_the_way {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            diagnostics()
        );
    }
    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        status.success(),
        "quit must exit 0: {status}\n{}",
        diagnostics()
    );
    // The log of the boot, and the instruction counts of each vCPU that
    // VMLAB_HV_BOOT_INSTRUCTIONS asks vmlab-hv for at its end.
    eprintln!(
        "{}\n{}",
        log,
        std::fs::read_to_string(&hv_log).unwrap_or_default()
    );
}

/// What the boot from the SD card shows on the way to the login (card
/// RC2): the card found on the EMMC2, its partitions, the root mounted.
const SD_ON_THE_WAY: &[&str] = &[
    "mmc0: new high speed SDHC card at address b368",
    "mmcblk0: mmc0:b368 VMLAB",
    "mmcblk0: p1 p2",
    "EXT4-fs (mmcblk0p2): mounted filesystem",
];

/// The prompt of the serial console's getty.
const LOGIN: &str = "login:";

/// S1 of card RC2: Raspberry Pi OS Lite boots from its SD card, through
/// the EMMC2, to the login on the serial console. The kernel and the tree
/// are the image's own, the tree as QEMU's `raspi4b` hands it over with
/// the root of the image's `cmdline.txt` (RF8). The card is a qcow2
/// overlay on the pinned image, so the image is never written. `just
/// raspi-sd-s1` in `hv/` fetches the inputs and sets
/// `VMLAB_HV_TEST_RASPI_SD_IMAGE`, `VMLAB_HV_TEST_RASPI_SD_KERNEL` and
/// `VMLAB_HV_TEST_RASPI_SD_DTB`; without them it skips with a printed
/// reason. It waits with no time limit of its own.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires Raspberry Pi OS Lite (just raspi-sd-s1)"
)]
fn raspberry_pi_os_lite_boots_from_its_sd_card_to_the_login() {
    let (Some(image), Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_SD_IMAGE"),
        input("VMLAB_HV_TEST_RASPI_SD_KERNEL"),
        input("VMLAB_HV_TEST_RASPI_SD_DTB"),
    ) else {
        eprintln!(
            "skipping S1 raspi SD: set VMLAB_HV_TEST_RASPI_SD_IMAGE, \
             VMLAB_HV_TEST_RASPI_SD_KERNEL and VMLAB_HV_TEST_RASPI_SD_DTB (just raspi-sd-s1)"
        );
        return;
    };
    boot_from_sd(
        "pi4b",
        2048,
        &image,
        &kernel,
        &dtb,
        SD_ON_THE_WAY,
        "VMLAB_HV_TEST_RASPI_SD_LOG_OUT",
    );
}

/// S1 of card RC11: Raspberry Pi OS Lite boots from its SD card on the Pi
/// 3B, through SDHOST and the DMA engine, to the login on the serial
/// console. The kernel is the image's own; the tree is the image's
/// `bcm2710-rpi-3-b.dtb` as QEMU's `raspi3b` hands it over with the root of
/// the image's `cmdline.txt` (RF8). `just raspi3b-sd-s1` in `hv/` fetches
/// the inputs and sets `VMLAB_HV_TEST_RASPI_SD_IMAGE`,
/// `VMLAB_HV_TEST_RASPI_SD_KERNEL` and `VMLAB_HV_TEST_RASPI3B_SD_DTB`;
/// without them it skips with a printed reason. It waits with no time limit
/// of its own.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires Raspberry Pi OS Lite (just raspi3b-sd-s1)"
)]
fn raspberry_pi_os_lite_boots_from_sdhost_to_the_login_on_the_pi_3b() {
    let (Some(image), Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_SD_IMAGE"),
        input("VMLAB_HV_TEST_RASPI_SD_KERNEL"),
        input("VMLAB_HV_TEST_RASPI3B_SD_DTB"),
    ) else {
        eprintln!(
            "skipping S1 raspi3b SD: set VMLAB_HV_TEST_RASPI_SD_IMAGE, \
             VMLAB_HV_TEST_RASPI_SD_KERNEL and VMLAB_HV_TEST_RASPI3B_SD_DTB (just raspi3b-sd-s1)"
        );
        return;
    };
    boot_from_sd(
        "pi3b",
        1024,
        &image,
        &kernel,
        &dtb,
        SDHOST_ON_THE_WAY,
        "VMLAB_HV_TEST_RASPI3B_SD_LOG_OUT",
    );
}

/// What the kernel of the Pi 3B says on its way to the login: SDHOST bound
/// with its DMA channel, the card, its partitions and the root.
const SDHOST_ON_THE_WAY: &[&str] = &[
    "3f202000.mmc: loaded - DMA enabled (>1)",
    "new high speed SDHC card at address b368",
    "mmcblk0: p1 p2",
    "EXT4-fs (mmcblk0p2): mounted filesystem",
];

/// Boot `board` with `memory_mib` from a qcow2 overlay on `image`, with
/// `kernel` and `dtb` (RF8), to the serial login; check `on_the_way` in the
/// log, quit through the control socket, and keep the log at the path that
/// the variable `log_out` names.
fn boot_from_sd(
    board: &str,
    memory_mib: u64,
    image: &Path,
    kernel: &Path,
    dtb: &Path,
    on_the_way: &[&str],
    log_out: &str,
) {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-sd-")
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let size = std::fs::metadata(image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&card, size, Some(image), Some("raw"))
        .expect("an overlay on the image");
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": board, "arch": "aarch64", "accel": "tcg", "machine": {"raspi": board},
        "vcpus": 4, "memory_mib": memory_mib,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false}],
        "nics": [], "ports": [],
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(hv_binary())
            .env("VMLAB_HV_BOOT_INSTRUCTIONS", "1")
            .env(
                "RUST_LOG",
                std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()),
            )
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let diagnostics = || {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            std::fs::read_to_string(&serial_log).unwrap_or_default(),
            std::fs::read_to_string(&hv_log).unwrap_or_default()
        )
    };
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let log = loop {
        let log =
            String::from_utf8_lossy(&std::fs::read(&serial_log).unwrap_or_default()).into_owned();
        if log.contains(LOGIN) {
            break log;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended before the login\n{}", diagnostics());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!(
        "the login came after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in on_the_way {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            diagnostics()
        );
    }
    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        status.success(),
        "quit must exit 0: {status}\n{}",
        diagnostics()
    );
    // The overlay holds what the boot wrote, and the image is untouched.
    let written = vmlab_disk::ops::info(&card).expect("the overlay");
    eprintln!("the overlay after the boot: {written:?}");
    // The log of the boot, for RU4 and RO3, and the instruction counts.
    std::fs::write(
        std::env::var_os(log_out)
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.path().join("kept.log")),
        &log,
    )
    .unwrap();
    eprintln!(
        "{}\n{}",
        log,
        std::fs::read_to_string(&hv_log).unwrap_or_default()
    );
}

/// The program of the mode test, at the kernel's address 0x20_0000 behind
/// the header of an arm64 image (assembled with `llvm-mc -triple=aarch64`).
/// It sends the buffer at 0x20_0400, fills the buffer that the firmware
/// gave with red (32 bits, RGB order: red in the low byte), waits for a
/// byte on the PL011, sends the buffer at 0x20_0500, fills that one with
/// green (16 bits, RGB565), prints "ok" and waits.
const MODE_PROGRAM: &[u32] = &[
    0x5297_1001, // movz w1, #0xb880           the mailbox
    0x72bf_c001, // movk w1, #0xfe00, lsl #16
    0x5282_0007, // movz w7, #0x1000           the PL011
    0x72bf_c407, // movk w7, #0xfe20, lsl #16
    0x5280_8102, // movz w2, #0x0408           0xc020_0400 | channel 8
    0x72b8_0402, // movk w2, #0xc020, lsl #16
    0xb900_2022, // str w2, [x1, #0x20]
    0xb940_0023, // ldr w3, [x1]               take the answer
    0x5280_8009, // movz w9, #0x0400
    0x72a0_0409, // movk w9, #0x0020, lsl #16
    0xb940_4d24, // ldr w4, [x9, #76]          the base that came back
    0x1200_7484, // and w4, w4, #0x3fffffff
    0xb940_5125, // ldr w5, [x9, #80]          its size
    0x5280_1fe6, // movz w6, #0x00ff
    0xb800_4486, // str w6, [x4], #4
    0x7100_10a5, // subs w5, w5, #4
    0x54ff_ffc1, // b.ne the str
    0xb940_18e8, // ldr w8, [x7, #0x18]        FR
    0x3727_ffe8, // tbnz w8, #4, the ldr        until the FIFO has a byte
    0xb940_00e8, // ldr w8, [x7]
    0x5280_a102, // movz w2, #0x0508
    0x72b8_0402, // movk w2, #0xc020, lsl #16
    0xb900_2022, // str w2, [x1, #0x20]
    0xb940_0023, // ldr w3, [x1]
    0x5280_a009, // movz w9, #0x0500
    0x72a0_0409, // movk w9, #0x0020, lsl #16
    0xb940_4d24, // ldr w4, [x9, #76]
    0x1200_7484, // and w4, w4, #0x3fffffff
    0xb940_5125, // ldr w5, [x9, #80]
    0x5280_fc06, // movz w6, #0x07e0
    0x72a0_fc06, // movk w6, #0x07e0, lsl #16
    0xb800_4486, // str w6, [x4], #4
    0x7100_10a5, // subs w5, w5, #4
    0x54ff_ffc1, // b.ne the str
    0x528d_6de2, // movz w2, #0x6b6f           "o", then "k"
    0x3900_00e2, // strb w2, [x7]
    0x5308_7c42, // lsr w2, w2, #8
    0x3900_00e2, // strb w2, [x7]
    0x5280_0142, // movz w2, #0x0a
    0x3900_00e2, // strb w2, [x7]
    0xd503_205f, // wfe
    0x17ff_ffff, // b the wfe
];

/// A property buffer that sets a mode and allocates its buffer: the
/// physical and the virtual size, the depth, the allocation (alignment 16,
/// no buffer of the guest's) and the pitch. Word 19 is the base of the
/// answer and word 20 its size, where `MODE_PROGRAM` reads them.
fn mode_buffer(width: u32, height: u32, depth: u32) -> Vec<u32> {
    let mut words = vec![
        0,
        0, //
        0x0004_8003,
        8,
        8,
        width,
        height, //
        0x0004_8004,
        8,
        8,
        width,
        height, //
        0x0004_8005,
        4,
        4,
        depth, //
        0x0004_0001,
        8,
        4,
        16,
        0, //
        0x0004_0008,
        4,
        0,
        0, //
        0,
    ];
    words[0] = 4 * words.len() as u32;
    words
}

/// The kernel image of the mode test.
fn mode_image() -> Vec<u8> {
    // The header of an arm64 image: a branch to the code at 0x40, the
    // text offset 0, the image size, and the magic at 0x38.
    let mut words = vec![0x1400_0010, 0xd503_201f, 0, 0, 0x10_0000, 0, 0, 0];
    words.extend([0; 6]);
    words.extend([0x644d_5241, 0]);
    words.extend(MODE_PROGRAM);
    words.resize(0x400 / 4, 0);
    words.extend(mode_buffer(720, 480, 32));
    words.resize(0x500 / 4, 0);
    words.extend(mode_buffer(800, 600, 16));
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// One image of the frame stream: its size and its pixels as XRGB8888.
struct Shown {
    placeholder: bool,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Shown {
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * self.width + x) * 4) as usize;
        self.pixels[at..at + 4].try_into().unwrap()
    }
}

/// The frames of the native frame protocol, one at a time: each is read
/// out of its buffer and released.
struct Frames {
    client: vmlab_hv_display::Client,
    buffers: Vec<std::os::fd::OwnedFd>,
    size: (u32, u32, u32),
    configures: usize,
}

impl Frames {
    fn connect(path: &std::path::Path) -> Self {
        use vmlab_hv_display::{Capabilities, Client};
        let client = Client::connect(
            path,
            Capabilities(Capabilities::FRAMES | Capabilities::FRAME_FLAGS),
        )
        .expect("connect to display.sock");
        Self {
            client,
            buffers: Vec::new(),
            size: (0, 0, 0),
            configures: 0,
        }
    }

    fn next(&mut self) -> Shown {
        use std::os::unix::fs::FileExt;
        use vmlab_hv_display::{FrameFlags, Message, SurfaceKind};
        loop {
            let packet = self.client.receive().expect("a display message");
            match packet.message {
                Message::SurfaceConfigure {
                    width,
                    height,
                    stride,
                    kind: SurfaceKind::Shm,
                    ..
                } => {
                    self.buffers = packet.fds;
                    self.size = (width, height, stride);
                    self.configures += 1;
                }
                Message::FrameReady {
                    flags,
                    surface_id,
                    buffer,
                    seq,
                    ..
                } => {
                    let (width, height, stride) = self.size;
                    let mut raw = vec![0; stride as usize * height as usize];
                    std::fs::File::from(self.buffers[buffer as usize].try_clone().unwrap())
                        .read_exact_at(&mut raw, 0)
                        .unwrap();
                    self.client.release(surface_id, buffer, seq).unwrap();
                    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
                    for row in raw.chunks(stride as usize) {
                        pixels.extend_from_slice(&row[..width as usize * 4]);
                    }
                    return Shown {
                        placeholder: flags.0 & FrameFlags::PLACEHOLDER != 0,
                        width,
                        height,
                        pixels,
                    };
                }
                _ => {}
            }
        }
    }

    /// The next frame that `done` accepts.
    fn until(&mut self, done: impl Fn(&Shown) -> bool) -> Shown {
        loop {
            let shown = self.next();
            if done(&shown) {
                return shown;
            }
        }
    }
}

/// Launch `vmlab-hv` on `desc` in `dir`, and wait for its control socket.
fn launch(dir: &std::path::Path, desc: &serde_json::Value) -> (Machine, Client) {
    let machine = dir.join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(desc).unwrap()).unwrap();
    let control_path = dir.join("control.sock");
    let log_file = std::fs::File::create(dir.join("hv.log")).unwrap();
    let mut child = Machine(
        Command::new(hv_binary())
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                std::fs::read_to_string(dir.join("hv.log")).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    (child, control)
}

/// Quit the machine on its control socket; it exits 0.
fn quit(mut child: Machine, mut control: Client, dir: &std::path::Path) {
    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = child.0.wait().unwrap();
    assert!(
        status.success(),
        "quit must exit 0: {status}\n{}",
        std::fs::read_to_string(dir.join("hv.log")).unwrap_or_default()
    );
}

fn framebuffer_display() -> serde_json::Value {
    serde_json::json!({
        "device": "bcm2835-fb", "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
    })
}

#[test]
fn a_mode_set_through_the_mailbox_is_shown_and_a_second_mode_resizes_the_frames() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-fb-")
        .tempdir()
        .unwrap();
    let kernel = dir.path().join("kernel8.img");
    std::fs::write(&kernel, mode_image()).unwrap();
    // The machine reads only the magic of a tree: this kernel reads none.
    let dtb = dir.path().join("tree.dtb");
    std::fs::write(&dtb, [0xd0, 0x0d, 0xfe, 0xed, 0, 0, 0, 0x40]).unwrap();
    let console = dir.path().join("console.sock");
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "pi4b-fb", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": 1, "memory_mib": 1024,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [], "nics": [],
        "ports": [{"name": "console", "socket": console, "transport": "com1"}],
        "display": framebuffer_display(),
        "serial_log": serial_log,
    });
    let (child, control) = launch(dir.path(), &desc);
    let mut frames = Frames::connect(&dir.path().join("display.sock"));
    // The first mode, 720 x 480 in 32 bits, filled with red.
    const RED: [u8; 4] = [0, 0, 0xff, 0];
    const GREEN: [u8; 4] = [0, 0xff, 0, 0];
    let first = frames.until(|shown| {
        !shown.placeholder
            && (shown.width, shown.height) == (720, 480)
            && shown.pixel(719, 479) == RED
    });
    assert_eq!(first.pixel(0, 0), RED);
    let configures = frames.configures;
    // A byte on the console lets the program set the second mode.
    let mut socket = std::os::unix::net::UnixStream::connect(&console).unwrap();
    std::io::Write::write_all(&mut socket, b"x").unwrap();
    let second = frames
        .until(|shown| (shown.width, shown.height) == (800, 600) && shown.pixel(799, 599) == GREEN);
    assert!(!second.placeholder);
    assert_eq!(second.pixel(0, 0), GREEN);
    assert!(
        frames.configures > configures,
        "the new mode is a new surface of the frame protocol"
    );
    loop {
        let log = std::fs::read_to_string(&serial_log).unwrap_or_default();
        if log.contains("ok\n") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    quit(child, control, dir.path());
}

/// The text of an image as `tesseract` reads it, the image doubled in both
/// directions first: the console's 8 x 16 font is small for it.
fn recognize(shown: &Shown) -> String {
    use std::io::Write;
    let (width, height) = (shown.width * 2, shown.height * 2);
    let mut pgm = format!("P5\n{width} {height}\n255\n").into_bytes();
    for y in 0..height {
        for x in 0..width {
            let [b, g, r, _] = shown.pixel(x / 2, y / 2);
            pgm.push(255 - ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8);
        }
    }
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "--psm", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("tesseract reads the screen (just raspi-s1 needs it)");
    child.stdin.take().unwrap().write_all(&pgm).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    String::from_utf8_lossy(&result.stdout).into_owned()
}

/// Lower case, with every run of other characters one space.
fn words_of(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the kernel of Raspberry Pi OS, a device tree and tesseract (just raspi-s1)"
)]
fn the_text_console_of_the_raspberry_pi_os_kernel_shows_what_it_printed() {
    let (Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_KERNEL"),
        input("VMLAB_HV_TEST_RASPI_DTB_TTY"),
    ) else {
        eprintln!(
            "skipping S1 raspi framebuffer: set VMLAB_HV_TEST_RASPI_KERNEL and \
             VMLAB_HV_TEST_RASPI_DTB_TTY (just raspi-s1)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-tty-")
        .tempdir()
        .unwrap();
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "pi4b-tty", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": 4, "memory_mib": 2048,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [], "nics": [], "ports": [],
        "display": framebuffer_display(),
        "serial_log": serial_log,
    });
    let started = Instant::now();
    let (mut child, control) = launch(dir.path(), &desc);
    // The last lines of the log, as the console shows them. A new
    // connection starts with the whole screen: one is made for each look,
    // as the stream sends nothing once the screen stops changing.
    // `tesseract` reads the "VFS" of the panic line as "ufs" in the 8 x 16
    // font: the words after it are compared.
    let expected = [
        words_of("Kernel panic - not syncing"),
        words_of("Unable to mount root fs on unknown-block(0,0)"),
        words_of("end Kernel panic"),
    ];
    let mut last = String::new();
    let shown = loop {
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "the machine ended before its console showed the root panic\n{}",
                std::fs::read_to_string(&serial_log).unwrap_or_default()
            );
        }
        let shown = Frames::connect(&dir.path().join("display.sock")).next();
        if !shown.placeholder {
            let text = words_of(&recognize(&shown));
            if expected.iter().all(|line| text.contains(line.as_str())) {
                break shown;
            }
            if text != last {
                eprintln!(
                    "the console at {:.1} s, {}x{}: {text}",
                    started.elapsed().as_secs_f64(),
                    shown.width,
                    shown.height
                );
                last = text;
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    };
    assert_eq!((shown.width, shown.height), (1024, 768));
    let log = loop {
        let log = std::fs::read_to_string(&serial_log).unwrap_or_default();
        if log.contains(ROOT_PANIC) {
            break log;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    for line in [
        "bcm2708_fb soc:fb: FB found 1 display(s)",
        "Registered framebuffer for display 0, size 1024x768",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    eprintln!(
        "the console after {:.1} s:\n{}",
        started.elapsed().as_secs_f64(),
        recognize(&shown)
    );
    quit(child, control, dir.path());
}

/// What the kernel prints of the PCIe host, the VL805 and the devices on
/// it (card RC5), as the log of a real Pi 4B prints it.
const USB_ON_THE_WAY: &[&str] = &[
    "brcm-pcie fd500000.pcie: link up, 5.0 GT/s PCIe x1 (SSC)",
    "pci 0000:00:00.0: [14e4:2711] type 01 class 0x060400 PCIe Root Port",
    "pci 0000:01:00.0: [1106:3483] type 00 class 0x0c0330 PCIe Endpoint",
    "xhci_hcd 0000:01:00.0: xHCI Host Controller",
    "[QEMU QEMU USB Keyboard] on usb-0000:01:00.0",
    "[QEMU QEMU USB Tablet] on usb-0000:01:00.0",
];

/// Words that a line of the host, the xHCI or the USB core must not hold
/// (RO3: a device of tier T1 has no probe error).
const PROBE_ERRORS: &[&str] = &["error", "fail", "timeout", "timed out", "not found"];

/// The drivers of the lines that [`PROBE_ERRORS`] applies to.
const USB_DRIVERS: &[&str] = &[
    "brcm-pcie",
    "pcieport",
    "0000:01:00.0",
    "xhci",
    "usb 1-",
    "usb 2-",
];

/// Lines of those drivers that name an error and are expected, each with
/// its reason.
const USB_ALLOWED: &[(&str, &str)] = &[(
    "supply vpcie",
    "the tree gives the PCIe host no regulators: the log of a real Pi 4B has the same lines",
)];

/// Where the help of SysRq starts in the kernel's log.
const SYSRQ_HELP: &str = "sysrq: HELP";

/// S1 of card RC5: Raspberry Pi OS Lite boots from its SD card with the
/// image's own tree, which keeps the PCIe host (QEMU's `raspi4b` deletes
/// it from its tree), to the serial login. On the way the kernel brings
/// the link up, finds the VL805 behind the root port and binds the xHCI,
/// and the keyboard and the tablet on it. Then Alt+SysRq+H, typed on that
/// keyboard over the display socket, reaches the kernel's console, which
/// prints the help of SysRq to the serial log. `just raspi-usb-s1` in
/// `hv/` fetches the inputs and sets `VMLAB_HV_TEST_RASPI_SD_IMAGE`,
/// `VMLAB_HV_TEST_RASPI_SD_KERNEL` and `VMLAB_HV_TEST_RASPI_USB_DTB`;
/// without them it skips with a printed reason. It waits with no time
/// limit of its own.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires Raspberry Pi OS Lite (just raspi-usb-s1)"
)]
fn the_vl805_lists_its_xhci_and_carries_keys_to_the_console() {
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    use vmlab_hv_proto::control::Capability;
    let (Some(image), Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_SD_IMAGE"),
        input("VMLAB_HV_TEST_RASPI_SD_KERNEL"),
        input("VMLAB_HV_TEST_RASPI_USB_DTB"),
    ) else {
        eprintln!(
            "skipping S1 raspi USB: set VMLAB_HV_TEST_RASPI_SD_IMAGE, \
             VMLAB_HV_TEST_RASPI_SD_KERNEL and VMLAB_HV_TEST_RASPI_USB_DTB (just raspi-usb-s1)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-usb-")
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let size = std::fs::metadata(&image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&card, size, Some(&image), Some("raw"))
        .expect("an overlay on the image");
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "pi4b", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": 4, "memory_mib": 2048,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false}],
        "nics": [], "ports": [],
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(hv_binary())
            .env(
                "RUST_LOG",
                std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()),
            )
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let serial =
        || String::from_utf8_lossy(&std::fs::read(&serial_log).unwrap_or_default()).into_owned();
    let diagnostics = || {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            serial(),
            std::fs::read_to_string(&hv_log).unwrap_or_default()
        )
    };
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    // The keyboard's input arrives over the display socket beside the
    // control socket, which says so.
    assert!(
        control.has_capability(Capability::Input),
        "{:?}",
        control.capabilities()
    );
    let keys = Display::connect(
        dir.path().join("display.sock"),
        Capabilities(Capabilities::INPUT),
    )
    .expect("the display socket");
    let log = loop {
        let log = serial();
        if log.contains(LOGIN) {
            break log;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended before the login\n{}", diagnostics());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!(
        "the login came after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in USB_ON_THE_WAY {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            diagnostics()
        );
    }
    let errors: Vec<&str> = log
        .lines()
        .filter(|line| USB_DRIVERS.iter().any(|driver| line.contains(driver)))
        .filter(|line| {
            let lower = line.to_lowercase();
            PROBE_ERRORS.iter().any(|word| lower.contains(word))
        })
        .filter(|line| !USB_ALLOWED.iter().any(|(part, _)| line.contains(part)))
        .collect();
    assert!(
        errors.is_empty(),
        "probe errors of the host or the xHCI: {errors:#?}\n{}",
        diagnostics()
    );
    // Alt+SysRq+H on the USB keyboard: SysRq is Alt with Print Screen.
    for (qcode, down) in [
        ("alt", true),
        ("print", true),
        ("h", true),
        ("h", false),
        ("print", false),
        ("alt", false),
    ] {
        keys.send(&Message::Key {
            qcode: qcode.into(),
            down,
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let typed = Instant::now();
    loop {
        if serial().contains(SYSRQ_HELP) {
            break;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "the machine ended before the SysRq reached the console\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!(
        "the SysRq reached the console {:.1} s after it was typed",
        typed.elapsed().as_secs_f64()
    );
    drop(keys);
    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        status.success(),
        "quit must exit 0: {status}\n{}",
        diagnostics()
    );
    std::fs::write(
        std::env::var_os("VMLAB_HV_TEST_RASPI_USB_LOG_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.path().join("kept.log")),
        serial(),
    )
    .unwrap();
    eprintln!("{}", serial());
}

/// The MAC of the GENET in the network S1: the OUI of Raspberry Pi
/// Trading, a host part of vmlab's own.
const NET_MAC: &str = "dc:a6:32:76:6d:01";
/// The length of each transfer: 100 MiB.
const TRANSFER: usize = 100 << 20;

/// A whole serial log, as text.
fn serial_text(path: &std::path::Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
}

/// The 64 hex digits that follow `tag` in `log`, from its last occurrence
/// that has them (the echo of a typed command line has the tag too).
fn tagged_sha256(log: &str, tag: &str) -> Option<String> {
    log.rmatch_indices(tag).find_map(|(at, _)| {
        let digits = log.get(at + tag.len()..at + tag.len() + 64)?;
        digits
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
            .then(|| digits.to_string())
    })
}

/// S1 of card RC6: Raspberry Pi OS Lite on the Pi 4B gets a DHCP lease
/// through the GENET and moves 100 MiB to the host and 100 MiB back over
/// TCP, each checked by its SHA-256 on both ends. The machine's one NIC is
/// a GENET on the stream attachment, and the test hosts the switch socket:
/// a DHCP server and a TCP peer (`vmlab_hv_tests::tcp_peer`) whose sink
/// takes the upload and whose source sends the download. The guest is the
/// image's own NetworkManager for the lease, and bash's `/dev/tcp` with
/// `head`, `cat` and `sha256sum` for the transfers, typed at a root shell on
/// the serial console (`systemd.debug_shell`). `just raspi-net-s1` in `hv/`
/// makes the inputs: those of `raspi-sd-s1` with the GENET node, which
/// QEMU's `raspi4b` removes from its tree because it has no GENET, put back
/// as the image's tree has it. Without them it skips with a printed reason.
/// It waits with no time limit of its own.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires Raspberry Pi OS Lite (just raspi-net-s1)"
)]
fn raspberry_pi_os_lite_gets_a_lease_and_moves_100_mib_each_way_through_the_genet() {
    use std::io::Write;
    use vmlab_hv_tests::tcp_peer::TcpPeer;

    let (Some(image), Some(kernel), Some(dtb)) = (
        input("VMLAB_HV_TEST_RASPI_SD_IMAGE"),
        input("VMLAB_HV_TEST_RASPI_SD_KERNEL"),
        input("VMLAB_HV_TEST_RASPI_NET_DTB"),
    ) else {
        eprintln!(
            "skipping S1 raspi net: set VMLAB_HV_TEST_RASPI_SD_IMAGE, \
             VMLAB_HV_TEST_RASPI_SD_KERNEL and VMLAB_HV_TEST_RASPI_NET_DTB (just raspi-net-s1)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-net-")
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let size = std::fs::metadata(&image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&card, size, Some(&image), Some("raw"))
        .expect("an overlay on the image");
    let switch = dir.path().join("switch.sock");
    let peer = TcpPeer::bind(&switch, TRANSFER).expect("the test peer");
    let serial_log = dir.path().join("serial.log");
    let console = dir.path().join("console.sock");
    let desc = serde_json::json!({
        "name": "pi4b", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": 4, "memory_mib": 2048,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": "",
                 "dtb": dtb},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false}],
        "nics": [{"model": "genet", "mac": NET_MAC,
                  "attachment": {"kind": "stream", "socket": switch}}],
        "ports": [{"transport": "com1", "name": "console", "socket": console}],
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(hv_binary())
            .env(
                "RUST_LOG",
                std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()),
            )
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let diagnostics = || {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}\n== peer ==\n{:?}",
            serial_text(&serial_log),
            std::fs::read_to_string(&hv_log).unwrap_or_default(),
            peer.report()
        )
    };
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let mut shell = std::os::unix::net::UnixStream::connect(&console).expect("the console");
    // The PL011 takes what is typed at the speed of a person better than a
    // whole line at once: a few bytes at a time.
    let type_line = |shell: &mut std::os::unix::net::UnixStream, line: &str| {
        for chunk in line.as_bytes().chunks(4) {
            shell.write_all(chunk).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let alive = |child: &mut Machine| {
        if child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended\n{}", diagnostics());
        }
    };
    // Each command ends by printing a marker that its own echo does not
    // contain: the shell computes it.
    let wait_for = |shell: &mut std::os::unix::net::UnixStream,
                    child: &mut Machine,
                    marker: &str,
                    every: Option<&str>|
     -> Instant {
        let mut typed = Instant::now() - Duration::from_secs(60);
        loop {
            if serial_text(&serial_log).contains(marker) {
                return Instant::now();
            }
            alive(child);
            if let Some(line) = every
                && typed.elapsed() > Duration::from_secs(5)
            {
                type_line(shell, line);
                typed = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };

    // The root shell of systemd's debug-shell on the PL011.
    wait_for(
        &mut shell,
        &mut child,
        "READY-42",
        Some("\recho READY-$((6*7))\r"),
    );
    eprintln!("the shell after {:.1} s", started.elapsed().as_secs_f64());
    // NetworkManager asks the peer for a lease.
    wait_for(
        &mut shell,
        &mut child,
        "LEASE-3",
        Some("\rip -4 addr show | grep -q 'inet 10.42.0.50/24' && echo LEASE-$((1+2))\r"),
    );
    let leased = started.elapsed();
    let report = peer.report();
    let mac: Vec<u8> = NET_MAC
        .split(':')
        .map(|part| u8::from_str_radix(part, 16).unwrap())
        .collect();
    assert_eq!(
        report.leased_to.map(|m| m.to_vec()),
        Some(mac),
        "the lease went to the GENET's MAC\n{}",
        diagnostics()
    );
    eprintln!("the lease after {:.1} s", leased.as_secs_f64());

    // Up: 100 MiB of the guest's randomness to the sink.
    type_line(
        &mut shell,
        &format!(
            "head -c {TRANSFER} /dev/urandom > /dev/shm/up; \
                 echo UPSUM=$(sha256sum /dev/shm/up | cut -c1-64); \
                 cat /dev/shm/up > /dev/tcp/10.42.0.1/{}; echo UP-$((2+2))DONE\r",
            vmlab_hv_tests::tcp_peer::SINK_PORT
        ),
    );
    // The transfer starts when the guest has its sum.
    let up_start = loop {
        if tagged_sha256(&serial_text(&serial_log), "UPSUM=").is_some() {
            break Instant::now();
        }
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(250));
    };
    let up_end = wait_for(&mut shell, &mut child, "UP-4DONE", None);
    let up_sum = tagged_sha256(&serial_text(&serial_log), "UPSUM=").expect("the guest's sum");
    while peer.report().sunk.is_empty() {
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(100));
    }
    let (up_len, up_peer_sum) = peer.report().sunk[0].clone();
    assert_eq!(up_len, TRANSFER as u64, "{}", diagnostics());
    assert_eq!(up_peer_sum, up_sum, "the upload arrived intact");
    let up_secs = up_end.duration_since(up_start).as_secs_f64();
    eprintln!(
        "up: {TRANSFER} bytes in {up_secs:.1} s ({:.1} MiB/s), sha256 {up_sum}",
        100.0 / up_secs
    );

    // Down: the peer's source stream to the guest.
    let down_start = Instant::now();
    type_line(
        &mut shell,
        &format!(
            "echo DOWNSUM=$(cat < /dev/tcp/10.42.0.1/{} | sha256sum | cut -c1-64); \
                 echo DOWN-$((2+3))DONE\r",
            vmlab_hv_tests::tcp_peer::SOURCE_PORT
        ),
    );
    let down_end = wait_for(&mut shell, &mut child, "DOWN-5DONE", None);
    let down_sum = tagged_sha256(&serial_text(&serial_log), "DOWNSUM=").expect("the guest's sum");
    assert_eq!(
        down_sum,
        peer.source_sha256(),
        "the download arrived intact\n{}",
        diagnostics()
    );
    let down_secs = down_end.duration_since(down_start).as_secs_f64();
    eprintln!(
        "down: {TRANSFER} bytes in {down_secs:.1} s ({:.1} MiB/s), sha256 {down_sum}",
        100.0 / down_secs
    );

    // What the kernel said of the device, for the report.
    type_line(
        &mut shell,
        "dmesg | grep -i -E 'genet|mdio|end0|eth0' | sed 's/^/KLOG /'; \
         ip -s link show eth0; echo KLOG-$((3+3))END\r",
    );
    wait_for(&mut shell, &mut child, "KLOG-6END", None);
    let log = serial_text(&serial_log);
    assert!(
        log.contains("bcmgenet fd580000.ethernet: GENET 5.0 EPHY: 0x0000"),
        "{}",
        diagnostics()
    );
    let report = peer.report();
    assert_eq!(report.bad_checksums, 0, "{report:?}");
    eprintln!("the peer: {report:?}");

    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "quit must exit 0: {status}");
    let tail = log.len().saturating_sub(6000);
    eprintln!("{}", String::from_utf8_lossy(&log.as_bytes()[tail..]));
    if let Some(out) = std::env::var_os("VMLAB_HV_TEST_RASPI_NET_LOG_OUT") {
        std::fs::write(out, &log).unwrap();
    }
}

/// What the kernel prints of the DWC2 and the devices behind its hub
/// (card RC12), for each NIC of the Pi 3B family.
const DWC2_ON_THE_WAY: &[&str] = &[
    "dwc_otg 3f980000.usb: DWC OTG Controller",
    "usb 1-1: New USB device found, idVendor=0424",
    "[QEMU QEMU USB Keyboard]",
    "[QEMU QEMU USB Tablet]",
];

/// The drivers whose lines [`PROBE_ERRORS`] applies to on the Pi 3B.
const DWC2_DRIVERS: &[&str] = &["dwc_otg", "usb 1-", "hub 1-", "smsc95xx", "lan78xx"];

/// The MAC of the network function in the DWC2's S1: the OUI of the
/// Raspberry Pi Foundation, a host part of vmlab's own. The inputs put it
/// into the tree, as the firmware does.
const USB_NET_MAC: &str = "b8:27:eb:76:6d:01";

/// S1 of card RC12 with the LAN9514 of the Pi 3B: see [`dwc2_s1`].
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires Raspberry Pi OS Lite (just raspi3b-usb-s1)"
)]
fn the_dwc2_carries_the_lan9514_and_the_keyboard() {
    dwc2_s1(
        "lan9514",
        &[
            "smsc95xx 1-1.1:1.0 eth0: register 'smsc95xx'",
            "hub 1-1:1.0: 5 ports detected",
        ],
    );
}

/// S1 of card RC12 with the 3B+'s LAN7800 behind its two hubs: see
/// [`dwc2_s1`].
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires Raspberry Pi OS Lite (just raspi3b-usb-s1)"
)]
fn the_dwc2_carries_the_lan7800_behind_two_hubs() {
    dwc2_s1(
        "lan7800",
        &["hub 1-1.1:1.0: 4 ports detected", "lan78xx 1-1.1.1:1.0"],
    );
}

/// S1 of card RC12: the kernel of Raspberry Pi OS Lite boots on the Pi 3B
/// into the image's own initial RAM disk, with busybox's shell on the
/// PL011 in place of its /init (the Pi 3B has no SD card until card RC11).
/// On the way the kernel binds `dwc_otg` to the DWC2, finds the board's
/// hub on its root port and, behind it, the network function, the keyboard
/// and the tablet. At the shell klibc's `ipconfig` gets a DHCP lease from
/// the test's peer through that function, busybox's `nc` sends 100 MiB of
/// the guest's randomness to the peer's sink and reads 100 MiB of its
/// source, each checked by SHA-256 on both ends, and then Alt+SysRq+H,
/// typed on the hub's keyboard over the display socket, reaches the
/// kernel's console. `just raspi3b-usb-s1` in `hv/` makes the inputs and
/// sets `VMLAB_HV_TEST_RASPI_SD_KERNEL`, `VMLAB_HV_TEST_RASPI3B_USB_DTB`
/// and `VMLAB_HV_TEST_RASPI3B_INITRD`; without them it skips with a printed
/// reason. It waits with no time limit of its own.
fn dwc2_s1(nic: &str, on_the_way: &[&str]) {
    use std::io::Write;
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    use vmlab_hv_proto::control::Capability;
    use vmlab_hv_tests::tcp_peer::{SINK_PORT, SOURCE_PORT, TcpPeer};

    let (Some(kernel), Some(dtb), Some(initrd)) = (
        input("VMLAB_HV_TEST_RASPI_SD_KERNEL"),
        input("VMLAB_HV_TEST_RASPI3B_USB_DTB"),
        input("VMLAB_HV_TEST_RASPI3B_INITRD"),
    ) else {
        eprintln!(
            "skipping S1 raspi3b USB: set VMLAB_HV_TEST_RASPI_SD_KERNEL, \
             VMLAB_HV_TEST_RASPI3B_USB_DTB and VMLAB_HV_TEST_RASPI3B_INITRD (just raspi3b-usb-s1)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi3b-usb-")
        .tempdir()
        .unwrap();
    let switch = dir.path().join("switch.sock");
    let peer = TcpPeer::bind(&switch, TRANSFER).expect("the test peer");
    let serial_log = dir.path().join("serial.log");
    let console = dir.path().join("console.sock");
    let desc = serde_json::json!({
        "name": "pi3b", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi3b"},
        "vcpus": 4, "memory_mib": 1024,
        "boot": {"kind": "kernel", "kernel": kernel, "initrd": initrd, "cmdline": "",
                 "dtb": dtb},
        "disks": [],
        "nics": [{"model": nic, "mac": USB_NET_MAC,
                  "attachment": {"kind": "stream", "socket": switch}}],
        "ports": [{"transport": "com1", "name": "console", "socket": console}],
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(hv_binary())
            .env(
                "RUST_LOG",
                std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()),
            )
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(&control_path)
            .stdout(Stdio::from(log_file.try_clone().unwrap()))
            .stderr(Stdio::from(log_file))
            .spawn()
            .expect("spawn vmlab-hv"),
    );
    let diagnostics = || {
        let serial = serial_text(&serial_log);
        let tail = serial.len().saturating_sub(20_000);
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}\n== peer ==\n{:?}",
            &serial[serial.floor_char_boundary(tail)..],
            std::fs::read_to_string(&hv_log).unwrap_or_default(),
            peer.report()
        )
    };
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(
        control.has_capability(Capability::Input),
        "{:?}",
        control.capabilities()
    );
    let keys = Display::connect(
        dir.path().join("display.sock"),
        Capabilities(Capabilities::INPUT),
    )
    .expect("the display socket");
    let mut shell = std::os::unix::net::UnixStream::connect(&console).expect("the console");
    let type_line = |shell: &mut std::os::unix::net::UnixStream, line: &str| {
        for chunk in line.as_bytes().chunks(4) {
            shell.write_all(chunk).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let alive = |child: &mut Machine| {
        if child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended\n{}", diagnostics());
        }
    };
    // Each command ends by printing a marker that its own echo does not
    // contain: the shell computes it.
    let wait_for = |shell: &mut std::os::unix::net::UnixStream,
                    child: &mut Machine,
                    marker: &str,
                    every: Option<&str>|
     -> Instant {
        let mut typed = Instant::now() - Duration::from_secs(60);
        loop {
            if serial_text(&serial_log).contains(marker) {
                return Instant::now();
            }
            alive(child);
            if let Some(line) = every
                && typed.elapsed() > Duration::from_secs(5)
            {
                type_line(shell, line);
                typed = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };

    // Busybox's shell in place of /init.
    wait_for(
        &mut shell,
        &mut child,
        "READY-42",
        Some("\recho READY-$((6*7))\r"),
    );
    eprintln!("the shell after {:.1} s", started.elapsed().as_secs_f64());
    type_line(
        &mut shell,
        "mkdir -p /proc /sys /dev; mount -t proc proc /proc; mount -t sysfs sysfs /sys; \
         mount -t devtmpfs devtmpfs /dev; echo MOUNT-$((2*2))\r",
    );
    wait_for(&mut shell, &mut child, "MOUNT-4", None);
    // The network function behind the hub.
    wait_for(
        &mut shell,
        &mut child,
        "NIC-7",
        Some("\rcat /sys/class/net/eth0/address && echo NIC-$((3+4))\r"),
    );
    eprintln!("eth0 after {:.1} s", started.elapsed().as_secs_f64());
    // The lease, from the peer.
    wait_for(
        &mut shell,
        &mut child,
        "LEASE-3",
        Some(
            "\ripconfig -t 30 -c dhcp -d eth0 | grep -q 'address: 10.42.0.50' && echo LEASE-$((1+2))\r",
        ),
    );
    let leased = started.elapsed();
    let mac: Vec<u8> = USB_NET_MAC
        .split(':')
        .map(|part| u8::from_str_radix(part, 16).unwrap())
        .collect();
    assert_eq!(
        peer.report().leased_to.map(|m| m.to_vec()),
        Some(mac),
        "the lease went to the function's MAC\n{}",
        diagnostics()
    );
    eprintln!("the lease after {:.1} s", leased.as_secs_f64());

    // Up: 100 MiB of the guest's randomness to the sink. Busybox's nc
    // closes its half of the connection at the end of its input, or quits
    // with -q where it is the netcat 1.10 one.
    type_line(
        &mut shell,
        &format!(
            "head -c {TRANSFER} /dev/urandom > /up; \
             echo UPSUM=$(sha256sum /up | cut -c1-64); \
             nc -q 2 10.42.0.1 {SINK_PORT} < /up 2>/dev/null || nc 10.42.0.1 {SINK_PORT} < /up; \
             echo UP-$((2+2))DONE\r"
        ),
    );
    let up_start = loop {
        if tagged_sha256(&serial_text(&serial_log), "UPSUM=").is_some() {
            break Instant::now();
        }
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(250));
    };
    while peer.report().sunk.is_empty() {
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(100));
    }
    let up_end = Instant::now();
    wait_for(&mut shell, &mut child, "UP-4DONE", None);
    let up_sum = tagged_sha256(&serial_text(&serial_log), "UPSUM=").expect("the guest's sum");
    let (up_len, up_peer_sum) = peer.report().sunk[0].clone();
    assert_eq!(up_len, TRANSFER as u64, "{}", diagnostics());
    assert_eq!(up_peer_sum, up_sum, "the upload arrived intact");
    let up_secs = up_end.duration_since(up_start).as_secs_f64();
    eprintln!(
        "up: {TRANSFER} bytes in {up_secs:.1} s ({:.1} MiB/s), sha256 {up_sum}",
        100.0 / up_secs
    );

    // Down: the peer's source stream to the guest.
    let down_start = Instant::now();
    type_line(
        &mut shell,
        &format!(
            "rm /up; echo DOWNSUM=$(nc 10.42.0.1 {SOURCE_PORT} < /dev/null | sha256sum | cut -c1-64); \
             echo DOWN-$((2+3))DONE\r"
        ),
    );
    let down_end = wait_for(&mut shell, &mut child, "DOWN-5DONE", None);
    let down_sum = tagged_sha256(&serial_text(&serial_log), "DOWNSUM=").expect("the guest's sum");
    assert_eq!(
        down_sum,
        peer.source_sha256(),
        "the download arrived intact\n{}",
        diagnostics()
    );
    let down_secs = down_end.duration_since(down_start).as_secs_f64();
    eprintln!(
        "down: {TRANSFER} bytes in {down_secs:.1} s ({:.1} MiB/s), sha256 {down_sum}",
        100.0 / down_secs
    );

    // Alt+SysRq+H on the hub's USB keyboard.
    for (qcode, down) in [
        ("alt", true),
        ("print", true),
        ("h", true),
        ("h", false),
        ("print", false),
        ("alt", false),
    ] {
        keys.send(&Message::Key {
            qcode: qcode.into(),
            down,
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let typed = Instant::now();
    wait_for(&mut shell, &mut child, SYSRQ_HELP, None);
    eprintln!(
        "the SysRq reached the console {:.1} s after it was typed",
        typed.elapsed().as_secs_f64()
    );
    drop(keys);

    // What the kernel said of the USB devices, for the checks and the
    // report.
    type_line(
        &mut shell,
        "dmesg | grep -i -E 'usb|dwc|otg|hub|smsc|lan78|eth0|input' | sed 's/^/KLOG /'; \
         grep . /sys/class/net/eth0/statistics/*; echo KLOG-$((3+3))END\r",
    );
    wait_for(&mut shell, &mut child, "KLOG-6END", None);
    let log = serial_text(&serial_log);
    for line in DWC2_ON_THE_WAY.iter().chain(on_the_way) {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            diagnostics()
        );
    }
    let errors: Vec<&str> = log
        .lines()
        .filter(|line| DWC2_DRIVERS.iter().any(|driver| line.contains(driver)))
        .filter(|line| {
            let lower = line.to_lowercase();
            PROBE_ERRORS.iter().any(|word| lower.contains(word))
        })
        .collect();
    assert!(
        errors.is_empty(),
        "probe errors of the DWC2 or its devices: {errors:#?}\n{}",
        diagnostics()
    );
    let report = peer.report();
    assert_eq!(report.bad_checksums, 0, "{report:?}");
    eprintln!("the peer: {report:?}");

    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "quit must exit 0: {status}");
    let tail = log.len().saturating_sub(8000);
    eprintln!("{}", &log[log.floor_char_boundary(tail)..]);
    if let Some(out) = std::env::var_os("VMLAB_HV_TEST_RASPI3B_USB_LOG_DIR") {
        let out = PathBuf::from(out);
        std::fs::write(out.join(format!("usb3b-{nic}.log")), &log).unwrap();
        std::fs::copy(&hv_log, out.join(format!("usb3b-{nic}-hv.log"))).unwrap();
    }
}
