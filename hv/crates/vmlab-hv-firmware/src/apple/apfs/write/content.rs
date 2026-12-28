//! The content of the composed disk (AW11; cards MC12d-w and MC12d-w2):
//! the data volume of the volume group with the folders the system volume
//! links to, the agent of MC13 with its launch description, an empty VM
//! volume, and the Preboot volume with the boot objects as the user's image
//! holds them (RA1).
//!
//! - **The data template.** The data volume starts as the tree the user's
//!   system volume holds under [`TEMPLATE_PATH`], read at build time
//!   ([`read_template`], FB16; card MC12j, stop S25).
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

use super::super::Source;
use super::super::container::Container;
use super::super::volume::{APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_VM, Volume};
use super::files::{FileSpec, SYMLINK_EA_NAME, XattrSpec};
use super::volume::VolumeSpec;

/// The firmlink list on the system volume, from its root (*from memory*).
pub const FIRMLINKS_PATH: &str = "usr/share/firmlinks";
/// The agent, as the booted system names it (the Intel installer's path).
pub const AGENT_PATH: &str = "/Library/vmlab/vmlab-agent";
/// The agent's launch daemon, as the booted system names it.
pub const LAUNCH_PATH: &str = "/Library/LaunchDaemons/dev.vmlab.agent.plist";
/// The directory of the launch description's `StandardErrorPath`, as the
/// system volume holds it: `/var` is a symbolic link to `private/var`
/// there (hier(7)). launchd makes the log file when it is missing
/// (launchd.plist(5), `StandardErrorPath`) but no directory above it, and
/// the composer's data volume has none of what an installer puts under
/// `private/var` (FB2), so the composer writes this one (FB4, card MC14a).
pub const LOG_DIR: &str = "/private/var/log";
/// The user ID of root, the owner of everything the composer writes.
pub const ROOT: u32 = 0;
/// The group ID of wheel, the group of everything the composer writes.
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
    "FB2 each firmlink target the data template lacks (FB16) is an empty directory on the data volume, mode 0755, root:wheel, and so is the directory of the agent's log where the template has none (FB4)",
    "FB3 the data volume is case-insensitive and carries that flag alone: the 13.5 driver refuses a volume that carries the case flag and the normalization flag together as one of unsupported features (card MC12d, #2787, stop S10, on the Preboot volume), and Apple's case-insensitive volumes of the restore image carry the case flag alone; it has no encryption (AW10, BD6), and the kernel mounts it so in a container of software cryptography (FB15)",
    "FB4 the agent and its launch description are at the Intel installer's paths, root:wheel, the agent 0755 and the description 0644, as launchd asks of a daemon of `/Library/LaunchDaemons` (launchd.plist(5), launchctl(1): owned by root, not writable by group or others, the file named by its label); the directory of the description's log file, `/private/var/log`, is written 0755 root:wheel, because launchd makes the file and not the directory (card MC14a); and `.AppleSetupDone` is not written: Setup Assistant does not stop a launch daemon, and the headless goal (MS5) asks for the agent only",
    "FB5 the VM volume is empty, case-insensitive, with no group; whether a first boot needs it, or the second container of a real disk (MU22), is for MC12d's boot",
    "FB6 of its own the composer writes no symbolic link, no extended attribute and no file flag on the data volume; the data template's entries keep theirs (FB16)",
    "FB7 the Preboot volume is in no volume group, case-insensitive with that flag alone (FB3, stop S10), and its content for the group is under a directory named by the group's UUID in upper case with hyphens, the bytes of `apfs_volume_group_id` in order (*from memory*)",
    "FB8 the boot objects are the caller's list and go under `restore/` of the group's directory at their paths in the restore image, unchanged (RA1, *from memory*); the personalised `boot/<hash>/` tree, the `LocalPolicy` and the `.img4` files signed for one machine are not written (ST3), and whether a first boot looks under `restore/` at all is MU17",
    "FB9 the composer's list is the four files of MC14's boot set (kernel file, device tree, static trust cache, SEP firmware); with them the caller's root hash file of the image that holds the system volume ([`super::disk::root_hash_member`]), whose header the boot stage hands the kernel with the root hash of the volume on the disk ([`super::disk::RootAuth`]; card MC12d, stop S9); whether a first boot needs others (iBoot's stages, the firmware of the coprocessors, `BuildManifest.plist`) is MU17",
    "FB10 the Preboot volume's directories are 0755 and its files 0644, root:wheel, with no extended attribute and no file flag",
    "FB11 the system volume is made again from the user's image ([`super::reseal`], card MC12d, #2787): its records and the blocks of its file data are the user's, at their addresses, and its tree, its file data hashes, its seal and its one snapshot (named `com.apple.os.update-` and the volume's identifier in hex) are the composer's; the 13.5 kernel mounts its root only from a snapshot of a sealed volume whose root hash the boot stage hands it (stop S9, measured), and the restore image's volume is not sealed and has no snapshot (MU18); the root hash is of the tree the composer built and not the value of the restore image's root hash file, which is of the tree Apple's installer builds",
    "FB12 the system and the data volume are one volume group (page 59): the one the user's system volume names, and when it names none, as the restore image's does, a group of the composer's named by the UUID of the system volume (card MC12i, #2825, stop S22, measured by a boot: with a root in no group the guest's second mount phase tries to remount the sealed root for writing and fails; the published `mount.c` of diskdev_cmds takes that path when the sysctl `vfs.generic.apfs.rosp` is 0); the Preboot volume's directory is named by the group, so with the composer's group by the UUID of the system volume, which the boot stage hands the kernel as `apfs-preboot-uuid`: the loader of the first process opens the directory of that name (card MC12e, #2793, stop S13a, measured by a boot: under a name of the composer's own the loader did not find it); on the disk of 27.3.1 the group is named by the UUID of the data volume, as on a Mac (card #3262, stop G1610)",
    "FB13 the disk has a GPT partition of the APFS type, named `Container`, with sectors of 4096 bytes as the ANS2's namespace has, the container filling it, and after it a partition of the iSC type named `iBootSystemContainer` with a container of three volumes, `iSCPreboot`, `xART` and `Hardware`, empty but for the SEP firmware of the boot set as `SFR/current/sep-firmware.img4` on `iSCPreboot`, a whole Image4 with no manifest (card MC12e, #2793, stop S15, measured by a boot: the guest's mount task at its start looks for the xART volume of the iSC container and ends the start without it; card MC12g, #2814, stop S17, measured by boots: the guest's boot task of data protection loads that file into the SEP); no EFI system partition; the volumes are the system volume at its own index, then `<system name> - Data`, `Preboot` and `VM` in that order (*from memory*)",
    "FB14 a compressed file (the firmlink list of the real system volume is one, of kind 8, card MC12-u): its attribute `com.apple.decmpfs` opens with the magic `fpmc`, its kind and its size as 32-, 32- and 64-bit little-endian words, then the data; kind 1 is stored, 3 zlib, 7 LZVN with no block header, 11 an LZFSE stream, all in the attribute; kinds 8 and 12 are LZVN and LZFSE in the attribute `com.apple.ResourceFork`, a table of 32-bit little-endian offsets (the first the table's length, one more than the chunks) and then chunks that each decode to 64 KiB, the last to the rest; a piece is stored after its first byte when that is 0x06 (LZVN) or 0xff (zlib, LZFSE); an LZVN piece is a bare stream with no block header, and bytes may follow its end opcode (the real list's one chunk has 44, card MC12-u); kind 4 is zlib in a resource fork of another layout (*from memory*, public descriptions of decmpfs; no open implementation was read); kind 9 is stored data behind one marker byte (card MC12d: 17,112 files of the real system volume); kinds 13 and 14 are LZBITMAP ([`super::super::super::lzbitmap`]) in the attribute and in the resource fork, with the table of kinds 8 and 12, a piece stored after its first byte when that byte's low four bits are set (card MC12e: every file of the dyld shared cache in the real OS cryptex is of kind 14; linux-apfs-rw `compress.c`, read for the framing); the composer reads the kinds 1, 3, 7, 8, 9, 11, 12, 13 and 14 and refuses the others by number",
    "FB15 the container says that it uses software cryptography (NX_CRYPTO_SW, page 37), with every volume unencrypted (APFS_FS_UNENCRYPTED, page 62) and zero as the crypto identifier of every file extent and the default of every data stream: page 37 says that the flag makes every extent's identifier CRYPTO_SW_ID, but on an unencrypted volume fsck_apfs refuses a data stream with that default, and the 13.5 driver writes zero in both (card #3020, measured); hardware encryption is the kind of the internal storage of a device that supports it, whose keys the SEP holds, and software cryptography the kind of every other storage (page 135); the composer writes no hardware-encrypted volume (BD5), so the container is of the second kind; the 13.5 driver refuses the unencrypted data volume of a container without the flag and mounts it with the flag (card MC12j, #2831, stop S23, measured by boots with the flag alone changed; MU15 is answered: yes, in a container of software cryptography); the iSC container is written without the flag, as before, and the guest mounts its volumes so",
    "FB16 the data volume starts as the data template of the user's system volume, the tree under `System/Library/Templates/Data`: every directory, file and symbolic link of it at the same path from the data volume's root, with its permission bits, owner, group, file flags (chflags(2)) and extended attributes, a compressed file as plain data (FB14), every timestamp the build's; this is the tree an installer of macOS fills a new data volume from (public descriptions of the data volume since macOS 10.15, *no text of Apple*; measured on the restore image by counts: it holds what the boot task of the time zone asked for, card MC12j, #2831, stop S25, where the guest ended the start because `/var/db/timezone` was missing); a system volume with no such tree gives a data volume of FB2 and FB4 alone",
    "FB17 the OS and the App cryptex are on the Preboot volume in the form an install of macOS 13 gives them: `cryptex1/current` of the group's directory holds `os.dmg` and `app.dmg`, each with its `.root_hash` and `.trustcache` file, a second copy of the OS image, `os.clone.dmg`, and the ticket of the board, `apticket.j274ap.im4m`, all unchanged from the restore image, and the volume's root has the folders `Cryptexes/OS` and `Cryptexes/App`, where the loader of the first process attaches the two, and `Cryptexes/Incoming/OS` for the copy, without which the loader ends with an error and dyld takes no cache from the cryptex (cards #3043, #3092 and #3100, measured by boots; the names are in public texts); the boot stage says Reduced Security for a disk with the ticket (card #3100, V3af); without the ticket the loader ends the start again and again, so a restore image without one gets none of these files",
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

