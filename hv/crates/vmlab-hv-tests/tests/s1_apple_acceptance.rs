//! The acceptance of stage G2 of phase asahi (card Z16): Fedora Asahi
//! Remix, its published package unmodified, boots on the emulated Mac mini
//! (`apple` `j274`, `apple-m1`, 8 vCPUs) from the ANS2's disk through m1n1,
//! U-Boot and GRUB to agent ready, headless (U7 of
//! `hv/docs/plans/phase-asahi/DESIGN.md`).
//!
//! The disk is the one `hv/scripts/asahi-fedora.sh` writes: the package's
//! ESP, boot and root partitions on a GPT in blocks of 4096 bytes, the root
//! with the vmlab agent as the bootstrap's `install.sh --root` installs it.
//! The machine's disk is a qcow2 overlay on it, so the disk is never
//! written. The Mach-O is m1n1 v1.9.9 with the Linux tree of the J274 and
//! U-Boot 2025.10 (P7), and the variables that name the ESP and the agent's
//! port.
//!
//! With the agent the test runs P6 and the items of the manual checklist of
//! `raspi:RO7` that the machine can show, less its line 6 (the row of Z16),
//! each named in the output:
//!
//! - RO7 1: the kernel's log starts with its first line in `dmesg`, and the
//!   serial console shows it from there.
//! - RO7 2: Linux sees all three ANS2 namespaces at their expected sizes.
//!   The root is the first namespace's third partition, and the first boot
//!   grew its file system into the partition the installer expanded.
//! - RO7 3: the serial console shows the image's first-boot setup
//!   (`initial-setup`, which asks for a user before a login exists).
//! - RO7 4: the network (card #1529, Z14's F3). A LAN7800 of the
//!   description is a USB adapter in the first type C port (Z14's N20) on
//!   the test's switch socket, whose peer is a DHCP server. The kernel's
//!   `phy-apple-atc` and `dwc3-apple` bind both ports with no error line,
//!   the adapter enumerates behind the DWC3, the peer acknowledges a lease
//!   to the adapter's MAC, and NetworkManager's log in the guest names it.
//!   After agent ready the control socket unplugs the adapter and plugs it
//!   back (card #1555): the port controller's interrupt reaches the kernel
//!   through the pin controller, the interface leaves and comes back on
//!   `lan78xx` behind the first DWC3, NetworkManager takes a new lease, and
//!   no driver of the type C ports prints an error.
//! - RO7 5 (card #1554, Z17's F2): the USB keyboard and the tablet are
//!   behind one hub in the first type C port, on ports 1 and 2 of the hub
//!   in the second USB 2 root port; keys sent on the display socket reach
//!   the keyboard's event device and a movement and a click the tablet's.
//! - RO7 7: a reboot through the agent comes back to the agent, and a
//!   power-off ends the machine with exit 0 (the SMC of Z12).
//! - RO7 8 and P6: a file copy runs while an online snapshot is saved; the
//!   copy ends, the snapshot is loaded, the copy ends again, with the right
//!   sum; that file has the same sum after the reboot.
//! - RO7 9: the agent answers and runs commands.
//! - RO7 10 and P6: `nproc` is 8.
//! - P6: the kernel log has no probe error of a device of tier T1, less the
//!   lines of [`ALLOWED`] with their reasons; the counts of the AIC's IRQs,
//!   the timer's FIQ and the IPIs in `/proc/interrupts` move; the feature
//!   line of `/proc/cpuinfo` is the public line (C3, with C4 since Z22).
//!
//! What the machine cannot show yet, Z16-REPORT.md records with its reason:
//! `perf` from the package archive, and the framebuffer of RO7 3, which a
//! distribution kernel's DRM driver shows only with the display
//! coprocessor (Z19).
//!
//! The package is not committed. `asahi-fedora.sh` pins it by URL and
//! sha256; the installer data lists it only for a few days, so the copy is
//! kept in a cache and checked against the sum at each run.
//! `just ci::hv-gate` builds the disk with `asahi-g1.sh` and the linux-aarch64
//! agent in `asahi-g1/fedora` of the gate's cache, where the copy is, sets
//! `VMLAB_HV_TEST_APPLE_FEDORA`, the directory with `disk.img` and
//! `fedora.macho`, and runs this test. The hangs F9 and F10 of Z16-REPORT.md,
//! an exec or the reboot never answered, were the agent's port losing bytes
//! to a slow reader and the image's initial-setup reading and writing on that
//! port (card #1519). `just asahi-z16` in `hv/` builds the disk and sets the
//! variable by hand, where `FEDORA_ASAHI_PACKAGE` names a kept copy once the
//! URL is gone. Without the variable the test skips with a printed reason. It
//! waits for the guest with no time limit of its own: it ends when the guest
//! has done each step, or when the machine ends.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::agent::{AgentClient, ExecOutput};
use vmlab_hv_tests::hv_binary;

#[path = "asahi/serial.rs"]
mod guest_serial;

/// What a call to the agent may take: not a limit of the test, only what
/// the client's calls are given so that they return at all.
const NO_LIMIT: Duration = Duration::from_secs(24 * 3600);

/// One attempt at the agent's handshake; the test tries again until the
/// agent answers or the machine ends.
const ATTEMPT: Duration = Duration::from_secs(20);

/// The first line of each boot of the kernel.
const BOOTING: &str = "Booting Linux on physical CPU";

/// What m1n1 prints at each start of the machine.
const M1N1: &str = "m1n1 v1.9.9";

