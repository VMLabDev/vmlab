//! S1 of the firmware stage (phase raspi, card RC3): the unmodified SD card
//! images of Raspberry Pi OS Lite and of Ubuntu Server for Pi boot on the
//! Pi 4B with no kernel and no tree given from outside. vmlab-hv reads each
//! image's boot partition, its `config.txt` (Ubuntu's `os_prefix`, Raspberry
//! Pi OS's `auto_initramfs`), loads the kernel, the initial RAM disk and the
//! edited tree, and the kernel runs its `/init` with the console on the
//! PL011 and the mini UART registered for the agent, mounts its root from
//! the EMMC2 (card RC2) and reaches the login on the serial console.
//!
//! Then the guest reboots itself: Alt+SysRq+B, typed on the VL805's USB
//! keyboard (card RC5) over the display socket, makes the guest kernel
//! restart the machine through the power manager's watchdog, as `reboot`
//! does at its end. The reset runs the firmware stage again (RF9), and the
//! second boot reaches the login again. Each test then stops the machine
//! with `quit` on the control socket. The card is a qcow2 overlay on the
//! image, so the image is never written.
//!
//! RO4 on the three boards of group B2 (card RC7): Raspberry Pi OS Lite
//! boots the same way on the Pi 400 and on the CM4, each with its own tree;
//! on the CM4 the `otg_mode=1` of the image makes the SoC's xHCI the USB
//! host that the reboot's keys arrive on. On each of the three boards the
//! image at its login also comes back from an online snapshot (RG7): the
//! getty, given a name after the save, is back at its prompt after the
//! load and asks for the next name's password.
//!
//! The images are not committed: `just raspi-s1-firmware` in `hv/` fetches
//! them pinned by sha256 and runs this test with
//! `VMLAB_HV_TEST_RASPIOS_IMAGE` and `VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE`.
//! Without them a test skips with a printed reason. It needs no KVM, and it
//! waits for the guest with no time limit of its own: it ends when the log
//! has the line, or when the machine ends.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::hv_binary;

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

/// The prompt of the serial console's getty.
const LOGIN: &str = "login:";

/// The first line of each boot of the kernel.
const BOOTING: &str = "Booting Linux on physical CPU";

/// What a run of the firmware stage logs in vmlab-hv's log, once a run.
const STAGE_RUN: &str = "raspi firmware stage: device tree:";

/// What one test saw: the serial log of the first boot, the whole serial
/// log, and the log of vmlab-hv.
struct Run {
    first: String,
    log: String,
    hv: String,
}

/// A board of group B2 as the test boots it: its name in the description,
/// its RAM, and what its kernel prints as the model.
struct Board {
    name: &'static str,
    memory_mib: u64,
    model: &'static str,
    tree: &'static str,
}

const PI4B: Board = Board {
    name: "pi4b",
    memory_mib: 2048,
    model: "Raspberry Pi 4 Model B",
    tree: "bcm2711-rpi-4-b.dtb",
};

/// The Pi 400 and the CM4 of card RC7 (RO4 on the three boards).
const PI400: Board = Board {
    name: "pi400",
    memory_mib: 4096,
    model: "Raspberry Pi 400",
    tree: "bcm2711-rpi-400.dtb",
};

const CM4: Board = Board {
    name: "cm4",
    memory_mib: 2048,
    model: "Raspberry Pi Compute Module 4",
    tree: "bcm2711-rpi-cm4.dtb",
};

