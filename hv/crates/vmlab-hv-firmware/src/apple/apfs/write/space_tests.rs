//! The space manager and the reaper of the writer (card MC12b2: AW2, AW9)
//! against the checker: the free counts match the blocks in use on a
//! container of several volumes, on a full one and on a nearly empty one,
//! and each broken form is refused by the name of its rule. Every
//! container is made up here (C2).

use super::super::check::{self, Report, Rule, rules};
use super::super::container::Container;
use super::super::object;
use super::super::spaceman::{
    self as sm, Reaper, SD_MAIN, SFQ_IP, SFQ_MAIN, Spaceman, blocks_per_chunk,
};
use super::super::testing;
use super::super::volume::{
    APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_RECOVERY, APFS_VOL_ROLE_SYSTEM,
    APFS_VOL_ROLE_VM, S_IFREG,
};
use super::tests::bare;
use super::volume::VolumeSpec;
use super::{ContainerSpec, Image, XID, data_blocks, desc_blocks, put16, put32, put64, write};

const BS: u32 = 4096;
const TIME: u64 = 1_700_000_000_000_000_000;

fn spec(block_count: u64, volumes: Vec<VolumeSpec>) -> ContainerSpec {
    ContainerSpec {
        block_size: BS,
        block_count,
        uuid: *b"made-up-by-tests",
        volumes,
        time: TIME,
        crypto_sw: false,
    }
}

/// The checker accepts the image and judges its bitmap both ways: no note
/// says a block was not judged.
fn accepted(img: &Image) -> Report {
    let r = check::check(img);
    assert!(r.accepted(), "{r}");
    assert!(!r.notes.iter().any(|n| n.contains("not judged")), "{r}");
    r
}

fn spaceman(img: &Image) -> (u64, Spaceman, Vec<u8>) {
    let c = Container::open(img).unwrap();
    let (addr, bytes) = c.ephemeral(c.sb.spaceman_oid).unwrap();
    (addr, Spaceman::read(&bytes).unwrap(), bytes)
}

