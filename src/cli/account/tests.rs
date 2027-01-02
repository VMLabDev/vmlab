//! The steps of the upgrade with files and processes of the test.

use std::cell::RefCell;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::process::Command;

use super::find::{Places, Program};
use super::*;

/// A program of an older vmlab, which says its version. Another process writes
/// it: a child that a test beside this one just forked holds each file that this
/// process has open for writing, and such a file cannot be started (ETXTBSY).
fn program(path: &Path, says: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let done = Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh"])
        .arg(format!("#!/bin/sh\necho '{says}'\n"))
        .arg(path)
        .status();
    assert!(done.unwrap().success());
}

fn bundle(folder: &Path) {
    for file in [
        "agent/linux-x86_64/vmlab-agent",
        "firmware/VERSION",
        "x86_64/vmlinuz",
        "x86_64/initramfs.img",
    ] {
        let file = folder.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "x").unwrap();
    }
}

fn places(home: &Path) -> Places {
    Places {
        programs: vec![home.join("bin/vmlab")],
        guests: vec![home.join("data/vmlab/guest")],
        weave: home.join("data/config-weave/bin"),
        variable: None,
    }
}

/// V1: a file is an old vmlab when it says so, and a folder a bundle when it has
/// the layout of one.
#[test]
fn v1_only_what_is_of_vmlab_is_found() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    program(&home.join("bin/vmlab"), "vmlab 0.53.0-alpha");
    program(&home.join("bin/vmlab-fastpath"), "");
    program(&home.join("data/config-weave/bin/weave"), "");
    symlink(
        home.join("data/config-weave/bin/weave"),
        home.join("bin/config-weave"),
    )
    .unwrap();
    bundle(&home.join("data/vmlab/guest"));
    bundle(&home.join("other"));
    program(&home.join("else/vmlab"), "a lab of my own 1.2.3");
    program(&home.join("target/debug/vmlab"), "vmlab 0.53.0-alpha");
    std::fs::create_dir(home.join("target/debug/.fingerprint")).unwrap();
    std::fs::create_dir_all(home.join("photos/agent")).unwrap();
    symlink(home.join("other"), home.join("link")).unwrap();

    let mut places = places(home);
    places.programs.extend([
        home.join("else/vmlab"),
        home.join("target/debug/vmlab"),
        home.join("bin/vmlab"),
        home.join("missing/vmlab"),
    ]);
    places
        .guests
        .extend([home.join("other"), home.join("photos"), home.join("link")]);
    let old = Old::find(&places);
    assert_eq!(
        old.programs,
        [Program {
            path: home.join("bin/vmlab"),
            version: "0.53.0-alpha".into()
        }]
    );
    assert_eq!(
        old.removable(),
        [
            home.join("bin/vmlab"),
            home.join("bin/vmlab-fastpath"),
            home.join("bin/config-weave"),
            home.join("data/vmlab/guest"),
            home.join("other"),
        ]
    );
    assert!(
        old.said()
            .iter()
            .any(|line| line.contains("build from source"))
    );

    // V10: these and nothing else. A file of the user keeps the folder.
    std::fs::write(home.join("other/notes"), "mine").unwrap();
    let mut left = Vec::new();
    old.remove(&mut |what| left.push(what));
    for gone in old
        .removable()
        .iter()
        .filter(|path| !path.ends_with("other"))
    {
        assert!(gone.symlink_metadata().is_err(), "{}", gone.display());
    }
    assert!(
        matches!(&left[..], [one] if one.contains("not of vmlab")),
        "{left:?}"
    );
    assert!(home.join("other/notes").is_file());
    assert!(home.join("data/config-weave/bin/weave").is_file());
    assert!(home.join("else/vmlab").is_file());
}

/// An install that is too old gets the steps, in the place that it has.
#[test]
fn an_install_from_before_the_oldest_gets_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let place = places(tmp.path());
    let vmlab = tmp.path().join("bin/vmlab");
    program(&vmlab, "vmlab 0.50.0-alpha");
    let steps = Old::find(&place).too_old(&[]).unwrap();
    assert!(
        steps.contains("--version 0.53.0-alpha --bin-dir "),
        "{steps}"
    );
    assert!(steps.contains("bin/vmlab daemon stop"), "{steps}");
    program(&vmlab, "vmlab 0.51.0-alpha");
    assert_eq!(Old::find(&place).too_old(&[]), None);
    assert_eq!(Old::default().too_old(&[]), None);
    assert!(find::numbers("0.9.0-alpha") < find::numbers("0.51.0"));
    assert_eq!(find::numbers("weekly"), None);
}

