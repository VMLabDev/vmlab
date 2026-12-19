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
//! What [`compose`] writes ([`Disk`]): a GPT with one APFS partition
//! ([`super::gpt`]) that the container fills; the container with its space
//! manager, object maps and reaper ([`super`]); the user's system volume in
//! place, every block at its own address with its own bytes
//! ([`super::inplace`]), with the snapshots it brings; the data volume with
//! the firmlink targets, the agent and its launch description, the Preboot
//! volume with the boot objects, and the empty VM volume
//! ([`super::content`]).
//!
//! What a first boot expects of a disk that no installer made is in no text
//! (B6b). Each choice the composer makes is a line of
//! [`super::content::FIRST_BOOT`]: FB11 to FB13 here, open until a boot
//! answers MU14, MU17, MU20 and MU22.

use super::super::super::udif::{self, Udif};
use super::super::container::{Container, NX_MAGIC};
use super::super::volume::{self as rvolume, APFS_VOL_ROLE_SYSTEM};
use super::super::{Source, Window};
use super::content::{
    BootObject, Firmlink, ReadObject, data_volume, preboot_volume, read_firmlinks, vm_volume,
};
use super::gpt::{self, APFS_TYPE, DiskSpec};
use super::inplace::{self, Composed, InPlace};
use super::{ContainerSpec, Image};

/// The sector of the composed disk: the ANS2's namespace has 4096 bytes
/// (FB13).
pub const SECTOR: u32 = 4096;
/// The name of the disk's one partition (FB13).
pub const PARTITION_NAME: &str = "Container";
/// The names of the volumes the composer writes (FB13, *from memory*): the
/// data volume is named after the system volume.
pub const DATA_SUFFIX: &str = " - Data";
pub const PREBOOT_NAME: &str = "Preboot";
pub const VM_NAME: &str = "VM";

/// The identifiers of what the composer makes.
#[derive(Clone, Copy, Debug)]
pub struct Uuids {
    pub disk: [u8; 16],
    pub partition: [u8; 16],
    pub container: [u8; 16],
    pub data: [u8; 16],
    pub preboot: [u8; 16],
    pub vm: [u8; 16],
    /// The group the Preboot volume's directory is named by when the system
    /// volume names none (FB12).
    pub group: [u8; 16],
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootVolume {
    /// `apfs_vol_uuid` of the system volume (page 52 of the reference).
    pub uuid: [u8; 16],
    /// The group the system volume names, `None` when it names none.
    pub group: Option<[u8; 16]>,
}

/// The byte offset of `apfs_vol_uuid` in a volume superblock (pages 51 and
/// 52 of the reference).
const VOL_UUID: std::ops::Range<usize> = 240..256;

/// The system volume of the disk in `src`, a raw container or a disk with
/// one APFS partition: the one volume of the system role, as the composer
/// keeps one. A disk with no container, or with none or several volumes
/// of that role, is refused by name.
pub fn boot_volume(src: &dyn Source) -> Result<BootVolume, String> {
    let (offset, len) = locate(src)?;
    let part = Window {
        inner: src,
        offset,
        len,
    };
    let c = Container::open(&part)?;
    let mut systems = Vec::new();
    for v in rvolume::volumes(&c)? {
        let v = v?;
        if v.sb.role == APFS_VOL_ROLE_SYSTEM {
            systems.push(v);
        }
    }
    let [system] = systems.as_slice() else {
        return Err(format!(
            "the container has {} volumes of the system role, and a boot names one",
            systems.len()
        ));
    };
    let block = c.block(system.addr)?;
    let uuid = block
        .get(VOL_UUID)
        .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
        .ok_or("the superblock of the system volume is short")?;
    let group = system.sb.volume_group_id;
    Ok(BootVolume {
        uuid,
        group: (group != [0; 16]).then_some(group),
    })
}

/// The composed disk: the GPT, and the container in its partition.
pub struct Disk<'s> {
    pub gpt: Image,
    /// The byte offset of the container.
    pub offset: u64,
    pub container: Composed<'s>,
    /// The system volume as it is kept.
    pub system: InPlace,
    /// The group the data volume is in, `None` when the system volume names
    /// none (O53), and the group the Preboot volume's directory is named by.
    pub data_group: Option<[u8; 16]>,
    pub preboot_group: [u8; 16],
    /// The firmlinks the data volume was made from.
    pub firmlinks: Vec<Firmlink>,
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
    let kept = inplace::find(&c, system)?;

    // The data volume joins the group the kept superblock names, and no
    // other (O53); the Preboot volume's directory is named by that group,
    // or by the composer's own when there is none (FB12).
    let data_group = kept.group;
    let preboot_group = kept.group.unwrap_or(inputs.uuids.group);
    let mut data = data_volume(
        &format!("{}{DATA_SUFFIX}", kept.name),
        inputs.uuids.data,
        preboot_group,
        &firmlinks,
        inputs.agent,
    )?;
    data.group = data_group;
    let preboot = preboot_volume(
        PREBOOT_NAME,
        inputs.uuids.preboot,
        preboot_group,
        &inputs.boot_objects,
        read,
    )?;
    let vm = vm_volume(VM_NAME, inputs.uuids.vm);

    let bs = kept.block_size;
    let room = gpt::room(SECTOR, inputs.size, bs)?;
    let spec = ContainerSpec {
        block_size: bs,
        block_count: room / u64::from(bs),
        uuid: inputs.uuids.container,
        volumes: vec![data, preboot, vm],
        time: inputs.time,
    };
    let container = inplace::compose(&spec, inputs.container, &kept)?;
    let (gpt, offset) = gpt::compose(
        &DiskSpec {
            sector: SECTOR,
            size: inputs.size,
            disk_guid: inputs.uuids.disk,
            partition_guid: inputs.uuids.partition,
            name: PARTITION_NAME.to_string(),
        },
        &Image::new(room),
        bs,
    )?;
    Ok(Disk {
        gpt,
        offset,
        container,
        system: kept,
        data_group,
        preboot_group,
        firmlinks,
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
