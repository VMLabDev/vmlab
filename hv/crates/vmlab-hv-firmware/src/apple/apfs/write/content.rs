//! The content of the composed disk (AW11; cards MC12d-w and MC12d-w2):
//! the data volume of the volume group with the folders the system volume
//! links to, the agent of MC13 with its launch description, an empty VM
//! volume, and the Preboot volume with the boot objects as the user's image
//! holds them (RA1).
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
//! - **The Preboot volume** ([`preboot_volume`]): APFS_VOL_ROLE_PREBOOT
//!   (page 63), outside the volume group (a group is one system and one
//!   data volume, page 59), its content in a directory named by the
//!   group's UUID ([`group_dir`]). The boot objects are the caller's list
//!   ([`BootObject`]): each a path under that directory and the name of the
//!   file of the user's image it is, read at build time through the
//!   caller's reader and written unchanged, byte for byte (RA1). An object
//!   the image lacks is refused by its name ([`preboot_files`]). The paths
//!   are *from memory*: no text of T6 or of the guide gives the Preboot
//!   volume's tree, and neither open implementation writes one.
//!
//! What a first boot expects of a data volume no installer filled, and
//! which boot objects it needs where, is in no text (B6b of the design).
//! Each choice made here, and by the composer of [`super::disk`], is a
//! line of [`FIRST_BOOT`], open until MC12d's boot answers it.

use super::super::container::Container;
use super::super::volume::{APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_VM, Volume};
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
    "FB1 the firmlink list is read from `usr/share/firmlinks` of the user's system volume, one `system path<TAB>data path` a line (*from memory*); a compressed list (com.apple.decmpfs) is read as FB14 says",
    "FB2 each firmlink target is an empty directory on the data volume, mode 0755, root:wheel; what Apple's installer puts in them (`private/var`, `private/tmp` of mode 1777, `Users/Shared`, the databases of `private/var/db`) is not written",
    "FB3 the data volume is case-insensitive and normalization-insensitive, as a Mac's is by default (*from memory*); it has no encryption (AW10, BD6), and whether the kernel mounts it so is MU15",
    "FB4 the agent and its launch description are at the Intel installer's paths, root:wheel, the agent 0755 and the description 0644, and `.AppleSetupDone` is not written: Setup Assistant does not stop a launch daemon, and the headless goal (MS5) asks for the agent only",
    "FB5 the VM volume is empty, case-insensitive, with no group; whether a first boot needs it, or the second container of a real disk (MU22), is for MC12d's boot",
    "FB6 the composer writes no symbolic link, no extended attribute and no file flag on the data volume (no `com.apple.rootless`, no `UF_*`)",
    "FB7 the Preboot volume is in no volume group, case-insensitive and normalization-insensitive (*from memory*), and its content for the group is under a directory named by the group's UUID in upper case with hyphens, the bytes of `apfs_volume_group_id` in order (*from memory*)",
    "FB8 the boot objects are the caller's list and go under `restore/` of the group's directory at their paths in the restore image, unchanged (RA1, *from memory*); the personalised `boot/<hash>/` tree, the `LocalPolicy` and the `.img4` files signed for one machine are not written (ST3), and whether a first boot looks under `restore/` at all is MU17",
    "FB9 the composer's list is the four files of MC14's boot set (kernel file, device tree, static trust cache, SEP firmware); whether a first boot needs others (iBoot's stages, the firmware of the coprocessors, `BuildManifest.plist`, the system volume's root hash) is MU17",
    "FB10 the Preboot volume's directories are 0755 and its files 0644, root:wheel, with no extended attribute and no file flag",
    "FB11 the system volume is kept as the user's image holds it ([`super::disk`], AW7), sealed or not and with the snapshots it brings or none: the composer neither seals it nor adds a snapshot, since either changes a kept block; the restore image's is not sealed and has no snapshot (MU18, `MC2-REPORT.md`), and whether a first boot needs the seal (MU14, MU19) or a snapshot to boot from (AW8, the guide's page 101) is open",
    "FB12 the data volume joins only the group the kept system volume names (O53); when it names none, the Preboot volume's directory is named by a group UUID of the composer's own, which no volume names, and whether a first boot finds its Preboot directory so is MU17",
    "FB13 the disk is one GPT partition of the APFS type, named `Container`, with sectors of 4096 bytes as the ANS2's namespace has, the container filling it; no EFI system partition and no second container (MU22); the volumes are the system volume at its own index, then `<system name> - Data`, `Preboot` and `VM` in that order (*from memory*)",
    "FB14 a compressed file (the firmlink list of the real system volume is one, card MC12-u): its attribute `com.apple.decmpfs` opens with the magic `fpmc`, its kind and its size as 32-, 32- and 64-bit little-endian words, then the data; kind 1 is stored, 3 zlib, 7 LZVN with no block header, 11 an LZFSE stream, each of 3 and 11 stored when its first byte is 0xff and 7 when it is 0x06; kinds 4, 8 and 12 keep the data in the resource fork (*from memory*, public descriptions of decmpfs; no open implementation was read); the composer reads the kinds in the attribute and refuses the others by number",
];

