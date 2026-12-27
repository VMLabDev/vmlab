//! The disk composer of B6b (MN20; card MC12c-c) end to end, on made-up
//! inputs, against the reader and the checker of MC12a: the user's image
//! as the restore image's `OS` image holds its system volume (a GPT and one
//! APFS partition, not sealed, no snapshot, no group; MU18), and the sealed
//! made-up container of [`testing`] in a group. Every byte is made up (C2).

use std::collections::HashMap;

use sha2::{Digest, Sha384};

use super::super::super::testing as apple_testing;
use super::super::super::{boot_set, im4p};
use super::super::btree;
use super::super::check;
use super::super::container::Container;
use super::super::testing::{self, HELLO};
use super::super::volume::{
    self as rvolume, APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE, APFS_VOL_ROLE_DATA,
    APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_SYSTEM, APFS_VOL_ROLE_VM, S_IFDIR, S_IFMT, Volume,
};
use super::super::{Source, Window, u64_at};
use super::content::{
    AGENT_PATH, BOARD_TICKET, BootObject, Cryptex, Cryptexes, FIRMLINKS_PATH, LAUNCH_DESCRIPTION,
    LAUNCH_PATH, group_dir, parse_firmlinks, restore_objects,
};
use super::disk::{
    BLOB_HEADER, BLOB_SLOT, BootVolume, BootVolumeError, DATA_SUFFIX, Disk, GroupBy, ISC_HARDWARE_NAME,
    ISC_PARTITION_NAME, ISC_PREBOOT_NAME, ISC_SIZE, ISC_XART_NAME, Inputs, IscUuids, PREBOOT_NAME,
    SECTOR, SEP_FIRMWARE_PATH, TICKET_HASH, Uuids, VM_NAME, auth_blob, boot_volume, compose,
    root_hash_member, user_container,
};
use super::files::{FileSpec, XattrSpec};
use super::gpt::{self, APFS_TYPE, DiskSpec};
use super::{ContainerSpec, Image, VolumeSpec, added, reseal, write};

const BS: u32 = 4096;
const TIME: u64 = 1_700_000_000_000_000_000;
/// The iSC container, and two GiB and two MiB: the main container has
/// room for four volumes (page 32).
const DISK: u64 = ISC_SIZE + (2 << 30) + (2 << 20);
const GROUP: [u8; 16] = *b"group-of-system!";

/// A made-up firmlink list of the form FB1 names.
const FIRMLINKS: &[u8] = b"/Applications\tApplications\n/Library\tLibrary\n/Users\tUsers\n\
/private\tprivate\n/usr/local\tusr/local\n";
const SYSTEM_FILE: &str = "System/Library/made-up.txt";
const SYSTEM_TEXT: &[u8] = b"a made-up file of the system volume\n";

/// The names of MC14's boot set in the restore image (FB9), each with a
/// made-up size.
const BOOT: [(&str, usize); 4] = [
    ("kernelcache.release.mac13g", 300 * 1024 + 11),
    ("Firmware/all_flash/DeviceTree.j274ap.im4p", 36 * 1024 + 5),
    ("Firmware/096-63007-081.dmg.trustcache", 21 * 1024 + 9),
    (
        "Firmware/all_flash/sep-firmware.j274.RELEASE.im4p",
        64 * 1024 + 1,
    ),
];

fn bytes(seed: &str, len: usize) -> Vec<u8> {
    let s = seed
        .bytes()
        .fold(11u32, |h, b| h.wrapping_mul(31) ^ u32::from(b));
    (0..len as u32)
        .map(|i| (i.wrapping_add(s).wrapping_mul(2_654_435_761) >> 9) as u8)
        .collect()
}

fn agent() -> Vec<u8> {
    bytes("agent", 90 * 1024 + 3)
}

/// The image that holds the system volume, by its name in the restore
/// image, and the made-up payload of its root hash file: a header and
/// three slots, the sizes card MC12d measured ([`disk::BLOB_HEADER`]).
const OS_MEMBER: &str = "096-63007-081.dmg";
fn root_hash_payload() -> Vec<u8> {
    bytes("root hash", BLOB_HEADER + 3 * BLOB_SLOT)
}

fn files() -> HashMap<String, Vec<u8>> {
    let mut files: HashMap<String, Vec<u8>> = BOOT
        .iter()
        .map(|(n, l)| (n.to_string(), bytes(n, *l)))
        .collect();
    files.insert(
        root_hash_member(OS_MEMBER),
        apple_testing::im4p("isys", &root_hash_payload(), None),
    );
    files
}

fn objects() -> Vec<BootObject> {
    let root_hash = root_hash_member(OS_MEMBER);
    restore_objects(
        BOOT.iter()
            .map(|(n, _)| *n)
            .chain(std::iter::once(root_hash.as_str())),
    )
}

/// What a boot stage hands the kernel for the root of the composed disk in
/// `part`: the name of the system volume's snapshot, and the made-up
/// file's header with the root hash of the volume on the disk in the first
/// slot, zeros behind it.
fn authenticates(part: &dyn Source, d: &Disk<'_>) {
    let c = Container::open(part).unwrap();
    let vols = volumes(&c);
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    let hash = sys.integrity(&c).unwrap().root_hash.unwrap();
    assert_eq!(hash.len(), 32);
    let auth = boot_volume(part).unwrap().auth.unwrap();
    assert_eq!(auth.snapshot, d.system.snapshot);
    let payload = root_hash_payload();
    assert_eq!(auth.blob.len(), payload.len());
    assert_eq!(auth.blob[..BLOB_HEADER], payload[..BLOB_HEADER]);
    assert_eq!(auth.blob[BLOB_HEADER..BLOB_HEADER + 32], hash);
    assert!(auth.blob[BLOB_HEADER + 32..].iter().all(|b| *b == 0));
}

fn uuids() -> Uuids {
    Uuids {
        disk: [0xd1; 16],
        partition: [0xa1; 16],
        container: *b"made-up-composed",
        data: [2; 16],
        preboot: [4; 16],
        vm: [3; 16],
        isc: IscUuids {
            partition: [0xa2; 16],
            container: *b"made-up-isc-cont",
            preboot: [5; 16],
            xart: [6; 16],
            hardware: [7; 16],
        },
    }
}

/// The user's image in the form of the restore image's `OS` (MU18): a GPT
/// disk of 512-byte sectors whose one APFS partition holds a container of
/// the system volume alone, not sealed, in no group, with its firmlinks.
fn os_image() -> Image {
    os_image_with(Vec::new())
}

/// The stand-in names of the two attributes of a compressed file, and
/// their names.
const STAND_INS: [(&[u8], &[u8]); 2] = [
    (b"com.apple.decmpfX", b"com.apple.decmpfs"),
    (b"com.apple.ResourceForX", b"com.apple.ResourceFork"),
];

/// The writer writes no attribute of a compressed file (O47): a test
/// writes them under stand-in names of the same length and order, and
/// this gives the records of `container` their names, each changed block
/// with its checksum made again.
fn name_attributes(container: &mut Image) {
    for piece in container.pieces.values_mut() {
        for block in piece.chunks_mut(BS as usize) {
            let mut changed = false;
            for (stand_in, name) in STAND_INS {
                while let Some(at) = block.windows(stand_in.len()).position(|w| w == stand_in) {
                    block[at..at + name.len()].copy_from_slice(name);
                    changed = true;
                }
            }
            if changed {
                super::super::object::seal_checksum(block);
            }
        }
    }
}

/// [`os_image`] with the files `extra` on its system volume.
fn os_image_with(extra: Vec<FileSpec>) -> Image {
    let mut files = vec![
        FileSpec::dir("System"),
        FileSpec::dir("System/Library"),
        FileSpec::with_data(SYSTEM_FILE, SYSTEM_TEXT),
        FileSpec::dir("usr"),
        FileSpec::dir("usr/share"),
        FileSpec::with_data(FIRMLINKS_PATH, FIRMLINKS),
    ];
    files.extend(extra);
    let system = VolumeSpec {
        case_insensitive: true,
        files,
        ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
    };
    let mut container = write(&ContainerSpec {
        block_size: BS,
        block_count: (64 << 20) / u64::from(BS),
        uuid: *b"made-up-users-os",
        volumes: vec![system],
        time: TIME,
        crypto_sw: false,
    })
    .unwrap();
    name_attributes(&mut container);
    let (disk, _) = gpt::compose(
        &DiskSpec {
            sector: 512,
            size: (64 << 20) + (2 << 20),
            disk_guid: [7; 16],
            partition_guid: [8; 16],
            name: "Macintosh HD".into(),
        },
        &container,
        BS,
    )
    .unwrap();
    disk
}