/// The feature line of Linux on an M1: since card Z22 gave `apple-m1`
/// pointer authentication (C4, N30) the whole public line, with `paca` and
/// `pacg`, which the distribution kernel prints.
const M1_FEATURES: &str = "fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp \
     cpuid asimdrdm jscvt fcma lrcpc dcpop sha3 asimddp sha512 asimdfhm dit uscat ilrcpc flagm \
     ssbs sb paca pacg dcpodp flagm2 frint";

/// Words that a kernel line of a device of tier T1 must not hold (P6, the
/// method of `raspi:RO3`).
const PROBE_ERRORS: &[&str] = &["error", "fail", "timeout", "timed out", "not found"];

/// The devices of tier T1 that a distribution's boot to agent ready uses,
/// as their lines in the kernel log name them: the AIC, the serial ports,
/// the power manager, the watchdog, the ANS2 with its SART, the SMC and the
/// SPMI controller, and the timer.
const T1_DEVICES: &[&str] = &[
    "apple-aic",
    "23b100000.interrupt-controller",
    "235200000.serial",
    "235208000.serial",
    "samsung-uart",
    "apple-pmgr",
    "23d2b0000.watchdog",
    "apple-wdt",
    "27bcc0000.nvme",
    "nvme-apple",
    "nvme0",
    "27bc50000.iommu",
    "apple-sart",
    "23e400000.smc",
    "macsmc",
    "spmi",
    "arch_timer",
];

/// Lines of those devices that name an error and are expected, each with
/// its reason (the allow-list of P6).
const ALLOWED: &[(&str, &str)] = &[(
    "macsmc-low-gpio: Failed to locate of_node",
    "the Asahi kernel's SMC driver has a cell for a second GPIO bank, which the upstream \
     Linux 7.3.7 tree of the J274 (P7) has no node for: the SMC node there has gpio, reboot \
     and hwmon only. The MFD core warns and skips the cell; macsmc-gpio binds (gP00). The \
     line comes from the tree, not from the machine.",
)];

/// What a T1 device prints when its driver binds.
const PROBED: &[&str] = &[
    "nvme-apple 27bcc0000.nvme: RTKit: Initializing",
    "macsmc 23e400000.smc: RTKit: Initializing",
    "235208000.serial: ttySAC2",
];

/// The type C ports' drivers of a distribution kernel (card #1529): the
/// PHY, the DWC3 glue and core, and the xHCI behind it, as their lines in
/// the kernel log name them. None may print an error (RO7 4).
const USB_DEVICES: &[&str] = &[
    "phy-apple-atc",
    "383000000.phy",
    "503000000.phy",
    "dwc3-apple",
    "382280000.usb",
    "502280000.usb",
    "xhci-hcd",
    "lan78xx",
];

/// The type C ports' devices that must have bound (RO7 4): each PHY and each
/// DWC3, as the paths of their drivers in sysfs.
const USB_BOUND: &[&str] = &[
    "/sys/bus/platform/drivers/phy-apple-atc/383000000.phy",
    "/sys/bus/platform/drivers/phy-apple-atc/503000000.phy",
    "/sys/bus/platform/drivers/dwc3-apple/382280000.usb",
    "/sys/bus/platform/drivers/dwc3-apple/502280000.usb",
];

/// What the serial console shows when the boot is done: the prompt of the
/// image's `initial-setup` text menu, or a login prompt once a user exists.
const SETUP_PROMPTS: &[&str] = &["Please make a selection from the above", "login:"];

/// The two sizes of btrfs's line `resize device <dev> (devid 1) from <a>
/// to <b>`.
fn resize_sizes(line: &str) -> Option<(u64, u64)> {
    let rest = line.split(" from ").nth(1)?;
    let (from, to) = rest.split_once(" to ")?;
    Some((
        from.trim().parse().ok()?,
        to.split_whitespace().next()?.parse().ok()?,
    ))
}

/// The lines of `dmesg` that P6 refuses: a T1 device's line with a word of
/// [`PROBE_ERRORS`], not in [`ALLOWED`].
fn probe_errors(dmesg: &str) -> Vec<&str> {
    device_errors(dmesg, T1_DEVICES)
}

/// The lines of the kernel log that name one of `devices` and an error,
/// less the lines of [`ALLOWED`].
fn device_errors<'a>(dmesg: &'a str, devices: &[&str]) -> Vec<&'a str> {
    dmesg
        .lines()
        .filter(|line| devices.iter().any(|device| line.contains(device)))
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

/// The release build that `just ci::hv-gate` names; else the binary of the
/// other tests.
fn release_binary() -> PathBuf {
    std::env::var_os("VMLAB_HV_TEST_RASPI_HV_BIN")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or_else(hv_binary)
}

/// The machine of the test, its paths and its logs.
struct Run {
    child: Machine,
    control: Client,
    serial_log: PathBuf,
    hv_log: PathBuf,
    agent_sock: PathBuf,
    /// Where the control socket is, and the display sockets beside it.
    control_dir: PathBuf,
    started: Instant,
}

