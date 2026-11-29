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
    wait_for(&mut shell, &mut child, "READY-42", Some("\recho READY-$((6*7))\r"));
    eprintln!("the shell after {:.1} s", started.elapsed().as_secs_f64());
    // NetworkManager asks the peer for a lease.
    wait_for(
        &mut shell,
        &mut child,
        "LEASE-3",
        Some(
            "\rip -4 addr show | grep -q 'inet 10.42.0.50/24' && echo LEASE-$((1+2))\r",
        ),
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
    let down_sum =
        tagged_sha256(&serial_text(&serial_log), "DOWNSUM=").expect("the guest's sum");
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
