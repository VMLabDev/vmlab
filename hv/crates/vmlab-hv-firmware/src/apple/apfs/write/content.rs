//! The content of the composed disk that needs no Apple file (AW11 in
//! part; card MC12d-w): the data volume of the volume group with the
//! folders the system volume links to, the agent of MC13 with its launch
//! description, and an empty VM volume. The Preboot volume with the boot
//! objects (RA1) needs the user's image and is not here.
//!
//! - **The folders the system volume links to.** A booted macOS shows a
//!   path of its sealed system volume from the data volume where the system
//!   volume names it as a firmlink. The list is a file of the user's system
//!   volume, [`FIRMLINKS_PATH`], one firmlink a line: the path on the
//!   system volume, a tab, and the path from the data volume's root
//!   (*from memory*: no text of T6 or of the guide describes it, and no
//!   open implementation reads it; the composer reads the list at build
//!   time ([`read_firmlinks`]) and takes no list of its own). The data
//!   volume gets each target as a directory, with the directories above
//!   it ([`data_files`]).
//! - **The agent and its launch description.** The agent goes where the
//!   Intel installer puts it (`src/template/bootstrap/macos-install.sh`),
//!   [`AGENT_PATH`], with the launch daemon [`LAUNCH_PATH`] of the same
//!   text, [`LAUNCH_DESCRIPTION`]. Both are system paths: the data
//!   volume holds them under the firmlink that covers them, and the
//!   composer refuses a list where none does.
//! - **The empty VM volume** ([`vm_volume`]): APFS_VOL_ROLE_VM (page 63),
//!   with the root and the private directory only.
//!
//! What a first boot expects of a data volume no installer filled is in no
//! text (B6b of the design). Each choice made here is a line of
//! [`FIRST_BOOT`], open until MC12d's boot answers it.

use super::super::container::Container;
use super::super::volume::{APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_VM, Volume};
use super::files::FileSpec;
use super::volume::VolumeSpec;

/// The firmlink list on the system volume, from its root (*from memory*).
pub const FIRMLINKS_PATH: &str = "usr/share/firmlinks";
/// The agent, as the booted system names it (the Intel installer's path).
pub const AGENT_PATH: &str = "/Library/vmlab/vmlab-agent";
/// The agent's launch daemon, as the booted system names it.
pub const LAUNCH_PATH: &str = "/Library/LaunchDaemons/dev.vmlab.agent.plist";
/// The owner and group of everything the composer writes: root and wheel.
pub const ROOT: u32 = 0;
pub const WHEEL: u32 = 0;

/// The launch description of the agent: the text the Intel installer
/// writes (`macos-install.sh`), byte for byte. The agent finds its port by
/// name and needs no argument (`guest/agent/src/darwin.rs`,
/// `apple_silicon_port`).
pub const LAUNCH_DESCRIPTION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>dev.vmlab.agent</string>
	<key>ProgramArguments</key>
	<array>
		<string>/Library/vmlab/vmlab-agent</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		<string>/usr/local/bin:/System/Cryptexes/App/usr/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
	</dict>
	<key>StandardErrorPath</key>
	<string>/var/log/vmlab-agent.log</string>
</dict>
</plist>
"#;

/// The choices this module makes where no text says what a first boot
/// expects (B6b of the design). Each is open until a boot answers it.
pub const FIRST_BOOT: &[&str] = &[
    "FB1 the firmlink list is read from `usr/share/firmlinks` of the user's system volume, one `system path<TAB>data path` a line (*from memory*); a compressed list (com.apple.decmpfs) is refused, the reader reading no compressed file",
    "FB2 each firmlink target is an empty directory on the data volume, mode 0755, root:wheel; what Apple's installer puts in them (`private/var`, `private/tmp` of mode 1777, `Users/Shared`, the databases of `private/var/db`) is not written",
    "FB3 the data volume is case-insensitive and normalization-insensitive, as a Mac's is by default (*from memory*); it has no encryption (AW10, BD6), and whether the kernel mounts it so is MU15",
    "FB4 the agent and its launch description are at the Intel installer's paths, root:wheel, the agent 0755 and the description 0644, and `.AppleSetupDone` is not written: Setup Assistant does not stop a launch daemon, and the headless goal (MS5) asks for the agent only",
    "FB5 the VM volume is empty, case-insensitive, with no group; whether a first boot needs it, or the second container of a real disk (MU22), is for MC12d's boot",
    "FB6 the composer writes no symbolic link, no extended attribute and no file flag on the data volume (no `com.apple.rootless`, no `UF_*`)",
];

/// One firmlink: the path on the system volume, absolute, and the path
/// from the data volume's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Firmlink {
    pub system: String,
    pub data: String,
}

/// The parts of a path, or why it is not one: no empty, `.` or `..` part
/// and no null character.
fn parts(path: &str) -> Result<Vec<&str>, String> {
    if path.contains('\0') {
        return Err(format!("{path:?}: a null character"));
    }
    let p: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if p.is_empty() {
        return Err(format!("{path:?}: names the root"));
    }
    if p.iter().any(|s| *s == "." || *s == "..") {
        return Err(format!("{path:?}: a `.` or `..` part"));
    }
    Ok(p)
}