/// The directory of the cryptexes under the group's directory, and in it the
/// ticket that covers them for the board of the machine (`j274ap`): the
/// names an install of macOS 13 gives them (cards #3043 and #3092).
pub const CRYPTEX_DIR: &str = "cryptex1/current";
pub const BOARD_TICKET: &str = "cryptex1/current/apticket.j274ap.im4m";

/// The folders of the Preboot volume where the loader of the first process
/// attaches the two cryptexes, and those under `Incoming`, where it attaches
/// the second copy of the OS cryptex ([`OS_COPY`]; card #3100, G642).
pub const ATTACH_DIRS: [&str; 6] = [
    "Cryptexes",
    "Cryptexes/OS",
    "Cryptexes/App",
    "Cryptexes/Incoming",
    "Cryptexes/Incoming/OS",
    "Cryptexes/Incoming/App",
];

/// The second copy of the OS image that an install of macOS 13 has beside
/// `os.dmg`: the same bytes, with no root hash file and no trust cache of
/// its own (card #3100, names on an install).
pub const OS_COPY: &str = "os.clone.dmg";

/// One cryptex of the user's restore image: its image, its root hash file
/// and its trust cache, each unchanged.
pub struct Cryptex<'a> {
    pub image: &'a dyn Source,
    pub root_hash: Vec<u8>,
    pub trust_cache: Vec<u8>,
}