/// One boot object of the Preboot volume: where it goes, under the
/// group's directory ([`group_dir`]), and the name of the file of the
/// user's image it is, which the composer reads at build time (RA1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootObject {
    pub path: String,
    pub source: String,
}

/// How the composer reads a file of the user's image by its name: its
/// bytes, or `None` when the image has no such file.
pub type ReadObject<'a> = &'a mut dyn FnMut(&str) -> Result<Option<Vec<u8>>, String>;

/// The place under the group's directory where [`restore_objects`] puts a
/// file of the restore image (FB8, *from memory*).
pub const RESTORE_DIR: &str = "restore";

/// The boot objects of the files `members` of the restore image, each at
/// its own path under [`RESTORE_DIR`] (FB8).
pub fn restore_objects<'a>(members: impl IntoIterator<Item = &'a str>) -> Vec<BootObject> {
    members
        .into_iter()
        .map(|m| BootObject {
            path: format!("{RESTORE_DIR}/{m}"),
            source: m.to_string(),
        })
        .collect()
}

/// The name of the Preboot volume's directory for the volume group
/// `group` (FB7): its UUID in upper-case hex with hyphens, 8-4-4-4-12.
pub fn group_dir(group: [u8; 16]) -> String {
    let h: String = group.iter().map(|b| format!("{b:02X}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// The tree of the Preboot volume (FB7, FB8, FB10): the group's directory,
/// the directories above each boot object and the objects, each read with
/// `read` from the user's image by its source name and written unchanged.
/// `read` gives `None` for a name the image lacks; every such object is
/// refused, by its source and its path. A list that is empty, names a path
/// twice or names a path that is a directory of another is refused.
pub fn preboot_files(
    group: [u8; 16],
    objects: &[BootObject],
    read: ReadObject<'_>,
) -> Result<Vec<FileSpec>, String> {
    if objects.is_empty() {
        return Err("the Preboot volume's list of boot objects is empty".to_string());
    }
    if group == [0; 16] {
        return Err("the Preboot volume's group is a UUID of zeros".to_string());
    }
    let top = group_dir(group);
    let mut dirs: std::collections::BTreeSet<Vec<String>> = Default::default();
    dirs.insert(vec![top.clone()]);
    let mut paths: Vec<Vec<String>> = Vec::new();
    for o in objects {
        let p: Vec<String> = std::iter::once(top.clone())
            .chain(
                parts(&o.path)
                    .map_err(|e| format!("boot object {}: {e}", o.source))?
                    .into_iter()
                    .map(str::to_string),
            )
            .collect();
        if paths.contains(&p) {
            return Err(format!(
                "boot object {}: the path {} is named twice",
                o.source, o.path
            ));
        }
        for i in 1..p.len() {
            dirs.insert(p[..i].to_vec());
        }
        paths.push(p);
    }
    if let Some((o, _)) = objects.iter().zip(&paths).find(|(_, p)| dirs.contains(*p)) {
        return Err(format!(
            "boot object {}: the path {} is a directory of another object",
            o.source, o.path
        ));
    }
    let mut missing: Vec<String> = Vec::new();
    let mut data: Vec<Vec<u8>> = Vec::new();
    for o in objects {
        match read(&o.source)
            .map_err(|e| format!("boot object {} of the user's image: {e}", o.source))?
        {
            Some(bytes) => data.push(bytes),
            None => missing.push(format!("{} (for {})", o.source, o.path)),
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "the user's image lacks the boot objects of the Preboot volume: {}",
            missing.join(", ")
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
    for (p, bytes) in paths.iter().zip(data) {
        let mut f = owned(FileSpec::file(&p.join("/")), 0o644);
        f.data = bytes;
        files.push(f);
    }
    Ok(files)
}

/// The Preboot volume of the volume group `group` (FB7), holding
/// [`preboot_files`].
pub fn preboot_volume(
    name: &str,
    uuid: [u8; 16],
    group: [u8; 16],
    objects: &[BootObject],
    read: ReadObject<'_>,
) -> Result<VolumeSpec, String> {
    Ok(VolumeSpec {
        case_insensitive: true,
        files: preboot_files(group, objects, read)?,
        ..VolumeSpec::new(name, APFS_VOL_ROLE_PREBOOT, uuid)
    })
}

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
/// from [`FIRMLINKS_PATH`] (FB1), through [`decompressed`] when the file is
/// compressed (FB14).
pub fn read_firmlinks(c: &Container<'_>, system: &Volume) -> Result<Vec<Firmlink>, String> {
    let id = system
        .lookup(c, FIRMLINKS_PATH)
        .map_err(|e| format!("the system volume's {FIRMLINKS_PATH}: {e}"))?;
    let compressed = system
        .xattrs(c, id)?
        .into_iter()
        .find(|(name, _)| name == b"com.apple.decmpfs");
    let bytes = match compressed {
        Some((_, attr)) => decompressed(&attr, MAX_FIRMLINKS)
            .map_err(|e| format!("the system volume's {FIRMLINKS_PATH}: {e} (FB14)"))?,
        None => system.read_file(c, id)?,
    };
    parse_firmlinks(&bytes)
}

/// The longest firmlink list read.
pub const MAX_FIRMLINKS: u64 = 1 << 20;

/// The magic of a decmpfs header, `fpmc` (FB14).
pub const DECMPFS_MAGIC: u32 = u32::from_le_bytes(*b"fpmc");

/// The bytes of a file compressed in its `com.apple.decmpfs` attribute
/// `attr` itself (FB14): the header (magic, kind, size), then the data,
/// stored (kind 1), zlib (3), LZVN (7) or LZFSE (11), each of the last three
/// stored when its first byte says so. A kind that keeps the data in the
/// resource fork, or any other, is refused by its number; a size past
/// `limit` is refused.
pub fn decompressed(attr: &[u8], limit: u64) -> Result<Vec<u8>, String> {
    if attr.len() < 16 {
        return Err(format!("a decmpfs attribute of {} bytes", attr.len()));
    }
    let magic = u32::from_le_bytes(attr[..4].try_into().unwrap());
    if magic != DECMPFS_MAGIC {
        return Err(format!("a decmpfs attribute with the magic {magic:#010x}"));
    }
    let kind = u32::from_le_bytes(attr[4..8].try_into().unwrap());
    let size = u64::from_le_bytes(attr[8..16].try_into().unwrap());
    if size > limit {
        return Err(format!(
            "a compressed file of {size} bytes, more than the {limit} the composer reads"
        ));
    }
    let data = &attr[16..];
    let want = size as usize;
    let out = match kind {
        1 => data.to_vec(),
        3 if data.first() == Some(&0xff) => data[1..].to_vec(),
        3 => {
            use std::io::Read;
            let mut out = Vec::with_capacity(want);
            flate2::read::ZlibDecoder::new(data)
                .take(size + 1)
                .read_to_end(&mut out)
                .map_err(|e| format!("decmpfs zlib: {e}"))?;
            out
        }
        7 if data.first() == Some(&0x06) => data[1..].to_vec(),
        7 => {
            // An LZVN stream with no block header: given one, the decoder
            // of the boot stage reads it.
            let mut stream = b"bvxn".to_vec();
            stream.extend((want as u32).to_le_bytes());
            stream.extend((data.len() as u32).to_le_bytes());
            stream.extend_from_slice(data);
            stream.extend_from_slice(b"bvx$");
            super::super::super::lzfse::decode(&stream, want)?
        }
        11 if data.first() == Some(&0xff) => data[1..].to_vec(),
        11 => super::super::super::lzfse::decode(data, want)?,
        4 | 8 | 12 => {
            return Err(format!(
                "compressed with decmpfs kind {kind}, which keeps the data in the resource \
                 fork, a form the composer does not read"
            ));
        }
        _ => return Err(format!("compressed with the unknown decmpfs kind {kind}")),
    };
    if out.len() != want {
        return Err(format!(
            "a decmpfs file of kind {kind} decodes to {} bytes, not its {size}",
            out.len()
        ));
    }
    Ok(out)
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