fn inputs<'a>(container: &'a dyn Source, agent: &'a [u8]) -> Inputs<'a> {
    Inputs {
        container,
        firmlinks: None,
        boot_objects: objects(),
        agent,
        cryptex: None,
        cryptexes: None,
        sep_firmware: None,
        group: GroupBy::System,
        size: DISK,
        uuids: uuids(),
        time: TIME,
    }
}

fn volumes(c: &Container<'_>) -> Vec<Volume> {
    rvolume::volumes(c)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

fn by_role(vols: &[Volume], role: u16) -> &Volume {
    let found: Vec<&Volume> = vols.iter().filter(|v| v.sb.role == role).collect();
    assert_eq!(found.len(), 1, "one volume of role {role:#x}");
    found[0]
}

/// The disk has one APFS partition, where the composer put the container.
fn partition<'d>(disk: &'d dyn Source, offset: u64) -> Window<'d, dyn Source + 'd> {
    let parts = gpt::partitions(disk, SECTOR).unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].type_guid, APFS_TYPE);
    assert_eq!(parts[0].offset(SECTOR), offset);
    assert_eq!(parts[1].type_guid, gpt::ISC_TYPE);
    assert!(parts[1].first_lba > parts[0].last_lba);
    Window {
        inner: disk,
        offset,
        len: parts[0].len(SECTOR),
    }
}

/// Every block of the system volume's file data is at its own address in
/// `composed`, with the bytes of the user's container.
fn same_blocks(user: &dyn Source, composed: &dyn Source, d: &Disk<'_>) {
    let bs = u64::from(BS);
    assert!(!d.system.kept.is_empty());
    for &(first, count) in &d.system.kept {
        for b in first..first + count {
            let mut want = vec![0; BS as usize];
            let mut got = vec![0; BS as usize];
            user.read_at(b * bs, &mut want).unwrap();
            composed.read_at(b * bs, &mut got).unwrap();
            assert_eq!(want, got, "block {b}");
        }
    }
}

/// The checker accepts the container in the disk's partition, every block
/// in use reached, and each input reads back at its place.
fn reads_back(disk: &dyn Source, d: &Disk<'_>, user: &dyn Source, agent: &[u8]) {
    let part = partition(disk, d.offset);
    let report = check::check(&part);
    assert!(report.accepted(), "{report}");
    assert!(
        !report.notes.iter().any(|n| n.contains("not judged")),
        "every block in use is reached: {report}"
    );
    same_blocks(user, &part, d);

    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    assert_eq!(vols.len(), 4);
    // Stop S14 of MC12e: the guest's check of the file system refuses a
    // volume whose next document identifier is below the first.
    for v in &vols {
        assert!(v.sb.next_doc_id >= rvolume::MIN_DOC_ID);
    }
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    assert_eq!(sys.sb.volname, d.system.name);
    // It is sealed, and has the one snapshot the composer names (S9).
    assert!(sys.sb.sealed());
    let snaps = sys.snapshots(&c).unwrap();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].name, d.system.snapshot);
    assert_eq!(d.system.snapshot, reseal::snapshot_name(d.system.uuid));

    // A case-insensitive volume of the composer carries that flag alone:
    // the 13.5 driver refuses the case flag with the normalization flag
    // (card MC12d, stop S10).
    for role in [APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_VM] {
        let v = by_role(&vols, role);
        assert_eq!(
            v.sb.incompatible_features,
            rvolume::APFS_INCOMPAT_CASE_INSENSITIVE,
            "role {role:#x}"
        );
    }

    // Stop S23 of MC12j: the container says that it uses software
    // cryptography (NX_CRYPTO_SW, page 37), every volume is unencrypted
    // (page 62), and so every file extent record has the crypto
    // identifier zero (card #3020). The system volume is
    // sealed: its extents are in the file extent tree, which has no such
    // field (page 154).
    assert_eq!(c.sb.flags, super::super::container::NX_CRYPTO_SW);
    for v in &vols {
        assert_eq!(
            v.sb.fs_flags,
            rvolume::APFS_FS_UNENCRYPTED,
            "{}",
            v.sb.volname
        );
    }
    let mut extent_records = 0;
    for role in [APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_VM] {
        for r in by_role(&vols, role)
            .records(&c, &|_| std::cmp::Ordering::Equal)
            .unwrap()
        {
            if r.id().1 == rvolume::APFS_TYPE_FILE_EXTENT {
                let value = r.value.as_ref().unwrap();
                assert_eq!(u64::from_le_bytes(value[16..24].try_into().unwrap()), 0);
                extent_records += 1;
            }
        }
    }
    assert!(extent_records >= 2, "the agent and a boot object have data");

    // The data volume: the firmlink targets, the agent and its launch
    // description.
    let data = by_role(&vols, APFS_VOL_ROLE_DATA);
    assert_eq!(data.sb.volname, format!("{}{DATA_SUFFIX}", sys.sb.volname));
    assert_eq!(
        data.sb.volume_group_id, d.group,
        "the data volume is in the group"
    );
    // Stop S22 of MC12i: the system and the data volume are one group,
    // each with the flag of page 59, and no other volume is in it.
    assert_eq!(sys.sb.volume_group_id, d.group);
    for v in [sys, data] {
        assert_ne!(
            v.sb.features & rvolume::APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE,
            0
        );
    }
    for role in [APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_VM] {
        assert_eq!(by_role(&vols, role).sb.volume_group_id, [0; 16]);
    }
    for f in &d.firmlinks {
        let id = data.lookup(&c, &f.data).unwrap();
        assert_eq!(
            data.inode(&c, id).unwrap().mode & S_IFMT,
            S_IFDIR,
            "{}",
            f.data
        );
    }
    let id = data.lookup(&c, AGENT_PATH.trim_start_matches('/')).unwrap();
    assert!(
        data.read_file(&c, id).unwrap() == agent,
        "the agent differs"
    );
    let id = data
        .lookup(&c, LAUNCH_PATH.trim_start_matches('/'))
        .unwrap();
    assert_eq!(
        data.read_file(&c, id).unwrap(),
        LAUNCH_DESCRIPTION.as_bytes()
    );

    // The Preboot volume: the four files of the boot set, unchanged.
    let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
    assert_eq!(pre.sb.volname, PREBOOT_NAME);
    let files = files();
    for (name, len) in BOOT {
        let path = format!("{}/restore/{name}", group_dir(d.group));
        let id = pre.lookup(&c, &path).unwrap();
        let got = pre.read_file(&c, id).unwrap();
        assert_eq!(got.len(), len, "{path}");
        assert!(got == files[name], "{path} differs");
    }

    // The VM volume: empty.
    let vm = by_role(&vols, APFS_VOL_ROLE_VM);
    assert_eq!(vm.sb.volname, VM_NAME);
    let root = vm.root_dir(&c);
    assert_eq!(vm.inode(&c, root).unwrap().nchildren_or_nlink, 0);
}

#[test]
fn a_disk_composed_from_the_os_images_form_is_accepted_and_reads_back() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    assert_eq!(d.size(), DISK);
    // The system volume names no group: the composer makes the group of
    // the system and the data volume, named by the system volume's
    // identifier (FB12; card MC12i, stop S22). So the Preboot directory
    // keeps the name the boot stage hands the kernel in
    // `apfs-preboot-uuid` (card MC12e, stop S13a).
    assert_eq!(d.group, [1; 16]);
    assert_eq!(d.group, d.system.uuid);
    assert_eq!(d.firmlinks, parse_firmlinks(FIRMLINKS).unwrap());
    reads_back(&d, &d, &user, &agent);

    // The system volume's own file reads back, unchanged.
    let part = partition(&d, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    let id = sys.lookup(&c, SYSTEM_FILE).unwrap();
    assert_eq!(sys.read_file(&c, id).unwrap(), SYSTEM_TEXT);

    // Written to a file, the disk is the same.
    let file = tempfile::tempfile().unwrap();
    d.write_to(&file).unwrap();
    assert_eq!(file.metadata().unwrap().len(), DISK);
    reads_back(&file, &d, &user, &agent);

    // The volume a boot stage names as the root: the user's system volume,
    // under the identifier it came with, in the composer's group (S22);
    // the same from the disk and from its container alone.
    let boot = boot_volume(&file).unwrap();
    assert_eq!((boot.uuid, boot.group), ([1; 16], Some([1; 16])));
    assert_eq!(boot_volume(&part).unwrap(), boot);
    // And what the kernel authenticates that root with (S9).
    authenticates(&part, &d);
}

