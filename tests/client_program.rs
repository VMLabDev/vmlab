//! The client program of server mode (PRD §23) and its log. In WSL it starts
//! through a program of Windows, which ends with the terminal of the first
//! command. Then nobody reads what the client program writes.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(folder: &Path, words: &[&str]) -> Program {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let child = Command::new(env!("CARGO_BIN_EXE_vmlab"))
        .arg("__clientd")
        .args(words)
        .env("HOME", folder)
        .env("XDG_CONFIG_HOME", folder.join("config"))
        .env("XDG_STATE_HOME", folder.join("state"))
        .env("XDG_RUNTIME_DIR", folder)
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .spawn()
        .unwrap();
    Program(child)
}

fn wait_for(program: &mut Program, what: &str, mut is_there: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_there() {
        assert_eq!(
            program.0.try_wait().unwrap(),
            None,
            "it ended before {what}"
        );
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn server_doctor_still_contacts_the_server_for_a_broken_lab() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("vmlab.wcl"), "lab {").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vmlab"))
        .current_dir(folder.path())
        .args(["--server", "other", "doctor"])
        .env("XDG_CONFIG_HOME", folder.path())
        .env("XDG_RUNTIME_DIR", folder.path())
        .env("XDG_DATA_HOME", folder.path())
        .output()
        .unwrap();
    assert!(!result.status.success());
    let out = String::from_utf8_lossy(&result.stdout);
    let err = String::from_utf8_lossy(&result.stderr);
    assert_eq!(
        out.matches("missing: lab configuration").count(),
        1,
        "{out}"
    );
    assert!(err.contains("not paired"), "{err}");
}

#[test]
fn it_works_when_nobody_reads_its_log() {
    let folder = tempfile::tempdir().unwrap();
    let mut program = start(folder.path(), &[]);
    let socket = folder.path().join("vmlab/client.sock");
    wait_for(&mut program, "its socket", || socket.exists());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(program.0.try_wait().unwrap(), None);
}

#[test]
fn it_opens_its_log_itself_when_windows_starts_it() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("client.log");
    std::fs::write(&log, "before\n").unwrap();
    let environment = serde_json::json!({
        "HOME": folder.path(),
        "XDG_RUNTIME_DIR": folder.path(),
        "log": log,
    });
    let environment = hex::encode(environment.to_string());
    let mut program = start(folder.path(), &["--environment", &environment]);
    let mut text = String::new();
    wait_for(&mut program, "its first line", || {
        text = std::fs::read_to_string(&log).unwrap();
        text.contains("started")
    });
    assert!(text.starts_with("before\n"), "{text}");
}
