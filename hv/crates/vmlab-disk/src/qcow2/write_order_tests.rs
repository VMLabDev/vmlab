//! The order in which metadata reaches the image file (card #1637): a
//! refcount is durable before an L2 table that maps its cluster is
//! written, and an L2 table before the L1 entry that points at it, on
//! every path that writes one, an evicted L2 table included.
//!
//! The image records each write and sync it makes to its file. The
//! checks below read that record with a qcow2 reader of their own, from
//! the bytes alone: they share no code with the image's metadata paths.

use super::testsupport::IoEvent;
use super::*;
use crate::{DiskImage, FlushStep};

const CLUSTER_BITS: u32 = 12;
const CLUSTER: u64 = 1 << CLUSTER_BITS;
/// Guest bytes one L2 table maps: 512 entries of 4 KiB clusters.
const L2_SPAN: u64 = (CLUSTER / 8) * CLUSTER;
const TABLES: u64 = 8;

#[test]
fn apply_publishes_a_complete_multi_cluster_l1() {
    check_apply_order(CLUSTER / 8 + 1, false);
}

#[test]
fn apply_keeps_the_old_l1_tail_until_the_header_switch() {
    check_apply_order(1, true);
}

fn check_apply_order(entries: u64, grow: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("apply.qcow2");
    let size = entries * L2_SPAN;
    let mut img = Qcow2Image::create(&path, size, CLUSTER_BITS, None).unwrap();
    img.write_at(0, &[1; 512]).unwrap();
    img.write_at(size - 512, &[2; 512]).unwrap();
    img.snapshot_create("saved", 0, 0).unwrap();
    let saved = std::fs::read(&path).unwrap();
    let expected = bytes_at(&saved, be64(&saved, 40), entries as usize * 8);
    if grow {
        img.resize_grow(size + L2_SPAN).unwrap();
    }
    img.write_at(0, &[3; 512]).unwrap();
    let last = img.size - 512;
    img.write_at(last, &[4; 512]).unwrap();
    img.flush().unwrap();
    let mut current = std::fs::read(&path).unwrap();
    let old = be64(&current, 40);
    let old_len = be32(&current, 36) as usize * 8;
    let original = bytes_at(&current, old, old_len);
    let mut durable = current.clone();
    img.journal = Some(Vec::new());
    img.snapshot_apply("saved").unwrap();
    for event in img.journal.take().unwrap() {
        match event {
            IoEvent::Sync => durable.clone_from(&current),
            IoEvent::Write(off, bytes) => {
                apply(&mut current, off, &bytes);
                if be64(&durable, 40) == old {
                    assert_eq!(bytes_at(&current, old, old_len), original);
                    assert_eq!(refcount(&current, old / CLUSTER), 1);
                    check_clean(&current).unwrap();
                }
                let active = be64(&current, 40);
                if active != old {
                    assert_eq!(be64(&current, 24), size);
                    assert_eq!(u64::from(be32(&current, 36)), entries);
                    assert_eq!(bytes_at(&durable, active, expected.len()), expected);
                    for i in 0..entries.div_ceil(CLUSTER / 8) {
                        assert_eq!(refcount(&durable, active / CLUSTER + i), 1);
                    }
                }
            }
        }
    }
    assert_ne!(be64(&durable, 40), old);
    for i in 0..old_len.div_ceil(CLUSTER as usize) {
        assert_eq!(refcount(&durable, old / CLUSTER + i as u64), 0);
    }
}

fn be32(img: &[u8], off: u64) -> u32 {
    u32::from_be_bytes(bytes_at(img, off, 4).try_into().unwrap())
}

fn be64(img: &[u8], off: u64) -> u64 {
    u64::from_be_bytes(bytes_at(img, off, 8).try_into().unwrap())
}

/// Bytes of the file, zeros past its end.
fn bytes_at(img: &[u8], off: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    let start = (off as usize).min(img.len());
    let end = (off as usize + len).min(img.len());
    out[..end - start].copy_from_slice(&img[start..end]);
    out
}

fn apply(img: &mut Vec<u8>, off: u64, bytes: &[u8]) {
    let end = off as usize + bytes.len();
    if img.len() < end {
        img.resize(end, 0);
    }
    img[off as usize..end].copy_from_slice(bytes);
}

