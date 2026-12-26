//! The archive reader over made-up archives with a made-up key (rule C2),
//! and the fuzz body for a fixed number of iterations.

use super::fuzzing::{self, SEED_KEY, file};
use super::testing::{Parts, Plan, seal};
use super::*;

fn refusal(bytes: &[u8], key: &[u8; KEY]) -> String {
    let a = match Aea::open(&bytes, key) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let mut all = vec![0; a.size() as usize];
    a.read_at(0, &mut all).unwrap_err()
}

#[test]
fn every_compression_and_checksum_reads_back() {
    let file = file();
    for compression in Compression::ALL {
        for checksum in Checksum::ALL {
            let plan = Plan {
                compression,
                checksum,
                ..Plan::default()
            };
            let bytes = seal(&file, &SEED_KEY, &plan);
            assert!(is_aea(&bytes).unwrap());
            let a = Aea::open(&bytes, &SEED_KEY).unwrap();
            assert_eq!((a.size(), a.segments.len()), (9500, 10));
            assert_eq!(a.clusters.len(), 3);
            // Some segments are compressed and some are stored.
            let small = a.segments.iter().filter(|s| s.stored < s.size).count();
            if compression == Compression::None {
                assert_eq!(small, 0);
            } else {
                assert!(small > 0 && small < 10, "{compression:?} {small}");
            }
            // Reads that start and end inside segments and cross clusters.
            for at in (0..file.len()).step_by(733) {
                for len in [1, 999, 1000, 4100] {
                    let len = len.min(file.len() - at);
                    let mut buf = vec![0xaa; len];
                    a.read_at(at as u64, &mut buf).unwrap();
                    assert_eq!(buf, file[at..at + len], "{plan:?} {at} {len}");
                }
            }
            assert!(a.read_at(9499, &mut [0; 2]).is_err());
        }
    }
}

#[test]
fn sizes_at_the_edges_of_segments_and_clusters_read_back() {
    for size in [0, 1, 999, 1000, 1001, 4000, 4001, 8000] {
        for padding in [0, 1, 3000] {
            let file = &file()[..size];
            let plan = Plan {
                padding,
                ..Plan::default()
            };
            let bytes = seal(file, &SEED_KEY, &plan);
            let a = Aea::open(&bytes, &SEED_KEY).unwrap();
            let mut all = vec![0; size];
            a.read_at(0, &mut all).unwrap();
            assert_eq!(all, file, "{size} {padding}");
        }
    }
}

#[test]
fn the_fields_are_read_without_the_key() {
    let plan = Plan {
        fields: vec![("a.b".into(), b"x\0y".to_vec()), ("c".into(), vec![])],
        ..Plan::default()
    };
    let bytes = seal(&file(), &SEED_KEY, &plan);
    assert_eq!(fields(&bytes).unwrap(), plan.fields);
    for bad in [0u32, 3, 5000] {
        let mut bytes = bytes.clone();
        bytes[START..START + 4].copy_from_slice(&bad.to_le_bytes());
        let err = fields(&bytes).unwrap_err();
        assert!(err.contains("field 0"), "{err}");
    }
}

#[test]
fn a_wrong_key_is_refused_by_name() {
    let bytes = seal(&file(), &SEED_KEY, &Plan::default());
    let mut key = SEED_KEY;
    key[31] ^= 1;
    let err = refusal(&bytes, &key);
    assert!(err.contains("the key does not open the archive"), "{err}");
}