/// Boot `image` on `board` through the firmware stage to the login, reboot
/// it from inside with Alt+SysRq+B, wait for the login of the second boot,
/// stop the machine, and give what the logs hold.
fn boot(image: &Path, board: &Board) -> Run {
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-firmware-")
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let size = std::fs::metadata(image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&card, size, Some(image), Some("raw"))
        .expect("an overlay on the image");
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": board.name, "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": board.name},
        "vcpus": 4, "memory_mib": board.memory_mib,
        "boot": {"kind": "board_firmware"},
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
    let serial =
        || String::from_utf8_lossy(&std::fs::read(&serial_log).unwrap_or_default()).into_owned();
    let diagnostics = || {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            serial(),
            firmware_lines(&std::fs::read_to_string(&hv_log).unwrap_or_default())
        )
    };
    // Wait until the serial log, past `from`, has `line`; give where it
    // ends.
    let wait = |child: &mut Machine, from: usize, line: &str| -> usize {
        loop {
            let log = serial();
            if let Some(at) = log.get(from..).and_then(|rest| rest.find(line)) {
                return from + at + line.len();
            }
            if child.0.try_wait().unwrap().is_some() {
                panic!("the machine ended before {line:?}\n{}", diagnostics());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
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
    let keys = Display::connect(
        dir.path().join("display.sock"),
        Capabilities(Capabilities::INPUT),
    )
    .expect("the display socket");
    let login = wait(&mut child, 0, LOGIN);
    eprintln!(
        "{} reached the login in {:.1} s",
        image.display(),
        started.elapsed().as_secs_f64()
    );
    let first = serial()
        .get(..login)
        .map(str::to_string)
        .unwrap_or_else(serial);
    // Alt+SysRq+B on the USB keyboard: SysRq is Alt with Print Screen.
    let typed = Instant::now();
    for (qcode, down) in [
        ("alt", true),
        ("print", true),
        ("b", true),
        ("b", false),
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
    let again = wait(&mut child, login, BOOTING);
    eprintln!(
        "the reboot started inside the guest reached the kernel again {:.1} s after the keys",
        typed.elapsed().as_secs_f64()
    );
    wait(&mut child, again, LOGIN);
    eprintln!(
        "the second boot reached the login {:.1} s after the keys",
        typed.elapsed().as_secs_f64()
    );
    drop(keys);
    let log = serial();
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
    let hv = std::fs::read_to_string(&hv_log).unwrap_or_default();
    eprintln!("{log}\n{}", firmware_lines(&hv));
    Run { first, log, hv }
}

/// What the reboot shows: after the keys the kernel booted again, the
/// firmware stage ran once at power-on and once at the reset, and the
/// second boot went the same way to the login. SysRq's own line does not
/// reach the serial log: an emergency restart resets the board before the
/// console prints it. A reset by systemd's watchdog would come a minute
/// later; the test prints how long after the keys the kernel came back.
fn assert_rebooted(run: &Run, board: &Board) {
    assert_eq!(
        run.hv.matches(STAGE_RUN).count(),
        2,
        "the firmware stage runs at power-on and at the reset\n{}",
        firmware_lines(&run.hv)
    );
    let after = run.log.get(run.first.len()..).unwrap_or_default();
    let second = &after[after.find(BOOTING).expect("a second boot")..];
    assert_common(second, board);
    assert!(second.contains(LOGIN), "{second}");
}

/// The lines of the firmware stage in the log of vmlab-hv.
fn firmware_lines(hv: &str) -> String {
    hv.lines()
        .filter(|line| line.contains("raspi firmware stage"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn command_line(log: &str) -> &str {
    log.lines()
        .find_map(|line| line.split_once("Kernel command line: ").map(|(_, c)| c))
        .unwrap_or_else(|| panic!("the log has no command line\n{log}"))
}

/// What both images show of the stage: the board, the console on the PL011
/// and the agent's mini UART with a clock, the initial RAM disk.
fn assert_common(log: &str, board: &Board) {
    let model = format!("Machine model: {}", board.model);
    for line in [
        "Booting Linux on physical CPU 0x0000000000 [0x410fd083]",
        model.as_str(),
        "CPU: All CPU(s) started at EL1",
        "Freeing initrd memory",
        "fe215040.serial: ttyS0 at MMIO 0xfe215040",
        "printk: console [ttyAMA0] enabled",
        "Run /init as init process",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    let cmdline = command_line(log);
    for part in [
        "coherent_pool=1M",
        "vc_mem.mem_base=0x3b400000 vc_mem.mem_size=0x40000000",
        "console=ttyAMA0,115200",
    ] {
        assert!(cmdline.contains(part), "{part:?} is not in {cmdline:?}");
    }
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-firmware)"
)]
fn raspberry_pi_os_lite_boots_from_its_sd_card_through_the_firmware_stage() {
    raspberry_pi_os_lite_on(&PI4B);
}

/// RO4 on the Pi 400 and the CM4 (card RC7): the same image boots on each
/// with its own tree, and on the CM4 the `otg_mode=1` of the image's
/// `config.txt` makes the SoC's xHCI the USB host that the reboot's keys
/// arrive on.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-firmware)"
)]
fn raspberry_pi_os_lite_boots_on_the_pi_400() {
    raspberry_pi_os_lite_on(&PI400);
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-firmware)"
)]
fn raspberry_pi_os_lite_boots_on_the_cm4() {
    let Some(run) = raspberry_pi_os_lite_on(&CM4) else {
        return;
    };
    assert!(
        run.hv
            .contains("tree: otg_mode=1: /scb/xhci@7e9c0000 is the USB host"),
        "{}",
        firmware_lines(&run.hv)
    );
    assert!(
        run.first.contains("xhci-hcd fe9c0000.xhci"),
        "{}",
        run.first
    );
}

/// The Raspberry Pi OS Lite boot of `board`, or `None` when the test
/// skips for want of the image.
fn raspberry_pi_os_lite_on(board: &Board) -> Option<Run> {
    let Some(image) = input("VMLAB_HV_TEST_RASPIOS_IMAGE") else {
        eprintln!("skipping: set VMLAB_HV_TEST_RASPIOS_IMAGE (just raspi-s1-firmware)");
        return None;
    };
    let run = boot(&image, board);
    let (log, hv) = (&run.first, &run.hv);
    assert_common(log, board);
    assert!(command_line(log).contains("root=PARTUUID=27b94958-02"));
    let tree = format!("raspi firmware stage: device tree: {}", board.tree);
    for line in [
        "raspi firmware stage: kernel: kernel8.img",
        "raspi firmware stage: initramfs: initramfs8",
        tree.as_str(),
        "dtoverlay=vc4-kms-v3d is never applied",
        "dtparam audio=on of the base tree",
    ] {
        assert!(hv.contains(line), "the log of vmlab-hv lacks {line:?}");
    }
    assert_rebooted(&run, board);
    Some(run)
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Ubuntu Server for Pi image (just raspi-s1-firmware)"
)]
fn ubuntu_server_boots_from_its_os_prefix_through_the_firmware_stage() {
    let Some(image) = input("VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE") else {
        eprintln!("skipping: set VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE (just raspi-s1-firmware)");
        return;
    };
    let run = boot(&image, &PI4B);
    let (log, hv) = (&run.first, &run.hv);
    assert_common(log, &PI4B);
    assert!(log.contains("Running in initrd."), "{log}");
    let cmdline = command_line(log);
    assert!(cmdline.contains("root=LABEL=writable"), "{cmdline}");
    assert!(cmdline.contains("panic=10"), "{cmdline}");
    assert!(
        cmdline.contains("snd_bcm2835.enable_headphones=1 snd_bcm2835.enable_hdmi=1"),
        "dtparam=audio=on: {cmdline}"
    );
    for line in [
        "raspi firmware stage: config.txt: os_prefix=current/",
        "raspi firmware stage: kernel: current/vmlinuz",
        "raspi firmware stage: initramfs: current/initrd.img",
        "raspi firmware stage: device tree: current/bcm2711-rpi-4-b.dtb",
        "raspi firmware stage: command line: current/cmdline.txt",
        // RF7 (card RC18): the image's parameters and overlays.
        "raspi firmware stage: config.txt: dtparam spi=on of the base tree",
        "raspi firmware stage: config.txt: dtparam i2c_arm=on of the base tree",
        "raspi firmware stage: config.txt: dtparam watchdog=on of the base tree",
        "raspi firmware stage: config.txt: dtoverlay=dwc2 merged into /soc/usb@7e980000",
        "dtoverlay=vc4-kms-v3d is never applied",
    ] {
        assert!(hv.contains(line), "the log of vmlab-hv lacks {line:?}");
    }
    assert_rebooted(&run, &PI4B);
}