/// Card #3262, stop G1610: on the disk of 27.3.1 the group has the
/// identifier of the data volume, as on a Mac, on both volumes and in the
/// name of the Preboot volume's directory. The boot stage still names the
/// system volume as the root.
#[test]
fn a_group_by_the_data_volume_has_its_identifier_everywhere() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let by_data = Inputs {
        group: GroupBy::Data,
        ..inputs(&user, &agent)
    };
    let d = compose(&by_data, &mut read).unwrap();
    assert_eq!(d.group, uuids().data);
    assert_ne!(d.group, d.system.uuid);
    reads_back(&d, &d, &user, &agent);
    let part = partition(&d, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    for role in [APFS_VOL_ROLE_SYSTEM, APFS_VOL_ROLE_DATA] {
        assert_eq!(by_role(&vols, role).sb.volume_group_id, uuids().data);
    }
    let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
    assert!(pre.lookup(&c, &group_dir(uuids().data)).is_ok());
    assert!(pre.lookup(&c, &group_dir(d.system.uuid)).is_err());
    let boot = boot_volume(&part).unwrap();
    assert_eq!((boot.uuid, boot.group), (d.system.uuid, Some(d.group)));
    // `/chosen` names the group, whose directory the loader opens. A group
    // by the system volume gives the name it had, and so does no group.
    assert_eq!(boot.chosen_uuid(), uuids().data);
    let by_system = BootVolume {
        group: Some(boot.uuid),
        ..boot.clone()
    };
    let alone = BootVolume {
        group: None,
        ..boot.clone()
    };
    assert_eq!(by_system.chosen_uuid(), boot.uuid);
    assert_eq!(alone.chosen_uuid(), boot.uuid);
    authenticates(&part, &d);
}

/// Card MC12e, stop S15: the guest's mount task at its start mounts the
/// xART volume of the iSC container and ends the start without it. The
/// disk has the iSC partition after the main one, and the checker accepts
/// its container of three empty volumes.
#[test]
fn the_disk_has_an_isc_container_with_its_three_volumes() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    let parts = gpt::partitions(&d, SECTOR).unwrap();
    assert_eq!(parts.len(), 2);
    let isc = &parts[1];
    assert_eq!(isc.type_guid, gpt::ISC_TYPE);
    assert_eq!(isc.guid, [0xa2; 16]);
    assert_eq!(isc.name, ISC_PARTITION_NAME);
    assert_eq!(isc.offset(SECTOR), d.isc_offset);
    assert_eq!(isc.len(SECTOR), ISC_SIZE);
    assert_eq!(isc.offset(SECTOR) % u64::from(BS), 0);
    assert!(d.offset + d.container.image.size <= d.isc_offset);
    let part = Window {
        inner: &d as &dyn Source,
        offset: d.isc_offset,
        len: ISC_SIZE,
    };
    let report = check::check(&part);
    assert!(report.accepted(), "{report}");
    let c = Container::open(&part).unwrap();
    assert_eq!(c.sb.uuid, *b"made-up-isc-cont");
    let vols = volumes(&c);
    let seen: Vec<(&str, u16)> = vols
        .iter()
        .map(|v| (v.sb.volname.as_str(), v.sb.role))
        .collect();
    assert_eq!(
        seen,
        [
            (ISC_PREBOOT_NAME, APFS_VOL_ROLE_PREBOOT),
            (ISC_XART_NAME, rvolume::APFS_VOL_ROLE_XART),
            (ISC_HARDWARE_NAME, rvolume::APFS_VOL_ROLE_HARDWARE),
        ]
    );
    // The roles are those of the enumerated form the guest names.
    assert_eq!(rvolume::APFS_VOL_ROLE_XART, 0x100);
    assert_eq!(rvolume::APFS_VOL_ROLE_HARDWARE, 0x140);
    // The boot stage still finds the one container it boots from.
    boot_volume(&d).unwrap();
}

/// Card MC12g, stop S17: the guest's boot task of data protection opens
/// `SFR/current/sep-firmware.img4` on the `iSCPreboot` volume. The
/// composer puts the SEP firmware member there as a whole Image4 around
/// it, the form the boot stage puts into the `SEPFW` region, and the
/// checker accepts the container. The member here is a made-up payload
/// file.
#[test]
fn the_iscpreboot_volume_holds_the_sep_firmware_as_a_whole_image4() {
    const MEMBER: &str = "Firmware/all_flash/sep-firmware.made-up.im4p";
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let member = apple_testing::im4p("sepi", &bytes("sep", 70 * 1024 + 7), None);
    let mut files = files();
    files.insert(MEMBER.to_string(), member.clone());
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let mut i = inputs(&user, &agent);
    i.sep_firmware = Some(MEMBER.to_string());
    let d = compose(&i, &mut read).unwrap();
    let part = Window {
        inner: &d as &dyn Source,
        offset: d.isc_offset,
        len: ISC_SIZE,
    };
    let report = check::check(&part);
    assert!(report.accepted(), "{report}");
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
    assert_eq!(pre.sb.volname, ISC_PREBOOT_NAME);
    assert_eq!(SEP_FIRMWARE_PATH, "SFR/current/sep-firmware.img4");
    for dir in ["SFR", "SFR/current"] {
        let id = pre.lookup(&c, dir).unwrap();
        assert_eq!(pre.inode(&c, id).unwrap().mode & S_IFMT, S_IFDIR, "{dir}");
    }
    let id = pre.lookup(&c, SEP_FIRMWARE_PATH).unwrap();
    let inode = pre.inode(&c, id).unwrap();
    assert_eq!(inode.mode & 0o7777, 0o644);
    assert_eq!((inode.owner, inode.group), (0, 0));
    let on_disk = pre.read_file(&c, id).unwrap();
    assert!(on_disk == boot_set::sep_firmware(&member).unwrap());
    // The whole Image4: the tag, then the member's own bytes.
    assert_eq!(im4p::parse(&on_disk).unwrap().kind, "sepi");
    assert!(on_disk.ends_with(&member));
    assert!(on_disk.len() > member.len());
    // The two other volumes stay empty, and the boot stage finds its
    // container as before.
    for role in [rvolume::APFS_VOL_ROLE_XART, rvolume::APFS_VOL_ROLE_HARDWARE] {
        assert!(by_role(&vols, role).lookup(&c, "SFR").is_err());
    }
    boot_volume(&d).unwrap();

    // Without the input the volume has no such file.
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    let part = Window {
        inner: &d as &dyn Source,
        offset: d.isc_offset,
        len: ISC_SIZE,
    };
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    assert!(
        by_role(&vols, APFS_VOL_ROLE_PREBOOT)
            .lookup(&c, "SFR")
            .is_err()
    );

    // A member the user's image lacks is refused by name.
    let mut read = |n: &str| Ok(files.get(n).filter(|_| n != MEMBER).cloned());
    let err = compose(&i, &mut read).err().unwrap();
    assert!(
        err.contains(MEMBER) && err.contains("SEP firmware"),
        "{err}"
    );
}

/// A disk whose Preboot volume holds no root hash file gives a boot stage
/// the root volume and no authentication, and says which part is missing;
/// so does a payload too short for a header and a slot.
#[test]
fn a_disk_without_a_root_hash_file_names_the_root_and_gives_no_authentication() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let mut i = inputs(&user, &agent);
    i.boot_objects = restore_objects(BOOT.iter().map(|(n, _)| *n));
    let d = compose(&i, &mut read).unwrap();
    let boot = boot_volume(&d).unwrap();
    assert_eq!(boot.uuid, [1; 16]);
    let err = boot.auth.unwrap_err();
    assert!(err.contains("holds 0 root hash files"), "{err}");

    let err = auth_blob(&[0; BLOB_HEADER + BLOB_SLOT - 1], &[1; 32]).unwrap_err();
    assert!(err.contains("fewer than a header and one slot"), "{err}");
    let err = auth_blob(&[0; BLOB_HEADER + BLOB_SLOT], &[1; 65]).unwrap_err();
    assert!(err.contains("does not fit a slot"), "{err}");
}

/// The hash of the board's cryptex ticket (card #3100) is computed from the
/// file in the group's directory of the disk; a disk without the ticket
/// gives none, and an empty ticket is refused. The ticket is made up.
#[test]
fn a_disk_with_a_board_ticket_gives_the_hash_of_the_file() {
    let mut src = testing::container();
    src.edit(testing::SYS_SB, |b| b[240..256].copy_from_slice(&[1; 16]));
    let user = user_container(&src).unwrap();
    let agent = agent();
    let of = |ticket: Option<Vec<u8>>| {
        let mut files = files();
        let mut i = inputs(&user, &agent);
        i.firmlinks = Some(parse_firmlinks(FIRMLINKS).unwrap());
        if let Some(ticket) = ticket {
            i.boot_objects.push(BootObject {
                path: BOARD_TICKET.to_string(),
                source: "ticket".to_string(),
            });
            files.insert("ticket".to_string(), ticket);
        }
        compose(&i, &mut |n| Ok(files.get(n).cloned())).unwrap()
    };
    let ticket = bytes("ticket", 9000);
    let hash: [u8; TICKET_HASH] = Sha384::digest(&ticket).into();
    let disk = of(Some(ticket));
    assert_eq!(boot_volume(&disk).unwrap().ticket, Some(Ok(hash)));
    assert_eq!(boot_volume(&of(None)).unwrap().ticket, None);
    let empty = boot_volume(&of(Some(Vec::new()))).unwrap();
    assert!(empty.ticket.unwrap().unwrap_err().contains("empty"));
}