/// Every byte of an archive is authenticated: a change of any one of them
/// is refused, by the name of the part it is in.
#[test]
fn a_changed_byte_is_refused_by_the_part_it_is_in() {
    let bytes = seal(&file(), &SEED_KEY, &Plan::default());
    let mut seen = std::collections::BTreeMap::new();
    for at in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[at] ^= 1;
        let err = refusal(&changed, &SEED_KEY);
        let part = [
            "no Apple Encrypted Archive",
            "of the profile",
            "bytes of authenticated data",
            "its prologue",
            "the header of cluster",
            "segment",
            "the padding",
        ]
        .into_iter()
        .find(|p| err.contains(p))
        .unwrap_or_else(|| panic!("byte {at}: {err}"));
        *seen.entry(part).or_insert(0) += 1;
    }
    assert_eq!(seen["the padding"], 100);
    assert_eq!(seen["no Apple Encrypted Archive"], 4);
    // Three headers: four entries of 40 bytes, four MACs and the next one.
    assert_eq!(seen["the header of cluster"], 3 * (4 * 40 + 5 * 32));
    assert!(seen["segment"] > 3000, "{seen:?}");
    let mut changed = bytes.clone();
    let last = bytes.len() - 101;
    changed[last] ^= 1;
    let err = refusal(&changed, &SEED_KEY);
    assert!(
        err.starts_with("segment 1 of cluster 2: it was changed"),
        "{err}"
    );
}

#[test]
fn a_cut_file_is_refused_by_name() {
    let bytes = seal(&file(), &SEED_KEY, &Plan::default());
    for len in [0, 4, 11, 12, 100, bytes.len() / 2, bytes.len() - 1] {
        let err = refusal(&bytes[..len], &SEED_KEY);
        assert!(err.contains("the archive is cut"), "{len}: {err}");
    }
    let mut longer = bytes;
    longer.push(0);
    let err = refusal(&longer, &SEED_KEY);
    assert!(err.contains("and the archive in it"), "{err}");
}

/// What an authentic root header or table may still say that is not read.
#[test]
fn an_authentic_header_that_is_not_read_is_refused_by_name() {
    let parts = Parts::cut(&file(), &Plan::default());
    let root = |at: usize, bytes: &[u8]| {
        let mut p = parts.clone();
        p.root[at..at + bytes.len()].copy_from_slice(bytes);
        refusal(&p.seal(&SEED_KEY), &SEED_KEY)
    };
    for (err, want) in [
        (root(24, b"4"), "LZ4"),
        (root(24, b"x"), "LZMA"),
        (root(24, b"?"), "an unknown method"),
        (root(25, &[3]), "unknown kind 3"),
        (root(16, &0u32.to_le_bytes()), "a segment has 0 bytes"),
        (root(16, &u32::MAX.to_le_bytes()), "a segment has"),
        (root(20, &0u32.to_le_bytes()), "a cluster has 0 segments"),
        (root(20, &u32::MAX.to_le_bytes()), "a cluster has"),
        (root(0, &u64::MAX.to_le_bytes()), "segments, more than"),
        (root(0, &9501u64.to_le_bytes()), "are left for it"),
        (root(0, &12_001u64.to_le_bytes()), "are left for it"),
    ] {
        assert!(err.contains(want), "{want}: {err}");
    }
    let table = |at: usize, value: u32| {
        let mut p = parts.clone();
        p.clusters[0].table[at..at + 4].copy_from_slice(&value.to_le_bytes());
        refusal(&p.seal(&SEED_KEY), &SEED_KEY)
    };
    assert!(table(0, 999).contains("are left for it"));
    assert!(table(4, 1001).contains("in the archive"));
    assert!(table(4, 0).contains("in the archive"));
    assert!(table(8, 0).contains("its checksum differs"));
    let mut short = parts.clone();
    short.clusters.pop();
    let size = short.seal(&SEED_KEY).len() as u64;
    short.root[8..16].copy_from_slice(&size.to_le_bytes());
    let err = refusal(&short.seal(&SEED_KEY), &SEED_KEY);
    assert!(err.contains("the header of cluster 2"), "{err}");
}

#[test]
fn the_fuzz_body_holds_over_seeded_inputs() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for round in 0..3000u64 {
        let mut input = vec![round as u8];
        for _ in 0..next() % 4 {
            // Half of the patches go to the root header and the first table.
            let at = next() as u16 % if next() % 2 == 0 { 300 } else { 6000 };
            let n = (next() % 9) as u8;
            input.extend(at.to_be_bytes());
            input.push(n);
            input.extend((0..n).map(|_| next() as u8));
        }
        fuzzing::one(&input);
    }
}
