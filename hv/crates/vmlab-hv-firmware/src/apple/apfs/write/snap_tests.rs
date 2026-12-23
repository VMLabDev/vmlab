//! A volume's snapshot (AW8; card MC12c-w3) against the reader and the
//! checker: made-up volumes with one snapshot and with none are accepted
//! and read back, a file reads the same through the snapshot, and each
//! broken copy is refused by the name of the rule it breaks. Every
//! container is made up here (C2).

use super::super::check::{self, Report, Rule, rules};
use super::super::container::Container;
use super::super::object::{self, OBJECT_TYPE_SNAPMETATREE, Storage};
use super::super::snapshot::{NUM_SNAPSHOTS_AT, SNAP_META_EXT_OID_AT, SNAP_NAME_OID, SnapMeta};
use super::super::testing;
use super::super::volume::{
    self as rvolume, APFS_TYPE_SNAP_NAME, APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_SYSTEM, S_IFREG, Volume,
};
use super::btree::{self, TreeSpec};
use super::files::{FileSpec, XattrSpec};
use super::volume::{VolumeSpec, dir_inode, jkey, snapshot_records};
use super::{ContainerSpec, Image, XID, put16, put32, put64, write};

const BS: u32 = 4096;
/// One GiB: room for two volumes (page 32).
const BLOCKS: u64 = (1 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;
/// A made-up name of the form the guide's snapshot has (page 101).
const NAME: &str = "com.apple.os.update-0123456789ABCDEF";
/// The block the made-up file's one extent names, far from the writer's
/// objects.
const FILE_BLOCK: u64 = BLOCKS - 16;
const HELLO: &[u8] = b"hello from a made-up snapshot\n";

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

/// The root holding `hello.txt`, one block at [`FILE_BLOCK`].
fn file_records() -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut r = super::tests::bare(false, 1);
    r.push(testing::inode(
        16,
        2,
        S_IFREG | 0o644,
        1,
        Some((HELLO.len() as u64, u64::from(BS))),
    ));
    r.push(testing::drec(2, "hello.txt", 16, S_IFREG, false));
    r.push(testing::dstream_id(16, 1));
    r.push(testing::file_extent(16, 0, u64::from(BS), FILE_BLOCK));
    r
}

