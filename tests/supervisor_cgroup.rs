//! The CLI's auto-started daemons survive teardown of the unit running up.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use vmlab::proto::{LabRequest, client::LabClient};

const VMLAB: &str = env!("CARGO_BIN_EXE_vmlab");

struct Starter {
    unit: String,
    runtime: PathBuf,
    state: PathBuf,
    config: PathBuf,
    data: PathBuf,
}

impl Starter {
    fn systemctl(&self) -> Command {
        let mut cmd = Command::new("systemctl");
        cmd.arg("--user").env("XDG_RUNTIME_DIR", &self.runtime);
        cmd
    }

    fn vmlab(&self) -> Command {
        let mut cmd = Command::new(VMLAB);
        cmd.env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.data);
        cmd
    }
}

impl Drop for Starter {
    fn drop(&mut self) {
        let _ = self.systemctl().args(["stop", &self.unit]).output();
        let _ = self.vmlab().args(["daemon", "stop"]).output();
    }
}

fn checked(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).unwrap()
}

/// The runtime folder of the systemd of this account, when it runs.
fn user_manager() -> Option<PathBuf> {
    let runtime = PathBuf::from(format!("/run/user/{}", nix::unistd::Uid::effective()));
    let manager = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .env("XDG_RUNTIME_DIR", &runtime)
        .output();
    manager
        .is_ok_and(|output| output.status.success())
        .then_some(runtime)
}

/// Folders below `root` for a supervisor of its own. With the `manager` it can
/// start in a scope.
fn starter(root: &Path, manager: Option<&Path>) -> Starter {
    let starter = Starter {
        unit: format!(
            "vmlab-test-{}.service",
            root.file_name().unwrap().to_string_lossy()
        ),
        runtime: root.join("run"),
        state: root.join("state"),
        config: root.join("config"),
        data: root.join("data"),
    };
    std::fs::create_dir(&starter.runtime).unwrap();
    // Isolate vmlab's sockets while retaining access to the real user manager.
    for entry in manager.iter().flat_map(|_| ["systemd", "bus"]) {
        symlink(manager.unwrap().join(entry), starter.runtime.join(entry)).unwrap();
    }
    starter
}

/// The supervisors that run with this runtime folder, also those that
/// `systemd-run` has still to start.
fn supervisors(runtime: &Path) -> Vec<String> {
    let variable = format!("XDG_RUNTIME_DIR={}", runtime.display());
    let has = |folder: &Path, file: &str, word: &str| {
        std::fs::read(folder.join(file)).is_ok_and(|text| {
            text.split(|byte| *byte == 0)
                .any(|it| it == word.as_bytes())
        })
    };
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| has(path, "cmdline", "__supervisord") && has(path, "environ", &variable))
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect()
}

