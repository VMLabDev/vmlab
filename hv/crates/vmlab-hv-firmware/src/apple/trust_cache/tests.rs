//! The trust cache region on made-up modules: what the writer writes, the
//! kernel's reading accepts, and each of the kernel's checks refuses its
//! fault. No Apple file and no byte of one.

use super::*;
use crate::apple::testing::trust_cache_module;

#[test]
fn one_module_follows_a_table_of_one_offset() {
    let module = trust_cache_module(2, 3);
    assert_eq!(module.len(), MODULE_HEADER + 3 * 24);
    let bytes = region(&[&module]).unwrap();
    assert_eq!(&bytes[..4], 1u32.to_le_bytes());
    assert_eq!(&bytes[4..8], 8u32.to_le_bytes());
    assert_eq!(&bytes[8..], module.as_slice());
    let found = modules(&bytes, bytes.len()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0], 8..bytes.len());
    // The loader of the module gets the bytes to the end of the region and
    // finds the module whole in them.
    assert_eq!(module_len(&bytes[found[0].clone()]).unwrap(), module.len());
}

#[test]
fn each_module_is_aligned_and_inside_the_region() {
    let sets: [&[(u32, u32)]; 3] = [
        &[(1, 1), (2, 5)],
        &[(0, 7), (1, 3), (2, 0)],
        &[(2, 1), (2, 1), (2, 1), (1, 9)],
    ];
    for set in sets {
        let made: Vec<Vec<u8>> = set
            .iter()
            .map(|(version, entries)| trust_cache_module(*version, *entries))
            .collect();
        let refs: Vec<&[u8]> = made.iter().map(Vec::as_slice).collect();
        let bytes = region(&refs).unwrap();
        let found = modules(&bytes, bytes.len()).unwrap();
        assert_eq!(found.len(), made.len());
        let mut last = table_len(made.len());
        for (range, module) in found.iter().zip(&made) {
            assert_eq!(range.start % ALIGN, 0);
            // No module starts inside the table or inside the one before.
            assert!(range.start >= last);
            assert_eq!(range.end, bytes.len());
            let len = module_len(&bytes[range.clone()]).unwrap();
            assert_eq!(&bytes[range.start..range.start + len], module.as_slice());
            last = range.start + len;
        }
        assert_eq!(last, bytes.len());
    }
}

#[test]
fn no_module_is_an_empty_region_with_a_count_of_zero() {
    assert_eq!(region(&[]).unwrap(), Vec::<u8>::new());
    // The kernel reads the count at the address of a region of length 0.
    assert!(modules(&[0; 16], 0).unwrap().is_empty());
    assert!(modules(&[], 0).unwrap().is_empty());
    let error = modules(&[2, 0, 0, 0], 0).unwrap_err();
    assert!(error.contains("zero length but trust caches are available"));
    assert!(region(&[b"module", b""]).unwrap_err().contains("module 1"));
}

#[test]
fn a_bare_module_in_the_region_is_refused_as_the_kernel_refuses_it() {
    // The fault of the stage before this card (MC6c F5): the module with
    // no table. Its version is read as the count, and a word of its
    // identifier as an offset.
    let mut module = trust_cache_module(2, 4);
    module[4..20].fill(0xee);
    let error = modules(&module, module.len()).unwrap_err();
    assert!(
        error.starts_with("trust cache module begins after segment ends: 0 "),
        "{error}"
    );
}

#[test]
fn each_check_of_the_kernel_refuses_its_fault() {
    let module = trust_cache_module(1, 2);
    let good = region(&[&module, &module]).unwrap();
    let with = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = good.clone();
        change(&mut bytes);
        bytes
    };
    // A count of 0 in a region that is not empty.
    let bytes = with(&|b| b[..4].fill(0));
    assert!(
        modules(&bytes, bytes.len())
            .unwrap_err()
            .contains("no trust caches available")
    );
    // A table that does not fit in the length.
    let bytes = with(&|b| b[..4].copy_from_slice(&0x1000u32.to_le_bytes()));
    assert!(
        modules(&bytes, bytes.len())
            .unwrap_err()
            .contains("smaller than required")
    );
    assert!(
        modules(&good, 8)
            .unwrap_err()
            .contains("smaller than required")
    );
    // An offset at the end of the region, and one past it.
    for offset in [good.len() as u32, u32::MAX] {
        let bytes = with(&|b| b[8..12].copy_from_slice(&offset.to_le_bytes()));
        let error = modules(&bytes, bytes.len()).unwrap_err();
        assert!(
            error.starts_with("trust cache module begins after segment ends: 1 "),
            "{error}"
        );
    }
    // The last byte of the region is still inside it.
    let bytes = with(&|b| b[8..12].copy_from_slice(&(good.len() as u32 - 1).to_le_bytes()));
    assert_eq!(modules(&bytes, bytes.len()).unwrap()[1].len(), 1);
    // Fewer bytes than the length names.
    assert!(modules(&good, good.len() + 1).is_err());
}

#[test]
fn the_size_of_a_module_is_its_header_and_its_entries() {
    for (version, entry) in [(0u32, 20usize), (1, 22), (2, 24)] {
        let module = trust_cache_module(version, 5);
        assert_eq!(module.len(), MODULE_HEADER + 5 * entry);
        assert_eq!(module_len(&module).unwrap(), module.len());
        assert!(module_len(&module[..module.len() - 1]).is_err());
    }
    assert!(module_len(&[0; MODULE_HEADER - 1]).is_err());
    let mut unknown = trust_cache_module(2, 0);
    unknown[..4].copy_from_slice(&3u32.to_le_bytes());
    assert!(module_len(&unknown).unwrap_err().contains("version 3"));
}
