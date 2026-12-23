//! The writer against the reader and the checker of MC12a (card MC12b1):
//! what the writer makes is accepted and reads back as written, and each
//! broken copy of it is refused by the name of the rule it breaks. Every
//! container is made up here (C2).

use std::cmp::Ordering;
use std::collections::HashMap;

use super::super::btree as reader;
use super::super::check::{self, Report, Rule, rules};
use super::super::container::{Container, OMAP_MANUALLY_MANAGED};
use super::super::object::{self, OBJECT_TYPE_OMAP, Storage};
use super::super::volume::{
    self as rvolume, APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE, APFS_TYPE_DIR_REC, APFS_VOL_ROLE_DATA,
    APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_SYSTEM, DREC_VAL_LEN, S_IFDIR,
};
use super::super::{Source, Window};
use super::btree::{self, TreeSpec};
use super::files::Naming;
use super::gpt::{self, DiskSpec};
use super::volume::{VolumeSpec, dir_inode, empty_records, jkey, record_order};
use super::{ContainerSpec, Image, XID, put16, put32, put64, write};

const BS: u32 = 4096;
/// One GiB: room for two volumes (page 32).
const BLOCKS: u64 = (1 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;

/// A change that breaks one rule of a written image.
type Breaker = Box<dyn Fn(&mut Image)>;

fn spec(volumes: Vec<VolumeSpec>) -> ContainerSpec {
    ContainerSpec {
        block_size: BS,
        block_count: BLOCKS,
        uuid: *b"made-up-by-tests",
        volumes,
        time: TIME,
        crypto_sw: false,
    }
}

fn accepted(img: &dyn Source) -> Report {
    let r = check::check(img);
    assert!(r.accepted(), "{r}");
    r
}

fn system_and_data() -> Vec<VolumeSpec> {
    let group = Some(*b"group-of-system!");
    vec![
        VolumeSpec {
            group,
            ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
        },
        VolumeSpec {
            group,
            case_insensitive: true,
            ..VolumeSpec::new("Macintosh HD - Data", APFS_VOL_ROLE_DATA, [2; 16])
        },
    ]
}

/// A directory entry, hashed (page 79) or plain.
fn drec(parent: u64, name: &str, id: u64, hashed: bool) -> (Vec<u8>, Vec<u8>) {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    let mut k = jkey(parent, APFS_TYPE_DIR_REC);
    if hashed {
        let hash = rvolume::name_hash(&n, false).expect("a UTF-8 name");
        k.extend((n.len() as u32 | (hash << 10)).to_le_bytes());
    } else {
        k.extend((n.len() as u16).to_le_bytes());
    }
    k.extend(n);
    let mut v = vec![0u8; DREC_VAL_LEN];
    put64(&mut v, 0, id);
    put16(&mut v, 16, S_IFDIR >> 12);
    (k, v)
}

/// How a case-sensitive volume names its files, with hashed keys or plain.
pub(super) fn naming(hashed: bool) -> Naming {
    Naming {
        case_insensitive: false,
        hashed,
    }
}

/// The records of an empty volume whose root holds `n` entries.
pub(super) fn bare(hashed: bool, n: u64) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut r = empty_records(naming(hashed), TIME);
    let root = jkey(2, rvolume::APFS_TYPE_INODE);
    let i = r.iter().position(|(k, _)| *k == root).expect("the root");
    put32(&mut r[i].1, 56, n as u32);
    r
}

/// The root, the private directory and `n` empty directories in the root.
fn many_dirs(n: u64, hashed: bool) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut r = bare(hashed, n);
    for i in 0..n {
        r.push(dir_inode(16 + i, 2, 0o755, 0, TIME));
        r.push(drec(2, &format!("dir{i:05}"), 16 + i, hashed));
    }
    r
}

// What the writer makes is accepted and reads back.