/// The blocks the chunk bitmaps mark, counted from the bitmaps alone.
fn marked(img: &Image) -> u64 {
    let c = Container::open(img).unwrap();
    let (_, s, bytes) = spaceman(img);
    let main = s.dev[SD_MAIN];
    let mut cibs: Vec<u64> = (0..u64::from(if main.cab_count > 0 {
        main.cab_count
    } else {
        main.cib_count
    }))
        .map(|i| super::super::u64_at(&bytes, main.addr_offset as usize + 8 * i as usize))
        .collect();
    if main.cab_count > 0 {
        cibs = cibs
            .iter()
            .flat_map(|cab| {
                let b = c.block(*cab).unwrap();
                let n = super::super::u32_at(&b, 36) as usize;
                (0..n)
                    .map(|j| super::super::u64_at(&b, 40 + 8 * j))
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    let mut total = 0;
    for cib in cibs {
        let b = c.block(cib).unwrap();
        for j in 0..super::super::u32_at(&b, 36) as usize {
            let bitmap = super::super::u64_at(&b, 40 + 32 * j + 24);
            if bitmap != 0 {
                total += sm::ones(&c.block(bitmap).unwrap());
            }
        }
    }
    total
}

/// The free count is the blocks the bitmaps leave free, and the checker
/// finds exactly the marked blocks in use.
fn counts_hold(img: &Image, block_count: u64) -> u64 {
    accepted(img);
    let (_, s, _) = spaceman(img);
    let free = s.dev[SD_MAIN].free_count;
    assert_eq!(free + marked(img), block_count);
    free
}

fn volumes(n: usize) -> Vec<VolumeSpec> {
    let roles = [
        APFS_VOL_ROLE_SYSTEM,
        APFS_VOL_ROLE_DATA,
        APFS_VOL_ROLE_PREBOOT,
        APFS_VOL_ROLE_RECOVERY,
        APFS_VOL_ROLE_VM,
        0,
        0,
        0,
    ];
    (0..n)
        .map(|i| {
            VolumeSpec::new(
                &format!("Volume {i}"),
                roles[i % roles.len()],
                [i as u8 + 1; 16],
            )
        })
        .collect()
}

#[test]
fn a_container_of_several_volumes_counts_its_blocks() {
    // 100 GiB: 800 chunks in 7 chunk-info blocks, eight volumes.
    let blocks = (100u64 << 30) / u64::from(BS);
    let img = write(&spec(blocks, volumes(8))).unwrap();
    let free = counts_hold(&img, blocks);
    let (_, s, _) = spaceman(&img);
    assert_eq!(s.dev[SD_MAIN].chunk_count, 800);
    assert_eq!(s.dev[SD_MAIN].cib_count, 7);
    assert_eq!(s.dev[SD_MAIN].cab_count, 0);
    assert_eq!(s.ip_block_count, 3 * (800 + 7));
    assert_eq!(s.ip_bm_block_count, 16 * s.ip_bm_size_in_blocks);
    assert_eq!(s.fq[SFQ_MAIN].node_limit, 512);
    assert_eq!(s.fq[SFQ_IP].node_limit, sm::ip_fq_node_limit(800));
    let areas = u64::from(desc_blocks(blocks) + data_blocks(blocks, 4));
    assert!(free > blocks - areas - 3000, "{free}");
    let c = Container::open(&img).unwrap();
    assert_eq!(super::super::volume::volumes(&c).unwrap().len(), 8);
}

#[test]
fn a_system_and_data_group_counts_its_blocks() {
    let group = Some(*b"group-of-system!");
    let mut v = volumes(2);
    for x in &mut v {
        x.group = group;
    }
    let blocks = (1u64 << 30) / u64::from(BS);
    let img = write(&spec(blocks, v)).unwrap();
    counts_hold(&img, blocks);
}

/// A file that fills every block the writer leaves free.
fn full(block_count: u64, first: u64) -> ContainerSpec {
    let len = (block_count - first) * u64::from(BS);
    let mut records = bare(false, 1);
    records.push(testing::inode(16, 2, S_IFREG | 0o644, 1, Some((len, len))));
    records.push(testing::drec(2, "fill", 16, S_IFREG, false));
    records.push(testing::dstream_id(16, 1));
    records.push(testing::file_extent(16, 0, len, first));
    let mut v = VolumeSpec::new("Data", APFS_VOL_ROLE_DATA, [9; 16]);
    v.normalization_insensitive = false;
    v.records = Some(records);
    spec(block_count, vec![v])
}

#[test]
fn a_full_container_has_no_free_block() {
    // The smallest container, 1 MiB: what an empty volume leaves free,
    // then a file over all of it.
    let blocks = (1u64 << 20) / u64::from(BS);
    let empty = write(&spec(
        blocks,
        vec![VolumeSpec::new("Data", APFS_VOL_ROLE_DATA, [9; 16])],
    ))
    .unwrap();
    let free = counts_hold(&empty, blocks);
    assert!(free > 0);
    let img = write(&full(blocks, blocks - free)).unwrap();
    assert_eq!(counts_hold(&img, blocks), 0);
    // One block more for the file and the metadata no longer fits.
    let e = write(&full(blocks, blocks - free - 1)).unwrap_err();
    assert!(e.contains("[container-size]"), "{e}");
}

#[test]
fn a_nearly_empty_container_uses_cib_address_blocks() {
    // 10 TiB: 81920 chunks, 651 chunk-info blocks behind two CIB address
    // blocks, an internal pool whose bitmap is eight blocks.
    let blocks = (10u64 << 40) / u64::from(BS);
    let img = write(&spec(blocks, volumes(1))).unwrap();
    let free = counts_hold(&img, blocks);
    let (_, s, _) = spaceman(&img);
    let main = s.dev[SD_MAIN];
    assert_eq!(main.chunk_count, 81_920);
    assert_eq!(main.cib_count, 651);
    assert_eq!(main.cab_count, 2);
    assert_eq!(s.ip_bm_size_in_blocks, 8);
    assert_eq!(s.ip_bm_block_count, 128);
    // The internal pool spans chunks, and nothing else is in use.
    assert!(s.ip_block_count > blocks_per_chunk(BS));
    let areas = u64::from(desc_blocks(blocks) + data_blocks(blocks, 4));
    assert!(
        blocks - free < areas + s.ip_block_count + 300,
        "{}",
        blocks - free
    );
}

/// G221 (card #2999): in a checkpoint data area of eight blocks macOS 13.5
/// failed syncs and writes with ENOSPC, and with the sizes of S19 none. The
/// sizes are those of [`super::super::spaceman::FACTS`]; 10,223,349 blocks
/// is the container of the build's disk of 40 GiB.
#[test]
fn the_checkpoint_areas_have_the_sizes_of_newfs_at_every_size() {
    for (blocks, desc, data) in [
        (1u64 << 8, 8u32, 52u32),
        (4_545, 8, 124),
        (13_633, 8, 160),
        (36_353, 8, 308),
        (1 << 17, 12, 388),
        (131_777, 12, 648),
        (1 << 18, 20, 992),
        ((1 << 18) + 1, 20, 1_248),
        // A step whose last term is below zero.
        (7 << 17, 33, 3_684),
        (1 << 20, 35, 4_112),
        (31 << 17, 95, 10_000),
        (10_223_349, 215, 21_776),
        (50 << 18, 280, 27_672),
    ] {
        assert_eq!(
            (desc_blocks(blocks), data_blocks(blocks, 4)),
            (desc, data),
            "{blocks} blocks"
        );
        let img = write(&spec(blocks, Vec::new())).unwrap();
        accepted(&img);
        let c = Container::open(&img).unwrap();
        assert_eq!((c.sb.desc_count(), c.sb.data_count()), (desc, data));
    }
    // A container whose space manager is larger than its share of S19.
    assert_eq!(data_blocks(1 << 8, 100), 400);
}

#[test]
fn the_reaper_is_empty() {
    let img = write(&spec((1u64 << 30) / u64::from(BS), volumes(1))).unwrap();
    let c = Container::open(&img).unwrap();
    let (_, bytes) = c.ephemeral(c.sb.reaper_oid).unwrap();
    let r = Reaper::read(&bytes).unwrap();
    assert_eq!(r.next_reap_id, 1);
    assert_eq!(r.flags, sm::NR_BHM_FLAG);
    assert_eq!(r.state_buffer_size as usize, BS as usize - sm::REAPER_LEN);
    assert!(bytes[sm::REAPER_LEN..].iter().all(|b| *b == 0));
    assert_eq!(r.head, 0);
    assert_eq!(c.mappings().count(), 4);
}

#[test]
fn the_same_inputs_write_the_same_space_manager() {
    let a = write(&spec((1u64 << 30) / u64::from(BS), volumes(2))).unwrap();
    let b = write(&spec((1u64 << 30) / u64::from(BS), volumes(2))).unwrap();
    assert_eq!(a.pieces, b.pieces);
}

// Each broken form is refused by name.

type Breaker = Box<dyn Fn(&mut Image, &Places)>;

/// Where the parts of the space manager of the broken image lie.
struct Places {
    spaceman: u64,
    cib: u64,
    chunk0_bitmap: u64,
    ip_fq: u64,
    reaper: u64,
}

fn places(img: &Image) -> Places {
    let c = Container::open(img).unwrap();
    let (addr, s, bytes) = spaceman(img);
    let main = s.dev[SD_MAIN];
    let cib = super::super::u64_at(&bytes, main.addr_offset as usize);
    let cb = c.block(cib).unwrap();
    let (ip_fq, _) = c.ephemeral(s.fq[SFQ_IP].tree_oid).unwrap();
    let (reaper, _) = c.ephemeral(c.sb.reaper_oid).unwrap();
    Places {
        spaceman: addr,
        cib,
        chunk0_bitmap: super::super::u64_at(&cb, 40 + 24),
        ip_fq,
        reaper,
    }
}

fn edit(img: &mut Image, addr: u64, reseal: bool, f: impl FnOnce(&mut [u8])) {
    let b = img
        .piece_mut(addr * u64::from(BS))
        .expect("a written block");
    f(b);
    if reseal {
        object::seal_checksum(b);
    }
}

fn flip(b: &mut [u8], bit: u64) {
    b[(bit / 8) as usize] ^= 1 << (bit % 8);
}

#[test]
fn each_broken_space_manager_is_refused_by_name() {
    let good = write(&spec((1u64 << 30) / u64::from(BS), volumes(2))).unwrap();
    accepted(&good);
    let p = places(&good);
    assert_eq!(
        p.spaceman,
        1 + u64::from(desc_blocks((1 << 30) / u64::from(BS)))
    );
    let main = 48 + 48 * SD_MAIN;
    let cases: Vec<(Rule, Breaker)> = vec![
        (
            rules::SPACEMAN_FLAGS,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put32(b, 144, 2))),
        ),
        (
            rules::SPACEMAN_FLAGS,
            // Versioned, with the size of the form without it.
            Box::new(|i, p| {
                edit(i, p.spaceman, true, |b| {
                    put32(b, 144, sm::SM_FLAG_VERSIONED);
                    put32(b, 340, sm::STRUCT_LEN as u32);
                })
            }),
        ),
        (
            rules::SPACEMAN_GEOMETRY,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put32(b, 36, 4096))),
        ),
        (
            rules::SPACEMAN_GEOMETRY,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put32(b, 40, 1))),
        ),
        (
            rules::SPACEMAN_OFFSETS,
            Box::new(move |i, p| edit(i, p.spaceman, true, |b| put32(b, main + 32, 200))),
        ),
        (
            rules::SPACEMAN_OFFSETS,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put32(b, 332, 4095))),
        ),
        (
            rules::SPACEMAN_DEVICE,
            Box::new(move |i, p| {
                edit(i, p.spaceman, true, |b| {
                    let n = super::super::u64_at(b, main + 8);
                    put64(b, main + 8, n + 1);
                })
            }),
        ),
        (
            rules::SPACEMAN_DEVICE,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put64(b, 48 + 48, 5))),
        ),
        (
            rules::CHUNK_INFO_BLOCK,
            Box::new(|i, p| edit(i, p.cib, true, |b| put32(b, 32, 3))),
        ),
        (
            rules::CHUNK_INFO_BLOCK,
            Box::new(|i, p| edit(i, p.cib, true, |b| put32(b, 28, 1))),
        ),
        (
            rules::CHUNK_INFO_BLOCK,
            // A CIB of a transaction above the space manager's.
            Box::new(|i, p| edit(i, p.cib, true, |b| put64(b, 16, XID + 1))),
        ),
        (
            rules::CHUNK_INFO,
            Box::new(|i, p| edit(i, p.cib, true, |b| put64(b, 40 + 8, 7))),
        ),
        (
            rules::CHUNK_INFO,
            Box::new(|i, p| edit(i, p.cib, true, |b| put64(b, 40, 0))),
        ),
        (
            rules::CHUNK_INFO,
            // A bitmap outside the internal pool.
            Box::new(|i, p| edit(i, p.cib, true, |b| put64(b, 40 + 24, 3))),
        ),
        (
            rules::FREE_COUNT,
            Box::new(|i, p| {
                edit(i, p.cib, true, |b| {
                    let n = super::super::u32_at(b, 40 + 20);
                    put32(b, 40 + 20, n - 1);
                })
            }),
        ),
        (
            rules::FREE_COUNT,
            Box::new(move |i, p| {
                edit(i, p.spaceman, true, |b| {
                    let n = super::super::u64_at(b, main + 24);
                    put64(b, main + 24, n + 1);
                })
            }),
        ),
        (
            rules::INTERNAL_POOL,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put32(b, 148, 8))),
        ),
        (
            rules::INTERNAL_POOL,
            Box::new(|i, p| {
                edit(i, p.spaceman, true, |b| {
                    let n = super::super::u64_at(b, 152);
                    put64(b, 152, n + 3);
                })
            }),
        ),
        (
            rules::INTERNAL_POOL,
            // The free list's tail is in use.
            Box::new(|i, p| {
                edit(i, p.spaceman, true, |b| {
                    let off = super::super::u32_at(b, 332) as usize;
                    put16(b, off + 2 * 15, 3);
                })
            }),
        ),
        (
            rules::INTERNAL_POOL,
            // The internal pool's bitmap misses the chunk-info block.
            Box::new(|i, p| {
                let at = {
                    let (_, s, _) = spaceman(i);
                    p.cib - s.ip_base
                };
                let base = {
                    let (_, s, _) = spaceman(i);
                    s.ip_bm_base
                };
                edit(i, base, false, |b| flip(b, at));
            }),
        ),
        (
            rules::FREE_QUEUE,
            Box::new(|i, p| {
                edit(i, p.spaceman, true, |b| {
                    put16(b, 200 + 40 * SFQ_MAIN + 24, 7)
                })
            }),
        ),
        (
            rules::FREE_QUEUE,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put64(b, 200 + 40 * SFQ_IP, 1))),
        ),
        (
            rules::FREE_QUEUE,
            Box::new(|i, p| edit(i, p.spaceman, true, |b| put64(b, 200 + 40 * 2 + 8, 1))),
        ),
        (
            rules::FREE_QUEUE,
            // The tree without BTREE_ALLOW_GHOSTS.
            Box::new(|i, p| {
                edit(i, p.ip_fq, true, |b| {
                    let at = b.len() - 40;
                    put32(b, at, super::super::btree::BTREE_EPHEMERAL);
                })
            }),
        ),
        (
            rules::ALLOCATION_BITMAP,
            // Block zero marked free, its counts made to agree.
            Box::new(move |i, p| {
                edit(i, p.chunk0_bitmap, false, |b| flip(b, 0));
                edit(i, p.cib, true, |b| {
                    let n = super::super::u32_at(b, 40 + 20);
                    put32(b, 40 + 20, n + 1);
                });
                edit(i, p.spaceman, true, |b| {
                    let n = super::super::u64_at(b, main + 24);
                    put64(b, main + 24, n + 1);
                });
            }),
        ),
        (
            rules::ALLOCATION_BITMAP,
            // A free block marked in use, its counts made to agree.
            Box::new(move |i, p| {
                edit(i, p.chunk0_bitmap, false, |b| flip(b, 30_000));
                edit(i, p.cib, true, |b| {
                    let n = super::super::u32_at(b, 40 + 20);
                    put32(b, 40 + 20, n - 1);
                });
                edit(i, p.spaceman, true, |b| {
                    let n = super::super::u64_at(b, main + 24);
                    put64(b, main + 24, n - 1);
                });
            }),
        ),
        (
            rules::REAPER_STATE,
            Box::new(|i, p| edit(i, p.reaper, true, |b| put32(b, 64, 0))),
        ),
        (
            rules::REAPER_STATE,
            Box::new(|i, p| edit(i, p.reaper, true, |b| put32(b, 108, 100))),
        ),
        (
            rules::REAPER_STATE,
            Box::new(|i, p| edit(i, p.reaper, true, |b| put64(b, 88, 1500))),
        ),
        (
            rules::REAPER_STATE,
            Box::new(|i, p| edit(i, p.reaper, true, |b| b[500] = 1)),
        ),
    ];
    for (n, (rule, f)) in cases.iter().enumerate() {
        let mut img = good.clone();
        f(&mut img, &p);
        let r = check::check(&img);
        assert!(
            r.refuses(rule),
            "case {n}: {} is not refused:\n{r}",
            rule.name
        );
    }
}

