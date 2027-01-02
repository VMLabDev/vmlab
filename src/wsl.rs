//! What vmlab does different in WSL (`docs/plans/windows-install/DESIGN.md` and
//! `docs/plans/server-mode/t3-wsl.md`).
//!
//! WSL counts Windows programs and stops a distribution 15 s after the last one
//! that uses it has ended. So a program that must live on is started through
//! `wslg.exe`, which Windows counts ([`programs`]): the client program of server
//! mode ([`crate::clientd`]) and the one that holds the distribution while a
//! machine runs ([`hold`]).

pub(crate) mod hold;
pub(crate) mod ports;
pub(crate) mod words;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;

/// Time for one small program of WSL, such as `wslpath`.
const TOOL: Duration = Duration::from_secs(10);

/// The variable with the socket over which `/init` starts Windows programs.
const INTEROP: &str = "WSL_INTEROP";

/// This socket belongs to the distribution. That of a shell belongs to the shell,
/// and a program that was started over it keeps the distribution for ever (H1).
const OF_DISTRIBUTION: &str = "/run/WSL/1_interop";

/// Whether this is WSL.
pub(crate) fn is_wsl() -> bool {
    static IS_WSL: OnceLock<bool> = OnceLock::new();
    *IS_WSL.get_or_init(|| {
        let system = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        system.to_lowercase().contains("microsoft")
    })
}

/// The name of the distribution when this is WSL. A systemd unit gives its programs
/// no `WSL_DISTRO_NAME` (H5).
pub(crate) async fn distribution() -> Option<String> {
    if !is_wsl() {
        return None;
    }
    let name = std::env::var("WSL_DISTRO_NAME").ok();
    match name.filter(|name| !name.is_empty()) {
        Some(name) => Some(name),
        None => name_in(&wslpath("-w", "/").await?),
    }
}

/// The name in `\\wsl.localhost\<name>\`.
fn name_in(root: &str) -> Option<String> {
    let mut parts = root.strip_prefix(r"\\")?.split('\\');
    let host = parts.next()?;
    let name = parts.next()?;
    let is_wsl = host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$");
    (is_wsl && !name.is_empty()).then(|| name.to_owned())
}

/// Translates a path. `None` when WSL cannot do it.
async fn wslpath(option: &str, path: &str) -> Option<String> {
    let output = Command::new("wslpath").args([option, path]).output();
    let output = timeout(TOOL, output).await.ok()?.ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.trim_end_matches(['\r', '\n']);
    (output.status.success() && !path.is_empty()).then(|| path.to_owned())
}

/// Starts a Windows program from Linux, each time over another socket: first that
/// of the distribution, then the one of the shell that started this process. The
/// first one does not work any more after the Windows logon that started WSL has
/// ended. The path of the program is the first word.
pub(crate) fn inits() -> Vec<Command> {
    // Not the `.exe` itself: the entry for it can be gone from the kernel (L3 of
    // t3-wsl.md).
    let init = || Command::new("/init");
    let own = std::env::var_os(INTEROP);
    let is_other = own.is_none_or(|own| own != OF_DISTRIBUTION);
    let mut ways = Vec::new();
    if is_other && Path::new(OF_DISTRIBUTION).exists() {
        let mut way = init();
        way.env(INTEROP, OF_DISTRIBUTION);
        ways.push(way);
    }
    ways.push(init());
    ways
}

