//! What the command on Windows hands over (F1 to F7 of
//! `docs/plans/windows-install/DESIGN.md`).
//!
//! It starts vmlab in `/`, with the words as they came and the Windows folder in
//! [`VARIABLE`]. vmlab translates the folder and each word that is a path, and then
//! starts itself again in that folder, with those words and without the variable. So
//! no supervisor, script or other program of the user ever gets it, and nothing else
//! in vmlab has to know that it was started from Windows.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use clap::ArgMatches;
use clap::parser::ValueSource;

/// The number of the contract, a colon, and the folder (C6).
pub(crate) const VARIABLE: &str = "VMLAB_WINDOWS";

/// Names the variables that pass between Windows and Linux. The command on Windows
/// adds [`VARIABLE`] to it.
const PASSED: &str = "WSLENV";

/// The contracts that this vmlab knows: each one that was ever released (U2).
const CONTRACT: &str = "1";

/// How a word holds a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    Path,
    /// `<machine>=<path>`
    OfMachine,
    /// A path of this host, or `<machine>:<path in the guest>`.
    SideOfCopy,
}

/// Each argument with a path of this host: the command, and the argument. A test
/// goes through all arguments of vmlab, so a new one needs a decision.
const PATHS: &[(&str, &str, Holds)] = &[
    ("up", "record", Holds::OfMachine),
    ("script", "record", Holds::OfMachine),
    ("vm start", "record", Holds::OfMachine),
    ("vm restart", "record", Holds::OfMachine),
    ("cp", "src", Holds::SideOfCopy),
    ("cp", "dest", Holds::SideOfCopy),
    ("script", "script", Holds::Path),
    ("jrhi", "out", Holds::Path),
    ("wscripti", "out", Holds::Path),
    ("account upgrade", "old_bin_dir", Holds::Path),
    ("account upgrade", "old_guest_dir", Holds::Path),
    ("debug dump", "path", Holds::Path),
    ("dev sync diff", "paths", Holds::Path),
    ("dev sync resolve", "paths", Holds::Path),
    ("lab move", "from", Holds::Path),
    ("machine install-display", "package", Holds::Path),
    ("machine install-window-driver", "package", Holds::Path),
    ("playbook apply", "playbook", Holds::Path),
    ("playbook check", "playbook", Holds::Path),
    ("record start", "output", Holds::Path),
    ("server accept", "paths", Holds::Path),
    ("template build", "file", Holds::Path),
    ("template export", "out", Holds::Path),
    ("template import", "archive", Holds::Path),
    ("template uses", "forget", Holds::Path),
    ("template uses", "scan", Holds::Path),
    ("vm find-image", "image", Holds::Path),
    ("vm screenshot", "path", Holds::Path),
    ("worktree export", "archive", Holds::Path),
    ("worktree import", "archive", Holds::Path),
];

/// Runs the command that Windows handed over with this value of [`VARIABLE`].
/// Comes back only when that did not work.
pub(crate) fn run(handed: OsString) -> ExitCode {
    match start(&handed) {
        Ok(error) => eprintln!("vmlab cannot start itself: {error}"),
        Err(error) => eprintln!("{error:#}"),
    }
    // Nothing has happened yet, as after a word that vmlab does not know.
    ExitCode::from(2)
}

fn start(handed: &OsString) -> Result<std::io::Error> {
    use std::os::unix::process::CommandExt as _;

    let handed = handed
        .to_str()
        .context("the folder of Windows is no text")?;
    let folder = match handed.split_once(':') {
        Some((CONTRACT, folder)) => folder,
        _ => bail!(
            "The vmlab command on Windows is newer than this vmlab. Update vmlab: run the line of \
             the installer again."
        ),
    };
    let words: Vec<OsString> = std::env::args_os().skip(1).collect();
    // `--help` and a wrong word end here, in each folder.
    let paths = paths(&command().get_matches());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (linux, words) = runtime.block_on(async {
        let linux = here(folder).await?;
        let words = translated(words, &paths, folder, async |path: String| {
            let linux = super::wslpath("-u", &path).await;
            linux.with_context(|| {
                format!(
                    "vmlab cannot use the path {path}. WSL does not reach it: it is on the \
                     network, on a drive that WSL does not have, or in another distribution."
                )
            })
        });
        anyhow::Ok((linux, words.await?))
    })?;
    let mut command = std::process::Command::new(crate::paths::self_exe()?);
    command.args(words).current_dir(linux);
    without_variable(&mut command);
    Ok(command.exec())
}