/// The two cryptexes and the ticket that covers both for the board, in the
/// form an install of macOS 13 has them (FB17).
pub struct Cryptexes<'a> {
    pub os: Cryptex<'a>,
    pub app: Cryptex<'a>,
    pub ticket: Vec<u8>,
}

/// The files of `cryptexes` on the Preboot volume of the volume group
/// `group`, with their folders, and the path of each image with the source
/// of its content, which the caller writes ([`FileSpec::outside`]).
#[allow(clippy::type_complexity)]
pub fn cryptex_files<'a>(
    group: [u8; 16],
    cryptexes: &Cryptexes<'a>,
) -> (Vec<FileSpec>, Vec<(String, &'a dyn Source)>) {
    let top = group_dir(group);
    let dir = format!("{top}/{CRYPTEX_DIR}");
    let mut files: Vec<FileSpec> = ATTACH_DIRS.iter().map(|d| FileSpec::dir(d)).collect();
    files.push(FileSpec::dir(dir.trim_end_matches("/current")));
    files.push(FileSpec::dir(&dir));
    let mut images = Vec::new();
    for (name, cryptex) in [("os.dmg", &cryptexes.os), ("app.dmg", &cryptexes.app)] {
        let path = format!("{dir}/{name}");
        files.push(FileSpec {
            outside: cryptex.image.size(),
            ..FileSpec::file(&path)
        });
        for (end, data) in [
            ("root_hash", &cryptex.root_hash),
            ("trustcache", &cryptex.trust_cache),
        ] {
            files.push(FileSpec::with_data(&format!("{path}.{end}"), data));
        }
        images.push((path, cryptex.image));
    }
    let copy = format!("{dir}/{OS_COPY}");
    files.push(FileSpec {
        outside: cryptexes.os.image.size(),
        ..FileSpec::file(&copy)
    });
    images.push((copy, cryptexes.os.image));
    files.push(FileSpec::with_data(
        &format!("{top}/{BOARD_TICKET}"),
        &cryptexes.ticket,
    ));
    (files, images)
}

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
        normalization_insensitive: false,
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
    let xattrs = system.xattrs(c, id)?;
    let named = |n: &[u8]| xattrs.iter().find(|(name, _)| name == n).map(|x| &x.1[..]);
    let bytes = match named(b"com.apple.decmpfs") {
        Some(attr) => decompressed(attr, named(b"com.apple.ResourceFork"), MAX_FIRMLINKS)
            .map_err(|e| format!("the system volume's {FIRMLINKS_PATH}: {e} (FB14)"))?,
        None => system.read_file(c, id)?,
    };
    parse_firmlinks(&bytes)
}