/// The firmlinks of a list (FB1): a line each, the system path, a tab and
/// the data path; empty lines are skipped. A system path is absolute, a
/// data path relative, and no system path is named twice.
pub fn parse_firmlinks(text: &[u8]) -> Result<Vec<Firmlink>, String> {
    let text =
        std::str::from_utf8(text).map_err(|e| format!("the firmlink list is not UTF-8: {e}"))?;
    let mut out: Vec<Firmlink> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let at = n + 1;
        let (system, data) = line
            .split_once('\t')
            .ok_or_else(|| format!("firmlink line {at}: no tab in {line:?}"))?;
        if !system.starts_with('/') {
            return Err(format!(
                "firmlink line {at}: the system path {system:?} is not absolute"
            ));
        }
        if data.starts_with('/') {
            return Err(format!(
                "firmlink line {at}: the data path {data:?} is not relative"
            ));
        }
        let system = format!(
            "/{}",
            parts(system)
                .map_err(|e| format!("firmlink line {at}: {e}"))?
                .join("/")
        );
        let data = parts(data)
            .map_err(|e| format!("firmlink line {at}: {e}"))?
            .join("/");
        if out.iter().any(|f| f.system == system) {
            return Err(format!("firmlink line {at}: {system} is named twice"));
        }
        out.push(Firmlink { system, data });
    }
    Ok(out)
}

/// The firmlinks of the user's system volume `system`, read at build time
/// from [`FIRMLINKS_PATH`] (FB1).
pub fn read_firmlinks(c: &Container<'_>, system: &Volume) -> Result<Vec<Firmlink>, String> {
    let id = system
        .lookup(c, FIRMLINKS_PATH)
        .map_err(|e| format!("the system volume's {FIRMLINKS_PATH}: {e}"))?;
    if system
        .xattrs(c, id)?
        .iter()
        .any(|(name, _)| name == b"com.apple.decmpfs")
    {
        return Err(format!(
            "the system volume's {FIRMLINKS_PATH} is compressed, which the composer does not read (FB1)"
        ));
    }
    parse_firmlinks(&system.read_file(c, id)?)
}

/// Where the data volume holds the system path `path`: under the firmlink
/// whose system path is the longest one that covers it.
pub fn data_path(firmlinks: &[Firmlink], path: &str) -> Result<String, String> {
    let want = parts(path)?;
    firmlinks
        .iter()
        .filter_map(|f| {
            let sys: Vec<&str> = f.system.split('/').filter(|s| !s.is_empty()).collect();
            want.starts_with(&sys).then_some((sys.len(), f))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(n, f)| {
            std::iter::once(f.data.as_str())
                .chain(want[n..].iter().copied())
                .collect::<Vec<_>>()
                .join("/")
        })
        .ok_or_else(|| {
            format!(
                "no firmlink of the system volume covers {path}: the data volume cannot hold it"
            )
        })
}

/// The tree of the data volume (FB2, FB4): every firmlink target and the
/// directories above it, then the agent and its launch description under
/// the firmlinks that cover them. Directories come before what they hold.
pub fn data_files(firmlinks: &[Firmlink], agent: &[u8]) -> Result<Vec<FileSpec>, String> {
    let agent_at = data_path(firmlinks, AGENT_PATH)?;
    let launch_at = data_path(firmlinks, LAUNCH_PATH)?;
    let mut dirs: std::collections::BTreeSet<Vec<String>> = Default::default();
    let mut add_dirs = |path: &str, upto_last: bool| {
        let p: Vec<String> = path.split('/').map(str::to_string).collect();
        let n = if upto_last { p.len() } else { p.len() - 1 };
        for i in 1..=n {
            dirs.insert(p[..i].to_vec());
        }
    };
    for f in firmlinks {
        add_dirs(&f.data, true);
    }
    add_dirs(&agent_at, false);
    add_dirs(&launch_at, false);
    if dirs.contains(&agent_at.split('/').map(str::to_string).collect::<Vec<_>>())
        || dirs.contains(&launch_at.split('/').map(str::to_string).collect::<Vec<_>>())
    {
        return Err(format!(
            "a firmlink target is {agent_at} or {launch_at}, where the agent's files go"
        ));
    }
    let owned = |mut f: FileSpec, mode: u16| {
        f.mode = mode;
        f.owner = ROOT;
        f.group = WHEEL;
        f
    };
    let mut files: Vec<FileSpec> = dirs
        .iter()
        .map(|d| owned(FileSpec::dir(&d.join("/")), 0o755))
        .collect();
    files.push(owned(FileSpec::with_data(&agent_at, agent), 0o755));
    files.push(owned(
        FileSpec::with_data(&launch_at, LAUNCH_DESCRIPTION.as_bytes()),
        0o644,
    ));
    Ok(files)
}

/// The data volume of the group `group` (FB3), holding [`data_files`].
pub fn data_volume(
    name: &str,
    uuid: [u8; 16],
    group: [u8; 16],
    firmlinks: &[Firmlink],
    agent: &[u8],
) -> Result<VolumeSpec, String> {
    Ok(VolumeSpec {
        case_insensitive: true,
        group: Some(group),
        files: data_files(firmlinks, agent)?,
        ..VolumeSpec::new(name, APFS_VOL_ROLE_DATA, uuid)
    })
}

/// The empty VM volume (FB5).
pub fn vm_volume(name: &str, uuid: [u8; 16]) -> VolumeSpec {
    VolumeSpec {
        case_insensitive: true,
        ..VolumeSpec::new(name, APFS_VOL_ROLE_VM, uuid)
    }
}
