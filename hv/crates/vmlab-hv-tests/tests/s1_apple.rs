//! S1 on the Apple M1 machine (phase asahi, card Z1,
//! `hv/docs/plans/phase-asahi/DESIGN.md`).
//!
//! Two tests at the control socket. The first needs no inputs and runs in
//! `just ci::check`: a small program of ours in a Mach-O, in the place of
//! m1n1, checks what the boot stage hands it (the revision of the boot
//! arguments in `x0`, and the ADT that their `devtree` points at), prints
//! on the serial port, and echoes what the serial socket sends it.
//!
//! The second is the proof of the row: m1n1 v1.9.9, built from its pinned
//! source by `just asahi-z1` in `hv/` (P7), prints its banner and "Running
//! proxy..." on the serial port, and the P4 script
//! (`scripts/asahi-proxy-p4.py`) then reads and writes memory through the
//! proxy with m1n1's own client library. Without
//! `VMLAB_HV_TEST_APPLE_M1N1` it skips with a printed reason.
//!
//! Neither test has a time limit of its own: each waits for its line, or
//! for the machine to end.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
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

/// The virtual address of the Mach-O, as m1n1's `m1n1.ld` has it.
const VA: u64 = 0xffff_fe00_0700_4000;

/// The stage program (assembled with clang `--target=aarch64-linux-gnu`
/// and read back with `llvm-objdump`), at the start of its segment.
const PROGRAM: [u32; 26] = [
    0xd2a6_a401, // mov x1, #0x35200000          the serial port
    0xf2c0_0041, // movk x1, #0x2, lsl #32
    0x7940_0005, // ldrh w5, [x0]                the revision
    0xf940_0406, // ldr x6, [x0, #8]             virt_base
    0xf940_0807, // ldr x7, [x0, #16]            phys_base
    0xf940_3008, // ldr x8, [x0, #96]            devtree
    0xcb06_0108, // sub x8, x8, x6
    0x8b07_0108, // add x8, x8, x7               the ADT in RAM
    0xb940_0109, // ldr w9, [x8]                 its root's properties
    0x1000_0222, // adr x2, ok
    0x7100_08bf, // cmp w5, #2
    0x5400_0061, // b.ne bad
    0x7100_153f, // cmp w9, #5
    0x5400_0040, // b.eq print
    0x5000_0222, // bad: adr x2, no
    0x3840_1443, // print: ldrb w3, [x2], #1
    0x3400_00a3, // cbz w3, echo
    0xb940_1024, // ldr w4, [x1, #0x10]          UTRSTAT
    0x360f_ffe4, // tbz w4, #1, the ldr          until TXBE
    0xb900_2023, // str w3, [x1, #0x20]          UTXH
    0x17ff_fffb, // b print
    0xb940_1024, // echo: ldr w4, [x1, #0x10]
    0x3607_ffe4, // tbz w4, #0, echo             until RXD
    0xb940_2423, // ldr w3, [x1, #0x24]          URXH
    0xb900_2023, // str w3, [x1, #0x20]
    0x17ff_fffc, // b echo
];

const OK: &str = "apple boot stage: ok\n";

/// The program with its strings, in a Mach-O of one segment at `VA +
/// 0x4000` and a thread command whose pc is its first instruction.
fn stage_macho() -> Vec<u8> {
    let mut code: Vec<u8> = PROGRAM.iter().flat_map(|w| w.to_le_bytes()).collect();
    code.extend(b"apple boot stage: ok\n\0apple boot stage: wrong\n\0");
    let text_at = 0x4000u64;
    let mut commands = Vec::new();
    commands.extend(5u32.to_le_bytes()); // LC_UNIXTHREAD
    commands.extend(0x120u32.to_le_bytes());
    commands.extend(6u32.to_le_bytes()); // ARM_THREAD_STATE64
    commands.extend(0x44u32.to_le_bytes());
    commands.extend([0u8; 32 * 8]);
    commands.extend((VA + text_at).to_le_bytes());
    commands.extend([0u8; 8]);
    commands.extend(0x19u32.to_le_bytes()); // LC_SEGMENT_64
    commands.extend(72u32.to_le_bytes());
    commands.extend(*b"TEXT\0\0\0\0\0\0\0\0\0\0\0\0");
    for value in [VA + text_at, 0x4000, text_at, code.len() as u64] {
        commands.extend(value.to_le_bytes());
    }
    commands.extend([0u8; 16]);
    let mut file = Vec::new();
    for word in [
        0xfeed_facfu32,
        0x0100_000c,
        2,
        0xc,
        2,
        commands.len() as u32,
        4,
        0,
    ] {
        file.extend(word.to_le_bytes());
    }
    file.extend(commands);
    file.resize(text_at as usize, 0);
    file.extend(code);
    file
}

/// A running machine of the description written into `dir`.
struct Running {
    child: Machine,
    control: Client,
    serial_log: PathBuf,
    hv_log: PathBuf,
}