/// Takes the variable from the environment of this program, and its name from the
/// list of those that pass. Else a program of Windows that is started from Linux, and what that
/// starts in Linux, get it again.
pub(crate) fn without_variable(command: &mut std::process::Command) {
    command.env_remove(VARIABLE);
    match std::env::var(PASSED)
        .ok()
        .and_then(|passed| others(&passed))
    {
        Some(others) => command.env(PASSED, others),
        None => command.env_remove(PASSED),
    };
}

/// The list without [`VARIABLE`].
fn others(passed: &str) -> Option<String> {
    let others = passed
        .split(':')
        .filter(|entry| entry.split('/').next() != Some(VARIABLE));
    let others = others.collect::<Vec<_>>().join(":");
    (!others.is_empty()).then_some(others)
}

fn command() -> clap::Command {
    <crate::cli::Cli as clap::CommandFactory>::command()
}

/// The folder as Linux sees it.
async fn here(folder: &str) -> Result<PathBuf> {
    let linux = super::wslpath("-u", folder).await.map(PathBuf::from);
    if let Some(linux) = linux.filter(|linux| linux.is_dir()) {
        return Ok(linux);
    }
    let why = if is_of_wsl(folder) {
        "It belongs to another distribution of WSL."
    } else if folder.starts_with(r"\\") {
        "It is on the network."
    } else {
        "WSL does not reach this drive."
    };
    bail!(
        "vmlab cannot use the folder {folder}. {why} Go to a folder on this computer, best in the \
         home of WSL: {}",
        home_for_windows().await
    )
}