#[test]
fn damaged_preboot_nodes_do_not_hide_a_ticket() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let mut i = inputs(&user, &agent);
    let mut files = files();
    let (folder, name) = BOARD_TICKET.rsplit_once('/').unwrap();
    files.insert("ticket".into(), b"made up".to_vec());
    i.boot_objects.push(BootObject {
        path: BOARD_TICKET.into(),
        source: "ticket".into(),
    });
    // Enough siblings to split the directory across several leaves.
    for n in 0..128 {
        i.boot_objects.push(BootObject {
            path: format!("{folder}/sibling-{n}"),
            source: "ticket".into(),
        });
    }
    let mut disk = compose(&i, &mut |n| Ok(files.get(n).cloned())).unwrap();
    assert!(boot_volume(&disk).unwrap().ticket.unwrap().is_ok());
    let part = partition(&disk, disk.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
    let (addr, root) = pre.fs_root(&c).unwrap();
    let load = pre.fs_loader(&c, &root);
    let mut leaf = None;
    let suffix = format!("{name}\0");
    btree::walk(addr, root, &*load, &mut |visit| {
        let names_ticket = |e: &btree::Entry| e.key.ends_with(suffix.as_bytes());
        if visit.node.level == 0 && visit.entries.iter().any(names_ticket) {
            leaf = Some(visit.addr);
        }
        Ok(())
    })
    .unwrap();
    drop(load);
    let leaf = leaf.unwrap();
    assert_ne!(addr, leaf);
    let bs = u64::from(c.block_size);
    let warning = Some(Err("cannot read a Preboot directory".to_string()));
    // Damage only the checksum so that the node would still parse.
    for block in [addr, leaf] {
        disk.container.image.piece_mut(block * bs).unwrap()[0] ^= 1;
        assert_eq!(boot_volume(&disk).unwrap().ticket, warning);
        disk.container.image.piece_mut(block * bs).unwrap()[0] ^= 1;
    }
    disk.container.image.piece_mut(leaf * bs).unwrap().fill(0);
    assert_eq!(boot_volume(&disk).unwrap().ticket, warning);
}

#[test]
fn an_unreadable_preboot_superblock_needs_a_warning() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut disk = compose(&inputs(&user, &agent), &mut |n| Ok(files.get(n).cloned())).unwrap();
    let part = partition(&disk, disk.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
    let offset = pre.addr * u64::from(c.block_size);
    disk.container.image.piece_mut(offset).unwrap()[0] ^= 1;
    assert!(matches!(
        boot_volume(&disk),
        Err(BootVolumeError::UnreadableVolume)
    ));
}

/// Card #3100 (FB17): the disk has the two cryptexes with their root hash
/// files and trust caches, the ticket and the attach folders, each file as
/// it was given; the checker accepts it, and it reads the same from the
/// composer as from a file it was written to. Everything is made up; one
/// image is longer than the piece the composer reads at once.
#[test]
fn a_disk_holds_the_cryptexes_with_the_ticket_as_an_install_does() {
    let mut src = testing::container();
    src.edit(testing::SYS_SB, |b| b[240..256].copy_from_slice(&[1; 16]));
    let user = user_container(&src).unwrap();
    let agent = agent();
    let os = bytes(
        "os",
        (super::outside::PIECE + 5 * u64::from(BS) + 7) as usize,
    );
    let app = bytes("app", 3 * BS as usize + 1);
    let ticket = bytes("ticket", 9000);
    let cryptex = |image, name: &str| Cryptex {
        image,
        root_hash: bytes(&format!("{name} root"), 300),
        trust_cache: bytes(&format!("{name} trust"), 5000),
    };
    let mut i = inputs(&user, &agent);
    i.firmlinks = Some(parse_firmlinks(FIRMLINKS).unwrap());
    i.cryptexes = Some(Cryptexes {
        os: cryptex(&os, "os"),
        app: cryptex(&app, "app"),
        ticket: ticket.clone(),
    });
    let files = files();
    let d = compose(&i, &mut |n| Ok(files.get(n).cloned())).unwrap();
    let file = tempfile::tempfile().unwrap();
    d.write_to(&file).unwrap();
    for disk in [&d as &dyn Source, &file] {
        let part = partition(disk, d.offset);
        let report = check::check(&part);
        assert!(report.accepted(), "{report}");
        let c = Container::open(&part).unwrap();
        let vols = volumes(&c);
        let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
        let dir = format!("{}/cryptex1/current", group_dir(d.group));
        let at = pre.lookup(&c, &dir).unwrap();
        assert_eq!(pre.entries(&c, at).unwrap().len(), 8);
        for (name, body) in [
            ("os.dmg", &os),
            ("os.clone.dmg", &os),
            ("os.dmg.root_hash", &bytes("os root", 300)),
            ("os.dmg.trustcache", &bytes("os trust", 5000)),
            ("app.dmg", &app),
            ("app.dmg.root_hash", &bytes("app root", 300)),
            ("app.dmg.trustcache", &bytes("app trust", 5000)),
            ("apticket.j274ap.im4m", &ticket),
        ] {
            let id = pre.lookup(&c, &format!("{dir}/{name}")).unwrap();
            assert!(pre.read_file(&c, id).unwrap() == *body, "{name}");
        }
        for dir in [
            "Cryptexes/OS",
            "Cryptexes/App",
            "Cryptexes/Incoming/OS",
            "Cryptexes/Incoming/App",
        ] {
            let id = pre.lookup(&c, dir).unwrap();
            assert!(pre.inode(&c, id).unwrap().is_dir());
            assert!(pre.entries(&c, id).unwrap().is_empty());
        }
        let hash: [u8; TICKET_HASH] = Sha384::digest(&ticket).into();
        assert_eq!(boot_volume(disk).unwrap().ticket, Some(Ok(hash)));
    }
}

/// A disk with no container, as a new empty disk, has no boot volume, and
/// the refusal names what was looked for.
#[test]
fn a_disk_without_a_container_has_no_boot_volume() {
    let BootVolumeError::NoRoot(err) = boot_volume(&vec![0u8; 1 << 20]).unwrap_err() else {
        panic!("an empty disk needs no warning");
    };
    assert!(
        err.contains("neither an APFS container nor a disk"),
        "{err}"
    );
}

