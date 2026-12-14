//! The virtio-balloon of card #2293 under a real Linux guest on q35: the
//! guest's `virtio_balloon` driver inflates the balloon to the target of
//! the machine description, which lowers its `MemTotal`, and reports the
//! memory it frees, which the host takes back from the `vmlab-hv`
//! process. Skips with a reason without `/dev/kvm`, SeaBIOS, the template,
//! or a guest kernel without the driver.
//!
//! The waits have no wall-clock limit of their own: the process watchdog
//! of `ManagedChild` ends a run that hangs.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;
use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::machine::MachineDescription;
use vmlab_hv_tests::agent::{AgentClient, ExecOutput};
use vmlab_hv_tests::process::ManagedChild;

/// Guest RAM and the part of it the balloon leaves the guest.
const MEMORY_MIB: u64 = 2048;
const TARGET_MIB: u64 = 1536;
/// What the guest writes and frees to make the free page reports.
const FILL_MIB: u64 = 512;

struct BalloonVm {
    child: ManagedChild,
    dir: tempfile::TempDir,
    _control: Client,
}

impl Drop for BalloonVm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl BalloonVm {
    fn diagnostics(&self) -> String {
        let log = std::fs::read_to_string(self.dir.path().join("hv.log")).unwrap_or_default();
        let serial =
            std::fs::read_to_string(self.dir.path().join("serial.log")).unwrap_or_default();
        let tail: String = serial
            .chars()
            .skip(serial.len().saturating_sub(4000))
            .collect();
        format!("--- hv.log ---\n{log}\n--- serial tail ---\n{tail}")
    }

    fn agent(&self) -> AgentClient {
        AgentClient::connect(
            &self.dir.path().join("agent.sock"),
            Duration::from_secs(300),
        )
        .unwrap_or_else(|e| panic!("{e}\n{}", self.diagnostics()))
    }