/// Starts a program of this vmlab through `wslg.exe`: each way to do it, the best
/// one first. An error says why there is none.
///
/// `words` follow the path of vmlab. They pass through a command line of Windows
/// and a shell, so only plain characters may be in them ([`hex`] for the others).
pub(crate) async fn programs(exe: &Path, words: &[&str]) -> Result<Vec<Command>, String> {
    let settings = std::fs::read_to_string("/etc/wsl.conf").unwrap_or_default();
    if !starts_windows_programs(&settings) {
        return Err(
            "the start of Windows programs is off: `enabled=false` below `[interop]` in \
             /etc/wsl.conf"
                .into(),
        );
    }
    let distribution = distribution().await;
    let distribution = distribution.ok_or("the name of this distribution is not known")?;
    // The drive can be mounted at another place than /mnt/c.
    let wslg = wslpath("-u", r"C:\Program Files\WSL\wslg.exe").await;
    let wslg = wslg.map(PathBuf::from).filter(|wslg| wslg.is_file());
    let wslg = wslg.ok_or(r"C:\Program Files\WSL\wslg.exe is missing")?;
    let user = nix::unistd::User::from_uid(nix::unistd::geteuid());
    let user = user.ok().flatten().ok_or("this user has no name")?;
    let words = wslg_words(exe, &distribution, &user.name, words)
        .ok_or("the name of the user, of the distribution or of a folder has a special letter")?;
    let mut ways = inits();
    for way in &mut ways {
        way.arg(&wslg).args(&words);
    }
    Ok(ways)
}

/// What follows the path of `wslg.exe`.
fn wslg_words(exe: &Path, distribution: &str, user: &str, words: &[&str]) -> Option<Vec<String>> {
    let is_plain = |word: &str| {
        let good = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
        !word.is_empty() && word.chars().all(good)
    };
    let all = [
        &[
            "wslg.exe",
            "-d",
            distribution,
            "-u",
            user,
            "--cd",
            "/",
            "--",
            exe.to_str()?,
        ],
        words,
    ]
    .concat();
    let all_plain = all.iter().all(|word| is_plain(word));
    all_plain.then(|| all.into_iter().map(str::to_owned).collect())
}

/// Whether `/etc/wsl.conf` leaves the start of Windows programs on.
fn starts_windows_programs(settings: &str) -> bool {
    let mut section = "";
    let mut is_on = true;
    for line in settings.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[') {
            section = name.trim_end_matches(']').trim();
        } else if section.eq_ignore_ascii_case("interop")
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("enabled")
        {
            let value = value.split('#').next().unwrap_or_default().trim();
            is_on = !(value.eq_ignore_ascii_case("false") || value == "0");
        }
    }
    is_on
}

/// A text as one plain word.
pub(crate) fn hex(text: &[u8]) -> String {
    ::hex::encode(text)
}

// ---- The environment of such a program -----------------------------------

/// What the way through `wslg.exe` does not keep of the environment, and a program
/// of vmlab needs.
const ENVIRONMENT: [&str; 6] = [
    "HOME",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "RUST_LOG",
];

/// Beside them the umask, in octal digits: files that the program makes get the
/// rights that a command of this user would give them.
const UMASK: &str = "umask";

/// Goes with them too: the file for the log.
const LOG: &str = "log";

/// The environment of this process for a program with this log, as one plain word.
pub(crate) fn environment(log: &Path) -> Option<String> {
    let mut variables: HashMap<_, _> = ENVIRONMENT
        .into_iter()
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    variables.extend(own_umask().map(|umask| (UMASK, umask)));
    variables.insert(LOG, log.to_str()?.to_owned());
    Some(hex(&serde_json::to_vec(&variables).ok()?))
}

/// As the kernel writes it. To ask in the usual way would change it.
fn own_umask() -> Option<String> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let umask = status.lines().find_map(|line| line.strip_prefix("Umask:"));
    umask.map(|umask| umask.trim().to_owned())
}

/// Puts the environment in place. A process cannot change its own one safely, so
/// this program starts itself again in its place, with this word. It comes back only
/// with an error.
pub(crate) fn start_again(program: &str, environment: &str) -> anyhow::Result<std::io::Error> {
    use anyhow::Context as _;
    use std::os::unix::process::CommandExt as _;

    let text = ::hex::decode(environment).context("the environment is no hexadecimal text")?;
    let variables: HashMap<String, String> = serde_json::from_slice(&text)?;
    if let Some(umask) = variables.get(UMASK) {
        let umask = u32::from_str_radix(umask, 8).context("the umask is no octal number")?;
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(umask & 0o777));
    }
    let known = |(name, _): &(String, String)| ENVIRONMENT.contains(&name.as_str());
    let mut command = std::process::Command::new(crate::paths::self_exe()?);
    command.arg(program);
    if let Some(log) = variables.get(LOG) {
        // What comes from `wslg.exe` is a pipe to the command that started this.
        // It breaks when the terminal of that command is closed.
        let log = open_log(Path::new(log))?;
        command.stdout(log.try_clone()?).stderr(log);
    }
    command.envs(variables.into_iter().filter(known));
    words::without_variable(&mut command);
    Ok(command.exec())
}

