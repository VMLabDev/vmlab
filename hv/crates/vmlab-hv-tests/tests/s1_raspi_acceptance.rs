//! RO4 and the machine half of RO7 of phase raspi (card RC9, group B2): the
//! three published images, Raspberry Pi OS Lite 64-bit, Raspberry Pi OS with
//! desktop 64-bit and Ubuntu Server for Pi, each boot unmodified on each of
//! the three boards of group B2, the Pi 4B, the Pi 400 and the CM4, through
//! the firmware stage to a login on the serial console and then to agent
//! ready, with the agent brought in by the first-boot files of RV2 as a
//! vmlab board template writes them (`src/template/sdcard.rs`): the agent
//! and the bootstrap's `install.sh` under `vmlab/` on the FAT boot
//! partition, and one `runcmd` entry, with the image's default user where
//! the image names none, appended to the image's own cloud-init
//! `user-data`.
//!
//! The card is a qcow2 overlay on the image, 1 GiB larger than it, so the
//! image is never written and the first boot has room to grow its root.
//! The first-boot files are written with mtools into a copy of the boot
//! partition, and the blocks that changed go into the overlay.
//!
//! With the agent the test runs what RO7 asks of the machine (each step is
//! named by its item of RO7 in the output):
//!
//! 1. The kernel's log starts at its first line, and the serial console
//!    shows it from there unless the image's command line says `quiet` (the
//!    desktop's does).
//! 2. The root is the SD card's second partition, and the first boot grew it.
//! 3. The login prompt is on the serial console, and on the framebuffer
//!    once Enter is typed there (read back through `tesseract`, where the
//!    host has it).
//! 4. The GENET gets a lease from the DHCP of the test's peer (RC6's).
//! 5. A name typed on the USB keyboard reaches the getty of tty1, which
//!    asks for its password (not on the desktop, whose tty1 is the display
//!    manager's, nor Ubuntu on the CM4: [`Board::keys`]).
//! 6. `/proc/cpuinfo` names the board and its revision, and `vcgencmd
//!    get_throttled` answers `throttled=0x0` where the image has it.
//! 8. A file copy runs while an online snapshot is saved; the copy ends,
//!    the snapshot is loaded, the copy ends again, with the right sum.
//! 9. The agent answers and runs commands.
//! 10. All four cores are online.
//! 7. A reboot through the agent comes back to the login and to the agent,
//!    and a power-off ends the machine with exit 0.
//!
//! RO3 without the QEMU side: the kernel log, read whole through the agent
//! (`dmesg`, so the console's log level does not hide a line), has the
//! line of each device of tier T1 that binds ([`PROBED`]) and no probe
//! error on one, except the lines of [`ALLOWED`], each with its reason.
//!
//! What else items 4 and 5 of RO7 ask (`apt update` through a lab's NAT,
//! the pointer on the desktop) needs a lab with a way out and a person at
//! the screen: `RC9-REPORT.md` records them.
//!
//! The images are not committed: `just ci::hv-gate` (and `just raspi-ro4`
//! in `hv/`) fetch them pinned by sha256 (`hv/scripts/raspi-images.sh`),
//! build the `linux-aarch64` agent, and set `VMLAB_HV_TEST_RASPIOS_IMAGE`,
//! `VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE`, `VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE`
//! and `VMLAB_HV_TEST_RASPI_AGENT`. Without them a test skips with a printed
//! reason. It needs no KVM, and it waits for the guest with no time limit of
//! its own: it ends when the guest has done each step, or when the machine
//! ends.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::agent::{AgentClient, ExecOutput};
use vmlab_hv_tests::hv_binary;
use vmlab_hv_tests::switch::LEASE_IP;
use vmlab_hv_tests::tcp_peer::TcpPeer;

/// What a call to the agent may take: not a limit of the test, which waits
/// on the guest, only what the client's calls are given so they return at
/// all.
const NO_LIMIT: Duration = Duration::from_secs(24 * 3600);

/// One attempt at the agent's handshake; the test tries again until the
/// agent answers or the machine ends.
const ATTEMPT: Duration = Duration::from_secs(20);

/// The prompt of the serial console's getty.
const LOGIN: &str = "login:";

/// The first line of each boot of the kernel.
const BOOTING: &str = "Booting Linux on physical CPU";

/// The first-boot entry of RV2, as `src/template/sdcard.rs` writes it.
const MARKER: &str = "# vmlab: install the vmlab agent from the boot partition (phase raspi RV2)";

