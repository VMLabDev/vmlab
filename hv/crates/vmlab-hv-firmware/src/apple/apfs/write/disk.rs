//! The disk composer of B6b (MN20; card MC12c-c): one call that builds the
//! whole disk of a macOS machine from its inputs, with the parts of the
//! writer that cards MC12b1 to MC12d-w2 and MC12c-w4 built.
//!
//! The inputs ([`Inputs`]):
//!
//! - **the user's container**, the one that holds the system volume, which
//!   [`user_container`] finds in the user's image: a raw APFS container, or
//!   a disk with a GPT and one APFS partition, as the restore image's `OS`
//!   image holds it (MU18, `MC2-REPORT.md`), either of them raw or inside a
//!   UDIF disk image (`koly`), the form of that image, which
//!   `apple::udif` reads (card MC12-u);
//! - **the list of the folders the system volume links to**, its
//!   firmlinks: given, or read from the system volume (FB1);
//! - **the boot objects of the Preboot volume**, a list of paths and the
//!   names of the files of the user's image they are, read through the
//!   caller's reader (RA1, FB8, FB9);
//! - **the agent** of MC13, whose launch description is the composer's own
//!   ([`super::content::LAUNCH_DESCRIPTION`]);
//! - the size of the disk, its sector, the identifiers and the time.
//!
//! What [`compose`] writes ([`Disk`]): a GPT with an APFS partition
//! ([`super::gpt`]) that the container fills, and after it the partition
//! of the iSC container with its three volumes (card MC12e, stop S15),
//! empty but for the SEP firmware on the first ([`SEP_FIRMWARE_PATH`],
//! card MC12g, stop S17); the container with its space
//! manager, object maps and reaper ([`super`]); the user's system volume
//! made again, sealed and with one snapshot, its records the user's and
//! every block of its file data at its own address with its own bytes,
//! but a compressed file written as plain data
//! ([`super::reseal`]; card MC12d, #2787, stops S9 and S11); the data volume with
//! the data template of the system volume (card MC12j, #2831, stop S25),
//! the firmlink targets, the agent and its launch description, the Preboot
//! volume with the boot objects, and the empty VM volume
//! ([`super::content`]).
//!
//! What the boot stage reads back from the disk at each start
//! ([`boot_volume`]): the system volume's identifier, and what the kernel
//! needs to authenticate the root ([`RootAuth`]).
//!
//! What a first boot expects of a disk that no installer made is in no text
//! (B6b). Each choice the composer makes is a line of
//! [`super::content::FIRST_BOOT`]: FB11 to FB13 here, open until a boot
//! answers MU14, MU17, MU20 and MU22.

use sha2::{Digest, Sha384};

use super::super::super::udif::{self, Udif};
use super::super::super::{boot_set, im4p};
use super::super::container::{Container, NX_MAGIC};
use super::super::volume::{
    self as rvolume, APFS_VOL_ROLE_HARDWARE, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_SYSTEM,
    APFS_VOL_ROLE_XART, Volume,
};
use super::super::{Source, Window};
use super::added::{Added, AddedData, CACHE_DIR, DRIVERKIT_CACHE_DIR, files_of};
use super::content::{
    BOARD_TICKET, BootObject, Cryptexes, Firmlink, RESTORE_DIR, ReadObject, cryptex_files,
    data_volume_from, group_dir, preboot_volume, read_firmlinks, read_template, vm_volume,
};
use super::files::FileSpec;
use super::gpt::{self, APFS_TYPE, DiskSpec};
use super::inplace::{Composed, Made};
use super::outside::Outside;
use super::{ContainerSpec, Image, VolumeSpec, reseal};

