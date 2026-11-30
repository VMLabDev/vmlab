//! S1 of the riscv64 `virt` machine (phase 3b, card C7): through the
//! control socket of `vmlab-hv`, the machine boots OpenSBI in M-mode from
//! the reset ROM and EDK2 `RISCV_VIRT` in S-mode from its first flash bank.
//!
//! - The firmware: OpenSBI prints its banner on the 16550, EDK2 reaches its
//!   boot manager, and a key typed on the `com1` socket opens EDK2's front
//!   page. The Debian build of `RISCV_VIRT` that the host offers has no
//!   internal shell, so its front page is where QEMU's run ends too.
//! - Debian: the `debian-13` template boots through grub into its kernel,
//!   whose first user process, the initramfs, runs its scripts and starts
//!   systemd from the root file system on the virtio-blk disk.
//! - Snapshots (card C9, DESIGN.md O6): an online snapshot of the firmware
//!   at its boot manager prompt, a load of it after the guest went on, a
//!   guest reset in place through the test device, and an offline snapshot
//!   of the stopped machine's disk, applied before the next start. The
//!   guest answers a key on the 16550 after each. The agent of a template
//!   answers on riscv64 from card C10 on, so the console stands in for it.
//! - The templates (card C10, DESIGN.md O5): each template that is given
//!   reaches agent ready on the `vmlab.agent.0` port, with the JIT on, at
//!   the count of harts that `VMLAB_HV_TEST_RISCV_VCPUS` names (1 by
//!   default), and the agent says that the guest is riscv64 and sees that
//!   many harts. The serial log has no emergency mode.
//!
//! The firmware is the pair of DESIGN.md F5: the host's EDK2 and QEMU's
//! OpenSBI (`VMLAB_HV_TEST_RISCV_CODE`, `VMLAB_HV_TEST_RISCV_VARS`,
//! `VMLAB_HV_TEST_RISCV_SBI`, else the host paths), and the template is
//! `VMLAB_HV_TEST_RISCV_DEBIAN`, a qcow2 that the test puts an overlay on
//! (`VMLAB_HV_TEST_RISCV_FEDORA` and `VMLAB_HV_TEST_RISCV_UBUNTU` the
//! other two templates).
//! Without them a test skips with a printed reason. It needs no KVM, and it
//! waits for the guest with no time limit: it ends when the log has the
//! line, or when the machine ends.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Ctrl, Outcome, RunState};
use vmlab_hv_proto::debug::{AddressSpace, DebugRequest, DebugResponse};
use vmlab_hv_tests::agent::AgentClient;
use vmlab_hv_tests::hv_binary;

/// The process of the machine, killed when the test ends early.
struct Machine(std::process::Child);

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn input(name: &str, default: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .or_else(|| (!default.is_empty()).then(|| PathBuf::from(default)))
        .filter(|path| path.is_file())
}

struct Firmware {
    code: PathBuf,
    vars: PathBuf,
    sbi: PathBuf,
}

fn firmware() -> Option<Firmware> {
    Some(Firmware {
        code: input(
            "VMLAB_HV_TEST_RISCV_CODE",
            "/usr/share/edk2/riscv64/RISCV_VIRT_CODE.fd",
        )?,
        vars: input(
            "VMLAB_HV_TEST_RISCV_VARS",
            "/usr/share/edk2/riscv64/RISCV_VIRT_VARS.fd",
        )?,
        sbi: input(
            "VMLAB_HV_TEST_RISCV_SBI",
            "/usr/share/qemu/opensbi-riscv64-generic-fw_dynamic.bin",
        )?,
    })
}

/// A running machine and its logs.
struct Run {
    child: Machine,
    control: Client,
    serial_log: PathBuf,
    hv_log: PathBuf,
    console: PathBuf,
    agent: PathBuf,
    started: Instant,
    dir: tempfile::TempDir,
}

/// The disk of a run.
enum Disk<'a> {
    None,
    /// An overlay on this template.
    Overlay(&'a Path),
    /// An empty qcow2 that keeps the machine state of online snapshots.
    Vmstate,
}

impl Run {
    fn start(name: &str, firmware: &Firmware, disk: Disk) -> Self {
        Self::start_with(name, firmware, disk, 1)
    }

