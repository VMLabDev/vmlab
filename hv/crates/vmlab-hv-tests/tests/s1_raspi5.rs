//! S1 of the Pi 5 machine (phase raspi, card RC14): the unmodified SD card
//! images of Ubuntu Server for Pi (its one kernel, 4K pages) and of
//! Raspberry Pi OS Lite (`kernel_2712.img`, 16K pages) boot on the Pi 5
//! through the firmware stage to the login on the serial console. vmlab-hv
//! reads each image's boot partition, takes the Pi 5's tree
//! (`bcm2712-rpi-5-b.dtb`) and the Pi 5's kernel, and the kernel runs on
//! the four Cortex-A76 of the machine, which it starts through PSCI on
//! `SMC`, with its console on the debug PL011, its clock from the RTC tags
//! of the mailbox, and its root on the SD card behind the brcmstb SDHCI.
//!
//! RC15 adds the PCIe host of RP1, the MIP and RP1 as a PCI function with
//! its clocks and GPIO: Raspberry Pi OS's kernel brings the link up, finds
//! RP1 behind the root port and binds its `rp1` driver, which reads the
//! chip ID and populates RP1's peripherals, with no probe error of the
//! host, RP1, its clocks or its GPIO ([`assert_rp1_bound`]). Ubuntu's host
//! and `rp1` drivers are modules, whose lines its console does not print:
//! that RP1's peripherals probe at all is the sign that `rp1` bound there.
//!
//! RC16 adds RP1's network, USB and the agent's UART: with RV2's
//! first-boot files Raspberry Pi OS Lite gets a lease through the Cadence
//! GEM and moves 100 MiB each way, takes keys from the USB keyboard of the
//! first DWC3 host, and serves the agent on `uart0`
//! ([`rp1_carries_a_lease_100_mib_each_way_keys_and_the_agent_on_the_pi_5`]).
//!
//! Each test ends the machine with `quit` on the control socket. The card
//! is a qcow2 overlay on the image, so the image is never written.
//!
//! The images are not committed: `just raspi-s1-pi5` in `hv/` fetches them
//! pinned by sha256 (`scripts/raspi-images.sh`) and runs this test with
//! `VMLAB_HV_TEST_RASPIOS_IMAGE`, `VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE` and
//! `VMLAB_HV_TEST_RASPI_AGENT`.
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

/// What one boot left: the serial log up to the login, and the log of
/// vmlab-hv.
struct Run {
    log: String,
    hv: String,
}