/// The sector of the composed disk: the ANS2's namespace has 4096 bytes
/// (FB13).
pub const SECTOR: u32 = 4096;
/// The name of the disk's APFS partition (FB13).
pub const PARTITION_NAME: &str = "Container";
/// The names of the volumes the composer writes (FB13, *from memory*): the
/// data volume is named after the system volume.
pub const DATA_SUFFIX: &str = " - Data";
pub const PREBOOT_NAME: &str = "Preboot";
pub const VM_NAME: &str = "VM";
/// The second partition and its container (card MC12e, stop S15, design
/// D4): the disk of an M1 Mac has an iSC container beside the main one,
/// and the guest's mount task at its start mounts the xART volume of it
/// and ends the start without it. The composer writes the container with
/// its three volumes ([`isc_container`]). Its size gives it room for three
/// volumes by the rule of page 32.
pub const ISC_PARTITION_NAME: &str = "iBootSystemContainer";
pub const ISC_PREBOOT_NAME: &str = "iSCPreboot";
pub const ISC_XART_NAME: &str = "xART";
pub const ISC_HARDWARE_NAME: &str = "Hardware";
pub const ISC_SIZE: u64 = (1 << 30) + (1 << 20);
/// The SEP firmware on the `iSCPreboot` volume (card MC12g, #2814, stop
/// S17, measured by a boot in MC12f: the guest's boot task of data
/// protection opens this path there to load the firmware into the SEP;
/// T1, "Introduction to Apple Silicon": the firmware is kept on the iSC
/// container).
pub const SEP_FIRMWARE_PATH: &str = "SFR/current/sep-firmware.img4";

/// The identifiers of what the composer makes.
#[derive(Clone, Copy, Debug)]
pub struct Uuids {
    pub disk: [u8; 16],
    pub partition: [u8; 16],
    pub container: [u8; 16],
    pub data: [u8; 16],
    pub preboot: [u8; 16],
    pub vm: [u8; 16],
    pub isc: IscUuids,
}

/// The identifiers of the iSC partition, its container and its volumes.
#[derive(Clone, Copy, Debug)]
pub struct IscUuids {
    pub partition: [u8; 16],
    pub container: [u8; 16],
    pub preboot: [u8; 16],
    pub xart: [u8; 16],
    pub hardware: [u8; 16],
}

/// The volume whose identifier names the group of the system and the data
/// volume (FB12), and so the group's directory of the Preboot volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    /// The system volume, as the disks of macOS 13.5 have it.
    #[default]
    System,
    /// The data volume, as on a Mac (card #3262, stop G1610).
    Data,
}

/// What the disk is made of.
pub struct Inputs<'a> {
    /// The user's container, as [`user_container`] finds it in the user's
    /// image.
    pub container: &'a dyn Source,
    /// The firmlinks of the system volume; `None` reads them from it (FB1).
    pub firmlinks: Option<Vec<Firmlink>>,
    /// The boot objects of the Preboot volume (FB8, FB9).
    pub boot_objects: Vec<BootObject>,
    /// The agent binary.
    pub agent: &'a [u8],
    /// The container of the user's OS cryptex image, whose dyld shared
    /// cache the system volume gains ([`super::added`]; card MC12e, stop
    /// S13); `None` for a system volume that holds its own, and where the
    /// guest attaches the cryptex ([`Self::cryptexes`]).
    pub cryptex: Option<&'a dyn Source>,
    /// The two cryptexes with the ticket of the board, for the Preboot
    /// volume (FB17); `None` for a user's image without the ticket.
    pub cryptexes: Option<Cryptexes<'a>>,
    /// The name of the SEP firmware member of the user's image, read
    /// through the caller's reader: the `iSCPreboot` volume holds it as
    /// [`SEP_FIRMWARE_PATH`] (card MC12g, stop S17). `None` leaves the
    /// volume empty.
    pub sep_firmware: Option<String>,
    /// The volume whose identifier names the volume group when the user's
    /// system volume names none (FB12).
    pub group: GroupBy,
    /// The disk's size in bytes.
    pub size: u64,
    pub uuids: Uuids,
    /// Every timestamp the writer sets, in nanoseconds since 1970.
    pub time: u64,
}

/// The user's container as [`user_container`] finds it: a window onto the
/// user's image, or onto the disk inside it when the image is a UDIF disk
/// image.
pub struct UserContainer<'a> {
    image: UserImage<'a>,
    /// The byte offset and length of the container in the disk.
    pub offset: u64,
    pub len: u64,
}

