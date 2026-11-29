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
use vmlab_hv_proto::control::{Command as Ctrl, Outcome};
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
    _dir: tempfile::TempDir,
}

impl Run {
    fn start(name: &str, firmware: &Firmware, disk: Option<&Path>) -> Self {
        Self::start_with(name, firmware, disk, 1)
    }

    fn start_with(name: &str, firmware: &Firmware, disk: Option<&Path>, vcpus: u32) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("hv-s1-riscv64-{name}-"))
            .tempdir()
            .unwrap();
        let vars = dir.path().join("vars.fd");
        std::fs::copy(&firmware.vars, &vars).unwrap();
        let mut disks = Vec::new();
        if let Some(disk) = disk {
            let overlay = dir.path().join("disk.qcow2");
            let size = vmlab_disk::ops::info(disk)
                .expect("the template")
                .virtual_size;
            vmlab_disk::ops::create_qcow2(&overlay, size, Some(disk), Some("qcow2"))
                .expect("an overlay on the template");
            disks.push(serde_json::json!({
                "id": "disk0", "path": overlay, "format": "qcow2", "read_only": false,
            }));
        }
        let serial_log = dir.path().join("serial.log");
        let console = dir.path().join("console.sock");
        let agent = dir.path().join("agent.sock");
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
            _dir: dir,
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

    /// Stop the machine through the control socket.
    fn quit(mut self) {
        let outcome = self.control.call(Ctrl::Quit).expect("quit");
        assert!(matches!(outcome, Outcome::Ok { .. }), "{outcome:?}");
        let status = loop {
            if let Some(status) = self.child.0.try_wait().unwrap() {
                break status;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "quit must exit 0: {status}");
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
    let mut run = Run::start("firmware", &firmware, None);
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
    let mut run = Run::start("debian", &firmware, Some(&template));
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
    let mut run = Run::start_with(name, &firmware, Some(&template), vcpus);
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