/// N1: an account with its own XDG_DATA_HOME, or its own template_store, keeps
/// its templates, and is told where and how to move them.
#[test]
fn n1_a_chosen_place_keeps_its_templates() {
    let tmp = tempfile::tempdir().unwrap();
    let own = tmp.path().join("templates");
    std::fs::create_dir(&own).unwrap();
    let mut place = Place::find(None);
    place.root = own.clone();
    assert_eq!(place.step, Step::Account);
    std::fs::write(own.join(".lock"), "").unwrap();
    assert_eq!(own_place(&place), None, "there is nothing in it");
    std::fs::create_dir(own.join("x86_64")).unwrap();
    let said = own_place(&place).unwrap();
    assert!(said.contains(own.to_str().unwrap()), "{said}");
    assert!(said.contains("set template_store") && said.contains("unset XDG_DATA_HOME"));
    assert_eq!(said.lines().count(), 1);
    let said = own_place(&Place::find(Some(&own))).unwrap();
    assert!(said.contains("remove template_store"), "{said}");
}

/// V11: one line is shown and asked about, and the rest of the file stays as it
/// is and is never shown.
#[test]
fn v11_only_the_line_of_the_hypervisor_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("config.wcl");
    let text = "import <vmlab-host.wcl>\nhost {\n  # mine\n  vmlab_hv = \"/opt/hv/bin/vmlab-hv\"\n  \
                dns_suffix = \"lab.local\"\n  vmlab_hv_viewer = \"/opt/hv/bin/viewer\"\n}\n";
    std::fs::write(&file, text).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = tmp.path().join("link.wcl");
    symlink(&file, &link).unwrap();
    let asked = RefCell::new(0);
    let answers = |answer: bool| {
        let asked = &asked;
        move |_: &str| {
            *asked.borrow_mut() += 1;
            Ok(answer)
        }
    };
    let mut left = Left::default();
    hypervisor::settings_in(&link, &mut left, &answers(false)).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert_eq!((left.0.len(), *asked.borrow()), (2, 2));
    assert!(!left.0.concat().contains("dns_suffix"));

    let mut left = Left::default();
    hypervisor::settings_in(&link, &mut left, &answers(true)).unwrap();
    assert!(left.0.is_empty());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "import <vmlab-host.wcl>\nhost {\n  # mine\n  dns_suffix = \"lab.local\"\n}\n"
    );
    assert!(link.is_symlink());
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // Two settings in one line: the user has to change that.
    let text = "import <vmlab-host.wcl>\nhost { vmlab_hv = \"/a\" }\n";
    std::fs::write(&file, text).unwrap();
    hypervisor::settings_in(&file, &mut left, &answers(true)).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert_eq!(left.0.len(), 1);
}

