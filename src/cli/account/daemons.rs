//! What of vmlab runs for this account, of each version since 0.51.0-alpha, and
//! its end after a yes for each lab (V2).
//!
//! A shell without `XDG_RUNTIME_DIR` had its daemons below /tmp, beside those of
//! the session. Both are looked at.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::proto::client::{LabClient, SupClient};
use crate::proto::{LabRequest, SupRequest};

/// How long all machines of an account may take to stop.
const LIMIT: Duration = Duration::from_secs(20 * 60);

/// The places for the sockets of this account.
pub(super) fn folders() -> Vec<PathBuf> {
    let session = crate::paths::session_runtime_dir();
    let mut folders = vec![
        crate::paths::runtime_dir(),
        crate::paths::runtime_dir_in(None),
    ];
    folders.extend(session.map(|dir| crate::paths::runtime_dir_in(Some(&dir))));
    folders.sort();
    folders.dedup();
    folders
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Lab {
    pub name: String,
    pub root: PathBuf,
}

/// What runs. A process with another `XDG_RUNTIME_DIR` is not of this account's
/// usual vmlab and is not looked at.
#[derive(Debug, Default)]
pub(super) struct Running {
    /// The processes of supervisors, with whether each is of this build.
    supervisors: Vec<(i32, bool)>,
    pub labs: Vec<Lab>,
    /// Hypervisors and helpers that no daemon looks after.
    others: Vec<(i32, String)>,
    builds: usize,
}

/// A process of this account.
struct Process {
    pid: i32,
    words: Vec<String>,
    runtime: Option<PathBuf>,
}

fn processes() -> Vec<Process> {
    let me = nix::unistd::Uid::effective().as_raw();
    let own = std::process::id() as i32;
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            if pid == own || entry.metadata().ok()?.uid() != me {
                return None;
            }
            let words = std::fs::read(entry.path().join("cmdline")).ok()?;
            let words: Vec<String> = words
                .split(|byte| *byte == 0)
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect();
            let runtime = variable_of(&entry.path(), "XDG_RUNTIME_DIR")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from);
            Some(Process {
                pid,
                words,
                runtime,
            })
        })
        .collect()
}

fn environment(process: &Path) -> Vec<(String, OsString)> {
    let said = std::fs::read(process.join("environ")).unwrap_or_default();
    super::shell::read(&said).into_iter().collect()
}

fn variable_of(process: &Path, name: &str) -> Option<OsString> {
    let found = environment(process)
        .into_iter()
        .find(|(key, _)| key == name);
    Some(found?.1)
}

impl Process {
    fn is(&self, command: &str) -> bool {
        self.words.get(1).is_some_and(|word| word == command)
    }

    fn is_in(&self, folders: &[PathBuf]) -> bool {
        let own = |dir: Option<&Path>| folders.contains(&crate::paths::runtime_dir_in(dir));
        match &self.runtime {
            Some(dir) => own(Some(dir)),
            // Then it is at one of the two, and says nowhere at which.
            None => {
                let session = crate::paths::session_runtime_dir();
                own(None) || session.is_some_and(|dir| own(Some(&dir)))
            }
        }
    }

    fn after(&self, option: &str) -> Option<&String> {
        let at = self.words.iter().position(|word| word == option)?;
        self.words.get(at + 1)
    }

    fn program(&self) -> Option<PathBuf> {
        let link = std::fs::read_link(format!("/proc/{}/exe", self.pid)).ok()?;
        // The kernel adds this when the file is gone or was replaced.
        let path = link.into_os_string().into_vec();
        let path = path.strip_suffix(b" (deleted)").unwrap_or(&path);
        Some(std::ffi::OsStr::from_bytes(path).into())
    }
}

/// The programs of the supervisors that run.
pub(super) fn programs() -> Vec<PathBuf> {
    let folders = folders();
    processes()
        .iter()
        .filter(|process| process.is("__supervisord") && process.is_in(&folders))
        .filter_map(Process::program)
        .collect()
}

/// The environment that the supervisor was started with.
pub(super) fn environment_of_supervisor() -> Vec<(String, OsString)> {
    let folders = folders();
    processes()
        .iter()
        .find(|process| process.is("__supervisord") && process.is_in(&folders))
        .map(|process| environment(Path::new(&format!("/proc/{}", process.pid))))
        .unwrap_or_default()
}

pub(super) async fn look(folders: &[PathBuf]) -> Running {
    let mut running = look_at_processes(folders);
    for folder in folders {
        let Ok(client) = SupClient::connect(&folder.join("vmlabd.sock")).await else {
            continue;
        };
        let asked = client.send(SupRequest::TemplateStatus {});
        if let Ok(Ok(builds)) = tokio::time::timeout(Duration::from_secs(10), asked).await {
            running.builds += builds.as_array().map_or(0, Vec::len);
        }
    }
    running
}

fn look_at_processes(folders: &[PathBuf]) -> Running {
    classify(folders, processes())
}

