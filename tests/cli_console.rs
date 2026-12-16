//! Console selection through the actual CLI, with a fake daemon and viewers.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use vmlab::proto::server::{Handler, Server, Streamer};
use vmlab::proto::{CommandError, LabRequest};
use vmlab::status::LabStatus;

struct Daemon(LabStatus);

#[async_trait::async_trait]
impl Handler<LabRequest> for Daemon {
    async fn handle(&self, request: LabRequest, _: &Streamer) -> Result<Value, CommandError> {
        match request {
            LabRequest::Ping {} => Ok(json!(true)),
            LabRequest::Version {} => Ok(json!(vmlab::version::BUILD)),
            LabRequest::Status {} => Ok(json!(self.0)),
            LabRequest::Up { .. } => Ok(json!(null)),
            _ => Err(CommandError::unsupported("unexpected console test request")),
        }
    }
}

struct Fixture {
    root: tempfile::TempDir,
    runtime: PathBuf,
    _server: Server<LabRequest>,
}

impl Fixture {
    async fn new(hypervisor: &str, gui: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("vmlab.wcl"),
            format!(
                r#"import <vmlab.wcl>
lab "console-test" {{
  gui = {gui}
  vm "vm" {{ template = "scratch" arch = "x86_64" profile = "linux-generic" disk = 1GiB }}
}}
"#
            ),
        )
        .unwrap();
        let lab = vmlab::config::load_lab_root(root.path()).unwrap();
        let status: LabStatus = serde_json::from_value(json!({
            "lab": "console-test", "segments": [], "provisioned": true, "pulls": [],
            "config_digest": vmlab::config::digest(&lab),
            "machines": [{
                "name": "vm", "kind": "vm", "hypervisor": hypervisor,
                "state": "running", "ready": true, "ip": null, "nics": [],
                "cached": true, "agent_diverged": false, "template": "scratch",
                "label": {"state": "running", "text": "running", "severity": "success"}
            }]
        }))
        .unwrap();
        let runtime = vmlab::paths::runtime_dir_in(Some(&root.path().join("runtime")));
        let socket =
            vmlab::paths::lab_runtime_dir_in(&runtime, "console-test").join("control.sock");
        let server = Server::bind(&socket, Arc::new(Daemon(status)))
            .await
            .unwrap();
        Self {
            root,
            runtime,
            _server: server,
        }
    }

    fn machine_dir(&self) -> PathBuf {
        vmlab::paths::machine_runtime_dir_in(
            &self.runtime,
            "console-test",
            vmlab::paths::MachineKind::Vm,
            "vm",
        )
    }

    fn viewer(&self, name: &str) -> PathBuf {
        let path = self.root.path().join(name);
        std::fs::write(
            &path,
            r#"#!/bin/sh
set -eu
if [ "$1" = "--display" ]; then
    test "$(ps -o sid= -p "$$")" -eq "$$"
    for fd in 0 1 2; do
        test "/proc/$$/fd/$fd" -ef /dev/null
    done
fi
printf '%s\n' "$@" > "$0.args"
: > "$0.done"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn config(&self, fields: &str) {
        let dir = self.root.path().join("config/vmlab");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.wcl"),
            format!("import <vmlab-host.wcl>\nhost {{\n{fields}\n}}\n"),
        )
        .unwrap();
    }

    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_vmlab"));
        command
            .args(args)
            .current_dir(self.root.path())
            .env("XDG_RUNTIME_DIR", self.root.path().join("runtime"))
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("XDG_STATE_HOME", self.root.path().join("state"))
            .env("XDG_DATA_HOME", self.root.path().join("data"))
            .env_remove("VMLAB_INSTANCE")
            .kill_on_drop(true);
        command
    }

    async fn run(&self, args: &[&str]) -> Output {
        let output = tokio::time::timeout(Duration::from_secs(15), self.command(args).output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    async fn recorded(&self, binary: &Path) -> Vec<String> {
        // The detached viewer no longer keeps the CLI output pipe open.
        tokio::time::timeout(Duration::from_secs(5), async {
            while !binary.with_extension("done").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("viewer failed its session or stdio checks, or did not start");
        std::fs::read_to_string(binary.with_file_name(format!(
            "{}.args",
            binary.file_name().unwrap().to_str().unwrap()
        )))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
    }

    fn vnc_socket(&self) -> PathBuf {
        let dir = self.machine_dir();
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("vnc.sock")
    }
}

#[tokio::test]
async fn console_and_gui_launch_native_from_status_without_waiting_for_sockets() {
    for gui in [false, true] {
        let fixture = Fixture::new("vmlab", gui).await;
        let native = fixture.viewer("native viewer");
        fixture.config(&format!(
            "vmlab_hv_viewer = {}\nviewer_release_chord = \"ctrl_r+alt_r\"",
            json!(native)
        ));
        assert!(!fixture.machine_dir().join("display.sock").exists());
        assert!(!fixture.machine_dir().join("vnc.sock").exists());
        fixture
            .run(if gui {
                &["up"]
            } else {
                &["console", "console-test/vm"]
            })
            .await;
        assert_eq!(
            fixture.recorded(&native).await,
            [
                "--display".into(),
                fixture
                    .machine_dir()
                    .join("display.sock")
                    .display()
                    .to_string(),
                "--machine".into(),
                "vm".into(),
                "--release-chord".into(),
                "ctrl_r+alt_r".into(),
            ]
        );
        let output = fixture.run(&["status", "--json"]).await;
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["machines"][0]["hypervisor"], "vmlab");
    }
}

#[tokio::test]
async fn console_shares_clipboard_only_in_the_requested_direction() {
    for (flag, mode) in [
        ("--clipboard", "both"),
        ("--clipboard=host-to-guest", "host-to-guest"),
        ("--clipboard=guest-to-host", "guest-to-host"),
    ] {
        let fixture = Fixture::new("vmlab", false).await;
        let native = fixture.viewer("native");
        fixture.config(&format!("vmlab_hv_viewer = {}", json!(native)));
        fixture.run(&["console", flag, "console-test/vm"]).await;
        let args = fixture.recorded(&native).await;
        assert_eq!(args[2..4], ["--machine", "vm"]);
        assert_eq!(args[4], "--lab-socket");
        assert_eq!(args[6], format!("--clipboard={mode}"));
    }
}

#[tokio::test]
async fn qemu_keeps_vnc_and_missing_native_falls_back_with_one_notice() {
    for hypervisor in ["qemu", "vmlab"] {
        let fixture = Fixture::new(hypervisor, false).await;
        let native = fixture.viewer("native");
        let vnc = fixture.viewer("vnc");
        let native_path = if hypervisor == "qemu" {
            native.clone()
        } else {
            fixture.root.path().join("missing")
        };
        fixture.config(&format!(
            "vmlab_hv_viewer = {}\nviewer = {}",
            json!(native_path),
            json!(format!("{} {{}}", vnc.display()))
        ));
        let socket = fixture.vnc_socket();
        let _listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let output = fixture.run(&["console", "console-test/vm"]).await;
        assert_eq!(fixture.recorded(&vnc).await, [socket.display().to_string()]);
        assert!(!native.with_file_name("native.args").exists());
        let stderr = String::from_utf8(output.stderr).unwrap();
        if hypervisor == "vmlab" {
            assert_eq!(stderr.lines().count(), 1, "{stderr}");
            assert!(
                stderr.contains("install it from the vmlab-hv release bundle"),
                "{stderr}"
            );
            assert!(
                stderr.contains("host.vmlab_hv_viewer; using VNC"),
                "{stderr}"
            );
        } else {
            assert!(stderr.is_empty(), "{stderr}");
        }
    }
}

#[tokio::test]
async fn tcp_override_bridges_vnc_on_both_hypervisors() {
    for hypervisor in ["qemu", "vmlab"] {
        let fixture = Fixture::new(hypervisor, false).await;
        let native = fixture.viewer("native");
        fixture.config(&format!("vmlab_hv_viewer = {}", json!(native)));
        let listener = tokio::net::UnixListener::bind(fixture.vnc_socket()).unwrap();
        let echo = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // `vnc.sock` asks for nothing: security type None.
            let mut version = [0; 12];
            stream.write_all(b"RFB 003.008\n").await.unwrap();
            stream.read_exact(&mut version).await.unwrap();
            stream.write_all(&[1, 1]).await.unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), 1);
            stream.write_u32(0).await.unwrap();
            let mut bytes = [0; 4];
            stream.read_exact(&mut bytes).await.unwrap();
            stream.write_all(&bytes).await.unwrap();
        });
        let mut child = fixture
            .command(&["console", "--tcp", "console-test/vm"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let line = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let address = line.strip_prefix("VNC for console-test/vm on ").unwrap();
        let line = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let password = line.strip_prefix("password: ").unwrap();
        let mut tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        // The bridge asks the viewer for the password it printed.
        let mut version = [0; 12];
        tcp.read_exact(&mut version).await.unwrap();
        tcp.write_all(b"RFB 003.008\n").await.unwrap();
        let mut types = [0; 2];
        tcp.read_exact(&mut types).await.unwrap();
        assert_eq!(types, [1, 2], "VNC authentication is the one type offered");
        tcp.write_all(&[2]).await.unwrap();
        let mut challenge = [0; 16];
        tcp.read_exact(&mut challenge).await.unwrap();
        tcp.write_all(&vmlab::vnc_auth::response(password, &challenge))
            .await
            .unwrap();
        assert_eq!(tcp.read_u32().await.unwrap(), 0);
        tcp.write_all(b"test").await.unwrap();
        let mut reply = [0; 4];
        tokio::time::timeout(Duration::from_secs(5), tcp.read_exact(&mut reply))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&reply, b"test");
        echo.await.unwrap();
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id().unwrap() as i32),
            nix::sys::signal::Signal::SIGINT,
        )
        .unwrap();
        let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!native.with_file_name("native.args").exists());
    }
}

/// The address line is the signal a script waits for before it uses the
/// bridge, so an interrupt may follow it at once. The bridge must already
/// handle SIGINT then, and stop with success instead of dying of the signal.
#[tokio::test]
async fn an_interrupt_right_after_the_address_line_stops_the_bridge_cleanly() {
    let fixture = Fixture::new("vmlab", false).await;
    let _listener = tokio::net::UnixListener::bind(fixture.vnc_socket()).unwrap();
    for round in 0..40 {
        let mut child = fixture
            .command(&["console", "--tcp", "console-test/vm"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = nix::unistd::Pid::from_raw(child.id().unwrap() as i32);
        let mut stdout = child.stdout.take().unwrap();
        let mut seen = Vec::new();
        tokio::time::timeout(Duration::from_secs(15), async {
            while !seen.contains(&b'\n') {
                let mut byte = [0; 1];
                stdout.read_exact(&mut byte).await.unwrap();
                seen.push(byte[0]);
            }
        })
        .await
        .unwrap();
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGINT).unwrap();
        assert!(seen.starts_with(b"VNC for console-test/vm on "));
        let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.status.success(),
            "round {round}: {:?}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
