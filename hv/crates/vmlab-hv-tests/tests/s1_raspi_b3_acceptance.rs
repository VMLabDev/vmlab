//! RO4 and the machine half of RO7 of phase raspi for group B3 (card RC17):
//! Raspberry Pi OS Lite 64-bit, Raspberry Pi OS with desktop 64-bit and
//! Ubuntu Server for Pi boot unmodified on each of the three boards of B3
//! (the Pi 5, the Pi 500 and the CM5; the desktop and Ubuntu on the Pi 500
//! and the CM5 since card #1527), through the firmware
//! stage to a login on the serial console and then to agent ready, with the
//! agent brought in by the first-boot files of RV2 as a vmlab board template
//! writes them (`src/template/sdcard.rs`, `support/raspi_first_boot.rs`).
//! The agent's port is RP1's PL011 `uart0` (RC16).
//!
//! The card is a qcow2 overlay on the image, 1 GiB larger than it, so the
//! image is never written and the first boot has room to grow its root.
//!
//! With the agent the test runs what RO7 asks of the machine (each step is
//! named by its item of RO7 in the output):
//!
//! 1. The kernel's log starts at its first line in the kernel's buffer, and
//!    on the serial console unless the image's command line says `quiet`.
//! 2. The root is the SD card's second partition, and the first boot grew it.
//! 3. The login prompt is on the serial console, and on the framebuffer
//!    (RD7 on B3, card RC17) once Enter is typed there, read back through
//!    `tesseract` where the host has it.
//! 4. RP1's Cadence GEM, bound by `macb`, gets a lease from the DHCP of the
//!    test's peer.
//! 5. The USB keyboard on RP1's first DWC3 host enumerates in the kernel's
//!    log, and a name typed on it reaches the getty of tty1, which asks for
//!    its password (not on the desktop, whose tty1 is the display manager's).
//! 6. `/proc/cpuinfo` names the board and its revision; `vcgencmd
//!    get_throttled` must answer `throttled=0x0` where the image has it.
//! 8. A file copy runs while an online snapshot is saved (RG7 on B3, card
//!    RC17); the copy ends, the snapshot is loaded, the copy ends again,
//!    with the right sum.
//! 9. The agent answers and runs commands.
//! 10. All four cores are online.
//! 7. A reboot through the agent comes back to the login and to the agent,
//!    and a power-off ends the machine with exit 0.
//!
//! RO3 without the QEMU side (RO5: QEMU has no board of B3): the kernel log,
//! read whole through the agent (`dmesg`), has the line of each device of
//! tier T1 that binds ([`PROBED`]) and no probe error on one, except the
//! lines of [`ALLOWED`], each with its reason. Where the image's
//! `config.txt` turns on the SoC's DWC2 (`dtoverlay=dwc2`: Ubuntu's `[all]`,
//! the `[cm5]` section of Raspberry Pi OS), it is a T1 device too: the
//! upstream `dwc2` driver binds it and registers its bus (card #1527). With
//! `VMLAB_HV_TEST_RASPI_RO4_OUT` the logs are written there.
//!
//! The images are not committed: `just ci::hv-gate` (and `just raspi-b3-ro4`
//! in `hv/`) fetch them pinned by sha256 (`hv/scripts/raspi-images.sh`),
//! build the `linux-aarch64` agent, and set `VMLAB_HV_TEST_RASPIOS_IMAGE`,
//! `VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE`, `VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE`
//! and `VMLAB_HV_TEST_RASPI_AGENT`. Without them a test skips with a printed
//! reason. It needs no KVM, and it waits for the guest with no time limit of
//! its own: it ends when the guest has done each step, or when the machine
//! ends.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::agent::{AgentClient, ExecOutput};
use vmlab_hv_tests::hv_binary;
use vmlab_hv_tests::switch::LEASE_IP;
use vmlab_hv_tests::tcp_peer::TcpPeer;

#[path = "support/raspi_first_boot.rs"]
mod raspi_first_boot;

use raspi_first_boot::{partitions, write_first_boot};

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

/// How many screens [`screen_shows`] reads before it gives up: the screen
/// is read once a second, and the guest has already done what it shows.
const SCREENS: usize = 30;

/// The node of the agent's UART that the firmware stage names (RF6, RC16).
const AGENT_UART: &str = "/axi/pcie@1000120000/rp1/serial@30000";

