//! Phase-4 P1 template acceptance through control and the guest's agent socket.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::client::Client;
use vmlab_hv_proto::control::{Command as Control, Event, Outcome, ShutdownReason};
use vmlab_hv_tests::agent::{AgentClient, ExecOutput};
use vmlab_hv_tests::process::ManagedChild;

const DOS_BOOT_GUARD_COMMANDS: [&str; 4] = [
    "copy /Y C:\\FDAUTO.BAT C:\\HVAUTO.BAK",
    "echo @del C:\\HVPC.TXT>C:\\HVAUTO.TMP",
    "type C:\\FDAUTO.BAT>>C:\\HVAUTO.TMP",
    "copy /Y C:\\HVAUTO.TMP C:\\FDAUTO.BAT",
];
const DOS_RESTORE_STARTUP: &str = "copy /Y C:\\HVAUTO.BAK C:\\FDAUTO.BAT";

/// An edit to the next description built on this thread.
type DescriptionEdit = Box<dyn FnOnce(&mut serde_json::Value, &Path)>;

thread_local! {
    /// Phase-4c additions (floppy medium, UHCI tablet) for the next
    /// `Running::boot` on this thread, applied by `Guest::description`.
    static NEXT_DESCRIPTION: std::cell::RefCell<Option<DescriptionEdit>> =
        const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Guest {
    Temple,
    Dos,
    Windows7,
    Windows98,
    Server2008R2Core,
}

impl Guest {
    fn template(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Temple => ("x86_64", "templeos", "5.03.2", "VMLAB_HV_TEMPLATE_TEMPLEOS"),
            Self::Dos => (
                "x86",
                "freedos-1.3",
                "1.3.0",
                "VMLAB_HV_TEMPLATE_FREEDOS_1_3",
            ),
            Self::Windows7 => (
                "x86_64",
                "windows-7",
                "7600.0.1",
                "VMLAB_HV_TEMPLATE_WINDOWS_7",
            ),
            Self::Windows98 => (
                "x86",
                "windows-98-se",
                "4.10.2222.5",
                "VMLAB_HV_TEMPLATE_WINDOWS_98_SE",
            ),
            Self::Server2008R2Core => (
                "x86_64",
                "windows-server-2008-r2-core",
                "7601.0.0",
                "VMLAB_HV_TEMPLATE_WINDOWS_SERVER_2008_R2_CORE",
            ),
        }
    }

    /// Windows 98 SE runs on the captured Cirrus CL-GD5446 at 00:03.0.
    fn cirrus(self) -> bool {
        self == Self::Windows98
    }

    fn windows_nt(self) -> bool {
        matches!(self, Self::Windows7 | Self::Server2008R2Core)
    }

    fn timeout(self) -> Duration {
        Duration::from_secs(
            std::env::var("VMLAB_HV_PC_TIMEOUT")
                .map(|value| value.parse().expect("VMLAB_HV_PC_TIMEOUT must be seconds"))
                .unwrap_or(if self != Self::Dos { 600 } else { 180 }),
        )
    }

    fn description(self, directory: &Path, bios: &Path, vga: &Path) -> serde_json::Value {
        let (_, name, _, _) = self.template();
        let mut machine = serde_json::json!({
            "machine":"pc", "name":name, "arch":"x86_64", "accel":"kvm",
            "vcpus":if matches!(self,Self::Dos|Self::Windows98) {1} else {2},
            "memory_mib":match self {Self::Dos => 64, Self::Temple => 512, Self::Windows98=>128, _ => 4096},
            "boot":{"kind":"firmware", "firmware":"seabios", "code":bios},
            "disks":[{"id":"disk0", "bus":"ide", "channel":0, "unit":0,
                      "path":directory.join("disk.qcow2"), "format":"qcow2",
                      "read_only":false, "vmstate":true}],
            "display":{"device":"std-vga", "pci":{"bus":0,"device":2,"function":0}, "rom":vga},
            "ports":[{"name":"vmlab.agent.0", "socket":directory.join("agent.sock"),
                      "transport":if self.windows_nt() {"virtio"} else {"com1"}}],
            "nics":[], "serial_log":directory.join("serial.log"),
            "serial_log_port":if self.windows_nt() {"com1"} else {"com2"}
        });
        if self.windows_nt() {
            machine["display"]["pci"]["device"] = 4.into();
            machine["console_pci"] = serde_json::json!({"bus":0,"device":2,"function":0});
            machine["hyperv"] = serde_json::json!([
                "relaxed",
                "vapic",
                "spinlocks",
                "vpindex",
                "runtime",
                "time",
                "synic",
                "stimer",
                "frequencies",
                "reset",
                "tlbflush",
                "ipi"
            ]);
            if vmlab_hv_vmm::hyperv::host_apic_virtualization()
                && std::env::var_os("VMLAB_HV_TEST_NO_AVIC").is_none()
            {
                machine["hyperv"]
                    .as_array_mut()
                    .unwrap()
                    .push("avic".into());
            }
        }
        if matches!(self, Self::Dos | Self::Windows98) {
            machine["rtc_base"] = "localtime".into();
        }
        if self == Self::Windows98 {
            machine["cpu_model"] = "pentium3".into();
        }
        if self.cirrus() {
            machine["display"]["device"] = "cirrus-vga".into();
            machine["display"]["pci"]["device"] = 3.into();
        }
        if let Some(edit) = NEXT_DESCRIPTION.with(|next| next.borrow_mut().take()) {
            edit(&mut machine, directory);
        }
        machine
    }

    fn ready_command(self) -> Vec<&'static str> {
        match self {
            Self::Temple => vec!["\"pc-agent-ready\\n\";"],
            Self::Dos => vec!["echo", "pc-agent-ready"],
            Self::Windows98 => vec!["C:\\VMLAB\\VMLABAGT.EXE", "--help"],
            _ => vec!["cmd.exe", "/C", "echo pc-agent-ready"],
        }
    }

    fn ready_output_valid(self, output: &ExecOutput) -> bool {
        if self == Self::Windows98 {
            output.exit_code == 2
                && output.stdout.is_empty()
                && String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
                    == concat!(
                        "usage: vmlab-agent-legacy [--console] [--port COMn] [--log file]\n",
                        "       vmlab-agent-legacy --install\n"
                    )
        } else {
            output.exit_code == 0 && clean(&output.stdout) == "pc-agent-ready"
        }
    }

    fn verify_ready(self, agent: &mut AgentClient) {
        let arguments = self.ready_command();
        let output = agent
            .exec(&arguments, Duration::from_secs(60))
            .unwrap_or_else(|error| panic!("guest readiness exec {arguments:?}: {error}"));
        assert!(
            self.ready_output_valid(&output),
            "guest readiness exec {arguments:?}: {output:?}"
        );
    }
}