/// The disk the container is in.
enum UserImage<'a> {
    Plain(&'a dyn Source),
    Udif(Box<Udif<'a>>),
}

impl UserContainer<'_> {
    fn disk(&self) -> &dyn Source {
        match &self.image {
            UserImage::Plain(s) => *s,
            UserImage::Udif(u) => u.as_ref(),
        }
    }

    /// The UDIF image the container was read through, when it was.
    pub fn udif(&self) -> Option<&Udif<'_>> {
        match &self.image {
            UserImage::Plain(_) => None,
            UserImage::Udif(u) => Some(u),
        }
    }
}

impl Source for UserContainer<'_> {
    fn size(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        Window {
            inner: self.disk(),
            offset: self.offset,
            len: self.len,
        }
        .read_at(offset, buf)
    }
}

/// The container of the user's image: the whole source when it is a raw
/// container, the one APFS partition of a GPT disk (sectors of 512 or 4096
/// bytes), either of them inside a UDIF disk image (`koly`, the form of the
/// restore image's `OS` member, MU18) read through [`udif`], and a refusal
/// by name for anything else.
pub fn user_container<'a>(src: &'a dyn Source) -> Result<UserContainer<'a>, String> {
    if udif::is_udif(src)? {
        let image = Udif::open(src).map_err(|e| format!("the user's UDIF disk image: {e}"))?;
        let (offset, len) =
            locate(&image).map_err(|e| format!("the disk in the user's UDIF image: {e}"))?;
        return Ok(UserContainer {
            image: UserImage::Udif(Box::new(image)),
            offset,
            len,
        });
    }
    let (offset, len) = locate(src).map_err(|e| format!("the user's image: {e}"))?;
    Ok(UserContainer {
        image: UserImage::Plain(src),
        offset,
        len,
    })
}

/// Where the container is in `src`: its byte offset and length.
fn locate(src: &dyn Source) -> Result<(u64, u64), String> {
    let size = src.size();
    if size >= 36 {
        let mut magic = [0u8; 4];
        src.read_at(32, &mut magic)?;
        if u32::from_le_bytes(magic) == NX_MAGIC {
            return Ok((0, size));
        }
    }
    let mut why = Vec::new();
    for sector in [512u32, 4096] {
        match gpt::partitions(src, sector) {
            Ok(parts) => {
                let apfs: Vec<_> = parts.iter().filter(|p| p.type_guid == APFS_TYPE).collect();
                match apfs.as_slice() {
                    [p] => return Ok((p.offset(sector), p.len(sector))),
                    [] => why.push(format!("its GPT of {sector}-byte sectors has no APFS partition")),
                    _ => why.push(format!(
                        "its GPT of {sector}-byte sectors has {} APFS partitions, and the composer takes one",
                        apfs.len()
                    )),
                }
            }
            Err(e) => why.push(format!("as a GPT of {sector}-byte sectors: {e}")),
        }
    }
    Err(format!(
        "neither an APFS container nor a disk with one APFS partition: {}",
        why.join("; ")
    ))
}

/// The volume a boot stage names as the root in `/chosen` (`boot-uuid`),
/// as [`boot_volume`] finds it on a disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootVolume {
    /// `apfs_vol_uuid` of the system volume (page 52 of the reference).
    pub uuid: [u8; 16],
    /// The group the system volume names, `None` when it names none.
    pub group: Option<[u8; 16]>,
    /// What the kernel authenticates the root with, or why the disk gives
    /// none.
    pub auth: Result<RootAuth, String>,
    /// The SHA-384 of the board's cryptex ticket ([`BOARD_TICKET`]) in the
    /// group's directory of the Preboot volume, or why the search or read
    /// failed. `None` for a disk without the ticket (card #3100).
    pub ticket: Option<Result<[u8; TICKET_HASH], String>>,
}

impl BootVolume {
    /// The identifier that `boot-uuid` and `apfs-preboot-uuid` of `/chosen`
    /// have: the group of the volume, as on a Mac (card #3262, stop G1610),
    /// and the volume's own where it is in no group. The loader of the
    /// first process opens the directory of the Preboot volume by it.
    pub fn chosen_uuid(&self) -> [u8; 16] {
        self.group.unwrap_or(self.uuid)
    }
}

/// The size of the hash of a cryptex ticket: a SHA-384 digest.
pub const TICKET_HASH: usize = 48;