#[test]
fn a_sealed_system_volume_in_a_group_is_sealed_again_and_keeps_its_group() {
    let mut src = testing::container();
    src.edit(testing::SYS_SB, |b| {
        let features = u64_at(b, 40) | APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE;
        b[40..48].copy_from_slice(&features.to_le_bytes());
        b[1008..1024].copy_from_slice(&GROUP);
    });
    let user = user_container(&src).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let mut i = inputs(&user, &agent);
    // The made-up sealed volume holds no firmlink list: it is given.
    i.firmlinks = Some(parse_firmlinks(FIRMLINKS).unwrap());
    let d = compose(&i, &mut read).unwrap();
    assert_eq!(d.group, GROUP);
    assert_eq!(boot_volume(&d).unwrap().group, Some(GROUP));
    reads_back(&d, &d, &user, &agent);

    let part = partition(&d, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    assert!(sys.sb.sealed());
    assert_eq!(sys.sb.volume_group_id, GROUP);
    let id = sys.lookup(&c, "hello.txt").unwrap();
    assert_eq!(sys.read_file(&c, id).unwrap(), HELLO);
    // The seal is the composer's own: the hash of the tree it built, and
    // not the source's (the shape of that tree is the source writer's).
    assert_ne!(
        sys.integrity(&c).unwrap().root_hash.unwrap(),
        testing::root_hash(&src)
    );
    authenticates(&part, &d);
    // The source's Preboot volume is not kept: the composer's is the one.
    let pre = by_role(&vols, APFS_VOL_ROLE_PREBOOT);
    assert!(pre.lookup(&c, testing::ROOT_HASH_FILE).is_err());
}

/// The `OS` image in its UDIF wrapping (MU18, card MC12-u): the made-up
/// GPT disk cut into parts as the real image's are (the MBR and the GPT,
/// the partitions, the backup GPT), its chunks LZFSE, raw, zlib, zero fill
/// and ignored. The container read through the reader is the raw one byte
/// for byte, and the disk composed from it is accepted and reads back.
#[test]
fn a_disk_composed_from_the_os_image_in_udif_is_accepted_and_reads_back() {
    use super::super::super::udif::{self, Kind, testing::Plan};
    let os = os_image();
    let mut raw = vec![0u8; os.size() as usize];
    os.read_at(0, &mut raw).unwrap();
    let sectors = raw.len() as u64 / 512;
    let img = udif::testing::wrap(
        &raw,
        &Plan {
            chunk: 2048,
            parts: vec![
                ("Protective Master Boot Record".into(), 0),
                ("GPT Header".into(), 1),
                ("GPT Partition Data".into(), 2),
                ("Apple_APFS".into(), 34),
                ("Backup GPT".into(), sectors - 33),
            ],
            kinds: vec![Kind::Lzfse, Kind::Lzfse, Kind::Raw, Kind::Zlib],
        },
    );
    let user = user_container(&img).unwrap();
    let plain = user_container(&os).unwrap();
    assert_eq!((user.offset, user.len), (plain.offset, plain.len));
    let names: Vec<_> = user
        .udif()
        .unwrap()
        .tables
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(names.len(), 5);
    let mut a = vec![0u8; user.len as usize];
    let mut b = a.clone();
    user.read_at(0, &mut a).unwrap();
    plain.read_at(0, &mut b).unwrap();
    assert!(a == b, "the container read through UDIF differs");

    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    reads_back(&d, &d, &user, &agent);
    let part = partition(&d, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    let id = sys.lookup(&c, SYSTEM_FILE).unwrap();
    assert_eq!(sys.read_file(&c, id).unwrap(), SYSTEM_TEXT);
}

/// A UDIF image the reader refuses is refused naming UDIF, and an image
/// that is neither a container nor a GPT disk by what it is not.
#[test]
fn a_broken_udif_image_or_junk_is_refused_by_name() {
    let mut img = vec![0u8; 8192];
    img[8192 - 512..8192 - 508].copy_from_slice(b"koly");
    let err = user_container(&img).err().unwrap();
    assert!(err.contains("UDIF") && err.contains("version 0"), "{err}");

    // A UDIF image of a disk with no APFS partition.
    let junk = super::super::super::udif::testing::wrap(
        &[1u8; 8192],
        &super::super::super::udif::testing::Plan::simple(4),
    );
    let err = user_container(&junk).err().unwrap();
    assert!(
        err.contains("UDIF image") && err.contains("neither an APFS container"),
        "{err}"
    );

    let junk = vec![0u8; 8192];
    let err = user_container(&junk).err().unwrap();
    assert!(err.contains("neither an APFS container"), "{err}");
}

#[test]
fn a_container_without_one_system_volume_is_refused() {
    let one = |name: &str, role: u16, n: u8| VolumeSpec::new(name, role, [n; 16]);
    let agent = agent();
    for (vols, why) in [
        (
            vec![one("VM", APFS_VOL_ROLE_VM, 1)],
            "no volume of the system role",
        ),
        (
            vec![
                one("A", APFS_VOL_ROLE_SYSTEM, 1),
                one("B", APFS_VOL_ROLE_SYSTEM, 2),
            ],
            "2 volumes of the system role (A, B)",
        ),
    ] {
        let img = write(&ContainerSpec {
            block_size: BS,
            // Two volumes: more than 512 MiB (page 32).
            block_count: (600 << 20) / u64::from(BS),
            uuid: [5; 16],
            volumes: vols,
            time: TIME,
            crypto_sw: false,
        })
        .unwrap();
        let user = user_container(&img).unwrap();
        let err = compose(&inputs(&user, &agent), &mut |_| Ok(None))
            .err()
            .unwrap();
        assert!(err.contains(why), "{err}");
    }
}

#[test]
fn a_missing_input_is_refused_by_name() {
    let mut src = testing::container();
    // The made-up volume has an identifier of zeros and names no group:
    // it gets an identifier, which names the Preboot directory (S13a).
    src.edit(testing::SYS_SB, |b| b[240..256].copy_from_slice(&[1; 16]));
    let user = user_container(&src).unwrap();
    let agent = agent();
    let files = files();
    // No firmlink list on the system volume and none given.
    let err = compose(&inputs(&user, &agent), &mut |n| Ok(files.get(n).cloned()))
        .err()
        .unwrap();
    assert!(err.contains(FIRMLINKS_PATH), "{err}");

    // A boot object the image lacks.
    let mut i = inputs(&user, &agent);
    i.firmlinks = Some(parse_firmlinks(FIRMLINKS).unwrap());
    let err = compose(&i, &mut |n| {
        Ok(files.get(n).filter(|_| !n.contains("trustcache")).cloned())
    })
    .err()
    .unwrap();
    assert!(err.contains("096-63007-081.dmg.trustcache"), "{err}");

    // A disk too small for the volumes the container must name.
    let mut i = inputs(&user, &agent);
    i.firmlinks = Some(parse_firmlinks(FIRMLINKS).unwrap());
    i.size = ISC_SIZE + (600 << 20);
    let err = compose(&i, &mut |n| Ok(files.get(n).cloned()))
        .err()
        .unwrap();
    assert!(
        err.contains("[nx-max-file-systems]") || err.contains("volumes"),
        "{err}"
    );
}

/// The header of a `com.apple.decmpfs` attribute (FB14).
fn decmpfs(kind: u32, size: usize) -> Vec<u8> {
    let mut h = b"fpmc".to_vec();
    h.extend(kind.to_le_bytes());
    h.extend((size as u64).to_le_bytes());
    h
}

/// A resource fork of kind 8 that holds `plain` in stored chunks: the
/// table of offsets, then each chunk behind the marker of a stored LZVN
/// piece (FB14).
fn stored_fork(plain: &[u8]) -> Vec<u8> {
    let chunks: Vec<&[u8]> = plain.chunks(64 << 10).collect();
    let mut at = 4 * (chunks.len() as u32 + 1);
    let mut fork = Vec::new();
    for c in &chunks {
        fork.extend(at.to_le_bytes());
        at += c.len() as u32 + 1;
    }
    fork.extend(at.to_le_bytes());
    for c in &chunks {
        fork.push(0x06);
        fork.extend(*c);
    }
    fork
}

/// Card MC12m: a compressed file of the user's system volume is
/// on the composed disk as the user's image holds it: the same inode
/// (flags, no data stream), the same `com.apple.decmpfs` attribute, and
/// its resource fork's stream at the same blocks with the same bytes. The
/// seal covers that stream as the 13.5 kernel verifies it, after decmpfs
/// decodes it (run n1 of MC12m: the hashes of the stored bytes end in the
/// driver's hash mismatch): its file data hashes are the hashes of the
/// decoded data, made here and not by the writer, and the checker accepts
/// the disk, read through the composer and from the written file alike.
/// The data the compressed file decodes to is the file's. A file with its
/// data in a resource fork stream of three chunks, a stored one of kind 9,
/// and an empty one, each with the compressed flag (UF_COMPRESSED, 0x20,
/// `sys/stat.h`).
#[test]
fn a_compressed_file_of_the_users_volume_stays_compressed_and_sealed() {
    use super::content::decompressed;
    use sha2::Digest;

    const UF_COMPRESSED: u32 = 0x20;
    let big = bytes("plain data", 150_000);
    let fork = stored_fork(&big);
    let small = b"twenty made-up bytes".to_vec();
    let mut stored = decmpfs(9, small.len());
    stored.push(0xcc);
    stored.extend(&small);
    let mut empty = decmpfs(9, 0);
    empty.push(0xcc);
    let packed = |path: &str, attrs: Vec<XattrSpec>| FileSpec {
        xattrs: attrs,
        bsd_flags: UF_COMPRESSED,
        ..FileSpec::file(path)
    };
    let os = os_image_with(vec![
        packed(
            "System/big.bin",
            vec![
                XattrSpec::new("com.apple.decmpfX", &decmpfs(8, big.len())),
                XattrSpec::new("com.apple.ResourceForX", &fork),
                XattrSpec::new("made.up", b"an attribute that stays"),
            ],
        ),
        packed(
            "System/small.txt",
            vec![XattrSpec::new("com.apple.decmpfX", &stored)],
        ),
        packed(
            "System/empty",
            vec![XattrSpec::new("com.apple.decmpfX", &empty)],
        ),
    ]);
    let user = user_container(&os).unwrap();
    let source = Container::open(&user).unwrap();
    let source_vols = volumes(&source);
    let src = by_role(&source_vols, APFS_VOL_ROLE_SYSTEM);
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    let file = tempfile::tempfile().unwrap();
    d.write_to(&file).unwrap();
    reads_back(&d, &d, &user, &agent);
    reads_back(&file, &d, &user, &agent);

    for disk in [&d as &dyn Source, &file] {
        let part = partition(disk, d.offset);
        let c = Container::open(&part).unwrap();
        let vols = volumes(&c);
        let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
        assert!(sys.sb.sealed());
        for (path, want, attrs) in [
            ("System/big.bin", &big, 3),
            ("System/small.txt", &small, 1),
            ("System/empty", &Vec::new(), 1),
        ] {
            let id = sys.lookup(&c, path).unwrap();
            let inode = sys.inode(&c, id).unwrap();
            let was = src
                .inode(&source, src.lookup(&source, path).unwrap())
                .unwrap();
            assert_eq!(inode.dstream, None, "{path}");
            assert_eq!(inode.bsd_flags & UF_COMPRESSED, UF_COMPRESSED, "{path}");
            assert_eq!(
                (inode.bsd_flags, inode.internal_flags),
                (was.bsd_flags, was.internal_flags),
                "{path}"
            );
            let left = sys.xattrs(&c, id).unwrap();
            assert_eq!(left, src.xattrs(&source, was.id).unwrap(), "{path}");
            assert_eq!(left.len(), attrs, "{path}");
            let named = |n: &[u8]| left.iter().find(|(name, _)| name == n).map(|x| &x.1);
            let attr = named(b"com.apple.decmpfs").unwrap();
            let data = decompressed(
                attr,
                named(b"com.apple.ResourceFork").map(Vec::as_slice),
                1 << 20,
            )
            .unwrap();
            assert!(data == *want, "{path}");
        }
        // The resource fork's stream: the stored bytes, hashed as decoded.
        let id = sys.lookup(&c, "System/big.bin").unwrap();
        let record = sys
            .records_of(&c, id, rvolume::APFS_TYPE_XATTR)
            .unwrap()
            .into_iter()
            .find(|r| rvolume::xattr_name(&r.key).unwrap() == reseal::RESOURCE_FORK)
            .unwrap();
        let value = record.value.unwrap();
        // XATTR_DATA_STREAM, then the stream's identifier and its size
        // (j_xattr_dstream_t, pages 82 and 83).
        assert_ne!(u16::from_le_bytes([value[0], value[1]]) & 1, 0);
        let stream = u64_at(&value, 4);
        assert_eq!(u64_at(&value, 12), fork.len() as u64);
        assert!(sys.read_stream(&c, stream, fork.len() as u64).unwrap() == fork);
        // Each record (page 157): the logical address in its key's low 56
        // bits, the blocks in 2 bytes, the hash's size in 1, the hash.
        let hashes: Vec<(u64, u64, Vec<u8>)> = sys
            .records_of(&c, stream, rvolume::APFS_TYPE_FILE_INFO)
            .unwrap()
            .into_iter()
            .map(|r| {
                let v = r.value.unwrap();
                assert_eq!(v[2], 32, "the size of SHA-256");
                (
                    u64_at(&r.key, 8) & 0x00ff_ffff_ffff_ffff,
                    u64::from(u16::from_le_bytes([v[0], v[1]])),
                    v[3..35].to_vec(),
                )
            })
            .collect();
        // The decoded bytes in pieces of HASH_CHUNK_BLOCKS blocks, each
        // padded to whole blocks with zeros (O9).
        let piece = 4 * BS as usize;
        let want: Vec<(u64, u64, Vec<u8>)> = big
            .chunks(piece)
            .enumerate()
            .map(|(i, p)| {
                let blocks = p.len().div_ceil(BS as usize);
                let mut whole = p.to_vec();
                whole.resize(blocks * BS as usize, 0);
                (
                    (i * piece) as u64,
                    blocks as u64,
                    sha2::Sha256::digest(&whole).to_vec(),
                )
            })
            .collect();
        assert!(want.len() > 1);
        assert_eq!(hashes, want);
        // The count by kind: kind 8 with its fork in a stream, two of 9.
        assert_eq!(
            reseal::compressed_kinds(&c, sys).unwrap(),
            [(8, (1, 1, fork.len() as u64)), (9, (2, 0, 0))].into()
        );
        // A file that was not compressed is as it was.
        let id = sys.lookup(&c, SYSTEM_FILE).unwrap();
        assert_eq!(sys.read_file(&c, id).unwrap(), SYSTEM_TEXT);
    }
    // The resource fork's blocks are kept where the user's image has
    // them: more blocks than the plain files hold.
    let kept: u64 = d.system.kept.iter().map(|r| r.1).sum();
    assert!(
        kept >= (fork.len() as u64).div_ceil(u64::from(BS)),
        "{kept} blocks kept"
    );
}

/// Card MC12j (#2831, stop S25): the data volume starts as the data
/// template of the user's system volume. A made-up template with a
/// directory of its own owner, mode, file flags and attribute, a file, an
/// empty file, a compressed file, a symbolic link and a second name of a
/// file: each is on the composed data volume at its path from the root,
/// as the template has it, the compressed file as plain data; the
/// firmlink targets and the agent's files are there beside them, a
/// directory the template holds keeps the template's owner, and the
/// checker accepts the disk.
#[test]
fn the_data_volume_starts_as_the_data_template_of_the_system_volume() {
    use super::content::TEMPLATE_PATH;
    use super::files::SYMLINK_EA_NAME;
    let t = |p: &str| format!("{TEMPLATE_PATH}/{p}");
    let zone = bytes("zone", 9000);
    let big = bytes("template data", 70_000);
    // SF_RESTRICTED of chflags(2), as a made-up value of a file flag.
    let flags = 0x8_0000;
    let mut db = FileSpec::dir(&t("private/var/db"));
    db.mode = 0o750;
    db.owner = 5;
    db.group = 6;
    db.bsd_flags = flags;
    db.xattrs = vec![XattrSpec::new("com.example.rootless", b"made-up")];
    let mut zone_file = FileSpec::with_data(&t("private/var/db/zone"), &zone);
    zone_file.mode = 0o600;
    zone_file.owner = 7;
    // The firmlink target `Library` is in the template with an owner of
    // its own, which the data volume keeps.
    let mut library = FileSpec::dir(&t("Library"));
    library.group = 80;
    library.mode = 0o775;
    let os = os_image_with(vec![
        FileSpec::dir("System/Library/Templates"),
        FileSpec::dir(TEMPLATE_PATH),
        FileSpec::dir(&t("private")),
        FileSpec::dir(&t("private/var")),
        db,
        zone_file,
        FileSpec::symlink(&t("private/var/db/current"), "zone"),
        FileSpec::link(&t("private/var/second-name"), &t("private/var/db/zone")),
        library,
        FileSpec::file(&t("Library/empty")),
        FileSpec {
            xattrs: vec![
                XattrSpec::new("com.apple.decmpfX", &decmpfs(8, big.len())),
                XattrSpec::new("com.apple.ResourceForX", &stored_fork(&big)),
            ],
            bsd_flags: super::content::UF_COMPRESSED,
            ..FileSpec::file(&t("Library/packed.bin"))
        },
    ]);
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    assert_eq!(d.template_entries, 9);
    let file = tempfile::tempfile().unwrap();
    d.write_to(&file).unwrap();
    reads_back(&file, &d, &user, &agent);

    let part = partition(&file, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let data = by_role(&vols, APFS_VOL_ROLE_DATA);
    let at = |path: &str| data.lookup(&c, path).unwrap();
    let inode = |path: &str| data.inode(&c, at(path)).unwrap();

    let db = inode("private/var/db");
    assert_eq!(db.mode, S_IFDIR | 0o750);
    assert_eq!((db.owner, db.group, db.bsd_flags), (5, 6, flags));
    assert_eq!(
        data.xattrs(&c, at("private/var/db")).unwrap(),
        vec![(b"com.example.rootless".to_vec(), b"made-up".to_vec())]
    );
    let z = inode("private/var/db/zone");
    assert_eq!((z.mode, z.owner), (rvolume::S_IFREG | 0o600, 7));
    assert!(data.read_file(&c, at("private/var/db/zone")).unwrap() == zone);
    // The second name is the same file.
    assert_eq!(at("private/var/second-name"), at("private/var/db/zone"));
    assert_eq!(z.nchildren_or_nlink, 2);
    // The symbolic link: the type, and the target with its null character.
    let link = inode("private/var/db/current");
    assert_eq!(link.mode & S_IFMT, rvolume::S_IFLNK);
    assert_eq!(link.dstream, None);
    assert_eq!(
        data.xattrs(&c, at("private/var/db/current")).unwrap(),
        vec![(SYMLINK_EA_NAME.as_bytes().to_vec(), b"zone\0".to_vec())]
    );
    // The compressed file is plain data, with no attribute and no flag.
    assert!(data.read_file(&c, at("Library/packed.bin")).unwrap() == big);
    assert!(
        data.xattrs(&c, at("Library/packed.bin"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(inode("Library/packed.bin").bsd_flags, 0);
    assert_eq!(inode("Library/empty").dstream, None);
    // A firmlink target the template holds keeps the template's owner,
    // and the agent is under it.
    let library = inode("Library");
    assert_eq!((library.mode, library.group), (S_IFDIR | 0o775, 80));
    // A firmlink target the template lacks is the composer's (FB2).
    let users = inode("Users");
    assert_eq!(
        (users.mode, users.owner, users.group),
        (S_IFDIR | 0o755, 0, 0)
    );
    // The template itself stays on the system volume.
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    assert!(sys.lookup(&c, &t("private/var/db/zone")).is_ok());
    assert!(data.lookup(&c, "System").is_err());
}

/// A data template that holds something at one of the agent's paths, or a
/// file where the composer needs a directory, is refused by the path.
#[test]
fn a_data_template_in_the_way_of_the_agent_is_refused_by_the_path() {
    use super::content::{TEMPLATE_PATH, data_files_from};
    let links = parse_firmlinks(FIRMLINKS).unwrap();
    let e = data_files_from(
        &links,
        b"agent",
        vec![
            FileSpec::dir("Library"),
            FileSpec::dir("Library/vmlab"),
            FileSpec::file("Library/vmlab/vmlab-agent"),
        ],
    )
    .unwrap_err();
    assert!(e.contains("Library/vmlab/vmlab-agent"), "{e}");
    let e = data_files_from(&links, b"agent", vec![FileSpec::file("Users")]).unwrap_err();
    assert!(e.contains("Users") && e.contains("no directory"), "{e}");
    // A template that is a file is refused, and a volume with none gives
    // an empty tree.
    let os = os_image_with(vec![
        FileSpec::dir("System/Library/Templates"),
        FileSpec::file(TEMPLATE_PATH),
    ]);
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let e = compose(&inputs(&user, &agent), &mut read).err().unwrap();
    assert!(
        e.contains(TEMPLATE_PATH) && e.contains("not a directory"),
        "{e}"
    );
    let os = os_image();
    let user = user_container(&os).unwrap();
    let d = compose(&inputs(&user, &agent), &mut read).unwrap();
    assert_eq!(d.template_entries, 0);
}

/// A resource fork of kind 14 that holds `plain`: the table of offsets,
/// then each chunk of 64 KiB as an LZBITMAP stream, but the second, which
/// is stored behind a byte whose low four bits are set (FB14).
fn lzbitmap_fork(plain: &[u8]) -> Vec<u8> {
    use super::super::super::lzbitmap::testing::encode;
    let chunks: Vec<Vec<u8>> = plain
        .chunks(64 << 10)
        .enumerate()
        .map(|(i, c)| {
            if i == 1 {
                let mut stored = vec![0x0f];
                stored.extend(c);
                stored
            } else {
                encode(c)
            }
        })
        .collect();
    let mut at = 4 * (chunks.len() as u32 + 1);
    let mut fork = Vec::new();
    for c in &chunks {
        fork.extend(at.to_le_bytes());
        at += c.len() as u32;
    }
    fork.extend(at.to_le_bytes());
    for c in &chunks {
        fork.extend(c);
    }
    fork
}

/// A made-up OS cryptex (card MC12e, stop S13): a container of one sealed
/// volume whose `System/Library/dyld` holds `files`, and a file beside the
/// directory that the composer leaves.
fn cryptex_image(files: &[(&str, Vec<u8>)]) -> Image {
    cryptex_image_with(files, &[])
}

/// [`cryptex_image`] with the files `packed` in the cache directory too,
/// each compressed as the real cryptex holds its cache (card MC12e,
/// measured: the decmpfs attribute of kind 14, the data in the resource
/// fork as LZBITMAP chunks).
fn cryptex_image_with(files: &[(&str, Vec<u8>)], packed: &[(&str, Vec<u8>)]) -> Image {
    cryptex_image_full(files, packed, None)
}

/// [`cryptex_image_with`], and with `driverkit` the directory of the
/// DriverKit cache holding those files, plain (card #2852, stop S31).
fn cryptex_image_full(
    files: &[(&str, Vec<u8>)],
    packed: &[(&str, Vec<u8>)],
    driverkit: Option<&[(&str, Vec<u8>)]>,
) -> Image {
    let mut specs = vec![
        FileSpec::dir("System"),
        FileSpec::dir("System/Library"),
        FileSpec::dir("System/Library/dyld"),
        FileSpec::with_data("System/Library/other.bin", b"not a file of the cache"),
    ];
    for (name, data) in files {
        specs.push(FileSpec {
            mode: 0o444,
            owner: 0,
            group: 80,
            ..FileSpec::with_data(&format!("{}/{name}", added::CACHE_DIR), data)
        });
    }
    // A directory in the cache directory, which is no file of the cache,
    // and a file of no data, which is left out by name.
    specs.push(FileSpec::dir("System/Library/dyld/a-directory"));
    specs.push(FileSpec::file("System/Library/dyld/made-up_cache.empty"));
    // A file compressed in a kind the composer does not read, which is
    // left out by name and kind.
    specs.push(FileSpec {
        xattrs: vec![XattrSpec::new("com.apple.decmpfX", &decmpfs(99, 9))],
        ..FileSpec::file("System/Library/dyld/made-up_cache.unread")
    });
    if let Some(driverkit) = driverkit {
        for dir in [
            "System/DriverKit",
            "System/DriverKit/System",
            "System/DriverKit/System/Library",
            added::DRIVERKIT_CACHE_DIR,
        ] {
            specs.push(FileSpec::dir(dir));
        }
        for (name, data) in driverkit {
            specs.push(FileSpec {
                mode: 0o444,
                group: 80,
                ..FileSpec::with_data(&format!("{}/{name}", added::DRIVERKIT_CACHE_DIR), data)
            });
        }
        specs.push(FileSpec::file(&format!(
            "{}/made-up_driverkit.empty",
            added::DRIVERKIT_CACHE_DIR
        )));
    }
    for (name, data) in packed {
        specs.push(FileSpec {
            mode: 0o444,
            group: 80,
            xattrs: vec![
                XattrSpec::new("com.apple.decmpfX", &decmpfs(14, data.len())),
                XattrSpec::new("com.apple.ResourceForX", &lzbitmap_fork(data)),
            ],
            ..FileSpec::file(&format!("{}/{name}", added::CACHE_DIR))
        });
    }
    let mut container = write(&ContainerSpec {
        block_size: BS,
        block_count: (48 << 20) / u64::from(BS),
        uuid: *b"made-up-cryptex!",
        volumes: vec![VolumeSpec {
            files: specs,
            seal: Some(super::volume::Seal::sha256()),
            ..VolumeSpec::new("made-up cryptex", 0, [9; 16])
        }],
        time: TIME,
        crypto_sw: false,
    })
    .unwrap();
    name_attributes(&mut container);
    container
}

/// The dyld shared cache of the OS cryptex on the system volume (card
/// MC12e, stop S13): the system volume of the composed disk gains each
/// regular file of the cryptex's `System/Library/dyld` in its own
/// `System/Library/dyld`, a directory it did not have, with the bytes, the
/// permission bits, the owner and the group of the cryptex's file; the
/// seal covers them (the checker judges their file data hashes), through
/// the composer and from the written file alike. One file is compressed
/// in the cryptex and plain on the system volume, one is longer than a
/// piece the composer reads at once, one ends inside a block.
#[test]
fn the_system_volume_gains_the_shared_cache_of_the_cryptex() {
    let cache = [
        // 150,000 bytes that repeat every 300: its LZBITMAP chunks are
        // shorter than the plain data.
        ("made-up_cache_arm64e", bytes("cache", 300).repeat(500)),
        (
            "made-up_cache_arm64e.01",
            bytes("subcache", (added::PIECE + 3 * u64::from(BS)) as usize),
        ),
        ("made-up_cache_arm64e.symbols", bytes("symbols", 5_000)),
    ];
    // The first is compressed in the cryptex, as the real cache files
    // are; the others are plain data there.
    let cryptex = cryptex_image_with(&cache[1..], &cache[..1]);
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let mut i = inputs(&user, &agent);
    i.cryptex = Some(&cryptex);
    let d = compose(&i, &mut read).unwrap();
    let names: Vec<(String, u64)> = cache
        .iter()
        .map(|(n, data)| (n.to_string(), data.len() as u64))
        .collect();
    assert_eq!(d.system.cache, names);
    assert_eq!(
        d.system.cache_left_out,
        [
            "made-up_cache.empty (no data)",
            "made-up_cache.unread (decmpfs kind 99)",
            "System/DriverKit/System/Library/dyld (not in the cryptex)",
        ]
    );
    let file = tempfile::tempfile().unwrap();
    d.write_to(&file).unwrap();
    reads_back(&d, &d, &user, &agent);
    reads_back(&file, &d, &user, &agent);

    for disk in [&d as &dyn Source, &file] {
        let part = partition(disk, d.offset);
        let c = Container::open(&part).unwrap();
        let vols = volumes(&c);
        let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
        let dir = sys.lookup(&c, added::CACHE_DIR).unwrap();
        let listed: Vec<String> = sys
            .entries(&c, dir)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        let mut want: Vec<String> = cache.iter().map(|(n, _)| n.to_string()).collect();
        want.sort();
        let mut got = listed.clone();
        got.sort();
        assert_eq!(got, want, "the files of the cache and nothing else");
        let inode = sys.inode(&c, dir).unwrap();
        assert_eq!(inode.mode & S_IFMT, S_IFDIR);
        assert_eq!(inode.nchildren_or_nlink, cache.len() as i32);
        for (name, data) in &cache {
            let id = sys.child(&c, dir, name).unwrap();
            assert!(sys.read_file(&c, id).unwrap() == *data, "{name} differs");
            let inode = sys.inode(&c, id).unwrap();
            assert_eq!(inode.mode, rvolume::S_IFREG | 0o444, "{name}");
            assert_eq!(inode.nchildren_or_nlink, 1, "{name}");
            let value = &sys.records_of(&c, id, rvolume::APFS_TYPE_INODE).unwrap()[0];
            let value = value.value.as_ref().unwrap();
            // The owner and the group of the cryptex's file (page 75).
            assert_eq!(&value[72..80], [0, 0, 0, 0, 80, 0, 0, 0], "{name}");
        }
        // The directory above counts the new one, and its own file stays.
        let lib = sys.lookup(&c, "System/Library").unwrap();
        assert_eq!(sys.inode(&c, lib).unwrap().nchildren_or_nlink, 2);
        let id = sys.lookup(&c, SYSTEM_FILE).unwrap();
        assert_eq!(sys.read_file(&c, id).unwrap(), SYSTEM_TEXT);
    }
    authenticates(&partition(&d, d.offset), &d);

    // A changed byte of a cache file on the written disk is refused by
    // the seal: the composer hashed the data it wrote.
    let part = partition(&file, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    let id = sys
        .lookup(&c, &format!("{}/{}", added::CACHE_DIR, cache[1].0))
        .unwrap();
    let private = sys.inode(&c, id).unwrap().private_id;
    let block = sys.extents(&c, private).unwrap()[0].2;
    use std::os::unix::fs::FileExt;
    let at = d.offset + block * u64::from(BS) + 17;
    let mut b = [0u8; 1];
    file.read_exact_at(&mut b, at).unwrap();
    file.write_all_at(&[b[0] ^ 1], at).unwrap();
    let report = check::check(&partition(&file, d.offset));
    assert!(report.names().contains(&"file-data-hash"), "{report}");
}

/// The shared cache of DriverKit (card #2852, stop S31): where the cryptex
/// has `System/DriverKit/System/Library/dyld`, the system volume gains its
/// files in that directory, which it lacks, under the DriverKit directory
/// it has, with the bytes, the permission bits, the owner and the group of
/// the cryptex's files, after those of the main cache. The reports name a
/// file of that directory by its path; the seal covers both directories.
#[test]
fn the_system_volume_gains_the_driverkit_cache_of_the_cryptex() {
    let cache = [("made-up_cache_arm64e", bytes("cache", 7_000))];
    let driverkit = [
        ("made-up_cache_arm64e", bytes("driverkit", 9_000)),
        ("made-up_cache_arm64e.symbols", bytes("dk-symbols", 3_000)),
    ];
    let cryptex = cryptex_image_full(&cache, &[], Some(&driverkit));
    // The system volume has the DriverKit directory and a framework in
    // it, as macOS 13's has, and no cache directory there.
    let os = os_image_with(vec![
        FileSpec::dir("System/DriverKit"),
        FileSpec::dir("System/DriverKit/System"),
        FileSpec::dir("System/DriverKit/System/Library"),
        FileSpec::dir("System/DriverKit/System/Library/Frameworks"),
        FileSpec::with_data(
            "System/DriverKit/System/Library/Frameworks/version.plist",
            b"made-up",
        ),
    ]);
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let mut read = |n: &str| Ok(files.get(n).cloned());
    let mut i = inputs(&user, &agent);
    i.cryptex = Some(&cryptex);
    let d = compose(&i, &mut read).unwrap();
    let dk = added::DRIVERKIT_CACHE_DIR;
    assert_eq!(
        d.system.cache,
        [
            ("made-up_cache_arm64e".to_string(), 7_000),
            (format!("{dk}/made-up_cache_arm64e"), 9_000),
            (format!("{dk}/made-up_cache_arm64e.symbols"), 3_000),
        ]
    );
    assert_eq!(
        d.system.cache_left_out,
        [
            "made-up_cache.empty (no data)".to_string(),
            "made-up_cache.unread (decmpfs kind 99)".to_string(),
            format!("{dk}/made-up_driverkit.empty (no data)"),
        ]
    );
    let file = tempfile::tempfile().unwrap();
    d.write_to(&file).unwrap();
    reads_back(&file, &d, &user, &agent);
    let part = partition(&file, d.offset);
    let c = Container::open(&part).unwrap();
    let vols = volumes(&c);
    let sys = by_role(&vols, APFS_VOL_ROLE_SYSTEM);
    for (dir, files) in [(added::CACHE_DIR, &cache[..]), (dk, &driverkit[..])] {
        let at = sys.lookup(&c, dir).unwrap();
        assert_eq!(
            sys.inode(&c, at).unwrap().nchildren_or_nlink,
            files.len() as i32,
            "{dir}"
        );
        for (name, data) in files {
            let id = sys.child(&c, at, name).unwrap();
            assert!(sys.read_file(&c, id).unwrap() == *data, "{dir}/{name}");
            assert_eq!(sys.inode(&c, id).unwrap().mode, rvolume::S_IFREG | 0o444);
        }
    }
    // The DriverKit library directory counts the new one beside its
    // framework directory, and the framework's file stays.
    let lib = sys.lookup(&c, "System/DriverKit/System/Library").unwrap();
    assert_eq!(sys.inode(&c, lib).unwrap().nchildren_or_nlink, 2);
    let id = sys
        .lookup(
            &c,
            "System/DriverKit/System/Library/Frameworks/version.plist",
        )
        .unwrap();
    assert_eq!(sys.read_file(&c, id).unwrap(), b"made-up");
    authenticates(&partition(&d, d.offset), &d);
    authenticates(&part, &d);
}

/// What the composer refuses of a cryptex, each by name: a container whose
/// volume has no cache directory or no file in it, one with two volumes,
/// and a cache file that the system volume holds already.
#[test]
fn a_cryptex_the_composer_cannot_take_the_cache_from_is_refused_by_name() {
    let os = os_image();
    let user = user_container(&os).unwrap();
    let agent = agent();
    let files = files();
    let try_with = |os: &dyn Source, cryptex: &dyn Source| {
        let mut read = |n: &str| Ok(files.get(n).cloned());
        let mut i = inputs(os, &agent);
        i.cryptex = Some(cryptex);
        compose(&i, &mut read).err().unwrap()
    };

    // No file in the directory.
    let err = try_with(&user, &cryptex_image(&[]));
    assert!(
        err.contains("no file in System/Library/dyld that the composer reads")
            && err.contains("made-up_cache.unread (decmpfs kind 99)"),
        "{err}"
    );

    // No such directory: the made-up system image is a container too.
    let err = try_with(&user, &user);
    assert!(err.contains("no directory System/Library/dyld"), "{err}");

    // Two volumes.
    let two = write(&ContainerSpec {
        block_size: BS,
        block_count: ((1 << 30) + (1 << 20)) / u64::from(BS),
        uuid: *b"made-up-cryptex2",
        volumes: vec![
            VolumeSpec::new("one", 0, [9; 16]),
            VolumeSpec::new("two", 0, [10; 16]),
        ],
        time: TIME,
        crypto_sw: false,
    })
    .unwrap();
    let err = try_with(&user, &two);
    assert!(err.contains("has 2 volumes"), "{err}");

    // The system volume holds a file of that name already.
    let os = os_image_with(vec![
        FileSpec::dir("System/Library/dyld"),
        FileSpec::with_data("System/Library/dyld/made-up_cache", b"the volume's own"),
    ]);
    let user = user_container(&os).unwrap();
    let err = try_with(
        &user,
        &cryptex_image(&[("made-up_cache", bytes("c", 9_000))]),
    );
    assert!(
        err.contains("System/Library/dyld/made-up_cache is on the volume already"),
        "{err}"
    );
}
