//! What an older install.sh put into the home (V1), and its removal (V10).

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::shell::{Shell, output};
use super::{daemons, is_of_machine};

/// The oldest version that the upgrade knows.
pub(super) const OLDEST: (u64, u64, u64) = (0, 51, 0);

/// What a bundle of guest files has in it, in every version.
const GUEST_PARTS: [&str; 6] = [
    "agent",
    "firmware",
    "vdisplay-windows",
    "x86_64",
    "aarch64",
    "riscv64",
];

/// Where to look.
pub(super) struct Places {
    /// Folders with a `vmlab`, or programs.
    pub programs: Vec<PathBuf>,
    pub guests: Vec<PathBuf>,
    /// The folder of the config-weave programs.
    pub weave: PathBuf,
    /// That of `VMLAB_GUEST_ASSET_DIR`.
    pub variable: Option<PathBuf>,
}

impl Places {
    pub(super) fn new(bin: &[PathBuf], guest: &[PathBuf], shell: &Shell) -> Self {
        let mut programs: Vec<PathBuf> = bin.iter().map(|dir| dir.join("vmlab")).collect();
        programs.push(crate::paths::home().join(".local/bin/vmlab"));
        programs.extend(shell.path().iter().map(|dir| dir.join("vmlab")));
        programs.extend(daemons::programs());
        let variable = shell.folder("VMLAB_GUEST_ASSET_DIR");
        let mut guests = guest.to_vec();
        guests.push(crate::paths::data_dir().join("guest"));
        guests.extend(variable.clone());
        Self {
            programs,
            guests,
            weave: crate::paths::config_weave_bin_dir(),
            variable,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Program {
    pub path: PathBuf,
    /// As it says it itself.
    pub version: String,
}

/// An older install.
#[derive(Debug, Default)]
pub(super) struct Old {
    pub programs: Vec<Program>,
    /// The helper, the port service and the link to config-weave.
    beside: Vec<PathBuf>,
    pub guests: Vec<PathBuf>,
    /// Said, and never removed.
    others: Vec<String>,
    variable: Option<PathBuf>,
}

impl Old {
    pub(super) fn find(places: &Places) -> Self {
        let mut old = Self {
            variable: places.variable.clone(),
            ..Self::default()
        };
        let mut seen = BTreeSet::new();
        for path in &places.programs {
            let Some(path) = absolute(path) else { continue };
            if !path.is_file() || is_of_machine(&path) || !seen.insert(path.clone()) {
                continue;
            }
            // Cargo makes this folder. Such a vmlab is no install.
            let real = path.canonicalize().unwrap_or_else(|_| path.clone());
            if real.with_file_name(".fingerprint").is_dir() {
                old.others.push(format!(
                    "{} is a build from source and stays.",
                    path.display()
                ));
                continue;
            }
            let Some(version) = version(&path) else {
                continue;
            };
            let beside = |name: &str| path.with_file_name(name);
            for name in ["vmlab-fastpath", "vmlab-port"] {
                old.beside
                    .extend(Some(beside(name)).filter(|path| path.is_file()));
            }
            let weave = beside("config-weave");
            if std::fs::read_link(&weave).is_ok_and(|to| is_weave(&to, &places.weave)) {
                old.beside.push(weave);
            }
            old.programs.push(Program { path, version });
        }
        let mut seen = BTreeSet::new();
        for folder in &places.guests {
            let Some(folder) = absolute(folder) else {
                continue;
            };
            if is_bundle(&folder) && seen.insert(folder.clone()) {
                old.guests.push(folder);
            }
        }
        old
    }

    pub(super) fn is_empty(&self) -> bool {
        self.programs.is_empty() && self.guests.is_empty() && self.others.is_empty()
    }

    pub(super) fn said(&self) -> Vec<String> {
        let found = self.programs.iter().map(|program| {
            format!(
                "Found vmlab {} at {}.",
                program.version,
                program.path.display()
            )
        });
        let mut lines: Vec<_> = found.chain(self.others.iter().cloned()).collect();
        if self.programs.is_empty() {
            lines.push(
                "Found no older vmlab. --old-bin-dir names the folder of one in another place."
                    .into(),
            );
        }
        lines
    }

    /// The steps for an install that is older than this command knows. Nothing
    /// is changed then.
    pub(super) fn too_old(&self, given: &[PathBuf]) -> Option<String> {
        let newest = self
            .programs
            .iter()
            .filter_map(|program| Some((numbers(&program.version)?, program)))
            .max_by_key(|(numbers, _)| *numbers)?;
        let (numbers, program) = newest;
        if numbers >= OLDEST {
            return None;
        }
        let folder = program.path.parent().unwrap_or(Path::new("/"));
        let usual = crate::paths::home().join(".local/bin");
        let place = match folder == usual && given.is_empty() {
            true => String::new(),
            false => format!(" --bin-dir {}", shell_word(folder)),
        };
        Some(format!(
            "vmlab {} at {} is too old for this upgrade, which knows 0.51.0-alpha and newer. \
             Nothing was changed. As your account, without sudo:\n  \
             1. Install the version in between, in the same place:\n     curl -fsSL \
             https://vmlab.io/install.sh | sh -s -- --version 0.53.0-alpha{place}\n  \
             2. Start each of your labs once with it. In the folder of each: {word} up, and then \
             {word} down\n  \
             3. Run: {word} daemon stop\n  \
             4. Run again what you ran now. It upgrades 0.53.0-alpha.",
            program.version,
            program.path.display(),
            word = shell_word(&program.path),
        ))
    }

    pub(super) fn removable(&self) -> Vec<PathBuf> {
        let programs = self.programs.iter().map(|program| &program.path);
        let all = programs.chain(&self.beside).chain(&self.guests);
        all.cloned().collect()
    }

    /// The folder that the variable of the shell names.
    pub(super) fn named_by_variable(&self) -> Option<&PathBuf> {
        self.variable.as_ref()
    }

    /// Delete what [`Self::find`] found. What cannot go is told to `left`.
    pub(super) fn remove(&self, left: &mut dyn FnMut(String)) {
        let programs = self.programs.iter().map(|program| &program.path);
        for path in programs.chain(&self.beside) {
            match std::fs::remove_file(path) {
                Ok(()) => println!("Deleted: {}", path.display()),
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    left(format!(
                        "{} is in a folder that only an administrator can change. To remove it: \
                         sudo rm {}",
                        path.display(),
                        shell_word(path)
                    ));
                }
                Err(error) => left(format!("{} was not deleted: {error}", path.display())),
            }
        }
        for folder in &self.guests {
            match remove_bundle(folder) {
                Ok(true) => println!("Deleted: {}", folder.display()),
                Ok(false) => left(format!(
                    "{} has files that are not of vmlab, so the folder stays with them",
                    folder.display()
                )),
                Err(error) => left(format!("{} was not deleted: {error}", folder.display())),
            }
        }
    }
}

fn absolute(path: &Path) -> Option<PathBuf> {
    std::path::absolute(path).ok()
}

fn is_weave(link: &Path, folder: &Path) -> bool {
    let real = folder.canonicalize();
    link.starts_with(folder) || real.is_ok_and(|real| link.starts_with(real))
}

/// The version that a program says, when it is a vmlab.
fn version(program: &Path) -> Option<String> {
    let said = output(
        Command::new(program).arg("--version"),
        Duration::from_secs(10),
    )?;
    let said = String::from_utf8(said).ok()?;
    let version = said.lines().next()?.strip_prefix("vmlab ")?;
    // `vmlab 0.54.0-alpha (1a2b3c4d)` in a build from source.
    let version = version.split_whitespace().next()?;
    numbers(version).map(|_| version.to_owned())
}

/// `0.53.0-alpha` as numbers. All versions before 1.0 are `-alpha`.
pub(super) fn numbers(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse().ok());
    let numbers = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(numbers)
}

/// The layout that install.sh asks for before it replaces such a folder.
fn is_bundle(folder: &Path) -> bool {
    let Ok(meta) = folder.symlink_metadata() else {
        return false;
    };
    let has = |name: &str| folder.join(name).is_file();
    meta.is_dir()
        && meta.uid() == nix::unistd::Uid::effective().as_raw()
        && !folder.with_file_name("fetch-firmware.sh").exists()
        && folder.join("firmware").is_dir()
        && has("agent/linux-x86_64/vmlab-agent")
        && has("x86_64/vmlinuz")
        && has("x86_64/initramfs.img")
}

/// Deletes the parts of the bundle, and the folder when nothing else is in it.
fn remove_bundle(folder: &Path) -> std::io::Result<bool> {
    for part in GUEST_PARTS {
        let part = folder.join(part);
        match part.symlink_metadata() {
            // It follows no link.
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&part)?,
            Ok(_) => std::fs::remove_file(&part)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    match std::fs::remove_dir(folder) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error),
    }
}

/// A path as one word of a command line.
fn shell_word(path: &Path) -> String {
    let text = path.display().to_string();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    match text.chars().all(plain) {
        true => text,
        false => format!("'{}'", text.replace('\'', r"'\''")),
    }
}