/// What a boot stage hands the kernel so that it authenticates the root
/// (card MC12d, #2787, stop S9; measured by boots of the 13.5 kernel, see
/// MC12d of `MC6-REPORT.md`): the two properties without which the kernel
/// mounts no root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootAuth {
    /// `root-snapshot-name` of `/chosen`: the snapshot the kernel roots
    /// from, the newest of the system volume.
    pub snapshot: String,
    /// `system-volume-auth-blob` of `/chosen/secure-boot-hashes`: the
    /// payload of the restore image's root hash file with the root hash of
    /// the volume on this disk in its first slot ([`auth_blob`]).
    pub blob: Vec<u8>,
}

/// The directory of the restore image that holds the root hash files, and
/// the end of their names (names of the restore image's listing).
pub const ROOT_HASH_DIR: &str = "Firmware";
pub const ROOT_HASH_SUFFIX: &str = ".root_hash";

/// The path in the restore image of the root hash file of the image
/// `os_member`, which holds the system volume.
pub fn root_hash_member(os_member: &str) -> String {
    format!("{ROOT_HASH_DIR}/{os_member}{ROOT_HASH_SUFFIX}")
}

/// The layout of a root hash file's payload, measured on the user's
/// restore image by card MC12d (sizes and offsets only): a header of 16
/// bytes, then slots of 64 bytes, each a hash from its start. The kernel's
/// driver checks the header and compares the first slot with the root hash
/// of the volume.
pub const BLOB_HEADER: usize = 16;
pub const BLOB_SLOT: usize = 64;

/// The blob of [`RootAuth`]: `payload`, the payload of the root hash file
/// of the user's image, with its header kept, `root_hash` in the first
/// slot and zeros behind it. The header is the user's file's, read at each
/// start: no byte of it is in this repository (C2).
pub fn auth_blob(payload: &[u8], root_hash: &[u8]) -> Result<Vec<u8>, String> {
    if root_hash.is_empty() || root_hash.len() > BLOB_SLOT {
        return Err(format!(
            "a root hash of {} bytes does not fit a slot of {BLOB_SLOT}",
            root_hash.len()
        ));
    }
    if payload.len() < BLOB_HEADER + BLOB_SLOT {
        return Err(format!(
            "the payload of the root hash file has {} bytes, fewer than a header and one slot ({})",
            payload.len(),
            BLOB_HEADER + BLOB_SLOT
        ));
    }
    let mut blob = vec![0; payload.len()];
    blob[..BLOB_HEADER].copy_from_slice(&payload[..BLOB_HEADER]);
    blob[BLOB_HEADER..BLOB_HEADER + root_hash.len()].copy_from_slice(root_hash);
    Ok(blob)
}

/// [`RootAuth`] of the system volume `system` among `volumes` of `c`: the
/// volume is sealed and has a snapshot, and the Preboot volume holds one
/// root hash file of the restore image under [`RESTORE_DIR`] of one of its
/// directories. Anything else is refused by name.
fn root_auth(c: &Container<'_>, system: &Volume, volumes: &[Volume]) -> Result<RootAuth, String> {
    if !system.sb.sealed() {
        return Err("the system volume is not sealed".into());
    }
    let root_hash = system
        .integrity(c)?
        .root_hash
        .ok_or("the integrity metadata of the system volume holds no root hash")?;
    let snapshot = system
        .snapshots(c)?
        .pop()
        .ok_or("the system volume has no snapshot")?
        .name;
    let mut files = Vec::new();
    for pre in volumes
        .iter()
        .filter(|v| v.sb.role == APFS_VOL_ROLE_PREBOOT)
    {
        for (top, _) in pre.entries(c, pre.root_dir(c))? {
            let dir = format!("{top}/{RESTORE_DIR}/{ROOT_HASH_DIR}");
            let Ok(dir) = pre.lookup(c, &dir) else {
                continue;
            };
            for (name, id) in pre.entries(c, dir)? {
                if name.ends_with(ROOT_HASH_SUFFIX) {
                    files.push(pre.read_file(c, id)?);
                }
            }
        }
    }
    let [file] = files.as_slice() else {
        return Err(format!(
            "the Preboot volume holds {} root hash files, and the boot stage takes the header of one",
            files.len()
        ));
    };
    let parsed = im4p::parse(file).map_err(|e| format!("the root hash file: {e}"))?;
    Ok(RootAuth {
        snapshot,
        blob: auth_blob(parsed.payload, &root_hash)?,
    })
}