/// A board of group B3: its name in the description, its RAM, what its
/// kernel prints as the model, and the revision its `/proc/cpuinfo` shows
/// (RC17). Its NIC is RP1's Cadence GEM on every board.
struct Board {
    name: &'static str,
    memory_mib: u64,
    model: &'static str,
    revision: &'static str,
}

const PI5: Board = Board {
    name: "pi5",
    memory_mib: 4096,
    model: "Raspberry Pi 5",
    revision: "c04170",
};

const PI500: Board = Board {
    name: "pi500",
    memory_mib: 8192,
    model: "Raspberry Pi 500",
    revision: "d04190",
};

const CM5: Board = Board {
    name: "cm5",
    memory_mib: 2048,
    model: "Raspberry Pi Compute Module 5",
    revision: "b04180",
};

/// An image of RO4: the variable that names it, its name in the output and
/// in the files of `VMLAB_HV_TEST_RASPI_RO4_OUT`, and whether the getty of
/// its tty1 takes keys at the framebuffer (the desktop's tty1 is the
/// display manager's).
struct Image {
    var: &'static str,
    name: &'static str,
    keys: bool,
}

const LITE: Image = Image {
    var: "VMLAB_HV_TEST_RASPIOS_IMAGE",
    name: "raspios",
    keys: true,
};

const DESKTOP: Image = Image {
    var: "VMLAB_HV_TEST_RASPIOS_DESKTOP_IMAGE",
    name: "raspios-desktop",
    keys: false,
};

const UBUNTU: Image = Image {
    var: "VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE",
    name: "ubuntu",
    keys: true,
};

/// The start of the line of the kernel log that says the USB keyboard on
/// RP1's first DWC3 host enumerated and bound (RO7 5): its xHCI is
/// `xhci-hcd.0` under Raspberry Pi OS's `dwc3`, `xhci-hcd.<n>.auto` under
/// Ubuntu's.
const KEYBOARD: &str = "USB HID v1.11 Keyboard [QEMU QEMU USB Keyboard] on usb-xhci-hcd.";

/// Words that a kernel line of a device of tier T1 must not hold (RO3).
/// `bad value` is what `dwc2` says of a DWC2 that does not answer its
/// identity (`Bad value for GSNPSID`).
const PROBE_ERRORS: &[&str] = &[
    "error",
    "fail",
    "timeout",
    "timed out",
    "not found",
    "bad value",
];

/// The drivers and devices of tier T1 of RD4, as their lines in the kernel
/// log name them.
const T1_DEVICES: &[&str] = &[
    "107c013880.mailbox",
    "raspberrypi-firmware",
    "107c003000.timer",
    "107d200000.watchdog",
    "bcm2835-wdt",
    "107d001000.serial",
    "1f00030000.serial",
    "1000fff000.mmc",
    "sdhci-brcmstb",
    "mmc0",
    "mmcblk0",
    "107d208000.rng",
    "iproc-rng200",
    "brcm-pcie",
    "1000120000.pcie",
    "0002:01:00.0",
    "rp1",
    "macb",
    "1f00100000.ethernet",
    "dwc3",
    "1f00200000.usb",
    "1f00300000.usb",
    "xhci-hcd",
    "bcm2708_fb",
    "rpi-rtc",
    "arch_timer",
    DWC2,
];

/// The SoC's DWC2 (`usb@480000`) as the kernel log names it (card #1527).
const DWC2: &str = "1000480000.usb";

/// What the upstream `dwc2` driver prints once it has brought the SoC's
/// DWC2 up as a host: the bus it registers for the controller.
const DWC2_PROBED: &str = "dwc2 1000480000.usb: DWC OTG Controller";

/// Whether the image's `config.txt` turns on the SoC's DWC2 on the board:
/// Ubuntu's has `dtoverlay=dwc2` under `[all]`, Raspberry Pi OS has
/// `dtoverlay=dwc2,dr_mode=host` under `[cm5]` only.
fn dwc2_on(which: &Image, board: &Board) -> bool {
    which.name == UBUNTU.name || board.name == CM5.name
}

/// Lines of those devices that name an error and are expected, each with
/// its reason (RO3's allow-list).
const ALLOWED: &[(&str, &str)] = &[
    (
        "rp1-pio",
        "RP1's PIO is tier T3 (RD4): its driver asks RP1's firmware through RP1's mailbox, which is T3, and gives up (RC15)",
    ),
    (
        "supply vpcie",
        "the tree gives the PCIe host no regulators: a real board logs the same",
    ),
    (
        "1000480000.usb: supply vusb_d not found",
        "the upstream dwc2 driver asks for regulators that the BCM2712's tree does not give its DWC2, and takes dummies: a real board logs the same (card #1527)",
    ),
    (
        "1000480000.usb: supply vusb_a not found",
        "the same, for the analogue supply",
    ),
];