impl Run {
    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    fn save_logs(&self, dmesg: &str) {
        if let Some(out) = std::env::var_os("VMLAB_HV_TEST_APPLE_Z16_OUT") {
            let out = PathBuf::from(out);
            std::fs::create_dir_all(&out).unwrap();
            std::fs::write(out.join("fedora.dmesg"), dmesg).unwrap();
            std::fs::write(out.join("fedora.serial"), self.serial()).unwrap();
            std::fs::copy(&self.hv_log, out.join("fedora.hv.log")).unwrap();
        }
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

    fn ended(&mut self) -> bool {
        self.child.0.try_wait().unwrap().is_some()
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

    /// How many times m1n1 has started: once at power-on and once at each
    /// reset.
    fn starts(&self) -> usize {
        self.serial().matches(M1N1).count()
    }

    fn secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Start vmlab-hv on the description `machine` in `dir`, and connect to
    /// its control socket.
    fn start(dir: &Path, machine: &Path, serial_log: PathBuf, agent_sock: PathBuf) -> Run {
        let control_path = dir.join("control.sock");
        let hv_log = dir.join("hv.log");
        let log_file = std::fs::File::create(&hv_log).unwrap();
        let started = Instant::now();
        let mut child = Machine(
            Command::new(release_binary())
                .env(
                    "VMLAB_HV_LOG",
                    std::env::var("VMLAB_HV_LOG")
                        .unwrap_or_else(|_| "warn,vmlab_hv_vmm::apple=info".into()),
                )
                .arg("--machine")
                .arg(machine)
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
            serial_log,
            hv_log,
            agent_sock,
            control_dir: dir.to_path_buf(),
            started,
        }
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

/// The event device of the input device whose name has `name`.
fn event_device(agent: &mut AgentClient, name: &str) -> String {
    let events = ok(
        agent,
        "for e in /sys/class/input/event*; do echo $(basename $e) $(cat $e/device/name); done",
    );
    events
        .lines()
        .find(|line| line.contains(name))
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or_else(|| panic!("RO7 5: the {name} has no event device\n{events}"))
        .to_string()
}

/// The bytes that a reader of an event device has written to `file` once
/// it holds `least`, waiting for them in the guest with no limit: the test
/// ends when they arrive, or when the machine ends.
fn events_read(agent: &mut AgentClient, file: &str, least: u64) -> u64 {
    ok(
        agent,
        &format!("until [ $(wc -c < {file}) -ge {least} ]; do sleep 0.1; done; wc -c < {file}"),
    )
    .trim()
    .parse()
    .unwrap_or(0)
}

/// RO7 5 (card #1554): the keyboard and the tablet enumerate behind one
/// hub on the first DWC3, keys sent on the display socket reach the
/// keyboard's event device, and a movement and a click the tablet's. Each
/// event is 24 bytes on arm64. The keys are letters with no Enter: they
/// reach the console's prompt and run nothing.
fn input_proof(agent: &mut AgentClient, control_dir: &Path) {
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    let devices = ok(
        agent,
        "until [ $(grep -c 'QEMU USB' /proc/bus/input/devices) -ge 2 ]; do sleep 0.5; done; \
         cat /proc/bus/input/devices",
    );
    for (name, port) in [("Keyboard", "-2.1/input0"), ("Tablet", "-2.2/input0")] {
        let block = devices
            .split("\n\n")
            .find(|block| block.contains(&format!("QEMU USB {name}")))
            .unwrap_or_else(|| panic!("RO7 5: no USB {name}\n{devices}"));
        assert!(
            block
                .lines()
                .any(|l| l.starts_with("P: Phys=") && l.trim().ends_with(port)),
            "RO7 5: the {name} is not on port {port} of the hub\n{block}"
        );
    }
    let hub = ok(
        agent,
        "for d in /sys/bus/usb/devices/*; do [ \"$(cat $d/bDeviceClass 2>/dev/null)\" = 09 ] \
         && [ \"$(cat $d/devpath)\" = 2 ] && readlink -f $d; done; true",
    );
    assert!(
        hub.contains("382280000.usb"),
        "RO7 5: a hub in root port 2 of the first DWC3: {hub:?}"
    );
    let keyboard = event_device(agent, "Keyboard");
    let tablet = event_device(agent, "Tablet");
    ok(
        agent,
        &format!(
            "rm -f /tmp/ro7-kbd /tmp/ro7-tablet; \
             setsid sh -c 'cat /dev/input/{keyboard} > /tmp/ro7-kbd' </dev/null >/dev/null 2>&1 & \
             setsid sh -c 'cat /dev/input/{tablet} > /tmp/ro7-tablet' </dev/null >/dev/null 2>&1 & true"
        ),
    );
    // The input is sent only once each reader (a `cat`, so that another
    // holder such as logind does not count) holds its event device open:
    // an event before the open is not read. No limit: the guest opens
    // them, or the machine ends.
    for event in [&keyboard, &tablet] {
        ok(
            agent,
            &format!(
                "until for p in /proc/[0-9]*; do c=; read -r c < $p/comm 2>/dev/null; \
                 [ \"$c\" = cat ] && readlink $p/fd/* 2>/dev/null; done \
                 | grep -qx /dev/input/{event}; do sleep 0.1; done"
            ),
        );
    }
    let display = control_dir.join("display.sock");
    let input =
        Display::connect(&display, Capabilities(Capabilities::INPUT)).expect("the display socket");
    for qcode in ["z", "q", "x", "j"] {
        for down in [true, false] {
            input
                .send(&Message::Key {
                    qcode: qcode.into(),
                    down,
                })
                .unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    // Eight key events, each with its report (EV_SYN) at least.
    let keys = events_read(agent, "/tmp/ro7-kbd", 8 * 2 * 24);
    assert!(
        keys >= 8 * 2 * 24 && keys.is_multiple_of(24),
        "RO7 5: the keyboard's events: {keys} bytes"
    );
    for (x, y) in [(100, 200), (512, 384)] {
        input
            .send(&Message::PointerAbs {
                x,
                y,
                width: 1024,
                height: 768,
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    for mask in [1, 0] {
        input.send(&Message::Buttons { mask }).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let moved = events_read(agent, "/tmp/ro7-tablet", 120);
    assert!(
        moved >= 120 && moved.is_multiple_of(24),
        "RO7 5: the tablet's events: {moved} bytes"
    );
    // By name: `pkill -f` would match the shell that runs it.
    ok(agent, "pkill -x cat; true");
    eprintln!(
        "RO7 5: the keyboard and the tablet on ports 1 and 2 of the hub in root port 2 of 382280000.usb; \
         the keyboard's event device read {keys} bytes, the tablet's {moved}"
    );
}

fn call(control: &mut Client, command: Ctrl) {
    let what = format!("{command:?}");
    let outcome = control.call(command).expect("a control call");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{what}: {outcome:?}");
}

/// The counts of the row `name` of `/proc/interrupts`, summed over the CPUs.
fn interrupts(table: &str, name: &str) -> u64 {
    table
        .lines()
        .filter(|line| line.contains(name))
        .map(|line| {
            line.split_whitespace()
                .skip(1)
                .map_while(|word| word.parse::<u64>().ok())
                .sum::<u64>()
        })
        .sum()
}

fn write_description(dir: &Path, fedora: &Path, switch: &Path) -> (PathBuf, PathBuf, PathBuf) {
    write_description_with(dir, fedora, &fedora.join("fedora.macho"), None, switch)
}

/// The description of the test's machine, booting `macho`, with the AGX on
/// the host's `render_node` when one is given (GZ11c).
fn write_description_with(
    dir: &Path,
    fedora: &Path,
    macho: &Path,
    render_node: Option<&str>,
    switch: &Path,
) -> (PathBuf, PathBuf, PathBuf) {
    let disk = dir.join("nvme.qcow2");
    let image = fedora.join("disk.img");
    let size = std::fs::metadata(&image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&disk, size, Some(&image), Some("raw"))
        .expect("an overlay on the disk");
    let serial_log = dir.join("serial.log");
    let agent_sock = dir.join("agent.sock");
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 8, "memory_mib": 8192,
        "boot": {"kind": "kernel", "kernel": macho, "initrd": null,
                 "cmdline": ""},
        "disks": [{"id": "vmlab-ans", "path": disk, "format": "qcow2", "read_only": false,
                   "vmstate": true, "bus": "apple_nvme"}],
        "nics": [{"model": "lan7800", "mac": mac(), "attachment": {"kind": "stream", "socket": switch}}],
        "ports": [{"transport": "com1", "name": "console", "socket": dir.join("console.sock")},
                  {"transport": "com2", "name": "vmlab.agent.0", "socket": agent_sock}],
        "display": {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
        "usb_keyboard": true,
        "tablet": {"bus": 0, "device": 0, "function": 0},
        "serial_log": serial_log,
    });
    let mut desc = desc;
    if let Some(node) = render_node {
        desc["display"]["gpu"] = "agx".into();
        desc["display"]["render_node"] = node.into();
    }
    let machine = dir.join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    (machine, serial_log, agent_sock)
}

/// The MAC of the test's USB adapter, as the description writes it.
fn mac() -> String {
    vmlab_hv_tests::TEST_MAC
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// The proof of row Z16 (above).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the Fedora Asahi Remix disk of hv/scripts/asahi-fedora.sh (just asahi-z16)"
)]
fn fedora_asahi_remix_boots_through_m1n1_u_boot_and_grub_to_agent_ready() {
    fedora_asahi_run(false);
}

#[test]
#[ignore = "focused repeat of the USB phase of Fedora acceptance"]
fn fedora_asahi_usb_transfers_at_the_dwc3() {
    fedora_asahi_run(true);
}

fn fedora_asahi_run(usb_only: bool) {
    use vmlab_hv_tests::switch::SERVER_IP;
    use vmlab_hv_tests::tcp_peer::{SINK_PORT, SOURCE_PORT, TcpPeer};
    const TRANSFER: usize = 100 << 20;
    let Some(fedora) = std::env::var_os("VMLAB_HV_TEST_APPLE_FEDORA")
        .map(PathBuf::from)
        .filter(|dir| dir.join("disk.img").is_file() && dir.join("fedora.macho").is_file())
    else {
        eprintln!(
            "skipping Fedora Asahi Remix on the M1 of apple Z16: set VMLAB_HV_TEST_APPLE_FEDORA \
             (just asahi-z16 in hv/)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z16-")
        .tempdir()
        .unwrap();
    // The peer of the USB adapter: the switch socket's DHCP server (RO7 4).
    let switch = dir.path().join("switch.sock");
    let peer = TcpPeer::bind(&switch, TRANSFER).expect("the test peer");
    let (machine, serial_log, agent_sock) = write_description(dir.path(), &fedora, &switch);
    let mut run = Run::start(dir.path(), &machine, serial_log, agent_sock);

    // The bar: agent ready (RO7 9).
    let mut agent = run.agent();
    eprintln!(
        "Z16: agent ready at {:.1} s ({} {})",
        run.secs(),
        agent.info().os,
        agent.info().agent_version
    );
    let first = run.serial();
    for stage in ["m1n1 v1.9.9", "U-Boot 2025.10", "GRUB", BOOTING] {
        assert!(
            first.contains(stage),
            "the boot went through {stage:?}\n{}",
            run.diagnostics()
        );
    }
    let release = ok(&mut agent, "cat /etc/fedora-release; uname -r");
    eprintln!("Z16: {}", release.trim().replace('\n', ", "));
    assert!(release.contains("Fedora"), "{release}");

    // RO7 1.
    let dmesg_head = ok(&mut agent, "dmesg | head -n 5");
    assert!(
        dmesg_head
            .lines()
            .next()
            .is_some_and(|l| l.contains(BOOTING)),
        "RO7 1: the kernel's log starts with its first line\n{dmesg_head}"
    );
    let kernel_on_serial = first
        .lines()
        .find(|line| line.contains("[    0.000000]"))
        .unwrap_or_default();
    assert!(
        kernel_on_serial.contains(BOOTING),
        "RO7 1: the serial console has the kernel log from its first line: {kernel_on_serial:?}"
    );
    eprintln!("RO7 1: the kernel log from its first line in dmesg and on the serial console");

    // RO7 10 and P6.
    assert_eq!(ok(&mut agent, "nproc").trim(), "8", "RO7 10: eight cores");
    let cpuinfo = ok(&mut agent, "cat /proc/cpuinfo");
    let features: Vec<&str> = cpuinfo
        .lines()
        .filter_map(|l| l.strip_prefix("Features"))
        .map(|r| r.trim_start_matches([' ', '\t', ':']).trim())
        .collect();
    assert_eq!(features.len(), 8, "P6: a feature line per CPU\n{cpuinfo}");
    assert!(
        features.iter().all(|f| *f == M1_FEATURES),
        "P6: the feature line is the public line: {features:?}"
    );
    eprintln!("RO7 10, P6: 8 CPUs, each with the feature line of apple-m1");

    // RO7 4: the network through the USB adapter in the first type C port.
    let usb = ok(
        &mut agent,
        "dmesg | grep -iE 'atc|dwc3|xhci|lan78|usb|tps6598|cd321x' || true",
    );
    eprintln!("RO7 4: the kernel's lines of the type C ports\n{usb}");
    while peer.report().leased_to.is_none() {
        if run.ended() {
            panic!(
                "RO7 4: the machine ended before the peer gave a lease\n{}",
                run.diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(
        peer.report().leased_to,
        Some(vmlab_hv_tests::TEST_MAC),
        "RO7 4: the lease went to the adapter's MAC"
    );
    let lease_ip = vmlab_hv_tests::switch::LEASE_IP;
    let logged = ok(
        &mut agent,
        &format!(
            "until journalctl -b -u NetworkManager | grep -q 'address={lease_ip}'; do sleep 1; done; \
             journalctl -b -u NetworkManager | grep 'address={lease_ip}' | head -n 1"
        ),
    );
    eprintln!("RO7 4: the guest's log has the lease: {}", logged.trim());
    let dmesg = ok(&mut agent, "dmesg");
    let errors = device_errors(&dmesg, USB_DEVICES);
    assert!(
        errors.is_empty(),
        "RO7 4: error lines of the type C ports' drivers:\n{}",
        errors.join("\n")
    );
    for path in USB_BOUND {
        ok(&mut agent, &format!("test -e {path}"));
    }
    let nic = ok(
        &mut agent,
        &format!(
            "for n in /sys/class/net/*; do if [ \"$(cat $n/address)\" = {} ]; then \
             basename $(readlink $n/device/driver); readlink -f $n/device; fi; done",
            mac()
        ),
    );
    assert!(
        nic.contains("lan78xx"),
        "RO7 4: the adapter's driver: {nic}"
    );
    assert!(
        nic.contains("382280000.usb"),
        "RO7 4: the adapter is behind the first DWC3: {nic}"
    );
    eprintln!(
        "RO7 4: both PHYs and both DWC3s bound with no error line, the adapter on lan78xx behind 382280000.usb, the lease acknowledged at {:.1} s",
        run.secs()
    );

    let up = ok(
        &mut agent,
        &format!(
            "set -eu; file=$(mktemp); test -n \"$file\"; test \"$file\" != /; \
             trap 'rm -f -- \"$file\"' EXIT; \
             head -c {TRANSFER} /dev/urandom > \"$file\"; \
             bash -c 'cat \"$1\" > /dev/tcp/{SERVER_IP}/{SINK_PORT}' bash \"$file\"; \
             sha256sum \"$file\""
        ),
    );
    let up_sum = up.split_whitespace().next().expect("the upload checksum");
    let down = ok(
        &mut agent,
        &format!("bash -c 'sha256sum < /dev/tcp/{SERVER_IP}/{SOURCE_PORT}'"),
    );
    let down_sum = down
        .split_whitespace()
        .next()
        .expect("the download checksum");
    let report = peer.report();
    assert_eq!(report.sunk, [(TRANSFER as u64, up_sum.to_owned())]);
    assert_eq!(down_sum, peer.source_sha256());
    assert_eq!(report.bad_checksums, 0, "{report:?}");
    eprintln!("RO7 4: verified 100 MiB each way over the LAN7800");

    // RO7 4, card #1555 (Z13's F3): after agent ready the control socket
    // unplugs the adapter and plugs it back. The port controller's
    // interrupt reaches the kernel through pin 106 of the pin controller:
    // tipd follows the plug, the adapter leaves and comes back behind the
    // first DWC3, and NetworkManager takes a new lease on it.
    let has_nic = format!(
        "grep -lx {} /sys/class/net/*/address 2>/dev/null | wc -l",
        mac()
    );
    let leases = format!(
        "journalctl -b -u NetworkManager | grep -c 'new lease, address={lease_ip}' || true"
    );
    let number = |text: &str| -> u64 {
        text.split_whitespace()
            .last()
            .and_then(|word| word.parse().ok())
            .unwrap_or(0)
    };
    let hpm_irqs = "grep -e 0-0038 /proc/interrupts || true";
    let irqs_before = ok(&mut agent, hpm_irqs);
    let leases_before = number(&ok(&mut agent, &leases));
    // The platform bus symlink disappears before the driver is removed.
    let host = "ls -d /sys/devices/platform/soc/382280000.usb/xhci-hcd.*.auto";
    ok(&mut agent, host);
    call(
        &mut run.control,
        Ctrl::DeviceDel {
            id: "typec0".into(),
        },
    );
    // tipd and DWC3 can still be processing the disconnect after lan78xx
    // removes the interface. Wait for the old xHCI host to go away before
    // asking the guest to enumerate the adapter again.
    ok(
        &mut agent,
        &format!("while [ $({has_nic}) != 0 ] || {host} >/dev/null 2>&1; do sleep 0.2; done"),
    );
    eprintln!(
        "RO7 4: the adapter unplugged, its interface and xHCI host gone at {:.1} s",
        run.secs()
    );
    call(
        &mut run.control,
        Ctrl::DeviceAdd {
            id: "typec0".into(),
            driver: "typec-adapter".into(),
            bus: None,
            hostbus: 0,
            hostaddr: 0,
            hostport: String::new(),
        },
    );
    let back = ok(
        &mut agent,
        &format!(
            "while [ $({has_nic}) != 1 ]; do sleep 0.2; done; \
             until [ $({leases}) -gt {leases_before} ]; do sleep 1; done; \
             for n in /sys/class/net/*; do if [ \"$(cat $n/address)\" = {} ]; then \
             basename $(readlink $n/device/driver); readlink -f $n/device; fi; done",
            mac()
        ),
    );
    let irqs_after = ok(&mut agent, hpm_irqs);
    eprintln!(
        "RO7 4: the adapter plugged back and leased again at {:.1} s: {}\nthe port controllers' interrupts before: {}\nafter: {}",
        run.secs(),
        back.trim().replace('\n', ", "),
        irqs_before.trim(),
        irqs_after.trim()
    );
    assert!(
        back.contains("lan78xx") && back.contains("382280000.usb"),
        "RO7 4: the adapter is back behind the first DWC3: {back}"
    );
    assert!(
        interrupts(&irqs_after, "0-0038") >= interrupts(&irqs_before, "0-0038") + 2,
        "RO7 4: the port controller interrupted on the unplug and on the plug\n{irqs_before}\n{irqs_after}"
    );
    // `lan78xx` reads its registers and sends once more as the adapter
    // goes: those fail with -ENODEV (-19), as on a real unplug. Every other line must
    // be clean.
    let dmesg = ok(&mut agent, "dmesg");
    if usb_only {
        run.save_logs(&dmesg);
    }
    let xhci_failures: Vec<_> = dmesg
        .lines()
        .filter(|line| {
            line.contains("not responding to stop endpoint command")
                || line.contains("mismatched command completion event")
        })
        .collect();
    assert!(
        xhci_failures.is_empty(),
        "xHCI: {xhci_failures:#?}\n{}",
        run.diagnostics()
    );
    let errors: Vec<&str> = device_errors(&dmesg, USB_DEVICES)
        .into_iter()
        .filter(|line| {
            !(line.contains("lan78xx") && (line.contains("ENODEV") || line.contains(" -19")))
        })
        .collect();
    assert!(
        errors.is_empty(),
        "RO7 4: error lines of the type C ports' drivers after the plugs:\n{}",
        errors.join("\n")
    );
    if usb_only {
        call(&mut run.control, Ctrl::Quit);
        assert!(run.child.0.wait().unwrap().success());
        return;
    }

    // RO7 5: the keyboard and the tablet behind one hub.
    input_proof(&mut agent, &run.control_dir);

    // RO7 2.
    let disks = ok(&mut agent, "lsblk -bdnr -o NAME,SIZE");
    let mut namespaces: Vec<_> = disks
        .lines()
        .filter(|line| line.starts_with("nvme0n"))
        .collect();
    namespaces.sort_unstable();
    eprintln!("RO7 2: ANS2 namespaces in bytes: {namespaces:?}");
    let disk_bytes = std::fs::metadata(fedora.join("disk.img")).unwrap().len();
    assert_eq!(
        namespaces,
        [
            format!("nvme0n1 {disk_bytes}"),
            format!("nvme0n2 {}", 3 << 20),
            format!("nvme0n3 {}", 128 << 20),
        ],
        "RO7 2: the boot disk, panic log and EAN namespaces"
    );
    let root = ok(&mut agent, "findmnt -n -o SOURCE /");
    assert!(
        root.trim().starts_with("/dev/nvme0n1p3"),
        "RO7 2: the root on the NVMe disk: {root}"
    );
    // The first boot grows the root's btrfs into the partition that the
    // installer expanded; the test waits for the kernel's line of it, which
    // can come after the agent starts.
    let resized = ok(
        &mut agent,
        "until dmesg | grep -q 'resize device /dev/nvme0n1p3'; do sleep 1; done; \
         dmesg | grep 'resize device /dev/nvme0n1p3' | tail -1",
    );
    let partition: u64 = ok(&mut agent, "blockdev --getsize64 /dev/nvme0n1p3")
        .trim()
        .parse()
        .expect("the size of the root partition");
    let (from, to) = resize_sizes(&resized).unwrap_or_else(|| {
        panic!("RO7 2: the kernel's line of the resize names its sizes: {resized}")
    });
    assert!(
        from < to && to == partition,
        "RO7 2: the first boot grows the root from {from} to the partition's {partition} bytes: {resized}"
    );
    eprintln!(
        "RO7 2: the root {} grew from {from} to {to} bytes, the whole partition",
        root.trim()
    );

    // P6: the kernel log.
    let dmesg = ok(&mut agent, "dmesg");
    run.save_logs(&dmesg);
    for line in PROBED {
        assert!(
            dmesg.contains(line),
            "P6: a T1 device has not bound: no {line:?}\n{dmesg}"
        );
    }
    let errors = probe_errors(&dmesg);
    assert!(
        errors.is_empty(),
        "P6: probe errors of T1 devices:\n{}",
        errors.join("\n")
    );
    eprintln!("P6: no probe error of a T1 device");

    // P6: interrupts, FIQs and IPIs move.
    let before = ok(&mut agent, "cat /proc/interrupts");
    ok(
        &mut agent,
        "for i in 1 2 3 4 5 6 7 8; do (sha256sum /usr/bin/bash >/dev/null &) ; done; sleep 2",
    );
    let after = ok(&mut agent, "cat /proc/interrupts");
    for (row, what) in [
        (" AIC ", "the AIC's IRQs"),
        ("Rescheduling", "the IPIs"),
        ("arch_timer", "the timer's FIQ"),
    ] {
        let (b, a) = (interrupts(&before, row), interrupts(&after, row));
        eprintln!("P6: {what} ({row}): {b} then {a}");
        assert!(a > b, "P6: {what} move\n{after}");
    }

    // RO7 3: the image's first-boot setup asks on the serial console for a
    // user before a login exists; the test waits for its prompt, or for a
    // login prompt.
    let shown = loop {
        let serial = run.serial();
        if let Some(word) = SETUP_PROMPTS.iter().find(|word| serial.contains(**word)) {
            break *word;
        }
        if run.ended() {
            panic!(
                "RO7 3: the machine ended before the serial console showed {SETUP_PROMPTS:?}\n{}",
                run.diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!("RO7 3: the serial console shows {shown:?}");

    // RO7 8 and P6: an online snapshot while a copy runs.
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
        "RO7 8: saved during the copy in {:.1} s",
        saved.elapsed().as_secs_f64()
    );
    let done = "while [ ! -e /var/tmp/ro7.done ]; do sleep 1; done; sha256sum < /var/tmp/ro7.dst";
    assert_eq!(ok(&mut agent, done), sum, "RO7 8: the copy after the save");
    let loaded = Instant::now();
    call(
        &mut run.control,
        Ctrl::SnapshotLoad {
            name: "copy".into(),
        },
    );
    eprintln!("RO7 8: loaded in {:.1} s", loaded.elapsed().as_secs_f64());
    if agent.resync(ATTEMPT).is_err() {
        drop(agent);
        agent = run.agent();
    }
    assert_eq!(ok(&mut agent, done), sum, "RO7 8: the copy after the load");
    eprintln!("RO7 8: the copy ended with the right sum after the save and after the load");

    // RO7 7: reboot, then power off; the copy's sum after the reboot (P6).
    let starts = run.starts();
    agent
        .shutdown("reboot", NO_LIMIT)
        .expect("the agent reboots");
    drop(agent);
    while run.starts() == starts {
        if run.ended() {
            panic!(
                "the machine ended instead of rebooting\n{}",
                run.diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let mut agent = run.agent();
    assert_eq!(
        ok(&mut agent, "sha256sum < /var/tmp/ro7.dst"),
        sum,
        "P6: the file on the NVMe disk keeps its sum across the reboot"
    );
    eprintln!(
        "RO7 7, P6: the reboot came back to the agent at {:.1} s, and the file kept its sum",
        run.secs()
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
    guest_serial::assert_no_call_traces(&run.serial());
    eprintln!(
        "RO7 7: the power-off ended the machine at {:.1} s",
        run.secs()
    );
}

/// GZ11c of `hv/docs/plans/phase-asahi/GS1-GPU.md`: the manual checklist of
/// GZ11 on the pinned Fedora image with a compositor, by hand on a host GPU
/// under C2. Not a test of the merge bar: it is ignored and run only by
/// `hv/docs/plans/phase-asahi/measure/gz11c/run.sh`.
///
/// The machine of [`fedora_asahi_run`] with the AGX on the host's render
/// node (`VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129`; never
/// `renderD128`), booting `VMLAB_HV_TEST_APPLE_GZ11C_MACHO` when it is set,
/// else the disk's `fedora.macho`. `VMLAB_HV_TEST_APPLE_GZ11C_DIR` is the
/// work directory. Before the boot, its `rpms/` is copied into the root of
/// the machine's overlay at `/var/tmp/gz11c` (guestfish, the disk in blocks
/// of 4096 bytes); the disk of the cache is not written. After agent ready
/// the test runs, in name order, each file of `cmd/` that has no answer
/// yet: `<n>.sh` through the agent as a shell script, its exit code and
/// output written to `<n>.out`; `<n>.shot`, a screenshot of the native
/// frame protocol written to `<n>.ppm`; `<n>.quit`, the agent's power-off.
/// So the checklist is given one step at a time, by hand. The serial and
/// vmlab-hv logs are copied into the directory at the end.
#[test]
#[ignore = "the manual checklist of GZ11c: by hand on a host GPU under C2 (measure/gz11c/run.sh)"]
fn fedora_asahi_gz11c_by_hand() {
    let (Some(fedora), Some(work)) = (
        std::env::var_os("VMLAB_HV_TEST_APPLE_FEDORA").map(PathBuf::from),
        std::env::var_os("VMLAB_HV_TEST_APPLE_GZ11C_DIR").map(PathBuf::from),
    ) else {
        eprintln!(
            "skipping GZ11c: set VMLAB_HV_TEST_APPLE_FEDORA and VMLAB_HV_TEST_APPLE_GZ11C_DIR"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let macho = std::env::var_os("VMLAB_HV_TEST_APPLE_GZ11C_MACHO")
        .map(PathBuf::from)
        .unwrap_or_else(|| fedora.join("fedora.macho"));
    let cmd = work.join("cmd");
    std::fs::create_dir_all(&cmd).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz11c-")
        .tempdir()
        .unwrap();
    let switch = dir.path().join("switch.sock");
    let _peer = vmlab_hv_tests::tcp_peer::TcpPeer::bind(&switch, 1 << 20).expect("the test peer");
    let (machine, serial_log, agent_sock) =
        write_description_with(dir.path(), &fedora, &macho, Some(&node), &switch);
    let rpms = work.join("rpms");
    if rpms.is_dir() {
        let status = Command::new("guestfish")
            .arg("--blocksize=4096")
            .arg("--format=qcow2")
            .arg("-a")
            .arg(dir.path().join("nvme.qcow2"))
            .args(["-m", "/dev/sda3:/:subvol=root"])
            .args(["mkdir-p", "/var/tmp/gz11c", ":", "copy-in"])
            .arg(&rpms)
            .arg("/var/tmp/gz11c")
            .status()
            .expect("guestfish");
        assert!(status.success(), "guestfish copies the packages in");
    }
    let mut run = Run::start(dir.path(), &machine, serial_log, agent_sock);
    let mut agent = run.agent();
    eprintln!(
        "GZ11c: agent ready at {:.1} s ({} {})",
        run.secs(),
        agent.info().os,
        agent.info().agent_version
    );
    let display = run.control_dir.join("display.sock");
    let mut done = std::collections::BTreeSet::new();
    'steps: loop {
        let mut names: Vec<String> = std::fs::read_dir(&cmd)
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| {
                name.ends_with(".sh") || name.ends_with(".shot") || name.ends_with(".quit")
            })
            .filter(|name| !done.contains(name))
            .collect();
        names.sort();
        let Some(name) = names.into_iter().next() else {
            if run.ended() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        done.insert(name.clone());
        let (stem, kind) = name.rsplit_once('.').unwrap();
        eprintln!("GZ11c: step {name} at {:.1} s", run.secs());
        match kind {
            "sh" => {
                let script = std::fs::read_to_string(cmd.join(&name)).unwrap();
                let text = match agent.exec(&["sh", "-c", &script], NO_LIMIT) {
                    Ok(out) => format!(
                        "exit {}\n== stdout ==\n{}\n== stderr ==\n{}",
                        out.exit_code,
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    ),
                    Err(e) => format!("agent error: {e}\n"),
                };
                std::fs::write(cmd.join(format!("{stem}.out")), text).unwrap();
            }
            "shot" => {
                let (width, height, pixels, placeholder) = screenshot(&display);
                let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                for px in pixels.chunks(4) {
                    ppm.extend_from_slice(&[px[2], px[1], px[0]]);
                }
                std::fs::write(cmd.join(format!("{stem}.ppm")), ppm).unwrap();
                std::fs::write(
                    cmd.join(format!("{stem}.out")),
                    format!("{width}x{height} placeholder={placeholder}\n"),
                )
                .unwrap();
            }
            _ => {
                let _ = agent.shutdown("powerdown", NO_LIMIT);
                let status = run.child.0.wait().unwrap();
                std::fs::write(cmd.join(format!("{stem}.out")), format!("{status}\n")).unwrap();
                break 'steps;
            }
        }
    }
    std::fs::write(work.join("serial.log"), run.serial()).unwrap();
    let _ = std::fs::copy(&run.hv_log, work.join("hv.log"));
}

/// One frame of the native frame protocol on a new connection, which
/// starts with the whole screen: its width, its height and its pixels as
/// XRGB8888, and whether it is the placeholder (as `s1_apple.rs` takes it).
fn screenshot(socket: &Path) -> (u32, u32, Vec<u8>, bool) {
    use std::os::unix::fs::FileExt;
    use vmlab_hv_display::{Capabilities, Client, FrameFlags, Message, SurfaceKind};
    let client = Client::connect(
        socket,
        Capabilities(Capabilities::FRAMES | Capabilities::FRAME_FLAGS),
    )
    .expect("connect to display.sock");
    let (mut buffers, mut size) = (Vec::new(), (0, 0, 0));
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
                std::fs::File::from(buffers[buffer as usize].try_clone().unwrap())
                    .read_exact_at(&mut raw, 0)
                    .unwrap();
                client.release(surface_id, buffer, seq).unwrap();
                let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
                for row in raw.chunks(stride as usize) {
                    pixels.extend_from_slice(&row[..width as usize * 4]);
                }
                let placeholder = flags.0 & FrameFlags::PLACEHOLDER != 0;
                return (width, height, pixels, placeholder);
            }
            _ => {}
        }
    }
}

#[test]
fn a_t1_probe_error_is_refused() {
    let log = "[    1.0] nvme-apple 27bcc0000.nvme: RTKit: Initializing (protocol version 12)\n\
               [    2.0] macsmc 23e400000.smc: probe with driver macsmc failed with error -110\n\
               [    3.0] pcie-apple 690000000.pcie: probe with driver pcie-apple failed\n";
    assert_eq!(
        probe_errors(log),
        vec!["[    2.0] macsmc 23e400000.smc: probe with driver macsmc failed with error -110"]
    );
}

#[test]
fn the_resize_line_gives_both_sizes() {
    let line = "[   55.205070] BTRFS info (device nvme0n1p3): resize device /dev/nvme0n1p3 \
                (devid 1) from 4400873472 to 5474615296";
    assert_eq!(resize_sizes(line), Some((4400873472, 5474615296)));
    assert_eq!(resize_sizes("resize device /dev/nvme0n1p3"), None);
}

#[test]
fn the_rows_of_proc_interrupts_are_summed_over_the_cpus() {
    let table = "           CPU0       CPU1\n 10:        5          7  AIC 0 Level  uart\n \
                 37:      100        200  AIC-FIQ 1 Level  arch_timer\n \
                 IPI0:       3          4       Rescheduling interrupts\n";
    assert_eq!(interrupts(table, " AIC "), 12);
    assert_eq!(interrupts(table, "arch_timer"), 300);
    assert_eq!(interrupts(table, "Rescheduling"), 7);
}