/// Boot `image` on a Pi 5 of 4 GiB through the firmware stage to the login,
/// stop the machine, and give what the logs hold.
fn boot(image: &Path) -> Run {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi5-")
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let size = std::fs::metadata(image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&card, size, Some(image), Some("raw"))
        .expect("an overlay on the image");
    let serial_log = dir.path().join("serial.log");
    let desc = serde_json::json!({
        "name": "pi5", "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": "pi5"},
        "vcpus": 4, "memory_mib": 4096,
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
    let hv = || std::fs::read_to_string(&hv_log).unwrap_or_default();
    let mut control = loop {
        if let Ok(client) = Client::connect(&control_path) {
            break client;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv ended before it served its control socket\n{}",
                hv()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    loop {
        if serial().contains(LOGIN) {
            break;
        }
        if child.0.try_wait().unwrap().is_some() {
            panic!(
                "the machine ended before the login\n== serial ==\n{}\n== vmlab-hv ==\n{}",
                serial(),
                hv()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!(
        "{} reached the login on the Pi 5 in {:.1} s",
        image.display(),
        started.elapsed().as_secs_f64()
    );
    let log = serial();
    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let hv = hv();
    assert!(status.success(), "quit must exit 0: {status}\n{hv}");
    eprintln!("{log}");
    for line in hv.lines().filter(|line| {
        line.contains("raspi firmware stage") || line.contains("no device of this machine")
    }) {
        eprintln!("{line}");
    }
    Run { log, hv }
}

fn command_line(log: &str) -> &str {
    log.lines()
        .find_map(|line| line.split_once("Kernel command line: ").map(|(_, c)| c))
        .unwrap_or_else(|| panic!("the log has no command line\n{log}"))
}

/// What both images show: the Pi 5's identity and its four A76 started
/// through PSCI at EL1, the console on the debug PL011 and the initial RAM
/// disk. The root on the SD card is what the login stands on: Ubuntu's
/// `sdhci-brcmstb` is a module, whose lines its console no longer prints.
fn assert_common(run: &Run) {
    let log = &run.log;
    for line in [
        "Booting Linux on physical CPU 0x0000000000 [0x414fd0b1]",
        "Machine model: Raspberry Pi 5",
        "psci: PSCIv1.1 detected in firmware.",
        "CPU: All CPU(s) started at EL1",
        "smp: Brought up 1 node, 4 CPUs",
        "printk: console [ttyAMA0] enabled",
        "Freeing initrd memory",
        "Run /init as init process",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    let cmdline = command_line(log);
    assert!(
        cmdline.contains("console=ttyAMA0,115200"),
        "console=serial0 is the debug PL011: {cmdline:?}"
    );
    assert!(
        run.hv
            .contains("raspi firmware stage: device tree: bcm2712-rpi-5-b.dtb")
            || run
                .hv
                .contains("raspi firmware stage: device tree: current/bcm2712-rpi-5-b.dtb"),
        "the stage takes the Pi 5's tree"
    );
    assert!(
        !log.contains("rp1-pio"),
        "the firmware stage disables RP1 PIO before Linux probes it\n{log}"
    );
    assert!(
        !log.contains("rp1-firmware"),
        "Linux skips the RP1 firmware probe\n{log}"
    );
}

/// What the drivers of the host, RP1, its clocks and its GPIO (RC15), and
/// of RP1's network, USB and `uart0` (RC16), print when one fails: a line
/// of theirs that says error, fail, timeout or can't.
fn rp1_failures(log: &str) -> Vec<&str> {
    const SUBJECTS: [&str; 13] = [
        "macb",
        "dwc3",
        "xhci-hcd",
        "ttyAMA1",
        "brcm-pcie",
        "pcieport 0002",
        "pci 0002",
        "rp1 0002",
        "rp1-clk",
        "clocks@18000",
        "pinctrl-rp1",
        "gpio@d0000",
        "MIP",
    ];
    const FAILURES: [&str; 5] = ["error", "fail", "timeout", "can't", "Can't"];
    log.lines()
        .filter(|line| SUBJECTS.iter().any(|subject| line.contains(subject)))
        .filter(|line| FAILURES.iter().any(|failure| line.contains(failure)))
        .chain(
            log.lines()
                .filter(|line| line.contains("FC0 ") || line.contains("lock PLL")),
        )
        .collect()
}

/// RC15's proof on a console that prints the drivers' lines: the link to
/// RP1 is up, RP1 is enumerated behind the root port, its `rp1` driver
/// binds and reads the chip ID, and no driver of the host, RP1, its
/// clocks or its GPIO fails.
fn assert_rp1_bound(log: &str) {
    for line in [
        "brcm-pcie 1000120000.pcie: link up, 5.0 GT/s PCIe x4 (!SSC)",
        "pci 0002:00:00.0: [14e4:2712] type 01 class 0x060400 PCIe Root Port",
        "pci 0002:01:00.0: [1de4:0001] type 00 class 0x020000 PCIe Endpoint",
        "rp1 0002:01:00.0: bar1 len 0x400000, start 0x1f00000000",
        "rp1 0002:01:00.0: chip_id 0x20001927",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    let failures = rp1_failures(log);
    assert!(failures.is_empty(), "{failures:#?}\n{log}");
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Ubuntu Server for Pi image (just raspi-s1-pi5)"
)]
fn ubuntu_server_reaches_the_login_on_the_pi_5() {
    let Some(image) = input("VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE") else {
        eprintln!("skipped: VMLAB_HV_TEST_UBUNTU_RASPI_IMAGE names no image");
        return;
    };
    let run = boot(&image);
    assert_common(&run);
    // Ubuntu's one kernel, from its `os_prefix`, with 4K pages.
    assert!(
        run.hv
            .contains("raspi firmware stage: kernel: current/vmlinuz"),
        "{}",
        run.hv
    );
    // Ubuntu enables RP1's I2C controller. Its probe shows that RP1 bound
    // and populated its children even though the console omits the host
    // and RP1's own probe lines.
    assert!(
        run.log.contains("i2c_designware 1f00074000.i2c:"),
        "RP1's children probe\n{}",
        run.log
    );
    let failures = rp1_failures(&run.log);
    assert!(failures.is_empty(), "{failures:#?}\n{}", run.log);
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image (just raspi-s1-pi5)"
)]
fn raspberry_pi_os_lite_reaches_the_login_on_the_pi_5_with_kernel_2712() {
    let Some(image) = input("VMLAB_HV_TEST_RASPIOS_IMAGE") else {
        eprintln!("skipped: VMLAB_HV_TEST_RASPIOS_IMAGE names no image");
        return;
    };
    let run = boot(&image);
    assert_common(&run);
    // RF4: the kernel with 16K pages, which the emulator walks with the
    // granule of the A76 (RK4), and its own initial RAM disk.
    assert!(
        run.hv
            .contains("raspi firmware stage: kernel: kernel_2712.img"),
        "{}",
        run.hv
    );
    assert!(
        run.hv
            .contains("raspi firmware stage: initramfs: initramfs_2712"),
        "{}",
        run.hv
    );
    // The SD card on the brcmstb SDHCI, the root mounted from it, and the
    // clock of the firmware's RTC tags.
    for line in [
        "mmc0: SDHCI controller on 1000fff000.mmc",
        "mmc0: new high speed SDHC card",
        "EXT4-fs (mmcblk0p2): mounted filesystem",
        "rpi-rtc soc@107c000000:rpi_rtc: registered as rtc0",
    ] {
        assert!(
            run.log.contains(line),
            "the log lacks {line:?}\n{}",
            run.log
        );
    }
    // RP1 behind the PCIe host, its driver bound (RC15).
    assert_rp1_bound(&run.log);
    // The release of Raspberry Pi OS's kernel of the BCM2712, which has 16K
    // pages.
    assert!(
        run.log.contains("+rpt-rpi-2712 "),
        "the 16K kernel's release\n{}",
        run.log
    );
}

#[path = "support/raspi_first_boot.rs"]
mod raspi_first_boot;

/// The MAC of the GEM in RC16's S1: the OUI of Raspberry Pi Ltd, a host
/// part of vmlab's own.
const GEM_MAC: &str = "2c:cf:67:76:6d:05";
/// The length of each transfer: 100 MiB, as RC6's.
const TRANSFER: usize = 100 << 20;
/// What Alt+SysRq+H on the USB keyboard prints on the console.
const SYSRQ_HELP: &str = "sysrq: HELP";
/// What a call to the agent may take: no limit of the test, which waits
/// on the guest, only what the client's calls are given so they return.
const NO_LIMIT: Duration = Duration::from_secs(24 * 3600);

/// The kernel's lines of RP1's peripherals that RC16 brings: the GEM bound
/// to its PHY, both DWC3 hosts with their xHCI, the keyboard and the tablet
/// on the first, and `uart0`.
const RP1_PERIPHERALS: &[&str] = &[
    "macb 1f00100000.ethernet eth0: Cadence GEM rev 0x00070109 at 0x1f00100000",
    "xhci-hcd xhci-hcd.0: xHCI Host Controller",
    "xhci-hcd xhci-hcd.1: xHCI Host Controller",
    "QEMU QEMU USB Keyboard",
    "QEMU QEMU USB Tablet",
    "1f00030000.serial: ttyAMA1",
];

/// The drivers whose lines must say no error (RC16).
const RP1_DRIVERS: &[&str] = &["macb", "dwc3", "xhci", "usb 1-", "usb 3-", "ttyAMA1"];

fn probe_errors(dmesg: &str) -> Vec<&str> {
    const ERRORS: [&str; 5] = ["error", "fail", "timeout", "timed out", "can't"];
    dmesg
        .lines()
        .filter(|line| RP1_DRIVERS.iter().any(|driver| line.contains(driver)))
        .filter(|line| {
            let lower = line.to_lowercase();
            ERRORS.iter().any(|error| lower.contains(error))
        })
        .collect()
}

/// S1 of card RC16: Raspberry Pi OS Lite on the Pi 5 with the machine's
/// NIC on RP1's Cadence GEM, the agent's port on RP1's `uart0` (com2) and
/// RV2's first-boot files, which install the agent. The test hosts the
/// switch socket: a DHCP server and a TCP peer
/// (`vmlab_hv_tests::tcp_peer`). In order:
///
/// 1. The serial login (the image boots through the firmware stage).
/// 2. Keys at the console: Alt+SysRq+H typed on the USB keyboard of the
///    first DWC3 host through `display.sock` prints the SysRq help on the
///    console.
/// 3. The agent on the UART: it answers on com2, the tty of the node that
///    `/chosen/vmlab,agent-uart` names.
/// 4. A DHCP lease: the image's NetworkManager gets the peer's address
///    through the GEM, for the GEM's MAC.
/// 5. The transfer test of RC6: 100 MiB up and 100 MiB down over TCP, each
///    checked by its SHA-256 on both ends.
/// 6. The kernel's log, read whole through the agent, has the line of each
///    of RP1's peripherals ([`RP1_PERIPHERALS`]) and no error of their
///    drivers.
///
/// `just raspi-s1-pi5` in `hv/` sets the image and the agent
/// (`VMLAB_HV_TEST_RASPIOS_IMAGE`, `VMLAB_HV_TEST_RASPI_AGENT`); without
/// them it skips with a printed reason. It waits with no time limit of its
/// own.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Raspberry Pi OS Lite image and the agent (just raspi-s1-pi5)"
)]
fn rp1_carries_a_lease_100_mib_each_way_keys_and_the_agent_on_the_pi_5() {
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    use vmlab_hv_tests::agent::AgentClient;
    use vmlab_hv_tests::tcp_peer::{SINK_PORT, SOURCE_PORT, TcpPeer};

    let (Some(image), Some(agent_bin)) = (
        input("VMLAB_HV_TEST_RASPIOS_IMAGE"),
        input("VMLAB_HV_TEST_RASPI_AGENT"),
    ) else {
        eprintln!(
            "skipped: set VMLAB_HV_TEST_RASPIOS_IMAGE and VMLAB_HV_TEST_RASPI_AGENT \
             (just raspi-s1-pi5)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-raspi5-rp1-")
        .tempdir()
        .unwrap();
    let card = dir.path().join("sd.qcow2");
    let gib = 1u64 << 30;
    let size = std::fs::metadata(&image).unwrap().len();
    vmlab_disk::ops::create_qcow2(
        &card,
        size.div_ceil(gib) * gib + gib,
        Some(&image),
        Some("raw"),
    )
    .expect("an overlay on the image");
    raspi_first_boot::write_first_boot(&image, &card, &agent_bin, dir.path());
    let switch = dir.path().join("switch.sock");
    let peer = TcpPeer::bind(&switch, TRANSFER).expect("the test peer");
    let serial_log = dir.path().join("serial.log");
    let agent_sock = dir.path().join("agent.sock");
    let desc = serde_json::json!({
        "name": "pi5", "arch": "aarch64", "accel": "tcg",
        "machine": {"raspi": "pi5"},
        "vcpus": 4, "memory_mib": 4096,
        "boot": {"kind": "board_firmware"},
        "disks": [{"bus": "sd", "id": "sd0", "path": card, "format": "qcow2",
                   "read_only": false}],
        "nics": [{"model": "cadence_gem", "mac": GEM_MAC,
                  "attachment": {"kind": "stream", "socket": switch}}],
        "ports": [{"name": "vmlab.agent.0", "socket": agent_sock, "transport": "com2"}],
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
        let serial = serial();
        let tail = serial
            .get(serial.len().saturating_sub(16 * 1024)..)
            .unwrap_or(&serial);
        let hv = std::fs::read_to_string(&hv_log).unwrap_or_default();
        let hv_tail = hv.get(hv.len().saturating_sub(8 * 1024)..).unwrap_or(&hv);
        format!(
            "== serial (tail) ==\n{tail}\n== vmlab-hv (tail) ==\n{hv_tail}\n== peer ==\n{:?}",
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
    let alive = |child: &mut Machine| {
        if child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended\n{}", diagnostics());
        }
    };

    // 1. The serial login.
    while !serial().contains(LOGIN) {
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!(
        "RC16: the serial login at {:.1} s",
        started.elapsed().as_secs_f64()
    );

    // 2. Alt+SysRq+H on the USB keyboard: SysRq is Alt with Print Screen.
    let keys = Display::connect(
        dir.path().join("display.sock"),
        Capabilities(Capabilities::INPUT),
    )
    .expect("the display socket");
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
    while !serial().contains(SYSRQ_HELP) {
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!(
        "RC16: the SysRq typed on RP1's USB reached the console in {:.1} s",
        typed.elapsed().as_secs_f64()
    );
    drop(keys);

    // 3. The agent on RP1's uart0.
    let mut agent = loop {
        match AgentClient::connect(&agent_sock, Duration::from_secs(20)) {
            Ok(agent) => break agent,
            Err(_) => alive(&mut child),
        }
    };
    eprintln!(
        "RC16: the agent answered on RP1's uart0 at {:.1} s ({} {})",
        started.elapsed().as_secs_f64(),
        agent.info().os,
        agent.info().agent_version
    );
    let mut run = |script: &str| -> String {
        let out = agent
            .exec(&["bash", "-c", script], NO_LIMIT)
            .unwrap_or_else(|e| panic!("exec {script:?}: {e}"));
        assert_eq!(
            out.exit_code,
            0,
            "{script:?}\n== stdout ==\n{}\n== stderr ==\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let tree_port = run("tr -d '\\0' < /sys/firmware/devicetree/base/chosen/vmlab,agent-uart");
    assert_eq!(tree_port, "/axi/pcie@1000120000/rp1/serial@30000");

    // 4. The lease through the GEM.
    run("until ip -4 addr show | grep -q 'inet 10.42.0.50/24'; do sleep 1; done");
    eprintln!(
        "RC16: the lease at {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let mac: Vec<u8> = GEM_MAC
        .split(':')
        .map(|part| u8::from_str_radix(part, 16).unwrap())
        .collect();
    assert_eq!(
        peer.report().leased_to.map(|m| m.to_vec()),
        Some(mac),
        "the lease went to the GEM's MAC\n{}",
        diagnostics()
    );

    // 5. Up: 100 MiB of the guest's randomness to the sink; down: the
    // peer's source to the guest.
    let up_sum = run(&format!(
        "head -c {TRANSFER} /dev/urandom > /dev/shm/up && sha256sum /dev/shm/up | cut -c1-64"
    ));
    let up = Instant::now();
    run(&format!("cat /dev/shm/up > /dev/tcp/10.42.0.1/{SINK_PORT}"));
    while peer.report().sunk.is_empty() {
        alive(&mut child);
        std::thread::sleep(Duration::from_millis(100));
    }
    let up_secs = up.elapsed().as_secs_f64();
    let (up_len, up_peer_sum) = peer.report().sunk[0].clone();
    assert_eq!(up_len, TRANSFER as u64, "{}", diagnostics());
    assert_eq!(up_peer_sum, up_sum.trim(), "the upload arrived intact");
    eprintln!(
        "RC16 up: {TRANSFER} bytes in {up_secs:.1} s ({:.1} MiB/s), sha256 {up_peer_sum}",
        100.0 / up_secs
    );
    let down = Instant::now();
    let down_sum = run(&format!(
        "cat < /dev/tcp/10.42.0.1/{SOURCE_PORT} | sha256sum | cut -c1-64"
    ));
    let down_secs = down.elapsed().as_secs_f64();
    assert_eq!(
        down_sum.trim(),
        peer.source_sha256(),
        "the download arrived intact\n{}",
        diagnostics()
    );
    eprintln!(
        "RC16 down: {TRANSFER} bytes in {down_secs:.1} s ({:.1} MiB/s), sha256 {}",
        100.0 / down_secs,
        down_sum.trim()
    );
    assert_eq!(peer.report().bad_checksums, 0, "{:?}", peer.report());

    // 6. The kernel's log of RP1's peripherals, read whole.
    let dmesg = run("dmesg");
    for line in RP1_PERIPHERALS {
        assert!(
            dmesg.contains(line),
            "the kernel log lacks {line:?}\n{dmesg}"
        );
    }
    let errors = probe_errors(&dmesg);
    assert!(errors.is_empty(), "{errors:#?}\n{dmesg}");
    for line in dmesg.lines().filter(|line| {
        RP1_DRIVERS.iter().any(|driver| line.contains(driver)) || line.contains("rp1")
    }) {
        eprintln!("KLOG {line}");
    }
    eprintln!("the peer: {:?}", peer.report());
    if let Some(out) = std::env::var_os("VMLAB_HV_TEST_RASPI5_RP1_LOG_OUT") {
        std::fs::write(out, format!("{dmesg}\n== serial ==\n{}", serial())).unwrap();
    }

    let outcome = control.call(Ctrl::Quit).expect("quit");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "quit must exit 0: {status}");
}