#[test]
fn an_empty_volume_is_accepted_and_reads_back() {
    let img = write(&spec(vec![VolumeSpec::new(
        "Preboot",
        APFS_VOL_ROLE_PREBOOT,
        [7; 16],
    )]))
    .unwrap();
    accepted(&img);
    let c = Container::open(&img).unwrap();
    assert_eq!(c.zero, c.sb, "block zero holds the checkpoint's superblock");
    assert_eq!(c.sb.block_count, BLOCKS);
    assert_eq!(c.sb.max_file_systems, 2);
    assert_eq!(c.sb.uuid, *b"made-up-by-tests");
    assert_eq!(c.sb.header.xid, XID);
    assert!(c.passed_over.is_empty());
    let vols = rvolume::volumes(&c).unwrap();
    assert_eq!(vols.len(), 1);
    let v = vols.into_iter().next().unwrap().unwrap();
    assert_eq!(v.sb.volname, "Preboot");
    assert_eq!(v.sb.role, APFS_VOL_ROLE_PREBOOT);
    assert_eq!(v.sb.fs_flags, rvolume::APFS_FS_UNENCRYPTED);
    assert_eq!(v.sb.next_obj_id, rvolume::MIN_USER_INO_NUM);
    assert_eq!(v.sb.next_doc_id, rvolume::MIN_DOC_ID, "stop S14 of MC12e");
    let root = v.root_dir(&c);
    assert_eq!(root, 2);
    assert!(v.inode(&c, root).unwrap().is_dir());
    assert!(v.inode(&c, 3).unwrap().is_dir());
    // The extent-reference and snapshot metadata trees are empty roots.
    for oid in [v.sb.extentref_tree_oid, v.sb.snap_meta_tree_oid] {
        let (_, bytes) = c.tree_root(oid, Storage::Physical, None).unwrap();
        let node = reader::Node::parse(bytes).unwrap();
        assert_eq!(node.nkeys, 0);
        assert_eq!(node.info.unwrap().node_count, 1);
    }
}

#[test]
fn a_volume_group_of_system_and_data_is_accepted() {
    let img = write(&spec(system_and_data())).unwrap();
    accepted(&img);
    let c = Container::open(&img).unwrap();
    let vols: Vec<_> = rvolume::volumes(&c)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(vols.len(), 2);
    assert_eq!(vols[0].sb.role, APFS_VOL_ROLE_SYSTEM);
    assert_eq!(vols[1].sb.role, APFS_VOL_ROLE_DATA);
    for v in &vols {
        assert_eq!(v.sb.volume_group_id, *b"group-of-system!");
        assert_ne!(v.sb.features & APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE, 0);
        assert_eq!(v.sb.fs_index as usize, v.index);
    }
    assert_eq!(
        vols[1].sb.incompatible_features & rvolume::APFS_INCOMPAT_CASE_INSENSITIVE,
        rvolume::APFS_INCOMPAT_CASE_INSENSITIVE
    );
    assert_eq!(vols[1].lookup(&c, "/").unwrap(), 2);
}

/// Several levels in the file-system tree and in the volume's object map,
/// and every record reads back as written.
fn several_levels(hashed: bool) {
    let n = 20_000;
    let records = many_dirs(n, hashed);
    let mut vol = VolumeSpec::new("Data", APFS_VOL_ROLE_DATA, [3; 16]);
    vol.normalization_insensitive = hashed;
    vol.records = Some(records.clone());
    let img = write(&spec(vec![vol])).unwrap();
    accepted(&img);
    let c = Container::open(&img).unwrap();
    let v = rvolume::volumes(&c)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    let (_, root) = v.fs_root(&c).unwrap();
    assert!(reader::Node::parse(root).unwrap().level >= 2);
    let (_, omap_root) = c
        .tree_root(v.omap.tree_oid, Storage::Physical, None)
        .unwrap();
    assert!(reader::Node::parse(omap_root).unwrap().level >= 1);
    let read: Vec<(Vec<u8>, Vec<u8>)> = v
        .records(&c, &|_| Ordering::Equal)
        .unwrap()
        .into_iter()
        .map(|r| (r.key, r.value.unwrap()))
        .collect();
    let mut want = records;
    want.sort_by(|a, b| record_order(hashed, &a.0, &b.0));
    assert_eq!(read, want);
    assert_eq!(v.sb.next_obj_id, 16 + n);
    assert_eq!(v.child(&c, 2, "dir02999").unwrap(), 16 + 2999);
    assert_eq!(v.lookup(&c, "/dir00042").unwrap(), 16 + 42);
}

#[test]
fn a_file_system_tree_of_several_levels_reads_back() {
    several_levels(false);
}

#[test]
fn hashed_directory_entries_of_several_levels_read_back() {
    several_levels(true);
}