    fn start_with(name: &str, firmware: &Firmware, disk: Disk, vcpus: u32) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("hv-s1-riscv64-{name}-"))
            .tempdir()
            .unwrap();
        let vars = dir.path().join("vars.fd");
        std::fs::copy(&firmware.vars, &vars).unwrap();
        let overlay = dir.path().join("disk.qcow2");
        match disk {
            Disk::None => {}
            Disk::Overlay(template) => {
                let size = vmlab_disk::ops::info(template)
                    .expect("the template")
                    .virtual_size;
                vmlab_disk::ops::create_qcow2(&overlay, size, Some(template), Some("qcow2"))
                    .expect("an overlay on the template");
            }
            Disk::Vmstate => {
                vmlab_disk::ops::create_qcow2(&overlay, 64 << 20, None, None)
                    .expect("an empty qcow2");
            }
        }
        Self::start_in_with(dir, name, firmware, !matches!(disk, Disk::None), vcpus)
    }

    /// Start the machine in `dir`, again after a run that ended: its
    /// variables, and its disk when it has one.
    fn start_in(dir: tempfile::TempDir, name: &str, firmware: &Firmware, disk: bool) -> Self {
        Self::start_in_with(dir, name, firmware, disk, 1)
    }

    fn start_in_with(
        dir: tempfile::TempDir,
        name: &str,
        firmware: &Firmware,
        disk: bool,
        vcpus: u32,
    ) -> Self {
        let vars = dir.path().join("vars.fd");
        let overlay = dir.path().join("disk.qcow2");
        let mut disks = Vec::new();
        if disk {
            disks.push(serde_json::json!({
                "id": "disk0", "path": overlay, "format": "qcow2", "read_only": false,
                "vmstate": true,
            }));
        }
        let serial_log = dir.path().join("serial.log");
        let console = dir.path().join("console.sock");
        let agent = dir.path().join("agent.sock");
        // The sockets of a run that ended.
        for socket in ["console.sock", "control.sock", "agent.sock"] {
            let _ = std::fs::remove_file(dir.path().join(socket));
        }
        let desc = serde_json::json!({
            "name": name, "arch": "riscv64", "accel": "tcg", "machine": "virt",
            "vcpus": vcpus, "memory_mib": 2048,
            "boot": {"kind": "firmware", "firmware": "riscv_virt",
                     "code": firmware.code, "vars": vars, "sbi": firmware.sbi},
            "disks": disks, "nics": [],
            "ports": [
                {"transport": "com1", "name": "console", "socket": console},
                {"name": "vmlab.agent.0", "socket": agent},
            ],
            "serial_log": serial_log,
        });
        let machine = dir.path().join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
        let control_path = dir.path().join("control.sock");
        let hv_log = dir.path().join("hv.log");
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&hv_log)
            .unwrap();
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
            console,
            agent,
            started,
            dir,
        }
    }

    fn serial(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.serial_log).unwrap_or_default()).into_owned()
    }

    fn diagnostics(&self) -> String {
        format!(
            "== serial ==\n{}\n== vmlab-hv ==\n{}",
            self.serial(),
            std::fs::read_to_string(&self.hv_log).unwrap_or_default()
        )
    }

    /// Wait until the serial log, past `from`, has `line`: where it ends.
    fn wait(&mut self, from: usize, line: &str) -> usize {
        loop {
            let log = self.serial();
            if let Some(at) = log.get(from..).and_then(|rest| rest.find(line)) {
                eprintln!(
                    "{line:?} after {:.1} s",
                    self.started.elapsed().as_secs_f64()
                );
                return from + at + line.len();
            }
            if self.child.0.try_wait().unwrap().is_some() {
                panic!("the machine ended before {line:?}\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Wait until the guest's agent answers its handshake: agent ready, as
    /// vmlab's readiness poller dials it, a fresh connection each time.
    fn agent_ready(&mut self) -> AgentClient {
        loop {
            if let Ok(agent) = AgentClient::connect(&self.agent, Duration::from_secs(3)) {
                eprintln!(
                    "agent ready after {:.1} s",
                    self.started.elapsed().as_secs_f64()
                );
                return agent;
            }
            if self.child.0.try_wait().unwrap().is_some() {
                panic!(
                    "the machine ended before agent ready\n{}",
                    self.diagnostics()
                );
            }
        }
    }

    /// Stop the machine through the control socket: the folder of the run.
    fn quit(mut self) -> tempfile::TempDir {
        let outcome = self.control.call(Ctrl::Quit).expect("quit");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        let status = loop {
            if let Some(status) = self.child.0.try_wait().unwrap() {
                break status;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "quit must exit 0: {status}");
        self.dir
    }
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the host's riscv64 EDK2 and QEMU's OpenSBI"
)]
fn opensbi_and_edk2_reach_the_front_page_on_the_riscv64_virt_machine() {
    let Some(firmware) = firmware() else {
        eprintln!("skipping S1 riscv64 firmware: no EDK2 RISCV_VIRT or OpenSBI fw_dynamic");
        return;
    };
    let mut run = Run::start("firmware", &firmware, Disk::None);
    let banner = run.wait(0, "OpenSBI v");
    let next = run.wait(banner, "Domain0 Next Address        : 0x0000000020000000");
    run.wait(next, "Boot HART Base ISA          : rv64imafdc");
    let edk2 = run.wait(next, "RISC-V EDK2 firmware version");
    let prompt = run.wait(
        edk2,
        "BdsDxe: Press any key to enter the Boot Manager Menu.",
    );
    // A key on the 16550: the boot manager opens EDK2's front page.
    let mut console = std::os::unix::net::UnixStream::connect(&run.console).unwrap();
    std::io::Write::write_all(&mut console, b" ").unwrap();
    run.wait(prompt, "Select Language");
    drop(console);
    run.quit();
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the riscv64 firmware and the debian-13 template"
)]
fn a_debian_kernel_reaches_its_first_user_process_on_the_riscv64_virt_machine() {
    let Some(firmware) = firmware() else {
        eprintln!("skipping S1 riscv64 Debian: no EDK2 RISCV_VIRT or OpenSBI fw_dynamic");
        return;
    };
    let Some(template) = input("VMLAB_HV_TEST_RISCV_DEBIAN", "") else {
        eprintln!("skipping S1 riscv64 Debian: give VMLAB_HV_TEST_RISCV_DEBIAN");
        return;
    };
    let mut run = Run::start("debian", &firmware, Disk::Overlay(&template));
    let grub = run.wait(0, "Loading Linux ");
    let kernel = run.wait(grub, "Loading initial ramdisk");
    // The template's initramfs, the first user process, says what its
    // growroot script found; systemd, run from the root file system, says
    // what its generators do. The login of the getty follows when the host
    // leaves the interpreter time enough: systemd waits 90 s of host time
    // for each device (C10).
    let initramfs = run.wait(kernel, "GROWROOT: ");
    run.wait(initramfs, "systemd");
    run.quit();
}

/// The prompt of EDK2's boot manager, which a key on the 16550 answers.
const PROMPT: &str = "BdsDxe: Press any key to enter the Boot Manager Menu.";
/// What the front page that the key opens prints.
const FRONT_PAGE: &str = "Select Language";

impl Run {
    fn ok(&mut self, command: Ctrl) {
        let outcome = self.control.call(command).expect("a control command");
        assert!(
            matches!(outcome, Outcome::Ok { .. }),
            "{outcome:?}\n{}",
            self.diagnostics()
        );
    }

    fn debug(&mut self, request: DebugRequest) -> DebugResponse {
        match self.control.call(Ctrl::Debug { request }).expect("debug") {
            Outcome::Debug { response } => response,
            other => panic!("{other:?}\n{}", self.diagnostics()),
        }
    }

    /// A key on the 16550 at the prompt, which ends at `from`: the front
    /// page answers. Where it ends.
    fn answer(&mut self, from: usize) -> usize {
        let mut console = std::os::unix::net::UnixStream::connect(&self.console).unwrap();
        std::io::Write::write_all(&mut console, b" ").unwrap();
        let end = self.wait(from, FRONT_PAGE);
        drop(console);
        end
    }
}

/// The words of an M-mode program that resets the machine through the
/// test device: `t0` = 0x100000, `t1` = 0x7777, a store of `t1` at `t0`,
/// then a loop.
fn reset_program() -> Vec<u8> {
    const T0: u32 = 5;
    const T1: u32 = 6;
    let lui = |rd: u32, imm: u32| imm << 12 | rd << 7 | 0x37;
    let addiw = |rd: u32, rs1: u32, imm: u32| imm << 20 | rs1 << 15 | rd << 7 | 0x1b;
    let sw = |rs2: u32, rs1: u32| rs2 << 20 | rs1 << 15 | 2 << 12 | 0x23;
    [
        lui(T0, 0x100),
        lui(T1, 0x7),
        addiw(T1, T1, 0x777),
        sw(T1, T0),
        0x6f, // jal x0, 0
    ]
    .iter()
    .flat_map(|word| word.to_le_bytes())
    .collect()
}

/// O6 on the riscv64 `virt` machine with the JIT on (its default): an
/// online snapshot, a load, a guest reset in place, an offline snapshot,
/// and the guest answers after each.
#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the host's riscv64 EDK2 and QEMU's OpenSBI"
)]
fn the_riscv64_virt_machine_answers_after_a_snapshot_load_a_reset_and_an_offline_snapshot() {
    let Some(firmware) = firmware() else {
        eprintln!("skipping S1 riscv64 snapshots: no EDK2 RISCV_VIRT or OpenSBI fw_dynamic");
        return;
    };
    let mut run = Run::start("snapshots", &firmware, Disk::Vmstate);
    let prompt = run.wait(0, PROMPT);

    // An online snapshot at the prompt. The guest goes on to its front
    // page, and the load puts it back at the prompt, which answers again.
    run.ok(Ctrl::SnapshotSave {
        name: "prompt".into(),
    });
    assert_eq!(
        run.control.call(Ctrl::Status).unwrap(),
        Outcome::Ok {
            status: Some(RunState::Running)
        }
    );
    let front = run.answer(prompt);
    let loaded_at = Instant::now();
    run.ok(Ctrl::SnapshotLoad {
        name: "prompt".into(),
    });
    assert_eq!(
        run.control.call(Ctrl::Status).unwrap(),
        Outcome::Ok {
            status: Some(RunState::Running)
        }
    );
    let front = run.answer(front);
    eprintln!(
        "the front page answered {:.1} s after the load",
        loaded_at.elapsed().as_secs_f64()
    );

    // A guest reset in place: the hart, paused on the debug port, runs a
    // store to the test device in M-mode. OpenSBI and EDK2 boot again in
    // the same process, and the prompt answers again.
    run.debug(DebugRequest::Pause);
    let DebugResponse::Riscv64Registers { registers, .. } =
        run.debug(DebugRequest::ReadRegisters { vcpu: 0 })
    else {
        panic!("the registers of a riscv64 hart")
    };
    let program = 0x8400_0000u64;
    run.debug(DebugRequest::WriteMemory {
        space: AddressSpace::Physical,
        address: program,
        data: reset_program(),
    });
    // M-mode with MIE and MPRV clear: nothing comes between the hart and
    // the store.
    let mstatus = registers.csr["mstatus"] & !(1 << 3 | 1 << 17);
    run.debug(DebugRequest::SetRegisters {
        vcpu: 0,
        values: [
            ("privilege".to_string(), 3),
            ("mstatus".to_string(), mstatus),
            ("pc".to_string(), program),
        ]
        .into(),
    });
    run.debug(DebugRequest::Detach { resume: true });
    let banner = run.wait(front, "OpenSBI v");
    let prompt = run.wait(banner, PROMPT);
    run.answer(prompt);
    let dir = run.quit();

    // An offline snapshot of the stopped machine's disk, made and applied
    // as vmlab does it while the machine is down, and a start after it.
    let disk = dir.path().join("disk.qcow2");
    vmlab_disk::ops::snapshot_create(&disk, "offline").expect("an offline snapshot");
    vmlab_disk::ops::snapshot_apply(&disk, "offline").expect("the offline snapshot applied");
    let mut run = Run::start_in(dir, "snapshots", &firmware, true);
    let from = run.serial().len();
    let prompt = run.wait(from, PROMPT);
    // An offline snapshot holds no machine state: a load of it refuses and
    // leaves the machine running.
    let outcome = run
        .control
        .call(Ctrl::SnapshotLoad {
            name: "offline".into(),
        })
        .unwrap();
    assert!(
        format!("{outcome:?}").contains("carries no machine state"),
        "{outcome:?}"
    );
    run.answer(prompt);
    run.quit();
}