    fn sh(&self, agent: &mut AgentClient, script: &str) -> String {
        let output: ExecOutput = agent
            .exec(&["sh", "-ec", script], Duration::from_secs(300))
            .unwrap_or_else(|e| panic!("`{script}`: {e}\n{}", self.diagnostics()));
        assert_eq!(
            output.exit_code,
            0,
            "`{script}`: stdout={} stderr={}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            self.diagnostics()
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// The resident anonymous and shared memory of the `vmlab-hv`
    /// process, in KiB: guest RAM is one or the other.
    fn host_rss_kib(&self) -> u64 {
        let status =
            std::fs::read_to_string(format!("/proc/{}/status", self.child.id())).unwrap();
        status
            .lines()
            .filter(|line| line.starts_with("RssAnon:") || line.starts_with("RssShmem:"))
            .filter_map(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
            .sum()
    }
}

fn template() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("VMLAB_HV_TEST_VM_DISK") {
        let path = PathBuf::from(path);
        assert!(path.is_file(), "VMLAB_HV_TEST_VM_DISK={path:?} is missing");
        return Some(path);
    }
    let root = PathBuf::from(std::env::var_os("HOME")?)
        .join(".local/share/vmlab/templates/x86_64/ubuntu-26.04");
    let mut versions: Vec<_> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join("disk.qcow2"))
        .filter(|path| path.is_file())
        .collect();
    versions.sort();
    versions.pop()
}

fn launch() -> Option<BalloonVm> {
    let firmware = Path::new("/usr/share/qemu/bios-256k.bin");
    if !Path::new("/dev/kvm").exists() || !firmware.is_file() {
        eprintln!("SKIP: the balloon guest requires /dev/kvm and SeaBIOS");
        return None;
    }
    let Some(template) = template() else {
        eprintln!("SKIP: no ubuntu-26.04 template; set VMLAB_HV_TEST_VM_DISK");
        return None;
    };
    let dir = tempfile::Builder::new()
        .prefix("hv-balloon-")
        .tempdir()
        .unwrap();
    let path = dir.path();
    let overlay = path.join("disk.qcow2");
    vmlab_disk::ops::create_linked_clone(&template, &overlay).unwrap();
    let description: MachineDescription = serde_json::from_value(json!({
        "name": "balloon-guest", "machine": "q35", "arch": "x86_64", "accel": "kvm",
        "vcpus": 2, "memory_mib": MEMORY_MIB,
        "boot": {"kind": "firmware", "firmware": "seabios", "code": firmware,
            "bootorder": ["/pci@i0cf8/scsi@2/disk@0,0"]},
        "console_pci": {"bus": 0, "device": 1, "function": 0},
        "disks": [{"id": "disk0", "path": overlay, "format": "qcow2",
            "read_only": false, "vmstate": true,
            "pci": {"bus": 0, "device": 2, "function": 0}}],
        "nics": [], "serial_log": path.join("serial.log"),
        "ports": [{"name": "vmlab.agent.0", "socket": path.join("agent.sock")}],
        "balloon": {"pci": {"bus": 0, "device": 5, "function": 0},
            "target_mib": TARGET_MIB}
    }))
    .unwrap();
    std::fs::write(
        path.join("machine.json"),
        serde_json::to_vec(&description).unwrap(),
    )
    .unwrap();
    let log = std::fs::File::create(path.join("hv.log")).unwrap();
    let mut child = ManagedChild::spawn(
        Command::new(vmlab_hv_tests::hv_binary())
            .arg("--machine")
            .arg(path.join("machine.json"))
            .arg("--control")
            .arg(path.join("control.sock"))
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log)),
    )
    .unwrap();
    let control = loop {
        if let Ok(control) = Client::connect(path.join("control.sock")) {
            break control;
        }
        if child.try_wait().unwrap().is_some() {
            panic!(
                "vmlab-hv exited: {}",
                std::fs::read_to_string(path.join("hv.log")).unwrap()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    Some(BalloonVm {
        child,
        dir,
        _control: control,
    })
}

fn mem_total_kib(vm: &BalloonVm, agent: &mut AgentClient) -> u64 {
    vm.sh(agent, "awk '/^MemTotal:/ { print $2 }' /proc/meminfo")
        .parse()
        .unwrap()
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and a Linux template")]
fn a_linux_guest_inflates_to_the_target_and_reports_free_memory() {
    let Some(vm) = launch() else { return };
    let mut agent = vm.agent();
    vm.sh(&mut agent, "modprobe virtio_balloon 2>/dev/null || true");
    if vm.sh(
        &mut agent,
        "test -d /sys/bus/virtio/drivers/virtio_balloon && echo yes || echo no",
    ) != "yes"
    {
        eprintln!("SKIP: the guest kernel has no virtio_balloon driver");
        return;
    }

    // Inflate: the driver takes the pages above the target out of the
    // guest, and without DEFLATE_ON_OOM each one leaves MemTotal.
    let want = TARGET_MIB * 1024;
    loop {
        let total = mem_total_kib(&vm, &mut agent);
        if total <= want {
            eprintln!("MemTotal {total} KiB, at most the target {want} KiB");
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    // Report: memory the guest touches and frees again goes back to the
    // host. The guest writes it through tmpfs, so it is resident on the
    // host, then frees it; free page reporting hands the free blocks back.
    let before = vm.host_rss_kib();
    vm.sh(
        &mut agent,
        &format!("dd if=/dev/zero of=/dev/shm/balloon-fill bs=1M count={FILL_MIB} 2>/dev/null"),
    );
    let filled = vm.host_rss_kib();
    assert!(
        filled >= before + FILL_MIB * 1024 / 2,
        "the fill did not reach the host: {before} KiB then {filled} KiB"
    );
    vm.sh(&mut agent, "rm /dev/shm/balloon-fill");
    loop {
        let now = vm.host_rss_kib();
        if now + FILL_MIB * 1024 / 2 <= filled {
            eprintln!("host RSS {before} KiB, {filled} KiB filled, {now} KiB after the report");
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