struct Running {
    process: ManagedChild,
    control: Client,
    directory: tempfile::TempDir,
    guest: Guest,
    resumed: Instant,
    /// The test's switch for a 4b NIC: DHCP, ARP and ICMP echo.
    switch: Option<vmlab_hv_tests::switch::MiniSwitch>,
}

impl Running {
    fn boot(guest: Guest) -> Option<Self> {
        Self::boot_with(guest, None, guest.cirrus())
    }

    fn boot_display(guest: Guest, cirrus: bool) -> Option<Self> {
        Self::boot_with(guest, None, cirrus)
    }

    /// Boot `guest` with its 4d display choice, and with a phase-4b NIC of
    /// `nic` model on the test switch.
    fn boot_with(guest: Guest, nic: Option<&str>, cirrus: bool) -> Option<Self> {
        let (arch, name, version, variable) = guest.template();
        if !Path::new("/dev/kvm").exists() {
            eprintln!("skipping pc {name}: /dev/kvm is unavailable");
            return None;
        }
        let template = if let Some(path) = std::env::var_os(variable) {
            let path = PathBuf::from(path);
            assert!(
                path.is_file(),
                "{variable} points at missing image {}",
                path.display()
            );
            path
        } else {
            let Some(home) = std::env::var_os("HOME") else {
                eprintln!("skipping pc {name}: HOME is unset; set {variable}");
                return None;
            };
            let path = PathBuf::from(home)
                .join(".local/share/vmlab/templates")
                .join(arch)
                .join(name)
                .join(version)
                .join("disk.qcow2");
            if !path.is_file() {
                eprintln!("skipping pc {name}: template {version} is missing; set {variable}");
                return None;
            }
            path
        };
        let bios = std::env::var_os("VMLAB_HV_SEABIOS")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/usr/share/qemu/bios-256k.bin".into());
        let vga = if cirrus {
            std::env::var_os("VMLAB_HV_CIRRUSBIOS")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/usr/share/qemu/vgabios-cirrus.bin".into())
        } else {
            std::env::var_os("VMLAB_HV_STDVGABIOS")
                .map(PathBuf::from)
                .unwrap_or_else(|| "/usr/share/qemu/vgabios-stdvga.bin".into())
        };
        for path in [&bios, &vga] {
            if !path.is_file() {
                eprintln!("skipping pc {name}: firmware {} is missing", path.display());
                return None;
            }
        }
        let mut directory = tempfile::Builder::new()
            .prefix("hv-pc-")
            .tempdir_in("/var/tmp")
            .expect("short disk-backed pc acceptance directory");
        if std::env::var_os("VMLAB_HV_ACCEPTANCE_KEEP").is_some() {
            directory.disable_cleanup(true);
        }
        eprintln!("pc {name} artifacts: {}", directory.path().display());
        vmlab_disk::ops::create_linked_clone(&template, &directory.path().join("disk.qcow2"))
            .unwrap();
        let mut description = guest.description(directory.path(), &bios, &vga);
        if !cirrus {
            description["display"]["device"] = "std-vga".into();
        }
        let switch = nic.map(|model| {
            let socket = directory.path().join("switch.sock");
            let switch = vmlab_hv_tests::switch::MiniSwitch::bind(&socket).unwrap();
            let mac = vmlab_hv_tests::TEST_MAC
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(":");
            // 00:03.0, as the captures place the legacy NIC.
            description["nics"] = serde_json::json!([{
                "model": model, "mac": mac,
                "pci": {"bus":0,"device":3,"function":0},
                "attachment": {"kind":"stream","socket":socket}
            }]);
            switch
        });
        let machine = directory.path().join("machine.json");
        std::fs::write(&machine, serde_json::to_vec_pretty(&description).unwrap()).unwrap();
        let binary = std::env::var_os("VMLAB_HV_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(vmlab_hv_tests::hv_binary);
        assert!(
            binary.is_file(),
            "build vmlab-hv first or set VMLAB_HV_BINARY: {}",
            binary.display()
        );
        let control_path = directory.path().join("control.sock");
        let error_log = std::fs::File::create(directory.path().join("stderr.log")).unwrap();
        let mut command = Command::new("systemd-run");
        command
            .args([
                "--user",
                "--scope",
                "-q",
                "-p",
                "MemoryMax=24G",
                "-p",
                "MemorySwapMax=0",
                "--",
            ])
            .arg(binary)
            .arg("--machine")
            .arg(machine)
            .arg("--control")
            .arg(&control_path)
            .arg("--paused")
            .env("TMPDIR", directory.path())
            .env("VMLAB_HV_DIAGNOSTICS", "1")
            .stdout(Stdio::null())
            .stderr(error_log);
        let mut process = if guest == Guest::Windows7 {
            // Windows setup, reboots and the PnP probe share the watchdog.
            ManagedChild::spawn_with_default_timeout(&mut command, 900)
        } else {
            ManagedChild::spawn(&mut command)
        }
        .expect("launch pc acceptance VM under its memory scope");
        let deadline = Instant::now() + Duration::from_secs(20);
        let control = loop {
            if let Ok(control) = Client::connect(&control_path) {
                break control;
            }
            assert!(
                process.try_wait().unwrap().is_none(),
                "pc {name} exited before control ready: {}",
                logs(directory.path())
            );
            assert!(
                Instant::now() < deadline,
                "pc {name} control timeout: {}",
                logs(directory.path())
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut running = Self {
            process,
            control,
            directory,
            guest,
            resumed: Instant::now(),
            switch,
        };
        assert!(
            running.directory.path().join("agent.sock").exists(),
            "agent socket must bind before ready"
        );
        running.call(Control::Resume);
        Some(running)
    }

    fn call(&mut self, command: Control) {
        let outcome = self.control.call(command).expect("pc control reply");
        assert!(
            matches!(outcome, Outcome::Ok { .. }),
            "pc control operation: {outcome:?}"
        );
    }

    fn ready(&mut self) -> AgentClient {
        let mut agent = AgentClient::connect(
            &self.directory.path().join("agent.sock"),
            self.guest.timeout(),
        )
        .unwrap_or_else(|error| panic!("{:?} agent readiness: {error}", self.guest));
        assert!(
            agent
                .info()
                .features
                .iter()
                .any(|feature| feature == "exec"),
            "agent must advertise exec"
        );
        let expected = match self.guest {
            Guest::Temple => "templeos",
            Guest::Dos => "dos",
            _ => "windows",
        };
        assert!(
            agent.info().os.to_ascii_lowercase().contains(expected),
            "wrong guest agent: {:?}",
            agent.info()
        );
        if self.guest.windows_nt() {
            let deadline = Instant::now() + self.guest.timeout();
            loop {
                let result = agent.exec(
                    &[
                        "cmd.exe",
                        "/C",
                        "reg query HKLM\\SYSTEM\\Setup /v SystemSetupInProgress & reg query HKLM\\SYSTEM\\Setup /v OOBEInProgress",
                    ],
                    Duration::from_secs(20),
                );
                if let Ok(output) = &result
                    && output.exit_code == 0
                    && windows_setup_finished(&output.stdout)
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "Windows setup did not settle: {result:?}"
                );
                assert!(
                    self.process.try_wait().unwrap().is_none(),
                    "VM exited during setup"
                );
                if result.is_err() {
                    let _ = agent.resync(Duration::from_secs(3));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            eprintln!(
                "{:?}: setup finished; rebooting before acceptance",
                self.guest
            );
            self.reboot(&mut agent);
        }
        self.guest.verify_ready(&mut agent);
        eprintln!(
            "{:?} resume-to-agent-exec: {:.3} s",
            self.guest,
            self.resumed.elapsed().as_secs_f64()
        );
        agent
    }

    fn refresh(&mut self, agent: &mut AgentClient) {
        let deadline = Instant::now() + self.guest.timeout();
        loop {
            let last = match agent.resync(Duration::from_secs(3)) {
                Ok(()) => break,
                Err(error) => error,
            };
            assert!(
                self.process.try_wait().unwrap().is_none(),
                "VM exited while re-handshaking: {last}"
            );
            assert!(
                Instant::now() < deadline,
                "same agent socket did not re-handshake: {last}"
            );
        }
        self.guest.verify_ready(agent);
    }

    fn reboot(&mut self, agent: &mut AgentClient) {
        let started = Instant::now();
        self.call(Control::Status);
        self.control.take_events();
        let pid = self.process.id();
        agent
            .shutdown("reboot", Duration::from_secs(20))
            .expect("guest acknowledged reboot");
        if self.guest == Guest::Windows7 {
            eprintln!(
                "Windows 7 acknowledged reboot after {:?}",
                started.elapsed()
            );
        }
        let deadline = Instant::now() + self.guest.timeout();
        loop {
            self.call(Control::Status);
            let events = self.control.take_events();
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, Event::Shutdown { .. })),
                "reset exited VM: {events:?}"
            );
            if events.contains(&Event::Reset) {
                break;
            }
            assert!(Instant::now() < deadline, "guest reboot did not emit reset");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(self.process.id(), pid);
        assert!(
            self.process.try_wait().unwrap().is_none(),
            "in-place reset must retain process"
        );
        let reset = Instant::now();
        if self.guest == Guest::Windows7 {
            eprintln!(
                "Windows 7 emitted reset after {:?} (VM uptime {:?})",
                started.elapsed(),
                self.resumed.elapsed()
            );
        }
        self.refresh(agent);
        if self.guest == Guest::Windows7 {
            eprintln!("Windows 7 agent ready {:?} after reset", reset.elapsed());
        }
    }

    fn reset(&mut self, agent: &mut AgentClient) {
        self.reboot(agent);
        if self.guest == Guest::Dos {
            let startup = shell(agent, self.guest, "type C:\\FDAUTO.BAT");
            assert!(clean(&startup.stdout).contains("HVPC.TXT"));
            let absent = shell(
                agent,
                self.guest,
                "if not exist C:\\HVPC.TXT echo pc-cookie-absent",
            );
            assert_eq!(clean(&absent.stdout), "pc-cookie-absent");
            shell(agent, self.guest, DOS_RESTORE_STARTUP);
        } else {
            if self.guest.windows_nt() {
                exec(agent, &["reg.exe", "query", "HKLM\\HARDWARE"]);
            }
            let probe = match self.guest {
                Guest::Temple => {
                    agent.exec(&["\"%d\\n\",hv_pc_live_cookie;"], Duration::from_secs(30))
                }
                _ => agent.exec(
                    &["reg.exe", "query", "HKLM\\HARDWARE\\HVPC", "/v", "Cookie"],
                    Duration::from_secs(30),
                ),
            }
            .expect("probe volatile boot state after reset");
            assert_ne!(
                probe.exit_code, 0,
                "reset left pre-reset boot state intact: {probe:?}"
            );
            if self.guest == Guest::Temple {
                assert!(
                    clean(&probe.stdout).contains("hv_pc_live_cookie"),
                    "reset probe failed for an unrelated reason: {probe:?}"
                );
            } else {
                assert_eq!(probe.exit_code, 1, "unexpected registry failure: {probe:?}");
                let diagnostic = format!("{}{}", clean(&probe.stdout), clean(&probe.stderr));
                assert!(
                    diagnostic.contains("unable to find"),
                    "unrelated registry error: {probe:?}"
                );
            }
        }
        self.call(Control::Status);
        eprintln!(
            "{:?}: reset retained process {}, control, and agent socket",
            self.guest,
            self.process.id()
        );
    }

    fn poweroff(&mut self, agent: &mut AgentClient) {
        self.call(Control::Status);
        self.control.take_events();
        agent
            .shutdown("powerdown", Duration::from_secs(20))
            .expect("guest acknowledged powerdown");
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut observed = false;
        while Instant::now() < deadline {
            match self
                .control
                .wait_event_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Some(Event::Shutdown {
                    reason: ShutdownReason::GuestShutdown,
                }) => {
                    observed = true;
                    break;
                }
                Some(Event::Reset) => panic!("powerdown unexpectedly rebooted guest"),
                Some(_) => {}
                None => break,
            }
        }
        assert!(observed, "guest powerdown did not emit guest_shutdown");
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                assert!(status.success(), "guest powerdown exited {status}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "VM did not exit after guest shutdown"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let directory = self.directory.path();
            let _ = std::panic::catch_unwind(|| {
                crate::display_acceptance::diagnostic_screenshot(
                    &directory.join("display.sock"),
                    &directory.join("failure.ppm"),
                )
            });
            let _ = self.control.call(Control::Quit);
            let _ = self.process.wait();
            eprintln!(
                "{:?} acceptance failure: {}",
                self.guest,
                logs(self.directory.path())
            );
        }
    }
}

fn logs(directory: &Path) -> String {
    let read = |name| {
        let bytes = std::fs::read(directory.join(name)).unwrap_or_default();
        String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(65_536)..]).into_owned()
    };
    format!(
        "stderr:\n{}\nserial:\n{}",
        read("stderr.log"),
        read("serial.log")
    )
}

fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace('\0', "")
        .trim()
        .to_string()
}

fn windows_setup_finished(output: &[u8]) -> bool {
    ["SystemSetupInProgress", "OOBEInProgress"]
        .iter()
        .all(|name| {
            String::from_utf8_lossy(output).lines().any(|line| {
                let fields: Vec<_> = line.split_ascii_whitespace().collect();
                fields.len() == 3
                    && fields[0] == *name
                    && fields[1] == "REG_DWORD"
                    && fields[2] == "0x0"
            })
        })
}

fn exec(agent: &mut AgentClient, arguments: &[&str]) -> ExecOutput {
    exec_with_timeout(agent, arguments, Duration::from_secs(60))
}

fn exec_with_timeout(agent: &mut AgentClient, arguments: &[&str], timeout: Duration) -> ExecOutput {
    let output = agent
        .exec(arguments, timeout)
        .unwrap_or_else(|error| panic!("guest exec {arguments:?}: {error}"));
    assert_eq!(output.exit_code, 0, "guest exec {arguments:?}: {output:?}");
    output
}

fn shell(agent: &mut AgentClient, guest: Guest, command: &str) -> ExecOutput {
    match guest {
        Guest::Temple => exec(agent, &[command]),
        Guest::Dos => {
            let arguments: Vec<_> = command.split_ascii_whitespace().collect();
            exec(agent, &arguments)
        }
        _ => exec(agent, &["cmd.exe", "/C", command]),
    }
}

