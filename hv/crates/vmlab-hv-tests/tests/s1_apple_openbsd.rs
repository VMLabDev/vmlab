//! The second guest of phase asahi (card Z22, P8 of
//! `hv/docs/plans/phase-asahi/DESIGN.md`): OpenBSD, its published arm64
//! release unmodified, boots on the emulated Mac mini (`apple` `j274`,
//! `apple-m1`, 8 vCPUs) from the ANS2's disk through m1n1, U-Boot and its
//! EFI loader to a shell on the serial port.
//!
//! The disk is the one `hv/scripts/asahi-openbsd.sh` writes: a GPT in
//! blocks of 4096 bytes with one ESP, which holds the release's
//! `BOOTAA64.EFI` and its installer kernel `bsd.rd` as `/bsd`. The machine's
//! disk is a qcow2 overlay on it. The Mach-O is m1n1 v1.9.9 with the Linux
//! tree of the J274 and U-Boot 2025.10 (P7), and the variable that names
//! the ESP. OpenBSD's drivers are written by other people than Linux's
//! (W7), so the boot is a second view of the devices (R2).
//!
//! The test answers the installer's question with `s`, and reads from the
//! shell, each named in the output: the kernel's lines of the devices of
//! tier T1 that the boot uses, the CPU line with pointer authentication
//! (`API`, `GPI`: N30), the NVMe disk with its 4096-byte sectors, and that
//! no attach line names an error.
//!
//! The release is not committed, and `just ci::hv-gate` does not run the
//! test. `just asahi-z22` in `hv/` builds the disk and sets
//! `VMLAB_HV_TEST_APPLE_OPENBSD`, the directory with `disk.img` and
//! `openbsd.macho`. Without the variable the test skips with a printed
//! reason. It waits for the guest with no time limit of its own: it ends
//! when the guest has answered each step, or when the machine ends.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_tests::hv_binary;

/// The installer's question, which the test answers with `s`.
const QUESTION: &str = "(I)nstall, (U)pgrade, (A)utoinstall or (S)hell?";

/// What ends each command's output: the test echoes it after the command.
const DONE: &str = "Z22-DONE";

/// The kernel's lines of the devices of tier T1 that the boot uses (P6's
/// method on OpenBSD's names, W7): the AIC, the console, the power
/// managers, the watchdog, the ANS2 with its SART and the disk, the SMC,
/// the SPMI controller with the PMU, the timer and the CPU.
const T1_LINES: &[&str] = &[
    "mainbus0 at root: Apple Mac mini (M1, 2020)",
    "cpu0 at mainbus0 mpidr 0: Apple Icestorm r1p1",
    "agtimer0 at mainbus0: 24000 kHz",
    "aplintc0 at simplebus0 nirq 896",
    "aplpmgr0 at simplebus0",
    "apldog0 at simplebus0",
    "exuart0 at simplebus0: console",
    "exuart1 at simplebus0",
    "aplspmi0 at simplebus0",
    "aplpmu0 at aplspmi0",
    "aplsmc0 at simplebus0",
    "aplsart0 at simplebus0",
    "aplns0 at simplebus0",
    "nvme0 at aplns0: NVMe 1.4",
    "sd0: ",
    "root on rd0a",
];

/// Words that an attach line must not hold.
const ERRORS: &[&str] = &["error", "fail", "timeout", "timed out"];

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The release build that `just asahi-z22` names; else the binary of the
/// other tests.
fn release_binary() -> PathBuf {
    std::env::var_os("VMLAB_HV_TEST_RASPI_HV_BIN")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or_else(hv_binary)
}

fn write_description(dir: &Path, openbsd: &Path) -> PathBuf {
    let disk = dir.join("nvme.qcow2");
    let image = openbsd.join("disk.img");
    let size = std::fs::metadata(&image).unwrap().len();
    vmlab_disk::ops::create_qcow2(&disk, size, Some(&image), Some("raw"))
        .expect("an overlay on the disk");
    let desc = serde_json::json!({
        "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
        "cpu_model": "apple-m1", "vcpus": 8, "memory_mib": 8192,
        "boot": {"kind": "kernel", "kernel": openbsd.join("openbsd.macho"), "initrd": null,
                 "cmdline": ""},
        "disks": [{"id": "vmlab-ans", "path": disk, "format": "qcow2", "read_only": false,
                   "vmstate": true, "bus": "apple_nvme"}],
        "nics": [],
        "ports": [{"transport": "com1", "name": "console", "socket": dir.join("console.sock")}],
        "serial_log": dir.join("serial.log"),
    });
    let machine = dir.join("machine.json");
    std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    machine
}

/// The serial console of the machine, and everything it said.
struct Console {
    stream: UnixStream,
    seen: String,
    started: Instant,
}

impl Console {
    /// Read until `text` is in what the console said after `from`, or the
    /// machine ends. Where the text starts.
    fn wait_for(&mut self, child: &mut Machine, from: usize, text: &str) -> usize {
        let mut buffer = [0u8; 4096];
        loop {
            if let Some(at) = self.seen[from..].find(text) {
                return from + at;
            }
            if child.0.try_wait().unwrap().is_some() {
                panic!(
                    "the machine ended before the console said {text:?}:\n{}",
                    self.tail()
                );
            }
            match self.stream.read(&mut buffer) {
                Ok(0) => panic!("the console closed:\n{}", self.tail()),
                Ok(count) => self
                    .seen
                    .push_str(&String::from_utf8_lossy(&buffer[..count]).replace('\r', "")),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => panic!("the console: {e}"),
            }
        }
    }