/// A dangling directory entry would otherwise look like an empty folder.
fn ticket_inode(c: &Container<'_>, pre: &Volume, path: &str) -> Result<Option<u64>, String> {
    let mut dir = pre.root_dir(c);
    for part in path.split('/') {
        if !pre.inode(c, dir)?.is_dir() {
            return Err("expected a directory".into());
        }
        let Some(id) = pre.find_child(c, dir, part)? else {
            return Ok(None);
        };
        dir = id;
    }
    Ok(Some(dir))
}

/// [`BootVolume::ticket`]: the hash of the ticket file of the volume group
/// `group`, computed from the file.
fn board_ticket(
    c: &Container<'_>,
    volumes: &[Volume],
    group: [u8; 16],
) -> Option<Result<[u8; TICKET_HASH], String>> {
    let path = format!("{}/{BOARD_TICKET}", group_dir(group));
    // Keep searching other Preboot volumes. The VMM logs the error once,
    // so never pass through reader errors that can include the group name.
    let mut failure = None;
    for pre in volumes
        .iter()
        .filter(|v| v.sb.role == APFS_VOL_ROLE_PREBOOT)
    {
        match ticket_inode(c, pre, &path) {
            Ok(None) => continue,
            Err(_) => failure = Some(Err("cannot read a Preboot directory".into())),
            Ok(Some(id)) => {
                return Some(match pre.read_file(c, id) {
                    Err(_) => Err("cannot read the Preboot ticket file".into()),
                    Ok(file) if file.is_empty() => Err("the ticket file is empty".into()),
                    Ok(file) => Ok(Sha384::digest(&file).into()),
                });
            }
        }
    }
    failure
}

/// The byte offset of `apfs_vol_uuid` in a volume superblock (pages 51 and
/// 52 of the reference).
const VOL_UUID: std::ops::Range<usize> = 240..256;

/// An empty disk is routine. A volume that cannot be opened needs a
/// warning, without passing on any identifiers from the reader.
#[derive(Debug, thiserror::Error)]
pub enum BootVolumeError {
    #[error("{0}")]
    NoRoot(String),
    #[error("cannot read an APFS volume")]
    UnreadableVolume,
}

/// The system volume of the disk in `src`, a raw container or a disk with
/// one APFS partition: the one volume of the system role, as the composer
/// keeps one. A disk with no container, or with none or several volumes
/// of that role, is refused by name.
pub fn boot_volume(src: &dyn Source) -> Result<BootVolume, BootVolumeError> {
    use BootVolumeError::{NoRoot, UnreadableVolume};

    let (offset, len) = locate(src).map_err(NoRoot)?;
    let part = Window {
        inner: src,
        offset,
        len,
    };
    let c = Container::open(&part).map_err(|_| UnreadableVolume)?;
    let mut all = Vec::new();
    for v in rvolume::volumes(&c).map_err(|_| UnreadableVolume)? {
        all.push(v.map_err(|_| UnreadableVolume)?);
    }
    let systems: Vec<&Volume> = all
        .iter()
        .filter(|v| v.sb.role == APFS_VOL_ROLE_SYSTEM)
        .collect();
    let [system] = systems.as_slice() else {
        return Err(NoRoot(format!(
            "the container has {} volumes of the system role, and a boot names one",
            systems.len()
        )));
    };
    let block = c.block(system.addr).map_err(|_| UnreadableVolume)?;
    let uuid = block
        .get(VOL_UUID)
        .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
        .ok_or(UnreadableVolume)?;
    let group = system.sb.volume_group_id;
    let group = (group != [0; 16]).then_some(group);
    Ok(BootVolume {
        uuid,
        group,
        auth: root_auth(&c, system, &all),
        ticket: board_ticket(&c, &all, group.unwrap_or(uuid)),
    })
}