/// The refcount of a host cluster as the file records it.
fn refcount(img: &[u8], cluster: u64) -> u64 {
    assert_eq!(be32(img, 20), CLUSTER_BITS);
    assert_eq!(be32(img, 96), 4, "the reader knows 16-bit refcounts only");
    let table = be64(img, 48);
    let table_clusters = be32(img, 56) as u64;
    let per_block = CLUSTER * 8 / 16;
    let index = cluster / per_block;
    if index * 8 >= table_clusters * CLUSTER {
        return 0;
    }
    let block = be64(img, table + index * 8) & OFFSET_MASK;
    if block == 0 {
        return 0;
    }
    let at = block + (cluster % per_block) * 2;
    u16::from_be_bytes(bytes_at(img, at, 2).try_into().unwrap()) as u64
}

/// The host clusters an L2 table maps (plain clusters: the scenario
/// makes no compressed one).
fn mapped(table: &[u8]) -> Vec<u64> {
    table
        .as_chunks::<8>()
        .0
        .iter()
        .map(|e| u64::from_be_bytes(*e))
        .filter(|e| e & COMPRESSED_BIT == 0 && e & OFFSET_MASK != 0)
        .map(|e| (e & OFFSET_MASK) / CLUSTER)
        .collect()
}

/// The L2 tables the active L1 points at.
fn l2_tables(img: &[u8]) -> Vec<u64> {
    let l1 = be64(img, 40);
    (0..be32(img, 36) as u64)
        .map(|i| be64(img, l1 + i * 8) & OFFSET_MASK)
        .filter(|host| *host != 0)
        .collect()
}

/// The image is clean if no cluster that the L1 or an L2 table refers
/// to has a refcount of 0.
fn check_clean(img: &[u8]) -> std::result::Result<(), String> {
    for l2 in l2_tables(img) {
        if refcount(img, l2 / CLUSTER) == 0 {
            return Err(format!("L2 table {l2:#x} has a refcount of 0"));
        }
        for cluster in mapped(&bytes_at(img, l2, CLUSTER as usize)) {
            if refcount(img, cluster) == 0 {
                return Err(format!(
                    "cluster {:#x} that L2 table {l2:#x} maps has a refcount of 0",
                    cluster * CLUSTER
                ));
            }
        }
    }
    Ok(())
}

/// Read the record against the durable state, the file as of the last
/// sync: a write of an L2 table in `l2_hosts` may map only clusters
/// whose refcount is durable, and a write of the L1 may point only at
/// L2 tables whose refcount and whose every mapping are durable. The
/// count of mappings it checked.
fn check_order(
    initial: &[u8],
    journal: &[IoEvent],
    l2_hosts: &[u64],
) -> std::result::Result<usize, String> {
    let mut durable = initial.to_vec();
    let mut current = initial.to_vec();
    let mut checked = 0;
    for (n, event) in journal.iter().enumerate() {
        let (off, bytes) = match event {
            IoEvent::Sync => {
                durable = current.clone();
                continue;
            }
            IoEvent::Write(off, bytes) => (*off, bytes),
        };
        if bytes.len() as u64 == CLUSTER && l2_hosts.contains(&off) {
            for cluster in mapped(bytes) {
                checked += 1;
                if refcount(&durable, cluster) == 0 {
                    return Err(format!(
                        "event {n}: L2 table {off:#x} maps cluster {:#x} before its refcount is durable",
                        cluster * CLUSTER
                    ));
                }
            }
        }
        if off == be64(&current, 40) {
            for l2 in mapped(bytes) {
                checked += 1;
                if refcount(&durable, l2) == 0 {
                    return Err(format!(
                        "event {n}: the L1 points at L2 table {:#x} before its refcount is durable",
                        l2 * CLUSTER
                    ));
                }
                let table = bytes_at(&durable, l2 * CLUSTER, CLUSTER as usize);
                for cluster in mapped(&table) {
                    if refcount(&durable, cluster) == 0 {
                        return Err(format!(
                            "event {n}: the L1 points at L2 table {:#x}, whose durable copy maps cluster {:#x} with no durable refcount",
                            l2 * CLUSTER,
                            cluster * CLUSTER
                        ));
                    }
                }
            }
        }
        apply(&mut current, off, bytes);
    }
    Ok(checked)
}

fn pattern(table: u64, round: u64) -> Vec<u8> {
    vec![(table * 16 + round + 1) as u8; CLUSTER as usize]
}