#[test]
fn a_block_the_checker_cannot_place_is_judged_one_way() {
    // A volume with snapshots names blocks the checker does not walk: a
    // block marked in use with no user is a note, not a refusal.
    let good = write(&spec((1u64 << 30) / u64::from(BS), volumes(1))).unwrap();
    let p = places(&good);
    let c = Container::open(&good).unwrap();
    let v = super::super::volume::volumes(&c)
        .unwrap()
        .remove(0)
        .unwrap();
    let main = 48 + 48 * SD_MAIN;
    let mut img = good.clone();
    edit(&mut img, v.omap.addr, true, |b| put32(b, 36, 1));
    edit(&mut img, p.chunk0_bitmap, false, |b| flip(b, 30_000));
    edit(&mut img, p.cib, true, |b| {
        let n = super::super::u32_at(b, 40 + 20);
        put32(b, 40 + 20, n - 1);
    });
    edit(&mut img, p.spaceman, true, |b| {
        let n = super::super::u64_at(b, main + 24);
        put64(b, main + 24, n - 1);
    });
    let r = check::check(&img);
    assert!(!r.refuses(&rules::ALLOCATION_BITMAP), "{r}");
    assert!(r.notes.iter().any(|n| n.contains("not judged")), "{r}");
}

/// Card #3020: `fsck_apfs` counts the blocks of an empty volume as five,
/// its object map, the map's tree, the file-system tree, the
/// extent-reference tree and the snapshot metadata tree, and not the
/// volume superblock.
#[test]
fn the_count_of_a_volume_leaves_out_its_superblock() {
    let img = write(&spec((1u64 << 30) / u64::from(BS), volumes(1))).unwrap();
    let c = Container::open(&img).unwrap();
    let v = super::super::volume::volumes(&c)
        .unwrap()
        .remove(0)
        .unwrap();
    let sb = c.block(v.addr).unwrap();
    assert_eq!(super::super::u64_at(&sb, 88), 5, "apfs_fs_alloc_count");
    assert_eq!(
        super::super::u64_at(&sb, 224),
        6,
        "apfs_total_blocks_alloced"
    );
}