fn is_of_wsl(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.starts_with(r"\\wsl.localhost\") || path.starts_with(r"\\wsl$\")
}

/// The home of the user as Windows sees it, where labs belong (F6).
async fn home_for_windows() -> String {
    let home = crate::paths::home().display().to_string();
    match super::distribution().await {
        Some(name) => format!(r"\\wsl.localhost\{name}{}", home.replace('/', r"\")),
        None => home,
    }
}

/// The words of these matches that are paths.
fn paths(matches: &ArgMatches) -> HashMap<OsString, Holds> {
    let mut found = HashMap::new();
    let mut command = String::new();
    let mut matches = Some(matches);
    while let Some(now) = matches {
        for (_, argument, holds) in PATHS.iter().filter(|(of, ..)| *of == command) {
            if now.value_source(argument) == Some(ValueSource::CommandLine) {
                let words = now.get_raw(argument).into_iter().flatten();
                found.extend(words.map(|word| (word.to_owned(), *holds)));
            }
        }
        matches = now.subcommand().map(|(name, inner)| {
            if !command.is_empty() {
                command.push(' ');
            }
            command.push_str(name);
            inner
        });
    }
    found
}

/// The words with each path as Linux has it. Those behind `--` are for another
/// program.
async fn translated(
    mut words: Vec<OsString>,
    paths: &HashMap<OsString, Holds>,
    folder: &str,
    linux: impl AsyncFn(String) -> Result<String>,
) -> Result<Vec<OsString>> {
    let end = words.iter().position(|word| word == "--");
    let end = end.unwrap_or(words.len());
    for word in &mut words[..end] {
        let Some(text) = word.to_str() else { continue };
        // `<path>`, `--option=<path>`, `-o<path>`
        let starts = [
            Some(0),
            text.starts_with('-')
                .then(|| text.find('=').map(|at| at + 1))
                .flatten(),
            (text.starts_with('-') && text.is_char_boundary(2)).then_some(2),
        ];
        let path = starts.into_iter().flatten().find_map(|start| {
            let holds = paths.get(AsRef::<std::ffi::OsStr>::as_ref(&text[start..]))?;
            let inner = start_of_path(&text[start..], *holds)?;
            Some(text.split_at(start + inner))
        });
        let Some((before, path)) = path else { continue };
        let path = match form(path, folder) {
            Form::Linux => continue,
            Form::Relative(path) => path,
            Form::Windows(path) => linux(path).await?,
        };
        *word = format!("{before}{path}").into();
    }
    Ok(words)
}

/// Where the path of this host starts in a word. `None` when it has none.
fn start_of_path(word: &str, holds: Holds) -> Option<usize> {
    match holds {
        Holds::Path => Some(0),
        Holds::OfMachine => word.find('=').map(|at| at + 1),
        Holds::SideOfCopy => {
            let is_drive = has_drive(word) && word[2..].starts_with('\\');
            (is_drive || word.find(':').unwrap_or(0) == 0).then_some(0)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Form {
    /// Nothing to do.
    Linux,
    /// With the other slashes it is right.
    Relative(String),
    /// WSL has to translate it.
    Windows(String),
}

fn form(path: &str, folder: &str) -> Form {
    if has_drive(path) || path.starts_with(r"\\") {
        Form::Windows(path.to_owned())
    } else if path.starts_with('\\') {
        // From the root of the drive of the folder.
        Form::Windows(format!("{}{path}", root_of(folder)))
    } else if path.contains('\\') {
        Form::Relative(path.replace('\\', "/"))
    } else {
        Form::Linux
    }
}

/// `C:\` or `C:/` at the start.
pub(crate) fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// `C:`, or `\\server\share`.
fn root_of(folder: &str) -> &str {
    match folder.strip_prefix(r"\\") {
        Some(rest) => {
            let parts: usize = rest.split('\\').take(2).map(|part| part.len() + 1).sum();
            &folder[..(parts + 1).min(folder.len())]
        }
        None => folder.get(..2).unwrap_or_default(),
    }
}

// ---- A lab on a Windows drive --------------------------------------------

/// Says one time for each lab that it is on a Windows drive (F7).
pub(crate) async fn say_if_on_windows_drive(root: &Path) {
    if !super::is_wsl() {
        return;
    }
    let Some(path) = root.to_str() else { return };
    let windows = super::wslpath("-w", path).await;
    if !windows.is_some_and(|windows| has_drive(&windows)) {
        return;
    }
    let told = crate::paths::state_dir().join("labs-on-windows-drives");
    if is_first(&told, path) {
        eprintln!(
            "This lab is on a Windows drive. That is slow, and the disks of its machines are there \
             too. Better: {}",
            home_for_windows().await
        );
    }
}

/// Whether this line is new in the file. It is there afterwards.
fn is_first(file: &Path, line: &str) -> bool {
    use std::io::Write as _;

    let known = std::fs::read_to_string(file).unwrap_or_default();
    if known.lines().any(|known| known == line) {
        return false;
    }
    let folder = file.parent().map(crate::paths::ensure_dir);
    let added = super::open_log(file).and_then(|mut file| Ok(writeln!(file, "{line}")?));
    if let Some(Err(error)) = folder.map(|folder| folder.and(added)) {
        tracing::debug!("{}: {error:#}", file.display());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Arguments with a text that is no path of this host.
    #[rustfmt::skip]
    const NO_PATHS: &[(&str, &str)] = &[
        ("", "instance"),
        ("", "on_server"),
        ("debug", "machine"),
        ("debug registers", "values"),
        ("up", "vms"),
        ("up", "max_duration"),
        ("down", "vms"),
        ("pull", "vms"),
        ("vm balloon", "vm"),
        ("vm start", "vm"),
        ("vm start", "max_duration"),
        ("vm ip", "vm"),
        ("vm stop", "vm"),
        ("vm restart", "vm"),
        ("vm restart", "max_duration"),
        ("vm destroy", "vm"),
        ("vm screenshot", "vm"),
        ("vm sendkeys", "vm"),
        ("vm sendkeys", "chord"),
        ("vm mouse-move", "vm"),
        ("vm click", "vm"),
        ("vm drag", "vm"),
        ("vm ocr", "vm"),
        ("vm find-image", "vm"),
        ("container start", "container"),
        ("container stop", "container"),
        ("container restart", "container"),
        ("container destroy", "container"),
        ("container exec", "container"),
        ("container exec", "user"),
        ("container exec", "password"),
        ("container exec", "cmd"),
        ("container logs", "container"),
        ("container ip", "container"),
        ("container shell", "container"),
        ("container shell", "user"),
        ("container shell", "password"),
        ("machine install-display", "machine"),
        ("machine install-window-driver", "machine"),
        ("machine capabilities", "machine"),
        ("machine stats", "machine"),
        ("machine repair-agent", "machine"),
        ("clipboard get", "machine"),
        ("clipboard set", "machine"),
        ("clipboard set", "text"),
        ("usb attach", "vm"),
        ("usb attach", "selector"),
        ("usb detach", "vm"),
        ("usb detach", "selector"),
        ("record start", "vm"),
        ("record start", "max_duration"),
        ("record stop", "vm"),
        ("record status", "vm"),
        ("lab info", "lab"),
        ("lab stop", "lab"),
        ("lab restart", "lab"),
        ("lab destroy", "lab"),
        ("lab move", "lab"),
        ("snapshot create", "name"),
        ("snapshot create", "vm"),
        ("snapshot restore", "name"),
        ("snapshot restore", "vm"),
        ("snapshot list", "vm"),
        ("snapshot delete", "vm"),
        ("snapshot delete", "name"),
        ("worktree freeze", "snapshot"),
        ("playbook check", "machine"),
        ("playbook check", "play"),
        ("playbook apply", "machine"),
        ("playbook apply", "play"),
        ("template build", "name"),
        ("template build", "version"),
        ("template build", "variant"),
        ("template stop", "name"),
        ("template stop", "arch"),
        ("template search", "query"),
        ("template search", "registry"),
        ("template search", "arch"),
        ("template rm", "reference"),
        ("template rm", "used_by"),
        ("template clean", "filter"),
        ("template export", "reference"),
        ("template trust", "reference"),
        ("template push", "reference"),
        ("template push", "target"),
        ("template push", "source"),
        ("template pull", "target"),
        ("template pull", "arch"),
        ("template login", "registry"),
        ("template login", "username"),
        ("template login", "password"),
        ("template registry add", "namespace"),
        ("template registry remove", "namespace"),
        ("console", "vm"),
        ("script", "max_duration"),
        ("exec", "vm"),
        ("exec", "user"),
        ("exec", "password"),
        ("exec", "cmd"),
        ("shell", "vm"),
        ("shell", "user"),
        ("shell", "password"),
        ("app run", "machine"),
        ("app run", "cwd"),
        ("app run", "user"),
        ("app run", "password"),
        ("app run", "cmd"),
        ("dev sync status", "machine"),
        ("dev sync flush", "machine"),
        ("dev sync diff", "machine"),
        ("dev sync resolve", "machine"),
        ("tail", "vm"),
        ("tail", "path"),
        ("eventlog", "vm"),
        ("eventlog", "filter"),
        ("osinfo", "vm"),
        ("port", "machine"),
        ("port", "guest_port"),
        ("logs", "target"),
        ("server install", "address"),
        ("server allow", "user"),
        ("server disallow", "user"),
        ("server pair", "replace"),
        ("server remove", "client"),
        ("server add", "address"),
        ("server add", "key"),
        ("server add", "code"),
        ("server add", "name"),
        ("server add", "server"),
        ("server use", "server"),
        ("server forget", "server"),
    ];

    /// Goes through all arguments of vmlab. One that takes a text and is in neither
    /// list needs a decision: a path of this host belongs to `PATHS`.
    #[test]
    fn f4_each_argument_with_a_text_is_a_path_or_is_none() {
        fn look(command: &clap::Command, name: &str, missing: &mut Vec<String>, known: &mut usize) {
            for argument in command.get_arguments() {
                let id = argument.get_id().as_str();
                let kind = argument.get_value_parser().type_id();
                let is_text = [
                    std::any::TypeId::of::<String>(),
                    std::any::TypeId::of::<PathBuf>(),
                    std::any::TypeId::of::<OsString>(),
                    std::any::TypeId::of::<crate::cli::record::RecordTarget>(),
                ]
                .iter()
                .any(|text| kind == *text);
                let is_choice = !argument.get_possible_values().is_empty();
                if !is_text || is_choice || !argument.get_action().takes_values() {
                    continue;
                }
                let in_paths = PATHS.iter().filter(|(of, a, _)| (*of, *a) == (name, id));
                let in_others = NO_PATHS.iter().filter(|(of, a)| (*of, *a) == (name, id));
                match in_paths.count() + in_others.count() {
                    1 => *known += 1,
                    count => missing.push(format!("(\"{name}\", \"{id}\"), // {count} times")),
                }
            }
            for inner in command.get_subcommands() {
                // The daemons, which no user starts.
                if !inner.get_name().starts_with("__") && inner.get_name() != "help" {
                    let name = format!("{name} {}", inner.get_name());
                    look(inner, name.trim_start(), missing, known);
                }
            }
        }
        let (mut missing, mut known) = (Vec::new(), 0);
        look(&command(), "", &mut missing, &mut known);
        assert!(missing.is_empty(), "decide about:\n{}", missing.join("\n"));
        assert_eq!(known, PATHS.len() + NO_PATHS.len(), "one is gone");
    }

    /// As the command line of a user, with a made-up `wslpath`.
    async fn words(folder: &str, line: &[&str]) -> Result<Vec<String>> {
        let matches = command().try_get_matches_from([&["vmlab"], line].concat())?;
        let words = line.iter().map(OsString::from).collect();
        let linux = async |path: String| match path.split_once(':') {
            Some((drive, path)) => Ok(format!(
                "/mnt/{}{}",
                drive.to_lowercase(),
                path.replace('\\', "/")
            )),
            None => match path.strip_prefix(r"\\wsl.localhost\vmlab") {
                Some(path) => Ok(path.replace('\\', "/")),
                None => bail!("{path} is on the network"),
            },
        };
        let words = translated(words, &paths(&matches), folder, linux).await?;
        Ok(words
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect())
    }

    #[test]
    fn f1_the_entry_of_the_variable_is_gone_and_the_others_stay() {
        for (passed, left) in [
            ("", None),
            ("VMLAB_WINDOWS/u", None),
            (
                "FOO/p:VMLAB_WINDOWS/u:VMLAB_WINDOWS2",
                Some("FOO/p:VMLAB_WINDOWS2"),
            ),
        ] {
            assert_eq!(others(passed).as_deref(), left, "{passed}");
        }
    }

    #[tokio::test]
    async fn f4_each_form_of_a_path_is_translated() {
        for (word, linux) in [
            (r"C:\a b\ü.png", "/mnt/c/a b/ü.png"),
            ("d:/x.png", "/mnt/d/x.png"),
            (r"out\x.png", "out/x.png"),
            (r"..\x.png", "../x.png"),
            (r"\temp\x.png", "/mnt/c/temp/x.png"),
            (r"\\wsl.localhost\vmlab\home\ann\x.png", "/home/ann/x.png"),
            ("x.png", "x.png"),
            ("/tmp/x.png", "/tmp/x.png"),
        ] {
            let got = words(r"C:\labs", &["vm", "screenshot", "web", word]).await;
            assert_eq!(got.unwrap()[3], linux, "{word}");
        }
        let far = ["vm", "screenshot", "web", r"\\server\share\x.png"];
        assert!(words(r"C:\labs", &far).await.is_err());
        let root = ["jrhi", r"\x"];
        let root = words(r"\\wsl.localhost\vmlab\home\ann", &root).await;
        assert_eq!(root.unwrap(), ["jrhi", "/x"]);
    }

    #[tokio::test]
    async fn f4_a_path_is_found_in_each_form_of_an_option() {
        for (line, linux) in [
            (vec!["-o", r"C:\v.mp4"], vec!["-o", "/mnt/c/v.mp4"]),
            (vec![r"-oC:\v.mp4"], vec!["-o/mnt/c/v.mp4"]),
            (vec![r"--output=C:\v.mp4"], vec!["--output=/mnt/c/v.mp4"]),
            (vec!["--output", r"a\v.mp4"], vec!["--output", "a/v.mp4"]),
        ] {
            let got = words(r"C:\", &[&["record", "start", "web"], &line[..]].concat()).await;
            assert_eq!(got.unwrap()[3..], linux, "{line:?}");
        }
        let got = words(
            r"C:\",
            &["up", r"--record=web=C:\v.mp4", "--record", r"db=v\1.mp4"],
        );
        let want = ["up", "--record=web=/mnt/c/v.mp4", "--record", "db=v/1.mp4"];
        assert_eq!(got.await.unwrap(), want);
    }

    #[tokio::test]
    async fn f4_a_copy_has_one_side_in_the_guest() {
        for (src, dest, want) in [
            (r"C:\a", r"web:C:\b", ["/mnt/c/a", r"web:C:\b"]),
            (r"web:\b", r"out\a", [r"web:\b", "out/a"]),
            // A machine with a name of one letter.
            ("c:/etc/fstab", r"D:\", ["c:/etc/fstab", "/mnt/d/"]),
            (r"lab/web:/b", ".", ["lab/web:/b", "."]),
        ] {
            let got = words(r"C:\", &["cp", src, dest]).await.unwrap();
            assert_eq!(got[1..], want, "{src} {dest}");
        }
    }

    #[tokio::test]
    async fn f4_words_that_are_no_path_stay_as_they_are() {
        for line in [
            vec![
                "exec",
                "web",
                "--user",
                r"CORP\ann",
                "--",
                r"C:\x.exe",
                r"a\b",
            ],
            vec!["tail", "web", r"C:\log.txt"],
            vec!["clipboard", "set", "web", r"C:\x"],
            vec!["script", "a.jrh", "--", r"a\b"],
            vec!["vm", "start", r"a\b"],
        ] {
            // A wrong word is an error of the command itself.
            if let Ok(got) = words(r"C:\", &line).await {
                assert_eq!(got, line);
            }
        }
    }

    #[test]
    fn f7_a_lab_is_named_one_time() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("state/labs");
        assert!(is_first(&file, "/mnt/c/a"));
        assert!(!is_first(&file, "/mnt/c/a"));
        assert!(is_first(&file, "/mnt/c"));
        assert!(!is_first(&file, "/mnt/c/a"));
    }
}