/// The files of the dyld shared caches in the cryptex's container `cc`:
/// those of [`CACHE_DIR`] of its one volume, then those of
/// [`DRIVERKIT_CACHE_DIR`] where the volume has that directory (card
/// #2852, stop S31), and the names of the files there that are left out,
/// with a note for a cryptex without the second directory. A container
/// with no volume, or with several, is refused by their count.
fn cache_of<'a, 's>(
    cc: &'a Container<'s>,
    time: u64,
) -> Result<(Added<'a, 's>, Vec<String>), String> {
    let mut volumes = Vec::new();
    for v in rvolume::volumes(cc)? {
        volumes.push(v.map_err(|e| format!("the OS cryptex: {e}"))?);
    }
    let [v] = volumes.as_slice() else {
        return Err(format!(
            "the container of the OS cryptex has {} volumes, and the composer reads the dyld shared cache of one",
            volumes.len()
        ));
    };
    let (mut files, mut left_out) =
        files_of(cc, v, CACHE_DIR).map_err(|e| format!("the OS cryptex: {e}"))?;
    if files.is_empty() {
        return Err(format!(
            "the OS cryptex: volume {} has no file in {CACHE_DIR} that the composer reads{}",
            v.sb.volname,
            if left_out.is_empty() {
                String::new()
            } else {
                format!("; left out: {}", left_out.join(", "))
            }
        ));
    }
    if v.lookup(cc, DRIVERKIT_CACHE_DIR).is_ok() {
        let (more, more_left_out) =
            files_of(cc, v, DRIVERKIT_CACHE_DIR).map_err(|e| format!("the OS cryptex: {e}"))?;
        files.extend(more);
        left_out.extend(more_left_out);
    } else {
        left_out.push(format!("{DRIVERKIT_CACHE_DIR} (not in the cryptex)"));
    }
    Ok((Added { c: cc, files, time }, left_out))
}

/// The system volume of a composed disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System {
    pub name: String,
    pub uuid: [u8; 16],
    /// The name of its one snapshot, which the kernel roots from.
    pub snapshot: String,
    /// The blocks of its file data, at the addresses the user's container
    /// has them: (first block, count), sorted.
    pub kept: Vec<(u64, u64)>,
    /// The files of the dyld shared caches it gained from the OS cryptex,
    /// each by its name and its size in bytes, a file of the DriverKit
    /// cache by its path ([`super::added::AddedFile::shown`]); empty
    /// without a cryptex.
    pub cache: Vec<(String, u64)>,
    /// The files of the cryptex's cache directories that it did not gain,
    /// each by its name and the reason ([`super::added::files_of`]).
    pub cache_left_out: Vec<String>,
}

/// The composed disk: the GPT, and the container in its partition.
pub struct Disk<'s> {
    pub gpt: Image,
    /// The byte offset of the container.
    pub offset: u64,
    pub container: Composed<'s>,
    /// The byte offset of the iSC container ([`ISC_SIZE`] bytes).
    pub isc_offset: u64,
    /// The system volume as it is made again.
    pub system: System,
    /// The volume group of the system and the data volume, which the
    /// Preboot volume's directory is named by: the one the user's system
    /// volume names, or the one of [`Inputs::group`] when it names none
    /// (stop S22).
    pub group: [u8; 16],
    /// The firmlinks the data volume was made from.
    pub firmlinks: Vec<Firmlink>,
    /// How many entries of the system volume's data template the data
    /// volume holds (FB16); zero for a system volume with none.
    pub template_entries: usize,
}

