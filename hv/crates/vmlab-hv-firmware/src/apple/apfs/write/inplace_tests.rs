//! The sealed system volume in place (AW7's writer part; card MC12c-w4)
//! against the reader and the checker. The source is the made-up container
//! of [`testing`]: a sealed system volume of made-up files at blocks 30 to
//! 38 and a Preboot volume, made by hand, since the writer of MC12b writes
//! no sealed volume. Every name and byte is made up (C2).

use super::super::check;
use super::super::container::Container;
use super::super::spaceman::{Blocks, Spaceman};
use super::super::testing::{self, BS, HELLO, Sparse};
use super::super::volume::{self as rvolume, APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE, Volume};
use super::super::{Source, u64_at};
use super::content::{
    AGENT_PATH, LAUNCH_DESCRIPTION, LAUNCH_PATH, data_volume, parse_firmlinks, vm_volume,
};
use super::inplace::{IN_PLACE, InPlace, compose, find, place_plan};
use super::spaceman::Plan;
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
        crypto_sw: false,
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

/// Whether a block of `kept` lies in a checkpoint area of `c`.
fn in_an_area(c: &Container<'_>, kept: &mut Blocks) -> bool {
    overlaps(kept, c.sb.xp_desc_base, u64::from(c.sb.desc_count()))
        || overlaps(kept, c.sb.xp_data_base, u64::from(c.sb.data_count()))
}

#[test]
fn the_checkpoint_areas_move_past_a_kept_block_and_block_zero_is_refused() {
    // The source's file data moved to block 5: its own descriptor area has
    // room there, the new container's would cover it. That area does not fit
    // before the volume's other blocks either.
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
    let composed = compose(&spec(beside(None)), &src, &k).unwrap();
    let report = check::check(&composed);
    assert!(report.accepted(), "{report}");
    let c = Container::open(&composed).unwrap();
    assert_eq!(c.sb.xp_desc_base, testing::SYS_FEXT + 1);
    assert!(!in_an_area(&c, &mut k.blocks.clone()));
    same_blocks(&src, &composed, &k);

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

/// The ring and the internal pool the writer would place at `start`, as
/// (first block, count).
fn ring_and_pool(plan: &Plan) -> (u64, u64) {
    (plan.ip_bm_base, plan.end() - plan.ip_bm_base)
}

/// Whether any kept block lies in the `count` blocks from `first`.
fn overlaps(kept: &mut Blocks, first: u64, count: u64) -> bool {
    kept.ranges()
        .iter()
        .any(|&(s, n)| s < first + count && first < s + n)
}

/// N1 of the review of #2213: a kept block where the space manager's ring
/// would start moves the ring and the internal pool past it, and when the
/// moved pool lands on another kept block, past that one too: the loop of
/// `place_plan` runs twice, and what it places overlaps no kept block.
#[test]
fn a_kept_block_at_the_rings_start_moves_the_ring_past_it() {
    let start = 17;
    let free = Plan::new(BS as u32, BLOCKS, start).unwrap();
    let (base, len) = ring_and_pool(&free);
    assert_eq!(base, start);

    // One kept block at the ring's start: the ring starts right after it.
    let mut kept = Blocks::new();
    kept.add(start, 1);
    let plan = place_plan(BS as u32, BLOCKS, start, &mut kept).unwrap();
    assert_eq!(plan.ip_bm_base, start + 1);
    assert!(!overlaps(&mut kept, plan.ip_bm_base, len));

    // A second kept block on the last block of the moved pool: the ring
    // moves again, past it.
    let second = start + 1 + len - 1;
    kept.add(second, 3);
    let plan = place_plan(BS as u32, BLOCKS, start, &mut kept).unwrap();
    assert_eq!(plan.ip_bm_base, second + 3);
    let (base, moved_len) = ring_and_pool(&plan);
    assert_eq!(moved_len, len, "the ring and the pool keep their size");
    assert!(!overlaps(&mut kept, base, moved_len));
}

/// The same in a composed container: the made-up sealed volume's blocks 30
/// to 38 lie where the writer would put its checkpoint data area, so that
/// area starts past them, the ring right after it, the superblock and the
/// space manager name them there, and the container is accepted with every
/// block in use reached.
#[test]
fn the_composed_areas_and_ring_lie_past_the_kept_blocks() {
    let src = testing::container();
    let k = kept(&src, 0);
    let composed = compose(&spec(beside(None)), &src, &k).unwrap();
    let report = check::check(&composed);
    assert!(report.accepted(), "{report}");
    assert!(
        !report.notes.iter().any(|n| n.contains("not judged")),
        "{report}"
    );

    let c = Container::open(&composed).unwrap();
    let desc_end = c.sb.xp_desc_base + u64::from(c.sb.desc_count());
    let mut blocks = k.blocks.clone();
    assert!(
        overlaps(&mut blocks, desc_end, u64::from(c.sb.data_count())),
        "the kept blocks lie in a data area placed at block {desc_end}"
    );
    assert_eq!(c.sb.xp_data_base, testing::SYS_DATA + 1);
    assert!(!in_an_area(&c, &mut blocks));

    let (_, bytes) = c.ephemeral(c.sb.spaceman_oid).unwrap();
    let sm = Spaceman::read(&bytes).unwrap();
    assert_eq!(
        sm.ip_bm_base,
        c.sb.xp_data_base + u64::from(c.sb.data_count()),
        "the ring starts right after the data area"
    );
    let pool_end = sm.ip_base + sm.ip_block_count;
    assert!(!overlaps(
        &mut blocks,
        sm.ip_bm_base,
        pool_end - sm.ip_bm_base
    ));
    same_blocks(&src, &composed, &k);
}