fn classify(folders: &[PathBuf], processes: Vec<Process>) -> Running {
    let mine = crate::paths::self_exe().ok();
    let mut running = Running::default();
    for process in processes {
        if process.is("__supervisord") && process.is_in(folders) {
            let is_mine = process.program() == mine;
            running.supervisors.push((process.pid, is_mine));
        } else if process.is("__labd") && process.is_in(folders) {
            let word = |option| process.after(option).cloned().unwrap_or_default();
            running.labs.push(Lab {
                name: word("--lab"),
                root: word("--root").into(),
            });
        } else {
            let cmdline = process.words.join("\0");
            if !folders
                .iter()
                .any(|dir| crate::qemu::process::runs_in_labs(cmdline.as_bytes(), dir))
            {
                continue;
            }
            let program = process.words[0].rsplit('/').next().unwrap_or_default();
            running.others.push((process.pid, program.to_owned()));
        }
    }
    running.labs.sort_by(|a, b| a.name.cmp(&b.name));
    running
}

impl Running {
    pub(super) fn is_empty(&self) -> bool {
        self.supervisors.is_empty() && self.labs.is_empty() && self.others.is_empty()
    }

    /// A supervisor alone stops nothing when it ends.
    pub(super) fn has_no_work(&self) -> bool {
        self.labs.is_empty() && self.others.is_empty() && self.builds == 0
    }

    /// Whether a supervisor runs that this vmlab cannot talk to.
    pub(super) fn is_of_other_build(&self) -> bool {
        self.supervisors.iter().any(|(_, is_mine)| !is_mine)
            || self.supervisors.is_empty() && !self.labs.is_empty()
    }

    /// One question for each lab. One no is enough to stop none.
    pub(super) fn ask_to_stop(&self) -> Result<bool> {
        for lab in &self.labs {
            let question = format!(
                "The lab \"{}\" in {} runs. Stop it? Its machines shut down.",
                lab.name,
                lab.root.display()
            );
            if !super::ask(&question)? {
                return Ok(false);
            }
        }
        if self.builds > 0 {
            let question = format!(
                "{} builds or transfers of templates run. Stop them?",
                self.builds
            );
            return super::ask(&question);
        }
        // Without a daemon only their processes are left, which are not ended here.
        Ok(self.others.is_empty() || !self.labs.is_empty())
    }

    pub(super) fn in_words(&self) -> String {
        let mut what = Vec::new();
        for lab in &self.labs {
            what.push(format!(
                "the lab \"{}\" in {}",
                lab.name,
                lab.root.display()
            ));
        }
        if self.builds > 0 {
            what.push(format!("{} template builds or transfers", self.builds));
        }
        if self.labs.is_empty() {
            for (pid, program) in &self.others {
                what.push(format!(
                    "{program} (process {pid}, still using a lab socket without a lab daemon)"
                ));
            }
        }
        if what.is_empty() {
            what.push("its daemon".into());
        }
        let age = match self.is_of_other_build() {
            true => "An older vmlab",
            false => "vmlab",
        };
        format!("{age} still runs for your account: {}.", what.join(", "))
    }
}

/// End every supervisor and the lab daemons that no supervisor knows, and wait
/// until nothing runs.
pub(super) async fn stop(folders: &[PathBuf], running: &Running) -> Result<()> {
    println!("\nStopping the daemon of your account and its labs.");
    end_supervisors(folders).await;
    // A supervisor that ended by itself left these.
    for lab in &running.labs {
        for folder in folders {
            let socket = crate::paths::lab_socket_in(folder, &lab.name);
            if let Ok(client) = LabClient::connect(&socket).await {
                let _ = client.send(LabRequest::Shutdown {}).await;
            }
        }
    }
    let last = Instant::now() + LIMIT;
    let mut notice = Instant::now() + Duration::from_secs(10);
    loop {
        let now = look_at_processes(folders);
        if now.is_empty() {
            return Ok(());
        }
        // No daemon is left that could end them.
        let is_stuck = now.supervisors.is_empty() && now.labs.is_empty();
        if Instant::now() >= last || is_stuck && Instant::now() >= notice {
            bail!(
                "{}\nNothing was moved or removed. End these programs and run this again",
                now.in_words()
            );
        }
        if Instant::now() >= notice {
            eprintln!("waiting for the machines to stop");
            notice = Instant::now() + Duration::from_secs(60);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        // One that had only just started did not answer before.
        end_supervisors(folders).await;
    }
}

async fn end_supervisors(folders: &[PathBuf]) {
    for folder in folders {
        let socket = folder.join("vmlabd.sock");
        if let Ok(client) = SupClient::connect(&socket).await {
            let _ = client.send(SupRequest::Shutdown {}).await;
            crate::cli::daemon::wait_supervisor_gone(&socket).await;
        }
    }
}

#[test]
fn only_machines_and_their_helpers_block_an_upgrade() {
    let folders = [PathBuf::from("/run/vmlab")];
    let process = |pid, words: &str| Process {
        pid,
        words: words.split_whitespace().map(String::from).collect(),
        runtime: None,
    };
    let readers = vec![
        process(1, "vmlab-viewer /run/vmlab/labs/a/vm/display.sock"),
        process(2, "tail -f /run/vmlab/labs/a/vm/log"),
    ];
    assert!(classify(&folders, readers).is_empty());
    let list = vec![
        process(3, "vmlab-hv --control /run/vmlab/labs/a/vm/control.sock"),
        process(4, "virtiofsd --socket-path /run/vmlab/labs/a/vm/fs.sock"),
    ];
    let running = classify(&folders, list);
    assert!(!running.has_no_work());
    assert_eq!(
        running.others,
        [(3, "vmlab-hv".into()), (4, "virtiofsd".into())]
    );
    assert!(running.in_words().contains("virtiofsd (process 4"));
}