/// The iSC container ([`ISC_SIZE`] bytes in blocks of `block_size`) with
/// its three volumes. `sep_firmware` is the SEP firmware member of the
/// user's image, which the `iSCPreboot` volume holds as
/// [`SEP_FIRMWARE_PATH`] in the form of [`boot_set::sep_firmware`], mode
/// 0644, owner root; with `None` the three volumes are empty.
pub fn isc_container(
    block_size: u32,
    uuids: &IscUuids,
    time: u64,
    sep_firmware: Option<&[u8]>,
) -> Result<Image, String> {
    let mut preboot = VolumeSpec::new(ISC_PREBOOT_NAME, APFS_VOL_ROLE_PREBOOT, uuids.preboot);
    if let Some(member) = sep_firmware {
        let file = boot_set::sep_firmware(member)?;
        let mut dir = String::new();
        for part in SEP_FIRMWARE_PATH.split('/') {
            if !dir.is_empty() {
                preboot.files.push(FileSpec::dir(&dir));
                dir.push('/');
            }
            dir.push_str(part);
        }
        preboot.files.push(FileSpec {
            mode: 0o644,
            ..FileSpec::with_data(SEP_FIRMWARE_PATH, &file)
        });
    }
    super::write(&ContainerSpec {
        block_size,
        block_count: ISC_SIZE / u64::from(block_size),
        uuid: uuids.container,
        volumes: vec![
            preboot,
            VolumeSpec::new(ISC_XART_NAME, APFS_VOL_ROLE_XART, uuids.xart),
            VolumeSpec::new(ISC_HARDWARE_NAME, APFS_VOL_ROLE_HARDWARE, uuids.hardware),
        ],
        time,
        crypto_sw: false,
    })
}

