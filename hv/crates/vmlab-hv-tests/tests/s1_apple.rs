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
//! Card Z2 adds two proofs of its row, each skipped with a printed reason
//! without its inputs (`just asahi-z2` in `hv/` builds them): m1n1 starts
//! the other CPUs through its proxy, wakes each with a fast IPI and takes a
//! timer FIQ (P4); and Linux, appended to m1n1 with its tree and an
//! initramfs (P7), reaches the shell of the initramfs at 1, 2 and 8 vCPUs,
//! its `/proc/interrupts` counts move for the IRQs, the FIQs and the IPIs
//! (P6), and a reboot through the watchdog comes back to the shell.
//!
//! Card Z3 adds the proof of its row at the seam, skipped with a printed
//! reason without the inputs of Z2 (`just asahi-z3` in `hv/` builds them):
//! with `cpu_model = "apple-m1"` at 8 vCPUs, m1n1 names both core types and
//! writes its per-core setup with no undefined register or instruction in
//! the log, and Linux prints the feature line of the model on every CPU.
//!
//! Card Z7 adds the proof of its row, skipped with a printed reason without
//! its inputs (`just asahi-z7` in `hv/` builds them): Linux, appended to a
//! development build of m1n1, mounts its root from a virtio-blk disk on
//! virtio-mmio beside the Apple devices, and busybox's udhcpc gets a lease
//! on virtio-net from the switch of the test, whose gateway then answers a
//! ping.
//!
//! Card Z5 adds three. One needs no inputs and runs in `just ci::check`: a
//! program of ours on `apple-m1` says that it starts at EL2 with E2H set,
//! counts bytes from the serial port, and the count comes back from a
//! snapshot on a qcow2 disk; a reset through the watchdog runs the boot
//! stage again at EL2. The two others are the proof of the row, skipped
//! with a printed reason without their inputs (`just asahi-z5` builds
//! them): Linux with 16K pages at EL2 on 8 vCPUs to its shell, with P6, a
//! snapshot under load and a watchdog reboot; and U-Boot as m1n1's payload
//! to its prompt.
//!
//! Card Z18 adds the proof of its row, skipped with a printed reason
//! without the inputs of Z1: on `apple-m1` m1n1 sets up GXF at boot, and
//! the P4 script makes guarded calls at GL2 and GL1 through the proxy.
//!
//! Card Z24 adds the proof of its row, skipped with a printed reason
//! without its input (`just asahi-z24` builds it): with the fork's tree
//! that keeps the DCP, m1n1 writes the display memory of the ADT into
//! `/reserved-memory` with `apple,firmware-compat`, and Linux finds
//! `disp0_dart` locked, binds `apple-dcp` and boots its RTKit.
//! Card Z25 adds the proof of its row on the same input (`just
//! asahi-z25`): the DCP serves IOMFB, Linux prints "DCP booted" and
//! `is_main_display: 0`, and `HDMI-A-1` is connected with the modes of
//! ours.
//! Card Z26 adds the proof of its row (`just asahi-z26` builds its input):
//! the DCP sets the mode 1280x720 that the command line asks for and shows
//! its swaps, the text console on `appledrm` holds the text written to it
//! in a screenshot, a snapshot restores the picture, and keys typed on the
//! USB keyboard of Z17 arrive.
//! Card Z27 adds the proof of its row on the input of Z26 (`just
//! asahi-z27`): DPMS off makes the display black and DPMS on brings the
//! console back, and an unbind and a bind of `apple-drm` restart the DCP's
//! RTKit and IOMFB, after which the console is in the picture again.
//! Card Z30 adds the proof of its row (`just asahi-z30` builds its input):
//! a Wayland compositor of ours with software rendering flips the primary
//! and the overlay plane with a CTM set, a screenshot of the desktop shows
//! both planes through the colour matrix of `A422`, and the DCP sends one
//! `D589` for each page flip that the compositor counts.
//!
//! Card Z8 adds the proof of its row, skipped with a printed reason
//! without its input (`just asahi-z8` builds it): Linux's RTKit library
//! boots the test coprocessor that a test tree names, through the ASC
//! mailbox, and brings it back from idle, shutdown, quiesce and a restart
//! of its CPU.
//!
//! Card Z14 adds the proof of its row, skipped with a printed reason
//! without its input (`just asahi-z14` builds it): with a LAN7800 as the
//! USB network adapter in the first type C port, Linux brings up the DWC3
//! hosts behind their DARTs, gets a lease from the DHCP server of the test
//! peer on the switch socket, and moves 100 MiB to the peer and 100 MiB
//! back over TCP, each with the same SHA-256 on both ends. Card #1555
//! adds the hot-plug to it: the control socket unplugs the adapter and
//! plugs it back, the port controller's interrupt reaches Linux through
//! the pin controller, the adapter and the type C partner leave and come
//! back, and the adapter gets a lease again.
//!
//! Card Z17 adds the proof of its row, skipped with a printed reason
//! without its input (`just asahi-z17` builds it): with the boot
//! framebuffer as the display and a USB keyboard and tablet in the first
//! type C port, the text console of Linux on m1n1's `simple-framebuffer`
//! shows the text written to it, read from a screenshot of the native
//! frame protocol with `tesseract`, and keys and pointer input sent over
//! the display socket, which the control socket names as its input,
//! arrive in the guest.
//!
//! Card Z11 adds the proofs of its row, skipped with a printed reason
//! without their inputs (`just asahi-z11` builds them): U-Boot finds the
//! ANS2's disk and lists its partition and its root; Linux mounts its root
//! from the disk, a file's checksum survives a reboot, and a snapshot taken
//! while the guest writes to the disk restores.
//!
//! Card Z12 adds the proof of its row, skipped with a printed reason
//! without its input (`just asahi-z12` builds it): Linux 7.3.7 drives the
//! SPMI controller, the PMIC and the SMC; its clock is the host's through
//! the SMC's RTC, a clock it sets survives a reboot in the PMIC, `reboot`
//! resets the machine through the SMC and `poweroff` ends it.
//!
//! Card #1774 (phase macos-m1, DQ3, DK1 to DK4) adds two. One needs no
//! inputs and runs in `just ci::check`: a program of ours writes the
//! DockChannel UART, polling its free space, and the bytes reach the
//! DockChannel's log and not the serial log. The other is in the proof of
//! Z1 above: m1n1's banner reaches the DockChannel's log, since our tree
//! names `/arm-io/dockchannel-uart`.
//!
//! No test has a time limit of its own: each waits for its line, or for the
//! machine to end.

use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
use vmlab_hv_tests::hv_binary;

#[path = "asahi/serial.rs"]
mod guest_serial;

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
    0x7100_1d3f, // cmp w9, #7                the root's properties (card Z2)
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
    macho_of(&code)
}

/// `code` in a Mach-O of one segment at `VA + 0x4000` and a thread command
/// whose pc is its first byte.
fn macho_of(code: &[u8]) -> Vec<u8> {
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

fn apple_log_filter() -> String {
    std::env::var("VMLAB_HV_LOG").unwrap_or_else(|_| {
        "warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=info".into()
    })
}

impl Running {
    fn start(dir: &Path, kernel: &Path, console: &Path) -> Self {
        Self::start_with(dir, kernel, console, 1)
    }

    fn start_with(dir: &Path, kernel: &Path, console: &Path, vcpus: u32) -> Self {
        let none = serde_json::json!([]);
        Self::start_with_devices(dir, kernel, console, vcpus, &none, &none, None)
    }

    /// A machine of the CPU model `cpu_model` (card Z3).
    fn start_with_model(
        dir: &Path,
        kernel: &Path,
        console: &Path,
        vcpus: u32,
        cpu_model: &str,
    ) -> Self {
        let none = serde_json::json!([]);
        Self::start_with_devices(dir, kernel, console, vcpus, &none, &none, Some(cpu_model))
    }

    /// A machine with the `disks` and the `nics` of a description (card
    /// Z7).
    fn start_with_devices(
        dir: &Path,
        kernel: &Path,
        console: &Path,
        vcpus: u32,
        disks: &serde_json::Value,
        nics: &serde_json::Value,
        cpu_model: Option<&str>,
    ) -> Self {
        let none = serde_json::json!({});
        Self::start_with_extra(dir, kernel, console, vcpus, disks, nics, cpu_model, &none)
    }

    /// A machine as [`Running::start_with_devices`] makes it, with the
    /// fields of `extra` added to its description (card Z17: the display
    /// and the USB input).
    #[allow(clippy::too_many_arguments)]
    fn start_with_extra(
        dir: &Path,
        kernel: &Path,
        console: &Path,
        vcpus: u32,
        disks: &serde_json::Value,
        nics: &serde_json::Value,
        cpu_model: Option<&str>,
        extra: &serde_json::Value,
    ) -> Self {
        Self::start_logged(
            dir, kernel, console, vcpus, disks, nics, cpu_model, extra, None,
        )
    }

    /// A machine as [`Running::start_with_extra`] makes it, whose log
    /// filter is `log` when it is given (card Z30: the DCP's swaps at
    /// debug), else `VMLAB_HV_LOG` or the default of the tests.
    #[allow(clippy::too_many_arguments)]
    fn start_logged(
        dir: &Path,
        kernel: &Path,
        console: &Path,
        vcpus: u32,
        disks: &serde_json::Value,
        nics: &serde_json::Value,
        cpu_model: Option<&str>,
        extra: &serde_json::Value,
        log: Option<&str>,
    ) -> Self {
        let serial_log = dir.join("serial.log");
        let mut desc = serde_json::json!({
            "name": "j274", "arch": "aarch64", "accel": "tcg", "machine": {"apple": "j274"},
            "vcpus": vcpus, "memory_mib": 8192,
            "boot": {"kind": "kernel", "kernel": kernel, "initrd": null, "cmdline": ""},
            "disks": disks, "nics": nics,
            "ports": [{"transport": "com1", "name": "console", "socket": console}],
            "serial_log": serial_log,
        });
        if let Some(cpu_model) = cpu_model {
            desc["cpu_model"] = cpu_model.into();
        }
        for (key, value) in extra.as_object().into_iter().flatten() {
            desc[key] = value.clone();
        }
        // Card YC2 of macos-m1: with `VMLAB_HV_TEST_APPLE_DCP_CALLBACKS=full`
        // every machine of these tests has the DCP lead with every callback
        // of [`DCP_FULL_LIST`], so that each boot of a Linux on the DCP runs
        // against the full list too.
        if desc.get("dcp_callbacks").is_none()
            && std::env::var("VMLAB_HV_TEST_APPLE_DCP_CALLBACKS").as_deref() == Ok("full")
        {
            desc["dcp_callbacks"] = serde_json::json!(DCP_FULL_LIST.as_slice());
        }
        let machine = dir.join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
        let control_path = dir.join("control.sock");
        let hv_log = dir.join("hv.log");
        let log_file = std::fs::File::create(&hv_log).unwrap();
        let mut child = Machine(
            Command::new(hv_binary())
                .env(
                    "VMLAB_HV_LOG",
                    log.map(str::to_owned).unwrap_or_else(apple_log_filter),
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

    /// The serial log once it holds `line` `count` times.
    fn wait_for_count(&mut self, line: &str, count: usize) -> String {
        loop {
            let log = self.serial();
            if log.matches(line).count() >= count {
                return log;
            }
            if log.contains("Kernel panic") {
                panic!("the guest kernel panicked\n{}", self.diagnostics());
            }
            if self.child.0.try_wait().unwrap().is_some() {
                panic!(
                    "the machine ended before {line:?} came {count} times\n{}",
                    self.diagnostics()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The CPU time that the process of the machine has used, in seconds
    /// (`/proc/<pid>/stat`, in ticks of 100 Hz).
    fn cpu_seconds(&self) -> f64 {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.child.0.id())).unwrap();
        let after = &stat[stat.rfind(')').unwrap() + 2..];
        let fields: Vec<&str> = after.split_whitespace().collect();
        let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
        ticks as f64 / 100.0
    }

    /// The instructions of each vCPU up to a pause, from the lines that
    /// the vCPUs log when they park (U8).
    fn instructions_at_pause(&mut self) -> Vec<u64> {
        let outcome = self.control.call(Ctrl::Pause).expect("pause");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        // Each vCPU logs as it parks, after the reply.
        std::thread::sleep(Duration::from_millis(500));
        let log = std::fs::read_to_string(&self.hv_log).unwrap_or_default();
        let counts: Vec<u64> = log
            .lines()
            .filter_map(|line| {
                let at = line.find("paused after ")? + "paused after ".len();
                line[at..].split_whitespace().next()?.parse().ok()
            })
            .collect();
        let outcome = self.control.call(Ctrl::Resume).expect("resume");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        counts
    }

    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    /// What the DockChannel UART sent (card #1774): its log beside the
    /// serial log.
    fn dockchannel(&self) -> String {
        let path = vmlab_hv_vmm::apple::dockchannel_log(&self.serial_log);
        String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
    }

    /// The serial log once it holds one of `lines`.
    fn wait_for_any(&mut self, lines: &[&str]) -> String {
        loop {
            let log = String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default())
                .into_owned();
            if lines.iter().any(|line| log.contains(line)) {
                return log;
            }
            if log.contains("Kernel panic") {
                panic!(
                    "the guest kernel panicked before {lines:?}\n{}",
                    self.diagnostics()
                );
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
        guest_serial::assert_no_call_traces(&self.serial());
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

/// Card #1774 (DQ3, DK1 and DK4): a program of ours sends a word through
/// the four-byte send register of the DockChannel UART, then a string byte
/// by byte, each after it polls the free space, as m1n1 does; then the
/// same on the Samsung port, which the test waits for.
const DOCKCHANNEL_PROGRAM: [u32; 20] = [
    0xd2a7_a241, // mov x1, #0x3d120000          the DockChannel's first range
    0xf290_0001, // movk x1, #0x8000
    0xf2c0_0041, // movk x1, #0x2, lsl #32
    0x9140_1025, // add x5, x1, #4, lsl #12      its data page
    0x1800_0203, // ldr w3, word
    0xb900_10a3, // str w3, [x5, #0x10]          send four bytes
    0x1000_01e2, // adr x2, msg
    0x3840_1443, // send: ldrb w3, [x2], #1
    0x3400_00a3, // cbz w3, done
    0xb940_14a4, // wait: ldr w4, [x5, #0x14]    the free space
    0x34ff_ffe4, // cbz w4, wait
    0xb900_04a3, // str w3, [x5, #4]             send one byte
    0x17ff_fffb, // b send
    0xd2a6_a401, // done: mov x1, #0x35200000    the Samsung port
    0xf2c0_0041, // movk x1, #0x2, lsl #32
    0x5280_0d43, // mov w3, #'j'
    0xb900_2023, // str w3, [x1, #0x20]          UTXH
    0x5280_0143, // mov w3, #10
    0xb900_2023, // str w3, [x1, #0x20]
    0x1400_0000, // b .
];

#[test]
fn a_program_writes_the_dockchannel_uart_and_its_bytes_reach_the_dockchannel_log() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-dockchannel-")
        .tempdir()
        .unwrap();
    let mut code: Vec<u8> = DOCKCHANNEL_PROGRAM
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    code.extend(b"dock");
    code.extend(b"channel: made-up bytes\n\0");
    let kernel = dir.path().join("stage.macho");
    std::fs::write(&kernel, macho_of(&code)).unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start(dir.path(), &kernel, &console);
    machine.wait_for("j\n");
    assert_eq!(
        machine.dockchannel(),
        "dockchannel: made-up bytes\n",
        "{}",
        machine.diagnostics()
    );
    assert!(
        !machine.serial().contains("dock"),
        "the serial log does not get the DockChannel's bytes"
    );
    machine.quit();
}

/// Wait for a byte on COM1, then send that many 4 KiB blocks followed by a
/// newline. A watchdog reset reports failure if TXBE stays clear for 4096
/// polls. The bound counts guest operations, independent of host speed.
const COM1_BURST: [u32; 26] = [
    0xd2a6_a401, // mov x1, #0x35200000
    0xf2c0_0041, // movk x1, #0x2, lsl #32
    0xb940_1024, // receive: ldr w4, [x1, #0x10]
    0x3607_ffe4, // tbz w4, #0, receive
    0xb940_2422, // ldr w2, [x1, #0x24]
    0x5314_4c42, // lsl w2, w2, #12
    0x1200_1443, // next: and w3, w2, #63
    0x1100_8063, // add w3, w3, #32
    0x5282_0005, // mov w5, #4096
    0xb940_1024, // ready: ldr w4, [x1, #0x10]
    0x3708_0084, // tbnz w4, #1, send
    0x7100_04a5, // subs w5, w5, #1
    0x54ff_ffa1, // b.ne ready
    0x1400_0007, // b stalled
    0xb900_2023, // send: str w3, [x1, #0x20]
    0x7100_0442, // subs w2, w2, #1
    0x54ff_fec1, // b.ne next
    0x5280_0143, // mov w3, #10
    0xb900_2023, // str w3, [x1, #0x20]
    0x1400_0000, // b .
    0xd2a7_a568, // stalled: mov x8, #0x3d2b0000
    0xf2c0_0048, // movk x8, #0x2, lsl #32
    0xb900_151f, // str wzr, [x8, #0x14]
    0x5280_0084, // mov w4, #4
    0xb900_1d04, // str w4, [x8, #0x1c]
    0x1400_0000, // b .
];

fn com1_burst(blocks: u8, expect_disconnect: bool) {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-com1-")
        .tempdir()
        .unwrap();
    let kernel = dir.path().join("stage.macho");
    let code: Vec<u8> = COM1_BURST
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    std::fs::write(&kernel, macho_of(&code)).unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_model(dir.path(), &kernel, &console, 1, "apple-m1");
    let mut client = UnixStream::connect(&console).unwrap();
    client.write_all(&[blocks]).unwrap();

    // Leave the client unread until the guest completes the entire burst.
    let logged = loop {
        let logged = std::fs::read(&machine.serial_log).unwrap();
        if logged.ends_with(b"\n") {
            break logged;
        }
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap();
        assert!(
            !hv.contains("the watchdog bit"),
            "the guest stalled at {} bytes\n{hv}",
            logged.len()
        );
        assert!(machine.child.0.try_wait().unwrap().is_none(), "{hv}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let count = usize::from(blocks) * 4096;
    let mut expected: Vec<u8> = (1..=count).rev().map(|n| 32 + (n % 64) as u8).collect();
    expected.push(b'\n');
    assert_eq!(logged.len(), expected.len());
    assert!(logged == expected, "the serial log lost or reordered bytes");

    let hv = std::fs::read_to_string(&machine.hv_log).unwrap();
    if expect_disconnect {
        let dropped = hv.lines().find_map(|line| {
            let record: serde_json::Value = serde_json::from_str(line).ok()?;
            let message = record.get("message")?.as_str()?;
            let (_, count) = message.split_once("disconnecting slow client, dropping ")?;
            count.strip_suffix(" bytes")?.parse::<usize>().ok()
        });
        assert!(
            dropped.is_some_and(|count| (64 * 1024 + 1..=expected.len()).contains(&count)),
            "{hv}"
        );
    } else {
        let mut output = vec![0; expected.len()];
        client.read_exact(&mut output).unwrap();
        assert_eq!(output, expected);
    }
    machine.quit();
}

#[test]
fn apple_com1_an_unread_client_cannot_stall_the_guest() {
    com1_burst(32, true);
}

#[test]
fn apple_com1_a_slow_client_gets_the_entire_4kib_burst() {
    com1_burst(1, false);
}

/// The program of card Z5 (assembled with clang `--target=aarch64-linux-gnu`
/// and read back with `llvm-objdump`): it turns the boot's watchdog off,
/// prints `apple z5: el=` with the level from `CurrentEL` and ` e2h=` with
/// bit 34 of HCR_EL2, then counts the bytes that arrive on the serial port
/// in a word of RAM and echoes each count as a digit. An `r` arms the
/// watchdog with a compare value of 0 and `RESET_EN`: the machine resets.
const Z5_PROGRAM: [u32; 46] = [
    0xd2a6_a401, // mov x1, #0x35200000          the serial port
    0xf2c0_0041, // movk x1, #0x2, lsl #32
    0xd2a7_a568, // mov x8, #0x3d2b0000          the watchdog
    0xf2c0_0048, // movk x8, #0x2, lsl #32
    0xb900_1d1f, // str wzr, [x8, #0x1c]         the boot's set off
    0x1000_05c9, // adr x9, count
    0xb900_013f, // str wzr, [x9]
    0xd538_4242, // mrs x2, CurrentEL
    0xd342_0c42, // ubfx x2, x2, #2, #2
    0xd53c_1103, // mrs x3, HCR_EL2
    0xd362_8863, // ubfx x3, x3, #34, #1         E2H
    0x1000_0464, // adr x4, banner
    0x3840_1485, // ldrb w5, [x4], #1
    0x3400_0065, // cbz w5, +3
    0x9400_001c, // bl putc
    0x17ff_fffd, // b -3
    0x1100_c045, // add w5, w2, #'0'
    0x9400_0019, // bl putc
    0x5000_03e4, // adr x4, e2h
    0x3840_1485, // ldrb w5, [x4], #1
    0x3400_0065, // cbz w5, +3
    0x9400_0015, // bl putc
    0x17ff_fffd, // b -3
    0x1100_c065, // add w5, w3, #'0'
    0x9400_0012, // bl putc
    0x5280_0145, // mov w5, #'\n'
    0x9400_0010, // bl putc
    0xb940_1024, // loop: ldr w4, [x1, #0x10]    UTRSTAT
    0x3607_ffe4, // tbz w4, #0, loop             until RXD
    0xb940_2424, // ldr w4, [x1, #0x24]          URXH
    0x7101_c89f, // cmp w4, #'r'
    0x5400_00e0, // b.eq bite
    0xb940_0126, // ldr w6, [x9]
    0x1100_04c6, // add w6, w6, #1
    0xb900_0126, // str w6, [x9]
    0x1100_c0c5, // add w5, w6, #'0'
    0x9400_0006, // bl putc
    0x17ff_fff6, // b loop
    0xb900_151f, // bite: str wzr, [x8, #0x14]   compare value 0
    0x5280_0084, // mov w4, #4
    0xb900_1d04, // str w4, [x8, #0x1c]          RESET_EN
    0x1400_0000, // b .
    0xb940_1027, // putc: ldr w7, [x1, #0x10]
    0x360f_ffe7, // tbz w7, #1, putc             until TXBE
    0xb900_2025, // str w5, [x1, #0x20]          UTXH
    0xd65f_03c0, // ret
];

/// The program of card Z5 with its strings and its count, in a Mach-O.
fn z5_macho() -> Vec<u8> {
    let mut code: Vec<u8> = Z5_PROGRAM.iter().flat_map(|w| w.to_le_bytes()).collect();
    code.extend(b"apple z5: el=\0 e2h=\0");
    code.extend([0u8; 4]);
    assert_eq!(code.len(), 0xd0, "the count at 0xcc");
    macho_of(&code)
}

/// The proof of the snapshots and the reset of row Z5 at the seam, with no
/// host assets, in `just ci::check`: the machine with `cpu_model =
/// "apple-m1"` at 2 vCPUs and a qcow2 disk on virtio-mmio that carries the
/// state (`vmstate`). The program of Z5 starts at EL2 with E2H set and
/// says so. Online: three bytes, a `snapshot_save`, two more bytes, a
/// `snapshot_load`, three bytes: the count goes on from the save, so the
/// CPU at EL2, RAM, the serial port and the machine's other devices came
/// back. Then an `r` resets the machine through the watchdog: the boot
/// stage runs again, the program prints its banner at EL2 again and counts
/// from 1.
#[test]
fn apple_m1_starts_at_el2_restores_a_snapshot_and_resets_through_the_watchdog() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z5-")
        .tempdir()
        .unwrap();
    let kernel = dir.path().join("z5.macho");
    std::fs::write(&kernel, z5_macho()).unwrap();
    let disk = dir.path().join("state.qcow2");
    vmlab_disk::ops::create_qcow2(&disk, 16 << 20, None, None).unwrap();
    let disks = serde_json::json!([
        {"id": "state", "path": disk, "format": "qcow2", "read_only": false, "vmstate": true}
    ]);
    let none = serde_json::json!([]);
    const BANNER: &str = "apple z5: el=2 e2h=1\n";
    let ok = |outcome: Outcome| assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_devices(
        dir.path(),
        &kernel,
        &console,
        2,
        &disks,
        &none,
        Some("apple-m1"),
    );
    machine.wait_for(BANNER);
    let mut serial = console_client(&console);
    // One byte, and the count that it brings back.
    fn send(machine: &mut Running, serial: &mut UnixStream, expected: &str) {
        let before = machine.serial();
        serial.write_all(b"x").unwrap();
        machine.wait_for(&format!("{before}{expected}"));
    }
    for count in ["1", "2", "3"] {
        send(&mut machine, &mut serial, count);
    }
    ok(machine
        .control
        .call(Ctrl::SnapshotSave {
            name: "online".into(),
        })
        .expect("snapshot_save"));
    for count in ["4", "5"] {
        send(&mut machine, &mut serial, count);
    }
    ok(machine
        .control
        .call(Ctrl::SnapshotLoad {
            name: "online".into(),
        })
        .expect("snapshot_load"));
    for count in ["4", "5", "6"] {
        send(&mut machine, &mut serial, count);
    }
    let log = machine.serial();
    assert!(
        log.ends_with(&format!("{BANNER}12345456")),
        "{}",
        machine.diagnostics()
    );
    // The reset: the boot stage runs again and the program counts from 1.
    serial.write_all(b"r").unwrap();
    let log = machine.wait_for_count(BANNER, 2);
    assert!(log.ends_with(BANNER), "{}", machine.diagnostics());
    send(&mut machine, &mut serial, "1");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(hv.contains("the watchdog bit"), "{hv}");
    machine.quit();
}

#[test]
fn apple_m1_resumes_a_snapshot_from_before_the_pcie_host() {
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-pre-pcie-")
        .tempdir()
        .unwrap();
    let kernel = dir.path().join("z5.macho");
    std::fs::write(&kernel, z5_macho()).unwrap();
    let disk = dir.path().join("state.qcow2");
    vmlab_disk::ops::create_qcow2(&disk, 16 << 20, None, None).unwrap();
    let disks = serde_json::json!([
        {"id": "state", "path": disk, "format": "qcow2", "read_only": false, "vmstate": true}
    ]);
    let console = dir.path().join("console.sock");
    let start = || {
        Running::start_with_devices(
            dir.path(),
            &kernel,
            &console,
            2,
            &disks,
            &serde_json::json!([]),
            Some("apple-m1"),
        )
    };
    let mut machine = start();
    machine.wait_for("apple z5: el=2 e2h=1\n");
    let mut uart = console_client(&console);
    uart.write_all(b"xx").unwrap();
    machine.wait_for("e2h=1\n12");
    let outcome = machine
        .control
        .call(Ctrl::SnapshotSave {
            name: "modern".into(),
        })
        .unwrap();
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    machine.quit();

    let omissions = write_pre_pcie_snapshot(&disk);
    for name in ["serial.log", "control.sock", "console.sock"] {
        match std::fs::remove_file(dir.path().join(name)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => panic!("remove {name}: {err}"),
        }
    }
    let mut machine = start();
    machine.wait_for("apple z5: el=2 e2h=1\n");
    let mut uart = console_client(&console);
    let outcome = machine
        .control
        .call(Ctrl::SetLogFilter {
            filter: "info".into(),
        })
        .unwrap();
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let outcome = machine
        .control
        .call(Ctrl::SnapshotLoad {
            name: "pre-pcie".into(),
        })
        .unwrap();
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    uart.write_all(b"xx").unwrap();
    machine.wait_for("e2h=1\n34");
    let log = std::fs::read_to_string(&machine.hv_log).unwrap();
    for id in omissions {
        assert!(log.contains(&format!("snapshot lacks section {id}; resetting device")));
    }
    machine.quit();
}

/// Write the same guest state with the section list that J274 used before
/// #1484. Keep the RAM stream and all other sections intact.
fn write_pre_pcie_snapshot(disk: &Path) -> [&'static str; 5] {
    use vmlab_hv_vmm::snapshot::format::{decode_header, encode_header_sections, read_section};

    let omissions = [
        "apple/regs@68c000000",
        "apple/dart-apcie0",
        "apple/dart-apcie1",
        "apple/dart-apcie2",
        "apple/pcie",
    ];
    let mut image = vmlab_disk::open(disk, vmlab_disk::Format::Qcow2, false).unwrap();
    let modern = image.snapshot_apply("modern").unwrap();
    let mut bytes = vec![0; modern.vm_state_size.try_into().unwrap()];
    image.read_vmstate(0, &mut bytes).unwrap();
    let (header, mut reader) = decode_header(&bytes).unwrap();
    let mut sections: Vec<_> = (0..header.section_count)
        .map(|_| read_section(&mut reader).unwrap())
        .collect();
    for id in omissions {
        let index = sections.iter().position(|(key, _)| key == id).unwrap();
        sections.remove(index);
    }
    let mut legacy = encode_header_sections(
        header.run_state,
        &header.hv_version,
        &header.digest,
        &sections,
    );
    legacy.extend_from_slice(reader.remaining());
    image.write_vmstate(0, &legacy).unwrap();
    image
        .snapshot_create("pre-pcie", legacy.len().try_into().unwrap(), 0)
        .unwrap();
    omissions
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
    // Card #1774 (DQ3, DK4): our tree names `/arm-io/dockchannel-uart`,
    // and m1n1 writes its console there too: its banner reaches the
    // DockChannel's log.
    let dockchannel = machine.dockchannel();
    eprintln!("== DockChannel ==\n{dockchannel}");
    assert!(
        dockchannel.contains("m1n1 v1.9.9"),
        "the DockChannel lacks m1n1's banner\n{}",
        machine.diagnostics()
    );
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

/// Phase macos-m1 MC6p (card #2813): m1n1 v1.9.9 with our role patch
/// (`hv/scripts/m1n1-usb-role`, `VMLAB_SCREEN=1 VMLAB_USB_ROLE=1`) on a
/// machine whose second type C port has a USB host on its cable
/// (`apple_typec_host`). m1n1 sends the port controller `SSPS` and then
/// `SWUF`, the port becomes the data device, m1n1 starts its USB gadget
/// there, and the host of the model enumerates the proxy's device.
/// `hv/scripts/m1n1-usb-role/build.sh` builds the Mach-O that
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_ROLE` names. The host is a fake inside
/// vmlab-hv: no USB device of the test machine is opened.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the role build of m1n1 (hv/scripts/m1n1-usb-role/build.sh)"
)]
fn m1n1_with_the_role_patch_asks_for_the_device_role_and_a_host_enumerates_its_proxy() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_ROLE") else {
        eprintln!(
            "skipping S1 apple m1n1 role: set VMLAB_HV_TEST_APPLE_M1N1_USB_ROLE \
             (hv/scripts/m1n1-usb-role/build.sh)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-role-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let mut machine = Running::start_logged(
        dir.path(),
        &m1n1,
        &console,
        1,
        &none,
        &none,
        None,
        &serde_json::json!({"apple_typec_host": 1}),
        Some(
            "warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::cd321x=info,\
             vmlab_hv_devices::usb::dwc3=info",
        ),
    );
    let log = machine.wait_for("Running proxy...");
    eprintln!("== m1n1 ==\n{log}");
    // What m1n1 printed as it asked, and the lines of its page for the
    // port with the host: the status and the data status of the model
    // before and after the swap (`cd321x.rs`: a plug as the data host,
    // then the data device with a USB 2.0 connection).
    for line in [
        "vmlab: hpm1 SWUF res 0",
        "vmlab: usb1 PHY again, 0",
        "USB1: initialized",
        "vmlab MC6p role page, chip 8103",
        "hpm1 role  : wait 00 st 0010006d ds 00000011 cmd SWUF res 0 st 0010002d ds 00000091 phy 0",
        "end of page",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    // The host of the model, which m1n1 serves from its proxy loop.
    let enumerated = "apple/usb1: the host enumerated a USB 2.0 device 1209:316d at address 1, \
                      configuration 1 with 4 interfaces";
    let deadline = Instant::now() + Duration::from_secs(120);
    let hv = loop {
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        if hv.contains(enumerated) {
            break hv;
        }
        assert!(
            Instant::now() < deadline && !hv.contains("the host gave the device up"),
            "the host did not enumerate the proxy\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("== vmlab-hv ==\n{hv}");
    // The order on the port controller, and the link after it.
    let at = |line: &str| {
        hv.find(line)
            .unwrap_or_else(|| panic!("the log of vmlab-hv lacks {line:?}\n{hv}"))
    };
    let ssps = at("apple/hpm1: the command SSPS");
    let swuf = at("apple/hpm1: the command SWUF");
    let role = at("apple/hpm1: SWUF, the port is the data device");
    let link = at("apple/usb1: a host is on the USB 2.0 wires, it resets the bus");
    assert!(
        ssps < swuf && swuf < role && role < link && link < at(enumerated),
        "the order of the commands\n{hv}"
    );
    assert_eq!(
        hv.matches("apple/hpm1: the command ").count(),
        2,
        "two commands to the port controller with the host\n{hv}"
    );
    machine.quit();
}

/// Phase macos-m1 MC6q (card #2840): m1n1 v1.9.9 with the path patch
/// (`hv/scripts/m1n1-usb-path`, `VMLAB_SCREEN=1 VMLAB_USB_ROLE=1
/// VMLAB_USB_PATH=1`) on a machine whose second type C port has a USB host
/// on its cable and whose USB 2.0 wires there need the PHY powered on as
/// Linux's driver leaves it (`apple_usb2_phy_gate`). m1n1's own bring-up
/// (A0) gets no host, the Linux order (A1) does, the page says so, and the
/// host enumerates the proxy that m1n1 then starts on that state.
/// `hv/scripts/m1n1-usb-path/build.sh` builds the Mach-O that
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_PATH` names. The host is a fake inside
/// vmlab-hv: no USB device of the test machine is opened.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the path build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_path_patch_finds_the_phy_bring_up_that_a_host_answers() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_PATH") else {
        eprintln!(
            "skipping S1 apple m1n1 path: set VMLAB_HV_TEST_APPLE_M1N1_USB_PATH \
             (hv/scripts/m1n1-usb-path/build.sh)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-path-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let mut machine = Running::start_logged(
        dir.path(),
        &m1n1,
        &console,
        1,
        &none,
        &none,
        None,
        &serde_json::json!({"apple_typec_host": 1, "apple_usb2_phy_gate": true}),
        Some(
            "warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::cd321x=info,\
             vmlab_hv_devices::apple::atcphy=info,vmlab_hv_devices::usb::dwc3=info",
        ),
    );
    let log = machine.wait_for("Running proxy...");
    eprintln!("== m1n1 ==\n{log}");
    // What m1n1 printed as it tried, and the lines of its page for the port
    // with the host. Port 0 has no host and so no attempt.
    for line in [
        "vmlab: hpm1 SWUF res 0",
        "vmlab: usb0 has no USB 2.0 device connection, no attempt",
        "vmlab: usb1 A0 m1n1: no host, 0 events",
        "vmlab: usb1 A1 linux: host,",
        "USB1: initialized",
        "vmlab MC6q path page, chip 8103",
        "usb1 path  : ds 00000091 host at A1 linux",
        "end of page",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let attempt = |name: &str| {
        log.lines()
            .find(|l| l.starts_with(name))
            .unwrap_or_else(|| panic!("the page lacks {name:?}\n{log}"))
            .to_string()
    };
    assert!(attempt("usb1 A0 m1n1  :").ends_with(" none"), "{log}");
    assert!(attempt("usb1 A1 linux :").ends_with(" HOST"), "{log}");
    assert!(
        !log.contains("usb1 A2 "),
        "no attempt after the one a host answers\n{log}"
    );
    // The host of the model, which m1n1 serves from its proxy loop.
    let enumerated = "apple/usb1: the host enumerated a USB 2.0 device 1209:316d at address 1, \
                      configuration 1 with 4 interfaces";
    let deadline = Instant::now() + Duration::from_secs(120);
    let hv = loop {
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        if hv.contains(enumerated) {
            break hv;
        }
        assert!(
            Instant::now() < deadline && !hv.contains("the host gave the device up"),
            "the host did not enumerate the proxy\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("== vmlab-hv ==\n{hv}");
    let at = |line: &str| {
        hv.find(line)
            .unwrap_or_else(|| panic!("the log of vmlab-hv lacks {line:?}\n{hv}"))
    };
    let gated = at("apple: the USB 2.0 wires of type C port 1 are gated on its PHY");
    let powered = at("apple/regs@502a90000: the USB 2.0 PHY is powered on for the device role");
    let link = at("apple/usb1: a host is on the USB 2.0 wires, it resets the bus");
    assert!(
        gated < powered && powered < link && link < at(enumerated),
        "the order of the PHY and the link\n{hv}"
    );
    machine.quit();
}

/// Phase macos-m1 MC6q (card #2840): the setup without visits. A stage 1
/// m1n1 with `CHAINLOADING=1` and `chainload=<uuid>;m1n1/boot.bin` loads
/// the path build of the test above from a FAT32 partition of the
/// machine's NVMe disk and runs it, as the J293 would after the one-time
/// steps of `M1N1-SETUP.md`, MC6q. `hv/scripts/m1n1-usb-path/
/// chain-model.sh` writes the directory that
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_CHAIN` names: `stage1.macho` and
/// `disk.img`, with a partition UUID of ours.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the chain of m1n1 (hv/scripts/m1n1-usb-path/chain-model.sh)"
)]
fn m1n1_stage_1_loads_the_path_build_from_a_fat_partition_of_the_disk() {
    let Some(chain) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_CHAIN") else {
        eprintln!(
            "skipping S1 apple m1n1 chain: set VMLAB_HV_TEST_APPLE_M1N1_USB_CHAIN \
             (hv/scripts/m1n1-usb-path/chain-model.sh)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-chain-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let disk = dir.path().join("disk.img");
    std::fs::copy(chain.join("disk.img"), &disk).unwrap();
    let disks = serde_json::json!([
        {"id": "vmlab-ans", "path": disk, "format": "raw", "read_only": false,
         "vmstate": false, "bus": "apple_nvme"}
    ]);
    let none = serde_json::json!([]);
    let mut machine = Running::start_logged(
        dir.path(),
        &chain.join("stage1.macho"),
        &console,
        1,
        &disks,
        &none,
        None,
        &serde_json::json!({"apple_typec_host": 1, "apple_usb2_phy_gate": true}),
        Some("warn,vmlab_hv_devices::usb::dwc3=info"),
    );
    let log = machine.wait_for("Running proxy...");
    eprintln!("== m1n1 ==\n{log}");
    let at = |line: &str| {
        log.find(line)
            .unwrap_or_else(|| panic!("the log lacks {line:?}\n{}", machine.diagnostics()))
    };
    // The stage 1 reads the file and hands over; the stage 2 runs the page.
    let found = at("Chainloading 0b284000-2840-4284-8284-000000002840;m1n1/boot.bin");
    let read = at("File read successfully");
    let page = at("vmlab MC6q path page, chip 8103");
    let host = at("usb1 path  : ds 00000091 host at A1 linux");
    assert!(found < read && read < page && page < host, "{log}");
    let enumerated = "apple/usb1: the host enumerated a USB 2.0 device 1209:316d at address 1, \
                      configuration 1 with 4 interfaces";
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        if hv.contains(enumerated) {
            break;
        }
        assert!(
            Instant::now() < deadline && !hv.contains("the host gave the device up"),
            "the host did not enumerate the proxy of the stage 2\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    machine.quit();
}

/// Phase macos-m1 MC6s (card #2857): the replug build of m1n1
/// (`hv/scripts/m1n1-usb-path/build.sh <dir> replug`, the path build with
/// `vmlab-usb-replug.patch` and `VMLAB_REBOOT_S=90`) on a machine whose
/// port with the host passes an eUSB2 repeater that the connection made at
/// power-on left out of step (`apple_usb2_repeater_gate`), as well as the
/// PHY gate of MC6q. A0 gets no host; A5 holds the DWC3, turns the PHY
/// off, sends the port controller `Gaid`, waits for it to drop the
/// connection and bring it back, powers the PHY on, and the host answers
/// and enumerates the proxy. A host found, the build does not restart.
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_REPLUG` names the build's Mach-O. The host
/// is a fake inside vmlab-hv.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the replug build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_replug_patch_resets_the_port_controller_and_the_host_answers() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_REPLUG") else {
        eprintln!(
            "skipping S1 apple m1n1 replug: set VMLAB_HV_TEST_APPLE_M1N1_USB_REPLUG \
             (hv/scripts/m1n1-usb-path/build.sh <dir> replug)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-replug-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let mut machine = Running::start_logged(
        dir.path(),
        &m1n1,
        &console,
        1,
        &none,
        &none,
        None,
        &serde_json::json!({
            "apple_typec_host": 1,
            "apple_usb2_phy_gate": true,
            "apple_usb2_repeater_gate": true
        }),
        Some(
            "warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::cd321x=info,\
             vmlab_hv_devices::apple::atcphy=info,vmlab_hv_devices::usb::dwc3=info",
        ),
    );
    let log = machine.wait_for("Running proxy...");
    eprintln!("== m1n1 ==\n{log}");
    for line in [
        "vmlab: hpm1 SWUF res 0",
        "vmlab: usb1 A0 m1n1: no host, 0 events",
        "vmlab: usb1 A5 replug: host,",
        "USB1: initialized",
        "vmlab MC6s replug page, chip 8103",
        "usb1 path  : ds 00000091 host at A5 replug",
        "usb1 A5 hpm   : gaid 0 drop 0 ms back ",
        " ds 00000091 ssps 0",
        "end of page",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let attempt = |name: &str| {
        log.lines()
            .find(|l| l.starts_with(name))
            .unwrap_or_else(|| panic!("the page lacks {name:?}\n{log}"))
            .to_string()
    };
    assert!(attempt("usb1 A0 m1n1  :").ends_with(" run 1 none"), "{log}");
    assert!(attempt("usb1 A5 replug:").ends_with(" HOST"), "{log}");
    for skipped in ["usb1 A1 ", "usb1 A2 ", "usb1 A3 ", "usb1 A4 "] {
        assert!(
            !log.contains(skipped),
            "the replug build runs A0 and A5\n{log}"
        );
    }
    assert!(
        !log.contains("restart in"),
        "a host was found: no restart\n{log}"
    );
    let enumerated = "apple/usb1: the host enumerated a USB 2.0 device 1209:316d at address 1, \
                      configuration 1 with 4 interfaces";
    let deadline = Instant::now() + Duration::from_secs(120);
    let hv = loop {
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        if hv.contains(enumerated) {
            break hv;
        }
        assert!(
            Instant::now() < deadline && !hv.contains("the host gave the device up"),
            "the host did not enumerate the proxy\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("== vmlab-hv ==\n{hv}");
    let at = |line: &str| {
        hv.find(line)
            .unwrap_or_else(|| panic!("the log of vmlab-hv lacks {line:?}\n{hv}"))
    };
    let gated = at("apple: the USB 2.0 wires of type C port 1 pass its eUSB2 repeater");
    let gaid = at("apple/hpm1: Gaid, the controller boots again");
    let back = at(
        "apple/hpm1: up again after Gaid, the connection is back; the repeater is in \
         step with the PHY",
    );
    let link = at("apple/usb1: a host is on the USB 2.0 wires, it resets the bus");
    assert!(
        gated < gaid && gaid < back && back < link && link < at(enumerated),
        "the order of the reset, the repeater and the link\n{hv}"
    );
    assert!(
        !hv.contains("the watchdog bit"),
        "no restart with a host\n{hv}"
    );
    machine.quit();
}

/// Phase macos-m1 MC6s (card #2857): the same replug build with no host on
/// any cable. No attempt runs, the last line of the page says `restart in
/// 90 s`, and 90 s later m1n1 restarts the machine through the watchdog,
/// which is how the J293 goes back to its startup disk with no hand at it
/// (M1N1-SETUP.md, MC6s).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the replug build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_replug_patch_restarts_the_machine_when_no_host_comes() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_REPLUG") else {
        eprintln!(
            "skipping S1 apple m1n1 replug restart: set VMLAB_HV_TEST_APPLE_M1N1_USB_REPLUG \
             (hv/scripts/m1n1-usb-path/build.sh <dir> replug)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-restart-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let mut machine = Running::start_logged(
        dir.path(),
        &m1n1,
        &console,
        1,
        &none,
        &none,
        None,
        &serde_json::json!({}),
        Some("warn,vmlab_hv_vmm::apple=info"),
    );
    let started = Instant::now();
    let log = machine.wait_for("vmlab: no host in any attempt, restart in 90 s");
    let page = Instant::now();
    for line in [
        "vmlab MC6s replug page, chip 8103",
        "usb1 path  : ds 00000011 no USB 2.0 device connection, no attempt",
        "restart in 90 s: no host in any attempt. A host that comes first calls it off.",
        "end of page",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let log = machine.wait_for("vmlab: restart now");
    let waited = page.elapsed();
    assert!(
        waited >= Duration::from_secs(85),
        "the restart came after {waited:?}, not 90 s\n{log}"
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        if hv.contains("apple: the watchdog bit: the machine resets") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no restart by the watchdog\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!(
        "the page after {:?}, the restart {waited:?} after it",
        page - started
    );
    machine.quit();
}

/// Phase macos-m1 MC6t (card #2861): the record build of m1n1
/// (`hv/scripts/m1n1-usb-path/build.sh <dir> record`, the replug build with
/// `vmlab-record.patch`) made for the model with
/// `M1N1_RECORD_LBAS=64,66,67 M1N1_RECORD_TAG=2861000000002861`: the three
/// blocks of the record file, with a gap as the FAT driver of macOS left
/// one on the J293, and a tag of ours. Both are values of this test, not
/// of the Mac. `VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD` names its Mach-O.
const RECORD_LBAS: [u64; 3] = [64, 66, 67];
const RECORD_TAG: &str = "2861000000002861";
/// The block size of the machine's NVMe namespace, as the M1's own.
const RECORD_BLOCK: usize = 4096;

/// The header that macOS writes at the start of each block of the record
/// file and that m1n1 checks before it writes (`vmlab_record.c`): 32 bytes.
fn record_header(n: usize) -> Vec<u8> {
    let mut h = format!("VMLABREC {RECORD_TAG} {n:02}").into_bytes();
    h.resize(31, b' ');
    h.push(b'\n');
    h
}

/// A raw disk of 128 blocks, filled with a pattern, with the record file's
/// headers in the blocks of `with_headers`.
fn record_disk(path: &Path, with_headers: &[u64]) -> Vec<u8> {
    let mut disk: Vec<u8> = (0..128 * RECORD_BLOCK).map(|i| (i % 251) as u8).collect();
    for (n, &lba) in RECORD_LBAS.iter().enumerate() {
        if !with_headers.contains(&lba) {
            continue;
        }
        let at = lba as usize * RECORD_BLOCK;
        disk[at..at + RECORD_BLOCK].fill(0);
        disk[at..at + 32].copy_from_slice(&record_header(n));
    }
    std::fs::write(path, &disk).unwrap();
    disk
}

/// The text of the record as macOS reads it: the three blocks with their
/// headers taken off and the zeros after the end.
fn record_text(disk: &[u8]) -> String {
    let mut text = Vec::new();
    for (n, &lba) in RECORD_LBAS.iter().enumerate() {
        let at = lba as usize * RECORD_BLOCK;
        let block = &disk[at..at + RECORD_BLOCK];
        assert_eq!(
            &block[..32],
            &record_header(n)[..],
            "block {n} lost its header"
        );
        text.extend(block[32..].iter().copied().filter(|&b| b != 0));
    }
    String::from_utf8_lossy(&text).into_owned()
}

fn record_machine(
    dir: &Path,
    m1n1: &Path,
    disk: &Path,
    description: &serde_json::Value,
) -> Running {
    let disks = serde_json::json!([
        {"id": "vmlab-ans", "path": disk, "format": "raw", "read_only": false,
         "vmstate": false, "bus": "apple_nvme"}
    ]);
    let none = serde_json::json!([]);
    Running::start_logged(
        dir,
        m1n1,
        &dir.join("console.sock"),
        1,
        &disks,
        &none,
        None,
        description,
        Some(
            "warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::cd321x=info,\
             vmlab_hv_devices::usb::dwc3=info",
        ),
    )
}

/// With no host the record build writes the page into the three blocks of
/// the record file when the wait begins and again before the restart, and
/// touches no other block of the disk.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the record build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_record_patch_writes_the_page_into_the_record_file_and_restarts() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD") else {
        eprintln!(
            "skipping S1 apple m1n1 record: set VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD \
             (hv/scripts/m1n1-usb-path/build.sh <dir> record)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-record-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    let before = record_disk(&disk, &RECORD_LBAS);
    let mut machine = record_machine(dir.path(), &m1n1, &disk, &serde_json::json!({}));
    let log = machine.wait_for("vmlab: record page: 0");
    assert!(
        log.contains("vmlab: no host in any attempt, restart in 90 s"),
        "{log}"
    );
    let page = record_text(&std::fs::read(&disk).unwrap());
    for line in [
        "vmlab MC6s replug page, chip 8103",
        "restart in 90 s: no host in any attempt.",
        "end of page",
        "vmlab: record page, 3 blocks",
    ] {
        assert!(page.contains(line), "the record lacks {line:?}\n{page}");
    }
    let log = machine.wait_for("vmlab: record restart: 0");
    assert!(log.contains("vmlab: restart now"), "{log}");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        if hv.contains("apple: the watchdog bit: the machine resets") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no restart by the watchdog\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    machine.quit();
    let after = std::fs::read(&disk).unwrap();
    let text = record_text(&after);
    assert!(text.contains("vmlab: record restart, 3 blocks"), "{text}");
    for lba in 0..(before.len() / RECORD_BLOCK) as u64 {
        if RECORD_LBAS.contains(&lba) {
            continue;
        }
        let at = lba as usize * RECORD_BLOCK;
        assert!(
            before[at..at + RECORD_BLOCK] == after[at..at + RECORD_BLOCK],
            "block {lba} outside the record file changed"
        );
    }
}

/// A block of the file without its header (a wrong block number) makes the
/// record build write nothing at all; the page and the restart go on.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the record build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_record_patch_writes_nothing_when_a_block_lacks_its_header() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD") else {
        eprintln!("skipping S1 apple m1n1 record header: set VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-record-header-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    // The first two blocks hold their headers, the third does not.
    let before = record_disk(&disk, &RECORD_LBAS[..2]);
    let mut machine = record_machine(dir.path(), &m1n1, &disk, &serde_json::json!({}));
    let log = machine.wait_for("vmlab: record page: -2");
    assert!(
        log.contains("vmlab: record: block 2 has no header, nothing written"),
        "{log}"
    );
    assert!(log.contains("end of page"), "{log}");
    machine.quit();
    assert!(
        std::fs::read(&disk).unwrap() == before,
        "the disk changed although a header was missing"
    );
}

/// With the repeater gate of MC6s the host answers at A5. The record build
/// serves the enumeration for 20 s, says that the host gave an address
/// (`USB WORKS`), writes the record and restarts as well.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the record build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_record_patch_records_the_enumeration_of_a_host_and_restarts() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD") else {
        eprintln!("skipping S1 apple m1n1 record host: set VMLAB_HV_TEST_APPLE_M1N1_USB_RECORD");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-record-host-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    record_disk(&disk, &RECORD_LBAS);
    let mut machine = record_machine(
        dir.path(),
        &m1n1,
        &disk,
        &serde_json::json!({
            "apple_typec_host": 1,
            "apple_usb2_phy_gate": true,
            "apple_usb2_repeater_gate": true
        }),
    );
    let log = machine.wait_for("vmlab: record host: 0");
    for line in [
        "usb1 path  : ds 00000091 host at A5 replug",
        "vmlab: usb1: a host, its enumeration watched 20 s, then a restart",
        "vmlab: usb1 enum: address 1 from ",
        "vmlab: USB WORKS on usb1: the host gave the device an address",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    assert!(!log.contains("restart in 90 s"), "{log}");
    let log = machine.wait_for("vmlab: restart now");
    let text = record_text(&std::fs::read(&disk).unwrap());
    assert!(
        text.contains("vmlab: USB WORKS on usb1"),
        "the record lacks the result\n{text}"
    );
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(
        hv.contains("apple/usb1: the host enumerated a USB 2.0 device 1209:316d at address 1"),
        "{hv}\n{log}"
    );
    machine.quit();
}

/// Phase macos-m1 MC6t (card #2861): the cold build of m1n1
/// (`hv/scripts/m1n1-usb-path/build.sh <dir> cold`, the record build with
/// `vmlab-usb-cold.patch`, made with the record blocks and tag of the tests
/// above). A0 gets no host; A6 sends the port controller the cold reset
/// `GAID` with the PHY off, which the model takes as it takes `Gaid` (mark
/// D), and the host answers, enumerates the proxy, and the record holds the
/// page and the result. `VMLAB_HV_TEST_APPLE_M1N1_USB_COLD` names its
/// Mach-O.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the cold build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_cold_patch_sends_gaid_in_capitals_and_the_host_answers() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_COLD") else {
        eprintln!(
            "skipping S1 apple m1n1 cold: set VMLAB_HV_TEST_APPLE_M1N1_USB_COLD \
             (hv/scripts/m1n1-usb-path/build.sh <dir> cold)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-cold-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    record_disk(&disk, &RECORD_LBAS);
    let mut machine = record_machine(
        dir.path(),
        &m1n1,
        &disk,
        &serde_json::json!({
            "apple_typec_host": 1,
            "apple_usb2_phy_gate": true,
            "apple_usb2_repeater_gate": true
        }),
    );
    let log = machine.wait_for("vmlab: record host: 0");
    for line in [
        "vmlab MC6t cold page, chip 8103",
        "usb1 path  : ds 00000091 host at A6 cold",
        "usb1 A6 hpm   : gaid 0 drop 0 ms back ",
        "vmlab: USB WORKS on usb1: the host gave the device an address",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    for skipped in ["usb1 A1 ", "usb1 A5 "] {
        assert!(
            !log.contains(skipped),
            "the cold build runs A0 and A6\n{log}"
        );
    }
    machine.wait_for("vmlab: restart now");
    let text = record_text(&std::fs::read(&disk).unwrap());
    assert!(text.contains("host at A6 cold"), "{text}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(
        hv.contains("apple/hpm1: GAID, the controller boots again"),
        "{hv}"
    );
    machine.quit();
}

/// Phase macos-m1 MC6t (card #2861): the kis build of m1n1
/// (`hv/scripts/m1n1-usb-path/build.sh <dir> kis`, the cold build with
/// `vmlab-usb-kis.patch`, made with the record blocks and tag of the tests
/// above). The model's port controller has no debug USB: it refuses `LOCK`
/// as a command it lacks, so A7 sends nothing more of it, goes on with the
/// cold reset of A6, and the host answers as there.
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_KIS` names its Mach-O.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the kis build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_kis_patch_asks_for_the_debug_usb_then_resets_the_controller() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_KIS") else {
        eprintln!(
            "skipping S1 apple m1n1 kis: set VMLAB_HV_TEST_APPLE_M1N1_USB_KIS \
             (hv/scripts/m1n1-usb-path/build.sh <dir> kis)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-kis-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    record_disk(&disk, &RECORD_LBAS);
    let mut machine = record_machine(
        dir.path(),
        &m1n1,
        &disk,
        &serde_json::json!({
            "apple_typec_host": 1,
            "apple_usb2_phy_gate": true,
            "apple_usb2_repeater_gate": true
        }),
    );
    let log = machine.wait_for("vmlab: record host: 0");
    for line in [
        "vmlab MC6t kis page, chip 8103",
        "usb1 path  : ds 00000091 host at A7 kis",
        "usb1 A7 hpm   : gaid 0 drop 0 ms back ",
        "usb1 A7 kis   : lock -1 dbma -3 mode 00000000 dven -3",
        "vmlab: USB WORKS on usb1: the host gave the device an address",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    assert!(!log.contains("vmlab: kis: the debug USB"), "{log}");
    machine.wait_for("vmlab: restart now");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let lock = hv
        .find("apple/hpm1: the command LOCK")
        .unwrap_or_else(|| panic!("no LOCK\n{hv}"));
    let gaid = hv
        .find("apple/hpm1: GAID, the controller boots again")
        .unwrap_or_else(|| panic!("no GAID\n{hv}"));
    assert!(lock < gaid, "{hv}");
    machine.quit();
}

/// Phase macos-m1 MC6u (card #2863): the swuf build of m1n1
/// (`hv/scripts/m1n1-usb-path/build.sh <dir> swuf`, the record build with
/// `vmlab-usb-swuf.patch`, made with the record blocks and tag of the tests
/// above). The model's port facing the host is the data host at power-on,
/// the role step's `SWUF` makes it the device and it stays so: the 3 s watch
/// of the swuf patch sends no `SWUF` of its own, sees no flip, and the
/// attempts run as in the record build, the host answering at A5.
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_SWUF` names its Mach-O.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the swuf build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_swuf_patch_watches_the_data_role_then_runs_the_attempts() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_SWUF") else {
        eprintln!(
            "skipping S1 apple m1n1 swuf: set VMLAB_HV_TEST_APPLE_M1N1_USB_SWUF \
             (hv/scripts/m1n1-usb-path/build.sh <dir> swuf)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-swuf-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    record_disk(&disk, &RECORD_LBAS);
    let mut machine = record_machine(
        dir.path(),
        &m1n1,
        &disk,
        &serde_json::json!({
            "apple_typec_host": 1,
            "apple_usb2_phy_gate": true,
            "apple_usb2_repeater_gate": true
        }),
    );
    let log = machine.wait_for("vmlab: record host: 0");
    for line in [
        "vmlab MC6u swuf page, chip 8103",
        // ds 0x91: the data status bits 0, 4 and 7 (the USB 2.0 connection
        // in the device role, W4's tps6598x.h).
        "usb1 path  : ds0 00000091 swuf 0 res -3 flips 0 ds 00000091 host at A5 replug",
        "vmlab: USB WORKS on usb1: the host gave the device an address",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    assert!(!log.contains("vmlab: hpm1 SWUF 1"), "{log}");
    machine.wait_for("vmlab: restart now");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert_eq!(
        hv.matches("apple/hpm1: the command SWUF").count(),
        1,
        "only the role step sends SWUF\n{hv}"
    );
    machine.quit();
}

/// Phase macos-m1 MC6u (card #2863): the nos0 build of m1n1
/// (`hv/scripts/m1n1-usb-path/build.sh <dir> nos0`, the swuf build with
/// `vmlab-usb-nos0.patch`, made with the record blocks and tag of the tests
/// above). `usb_init()` sends `SSPS` to `hpm1` and not to `hpm0`, and the
/// host on port 1 answers at A5 as in the swuf build.
/// `VMLAB_HV_TEST_APPLE_M1N1_USB_NOS0` names its Mach-O.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the nos0 build of m1n1 (hv/scripts/m1n1-usb-path/build.sh)"
)]
fn m1n1_with_the_nos0_patch_leaves_hpm0_out_of_power_state_0() {
    let Some(m1n1) = input("VMLAB_HV_TEST_APPLE_M1N1_USB_NOS0") else {
        eprintln!(
            "skipping S1 apple m1n1 nos0: set VMLAB_HV_TEST_APPLE_M1N1_USB_NOS0 \
             (hv/scripts/m1n1-usb-path/build.sh <dir> nos0)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1n1-nos0-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("disk.img");
    record_disk(&disk, &RECORD_LBAS);
    let mut machine = record_machine(
        dir.path(),
        &m1n1,
        &disk,
        &serde_json::json!({
            "apple_typec_host": 1,
            "apple_usb2_phy_gate": true,
            "apple_usb2_repeater_gate": true
        }),
    );
    let log = machine.wait_for("vmlab: record host: 0");
    for line in [
        "vmlab MC6u nos0 page, chip 8103",
        "host at A5 replug",
        "vmlab: USB WORKS on usb1: the host gave the device an address",
    ] {
        assert!(log.contains(line), "the log lacks {line:?}\n{log}");
    }
    machine.wait_for("vmlab: restart now");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(!hv.contains("apple/hpm0: the command SSPS"), "{hv}");
    assert!(hv.contains("apple/hpm1: the command SSPS"), "{hv}");
    machine.quit();
}

/// The P4 command of `just asahi-z1` and `just asahi-z2`, with its inputs.
fn p4_command() -> Option<(PathBuf, String)> {
    match (
        input("VMLAB_HV_TEST_APPLE_PROXYCLIENT"),
        std::env::var("VMLAB_HV_TEST_APPLE_P4").ok(),
    ) {
        (Some(proxyclient), Some(p4)) => Some((proxyclient, p4)),
        _ => None,
    }
}

/// P4 of row Z2: m1n1 v1.9.9 on 8 vCPUs, without a payload, runs its proxy;
/// the P4 script starts the other CPUs through it, calls a function on each
/// (an IPI that wakes it from its WFI), and takes a timer FIQ on the boot
/// CPU. `just asahi-z2` sets the inputs of the Z1 test.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 built from its pinned source (just asahi-z2)"
)]
fn m1n1_starts_the_cpus_and_takes_a_fast_ipi_and_a_timer_fiq_through_its_proxy() {
    let (Some(m1n1), Some((proxyclient, p4))) = (input("VMLAB_HV_TEST_APPLE_M1N1"), p4_command())
    else {
        eprintln!(
            "skipping P4 of apple Z2: set VMLAB_HV_TEST_APPLE_M1N1, \
             VMLAB_HV_TEST_APPLE_PROXYCLIENT and VMLAB_HV_TEST_APPLE_P4 (just asahi-z2)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z2-p4-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with(dir.path(), &m1n1, &console, 8);
    machine.wait_for("Running proxy...");
    let mut words = p4.split_whitespace();
    let program = words.next().expect("a P4 command");
    let output = Command::new(program)
        .args(words)
        .arg(&proxyclient)
        .arg(&console)
        .arg("8")
        .output()
        .expect("run the P4 script");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    eprintln!("== P4 ==\n{text}");
    let log = machine.serial();
    eprintln!("== m1n1 ==\n{log}");
    assert!(
        output.status.success() && text.contains("P4 passed"),
        "P4 failed\n{text}\n{}",
        machine.diagnostics()
    );
    for cpu in 1..8 {
        assert!(
            log.contains(&format!("Starting CPU {cpu} (0:{}:{})", cpu / 4, cpu % 4)),
            "m1n1 did not start CPU {cpu}\n{log}"
        );
    }
    assert!(!log.contains("Failed!"), "{log}");
    assert!(log.contains("VIRT timer IRQ, masking"), "{log}");
    machine.quit();
}

/// The proof of row Z18 at the seam: m1n1 v1.9.9 without a payload on
/// `apple-m1`, whose `AIDR_EL1` has the GXF bit, starts at EL2 and sets up
/// GXF at boot (`gxf_init`: SPRR and GXF on, `genter` to GL2, the stack,
/// vectors and entries of GL2 and of GL1 through the `_GL12` and `_EL12`
/// names, `gexit`). The P4 script then makes guarded calls through the
/// proxy, at GL2 and at GL1, and reads in them what the boot set up. The
/// log of vmlab-hv has no undefined instruction or register. `just
/// asahi-z1` sets the inputs, as for the P4 of Z2.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 built from its pinned source (just asahi-z1)"
)]
fn m1n1_starts_gxf_at_boot_on_apple_m1_and_makes_guarded_calls_through_its_proxy() {
    let (Some(m1n1), Some((proxyclient, p4))) = (input("VMLAB_HV_TEST_APPLE_M1N1"), p4_command())
    else {
        eprintln!(
            "skipping P4 of apple Z18: set VMLAB_HV_TEST_APPLE_M1N1, \
             VMLAB_HV_TEST_APPLE_PROXYCLIENT and VMLAB_HV_TEST_APPLE_P4 (just asahi-z1)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z18-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_model(dir.path(), &m1n1, &console, 1, "apple-m1");
    let log = machine.wait_for("Running proxy...");
    assert!(log.contains("Running in EL2"), "{}", machine.diagnostics());
    let mut words = p4.split_whitespace();
    let program = words.next().expect("a P4 command");
    let output = Command::new(program)
        .args(words)
        .arg(&proxyclient)
        .arg(&console)
        .arg("z18")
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
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined"))
        .collect();
    assert!(undefined.is_empty(), "{}", machine.diagnostics());
    machine.quit();
}

/// A client of the console that types into it while a thread reads and
/// drops what the guest prints. The tests read the serial log, and draining
/// the socket keeps the connection open for input even during large bursts.
fn console_client(console: &Path) -> UnixStream {
    let serial = UnixStream::connect(console).unwrap();
    let mut drain = serial.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut bytes = [0u8; 4096];
        while matches!(drain.read(&mut bytes), Ok(count) if count > 0) {}
    });
    serial
}

/// One command typed into the shell of the initramfs, and its output: the
/// text between two markers that the shell prints and its echo of the
/// command does not hold (`$((...))` is expanded only in the output).
fn shell(machine: &mut Running, serial: &mut UnixStream, n: &mut u32, command: &str) -> String {
    *n += 1;
    let (begin, end) = (format!("@@B{}@@", *n), format!("@@E{}@@", *n));
    let line = format!("echo @@B$(({}))@@; {command}; echo @@E$(({}))@@\n", *n, *n);
    serial.write_all(line.as_bytes()).unwrap();
    let log = machine.wait_for(&end);
    let from = log.rfind(&begin).expect("the begin marker") + begin.len();
    let to = log.rfind(&end).unwrap();
    log[from..to].to_string()
}

/// Follow the append-only serial log from just before sending a command.
/// The file keeps the offset. Keep raw bytes across polls so even a split
/// UTF-8 character decodes as it would in a single read.
struct WatchedLog {
    file: std::fs::File,
    bytes: Vec<u8>,
}

impl WatchedLog {
    fn start(path: &Path) -> Self {
        let mut file = std::fs::File::open(path).unwrap();
        file.seek(SeekFrom::End(0)).unwrap();
        Self {
            file,
            bytes: Vec::new(),
        }
    }

    fn poll(&mut self, begin: &str, end: &str, mut each: impl FnMut(&str)) -> Option<String> {
        self.file.read_to_end(&mut self.bytes).unwrap();
        let log = String::from_utf8_lossy(&self.bytes);
        let (_, output) = log.rsplit_once(begin)?;
        if let Some((out, _)) = output.split_once(end) {
            each(out);
            return Some(out.to_owned());
        }
        each(output);
        None
    }
}

#[test]
fn watched_deqp_output_survives_split_lines_and_a_restart() {
    let mut serial = tempfile::NamedTempFile::new().unwrap();
    serial.write_all(b"old output\n").unwrap();
    let mut log = WatchedLog::start(serial.path());
    let mut counts = Vec::new();
    let mut stamp = |out: &str| counts.push(out.matches("Test case '").count());
    for chunk in [
        "echo @@B$((1))@@\n@@B1",
        "@@\nTest ca",
        "se 'dEQP-VK.a'..\n  Pass (OK)\nTest case 'dEQP-VK.b'..\n  Device",
        "",
        "Lost (error)\n@@E",
    ] {
        serial.write_all(chunk.as_bytes()).unwrap();
        assert!(log.poll("@@B1@@", "@@E1@@", &mut stamp).is_none());
    }
    serial.write_all(b"1@@\nprompt").unwrap();
    let out = log.poll("@@B1@@", "@@E1@@", stamp).unwrap();
    assert_eq!(counts, [0, 2, 2, 2, 2]);
    assert_eq!(
        out,
        "\nTest case 'dEQP-VK.a'..\n  Pass (OK)\nTest case 'dEQP-VK.b'..\n  DeviceLost (error)\n"
    );
    let results = |text: &str| {
        deqp_cases(text)
            .into_iter()
            .map(|case| (case.name, case.result))
            .collect::<Vec<_>>()
    };
    let first = settle_start(
        &["dEQP-VK.a", "dEQP-VK.b", "dEQP-VK.c"],
        &results(&out),
        false,
    );
    assert_eq!(first.bad.as_deref(), Some("dEQP-VK.b"));
    assert_eq!(first.again, ["dEQP-VK.c"]);

    let mut log = WatchedLog::start(serial.path());
    let restart = b"@@B2@@\nTest case 'dEQP-VK.c'..\n  Pass (OK)\n@@E2@@";
    serial.write_all(restart).unwrap();
    let out = log.poll("@@B2@@", "@@E2@@", |_| {}).unwrap();
    assert_eq!(log.bytes, restart);
    let last = settle_start(&first.again, &results(&out), false);
    assert_eq!(
        last.records,
        [("dEQP-VK.c".into(), Some("Pass (OK)".into()))]
    );
    assert!(last.again.is_empty());
}

/// [`shell`] for a command that runs long: `each` is called with the
/// output so far, every 100 ms while the command runs and
/// once with the whole output (GZ31x: the host time of each case of a
/// start of `deqp-vk` as its line comes).
fn shell_watched(
    machine: &mut Running,
    serial: &mut UnixStream,
    n: &mut u32,
    command: &str,
    mut each: impl FnMut(&str),
) -> (String, Vec<u64>) {
    *n += 1;
    let (begin, end) = (format!("@@B{}@@", *n), format!("@@E{}@@", *n));
    let line = format!("echo @@B$(({}))@@; {command}; echo @@E$(({}))@@\n", *n, *n);
    let mut log = WatchedLog::start(&machine.serial_log);
    let start = log.file.stream_position().unwrap();
    serial.write_all(line.as_bytes()).unwrap();
    loop {
        if let Some(out) = log.poll(&begin, &end, &mut each) {
            return (out, case_offsets(start, &log.bytes));
        }
        if String::from_utf8_lossy(&log.bytes).contains("Kernel panic") {
            panic!("the guest kernel panicked\n{}", machine.diagnostics());
        }
        if machine.child.0.try_wait().unwrap().is_some() {
            panic!(
                "the machine ended before {end:?}\n{}",
                machine.diagnostics()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Byte offsets just after each case header in the serial log. Count the
/// original bytes, including CRLF and any non-UTF8 console output.
fn case_offsets(mut start: u64, bytes: &[u8]) -> Vec<u64> {
    bytes
        .split_inclusive(|&byte| byte == b'\n')
        .filter_map(|line| {
            start += line.len() as u64;
            line.trim_ascii()
                .starts_with(b"Test case '")
                .then_some(start)
        })
        .collect()
}

/// The sum over the CPUs of each line of `/proc/interrupts` that holds
/// `name`, and the count of each CPU.
fn interrupts(table: &str, name: &str) -> (u64, Vec<u64>) {
    let mut per_cpu: Vec<u64> = Vec::new();
    for line in table.lines().filter(|line| line.contains(name)) {
        let counts: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .map_while(|word| word.parse().ok())
            .collect();
        if per_cpu.len() < counts.len() {
            per_cpu.resize(counts.len(), 0);
        }
        for (sum, count) in per_cpu.iter_mut().zip(counts) {
            *sum += count;
        }
    }
    (per_cpu.iter().sum(), per_cpu)
}

/// The proof of row Z2: m1n1 starts the vCPUs and Linux, appended to it
/// with the tree of the J274 and an initramfs (`just asahi-z2` builds them
/// and sets `VMLAB_HV_TEST_APPLE_LINUX`), reaches the shell of the
/// initramfs at 1, 2 and 8 vCPUs. In the shell `/proc/interrupts` is read
/// twice: the timer FIQ and the serial IRQ count up, on every CPU for the
/// timer, and with more than one CPU the IPIs have counts (P6). The kernel
/// log has no failed probe. At 1 vCPU, `reboot -f` resets the machine
/// through the watchdog, and the boot comes back to the shell.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and Linux built from their pinned sources (just asahi-z2)"
)]
fn linux_reaches_the_initramfs_shell_at_1_2_and_8_vcpus_and_a_watchdog_reboot_comes_back() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_LINUX") else {
        eprintln!(
            "skipping the Linux boot of apple Z2: set VMLAB_HV_TEST_APPLE_LINUX (just asahi-z2)"
        );
        return;
    };
    for vcpus in [1u32, 2, 8] {
        let dir = tempfile::Builder::new()
            .prefix("hv-s1-apple-linux-")
            .tempdir()
            .unwrap();
        let console = dir.path().join("console.sock");
        let started = Instant::now();
        let mut machine = Running::start_with(dir.path(), &boot, &console, vcpus);
        let log = machine.wait_for("asahi init: shell");
        eprintln!(
            "{vcpus} vCPUs: the shell after {:.1} s",
            started.elapsed().as_secs_f64()
        );
        for cpu in 1..vcpus {
            assert!(
                log.contains(&format!("Starting CPU {cpu} (0:{}:{})", cpu / 4, cpu % 4)),
                "m1n1 did not start CPU {cpu}\n{}",
                machine.diagnostics()
            );
        }
        assert!(
            log.contains(&format!("asahi init: {vcpus} CPUs online")),
            "Linux runs another count of CPUs\n{}",
            machine.diagnostics()
        );
        // U8: the instructions of the boot to the shell, by vCPU.
        let counts = machine.instructions_at_pause();
        eprintln!(
            "{vcpus} vCPUs: {} instructions to the shell ({counts:?})",
            counts.iter().sum::<u64>()
        );
        let mut serial = console_client(&console);
        let mut n = 0;
        let first = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
        let second = shell(
            &mut machine,
            &mut serial,
            &mut n,
            "sleep 1; cat /proc/interrupts",
        );
        eprintln!("== /proc/interrupts at {vcpus} vCPUs ==\n{second}");
        let (timer_before, _) = interrupts(&first, "arch_timer");
        let (timer_after, timer_per_cpu) = interrupts(&second, "arch_timer");
        assert!(
            timer_after > timer_before,
            "the timer FIQ counts up\n{second}"
        );
        assert_eq!(timer_per_cpu.len(), vcpus as usize, "{second}");
        assert!(
            timer_per_cpu.iter().all(|count| *count > 0),
            "every CPU takes timer FIQs\n{second}"
        );
        let (serial_before, _) = interrupts(&first, "serial");
        let (serial_after, _) = interrupts(&second, "serial");
        assert!(
            serial_after > serial_before,
            "the serial IRQ counts up\n{second}"
        );
        if vcpus > 1 {
            let (ipis, _) = interrupts(&second, "IPI");
            assert!(ipis > 0, "the IPIs have counts\n{second}");
        }
        // U8: the host load of the idle guest at its shell.
        let before = machine.cpu_seconds();
        std::thread::sleep(Duration::from_secs(5));
        let load = (machine.cpu_seconds() - before) / 5.0;
        eprintln!(
            "{vcpus} vCPUs: the idle guest takes {:.0} % of one host CPU",
            load * 100.0
        );
        let log = machine.serial();
        let failed: Vec<&str> = log
            .lines()
            .filter(|line| {
                line.contains("probe") && (line.contains("fail") || line.contains("error"))
            })
            .collect();
        assert!(failed.is_empty(), "failed probes: {failed:?}");
        if vcpus == 1 {
            serial.write_all(b"reboot -f\n").unwrap();
            let log = machine.wait_for_count("asahi init: shell", 2);
            assert_eq!(log.matches("m1n1 v1.9.9").count(), 2, "m1n1 ran again");
            let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
            assert!(
                hv.contains("the watchdog bit"),
                "the reset came from the watchdog\n{hv}"
            );
        }
        eprintln!("== serial at {vcpus} vCPUs ==\n{}", machine.serial());
        // R1: the addresses that no device decoded (tier T3) and each
        // system register that the CPU lacks, from the log of vmlab-hv.
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        for line in hv
            .lines()
            .filter(|line| line.contains("no device") || line.contains("Undefined"))
        {
            eprintln!("vmlab-hv at {vcpus} vCPUs: {line}");
        }
        machine.quit();
    }
}

/// The feature line of Linux on an M1 (phase 3d, "The M1 machine"), less
/// pointer authentication (`paca`, `pacg`): `apple-m1` has it since card
/// Z22 (C4, N30), and the test kernel, built from allnoconfig (P7), has
/// no `CONFIG_ARM64_PTR_AUTH` and does not print it. The distribution
/// kernel of `s1_apple_acceptance.rs` prints the whole line.
const M1_FEATURES: &str = "fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp \
     cpuid asimdrdm jscvt fcma lrcpc dcpop sha3 asimddp sha512 asimdfhm dit uscat ilrcpc flagm \
     ssbs sb dcpodp flagm2 frint";

/// The proof of row Z3 at the seam: the machine with `cpu_model =
/// "apple-m1"` at 8 vCPUs. m1n1 names both core types as it sets each core
/// up (`CPU: M1 Icestorm` on the boot CPU and CPUs 1 to 3, `CPU: M1
/// Firestorm` on CPUs 4 to 7) and writes its per-core setup with no line
/// in the log of vmlab-hv for an undefined register or instruction; Linux
/// reaches the shell of the initramfs and `/proc/cpuinfo` has the feature
/// line of C2 on each CPU, with the part of each core. The test prints the
/// Apple registers that the boot touched (U2), each once, from the log.
/// The inputs are those of Z2 (`just asahi-z3` builds them).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and Linux built from their pinned sources (just asahi-z3)"
)]
fn m1n1_names_both_core_types_and_linux_prints_the_feature_line_of_apple_m1() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_LINUX") else {
        eprintln!(
            "skipping the Linux boot of apple Z3: set VMLAB_HV_TEST_APPLE_LINUX (just asahi-z3)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-m1-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple-m1: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert_eq!(
        log.matches("CPU: M1 Icestorm").count(),
        4,
        "m1n1 names the E cores\n{}",
        machine.diagnostics()
    );
    assert_eq!(
        log.matches("CPU: M1 Firestorm").count(),
        4,
        "m1n1 names the P cores\n{}",
        machine.diagnostics()
    );
    assert!(
        log.contains("asahi init: 8 CPUs online"),
        "{}",
        machine.diagnostics()
    );
    let counts = machine.instructions_at_pause();
    eprintln!(
        "apple-m1: {} instructions to the shell ({counts:?})",
        counts.iter().sum::<u64>()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let cpuinfo = shell(&mut machine, &mut serial, &mut n, "cat /proc/cpuinfo");
    eprintln!("== /proc/cpuinfo ==\n{cpuinfo}");
    let features: Vec<&str> = cpuinfo
        .lines()
        .filter_map(|line| line.strip_prefix("Features"))
        .map(|line| line.trim_start_matches([' ', '\t', ':']).trim())
        .collect();
    assert_eq!(features.len(), 8, "{cpuinfo}");
    for line in &features {
        assert_eq!(*line, M1_FEATURES, "{cpuinfo}");
    }
    let parts: Vec<&str> = cpuinfo
        .lines()
        .filter_map(|line| line.strip_prefix("CPU part"))
        .map(|line| line.trim_start_matches([' ', '\t', ':']).trim())
        .collect();
    assert_eq!(
        parts,
        [
            "0x022", "0x022", "0x022", "0x022", "0x023", "0x023", "0x023", "0x023"
        ],
        "{cpuinfo}"
    );
    let implementers = cpuinfo.matches("CPU implementer\t: 0x61").count();
    assert_eq!(implementers, 8, "{cpuinfo}");
    eprintln!("== serial ==\n{}", machine.serial());
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register or instruction: {undefined:#?}"
    );
    // U2: the Apple registers of the boot, from the log.
    for line in hv.lines().filter(|line| line.contains("apple: core")) {
        eprintln!("U2: {line}");
    }
    for line in hv.lines().filter(|line| line.contains("no device")) {
        eprintln!("vmlab-hv: {line}");
    }
    machine.quit();
}

/// The proof of row Z7: m1n1 v1.9.9, a development build, copies the
/// `/arm-io/virtio0` and `virtio1` nodes of the ADT into the Linux tree
/// (M6), and Linux, appended to it with the tree of the J274 and no
/// initramfs, finds a virtio-blk disk and a virtio-net NIC on virtio-mmio
/// with their AIC interrupts, mounts its root from the disk
/// (`root=/dev/vda`, ext4, read and write) and runs the init there. In its
/// shell busybox's udhcpc gets a lease on eth0 from the test's switch, and
/// the switch's gateway answers a ping. `just asahi-z7` builds m1n1, the
/// kernel and the root image and sets `VMLAB_HV_TEST_APPLE_Z7_LINUX` (the
/// Mach-O) and `VMLAB_HV_TEST_APPLE_Z7_ROOT` (the image, which the test
/// copies).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, Linux and a root image built from their pinned sources (just asahi-z7)"
)]
fn linux_mounts_its_root_from_virtio_blk_and_gets_a_lease_on_virtio_net() {
    let (Some(boot), Some(root)) = (
        input("VMLAB_HV_TEST_APPLE_Z7_LINUX"),
        input("VMLAB_HV_TEST_APPLE_Z7_ROOT"),
    ) else {
        eprintln!(
            "skipping the virtio boot of apple Z7: set VMLAB_HV_TEST_APPLE_Z7_LINUX and \
             VMLAB_HV_TEST_APPLE_Z7_ROOT (just asahi-z7)"
        );
        return;
    };
    use vmlab_hv_tests::switch::{LEASE_IP, MiniSwitch, SERVER_IP};
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z7-")
        .tempdir()
        .unwrap();
    let image = dir.path().join("root.img");
    std::fs::copy(&root, &image).unwrap();
    let socket = dir.path().join("switch.sock");
    let switch = MiniSwitch::bind(&socket).unwrap();
    let disks = serde_json::json!([
        {"id": "root", "path": image, "format": "raw", "read_only": false}
    ]);
    let mac = vmlab_hv_tests::TEST_MAC
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(":");
    let nics = serde_json::json!([
        {"mac": mac, "attachment": {"kind": "stream", "socket": socket}}
    ]);
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine =
        Running::start_with_devices(dir.path(), &boot, &console, 1, &disks, &nics, None);
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "the shell of the root on virtio-blk after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "FDT: Adding virtio0 found in ADT",
        "FDT: Adding virtio1 found in ADT",
        "EXT4-fs (vda): mounted filesystem",
        "VFS: Mounted root (ext4 filesystem) on device",
        "asahi z7: / is /dev/root ext4 rw",
        "asahi z7: the root file system of card Z7",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    // m1n1 adds each node before those it added already, so the order of
    // the two virtio devices in Linux is not the ADT's.
    assert!(
        log.lines()
            .any(|line| line.contains("virtio_blk virtio") && line.contains("[vda]")),
        "no virtio-blk disk vda\n{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let lease = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "udhcpc -i eth0 -n -q -t 10",
    );
    eprintln!("== udhcpc ==\n{lease}");
    assert!(
        lease.contains(&format!("asahi z7: eth0 has {LEASE_IP} from {SERVER_IP}")),
        "no lease\n{}",
        machine.diagnostics()
    );
    let stats = switch.stats();
    assert!(
        stats.dhcp_discover && stats.dhcp_request && stats.dhcp_acked,
        "{stats:?}"
    );
    assert!(stats.frames_from_guest_mac > 0, "{stats:?}");
    let ping = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("ping -c 2 {SERVER_IP}"),
    );
    eprintln!("== ping ==\n{ping}");
    assert!(ping.contains("2 packets received"), "{ping}");
    let table = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    eprintln!("== /proc/interrupts ==\n{table}");
    for name in ["virtio0", "virtio1"] {
        let (count, _) = interrupts(&table, name);
        assert!(count > 0, "{name} took no interrupt\n{table}");
    }
    eprintln!("== serial ==\n{}", machine.serial());
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    for line in hv
        .lines()
        .filter(|line| line.contains("no device") || line.contains("Undefined"))
    {
        eprintln!("vmlab-hv: {line}");
    }
    machine.quit();
}

/// The proof of row Z9 at the seam: m1n1 v1.9.9 and a Linux with the 16K
/// granule and the DART driver, appended to it with the test tree (`just
/// asahi-z9` builds them and sets `VMLAB_HV_TEST_APPLE_Z9_LINUX`), on the
/// machine with `cpu_model = "apple-m1"`. The test tree names the test
/// DART and the virtio-mmio transport behind its stream 0, which no ADT
/// node names. Linux probes the DART with a page of 16K and puts the
/// device in an IOMMU group of type DMA, so virtio-blk maps its rings and
/// buffers at bus addresses in the 32 bits of the DART's aperture, while
/// RAM starts at 32 GiB: the device reaches RAM only through the tables.
/// The shell writes 1 MiB of random bytes to the disk and reads them back
/// with O_DIRECT after the buffers are flushed, and the two checksums are
/// the same. The DART reported no fault, and the transport took its
/// interrupts.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and a 16K Linux with the DART driver built from their pinned sources (just asahi-z9)"
)]
fn linux_does_dma_through_the_test_dart_from_a_virtio_blk_device_behind_it() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z9_LINUX") else {
        eprintln!(
            "skipping the DART boot of apple Z9: set VMLAB_HV_TEST_APPLE_Z9_LINUX (just asahi-z9)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z9-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 1, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "the shell with the test DART after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "apple-dart 710010000.iommu: DART [pagesize 4000, 16 streams, bypass support: 1, \
         bypass forced: 0, AS 32 -> 36] initialized",
        "virtio_blk virtio0: [vda] 2048 512-byte logical blocks",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let group = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for g in /sys/kernel/iommu_groups/*; do echo \"$(cat $g/type) $(ls $g/devices)\"; done",
    );
    eprintln!("== the IOMMU groups ==\n{group}");
    assert!(
        group
            .lines()
            .any(|line| line.trim() == "DMA 710014000.virtio"),
        "the device is not in a DMA group\n{}",
        machine.diagnostics()
    );
    let sums = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dd if=/dev/urandom of=/a bs=16384 count=64 2>/dev/null; \
         dd if=/a of=/dev/vda bs=16384 oflag=direct 2>/dev/null; \
         blockdev --flushbufs /dev/vda; \
         dd if=/dev/vda of=/b bs=16384 iflag=direct 2>/dev/null; \
         sha256sum /a /b; cmp /a /b && echo same",
    );
    eprintln!("== the checksums ==\n{sums}");
    let digests: Vec<&str> = sums
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| word.len() == 64)
        .collect();
    assert_eq!(digests.len(), 2, "{}", machine.diagnostics());
    assert_eq!(digests[0], digests[1], "{sums}");
    assert!(sums.lines().any(|line| line.trim() == "same"), "{sums}");
    let table = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    eprintln!("== /proc/interrupts ==\n{table}");
    let (count, _) = interrupts(&table, "virtio0");
    assert!(count > 0, "the transport took no interrupt\n{table}");
    let faults = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep -c 'translation fault'",
    );
    assert_eq!(faults.trim(), "0", "{}", machine.diagnostics());
    eprintln!("== serial ==\n{}", machine.serial());
    machine.quit();
}

/// The proof of row Z5 at the seam: m1n1 v1.9.9 and a Linux with the 16K
/// granule (`just asahi-z5` builds them and sets
/// `VMLAB_HV_TEST_APPLE_LINUX16K`) on the machine with `cpu_model =
/// "apple-m1"` at 8 vCPUs, which starts at EL2 with E2H set (E1). m1n1
/// says it runs at EL2, and Linux that every CPU started at EL2; in the
/// shell the page size is 16384. P6: the timer FIQ counts up on every CPU,
/// the serial IRQ and the IPIs count, `nproc` is 8, and no probe failed.
/// Then the snapshots of the row under load (P6): with a loop writing a
/// counter in the background (a write and a rename, so that a read never
/// finds the file empty), a `snapshot_save`, a marker written after
/// it, a `snapshot_load`: the marker is the one before the save, the loop
/// runs on, and the shell answers. Last, `reboot -f` resets the machine
/// through the watchdog, and Linux comes back to the shell at EL2. The
/// state of the machine rides on a qcow2 disk on virtio-mmio, which this
/// release build of m1n1 does not hand to Linux.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and a 16K Linux built from their pinned sources (just asahi-z5)"
)]
fn linux_with_16k_pages_reaches_the_shell_at_el2_on_8_vcpus_and_restores_a_snapshot_under_load() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_LINUX16K") else {
        eprintln!(
            "skipping the Linux boot of apple Z5: set VMLAB_HV_TEST_APPLE_LINUX16K (just asahi-z5)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z5-linux-")
        .tempdir()
        .unwrap();
    let disk = dir.path().join("state.qcow2");
    vmlab_disk::ops::create_qcow2(&disk, 64 << 20, None, None).unwrap();
    let disks = serde_json::json!([
        {"id": "state", "path": disk, "format": "qcow2", "read_only": false, "vmstate": true}
    ]);
    let none = serde_json::json!([]);
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_devices(
        dir.path(),
        &boot,
        &console,
        8,
        &disks,
        &none,
        Some("apple-m1"),
    );
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple-m1 at EL2: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "Running in EL2",
        "CPU: All CPU(s) started at EL2",
        "asahi init: 8 CPUs online",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let counts = machine.instructions_at_pause();
    eprintln!(
        "apple-m1 at EL2: {} instructions to the shell ({counts:?})",
        counts.iter().sum::<u64>()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let page = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "getconf PAGESIZE 2>/dev/null || awk '/KernelPageSize/ { print $2 * 1024; exit }' /proc/self/smaps",
    );
    assert_eq!(page.trim(), "16384", "{}", machine.diagnostics());
    let el = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep 'started at EL'",
    );
    eprintln!("== the level ==\n{el}");
    assert!(el.contains("started at EL2"), "{el}");
    let first = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    let second = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "sleep 1; cat /proc/interrupts",
    );
    eprintln!("== /proc/interrupts at EL2 ==\n{second}");
    let (timer_before, _) = interrupts(&first, "arch_timer");
    let (timer_after, timer_per_cpu) = interrupts(&second, "arch_timer");
    assert!(
        timer_after > timer_before,
        "the timer FIQ counts up\n{second}"
    );
    assert_eq!(timer_per_cpu.len(), 8, "{second}");
    assert!(
        timer_per_cpu.iter().all(|count| *count > 0),
        "every CPU takes timer FIQs\n{second}"
    );
    let (serial_before, _) = interrupts(&first, "serial");
    let (serial_after, _) = interrupts(&second, "serial");
    assert!(
        serial_after > serial_before,
        "the serial IRQ counts up\n{second}"
    );
    let (ipis, _) = interrupts(&second, "IPI");
    assert!(ipis > 0, "the IPIs have counts\n{second}");
    let nproc = shell(&mut machine, &mut serial, &mut n, "nproc");
    assert_eq!(nproc.trim(), "8");
    let failed: Vec<String> = machine
        .serial()
        .lines()
        .filter(|line| line.contains("probe") && (line.contains("fail") || line.contains("error")))
        .map(String::from)
        .collect();
    assert!(failed.is_empty(), "failed probes: {failed:?}");

    // The snapshots under load.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "mkdir -p /tmp; (i=0; while true; do i=$((i+1)); echo $i > /tmp/next; mv /tmp/next /tmp/count; done) & echo before > /tmp/mark",
    );
    let outcome = machine
        .control
        .call(Ctrl::SnapshotSave {
            name: "load".into(),
        })
        .expect("snapshot_save");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let after = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo after > /tmp/mark; cat /tmp/mark",
    );
    assert_eq!(after.trim(), "after");
    let outcome = machine
        .control
        .call(Ctrl::SnapshotLoad {
            name: "load".into(),
        })
        .expect("snapshot_load");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let back = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cat /tmp/mark; a=$(cat /tmp/count); sleep 1; b=$(cat /tmp/count); [ \"$b\" -gt \"$a\" ] && echo the loop runs on",
    );
    eprintln!("== after the load ==\n{back}");
    assert!(
        back.contains("before") && !back.contains("after") && back.contains("the loop runs on"),
        "{back}\n{}",
        machine.diagnostics()
    );
    let timer = shell(&mut machine, &mut serial, &mut n, "sleep 1; echo slept");
    assert!(timer.contains("slept"), "the timer runs after the load");

    // A reset through the watchdog, back to the shell at EL2.
    serial.write_all(b"reboot -f\n").unwrap();
    let log = machine.wait_for_count("asahi init: shell", 2);
    assert_eq!(log.matches("m1n1 v1.9.9").count(), 2, "m1n1 ran again");
    let second = &log[log.rfind("m1n1 v1.9.9").unwrap()..];
    for line in ["Running in EL2", "CPU: All CPU(s) started at EL2"] {
        assert!(
            second.contains(line),
            "the second boot lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(hv.contains("the watchdog bit"), "{hv}");
    eprintln!("== serial ==\n{}", machine.serial());
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register or instruction: {undefined:#?}"
    );
    // U2 at EL2: the Apple registers of the boot, from the log.
    for line in hv.lines().filter(|line| line.contains("apple: core")) {
        eprintln!("U2: {line}");
    }
    for line in hv.lines().filter(|line| line.contains("no device")) {
        eprintln!("vmlab-hv: {line}");
    }
    machine.quit();
}

/// The count of `event` in the output of `perf stat -x,`: the sum of its
/// lines, one for each PMU (`apple_icestorm_pmu/instructions/` and
/// `apple_firestorm_pmu/instructions/`), of those that counted. `None`
/// when none did.
fn perf_count(output: &str, event: &str) -> Option<u64> {
    let named = format!("/{event}/");
    output
        .lines()
        .filter(|line| {
            line.split(',')
                .nth(2)
                .is_some_and(|name| name == event || name.ends_with(&named))
        })
        .filter_map(|line| line.split(',').next()?.trim().parse::<u64>().ok())
        .reduce(|a, b| a + b)
}

/// The proof of row Z6 (P6 "`perf stat` counts"): the 16K Linux at EL2 on
/// `apple-m1` with the driver of the Apple core PMU and a static perf in
/// its initramfs (`just asahi-z6` builds them and sets
/// `VMLAB_HV_TEST_APPLE_Z6_LINUX`), on 8 vCPUs, both core types. The driver
/// probes a PMU of each type. `perf stat` counts instructions and cycles of
/// a shell loop, and ten times the loop counts more than five times as many
/// instructions. `perf record` with a period of 100,000 instructions takes
/// samples, and the PMU's FIQ, `arm-pmu` in `/proc/interrupts`, counts up.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, a 16K Linux and perf built from their pinned sources (just asahi-z6)"
)]
fn linux_perf_counts_instructions_and_takes_the_overflow_fiq_of_the_apple_pmu() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z6_LINUX") else {
        eprintln!("skipping the PMU of apple Z6: set VMLAB_HV_TEST_APPLE_Z6_LINUX (just asahi-z6)");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z6-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    for line in [
        "CPU: All CPU(s) started at EL2",
        "asahi init: 8 CPUs online",
        "apple_icestorm_pmu PMU driver",
        "apple_firestorm_pmu PMU driver",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let stat = |machine: &mut Running, serial: &mut UnixStream, n: &mut u32, loops: u32| {
        let output = shell(
            machine,
            serial,
            n,
            &format!(
                "perf stat -x, -e instructions,cycles -- sh -c 'i=0; while [ $i -lt {loops} ]; do i=$((i+1)); done' 2>&1"
            ),
        );
        eprintln!("== perf stat, {loops} loops ==\n{output}");
        let instructions = perf_count(&output, "instructions");
        let cycles = perf_count(&output, "cycles");
        match (instructions, cycles) {
            (Some(instructions), Some(cycles)) if instructions > 0 && cycles > 0 => {
                (instructions, cycles)
            }
            _ => panic!(
                "perf stat counts nothing\n{output}\n{}",
                machine.diagnostics()
            ),
        }
    };
    let (small, _) = stat(&mut machine, &mut serial, &mut n, 1_000);
    let (large, cycles) = stat(&mut machine, &mut serial, &mut n, 10_000);
    eprintln!("apple-m1: {small} and {large} instructions, {cycles} cycles");
    assert!(
        large > 5 * small,
        "ten times the loop counts more: {small} and {large}"
    );
    let before = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    let record = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "perf record -e instructions -c 100000 -o /perf.data -- sh -c 'i=0; while [ $i -lt 10000 ]; do i=$((i+1)); done' 2>&1",
    );
    eprintln!("== perf record ==\n{record}");
    let after = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    eprintln!("== /proc/interrupts after perf record ==\n{after}");
    let (pmu_before, _) = interrupts(&before, "arm-pmu");
    let (pmu_after, _) = interrupts(&after, "arm-pmu");
    assert!(
        pmu_after > pmu_before,
        "the PMU's FIQ counts up: {pmu_before} then {pmu_after}\n{after}\n{}",
        machine.diagnostics()
    );
    // "[ perf record: Captured and wrote ... (N samples) ]"
    let samples: u64 = record
        .rfind(" samples)")
        .and_then(|end| {
            let from = record[..end].rfind('(')? + 1;
            record[from..end].trim().parse().ok()
        })
        .unwrap_or(0);
    assert!(samples > 0, "perf record took no samples\n{record}");
    eprintln!(
        "apple-m1: {samples} samples, {} PMU FIQs",
        pmu_after - pmu_before
    );
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register or instruction: {undefined:#?}"
    );
    machine.quit();
}

/// The proof of row Z13: the 16K Linux at EL2 on `apple-m1` with the
/// driver of Apple's I2C controller and the type C port controllers (`just
/// asahi-z13` builds it and sets `VMLAB_HV_TEST_APPLE_Z13_LINUX`). m1n1
/// powers the first I2C bus and both type C ports up through the power
/// manager tables of the ADT, takes each port controller to power state 0,
/// saves and clears its interrupt masks, and brings each port's PHY up,
/// with no error on its way. Linux probes the two port controllers on the
/// first bus and reports a port and a partner, the device in it, for each:
/// `port0`, `port0-partner`, `port1` and `port1-partner` in
/// `/sys/class/typec`, each port the data host and the power source, and
/// each partner without power delivery.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and a 16K Linux built from their pinned sources (just asahi-z13)"
)]
fn linux_reports_a_device_on_each_type_c_port() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z13_LINUX") else {
        eprintln!(
            "skipping the type C ports of apple Z13: set VMLAB_HV_TEST_APPLE_Z13_LINUX (just asahi-z13)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z13-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 2, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    // What m1n1 says of the power manager, and no error of the I2C bus, the
    // port controllers or the USB complex, before Linux's log starts.
    let m1n1 = log.split("Booting Linux").next().unwrap_or_default();
    assert!(
        // Nine states of Z13 and the PCIe host's two of Z21
        // (`PMGR_DEVICES` of `vmlab-hv-vmm`'s `apple.rs`).
        m1n1.contains("pmgr: initialized, 11 devices on 1 dies found."),
        "m1n1 has no power manager tables\n{}",
        machine.diagnostics()
    );
    for failure in [
        "i2c: ",
        "tps6598x",
        "usb: ",
        "pmgr: timeout",
        "pmgr: Error getting /arm-io/i2c0",
        "pmgr: Error getting /arm-io/atc-phy",
        "pmgr: Error getting /arm-io/usb-drd",
        "pmgr: Error getting /arm-io/dart-usb",
    ] {
        let found: Vec<&str> = m1n1.lines().filter(|line| line.contains(failure)).collect();
        assert!(
            found.is_empty(),
            "m1n1 says {found:#?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    // The partner comes from the driver's debounce work, half a second
    // after its probe: the shell waits for both, at most 100 rounds.
    let typec = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "i=0; while [ $i -lt 100 ] && ! { [ -e /sys/class/typec/port0-partner ] && [ -e /sys/class/typec/port1-partner ]; }; do i=$((i+1)); sleep 0.1; done; for e in /sys/class/typec/*; do basename $e; done",
    );
    eprintln!("== /sys/class/typec ==\n{typec}");
    let entries: Vec<&str> = typec.split_whitespace().collect();
    for entry in ["port0", "port0-partner", "port1", "port1-partner"] {
        assert!(
            entries.contains(&entry),
            "/sys/class/typec lacks {entry}: {entries:?}\n{}",
            machine.diagnostics()
        );
    }
    let roles = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for p in port0 port1; do echo $p $(cat /sys/class/typec/$p/data_role) $(cat /sys/class/typec/$p/power_role) $(cat /sys/class/typec/$p-partner/supports_usb_power_delivery); done",
    );
    eprintln!("== roles ==\n{roles}");
    for port in ["port0", "port1"] {
        let line = roles
            .lines()
            .find(|line| line.trim_start().starts_with(port))
            .unwrap_or_else(|| panic!("no roles of {port}\n{roles}"));
        assert!(line.contains("[host]"), "{port} is the data host: {line}");
        assert!(
            line.contains("[source]"),
            "{port} is the power source: {line}"
        );
        assert!(
            line.trim_end().ends_with(" no"),
            "the partner in {port} has no power delivery: {line}"
        );
    }
    let clients = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for d in /sys/bus/i2c/devices/0-00*; do echo $(basename $d) $(basename $(readlink $d/driver)); done; dmesg | grep -i -e tps6598x -e i2c -e typec",
    );
    eprintln!("== i2c clients and the kernel log ==\n{clients}");
    for client in ["0-0038 tps6598x", "0-003f tps6598x"] {
        assert!(
            clients.contains(client),
            "the I2C client {client} has no driver\n{clients}"
        );
    }
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined") || line.contains("this model does not know"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register, instruction or command: {undefined:#?}"
    );
    machine.quit();
}

/// The proof of row Z20 (E9, the seam "KVM in the guest starts a small
/// guest"): the 16K Linux at EL2 on `apple-m1` with KVM and the small guest
/// `kvm-guest` in its initramfs (`just asahi-z20` builds them and sets
/// `VMLAB_HV_TEST_APPLE_Z20_LINUX`), on 2 vCPUs. KVM initialises in VHE
/// mode, and `kvm-guest` runs its guest at EL1 under stage 2: the guest's
/// first fetch and its first read take translation faults of stage 2, its
/// first write to the page that logs its dirty pages a permission fault,
/// its access to an address that no memory slot holds two MMIO exits with
/// the value and the size, and its HVC the PSCI call that ends it. The
/// program checks every value and prints "kvm-guest: ok".
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, a 16K Linux with KVM and kvm-guest built from their pinned sources (just asahi-z20)"
)]
fn linux_kvm_runs_a_small_guest_under_stage_2_of_apple_m1() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z20_LINUX") else {
        eprintln!(
            "skipping the KVM guest of apple Z20: set VMLAB_HV_TEST_APPLE_Z20_LINUX (just asahi-z20)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z20-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 2, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    for line in [
        "CPU: All CPU(s) started at EL2",
        "VHE mode initialized successfully",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    for line in log.lines().filter(|line| line.contains("kvm [")) {
        eprintln!("{line}");
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    for round in 0..2 {
        let output = shell(&mut machine, &mut serial, &mut n, "/bin/kvm-guest 2>&1");
        eprintln!("== kvm-guest, round {round} ==\n{output}");
        for line in [
            "kvm-guest: mmio write 0x10000000, 8 bytes, 0x2b",
            "kvm-guest: mmio read 0x10000000, 8 bytes",
            "kvm-guest: dirty 0x1",
            "kvm-guest: ok",
        ] {
            assert!(
                output.contains(line),
                "kvm-guest did not print {line:?}\n{output}\n{}",
                machine.diagnostics()
            );
        }
    }
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register or instruction: {undefined:#?}"
    );
    machine.quit();
}

/// The U-Boot prompt of row Z5: m1n1 v1.9.9 with U-Boot as its payload
/// (`just asahi-z5` builds U-Boot from its pinned source and appends it
/// with the tree of the J274, as Asahi installs it, and sets
/// `VMLAB_HV_TEST_APPLE_UBOOT`), on the machine with `cpu_model =
/// "apple-m1"` at EL2. The test stops the autoboot with a key, and U-Boot's
/// `version` answers at its prompt.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and U-Boot built from their pinned sources (just asahi-z5)"
)]
fn m1n1_starts_u_boot_which_reaches_its_prompt_at_el2() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_UBOOT") else {
        eprintln!("skipping U-Boot of apple Z5: set VMLAB_HV_TEST_APPLE_UBOOT (just asahi-z5)");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z5-uboot-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    machine.wait_for("U-Boot 20");
    let mut serial = console_client(&console);
    // A key at the autoboot countdown, then until the prompt comes.
    loop {
        serial.write_all(b" ").unwrap();
        let log = machine.serial();
        if log.contains("=> ") {
            break;
        }
        if log.contains("Kernel panic") || machine.child.0.try_wait().unwrap().is_some() {
            panic!("no U-Boot prompt\n{}", machine.diagnostics());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!(
        "the U-Boot prompt after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    serial.write_all(b"\nversion\n").unwrap();
    let log = machine.wait_for_count("U-Boot 20", 2);
    eprintln!("== serial ==\n{log}");
    assert!(log.contains("Running in EL2"), "{}", machine.diagnostics());
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    for line in hv
        .lines()
        .filter(|line| line.contains("no device") || line.contains("Undefined"))
    {
        eprintln!("vmlab-hv: {line}");
    }
    machine.quit();
}

/// The proof of row Z8 at the seam: Linux with 16K pages, its ASC mailbox
/// driver, its RTKit library and the test driver of the test coprocessor
/// (`tests/asahi/vmlab-rtkit-test.c`), whose test tree names the
/// coprocessor at `map::TEST_ASC` (`just asahi-z8` builds it and sets
/// `VMLAB_HV_TEST_APPLE_Z8_LINUX`). Under `apple-m1` at 8 vCPUs the driver
/// starts the coprocessor's CPU and Linux's RTKit boots it: the hello with
/// version 12, the map, the service endpoints with their buffers, and an
/// entry of the coprocessor's system log that Linux prints. Its endpoint
/// echoes, and it comes back from idle, shutdown, quiesce and a stop and
/// start of its CPU (R5). The kernel log has no RTKit warning, and the
/// mailbox's interrupt counts in `/proc/interrupts`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the Linux of Z8 built from their pinned sources (just asahi-z8)"
)]
fn linux_rtkit_boots_the_test_coprocessor_which_comes_back_from_shutdown_and_restart() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z8_LINUX") else {
        eprintln!(
            "skipping the RTKit boot of apple Z8: set VMLAB_HV_TEST_APPLE_Z8_LINUX (just asahi-z8)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z8-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z8: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let log = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep -i -e rtkit -e mbox",
    );
    eprintln!("== the RTKit lines of the kernel log ==\n{log}");
    for step in [
        "boot",
        "idle and wake",
        "shutdown and wake",
        "quiesce and wake",
        "shutdown and a restart of the CPU",
    ] {
        assert!(
            log.contains(&format!(
                "vmlab rtkit test: {step}: running, endpoint 0x20 echoes"
            )),
            "the step {step:?} did not pass\n{log}\n{}",
            machine.diagnostics()
        );
    }
    assert!(log.contains("vmlab rtkit test: done"), "{log}");
    // A hello at the boot and after each loss of context: shutdown,
    // quiesce and the restart of the CPU. Idle keeps it.
    assert_eq!(
        log.matches("RTKit: Initializing (protocol version 12)")
            .count(),
        4,
        "{log}"
    );
    // The coprocessor's system log, read by Linux from the buffer it gave,
    // at each power-on of the AP's side.
    for count in 1..=5 {
        assert!(
            log.contains(&format!(
                "RTKit: syslog message: vmlab-hv: the test coprocessor is on ({count})"
            )),
            "no entry {count} of the system log\n{log}"
        );
    }
    for bad in [
        "failed",
        "Unknown",
        "unknown",
        "undiscovered",
        "not running",
        "crashed",
    ] {
        assert!(!log.contains(bad), "{bad:?} in the kernel log\n{log}");
    }
    let table = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    let (received, _) = interrupts(&table, "710008000.mbox-recv");
    eprintln!("== the mailbox in /proc/interrupts ==\n{table}");
    assert!(received > 0, "the mailbox's recv-not-empty counts\n{table}");
    machine.quit();
}

/// The 64 hex digits that follow `tag` in `text`, at its last occurrence.
fn tagged_sha256(text: &str, tag: &str) -> Option<String> {
    text.rmatch_indices(tag).find_map(|(at, _)| {
        let digits = text.get(at + tag.len()..at + tag.len() + 64)?;
        digits
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
            .then(|| digits.to_string())
    })
}

/// The proof of row Z14 at the seam: m1n1 v1.9.9 and a 16K Linux with the
/// DART, the DWC3 host and the drivers of the USB network functions,
/// appended to it with the test tree of the DWC3s and their DARTs (`just
/// asahi-z14` builds them and sets `VMLAB_HV_TEST_APPLE_Z14_LINUX`), on
/// `apple-m1` at EL2 with 2 vCPUs. The machine's NIC is a LAN7800 on the
/// stream attachment, a USB adapter in the first type C port, and the test
/// hosts the switch socket: the DHCP server and the TCP peer of
/// `vmlab_hv_tests::tcp_peer`. Both DWC3s bind, the xHCI core of the first
/// enumerates the adapter, busybox's udhcpc gets the lease, and busybox's
/// `nc` moves 100 MiB of the guest's randomness to the peer's sink and the
/// peer's 100 MiB source back, each with the same SHA-256 on both ends.
/// Every DMA of the controller goes through its first DART in a domain of
/// type DMA: RAM is at 32 GiB and the DART's aperture is 32 bits. No DART
/// reports a fault. It waits with no time limit of its own; `-w 5` is the
/// upload's `nc` time for its last reads after its input ends.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and a 16K Linux built from their pinned sources (just asahi-z14)"
)]
fn linux_gets_a_lease_and_moves_100_mib_each_way_through_a_usb_network_function_on_the_dwc3() {
    use vmlab_hv_tests::switch::{LEASE_IP, SERVER_IP};
    use vmlab_hv_tests::tcp_peer::{SINK_PORT, SOURCE_PORT, TcpPeer};
    const TRANSFER: usize = 100 << 20;
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z14_LINUX") else {
        eprintln!(
            "skipping the USB network function of apple Z14: set VMLAB_HV_TEST_APPLE_Z14_LINUX \
             (just asahi-z14)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z14-")
        .tempdir()
        .unwrap();
    let socket = dir.path().join("switch.sock");
    let peer = TcpPeer::bind(&socket, TRANSFER).expect("the test peer");
    let mac = vmlab_hv_tests::TEST_MAC
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(":");
    let nics = serde_json::json!([
        {"model": "lan7800", "mac": mac, "attachment": {"kind": "stream", "socket": socket}}
    ]);
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_devices(
        dir.path(),
        &boot,
        &console,
        2,
        &serde_json::json!([]),
        &nics,
        Some("apple-m1"),
    );
    let log = machine.wait_for("asahi init: shell");
    eprintln!("the shell after {:.1} s", started.elapsed().as_secs_f64());
    // m1n1 keeps the DWC3s of the test tree: the ADT names both.
    let m1n1 = log.split("Booting Linux").next().unwrap_or_default();
    let disabled: Vec<&str> = m1n1
        .lines()
        .filter(|line| line.contains("Disabling") && line.contains("usb@"))
        .collect();
    assert!(disabled.is_empty(), "m1n1 says {disabled:#?}");
    let mut serial = console_client(&console);
    let mut n = 0;
    let bound = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "while ! [ -e /sys/class/net/eth0 ]; do sleep 0.1; done; ls /sys/bus/platform/drivers/dwc3; cat /sys/class/net/eth0/address; basename $(readlink /sys/class/net/eth0/device/driver)",
    );
    eprintln!("== the DWC3s and the adapter ==\n{bound}");
    for word in ["382280000.usb", "502280000.usb", mac.as_str(), "lan78xx"] {
        assert!(
            bound.contains(word),
            "no {word}\n{bound}\n{}",
            machine.diagnostics()
        );
    }
    let lease = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "until udhcpc -i eth0 -n -q; do :; done",
    );
    eprintln!(
        "== udhcpc ==\n{lease}\nthe lease after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert!(
        lease.contains(&format!("eth0 has {LEASE_IP} from {SERVER_IP}")),
        "no lease\n{}",
        machine.diagnostics()
    );
    assert_eq!(
        peer.report().leased_to,
        Some(vmlab_hv_tests::TEST_MAC),
        "the lease went to the adapter's MAC"
    );

    // Up: 100 MiB of the guest's randomness to the sink.
    let sum = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "head -c {TRANSFER} /dev/urandom > /tmp/up; echo UPSUM=$(sha256sum /tmp/up | cut -c1-64)"
        ),
    );
    let up_sum = tagged_sha256(&sum, "UPSUM=").expect("the guest's sum");
    let up_start = Instant::now();
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("nc -w 5 {SERVER_IP} {SINK_PORT} < /tmp/up; rm /tmp/up"),
    );
    while peer.report().sunk.is_empty() {
        assert!(
            machine.child.0.try_wait().unwrap().is_none(),
            "the machine ended\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let up_secs = up_start.elapsed().as_secs_f64();
    let (up_len, up_peer_sum) = peer.report().sunk[0].clone();
    assert_eq!(up_len, TRANSFER as u64, "{:?}", peer.report());
    assert_eq!(up_peer_sum, up_sum, "the upload arrived intact");
    eprintln!(
        "up: {TRANSFER} bytes in {up_secs:.1} s ({:.2} MiB/s), sha256 {up_sum}",
        100.0 / up_secs
    );

    // Down: the peer's source to the guest.
    let down_start = Instant::now();
    let down = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "echo DOWNSUM=$(nc {SERVER_IP} {SOURCE_PORT} < /dev/null | sha256sum | cut -c1-64)"
        ),
    );
    let down_secs = down_start.elapsed().as_secs_f64();
    let down_sum = tagged_sha256(&down, "DOWNSUM=").expect("the guest's sum");
    assert_eq!(
        down_sum,
        peer.source_sha256(),
        "the download arrived intact\n{:?}",
        peer.report()
    );
    eprintln!(
        "down: {TRANSFER} bytes in {down_secs:.1} s ({:.2} MiB/s), sha256 {down_sum}",
        100.0 / down_secs
    );
    let report = peer.report();
    eprintln!("== the peer ==\n{report:?}");
    assert_eq!(report.bad_checksums, 0, "{report:?}");

    // Card #1555 (Z13's F3): the control socket unplugs the adapter and
    // plugs it back. The port controller's interrupt reaches the AIC
    // through pin 106 of the pin controller, so tipd drops the type C
    // partner of port 0 and registers it again, while the xHCI core drops
    // the adapter and enumerates it again; the adapter gets a lease again.
    let partners = "ls -d /sys/class/typec/*-partner 2>/dev/null | wc -l";
    let count = |text: &str| -> u64 {
        text.split_whitespace()
            .last()
            .and_then(|word| word.parse().ok())
            .unwrap_or(u64::MAX)
    };
    let before = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    let (hpm_before, _) = interrupts(&before, "0-0038");
    let both = shell(&mut machine, &mut serial, &mut n, partners);
    assert_eq!(count(&both), 2, "a partner in each port at boot\n{both}");
    let outcome = machine
        .control
        .call(Ctrl::DeviceDel {
            id: "typec0".into(),
        })
        .expect("device_del");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let gone = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "while [ -e /sys/class/net/eth0 ]; do sleep 0.1; done; \
             while [ $({partners}) != 1 ]; do sleep 0.1; done; echo UNPLUGGED"
        ),
    );
    assert!(gone.contains("UNPLUGGED"), "{gone}");
    eprintln!(
        "unplugged: eth0 and the partner of port 0 gone after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let outcome = machine
        .control
        .call(Ctrl::DeviceAdd {
            id: "typec0".into(),
            driver: "typec-adapter".into(),
            bus: None,
            hostbus: 0,
            hostaddr: 0,
            hostport: String::new(),
        })
        .expect("device_add");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let back = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "while ! [ -e /sys/class/net/eth0 ]; do sleep 0.1; done; \
             while [ $({partners}) != 2 ]; do sleep 0.1; done; \
             cat /sys/class/net/eth0/address; until udhcpc -i eth0 -n -q; do :; done"
        ),
    );
    eprintln!(
        "== the adapter plugged back ==\n{back}\nthe lease after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert!(back.contains(mac.as_str()), "the adapter came back\n{back}");
    assert!(
        back.contains(&format!("eth0 has {LEASE_IP} from {SERVER_IP}")),
        "no lease after the plug\n{back}"
    );
    let after = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    let (hpm_after, _) = interrupts(&after, "0-0038");
    eprintln!("== the port controller's interrupt ==\n{hpm_before} before, {hpm_after} after");
    assert!(
        hpm_after >= hpm_before + 2,
        "the port controller interrupted on the unplug and on the plug\n{after}"
    );
    let hotplug = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep -i -e 'USB disconnect' -e 'new high-speed' -e typec -e tps6598x -e cd321x",
    );
    eprintln!("== the kernel log of the plugs ==\n{hotplug}");
    assert!(hotplug.contains("USB disconnect"), "{hotplug}");

    // What the kernel says of the path, and its interrupts.
    let table = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    eprintln!("== /proc/interrupts ==\n{table}");
    // The bus numbers follow the order of the probes: any xHCI line.
    let (count, _) = interrupts(&table, "xhci-hcd:usb");
    assert!(count > 0, "the DWC3s took no interrupt\n{table}");
    let (faults, _) = interrupts(&table, "apple-dart fault handler");
    assert_eq!(faults, 0, "a DART fault\n{table}");
    let klog = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep -i -e dwc3 -e xhci -e 'usb ' -e lan78xx -e dart -e eth0 -e iommu",
    );
    eprintln!("== the kernel log ==\n{klog}");
    for line in [
        "xHCI Host Controller",
        "new high-speed USB device number",
        "Adding to iommu group",
    ] {
        assert!(klog.contains(line), "the kernel log lacks {line:?}\n{klog}");
    }
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined") || line.contains("this model does not know"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register, instruction or command: {undefined:#?}"
    );
    for line in hv.lines().filter(|line| line.contains("no device")) {
        eprintln!("vmlab-hv: {line}");
    }
    machine.quit();
}

/// The proof of row Z21 at the seam: m1n1 v1.9.9 and a 16K Linux with the
/// PCIe host, the DART and the tg3 driver (`scripts/asahi-linux.sh <dir>
/// <m1n1> z21` builds them; `VMLAB_HV_TEST_APPLE_Z21_LINUX` names the
/// Mach-O), on `apple-m1` at EL2 with 2 vCPUs. The machine's NIC is a
/// BCM57762 on the stream attachment, the Mac mini's Broadcom function
/// behind port 2 of the PCIe host, and the test hosts the switch socket:
/// the DHCP server and the TCP peer of `vmlab_hv_tests::tcp_peer`. m1n1
/// brings the port's link up, `pcie-apple` binds and enumerates the
/// function at 03:00.0, tg3 binds it with MSI and the MAC the ADT gives,
/// busybox's udhcpc gets the lease, and busybox's `nc` moves 100 MiB of
/// the guest's randomness to the peer's sink and the peer's 100 MiB source
/// back, each with the same SHA-256 on both ends. Every DMA of the function
/// goes through the port's DART in a domain of type DMA. No DART reports a
/// fault. It waits with no time limit of its own; `-w 5` is the upload's
/// `nc` time for its last reads after its input ends.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and a 16K Linux built from their pinned sources (asahi-linux.sh z21)"
)]
fn linux_gets_a_lease_and_moves_100_mib_each_way_through_the_broadcom_function_on_the_pcie_host() {
    use vmlab_hv_tests::switch::{LEASE_IP, SERVER_IP};
    use vmlab_hv_tests::tcp_peer::{SINK_PORT, SOURCE_PORT, TcpPeer};
    const TRANSFER: usize = 100 << 20;
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z21_LINUX") else {
        eprintln!(
            "skipping the Broadcom function of apple Z21: set VMLAB_HV_TEST_APPLE_Z21_LINUX \
             (asahi-linux.sh z21)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z21-")
        .tempdir()
        .unwrap();
    let socket = dir.path().join("switch.sock");
    let peer = TcpPeer::bind(&socket, TRANSFER).expect("the test peer");
    let mac = vmlab_hv_tests::TEST_MAC
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(":");
    let nics = serde_json::json!([
        {"model": "bcm57762", "mac": mac, "attachment": {"kind": "stream", "socket": socket}}
    ]);
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_devices(
        dir.path(),
        &boot,
        &console,
        2,
        &serde_json::json!([]),
        &nics,
        Some("apple-m1"),
    );
    let log = machine.wait_for("asahi init: shell");
    eprintln!("the shell after {:.1} s", started.elapsed().as_secs_f64());
    let m1n1 = log.split("Booting Linux").next().unwrap_or_default();
    let complaints: Vec<&str> = m1n1
        .lines()
        .filter(|line| line.to_lowercase().contains("pcie") && line.to_lowercase().contains("fail"))
        .collect();
    assert!(complaints.is_empty(), "m1n1 says {complaints:#?}");
    let mut serial = console_client(&console);
    let mut n = 0;
    let bound = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "while ! [ -e /sys/class/net/eth0 ]; do sleep 0.1; done; ls /sys/bus/pci/devices; \
         cat /sys/class/net/eth0/address; basename $(readlink /sys/class/net/eth0/device); \
         basename $(readlink /sys/class/net/eth0/device/driver); \
         cat /sys/class/net/eth0/device/vendor /sys/class/net/eth0/device/device",
    );
    eprintln!("== the PCI devices and the function ==\n{bound}");
    for word in ["0000:03:00.0", mac.as_str(), "tg3", "0x14e4", "0x1682"] {
        assert!(
            bound.contains(word),
            "no {word}\n{bound}\n{}",
            machine.diagnostics()
        );
    }
    let lease = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "until udhcpc -i eth0 -n -q; do :; done",
    );
    eprintln!(
        "== udhcpc ==\n{lease}\nthe lease after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert!(
        lease.contains(&format!("eth0 has {LEASE_IP} from {SERVER_IP}")),
        "no lease\n{}",
        machine.diagnostics()
    );
    assert_eq!(
        peer.report().leased_to,
        Some(vmlab_hv_tests::TEST_MAC),
        "the lease went to the function's MAC"
    );

    // Up: 100 MiB of the guest's randomness to the sink.
    let sum = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "head -c {TRANSFER} /dev/urandom > /tmp/up; echo UPSUM=$(sha256sum /tmp/up | cut -c1-64)"
        ),
    );
    let up_sum = tagged_sha256(&sum, "UPSUM=").expect("the guest's sum");
    let up_start = Instant::now();
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("nc -w 5 {SERVER_IP} {SINK_PORT} < /tmp/up; rm /tmp/up"),
    );
    while peer.report().sunk.is_empty() {
        assert!(
            machine.child.0.try_wait().unwrap().is_none(),
            "the machine ended\n{}",
            machine.diagnostics()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let up_secs = up_start.elapsed().as_secs_f64();
    let (up_len, up_peer_sum) = peer.report().sunk[0].clone();
    assert_eq!(up_len, TRANSFER as u64, "{:?}", peer.report());
    assert_eq!(up_peer_sum, up_sum, "the upload arrived intact");
    eprintln!(
        "up: {TRANSFER} bytes in {up_secs:.1} s ({:.2} MiB/s), sha256 {up_sum}",
        100.0 / up_secs
    );

    // Down: the peer's source to the guest.
    let down_start = Instant::now();
    let down = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "echo DOWNSUM=$(nc {SERVER_IP} {SOURCE_PORT} < /dev/null | sha256sum | cut -c1-64)"
        ),
    );
    let down_secs = down_start.elapsed().as_secs_f64();
    let down_sum = tagged_sha256(&down, "DOWNSUM=").expect("the guest's sum");
    assert_eq!(
        down_sum,
        peer.source_sha256(),
        "the download arrived intact\n{:?}",
        peer.report()
    );
    eprintln!(
        "down: {TRANSFER} bytes in {down_secs:.1} s ({:.2} MiB/s), sha256 {down_sum}",
        100.0 / down_secs
    );
    let report = peer.report();
    eprintln!("== the peer ==\n{report:?}");
    assert_eq!(report.bad_checksums, 0, "{report:?}");

    // What the kernel says of the path, and its interrupts.
    let table = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    eprintln!("== /proc/interrupts ==\n{table}");
    let (count, _) = interrupts(&table, "eth0");
    assert!(count > 0, "the function took no interrupt\n{table}");
    let (faults, _) = interrupts(&table, "apple-dart fault handler");
    assert_eq!(faults, 0, "a DART fault\n{table}");
    let klog = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep -i -e pcie -e pci -e tg3 -e dart -e eth0 -e iommu -e msi",
    );
    eprintln!("== the kernel log ==\n{klog}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    for line in hv
        .lines()
        .filter(|line| line.contains("apple/pcie") || line.contains("bcm57762"))
    {
        eprintln!("vmlab-hv: {line}");
    }
    for line in [
        "Link up on /soc/pcie@690000000/pci@2,0",
        "Adding to iommu group",
        "Tigon3 [partno(BCM57762)",
    ] {
        assert!(klog.contains(line), "the kernel log lacks {line:?}\n{klog}");
    }
    assert!(
        !klog.contains("Switching to INTx"),
        "tg3's test of MSI failed\n{klog}"
    );
    let msi = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "ls /sys/class/net/eth0/device/msi_irqs | wc -l",
    );
    assert!(
        msi.split_whitespace()
            .filter_map(|word| word.parse::<u64>().ok())
            .any(|count| count >= 1),
        "tg3 runs on INTx\n{msi}"
    );
    let undefined: Vec<&str> = hv
        .lines()
        .filter(|line| line.contains("Undefined") || line.contains("this model does not know"))
        .collect();
    assert!(
        undefined.is_empty(),
        "an undefined register, instruction or command: {undefined:#?}"
    );
    for line in hv.lines().filter(|line| line.contains("no device")) {
        eprintln!("vmlab-hv: {line}");
    }
    machine.quit();
}

/// The ANS2's disk of card Z11 in a description: the root image of
/// `asahi-linux.sh ... z11`, copied, or converted to qcow2 to carry the
/// snapshots.
fn nvme_disk(dir: &Path, root: &Path, qcow2: bool) -> serde_json::Value {
    let (path, format) = if qcow2 {
        let path = dir.join("nvme.qcow2");
        vmlab_disk::ops::convert(root, &path, None, None, None).unwrap();
        (path, "qcow2")
    } else {
        let path = dir.join("nvme.img");
        std::fs::copy(root, &path).unwrap();
        (path, "raw")
    };
    serde_json::json!([
        {"id": "vmlab-ans", "path": path, "format": format, "read_only": false,
         "vmstate": qcow2, "bus": "apple_nvme"}
    ])
}

/// The lines of the log of vmlab-hv that say a part is missing or that
/// the coprocessor reached outside its SART.
fn hv_complaints(machine: &Running) -> Vec<String> {
    std::fs::read_to_string(&machine.hv_log)
        .unwrap_or_default()
        .lines()
        .filter(|line| {
            line.contains("Undefined")
                || line.contains("outside the SART")
                || line.contains("is no command")
        })
        .map(String::from)
        .collect()
}

/// The proof of row Z11 for U-Boot: m1n1 v1.9.9 with U-Boot 2025.10 as its
/// payload (`VMLAB_HV_TEST_APPLE_UBOOT`, built by `just asahi-z11` or
/// `just asahi-z5`) on `apple-m1`, with the root image of the stage z11
/// (`VMLAB_HV_TEST_APPLE_Z11_ROOT`) as the ANS2's disk. U-Boot's
/// `nvme_apple` boots the coprocessor through RTKit and the SART, and
/// `nvme info`, `part list` and `ls` show the disk, its GPT partition and
/// a file of the root file system on it.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, U-Boot and the root image of stage z11 built from their pinned sources (just asahi-z11)"
)]
fn u_boot_lists_the_nvme_disk_of_the_ans2_and_its_partition() {
    let (Some(boot), Some(root)) = (
        input("VMLAB_HV_TEST_APPLE_UBOOT"),
        input("VMLAB_HV_TEST_APPLE_Z11_ROOT"),
    ) else {
        eprintln!(
            "skipping U-Boot on the ANS2 of apple Z11: set VMLAB_HV_TEST_APPLE_UBOOT and \
             VMLAB_HV_TEST_APPLE_Z11_ROOT (just asahi-z11)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z11-uboot-")
        .tempdir()
        .unwrap();
    let disks = nvme_disk(dir.path(), &root, false);
    let none = serde_json::json!([]);
    let console = dir.path().join("console.sock");
    let mut machine = Running::start_with_devices(
        dir.path(),
        &boot,
        &console,
        2,
        &disks,
        &none,
        Some("apple-m1"),
    );
    machine.wait_for("U-Boot 20");
    let mut serial = console_client(&console);
    loop {
        serial.write_all(b" ").unwrap();
        let log = machine.serial();
        if log.contains("=> ") {
            break;
        }
        if machine.child.0.try_wait().unwrap().is_some() {
            panic!("no U-Boot prompt\n{}", machine.diagnostics());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let from = machine.serial().len();
    // In pieces of 8 bytes: U-Boot's `serial_s5p` reads a byte only while
    // the count field of UFSTAT is not 0, and a full FIFO of 16 reads 0
    // there with only the full bit set, so a burst of 16 stalls its
    // console for good (finding F4 of Z11-REPORT.md).
    let line =
        b"\nsetenv m 1; nvme scan; nvme info; part list nvme 0; ls nvme 0:1 /etc; echo @@E${m}@@\n";
    for piece in line.chunks(8) {
        serial.write_all(piece).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = machine.wait_for("@@E1@@");
    let output = &log[from..];
    eprintln!("== U-Boot ==\n{output}");
    // `nvme info` names the vendor `nvme_apple` sets and the serial
    // number as the product; `part list` the GPT partition from LBA 2048;
    // `ls` the file in the root's `/etc`.
    for line in [
        "Vendor: Apple",
        "Prod: vmlab-ans",
        "Partition Type: EFI",
        "\"asahi-z11\"",
        "33   asahi-z11",
    ] {
        assert!(
            output.contains(line),
            "U-Boot's output lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    assert!(
        output.contains("0x00000800"),
        "the partition from LBA 2048\n{output}"
    );
    let complaints = hv_complaints(&machine);
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of row Z11 for Linux: m1n1 v1.9.9 and the 16K Linux of the
/// stage z11 (`VMLAB_HV_TEST_APPLE_Z11_LINUX`) on `apple-m1` at EL2, with
/// its root image (`VMLAB_HV_TEST_APPLE_Z11_ROOT`) as the ANS2's disk on
/// qcow2. Linux's `nvme-apple` boots the coprocessor and mounts its root
/// from `/dev/nvme0n1p1`. A file of random bytes is written and synced and
/// its checksum taken; a snapshot is saved while a loop writes to the disk,
/// a marker written after it, and the snapshot loaded: the marker is the
/// one before, the loop runs on, and the checksum holds. Then `reboot -f`
/// shuts the ANS2 down, the watchdog resets the machine, and after the
/// second boot the checksum and the marker hold.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, Linux and the root image of stage z11 built from their pinned sources (just asahi-z11)"
)]
fn linux_mounts_its_root_from_the_nvme_disk_of_the_ans2_which_keeps_a_checksum_and_a_snapshot() {
    let (Some(boot), Some(root)) = (
        input("VMLAB_HV_TEST_APPLE_Z11_LINUX"),
        input("VMLAB_HV_TEST_APPLE_Z11_ROOT"),
    ) else {
        eprintln!(
            "skipping Linux on the ANS2 of apple Z11: set VMLAB_HV_TEST_APPLE_Z11_LINUX and \
             VMLAB_HV_TEST_APPLE_Z11_ROOT (just asahi-z11)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z11-linux-")
        .tempdir()
        .unwrap();
    let disks = nvme_disk(dir.path(), &root, true);
    let none = serde_json::json!([]);
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_devices(
        dir.path(),
        &boot,
        &console,
        2,
        &disks,
        &none,
        Some("apple-m1"),
    );
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "the shell of the root on the ANS2 after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "RTKit: Initializing (protocol version 12)",
        "the NVMe coprocessor is on (1)",
        "nvme0n1: p1",
        "asahi z11: / is /dev/root ext4 rw",
        "asahi z11: the root file system of card Z11",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let model = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cat /sys/class/nvme/nvme0/model /sys/class/nvme/nvme0/serial",
    );
    assert!(
        model.contains("vmlab-hv ANS2") && model.contains("vmlab-ans"),
        "{model}"
    );
    let checksum = |machine: &mut Running, serial: &mut UnixStream, n: &mut u32| {
        let out = shell(machine, serial, n, "sha256sum /z11.bin");
        out.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string()
    };
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dd if=/dev/urandom of=/z11.bin bs=64k count=64 2>/dev/null; sync",
    );
    let sum = checksum(&mut machine, &mut serial, &mut n);
    assert_eq!(sum.len(), 64, "{sum}");

    // The snapshot under load: a loop that writes to the disk.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "(bytes=0; while dd if=/dev/urandom of=/load.bin bs=64k count=4 conv=fsync 2>/dev/null; \
         do bytes=$((bytes+262144)); echo $bytes > /next && mv /next /count || exit 1; done) & \
         echo $! > /tmp/loop; echo before > /mark; sync",
    );
    let outcome = machine
        .control
        .call(Ctrl::SnapshotSave {
            name: "load".into(),
        })
        .expect("snapshot_save");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let after = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo after > /mark; sync; cat /mark",
    );
    assert_eq!(after.trim(), "after");
    let outcome = machine
        .control
        .call(Ctrl::SnapshotLoad {
            name: "load".into(),
        })
        .expect("snapshot_load");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let back = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cat /mark; a=$(cat /count 2>/dev/null || echo 0); pid=$(cat /tmp/loop); \
         while kill -0 \"$pid\" 2>/dev/null; do \
         b=$(cat /count 2>/dev/null || echo 0); \
         if [ \"$b\" -gt \"$a\" ]; then echo the loop runs on; break; fi; sleep 0.1; done",
    );
    eprintln!("== after the load ==\n{back}");
    assert!(
        back.contains("before") && !back.contains("after") && back.contains("the loop runs on"),
        "{back}\n{}",
        machine.diagnostics()
    );
    assert_eq!(checksum(&mut machine, &mut serial, &mut n), sum);

    // A reboot: the driver shuts the ANS2 down, the watchdog resets.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "kill $(cat /tmp/loop); sync",
    );
    serial.write_all(b"reboot -f\n").unwrap();
    let log = machine.wait_for_count("asahi init: shell", 2);
    assert_eq!(log.matches("m1n1 v1.9.9").count(), 2, "m1n1 ran again");
    let second = &log[log.rfind("m1n1 v1.9.9").unwrap()..];
    assert!(
        second.contains("asahi z11: / is /dev/root ext4 rw"),
        "{}",
        machine.diagnostics()
    );
    assert_eq!(checksum(&mut machine, &mut serial, &mut n), sum);
    let mark = shell(&mut machine, &mut serial, &mut n, "cat /mark");
    assert_eq!(mark.trim(), "before");
    let table = shell(&mut machine, &mut serial, &mut n, "cat /proc/interrupts");
    eprintln!("== /proc/interrupts ==\n{table}");
    let (count, _) = interrupts(&table, "nvme-apple");
    assert!(count > 0, "the ANS2 took no interrupt\n{table}");
    let failed: Vec<String> = machine
        .serial()
        .lines()
        .filter(|line| {
            line.contains("Internal error")
                || ((line.contains("nvme") || line.contains("RTKit") || line.contains("sart"))
                    && (line.contains("fail")
                        || line.contains("error")
                        || line.contains("timeout")))
        })
        .map(String::from)
        .collect();
    assert!(failed.is_empty(), "{failed:#?}\n{}", machine.diagnostics());
    let complaints = hv_complaints(&machine);
    assert!(complaints.is_empty(), "{complaints:#?}");
    eprintln!("== serial ==\n{}", machine.serial());
    machine.quit();
}

/// The host's time in seconds since 1970.
fn host_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// The guest's time in seconds since 1970, from `date +%s`.
fn guest_seconds(machine: &mut Running, serial: &mut UnixStream, n: &mut u32) -> i64 {
    let text = shell(machine, serial, n, "date +%s");
    text.split_whitespace()
        .filter_map(|word| word.parse().ok())
        .next_back()
        .unwrap_or_else(|| panic!("no time in {text:?}"))
}

/// The proof of row Z12 at the seam: m1n1 and Linux 7.3.7 with 16K pages,
/// the drivers of the SPMI controller and the PMIC's NVMEM, and of the
/// SMC with its reboot, GPIO, RTC and hwmon children (`just asahi-z12`
/// builds it and sets `VMLAB_HV_TEST_APPLE_Z12_LINUX`), under `apple-m1`
/// at 8 vCPUs. Linux's RTC reads the SMC's `CLKM` and the PMIC's RTC
/// offset and sets the system clock at boot: the guest's `date` is the
/// host's time. A clock set one day ahead in the guest (`hwclock -w`
/// writes the offset into the PMIC over SPMI) comes back after the
/// reboot. `reboot -f` resets the machine through the SMC's `MBSE`, not
/// the watchdog, and m1n1 runs again; `poweroff -f` sets the PMIC's
/// shutdown flag and powers the machine off through `MBSE`: the process
/// of vmlab-hv ends with 0. The sensors of the hwmon driver read the
/// SMC's values, the GPIO driver finds its keys, and the kernel log has
/// no failed probe and no error of these drivers.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the Linux of Z12 built from their pinned sources (just asahi-z12)"
)]
fn linux_reboots_and_powers_off_through_the_smc_and_its_clock_is_the_host_clock() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z12_LINUX") else {
        eprintln!(
            "skipping the SMC of apple Z12: set VMLAB_HV_TEST_APPLE_Z12_LINUX (just asahi-z12)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z12-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z12: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let log = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "dmesg | grep -i -e smc -e spmi -e rtc -e nvmem -e hwmon -e gpio",
    );
    eprintln!("== the SPMI and SMC lines of the kernel log ==\n{log}");
    for line in [
        "Handling reboot and poweroff requests via SMC",
        "First GPIO key: gP00",
        "setting system clock to",
        "RTKit: syslog message: vmlab-hv: the SMC is on (1)",
    ] {
        assert!(
            log.contains(line),
            "{line:?} is not in the kernel log\n{log}\n{}",
            machine.diagnostics()
        );
    }
    for bad in [
        "failed",
        "Failed",
        "timed out",
        "Missing",
        "error",
        "crashed",
    ] {
        assert!(!log.contains(bad), "{bad:?} in the kernel log\n{log}");
    }
    // The guest's clock is the host's: set from the RTC at boot.
    let (host, guest) = (
        host_seconds(),
        guest_seconds(&mut machine, &mut serial, &mut n),
    );
    eprintln!("apple Z12: the guest says {guest}, the host {host}");
    assert!(
        (guest - host).abs() <= 5,
        "the guest clock {guest} is not the host clock {host}"
    );
    // The RTC itself, read again through the SMC.
    let rtc = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "hwclock -r -u; cat /sys/class/rtc/rtc0/since_epoch",
    );
    let since: i64 = rtc
        .split_whitespace()
        .filter_map(|word| word.parse().ok())
        .next_back()
        .unwrap_or_else(|| panic!("no RTC time in {rtc:?}"));
    assert!((since - host_seconds()).abs() <= 5, "{rtc}");
    // The sensors of the Mac mini, from the SMC's keys.
    let sensors = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for f in /sys/class/hwmon/hwmon*/*_input /sys/class/hwmon/hwmon*/*_label; do echo $f $(cat $f); done",
    );
    eprintln!("== the sensors ==\n{sensors}");
    for (what, value) in [("temp", "42000"), ("temp", "38000"), ("fan1_input", "1700")] {
        assert!(
            sensors
                .lines()
                .any(|line| line.contains(what) && line.ends_with(&format!(" {value}"))),
            "no {what} of {value}\n{sensors}"
        );
    }
    assert!(sensors.contains("WiFi/BT Module Temp"), "{sensors}");

    // A clock set a day ahead, written to the RTC: the PMIC keeps the
    // offset across the reboot, which goes through the SMC.
    let ahead = host_seconds() + 86_400;
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("date -s @{ahead} && hwclock -w -u"),
    );
    serial.write_all(b"reboot -f\n").unwrap();
    let log = machine.wait_for_count("asahi init: shell", 2);
    assert_eq!(log.matches("m1n1 v1.9.9").count(), 2, "m1n1 ran again");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(
        hv.contains("the SMC restarts the machine"),
        "the reset came from the SMC\n{hv}"
    );
    assert!(
        !hv.contains("the watchdog bit"),
        "not from the watchdog\n{hv}"
    );
    // The same connection: the serial socket takes one client, and the
    // reset keeps it.
    let guest = guest_seconds(&mut machine, &mut serial, &mut n);
    let expected = host_seconds() + 86_400;
    eprintln!("apple Z12: after the reboot the guest says {guest}, a day ahead is {expected}");
    assert!(
        (guest - expected).abs() <= 10,
        "the clock set in the guest did not survive the reboot: {guest} against {expected}"
    );
    // Back to the host's time, then power off.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("date -s @{} && hwclock -w -u", host_seconds()),
    );
    serial.write_all(b"poweroff -f\n").unwrap();
    let status = loop {
        if let Some(status) = machine.child.0.try_wait().unwrap() {
            break status;
        }
        if machine.serial().contains("Kernel panic") {
            panic!("the guest kernel panicked\n{}", machine.diagnostics());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    assert!(
        status.success(),
        "a guest power-off exits 0: {status}\n{}",
        machine.diagnostics()
    );
    assert!(
        hv.contains("the SMC powers the machine off"),
        "the power-off came from the SMC\n{hv}"
    );
    for line in hv.lines().filter(|line| {
        line.contains("no device") || line.contains("Undefined") || line.contains("smc")
    }) {
        eprintln!("vmlab-hv: {line}");
    }
    assert!(
        !hv.contains("smc: message"),
        "the SMC refused a message\n{hv}"
    );
    guest_serial::assert_no_call_traces(&machine.serial());
}

#[test]
fn a_guest_call_trace_fails_the_serial_check() {
    guest_serial::assert_no_call_traces("[    1.000000] booted\r\n# echo Call trace:\r\n");
    for header in [
        "Call trace:",
        "[    2.000000] Call trace (EL1):",
        "\x1b[0;21;33mCall trace:\x1b[0m",
    ] {
        let serial = format!("{header}\r\n[    2.000001]  dump_backtrace+0x0/0x100\r\n");
        assert!(std::panic::catch_unwind(|| guest_serial::assert_no_call_traces(&serial)).is_err());
    }
}

/// One frame of the native frame protocol on a new connection, which
/// starts with the whole screen: its width, its height and its pixels as
/// XRGB8888, and whether it is the placeholder.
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

/// The text of a screenshot as `tesseract` reads it, lower case with every
/// run of other characters one space. The image is doubled in both
/// directions first: the console's 8 x 16 font is small for it.
fn screen_words(width: u32, height: u32, pixels: &[u8]) -> String {
    let (w, h) = (width * 2, height * 2);
    let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let i = ((y / 2) * width + x / 2) as usize * 4;
            let sum = u16::from(pixels[i]) + u16::from(pixels[i + 1]) + u16::from(pixels[i + 2]);
            pgm.push(255 - (sum / 3) as u8);
        }
    }
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "--psm", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("tesseract reads the screen (just asahi-z17 needs it)");
    child.stdin.take().unwrap().write_all(&pgm).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    words(&String::from_utf8_lossy(&result.stdout))
}

/// The `Phys` of the input device whose name has `name` in
/// `/proc/bus/input/devices`.
/// The serial shell's lines end in "\r\n", so the device's block is found
/// by its lines and not by the blank line between blocks.
fn input_phys<'a>(devices: &'a str, name: &str) -> Option<&'a str> {
    devices
        .lines()
        .skip_while(|l| !(l.starts_with("N: ") && l.contains(name)))
        .skip(1)
        .take_while(|l| !l.starts_with("N: "))
        .find_map(|l| l.strip_prefix("P: Phys="))
        .map(str::trim)
}

/// Lower case, with every run of other characters one space.
fn words(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text that the test writes to the text console. `tesseract` reads a
/// "v" of the console's font as "u": the words have none.
const Z17_TEXT: [&str; 2] = [
    "the boot framebuffer of the apple machine",
    "shows the text console of linux",
];

/// The proof of row Z17 (N23 and N19, the seam "a screenshot of the text
/// console matches the text, and keys typed through the control socket
/// arrive"): m1n1 v1.9.9 and the 16K Linux of the stage z17 (`just
/// asahi-z17` builds them and sets `VMLAB_HV_TEST_APPLE_Z17_LINUX`), on
/// `apple-m1` at EL2 with 2 vCPUs, the boot framebuffer as the display, and
/// a USB keyboard and a tablet behind one hub in the first type C port. m1n1 makes the
/// framebuffer of the video record a `simple-framebuffer`, Linux puts its
/// text console on it, and a screenshot read with `tesseract` holds the
/// lines that the serial shell writes to the console. The control socket
/// names the input of the display socket, where the keys of `touch
/// /tmp/z17keys` and Enter, typed at a shell on the console, make the file,
/// and a pointer movement and a click reach the tablet's event device.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, a 16K Linux built from their pinned sources and tesseract (just asahi-z17)"
)]
fn the_text_console_shows_on_the_boot_framebuffer_and_keys_typed_on_the_usb_keyboard_arrive() {
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    use vmlab_hv_proto::control::Capability;
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z17_LINUX") else {
        eprintln!(
            "skipping the boot framebuffer of apple Z17: set VMLAB_HV_TEST_APPLE_Z17_LINUX (just asahi-z17)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z17-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
        "usb_keyboard": true,
        "tablet": {"bus": 0, "device": 0, "function": 0},
    });
    let started = Instant::now();
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        2,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    for capability in [Capability::Display, Capability::Input] {
        assert!(
            machine.control.has_capability(capability),
            "{:?}",
            machine.control.capabilities()
        );
    }
    let display = dir.path().join("display.sock");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "the shell came after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let m1n1 = log.split("Booting Linux").next().unwrap_or_default();
    let fdt = m1n1
        .lines()
        .find(|line| line.contains("FDT: framebuffer@"))
        .unwrap_or_else(|| panic!("m1n1 made no framebuffer\n{}", machine.diagnostics()));
    eprintln!("m1n1: {fdt}");
    for line in [
        "simple-framebuffer",
        "Console: switching to colour frame buffer device 128x48",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    // The keyboard and the tablet on the first DWC3, as the USB HID
    // driver names them, each with its event device.
    let devices = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "i=0; while [ $i -lt 100 ] && [ $(grep -c 'QEMU USB' /proc/bus/input/devices) -lt 2 ]; do i=$((i+1)); sleep 0.1; done; cat /proc/bus/input/devices",
    );
    eprintln!("== /proc/bus/input/devices ==\n{devices}");
    for name in ["QEMU USB Keyboard", "QEMU USB Tablet"] {
        assert!(
            devices.contains(name),
            "no {name} in /proc/bus/input/devices\n{devices}"
        );
    }
    // Both behind one hub in the second USB 2 root port (F2 of the Z17
    // report): ports 1 and 2 of that hub.
    for (name, path) in [("Keyboard", "-2.1/input0"), ("Tablet", "-2.2/input0")] {
        assert!(
            input_phys(&devices, name).is_some_and(|phys| phys.ends_with(path)),
            "the {name} is not on {path}\n{devices}"
        );
    }
    // The tablet's event device, by its name in sysfs.
    let events = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for e in /sys/class/input/event*; do echo $(basename $e) $(cat $e/device/name); done",
    );
    let tablet = events
        .lines()
        .find(|line| line.contains("Tablet"))
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or_else(|| panic!("the tablet has no event device\n{events}"))
        .to_string();

    // The text on the console, from a clear screen at its top left.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "printf '\\033[2J\\033[H{}\\n{}\\n' > /dev/tty1",
            Z17_TEXT[0], Z17_TEXT[1]
        ),
    );
    let mut last = String::new();
    let (width, height) = loop {
        let (width, height, pixels, placeholder) = screenshot(&display);
        if !placeholder {
            let seen = screen_words(width, height, &pixels);
            if Z17_TEXT.iter().all(|line| seen.contains(&words(line))) {
                eprintln!("the console, {width}x{height}: {seen}");
                break (width, height);
            }
            if seen != last {
                eprintln!("the console, {width}x{height}: {seen}");
                last = seen;
            }
        }
        if machine.child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended\n{}", machine.diagnostics());
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    assert_eq!((width, height), (1024, 768));

    // A shell on the console, which the keys of the USB keyboard reach.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "setsid sh -c 'exec sh </dev/tty1 >/dev/tty1 2>&1' & sleep 1",
    );
    let keys =
        Display::connect(&display, Capabilities(Capabilities::INPUT)).expect("the display socket");
    let mut typed = vec![
        "t", "o", "u", "c", "h", "spc", "slash", "t", "m", "p", "slash",
    ];
    typed.extend(["z", "1", "7", "k", "e", "y", "s", "ret"]);
    for qcode in typed {
        for down in [true, false] {
            keys.send(&Message::Key {
                qcode: qcode.into(),
                down,
            })
            .unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let file = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "i=0; while [ $i -lt 100 ] && [ ! -e /tmp/z17keys ]; do i=$((i+1)); sleep 0.1; done; ls /tmp",
    );
    assert!(
        file.contains("z17keys"),
        "the keys did not make the file: {file}\n{}",
        machine.diagnostics()
    );

    // A movement and a click of the tablet reach its event device: each
    // event is 24 bytes on arm64.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("cat /dev/input/{tablet} > /tmp/tablet & sleep 1"),
    );
    for (x, y) in [(100, 200), (512, 384)] {
        keys.send(&Message::PointerAbs {
            x,
            y,
            width: 1024,
            height: 768,
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    for mask in [1, 0] {
        keys.send(&Message::Buttons { mask }).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let bytes = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "i=0; while [ $i -lt 100 ] && [ $(wc -c < /tmp/tablet) -lt 120 ]; do i=$((i+1)); sleep 0.1; done; wc -c < /tmp/tablet",
    );
    let bytes: u64 = bytes.trim().parse().unwrap_or(0);
    eprintln!("the tablet's event device read {bytes} bytes");
    assert!(
        bytes >= 120 && bytes.is_multiple_of(24),
        "the tablet's events: {bytes} bytes\n{}",
        machine.diagnostics()
    );
    drop(keys);
    let complaints = hv_complaints(&machine);
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of row Z24 at the seam: the fork kernel of Z23 with the
/// fork's J274 tree that keeps the alias `dcp`, the DCP's node, its
/// mailbox and its DART (`just asahi-z24` builds it and sets
/// `VMLAB_HV_TEST_APPLE_Z24_LINUX`), under `apple-m1` at 8 vCPUs. m1n1
/// locks `dart-disp0`, finds the display memory of the ADT in both DARTs
/// and writes it into `/reserved-memory` with `apple,firmware-compat =
/// 13.5.0` on the DCP; Linux reports `disp0_dart` locked, binds
/// `apple-dcp`, and boots its RTKit through the DCP's mailbox and DART,
/// to the coprocessor's line in its system log. Its AFK endpoints answer
/// since card Z28, whose seam proves them.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the fork kernel of Z24 built from their pinned sources (just asahi-z24)"
)]
fn the_dcp_binds_and_boots_its_rtkit_behind_the_display_darts_and_memory_of_the_boot_stage() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z24_LINUX") else {
        eprintln!(
            "skipping the DCP of apple Z24: set VMLAB_HV_TEST_APPLE_Z24_LINUX (just asahi-z24)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z24-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z24: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    // m1n1: both DARTs from the Linux tree with their tables kept, the
    // display's locked.
    for line in [
        "OS FW version: 13.5 (iBoot-8422.141.2)",
        "dart: dart iommu@23130c000 at 0x23130c000 is a t8020",
        "dart: dart iommu@231304000 at 0x231304000 is a t8020 (locked)",
        // The DCP's second boot: m1n1 boots it first and sets the
        // display's mode (card Z29, I12).
        "RTKit: syslog message: vmlab-hv: the DCP is on (2)",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    assert!(!log.contains("no mapping found"), "{log}");
    assert!(!log.contains("is not continuously mapped"), "{log}");
    let locked = log
        .lines()
        .find(|line| line.contains("231304000.iommu") && line.contains("DART ["))
        .unwrap_or_default();
    assert!(
        locked.contains("locked: 1"),
        "disp0_dart: {locked:?}\n{log}"
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let tree = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cd /sys/firmware/devicetree/base; ls -1 reserved-memory | cat; for node in dcp@231c00000 mbox@231c08000 iommu@23130c000 iommu@231304000; do echo \"$node $(cat soc/$node/status 2>/dev/null || echo okay)\"; done; echo compat $(od -An -tx1 soc/dcp@231c00000/apple,firmware-compat); cat reserved-memory/framebuffer@*/compatible; echo; cd /",
    );
    eprintln!("== the tree that Linux got ==\n{tree}");
    for prefix in [
        "dcp_data@",
        "region57@",
        "region94@",
        "region95@",
        "framebuffer@",
    ] {
        assert!(
            tree.lines().any(|got| got.starts_with(prefix)),
            "{prefix}\n{tree}"
        );
    }
    for line in [
        "dcp@231c00000 okay",
        "mbox@231c08000 okay",
        "iommu@23130c000 okay",
        "iommu@231304000 okay",
        "compat 00 00 00 0d 00 00 00 05 00 00 00 00",
    ] {
        assert!(
            tree.lines().any(|got| got.trim_end_matches('\0') == line),
            "{line:?}\n{tree}"
        );
    }
    assert!(tree.contains("framebuffer"), "{tree}");
    let driver = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "ls -1 /sys/bus/platform/drivers/apple-dcp /sys/bus/platform/drivers/apple-dart | cat",
    );
    eprintln!("== the drivers ==\n{driver}");
    for device in ["231c00000.dcp", "231304000.iommu", "23130c000.iommu"] {
        assert!(
            driver.lines().any(|got| got == device),
            "{device}\n{driver}"
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of row Z25 at the seam, on the input of Z24: the DCP serves
/// IOMFB on its endpoint `0x37`. Linux's `apple-dcp` gives it the shared
/// memory, holds the boot of 13.5 with it, prints "DCP booted" and
/// `is_main_display: 0`, and no longer waits for the DCP to be ready; DRM
/// counts the connector `HDMI-A-1` connected, with the three modes of the
/// display of ours (`iomfb::MODES`) and 1024x768 preferred.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the fork kernel of Z24 built from their pinned sources (just asahi-z25)"
)]
fn the_dcp_boots_iomfb_and_hdmi_a_1_is_connected_with_the_modes_of_ours() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z24_LINUX") else {
        eprintln!(
            "skipping IOMFB of apple Z25: set VMLAB_HV_TEST_APPLE_Z24_LINUX (just asahi-z25)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z25-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z25: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "DCP booted",
        "DCP is_main_display: 0",
        "dcp_hotplug() connected:1 valid_mode:0 nr_modes:3",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    assert!(!log.contains("not ready"), "{log}");
    assert!(!log.contains("received unknown callback"), "{log}");
    // DRM probes the connector when it is asked: the write of `detect`
    // to its status asks.
    let mut serial = console_client(&console);
    let mut n = 0;
    let drm = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for c in /sys/class/drm/card*-HDMI-A-1; do echo detect > $c/status; echo \"${c##*/} $(cat $c/status)\"; cat $c/modes; done; dmesg | grep -i dcp | cat",
    );
    eprintln!("== DRM ==\n{drm}");
    let mut lines = drm.lines().map(str::trim).filter(|line| !line.is_empty());
    let connector = lines.next().unwrap_or_default();
    assert!(
        connector.ends_with("-HDMI-A-1 connected"),
        "{connector:?}\n{drm}"
    );
    let modes: Vec<&str> = lines.take(3).collect();
    assert_eq!(
        modes.first().copied(),
        Some("1024x768"),
        "the preferred mode first\n{drm}"
    );
    let mut sorted = modes.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, ["1024x768", "1280x720", "1920x1080"], "{drm}");
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The text that the test of row Z26 writes to the console, and the line
/// that it writes after the snapshot. No word has a "v" (see
/// [`Z17_TEXT`]).
const Z26_TEXT: [&str; 2] = [
    "the display coprocessor of the apple machine",
    "shows the text console on its own swaps",
];
const Z26_AFTER: &str = "this line is written after the snapshot";

/// A screenshot whose text holds each of `lines`, polled once a second:
/// its width, height and pixels.
fn screen_with(machine: &mut Running, display: &Path, lines: &[&str]) -> (u32, u32, Vec<u8>) {
    let mut last = String::new();
    loop {
        let (width, height, pixels, placeholder) = screenshot(display);
        if !placeholder {
            let seen = screen_words(width, height, &pixels);
            if lines.iter().all(|line| seen.contains(&words(line))) {
                eprintln!("the console, {width}x{height}: {seen}");
                return (width, height, pixels);
            }
            if seen != last {
                eprintln!("the console, {width}x{height}: {seen}");
                last = seen;
            }
        }
        if machine.child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended\n{}", machine.diagnostics());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The proof of row Z26 at the seam (I6 steps 4 and 5, I13): the fork
/// with DRM's fbdev emulation and USB HID, and a tree whose first type C
/// port is z17's generic DWC3 (`just asahi-z26` builds it and sets
/// `VMLAB_HV_TEST_APPLE_Z26_LINUX`), under `apple-m1` at 8 vCPUs with the
/// boot framebuffer as the display and a USB keyboard and tablet. The
/// command line asks for 1280x720, which is not the boot framebuffer's
/// 1024x768: the driver sets that mode through `A412`, puts fbdev's buffer
/// on the DCP's primary surface with its swaps, and the frame of the
/// display becomes the DCP's at the mode's size, the text console on
/// `appledrm` in it. A snapshot is saved, other text written, and the
/// snapshot loaded: the screenshot holds the first text again. Then the
/// keys of `touch /tmp/z26keys` and Enter, typed at a shell on the
/// console, make the file.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of Z26 built from their pinned sources and tesseract (just asahi-z26)"
)]
fn the_dcp_sets_the_mode_shows_the_console_on_appledrm_and_a_snapshot_restores_the_picture() {
    use vmlab_hv_display::{Capabilities, Client as Display, Message};
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z26_LINUX") else {
        eprintln!(
            "skipping the frame of the DCP of apple Z26: set VMLAB_HV_TEST_APPLE_Z26_LINUX (just asahi-z26)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z26-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    // The disk that holds the snapshot's machine state, as row Z5's.
    let disk = dir.path().join("state.qcow2");
    vmlab_disk::ops::create_qcow2(&disk, 16 << 20, None, None).unwrap();
    let disks = serde_json::json!([
        {"id": "state", "path": disk, "format": "qcow2", "read_only": false, "vmstate": true}
    ]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
        "usb_keyboard": true,
        "tablet": {"bus": 0, "device": 0, "function": 0},
    });
    let started = Instant::now();
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &disks,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let display = dir.path().join("display.sock");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z26: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "DCP booted",
        "set_digital_out_mode(color:1 timing:2)",
        "set_digital_out_mode finished",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    for line in [
        "swap failed",
        "swap_clear failed",
        "set_digital_out_mode timed out",
        "received unknown callback",
    ] {
        assert!(!log.contains(line), "the log has {line:?}\n{log}");
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let fb = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cat /sys/class/graphics/fb0/name /sys/class/graphics/fb0/virtual_size",
    );
    eprintln!("== fb0 ==\n{fb}");
    assert!(fb.contains("drmfb"), "fb0 is DRM's: {fb}");
    assert!(fb.contains("1280,720"), "fb0 is in the mode set: {fb}");

    // The text on the console, from a clear screen at its top left.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "printf '\\033[2J\\033[H{}\\n{}\\n' > /dev/tty1",
            Z26_TEXT[0], Z26_TEXT[1]
        ),
    );
    let (width, height, _) = screen_with(&mut machine, &display, &Z26_TEXT);
    assert_eq!((width, height), (1280, 720), "the frame is in the mode set");

    // The snapshot restores the picture.
    let outcome = machine
        .control
        .call(Ctrl::SnapshotSave {
            name: "picture".into(),
        })
        .expect("snapshot_save");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("printf '\\033[2J\\033[H{Z26_AFTER}\\n' > /dev/tty1"),
    );
    screen_with(&mut machine, &display, &[Z26_AFTER]);
    let outcome = machine
        .control
        .call(Ctrl::SnapshotLoad {
            name: "picture".into(),
        })
        .expect("snapshot_load");
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
    let (width, height, pixels) = screen_with(&mut machine, &display, &Z26_TEXT);
    assert_eq!((width, height), (1280, 720));
    assert!(
        !screen_words(width, height, &pixels).contains(&words(Z26_AFTER)),
        "the line written after the snapshot is gone"
    );

    // A shell on the console, which the keys of the USB keyboard reach.
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "setsid sh -c 'exec sh </dev/tty1 >/dev/tty1 2>&1' & sleep 1",
    );
    let keys =
        Display::connect(&display, Capabilities(Capabilities::INPUT)).expect("the display socket");
    let mut typed = vec![
        "t", "o", "u", "c", "h", "spc", "slash", "t", "m", "p", "slash",
    ];
    typed.extend(["z", "2", "6", "k", "e", "y", "s", "ret"]);
    for qcode in typed {
        for down in [true, false] {
            keys.send(&Message::Key {
                qcode: qcode.into(),
                down,
            })
            .unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let file = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "i=0; while [ $i -lt 100 ] && [ ! -e /tmp/z26keys ]; do i=$((i+1)); sleep 0.1; done; ls /tmp",
    );
    assert!(
        file.contains("z26keys"),
        "the keys did not make the file: {file}\n{}",
        machine.diagnostics()
    );
    drop(keys);
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// A line written to the console after `apple-drm` is bound again.
const Z27_TEXT: &str = "this line is written after the driver is bound again";

/// The first screenshot of `display` that is black from edge to edge, at
/// its size.
fn screen_black(machine: &mut Running, display: &Path) -> (u32, u32) {
    loop {
        let (width, height, pixels, placeholder) = screenshot(display);
        if !placeholder && pixels.chunks(4).all(|pixel| pixel[..3] == [0; 3]) {
            eprintln!("the display is black, {width}x{height}");
            return (width, height);
        }
        if machine.child.0.try_wait().unwrap().is_some() {
            panic!("the machine ended\n{}", machine.diagnostics());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The proof of row Z27 at the seam (I7, R5), on the input of Z26 (`just
/// asahi-z27`): the text console on `appledrm` at 1280x720 as Z26 shows
/// it. DPMS off through fbdev's `blank` (the driver's `iomfb_poweroff`:
/// the clear swap, `A467`, `A457`, `A472` with 0) makes the display black;
/// DPMS on (`A410`, `A441`, `A472` with 1) brings the text back. Then
/// `apple-drm` is unbound, which powers the DCP off and shuts IOMFB and
/// AFK down, and bound again, which makes a new RTKit instance whose wake
/// finds the DCP on: the DCP starts RTKit again with `HELLO`, the driver
/// boots IOMFB again, finds the display in the mode it left, and the text
/// written to the console after the bind is in the picture, at 1280x720.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of Z26 built from their pinned sources and tesseract (just asahi-z27)"
)]
fn dpms_and_an_unbind_and_bind_of_appledrm_each_return_the_picture() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z26_LINUX") else {
        eprintln!(
            "skipping the power of the DCP of apple Z27: set VMLAB_HV_TEST_APPLE_Z26_LINUX (just asahi-z27)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z27-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let display = dir.path().join("display.sock");
    let log = machine.wait_for("asahi init: shell");
    assert!(log.contains("DCP booted"), "{}", machine.diagnostics());
    let mut serial = console_client(&console);
    let mut n = 0;
    let text = format!(
        "printf '\\033[2J\\033[H{}\\n{}\\n' > /dev/tty1",
        Z26_TEXT[0], Z26_TEXT[1]
    );
    shell(&mut machine, &mut serial, &mut n, &text);
    let (width, height, _) = screen_with(&mut machine, &display, &Z26_TEXT);
    assert_eq!((width, height), (1280, 720));

    // DPMS off and on.
    let offs = machine.serial().matches("dcp_poweroff() done").count();
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo 4 > /sys/class/graphics/fb0/blank",
    );
    machine.wait_for_count("dcp_poweroff() done", offs + 1);
    assert_eq!(screen_black(&mut machine, &display), (1280, 720));
    let ons = machine.serial().matches("dcp_poweron() starting").count();
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo 0 > /sys/class/graphics/fb0/blank",
    );
    machine.wait_for_count("dcp_poweron() starting", ons + 1);
    let (width, height, _) = screen_with(&mut machine, &display, &Z26_TEXT);
    assert_eq!((width, height), (1280, 720), "DPMS on returns the picture");

    // The unbind and the bind of apple-drm.
    let booted = machine.serial().matches("DCP booted").count();
    let unbound = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo soc:display-subsystem > /sys/bus/platform/drivers/apple-drm/unbind; ls /sys/class/graphics",
    );
    assert!(!unbound.contains("fb0"), "fb0 is gone: {unbound}");
    assert_eq!(screen_black(&mut machine, &display), (1280, 720));
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo soc:display-subsystem > /sys/bus/platform/drivers/apple-drm/bind",
    );
    machine.wait_for_count("DCP booted", booted + 1);
    let fb = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "while [ ! -e /sys/class/graphics/fb0/virtual_size ]; do sleep 0.1; done; cat /sys/class/graphics/fb0/name /sys/class/graphics/fb0/virtual_size",
    );
    assert!(fb.contains("drmfb") && fb.contains("1280,720"), "{fb}");
    let text = format!("printf '\\033[2J\\033[H{Z27_TEXT}\\n' > /dev/tty1");
    shell(&mut machine, &mut serial, &mut n, &text);
    let (width, height, _) = screen_with(&mut machine, &display, &[Z27_TEXT]);
    assert_eq!((width, height), (1280, 720), "the bind returns the picture");

    let log = machine.serial();
    for line in [
        "Failed to boot RTKit",
        "already exists",
        "copy_edid failed",
        "Timed out shutting down AFK",
        "wait for power timed out",
        "setPowerState(0) timeout",
        "swap failed",
        "swap_clear failed",
        "set_digital_out_mode timed out",
        "received unknown callback",
    ] {
        assert!(!log.contains(line), "the log has {line:?}\n{log}");
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{log}");
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The page flips that the compositor of row Z30 makes before it holds
/// the display.
const Z30_FLIPS: usize = 240;

/// The DCP's swaps in `log` (card Z30), from its debug lines: the mask of
/// each `A408` it took, and how many swaps completed with `D589`.
fn dcp_swaps(log: &str) -> (Vec<u32>, usize) {
    let (mut masks, mut completed) = (Vec::new(), 0);
    for line in log.lines() {
        let Some(at) = line.find(": swap ") else {
            continue;
        };
        let mut words = line[at + ": swap ".len()..].split_whitespace();
        if words.next().and_then(|id| id.parse::<u32>().ok()).is_none() {
            continue;
        }
        match words.next() {
            Some(word) if word.starts_with("completes") => completed += 1,
            Some(word) if word.starts_with("0x") => {
                let hex: String = word[2..]
                    .chars()
                    .take_while(char::is_ascii_hexdigit)
                    .collect();
                let mask = u32::from_str_radix(&hex, 16);
                masks.push(mask.unwrap_or_else(|_| panic!("a swap's mask in {line:?}")));
            }
            _ => {}
        }
    }
    (masks, completed)
}

/// The pixel at (`x`, `y`) of an XRGB8888 screenshot `width` wide, as
/// red, green and blue.
fn rgb_at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [pixels[i + 2], pixels[i + 1], pixels[i]]
}

/// Whether each channel of `got` is within 2 of `want`.
fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2)
}

/// Every callback that the DCP's model can make (phase macos-m1, card YC2
/// of MC16): the services, the boot and the power, the dictionaries and
/// hotplug, what a firmware publishes, and the end of a swap. The order is
/// ours (mark D): no text records a firmware's (YU4).
const DCP_FULL_LIST: [&str; 36] = [
    "D108", "D109", "D110", "D111", "D112", "D113", "D100", "D206", "D207", "D121", "D122", "D574",
    "D120", "D000", "D001", "D577", "D126", "D127", "D128", "D576", "D552", "D561", "D563", "D565",
    "D567", "D102", "D104", "D107", "D413", "D414", "D415", "D404", "D406", "D300", "D002", "D589",
];

/// How often the AP acked the callback `tag` in `log`, from the DCP's
/// debug lines.
fn dcp_acked(log: &str, tag: &str) -> usize {
    log.lines()
        .filter(|line| line.contains(&format!(": {tag} ")) && line.contains(" acked: "))
        .count()
}

/// The proof of row YC2 of MC16 at the seam (phase macos-m1): the desktop
/// of row Z30 with the full list on. Linux has a handler for each of the
/// 36 callbacks, so the boot, the mode set, the 240 page flips and the
/// screenshot hold with every packet of a firmware's length, and the DCP's
/// log shows each callback acked: all but `D002`, which belongs to a power
/// off that this desktop never asks for. Linux names no callback unknown,
/// and none that an open client answers with true came back false.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel and the Wayland userland of Z30 built from their pinned sources (just asahi-z30)"
)]
fn a_wayland_desktop_on_the_dcp_with_every_callback_a_firmware_leads_with() {
    let Some((log, serial)) = desktop_on_the_dcp(Some(&DCP_FULL_LIST)) else {
        return;
    };
    assert!(
        log.contains("leads with 36 callbacks"),
        "the list reached the DCP"
    );
    let mut counts = Vec::new();
    for tag in DCP_FULL_LIST {
        let acked = dcp_acked(&log, tag);
        counts.push(format!("{tag} {acked}"));
        if tag != "D002" {
            assert!(acked >= 1, "{tag} was acked");
        }
    }
    eprintln!("apple YC2: acks by callback: {}", counts.join(", "));
    assert!(
        dcp_acked(&log, "D589") >= Z30_FLIPS,
        "a D589 of a firmware's length for each page flip"
    );
    assert!(
        !serial.contains("received unknown callback"),
        "Linux knows every callback"
    );
    assert!(!log.contains("with false"), "no true came back false");
    assert!(
        !log.contains("lengths in"),
        "every call of Linux has the table's lengths"
    );
}

/// The proof of row Z30 at the seam (a desktop on the DCP): the fork of
/// Z26 with AF_UNIX and the userland of `hv/scripts/asahi-desktop.sh`
/// (`just asahi-z30` builds it and sets `VMLAB_HV_TEST_APPLE_Z30_LINUX`),
/// under `apple-m1` at 8 vCPUs with the boot framebuffer as the display.
/// The compositor of ours takes `appledrm` from the console at 1280x720,
/// waits for the client's surface, and flips [`Z30_FLIPS`] times, each an
/// atomic commit of the primary plane (the desktop it composes in
/// software: a blue background, a moving square, and the client's red
/// window in a grey frame) and the overlay plane (a green panel at half
/// alpha with a white edge); the first commit sets a CTM that trades red
/// and blue. Then it holds the display. The DCP took one swap with both
/// surfaces and sent one `D589` for each page flip that the compositor
/// counts, after `A422` set the matrix; the screenshot shows the
/// background, the window and the panel blended over it, each through the
/// matrix. With `VMLAB_HV_TEST_APPLE_Z30_SCREENSHOT` the screenshot is
/// written there as a PPM.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel and the Wayland userland of Z30 built from their pinned sources (just asahi-z30)"
)]
fn a_wayland_desktop_on_the_dcp_flips_both_planes_through_the_matrix_once_for_each_d589() {
    desktop_on_the_dcp(None);
}

/// The desktop of row Z30, with the DCP leading with `callbacks` when they
/// are given (card YC2 of macos-m1). The log of vmlab-hv and the serial
/// log, or `None` when the input is not built.
fn desktop_on_the_dcp(callbacks: Option<&[&str]>) -> Option<(String, String)> {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z30_LINUX") else {
        eprintln!(
            "skipping the desktop on the DCP of apple Z30: set VMLAB_HV_TEST_APPLE_Z30_LINUX (just asahi-z30)"
        );
        return None;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z30-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let mut extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
    });
    if let Some(callbacks) = callbacks {
        extra["dcp_callbacks"] = serde_json::json!(callbacks);
    }
    let mut machine = Running::start_logged(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
        Some(
            "warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::iomfb=debug",
        ),
    );
    let display = dir.path().join("display.sock");
    let log = machine.wait_for("asahi init: shell");
    assert!(log.contains("DCP booted"), "{}", machine.diagnostics());
    let mut serial = console_client(&console);
    let mut n = 0;
    let fb = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cat /sys/class/graphics/fb0/name /sys/class/graphics/fb0/virtual_size",
    );
    assert!(fb.contains("drmfb") && fb.contains("1280,720"), "{fb}");

    // The console swaps no more once it is drawn: the log up to here is
    // what came before the compositor.
    let mut before = std::fs::read_to_string(&machine.hv_log).unwrap().len();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = std::fs::read_to_string(&machine.hv_log).unwrap();
        let (_, completed) = dcp_swaps(&now[before..]);
        before = now.len();
        if completed == 0 && machine.child.0.try_wait().unwrap().is_none() {
            break;
        }
    }
    shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "mkdir -p /tmp/xdg && chmod 700 /tmp/xdg && export XDG_RUNTIME_DIR=/tmp/xdg WAYLAND_DISPLAY=wayland-0; \
             z30-compositor {Z30_FLIPS} > /tmp/compositor.log 2>&1 & \
             while [ ! -S /tmp/xdg/wayland-0 ]; do sleep 0.1; done; \
             z30-client > /tmp/client.log 2>&1 & true"
        ),
    );
    let report = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "while ! grep -q 'page flips,' /tmp/compositor.log && pidof z30-compositor > /dev/null; do \
         sleep 0.5; done; cat /tmp/compositor.log /tmp/client.log",
    );
    eprintln!("== the compositor and the client ==\n{report}");
    let line = report
        .lines()
        .find(|line| line.contains("page flips,"))
        .unwrap_or_else(|| {
            panic!(
                "the compositor did not finish\n{report}\n{}",
                machine.diagnostics()
            )
        });
    let flips: usize = line
        .split("z30 compositor: ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|word| word.parse().ok())
        .unwrap();
    assert_eq!(flips, Z30_FLIPS, "{line}");
    assert!(report.contains("overlay plane"), "{report}");
    assert!(report.contains("the CTM is set"), "{report}");
    assert!(report.contains("z30 client: 60 frames shown"), "{report}");
    // The page flips are paced by the blanks of the mode, 60 Hz of the
    // machine's clock, in the guest's time: no faster than one a frame.
    let each: f64 = line
        .split(", ")
        .nth(1)
        .and_then(|part| part.split_whitespace().next())
        .and_then(|word| word.parse().ok())
        .unwrap();
    assert!(each >= 15.0, "a page flip every {each} ms: {line}");

    // One D589 for each page flip, and one swap with both surfaces for
    // each commit. The compositor counts a flip when the driver passes on
    // the D589, so every D589 is in the log by now; a second later none
    // has come since, the display being held.
    let log = std::fs::read_to_string(&machine.hv_log).unwrap();
    let (masks, completed) = dcp_swaps(&log[before..]);
    std::thread::sleep(Duration::from_secs(1));
    let later = std::fs::read_to_string(&machine.hv_log).unwrap();
    let (_, completed_later) = dcp_swaps(&later[before..]);
    eprintln!(
        "apple Z30: {flips} page flips, {completed} D589, {} swaps, {each} ms a flip",
        masks.len()
    );
    assert_eq!(completed, flips, "one D589 for each page flip");
    assert_eq!(completed_later, flips, "no D589 after the last flip");
    assert_eq!(masks.len(), flips, "one swap for each commit");
    assert!(
        masks.iter().all(|mask| mask & 3 == 3),
        "each swap sets the primary and the overlay surface: {masks:x?}"
    );
    assert!(
        later[before..].contains("the colour matrix at location 9 is set"),
        "A422 set the CTM\n{}",
        &later[before..]
    );

    // The desktop through the matrix, which trades red and blue.
    let (width, height, pixels, placeholder) = screenshot(&display);
    assert!(!placeholder);
    assert_eq!((width, height), (1280, 720));
    if let Ok(path) = std::env::var("VMLAB_HV_TEST_APPLE_Z30_SCREENSHOT") {
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        for pixel in pixels.chunks(4) {
            ppm.extend([pixel[2], pixel[1], pixel[0]]);
        }
        std::fs::write(&path, ppm).unwrap();
        eprintln!("the screenshot is {path}");
    }
    for (what, x, y, want) in [
        // The background: red 0x20, green 0x40, blue 0xc0.
        ("the background", 100, 600, [0xc0, 0x40, 0x20]),
        // The client's window, red 0xc0, green 0x30, blue 0x30, below
        // its moving bar.
        ("the window", 360, 350, [0x30, 0x30, 0xc0]),
        ("the window's frame", 198, 300, [0xd0, 0xd0, 0xd0]),
        // The overlay at (960, 528): green 0x80 at alpha 0x80,
        // premultiplied, over the background (0x20, 0x40, 0xc0): red
        // 0x0f, green 0x9f, blue 0x5f before the matrix.
        ("the panel on the overlay", 1088, 592, [0x5f, 0x9f, 0x0f]),
        ("the panel's edge", 962, 530, [0xff, 0xff, 0xff]),
    ] {
        let got = rgb_at(&pixels, width, x, y);
        assert!(
            near(got, want),
            "{what} at ({x}, {y}) is {got:02x?}, not {want:02x?}"
        );
    }

    shell(
        &mut machine,
        &mut serial,
        &mut n,
        "killall z30-compositor; sleep 1",
    );
    let log = machine.serial();
    for line in [
        "swap failed",
        "swap_clear failed",
        "set_digital_out_mode timed out",
        "received unknown callback",
        "Plane operation would have crashed DCP",
    ] {
        assert!(!log.contains(line), "the log has {line:?}\n{log}");
    }
    let complaints = hv_complaints(&machine);
    assert!(complaints.is_empty(), "{complaints:#?}");
    let hv_log = std::fs::read_to_string(&machine.hv_log).unwrap();
    machine.quit();
    Some((hv_log, log))
}

/// The proof of row Z28 at the seam, on the input of Z24: the DCP serves
/// AFK on its endpoints `0x20` and `0x28`. Linux's `apple-dcp` starts both
/// without a timeout, matches the system service and the DP-AV service,
/// and reads the EDID of the display of ours through the latter when DRM
/// probes `HDMI-A-1`: the connector's `edid` in sysfs is
/// `afk::edid::edid()` byte for byte, and its modes stay those of IOMFB.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the fork kernel of Z24 built from their pinned sources (just asahi-z28)"
)]
fn the_dcp_serves_afk_and_the_edid_of_ours_reads_back_from_sysfs() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z24_LINUX") else {
        eprintln!("skipping AFK of apple Z28: set VMLAB_HV_TEST_APPLE_Z24_LINUX (just asahi-z28)");
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z28-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z28: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "AFK[ep:20]: new service system on channel 0",
        "AFK[ep:28]: new service vmlab-hv,dcpav on channel 0",
        "DCP booted",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    // The two waits of I7 are gone: neither endpoint times out.
    for line in [
        "Failed to start DPAVSERV endpoint",
        "Failed to start system endpoint",
        "unable to match service",
    ] {
        assert!(!log.contains(line), "the log has {line:?}\n{log}");
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let drm = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for c in /sys/class/drm/card*-HDMI-A-1; do echo detect > $c/status; echo \"${c##*/} $(cat $c/status)\"; cat $c/modes; echo EDID=$(od -An -v -tx1 $c/edid | tr -d ' \\n'); done; dmesg | grep -i -e afk -e edid | cat",
    );
    eprintln!("== DRM ==\n{drm}");
    let connector = drm
        .lines()
        .map(str::trim)
        .find(|l| l.contains("-HDMI-A-1 "));
    assert!(
        connector.is_some_and(|l| l.ends_with(" connected")),
        "{connector:?}\n{drm}"
    );
    let ours: String = vmlab_hv_devices::apple::afk::edid::edid()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let got = drm
        .lines()
        .find_map(|l| l.trim().strip_prefix("EDID="))
        .unwrap_or_default();
    assert_eq!(
        got,
        ours,
        "the EDID in sysfs\n{drm}\n{}",
        machine.diagnostics()
    );
    assert!(!drm.contains("copy_edid failed"), "{drm}");
    let mut modes: Vec<&str> = drm
        .lines()
        .map(str::trim)
        .filter(|l| ["1024x768", "1280x720", "1920x1080"].contains(l))
        .collect();
    assert_eq!(modes.first().copied(), Some("1024x768"), "{drm}");
    modes.sort_unstable();
    modes.dedup();
    assert_eq!(modes, ["1024x768", "1280x720", "1920x1080"], "{drm}");
    let afk: Vec<String> = std::fs::read_to_string(&machine.hv_log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("AFK") && (line.contains("WARN") || line.contains("ERROR")))
        .map(String::from)
        .collect();
    assert!(afk.is_empty(), "vmlab-hv complains of AFK: {afk:#?}");
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of row Z29 (I12): m1n1 v1.9.9 finds `/arm-io/disp0` with
/// `external` in the ADT, boots the DCP's RTKit, starts `disp0-service`
/// on endpoint `0x23`, finds the display with IOMFB's modes, sets the mode
/// it picks and puts its framebuffer on the display in the 30-bit format,
/// all of which it logs, and puts the DCP to sleep. The fork's Linux of
/// stage z24 then boots the DCP again ("DCP booted") with its modes, and
/// the display shows m1n1's framebuffer through the DCP (`just
/// asahi-z29`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the fork kernel of Z24 built from their pinned sources (just asahi-z29)"
)]
fn m1n1_sets_the_mode_through_the_dcp_and_linux_boots_the_dcp_after_it() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z24_LINUX") else {
        eprintln!(
            "skipping m1n1's display interface of apple Z29: set VMLAB_HV_TEST_APPLE_Z24_LINUX (just asahi-z29)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z29-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "pci": {"bus": 0, "device": 0, "function": 0},
                    "rom": null},
    });
    let started = Instant::now();
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z29: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let m1n1 = log.split("Booting Linux").next().unwrap_or_default();
    let display: Vec<&str> = m1n1
        .lines()
        .filter(|l| l.contains("display:") || l.contains("dcp") || l.contains("fb init"))
        .collect();
    eprintln!("== m1n1 ==\n{}", display.join("\n"));
    for line in [
        "display: Display is external",
        "display: External display found, reconfiguring",
        "display: connected:1 timing_cnt:3 color_cnt:1",
        "display: timing mode: valid=1 1024x768 60.00 Hz",
        "display: color mode: valid=1 colorimetry=1 eotf=1 encoding=1 bpp=24",
        "display: swapped! (swap_id=0)",
        "display: Modeset took",
        "display: Sleeping DCP (external)",
        "fb init: 1024x768 (30)",
    ] {
        assert!(
            m1n1.contains(line),
            "m1n1's log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    for line in [
        "display: failed",
        "dcp: failed",
        "dcp-iboot: failed",
        "EPIC:",
        "unable to match service",
        "too small for new mode",
    ] {
        assert!(!m1n1.contains(line), "m1n1's log has {line:?}\n{m1n1}");
    }
    // Linux boots the DCP after m1n1 put it to sleep, with the modes of
    // ours and the services of Z28.
    for line in [
        "AFK[ep:28]: new service vmlab-hv,dcpav on channel 0",
        "DCP booted",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let drm = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "for c in /sys/class/drm/card*-HDMI-A-1; do echo detect > $c/status; echo \"${c##*/} $(cat $c/status)\"; done",
    );
    assert!(
        drm.lines()
            .map(str::trim)
            .any(|l| l.contains("-HDMI-A-1 ") && l.ends_with(" connected")),
        "{drm}"
    );
    // The display shows m1n1's framebuffer, its logo and its console,
    // through the DCP: the surface that m1n1 set, in the 30-bit format.
    let (width, height, pixels, placeholder) = screenshot(&dir.path().join("display.sock"));
    assert!(!placeholder);
    assert_eq!((width, height), (1024, 768));
    let lit = pixels
        .chunks(4)
        .filter(|p| p[..3].iter().any(|c| *c > 0x20))
        .count();
    assert!(lit > 1000, "the frame is dark: {lit} pixels lit");
    let disp0: Vec<String> = std::fs::read_to_string(&machine.hv_log)
        .unwrap_or_default()
        .lines()
        .filter(|line| {
            (line.contains("disp0") || line.contains("AFK") || line.contains("dcp"))
                && (line.contains("WARN") || line.contains("ERROR"))
        })
        .map(String::from)
        .collect();
    assert!(
        disp0.is_empty(),
        "vmlab-hv complains of the DCP: {disp0:#?}"
    );
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of row Z23: the kernel of stage G3, the Asahi fork of Linux
/// (W5 at `asahi-7.3.4-2`) with the driver of the display coprocessor,
/// 16K pages and the fork's J274 tree with the DCP's node, its mailbox
/// and its DART disabled, and the GPU's reserved memory with them
/// (`just asahi-z23` builds it and sets
/// `VMLAB_HV_TEST_APPLE_Z23_LINUX`), under `apple-m1` at 8 vCPUs. m1n1
/// reads the ADT's firmware version as macOS 13.5 (U5) and hands it to
/// Linux in `/chosen`, the kernel is the fork's and runs at EL2 to the
/// shell, the DCP's node is disabled in the tree that Linux got, the
/// driver of the display coprocessor is built in, and the kernel log has
/// no failed probe.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the fork kernel of Z23 built from their pinned sources (just asahi-z23)"
)]
fn the_asahi_fork_kernel_reaches_the_shell_at_el2_with_the_dcp_disabled_under_the_13_5_identity() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_Z23_LINUX") else {
        eprintln!(
            "skipping the fork kernel of apple Z23: set VMLAB_HV_TEST_APPLE_Z23_LINUX (just asahi-z23)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-z23-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let started = Instant::now();
    let mut machine = Running::start_with_model(dir.path(), &boot, &console, 8, "apple-m1");
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple Z23: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for line in [
        "OS FW version: 13.5 (iBoot-8422.141.2)",
        "Running in EL2",
        "CPU: All CPU(s) started at EL2",
        "asahi init: 8 CPUs online",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let version = shell(&mut machine, &mut serial, &mut n, "cat /proc/version");
    eprintln!("== the kernel ==\n{version}");
    assert!(version.contains("Linux version 7.3.4"), "{version}");
    let page = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "awk '/KernelPageSize/ { print $2 * 1024; exit }' /proc/self/smaps",
    );
    assert_eq!(page.trim(), "16384", "{}", machine.diagnostics());
    let chosen = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cd /sys/firmware/devicetree/base; cat chosen/asahi,os-fw-version; echo; cat chosen/asahi,iboot2-version; echo; for node in dcp@231c00000 mbox@231c08000 iommu@23130c000; do echo \"$node $(cat soc/$node/status)\"; done; cd /",
    );
    eprintln!("== the tree that Linux got ==\n{chosen}");
    for line in [
        "13.5",
        "iBoot-8422.141.2",
        "dcp@231c00000 disabled",
        "mbox@231c08000 disabled",
        "iommu@23130c000 disabled",
    ] {
        assert!(
            chosen.lines().any(|got| got.trim_end_matches('\0') == line),
            "{line:?}\n{chosen}"
        );
    }
    let driver = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "ls /sys/bus/platform/drivers | grep -x -e apple-dcp -e apple-dart -e apple-mailbox; ls /sys/bus/platform/drivers/apple-dcp",
    );
    eprintln!("== the drivers ==\n{driver}");
    for name in ["apple-dcp", "apple-dart", "apple-mailbox"] {
        assert!(driver.lines().any(|got| got == name), "{name}\n{driver}");
    }
    assert!(
        !driver.contains("231c00000.dcp"),
        "the DCP is bound\n{driver}"
    );
    let nproc = shell(&mut machine, &mut serial, &mut n, "nproc");
    assert_eq!(nproc.trim(), "8");
    let failed: Vec<String> = machine
        .serial()
        .lines()
        .filter(|line| line.contains("probe") && (line.contains("fail") || line.contains("error")))
        .map(String::from)
        .collect();
    assert!(failed.is_empty(), "failed probes: {failed:?}");
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of card GZ2 (GS1-GPU.md): m1n1 v1.9.9 and the fork of the
/// stage gz2 (`VMLAB_HV_TEST_APPLE_GZ2_LINUX`, built by `just asahi-gz2`),
/// the 16K kernel at EL2 with the Rust driver `DRM_ASAHI`, on `apple-m1`
/// with `gpu = "agx"`. m1n1 reads `/arm-io/sgx` and writes the GPU node with
/// `apple,firmware-compat = 13.5.0`; the driver starts the ASC, finds the
/// firmware's magic number in the handoff, boots RTKit, hands the init data
/// over, and registers `renderD128`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1 and the fork kernel of GZ2 built from their pinned sources (just asahi-gz2)"
)]
fn the_asahi_gpu_driver_binds_to_the_agx_and_creates_render_d128() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ2_LINUX") else {
        eprintln!(
            "skipping the GPU of apple GZ2: set VMLAB_HV_TEST_APPLE_GZ2_LINUX (just asahi-gz2)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz2-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    // The render node is GZ5's: this card opens no host device.
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": "/dev/dri/renderD129",
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let started = Instant::now();
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    eprintln!(
        "apple GZ2: the shell after {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let gpu_lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("GPU") || line.contains("asahi"))
        .collect();
    eprintln!("== the GPU's lines ==\n{}", gpu_lines.join("\n"));
    for line in [
        "OS FW version: 13.5 (iBoot-8422.141.2)",
        "FDT: GPU: Initializing GPU info",
        "GPU Information:",
        "Type: G13G",
        "Clusters: 1",
        "Cores: 8 (8)",
        "Active cores: 8",
        "MMU: initialized",
        "Initialized asahi",
    ] {
        assert!(
            log.contains(line),
            "the log lacks {line:?}\n{}",
            machine.diagnostics()
        );
    }
    let mut serial = console_client(&console);
    let mut n = 0;
    let tree = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "od -An -tx1 /sys/firmware/devicetree/base/soc/gpu@206400000/apple,firmware-compat; ls /sys/bus/platform/drivers/asahi; ls /dev/dri",
    );
    eprintln!("== the tree and the device ==\n{tree}");
    // <13 5 0> as three big-endian cells.
    assert!(
        tree.contains("00 00 00 0d 00 00 00 05 00 00 00 00"),
        "{tree}"
    );
    assert!(
        tree.contains("206400000.gpu"),
        "the driver is not bound\n{tree}"
    );
    assert!(tree.contains("renderD128"), "no render node\n{tree}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    for line in [
        "the firmware is in the handoff",
        "the init data of V13_5 at",
        "Initialize",
    ] {
        assert!(hv.contains(line), "vmlab-hv's log lacks {line:?}\n{hv}");
    }
    let failed: Vec<String> = machine
        .serial()
        .lines()
        .filter(|line| line.contains("probe") && (line.contains("fail") || line.contains("error")))
        .map(String::from)
        .collect();
    assert!(failed.is_empty(), "failed probes: {failed:?}");
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of card GZ3 (GS1-GPU.md): the kernel and tree of the stage
/// gz2 with the userland of `asahi-mesa.sh` (`VMLAB_HV_TEST_APPLE_GZ3_LINUX`,
/// built by `just asahi-gz3`): Mesa's `asahi` driver at the pin of GW2 and
/// the GL program `gz3-gl`, on `apple-m1` with `gpu = "agx"`. The program
/// clears an FBO and waits with `glFinish`: Mesa submits a render job, the
/// driver kicks the fragment and the vertex queues, and the firmware model
/// runs both jobs, writes their stamps and sends the `Flag`. `glFinish`
/// returns, and the kernel log has no timeout of the GPU.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz3)"
)]
fn a_gl_program_on_mesa_asahi_submits_a_frame_and_its_gl_finish_returns() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the GPU of apple GZ3: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz3)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz3-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    // The render node is GZ5's: this card opens no host device.
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": "/dev/dri/renderD129",
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz3-gl; echo gz3-gl exit $?",
    );
    eprintln!("== gz3-gl ==\n{run}");
    for line in [
        "gz3-gl: GL_RENDERER Apple M1",
        "gz3-gl: the frame is submitted",
        "gz3-gl: glFinish returned",
        "gz3-gl: done",
        "gz3-gl exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let kernel = shell(&mut machine, &mut serial, &mut n, "dmesg");
    let timeouts: Vec<&str> = kernel
        .lines()
        .filter(|line| {
            let line = line.to_ascii_lowercase();
            line.contains("timeout") || line.contains("timed out")
        })
        .collect();
    assert!(
        timeouts.is_empty(),
        "the kernel log has timeouts: {timeouts:#?}\n{kernel}"
    );
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv
        .lines()
        .filter(|line| line.contains("agx") || line.contains("job"))
    {
        eprintln!("{line}");
    }
    // The firmware model ran the frame's jobs: glFinish did not return on
    // an error.
    for line in [
        "the first vertex job is done",
        "the first fragment job is done",
    ] {
        assert!(hv.contains(line), "vmlab-hv's log lacks {line:?}\n{hv}");
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The proof of card GZ4 (GS1-GPU.md): the kernel and tree of the stage
/// gz3 (`VMLAB_HV_TEST_APPLE_GZ3_LINUX`, built by `just asahi-gz4`), whose
/// tree has the fault program `gz4-fault` beside `gz3-gl`. The program
/// submits a compute job through the Asahi UAPI whose control stream is at
/// an address its VM does not map. The firmware model faults: the kernel
/// reports the fault with the information register it reads, fails the
/// job (its fence has -EIO) and resumes the firmware. Then a GL frame of
/// another process, so another context, completes.
///
/// Then the driver is unbound and bound again. The unbind gates `ps_gfx`,
/// which takes the GPU's state, and the bind powers it on and starts the
/// ASC's CPU: the firmware writes its magic again and RTKit says hello
/// again. The driver at `asahi-7.3.4-2` does not bind a second time: its
/// `GpuManager` holds its `RtKit` and both the `RtKit` and the event
/// channel hold the `GpuManager` (`gpu.rs`, `GpuManager::new`), so the
/// unbind frees neither. The RTKit of the first probe answers the
/// restarted firmware's crash log request with "co-processor has crashed"
/// and the second probe fails with -ETIME, also on a machine that ran no
/// job (finding F1 of `GZ4-REPORT.md`). The test asserts the model's half
/// of the rebind and prints the driver's.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz4)"
)]
fn a_gpu_fault_is_reported_the_next_context_completes_and_ps_gfx_goes_off_and_on() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the GPU faults of apple GZ4: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz4)"
        );
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz4-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    // The render node is GZ5's: this card opens no host device.
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": "/dev/dri/renderD129",
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let gl = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz3-gl; echo gz3-gl exit $?";
    let fault = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "/bin/gz4-fault; echo gz4-fault exit $?",
    );
    eprintln!("== gz4-fault ==\n{fault}");
    let kernel = shell(&mut machine, &mut serial, &mut n, "dmesg");
    eprintln!("== the kernel log after the fault ==\n{kernel}");
    // -EIO: the kernel's error of a fault in the job's own context.
    for line in [
        "a compute job with its stream at 0x10000000 is submitted",
        "the job's fence: status -5",
        "gz4-fault: done",
        "gz4-fault exit 0",
    ] {
        assert!(
            fault.contains(line),
            "the program lacks {line:?}\n{fault}\n{}",
            machine.diagnostics()
        );
    }
    // The driver read the fault information and resumed the firmware.
    for line in [
        "GPU fault nya",
        "Fault info",
        "address: 0x10000000",
        "Unmapped",
        "Halted: 1",
        "Attempting recovery",
    ] {
        assert!(
            kernel.contains(line),
            "the kernel log lacks {line:?}\n{kernel}"
        );
    }
    let frame = shell(&mut machine, &mut serial, &mut n, gl);
    eprintln!("== gz3-gl after the fault ==\n{frame}");
    for line in ["gz3-gl: glFinish returned", "gz3-gl exit 0"] {
        assert!(frame.contains(line), "the frame lacks {line:?}\n{frame}");
    }
    // Unbind, and bind again: ps_gfx goes off under the driver and on.
    let hv_log = machine.hv_log.clone();
    let count = |what: &str| {
        std::fs::read_to_string(&hv_log)
            .unwrap_or_default()
            .matches(what)
            .count()
    };
    let (offs, magics) = (
        count("the power domain is off"),
        count("the firmware is in the handoff"),
    );
    let unbind = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "d=$(dirname $(ls -d /sys/bus/platform/drivers/*/206400000.gpu)); echo driver $d; \
         echo 206400000.gpu > $d/unbind; echo unbind $?; ls /dev/dri",
    );
    eprintln!("== unbind ==\n{unbind}");
    assert!(unbind.contains("unbind 0"), "{unbind}");
    let rebind = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo 206400000.gpu > /sys/bus/platform/drivers/asahi/bind; echo bind $?",
    );
    eprintln!("== bind ==\n{rebind}");
    let kernel = shell(&mut machine, &mut serial, &mut n, "dmesg");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    // The unbind gated ps_gfx, which took the GPU's state.
    assert!(count("the power domain is off") > offs, "ps_gfx stayed on");
    assert!(hv.contains("the power domain is on"));
    // The bind started the CPU: the firmware's magic again, and RTKit's
    // hello, which the kernel answered.
    assert_eq!(count("the firmware is in the handoff"), magics + 1);
    assert_eq!(
        kernel.matches("RTKit: Initializing").count(),
        2,
        "the restarted firmware said hello\n{kernel}"
    );
    eprintln!(
        "== the driver's second probe ==\n{}",
        kernel
            .lines()
            .filter(|line| line.contains("probe with driver") || line.contains("crashed"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    for line in [
        "a fault: a job of pipe 2",
        "the firmware halts on a job of pipe 2 with Fault",
        "the firmware resumes after Fault",
    ] {
        assert!(hv.contains(line), "vmlab-hv's log lacks {line:?}");
    }
    // The firmware uses no context once a job is over, so the driver
    // drops a VM without finding its slot in use.
    assert!(!kernel.contains("currently in use by the ASC"), "{kernel}");
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The seam of card GZ6 (GS1-GPU.md): the kernel and tree of the stage gz3
/// (`VMLAB_HV_TEST_APPLE_GZ3_LINUX`, built by `just asahi-gz6`), whose tree
/// has the clear program `gz6-clear` beside `gz3-gl`. For each layout of
/// GZ5, linear and GPU-tiled, the program clears an RGBA8 buffer of 100 by
/// 70 with `glClear` and reads it back with `glReadPixels`. The colour is
/// there only if the renderer ran the job's background program through the
/// shader translator: GZ5's fixed program left the pixels as they were. The
/// render node is `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129`
/// (C2: never `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz6)"
)]
fn a_gl_clear_on_mesa_asahi_reads_back_its_colour_in_both_layouts() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the clear of apple GZ6: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz6)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz6-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz6-clear; echo gz6-clear exit $?",
    );
    eprintln!("== gz6-clear ==\n{run}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    for line in [
        "gz6-clear: GL_RENDERER Apple M1",
        "gz6-clear: linear: modifier 0x0,",
        "gz6-clear: linear: 0 of 7000 pixels are not 64 128 191 255",
        "gz6-clear: linear: every pixel is the clear colour",
        "gz6-clear: gpu-tiled: modifier 0xc00000000000001,",
        "gz6-clear: gpu-tiled: 0 of 7000 pixels are not 255 0 128 64",
        "gz6-clear: gpu-tiled: every pixel is the clear colour",
        "gz6-clear: done",
        "gz6-clear exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The seam of card GZ7c (GS1-GPU.md row GZ7): the kernel and tree of the
/// stage gz3 (`VMLAB_HV_TEST_APPLE_GZ3_LINUX`, built by `just asahi-gz7c`),
/// whose tree has the triangle program `gz7-tri`. For each layout of GZ5,
/// linear and GPU-tiled, the program clears an RGBA8 buffer of 100 by 70,
/// draws two triangles of one uniform colour from a vertex buffer with one
/// `glDrawArrays`, the right one clockwise and culled as a back face, and
/// reads the buffer back with `glReadPixels`. At points away from the edges
/// (GX5) the pixels are the triangle's colour inside the front triangle and
/// the clear colour inside the culled one and outside both. The triangle is
/// there only if the renderer walked the vertex job's stream and drew it
/// with Mesa's shaders translated. The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz7c)"
)]
fn a_gl_triangle_on_mesa_asahi_is_drawn_and_its_back_face_culled_in_both_layouts() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the triangle of apple GZ7c: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz7c)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz7c-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz7-tri; echo gz7-tri exit $?",
    );
    eprintln!("== gz7-tri ==\n{run}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    for line in [
        "gz7-tri: GL_RENDERER Apple M1",
        "gz7-tri: linear: modifier 0x0,",
        "gz7-tri: linear: 0 of 11 points are wrong",
        "gz7-tri: linear: the triangle is drawn and the back face culled",
        "gz7-tri: gpu-tiled: modifier 0xc00000000000001,",
        "gz7-tri: gpu-tiled: 0 of 11 points are wrong",
        "gz7-tri: gpu-tiled: the triangle is drawn and the back face culled",
        "gz7-tri: done",
        "gz7-tri exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ10d (S4 of `hv/docs/plans/phase-asahi/GZ10-REPORT.md`): the GL program
/// `gz10-tex` in the guest draws two frames of a mipmapped texture at levels
/// 0, 2 and 4 and of the six faces of a cube map, both GPU-tiled, sampled
/// from `gl_FragCoord`; between them it changes a square of level 0 and one
/// face, and the second frame shows the change (GR5). Each frame's read-back
/// is the texels only when the model decoded the descriptors and samplers,
/// converted the layouts and bound them in the draws; the change only when
/// it saw the guest's write into the texture's pages. A third frame (GZ9c)
/// draws a textured cube mesh by glDrawElements, its texture coordinates a
/// varying, which matches only when the draws link the varying.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz10d)"
)]
fn a_gl_textured_quad_and_cube_on_mesa_asahi_are_drawn_and_a_changed_texture_shows_next_frame() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the textures of apple GZ10d: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz10d)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz10d-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    // The model says at debug what a job's textures were made from.
    let mut machine = Running::start_logged(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
        Some(
            "warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=debug",
        ),
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz10-tex; echo gz10-tex exit $?",
    );
    eprintln!("== gz10-tex ==\n{run}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    for line in [
        "gz10-tex: GL_RENDERER Apple M1",
        "gz10-tex: frame 1: 0 of 34 points are wrong",
        "gz10-tex: frame 2: 0 of 34 points are wrong",
        "gz10-tex: frame 3: 0 of ",
        "gz10-tex: the textures are drawn, their levels and faces, the change shows, and the cube mesh is textured",
        "gz10-tex: done",
        "gz10-tex exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    // GR5 through the cache of GZ10b: the second frame's textures were
    // converted again because the guest wrote their pages.
    assert!(
        hv.lines()
            .filter_map(textures_of_a_job)
            .any(|(written, again)| written > 0 && again > 0),
        "the texture cache saw no guest write\n{}",
        machine.diagnostics()
    );
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// What a debug line of the texture cache says of one job, or `None` for
/// another line: how many of its textures have a page that was written since
/// they were converted, and how many were made again, in part or whole.
fn textures_of_a_job(line: &str) -> Option<(u64, u64)> {
    let (_, said) = line.split_once("apple/agx: the textures of a job: ")?;
    let count = |what: &str| -> u64 {
        said.split(", ")
            .find_map(|part| part.strip_suffix(what))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no count of {what:?} in {line:?}"))
    };
    Some((
        count(" have a page that was written since"),
        count(" got some rows again") + count(" were made again"),
    ))
}

/// A binary PPM (`P6`, 8 bits) as its width, height and RGB bytes.
fn read_ppm(path: &Path) -> (u32, u32, Vec<u8>) {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        while bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..at]).into_owned());
    }
    assert_eq!(fields[0], "P6", "{} is not a binary PPM", path.display());
    assert_eq!(fields[3], "255", "{} is not of 8 bits", path.display());
    let (width, height): (u32, u32) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    let pixels = bytes[at + 1..].to_vec();
    assert_eq!(
        pixels.len(),
        (width * height * 3) as usize,
        "{}",
        path.display()
    );
    (width, height, pixels)
}

/// The tolerance of GZ11's comparison (GX5): a channel within this of the
/// reference matches.
const GZ11_CHANNEL: u8 = 4;
/// A pixel of the reference whose neighbour differs from it by more than
/// this in a channel is on an edge, where rasterisers may differ.
const GZ11_EDGE: u8 = 24;

/// A pixel of GZ11's comparison off the reference: its place in the
/// picture, the screen's colour and the reference's.
type Gz11Off = (u32, u32, [u8; 3], [u8; 3]);

/// The comparison of GZ11: the region of the screenshot at `(x0, y0)`
/// against the reference, every pixel but the outer row and column. Returns
/// the pixels compared, those off the reference by more than
/// [`GZ11_CHANNEL`] on an edge of the reference, and those off it
/// elsewhere, each of the last with its place and both colours.
fn gz11_compare(
    screen: (u32, u32, &[u8]),
    (x0, y0): (u32, u32),
    reference: (u32, u32, &[u8]),
) -> (usize, usize, Vec<Gz11Off>) {
    let (sw, _, spixels) = screen;
    let (rw, rh, rpixels) = reference;
    let at = |x: u32, y: u32| -> [u8; 3] {
        let i = ((y * rw + x) * 3) as usize;
        [rpixels[i], rpixels[i + 1], rpixels[i + 2]]
    };
    let (mut compared, mut edges, mut off) = (0, 0, Vec::new());
    for y in 1..rh - 1 {
        for x in 1..rw - 1 {
            compared += 1;
            let want = at(x, y);
            let got = rgb_at(spixels, sw, x0 + x, y0 + y);
            if got
                .iter()
                .zip(want)
                .all(|(g, w)| g.abs_diff(w) <= GZ11_CHANNEL)
            {
                continue;
            }
            let edge = (y - 1..=y + 1).any(|ny| {
                (x - 1..=x + 1).any(|nx| {
                    at(nx, ny)
                        .iter()
                        .zip(want)
                        .any(|(n, w)| n.abs_diff(w) > GZ11_EDGE)
                })
            });
            if edge {
                edges += 1;
            } else {
                off.push((x, y, got, want));
            }
        }
    }
    (compared, edges, off)
}

/// The seam of GZ11 (GS1-GPU.md, GS1's proof): the known picture on the
/// screen. The fork kernel of the stage gz11 (`VMLAB_HV_TEST_APPLE_GZ11_LINUX`,
/// built by `just asahi-gz11`): gz3's kernel and tree with the
/// `simple-framebuffer` of the boot framebuffer and /dev/fb0, its
/// initramfs gz3's userland with the GLES 2 program `gz11-scene`. In the
/// guest the program renders its fixed scene with Mesa's `asahi` (a
/// texture sampled through a varying, smooth colours, the depth test and
/// two blended quads, GPU-tiled with a 16-bit depth buffer) five times,
/// reads it back and copies it into the middle of /dev/fb0. The screenshot
/// of the native frame protocol then matches the reference picture
/// (`VMLAB_HV_TEST_APPLE_GZ11_REFERENCE`, `hv/scripts/asahi-gz11-reference.sh`),
/// which the same program renders on the host's software Vulkan (zink on
/// lavapipe), within the tolerance of GX5: every pixel within
/// [`GZ11_CHANNEL`] of the reference in each channel, but those on an
/// edge of the reference, which are at most 2 % of the picture. The frame
/// times by part (GU3) are in the log. The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`); `software` there is the software Vulkan of the
/// description's `render_device`, as `ci::hv-gate-gz11` runs it on lavapipe
/// in a container (card GZ11b, MD15). With `VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT` the screenshot
/// is written there as a PPM. With `VMLAB_HV_TEST_APPLE_GZ30_DRIVER=zink`
/// the program runs through zink on the Vulkan driver (GZ30).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ11, Mesa for aarch64 and the reference picture built from their pinned sources (just asahi-gz11)"
)]
fn the_known_picture_of_mesa_asahi_reaches_the_screen_and_matches_the_reference() {
    let (Some(boot), Some(reference)) = (
        input("VMLAB_HV_TEST_APPLE_GZ11_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ11_REFERENCE"),
    ) else {
        eprintln!(
            "skipping the picture of apple GZ11: set VMLAB_HV_TEST_APPLE_GZ11_LINUX and VMLAB_HV_TEST_APPLE_GZ11_REFERENCE (just asahi-gz11)"
        );
        return;
    };
    let run = SceneSeam {
        label: "GZ11",
        program: "gz11-scene",
        debug: String::new(),
        lines: &["gz11-scene: frame 5:"],
        log_lines: if gz30_zink() {
            &["apple/agx: a frame of"]
        } else {
            &["apple/agx: a frame of 4 draw(s)"]
        },
        screenshot: std::env::var_os("VMLAB_HV_TEST_APPLE_GZ11_SCREENSHOT"),
        vulkan: false,
        zink: gz30_zink(),
    };
    run.check(&boot, &reference);
}

/// The seam of GZ20 (GS1-GPU.md, GS2's proof): the proof scene of the
/// compute stage on the screen. The same kernel as GZ11's
/// (`VMLAB_HV_TEST_APPLE_GZ11_LINUX`), whose initramfs has `gz20-scene`:
/// `gz11-scene.c` built with `GZ20`, an OpenGL ES 3.2 context. Each of its
/// five frames dispatches a compute shader that fills an image by
/// imageStore, draws a quad textured with it whose vertices are captured
/// by transform feedback, draws the captured buffer again as a second
/// quad, and draws a patch tessellated at fixed levels. The program itself
/// checks that every frame reads back the same as the first, and that the
/// captured buffer and the query of primitives written are exact. The
/// screenshot of the native frame protocol must match the reference
/// (`VMLAB_HV_TEST_APPLE_GZ20_REFERENCE`, `hv/scripts/asahi-gz11-reference.sh
/// <dir> gz20`, zink on lavapipe) by GZ11's rule of GX5, and vmlab-hv's log
/// must have a compute job and the frames by part (GU12). The guest's
/// `ASAHI_MESA_DEBUG` is `VMLAB_HV_TEST_APPLE_GZ20_DEBUG` when it is set,
/// else Mesa's default. The render node is that of GZ11's seam, and
/// `ci::hv-gate-gz11` runs both on lavapipe (`render_device = "software"`).
/// With `VMLAB_HV_TEST_APPLE_GZ20_SCREENSHOT` the screenshot is written
/// there as a PPM. With `VMLAB_HV_TEST_APPLE_GZ30_DRIVER=zink` the
/// program runs through zink on the Vulkan driver (GZ30).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ11, Mesa for aarch64 and the reference picture built from their pinned sources (just asahi-gz11)"
)]
fn the_proof_scene_of_gs2_on_mesa_asahi_reaches_the_screen_and_matches_the_reference() {
    let (Some(boot), Some(reference)) = (
        input("VMLAB_HV_TEST_APPLE_GZ11_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ20_REFERENCE"),
    ) else {
        eprintln!(
            "skipping the proof scene of apple GZ20: set VMLAB_HV_TEST_APPLE_GZ11_LINUX and VMLAB_HV_TEST_APPLE_GZ20_REFERENCE (just asahi-gz11)"
        );
        return;
    };
    let run = SceneSeam {
        label: "GZ20",
        program: "gz20-scene",
        debug: std::env::var("VMLAB_HV_TEST_APPLE_GZ20_DEBUG").unwrap_or_default(),
        lines: &[
            "gz20-scene: GL_VERSION OpenGL ES 3.2",
            "gz20-scene: frame 5:",
        ],
        log_lines: &["apple/agx: a compute job of", "apple/agx: a frame of"],
        screenshot: std::env::var_os("VMLAB_HV_TEST_APPLE_GZ20_SCREENSHOT"),
        vulkan: false,
        zink: gz30_zink(),
    };
    run.check(&boot, &reference);
}

/// The seam of GZ29 (GS1-GPU.md, GS3's proof): the known picture through
/// Vulkan. The same kernel as GZ11's (`VMLAB_HV_TEST_APPLE_GZ11_LINUX`),
/// whose initramfs has Mesa's Vulkan driver for the AGX (honeykrisp) and
/// `gz29-scene` (`hv/scripts/asahi-mesa/gz29-scene.c`). Each of its five
/// frames is one command buffer: a compute shader fills an image by
/// imageStore, a render pass draws a quad textured with it, a quad inside
/// a precise occlusion query that the first hides in part and a blended
/// quad, `vkCmdCopyQueryPoolResults` writes the count into a uniform
/// buffer, and a second render pass that loads both attachments draws an
/// indicator whose colours that count decides; the image is copied into a
/// buffer the CPU reads. The program itself checks that every frame reads
/// back the same as the first and that the query reads 5,120 samples.
/// The screenshot of the native frame protocol must match the reference
/// (`VMLAB_HV_TEST_APPLE_GZ29_REFERENCE`, `hv/scripts/asahi-gz29-reference.sh`,
/// the same program on the host's Vulkan, lavapipe) by GZ11's rule of GX5,
/// and vmlab-hv's log must have a compute job and a frame. The render node
/// is that of GZ11's seam, and `ci::hv-gate-gz11` runs it on lavapipe
/// (`render_device = "software"`, MD15). With
/// `VMLAB_HV_TEST_APPLE_GZ29_SCREENSHOT` the screenshot is written there
/// as a PPM.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ11, Mesa for aarch64 and the reference picture built from their pinned sources (just asahi-gz29)"
)]
fn the_vulkan_picture_of_honeykrisp_reaches_the_screen_and_matches_the_reference() {
    let (Some(boot), Some(reference)) = (
        input("VMLAB_HV_TEST_APPLE_GZ11_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ29_REFERENCE"),
    ) else {
        eprintln!(
            "skipping the Vulkan picture of apple GZ29: set VMLAB_HV_TEST_APPLE_GZ11_LINUX and VMLAB_HV_TEST_APPLE_GZ29_REFERENCE (just asahi-gz29)"
        );
        return;
    };
    let run = SceneSeam {
        label: "GZ29",
        program: "gz29-scene",
        debug: String::new(),
        lines: &[
            "gz29-scene: the device is created",
            "gz29-scene: frame 5:",
            "the query 5120 samples, 0 bytes unlike frame 1",
        ],
        log_lines: &["apple/agx: a compute job of", "apple/agx: a frame of"],
        screenshot: std::env::var_os("VMLAB_HV_TEST_APPLE_GZ29_SCREENSHOT"),
        vulkan: true,
        zink: false,
    };
    run.check(&boot, &reference);
}

/// GZ30 (GS1-GPU.md, GU19): the OpenGL and OpenGL ES versions that each
/// driver states in the guest. The same kernel as GZ11's
/// (`VMLAB_HV_TEST_APPLE_GZ11_LINUX`), whose initramfs has `gz30-version`
/// (`hv/scripts/asahi-mesa/gz30-version.c`): on EGL's surfaceless platform
/// it creates the highest context of OpenGL ES, OpenGL core and OpenGL
/// compatibility that the driver gives and prints its version strings. It
/// runs on Mesa's GL driver and then with `MESA_LOADER_DRIVER_OVERRIDE=zink`
/// on the Vulkan driver, in one boot; both must end and the ES context
/// must be there on both. The versions are a measurement, not a bar. The
/// render node is that of GZ11's seam.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ11 and Mesa for aarch64 built from their pinned sources (just asahi-gz11)"
)]
fn the_gl_versions_of_the_gl_driver_and_of_zink_are_stated_in_the_guest() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ11_LINUX") else {
        eprintln!(
            "skipping the versions of apple GZ30: set VMLAB_HV_TEST_APPLE_GZ11_LINUX (just asahi-gz11)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz30-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let mut display = serde_json::json!({
        "device": "apple-boot-fb", "gpu": "agx",
        "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
    });
    if node == "software" {
        display["render_device"] = "software".into();
    } else {
        display["render_node"] = node.into();
    }
    let extra = serde_json::json!({ "display": display });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    for zink in [false, true] {
        let run = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!(
                "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp {}/bin/gz30-version; echo gz30-version exit $?",
                gz30_driver_env(zink)
            ),
        );
        let driver = if zink { "zink" } else { "the GL driver" };
        eprintln!("== gz30-version on {driver} ==\n{run}");
        for line in [
            "gz30-version: OpenGL ES 3.2: GL_VERSION OpenGL ES",
            "gz30-version: done",
            "gz30-version exit 0",
        ] {
            assert!(
                run.contains(line),
                "{driver}: the program lacks {line:?}\n{run}\n{}",
                machine.diagnostics()
            );
        }
    }
    let complaints = hv_complaints(&machine);
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// A program of the gz11 stage's userland that renders a fixed scene and
/// copies it into the middle of /dev/fb0, and what its seam asserts beside
/// the picture.
struct SceneSeam {
    /// The name in the comparison's line, `GZ11` or `GZ20`.
    label: &'static str,
    /// The program in the initramfs's `/bin`.
    program: &'static str,
    /// `ASAHI_MESA_DEBUG` in the guest, none when empty.
    debug: String,
    /// Lines the program must print beside its renderer, its modifier and
    /// its end.
    lines: &'static [&'static str],
    /// Lines vmlab-hv's log must have.
    log_lines: &'static [&'static str],
    /// Where to write the screenshot as a PPM.
    screenshot: Option<std::ffi::OsString>,
    /// A Vulkan program (GZ29): its driver is honeykrisp, and it names no
    /// GL renderer and no modifier.
    vulkan: bool,
    /// A GL program run through zink on honeykrisp (GZ30,
    /// `MESA_LOADER_DRIVER_OVERRIDE=zink`): its renderer is zink's.
    zink: bool,
}

/// GZ30 (GS1-GPU.md, GS3): whether the GL programs of the seams of GZ11
/// and GZ20 and the dEQP GLES 2 cases of GZ8b run through zink on the
/// Vulkan driver (`VMLAB_HV_TEST_APPLE_GZ30_DRIVER=zink`) and not on
/// Mesa's GL driver for the AGX (unset or empty).
fn gz30_zink() -> bool {
    let driver = std::env::var("VMLAB_HV_TEST_APPLE_GZ30_DRIVER").unwrap_or_default();
    assert!(
        driver.is_empty() || driver == "zink",
        "VMLAB_HV_TEST_APPLE_GZ30_DRIVER is zink or empty: {driver:?}"
    );
    driver == "zink"
}

/// The words before a GL program in the guest's shell that pick its
/// driver: none for Mesa's GL driver, the loader's override for zink
/// (GZ30).
fn gz30_driver_env(zink: bool) -> &'static str {
    if zink {
        "MESA_LOADER_DRIVER_OVERRIDE=zink "
    } else {
        ""
    }
}

impl SceneSeam {
    /// Boot `boot`, run the program, and compare the screenshot with the
    /// picture of `reference` by GZ11's rule.
    fn check(&self, boot: &Path, reference: &Path) {
        let program = self.program;
        let (rw, rh, rpixels) = read_ppm(reference);
        let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
            .unwrap_or_else(|_| "/dev/dri/renderD129".into());
        assert_ne!(
            node, "/dev/dri/renderD128",
            "C2: the tests never take renderD128"
        );
        let dir = tempfile::Builder::new()
            .prefix(&format!("hv-s1-apple-{}-", self.label.to_lowercase()))
            .tempdir()
            .unwrap();
        let console = dir.path().join("console.sock");
        let none = serde_json::json!([]);
        // GZ11b: `software` is lavapipe, the description's `render_device`.
        let mut display = serde_json::json!({
            "device": "apple-boot-fb", "gpu": "agx",
            "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
        });
        if node == "software" {
            display["render_device"] = "software".into();
        } else {
            display["render_node"] = node.into();
        }
        let extra = serde_json::json!({ "display": display });
        let mut machine = Running::start_logged(
            dir.path(),
            boot,
            &console,
            8,
            &none,
            &none,
            Some("apple-m1"),
            &extra,
            Some(
                "warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,vmlab_hv_devices::apple::agx=debug",
            ),
        );
        let display = dir.path().join("display.sock");
        let log = machine.wait_for("asahi init: shell");
        for line in ["Initialized asahi", "simple-framebuffer"] {
            assert!(
                log.contains(line),
                "the log lacks {line:?}\n{}",
                machine.diagnostics()
            );
        }
        let mut serial = console_client(&console);
        let mut n = 0;
        let fb = shell(
            &mut machine,
            &mut serial,
            &mut n,
            "cat /proc/device-tree/chosen/framebuffer*/format; echo; dmesg | grep -i -e simple -e 'fb0'",
        );
        eprintln!("== the framebuffer ==\n{fb}");
        let debug = if self.debug.is_empty() {
            String::new()
        } else {
            format!("ASAHI_MESA_DEBUG={} ", self.debug)
        };
        let run = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!(
                "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp {debug}{}/bin/{program}; echo {program} exit $?",
                gz30_driver_env(self.zink)
            ),
        );
        eprintln!("== {program} ==\n{run}");
        let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
        eprintln!("== vmlab-hv's GPU lines ==");
        for line in hv.lines().filter(|line| line.contains("agx")) {
            eprintln!("{line}");
        }
        let mut fixed = if self.vulkan {
            vec![
                format!("{program}: device Apple M1"),
                format!("{program}: driver Honeykrisp"),
            ]
        } else if self.zink {
            vec![
                format!("{program}: GL_RENDERER zink"),
                format!("{program}: modifier 0xc00000000000001,"),
            ]
        } else {
            vec![
                format!("{program}: GL_RENDERER Apple M1"),
                format!("{program}: modifier 0xc00000000000001,"),
            ]
        };
        fixed.push(format!("{program}: done"));
        fixed.push(format!("{program} exit 0"));
        for line in fixed
            .iter()
            .map(String::as_str)
            .chain(self.lines.iter().copied())
        {
            assert!(
                run.contains(line),
                "the program lacks {line:?}\n{run}\n{}",
                machine.diagnostics()
            );
        }
        // Where the program put the picture: "is at (x, y) of /dev/fb0".
        let place = run
            .split("the picture is at (")
            .nth(1)
            .and_then(|rest| rest.split(')').next())
            .and_then(|xy| {
                let (x, y) = xy.split_once(", ")?;
                Some((x.trim().parse::<u32>().ok()?, y.trim().parse::<u32>().ok()?))
            })
            .unwrap_or_else(|| panic!("the program names no place\n{run}"));
        for line in self.log_lines {
            assert!(
                hv.contains(line),
                "vmlab-hv's log lacks {line:?} (GU3, GU12)\n{}",
                machine.diagnostics()
            );
        }
        let (width, height, pixels, placeholder) = screenshot(&display);
        eprintln!("the screenshot is {width}x{height}, the picture at {place:?}");
        if let Some(path) = &self.screenshot {
            let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
            for y in 0..height {
                for x in 0..width {
                    ppm.extend_from_slice(&rgb_at(&pixels, width, x, y));
                }
            }
            std::fs::write(path, ppm).unwrap();
        }
        assert!(!placeholder, "the frame is a placeholder");
        assert!(
            place.0 + rw <= width && place.1 + rh <= height,
            "the picture of {rw}x{rh} at {place:?} is off the screen of {width}x{height}"
        );
        let (compared, edges, off) =
            gz11_compare((width, height, &pixels), place, (rw, rh, &rpixels));
        eprintln!(
            "{}: {compared} pixels compared, {edges} off the reference on its edges, {} elsewhere",
            self.label,
            off.len()
        );
        for (x, y, got, want) in off.iter().take(20) {
            eprintln!("  ({x}, {y}) is {got:?}, the reference {want:?}");
        }
        assert!(
            off.is_empty(),
            "{} pixels away from the edges differ from the reference",
            off.len()
        );
        assert!(
            edges * 50 <= compared,
            "{edges} of {compared} pixels on edges differ from the reference"
        );
        let complaints = hv_complaints(&machine);
        eprintln!("== serial ==\n{}", machine.serial());
        assert!(complaints.is_empty(), "{complaints:#?}");
        machine.quit();
    }
}

/// GZ22 (GP-i of GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`): the 16K
/// fork kernel of the stage gz22 (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`), whose
/// initramfs holds Mesa's Vulkan driver for the AGX with the loader and the
/// Vulkan program `gs3-vk`, with the image of the Vulkan tests
/// (`VMLAB_HV_TEST_APPLE_GZ22_DEQP`, `hv/scripts/asahi-deqp-vk.sh`) as the
/// ANS2's disk (GD24). `gs3-vk` creates the device on the driver whose ID is
/// Mesa's honeykrisp, clears an RGBA8 image of 100 by 70 in linear tiling,
/// draws one triangle of one colour (a push constant) from a vertex buffer
/// and reads the image back: at points away from the edges (GX5) the
/// pixels are the triangle's colour inside it and the clear colour outside.
/// Then the guest mounts the image and `deqp-vk` runs
/// `dEQP-VK.api.smoke.create_shader`, which passes. The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (just asahi-gz22)"
)]
fn a_vulkan_triangle_on_mesa_honeykrisp_is_drawn_and_deqp_vk_creates_a_shader() {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ22_DEQP"),
    ) else {
        eprintln!(
            "skipping the Vulkan triangle of apple GZ22: set VMLAB_HV_TEST_APPLE_GZ22_LINUX and \
             VMLAB_HV_TEST_APPLE_GZ22_DEQP (just asahi-gz22)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz22-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let disks = serde_json::json!([
        {"id": "vmlab-ans", "path": deqp, "format": "raw", "read_only": true,
         "vmstate": false, "bus": "apple_nvme"}
    ]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &disks,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk ==\n{run}");
    let deqp = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt && cd /mnt/deqp-vk && \
         LD_LIBRARY_PATH=/mnt/deqp-vk/lib:/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
         ./deqp-vk --deqp-case=dEQP-VK.api.smoke.create_shader --deqp-log-filename=/tmp/gz22.qpa \
         --deqp-log-images=disable --deqp-log-shader-sources=disable; echo deqp-vk exit $?; cd /",
    );
    eprintln!("== deqp-vk ==\n{deqp}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    for line in [
        "gs3-vk: device Apple M1",
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: the device is created",
        "gs3-vk: the frame is done",
        "gs3-vk: linear: 0 of 11 points are wrong",
        "gs3-vk: linear: the triangle is drawn",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    for line in [
        "Test case 'dEQP-VK.api.smoke.create_shader'..",
        "Pass (",
        "Passed:        1/1",
        "deqp-vk exit 0",
    ] {
        assert!(
            deqp.contains(line),
            "deqp-vk lacks {line:?}\n{deqp}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The machine of the Vulkan seams of GS3 (GZ22, GZ23): the 16K fork
/// kernel of the stage gz22 (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`) with the
/// image of the Vulkan tests (`VMLAB_HV_TEST_APPLE_GZ22_DEQP`) as the
/// ANS2's disk, at its shell, on the render node
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`); `software` there is the software Vulkan of the
/// description's `render_device`, lavapipe in a container (MD15, card
/// #1882). `None` when either input is not set.
fn gs3_machine(what: &str) -> Option<(tempfile::TempDir, Running, UnixStream)> {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ22_DEQP"),
    ) else {
        eprintln!(
            "skipping {what}: set VMLAB_HV_TEST_APPLE_GZ22_LINUX and VMLAB_HV_TEST_APPLE_GZ22_DEQP \
             (just asahi-gz23)"
        );
        return None;
    };
    Some(gz22_machine(&boot, &deqp, "hv-s1-apple-gs3-"))
}

/// The machine of [`gs3_machine`] with the log filter `log`, or `None`
/// with the skip line when its inputs are not set.
fn gs3_machine_logged(what: &str, log: &str) -> Option<(tempfile::TempDir, Running, UnixStream)> {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ22_DEQP"),
    ) else {
        eprintln!(
            "skipping {what}: set VMLAB_HV_TEST_APPLE_GZ22_LINUX and VMLAB_HV_TEST_APPLE_GZ22_DEQP \
             (just asahi-gz23)"
        );
        return None;
    };
    Some(gz22_machine_logged(
        &boot,
        &deqp,
        "hv-s1-apple-gs3-",
        Some(log),
    ))
}

/// The machine of the guest seams on the stage gz22: the 16K fork kernel
/// `boot` with the raw image `disk` as the ANS2's read-only disk, 8 vCPUs,
/// at its shell with the GPU driver bound, on the render node
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`). `prefix` names its temporary folder.
fn gz22_machine(
    boot: &Path,
    disk: &Path,
    prefix: &str,
) -> (tempfile::TempDir, Running, UnixStream) {
    gz22_machine_logged(boot, disk, prefix, None)
}

/// The machine of [`gz22_machine`], whose log filter is `log` when it is
/// given ([`Running::start_logged`]).
fn gz22_machine_logged(
    boot: &Path,
    disk: &Path,
    prefix: &str,
    log: Option<&str>,
) -> (tempfile::TempDir, Running, UnixStream) {
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new().prefix(prefix).tempdir().unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let disks = serde_json::json!([
        {"id": "vmlab-ans", "path": disk, "format": "raw", "read_only": true,
         "vmstate": false, "bus": "apple_nvme"}
    ]);
    let mut display = serde_json::json!({
        "device": "apple-boot-fb", "gpu": "agx",
        "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null,
    });
    if node == "software" {
        display["render_device"] = "software".into();
    } else {
        display["render_node"] = node.into();
    }
    let extra = serde_json::json!({ "display": display });
    let mut machine = Running::start_logged(
        dir.path(),
        boot,
        &console,
        8,
        &disks,
        &none,
        Some("apple-m1"),
        &extra,
        log,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let serial = console_client(&console);
    (dir, machine, serial)
}

/// The GPU lines of vmlab-hv's log, printed.
fn print_agx_lines(machine: &Running) {
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
}

/// GZ23 (GP-j of GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`), the seam
/// of textures by descriptor: on the machine of [`gs3_machine`],
/// `gs3-vk tex` writes an RGBA8 texture of 16 by 16 with three levels in
/// optimal tiling from the CPU (`VK_EXT_host_image_copy`) and draws a quad
/// over an image of 64 by 64 that samples it with two samplers of one
/// descriptor set: the left half at level 0 through a nearest sampler that
/// clamps to the edge, the right half at level 2 through a nearest sampler
/// that clamps to a custom border colour, which Mesa's driver emulates
/// through the sampler heap (GD19). Every pixel is read back: its texel of
/// the level, or the border colour. The texture and both samplers reach
/// the model only as descriptors in guest memory (rung 1 of GD18), and the
/// border's sampler only through the heap of the job's encoder parameters.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (just asahi-gz23)"
)]
fn a_textured_mipmapped_quad_with_two_samplers_on_mesa_honeykrisp_is_read_back() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine("the textured quad of apple GZ23")
    else {
        return;
    };
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk tex; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk tex ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: the device is created",
        "gs3-vk: tex: 3 levels written by the host",
        "gs3-vk: tex: the frame is done",
        "gs3-vk: tex: 0 of 4096 pixels are wrong",
        "gs3-vk: tex: the textured quad is drawn",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The status words a line of `deqp-vk` gives a case with (its
/// `qpGetTestResultName`; `DeviceLost` and `Waiver` since GZ31x).
const DEQP_RESULTS: &[&str] = &[
    "Pass",
    "Fail",
    "NotSupported",
    "QualityWarning",
    "CompatibilityWarning",
    "InternalError",
    "Crash",
    "Timeout",
    "ResourceError",
    "DeviceLost",
    "Waiver",
];

/// One case of a run of `deqp-vk`, as its output shows it: the name, the
/// line of its result (none when `deqp-vk` gave none), and the output from
/// its `Test case` line to the next.
#[derive(Debug, PartialEq)]
struct DeqpCase {
    name: String,
    result: Option<String>,
    text: String,
}

/// The cases of a run of `deqp-vk` in the order it ran them; the text
/// before the first case goes with the first.
fn deqp_cases(out: &str) -> Vec<DeqpCase> {
    let mut cases: Vec<DeqpCase> = Vec::new();
    let mut before = String::new();
    for line in out.lines() {
        if let Some(rest) = line.trim().strip_prefix("Test case '") {
            cases.push(DeqpCase {
                name: rest.split('\'').next().unwrap_or("").to_string(),
                result: None,
                text: std::mem::take(&mut before),
            });
        }
        let Some(case) = cases.last_mut() else {
            before.push_str(line);
            before.push('\n');
            continue;
        };
        case.text.push_str(line);
        case.text.push('\n');
        if case.result.is_none() && !line.trim().starts_with("Test case '") {
            let word = line.trim().split([' ', '(']).next().unwrap_or("");
            if DEQP_RESULTS.contains(&word) {
                case.result = Some(line.trim().to_string());
            }
        }
    }
    cases
}

/// The result of each case of a run of `deqp-vk`: the name, and the status
/// word of the line after it (`Pass`, `Fail`, `NotSupported`, ...).
fn deqp_results(out: &str) -> Vec<(String, String)> {
    deqp_cases(out)
        .into_iter()
        .filter_map(|case| Some((case.name, case.result?)))
        .collect()
}

/// The dEQP baseline of row GZ23: `dEQP-VK.api.smoke.triangle` and the 163
/// cases of `dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.basic_draw`
/// (the case list of GZ28 on the image), each run by `deqp-vk` in the
/// guest of [`gs3_machine`]. The test records: it prints each case with
/// its result and the counts, and holds only that every case gave one
/// (a crash of `deqp-vk` leaves the rest without), not that it passed. The
/// numbers are in `GZ23-REPORT.md`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (just asahi-gz23)"
)]
fn the_deqp_vk_baseline_of_gz23_gives_every_case_a_result() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine("the dEQP baseline of apple GZ23")
    else {
        return;
    };
    let mut n = 0;
    let mount = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt && \
         wc -l < /mnt/caselists/draw.dynamic_rendering.primary_cmd_buff.basic_draw.txt",
    );
    let listed: usize = mount
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .next_back()
        .unwrap_or_else(|| panic!("no case list\n{mount}"));
    let deqp = "cd /mnt/deqp-vk && LD_LIBRARY_PATH=/mnt/deqp-vk/lib:/lib:/usr/lib \
                MESA_SHADER_CACHE_DISABLE=true HOME=/tmp ./deqp-vk --deqp-log-images=disable \
                --deqp-log-shader-sources=disable";
    let mut results = Vec::new();
    for (what, args) in [
        (
            "triangle",
            "--deqp-case=dEQP-VK.api.smoke.triangle --deqp-log-filename=/tmp/gz23-tri.qpa",
        ),
        (
            "basic_draw",
            "--deqp-caselist-file=/mnt/caselists/draw.dynamic_rendering.primary_cmd_buff.basic_draw.txt \
             --deqp-log-filename=/tmp/gz23-draw.qpa",
        ),
    ] {
        let out = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!("{deqp} {args}; echo deqp-vk exit $?; cd /"),
        );
        eprintln!("== deqp-vk {what} ==\n{out}");
        results.extend(deqp_results(&out));
    }
    print_agx_lines(&machine);
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for (case, result) in &results {
        let word = result.split([' ', '(']).next().unwrap_or("").to_string();
        eprintln!("GZ23 baseline: {case} {result}");
        *counts.entry(word).or_default() += 1;
    }
    eprintln!(
        "GZ23 baseline: {} of {} cases gave a result: {counts:?}",
        results.len(),
        listed + 1
    );
    eprintln!("== serial ==\n{}", machine.serial());
    assert_eq!(
        results.len(),
        listed + 1,
        "a case of the baseline gave no result\n{}",
        machine.diagnostics()
    );
    machine.quit();
}

/// GZ24 (GP-j of GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`), the seam
/// of textures at an offset the thread computes: on the machine of
/// [`gs3_machine`], `gs3-vk pick` creates the device with
/// `VK_EXT_descriptor_indexing` and `shaderSampledImageArrayNonUniformIndexing`
/// and draws a quad over an image of 64 by 64 whose fragment shader picks,
/// for each 8 by 8 block, one of 64 combined image samplers by a value from
/// a storage buffer (`nonuniformEXT`), twice, with other values the second
/// time. Every pixel is read back as the colour of the layer its block
/// picked. The descriptors reach the model only at an offset the thread
/// computes, so each frame runs the probe and then the table of its keys
/// (rungs 2 and 3 of GD18); a GX16 line in vmlab-hv's log (a key the probe
/// lost, or a sample the table missed) fails the seam.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz24/seam.sh)"
)]
fn a_pick_of_64_textures_by_descriptor_indexing_on_mesa_honeykrisp_is_read_back() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine("the picked quad of apple GZ24") else {
        return;
    };
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk pick; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk pick ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: pick: VK_EXT_descriptor_indexing 1, shaderSampledImageArrayNonUniformIndexing 1",
        "gs3-vk: the device is created",
        "gs3-vk: pick: 64 layers written by the host",
        "gs3-vk: pick: frame 0: 0 of 4096 pixels are wrong",
        "gs3-vk: pick: frame 1: 0 of 4096 pixels are wrong",
        "gs3-vk: pick: the picked quad is drawn",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let gx16: Vec<&str> = hv.lines().filter(|l| l.contains("GX16")).collect();
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(gx16.is_empty(), "{gx16:#?}");
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ24, the seam on the GL driver: the 16K fork kernel of the stage gz22
/// (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`), whose tree has the OpenGL ES 3.2
/// program `gz24-pick`. Eight quads of 32 by 32 each sample `ts[pick]`, an
/// array of eight samplers indexed by a uniform the program sets before
/// each draw, in two orders over two frames, and every pixel a pixel inside
/// a quad is read back as the colour of the texture its quad picked. Mesa's
/// GL driver reaches such an element through its texture table in memory at
/// an offset computed from the uniform (GD18). The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz24/seam.sh)"
)]
fn an_array_of_samplers_indexed_by_a_uniform_on_mesa_asahi_is_read_back() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ22_LINUX") else {
        eprintln!(
            "skipping the GL seam of apple GZ24: set VMLAB_HV_TEST_APPLE_GZ22_LINUX (measure/gz24/seam.sh)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz24-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz24-pick; \
         echo gz24-pick exit $?",
    );
    eprintln!("== gz24-pick ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gz24-pick: GL_RENDERER Apple M1",
        "gz24-pick: frame 1: 0 of 7200 pixels are wrong",
        "gz24-pick: frame 2: 0 of 7200 pixels are wrong",
        "gz24-pick: every quad shows the texture its uniform picked, in both frames",
        "gz24-pick: done",
        "gz24-pick exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ24, the baseline of `dEQP-VK.descriptor_indexing.*`: on the machine
/// of [`gs3_machine`], `deqp-vk` runs the case list of the group from the
/// must-pass list `vk-default` of the image in one process, and every case
/// gives a result (no crash, no hang). The result of each case and
/// vmlab-hv's GPU lines are printed for the report, which names each
/// failure; the pass rate is not asserted.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz24/seam.sh)"
)]
fn the_deqp_vk_descriptor_indexing_baseline_of_gz24_gives_every_case_a_result() {
    let Some((_dir, mut machine, mut serial)) =
        gs3_machine("the dEQP descriptor_indexing baseline of apple GZ24")
    else {
        return;
    };
    let mut n = 0;
    let mount = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt && \
         wc -l < /mnt/caselists/descriptor_indexing.txt",
    );
    let listed: usize = mount
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .next_back()
        .unwrap_or_else(|| panic!("no case list\n{mount}"));
    let out = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "cd /mnt/deqp-vk && LD_LIBRARY_PATH=/mnt/deqp-vk/lib:/lib:/usr/lib \
         MESA_SHADER_CACHE_DISABLE=true HOME=/tmp ./deqp-vk --deqp-log-images=disable \
         --deqp-log-shader-sources=disable \
         --deqp-caselist-file=/mnt/caselists/descriptor_indexing.txt \
         --deqp-log-filename=/tmp/gz24-di.qpa; echo deqp-vk exit $?; cd /",
    );
    eprintln!("== deqp-vk descriptor_indexing ==\n{out}");
    let results = deqp_results(&out);
    print_agx_lines(&machine);
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for (case, result) in &results {
        let word = result.split([' ', '(']).next().unwrap_or("").to_string();
        eprintln!("GZ24 baseline: {case} {result}");
        *counts.entry(word).or_default() += 1;
    }
    eprintln!(
        "GZ24 baseline: {} of {listed} cases gave a result: {counts:?}",
        results.len()
    );
    eprintln!("== serial ==\n{}", machine.serial());
    assert_eq!(
        results.len(),
        listed,
        "a case of the baseline gave no result\n{}",
        machine.diagnostics()
    );
    machine.quit();
}

/// GZ27c (GP-m of GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`), the seam
/// of sparse resources: on the machine of [`gs3_machine`], `gs3-vk sparse`
/// binds the top two of the four blocks of a sparse RGBA8 image of 256 by
/// 256 with `vkQueueBindSparse`, renders a pattern into all of it, and
/// reads every texel back through the sparse forms of a fetch and a sample
/// with the residency code: the top half is the pattern and resident, the
/// bottom half zero and not resident. It binds the other two blocks,
/// renders the pattern again with another salt and reads every texel
/// resident. Then a compute shader writes a sparse buffer of four blocks,
/// bound half and then all in the reverse order of its memory, and the CPU
/// reads each word through the memory behind its block. The page table of
/// the image, its residency codes and the binds of both reach the model
/// only through guest memory and the guest's GPU page tables (GD20).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (just asahi-gz27c)"
)]
fn a_sparse_image_and_a_sparse_buffer_on_mesa_honeykrisp_follow_their_binds() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine("the sparse frames of apple GZ27c")
    else {
        return;
    };
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk sparse; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk sparse ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: the device is created",
        "gs3-vk: sparse: round 1: 2 of 4 blocks bound",
        "gs3-vk: sparse: round 1: 0 of 65536 pixels are wrong: 32768 resident, 32768 not resident",
        "gs3-vk: sparse: round 2: 4 of 4 blocks bound",
        "gs3-vk: sparse: round 2: 0 of 65536 pixels are wrong: 65536 resident, 0 not resident",
        "gs3-vk: sparse: buffer 1: 0 of 32768 words are wrong, 0 words of unbound memory written",
        "gs3-vk: sparse: buffer 2: 0 of 65536 words are wrong",
        "gs3-vk: sparse: the sparse image and buffer are right",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ26b2b (GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`), the seam of
/// layered render passes and of eight colour attachments: on the machine
/// of [`gs3_machine`], `gs3-vk layers` renders one render pass of three
/// layers into an RGBA8 image of three layers in optimal tiling, each
/// layer cleared and given the triangle by the instance of its index
/// (`gl_Layer`) in a colour of that layer, and reads every layer back
/// through VK_EXT_host_image_copy. `gs3-vk eight` renders one triangle
/// into eight linear RGBA8 attachments, each with a clear colour and a
/// triangle colour of its own. The layers of the render reach the model
/// through the vertex job's tiling parameters, the layered background and
/// end-of-tile programs and the layer word of the vertex program; the
/// host renders them in one layered rendering of a 2D-array view.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (measure/gz26b2b/run.sh)"
)]
fn a_layered_image_and_eight_attachments_on_mesa_honeykrisp_are_rendered() {
    let Some((_dir, mut machine, mut serial)) =
        gs3_machine("the layered and eight-attachment frames of apple GZ26b2b")
    else {
        return;
    };
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    for (mode, lines) in [
        (
            "layers",
            &[
                "gs3-vk: layers: shaderOutputLayer 1, hostImageCopy 1",
                "gs3-vk: layers: the frame of 3 layers is done",
                "gs3-vk: layers: 0 of 33 points are wrong",
                "gs3-vk: layers: each layer is cleared and has its triangle",
            ][..],
        ),
        (
            "eight",
            &[
                "gs3-vk: eight: the frame of 8 attachments is done",
                "gs3-vk: eight: 0 of 88 points are wrong",
                "gs3-vk: eight: each attachment is cleared and has its triangle",
            ][..],
        ),
    ] {
        let run = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!("{env} /bin/gs3-vk {mode}; echo gs3-vk exit $?"),
        );
        eprintln!("== gs3-vk {mode} ==\n{run}");
        for line in ["gs3-vk: driver Honeykrisp", "gs3-vk: the device is created"]
            .iter()
            .chain(lines)
            .chain(&["gs3-vk: done", "gs3-vk exit 0"])
        {
            assert!(
                run.contains(line),
                "gs3-vk {mode} lacks {line:?}\n{run}\n{}",
                machine.diagnostics()
            );
        }
    }
    print_agx_lines(&machine);
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ26b2c and GZ26b2d (GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`),
/// the seam of samples on the host: on the machine of [`gs3_machine`],
/// `gs3-vk samples` clears an RGBA8 image of 4 samples and draws the
/// triangle in one render pass, loads it in a second that draws a second
/// triangle, and loads it in a third whose draw over the image, run once
/// per sample, reads its sample through local read and stores it into a
/// storage buffer. Every sample of every pixel is the triangles' cover of
/// its standard location, pixels on the edges hold both colours, and the
/// shader's read equals the CPU's read of the image's memory in the
/// GPU-tiled layout, word for word. `gs3-vk samples2` is the same of 2
/// samples, read through the shader alone (F5 of `GZ26b2c-REPORT.md`). The
/// host draws the render passes into a host image of the samples, uploaded
/// and read back sample by sample; the loads' background programs load
/// the multisampled target, and the read's fragment program fetches the
/// samples of a multisampled texture and stores from a fragment shader.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (measure/gz26b2d/run.sh)"
)]
fn a_multisampled_image_on_mesa_honeykrisp_is_read_back_sample_by_sample() {
    let Some((_dir, mut machine, mut serial)) =
        gs3_machine("the multisampled frames of apple GZ26b2c and GZ26b2d")
    else {
        return;
    };
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    for (mode, samples, total) in [("samples", 4, 16384), ("samples2", 2, 8192)] {
        let run = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!("{env} /bin/gs3-vk {mode}; echo gs3-vk exit $?"),
        );
        eprintln!("== gs3-vk {mode} ==\n{run}");
        let done = format!("gs3-vk: samples: the frame of {samples} samples is done");
        let right = format!("gs3-vk: samples: 0 of {total} samples are wrong");
        let mut lines = vec![
            "gs3-vk: driver Honeykrisp",
            "gs3-vk: the device is created",
            done.as_str(),
            right.as_str(),
            " 0 unread",
            "gs3-vk: samples: every sample is read back as its location's cover",
            "gs3-vk: done",
            "gs3-vk exit 0",
        ];
        if samples == 4 {
            lines.push("gs3-vk: samples: 0 samples of the shader's read differ from the memory's");
        }
        for line in lines {
            assert!(
                run.contains(line),
                "gs3-vk {mode} lacks {line:?}\n{run}\n{}",
                machine.diagnostics()
            );
        }
    }
    print_agx_lines(&machine);
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ26b3 (GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`), the seam of
/// spilled attachments: on the machine of [`gs3_machine`], `gs3-vk
/// eight32` renders one triangle into eight linear RGBA32F attachments,
/// each with a clear colour and a triangle colour of its own, and checks
/// the floats of each point exactly. Eight RGBA32F targets are 128 bytes
/// a pixel, past the 64 of a sample, so Mesa's driver keeps the first four
/// in the tilebuffer and spills the last four: its background program
/// clears them and its fragment program writes them as images, through
/// the descriptors of `hk_usc_upload_spilled_rt_descs`, which the model
/// reaches by address. `VMLAB_HV_TEST_APPLE_GZ26B3_MESA_DEBUG` set runs
/// the guest program with `AGX_MESA_DEBUG=shaders`, which prints every
/// program Mesa's compiler writes.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (measure/gz26b3/run.sh)"
)]
fn eight_rgba32f_attachments_on_mesa_honeykrisp_spill_and_are_rendered() {
    let Some((_dir, mut machine, mut serial)) =
        gs3_machine("the frame of eight RGBA32F attachments of apple GZ26b3")
    else {
        return;
    };
    let mut n = 0;
    let debug = std::env::var_os("VMLAB_HV_TEST_APPLE_GZ26B3_MESA_DEBUG").is_some();
    let env = format!(
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp{}",
        if debug { " AGX_MESA_DEBUG=shaders" } else { "" }
    );
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk eight32; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk eight32 ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: the device is created",
        "gs3-vk: eight32: the frame of 8 attachments is done",
        "gs3-vk: eight32: 0 of 88 points are wrong",
        "gs3-vk: eight32: each attachment is cleared and has its triangle",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "gs3-vk eight32 lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ26b4: `gs3-vk <mode>` of the frame of eight RGBA32F attachments of
/// GZ26b3 on the machine of [`gs3_machine`], and its lines checked.
/// `VMLAB_HV_TEST_APPLE_GZ26B3_MESA_DEBUG` set runs it with
/// `AGX_MESA_DEBUG=shaders`.
fn gs3_eight32(mode: &str) {
    let Some((_dir, mut machine, mut serial)) =
        gs3_machine(&format!("the frame {mode} of apple GZ26b4"))
    else {
        return;
    };
    let mut n = 0;
    let debug = std::env::var_os("VMLAB_HV_TEST_APPLE_GZ26B3_MESA_DEBUG").is_some();
    let env = format!(
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp{}",
        if debug { " AGX_MESA_DEBUG=shaders" } else { "" }
    );
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk {mode}; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk {mode} ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp".to_string(),
        format!("gs3-vk: {mode}: the frame of 8 attachments is done"),
        format!("gs3-vk: {mode}: 0 of 88 points are wrong"),
        format!("gs3-vk: {mode}: each attachment is cleared and has its triangle"),
        "gs3-vk: done".to_string(),
        "gs3-vk exit 0".to_string(),
    ] {
        assert!(
            run.contains(&line),
            "gs3-vk {mode} lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ26b4 (F5 of `GZ26b3-REPORT.md`): `gs3-vk blend32` blends the triangle
/// into each of the eight RGBA32F attachments of GZ26b3, its colour added
/// to the clear. Mesa's epilog loads each spilled attachment from its
/// memory, through the texture descriptor of the table of
/// `hk_usc_upload_spilled_rt_descs`, before it stores the sum.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (measure/gz26b4/run.sh)"
)]
fn eight_rgba32f_attachments_on_mesa_honeykrisp_blend_into_their_spilled_memory() {
    gs3_eight32("blend32");
}

/// GZ26b4: `gs3-vk samples32` draws the frame of GZ26b3 into eight RGBA32F
/// attachments of 4 samples in optimal tiling, and checks every sample of
/// each point in the images' memory. Mesa's driver spills the last four
/// and writes each sample of them by address, through a PBE descriptor of
/// the table that binds the image as a buffer texture (GZ16e's form).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (measure/gz26b4/run.sh)"
)]
fn eight_multisampled_rgba32f_attachments_on_mesa_honeykrisp_spill_every_sample() {
    gs3_eight32("samples32");
}

/// GZ26c (GS3 in `hv/docs/plans/phase-asahi/GS1-GPU.md`), the seam of a
/// suspended render pass: on the machine of [`gs3_machine`], `gs3-vk
/// suspend` draws the frame of `gs3-vk samples` in one render pass of
/// dynamic rendering, suspended at the end of the first command buffer
/// (the clear and the first triangle) and resumed in the second (the
/// second triangle), both submitted in one batch, into an RGBA8 image of 4
/// samples in optimal tiling. The CPU reads every sample from the image's
/// memory: each is the triangles' cover of its standard location. Mesa's
/// driver ends the suspended part with a store of every sample and begins
/// the resumed part with a load of every sample, which the host draws into
/// its multisampled image.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (measure/gz26c/run.sh)"
)]
fn a_multisampled_render_pass_on_mesa_honeykrisp_is_suspended_resumed_and_read_back() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine_logged(
        "the suspended multisampled render pass of apple GZ26c",
        "warn,vmlab_hv_vmm::apple=info,vmlab_hv_vmm::vcpu::emulated=info,\
             vmlab_hv_devices::apple::agx=info,vmlab_hv_devices::apple::agx::jobs=debug",
    ) else {
        return;
    };
    let before = render_jobs(&machine);
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk suspend; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk suspend ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: the device is created",
        "gs3-vk: suspend: the frame of 4 samples is done",
        "gs3-vk: suspend: 0 of 16384 samples are wrong",
        "gs3-vk: suspend: every sample is read back as its location's cover",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "gs3-vk suspend lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    // N1 of #1846 (GZ26d): the suspended render pass is two control
    // streams, so two render jobs, each a vertex and a fragment job, and
    // the render pass that reads the samples through local read is the
    // third. A suspended pass run as one job would give two.
    let after = render_jobs(&machine);
    let jobs = (after.0 - before.0, after.1 - before.1);
    eprintln!(
        "== render jobs of gs3-vk suspend: {} vertex, {} fragment ==",
        jobs.0, jobs.1
    );
    assert!(
        jobs == (3, 3),
        "gs3-vk suspend ran {jobs:?} vertex and fragment jobs, not three of each\n{}",
        machine.diagnostics()
    );
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The vertex and fragment jobs that vmlab-hv's log says are done so far:
/// the lines of each job at debug (`vmlab_hv_devices::apple::agx::jobs`).
fn render_jobs(machine: &Running) -> (usize, usize) {
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let count = |name: &str| {
        let what = format!(": {name} job ");
        hv.lines()
            .filter(|l| l.contains(&what) && l.contains(" is done"))
            .count()
    };
    (count("vertex"), count("fragment"))
}

/// The dEQP baseline of GZ26c for render passes: the 9 cases of
/// `dEQP-VK.renderpasses.renderpass1.suballocation.simple` (the name at
/// the pin of `deqp-vk` of the group the card calls
/// `renderpass.suballocation.simple`), each run by a start of
/// `deqp-vk` of its own on the machine of [`gs3_machine`]. The test
/// records (see [`deqp_vk_cases_each_give_a_result`], with the inputs
/// `VMLAB_HV_TEST_APPLE_GZ26C_*`); the numbers are in `GZ26c-REPORT.md`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (measure/gz26c/run.sh)"
)]
fn the_deqp_vk_renderpass_cases_of_gz26c_each_give_a_result() {
    deqp_vk_cases_each_give_a_result(
        "renderpasses.renderpass1.suballocation.simple",
        "GZ26C",
        "the render pass dEQP baseline of apple GZ26c",
    );
}

/// The dEQP baseline of GZ26c for multiview: the 8 cases of
/// `dEQP-VK.multiview.masks`, each run by a start of `deqp-vk` of its own
/// on the machine of [`gs3_machine`]. The test records (see
/// [`deqp_vk_cases_each_give_a_result`], with the inputs
/// `VMLAB_HV_TEST_APPLE_GZ26C_*`); the numbers are in `GZ26c-REPORT.md`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (measure/gz26c/run.sh)"
)]
fn the_deqp_vk_multiview_cases_of_gz26c_each_give_a_result() {
    deqp_vk_cases_each_give_a_result(
        "multiview.masks",
        "GZ26C",
        "the multiview dEQP baseline of apple GZ26c",
    );
}

/// The dEQP baselines of GZ27c: the cases of one case list of the image
/// of [`gs3_machine`], `VMLAB_HV_TEST_APPLE_GZ27C_LIST` (else
/// `sparse_resources.image_sparse_residency.2d`; the other is
/// `sparse_resources.buffer.ssbo`), from the case
/// `VMLAB_HV_TEST_APPLE_GZ27C_FROM` (0) for `VMLAB_HV_TEST_APPLE_GZ27C_COUNT`
/// cases (all), each run by a start of `deqp-vk` of its own, so that each
/// line vmlab-hv logs about the GPU is kept with the case that made it.
/// The test records: it holds only that every case gave a result (a crash
/// of `deqp-vk` gives none), and appends `@R <case> <result>` and
/// `@H <case> <line of vmlab-hv>` for each case to
/// `VMLAB_HV_TEST_APPLE_GZ27C_OUT` when it is set. The numbers are in
/// `GZ27-REPORT.md`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (just asahi-gz27c)"
)]
fn the_deqp_vk_sparse_cases_of_gz27c_each_give_a_result() {
    let list = std::env::var("VMLAB_HV_TEST_APPLE_GZ27C_LIST")
        .ok()
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| "sparse_resources.image_sparse_residency.2d".into());
    deqp_vk_cases_each_give_a_result(&list, "GZ27C", "the sparse dEQP baselines of apple GZ27c");
}

/// The dEQP baseline of GZ28 (`hv/docs/plans/phase-asahi/GS1-GPU.md`):
/// the cases of one case list of GZ28 on the image of [`gs3_machine`],
/// `VMLAB_HV_TEST_APPLE_GZ28_LIST` (else `api.smoke`), with
/// `VMLAB_HV_TEST_APPLE_GZ28_FROM` and `_COUNT` for a part of a long list,
/// each run by a start of `deqp-vk` of its own. The test records (see
/// [`deqp_vk_cases_each_give_a_result`], with the inputs
/// `VMLAB_HV_TEST_APPLE_GZ28_*`); the numbers are in `GZ28-REPORT.md`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (measure/gz28/run.sh)"
)]
fn the_deqp_vk_cases_of_gz28_each_give_a_result() {
    let list = std::env::var("VMLAB_HV_TEST_APPLE_GZ28_LIST")
        .ok()
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| "api.smoke".into());
    deqp_vk_cases_each_give_a_result(&list, "GZ28", "the dEQP baseline of apple GZ28");
}

/// The gate's sample of the GZ28 baseline: cases of each group that pass
/// on the model, and one case of each cause that GZ28a to GZ28z fixed,
/// fixed here (`GZ28-REPORT.md` says how they were chosen).
const GZ28_SAMPLE: &[&str] = &[
    "dEQP-VK.api.smoke.triangle",
    "dEQP-VK.api.smoke.asm_triangle",
    "dEQP-VK.api.smoke.unused_resolve_attachment",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.basic_draw.draw.line_list.1",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.basic_draw.draw_indexed.triangle_strip.45",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.basic_draw.draw_indirect.line_strip.45_single_command",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indexed_draw.draw_indexed_triangle_list",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indexed_draw.draw_indexed_bindindexbuffer2_nulldescriptor_maintenance6",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indirect_draw.indexed_alloc_offset_16.indirect_draw_count.triangle_strip",
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indirect_draw.indexed_data_from_compute.indirect_draw_instanced.no_first_instance.triangle_list_multi_draw",
    "dEQP-VK.compute.pipeline.basic.copy_image_to_ssbo_small",
    "dEQP-VK.compute.pipeline.basic.atomic_barrier_sum_small",
    "dEQP-VK.compute.pipeline.basic.replicated_composites_vector_constant",
    "dEQP-VK.glsl.440.linkage.varying.component.frag_out.vec4.as_vec3_float",
    "dEQP-VK.glsl.conversions.vector_combine.float_float_float_to_uvec3_fragment",
    "dEQP-VK.glsl.derivate.dfdycoarse.private_store.float_highp",
    "dEQP-VK.glsl.indexing.matrix_subscript.mat4x2_static_loop_write_dynamic_read_vertex",
    "dEQP-VK.glsl.loops.special.for_uniform_iterations.single_statement_vertex",
    "dEQP-VK.glsl.matrix.mul.dynamic.highp_vec4_mat4_vertex",
    "dEQP-VK.glsl.operator.binary_operator.right_shift_assign_effect.highp_uvec2_int_fragment",
    "dEQP-VK.glsl.swizzles.vector_swizzles.mediump_ivec3_bbbb_vertex",
    "dEQP-VK.geometry.input.basic_primitive.lines",
    "dEQP-VK.geometry.basic.output_0_and_128",
    "dEQP-VK.tessellation.common_edge.quads_equal_spacing",
    "dEQP-VK.tessellation.shader_input_output.patch_vertices_5_in_10_out",
    // Card GZ28g2 (#2072): one case of each cause that GZ28a to GZ28z fixed.
    // #1945 (GZ28a): F6, a vertex module's texture in the set of its stage
    "dEQP-VK.glsl.texture_functions.textureoffset.repeat.usampler2d_vertex",
    // #1945 (GZ28a): S5, the fast clear of a compressed image read through its metadata
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indexed_draw.draw_indexed_bindindexbuffer2_maintenance6",
    // #1946 (GZ28b): a kernel that writes a compressed image
    "dEQP-VK.glsl.texture_functions.texturegradclamp.usampler2d_fragment",
    // #1946 (GZ28b): the levels a PBE names
    "dEQP-VK.texture.compressed_3D.etc2_r8g8b8a8_unorm_block_3d_npot",
    // #1947 (GZ28c): a texel offset that is not a constant, outside a gather
    "dEQP-VK.glsl.texture_functions.textureprojoffset_pcoffset.mirrored_repeat.isampler2d_vec4_bias_fragment",
    // #1948 (GZ28d): a draw of more than one viewport
    "dEQP-VK.tessellation.tess_io.max_in_out.32_bits_only.permutation_0.tcs_patch_writes_reads_tes_reads",
    // #1949 (GZ28e): F12, a fragment shader's storage images by address
    "dEQP-VK.geometry.layered.1d_array.12_1_6.secondary_cmd_buffer",
    // #1949 (GZ28e): F13, an integer store into a signed render target
    "dEQP-VK.glsl.440.linkage.varying.component.frag_out.ivec2.as_int_int",
    // #1949 (GZ28e): F14, `backfacing` in a fragment program
    "dEQP-VK.glsl.builtin_var.frontfacing.add_ubo_load.triangle_list.front_and_back",
    // #1950 (GZ28f): the stack ops, a temporary array
    "dEQP-VK.glsl.indexing.tmp_array.vec3_const_write_dynamic_read_fragment",
    // #1950 (GZ28f): the stack ops, a shared atomic
    "dEQP-VK.glsl.atomic_operations.add_signed_compute_shared",
    // #1951 (GZ28g) and #1969 (GZ28m, T4): F7's 3D filtering, a loaded view past its sides' levels
    "dEQP-VK.texture.filtering.3d.combinations.linear_mipmap_linear.linear.clamp_to_border.repeat.repeat",
    // #1958 (GZ28i): F8, the vertex jobs that lost the device
    "dEQP-VK.glsl.texture_functions.texturegrad.sampler2d_float_vertex",
    // #1959 (GZ28j) and #1965 (GZ28l): F9, a one-level view that reads past its image
    "dEQP-VK.texture.compressed.bc1_rgba_srgb_block_2d_compute_pot_compute",
    // #1959 (GZ28j): F10, metadata that is not metadata
    "dEQP-VK.glsl.texture_gather.offset.min_required_offset.2d.rgba8.size_npot.mirrored_repeat_clamp_to_edge",
    // #1960 (GZ28k): the depth comparison of a shadow sample
    "dEQP-VK.glsl.texture_functions.textureoffset.clamp_to_edge.sampler2dshadow_fragment",
    // #1965 (GZ28l): the channel a component takes in a store
    "dEQP-VK.compute.pipeline.basic.image_atomic_op_local_size_1",
    // #1969 (GZ28m): F16, a no-op fragment program
    "dEQP-VK.query_pool.statistics_query.vertex_shader_invocations.secondary.32bits_triangle_strip",
    // #1969 (GZ28m): F17, a store by address of fewer than four channels
    "dEQP-VK.glsl.builtin_var.fragdepth.line_list_d32_sfloat_no_depth_clamp",
    // #1977 (GZ28o): the tile mode of the multisample cases
    "dEQP-VK.glsl.builtin_var.fragdepth.triangle_list_d32_sfloat_multisample_4",
    // #1993 (GZ28q): a cube sampled without seamless filtering
    "dEQP-VK.texture.filtering.cube.combinations.linear.linear.clamp_to_edge.repeat.non_seamless",
    // #1994 (GZ28r): R1, a load of rg11b10f
    "dEQP-VK.texture.filtering.2d.formats.b10g11r11_ufloat.linear",
    // #1994 (GZ28r): R1, a load of rgb9e5
    "dEQP-VK.texture.filtering.2d.formats.e5b9g9r9_ufloat.nearest_mipmap_linear",
    // #1994 (GZ28r): R2, the packed channels with a one-bit alpha
    "dEQP-VK.texture.filtering.2d.formats.a1r5g5b5_unorm.linear_mipmap_linear",
    // #1994 (GZ28r): R3, a sampler of unnormalised coordinates
    "dEQP-VK.texture.filtering.unnormal.formats.r8g8b8a8_unorm.linear",
    // #1994 (GZ28r): R4, a texel buffer read to its last element
    "dEQP-VK.texture.texel_buffer.uniform.packed.a8b8g8r8-unorm-pack32",
    // #1995 (GZ28s) and #2055 (GZ28z): ASTC LDR decoded at upload
    "dEQP-VK.texture.compressed.astc_10x10_unorm_block_2d_npot",
    // #2004 (GZ28t): the level query `query_lod`
    "dEQP-VK.glsl.texture_functions.query.texturequerylod.sampler2d_float_fragment",
    // #2005 (GZ28u): the sparse form of a sample of a cube
    "dEQP-VK.glsl.texture_functions.texture.sparse_isamplercube_fragment",
    // #2006 (GZ28v): a state store at an offset the preamble computes
    "dEQP-VK.glsl.opaque_type_indexing.sampler.uniform.fragment.sampler2d",
    // #2006 (GZ28v): a kernel that runs the probe
    "dEQP-VK.glsl.opaque_type_indexing.sampler.dynamically_uniform.compute.sampler2d",
    // #2007 (GZ28w, W3): a device atomic in a fragment shader
    "dEQP-VK.glsl.opaque_type_indexing.atomic_counter.dynamically_uniform_fragment",
    // #2048 (GZ28x): the two subgroup registers in a vertex or fragment program
    "dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.indexed_draw.draw_indexed_count_nulldescriptor_maintenance6",
    // #2053 (GZ28y): Y1, a launch past 65,535 thread groups on an axis
    "dEQP-VK.glsl.builtin.precision_fconvert.f16_to_f32_size_1",
    // #2053 (GZ28y): Y2, fp16 conversions
    "dEQP-VK.glsl.builtin.precision_fp16_storage16b.inverse.compute.mat4",
    // #2053 (GZ28y): Y3, coefficient registers bound past the UVS
    "dEQP-VK.glsl.indexing.varying_array.float_dynamic_write_dynamic_read",
    // #2053 (GZ28y): Y4, a level under a tile is not compressed
    "dEQP-VK.glsl.texture_gather.offset.min_required_offset.2d.rgba8i.size_npot.mirrored_repeat_clamp_to_edge",
];

/// The gate's sample of GZ28 (`hv/docs/plans/phase-asahi/GS1-GPU.md`):
/// every case of [`GZ28_SAMPLE`], each run by a start of `deqp-vk` of its
/// own in the guest of [`gs3_machine`], passes. On the render node of
/// [`gz22_machine`], `software` for lavapipe in a container (MD15).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (measure/gz28/run.sh sample)"
)]
fn the_deqp_vk_sample_of_gz28_passes() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine("the dEQP sample of apple GZ28") else {
        return;
    };
    let mut n = 0;
    let mount = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt; echo mount exit $?",
    );
    assert!(
        mount.contains("mount exit 0"),
        "{mount}\n{}",
        machine.diagnostics()
    );
    let deqp = "cd /mnt/deqp-vk && LD_LIBRARY_PATH=/mnt/deqp-vk/lib:/lib:/usr/lib \
                MESA_SHADER_CACHE_DISABLE=true HOME=/tmp ./deqp-vk --deqp-log-images=disable \
                --deqp-log-shader-sources=disable --deqp-log-filename=/tmp/cases.qpa";
    let mut failed = Vec::new();
    for name in GZ28_SAMPLE {
        // The host time of each case is printed, a measurement and not a limit.
        let started = Instant::now();
        let out = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!("{deqp} --deqp-case={name}; echo deqp-vk exit $?; cd /"),
        );
        let result = deqp_results(&out)
            .into_iter()
            .find(|(case, _)| case == name)
            .map(|(_, result)| result);
        eprintln!(
            "GZ28 sample: {name} {result:?} {:.1} s",
            started.elapsed().as_secs_f64()
        );
        if !result.as_deref().is_some_and(|r| r.starts_with("Pass")) {
            failed.push(format!("{name}: {result:?}\n{out}"));
        }
    }
    print_agx_lines(&machine);
    assert!(
        failed.is_empty(),
        "{} of {} cases of the sample did not pass:\n{}",
        failed.len(),
        GZ28_SAMPLE.len(),
        failed.join("\n")
    );
    machine.quit();
}

fn gpu_line(line: &str) -> bool {
    line.contains("agx") || line.contains("amdgpu") || line.contains("radv")
}

/// Join the UART newline offsets in the host log to the case headers in
/// execution order. Startup belongs to the first case, even if it crashed
/// before printing a header. Never guess across a missing boundary.
fn batch_gpu_lines(log: &str, offsets: &[u64]) -> Vec<Vec<String>> {
    let mut cases = vec![Vec::new(); offsets.len().max(1)];
    let mut next = 0;
    for line in log.lines() {
        if line.contains("apple_uart0_lines")
            && let Ok(record) = serde_json::from_str::<serde_json::Value>(line)
            && record["target"] == "apple_uart0_lines"
        {
            let offset = record["message"].as_str().unwrap().parse::<u64>().unwrap();
            if offsets.get(next) == Some(&offset) {
                next += 1;
            }
            continue;
        }
        if gpu_line(line) {
            cases[next.saturating_sub(1)].push(line.to_owned());
        }
    }
    assert_eq!(next, offsets.len(), "missing UART case boundary in hv.log");
    cases
}

#[test]
fn batch_gpu_lines_follow_serial_order_even_in_one_poll() {
    let bytes = b"\xff\nTest case 'b'..\r\n  Pass\nTest case 'a'..\n  Fail\nTest case 'c'..\n";
    let offsets = case_offsets(100, bytes);
    assert_eq!(offsets, [119, 142, 165]);
    let marker =
        |offset| serde_json::json!({"target": "apple_uart0_lines", "message": format!("{offset}")});
    let log = format!(
        "agx startup\n{}\n{}\nagx b\n{}\nradv a\n{}\n",
        marker(102),
        marker(offsets[0]),
        marker(offsets[1]),
        marker(offsets[2])
    );
    let lines = batch_gpu_lines(&log, &offsets);
    assert_eq!(lines[0], ["agx startup", "agx b"]);
    assert_eq!(lines[1], ["radv a"]);
    assert!(lines[2].is_empty());
}

#[test]
#[should_panic(expected = "missing UART case boundary")]
fn batch_gpu_lines_reject_a_lost_boundary() {
    batch_gpu_lines("agx startup\n", &[100, 200]);
}

/// What the runner of [`deqp_vk_cases_each_give_a_result`] counts, and
/// the file its lines go to.
struct Tally {
    row: String,
    record: Option<std::fs::File>,
    counts: std::collections::BTreeMap<String, usize>,
    missing: Vec<String>,
    cut: Vec<String>,
}

impl Tally {
    /// The lines of one case: `first` (its `@I` or `@S` lines), the
    /// kernel's lines in `out` and in `ring` (`@C`, `@K`), its result
    /// (`@R`), its host time (`@T`) and the lines of vmlab-hv `hv` (`@H`).
    #[allow(clippy::too_many_arguments)]
    fn case(
        &mut self,
        name: &str,
        result: Option<&str>,
        out: &str,
        ring: &str,
        took: f64,
        first: Vec<String>,
        hv: &[String],
    ) {
        let row = &self.row;
        let mut lines = first;
        // GZ31n: a kernel line on the console in spite of the level, by
        // the case whose output it came into, and the kernel's lines of
        // the case from its ring.
        for (line, inside) in kernel_lines_in(out) {
            if inside {
                eprintln!("{row} {name}: the kernel cut a line of the console: {line}");
                self.cut.push(format!("{name}: {line}"));
                lines.push(format!("@C {name} {line}"));
            } else {
                lines.push(format!("@K {name} {line}"));
            }
        }
        lines.extend(
            ring.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| format!("@K {name} {line}")),
        );
        match result {
            Some(result) => {
                let word = result.split([' ', '(']).next().unwrap_or("").to_string();
                *self.counts.entry(word).or_default() += 1;
                lines.push(format!("@R {name} {result}"));
            }
            None => {
                self.missing.push(name.to_string());
                lines.push(format!("@R {name} NoResult"));
                eprintln!("{out}");
            }
        }
        eprintln!("{}", lines.last().unwrap());
        lines.push(format!("@T {name} {took:.1}"));
        lines.extend(hv.iter().map(|line| format!("@H {name} {line}")));
        self.write(&lines);
    }

    /// Each case's lines go out as soon as it has its result, so a run
    /// that is ended part-way keeps what it measured.
    fn write(&mut self, lines: &[String]) {
        if let Some(file) = self.record.as_mut() {
            for line in lines {
                writeln!(file, "{line}").unwrap();
            }
        }
    }
}

/// The commands that write the case file `path` of `names` in the guest's
/// shell, one name a line, each command at most `budget` bytes of names
/// (and at least one name), so that a typed line stays short.
fn case_file_commands(names: &[&str], path: &str, budget: usize) -> Vec<String> {
    let mut commands = Vec::new();
    let mut words = String::new();
    let flush = |words: &mut String, commands: &mut Vec<String>| {
        let to = if commands.is_empty() { ">" } else { ">>" };
        commands.push(format!("printf '%s\\n'{words} {to}{path}"));
        words.clear();
    };
    for name in names {
        assert!(!name.contains('\''), "{name:?} is a case name");
        if !words.is_empty() && words.len() + name.len() + 3 > budget {
            flush(&mut words, &mut commands);
        }
        words.push_str(&format!(" '{name}'"));
    }
    if !words.is_empty() || commands.is_empty() {
        flush(&mut words, &mut commands);
    }
    commands
}

/// One start of `deqp-vk` over a case file, as the runner settles it
/// (GZ31x).
#[derive(Debug, PartialEq)]
struct Settled<'a> {
    /// The cases recorded, in the order they ran, with their results.
    records: Vec<(String, Option<String>)>,
    /// The case that ended the start before all its cases ran.
    bad: Option<String>,
    /// The cases of the start that did not run, or ran after `bad`, in
    /// the order they were given: the next start runs them.
    again: Vec<&'a str>,
}

/// The result words after which a start of `deqp-vk` runs no case that
/// counts: it ends its session (`DeviceLost` with
/// `--deqp-terminate-on-device-lost`, on by default, and
/// `ResourceError`), or it crashed or hung.
const DEQP_ENDS_A_START: &[&str] = &["DeviceLost", "ResourceError", "Crash", "Timeout"];

/// N4 of GZ33o (#2254): the result the runner gives a case that a start
/// of `deqp-vk` which ran to its end did not run: the case list names it
/// and the binary has no such case (`image.astc_sample.sample_alias`).
const DEQP_NOT_IN_BINARY: &str = "NotSupported (not in the deqp-vk binary)";

/// Whether a start of `deqp-vk` ran to its end: it printed the totals of
/// its run (`Test run totals:`), which a crash or a hang does not.
fn deqp_start_finished(out: &str) -> bool {
    out.lines().any(|line| line.trim() == "Test run totals:")
}

/// The result of the case `name` that a start of `deqp-vk` of that one
/// case gave in `out`, or [`DEQP_NOT_IN_BINARY`] when the start ran no
/// case and ran to its end (N4 of GZ33o).
fn deqp_one_result(out: &str, name: &str) -> Option<String> {
    let cases = deqp_cases(out);
    if cases.is_empty() && deqp_start_finished(out) {
        return Some(DEQP_NOT_IN_BINARY.to_string());
    }
    cases
        .into_iter()
        .find(|case| case.name == name)
        .and_then(|case| case.result)
}

/// The cases of one start of `deqp-vk` over the case file of `given`:
/// `ran` is each case it started, in its order, with its result. The
/// cases up to the first that gave no result or a result of
/// [`DEQP_ENDS_A_START`] are recorded, and that case is the one that ended
/// the start. When no case ended it and the start ran to its end
/// (`finished`, [`deqp_start_finished`]), each case given that it did not
/// run is recorded with [`DEQP_NOT_IN_BINARY`] (N4 of GZ33o); else a
/// start that ran fewer cases than it was given was ended by its last
/// case. A start that ran no case and did not finish records the first
/// case given, with no result, so that each start records one case at
/// least.
fn settle_start<'a>(
    given: &[&'a str],
    ran: &[(String, Option<String>)],
    finished: bool,
) -> Settled<'a> {
    let mut records = Vec::new();
    let mut bad = None;
    for (name, result) in ran {
        records.push((name.clone(), result.clone()));
        let ends = result.as_deref().is_none_or(|result| {
            let word = result.split([' ', '(']).next().unwrap_or("");
            DEQP_ENDS_A_START.contains(&word)
        });
        if ends {
            bad = Some(name.clone());
            break;
        }
    }
    if bad.is_none() && finished {
        for name in given {
            if !records.iter().any(|(done, _)| done == name) {
                records.push((name.to_string(), Some(DEQP_NOT_IN_BINARY.to_string())));
            }
        }
    }
    if records.is_empty()
        && let Some(first) = given.first()
    {
        records.push((first.to_string(), None));
        bad = Some(first.to_string());
    }
    let again: Vec<&str> = given
        .iter()
        .copied()
        .filter(|name| !records.iter().any(|(done, _)| done == name))
        .collect();
    if bad.is_none() && !again.is_empty() {
        bad = records.last().map(|(name, _)| name.clone());
    }
    Settled {
        records,
        bad,
        again,
    }
}

/// The guest's command that prints the end of a `.qpa` log: its last 80
/// lines without blank lines and numbers, behind a line that says how many
/// lines are not printed when there are more (GZ33p, #2248: a print cut
/// to its end showed only the last failing primitives of a case, and the
/// primitives before them were read as correct).
const QPA_END: &str = "grep -v -E '^ *$' /tmp/cases.qpa | grep -v -E '<(Number|/Number)' >/tmp/cases.end; \
     c=$(wc -l </tmp/cases.end); [ \"$c\" -le 80 ] || echo \"(the first $((c - 80)) of the $c lines of the .qpa log are not printed)\"; \
     tail -n 80 /tmp/cases.end";

/// The cases of the case list `list` of the image of [`gs3_machine`], from
/// the case `VMLAB_HV_TEST_APPLE_<row>_FROM` (0) for
/// `VMLAB_HV_TEST_APPLE_<row>_COUNT` cases (all), one in
/// `VMLAB_HV_TEST_APPLE_<row>_EVERY` (1) of them. With
/// `VMLAB_HV_TEST_APPLE_<row>_BATCH` unset or 1 each case is run by a
/// start of `deqp-vk` of its own; with `n` the cases run `n` to a start,
/// and with 0 all in one start, each start from a case file
/// (`--deqp-caselist-file`, GZ31x), and a case that ends its start before
/// its other cases ran is named and the start after it runs them
/// ([`settle_start`]). Each line vmlab-hv logs about the GPU is kept with
/// the case that made it: in a start of more than one case, with the case
/// whose `Test case` line came last before it. It holds only that every
/// case gave a result (a crash of `deqp-vk` gives none), and appends `@R
/// <case> <result>`, `@T <case> <seconds the case took on the host>` and
/// `@H <case> <line of vmlab-hv>` for each case to
/// `VMLAB_HV_TEST_APPLE_<row>_OUT` when it is set. In batch mode every
/// start, even one with a single case, adds `@S <first case> <seconds
/// from the command to the first case>`. Each case run again gets
/// `@N <case> <the case that ended the start>`. With `VMLAB_HV_TEST_APPLE_<row>_PRINT`
/// set it prints the output of each start and the end of its log (the
/// `.qpa` file, [`QPA_END`]). With `VMLAB_HV_TEST_APPLE_<row>_NAMES`, a file of the
/// host with one case a line, only the cases of the list it names are
/// taken, in the list's order (GZ28c: a rerun of the cases of one cause).
/// `what` names the run when the inputs of [`gs3_machine`] are not set.
fn deqp_vk_cases_each_give_a_result(list: &str, row: &str, what: &str) {
    assert!(
        list.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_')),
        "{list:?} names a case list"
    );
    let number = |name: &str| -> Option<usize> {
        std::env::var(name).ok().filter(|v| !v.is_empty()).map(|v| {
            v.parse()
                .unwrap_or_else(|_| panic!("{name} is a number: {v:?}"))
        })
    };
    let from = number(&format!("VMLAB_HV_TEST_APPLE_{row}_FROM")).unwrap_or(0);
    let take = number(&format!("VMLAB_HV_TEST_APPLE_{row}_COUNT")).unwrap_or(usize::MAX);
    let every = number(&format!("VMLAB_HV_TEST_APPLE_{row}_EVERY")).unwrap_or(1);
    assert!(every > 0, "VMLAB_HV_TEST_APPLE_{row}_EVERY is not 0");
    let batch = number(&format!("VMLAB_HV_TEST_APPLE_{row}_BATCH")).unwrap_or(1);
    let print =
        std::env::var_os(format!("VMLAB_HV_TEST_APPLE_{row}_PRINT")).is_some_and(|v| !v.is_empty());
    // #1945: the images a case logs (a result that differs from its
    // reference), each base64 line of the log as an `@I` line.
    let images = std::env::var_os(format!("VMLAB_HV_TEST_APPLE_{row}_IMAGES"))
        .is_some_and(|v| !v.is_empty());
    let wanted: Option<std::collections::HashSet<String>> =
        std::env::var_os(format!("VMLAB_HV_TEST_APPLE_{row}_NAMES"))
            .filter(|path| !path.is_empty())
            .map(|path| {
                std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.to_string_lossy()))
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(String::from)
                    .collect()
            });
    let Some((_dir, mut machine, mut serial)) = gs3_machine(what) else {
        return;
    };
    let mut n = 0;
    // GZ31n (#2107): the guest kernel shares the console with the shell,
    // and a line of it (`random: crng init done`) cut into a command or a
    // result line loses the case. The console takes the kernel's
    // emergencies alone from here on; the kernel's lines of each case are
    // read from its ring after the case (`@K`). The boot keeps the
    // console's level: its lines name the driver that bound.
    let quiet = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "echo 1 >/proc/sys/kernel/printk && dmesg -c >/dev/null; \
         echo printk level $(cut -f1 /proc/sys/kernel/printk)",
    );
    assert!(
        quiet.contains("printk level 1"),
        "the console's log level is not 1\n{quiet}\n{}",
        machine.diagnostics()
    );
    let listed = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt && \
             cat /mnt/caselists/{list}.txt; echo list exit $?"
        ),
    );
    assert!(
        listed.contains("list exit 0"),
        "no case list {list}\n{listed}\n{}",
        machine.diagnostics()
    );
    let all: Vec<String> = listed
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("dEQP-VK."))
        .filter(|line| wanted.as_ref().is_none_or(|w| w.contains(*line)))
        .map(String::from)
        .collect();
    // GZ28b: `VMLAB_HV_TEST_APPLE_<row>_CASES`, a file of case names on
    // the host, keeps the cases of the list that it names, for a rerun of
    // the cases of one cause.
    let chosen: Option<std::collections::BTreeSet<String>> =
        std::env::var_os(format!("VMLAB_HV_TEST_APPLE_{row}_CASES"))
            .filter(|path| !path.is_empty())
            .map(|path| {
                std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("the case file {path:?}: {e}"))
                    .lines()
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect()
            });
    let names: Vec<&String> = all
        .iter()
        .filter(|name| chosen.as_ref().is_none_or(|c| c.contains(*name)))
        .skip(from)
        .step_by(every)
        .take(take)
        .collect();
    assert!(!names.is_empty(), "no case of {list} from {from}\n{listed}");
    eprintln!(
        "== {row} {list}: {} cases from {from}, one in {every}, of {} ==",
        names.len(),
        all.len()
    );
    // #1882: the host driver's own lines too (RADV prints why it lost a
    // device on the process's stderr).
    let gpu_lines = |machine: &Running| -> Vec<String> {
        std::fs::read_to_string(&machine.hv_log)
            .unwrap_or_default()
            .lines()
            .filter(|line| gpu_line(line))
            .map(String::from)
            .collect()
    };
    let deqp = format!(
        "cd /mnt/deqp-vk && LD_LIBRARY_PATH=/mnt/deqp-vk/lib:/lib:/usr/lib \
         MESA_SHADER_CACHE_DISABLE=true HOME=/tmp ./deqp-vk --deqp-log-images={} \
         --deqp-log-shader-sources=disable --deqp-log-filename=/tmp/cases.qpa",
        if images { "enable" } else { "disable" }
    );
    // Each case's lines go out as soon as it has its result, so a run that
    // is ended part-way keeps what it measured.
    let record = std::env::var_os(format!("VMLAB_HV_TEST_APPLE_{row}_OUT"))
        .filter(|out| !out.is_empty())
        .map(|out| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(PathBuf::from(out))
                .unwrap()
        });
    let mut tally = Tally {
        row: row.to_string(),
        record,
        counts: Default::default(),
        missing: Vec::new(),
        cut: Vec::new(),
    };
    if batch == 1 {
        let mut seen = gpu_lines(&machine).len();
        for name in &names {
            // #1951 (F7 of GZ28): the host time of each case, so that a slow
            // case is named by the run rather than by the timeout that ends it.
            let started = std::time::Instant::now();
            let out = shell(
                &mut machine,
                &mut serial,
                &mut n,
                &format!("{deqp} --deqp-case={name}; echo deqp-vk exit $?; cd /"),
            );
            let took = started.elapsed();
            if print {
                let log = shell(&mut machine, &mut serial, &mut n, QPA_END);
                eprintln!("== {name} ==\n{out}\n{log}");
            }
            let mut first = Vec::new();
            if images {
                let logged = shell(
                    &mut machine,
                    &mut serial,
                    &mut n,
                    "sed -n '/<Image /,/<\\/Image>/p' /tmp/cases.qpa",
                );
                first.extend(
                    logged
                        .lines()
                        .map(|line| format!("@I {name} {}", line.trim())),
                );
            }
            let result = deqp_one_result(&out, name);
            let ring = shell(&mut machine, &mut serial, &mut n, "dmesg -c");
            let now = gpu_lines(&machine);
            let new = now[seen.min(now.len())..].to_vec();
            seen = now.len();
            tally.case(
                name,
                result.as_deref(),
                &out,
                &ring,
                took.as_secs_f64(),
                first,
                &new,
            );
        }
    } else {
        // GZ31x (#2131): the cases in starts of `deqp-vk` of `batch` cases
        // (all of them for 0), each from a case file, so that the start,
        // which builds the whole group of the case (17 s of a case of
        // `spirv_assembly`, R4 of GZ31q), is paid once a start. A case
        // that ends its start (no result, or `DeviceLost`,
        // `ResourceError`, `Crash` or `Timeout`) is named, the cases of
        // the start after it are recorded as not run (`@N`) and run again
        // in the next start (`settle_start`).
        assert!(
            !images,
            "VMLAB_HV_TEST_APPLE_{row}_IMAGES needs a start of deqp-vk a case: set _BATCH to 1"
        );
        let size = if batch == 0 { names.len() } else { batch };
        // Enable only after the (potentially very large) case list.
        let outcome = machine
            .control
            .call(Ctrl::SetLogFilter {
                filter: format!("{},apple_uart0_lines=trace", apple_log_filter()),
            })
            .unwrap();
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        let mut left: std::collections::VecDeque<&str> =
            names.iter().map(|name| name.as_str()).collect();
        let mut starts = 0;
        while !left.is_empty() {
            let given: Vec<&str> = left.drain(..size.min(left.len())).collect();
            for command in case_file_commands(&given, "/tmp/batch.txt", 480) {
                shell(&mut machine, &mut serial, &mut n, &command);
            }
            let written = shell(
                &mut machine,
                &mut serial,
                &mut n,
                "echo cases $(wc -l < /tmp/batch.txt)",
            );
            assert!(
                written.contains(&format!("cases {}", given.len())),
                "the case file of {} cases was not written whole\n{written}\n{}",
                given.len(),
                machine.diagnostics()
            );
            starts += 1;
            // Polls estimate time only. Several cases can finish in one poll.
            let mut host = std::fs::File::open(&machine.hv_log).unwrap();
            host.seek(SeekFrom::End(0)).unwrap();
            let sent = Instant::now();
            let mut stamps = Vec::new();
            let (out, offsets) = shell_watched(
                &mut machine,
                &mut serial,
                &mut n,
                &format!("{deqp} --deqp-caselist-file=/tmp/batch.txt; echo deqp-vk exit $?; cd /"),
                |so_far| {
                    let started = so_far.matches("Test case '").count();
                    if stamps.len() < started {
                        stamps.resize(started, Instant::now());
                    }
                },
            );
            let ended = Instant::now();
            if print {
                let log = shell(&mut machine, &mut serial, &mut n, QPA_END);
                eprintln!(
                    "== start {starts} of {} cases ==\n{out}\n{log}",
                    given.len()
                );
            }
            let ring = shell(&mut machine, &mut serial, &mut n, "dmesg -c");
            let mut log = String::new();
            host.read_to_string(&mut log).unwrap();
            let lines = batch_gpu_lines(&log, &offsets);
            let ran = deqp_cases(&out);
            assert_eq!(ran.len(), offsets.len());
            let settled = settle_start(
                &given,
                &ran.iter()
                    .map(|case| (case.name.clone(), case.result.clone()))
                    .collect::<Vec<_>>(),
                deqp_start_finished(&out),
            );
            // The kernel's ring goes with the last case that ran, not with
            // a case the binary lacks (N4 of GZ33o).
            let kept = settled.records.len().min(ran.len().max(1));
            for (i, (name, result)) in settled.records.iter().enumerate() {
                let last = i + 1 == kept;
                let at = stamps.get(i).copied().unwrap_or(ended);
                let until = stamps.get(i + 1).copied().unwrap_or(ended);
                let mut first = Vec::new();
                if i == 0 {
                    // The start of deqp-vk, before its first case.
                    first.push(format!(
                        "@S {name} {:.1}",
                        at.saturating_duration_since(sent).as_secs_f64()
                    ));
                }
                // N4 of GZ33o: a case the binary lacks ran no text and
                // made no line of vmlab-hv; it is recorded after the cases
                // that ran.
                let absent = result.as_deref() == Some(DEQP_NOT_IN_BINARY);
                let text = match ran.get(i) {
                    Some(case) => case.text.as_str(),
                    None if absent => "",
                    None => &out,
                };
                tally.case(
                    name,
                    result.as_deref(),
                    text,
                    // The kernel's ring of the start goes with the case
                    // that ends it.
                    if last { &ring } else { "" },
                    until.saturating_duration_since(at).as_secs_f64(),
                    first,
                    lines.get(i).map_or(&[][..], Vec::as_slice),
                );
            }
            if let Some(bad) = &settled.bad {
                eprintln!(
                    "{row} start {starts}: {bad} ended deqp-vk, {} cases of the start run again",
                    settled.again.len()
                );
            }
            let notes: Vec<String> = settled
                .again
                .iter()
                .map(|name| format!("@N {name} {}", settled.bad.as_deref().unwrap_or("")))
                .collect();
            tally.write(&notes);
            for name in settled.again.into_iter().rev() {
                left.push_front(name);
            }
        }
        eprintln!(
            "{row} {list}: {} cases in {starts} starts of deqp-vk",
            names.len()
        );
    }
    let Tally {
        counts,
        missing,
        cut,
        ..
    } = tally;
    eprintln!(
        "{row} baseline {list}: {} of {} cases gave a result: {counts:?}; {} lines cut by the kernel",
        names.len() - missing.len(),
        names.len(),
        cut.len()
    );
    assert!(
        missing.is_empty(),
        "cases gave no result: {missing:#?}\nkernel lines cut into the console: {cut:#?}\n{}",
        machine.diagnostics()
    );
    machine.quit();
}

/// GZ31n: the kernel's lines in text of the guest console, each from its
/// time stamp (`[   12.345678] `, `CONFIG_PRINTK_TIME` of the stage's
/// configuration) to the end of its line, and whether it came inside a
/// line of the shell's: text other than blanks before its stamp.
fn kernel_lines_in(out: &str) -> Vec<(String, bool)> {
    // The length of a stamp at the start of `s`: `[`, blanks, digits, `.`,
    // six digits, `]`.
    fn stamp(s: &str) -> Option<usize> {
        let b = s.as_bytes();
        let mut i = 1;
        if b.first() != Some(&b'[') {
            return None;
        }
        while b.get(i) == Some(&b' ') {
            i += 1;
        }
        let digits = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == digits || b.get(i) != Some(&b'.') {
            return None;
        }
        i += 1;
        let fraction = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        (i - fraction == 6 && b.get(i) == Some(&b']')).then_some(i + 1)
    }
    let mut found = Vec::new();
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        let mut at = 0;
        while let Some(k) = line[at..].find('[') {
            let start = at + k;
            if stamp(&line[start..]).is_some() {
                let inside = !line[..start].trim().is_empty();
                found.push((line[start..].trim_end().to_string(), inside));
                break;
            }
            at = start + 1;
        }
    }
    found
}

/// GZ31n (#2107): the kernel lines of a console, whole or cut into a line
/// of the shell, as the runner of [`deqp_vk_cases_each_give_a_result`]
/// reads them; the cut of #2087 and of GZ28h among them.
#[test]
fn a_kernel_line_cut_into_the_console_is_found() {
    let out = "\
Test case 'dEQP-VK.api.smoke.triangle'..
  Pass (Rendering succeeded)
[   17.123456] random: crng init done
Test case 'dEQP-VK.glsl.loops.special.do_while_uniform_iterations.c[   23.000001] random: crng init done
onditional_break_vertex'..\r
  Pass[  101.250000] asahi 0000:00:00.0: fault
 [ 2.5] not a stamp [x] [12.34567] neither
";
    assert_eq!(
        kernel_lines_in(out),
        vec![
            ("[   17.123456] random: crng init done".to_string(), false),
            ("[   23.000001] random: crng init done".to_string(), true),
            ("[  101.250000] asahi 0000:00:00.0: fault".to_string(), true),
        ]
    );
    assert!(kernel_lines_in("Test case 'a'..\n  Pass (ok)\n").is_empty());
}

/// GZ31x (#2131): a start of `deqp-vk` over a case file is settled case
/// by case: all its cases when they all gave a result; up to the case that
/// lost the device (`DeviceLost` ends the session), the cases after it run
/// again; a case with no result (a crash) is recorded without one and the
/// cases after it, run or not, run again; a start that ended between two
/// cases was ended by the last that ran; a start that ran none records its
/// first case without a result, so that each start moves on.
#[test]
fn a_start_of_deqp_vk_is_settled_case_by_case() {
    let given = ["a", "b", "c", "d"];
    let ran = |cases: &[(&str, Option<&str>)]| -> Vec<(String, Option<String>)> {
        cases
            .iter()
            .map(|(name, result)| (name.to_string(), result.map(String::from)))
            .collect()
    };
    let records = |cases: &[(&str, Option<&str>)]| ran(cases);
    let all = [
        ("a", Some("Pass (ok)")),
        ("b", Some("Fail (no)")),
        ("c", Some("NotSupported (x)")),
        ("d", Some("Pass (ok)")),
    ];
    assert_eq!(
        settle_start(&given, &ran(&all), false),
        Settled {
            records: records(&all),
            bad: None,
            again: vec![],
        }
    );
    let lost = [
        ("a", Some("Pass (ok)")),
        ("b", Some("DeviceLost (VK_ERROR_DEVICE_LOST)")),
    ];
    assert_eq!(
        settle_start(&given, &ran(&lost), false),
        Settled {
            records: records(&lost),
            bad: Some("b".into()),
            again: vec!["c", "d"],
        }
    );
    // A run that went on after a lost device: what ran after it is not kept.
    let on = [("a", Some("DeviceLost (lost)")), ("b", Some("Fail (lost)"))];
    assert_eq!(
        settle_start(&given, &ran(&on), false),
        Settled {
            records: records(&[("a", Some("DeviceLost (lost)"))]),
            bad: Some("a".into()),
            again: vec!["b", "c", "d"],
        }
    );
    let crash = [("a", Some("Pass (ok)")), ("b", None)];
    assert_eq!(
        settle_start(&given, &ran(&crash), false),
        Settled {
            records: records(&crash),
            bad: Some("b".into()),
            again: vec!["c", "d"],
        }
    );
    let between = [("a", Some("Pass (ok)")), ("b", Some("InternalError (x)"))];
    assert_eq!(
        settle_start(&given, &ran(&between), false),
        Settled {
            records: records(&between),
            bad: Some("b".into()),
            again: vec!["c", "d"],
        }
    );
    assert_eq!(
        settle_start(&given, &[], false),
        Settled {
            records: records(&[("a", None)]),
            bad: Some("a".into()),
            again: vec!["b", "c", "d"],
        }
    );
    // The order deqp-vk ran them in is kept; the rest in the order given.
    let order = [("c", Some("Pass (ok)")), ("a", Some("Crash (x)"))];
    assert_eq!(
        settle_start(&given, &ran(&order), false),
        Settled {
            records: records(&order),
            bad: Some("a".into()),
            again: vec!["b", "d"],
        }
    );
}

/// N4 of GZ33o (#2254): a case that the case list names and the
/// `deqp-vk` binary lacks is run by no start, and a start that ran to its
/// end (its totals printed) says so by name: in a start of many it is
/// `NotSupported`, and the case before it is not blamed for ending the
/// start; alone it is `NotSupported` too, not `NoResult`. A start that
/// ended without its totals (a crash) is settled as before.
#[test]
fn a_case_the_deqp_vk_binary_lacks_is_named_not_supported() {
    let totals = "\
Test run totals:
  Passed:        0/0 (0.0%)
  Failed:        0/0 (0.0%)
  Not supported: 0/0 (0.0%)
  Warnings:      0/0 (0.0%)
  Waived:        0/0 (0.0%)
deqp-vk exit 0
";
    assert!(deqp_start_finished(totals));
    let alone = format!("Writing test log into /tmp/cases.qpa\n{totals}");
    assert_eq!(
        deqp_one_result(&alone, "dEQP-VK.image.astc_sample.sample_alias").as_deref(),
        Some(DEQP_NOT_IN_BINARY)
    );
    // A start that crashed before its first case gives no result.
    assert!(!deqp_start_finished("Writing test log\ndeqp-vk exit 139\n"));
    assert_eq!(
        deqp_one_result("Writing test log\ndeqp-vk exit 139\n", "dEQP-VK.a"),
        None
    );
    let given = ["a", "absent", "c"];
    let ran = vec![
        ("a".to_string(), Some("Pass (ok)".to_string())),
        ("c".to_string(), Some("Fail (no)".to_string())),
    ];
    assert_eq!(
        settle_start(&given, &ran, true),
        Settled {
            records: vec![
                ("a".into(), Some("Pass (ok)".into())),
                ("c".into(), Some("Fail (no)".into())),
                ("absent".into(), Some(DEQP_NOT_IN_BINARY.into())),
            ],
            bad: None,
            again: vec![],
        }
    );
    // The same start without its totals: the last case ended it.
    assert_eq!(settle_start(&given, &ran, false).bad.as_deref(), Some("c"));
    // A start of the one absent case, run to its end.
    assert_eq!(
        settle_start(&["absent"], &[], true),
        Settled {
            records: vec![("absent".into(), Some(DEQP_NOT_IN_BINARY.into()))],
            bad: None,
            again: vec![],
        }
    );
    // A case that lost the device ends the start, totals or not.
    let lost = vec![("a".to_string(), Some("DeviceLost (x)".to_string()))];
    let settled = settle_start(&given, &lost, true);
    assert_eq!(settled.bad.as_deref(), Some("a"));
    assert_eq!(settled.again, ["absent", "c"]);
}

/// GZ31x: the output of a start of `deqp-vk` read case by case, a
/// `DeviceLost` among the results, a case with none, and the text before
/// the first case kept with it.
#[test]
fn the_cases_of_a_start_of_deqp_vk_are_read_in_order() {
    let out = "\
Writing test log into /tmp/cases.qpa
Test case 'dEQP-VK.a.one'..
  Pass (Rendering succeeded)
  Fail (a later line)
Test case 'dEQP-VK.a.two'..
[   17.123456] asahi: fault
  DeviceLost (VK_ERROR_DEVICE_LOST)
Test case 'dEQP-VK.a.three'..
deqp-vk exit 139
";
    let cases = deqp_cases(out);
    let got: Vec<(&str, Option<&str>)> = cases
        .iter()
        .map(|case| (case.name.as_str(), case.result.as_deref()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("dEQP-VK.a.one", Some("Pass (Rendering succeeded)")),
            ("dEQP-VK.a.two", Some("DeviceLost (VK_ERROR_DEVICE_LOST)")),
            ("dEQP-VK.a.three", None),
        ]
    );
    assert!(cases[0].text.starts_with("Writing test log"));
    assert_eq!(
        kernel_lines_in(&cases[1].text),
        vec![("[   17.123456] asahi: fault".to_string(), false)]
    );
    assert_eq!(
        deqp_results(out),
        vec![
            (
                "dEQP-VK.a.one".to_string(),
                "Pass (Rendering succeeded)".to_string()
            ),
            (
                "dEQP-VK.a.two".to_string(),
                "DeviceLost (VK_ERROR_DEVICE_LOST)".to_string()
            ),
        ]
    );
}

/// GZ31x: the case file is written by lines of at most the budget of
/// names, the first over the file and the rest after it, and one name
/// longer than the budget still has a line.
#[test]
fn a_case_file_is_written_in_short_lines() {
    let commands = case_file_commands(&["dEQP-VK.a", "dEQP-VK.b", "dEQP-VK.c"], "/tmp/f", 26);
    assert_eq!(
        commands,
        vec![
            "printf '%s\\n' 'dEQP-VK.a' 'dEQP-VK.b' >/tmp/f",
            "printf '%s\\n' 'dEQP-VK.c' >>/tmp/f",
        ]
    );
    assert_eq!(
        case_file_commands(&["dEQP-VK.a-very-long-name"], "/tmp/f", 4),
        vec!["printf '%s\\n' 'dEQP-VK.a-very-long-name' >/tmp/f"]
    );
}

/// GZ25b (S2 of `hv/docs/plans/phase-asahi/GZ25-REPORT.md`, the seam of
/// row GZ25 of `GS1-GPU.md`): on the machine of [`gs3_machine`], `gs3-vk
/// oq` reads a precise occlusion query of a quad over the left half of 100
/// by 70 back exact (3,500 samples), by the CPU and through the driver's
/// copy kernel; a precise query of a quad outside the frame reads 0 and a
/// query without the precise bit nonzero. Then
/// `vkCmdDrawIndexedIndirectCount` of four draws with a count of 2 in a
/// buffer draws the first two only (`libagx_predicate_indirect`, 5,250
/// samples), and on a device with `robustBufferAccess` an indexed draw of
/// 18 indices from a buffer of 6 draws the left half only, though the
/// memory past the buffer's end holds the indices of the right half
/// (`libagx_draw_robust_index` writes the draw into the hole of GF33).
/// Every pixel of the three frames is checked.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz25b/seam.sh)"
)]
fn occlusion_queries_and_draws_that_kernels_write_on_mesa_honeykrisp_are_exact() {
    let Some((_dir, mut machine, mut serial)) = gs3_machine("the occlusion frames of apple GZ25b")
    else {
        return;
    };
    let mut n = 0;
    let env = "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp";
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!("{env} /bin/gs3-vk oq; echo gs3-vk exit $?"),
    );
    eprintln!("== gs3-vk oq ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gs3-vk: driver Honeykrisp",
        "gs3-vk: oq: the first device is created",
        "gs3-vk: oq: query: query 0: 3500 samples read, 3500 copied",
        "gs3-vk: oq: query: query 1: 0 samples read, 0 copied",
        "gs3-vk: oq: query: 0 of 7000 pixels are wrong",
        "gs3-vk: oq: query: the count and the picture are exact",
        "gs3-vk: oq: count: query 0: 5250 samples read, 5250 copied",
        "gs3-vk: oq: count: 0 of 7000 pixels are wrong",
        "gs3-vk: oq: count: the count and the picture are exact",
        "gs3-vk: oq: the robust device is created",
        "gs3-vk: oq: robust: an index buffer of 24 bytes in 4096 bytes of memory, the 12 indices of the right half past its end",
        "gs3-vk: oq: robust: query 0: 3500 samples read, 3500 copied",
        "gs3-vk: oq: robust: 0 of 7000 pixels are wrong",
        "gs3-vk: oq: robust: the count and the picture are exact",
        "gs3-vk: oq: the three occlusion frames are exact",
        "gs3-vk: done",
        "gs3-vk exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ25b, the seam on the GL driver: the 16K fork kernel of the stage gz22
/// (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`), whose tree has the OpenGL ES 3.0
/// program `gz25-oq`. In two frames, five boolean occlusion queries
/// (`GL_ANY_SAMPLES_PASSED` and its conservative form; GLES 3.0 has no
/// counting target) around a quad over the left half, a quad outside the
/// frame, and draws in two framebuffers, so one query spans two fragment
/// jobs, each read back true or false as its draws mean, and every pixel
/// of both framebuffers checked. The renderbuffers are not compressed
/// (`nocompress`, as `gz18-xfb` runs): the read-back of a compressed one
/// runs the driver's decompress kernel, which the model does not yet run
/// (GZ17c's P4). The guest's `ASAHI_MESA_DEBUG` is
/// `VMLAB_HV_TEST_APPLE_GZ25B_MESA_DEBUG` when it is set, empty for none
/// (F2 of GZ25b: the run with compression). The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz25b/seam.sh)"
)]
fn gles3_occlusion_queries_on_mesa_asahi_are_read_back() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ22_LINUX") else {
        eprintln!(
            "skipping the GL seam of apple GZ25b: set VMLAB_HV_TEST_APPLE_GZ22_LINUX (measure/gz25b/seam.sh)"
        );
        return;
    };
    let debug = std::env::var("VMLAB_HV_TEST_APPLE_GZ25B_MESA_DEBUG")
        .unwrap_or_else(|_| "nocompress".into());
    assert!(
        debug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == ','),
        "VMLAB_HV_TEST_APPLE_GZ25B_MESA_DEBUG holds Mesa's flag names: {debug:?}"
    );
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz25b-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
             ASAHI_MESA_DEBUG={debug} /bin/gz25-oq; echo gz25-oq exit $?"
        ),
    );
    eprintln!("== gz25-oq ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gz25-oq: GL_RENDERER Apple M1",
        "gz25-oq: frame 1: 0 of 5 queries are wrong, 0 of 14000 pixels are wrong",
        "gz25-oq: frame 2: 0 of 5 queries are wrong, 0 of 14000 pixels are wrong",
        "gz25-oq: the queries and the pictures are exact",
        "gz25-oq: done",
        "gz25-oq exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ25e, a depth bias on a 16-bit depth buffer on the GL driver: the
/// program `gz25e-bias` of the stage gz22's tree draws a flat quad at
/// window depth 0.5 into a `GL_DEPTH_COMPONENT16` texture under
/// `glPolygonOffset(0, units)` for five units, and reads every stored
/// depth back as an integer of 16 bits. Mesa's GL driver writes GL's units
/// times two into the depth bias entry (`agx_upload_depth_bias`) and sets
/// `DRM_ASAHI_RENDER_DBIAS_IS_INT` for a `Z16_UNORM` buffer (`agx_pipe.c`),
/// the bit under which the hardware adds the entry's constant to the depth
/// as an offset of 0 to 1 (the meaning Mesa's Vulkan driver relies on,
/// `hk_depth_bias_factor`). The reference is that formula on the host:
/// each case stores `clamp(0.5 + 2 * units, 0, 1)` times 65535, within one
/// step, at every pixel. `nocompress` as [`gles3_occlusion_queries_on_mesa_asahi_are_read_back`]
/// runs; the render node is `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else
/// `renderD129` (C2: never `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz25b/seam.sh)"
)]
fn a_gles3_depth_bias_on_a_16_bit_depth_buffer_is_the_hardware_formula() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ22_LINUX") else {
        eprintln!(
            "skipping the GL depth bias of apple GZ25e: set VMLAB_HV_TEST_APPLE_GZ22_LINUX (measure/gz25b/seam.sh)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz25e-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
         ASAHI_MESA_DEBUG=nocompress /bin/gz25e-bias; echo gz25e-bias exit $?",
    );
    eprintln!("== gz25e-bias ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gz25e-bias: GL_RENDERER Apple M1",
        "gz25e-bias: done",
        "gz25e-bias exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let units: [f64; 5] = [0.0, 1.0 / 1024.0, -1.0 / 1024.0, 1.0 / 256.0, 1.0];
    let mut wrong = Vec::new();
    for u in units {
        let want = (0.5 + 2.0 * u).clamp(0.0, 1.0) * 65535.0;
        let prefix = format!("gz25e-bias: units {u:.8}: depth ");
        let Some(line) = run
            .lines()
            .find_map(|l| l.trim().strip_prefix(prefix.as_str()))
        else {
            wrong.push(format!("no line for units {u}"));
            continue;
        };
        let got: Vec<f64> = line
            .split(" to ")
            .map(|v| v.trim().parse().unwrap_or(f64::NAN))
            .collect();
        if got.len() != 2 || got.iter().any(|g| g.is_nan() || (g - want).abs() > 1.0) {
            wrong.push(format!("units {u}: depth {line}, not {want:.1}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}\n{run}");
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ25b, the baseline of `dEQP-VK.query_pool.occlusion_query.*`: the
/// case list `query_pool.occlusion_query` of the image of
/// [`gs3_machine`], one start of `deqp-vk` a case, through
/// [`deqp_vk_cases_each_give_a_result`] with the inputs
/// `VMLAB_HV_TEST_APPLE_GZ25B_FROM`, `_COUNT` and `_OUT`. It records: it
/// holds only that every case gave a result. The numbers are in
/// `GZ25b-REPORT.md`.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-vk built from their pinned sources (hv/docs/plans/phase-asahi/measure/gz25b/seam.sh)"
)]
fn the_deqp_vk_occlusion_query_cases_of_gz25b_each_give_a_result() {
    deqp_vk_cases_each_give_a_result(
        "query_pool.occlusion_query",
        "GZ25B",
        "the dEQP occlusion_query baseline of apple GZ25b",
    );
}

/// GZ15b (S2 of `hv/docs/plans/phase-asahi/GZ15-REPORT.md`, the seam of
/// row GZ15 of `GS1-GPU.md`): the 16K fork kernel of the stage gz22
/// (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`), whose initramfs holds Mesa's GL
/// driver for the AGX beside `gz14-cs`, with the image of the GLES 3.1
/// tests (`VMLAB_HV_TEST_APPLE_GZ15B_DEQP`,
/// `hv/scripts/asahi-deqp-gles31.sh`) as the ANS2's disk. The guest mounts
/// the image and its runner runs `deqp-gles31` on every case of the
/// must-pass list that `VMLAB_HV_TEST_APPLE_GZ15B_CASES` names (case names
/// or prefixes ending in `.`, separated by spaces; else
/// `dEQP-GLES31.functional.compute.`), one case a start of the program, so
/// that each line vmlab-hv logs about the GPU is kept with the case that
/// made it (`@H <case> <line>`). Every case gets a result, a crash of
/// `deqp-gles31` included. The results are the baseline, not a bar: the
/// test asserts that the run reached every case, and appends each case
/// that did not pass, the `@H` lines and the counts to
/// `VMLAB_HV_TEST_APPLE_GZ15B_OUT` when it is set. The guest's
/// `ASAHI_MESA_DEBUG` is `VMLAB_HV_TEST_APPLE_GZ15B_DEBUG` when it is set
/// (GZ16d's second baseline: `nocompress`). The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-gles31 built from their pinned sources (just asahi-gz15b)"
)]
fn the_deqp_gles31_cases_run_on_mesa_asahi_in_the_guest() {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ15B_DEQP"),
    ) else {
        eprintln!(
            "skipping the dEQP GLES 3.1 baseline of apple GZ15b: set VMLAB_HV_TEST_APPLE_GZ22_LINUX \
             and VMLAB_HV_TEST_APPLE_GZ15B_DEQP (just asahi-gz15b)"
        );
        return;
    };
    gles_deqp_baseline(
        &boot,
        &deqp,
        "VMLAB_HV_TEST_APPLE_GZ15B_CASES",
        "dEQP-GLES31.functional.compute.",
        "VMLAB_HV_TEST_APPLE_GZ15B_OUT",
        "VMLAB_HV_TEST_APPLE_GZ15B_DEBUG",
        "hv-s1-apple-gz15b-",
    );
}

/// GZ18b (S2 of `hv/docs/plans/phase-asahi/GZ18-REPORT.md`), the seam of
/// transform feedback: on the machine of [`gz22_machine`] with the stage
/// gz22's kernel (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`) and the image of the
/// GLES 3.0 tests (`VMLAB_HV_TEST_APPLE_GZ18B_DEQP`), `gz18-xfb` captures
/// the transform feedback of three triangles in two draws, five frames.
/// Each frame the buffer is read back exact (9 vertices of gl_Position and
/// a value of gl_VertexID, the words after them unwritten), the
/// primitives-written query reads 3, and every pixel of the same draws away
/// from an edge has its triangle's colour or the clear colour. Mesa's GL
/// driver draws it through a pass-through geometry shader (GF28): a chain
/// of compute launches in the render batch and an indirect indexed draw
/// from its heap (GF27), so the values are there only if the model ran
/// both. The program prints the time of each frame (GU12) and the test
/// prints vmlab-hv's GPU lines beside it. `ASAHI_MESA_DEBUG=nocompress`
/// keeps the render target uncompressed: `glReadPixels` of a compressed
/// one runs the driver's read-back kernel, which samples a texture, and a
/// kernel does not yet (R2 of `GZ23-REPORT.md`). GZ18c runs the program
/// in two more modes in the same machine: `separate`, gl_Position into
/// buffer 0 and the value into buffer 1 (F5 of `GZ18b-REPORT.md`), and
/// `wide`, a vec4 user varying between them, 9 words a vertex (F6).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-gles3 built from their pinned sources (just asahi-gz18b)"
)]
fn a_gles_transform_feedback_on_mesa_asahi_reads_back_its_buffer_query_and_picture_exact() {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ18B_DEQP"),
    ) else {
        eprintln!(
            "skipping the transform feedback of apple GZ18b: set VMLAB_HV_TEST_APPLE_GZ22_LINUX \
             and VMLAB_HV_TEST_APPLE_GZ18B_DEQP (just asahi-gz18b)"
        );
        return;
    };
    let (_dir, mut machine, mut serial) = gz22_machine(&boot, &deqp, "hv-s1-apple-gz18b-");
    let mut n = 0;
    // GZ18c: `separate` captures into a second buffer (F5 of GZ18b), and
    // `wide` four components of a user varying (F6), beside GZ18b's
    // interleaved capture; the words of each mode's buffers.
    let mut failed = Vec::new();
    for (mode, words) in [("", 80), ("separate", 80), ("wide", 144)] {
        let run = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!(
                "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
                 ASAHI_MESA_DEBUG=nocompress /bin/gz18-xfb {mode}; echo gz18-xfb exit $?"
            ),
        );
        eprintln!("== gz18-xfb {mode} ==\n{run}");
        let mut want = vec![
            "gz18-xfb: GL_RENDERER Apple M1".to_string(),
            "gz18-xfb: the buffer, the query and the picture are exact".to_string(),
            "gz18-xfb: done".to_string(),
            "gz18-xfb exit 0".to_string(),
        ];
        for frame in 1..=5 {
            want.push(format!(
                "gz18-xfb: frame {frame}: 3 primitives written, 0 of {words} words are wrong, 0 of "
            ));
        }
        for line in &want {
            if !run.contains(line.as_str()) {
                failed.push(format!("gz18-xfb {mode} lacks {line:?}"));
            }
        }
    }
    print_agx_lines(&machine);
    assert!(failed.is_empty(), "{failed:#?}\n{}", machine.diagnostics());
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The dEQP baseline of GZ18b: `dEQP-GLES3.functional.transform_feedback.`
/// of the must-pass list `gles3-main` (or the cases that
/// `VMLAB_HV_TEST_APPLE_GZ18B_CASES` names), run by the runner of the image
/// of `hv/scripts/asahi-deqp-gles31.sh <dir> gles3`
/// (`VMLAB_HV_TEST_APPLE_GZ18B_DEQP`) in the machine of [`gz22_machine`],
/// as GZ15b runs its group. The results are the baseline, not a bar: the
/// test asserts that every case got a result, and appends the results to
/// `VMLAB_HV_TEST_APPLE_GZ18B_OUT` when it is set. The guest's
/// `ASAHI_MESA_DEBUG` is `VMLAB_HV_TEST_APPLE_GZ18B_DEBUG` when it is set
/// (`nocompress`, as `gz18-xfb` runs).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-gles3 built from their pinned sources (just asahi-gz18b)"
)]
fn the_deqp_gles3_transform_feedback_cases_run_on_mesa_asahi_in_the_guest() {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ18B_DEQP"),
    ) else {
        eprintln!(
            "skipping the dEQP GLES 3 baseline of apple GZ18b: set VMLAB_HV_TEST_APPLE_GZ22_LINUX \
             and VMLAB_HV_TEST_APPLE_GZ18B_DEQP (just asahi-gz18b)"
        );
        return;
    };
    gles_deqp_baseline(
        &boot,
        &deqp,
        "VMLAB_HV_TEST_APPLE_GZ18B_CASES",
        "dEQP-GLES3.functional.transform_feedback.",
        "VMLAB_HV_TEST_APPLE_GZ18B_OUT",
        "VMLAB_HV_TEST_APPLE_GZ18B_DEBUG",
        "hv-s1-apple-gz18b-",
    );
}

/// The picture of one scene of `gz19-gst` from its rows of hex RGB (`gz19-gst:
/// <scene> row <y> <hex>`, the top row first), as 64 by 64 pixels of four
/// bytes in the order [`rgb_at`] reads (BGRA), or `None` while a row is
/// missing or of another length.
fn gz19_picture(run: &str, scene: &str) -> Option<Vec<u8>> {
    const SIZE: usize = 64;
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    let mut rows = 0;
    let prefix = format!("gz19-gst: {scene} row ");
    for line in run.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix(&prefix) else {
            continue;
        };
        let (y, hex) = rest.split_once(' ')?;
        let y: usize = y.parse().ok()?;
        if y >= SIZE || hex.len() != SIZE * 6 {
            return None;
        }
        for x in 0..SIZE {
            let byte = |c: usize| u8::from_str_radix(&hex[x * 6 + c * 2..x * 6 + c * 2 + 2], 16);
            let (r, g, b) = (byte(0).ok()?, byte(1).ok()?, byte(2).ok()?);
            pixels[(y * SIZE + x) * 4..(y * SIZE + x) * 4 + 4].copy_from_slice(&[b, g, r, 255]);
        }
        rows += 1;
    }
    (rows == SIZE).then_some(pixels)
}

#[test]
fn the_rows_of_a_gz19_picture_are_read_top_row_first_in_the_order_of_rgb_at() {
    let mut run = String::from("gz19-gst: GL_RENDERER x\n");
    for y in 0..64 {
        let pixel = if y == 3 { "0a1b2c" } else { "000000" };
        run.push_str(&format!(
            "gz19-gst: gs row {y} {}{}\n",
            pixel,
            "000000".repeat(63)
        ));
    }
    let pixels = gz19_picture(&run, "gs").unwrap();
    assert_eq!(rgb_at(&pixels, 64, 0, 3), [0x0a, 0x1b, 0x2c]);
    assert_eq!(rgb_at(&pixels, 64, 1, 3), [0, 0, 0]);
    assert!(gz19_picture(&run, "tess").is_none());
    let short = run.replacen("gz19-gst: gs row 5 ", "gz19-gst: gs row 5 00", 1);
    assert!(gz19_picture(&short, "gs").is_none());
}

/// GZ19 (row GZ19 of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-h step 3),
/// the seam of geometry shaders and tessellation: on the machine of
/// [`gz22_machine`] with the stage gz22's kernel
/// (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`) and the image of the GLES 3.1 tests
/// (`VMLAB_HV_TEST_APPLE_GZ19_DEQP`) as its disk, `gz19-gst` draws with
/// Mesa's `asahi` six points that a geometry shader turns into quads, and
/// one patch tessellated at fixed levels into a half ring, three frames
/// each. Every frame of a scene reads back the same as its first, and the
/// last picture of each matches the picture that the same program renders
/// on the host's llvmpipe (`VMLAB_HV_TEST_APPLE_GZ19_REFERENCE`, the folder
/// of `hv/scripts/asahi-gz19-reference.sh`) within the tolerance of GX5, as
/// GZ11 compares: every pixel but the outer row and column within
/// [`GZ11_CHANNEL`] of the reference in each channel, but those on an edge
/// of the reference, which are at most 2 % of the picture. Mesa's GL driver
/// draws both through chains of compute launches in the render batch and an
/// indirect indexed draw from its heap (GF27, GF29). The program prints the
/// time of each frame (GU12) and the test prints vmlab-hv's GPU lines.
/// `ASAHI_MESA_DEBUG=nocompress` as GZ18b runs. With
/// `VMLAB_HV_TEST_APPLE_GZ19_PICTURES` the guest's pictures are written
/// into that folder as PPMs.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64, deqp-gles31 and the reference pictures built from their pinned sources (just asahi-gz19)"
)]
fn a_geometry_shader_and_a_tessellated_patch_on_mesa_asahi_match_the_pictures_of_llvmpipe() {
    let (Some(boot), Some(deqp), Some(reference)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ19_DEQP"),
        input("VMLAB_HV_TEST_APPLE_GZ19_REFERENCE"),
    ) else {
        eprintln!(
            "skipping the geometry shader and tessellation of apple GZ19: set \
             VMLAB_HV_TEST_APPLE_GZ22_LINUX, VMLAB_HV_TEST_APPLE_GZ19_DEQP and \
             VMLAB_HV_TEST_APPLE_GZ19_REFERENCE (just asahi-gz19)"
        );
        return;
    };
    let (_dir, mut machine, mut serial) = gz22_machine(&boot, &deqp, "hv-s1-apple-gz19-");
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp \
         ASAHI_MESA_DEBUG=nocompress /bin/gz19-gst; echo gz19-gst exit $?",
    );
    let timing: Vec<&str> = run.lines().filter(|line| !line.contains(" row ")).collect();
    eprintln!("== gz19-gst ==\n{}", timing.join("\n"));
    print_agx_lines(&machine);
    let pictures = std::env::var_os("VMLAB_HV_TEST_APPLE_GZ19_PICTURES").map(PathBuf::from);
    let mut failures = Vec::new();
    for scene in ["gs", "tess"] {
        let Some(pixels) = gz19_picture(&run, scene) else {
            failures.push(format!("{scene}: the program printed no whole picture"));
            continue;
        };
        if let Some(dir) = &pictures {
            let mut ppm = b"P6\n64 64\n255\n".to_vec();
            for p in pixels.chunks(4) {
                ppm.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(format!("{scene}.ppm")), ppm).unwrap();
        }
        let (rw, rh, rpixels) = read_ppm(&reference.join(format!("{scene}.ppm")));
        assert_eq!((rw, rh), (64, 64), "the reference of {scene}");
        let (compared, edges, off) = gz11_compare((64, 64, &pixels), (0, 0), (rw, rh, &rpixels));
        eprintln!(
            "GZ19 {scene}: {compared} pixels compared, {edges} off the reference on its edges, {} elsewhere",
            off.len()
        );
        if !off.is_empty() || edges * 50 > compared {
            failures.push(format!(
                "{scene}: {edges} of {compared} off on an edge, off elsewhere: {:?}",
                &off[..off.len().min(16)]
            ));
        }
    }
    let mut want = vec![
        "gz19-gst: GL_RENDERER Apple M1".to_string(),
        "gz19-gst: every frame of each scene is the same and drawn".to_string(),
        "gz19-gst: done".to_string(),
        "gz19-gst exit 0".to_string(),
    ];
    for scene in ["gs", "tess"] {
        for frame in 1..=3 {
            want.push(format!("gz19-gst: {scene} frame {frame}: "));
        }
    }
    for line in &want {
        if !run.contains(line.as_str()) {
            failures.push(format!("the program lacks {line:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{failures:#?}\n{}\n{}",
        timing.join("\n"),
        machine.diagnostics()
    );
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The dEQP baselines of GZ19: `dEQP-GLES31.functional.geometry_shading.`
/// and `dEQP-GLES31.functional.tessellation.` of the must-pass list
/// `gles31-main` (or the cases that `VMLAB_HV_TEST_APPLE_GZ19_CASES`
/// names), run by the runner of the image of
/// `hv/scripts/asahi-deqp-gles31.sh` (`VMLAB_HV_TEST_APPLE_GZ19_DEQP`) in
/// the machine of [`gz22_machine`], as GZ15b runs its group. The results
/// are the baseline, not a bar: the test asserts that every case got a
/// result, and appends the results to `VMLAB_HV_TEST_APPLE_GZ19_OUT` when it
/// is set. The guest's `ASAHI_MESA_DEBUG` is
/// `VMLAB_HV_TEST_APPLE_GZ19_DEBUG` when it is set (`nocompress`, as
/// `gz19-gst` runs).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-gles31 built from their pinned sources (just asahi-gz19)"
)]
fn the_deqp_gles31_geometry_and_tessellation_cases_run_on_mesa_asahi_in_the_guest() {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ19_DEQP"),
    ) else {
        eprintln!(
            "skipping the dEQP geometry and tessellation baselines of apple GZ19: set \
             VMLAB_HV_TEST_APPLE_GZ22_LINUX and VMLAB_HV_TEST_APPLE_GZ19_DEQP (just asahi-gz19)"
        );
        return;
    };
    gles_deqp_baseline(
        &boot,
        &deqp,
        "VMLAB_HV_TEST_APPLE_GZ19_CASES",
        "dEQP-GLES31.functional.geometry_shading. dEQP-GLES31.functional.tessellation.",
        "VMLAB_HV_TEST_APPLE_GZ19_OUT",
        "VMLAB_HV_TEST_APPLE_GZ19_DEBUG",
        "hv-s1-apple-gz19-",
    );
}

/// The dEQP baseline of a GLES image of `hv/scripts/asahi-deqp-gles31.sh`
/// on the machine of [`gz22_machine`]: the image `deqp` mounted, its runner
/// run on every case that the variable `cases_env` names (case names or
/// prefixes ending in `.`, separated by spaces; else `default_cases`), one
/// case a start of the program, each line vmlab-hv logs about the GPU kept
/// with the case that made it (`@H <case> <line>`), the guest's
/// `ASAHI_MESA_DEBUG` the words of the variable `debug_env` when it is set,
/// and dEQP's EGL config `VMLAB_HV_TEST_APPLE_DEQP_CONFIG` and the size of
/// its pbuffer `VMLAB_HV_TEST_APPLE_DEQP_SIZE` when those are set.
/// Asserts that every case got a result, and appends the results to the
/// file that `out_env` names when it is set.
fn gles_deqp_baseline(
    boot: &Path,
    deqp: &Path,
    cases_env: &str,
    default_cases: &str,
    out_env: &str,
    debug_env: &str,
    prefix: &str,
) {
    let cases = std::env::var(cases_env)
        .ok()
        .filter(|cases| !cases.trim().is_empty())
        .unwrap_or_else(|| default_cases.into());
    assert!(
        cases
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-')),
        "{cases_env} holds case names and prefixes: {cases:?}"
    );
    let debug = std::env::var(debug_env).unwrap_or_default();
    assert!(
        debug.chars().all(|c| c.is_ascii_alphanumeric() || c == ','),
        "{debug_env} holds Mesa's debug words: {debug:?}"
    );
    let mut debug = if debug.is_empty() {
        debug
    } else {
        format!("ASAHI_MESA_DEBUG={debug} ")
    };
    // GZ19: the EGL config of dEQP's pbuffer, `rgba8888d24s8ms0` as the
    // must-pass lists run, else dEQP's default.
    let config = std::env::var("VMLAB_HV_TEST_APPLE_DEQP_CONFIG").unwrap_or_default();
    assert!(
        config.chars().all(|c| c.is_ascii_alphanumeric()),
        "VMLAB_HV_TEST_APPLE_DEQP_CONFIG names an EGL config of dEQP: {config:?}"
    );
    if !config.is_empty() {
        debug.push_str(&format!("GZ15B_CONFIG={config} "));
    }
    // And the size of the pbuffer: 256 as the GLES 3.1 must-pass lists
    // run, else the runner's 64.
    let size = std::env::var("VMLAB_HV_TEST_APPLE_DEQP_SIZE").unwrap_or_default();
    assert!(
        size.chars().all(|c| c.is_ascii_digit()),
        "VMLAB_HV_TEST_APPLE_DEQP_SIZE is a number of pixels: {size:?}"
    );
    if !size.is_empty() {
        debug.push_str(&format!("GZ15B_SIZE={size} "));
    }
    let (_dir, mut machine, mut serial) = gz22_machine(boot, deqp, prefix);
    let mut n = 0;
    let listed = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt && \
             sh /mnt/run-gles31.sh --list {cases}; echo list exit $?"
        ),
    );
    assert!(
        listed.contains("list exit 0"),
        "the image is not mounted\n{listed}\n{}",
        machine.diagnostics()
    );
    let names: Vec<String> = listed
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("dEQP-"))
        .map(String::from)
        .collect();
    assert!(!names.is_empty(), "no case is named by {cases:?}\n{listed}");
    eprintln!("== dEQP: {} cases ==", names.len());
    let gpu_lines = |machine: &Running| -> Vec<String> {
        std::fs::read_to_string(&machine.hv_log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("agx"))
            .map(String::from)
            .collect()
    };
    let mut seen = gpu_lines(&machine).len();
    let mut results: Vec<String> = Vec::new();
    for name in &names {
        let run = shell(
            &mut machine,
            &mut serial,
            &mut n,
            &format!("{debug}sh /mnt/run-gles31.sh {name}"),
        );
        let lines: Vec<String> = run
            .lines()
            .map(str::trim_end)
            .filter(|line| line.starts_with('@') && *line != "@D gz15b done")
            .map(String::from)
            .collect();
        assert!(
            run.contains("@D gz15b done"),
            "the runner did not end on {name}\n{run}\n{}",
            machine.diagnostics()
        );
        let now = gpu_lines(&machine);
        let new: Vec<String> = now[seen.min(now.len())..]
            .iter()
            .map(|line| format!("@H {name} {line}"))
            .collect();
        seen = now.len();
        for line in lines.iter().chain(&new) {
            if !line.starts_with("@C ") {
                eprintln!("{line}");
            }
        }
        results.extend(lines);
        results.extend(new);
    }
    let refs: Vec<&str> = results.iter().map(String::as_str).collect();
    let counts = gz15b_counts(&refs);
    eprintln!("== dEQP: in all ==\n{counts:?}");
    if let Some(out) = std::env::var_os(out_env).filter(|out| !out.is_empty()) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(PathBuf::from(out))
            .unwrap();
        for line in &results {
            writeln!(file, "{line}").unwrap();
        }
    }
    let errors: Vec<&String> = results
        .iter()
        .filter(|line| line.starts_with("@E "))
        .collect();
    assert!(
        errors.is_empty(),
        "the runner could not run every case: {errors:#?}"
    );
    assert_eq!(
        counts.get("cases").copied().unwrap_or(0),
        names.len() as u64,
        "every case has a result"
    );
    machine.quit();
}

/// The cases of the `@C` lines of the GZ15b runner, summed by status, with
/// the total under `cases`.
fn gz15b_counts(results: &[&str]) -> std::collections::BTreeMap<String, u64> {
    let mut sum = std::collections::BTreeMap::new();
    for line in results {
        let Some(rest) = line.strip_prefix("@C ") else {
            continue;
        };
        let mut words = rest.split_whitespace().skip(1);
        if let Some(total) = words.next().and_then(|w| w.parse::<u64>().ok()) {
            *sum.entry("cases".to_string()).or_default() += total;
        }
        for word in words {
            if let Some((kind, count)) = word.split_once('=')
                && let Ok(count) = count.parse::<u64>()
            {
                *sum.entry(kind.to_string()).or_default() += count;
            }
        }
    }
    sum
}

/// GZ8b (the seam of row GZ8 of `hv/docs/plans/phase-asahi/GS1-GPU.md`):
/// the 16K fork kernel of the stage gz22 (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`),
/// whose initramfs holds Mesa's GL driver for the AGX, with the image of
/// the GLES 2 tests (`VMLAB_HV_TEST_APPLE_GZ8B_DEQP`,
/// `hv/scripts/asahi-deqp-gles2.sh`) as the ANS2's disk. The guest mounts
/// the image and its runner runs `deqp-gles2` on the case files named by
/// `VMLAB_HV_TEST_APPLE_GZ8B_FILES` (numbers separated by spaces, else
/// every file): the cases of `dEQP-GLES2.functional.shaders` of the
/// must-pass list, with `ASAHI_MESA_DEBUG` set to
/// `VMLAB_HV_TEST_APPLE_GZ8B_MESA_DEBUG` (`nocompress` keeps Mesa from
/// compressing the render targets). Every case of each file gets a
/// result, a crash of `deqp-gles2` included. The results are the
/// baseline, not a bar: the
/// test asserts that the run reached every case, and appends the lines of
/// each case that did not pass and the counts of each file to
/// `VMLAB_HV_TEST_APPLE_GZ8B_OUT` when it is set, with vmlab-hv's GPU lines
/// beside it (`<out>.hv.log`). The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`). With `VMLAB_HV_TEST_APPLE_GZ30_DRIVER=zink` the cases
/// run through zink on the Vulkan driver (GZ30).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22, Mesa for aarch64 and deqp-gles2 built from their pinned sources (just asahi-gz8b)"
)]
fn the_deqp_gles2_shader_cases_run_on_mesa_asahi_in_the_guest() {
    let (Some(boot), Some(deqp)) = (
        input("VMLAB_HV_TEST_APPLE_GZ22_LINUX"),
        input("VMLAB_HV_TEST_APPLE_GZ8B_DEQP"),
    ) else {
        eprintln!(
            "skipping the dEQP GLES 2 baseline of apple GZ8b: set VMLAB_HV_TEST_APPLE_GZ22_LINUX \
             and VMLAB_HV_TEST_APPLE_GZ8B_DEQP (just asahi-gz8b)"
        );
        return;
    };
    let files = std::env::var("VMLAB_HV_TEST_APPLE_GZ8B_FILES").unwrap_or_default();
    assert!(
        files.chars().all(|c| c.is_ascii_digit() || c == ' '),
        "VMLAB_HV_TEST_APPLE_GZ8B_FILES holds numbers and spaces: {files:?}"
    );
    let debug = std::env::var("VMLAB_HV_TEST_APPLE_GZ8B_MESA_DEBUG").unwrap_or_default();
    assert!(
        debug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == ','),
        "VMLAB_HV_TEST_APPLE_GZ8B_MESA_DEBUG holds Mesa's flag names: {debug:?}"
    );
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz8b-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let disks = serde_json::json!([
        {"id": "vmlab-ans", "path": deqp, "format": "raw", "read_only": true,
         "vmstate": false, "bus": "apple_nvme"}
    ]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &disks,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let mounted = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "mkdir -p /mnt && mount -t ext4 -o ro,noload /dev/nvme0n1 /mnt && \
         cat /mnt/caselists/groups.txt; echo mount exit $?",
    );
    assert!(
        mounted.contains("mount exit 0"),
        "the image is not mounted\n{mounted}\n{}",
        machine.diagnostics()
    );
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "ASAHI_MESA_DEBUG={debug} {}sh /mnt/run-gles2.sh {files}",
            gz30_driver_env(gz30_zink())
        ),
    );
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    let results: Vec<&str> = run
        .lines()
        .map(str::trim_end)
        .filter(|line| line.starts_with('@'))
        .collect();
    let counts = gz8b_counts(&results);
    eprintln!("== dEQP GLES 2: counts by file ==");
    for line in results.iter().filter(|line| line.starts_with("@C ")) {
        eprintln!("{line}");
    }
    eprintln!("== dEQP GLES 2: in all ==\n{counts:?}");
    if let Some(out) =
        std::env::var_os("VMLAB_HV_TEST_APPLE_GZ8B_OUT").filter(|out| !out.is_empty())
    {
        let out = PathBuf::from(out);
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&out)
            .unwrap();
        for line in &results {
            writeln!(file, "{line}").unwrap();
        }
        let mut hv_out = out.into_os_string();
        hv_out.push(".hv.log");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(hv_out)
            .unwrap();
        for line in hv.lines().filter(|line| line.contains("agx")) {
            writeln!(file, "{line}").unwrap();
        }
    }
    assert!(
        results.contains(&"@D gz8b done"),
        "the runner did not end\n{run}\n{}",
        machine.diagnostics()
    );
    let errors: Vec<&&str> = results
        .iter()
        .filter(|line| line.starts_with("@E "))
        .collect();
    assert!(
        errors.is_empty(),
        "the runner could not run every file: {errors:#?}\n{run}"
    );
    assert!(
        results.iter().any(|line| line.starts_with("@C ")),
        "no case file ran\n{run}"
    );
    machine.quit();
}

/// The cases of the `@C` lines of the GZ8b runner, summed by status, with
/// the total under `cases`.
fn gz8b_counts(results: &[&str]) -> std::collections::BTreeMap<String, u64> {
    let mut sum = std::collections::BTreeMap::new();
    for line in results {
        let Some(rest) = line.strip_prefix("@C ") else {
            continue;
        };
        let mut words = rest.split_whitespace().skip(1);
        if let Some(total) = words.next().and_then(|w| w.parse::<u64>().ok()) {
            *sum.entry("cases".to_string()).or_default() += total;
        }
        for word in words {
            if let Some((kind, count)) = word.split_once('=')
                && let Ok(count) = count.parse::<u64>()
            {
                *sum.entry(kind.to_string()).or_default() += count;
            }
        }
    }
    sum
}

/// The seam of card GZ14c (GS1-GPU.md row GZ14, `GZ14-REPORT.md` S3): the
/// kernel and tree of the stage gz3 (`VMLAB_HV_TEST_APPLE_GZ3_LINUX`, built
/// by `just asahi-gz14c`), whose tree has the GLES 3.1 program `gz14-cs`. A
/// compute shader fills a storage buffer with a function of each thread's
/// place, dispatched directly (`glDispatchCompute`), indirectly from counts
/// the CPU wrote, and indirectly from counts a first kernel wrote in the
/// same compute job; each time every word of the grid is read back with the
/// shader's value and every word past it unwritten. The values are there
/// only if the renderer translated Mesa's kernels and dispatched each
/// launch, and the last case only if it read the indirect words after the
/// dispatch before them (GD9, GD10). The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz14c)"
)]
fn a_gles_compute_shader_on_mesa_asahi_fills_a_storage_buffer_directly_and_indirectly() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the compute shader of apple GZ14c: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz14c)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz14c-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz14-cs; echo gz14-cs exit $?",
    );
    eprintln!("== gz14-cs ==\n{run}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    for line in [
        "gz14-cs: GL_RENDERER Apple M1",
        "gz14-cs: direct: 0 of 1024 words are wrong, 768 threads",
        "gz14-cs: direct: the buffer is filled",
        "gz14-cs: indirect: 0 of 1024 words are wrong, 320 threads",
        "gz14-cs: indirect: the buffer is filled",
        "gz14-cs: indirect-from-kernel: 0 of 1024 words are wrong, 192 threads",
        "gz14-cs: indirect-from-kernel: the buffer is filled",
        "gz14-cs: done",
        "gz14-cs exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// The seam of card GZ16d (GS1-GPU.md row GZ16, `GZ16-REPORT.md` and
/// `GZ16c-REPORT.md`): the 16K fork kernel of the stage gz22
/// (`VMLAB_HV_TEST_APPLE_GZ22_LINUX`, built by `just asahi-gz16d`), whose
/// tree has the GLES 3.1 program `gz16-img`. A compute shader stores every
/// texel of an RGBA8 image, and the next frame draws the image as a texture
/// and is read back at every pixel; then a compute shader adds to the texels
/// of an R32UI image by `imageAtomicAdd`, and the next frame draws that. Each
/// is done twice, the second time changing the image, so the second frame
/// matches only if the renderer dropped the texture it had converted for the
/// first (GD14). The store is Mesa's `imgw` into a storage image (GZ16), the
/// atomic a store by address (GZ16b, GZ16c). The guest's `ASAHI_MESA_DEBUG`
/// is `VMLAB_HV_TEST_APPLE_GZ16D_DEBUG`, else `nocompress`: Mesa
/// decompresses a compressed texture that it binds as an image by a kernel
/// that samples it, which the renderer refuses (R2 of `GZ23-REPORT.md`).
/// The render node is
/// `VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE`, else `renderD129` (C2: never
/// `renderD128`).
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ22 and Mesa for aarch64 built from their pinned sources (just asahi-gz16d)"
)]
fn a_compute_shader_writes_an_image_on_mesa_asahi_and_the_next_frame_draws_it() {
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ22_LINUX") else {
        eprintln!(
            "skipping the image seam of apple GZ16d: set VMLAB_HV_TEST_APPLE_GZ22_LINUX (just asahi-gz16d)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz16d-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let debug =
        std::env::var("VMLAB_HV_TEST_APPLE_GZ16D_DEBUG").unwrap_or_else(|_| "nocompress".into());
    assert!(
        debug.chars().all(|c| c.is_ascii_alphanumeric() || c == ','),
        "VMLAB_HV_TEST_APPLE_GZ16D_DEBUG holds Mesa's debug words: {debug:?}"
    );
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        &format!(
            "ASAHI_MESA_DEBUG={debug} LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true \
             HOME=/tmp /bin/gz16-img; echo gz16-img exit $?"
        ),
    );
    eprintln!("== gz16-img ==\n{run}");
    print_agx_lines(&machine);
    for line in [
        "gz16-img: GL_RENDERER Apple M1",
        "gz16-img: store 1: 0 of 4096 pixels are wrong",
        "gz16-img: store 2: 0 of 4096 pixels are wrong",
        "gz16-img: atomic 1: 0 of 4096 pixels are wrong",
        "gz16-img: atomic 2: 0 of 4096 pixels are wrong",
        "gz16-img: done",
        "gz16-img exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}

/// GZ9c (`hv/docs/plans/phase-asahi/GZ9-REPORT.md`): the GL program
/// `gz9-blend` in the guest, with an OpenGL ES 3.0 context and a 32-bit
/// float depth renderbuffer that Mesa may compress, draws five frames: a
/// depth clear with no draw, whose stored depth the next frame loads and
/// tests; overlapping triangles of smooth colours blended over each other
/// and depth-tested against a reference within GX5; flat varyings of GL's
/// provoking vertex, the last; and a depth bias that brings coplanar quads
/// forward by its units. Each read-back holds only when the model stores a
/// depth buffer with no draws, loads it in its form, links the varyings,
/// blends through the tile, takes the last vertex and applies the bias.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires m1n1, the fork kernel of GZ2 and Mesa for aarch64 built from their pinned sources (just asahi-gz9c)"
)]
fn blended_depth_tested_triangles_on_mesa_asahi_match_with_a_stored_depth_flat_varyings_and_a_bias()
{
    let Some(boot) = input("VMLAB_HV_TEST_APPLE_GZ3_LINUX") else {
        eprintln!(
            "skipping the blending and depth of apple GZ9c: set VMLAB_HV_TEST_APPLE_GZ3_LINUX (just asahi-gz9c)"
        );
        return;
    };
    let node = std::env::var("VMLAB_HV_TEST_APPLE_GZ6_RENDER_NODE")
        .unwrap_or_else(|_| "/dev/dri/renderD129".into());
    assert_ne!(
        node, "/dev/dri/renderD128",
        "C2: the tests never take renderD128"
    );
    let dir = tempfile::Builder::new()
        .prefix("hv-s1-apple-gz9c-")
        .tempdir()
        .unwrap();
    let console = dir.path().join("console.sock");
    let none = serde_json::json!([]);
    let extra = serde_json::json!({
        "display": {"device": "apple-boot-fb", "gpu": "agx",
                    "render_node": node,
                    "pci": {"bus": 0, "device": 0, "function": 0}, "rom": null},
    });
    let mut machine = Running::start_with_extra(
        dir.path(),
        &boot,
        &console,
        8,
        &none,
        &none,
        Some("apple-m1"),
        &extra,
    );
    let log = machine.wait_for("asahi init: shell");
    assert!(
        log.contains("Initialized asahi"),
        "{}",
        machine.diagnostics()
    );
    let mut serial = console_client(&console);
    let mut n = 0;
    let run = shell(
        &mut machine,
        &mut serial,
        &mut n,
        "LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz9-blend; echo gz9-blend exit $?",
    );
    eprintln!("== gz9-blend ==\n{run}");
    let hv = std::fs::read_to_string(&machine.hv_log).unwrap_or_default();
    eprintln!("== vmlab-hv's GPU lines ==");
    for line in hv.lines().filter(|line| line.contains("agx")) {
        eprintln!("{line}");
    }
    for line in [
        "gz9-blend: GL_RENDERER Apple M1",
        "gz9-blend: loaded depth: 0 of ",
        "gz9-blend: blend: 0 of ",
        "gz9-blend: flat: 0 of ",
        "gz9-blend: depth bias: 0 of ",
        "gz9-blend: blending, the depth tests, the stored depth, flat varyings and the depth bias match",
        "gz9-blend: done",
        "gz9-blend exit 0",
    ] {
        assert!(
            run.contains(line),
            "the program lacks {line:?}\n{run}\n{}",
            machine.diagnostics()
        );
    }
    // The clear of the first frame is a job with no draws that stores the
    // depth buffer.
    assert!(
        hv.contains("a job with no draws stores its depth buffer"),
        "no job without draws stored the depth buffer\n{}",
        machine.diagnostics()
    );
    let complaints = hv_complaints(&machine);
    eprintln!("== serial ==\n{}", machine.serial());
    assert!(complaints.is_empty(), "{complaints:#?}");
    machine.quit();
}