/// Card MC12j (#2831, stop S26): every node of a tree a driver writes to
/// has the room Apple's implementation counts on. A tree of variable
/// sizes: the table of contents in increments of eight entries (page
/// 131), one at least, and free bytes for one more entry of the longest
/// key of page 134 with one more increment, unless the node holds one
/// record. A tree of fixed sizes: a table for every entry a node can hold
/// (page 125), and three quarters of them at most. The free space the
/// node names is the space between its keys and its values. The hashed
/// tree of a sealed volume stays as full as it gets.
#[test]
fn a_node_keeps_the_room_a_driver_inserts_into() {
    use super::super::btree::{DATA_START, INFO_LEN};
    use super::btree::{TOC_ENTRY_INCREMENT, key_max_size};
    assert_eq!(key_max_size(4096), (4096 - 56 - 40 - 8 * 8) / 4 - 8);
    let variable: Vec<(Vec<u8>, Vec<u8>)> = (0..3000u64)
        .map(|i| {
            let mut k = i.to_be_bytes().to_vec();
            k.extend(std::iter::repeat_n(b'k', (i % 200) as usize));
            // Every 500th value is one that leaves no room for a second
            // record: such a node holds it alone.
            let v = vec![
                b'v';
                if i % 500 == 7 {
                    3000
                } else {
                    (i % 90) as usize
                }
            ];
            (k, v)
        })
        .collect();
    let fixed: Vec<(Vec<u8>, Vec<u8>)> = (0..3000u64)
        .map(|i| (i.to_be_bytes().repeat(2), (i * 3).to_le_bytes().repeat(2)))
        .collect();
    let mut singles = 0;
    for (sizes, records) in [(None, &variable), (Some((16, 16)), &fixed)] {
        let spec = TreeSpec {
            node_size: BS as usize,
            storage: Storage::Physical,
            subtype: OBJECT_TYPE_OMAP,
            fixed: sizes,
            xid: XID,
            hashed: None,
        };
        let mut next = 100u64;
        let tree = btree::write(&spec, records, &mut || {
            next += 1;
            Ok((next, next))
        })
        .unwrap();
        assert!(tree.root_level >= 1);
        for n in &tree.nodes {
            let node = reader::Node::parse(n.bytes.clone()).unwrap();
            let (table, free) = (usize::from(node.table.len), usize::from(node.free.len));
            let nkeys = node.nkeys as usize;
            assert_eq!(node.table.off, 0);
            // The free space is what lies between the keys and the values.
            let keys_end = node.key_start() + usize::from(node.free.off);
            assert!(keys_end + free <= node.value_end());
            match sizes {
                None => {
                    assert_eq!(table % (TOC_ENTRY_INCREMENT * 8), 0);
                    assert!(table >= TOC_ENTRY_INCREMENT * 8 && table >= nkeys * 8);
                    assert!(table < (nkeys + TOC_ENTRY_INCREMENT) * 8);
                    let reserve = TOC_ENTRY_INCREMENT * 8 + key_max_size(BS as usize) + 8;
                    if nkeys == 1 {
                        singles += 1;
                    } else {
                        assert!(free >= reserve, "{free} free bytes in a node of {nkeys}");
                    }
                }
                Some((k, v)) => {
                    // A nonleaf node's value is an identifier, and
                    // `fsck_apfs` asks for the table of its own entries
                    // (card #3020): 576 bytes in an object map, whose leaf
                    // has 448.
                    let v = if node.level == 0 { v } else { 8 };
                    let slots = (BS as usize - DATA_START) / (k + v + 4);
                    assert_eq!(table, slots * 4);
                    assert_eq!(table, if node.level == 0 { 448 } else { 576 });
                    let fit = (BS as usize - DATA_START - INFO_LEN - table) / (k + v);
                    assert!(nkeys <= fit * 3 / 4, "{nkeys} of {fit}");
                    assert!(nkeys >= 1);
                }
            }
        }
    }
    assert!(singles >= 6);
    // An empty tree of fixed sizes, as a free queue is written: the whole
    // table, and no entry.
    let spec = TreeSpec {
        node_size: BS as usize,
        storage: Storage::Ephemeral,
        subtype: OBJECT_TYPE_OMAP,
        fixed: Some((16, 8)),
        xid: XID,
        hashed: None,
    };
    let tree = btree::write(&spec, &[], &mut || Ok((1, 1))).unwrap();
    let node = reader::Node::parse(tree.nodes[0].bytes.clone()).unwrap();
    assert_eq!(
        usize::from(node.table.len),
        (BS as usize - DATA_START) / 28 * 4
    );
    assert_eq!(node.nkeys, 0);
    // The hashed tree of a sealed volume: packed.
    let spec = TreeSpec {
        node_size: BS as usize,
        storage: Storage::Virtual,
        subtype: OBJECT_TYPE_OMAP,
        fixed: None,
        xid: XID,
        hashed: Some(btree::Hashed {
            root_oid: 50,
            hash: rvolume::HashType::Sha256,
        }),
    };
    let mut next = 100u64;
    let tree = btree::write(&spec, &variable[..400], &mut || {
        next += 1;
        Ok((next, next))
    })
    .unwrap();
    let first = reader::Node::parse(tree.nodes[0].bytes.clone()).unwrap();
    assert_eq!(usize::from(first.table.len), first.nkeys as usize * 8);
    assert!(usize::from(first.free.len) < 300);
}

