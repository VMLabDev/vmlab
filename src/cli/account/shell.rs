//! What a login shell of the account has in its environment. `sudo` and the
//! installer have another one.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Those that say where vmlab has its files, and where programs are.
const TAKEN: [&str; 6] = [
    "PATH",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "VMLAB_WORK_DIR",
    "VMLAB_GUEST_ASSET_DIR",
];

const LIMIT: Duration = Duration::from_secs(10);

pub(super) struct Shell {
    name: String,
    variables: BTreeMap<String, OsString>,
}

impl Shell {
    /// Asks the shell that the system has for the account. What it does not say
    /// is as in this process, or as the running supervisor was started with.
    pub(super) fn of_login() -> Self {
        let user = nix::unistd::User::from_uid(nix::unistd::Uid::effective());
        let shell = user
            .ok()
            .flatten()
            .map(|user| user.shell)
            .filter(|shell| !shell.as_os_str().is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let said = output(Command::new(&shell).args(["-l", "-c", "env -0"]), LIMIT);
        let mut variables = read(&said.unwrap_or_default());
        if variables.is_empty() {
            eprintln!(
                "warning: the login shell {} did not say its variables, so those of now are used",
                shell.display()
            );
            variables = own();
        }
        for (name, value) in super::daemons::environment_of_supervisor() {
            // PATH is that of any shell, and the login shell always has one.
            if name != "PATH" && TAKEN.contains(&name.as_str()) {
                variables.entry(name).or_insert(value);
            }
        }
        let name = shell.file_name().unwrap_or_default();
        Self {
            name: name.to_string_lossy().into_owned(),
            variables,
        }
    }

    #[cfg(test)]
    pub(super) fn with(name: &str, variables: &[(&str, &str)]) -> Self {
        Self {
            name: name.into(),
            variables: variables
                .iter()
                .map(|(name, value)| ((*name).into(), (*value).into()))
                .collect(),
        }
    }

    pub(super) fn taken_over(&self) -> impl Iterator<Item = (&String, &OsString)> {
        self.variables
            .iter()
            .filter(|(name, value)| TAKEN.contains(&name.as_str()) && !value.is_empty())
    }

    pub(super) fn path(&self) -> Vec<PathBuf> {
        let path = self.variables.get("PATH").cloned().unwrap_or_default();
        std::env::split_paths(&path)
            .filter(|folder| folder.is_absolute())
            .collect()
    }

    pub(super) fn folder(&self, variable: &str) -> Option<PathBuf> {
        let folder = PathBuf::from(self.variables.get(variable)?);
        folder.is_absolute().then_some(folder)
    }

    /// The program that the shell starts for this name.
    pub(super) fn find(&self, program: &str) -> Option<PathBuf> {
        self.path()
            .into_iter()
            .map(|folder| folder.join(program))
            .find(|path| {
                path.metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    }

    /// The file and the line that puts the programs of the machine first.
    pub(super) fn path_line(&self) -> (&'static str, &'static str) {
        let usual = r#"export PATH="/usr/local/bin:$PATH""#;
        match self.name.as_str() {
            "fish" => (
                "~/.config/fish/config.fish",
                "fish_add_path --move /usr/local/bin",
            ),
            "zsh" => ("~/.zprofile", usual),
            "bash" => {
                // bash reads the first of them and no other.
                let files = [
                    (".bash_profile", "~/.bash_profile"),
                    (".bash_login", "~/.bash_login"),
                ];
                let found = files
                    .into_iter()
                    .find(|(file, _)| crate::paths::home().join(file).exists());
                (found.map_or("~/.profile", |(_, shown)| shown), usual)
            }
            _ => ("~/.profile", usual),
        }
    }
}

fn own() -> BTreeMap<String, OsString> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
        .collect()
}

/// The answer of `env -0`. A profile can print text before it.
pub(super) fn read(said: &[u8]) -> BTreeMap<String, OsString> {
    let mut out = BTreeMap::new();
    for (at, part) in said.split(|byte| *byte == 0).enumerate() {
        let part = match at {
            0 => part.rsplit(|byte| *byte == b'\n').next().unwrap_or(part),
            _ => part,
        };
        let Some(equals) = part.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        if let Ok(name) = String::from_utf8(part[..equals].to_vec()) {
            out.insert(name, OsString::from_vec(part[equals + 1..].to_vec()));
        }
    }
    out
}

/// What the program prints, when it ends well and in time. Nothing that it
/// starts can keep this command waiting.
pub(super) fn output(command: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    use std::os::unix::process::CommandExt as _;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let (send, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = (&mut pipe).take(1 << 20).read_to_end(&mut said);
        let _ = send.send(said);
    });
    let last = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let wait = last.saturating_duration_since(Instant::now());
                let said = answer.recv_timeout(wait.max(Duration::from_millis(100)));
                return said.ok().filter(|_| status.success());
            }
            Ok(None) if Instant::now() < last => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let group = nix::unistd::Pid::from_raw(child.id() as i32);
                let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
                let _ = child.wait();
                return None;
            }
        }
    }
}
