//! The trust cache region as the kernel reads it (phase macos-m1, M7, B1,
//! card MC6d): the table that iBoot puts in front of the trust cache
//! modules, written by the boot stage in iBoot's place.
//!
//! **The region.** `/chosen/memory-map` `TrustCache` names it by a
//! physical address and a length, two 64-bit words. Little-endian, packed:
//!
//! | Offset | Size | Field |
//! |---|---|---|
//! | 0 | 4 | the count of modules |
//! | 4 | 4 for each module | the offset of the module, from the start of the region |
//! | each offset | | the module |
//!
//! **What the kernel checks** (`load_static_trust_cache`), in its order:
//!
//! 1. A region of the length 0 must have a count of 0 at its address, and
//!    then no module is loaded. A region of another length must have a
//!    count that is not 0.
//! 2. The table, 4 bytes and 4 for each module, must fit in the length.
//! 3. For each module: the address of the region plus the offset must not
//!    overflow and must be below the end of the region. The kernel does
//!    not compare an offset with the table's end or with another offset,
//!    and the region holds no length of a module: the loader of a module
//!    gets the bytes from the offset to the end of the region and finds
//!    the module's size in the module.
//! 4. Module 0 is the static trust cache, and a failure to load it stops
//!    the kernel. A later module is an engineering trust cache, which a
//!    kernel that does not allow them skips (a second static one where the
//!    kernel is built for it).
//!
//! The source names no alignment. [`region`] puts each module on a
//! multiple of [`ALIGN`] bytes, which is ours: the header of a module is
//! packed and its reader needs none.
//!
//! **A module** by its published header: a version of 4 bytes, an
//! identifier of 16 bytes, a count of entries of 4 bytes, then the
//! entries, each a truncated code directory hash of 20 bytes with 0, 2 or
//! 4 bytes after it in the versions 0, 1 and 2. [`module_len`] is that
//! size. The driver that loads a module is not published (MU13), so the
//! stage does not judge a module: it places the bytes of the user's file.
//!
//! Sources: T3, the XNU source of macOS 13.5 (`xnu-8796.141.3`), read for
//! facts only: `bsd/kern/kern_trustcache.c` (`load_static_trust_cache`),
//! `osfmk/kern/trustcache.h` (the table), `pexpert/pexpert/device_tree.h`
//! (the memory map entry) and `EXTERNAL_HEADERS/TrustCache/RawTypes.h`
//! (the header of a module). T1, the Asahi documentation ("Apple Silicon
//! Boot Flow"), names the region and its memory map entry and says nothing
//! of the table. Nothing copied. No Apple file was read.

use std::ops::Range;

/// The alignment of a module in the region. Ours.
pub const ALIGN: usize = 8;
/// The size of a module's header: version, identifier, count of entries.
pub const MODULE_HEADER: usize = 24;

/// The size of the table of `count` modules: the count and the offsets.
pub const fn table_len(count: usize) -> usize {
    4 + 4 * count
}

/// The region that holds `modules` in their order, the static trust cache
/// first: the table, then each module at the offset the table names. With
/// no module the region is empty: the kernel then wants a count of 0 at
/// the region's address, which the caller keeps there.
pub fn region(modules: &[&[u8]]) -> Result<Vec<u8>, String> {
    if modules.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(index) = modules.iter().position(|module| module.is_empty()) {
        return Err(format!("the trust cache module {index} is empty"));
    }
    let too_large = || "the trust cache region is larger than 4 GiB".to_string();
    let count = u32::try_from(modules.len()).map_err(|_| too_large())?;
    let mut offsets = Vec::with_capacity(modules.len());
    let mut end = table_len(modules.len());
    for module in modules {
        let at = end.next_multiple_of(ALIGN);
        offsets.push(u32::try_from(at).map_err(|_| too_large())?);
        end = at.checked_add(module.len()).ok_or_else(too_large)?;
    }
    u32::try_from(end).map_err(|_| too_large())?;
    let mut bytes = Vec::with_capacity(end);
    bytes.extend(count.to_le_bytes());
    for offset in &offsets {
        bytes.extend(offset.to_le_bytes());
    }
    for (module, offset) in modules.iter().zip(&offsets) {
        bytes.resize(*offset as usize, 0);
        bytes.extend_from_slice(module);
    }
    Ok(bytes)
}

/// Read `region` as the kernel does, with the kernel's checks in the
/// kernel's order (the module's documentation): the bytes that the loader
/// of each module is given, from the module's offset to the end of the
/// region. `region` is the bytes at the region's address, at least as
/// long as `length`, the length that the memory map names.
pub fn modules(region: &[u8], length: usize) -> Result<Vec<Range<usize>>, String> {
    if region.len() < length {
        return Err(format!(
            "the region holds {:#x} bytes, fewer than its length {length:#x}",
            region.len()
        ));
    }
    let word = |at: usize| -> Option<u32> {
        let bytes = region.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().expect("four bytes")))
    };
    let count = word(0);
    if length == 0 {
        return match count {
            Some(count) if count != 0 => Err(format!(
                "trust cache segment is zero length but trust caches are available: {count}"
            )),
            _ => Ok(Vec::new()),
        };
    }
    let count = count.ok_or("the region is shorter than its count of modules")? as usize;
    if count == 0 {
        return Err(format!(
            "trust cache segment isn't zero but no trust caches available: {length}"
        ));
    }
    let table = table_len(count);
    if length < table {
        return Err(format!(
            "trust cache segment length smaller than required: {length} | {table}"
        ));
    }
    (0..count)
        .map(|index| {
            let offset = word(4 + 4 * index).expect("the table is inside the region") as usize;
            if offset >= length {
                return Err(format!(
                    "trust cache module begins after segment ends: {index} | {offset:#x} | {length:#x}"
                ));
            }
            Ok(offset..length)
        })
        .collect()
}

/// The size of the module at the start of `bytes`, by its published
/// header: the header and its entries. An error names a version that the
/// header does not know or a module that `bytes` does not hold whole.
pub fn module_len(bytes: &[u8]) -> Result<usize, String> {
    let header = bytes
        .get(..MODULE_HEADER)
        .ok_or("the trust cache module is shorter than its header")?;
    let version = u32::from_le_bytes(header[..4].try_into().expect("four bytes"));
    let entry = match version {
        0 => 20,
        1 => 22,
        2 => 24,
        _ => return Err(format!("the trust cache module has the version {version}")),
    };
    let entries = u32::from_le_bytes(header[20..].try_into().expect("four bytes")) as usize;
    let len = entries
        .checked_mul(entry)
        .and_then(|size| size.checked_add(MODULE_HEADER))
        .ok_or("the trust cache module's count of entries overflows")?;
    if bytes.len() < len {
        return Err(format!(
            "the trust cache module names {entries} entries, {len:#x} bytes, and {:#x} are there",
            bytes.len()
        ));
    }
    Ok(len)
}

#[cfg(test)]
mod tests;