fn snapshot(running: &mut Running, agent: &mut AgentClient) {
    let guest = running.guest;
    if guest == Guest::Dos {
        for command in DOS_BOOT_GUARD_COMMANDS {
            shell(agent, guest, command);
        }
    }
    let write_before = match guest {
        Guest::Temple => {
            "I64 hv_pc_live_cookie=0x12345678; FileWrite(\"~/HVPC.TXT\",\"before\",6);"
        }
        Guest::Dos => "echo before>C:\\HVPC.TXT",
        _ => {
            "reg add HKLM\\HARDWARE\\HVPC /v Cookie /t REG_SZ /d before /f && echo before>C:\\Windows\\Temp\\HVPC.TXT"
        }
    };
    let write_after = match guest {
        Guest::Temple => "hv_pc_live_cookie=0x87654321; FileWrite(\"~/HVPC.TXT\",\"after\",5);",
        Guest::Dos => "echo after>C:\\HVPC.TXT",
        _ => {
            "reg add HKLM\\HARDWARE\\HVPC /v Cookie /t REG_SZ /d after /f && echo after>C:\\Windows\\Temp\\HVPC.TXT"
        }
    };
    let read_marker = match guest {
        Guest::Temple => "{U8 *hv_p=FileRead(\"~/HVPC.TXT\"); \"%s\\n\",hv_p; Free(hv_p);}",
        Guest::Dos => "type C:\\HVPC.TXT",
        _ => "type C:\\Windows\\Temp\\HVPC.TXT",
    };
    shell(agent, guest, write_before);
    assert_eq!(clean(&shell(agent, guest, read_marker).stdout), "before");
    running.call(Control::Status);
    running.control.take_events();
    running.call(Control::SnapshotSave {
        name: "pc-p1".into(),
    });
    shell(agent, guest, write_after);
    assert_eq!(clean(&shell(agent, guest, read_marker).stdout), "after");
    let started = Instant::now();
    running.call(Control::SnapshotLoad {
        name: "pc-p1".into(),
    });
    running.refresh(agent);
    assert_eq!(
        clean(&shell(agent, guest, read_marker).stdout),
        "before",
        "disk state did not roll back"
    );
    match guest {
        Guest::Temple => {
            let cookie = shell(agent, guest, "\"%d\\n\",hv_pc_live_cookie;");
            assert_eq!(
                clean(&cookie.stdout),
                "305419896",
                "guest rebooted or RAM did not roll back"
            );
        }
        Guest::Windows7 | Guest::Windows98 | Guest::Server2008R2Core => {
            let cookie = shell(agent, guest, "reg query HKLM\\HARDWARE\\HVPC /v Cookie");
            assert!(
                clean(&cookie.stdout).contains("before"),
                "volatile boot cookie was not restored"
            );
        }
        Guest::Dos => {
            // FDAUTO deletes the marker on every boot. Its presence above
            // proves the restored DOS guest did not take a cold-boot path.
        }
    }
    running.call(Control::Status);
    let events = running.control.take_events();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Reset | Event::Shutdown { .. })),
        "snapshot load rebooted or stopped guest: {events:?}"
    );
    running.call(Control::SnapshotDelete {
        name: "pc-p1".into(),
    });
    eprintln!(
        "{guest:?}: snapshot rolled back disk and live boot state in {:?}",
        started.elapsed()
    );
}