impl Running {
    fn start(dir: &Path, kernel: &Path, console: &Path) -> Self {
        let serial_log = dir.join("serial.log");
        let desc = serde_json::json!({
            "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
            "vcpus": 1, "memory_mib": 8192,
            "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": ""},
            "disks": [], "nics": [],
            "ports": [{"transport": "com1", "name": "console", "socket": console}],
            "serial_log": serial_log,
        });
        let machine = dir.join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
        let control_path = dir.join("control.sock");
        let hv_log = dir.join("hv.log");
        let log_file = std::fs::File::create(&hv_log).unwrap();
        let mut child = Machine(
            Command::new(hv_binary())
                .env(
                    "VMLAB_HV_LOG",
                    std::env::var("VMLAB_HV_LOG")
                        .unwrap_or_else(|_| "warn,vmlab_hv_vmm::apple=info".into()),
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
        Self {
            child,
            control,
            serial_log,
            hv_log,
        }
    }

    fn diagnostics(&self) -> String {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()),
            std::fs::read_to_string(&self.hv_log).unwrap_or_default()
        )
    }

    /// The serial log once it holds `line`. Panics when the machine ends
    /// first.
    fn wait_for(&mut self, line: &str) -> String {
        self.wait_for_any(&[line])
    }

    /// The serial log once it holds one of `lines`.
    fn wait_for_any(&mut self, lines: &[&str]) -> String {
        loop {
            let log = String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default())
                .into_owned();
            if lines.iter().any(|line| log.contains(line)) {
                return log;
            }
            if self.child.0.try_wait().unwrap().is_some() {
                panic!("the machine ended before {lines:?}\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn quit(mut self) {
        let outcome = self.control.call(Ctrl::Quit).expect("quit");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        let status = loop {
            if let Some(status) = self.child.0.try_wait().unwrap() {
                break status;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            status.success(),
            "quit must exit 0: {status}\n{}",
            self.diagnostics()
        );
    }
}

#[test]
fn the_boot_stage_hands_a_mach_o_its_boot_arguments_and_adt_and_the_serial_port_echoes() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-")
        .tempdir()
        .unwrap();
    let kernel = dir.path().join("stage.macho");
    std::fs::write(&kernel, stage_macho()).unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start(dir.path(), &kernel, &console);
    let log = machine.wait_for_any(&[OK, "apple boot stage: wrong\n"]);
    assert!(log.contains(OK), "{}", machine.diagnostics());
    // The client comes after the program printed: what reaches it is the
    // echo alone.
    let mut serial = UnixStream::connect(&console).unwrap();
    serial
        .write_all(b"echo through the Samsung UART\n")
        .unwrap();
    let mut echoed = Vec::new();
    let mut byte = [0u8; 1];
    while !echoed.ends_with(b"\n") {
        serial.read_exact(&mut byte).unwrap();
        echoed.push(byte[0]);
    }
    assert_eq!(echoed, b"echo through the Samsung UART\n");
    machine.quit();
}

fn input(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.exists())
}

/// The lines of m1n1's way to its proxy that this machine makes possible.
const M1N1_ON_THE_WAY: &[&str] = &[
    "m1n1 v1.9.9",
    "Copyright The Asahi Linux Contributors",
    "Running in EL1",
    "  Model: Macmini9,1",
    "  Target: J274",
    "  Chip-ID: 0x8103",
    "Devicetree compatible value: apple,j274",
    "No valid payload found",
];

/// The proof of row Z1: m1n1 v1.9.9 to its banner and its proxy, and P4
/// through the proxy. `just asahi-z1` in `hv/` builds m1n1 and sets
/// `VMLAB_HV_TEST_APPLE_M1N1` (the Mach-O) and
/// `VMLAB_HV_TEST_APPLE_PROXYCLIENT` (its client library), and
/// `VMLAB_HV_TEST_APPLE_P4` (the command that runs the P4 script, given the
/// library and the serial socket as its two last arguments).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 built from its pinned source (just asahi-z1)"
)]
fn m1n1_prints_its_banner_and_runs_its_proxy_which_reads_and_writes_memory() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1") else {
        eprintln!("skipping S1 apple m1n1: set VMLAB_HV_TEST_APPLE_M1N1 (just asahi-z1)");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start(dir.path(), &m1n1, &console);
    let log = machine.wait_for("Running proxy...");
    eprintln!(
        "m1n1 ran its proxy after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in M1N1_ON_THE_WAY {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    eprintln!("== m1n1 ==\n{log}");
    // The accesses that no device of the machine decoded, and each system
    // register that the CPU lacks (R1): the log of vmlab-hv at warn, and
    // the machine's own lines.
    eprintln!(
        "== vmlab-hv ==\n{}",
        std::fs::read_to_string(&machine.hv_log).unwrap_or_default()
    );
    match (
        input("VMLAB_HV_TEST_APPLE_PROXYCLIENT"),
        std::env::var("VMLAB_HV_TEST_APPLE_P4").ok(),
    ) {
        (Some(proxyclient), Some(p4)) => {
            let mut words = p4.split_whitespace();
            let program = words.next().expect("a P4 command");
            let output = Command::new(program)
                .args(words)
                .arg(&proxyclient)
                .arg(&console)
                .output()
                .expect("run the P4 script");
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            eprintln!("== P4 ==\n{text}");
            assert!(
                output.status.success() && text.contains("P4 passed"),
                "P4 failed\n{text}\n{}",
                machine.diagnostics()
            );
        }
        _ => eprintln!(
            "P4 skipped: set VMLAB_HV_TEST_APPLE_PROXYCLIENT and VMLAB_HV_TEST_APPLE_P4 \
             (just asahi-z1)"
        ),
    }
    machine.quit();
}
