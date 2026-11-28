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

use std::path::PathBuf;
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
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-")
        .tempdir()
        .unwrap();
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "pi4b", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": 4, "memory_mib": 2048,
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
    for line in ON_THE_WAY {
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
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-sd-")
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
        let log = String::from_utf8_lossy(&std::fs::read(&serial_log).unwrap_or_default())
            .into_owned();
        if log.contains(LOGIN) {
            break log;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "the machine ended before the login\n{}",
                diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!(
        "the login came after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in SD_ON_THE_WAY {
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
        std::env::var_os("VMLAB_HV_TEST_RASPI_SD_LOG_OUT")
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