/// The longest firmlink list read.
pub const MAX_FIRMLINKS: u64 = 1 << 20;

/// The magic of a decmpfs header, `fpmc` (FB14).
pub const DECMPFS_MAGIC: u32 = u32::from_le_bytes(*b"fpmc");

/// The bytes of a compressed file (FB14) from its `com.apple.decmpfs`
/// attribute `attr` and its resource fork `fork`: the header (magic, kind,
/// size), then, in the attribute, data stored (kind 1, and kind 9 behind a
/// marker byte), zlib (3), LZVN (7), LZFSE (11) or LZBITMAP (13); or, in
/// the resource fork, LZVN (8), LZFSE (12) or LZBITMAP (14) in
/// chunks of [`DECMPFS_CHUNK`] bytes after a table of their offsets. Each
/// compressed piece is stored when its first byte says so. The resource
/// fork of kind 4 and any other kind are refused by number; a size past
/// `limit` is refused.
pub fn decompressed(attr: &[u8], fork: Option<&[u8]>, limit: u64) -> Result<Vec<u8>, String> {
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
        // Stored behind one marker byte (card MC12d: every file of this
        // kind on the real system volume has one byte more than its size).
        9 => match data.split_first() {
            Some((&DECMPFS_STORED_9, rest)) => rest.to_vec(),
            _ => {
                return Err("a decmpfs attribute of kind 9 that is not stored".into());
            }
        },
        3 => piece(3, data, want)?,
        7 | 11 | 13 => piece(kind, data, want)?,
        8 | 12 | 14 => {
            let fork = fork.ok_or_else(|| {
                format!("compressed with decmpfs kind {kind}, and the file has no resource fork")
            })?;
            let count = want.div_ceil(DECMPFS_CHUNK);
            let table = 4 * (count + 1);
            let offset = |i: usize| -> Result<usize, String> {
                fork.get(4 * i..4 * i + 4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
                    .ok_or_else(|| {
                        format!(
                            "a resource fork of {} bytes holds no chunk table",
                            fork.len()
                        )
                    })
            };
            if offset(0)? != table {
                return Err(format!(
                    "the resource fork's chunk table opens with {}, and {count} chunks need {table}",
                    offset(0)?
                ));
            }
            let mut out = Vec::with_capacity(want);
            for i in 0..count {
                let bytes = chunk(fork, i, offset(i)?, offset(i + 1)?)?;
                let n = DECMPFS_CHUNK.min(want - i * DECMPFS_CHUNK);
                out.extend(piece(kind - 1, bytes, n).map_err(|e| format!("chunk {i}: {e}"))?);
            }
            out
        }
        4 => {
            return Err(
                "compressed with decmpfs kind 4, zlib in a resource fork, a form the composer \
                 does not read"
                    .into(),
            );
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

/// The decmpfs kinds [`decompressed`] reads (FB14).
pub const DECMPFS_KINDS: [u32; 9] = [1, 3, 7, 8, 9, 11, 12, 13, 14];

/// The bytes of a decmpfs chunk (FB14).
pub const DECMPFS_CHUNK: usize = 64 << 10;

/// The byte that opens the data of a decmpfs attribute of kind 9, stored
/// data (public descriptions of decmpfs; card MC12d measured that one byte
/// stands there).
pub const DECMPFS_STORED_9: u8 = 0xcc;

/// The bytes of chunk `i` of the resource fork `fork`, from byte `from` to
/// byte `to`, checked before the chunk is read: it ends inside the fork and
/// after its start, and takes no more than a stored chunk of
/// [`DECMPFS_CHUNK`] bytes and its marker. The first chunk starts where the
/// table ends, which [`decompressed`] checks, and each later one where the
/// one before it ends. Each refusal names the chunk.
fn chunk(fork: &[u8], i: usize, from: usize, to: usize) -> Result<&[u8], String> {
    let len = fork.len();
    if to > len {
        return Err(format!(
            "chunk {i} of the resource fork ends at byte {to}, past the fork's {len} bytes"
        ));
    }
    if to <= from {
        return Err(format!(
            "chunk {i} of the resource fork ends at byte {to}, not after its start at {from}"
        ));
    }
    if to - from > DECMPFS_CHUNK + 1 {
        return Err(format!(
            "chunk {i} of the resource fork takes {} bytes, more than the {} of a stored \
             chunk of {DECMPFS_CHUNK} bytes",
            to - from,
            DECMPFS_CHUNK + 1
        ));
    }
    Ok(&fork[from..to])
}

/// One compressed piece of `data` to `want` bytes: zlib (3), LZVN (7),
/// LZFSE (11) or LZBITMAP (13), stored after its first byte when that is
/// 0xff (zlib, LZFSE) or 0x06 (LZVN), or has its low four bits set
/// (LZBITMAP). A stored piece of other than `want` bytes is refused,
/// so a chunk of the resource fork is checked by itself and not only by
/// the total at the end.
fn piece(kind: u32, data: &[u8], want: usize) -> Result<Vec<u8>, String> {
    let stored = match (kind, data.first()) {
        (7, Some(first)) => *first == 0x06,
        // The low four bits alone mark a stored LZBITMAP piece.
        (13, Some(first)) => first & 0x0f == 0x0f,
        (_, Some(first)) => *first == 0xff,
        (_, None) => false,
    };
    if stored {
        if data.len() - 1 != want {
            return Err(format!(
                "a stored piece holds {} bytes, not {want}",
                data.len() - 1
            ));
        }
        return Ok(data[1..].to_vec());
    }
    let out = match kind {
        3 => {
            use std::io::Read;
            let mut out = Vec::with_capacity(want);
            flate2::read::ZlibDecoder::new(data)
                .take(want as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|e| format!("decmpfs zlib: {e}"))?;
            out
        }
        7 => super::super::super::lzfse::lzvn(data, want)?,
        13 => super::super::super::lzbitmap::decode(data, want)?,
        _ => super::super::super::lzfse::decode(data, want)?,
    };
    if out.len() != want {
        return Err(format!(
            "a piece decodes to {} bytes, not {want}",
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

/// The data template of the user's system volume (FB16), from its root:
/// the tree an installer of macOS fills a new data volume from.
pub const TEMPLATE_PATH: &str = "System/Library/Templates/Data";
/// The most bytes of one file of the template, and of all of them.
pub const MAX_TEMPLATE_FILE: u64 = 1 << 30;
pub const MAX_TEMPLATE: u64 = 8 << 30;
/// `UF_COMPRESSED` of chflags(2) (XNU `bsd/sys/stat.h`): the file's data
/// is in its `com.apple.decmpfs` attribute. The composer writes the plain
/// data and clears it.
pub const UF_COMPRESSED: u32 = 0x20;

/// The data template of the system volume `system` (FB16): every
/// directory, regular file and symbolic link under [`TEMPLATE_PATH`], its
/// path from the template's root, with its permission bits, owner, group,
/// file flags and extended attributes, a directory before what it holds.
/// A compressed file is read as plain data ([`decompressed`], FB14). A
/// second name of a file is a hard link to the first. A system volume
/// with no template gives an empty tree. A node of another type (a device,
/// a socket, a pipe) is refused by its path, and so is a tree past
/// [`MAX_TEMPLATE`] bytes.
pub fn read_template(c: &Container<'_>, system: &Volume) -> Result<Vec<FileSpec>, String> {
    use super::super::volume::{S_IFDIR, S_IFLNK, S_IFMT, S_IFREG};
    let Ok(top) = system.lookup(c, TEMPLATE_PATH) else {
        return Ok(Vec::new());
    };
    if !system.inode(c, top)?.is_dir() {
        return Err(format!(
            "the system volume's {TEMPLATE_PATH} is not a directory"
        ));
    }
    let mut out = Vec::new();
    // The first path of each file, for its hard links.
    let mut seen: std::collections::HashMap<u64, String> = Default::default();
    let mut total = 0u64;
    // Depth first, each directory's entries in the tree's order.
    let mut stack: Vec<(u64, String)> = vec![(top, String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut below = Vec::new();
        for (name, id) in system.entries(c, dir)? {
            let path = format!("{prefix}{name}");
            let what = |e: String| format!("the data template's {path}: {e}");
            if let Some(first) = seen.get(&id) {
                out.push(FileSpec::link(&path, first));
                continue;
            }
            let inode = system.inode(c, id).map_err(what)?;
            let xattrs = system.xattrs(c, id).map_err(what)?;
            let named = |n: &[u8]| xattrs.iter().find(|(name, _)| name == n).map(|x| &x.1[..]);
            let packed = named(b"com.apple.decmpfs");
            let mut spec = match inode.mode & S_IFMT {
                S_IFDIR => {
                    below.push((id, format!("{path}/")));
                    FileSpec::dir(&path)
                }
                S_IFREG => {
                    let data = match packed {
                        Some(attr) => {
                            decompressed(attr, named(b"com.apple.ResourceFork"), MAX_TEMPLATE_FILE)
                                .map_err(what)?
                        }
                        None => {
                            let size = inode.dstream.map_or(0, |d| d.0);
                            if size > MAX_TEMPLATE_FILE {
                                return Err(what(format!("a file of {size} bytes")));
                            }
                            system.read_file(c, id).map_err(what)?
                        }
                    };
                    total += data.len() as u64;
                    if total > MAX_TEMPLATE {
                        return Err(format!(
                            "the system volume's {TEMPLATE_PATH} holds more than {MAX_TEMPLATE} bytes"
                        ));
                    }
                    seen.insert(id, path.clone());
                    FileSpec::with_data(&path, &data)
                }
                S_IFLNK => {
                    let target = named(SYMLINK_EA_NAME.as_bytes())
                        .map(|t| t.strip_suffix(&[0]).unwrap_or(t))
                        .and_then(|t| std::str::from_utf8(t).ok())
                        .ok_or_else(|| {
                            what("a symbolic link with no target that is text".into())
                        })?;
                    FileSpec::symlink(&path, target)
                }
                other => {
                    return Err(what(format!(
                        "a node of the type {other:#o}, which the composer does not write"
                    )));
                }
            };
            spec.mode = inode.mode & 0o7777;
            spec.owner = inode.owner;
            spec.group = inode.group;
            spec.bsd_flags = inode.bsd_flags;
            if packed.is_some() {
                spec.bsd_flags &= !UF_COMPRESSED;
            }
            for (name, value) in &xattrs {
                let name = std::str::from_utf8(name)
                    .map_err(|_| what("an extended attribute whose name is not text".into()))?;
                // The target of a symbolic link is the spec's kind, and a
                // compressed file's two attributes are its data.
                let own = name == SYMLINK_EA_NAME
                    || (packed.is_some()
                        && (name == "com.apple.decmpfs" || name == "com.apple.ResourceFork"));
                if !own {
                    spec.xattrs.push(XattrSpec::new(name, value));
                }
            }
            out.push(spec);
        }
        // The stack gives the last first: push in reverse to keep the order.
        stack.extend(below.into_iter().rev());
    }
    Ok(out)
}

/// The tree of the data volume with no data template ([`data_files_from`]).
pub fn data_files(firmlinks: &[Firmlink], agent: &[u8]) -> Result<Vec<FileSpec>, String> {
    data_files_from(firmlinks, agent, Vec::new())
}

/// The tree of the data volume (FB2, FB4, FB16): the data template
/// `template` of the system volume as [`read_template`] gives it, then
/// what it lacks of every firmlink target and the directories above it,
/// of the directories of the agent, of its launch description and of the
/// description's log file ([`LOG_DIR`]), and the agent and its launch
/// description under the firmlinks that cover them. Directories come
/// before what they hold. A template that holds a file where the composer
/// needs a directory, or anything at the agent's two paths, is refused by
/// the path.
pub fn data_files_from(
    firmlinks: &[Firmlink],
    agent: &[u8],
    template: Vec<FileSpec>,
) -> Result<Vec<FileSpec>, String> {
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
    add_dirs(&data_path(firmlinks, LOG_DIR)?, true);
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
    // What the template holds, by path: a directory, or something else.
    let held: std::collections::HashMap<Vec<String>, bool> = template
        .iter()
        .map(|f| {
            (
                f.path.split('/').map(str::to_string).collect(),
                f.kind == super::files::FileKind::Dir,
            )
        })
        .collect();
    for at in [&agent_at, &launch_at] {
        if held.contains_key(&at.split('/').map(str::to_string).collect::<Vec<_>>()) {
            return Err(format!(
                "the data template holds {at}, where the agent's files go"
            ));
        }
    }
    let mut files = template;
    for d in &dirs {
        match held.get(d) {
            Some(true) => {}
            Some(false) => {
                return Err(format!(
                    "the data template holds {} and it is no directory, where the composer needs one",
                    d.join("/")
                ));
            }
            None => files.push(owned(FileSpec::dir(&d.join("/")), 0o755)),
        }
    }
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
    data_volume_from(name, uuid, group, firmlinks, agent, Vec::new())
}

/// The data volume of the group `group` (FB3), holding
/// [`data_files_from`] of the data template `template`.
pub fn data_volume_from(
    name: &str,
    uuid: [u8; 16],
    group: [u8; 16],
    firmlinks: &[Firmlink],
    agent: &[u8],
    template: Vec<FileSpec>,
) -> Result<VolumeSpec, String> {
    Ok(VolumeSpec {
        case_insensitive: true,
        normalization_insensitive: false,
        group: Some(group),
        files: data_files_from(firmlinks, agent, template)?,
        ..VolumeSpec::new(name, APFS_VOL_ROLE_DATA, uuid)
    })
}

/// The empty VM volume (FB5).
pub fn vm_volume(name: &str, uuid: [u8; 16]) -> VolumeSpec {
    VolumeSpec {
        case_insensitive: true,
        normalization_insensitive: false,
        ..VolumeSpec::new(name, APFS_VOL_ROLE_VM, uuid)
    }
}