/// One template to agent ready (O5).
fn template_to_agent_ready(variable: &str, name: &str) {
    let Some(firmware) = firmware() else {
        eprintln!("skipping S1 riscv64 {name}: no EDK2 RISCV_VIRT or OpenSBI fw_dynamic");
        return;
    };
    let Some(template) = input(variable, "") else {
        eprintln!("skipping S1 riscv64 {name}: give {variable}");
        return;
    };
    let vcpus: u32 = std::env::var("VMLAB_HV_TEST_RISCV_VCPUS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let mut run = Run::start_with(name, &firmware, Disk::Overlay(&template), vcpus);
    let mut agent = run.agent_ready();
    let output = agent
        .exec(&["sh", "-c", "uname -m; nproc"], Duration::from_secs(120))
        .unwrap_or_else(|e| panic!("exec: {e}\n{}", run.diagnostics()));
    assert_eq!(output.exit_code, 0, "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("riscv64\n{vcpus}\n")
    );
    let serial = run.serial();
    assert!(
        !serial.contains("emergency mode"),
        "the guest went to emergency mode\n{}",
        run.diagnostics()
    );
    drop(agent);
    run.quit();
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the riscv64 firmware and the debian-13 template"
)]
fn debian_reaches_agent_ready_on_the_riscv64_virt_machine() {
    template_to_agent_ready("VMLAB_HV_TEST_RISCV_DEBIAN", "debian");
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the riscv64 firmware and the fedora-42 template"
)]
fn fedora_reaches_agent_ready_on_the_riscv64_virt_machine() {
    template_to_agent_ready("VMLAB_HV_TEST_RISCV_FEDORA", "fedora");
}

#[test]
#[cfg_attr(
    vmlab_ci_no_host_assets,
    ignore = "requires the riscv64 firmware and the ubuntu-24.04 template"
)]
fn ubuntu_reaches_agent_ready_on_the_riscv64_virt_machine() {
    template_to_agent_ready("VMLAB_HV_TEST_RISCV_UBUNTU", "ubuntu");
}