/// A system and data group, the system volume with `snapshot`.
fn group(snapshot: Option<&str>) -> Vec<VolumeSpec> {
    let g = Some(*b"group-of-system!");
    vec![
        VolumeSpec {
            group: g,
            records: Some(file_records()),
            normalization_insensitive: false,
            snapshot: snapshot.map(str::to_string),
            ..VolumeSpec::new("Macintosh HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
        },
        VolumeSpec {
            group: g,
            ..VolumeSpec::new("Macintosh HD - Data", APFS_VOL_ROLE_DATA, [2; 16])
        },
    ]
}

fn image(snapshot: Option<&str>) -> Image {
    let mut img = write(&spec(group(snapshot))).unwrap();
    let mut data = vec![0u8; BS as usize];
    data[..HELLO.len()].copy_from_slice(HELLO);
    img.put(FILE_BLOCK * u64::from(BS), data);
    img
}

fn accepted(img: &Image) -> Report {
    let r = check::check(img);
    assert!(r.accepted(), "{r}");
    r
}

fn volumes(c: &Container<'_>) -> Vec<Volume> {
    rvolume::volumes(c)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

fn sb_u64(c: &Container<'_>, v: &Volume, at: usize) -> u64 {
    let b = c.block(v.addr).unwrap();
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

#[test]
fn a_volume_with_one_snapshot_is_accepted_and_reads_back() {
    let img = image(Some(NAME));
    let report = accepted(&img);
    assert!(
        !report.notes.iter().any(|n| n.contains("not judged")),
        "every block in use is reached: {report}"
    );
    let c = Container::open(&img).unwrap();
    let vols = volumes(&c);
    let v = &vols[0];

    let snaps = v.snapshots(&c).unwrap();
    assert_eq!(snaps.len(), 1);
    let s: &SnapMeta = &snaps[0];
    assert_eq!(s.name, NAME);
    assert_eq!(s.xid, XID);
    assert_eq!((s.create_time, s.change_time), (TIME, TIME));
    assert_eq!(s.flags, 0);
    // inum is the identifier the volume gave out last (N2).
    assert_eq!(s.inum, 17);
    assert_eq!(v.sb.next_obj_id, 18);
    assert_eq!(v.snapshot_named(&c, NAME).unwrap(), *s);
    assert!(v.snapshot_named(&c, "other").is_err());

    // The volume's fields (pages 55 and 56) and its object map (N4).
    assert_eq!(sb_u64(&c, v, NUM_SNAPSHOTS_AT), 1);
    assert_eq!(sb_u64(&c, v, SNAP_META_EXT_OID_AT), 0);
    assert_eq!(v.omap.snap_count, 1);
    assert_eq!(v.omap.most_recent_snap, XID);
    assert_ne!(v.omap.snapshot_tree_oid, 0);
    // A new extent-reference tree for the volume (page 55).
    assert_ne!(s.extentref_tree_oid, v.sb.extentref_tree_oid);

    // Neither superblock is in the count of the volume's blocks (O26).
    assert_eq!(sb_u64(&c, v, 88) + 2, sb_u64(&c, v, 224));

    // The snapshot's superblock: the volume's as of before it (N1, N3).
    let at = v.at_snapshot(&c, s).unwrap();
    assert_eq!(at.addr, s.sblock_oid);
    assert_eq!(at.sb.header.oid, s.sblock_oid);
    assert_eq!(at.sb.header.storage(), Some(Storage::Physical));
    assert_eq!(
        (
            at.sb.omap_oid,
            at.sb.extentref_tree_oid,
            at.sb.snap_meta_tree_oid
        ),
        (0, 0, 0)
    );
    assert_eq!(at.sb.next_obj_id, s.inum);
    assert_eq!(at.sb.volname, "Macintosh HD");
    assert_eq!(at.sb.root_tree_oid, v.sb.root_tree_oid);
    assert_eq!(sb_u64(&c, &at, NUM_SNAPSHOTS_AT), 0);

    // Round trip: the file reads the same in the volume and through the
    // snapshot, whose tree the object map finds as of its transaction.
    let now = v
        .read_file(&c, v.lookup(&c, "/hello.txt").unwrap())
        .unwrap();
    let then = at
        .read_file(&c, at.lookup(&c, "/hello.txt").unwrap())
        .unwrap();
    assert_eq!(now, HELLO);
    assert_eq!(then, HELLO);
    let all = |v: &Volume| v.records(&c, &|_| std::cmp::Ordering::Equal).unwrap();
    assert_eq!(all(v), all(&at));

    // The data volume has none.
    assert!(vols[1].snapshots(&c).unwrap().is_empty());
    assert_eq!(vols[1].omap.snapshot_tree_oid, 0);

    // The same inputs, the same container.
    assert_eq!(img.pieces, image(Some(NAME)).pieces);
}

#[test]
fn a_volume_with_no_snapshot_is_accepted() {
    let img = image(None);
    accepted(&img);
    let c = Container::open(&img).unwrap();
    for v in volumes(&c) {
        assert!(v.snapshots(&c).unwrap().is_empty());
        assert!(v.snapshot_named(&c, NAME).is_err());
        assert_eq!(sb_u64(&c, &v, NUM_SNAPSHOTS_AT), 0);
        assert_eq!(
            (
                v.omap.snap_count,
                v.omap.snapshot_tree_oid,
                v.omap.most_recent_snap
            ),
            (0, 0, 0)
        );
    }
    let v = &volumes(&c)[0];
    assert_eq!(v.sb.next_obj_id, 17);
    assert_eq!(
        v.read_file(&c, v.lookup(&c, "/hello.txt").unwrap())
            .unwrap(),
        HELLO
    );
}

#[test]
fn a_snapshot_in_a_container_of_one_volume_is_accepted() {
    let vol = VolumeSpec {
        snapshot: Some("s".into()),
        ..VolumeSpec::new("alone", 0, [9; 16])
    };
    let img = write(&spec(vec![vol])).unwrap();
    accepted(&img);
    let c = Container::open(&img).unwrap();
    let v = &volumes(&c)[0];
    let s = v.snapshot_named(&c, "s").unwrap();
    assert_eq!(s.inum, 16);
    assert_eq!(v.at_snapshot(&c, &s).unwrap().lookup(&c, "/").unwrap(), 2);
}

/// A volume whose files the writer places, with data and an attribute
/// stream, and a snapshot (O51; review note N2 of #2177): the physical
/// extents are in the snapshot's extent-reference tree and the volume's is
/// empty, the checker accepts it, and each file reads the same now and
/// through the snapshot. With the two trees exchanged the checker refuses
/// it: macOS 13.5 reverts the system volume to its snapshot, and that frees
/// what the volume's own tree names (card #2999, G320).
#[test]
fn a_volume_with_file_data_and_a_snapshot_is_accepted_and_reads_back() {
    let big: Vec<u8> = (0..11 * BS + 5).map(|i| (i * 7 + 3) as u8).collect();
    let attr: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
    let files = vec![
        FileSpec::dir("d"),
        FileSpec::with_data("d/one.txt", HELLO),
        FileSpec {
            extent_blocks: Some(3),
            xattrs: vec![XattrSpec::new("made.up", &attr)],
            ..FileSpec::with_data("d/big.bin", &big)
        },
    ];
    for case_insensitive in [false, true] {
        let vol = VolumeSpec {
            case_insensitive,
            files: files.clone(),
            snapshot: Some(NAME.into()),
            ..VolumeSpec::new("Data", APFS_VOL_ROLE_DATA, [7; 16])
        };
        let img = write(&spec(vec![vol])).unwrap();
        let report = accepted(&img);
        assert!(
            !report.notes.iter().any(|n| n.contains("not judged")),
            "every block in use is reached: {report}"
        );
        let c = Container::open(&img).unwrap();
        let v = &volumes(&c)[0];
        let s = v.snapshot_named(&c, NAME).unwrap();
        let at = v.at_snapshot(&c, &s).unwrap();
        for (path, want) in [("d/one.txt", HELLO), ("d/big.bin", &big[..])] {
            for vv in [v, &at] {
                let id = vv.lookup(&c, path).unwrap();
                assert_eq!(vv.read_file(&c, id).unwrap(), want, "{path}");
            }
        }
        for vv in [v, &at] {
            let id = vv.lookup(&c, "d/big.bin").unwrap();
            let x = vv.xattrs(&c, id).unwrap();
            assert_eq!(x, vec![(b"made.up".to_vec(), attr.clone())]);
        }
        // O51: the extents are the snapshot's; the volume's tree is empty.
        assert!(v.phys_extents(&c).unwrap().is_empty());
        assert!(!v.snapshot_extents(&c).is_empty());

        let (own, took) = (v.sb.extentref_tree_oid, s.extentref_tree_oid);
        let (vsb, meta) = (v.addr, v.sb.snap_meta_tree_oid);
        let mut swapped = img.clone();
        edit(&mut swapped, vsb, |b| put64(b, 144, took));
        edit(&mut swapped, meta, |b| {
            let at = b.windows(8).position(|w| w == took.to_le_bytes()).unwrap();
            put64(b, at, own);
        });
        let report = check::check(&swapped);
        assert_eq!(report.names(), ["snap-extentref"], "{report}");
    }
}

#[test]
fn the_writer_refuses_a_snapshot_name_it_cannot_write() {
    for name in [String::new(), "a".repeat(256), "a\0b".into()] {
        let mut vols = group(None);
        vols[0].snapshot = Some(name.clone());
        let e = write(&spec(vols)).unwrap_err();
        assert!(e.starts_with("[snap-name]"), "{name:?}: {e}");
    }
    // The longest name that fits: 255 bytes and its null (N5).
    let mut vols = group(None);
    vols[0].snapshot = Some("a".repeat(255));
    accepted(&write(&spec(vols)).unwrap());
}

// Each broken copy is refused by name.

struct Places {
    vsb: u64,
    data_vsb: u64,
    vomap: u64,
    nx_omap: u64,
    snap_tree: u64,
    omap_snap_tree: u64,
    sblock: u64,
    snap_extentref: u64,
    extentref: u64,
}

fn places(img: &Image) -> Places {
    let c = Container::open(img).unwrap();
    let vols = volumes(&c);
    let v = &vols[0];
    let s = &v.snapshots(&c).unwrap()[0];
    Places {
        vsb: v.addr,
        data_vsb: vols[1].addr,
        vomap: v.omap.addr,
        nx_omap: c.sb.omap_oid,
        snap_tree: v.sb.snap_meta_tree_oid,
        omap_snap_tree: v.omap.snapshot_tree_oid,
        sblock: s.sblock_oid,
        snap_extentref: s.extentref_tree_oid,
        extentref: v.sb.extentref_tree_oid,
    }
}

fn edit(img: &mut Image, addr: u64, f: impl FnOnce(&mut [u8])) {
    let b = img
        .piece_mut(addr * u64::from(BS))
        .expect("a written block");
    f(b);
    object::seal_checksum(b);
}

/// Write the snapshot metadata tree again at its block, of `records`.
fn rewrite_snap_tree(img: &mut Image, addr: u64, records: &[(Vec<u8>, Vec<u8>)]) {
    let spec = TreeSpec {
        node_size: BS as usize,
        storage: Storage::Physical,
        subtype: OBJECT_TYPE_SNAPMETATREE,
        fixed: None,
        xid: XID,
        hashed: None,
    };
    let mut given = false;
    let tree = btree::write(&spec, records, &mut || {
        assert!(!given, "one node");
        given = true;
        Ok((addr, addr))
    })
    .unwrap();
    img.put(addr * u64::from(BS), tree.nodes[0].bytes.clone());
}

/// The snapshot's two records as the writer makes them, changed by `f`.
fn snap_records_with(p: &Places, f: impl Fn(&mut Vec<(Vec<u8>, Vec<u8>)>)) -> Breaker {
    let (addr, er, sblock) = (p.snap_tree, p.snap_extentref, p.sblock);
    let mut records = snapshot_records(NAME, XID, er, sblock, 17, TIME);
    f(&mut records);
    Box::new(move |i: &mut Image| rewrite_snap_tree(i, addr, &records))
}

fn name_key(id: u64, name: &str) -> Vec<u8> {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    let mut k = jkey(id, APFS_TYPE_SNAP_NAME);
    k.extend((n.len() as u16).to_le_bytes());
    k.extend(n);
    k
}

#[test]
fn each_broken_snapshot_is_refused_by_name() {
    let good = image(Some(NAME));
    let p = places(&good);
    // The value of the first record of a root leaf of fixed sizes lies
    // just before the tree's information (page 126).
    let first_value = BS as usize - 40 - 16;
    let (vsb, data_vsb, vomap, nx_omap) = (p.vsb, p.data_vsb, p.vomap, p.nx_omap);
    let (sblock, omap_snap_tree, snap_extentref) = (p.sblock, p.omap_snap_tree, p.snap_extentref);
    let extentref = p.extentref;
    let cases: Vec<(Rule, Breaker)> = vec![
        // The snapshot's superblock (N1).
        (
            rules::SNAP_SUPERBLOCK,
            Box::new(move |i: &mut Image| edit(i, sblock, |b| put64(b, 128, vomap))),
        ),
        (
            rules::SNAP_SUPERBLOCK,
            Box::new(move |i: &mut Image| edit(i, sblock, |b| put64(b, 152, 1))),
        ),
        (
            rules::SNAP_SUPERBLOCK,
            Box::new(move |i: &mut Image| edit(i, sblock, |b| b[32] = b'X')),
        ),
        (
            rules::SNAP_SUPERBLOCK,
            Box::new(move |i: &mut Image| edit(i, sblock, |b| put32(b, 36, 1))),
        ),
        (
            rules::SNAP_SUPERBLOCK,
            Box::new(move |i: &mut Image| edit(i, sblock, |b| put64(b, 136, 999_999))),
        ),
        (
            rules::OBJECT_STORAGE,
            Box::new(move |i: &mut Image| edit(i, sblock, |b| put32(b, 24, 0xd))),
        ),
        // The volume's count and its extended metadata (N6, N8).
        (
            rules::SNAP_COUNT,
            Box::new(move |i: &mut Image| edit(i, vsb, |b| put64(b, NUM_SNAPSHOTS_AT, 2))),
        ),
        (
            rules::SNAP_COUNT,
            Box::new(move |i: &mut Image| edit(i, data_vsb, |b| put64(b, NUM_SNAPSHOTS_AT, 1))),
        ),
        (
            rules::SNAP_COUNT,
            Box::new(move |i: &mut Image| {
                edit(i, data_vsb, |b| put64(b, SNAP_META_EXT_OID_AT, 1030))
            }),
        ),
        (
            rules::SNAP_META_TREE,
            Box::new(move |i: &mut Image| edit(i, vsb, |b| put32(b, 124, 0x2))),
        ),
        // The object map's snapshot tree (page 47, N4).
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| edit(i, vomap, |b| put32(b, 36, 2))),
        ),
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| edit(i, vomap, |b| put64(b, 64, 7))),
        ),
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| edit(i, vomap, |b| put64(b, 56, 0))),
        ),
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| edit(i, vomap, |b| put32(b, 44, 0x2))),
        ),
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| edit(i, nx_omap, |b| put32(b, 36, 1))),
        ),
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| edit(i, omap_snap_tree, |b| put32(b, first_value, 0x4))),
        ),
        (
            rules::OMAP_SNAPSHOT,
            Box::new(move |i: &mut Image| {
                edit(i, omap_snap_tree, |b| put64(b, first_value + 8, 5))
            }),
        ),
        (
            rules::BTREE_SUBTYPE,
            Box::new(move |i: &mut Image| edit(i, omap_snap_tree, |b| put32(b, 28, 0))),
        ),
        // The snapshot's extent-reference tree (N3).
        (
            rules::SNAP_EXTENTREF,
            Box::new(move |i: &mut Image| edit(i, snap_extentref, |b| put32(b, 28, 0))),
        ),
        (
            rules::SNAP_EXTENTREF,
            snap_records_with(&p, move |r| put64(&mut r[0].1, 0, extentref)),
        ),
        (
            rules::SNAP_META_TREE,
            snap_records_with(&p, |r| put32(&mut r[0].1, 40, 0x2)),
        ),
        // The metadata record (N2, N5).
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| put32(&mut r[0].1, 44, 0x10)),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| put64(&mut r[0].1, 32, 2)),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| put64(&mut r[0].1, 32, 0)),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| put64(&mut r[0].1, 32, 18)),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| put16(&mut r[0].1, 48, 3)),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| {
                r[0].1.pop();
                r[0].1.push(b'x');
            }),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| {
                r[0].0 = jkey(XID + 4, 1);
                r[1].1 = (XID + 4).to_le_bytes().to_vec();
            }),
        ),
        (
            rules::SNAP_METADATA,
            snap_records_with(&p, |r| {
                let m = r[0].clone();
                r.insert(1, m);
            }),
        ),
        // The name record (N5, N6).
        (
            rules::SNAP_NAME,
            snap_records_with(&p, |r| r[1].1 = 5u64.to_le_bytes().to_vec()),
        ),
        (
            rules::SNAP_NAME,
            snap_records_with(&p, |r| r[1].0 = name_key(SNAP_NAME_OID, "other")),
        ),
        (
            rules::SNAP_NAME,
            snap_records_with(&p, |r| r[1].0 = name_key(7, NAME)),
        ),
        (rules::SNAP_NAME, snap_records_with(&p, |r| r[1].1.push(0))),
        (
            rules::SNAP_NAME,
            snap_records_with(&p, |r| {
                r.pop();
            }),
        ),
        (
            rules::SNAP_NAME,
            snap_records_with(&p, |r| {
                let mut second = r[1].clone();
                second.0 = name_key(SNAP_NAME_OID, "zzz");
                r.push(second);
            }),
        ),
        (
            rules::SNAP_META_TREE,
            snap_records_with(&p, |r| r.insert(0, dir_inode(16, 2, 0o755, 0, TIME))),
        ),
        // The tree the superblock of a snapshot is found by: the
        // volume's own superblock is virtual, with an object map.
        (
            rules::SNAP_SUPERBLOCK,
            snap_records_with(&p, move |r| put64(&mut r[0].1, 8, vsb)),
        ),
    ];
    for (n, (rule, f)) in cases.into_iter().enumerate() {
        let mut img = good.clone();
        f(&mut img);
        let r = check::check(&img);
        assert!(
            r.refuses(&rule),
            "case {n}: {} is not refused:\n{r}",
            rule.name
        );
    }
}