/// The B-tree writer alone, against the reader's walk: one node, no
/// record, and several levels, of fixed and of variable sizes.
#[test]
fn the_btree_writer_round_trips() {
    for (fixed, count) in [
        (Some((16, 16)), 0u64),
        (Some((16, 16)), 1),
        (Some((16, 16)), 5000),
        (None, 0),
        (None, 3),
        (None, 4000),
    ] {
        let records: Vec<(Vec<u8>, Vec<u8>)> = (0..count)
            .map(|i| {
                let mut k = i.to_be_bytes().to_vec();
                let mut v = (i * 3).to_le_bytes().to_vec();
                if fixed.is_some() {
                    k.resize(16, 0);
                    v.resize(16, 0xa5);
                } else {
                    k.extend(std::iter::repeat_n(b'k', (i % 13) as usize));
                    v.extend(std::iter::repeat_n(b'v', (i % 29) as usize));
                }
                (k, v)
            })
            .collect();
        let spec = TreeSpec {
            node_size: BS as usize,
            storage: Storage::Physical,
            subtype: OBJECT_TYPE_OMAP,
            fixed,
            xid: XID,
            hashed: None,
        };
        let mut next = 100u64;
        let tree = btree::write(&spec, &records, &mut || {
            next += 1;
            Ok((next, next))
        })
        .unwrap();
        let nodes: HashMap<u64, Vec<u8>> = tree
            .nodes
            .iter()
            .map(|n| (n.addr, n.bytes.clone()))
            .collect();
        assert!(nodes.values().all(|n| object::checksum_ok(n)));
        let load = |oid: u64| {
            nodes
                .get(&oid)
                .map(|b| (oid, b.clone()))
                .ok_or_else(|| format!("no node {oid}"))
        };
        let mut leaves = Vec::new();
        let mut levels = Vec::new();
        reader::walk(
            tree.root_addr,
            nodes[&tree.root_addr].clone(),
            &load,
            &mut |visit| {
                levels.push(visit.node.level);
                if visit.node.level == 0 {
                    leaves.extend(
                        visit
                            .entries
                            .iter()
                            .map(|e| (e.key.clone(), e.value.clone().unwrap())),
                    );
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(leaves, records, "{fixed:?} {count}");
        assert_eq!(levels.len(), tree.nodes.len());
        let info = reader::Node::parse(nodes[&tree.root_addr].clone())
            .unwrap()
            .info
            .unwrap();
        assert_eq!(info.key_count, count);
        assert_eq!(info.node_count, tree.nodes.len() as u64);
        if count >= 4000 {
            assert!(tree.root_level >= 1, "{fixed:?}: one level");
        } else {
            assert_eq!(tree.root_level, 0);
        }
    }
}

#[test]
fn the_same_inputs_write_the_same_container() {
    let a = write(&spec(system_and_data())).unwrap();
    let b = write(&spec(system_and_data())).unwrap();
    assert_eq!(a.pieces, b.pieces);
}

#[test]
fn the_container_sits_in_a_gpt_disk() {
    for sector in [512u32, 4096] {
        let img = write(&spec(system_and_data())).unwrap();
        let disk_spec = DiskSpec {
            sector,
            size: img.size + (4 << 20),
            disk_guid: [0x11; 16],
            partition_guid: [0x22; 16],
            name: "vmlab".into(),
        };
        let (disk, offset) = gpt::compose(&disk_spec, &img, BS).unwrap();
        assert_eq!(offset % u64::from(BS), 0);
        let parts = gpt::partitions(&disk, sector).unwrap();
        assert_eq!(parts.len(), 1);
        let p = &parts[0];
        assert_eq!(p.type_guid, gpt::APFS_TYPE);
        assert_eq!(p.guid, [0x22; 16]);
        assert_eq!(p.name, "vmlab");
        assert_eq!(p.offset(sector), offset);
        assert_eq!(p.len(sector), img.size);
        let window = Window {
            inner: &disk,
            offset,
            len: p.len(sector),
        };
        accepted(&window);
        assert_eq!(
            rvolume::volumes(&Container::open(&window).unwrap())
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn the_apfs_partition_type_is_its_guid() {
    // 7C3457EF-0000-11AA-AA11-00306543ECAC, the first three fields
    // little-endian.
    assert_eq!(
        gpt::APFS_TYPE,
        [
            0xef, 0x57, 0x34, 0x7c, 0x00, 0x00, 0xaa, 0x11, 0xaa, 0x11, 0x00, 0x30, 0x65, 0x43,
            0xec, 0xac
        ]
    );
}

#[test]
fn a_broken_gpt_is_refused_by_name() {
    let img = write(&spec(vec![])).unwrap();
    let sector = 4096u32;
    let s = u64::from(sector);
    let disk_spec = DiskSpec {
        sector,
        size: img.size + (1 << 20),
        disk_guid: [1; 16],
        partition_guid: [2; 16],
        name: "c".into(),
    };
    let (disk, _) = gpt::compose(&disk_spec, &img, BS).unwrap();
    let total = disk.size / s;
    let cases: Vec<(&str, Breaker)> = vec![
        (
            gpt::rules::PROTECTIVE_MBR,
            Box::new(|d: &mut Image| d.piece_mut(0).unwrap()[0x1c2] = 0x07),
        ),
        (
            gpt::rules::SIGNATURE,
            Box::new(move |d: &mut Image| d.piece_mut(s).unwrap()[0] = b'X'),
        ),
        (
            gpt::rules::HEADER_CRC,
            Box::new(move |d: &mut Image| d.piece_mut(s).unwrap()[40] ^= 1),
        ),
        (
            gpt::rules::ENTRIES_CRC,
            Box::new(move |d: &mut Image| d.piece_mut(2 * s).unwrap()[33] ^= 1),
        ),
        (
            gpt::rules::ENTRIES_CRC,
            Box::new(move |d: &mut Image| {
                let backup = (total - 1 - 4) * s;
                d.piece_mut(backup).unwrap()[33] ^= 1;
            }),
        ),
    ];
    for (rule, f) in cases {
        let mut d = disk.clone();
        f(&mut d);
        let e = gpt::partitions(&d, sector).unwrap_err();
        assert!(e.starts_with(&format!("[{rule}]")), "{rule}: {e}");
    }
    let bigger = DiskSpec {
        size: img.size,
        ..disk_spec
    };
    assert!(gpt::compose(&bigger, &img, BS).is_err());
}

// Each broken copy of what the writer makes is refused by name.

/// The block at `addr`, changed by `f`, its checksum written again when
/// `reseal`.
fn edit(img: &mut Image, addr: u64, reseal: bool, f: impl FnOnce(&mut [u8])) {
    let b = img
        .piece_mut(addr * u64::from(BS))
        .expect("a written block");
    f(b);
    if reseal {
        object::seal_checksum(b);
    }
}

fn edit_superblock(img: &mut Image, f: impl Fn(&mut [u8])) {
    edit(img, 0, true, &f);
    edit(img, 2, true, &f);
}

fn refused(img: &Image, rule: &Rule) {
    let r = check::check(img);
    assert!(r.refuses(rule), "{} is not refused:\n{r}", rule.name);
}

/// The blocks of the written group's first volume: its superblock, its
/// object map, the root of its file-system tree.
fn places(img: &Image) -> (u64, u64, u64) {
    let c = Container::open(img).unwrap();
    let v = rvolume::volumes(&c)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    let (root, _) = v.fs_root(&c).unwrap();
    (v.addr, v.omap.addr, root)
}

#[test]
fn each_broken_copy_is_refused_by_name() {
    let good = write(&spec(system_and_data())).unwrap();
    let (vsb, vomap, fsroot) = places(&good);
    let spaceman = Container::open(&good).unwrap().sb.xp_data_base;
    let cases: Vec<(Rule, Breaker)> = vec![
        (
            rules::OBJECT_CHECKSUM,
            Box::new(move |i: &mut Image| edit(i, fsroot, false, |b| b[200] ^= 1)),
        ),
        (
            rules::BLOCK_ZERO,
            Box::new(|i: &mut Image| edit(i, 0, false, |b| b[100] ^= 1)),
        ),
        (
            rules::APFS_ROLE,
            Box::new(move |i: &mut Image| edit(i, vsb, true, |b| put16(b, 964, 3))),
        ),
        (
            rules::APFS_FS_INDEX,
            Box::new(move |i: &mut Image| edit(i, vsb, true, |b| put32(b, 36, 5))),
        ),
        (
            rules::VOLUME_GROUP,
            Box::new(move |i: &mut Image| edit(i, vsb, true, |b| put64(b, 40, 0))),
        ),
        (
            rules::APFS_MAGIC,
            Box::new(move |i: &mut Image| edit(i, vsb, true, |b| b[32] = b'X')),
        ),
        (
            rules::BTREE_COUNTS,
            Box::new(move |i: &mut Image| {
                edit(i, fsroot, true, |b| {
                    let at = b.len() - 40 + 24;
                    let n = u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
                    put64(b, at, n + 1);
                })
            }),
        ),
        (
            rules::BTREE_ORDER,
            Box::new(move |i: &mut Image| {
                // Swap the two entries of the table of contents.
                edit(i, fsroot, true, |b| {
                    let (x, y) = (b[56..64].to_vec(), b[64..72].to_vec());
                    b[56..64].copy_from_slice(&y);
                    b[64..72].copy_from_slice(&x);
                })
            }),
        ),
        (
            rules::OMAP_OBJECT,
            Box::new(move |i: &mut Image| {
                edit(i, vomap, true, |b| put32(b, 32, OMAP_MANUALLY_MANAGED))
            }),
        ),
        (
            rules::NX_EPHEMERAL_INFO,
            Box::new(|i: &mut Image| edit_superblock(i, |b| put64(b, 1312, 1))),
        ),
        (
            rules::NX_MAX_FILE_SYSTEMS,
            Box::new(|i: &mut Image| edit_superblock(i, |b| put32(b, 180, 1))),
        ),
        (
            rules::XID_VALID,
            Box::new(|i: &mut Image| edit_superblock(i, |b| put64(b, 96, XID))),
        ),
        (
            rules::CHECKPOINT_MAPPING,
            Box::new(move |i: &mut Image| edit(i, spaceman, true, |b| put32(b, 28, 1))),
        ),
    ];
    for (rule, f) in cases {
        let mut img = good.clone();
        f(&mut img);
        refused(&img, &rule);
    }
}

#[test]
fn the_writer_refuses_what_it_cannot_write() {
    let refuses = |s: &ContainerSpec, what: &str| {
        let e = write(s).unwrap_err();
        assert!(e.contains(what), "{what}: {e}");
    };
    let three = vec![
        VolumeSpec::new("a", 0, [1; 16]),
        VolumeSpec::new("b", 0, [2; 16]),
        VolumeSpec::new("c", 0, [3; 16]),
    ];
    refuses(&spec(three), "[nx-max-file-systems]");
    let mut two_systems = system_and_data();
    two_systems[1].role = APFS_VOL_ROLE_SYSTEM;
    refuses(&spec(two_systems), "[volume-group]");
    let mut alone = system_and_data();
    alone.pop();
    refuses(&spec(alone), "[volume-group]");
    refuses(&spec(vec![VolumeSpec::new("a", 3, [1; 16])]), "[apfs-role]");
    refuses(
        &ContainerSpec {
            block_count: 100,
            ..spec(vec![])
        },
        "[container-size]",
    );
    refuses(
        &ContainerSpec {
            block_size: 3000,
            ..spec(vec![])
        },
        "[block-size]",
    );
    let mut full = VolumeSpec::new("a", 0, [1; 16]);
    full.normalization_insensitive = false;
    full.records = Some(many_dirs(30_000, false));
    refuses(
        &ContainerSpec {
            block_count: 256,
            ..spec(vec![full])
        },
        "is full",
    );
    let mut big = VolumeSpec::new("a", 0, [1; 16]);
    let mut records = bare(true, 0);
    records.push((jkey(16, 4), vec![0; 5000]));
    big.records = Some(records);
    refuses(&spec(vec![big]), "does not fit a node");
    let mut twice = VolumeSpec::new("a", 0, [1; 16]);
    let mut records = bare(true, 0);
    records.push(records[0].clone());
    twice.records = Some(records);
    refuses(&spec(vec![twice]), "[btree-order]");
}

#[test]
fn a_written_container_is_a_file() {
    let img = write(&spec(system_and_data())).unwrap();
    let file = tempfile::tempfile().unwrap();
    img.write_to(&file).unwrap();
    accepted(&file);
}