fn exercise(guest: Guest) {
    let Some(mut running) = Running::boot(guest) else {
        return;
    };
    let mut agent = running.ready();
    if guest == Guest::Windows7 {
        // The first WMIC query can spend over a minute bringing up WMI on
        // Windows 7 under host load.
        let started = Instant::now();
        let report = exec_with_timeout(
            &mut agent,
            &[
                "cmd.exe",
                "/C",
                "wmic path Win32_PnPEntity get Name,PNPDeviceID /format:csv",
            ],
            Duration::from_secs(180),
        );
        eprintln!("Windows 7 WMIC device query took {:?}", started.elapsed());
        let report = clean(&report.stdout);
        assert!(
            report.contains("ACPI"),
            "Windows HAL did not enumerate ACPI devices: {report}"
        );
        assert!(
            !report.to_ascii_uppercase().contains("VEN_15AD"),
            "pc unexpectedly exposes VMware PCI devices: {report}"
        );
        eprintln!("Windows 7 HAL/ACPI enumeration:\n{report}");
    }
    if guest != Guest::Windows98 {
        snapshot(&mut running, &mut agent);
        running.reset(&mut agent);
    }
    running.poweroff(&mut agent);
}

/// Phase 4b: the guest's own driver brings the NIC up, takes a DHCP lease
/// from the test switch and pings it; the NIC keeps working across a
/// snapshot round trip.
fn network(guest: Guest, model: &str) {
    let Some(mut running) = Running::boot_with(guest, Some(model), guest.cirrus()) else {
        return;
    };
    let mut agent = running.ready();
    let gateway = vmlab_hv_tests::switch::SERVER_IP.to_string();
    let lease = vmlab_hv_tests::switch::LEASE_IP.to_string();
    let ping = |agent: &mut AgentClient| -> String {
        match guest {
            Guest::Dos => clean(&shell(agent, guest, "C:\\VMLAB\\PING.BAT").stdout),
            _ => clean(&shell(agent, guest, &format!("ping.exe -n 2 {gateway}")).stdout),
        }
    };
    let ok = |output: &str| match guest {
        Guest::Dos => output.contains("Replies received: 2"),
        _ => output.contains("Received = 2"),
    };
    if guest == Guest::Dos {
        // The template's automatic networking does not load the packet
        // driver (the capture loaded it by hand, E4).
        // A packet driver stays resident: the agent reports DOS's
        // termination type in AH (3 = TSR) above the exit code in AL.
        let load = agent
            .exec(
                &["C:\\NET\\FDNET\\PCNTPK.COM", "INT=0x60"],
                Duration::from_secs(60),
            )
            .expect("load the packet driver");
        assert_eq!(load.exit_code & 0xff, 0, "packet driver load: {load:?}");
        let driver = clean(&load.stdout);
        assert!(
            driver.contains("My Ethernet address is 52:54:00:12:34:56"),
            "{driver}"
        );
        for line in [
            "echo SET MTCPCFG=C:\\NET\\FDNET\\MTCP.CFG > C:\\VMLAB\\NET.BAT",
            "echo C:\\NET\\FDNET\\DHCP.EXE >> C:\\VMLAB\\NET.BAT",
        ] {
            shell(&mut agent, guest, line);
        }
        let dhcp = clean(&shell(&mut agent, guest, "C:\\VMLAB\\NET.BAT").stdout);
        assert!(dhcp.contains(&format!("IPADDR {lease}")), "{dhcp}");
        // mTCP's ping refuses a lease of an hour or less, so it pings from
        // a static configuration of the leased address, as the capture did.
        for line in [
            "echo PACKETINT 0x60 > C:\\VMLAB\\STATIC.CFG".to_string(),
            format!("echo IPADDR {lease} >> C:\\VMLAB\\STATIC.CFG"),
            "echo NETMASK 255.255.255.0 >> C:\\VMLAB\\STATIC.CFG".to_string(),
            format!("echo GATEWAY {gateway} >> C:\\VMLAB\\STATIC.CFG"),
            "echo SET MTCPCFG=C:\\VMLAB\\STATIC.CFG > C:\\VMLAB\\PING.BAT".to_string(),
            format!("echo C:\\NET\\MTCP\\PING.EXE -count 2 {gateway} >> C:\\VMLAB\\PING.BAT"),
        ] {
            shell(&mut agent, guest, &line);
        }
    } else {
        // Windows brings the adapter up and asks for a lease by itself.
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            let config = clean(&shell(&mut agent, guest, "ipconfig").stdout);
            if config.contains(&lease) {
                eprintln!("{guest:?} {model} ipconfig:\n{config}");
                break;
            }
            assert!(Instant::now() < deadline, "no DHCP lease: {config}");
            std::thread::sleep(Duration::from_secs(5));
        }
    }
    let stats = running.switch.as_ref().unwrap().stats();
    assert!(
        stats.dhcp_acked,
        "the DHCP exchange did not complete: {stats:?}"
    );
    let before = ping(&mut agent);
    assert!(ok(&before), "ping {gateway} before the snapshot: {before}");
    snapshot(&mut running, &mut agent);
    let after = ping(&mut agent);
    assert!(
        ok(&after),
        "ping {gateway} after the snapshot load: {after}"
    );
    eprintln!("{guest:?} {model}: DHCP {lease}, ping {gateway} before and after snapshot load");
    running.reset(&mut agent);
    running.poweroff(&mut agent);
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn windows_7_e1000_dhcp_ping_snapshot() {
    network(Guest::Windows7, "e1000");
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn freedos_pcnet_dhcp_ping_snapshot() {
    network(Guest::Dos, "pcnet");
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn templeos_agent_snapshot_reset() {
    exercise(Guest::Temple);
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn freedos_agent_snapshot_reset() {
    exercise(Guest::Dos);
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn windows_7_agent_snapshot_reset() {
    exercise(Guest::Windows7);
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn windows_server_2008_r2_core_agent_snapshot_reset() {
    exercise(Guest::Server2008R2Core);
}

#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn windows_98_a20_boot_cost_with_standard_vga() {
    let Some(mut running) = Running::boot_display(Guest::Windows98, false) else {
        return;
    };
    let _agent = running.ready();
    running.call(Control::Quit);
    assert!(running.process.wait().unwrap().success());
}

/// A screenshot from the native display socket, as packed RGB.
fn screenshot(directory: &Path, name: &str) -> (u32, u32, Vec<u8>) {
    let path = directory.join(name);
    crate::display_acceptance::diagnostic_screenshot(&directory.join("display.sock"), &path);
    let bytes = std::fs::read(&path).unwrap();
    let header: Vec<_> = bytes.splitn(4, |byte| *byte == b'\n').collect();
    let size: Vec<u32> = std::str::from_utf8(header[1])
        .unwrap()
        .split(' ')
        .map(|value| value.parse().unwrap())
        .collect();
    (size[0], size[1], header[3].to_vec())
}

/// 4d S1: Windows 98 SE reaches its desktop and agent under Cirrus, and the
/// display socket delivers the packed-pixel desktop rather than VGA text.
#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn windows_98_desktop_frame_under_cirrus() {
    let Some(mut running) = Running::boot(Guest::Windows98) else {
        return;
    };
    let _agent = running.ready();
    let directory = running.directory.path().to_path_buf();
    let deadline = Instant::now() + Duration::from_secs(120);
    // The logon or desktop screen at 640x480x8: Windows 98's teal desktop
    // (DAC 0, 32, 32) is the most common colour, beside the window colours.
    // The VMM's inactive-output placeholder has two colours.
    let (width, height, colours) = loop {
        let (width, height, pixels) = screenshot(&directory, "desktop.ppm");
        let mut counts = std::collections::BTreeMap::new();
        for pixel in pixels.as_chunks::<3>().0 {
            *counts.entry(*pixel).or_insert(0usize) += 1;
        }
        let dominant = counts
            .iter()
            .max_by_key(|(_, count)| **count)
            .map(|(pixel, _)| *pixel);
        if width == 640 && height == 480 && counts.len() >= 8 && dominant == Some([0, 130, 130]) {
            break (width, height, counts.len());
        }
        assert!(
            Instant::now() < deadline,
            "no Cirrus desktop frame: {width}x{height}, {} colours, dominant {dominant:?}; see {}",
            counts.len(),
            directory.join("desktop.ppm").display()
        );
        std::thread::sleep(Duration::from_secs(2));
    };
    eprintln!(
        "Windows 98 SE Cirrus desktop {width}x{height} with {colours} colours: {}",
        directory.join("desktop.ppm").display()
    );
    running.call(Control::Quit);
    assert!(running.process.wait().unwrap().success());
}

#[test]
fn pc_descriptions_use_explicit_ide_slots_and_the_gate_agent_transport() {
    for guest in [
        Guest::Temple,
        Guest::Dos,
        Guest::Windows7,
        Guest::Windows98,
        Guest::Server2008R2Core,
    ] {
        let description: vmlab_hv_proto::machine::MachineDescription =
            serde_json::from_value(guest.description(
                Path::new("/var/tmp/pc"),
                Path::new("/bios"),
                Path::new("/vga"),
            ))
            .unwrap();
        assert_eq!(description.machine, vmlab_hv_proto::machine::Machine::Pc);
        assert!(description.nics.is_empty());
        assert_eq!(
            description.disks[0].bus,
            vmlab_hv_proto::machine::DiskBus::Ide
        );
        assert_eq!(description.disks[0].channel, Some(0));
        assert_eq!(description.disks[0].unit, Some(0));
        assert_eq!(
            description.ports[0].transport.is_virtio(),
            guest.windows_nt()
        );
        assert_eq!(description.serial_log_port.is_com1(), guest.windows_nt());
        if guest.windows_nt() {
            assert_eq!(description.console_pci.unwrap().device, 2);
            assert_eq!(description.display.unwrap().pci.device, 4);
        } else if guest.cirrus() {
            let display = description.display.unwrap();
            assert_eq!(
                display.device,
                vmlab_hv_proto::machine::DisplayDevice::CirrusVga
            );
            assert_eq!(display.pci.device, 3, "the capture's 00:03.0");
        }
    }
}

#[test]
fn freedos_reboot_guard_patches_the_startup_file_that_installs_the_agent() {
    assert_eq!(
        DOS_BOOT_GUARD_COMMANDS[0],
        "copy /Y C:\\FDAUTO.BAT C:\\HVAUTO.BAK"
    );
    assert_eq!(
        DOS_BOOT_GUARD_COMMANDS[1],
        "echo @del C:\\HVPC.TXT>C:\\HVAUTO.TMP"
    );
    assert_eq!(
        DOS_BOOT_GUARD_COMMANDS[2],
        "type C:\\FDAUTO.BAT>>C:\\HVAUTO.TMP"
    );
    assert_eq!(
        DOS_BOOT_GUARD_COMMANDS[3],
        "copy /Y C:\\HVAUTO.TMP C:\\FDAUTO.BAT"
    );
    assert_eq!(DOS_RESTORE_STARTUP, "copy /Y C:\\HVAUTO.BAK C:\\FDAUTO.BAT");
    assert!(
        DOS_BOOT_GUARD_COMMANDS
            .iter()
            .all(|command| !command.contains("AUTOEXEC"))
    );
    assert_eq!(Guest::Dos.ready_command(), ["echo", "pc-agent-ready"]);
}

#[test]
fn windows_98_readiness_uses_the_installed_native_agent() {
    assert_eq!(
        Guest::Windows98.ready_command(),
        ["C:\\VMLAB\\VMLABAGT.EXE", "--help"]
    );
}

#[test]
fn windows_98_readiness_requires_native_usage_output_and_exit_status() {
    let expected = ExecOutput {
        exit_code: 2,
        stdout: Vec::new(),
        stderr: concat!(
            "usage: vmlab-agent-legacy [--console] [--port COMn] [--log file]\r\n",
            "       vmlab-agent-legacy --install\r\n"
        )
        .as_bytes()
        .to_vec(),
    };
    assert!(Guest::Windows98.ready_output_valid(&expected));
    let mut output = expected.clone();
    output.stderr = String::from_utf8(output.stderr)
        .unwrap()
        .replace("\r\n", "\n")
        .into_bytes();
    assert!(Guest::Windows98.ready_output_valid(&output));
    for exit_code in [0, 1, 3] {
        let mut output = expected.clone();
        output.exit_code = exit_code;
        assert!(!Guest::Windows98.ready_output_valid(&output));
    }
    for stderr in [
        b"".as_slice(),
        b"pc-agent-ready",
        b"usage: unknown command\r\n",
    ] {
        let mut output = expected.clone();
        output.stderr = stderr.to_vec();
        assert!(!Guest::Windows98.ready_output_valid(&output));
    }
    let mut output = expected.clone();
    output.stdout = b"pc-agent-ready".to_vec();
    assert!(!Guest::Windows98.ready_output_valid(&output));
    let mut output = expected;
    output.stderr.extend_from_slice(b"unexpected\r\n");
    assert!(!Guest::Windows98.ready_output_valid(&output));
}

#[test]
fn readiness_keeps_the_successful_echo_contract_for_other_guests() {
    for guest in [
        Guest::Temple,
        Guest::Dos,
        Guest::Windows7,
        Guest::Server2008R2Core,
    ] {
        let mut output = ExecOutput {
            exit_code: 0,
            stdout: b"pc-agent-ready\r\n".to_vec(),
            stderr: Vec::new(),
        };
        assert!(guest.ready_output_valid(&output));
        output.exit_code = 2;
        assert!(!guest.ready_output_valid(&output));
        output.exit_code = 0;
        output.stdout.clear();
        assert!(!guest.ready_output_valid(&output));
    }
}

#[test]
fn server_2008_r2_core_uses_the_installed_template_and_windows_nt_machine() {
    let guest = Guest::Server2008R2Core;
    assert_eq!(
        guest.template(),
        (
            "x86_64",
            "windows-server-2008-r2-core",
            "7601.0.0",
            "VMLAB_HV_TEMPLATE_WINDOWS_SERVER_2008_R2_CORE"
        )
    );
    assert!(guest.windows_nt());
    assert_eq!(
        guest.ready_command(),
        ["cmd.exe", "/C", "echo pc-agent-ready"]
    );
    let description = |guest: Guest| {
        guest.description(
            Path::new("/var/tmp/pc"),
            Path::new("/bios"),
            Path::new("/vga"),
        )
    };
    let mut server = description(guest);
    assert_eq!(server["name"], "windows-server-2008-r2-core");
    server["name"] = "windows-7".into();
    assert_eq!(server, description(Guest::Windows7));
}

#[test]
fn windows_setup_requires_both_completed_dword_values() {
    assert!(windows_setup_finished(
        b"SystemSetupInProgress REG_DWORD 0x0\r\nOOBEInProgress REG_DWORD 0x0\r\n"
    ));
    assert!(!windows_setup_finished(
        b"SystemSetupInProgress REG_DWORD 0x0\r\nOOBEInProgress REG_DWORD 0x1\r\n"
    ));
    assert!(!windows_setup_finished(
        b"SystemSetupInProgress REG_DWORD 0x0\r\n"
    ));
    assert!(!windows_setup_finished(
        b"ERROR: The system was unable to find the specified registry key or value."
    ));
}

/// A FAT12 1.44 MB floppy with one file, `HVFLOPPY.TXT`, holding `text`:
/// boot sector with BPB, two 9-sector FATs, a 14-sector root directory,
/// and the file in cluster 2 (sector 33).
fn fat12_floppy(path: &Path, text: &[u8]) {
    let mut image = vec![0u8; 2880 * 512];
    let boot = &mut image[..512];
    boot[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
    boot[3..11].copy_from_slice(b"VMLABHV ");
    boot[11..13].copy_from_slice(&512u16.to_le_bytes());
    boot[13] = 1;
    boot[14..16].copy_from_slice(&1u16.to_le_bytes());
    boot[16] = 2;
    boot[17..19].copy_from_slice(&224u16.to_le_bytes());
    boot[19..21].copy_from_slice(&2880u16.to_le_bytes());
    boot[21] = 0xf0;
    boot[22..24].copy_from_slice(&9u16.to_le_bytes());
    boot[24..26].copy_from_slice(&18u16.to_le_bytes());
    boot[26..28].copy_from_slice(&2u16.to_le_bytes());
    boot[38] = 0x29;
    boot[39..43].copy_from_slice(&0x4c43_0004u32.to_le_bytes());
    boot[43..54].copy_from_slice(b"HVFLOPPY   ");
    boot[54..62].copy_from_slice(b"FAT12   ");
    boot[510..512].copy_from_slice(&[0x55, 0xaa]);
    for fat in [1, 10] {
        image[fat * 512..fat * 512 + 6].copy_from_slice(&[0xf0, 0xff, 0xff, 0xff, 0x0f, 0x00]);
    }
    let entry = &mut image[19 * 512..19 * 512 + 32];
    entry[..11].copy_from_slice(b"HVFLOPPYTXT");
    entry[11] = 0x20;
    entry[24..26].copy_from_slice(&0x5b65u16.to_le_bytes());
    entry[26..28].copy_from_slice(&2u16.to_le_bytes());
    entry[28..32].copy_from_slice(&(text.len() as u32).to_le_bytes());
    image[33 * 512..33 * 512 + text.len()].copy_from_slice(text);
    std::fs::write(path, image).unwrap();
}

/// Phase 4c: boot with a floppy medium and the PIIX3 UHCI tablet, as
/// vmlab's legacy profiles attach them.
fn boot_with_floppy_and_tablet(guest: Guest, floppy: bool) -> Option<Running> {
    NEXT_DESCRIPTION.with(|next| {
        *next.borrow_mut() = Some(Box::new(move |machine, directory| {
            machine["tablet"] = serde_json::json!({"bus":0,"device":1,"function":2});
            if floppy {
                let path = directory.join("floppy.img");
                fat12_floppy(&path, b"vmlab floppy 4c\r\n");
                machine["floppy"] = path.to_str().unwrap().into();
            }
        }));
    });
    let running = Running::boot(guest);
    NEXT_DESCRIPTION.with(|next| next.borrow_mut().take());
    running
}

fn dos_reads_floppy(agent: &mut AgentClient, when: &str) {
    let text = clean(&shell(agent, Guest::Dos, "type A:\\HVFLOPPY.TXT").stdout);
    assert!(
        text.contains("vmlab floppy 4c"),
        "FreeDOS did not read the floppy {when}: {text:?}"
    );
}

/// FreeDOS reads and writes a FAT12 floppy through the 82078 and ISA DMA,
/// and the drive keeps working across a snapshot load and a reset.
#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn freedos_floppy_read_write_snapshot_reset() {
    let Some(mut running) = boot_with_floppy_and_tablet(Guest::Dos, true) else {
        return;
    };
    let mut agent = running.ready();
    dos_reads_floppy(&mut agent, "after boot");
    shell(
        &mut agent,
        Guest::Dos,
        "echo written-by-dos>A:\\HVWRITE.TXT",
    );
    assert_eq!(
        clean(&shell(&mut agent, Guest::Dos, "type A:\\HVWRITE.TXT").stdout),
        "written-by-dos"
    );
    let listing = clean(&shell(&mut agent, Guest::Dos, "dir A:").stdout);
    assert!(
        listing.contains("HVFLOPPY") && listing.contains("HVWRITE"),
        "{listing}"
    );
    eprintln!("FreeDOS A: listing:\n{listing}");
    snapshot(&mut running, &mut agent);
    dos_reads_floppy(&mut agent, "after the snapshot load");
    running.reset(&mut agent);
    dos_reads_floppy(&mut agent, "after reset");
    running.poweroff(&mut agent);
    let image = std::fs::read(running.directory.path().join("floppy.img")).unwrap();
    assert!(
        image
            .windows(b"written-by-dos".len())
            .any(|window| window == b"written-by-dos"),
        "the guest's floppy write did not reach the image"
    );
    eprintln!("FreeDOS floppy: read, write, snapshot load and reset passed");
}

/// Sum of per-channel differences between two frames inside a box.
fn region_change(
    before: &crate::display_acceptance::Image,
    after: &crate::display_acceptance::Image,
    x: u32,
    y: u32,
) -> u64 {
    let mut total = 0;
    for row in y..(y + 20).min(before.height) {
        for column in x..(x + 12).min(before.width) {
            let offset = ((row * before.width + column) * 4) as usize;
            for channel in 0..3 {
                total += u64::from(
                    before.pixels[offset + channel].abs_diff(after.pixels[offset + channel]),
                );
            }
        }
    }
    total
}

/// Windows 7's inbox USB stack enumerates the PIIX3 UHCI and the tablet,
/// and the HID driver moves the cursor where the tablet reports.
#[test]
#[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
fn windows_7_uhci_tablet_moves_the_cursor() {
    use vmlab_hv_display::{Capabilities, Client, Message};
    let Some(mut running) = boot_with_floppy_and_tablet(Guest::Windows7, false) else {
        return;
    };
    let mut agent = running.ready();
    let deadline = Instant::now() + Duration::from_secs(180);
    let report = loop {
        let report = clean(
            &shell(
                &mut agent,
                Guest::Windows7,
                "wmic path Win32_PnPEntity get Name,PNPDeviceID,Status /format:csv",
            )
            .stdout,
        )
        // wmic's CSV output escapes `&` as an XML entity.
        .replace("&amp;", "&");
        let upper = report.to_ascii_uppercase();
        if upper.contains("PCI\\VEN_8086&DEV_7020")
            && upper.contains("USB\\VID_0627&PID_0001")
            && upper.contains("HID-COMPLIANT MOUSE")
        {
            break report;
        }
        assert!(
            Instant::now() < deadline,
            "Windows 7 did not enumerate the UHCI tablet: {report}"
        );
        std::thread::sleep(Duration::from_secs(5));
    };
    for line in report.lines().filter(|line| {
        let upper = line.to_ascii_uppercase();
        upper.contains("DEV_7020") || upper.contains("VID_0627") || upper.contains("HID")
    }) {
        eprintln!("Windows 7 USB: {line}");
        assert!(
            line.trim_end().ends_with(",OK"),
            "device not working: {line}"
        );
    }
    let display = running.directory.path().join("display.sock");
    let input = Client::connect(&display, Capabilities(Capabilities::INPUT)).unwrap();
    let frame = crate::display_acceptance::screenshot(&display);
    let (width, height) = (frame.width, frame.height);
    let at = |x: u32, y: u32| Message::PointerAbs {
        x,
        y,
        width,
        height,
    };
    let (a, b) = ((width / 4, height / 4), (width * 3 / 4, height * 3 / 4));
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        input.send(&at(a.0, a.1)).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let first = crate::display_acceptance::screenshot(&display);
        input.send(&at(b.0, b.1)).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let second = crate::display_acceptance::screenshot(&display);
        let left = region_change(&first, &second, a.0, a.1);
        let arrived = region_change(&first, &second, b.0, b.1);
        eprintln!("cursor move {a:?} -> {b:?}: left {left}, arrived {arrived}");
        if left > 1000 && arrived > 1000 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the guest cursor did not follow the UHCI tablet"
        );
    }
    eprintln!("Windows 7: UHCI tablet enumerated and moved the cursor");
    snapshot(&mut running, &mut agent);
    running.poweroff(&mut agent);
}