/// RG7 with the image (card RC7): Raspberry Pi OS Lite at its login on
/// `board` is saved online, the getty is given a user name and asks for
/// the password, the snapshot is loaded, and the getty, back at its
/// prompt, asks again for the next name: the kernel, its timers, its
/// interrupts and the PL011 go on from the save. The card is a qcow2
/// overlay that carries the machine state.
fn online_snapshot_on(board: &Board) {
    let Some(image) = input("VMLAB_HV_TEST_RASPIOS_IMAGE") else {
        eprintln!("skipping: set VMLAB_HV_TEST_RASPIOS_IMAGE (just raspi-s1-firmware)");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix(&format!("hv-s1-raspi-snapshot-{}-", board.name))
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let size = std::fs::metadata(&image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&card, size, Some(&image), Some("raw"))
        .expect("an overlay on the image");
    let serial_log = dir.path().join("serial.log");
    let console = dir.path().join("console.sock");
    let desc = serde_json::json!({
        "name": board.name, "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": board.name},
        "vcpus": 4, "memory_mib": board.memory_mib,
        "boot": {"kind": "board_firmware"},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false, "vmstate": true}],
        "nics": [],
        "ports": [{"name": "console", "socket": console, "transport": "com1"}],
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
    let serial =
        || String::from_utf8_lossy(&std::fs::read(&serial_log).unwrap_or_default()).into_owned();
    let wait = |child: &mut Machine, from: usize, line: &str| -> usize {
        loop {
            let log = serial();
            if let Some(at) = log.get(from..).and_then(|rest| rest.find(line)) {
                return from + at + line.len();
            }
            if child.0.try_wait().unwrap().is_some() {
                panic!(
                    "the machine ended before {line:?}\n== serial ==\n{log}\n== vmlab-hv ==\n{}",
                    std::fs::read_to_string(&hv_log).unwrap_or_default()
                );
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!("vmlab-hv ended before it served its control socket");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let mut socket = std::os::unix::net::UnixStream::connect(&console).unwrap();
    // Four bytes at a time: the PL011's receive path loses a longer burst
    // (RC6-REPORT.md).
    let mut type_line = |text: &str| {
        for chunk in text.as_bytes().chunks(4) {
            std::io::Write::write_all(&mut socket, chunk).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let login = wait(&mut child, 0, LOGIN);
    eprintln!(
        "{} reached the login in {:.1} s",
        board.name,
        started.elapsed().as_secs_f64()
    );
    // Let the getty settle at its prompt, then save.
    std::thread::sleep(Duration::from_secs(2));
    let saved = Instant::now();
    let outcome = control
        .call(Ctrl::SnapshotSave {
            name: "login".into(),
        })
        .expect("snapshot_save");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    eprintln!("saved in {:.1} s", saved.elapsed().as_secs_f64());
    type_line("before\r");
    let asked = wait(&mut child, login, "Password:");
    let loaded = Instant::now();
    let outcome = control
        .call(Ctrl::SnapshotLoad {
            name: "login".into(),
        })
        .expect("snapshot_load");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    eprintln!("loaded in {:.1} s", loaded.elapsed().as_secs_f64());
    // The getty is back at its prompt, before the name: it echoes the next
    // one and asks for its password.
    type_line("after\r");
    let after = wait(&mut child, asked, "after");
    wait(&mut child, after, "Password:");
    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = child.0.wait().unwrap();
    assert!(status.success(), "quit must exit 0: {status}");
    eprintln!(
        "{}",
        serial()
            .get(login.saturating_sub(200)..)
            .unwrap_or_default()
    );
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-firmware)"
)]
fn raspberry_pi_os_lite_comes_back_from_an_online_snapshot_on_the_pi_4b() {
    online_snapshot_on(&PI4B);
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-firmware)"
)]
fn raspberry_pi_os_lite_comes_back_from_an_online_snapshot_on_the_pi_400() {
    online_snapshot_on(&PI400);
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-firmware)"
)]
fn raspberry_pi_os_lite_comes_back_from_an_online_snapshot_on_the_cm4() {
    online_snapshot_on(&CM4);
}