/// The installer of the bootstrap ISO, which the first-boot entry runs.
const INSTALL_SH: &str = include_str!("../../../../src/template/bootstrap/install.sh");

/// Type `qcodes` on the board's USB keyboard over `display.sock`.
fn type_keys(display: &Path, qcodes: &[&str]) {
    use vmlab_hv_display::{Capabilities, Client, Message};
    let keys = Client::connect(display, Capabilities(Capabilities::INPUT)).expect("display.sock");
    for qcode in qcodes {
        for down in [true, false] {
            keys.send(&Message::Key {
                qcode: (*qcode).into(),
                down,
            })
            .unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// How many screens [`screen_shows`] reads before it gives up: the screen
/// is read once a second, and the guest has already done what it shows.
const SCREENS: usize = 30;

/// Read the framebuffer until `tesseract` finds `word` on it, and give the
/// text; `None` when the host has no `tesseract`. Panics when `word` does
/// not come.
fn screen_shows(display: &Path, word: &str) -> Option<String> {
    let mut last = String::new();
    for _ in 0..SCREENS {
        let (width, height, pixels) = frame(display);
        let text = recognize(width, height, &pixels)?;
        if text.to_lowercase().contains(word) {
            return Some(text);
        }
        last = text;
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("the framebuffer does not show {word:?}:\n{last}");
}

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The release build that `just ci::hv-gate` and `just raspi-ro4` name: a
/// debug build is too slow for the watchdog that systemd arms
/// (`raspi-s1-firmware`). Else the binary of the other tests.
fn raspi_binary() -> PathBuf {
    input("VMLAB_HV_TEST_RASPI_HV_BIN").unwrap_or_else(hv_binary)
}

fn input(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// A board of group B2: its name in the description, its RAM, what its
/// kernel prints as the model, and the revision its `/proc/cpuinfo` shows
/// at that RAM (RC7).
struct Board {
    name: &'static str,
    memory_mib: u64,
    model: &'static str,
    revision: &'static str,
}

const PI4B: Board = Board {
    name: "pi4b",
    memory_mib: 2048,
    model: "Raspberry Pi 4 Model B",
    revision: "b03115",
};

const PI400: Board = Board {
    name: "pi400",
    memory_mib: 4096,
    model: "Raspberry Pi 400",
    revision: "c03130",
};

const CM4: Board = Board {
    name: "cm4",
    memory_mib: 2048,
    model: "Raspberry Pi Compute Module 4",
    revision: "b03140",
};

/// An image of RO4: the variable that names it, and whether the getty of
/// its tty1 takes keys at the framebuffer (the desktop's tty1 is the
/// display manager's).
struct Image {
    var: &'static str,
    keys: bool,
    ubuntu: bool,
}

const LITE: Image = Image {
    var: "VMLAB_HV_TEST_RASPIOS_IMAGE",
    keys: true,
    ubuntu: false,
};

const DESKTOP: Image = Image {
    var: "VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE",
    keys: false,
    ubuntu: false,
};

const UBUNTU: Image = Image {
    var: "VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE",
    keys: true,
    ubuntu: true,
};

impl Board {
    /// Whether the board has a USB host for `image`'s keyboard: the CM4's is
    /// the SoC's xHCI, which Raspberry Pi OS turns on (`otg_mode=1`), while
    /// Ubuntu asks for the DWC2 in host mode, which group B2 does not model
    /// (RD2, tier T3; RC7-REPORT.md).
    fn keys(&self, image: &Image) -> bool {
        !(self.name == "cm4" && image.ubuntu)
    }
}

/// Words that a kernel line of a device of tier T1 must not hold (RO3).
const PROBE_ERRORS: &[&str] = &["error", "fail", "timeout", "timed out", "not found"];

/// The drivers and devices of tier T1 of RD2, as their lines in the kernel
/// log name them.
const T1_DEVICES: &[&str] = &[
    "fe00b880.mailbox",
    "raspberrypi-firmware",
    "fe003000.timer",
    "bcm2835-power",
    "bcm2835-wdt",
    "fe201000.serial",
    "fe215040.serial",
    "fe340000.mmc",
    "mmc0",
    "mmcblk0",
    "fe104000.rng",
    "iproc-rng200",
    "brcm-pcie",
    "fd500000.pcie",
    "pcieport",
    "0000:01:00.0",
    "xhci",
    "fe9c0000",
    "bcmgenet",
    "fd580000.ethernet",
    "unimac-mdio",
    "simple-framebuffer",
    "bcm2708_fb",
    "gic",
    "arch_timer",
];

/// Lines of those devices that name an error and are expected, each with
/// its reason (RO3's allow-list).
const ALLOWED: &[(&str, &str)] = &[(
    "supply vpcie",
    "the tree gives the PCIe host no regulators: the log of a real Pi 4B has the same lines",
)];

/// What each device of tier T1 prints when its driver binds, on every
/// image and board of group B2 (RO3): a device that is missing or fails
/// its probe has no such line.
const PROBED: &[&str] = &[
    "raspberrypi-firmware soc:firmware: Attached to firmware",
    "bcm2835-power bcm2835-power: Broadcom BCM2835 power domains driver",
    "bcm2835-wdt bcm2835-wdt: Broadcom BCM2835 watchdog timer",
    "iproc-rng200 fe104000.rng: hwrng registered",
    "fe201000.serial: ttyAMA0 at MMIO 0xfe201000",
    "fe215040.serial: ttyS0 at MMIO 0xfe215040",
    "mmc0: SDHCI controller on fe340000.mmc",
    "bcmgenet fd580000.ethernet: GENET 5.0",
    "bcm2708_fb soc:fb: FB found 1 display(s)",
];

/// The lines of `dmesg` that RO3 refuses: a T1 device's line with a word
/// of [`PROBE_ERRORS`], not in [`ALLOWED`].
fn probe_errors(dmesg: &str) -> Vec<&str> {
    dmesg
        .lines()
        .filter(|line| T1_DEVICES.iter().any(|device| line.contains(device)))
        .filter(|line| {
            let lower = line.to_lowercase();
            PROBE_ERRORS.iter().any(|word| lower.contains(word))
        })
        .filter(|line| !ALLOWED.iter().any(|(allowed, _)| line.contains(allowed)))
        .collect()
}

/// The first FAT partition of an MBR table and the root partition after
/// it: (boot offset, boot length, root length), in bytes.
fn partitions(image: &Path) -> (u64, u64, u64) {
    let mut sector0 = [0u8; 512];
    std::fs::File::open(image)
        .and_then(|mut file| file.read_exact(&mut sector0))
        .expect("the image's partition table");
    assert_eq!(&sector0[510..], &[0x55, 0xaa], "an MBR partition table");
    let entry = |i: usize| {
        let e = &sector0[446 + i * 16..446 + i * 16 + 16];
        let lba = u64::from(u32::from_le_bytes(e[8..12].try_into().unwrap()));
        let len = u64::from(u32::from_le_bytes(e[12..16].try_into().unwrap()));
        (e[4], lba * 512, len * 512)
    };
    let (kind, offset, length) = entry(0);
    assert!(
        matches!(kind, 0x0b | 0x0c | 0x0e | 0x06),
        "the first partition is FAT: {kind:#x}"
    );
    let (_, _, root) = entry(1);
    (offset, length, root)
}

fn mtool(args: &[&str]) -> std::process::Output {
    Command::new(args[0])
        .env("MTOOLS_SKIP_CHECK", "1")
        .args(&args[1..])
        .output()
        .unwrap_or_else(|e| panic!("{} (mtools): {e}", args[0]))
}

/// What `user-data` becomes, as `first_boot_user_data` of
/// `src/template/sdcard.rs` makes it for these images: the image's own
/// lines, the image's default user where it names no users, and the one
/// `runcmd` entry.
fn user_data(existing: &str) -> String {
    let has_key = |key: &str| {
        existing.lines().any(|line| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with(':'))
        })
    };
    assert!(
        existing.starts_with("#cloud-config"),
        "a cloud-config user-data"
    );
    assert!(!has_key("runcmd"), "the image's user-data has no runcmd");
    let mut out = existing.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(MARKER);
    out.push('\n');
    if !has_key("users") {
        out.push_str("users:\n- default\n");
    }
    out.push_str(
        "runcmd:\n- [sh, -c, 'for d in /boot/firmware /boot; do if [ -f \"$d/vmlab/install.sh\" ]; then exec sh \"$d/vmlab/install.sh\"; fi; done; echo vmlab: no install.sh on the boot partition >&2; exit 1']\n",
    );
    out
}

/// Write RV2's first-boot files into the overlay `card` on `image`.
fn write_first_boot(image: &Path, card: &Path, agent: &Path, work: &Path) {
    let (offset, length, _) = partitions(image);
    let mut original = vec![0u8; length as usize];
    {
        use std::os::unix::fs::FileExt;
        std::fs::File::open(image)
            .unwrap()
            .read_exact_at(&mut original, offset)
            .unwrap();
    }
    let boot = work.join("boot.vfat");
    std::fs::write(&boot, &original).unwrap();
    let boot_arg = boot.to_str().unwrap();
    let tree = work.join("firstboot").join("vmlab");
    std::fs::create_dir_all(tree.join("linux").join("aarch64")).unwrap();
    std::fs::write(tree.join("install.sh"), INSTALL_SH).unwrap();
    std::fs::copy(
        agent,
        tree.join("linux").join("aarch64").join("vmlab-agent"),
    )
    .unwrap();
    let out = mtool(&[
        "mcopy",
        "-i",
        boot_arg,
        "-s",
        "-o",
        "-D",
        "o",
        tree.to_str().unwrap(),
        "::/",
    ]);
    assert!(out.status.success(), "mcopy: {out:?}");
    let out = mtool(&["mtype", "-i", boot_arg, "::/user-data"]);
    assert!(out.status.success(), "the image has a user-data: {out:?}");
    let file = work.join("firstboot").join("user-data");
    std::fs::write(&file, user_data(&String::from_utf8_lossy(&out.stdout))).unwrap();
    let out = mtool(&[
        "mcopy",
        "-i",
        boot_arg,
        "-o",
        "-D",
        "o",
        file.to_str().unwrap(),
        "::/user-data",
    ]);
    assert!(out.status.success(), "mcopy user-data: {out:?}");
    // The blocks of the partition that mtools changed go into the overlay.
    let written = std::fs::read(&boot).unwrap();
    assert_eq!(written.len(), original.len());
    let mut disk = vmlab_disk::open(card, vmlab_disk::Format::Qcow2, false).unwrap();
    const BLOCK: usize = 64 * 1024;
    let mut changed = 0;
    for (i, (new, old)) in written
        .chunks(BLOCK)
        .zip(original.chunks(BLOCK))
        .enumerate()
    {
        if new != old {
            disk.write_at(offset + (i * BLOCK) as u64, new).unwrap();
            changed += 1;
        }
    }
    disk.flush().unwrap();
    eprintln!("first-boot files: {changed} blocks of 64 KiB of the boot partition written");
}

/// The text of a frame as `tesseract` reads it, the frame doubled in both
/// directions, or `None` when the host has no `tesseract`.
fn recognize(width: u32, height: u32, bgra: &[u8]) -> Option<String> {
    let (w, h) = (width * 2, height * 2);
    let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let at = (((y / 2) * width + x / 2) * 4) as usize;
            let [b, g, r] = [bgra[at], bgra[at + 1], bgra[at + 2]];
            pgm.push(255 - ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8);
        }
    }
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "--psm", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take().unwrap().write_all(&pgm).ok()?;
    let result = child.wait_with_output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

/// The next whole frame on `display.sock`: (width, height, BGRA pixels).
fn frame(path: &Path) -> (u32, u32, Vec<u8>) {
    use std::os::unix::fs::FileExt;
    use vmlab_hv_display::{Capabilities, Client, FrameFlags, Message, SurfaceKind};
    let client = Client::connect(
        path,
        Capabilities(Capabilities::FRAMES | Capabilities::FRAME_FLAGS),
    )
    .expect("connect to display.sock");
    let (mut buffers, mut size) = (Vec::new(), (0u32, 0u32, 0u32));
    loop {
        let packet = client.receive().expect("a display message");
        match packet.message {
            Message::SurfaceConfigure {
                width,
                height,
                stride,
                kind: SurfaceKind::Shm,
                ..
            } => {
                buffers = packet.fds;
                size = (width, height, stride);
            }
            Message::FrameReady {
                flags,
                surface_id,
                buffer,
                seq,
                ..
            } => {
                let (width, height, stride) = size;
                let mut raw = vec![0; stride as usize * height as usize];
                std::fs::File::from(
                    std::os::fd::OwnedFd::try_clone(&buffers[buffer as usize]).unwrap(),
                )
                .read_exact_at(&mut raw, 0)
                .unwrap();
                client.release(surface_id, buffer, seq).unwrap();
                if flags.0 & FrameFlags::PLACEHOLDER != 0 {
                    continue;
                }
                let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
                for row in raw.chunks(stride as usize) {
                    pixels.extend_from_slice(&row[..width as usize * 4]);
                }
                return (width, height, pixels);
            }
            _ => {}
        }
    }
}

/// The machine of one test, its paths and its logs.
struct Run {
    child: Machine,
    control: Client,
    dir: tempfile::TempDir,
    serial_log: PathBuf,
    hv_log: PathBuf,
    agent_sock: PathBuf,
    started: Instant,
}

impl Run {
    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    fn diagnostics(&self) -> String {
        let serial = self.serial();
        let tail = serial
            .get(serial.len().saturating_sub(16 * 1024)..)
            .unwrap_or(&serial);
        let hv = std::fs::read_to_string(&self.hv_log).unwrap_or_default();
        let hv_tail = hv.get(hv.len().saturating_sub(8 * 1024)..).unwrap_or(&hv);
        format!("== serial (tail) ==\n{tail}\n== vmlab-hv (tail) ==\n{hv_tail}")
    }

    /// How many times the firmware stage has run: once at power-on and
    /// once at each reset.
    fn stage_runs(&self) -> usize {
        std::fs::read_to_string(&self.hv_log)
            .unwrap_or_default()
            .matches("raspi firmware stage: device tree:")
            .count()
    }

    fn ended(&mut self) -> bool {
        self.child.0.try_wait().unwrap().is_some()
    }

    /// Wait until the serial log, past `from`, has `line`; give where it
    /// ends.
    fn wait(&mut self, from: usize, line: &str) -> usize {
        loop {
            let log = self.serial();
            if let Some(at) = log.get(from..).and_then(|rest| rest.find(line)) {
                return from + at + line.len();
            }
            if self.ended() {
                panic!("the machine ended before {line:?}\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Connect to the agent, trying again until it answers.
    fn agent(&mut self) -> AgentClient {
        loop {
            match AgentClient::connect(&self.agent_sock, ATTEMPT) {
                Ok(agent) => return agent,
                Err(e) if self.ended() => {
                    panic!(
                        "the machine ended before the agent answered: {e}\n{}",
                        self.diagnostics()
                    )
                }
                Err(_) => {}
            }
        }
    }

    fn secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

fn exec(agent: &mut AgentClient, script: &str) -> ExecOutput {
    agent
        .exec(&["sh", "-c", script], NO_LIMIT)
        .unwrap_or_else(|e| panic!("exec {script:?}: {e}"))
}

/// Run `script` and give its standard output; it must exit 0.
fn ok(agent: &mut AgentClient, script: &str) -> String {
    let out = exec(agent, script);
    assert_eq!(
        out.exit_code,
        0,
        "{script:?} exits 0\n== stdout ==\n{}\n== stderr ==\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn call(control: &mut Client, command: Ctrl) {
    let what = format!("{command:?}");
    let outcome = control.call(command).expect("a control call");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{what}: {outcome:?}");
}

/// RO4 and RO7 of `image` on `board`.
fn acceptance(image: &Image, board: &Board) {
    let (Some(path), Some(agent_bin)) = (input(image.var), input("VMLAB_HV_TEST_RASPI_AGENT"))
    else {
        eprintln!(
            "skipping: set {} and VMLAB_HV_TEST_RASPI_AGENT (just raspi-ro4 in hv/)",
            image.var
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix(&format!("hv-s1-raspi-ro4-{}-", board.name))
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let gib = 1u64 << 30;
    let size = std::fs::metadata(&path).unwrap().len();
    let card_size = size.div_ceil(gib) * gib + gib;
    vmlab_disk::ops::create_qcow2(&card, card_size, Some(&path), Some("raw"))
        .expect("an overlay on the image");
    write_first_boot(&path, &card, &agent_bin, dir.path());
    let (_, _, root_before) = partitions(&path);

    // The board's GENET on a peer that gives the lease (RC6's).
    let switch = dir.path().join("switch.sock");
    let _peer = TcpPeer::bind(&switch, 4096).expect("the test peer");
    let serial_log = dir.path().join("serial.log");
    let agent_sock = dir.path().join("agent.sock");
    let desc = serde_json::json!({
        "name": board.name, "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": board.name},
        "vcpus": 4, "memory_mib": board.memory_mib,
        "boot": {"kind": "board_firmware"},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false, "vmstate": true}],
        "nics": [{"model": "genet", "mac": "52:54:00:52:c9:04",
                  "attachment": {"kind": "stream", "socket": switch}}],
        "ports": [{"name": "vmlab.agent.0", "socket": agent_sock, "transport": "com2"}],
        "display": {"device": "bcm2835-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
        "serial_log": serial_log,
    });
    let machine = dir.path().join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    let control_path = dir.path().join("control.sock");
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(raspi_binary())
            .env("RUST_LOG", "info")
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
                std::fs::read_to_string(&hv_log).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let mut run = Run {
        child,
        control,
        dir,
        serial_log,
        hv_log,
        agent_sock,
        started,
    };
    let tag = format!("{} on {}", path.display(), board.name);

    // RO7 3: the serial login.
    let login = run.wait(0, LOGIN);
    let first = run.serial();
    eprintln!("RO4 {tag}: the serial login at {:.1} s", run.secs());

    // RO4: agent ready with the first-boot files (RO7 9).
    let mut agent = run.agent();
    eprintln!(
        "RO4 {tag}: agent ready at {:.1} s ({} {})",
        run.secs(),
        agent.info().os,
        agent.info().agent_version
    );
    // RO7 1: the kernel's log from its first line, on the serial console
    // unless the image's command line says `quiet` (the desktop's does,
    // as on a real board), and whole in the kernel's buffer.
    let cmdline = ok(&mut agent, "cat /proc/cmdline");
    let dmesg_head = ok(&mut agent, "dmesg | head -n 5");
    let model_line = format!("Machine model: {}", board.model);
    assert!(
        dmesg_head
            .lines()
            .next()
            .is_some_and(|l| l.contains(BOOTING))
            && dmesg_head.contains(&model_line),
        "RO7 1: the kernel's log starts with its first line\n{dmesg_head}"
    );
    let quiet = cmdline.split_whitespace().any(|word| word == "quiet");
    if !quiet {
        assert!(
            first.trim_start().starts_with('[')
                && first.contains(BOOTING)
                && first.contains(&model_line),
            "RO7 1: the serial console has the kernel log from its first line\n{}",
            first.get(..first.len().min(2048)).unwrap_or_default()
        );
    }
    eprintln!(
        "RO7 1 {tag}: the kernel log from its first line in dmesg; on the serial console: {}",
        if quiet {
            "no, the command line says quiet"
        } else {
            "yes"
        }
    );
    // RO7 10.
    assert_eq!(ok(&mut agent, "nproc").trim(), "4", "RO7 10: four cores");
    // RO7 6.
    let cpuinfo = ok(&mut agent, "cat /proc/cpuinfo");
    let model = cpuinfo
        .lines()
        .find_map(|l| {
            l.strip_prefix("Model")
                .map(|r| r.trim_start_matches([' ', '\t', ':']))
        })
        .unwrap_or_else(|| panic!("RO7 6: /proc/cpuinfo names the model\n{cpuinfo}"));
    assert!(model.starts_with(board.model), "RO7 6: {model:?}");
    let revision = cpuinfo
        .lines()
        .find_map(|l| {
            l.strip_prefix("Revision")
                .map(|r| r.trim_start_matches([' ', '\t', ':']))
        })
        .unwrap_or_else(|| panic!("RO7 6: /proc/cpuinfo names the revision\n{cpuinfo}"));
    assert_eq!(revision, board.revision, "RO7 6: the revision");
    let throttled = exec(
        &mut agent,
        "command -v vcgencmd >/dev/null || { echo no vcgencmd; exit 127; }; vcgencmd get_throttled",
    );
    let answer = String::from_utf8_lossy(&throttled.stdout);
    eprintln!(
        "RO7 6 {tag}: model {model:?}, revision {revision}, vcgencmd get_throttled: exit {} {} {}",
        throttled.exit_code,
        answer.trim(),
        String::from_utf8_lossy(&throttled.stderr).trim()
    );
    // Ubuntu Server has no `vcgencmd` of its own.
    if throttled.exit_code != 127 {
        assert_eq!(
            (throttled.exit_code, answer.trim()),
            (0, "throttled=0x0"),
            "RO7 6: vcgencmd get_throttled"
        );
    }
    // RO7 2.
    let root = ok(&mut agent, "findmnt -n -o SOURCE /");
    assert_eq!(
        root.trim(),
        "/dev/mmcblk0p2",
        "RO7 2: the root on the SD card"
    );
    let root_size: u64 = ok(&mut agent, "blockdev --getsize64 /dev/mmcblk0p2")
        .trim()
        .parse()
        .unwrap();
    assert!(
        root_size > root_before,
        "RO7 2: the first boot grew the root partition: {root_size} after, {root_before} before"
    );
    eprintln!("RO7 2 {tag}: the root partition grew from {root_before} to {root_size} bytes");

    // RO3 without the QEMU side.
    let dmesg = ok(&mut agent, "dmesg");
    if let Some(out) = std::env::var_os("VMLAB_HV_TEST_RASPI_RO4_OUT") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let name = format!(
            "{}-{}",
            path.file_stem().unwrap().to_string_lossy(),
            board.name
        );
        std::fs::write(out.join(format!("{name}.dmesg")), &dmesg).unwrap();
        std::fs::write(out.join(format!("{name}.serial")), run.serial()).unwrap();
        let _ = std::fs::copy(&run.hv_log, out.join(format!("{name}.hv.log")));
        let probe = exec(
            &mut agent,
            "ls -l /dev/vcio /dev/vchiq 2>&1; vcgencmd version 2>&1; vcgencmd measure_temp 2>&1",
        );
        std::fs::write(out.join(format!("{name}.vc")), probe.stdout).unwrap();
    }
    for line in PROBED {
        assert!(
            dmesg.contains(line),
            "RO3: a T1 device has not bound: no {line:?}\n{dmesg}"
        );
    }
    let errors = probe_errors(&dmesg);
    assert!(
        errors.is_empty(),
        "RO3: probe errors of T1 devices:\n{}",
        errors.join("\n")
    );

    // RO7 4, its machine half: the GENET gets the peer's lease.
    let lease = LEASE_IP.to_string();
    let address = ok(
        &mut agent,
        &format!(
            "while ! ip -4 -o addr show | grep -q 'inet {lease}/'; do sleep 1; done; ip -4 -o addr show | grep 'inet {lease}/'"
        ),
    );
    eprintln!("RO7 4 {tag}: the lease: {}", address.trim());

    // RO7 3 and 5 on the framebuffer, once cloud-init has stopped writing
    // to it: Enter on the USB keyboard makes the getty of tty1 print its
    // prompt again, and a name typed there makes it ask for the password.
    ok(
        &mut agent,
        "cloud-init status --wait >/dev/null 2>&1 || true",
    );
    eprintln!("RO7 3 {tag}: cloud-init is done at {:.1} s", run.secs());
    let display = run.dir.path().join("display.sock");
    let keys = image.keys && board.keys(image);
    if keys {
        type_keys(&display, &["ret"]);
        eprintln!("RO7 3 {tag}: Enter typed");
        let text = screen_shows(&display, "login");
        eprintln!(
            "RO7 3 {tag}: the framebuffer reads:\n{}",
            text.unwrap_or_default()
        );
        type_keys(&display, &["v", "m", "l", "a", "b", "ret"]);
        let text = screen_shows(&display, "password");
        eprintln!(
            "RO7 5 {tag}: the name typed on the USB keyboard reached the getty of tty1, which asks for the password:\n{}",
            text.unwrap_or_default()
        );
    } else {
        let (width, height, pixels) = frame(&display);
        if let Some(out) = std::env::var_os("VMLAB_HV_TEST_RASPI_RO4_OUT") {
            let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
            for px in pixels.chunks(4) {
                ppm.extend_from_slice(&[px[2], px[1], px[0]]);
            }
            let name = format!(
                "{}-{}.ppm",
                path.file_stem().unwrap().to_string_lossy(),
                board.name
            );
            std::fs::write(PathBuf::from(out).join(name), ppm).unwrap();
        }
        eprintln!(
            "RO7 3 {tag}: no keys on this one (see Board::keys); the framebuffer, {width}x{height}, reads:\n{}",
            recognize(width, height, &pixels).unwrap_or_else(|| "(no tesseract)".into())
        );
    }

    // RO7 8: an online snapshot while a copy runs.
    let sum = ok(
        &mut agent,
        "head -c 268435456 /dev/urandom > /var/tmp/ro7.src && sha256sum < /var/tmp/ro7.src",
    );
    ok(
        &mut agent,
        "rm -f /var/tmp/ro7.dst /var/tmp/ro7.done; \
         setsid sh -c 'cp /var/tmp/ro7.src /var/tmp/ro7.dst && sync && touch /var/tmp/ro7.done' \
         </dev/null >/dev/null 2>&1 &",
    );
    let saved = Instant::now();
    call(
        &mut run.control,
        Ctrl::SnapshotSave {
            name: "copy".into(),
        },
    );
    eprintln!(
        "RO7 8 {tag}: saved during the copy in {:.1} s",
        saved.elapsed().as_secs_f64()
    );
    let done = "while [ ! -e /var/tmp/ro7.done ]; do sleep 1; done; sha256sum < /var/tmp/ro7.dst";
    let after_save = ok(&mut agent, done);
    assert_eq!(after_save, sum, "RO7 8: the copy after the save");
    let loaded = Instant::now();
    call(
        &mut run.control,
        Ctrl::SnapshotLoad {
            name: "copy".into(),
        },
    );
    eprintln!(
        "RO7 8 {tag}: loaded in {:.1} s",
        loaded.elapsed().as_secs_f64()
    );
    if agent.resync(ATTEMPT).is_err() {
        drop(agent);
        agent = run.agent();
    }
    let after_load = ok(&mut agent, done);
    assert_eq!(after_load, sum, "RO7 8: the copy after the load");
    ok(
        &mut agent,
        "rm -f /var/tmp/ro7.src /var/tmp/ro7.dst /var/tmp/ro7.done",
    );
    eprintln!("RO7 8 {tag}: the copy ended with the right sum after the save and after the load");

    // RO7 7: reboot, then power off. The reset runs the firmware stage
    // again (RF9); the kernel's first line is not on the serial console of
    // an image whose command line says `quiet`.
    let before = run.serial().len().max(login);
    let stages = run.stage_runs();
    agent
        .shutdown("reboot", NO_LIMIT)
        .expect("the agent reboots");
    drop(agent);
    while run.stage_runs() == stages {
        if run.ended() {
            panic!(
                "the machine ended instead of rebooting\n{}",
                run.diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    run.wait(before, LOGIN);
    let mut agent = run.agent();
    let model = ok(&mut agent, "tr -d '\\0' < /proc/device-tree/model");
    assert!(model.starts_with(board.model), "{model}");
    eprintln!(
        "RO7 7 {tag}: the reboot came back to the login and the agent at {:.1} s",
        run.secs()
    );
    // Where a power-off stops, it says so on the serial log: the kernel's
    // and systemd's messages go to the console from here on.
    exec(
        &mut agent,
        "echo 8 > /proc/sys/kernel/printk; systemd-analyze set-log-target console >/dev/null 2>&1; \
         systemd-analyze set-log-level info >/dev/null 2>&1; true",
    );
    agent
        .shutdown("powerdown", NO_LIMIT)
        .expect("the agent powers off");
    drop(agent);
    let status = run.child.0.wait().unwrap();
    assert!(
        status.success(),
        "RO7 7: a power-off ends the machine with exit 0: {status}\n{}",
        run.diagnostics()
    );
    eprintln!(
        "RO7 7 {tag}: the power-off ended the machine at {:.1} s",
        run.secs()
    );
}

macro_rules! ro4 {
    ($name:ident, $image:expr, $board:expr) => {
        #[test]
        #[cfg_attr(
            vmlab_ci_no_host_assets,
            ignore = "requires the Raspberry Pi images and the linux-aarch64 agent (just raspi-ro4)"
        )]
        fn $name() {
            acceptance(&$image, &$board);
        }
    };
}

ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_4b,
    LITE,
    PI4B
);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_400,
    LITE,
    PI400
);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_cm4,
    LITE,
    CM4
);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_pi_4b,
    DESKTOP,
    PI4B
);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_pi_400,
    DESKTOP,
    PI400
);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_cm4,
    DESKTOP,
    CM4
);
ro4!(ubuntu_server_reaches_agent_ready_on_the_pi_4b, UBUNTU, PI4B);
ro4!(
    ubuntu_server_reaches_agent_ready_on_the_pi_400,
    UBUNTU,
    PI400
);
ro4!(ubuntu_server_reaches_agent_ready_on_the_cm4, UBUNTU, CM4);

#[test]
fn the_user_data_gains_the_default_user_and_one_runcmd() {
    let lite = "#cloud-config\n# users:\n#- name: pi\n";
    let out = user_data(lite);
    assert!(out.starts_with(lite));
    assert!(out.contains("users:\n- default\n"));
    assert_eq!(out.matches("runcmd:").count(), 1);
    let ubuntu = "#cloud-config\nusers:\n- default\n";
    assert_eq!(user_data(ubuntu).matches("users:").count(), 1);
}

#[test]
fn a_t1_probe_error_is_refused_and_an_allowed_line_is_not() {
    let log = "[    1.0] brcm-pcie fd500000.pcie: fd500000.pcie supply vpcie3v3 not found, using dummy regulator\n\
               [    2.0] mmc0: error -110 whilst initialising SD card\n\
               [    3.0] vc4-drm gpu: failed to bind\n";
    assert_eq!(
        probe_errors(log),
        vec!["[    2.0] mmc0: error -110 whilst initialising SD card"]
    );
}