/// A4 and A8 of docs/plans/machine-install/DESIGN.md.
fn twenty_first_commands(manager: Option<&Path>) {
    let dir = tempfile::tempdir().unwrap();
    let starter = starter(dir.path(), manager);
    let commands: Vec<_> = (0..20)
        .map(|_| {
            starter
                .vmlab()
                // The systemd of the account answers there too.
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .args(["daemon", "start"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for command in commands {
        checked(command.wait_with_output().unwrap());
    }
    // The commands have ended because one supervisor answers. Those that lost
    // can still be on their way to its lock, and end there.
    let lock = vmlab::paths::runtime_dir_in(Some(&starter.runtime)).join("vmlabd.sock.lock");
    let winner = std::fs::read_to_string(lock).unwrap();
    let last = Instant::now() + Duration::from_secs(60);
    loop {
        let left = supervisors(&starter.runtime);
        assert!(left.contains(&winner), "{winner} has ended: {left:?}");
        if left.len() == 1 {
            break;
        }
        assert!(Instant::now() < last, "more than {winner}: {left:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = checked(starter.vmlab().args(["daemon", "status"]).output().unwrap());
    assert!(status.contains("started by a command"), "{status}");
}

#[test]
fn twenty_first_commands_give_one_supervisor() {
    match user_manager() {
        Some(manager) => twenty_first_commands(Some(&manager)),
        None => eprintln!("skipping the race in scopes: systemd user manager unavailable"),
    }
}

#[test]
fn twenty_first_commands_give_one_supervisor_without_systemd() {
    twenty_first_commands(None);
}

#[test]
fn lab_survives_stopping_the_unit_that_ran_up() {
    let Some(manager) = user_manager() else {
        eprintln!("skipping cgroup survival test: systemd user manager unavailable");
        return;
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let starter = starter(root, Some(&manager));
    std::fs::write(
        root.join("vmlab.wcl"),
        "import <vmlab.wcl>\nlab \"cgroup-test\" {}\n",
    )
    .unwrap();

    let mut run = Command::new("systemd-run");
    run.args([
        "--user",
        "--quiet",
        "--remain-after-exit",
        "--property=Type=oneshot",
    ])
    .arg(format!("--unit={}", starter.unit))
    .arg(format!("--working-directory={}", root.display()))
    .env("XDG_RUNTIME_DIR", &starter.runtime);
    for (var, path) in [
        ("XDG_RUNTIME_DIR", &starter.runtime),
        ("XDG_STATE_HOME", &starter.state),
        ("XDG_CONFIG_HOME", &starter.config),
        ("XDG_DATA_HOME", &starter.data),
    ] {
        run.arg(format!("--setenv={var}={}", path.display()));
    }
    checked(
        run.args(["--", VMLAB, "--instance", "", "up"])
            .output()
            .unwrap(),
    );

    let status = || checked(starter.vmlab().args(["daemon", "status"]).output().unwrap());
    let before = status();
    let lab = before
        .lines()
        .find(|line| line.contains("cgroup-test [running]"))
        .unwrap_or_else(|| panic!("missing running lab in {before}"));
    checked(
        starter
            .systemctl()
            .args(["stop", &starter.unit])
            .output()
            .unwrap(),
    );
    let after = status();
    assert!(after.lines().any(|line| line == lab), "{after}");
    let runtime = vmlab::paths::runtime_dir_in(Some(&starter.runtime));
    let lab_dir = vmlab::paths::lab_runtime_dir_in(&runtime, "cgroup-test");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let client = LabClient::connect(&lab_dir.join("control.sock"))
            .await
            .unwrap();
        client.send(LabRequest::Ping {}).await.unwrap();
    });
}

/// Run with a /tmp of its own and a runtime folder of the account that has only
/// its systemd. So real supervisors run there, and no other one is seen.
const BELOW_TMP: &str = r#"
set -eu
session=/run/user/$(id -u)
mkdir -p "$ROOT/session" "$ROOT/tmp"
if [ "$MANAGER" = yes ]; then
    mkdir "$ROOT/session/systemd"
    touch "$ROOT/session/bus"
    mount --rbind "$session/systemd" "$ROOT/session/systemd"
    mount --bind "$session/bus" "$ROOT/session/bus"
fi
mount --rbind "$ROOT/session" "$session"
mount --bind "$ROOT/tmp" /tmp
unset XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS

supervisors() {
    for folder in $(grep -lzx __supervisord /proc/[0-9]*/cmdline 2>/dev/null); do
        folder=${folder%/cmdline}
        if grep -qzxF "XDG_STATE_HOME=$XDG_STATE_HOME" "$folder/environ" 2>/dev/null; then
            echo "${folder#/proc/}"
        fi
    done
}
finish() {
    "$VMLAB" daemon stop || true
    for pid in $(supervisors); do kill "$pid" || true; done
}
trap finish EXIT

# The lock of a lab daemon that runs there.
below=/tmp/vmlab-$(id -u)
mkdir -m 700 -p "$below/labs/other"
exec 9>"$below/labs/other/control.sock.lock"
flock -n 9
"$VMLAB" --instance "" up 9>&-
"$VMLAB" daemon status 9>&-

# Only the daemon of the lab is left, as after a SIGTERM of the supervisor.
exec 9>&-
kill $(supervisors)
for try in $(seq 100); do
    [ -z "$(supervisors)" ] && break
    sleep 0.1
done
[ -z "$(supervisors)" ]
echo AFTER
"$VMLAB" daemon start
"$VMLAB" daemon status
[ "$(supervisors | wc -l)" = 1 ]
if [ "$(cat "/proc/$(supervisors)/cgroup")" = "$(cat "/proc/$$/cgroup")" ]; then
    echo "scope: no"
else
    echo "scope: yes"
fi
[ ! -e "$session/vmlab" ]
"#;

/// A11 of docs/plans/machine-install/DESIGN.md: without XDG_RUNTIME_DIR, and
/// with a runtime folder of systemd, the supervisor serves below /tmp while only
/// the daemon of a lab is left there, and takes that lab over.
fn a_lab_below_tmp(manager: bool) {
    let session = format!("/run/user/{}", nix::unistd::Uid::effective());
    let private = |script: &str| {
        let mut command = Command::new("unshare");
        command
            .args(["-Um", "--map-current-user", "--keep-caps", "sh", "-c"])
            .arg(script);
        command
    };
    let works = private("mount -t tmpfs none /tmp").output();
    if !Path::new(&session).is_dir() || !works.is_ok_and(|output| output.status.success()) {
        eprintln!("skipping the lab below /tmp: no {session} or no private mounts");
        return;
    }
    // Not below /tmp, which the script hides.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("vmlab.wcl"),
        "import <vmlab.wcl>\nlab \"below-tmp\" {}\n",
    )
    .unwrap();
    let out = checked(
        private(BELOW_TMP)
            .current_dir(root)
            .env("ROOT", root)
            .env("VMLAB", VMLAB)
            .env("MANAGER", if manager { "yes" } else { "no" })
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .output()
            .unwrap(),
    );
    let (before, after) = out.split_once("AFTER").unwrap();
    let lab = |text: &str| {
        text.lines()
            .find(|line| line.contains("below-tmp [running]"))
            .unwrap_or_else(|| panic!("missing running lab in {out}"))
            .to_owned()
    };
    // The line has the process of the lab daemon.
    assert_eq!(lab(before), lab(after));
    let socket = format!("/tmp/vmlab-{}/vmlabd.sock", nix::unistd::Uid::effective());
    assert!(after.contains(&socket), "{after}");
    assert_eq!(after.contains("scope: yes"), manager, "{after}");
}

#[test]
fn a_supervisor_joins_the_lab_that_is_left_below_tmp() {
    if user_manager().is_none() {
        eprintln!("skipping the lab below /tmp in scopes: systemd user manager unavailable");
        return;
    }
    a_lab_below_tmp(true);
}

#[test]
fn a_supervisor_joins_the_lab_that_is_left_below_tmp_without_systemd() {
    a_lab_below_tmp(false);
}