/// What each device of tier T1 prints when its driver binds, on every
/// image and board of group B3 (RO3): a device that is missing or fails its
/// probe has no such line. Each is the end of its line, which the kernel
/// prints whole even where another CPU's line cuts into its start (the
/// PCIe host's on the Pi 500). The network is checked by the driver that
/// binds `eth0`.
const PROBED: &[&str] = &[
    ":firmware: Attached to firmware",
    "107d001000.serial: ttyAMA0 at MMIO 0x107d001000",
    "1f00030000.serial: ttyAMA1 at MMIO 0x1f00030000",
    "mmc0: SDHCI controller on 1000fff000.mmc",
    "link up, 5.0 GT/s PCIe x4 (!SSC)",
    "macb 1f00100000.ethernet eth0: Cadence GEM rev 0x00070109",
    ":fb: FB found 1 display(s)",
    KEYBOARD,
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

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The release build that `just ci::hv-gate` and `just raspi-b3-ro4` name:
/// a debug build is too slow for the watchdog that systemd arms. Else the
/// binary of the other tests.
fn raspi_binary() -> PathBuf {
    input("VMLAB_HV_TEST_RASPI_HV_BIN").unwrap_or_else(hv_binary)
}

fn input(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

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

/// The value of the field `name` of `/proc/cpuinfo`.
fn cpuinfo_field<'a>(cpuinfo: &'a str, name: &str) -> &'a str {
    cpuinfo
        .lines()
        .find_map(|l| {
            l.strip_prefix(name)
                .map(|r| r.trim_start_matches([' ', '\t', ':']))
        })
        .unwrap_or_else(|| panic!("RO7 6: /proc/cpuinfo names its {name}\n{cpuinfo}"))
}

