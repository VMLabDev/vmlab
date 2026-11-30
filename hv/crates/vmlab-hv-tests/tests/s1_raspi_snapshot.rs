//! S1 of the snapshots of the Raspberry Pi machines (phase raspi, RG7): on
//! the Pi 4B, the Pi 400 and the CM4 of group B2 (card RC7), on the six
//! boards of group B1 (card RC13: the Pi 3B, the 3B+, the 3A+, the CM3, the
//! CM3+ and the Zero 2 W), and on the Pi 5, the Pi 500 and the CM5 of group
//! B3 (card RC17), a small program of ours boots from an SD card
//! through the firmware stage, with no host assets, so it runs in `just
//! ci::check`.
//!
//! The card is a qcow2 image of a boot partition that the test builds: the
//! board's own tree (`bcm2711-rpi-4-b.dtb`, `-400.dtb`, `-cm4.dtb`, or a
//! `bcm2710` tree of B1, each the test tree of the firmware stage, or a
//! `bcm2712` tree of B3, the stage's test tree of the Pi 5), a
//! `cmdline.txt` and the program as `kernel8.img`, with the mailbox and the
//! PL011 at the base of the board's group. The program asks the mailbox for the board's revision and
//! the command line and prints both on the PL011, then counts the bytes that
//! arrive on the console in a word of RAM and echoes each count.
//!
//! Online: three bytes, a `snapshot_save`, two more bytes, a
//! `snapshot_load`, one byte. After the load the count goes on from the
//! save: the CPUs, RAM, the PL011, the mailbox and the other devices of
//! the board came back. Offline: with the machine stopped, a disk-only
//! snapshot of the card, a new `cmdline.txt` written over the card, a boot
//! that prints it, the machine stopped, the snapshot applied, and a boot
//! that prints the first one again; a `snapshot_load` of the disk-only
//! snapshot is refused. Then the debug port reads the count in guest RAM
//! and the registers of a CPU while the machine is paused. A test waits with no time limit of its own: it
//! ends when the log has the line, or when the machine ends.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use vmlab_hv_firmware::raspi::testing::{FatKind, Table, build, pi4_tree, pi5_tree};
use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, ErrorCode, Outcome};
use vmlab_hv_proto::debug::{AddressSpace, DebugRequest, DebugResponse};
use vmlab_hv_tests::hv_binary;

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The program. The kernel is loaded at 0x20_0000 (text offset 0), and
/// its property buffer is at 0x20_0800: the revision tag, then the command
/// line tag with 256 bytes, then the count at 0x20_0930.
const PROGRAM: &[u32] = &[
    0x5297_1001, // movz w1, #0xb880           the mailbox
    0x72bf_c001, // movk w1, #0xfe00, lsl #16
    0x5282_0007, // movz w7, #0x1000           the PL011
    0x72bf_c407, // movk w7, #0xfe20, lsl #16
    0x5281_0009, // movz w9, #0x0800           the buffer
    0x72a0_0409, // movk w9, #0x0020, lsl #16
    0x1100_2122, // add w2, w9, #8             | channel 8
    0xb900_2022, // str w2, [x1, #0x20]
    0xb940_0023, // ldr w3, [x1]               take the answer
    0x5280_0e42, // movz w2, #0x72             'r'
    0x3900_00e2, // strb w2, [x7]
    0x5280_0ca2, // movz w2, #0x65             'e'
    0x3900_00e2, // strb w2, [x7]
    0x5280_0ec2, // movz w2, #0x76             'v'
    0x3900_00e2, // strb w2, [x7]
    0x5280_07a2, // movz w2, #0x3d             '='
    0x3900_00e2, // strb w2, [x7]
    0xb940_1525, // ldr w5, [x9, #20]          the revision
    0x5280_038a, // movz w10, #28
    0x1aca_24ab, // lsr w11, w5, w10
    0x1200_0d6b, // and w11, w11, #0xf
    0x1100_c16b, // add w11, w11, #0x30
    0x7100_e57f, // cmp w11, #0x39
    0x5400_004d, // b.le the strb
    0x1100_9d6b, // add w11, w11, #0x27        a to f
    0x3900_00eb, // strb w11, [x7]
    0x7100_114a, // subs w10, w10, #4
    0x54ff_ff0a, // b.ge the lsr
    0x5280_0402, // movz w2, #0x20             ' '
    0x3900_00e2, // strb w2, [x7]
    0x5280_0c62, // movz w2, #0x63             'c'
    0x3900_00e2, // strb w2, [x7]
    0x5280_0da2, // movz w2, #0x6d             'm'
    0x3900_00e2, // strb w2, [x7]
    0x5280_0c82, // movz w2, #0x64             'd'
    0x3900_00e2, // strb w2, [x7]
    0x5280_07a2, // movz w2, #0x3d             '='
    0x3900_00e2, // strb w2, [x7]
    0x9100_9124, // add x4, x9, #36            the command line
    0x3840_1482, // ldrb w2, [x4], #1
    0x3400_0062, // cbz w2, past the b
    0x3900_00e2, // strb w2, [x7]
    0x17ff_fffd, // b the ldrb
    0x5280_0142, // movz w2, #0xa             '\n'
    0x3900_00e2, // strb w2, [x7]
    0xb940_18e8, // ldr w8, [x7, #0x18]        FR
    0x3727_ffe8, // tbnz w8, #4, the ldr       until the FIFO has a byte
    0xb940_00e8, // ldr w8, [x7]
    0xb941_3134, // ldr w20, [x9, #0x130]      the count, in RAM
    0x1100_0694, // add w20, w20, #1
    0xb901_3134, // str w20, [x9, #0x130]
    0x1100_c282, // add w2, w20, #0x30
    0x3900_00e2, // strb w2, [x7]
    0x17ff_fff8, // b the ldr of FR
];

