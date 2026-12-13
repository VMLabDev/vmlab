//! The sealed system volume in place (AW7's writer part; card MC12c-w4)
//! against the reader and the checker. The source is the made-up container
//! of [`testing`]: a sealed system volume of made-up files at blocks 30 to
//! 38 and a Preboot volume, made by hand, since the writer of MC12b writes
//! no sealed volume. Every name and byte is made up (C2).

use super::super::check;
use super::super::container::Container;
use super::super::testing::{self, BS, HELLO, Sparse};
use super::super::volume::{self as rvolume, APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE, Volume};
use super::super::{Source, u64_at};
use super::content::{
    AGENT_PATH, LAUNCH_DESCRIPTION, LAUNCH_PATH, data_volume, parse_firmlinks, vm_volume,
};
use super::inplace::{IN_PLACE, InPlace, compose, find};
use super::{ContainerSpec, VolumeSpec};

/// Two GiB: four volumes (page 32).
const BLOCKS: u64 = (2 << 30) / BS as u64;
const TIME: u64 = 1_700_000_000_000_000_000;
const GROUP: [u8; 16] = *b"group-of-system!";
const FIRMLINKS: &[u8] = b"/Library\tLibrary\n/Users\tUsers\n/private\tprivate\n";

fn agent() -> Vec<u8> {
    (0..70 * 1024 + 3)
        .map(|i: u32| (i.wrapping_mul(40_503) >> 7) as u8)
        .collect()
}