pub(crate) fn open_log(path: &Path) -> anyhow::Result<std::fs::File> {
    use anyhow::Context as _;

    std::fs::File::options()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h5_the_name_of_the_distribution_is_in_the_path_of_the_root() {
        assert_eq!(name_in(r"\\wsl.localhost\vmlab\").unwrap(), "vmlab");
        assert_eq!(name_in(r"\\wsl$\Ubuntu-24.04\").unwrap(), "Ubuntu-24.04");
        for other in ["/", r"C:\", r"\\server\share\", r"\\wsl.localhost\"] {
            assert_eq!(name_in(other), None, "{other}");
        }
    }

    #[test]
    fn h1_the_way_through_windows_carries_only_plain_words() {
        let words = |exe: &str, user: &str, words: &[&str]| {
            wslg_words(Path::new(exe), "Ubuntu-24.04", user, words)
        };
        assert_eq!(
            words("/usr/local/bin/vmlab", "ann", &["__wsl-hold"]).unwrap(),
            [
                "wslg.exe",
                "-d",
                "Ubuntu-24.04",
                "-u",
                "ann",
                "--cd",
                "/",
                "--",
                "/usr/local/bin/vmlab",
                "__wsl-hold"
            ]
        );
        assert_eq!(words("/home/ann b/vmlab", "ann", &[]), None);
        assert_eq!(words("/vmlab", "a;b", &[]), None);
        assert_eq!(words("/vmlab", "ann", &["$(x)"]), None);
        assert_eq!(words("/vmlab", "ann", &[""]), None);
    }

    #[test]
    fn h1_the_socket_of_the_distribution_is_never_that_of_a_shell() {
        let ways = inits();
        let last = ways.last().unwrap().as_std();
        assert_eq!(last.get_program(), "/init");
        assert_eq!(last.get_envs().count(), 0, "the last way changes nothing");
        for way in &ways[..ways.len() - 1] {
            let set: Vec<_> = way.as_std().get_envs().collect();
            assert_eq!(set, [(INTEROP.as_ref(), Some(OF_DISTRIBUTION.as_ref()))]);
        }
    }

    #[test]
    fn h3_a_distribution_that_starts_no_windows_programs_is_known() {
        for on in [
            "",
            "[boot]\nsystemd=true\n",
            "[interop]\nappendWindowsPath=false\n",
            "[interop]\nenabled = true\n",
            "[automount]\nenabled=false\n",
            "#[interop]\n#enabled=false\n",
        ] {
            assert!(starts_windows_programs(on), "{on}");
        }
        for off in [
            "[interop]\nenabled=false\n",
            "[boot]\nsystemd=true\n[ Interop ]\n Enabled = False # mine\n",
        ] {
            assert!(!starts_windows_programs(off), "{off}");
        }
    }

    #[test]
    fn the_environment_passes_as_one_plain_word() {
        let word = environment(Path::new("/home/ann b/clientd.log")).unwrap();
        assert!(word.chars().all(|c| c.is_ascii_hexdigit()));
        let back: HashMap<String, String> =
            serde_json::from_slice(&::hex::decode(word).unwrap()).unwrap();
        assert_eq!(back[LOG], "/home/ann b/clientd.log");
    }

    #[test]
    fn f15_the_umask_of_the_command_is_known() {
        use std::os::unix::fs::MetadataExt as _;

        let folder = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(folder.path().join("new")).unwrap();
        let umask = u32::from_str_radix(&own_umask().unwrap(), 8).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o666 & !umask);
    }
}