/// The property buffer: its size, the code, the revision tag with its
/// answer at byte 20, the command line tag with 256 bytes from byte 36,
/// the end tag.
fn property_buffer() -> Vec<u32> {
    let mut words = vec![0, 0, 0x0001_0002, 4, 0, 0, 0x0005_0001, 256, 0];
    words.extend([0; 64]);
    words.push(0);
    words[0] = 4 * words.len() as u32;
    words
}

/// The kernel image: the arm64 header, the program at 0x40, the buffer at
/// 0x800 and the count at 0x930. On group B1 the program reaches the
/// mailbox at 0x3f00_b880 and the PL011 at 0x3f20_1000: the upper halves
/// of the two addresses are other `movk` words. On group B3 the mailbox is
/// at 0x10_7c01_3880 and the debug PL011 at 0x10_7d00_1000: each address
/// takes three words of 64 bits; no branch reaches across them.
fn kernel(board: &Board) -> Vec<u8> {
    let mut words = vec![0x1400_0010, 0xd503_201f, 0, 0, 0x10_0000, 0, 0, 0];
    words.extend([0; 6]);
    words.extend([0x644d_5241, 0]);
    let mut program = PROGRAM.to_vec();
    match board.group {
        Group::B1 => {
            program[1] = 0x72a7_e001; // movk w1, #0x3f00, lsl #16
            program[3] = 0x72a7_e407; // movk w7, #0x3f20, lsl #16
        }
        Group::B2 => {}
        Group::B3 => {
            program.splice(
                0..4,
                [
                    0xd297_1001, // movz x1, #0xb880           the mailbox
                    0xf2af_8021, // movk x1, #0x7c01, lsl #16
                    0xf2c0_0201, // movk x1, #0x10, lsl #32
                    0xd282_0007, // movz x7, #0x1000           the PL011
                    0xf2af_a007, // movk x7, #0x7d00, lsl #16
                    0xf2c0_0207, // movk x7, #0x10, lsl #32
                ],
            );
        }
    }
    words.extend(program);
    assert!(words.len() <= 0x800 / 4);
    words.resize(0x800 / 4, 0);
    words.extend(property_buffer());
    words.resize(0x940 / 4, 0);
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A boot partition for `board` whose `cmdline.txt` is `cmdline`.
fn card(board: &Board, cmdline: &str) -> Vec<u8> {
    let tree = match board.group {
        Group::B3 => pi5_tree(),
        Group::B1 | Group::B2 => pi4_tree(),
    };
    let kernel = kernel(board);
    build(
        &[
            ("kernel8.img", &kernel),
            (board.tree, &tree),
            ("cmdline.txt", cmdline.as_bytes()),
        ],
        FatKind::Fat32,
        Table::Mbr,
    )
}

/// Write `image` over the card's qcow2.
fn write_card(path: &Path, image: &[u8]) {
    let mut disk = vmlab_disk::open(path, vmlab_disk::Format::Qcow2, false).unwrap();
    disk.write_at(0, image).unwrap();
    disk.flush().unwrap();
}

struct Board {
    name: &'static str,
    memory_mib: u64,
    tree: &'static str,
    /// What the program prints of the revision: the board's revision code.
    revision: &'static str,
    group: Group,
}

/// The group of a board: where its mailbox and its PL011 are.
#[derive(Clone, Copy)]
enum Group {
    /// At 0x3f00_0000.
    B1,
    /// At 0xfe00_0000.
    B2,
    /// Above 64 GiB, at 0x10_7c00_0000 and 0x10_7d00_0000.
    B3,
}

const BOARDS: [Board; 12] = [
    Board {
        name: "pi4b",
        memory_mib: 2048,
        tree: "bcm2711-rpi-4-b.dtb",
        revision: "00b03115",
        group: Group::B2,
    },
    Board {
        name: "pi400",
        memory_mib: 4096,
        tree: "bcm2711-rpi-400.dtb",
        revision: "00c03130",
        group: Group::B2,
    },
    Board {
        name: "cm4",
        memory_mib: 2048,
        tree: "bcm2711-rpi-cm4.dtb",
        revision: "00b03140",
        group: Group::B2,
    },
    Board {
        name: "pi3b",
        memory_mib: 1024,
        tree: "bcm2710-rpi-3-b.dtb",
        revision: "00a02082",
        group: Group::B1,
    },
    Board {
        name: "pi3bplus",
        memory_mib: 1024,
        tree: "bcm2710-rpi-3-b-plus.dtb",
        revision: "00a020d3",
        group: Group::B1,
    },
    Board {
        name: "pi3aplus",
        memory_mib: 512,
        tree: "bcm2710-rpi-3-b-plus.dtb",
        revision: "009020e0",
        group: Group::B1,
    },
    Board {
        name: "cm3",
        memory_mib: 1024,
        tree: "bcm2710-rpi-cm3.dtb",
        revision: "00a020a0",
        group: Group::B1,
    },
    Board {
        name: "cm3plus",
        memory_mib: 1024,
        tree: "bcm2710-rpi-cm3.dtb",
        revision: "00a02100",
        group: Group::B1,
    },
    Board {
        name: "zero2w",
        memory_mib: 512,
        tree: "bcm2710-rpi-zero-2-w.dtb",
        revision: "00902120",
        group: Group::B1,
    },
    Board {
        name: "pi5",
        memory_mib: 2048,
        tree: "bcm2712-rpi-5-b.dtb",
        revision: "00b04170",
        group: Group::B3,
    },
    Board {
        name: "pi500",
        memory_mib: 8192,
        tree: "bcm2712-rpi-500.dtb",
        revision: "00d04190",
        group: Group::B3,
    },
    Board {
        name: "cm5",
        memory_mib: 2048,
        tree: "bcm2712-rpi-cm5-cm5io.dtb",
        revision: "00b04180",
        group: Group::B3,
    },
];

/// One run of the machine.
struct Run {
    child: Machine,
    control: Client,
    console: std::os::unix::net::UnixStream,
    serial_log: PathBuf,
    hv_log: PathBuf,
}

impl Run {
    /// Start the machine. Each run has the same description, so that a
    /// snapshot of one run is a snapshot of the next run's machine: the
    /// paths of the description are part of the machine (D32). The files of
    /// the last run are removed first.
    fn start(dir: &Path, board: &Board, sd: &Path, run: usize) -> Self {
        let run_dir = dir;
        let serial_log = run_dir.join("serial.log");
        let console = run_dir.join("console.sock");
        let control_path = run_dir.join("control.sock");
        // A board serves its display sockets beside the control socket.
        let display = run_dir.join("display.sock");
        let vnc = run_dir.join("vnc.sock");
        for path in [&serial_log, &console, &control_path, &display, &vnc] {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => panic!("{}: {e}", path.display()),
            }
        }
        let desc = serde_json::json!({
            "name": board.name, "arch": "aarch64", "accel": "tcg",
            "machine": {"raspi": board.name},
            "vcpus": 2, "memory_mib": board.memory_mib,
            "boot": {"kind": "board_firmware"},
            "disks": [{"bus": "sd", "id": "sd0", "path": sd, "format": "qcow2",
                       "read_only": false, "vmstate": true}],
            "nics": [],
            "ports": [{"name": "console", "socket": console, "transport": "com1"}],
            "serial_log": serial_log,
        });
        let machine = run_dir.join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
        let hv_log = run_dir.join(format!("hv{run}.log"));
        let log_file = std::fs::File::create(&hv_log).unwrap();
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
        let console = std::os::unix::net::UnixStream::connect(&console).unwrap();
        Self {
            child,
            control,
            console,
            serial_log,
            hv_log,
        }
    }

    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    /// Wait until the serial log ends with `tail`; give the log.
    fn wait_for(&mut self, tail: &str) -> String {
        loop {
            let log = self.serial();
            if log.ends_with(tail) {
                return log;
            }
            if self.child.0.try_wait().unwrap().is_some() {
                panic!(
                    "the machine ended before the log ended with {tail:?}\n== serial ==\n{log}\n\
                     == vmlab-hv ==\n{}",
                    std::fs::read_to_string(&self.hv_log).unwrap_or_default()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The first line: the revision and the command line.
    fn banner(&mut self) -> String {
        let log = self.wait_for("\n");
        log.lines().next().unwrap().to_string()
    }

    /// Send one byte and wait for the count it brings back.
    fn count(&mut self, expected: char) {
        let before = self.serial();
        std::io::Write::write_all(&mut self.console, b"x").unwrap();
        self.wait_for(&format!("{before}{expected}"));
    }

    fn call(&mut self, command: Ctrl) -> Outcome {
        self.control.call(command).expect("a control call")
    }

    fn quit(mut self) {
        let outcome = self.call(Ctrl::Quit);
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        let status = self.child.0.wait().unwrap();
        assert!(
            status.success(),
            "quit must exit 0: {status}\n{}",
            std::fs::read_to_string(&self.hv_log).unwrap_or_default()
        );
    }
}

fn ok(outcome: Outcome) {
    assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
}

fn snapshots_on(board: &Board) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("hv-s1-raspi-snapshot-{}-", board.name))
        .tempdir()
        .unwrap();
    let first = card(board, "state=first");
    let sd = dir.path().join("sd.qcow2");
    vmlab_disk::ops::create_qcow2(&sd, first.len() as u64, None, None).unwrap();
    write_card(&sd, &first);

    // Online.
    let mut run = Run::start(dir.path(), board, &sd, 0);
    let banner = run.banner();
    assert!(
        banner.starts_with(&format!("rev={} cmd=", board.revision)),
        "{banner}"
    );
    assert!(banner.ends_with(" state=first"), "{banner}");
    for count in ['1', '2', '3'] {
        run.count(count);
    }
    ok(run.call(Ctrl::SnapshotSave {
        name: "online".into(),
    }));
    for count in ['4', '5'] {
        run.count(count);
    }
    ok(run.call(Ctrl::SnapshotLoad {
        name: "online".into(),
    }));
    run.count('4');
    run.count('5');
    run.count('6');
    let log = run.serial();
    assert!(log.ends_with("\n12345456"), "{log}");
    run.quit();

    // Offline: a disk-only snapshot of the stopped machine's card.
    vmlab_disk::ops::snapshot_create(&sd, "offline").unwrap();
    write_card(&sd, &card(board, "state=second"));
    let mut run = Run::start(dir.path(), board, &sd, 1);
    let banner = run.banner();
    assert!(banner.ends_with(" state=second"), "{banner}");
    // A disk-only snapshot carries no machine state: a load refuses it.
    match run.call(Ctrl::SnapshotLoad {
        name: "offline".into(),
    }) {
        Outcome::Error {
            code: ErrorCode::SnapshotIncompatible,
            message,
        } => assert!(message.contains("offline snapshot"), "{message}"),
        other => panic!("{other:?}"),
    }
    run.count('1');
    run.quit();
    vmlab_disk::ops::snapshot_apply(&sd, "offline").unwrap();
    let mut run = Run::start(dir.path(), board, &sd, 2);
    let banner = run.banner();
    assert!(banner.ends_with(" state=first"), "{banner}");
    // The online snapshot is still on the card, and loads into this run.
    ok(run.call(Ctrl::SnapshotLoad {
        name: "online".into(),
    }));
    run.count('4');

    // The debug port (RG7): paused, the count reads 4 in guest RAM and CPU
    // 0 is at EL1; continued, the count goes on.
    let debug = |run: &mut Run, request: DebugRequest| match run.call(Ctrl::Debug { request }) {
        Outcome::Debug { response } => response,
        other => panic!("{other:?}"),
    };
    debug(&mut run, DebugRequest::Pause);
    match debug(
        &mut run,
        DebugRequest::ReadMemory {
            space: AddressSpace::Physical,
            address: 0x20_0930,
            length: 4,
        },
    ) {
        DebugResponse::Memory { data } => assert_eq!(data, [4, 0, 0, 0]),
        other => panic!("{other:?}"),
    }
    match debug(&mut run, DebugRequest::ReadRegisters { vcpu: 0 }) {
        DebugResponse::Aarch64Registers { vcpu: 0, .. } => {}
        other => panic!("{other:?}"),
    }
    debug(&mut run, DebugRequest::Detach { resume: true });
    run.count('5');
    run.quit();
}

#[test]
fn a_pi_4b_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[0]);
}

#[test]
fn a_pi_400_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[1]);
}

#[test]
fn a_cm4_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[2]);
}

#[test]
fn a_pi_3b_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[3]);
}

#[test]
fn a_pi_3b_plus_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[4]);
}

#[test]
fn a_pi_3a_plus_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[5]);
}

#[test]
fn a_cm3_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[6]);
}

#[test]
fn a_cm3_plus_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[7]);
}

#[test]
fn a_zero_2_w_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[8]);
}

#[test]
fn a_pi_5_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[9]);
}

#[test]
fn a_pi_500_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[10]);
}

#[test]
fn a_cm5_restores_its_online_and_its_offline_snapshots() {
    snapshots_on(&BOARDS[11]);
}