fn spec(volumes: Vec<VolumeSpec>) -> ContainerSpec {
    ContainerSpec {
        block_size: BS as u32,
        block_count: BLOCKS,
        uuid: *b"made-up-composed",
        volumes,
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

/// The volume at index `index` of `src`, as the writer keeps it.
fn kept(src: &dyn Source, index: usize) -> InPlace {
    let c = Container::open(src).unwrap();
    let v = volumes(&c).into_iter().find(|v| v.index == index).unwrap();
    find(&c, &v).unwrap()
}

/// The data volume and the VM volume beside the kept system volume.
fn beside(group: Option<[u8; 16]>) -> Vec<VolumeSpec> {
    let links = parse_firmlinks(FIRMLINKS).unwrap();
    let mut data = data_volume("Data", [2; 16], GROUP, &links, &agent()).unwrap();
    data.group = group;
    vec![data, vm_volume("VM", [3; 16])]
}

/// The made-up source with its system volume in the group [`GROUP`].
fn grouped_source() -> Sparse {
    let mut src = testing::container();
    src.edit(testing::SYS_SB, |b| {
        let features = u64_at(b, 40) | APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE;
        b[40..48].copy_from_slice(&features.to_le_bytes());
        b[1008..1024].copy_from_slice(&GROUP);
    });
    src
}

/// Every block of the source system volume is at the same address in
/// `composed`, with the same bytes.
fn same_blocks(src: &dyn Source, composed: &dyn Source, k: &InPlace) {
    let mut blocks = k.blocks.clone();
    for &(first, count) in blocks.ranges() {
        for b in first..first + count {
            let mut want = vec![0; BS];
            let mut got = vec![0; BS];
            src.read_at(b * BS as u64, &mut want).unwrap();
            composed.read_at(b * BS as u64, &mut got).unwrap();
            assert_eq!(want, got, "block {b}");
        }
    }
}

#[test]
fn the_reader_finds_every_block_of_the_system_volume() {
    let k = kept(&testing::container(), 0);
    let mut blocks = k.blocks.clone();
    assert_eq!(
        blocks.ranges(),
        [(testing::SYS_SB, testing::SYS_DATA - testing::SYS_SB + 1)]
    );
    assert_eq!(
        (k.index, k.oid, k.addr),
        (0, testing::SYS_OID, testing::SYS_SB)
    );
    assert_eq!(
        (k.omap_xid, k.xid, k.next_oid),
        (testing::XID, testing::XID, testing::NEXT_OID)
    );
    assert_eq!(k.group, None);
}

#[test]
fn the_composed_container_is_accepted_with_the_volume_in_place() {
    let src = testing::container();
    let k = kept(&src, 0);
    let composed = compose(&spec(beside(None)), &src, &k).unwrap();
    let report = check::check(&composed);
    assert!(report.accepted(), "{report}");
    assert!(
        !report.notes.iter().any(|n| n.contains("not judged")),
        "every block in use is reached, so the bitmap is judged both ways: {report}"
    );
    same_blocks(&src, &composed, &k);

    let c = Container::open(&composed).unwrap();
    assert_eq!(c.sb.header.xid, testing::XID);
    assert!(c.sb.next_oid > testing::NEXT_OID);
    let vols = volumes(&c);
    assert_eq!(vols.len(), 3);
    let sys = &vols[0];
    assert_eq!(
        (sys.index, sys.oid, sys.addr),
        (0, testing::SYS_OID, testing::SYS_SB)
    );
    assert!(sys.sb.sealed());
    let hello = sys.lookup(&c, "hello.txt").unwrap();
    assert_eq!(sys.read_file(&c, hello).unwrap(), HELLO);
    let integrity = sys.integrity(&c).unwrap();
    assert_eq!(integrity.root_hash.unwrap(), testing::root_hash(&src));
    // The writer's volumes take the other indices and identifiers past the
    // source's.
    assert_eq!((vols[1].index, vols[2].index), (1, 2));
    assert!(vols[1].oid >= testing::NEXT_OID && vols[2].oid >= testing::NEXT_OID);
    let data = &vols[1];
    let at = data.lookup(&c, AGENT_PATH.trim_start_matches('/')).unwrap();
    assert_eq!(data.read_file(&c, at).unwrap(), agent());
    let at = data
        .lookup(&c, LAUNCH_PATH.trim_start_matches('/'))
        .unwrap();
    assert_eq!(
        data.read_file(&c, at).unwrap(),
        LAUNCH_DESCRIPTION.as_bytes()
    );
}

#[test]
fn the_data_volume_joins_the_group_the_system_volume_names() {
    let src = grouped_source();
    let k = kept(&src, 0);
    assert_eq!(k.group, Some(GROUP));
    let composed = compose(&spec(beside(Some(GROUP))), &src, &k).unwrap();
    let report = check::check(&composed);
    assert!(report.accepted(), "{report}");
    same_blocks(&src, &composed, &k);
    let c = Container::open(&composed).unwrap();
    let vols = volumes(&c);
    assert_eq!(vols[0].sb.volume_group_id, GROUP);
    assert_eq!(vols[1].sb.volume_group_id, GROUP);

    // A data volume of another group has no system volume.
    let err = compose(&spec(beside(Some([9; 16]))), &src, &k)
        .err()
        .unwrap();
    assert!(err.starts_with("[volume-group]"), "{err}");
}

#[test]
fn a_kept_volume_keeps_its_index() {
    // The Preboot volume is volume 1 of the source; the VM volume takes 0.
    let src = testing::container();
    let k = kept(&src, 1);
    let composed = compose(&spec(vec![vm_volume("VM", [3; 16])]), &src, &k).unwrap();
    let report = check::check(&composed);
    assert!(report.accepted(), "{report}");
    same_blocks(&src, &composed, &k);
    let c = Container::open(&composed).unwrap();
    let vols = volumes(&c);
    assert_eq!(
        (vols[0].sb.volname.as_str(), vols[1].sb.volname.as_str()),
        ("VM", "Preboot")
    );
    assert_eq!(vols[1].index, 1);
}

#[test]
fn a_kept_block_in_the_checkpoint_area_is_refused_by_name() {
    // The source's file data moved to block 5: its own descriptor area has
    // room there, the new container's does not.
    let mut src = testing::container();
    let hello = src.block(testing::SYS_DATA).to_vec();
    src.block_mut(5).copy_from_slice(&hello);
    src.block_mut(testing::SYS_DATA).fill(0);
    src.edit(testing::SYS_FEXT, |b| {
        let mut want = (BS as u64).to_le_bytes().to_vec();
        want.extend(testing::SYS_DATA.to_le_bytes());
        let at = b.windows(16).position(|w| w == want.as_slice()).unwrap();
        b[at + 8..at + 16].copy_from_slice(&5u64.to_le_bytes());
    });
    let k = kept(&src, 0);
    let err = compose(&spec(beside(None)), &src, &k).err().unwrap();
    assert!(err.starts_with(&format!("[{}]", IN_PLACE.name)), "{err}");
    assert!(
        err.contains("block 5 ") && err.contains("checkpoint descriptor area"),
        "{err}"
    );

    // At block zero.
    let mut k0 = kept(&testing::container(), 0);
    k0.blocks.add(0, 1);
    let err = compose(&spec(beside(None)), &testing::container(), &k0)
        .err()
        .unwrap();
    assert!(
        err.contains("[in-place]") && err.contains("block zero"),
        "{err}"
    );
}

#[test]
fn a_kept_block_under_a_callers_file_extent_is_refused_by_name() {
    let src = testing::container();
    let k = kept(&src, 0);
    let mut v = vm_volume("VM", [3; 16]);
    v.records = Some(vec![testing::file_extent(
        16,
        0,
        BS as u64,
        testing::SYS_ROOT,
    )]);
    let err = compose(&spec(vec![v]), &src, &k).err().unwrap();
    assert!(err.starts_with("[in-place]"), "{err}");
    assert!(
        err.contains(&format!("block {} ", testing::SYS_ROOT)) && err.contains("volume VM"),
        "{err}"
    );
}

#[test]
fn a_kept_block_past_the_new_container_is_refused_by_name() {
    let src = testing::container();
    let mut k = kept(&src, 0);
    k.blocks.add(BLOCKS + 4, 1);
    let err = compose(&spec(beside(None)), &src, &k).err().unwrap();
    assert!(
        err.starts_with("[in-place]") && err.contains("past the new container"),
        "{err}"
    );
}

#[test]
fn a_volume_the_checker_refuses_is_not_kept() {
    let mut src = testing::container();
    // A broken checksum of its integrity metadata.
    src.poke(testing::SYS_INTEGRITY, |b| b[0] ^= 1);
    let c = Container::open(&src).unwrap();
    let v = volumes(&c).into_iter().next().unwrap();
    let err = find(&c, &v).err().unwrap();
    assert!(
        err.starts_with("[in-place]") && err.contains("object-checksum"),
        "{err}"
    );
}

#[test]
fn the_composed_container_writes_to_a_file() {
    let src = testing::container();
    let k = kept(&src, 0);
    let composed = compose(&spec(beside(None)), &src, &k).unwrap();
    let file = tempfile::tempfile().unwrap();
    composed.write_to(&file).unwrap();
    let report = check::check(&file);
    assert!(report.accepted(), "{report}");
    same_blocks(&src, &file, &k);
}