#[test]
fn the_environment_of_a_login_shell() {
    let said = shell::read(b"Welcome\nto A=B\nPATH=/a:/b\0TWO=x\ny=z\0broken\0");
    assert_eq!(said["PATH"], "/a:/b");
    assert_eq!(said["TWO"], "x\ny=z");
    assert_eq!(said.len(), 2);
    let slow = std::time::Duration::from_millis(200);
    // What it leaves running holds the pipe, and keeps nobody waiting.
    let started = std::time::Instant::now();
    assert!(shell::output(Command::new("sh").args(["-c", "sleep 30"]), slow).is_none());
    shell::output(Command::new("sh").args(["-c", "sleep 30 & echo a"]), slow);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

/// Which vmlab runs, and the line for the shell of the account.
#[test]
fn v10_the_first_program_in_the_path() {
    let tmp = tempfile::tempdir().unwrap();
    program(&tmp.path().join("two/vmlab"), "vmlab 1");
    std::fs::create_dir(tmp.path().join("one")).unwrap();
    std::fs::write(tmp.path().join("one/vmlab"), "no program").unwrap();
    let (one, two) = (tmp.path().join("one"), tmp.path().join("two"));
    let path = format!("{}:bin:{}", one.display(), two.display());
    let shell = Shell::with("bash", &[("PATH", &path), ("XDG_DATA_HOME", "")]);
    assert_eq!(shell.find("vmlab"), Some(two.join("vmlab")));
    let mut left = Left::default();
    first_program(&shell, &Old::default(), &mut left);
    assert!(left.0[0].contains(r#"export PATH="/usr/local/bin:$PATH""#));
    assert!(left.0[0].contains(two.to_str().unwrap()));
    assert_eq!(shell.taken_over().count(), 1);
    let (file, line) = Shell::with("fish", &[]).path_line();
    assert!(file.contains("fish") && line.starts_with("fish_add_path"));
}

/// A process with the words of a daemon: `sh` reads `command` as its script,
/// and ends with its input.
fn process_like(command: &str, words: &[&str], runtime: &Path) -> tokio::process::Child {
    std::fs::write(runtime.join(command), "exec 2>&-\nread _\n").unwrap();
    tokio::process::Command::new("/bin/sh")
        .arg0("/home/a/.local/bin/vmlab")
        .arg(command)
        .args(words)
        .current_dir(runtime)
        .env("XDG_RUNTIME_DIR", runtime)
        .stdin(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// Answer at `listener` as the daemon `child`, until it is asked to end.
async fn answer_until_shutdown(
    listener: tokio::net::UnixListener,
    mut child: tokio::process::Child,
) {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            if request["cmd"] == "shutdown" {
                let reply = serde_json::json!({
                    "id": request["id"], "ok": true, "result": true, "data": true
                });
                write
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                drop(child.stdin.take());
                child.wait().await.unwrap();
                return;
            }
        }
    }
}

async fn look_until_it_runs(folders: &[PathBuf]) -> daemons::Running {
    loop {
        // The child may not have started its program yet.
        let running = daemons::look(folders).await;
        if !running.is_empty() {
            return running;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A lab daemon that a shell without XDG_RUNTIME_DIR left, whose supervisor is
/// gone, is found and stopped. The folder below /tmp is one of those.
#[tokio::test]
async fn a_lab_daemon_without_a_supervisor_is_stopped() {
    assert!(daemons::folders().contains(&crate::paths::runtime_dir_in(None)));
    let tmp = tempfile::tempdir().unwrap();
    let folders = [crate::paths::runtime_dir_in(Some(tmp.path()))];
    let words = ["--lab", "web", "--root", "/srv/web"];
    let child = process_like("__labd", &words, tmp.path());
    let socket = crate::paths::lab_socket_in(&folders[0], "web");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(answer_until_shutdown(listener, child));
    let running = look_until_it_runs(&folders).await;
    assert_eq!(
        running.labs,
        [daemons::Lab {
            name: "web".into(),
            root: "/srv/web".into()
        }]
    );
    assert!(running.is_of_other_build() && !running.has_no_work());
    assert!(running.in_words().contains("the lab \"web\" in /srv/web"));
    daemons::stop(&folders, &running).await.unwrap();
    assert!(daemons::look(&folders).await.is_empty());
    server.await.unwrap();
}

/// The unit starts the supervisor at the login, and its socket comes after the
/// process. A stop in between asks again and does not only wait.
#[tokio::test]
async fn a_supervisor_that_only_just_starts_is_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let folders = [crate::paths::runtime_dir_in(Some(tmp.path()))];
    let child = process_like("__supervisord", &[], tmp.path());
    let running = look_until_it_runs(&folders).await;
    let folder = folders[0].clone();
    let server = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        std::fs::create_dir_all(&folder).unwrap();
        let listener = tokio::net::UnixListener::bind(folder.join("vmlabd.sock")).unwrap();
        answer_until_shutdown(listener, child).await;
    });
    let stop = daemons::stop(&folders, &running);
    tokio::time::timeout(std::time::Duration::from_secs(30), stop)
        .await
        .expect("it asks a supervisor that answers late")
        .unwrap();
    server.await.unwrap();
}
