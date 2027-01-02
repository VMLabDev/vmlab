//! What `vmlab.exe` hands over (F1 and F4 of `docs/plans/windows-install/DESIGN.md`),
//! with a made-up `wslpath`, so that it needs no WSL.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use assert_cmd::Command;
use predicates::str::contains;

/// Knows `C:\` only, which is this folder.
fn vmlab(drive: &Path, handed: &str) -> Command {
    let tools = drive.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$2\" in 'C:\\'*) ;; *) exit 1 ;; esac\n\
         printf '%s/%s\\n' '{}' \"$(printf %s \"$2\" | cut -c4- | tr '\\\\' /)\"\n",
        drive.display()
    );
    let wslpath = tools.join("wslpath");
    std::fs::write(&wslpath, script).unwrap();
    std::fs::set_permissions(&wslpath, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let mut vmlab = Command::new(env!("CARGO_BIN_EXE_vmlab"));
    vmlab
        .current_dir("/")
        .env("PATH", format!("{}:{path}", tools.display()))
        .env("HOME", drive)
        .env("VMLAB_WINDOWS", handed)
        .timeout(std::time::Duration::from_secs(30));
    vmlab
}

/// vmlab hands a command over as long as it has the variable. So when one runs, the
/// variable is gone, and nothing that the command starts gets it.
#[test]
fn f1_a_command_runs_in_the_folder_without_the_variable() {
    let drive = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(drive.path().join("my labs/out")).unwrap();
    for (word, file) in [
        (r"out\a.jrhi", "my labs/out/a.jrhi"),
        (r"C:\my labs\b.jrhi", "my labs/b.jrhi"),
        (r"\c.jrhi", "c.jrhi"),
    ] {
        vmlab(drive.path(), r"1:C:\my labs")
            .args(["jrhi", word])
            .assert()
            .success();
        assert!(drive.path().join(file).is_file(), "{word}");
    }
}

#[test]
fn f2_nothing_runs_in_a_folder_that_wsl_does_not_reach() {
    let drive = tempfile::tempdir().unwrap();
    for (folder, why) in [
        (r"\\server\share\labs", "It is on the network"),
        (r"\\wsl.localhost\Other\home", "another distribution of WSL"),
        (r"E:\labs", "WSL does not reach this drive"),
        (r"C:\is\not\there", "WSL does not reach this drive"),
    ] {
        vmlab(drive.path(), &format!("1:{folder}"))
            .args(["jrhi", "a.jrhi"])
            .assert()
            .code(2)
            .stderr(contains(why))
            .stderr(contains(folder));
    }
    let file = vmlab(drive.path(), r"1:C:\")
        .args(["jrhi", r"\\server\share\a.jrhi"])
        .assert();
    file.code(2).stderr(contains("vmlab cannot use the path"));
}

#[test]
fn u2_a_newer_command_is_told_to_update_vmlab() {
    let drive = tempfile::tempdir().unwrap();
    for handed in [r"2:C:\", "", "C:"] {
        vmlab(drive.path(), handed)
            .args(["jrhi", "a.jrhi"])
            .assert()
            .code(2)
            .stderr(contains("Update vmlab"));
    }
}

/// A program that vmlab starts through Windows can get what the first command of the
/// distribution was given, also an empty one.
#[test]
fn h1_the_programs_of_vmlab_itself_do_not_read_the_variable() {
    let drive = tempfile::tempdir().unwrap();
    for handed in [r"1:E:\labs", ""] {
        vmlab(drive.path(), handed)
            .args(["__wsl-hold", "2f6e6f7468696e67"])
            .assert()
            .code(1)
            .stderr(contains("No such file or directory"));
    }
}