    /// Run `command` in the shell and give what it printed.
    fn run(&mut self, child: &mut Machine, command: &str) -> String {
        let from = self.seen.len();
        self.stream
            .write_all(format!("{command}; echo {DONE}\n").as_bytes())
            .unwrap();
        // The shell echoes the line, then the output ends in the marker on
        // a line of its own.
        let end = self.wait_for(child, from, &format!("\n{DONE}\n"));
        let echoed = self.seen[from..end]
            .find('\n')
            .map_or(end, |at| from + at + 1);
        self.seen[echoed..end].to_string()
    }

    fn tail(&self) -> &str {
        let at = self.seen.len().saturating_sub(16 * 1024);
        let at = (at..self.seen.len())
            .find(|at| self.seen.is_char_boundary(*at))
            .unwrap_or(self.seen.len());
        &self.seen[at..]
    }

    fn secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

/// The proof of the OpenBSD boot of row Z22 (above).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the OpenBSD disk of hv/scripts/asahi-openbsd.sh (just asahi-z22)"
)]
fn openbsd_boots_through_m1n1_u_boot_and_its_efi_loader_to_a_shell_on_the_serial_port() {
    let Some(openbsd) = std::env::var_os("VMLAB_HV_TEST_APPLE_OPENBSD")
        .map(PathBuf::from)
        .filter(|dir| dir.join("disk.img").is_file() && dir.join("openbsd.macho").is_file())
    else {
        eprintln!(
            "skipping OpenBSD on the M1 of apple Z22: set VMLAB_HV_TEST_APPLE_OPENBSD \
             (just asahi-z22 in hv/)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z22-")
        .tempdir()
        .unwrap();
    let machine = write_description(dir.path(), &openbsd);
    let hv_log = dir.path().join("hv.log");
    let log_file = std::fs::File::create(&hv_log).unwrap();
    let started = Instant::now();
    let mut child = Machine(
        Command::new(release_binary())
            .env("VMLAB_HV_LOG", "warn,vmlab_hv_vmm::apple=info")
            .arg("--machine")
            .arg(&machine)
            .arg("--control")
            .arg(dir.path().join("control.sock"))
            .stdout(Stdio::null())
            .stderr(log_file)
            .spawn()
            .expect("vmlab-hv starts"),
    );
    let socket = dir.path().join("console.sock");
    let stream = loop {
        match UnixStream::connect(&socket) {
            Ok(stream) => break stream,
            Err(_) if child.0.try_wait().unwrap().is_none() => {
                std::thread::yield_now();
            }
            Err(e) => panic!(
                "the machine ended before its console: {e}\n{}",
                std::fs::read_to_string(&hv_log).unwrap_or_default()
            ),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut console = Console {
        stream,
        seen: String::new(),
        started,
    };
    for stage in [
        "m1n1 v1.9.9",
        "U-Boot 2025.10",
        "OpenBSD/arm64 BOOTAA64",
        "OpenBSD 8.0",
    ] {
        console.wait_for(&mut child, 0, stage);
        eprintln!("Z22: {stage} at {:.1} s", console.secs());
    }
    let asked = console.wait_for(&mut child, 0, QUESTION);
    eprintln!("Z22: the installer asks at {:.1} s", console.secs());
    console.stream.write_all(b"s\n").unwrap();
    console.wait_for(&mut child, asked, "# ");
    eprintln!("Z22: the shell at {:.1} s", console.secs());

    let dmesg = console.run(&mut child, "dmesg");
    for line in T1_LINES {
        assert!(dmesg.contains(line), "P6: dmesg has {line:?}\n{dmesg}");
    }
    eprintln!("P6: every T1 line, {} in all", T1_LINES.len());
    let cpu = dmesg
        .lines()
        .find(|line| line.starts_with("cpu0: ") && line.contains("AES"))
        .unwrap_or_else(|| panic!("the CPU's feature line\n{dmesg}"));
    eprintln!("N30: {cpu}");
    let features: Vec<&str> = cpu["cpu0: ".len()..].split([',', '+']).collect();
    for feature in ["API", "GPI"] {
        assert!(features.contains(&feature), "N30: {feature} in {cpu}");
    }
    let sd0 = dmesg
        .lines()
        .find(|line| line.starts_with("sd0: "))
        .unwrap();
    assert!(sd0.contains("4096 bytes/sector"), "{sd0}");
    eprintln!("the disk: {sd0}");
    let errors: Vec<&str> = dmesg
        .lines()
        .filter(|line| line.contains(" at ") || line.contains(": "))
        .filter(|line| {
            let lower = line.to_lowercase();
            ERRORS.iter().any(|word| lower.contains(word))
        })
        .collect();
    assert!(
        errors.is_empty(),
        "P6: lines that name an error: {errors:?}"
    );
    eprintln!("P6: no attach line names an error");
    let sysctl = console.run(&mut child, "sysctl hw.model hw.ncpufound");
    eprintln!("Z22: {}", sysctl.trim().replace('\n', "; "));
    assert!(sysctl.contains("hw.model=Apple Icestorm r1p1"), "{sysctl}");
    eprintln!("Z22: done at {:.1} s", console.secs());
}