/// Writes that map new clusters in eight L2 tables through a cache of
/// one table, so each write evicts the table the last one made dirty,
/// with reads, a flush and a flush in steps (a read between its steps
/// evicts too). The image, the bytes it started from and the record.
fn recorded_run() -> (tempfile::TempDir, Qcow2Image, Vec<u8>, Vec<IoEvent>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("order.qcow2");
    let mut img = Qcow2Image::create(&path, TABLES * L2_SPAN, CLUSTER_BITS, None).unwrap();
    img.flush().unwrap();
    // Every table is clean after the flush, so new caches lose nothing.
    img.l2_cache = TableCache::new(1);
    img.refblock_cache = TableCache::new(1);
    let initial = std::fs::read(&path).unwrap();
    img.journal = Some(Vec::new());
    let mut back = vec![0; 512];
    for round in 0..3 {
        for table in 0..TABLES {
            let at = table * L2_SPAN + round * 3 * CLUSTER;
            img.write_at(at, &pattern(table, round)).unwrap();
            img.read_at(((table + 3) % TABLES) * L2_SPAN, &mut back)
                .unwrap();
        }
        match round {
            0 => img.flush().unwrap(),
            1 => {
                let mut step = img.flush_start().unwrap();
                while let FlushStep::Sync(job) = step {
                    for table in 0..TABLES {
                        img.read_at(table * L2_SPAN, &mut back).unwrap();
                    }
                    job.run().unwrap();
                    step = img.flush_continue().unwrap();
                }
            }
            _ => {}
        }
    }
    img.flush().unwrap();
    let journal = img.journal.take().unwrap();
    (dir, img, initial, journal)
}

/// Card #1637: an evicted dirty L2 table reaches the file only after the
/// refcounts of the clusters it maps are synced, and an L2 table before
/// the L1 entry that points at it, on every path of the run.
#[test]
fn no_l2_table_reaches_the_file_before_the_refcounts_it_uses() {
    let (dir, img, initial, journal) = recorded_run();
    let last = std::fs::read(&img.path).unwrap();
    let l2_hosts = l2_tables(&last);
    assert_eq!(l2_hosts.len() as u64, TABLES);
    let checked = check_order(&initial, &journal, &l2_hosts).unwrap();
    // Every table's three mappings were written at least once, and the
    // L1's eight entries: the check is not vacuous.
    assert!(checked >= (TABLES * 3 + TABLES) as usize, "{checked}");
    check_clean(&last).unwrap();
    drop(img);
    let mut check = Qcow2Image::open(&dir.path().join("order.qcow2"), true).unwrap();
    for round in 0..3 {
        for table in 0..TABLES {
            let mut got = vec![0; CLUSTER as usize];
            check
                .read_at(table * L2_SPAN + round * 3 * CLUSTER, &mut got)
                .unwrap();
            assert_eq!(got, pattern(table, round), "table {table} round {round}");
        }
    }
}

/// The check fails on a record where an L2 table that maps new clusters
/// reaches the file before any sync of their refcounts.
#[test]
fn the_order_check_catches_an_l2_table_ahead_of_its_refcounts() {
    let (_dir, img, initial, _) = recorded_run();
    let last = std::fs::read(&img.path).unwrap();
    let l2 = l2_tables(&last)[0];
    let table = bytes_at(&last, l2, CLUSTER as usize);
    let early = vec![IoEvent::Write(l2, table)];
    let error = check_order(&initial, &early, &[l2]).unwrap_err();
    assert!(error.contains("before its refcount is durable"), "{error}");
}

/// A crash at each write point: the file holds the record up to that
/// write and nothing after it, and no cluster that a table refers to has
/// a refcount of 0. The reader above reads the bytes as they are: no
/// recovery runs, as none runs before `qemu-img check`.
#[test]
fn a_crash_at_each_write_leaves_no_mapped_cluster_without_a_refcount() {
    let (_dir, _img, initial, journal) = recorded_run();
    let mut file = initial.clone();
    check_clean(&file).unwrap();
    let mut writes = 0;
    for event in &journal {
        if let IoEvent::Write(off, bytes) = event {
            apply(&mut file, *off, bytes);
            writes += 1;
            if let Err(error) = check_clean(&file) {
                panic!("a crash after write {writes}: {error}");
            }
        }
    }
    assert!(writes > TABLES as usize * 3, "{writes}");
}