/// Start the machine of `board` on an overlay of `image` with RV2's
/// first-boot files, its network function on `switch`.
fn start(image: &Path, agent_bin: &Path, board: &Board, dir: tempfile::TempDir) -> Run {
    let card = dir.path().join("sd.qcow2");
    let gib = 1u64 << 30;
    let size = std::fs::metadata(image).unwrap().len();
    let card_size = size.div_ceil(gib) * gib + gib;
    vmlab_disk::ops::create_qcow2(&card, card_size, Some(image), Some("raw"))
        .expect("an overlay on the image");
    write_first_boot(image, &card, agent_bin, dir.path());
    let switch = dir.path().join("switch.sock");
    let serial_log = dir.path().join("serial.log");
    let agent_sock = dir.path().join("agent.sock");
    let desc = serde_json::json!({
        "name": board.name, "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": board.name},
        "vcpus": 4, "memory_mib": board.memory_mib,
        "boot": {"kind": "board_firmware"},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false, "vmstate": true}],
        "nics": [{"model": "cadence_gem", "mac": "2c:cf:67:52:c9:13",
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
    Run {
        child,
        control,
        dir,
        serial_log,
        hv_log,
        agent_sock,
        started,
    }
}

/// RO4 and RO7 of `which` on `board`.
fn acceptance(which: &Image, board: &Board) {
    let (Some(image), Some(agent_bin)) = (input(which.var), input("VMLAB_HV_TEST_RASPI_AGENT"))
    else {
        eprintln!(
            "skipping: set {} and VMLAB_HV_TEST_RASPI_AGENT (just raspi-b3-ro4 in hv/)",
            which.var
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix(&format!(
            "hv-s1-raspi-b3-ro4-{}-{}-",
            which.name, board.name
        ))
        .tempdir()
        .unwrap();
    // RP1's GEM on a peer that gives the lease (RC6's and RC16's).
    let _peer = TcpPeer::bind(&dir.path().join("switch.sock"), 4096).expect("the test peer");
    let (_, _, root_before) = partitions(&image);
    let mut run = start(&image, &agent_bin, board, dir);
    let tag = format!("{} on {}", which.name, board.name);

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
    // unless the image's command line says `quiet` (the desktop's does, as
    // on a real board), and whole in the kernel's buffer.
    let cmdline = ok(&mut agent, "cat /proc/cmdline");
    let quiet = cmdline.split_whitespace().any(|word| word == "quiet");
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
    eprintln!("RO7 10 {tag}: four cores online");
    // RO7 6.
    let cpuinfo = ok(&mut agent, "cat /proc/cpuinfo");
    let model = cpuinfo_field(&cpuinfo, "Model").to_string();
    assert!(model.starts_with(board.model), "RO7 6: {model:?}");
    let revision = cpuinfo_field(&cpuinfo, "Revision").to_string();
    assert_eq!(revision, board.revision, "RO7 6: the revision");
    let throttled = exec(
        &mut agent,
        "command -v vcgencmd >/dev/null || { echo no vcgencmd; exit 127; }; vcgencmd get_throttled",
    );
    let answer = String::from_utf8_lossy(&throttled.stdout)
        .trim()
        .to_string();
    eprintln!(
        "RO7 6 {tag}: model {model:?}, revision {revision}, vcgencmd get_throttled: exit {} {answer} {}",
        throttled.exit_code,
        String::from_utf8_lossy(&throttled.stderr).trim()
    );
    // Ubuntu Server has no `vcgencmd` of its own.
    if throttled.exit_code != 127 {
        assert_eq!(
            (throttled.exit_code, answer.as_str()),
            (0, "throttled=0x0"),
            "RO7 6: vcgencmd get_throttled"
        );
    }
    // RF6 and RC16: the agent's port is the one the firmware stage names.
    let port = ok(
        &mut agent,
        "tr -d '\\0' < /sys/firmware/devicetree/base/chosen/vmlab,agent-uart",
    );
    assert_eq!(port, AGENT_UART, "RO7 9: the agent's UART");
    // RV5: the board's clock comes from the RTC tags of the mailbox.
    let rtc = ok(
        &mut agent,
        "cat /sys/class/rtc/rtc0/name 2>/dev/null || true",
    );
    eprintln!("RV5 {tag}: rtc0 is {:?}", rtc.trim());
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
        let name = format!("{}-{}", which.name, board.name);
        std::fs::write(out.join(format!("{name}.dmesg")), &dmesg).unwrap();
        std::fs::write(out.join(format!("{name}.serial")), run.serial()).unwrap();
        let _ = std::fs::copy(&run.hv_log, out.join(format!("{name}.hv.log")));
    }
    for line in PROBED {
        assert!(
            dmesg.contains(line),
            "RO3: a T1 device has not bound: no {line:?}\n{dmesg}"
        );
    }
    // The SoC's DWC2 where `dtoverlay=dwc2` turns it on (card #1527): the
    // upstream driver binds it and registers its bus.
    let dwc2_driver = ok(
        &mut agent,
        &format!(
            "d=/sys/bus/platform/devices/{DWC2}/driver; if [ -e $d ]; then basename \"$(readlink $d)\"; else echo none; fi"
        ),
    );
    if dwc2_on(which, board) {
        assert_eq!(
            dwc2_driver.trim(),
            "dwc2",
            "RO3: the SoC's DWC2 under the dwc2 driver\n{dmesg}"
        );
        assert!(
            dmesg.contains(DWC2_PROBED),
            "RO3: the SoC's DWC2 has not bound: no {DWC2_PROBED:?}\n{dmesg}"
        );
    }
    eprintln!(
        "RO3 {tag}: the SoC's DWC2 under {}: {}",
        dwc2_driver.trim(),
        dmesg
            .lines()
            .filter(|line| line.contains(DWC2))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let errors = probe_errors(&dmesg);
    assert!(
        errors.is_empty(),
        "RO3: probe errors of T1 devices:\n{}",
        errors.join("\n")
    );
    eprintln!(
        "RO3 {tag}: each T1 device bound ({} lines), no probe error",
        PROBED.len()
    );
    // RO7 5, the guest's half: which driver runs RP1's first USB host, and
    // the keyboard's line (one of PROBED).
    let usb = ok(
        &mut agent,
        "basename \"$(readlink /sys/bus/platform/devices/1f00200000.usb/driver)\"",
    );
    eprintln!(
        "RO7 5 {tag}: RP1's first USB host under {}; the keyboard: {}",
        usb.trim(),
        dmesg
            .lines()
            .find(|line| line.contains(KEYBOARD))
            .unwrap_or_default()
    );

    // RO7 4, its machine half: RP1's GEM, bound by `macb`, gets the peer's
    // lease.
    let driver = ok(
        &mut agent,
        "basename \"$(readlink /sys/class/net/eth0/device/driver)\"",
    );
    assert_eq!(driver.trim(), "macb", "RO7 4: the driver of eth0");
    let lease = LEASE_IP.to_string();
    let address = ok(
        &mut agent,
        &format!(
            "while ! ip -4 -o addr show | grep -q 'inet {lease}/'; do sleep 1; done; ip -4 -o addr show | grep 'inet {lease}/'"
        ),
    );
    eprintln!("RO7 4 {tag}: eth0 on macb, the lease: {}", address.trim());

    // RO7 3 and 5 on the framebuffer, once cloud-init has stopped writing
    // to it: Enter on the USB keyboard on RP1's first DWC3 host makes the
    // getty of tty1 print its prompt again, and a name typed there makes it
    // ask for the password.
    ok(
        &mut agent,
        "cloud-init status --wait >/dev/null 2>&1 || true",
    );
    eprintln!("RO7 3 {tag}: cloud-init is done at {:.1} s", run.secs());
    let display = run.dir.path().join("display.sock");
    if which.keys {
        type_keys(&display, &["ret"]);
        let text = screen_shows(&display, "login");
        eprintln!(
            "RO7 3 {tag}: Enter typed; the framebuffer reads:\n{}",
            text.as_deref().unwrap_or("(no tesseract)")
        );
        type_keys(&display, &["v", "m", "l", "a", "b", "ret"]);
        let text = screen_shows(&display, "password");
        eprintln!(
            "RO7 5 {tag}: the name typed on the USB keyboard reached the getty of tty1; the framebuffer reads:\n{}",
            text.as_deref().unwrap_or("(no tesseract)")
        );
    } else {
        let (width, height, pixels) = frame(&display);
        eprintln!(
            "RO7 3 {tag}: no keys at tty1 on this image (the display manager's); the framebuffer, {width}x{height}, reads:\n{}",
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
    // again (RF9).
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
    // The kernel's first line is not on the serial console of an image
    // whose command line says `quiet`.
    let again = if quiet {
        before
    } else {
        run.wait(before, BOOTING)
    };
    run.wait(again, LOGIN);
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
    ($name:ident, $board:expr) => {
        ro4!($name, LITE, $board);
    };
    ($name:ident, $image:expr, $board:expr) => {
        #[test]
        #[cfg_attr(
            vmlab_ci_no_host_assets,
            ignore = "requires the Raspberry Pi images and the linux-aarch64 agent (just raspi-b3-ro4)"
        )]
        fn $name() {
            acceptance(&$image, &$board);
        }
    };
}

ro4!(raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_5, PI5);
ro4!(
    raspberry_pi_os_lite_reaches_agent_ready_on_the_pi_500,
    PI500
);
ro4!(raspberry_pi_os_lite_reaches_agent_ready_on_the_cm5, CM5);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_pi_5,
    DESKTOP,
    PI5
);
ro4!(ubuntu_server_reaches_agent_ready_on_the_pi_5, UBUNTU, PI5);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_pi_500,
    DESKTOP,
    PI500
);
ro4!(
    raspberry_pi_os_desktop_reaches_agent_ready_on_the_cm5,
    DESKTOP,
    CM5
);
ro4!(
    ubuntu_server_reaches_agent_ready_on_the_pi_500,
    UBUNTU,
    PI500
);
ro4!(ubuntu_server_reaches_agent_ready_on_the_cm5, UBUNTU, CM5);

#[test]
fn a_t1_probe_error_of_group_b3_is_refused() {
    let log = "[    1.0] macb 1f00100000.ethernet eth0: Cadence GEM rev 0x00070109\n\
               [    2.0] mmc0: error -110 whilst initialising SD card\n\
               [    3.0] rp1-pio 1f00178000.pio: failed to contact RP1 firmware\n\
               [    4.0] vc4-drm gpu: failed to bind\n\
               [    5.0] dwc2 1000480000.usb: Bad value for GSNPSID: 0x00000000\n";
    assert_eq!(
        probe_errors(log),
        vec![
            "[    2.0] mmc0: error -110 whilst initialising SD card",
            "[    5.0] dwc2 1000480000.usb: Bad value for GSNPSID: 0x00000000",
        ]
    );
    let (lite, desktop, ubuntu) = (&LITE, &DESKTOP, &UBUNTU);
    assert!(!dwc2_on(lite, &PI5) && !dwc2_on(desktop, &PI500));
    assert!(dwc2_on(lite, &CM5) && dwc2_on(desktop, &CM5));
    assert!(dwc2_on(ubuntu, &PI5) && dwc2_on(ubuntu, &PI500));
}