/// Compose the disk of `inputs`, reading each boot object through `read`.
pub fn compose<'s>(inputs: &Inputs<'s>, read: ReadObject<'_>) -> Result<Disk<'s>, String> {
    let c = Container::open(inputs.container)?;
    let mut systems = Vec::new();
    for v in rvolume::volumes(&c)? {
        let v = v?;
        if v.sb.role == APFS_VOL_ROLE_SYSTEM {
            systems.push(v);
        }
    }
    let system = match systems.as_slice() {
        [v] => v,
        [] => return Err("the user's container has no volume of the system role".to_string()),
        many => {
            return Err(format!(
                "the user's container has {} volumes of the system role ({}), and the composer keeps one",
                many.len(),
                many.iter()
                    .map(|v| v.sb.volname.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    };
    let firmlinks = match &inputs.firmlinks {
        Some(list) => list.clone(),
        None => read_firmlinks(&c, system)?,
    };
    // The system volume made again, sealed and with a snapshot (S9), its
    // compressed files kept compressed (MC12m).
    let bs = c.block_size;
    let room = gpt::room_with(SECTOR, inputs.size, bs, ISC_SIZE)?;
    // The dyld shared cache of the OS cryptex, which the system volume
    // gains (S13).
    let cryptex = inputs.cryptex.map(Container::open).transpose()?;
    let (gains, left_out) = match &cryptex {
        Some(cc) => {
            let (gains, left_out) = cache_of(cc, inputs.time)?;
            (Some(gains), left_out)
        }
        None => (None, Vec::new()),
    };
    let remade = reseal::remake(&c, system, room / u64::from(bs), gains.as_ref())?;

    // The system and the data volume are one volume group (page 59): the
    // one the user's superblock names, and where it names none, as the
    // restore image's does, a group of the composer's (card MC12i, #2825,
    // stop S22: a root in no group is no read-only system volume to the
    // guest, whose second mount phase then remounts the sealed root for
    // writing and fails). It is named by the identifier of the volume that
    // the caller chose (FB12). The loader of the first process opens the
    // directory of the Preboot volume by it (card MC12e, stop S13a).
    let mut remade = remade;
    let group = remade.volume.group.unwrap_or(match inputs.group {
        GroupBy::System => remade.volume.uuid,
        GroupBy::Data => inputs.uuids.data,
    });
    remade.volume.group = Some(group);
    // The data volume starts as the data template of the system volume
    // (FB16; card MC12j, stop S25).
    let template = read_template(&c, system)?;
    let template_entries = template.len();
    let data = data_volume_from(
        &format!("{}{DATA_SUFFIX}", remade.volume.name),
        inputs.uuids.data,
        group,
        &firmlinks,
        inputs.agent,
        template,
    )?;
    let mut preboot = preboot_volume(
        PREBOOT_NAME,
        inputs.uuids.preboot,
        group,
        &inputs.boot_objects,
        &mut *read,
    )?;
    let images = match &inputs.cryptexes {
        Some(cryptexes) => {
            let (files, images) = cryptex_files(group, cryptexes);
            preboot.files.extend(files);
            images
        }
        None => Vec::new(),
    };
    let vm = vm_volume(VM_NAME, inputs.uuids.vm);

    let system = System {
        name: remade.volume.name.clone(),
        uuid: remade.volume.uuid,
        snapshot: remade.snapshot,
        kept: remade.kept,
        cache: gains.as_ref().map_or(Vec::new(), |g| {
            g.files.iter().map(|f| (f.shown(), f.size)).collect()
        }),
        cache_left_out: left_out,
    };
    let spec = ContainerSpec {
        block_size: bs,
        block_count: room / u64::from(bs),
        uuid: inputs.uuids.container,
        volumes: vec![remade.volume, data, preboot, vm],
        time: inputs.time,
        // The container uses software cryptography (NX_CRYPTO_SW, page
        // 37): the composer writes no volume with hardware encryption, the
        // kind the internal storage of a Mac has (page 135), whose keys a
        // SEP holds (BD5). The 13.5 driver refuses the unencrypted data
        // volume of a container without the flag (card MC12j, #2831, stop
        // S23, measured by boots: with the flag alone it mounts it).
        crypto_sw: true,
    };
    // The container, and the file data of the system volume read from the
    // user's container at the same addresses; the data of the files it
    // gained, from the OS cryptex.
    let mut made: Vec<Box<dyn Made + 's>> = Vec::new();
    if let (Some(source), Some(g)) = (inputs.cryptex, &gains) {
        made.push(Box::new(AddedData::new(source, &g.files, &remade.added)?));
    }
    let image = super::write(&spec)?;
    if !images.is_empty() {
        let written = Container::open(&image)?;
        let mut volumes = Vec::new();
        for v in rvolume::volumes(&written)? {
            volumes.push(v?);
        }
        let preboot = volumes
            .iter()
            .find(|v| v.sb.role == APFS_VOL_ROLE_PREBOOT)
            .ok_or("the composed container has no Preboot volume")?;
        made.push(Box::new(Outside::new(&written, preboot, &images)?));
    }
    let container = Composed {
        image,
        source: inputs.container,
        kept: system.kept.clone(),
        block_size: bs,
        made,
    };
    // The iSC container and its three volumes (S15), the SEP firmware on
    // the first (S17).
    let sep_firmware = match &inputs.sep_firmware {
        None => None,
        Some(source) => Some(read(source)?.ok_or_else(|| {
            format!("the user's image has no {source}, the SEP firmware of the iSCPreboot volume")
        })?),
    };
    let isc = isc_container(bs, &inputs.uuids.isc, inputs.time, sep_firmware.as_deref())?;
    let ((gpt, offset), isc_offset) = gpt::compose_with(
        &DiskSpec {
            sector: SECTOR,
            size: inputs.size,
            disk_guid: inputs.uuids.disk,
            partition_guid: inputs.uuids.partition,
            name: PARTITION_NAME.to_string(),
        },
        &Image::new(room),
        bs,
        Some(&gpt::Second {
            type_guid: gpt::ISC_TYPE,
            guid: inputs.uuids.isc.partition,
            name: ISC_PARTITION_NAME,
            content: &isc,
        }),
    )?;
    Ok(Disk {
        gpt,
        offset,
        container,
        isc_offset,
        system,
        group,
        firmlinks,
        template_entries,
    })
}

impl Disk<'_> {
    /// The disk's size in bytes.
    pub fn size(&self) -> u64 {
        self.gpt.size
    }

    /// Write the disk into `file`, which becomes the disk's size: the GPT,
    /// then the container in its partition, the kept blocks copied from
    /// the user's container a run at a time.
    pub fn write_to(&self, file: &std::fs::File) -> Result<(), String> {
        self.gpt.write_to(file)?;
        self.container.write_at(file, self.offset)
    }
}

impl Source for Disk<'_> {
    fn size(&self) -> u64 {
        self.gpt.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.gpt.read_at(offset, buf)?;
        let end = offset + buf.len() as u64;
        let (from, to) = (self.offset, self.offset + self.container.image.size);
        let (a, b) = (from.max(offset), to.min(end));
        if a < b {
            self.container.read_at(
                a - from,
                &mut buf[(a - offset) as usize..(b - offset) as usize],
            )?;
        }
        Ok(())
    }
}
