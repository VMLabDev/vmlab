//! S1 of the firmware stage (phase raspi, card RC3): the unmodified SD card
//! images of Raspberry Pi OS Lite and of Ubuntu Server for Pi boot on the
//! Pi 4B with no kernel and no tree given from outside. vmlab-hv reads each
//! image's boot partition, its `config.txt` (Ubuntu's `os_prefix`, Raspberry
//! Pi OS's `auto_initramfs`), loads the kernel, the initial RAM disk and the
//! edited tree, and the kernel runs its `/init` with the console on the
//! PL011 and the mini UART registered for the agent.
//!
//! The machine has no SD host controller until card RC2, so a boot ends
//! where the guest waits for its root file system; each test stops the
//! machine there with `quit` on the control socket.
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

/// Boot `image` through the firmware stage until the serial log has
/// `until`, stop the machine, and give the serial log and the log of
/// vmlab-hv.
fn boot(image: &Path, until: &str) -> (String, String) {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi-firmware-")
        .tempdir()
        .unwrap();
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "pi4b", "arch": "aarch64", "accel": "tcg", "machine": {"raspi": "pi4b"},
        "vcpus": 4, "memory_mib": 2048,
        "boot": {"kind": "board_firmware"},
        "disks": [{"id": "sd", "path": image, "format": "raw", "read_only": true}],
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
    let diagnostics = || {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            std::fs::read_to_string(&serial_log).unwrap_or_default(),
            firmware_lines(&std::fs::read_to_string(&hv_log).unwrap_or_default())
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
        if log.contains(until) {
            break log;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended before {until:?}\n{}", diagnostics());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    eprintln!(
        "{} reached {until:?} in {:.1} s",
        image.display(),
        started.elapsed().as_secs_f64()
    );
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
    (log, hv)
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
fn assert_common(log: &str) {
    for line in [
        "Booting Linux on physical CPU 0x0000000000 [0x410fd083]",
        "Machine model: Raspberry Pi 4 Model B",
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
    let Some(image) = input("VMLAB_HV_TEST_RASPIOS_IMAGE") else {
        eprintln!("skipping: set VMLAB_HV_TEST_RASPIOS_IMAGE (just raspi-s1-firmware)");
        return;
    };
    let (log, hv) = boot(&image, "Run /init as init process");
    assert_common(&log);
    assert!(command_line(&log).contains("root=PARTUUID=27b94958-02"));
    for line in [
        "raspi firmware stage: kernel: kernel8.img",
        "raspi firmware stage: initramfs: initramfs8",
        "raspi firmware stage: device tree: bcm2711-rpi-4-b.dtb",
        "dtoverlay=vc4-kms-v3d is not applied",
    ] {
        assert!(hv.contains(line), "the log of vmlab-hv lacks {line:?}");
    }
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
    let (log, hv) = boot(&image, "Running in initrd.");
    assert_common(&log);
    let cmdline = command_line(&log);
    assert!(cmdline.contains("root=LABEL=writable"), "{cmdline}");
    assert!(cmdline.contains("panic=10"), "{cmdline}");
    for line in [
        "raspi firmware stage: config.txt: os_prefix=current/",
        "raspi firmware stage: kernel: current/vmlinuz",
        "raspi firmware stage: initramfs: current/initrd.img",
        "raspi firmware stage: device tree: current/bcm2711-rpi-4-b.dtb",
        "raspi firmware stage: command line: current/cmdline.txt",
    ] {
        assert!(hv.contains(line), "the log of vmlab-hv lacks {line:?}");
    }
}
