//! The files of the macOS boot set as the boot stage reads them (phase
//! macos-m1, L2a to L2c, card MC3): the kernel file, which is unwrapped
//! (L2a), unpacked (L2b) and read as a kernel collection (L2c), the static
//! trust cache, which is unwrapped, and the SEP firmware, which is loaded
//! as the file holds it.
//!
//! The SEP firmware is encrypted with a key of the chip (M10) and its
//! container is for the SEP to read, so the stage neither unwraps it nor
//! reads its payload: it puts the file in the region that the memory map
//! names `SEPFW`, as iBoot puts its own there (M8). The file of a
//! restore image is an Image4 payload, and the stage puts it there as a
//! whole Image4 with no manifest ([`sep_firmware`]): the form of the file
//! on the `iSCPreboot` volume, which the guest loads into the same region
//! (card MC12g, stops S17 and S18, measured by boots). The
//! trust cache's payload is one module, taken as the container holds it;
//! the stage puts the table that the kernel reads in front of it
//! (`trust_cache`, card MC6d).
//!
//! The RAM disk of a RAM disk root (B6a, card MC6u) is the disk image of
//! the restore image's installer system: unwrapped, and loaded as the
//! container holds it. The published kernel makes a memory device from the
//! region in units of 4096 bytes (T3, `IOFindBSDRoot`), so [`ramdisk`]
//! refuses an image that is no multiple of that: the kernel would cut its
//! end. Its trust cache is read by [`trust_cache`], as the one of the
//! system volume is.
//!
//! The device tree is the user's tree file of the J274 (phase macos-m1,
//! V1, card MC4): an Image4 payload of the type `dtre` (*from memory*,
//! MU4), or the tree itself, read by [`adt::decode_foreign`] with the
//! template flag of each property kept apart.
//!
//! Each reader is a pure function of the bytes of its file (ADR-0003), and
//! `fuzzing::one` runs each on hostile input.

use super::{adt, im4p, macho};

/// The most bytes that a trust cache's payload may hold.
pub const MAX_TRUST_CACHE: usize = 64 << 20;
/// The most bytes that a RAM disk may hold, unwrapped.
pub const MAX_RAMDISK: usize = 1 << 30;
/// The unit in which the kernel counts a RAM disk (T3: the base and the
/// size of the memory device are shifted right by 12).
pub const RAMDISK_UNIT: usize = 1 << 12;
/// The most bytes that a SEP firmware file may hold.
pub const MAX_SEP_FIRMWARE: usize = 64 << 20;
/// The most bytes that the user's tree may hold, unwrapped: the room of the
/// m1n1 path's tree.
pub const MAX_DEVICE_TREE: usize = 4 << 20;

/// A kernel collection, read from the kernel file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelCollection {
    pub image: macho::Image,
    /// The type of the container (`krnl` for a kernel file of a restore
    /// image), or `None` for a Mach-O that an open tool unwrapped.
    pub kind: Option<String>,
    /// The payload was an LZFSE stream.
    pub unpacked: bool,
    /// The size of the Mach-O.
    pub size: usize,
}

/// Read the kernel file `file`: a kernel collection in an `IM4P`, packed
/// or not, or the Mach-O itself.
pub fn kernel_collection(file: &[u8]) -> Result<KernelCollection, String> {
    kernel_collection_within(file, im4p::MAX_UNPACKED)
}

/// [`kernel_collection`], with a payload that unpacks to at most `limit`
/// bytes.
pub fn kernel_collection_within(file: &[u8], limit: usize) -> Result<KernelCollection, String> {
    let unwrapped = im4p::unwrap(file, limit)?;
    let image = macho::parse(&unwrapped.bytes)?;
    if image.filetype != macho::MH_FILESET {
        return Err(format!(
            "the Mach-O has the file type {:#x}, not a kernel collection (MH_FILESET, {:#x})",
            image.filetype,
            macho::MH_FILESET
        ));
    }
    Ok(KernelCollection {
        image,
        kind: unwrapped.kind,
        unpacked: unwrapped.unpacked,
        size: unwrapped.bytes.len(),
    })
}

/// The file type of a monitor's Mach-O (`MH_EXECUTE`).
const MH_EXECUTE: u32 = 2;

/// One of the two monitors of a later kernel (card #3258), from its file:
/// an executable Mach-O in an `IM4P`, packed or not, or the Mach-O itself.
pub fn monitor(file: &[u8]) -> Result<macho::Image, String> {
    let image = macho::parse(&im4p::unwrap(file, im4p::MAX_UNPACKED)?.bytes)?;
    if image.filetype != MH_EXECUTE {
        return Err(format!(
            "the Mach-O has the file type {:#x}, not an executable ({MH_EXECUTE:#x})",
            image.filetype
        ));
    }
    Ok(image)
}

/// The static trust cache module, from the trust cache file: module 0 of
/// the trust cache region.
pub fn trust_cache(file: &[u8]) -> Result<Vec<u8>, String> {
    let unwrapped = im4p::unwrap(file, MAX_TRUST_CACHE)?;
    if unwrapped.bytes.len() > MAX_TRUST_CACHE {
        return Err(format!(
            "the trust cache holds {:#x} bytes, more than {MAX_TRUST_CACHE:#x}",
            unwrapped.bytes.len()
        ));
    }
    Ok(unwrapped.bytes)
}

/// The bytes of the `RAMDisk` region, from the RAM disk file: the payload
/// of an `IM4P`, packed or not.
pub fn ramdisk(file: &[u8]) -> Result<Vec<u8>, String> {
    ramdisk_within(file, MAX_RAMDISK)
}

/// [`ramdisk`], with a payload of at most `limit` bytes.
pub fn ramdisk_within(file: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let bytes = im4p::unwrap(file, limit)?.bytes;
    if bytes.len() > limit {
        return Err(format!(
            "the RAM disk holds {:#x} bytes, more than {limit:#x}",
            bytes.len()
        ));
    }
    if bytes.is_empty() || !bytes.len().is_multiple_of(RAMDISK_UNIT) {
        return Err(format!(
            "the RAM disk holds {:#x} bytes, not a multiple of {RAMDISK_UNIT:#x} above 0: the \
             kernel counts it in units of that size",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// The SEP firmware as the machine holds it, from the file of the boot
/// set: the bytes of the `SEPFW` region, and the bytes of the file
/// `SFR/current/sep-firmware.img4` on the `iSCPreboot` volume of a
/// composed disk (`apfs::write::disk`). Both are the same, since the
/// guest loads the file into the region and panics when the file is the
/// larger one (card MC12g, stop S18, a boot).
///
/// An Image4 payload (`IM4P`), the form of a restore image's member,
/// becomes a whole Image4 around it with no manifest ([`im4p::img4`]):
/// the guest's loader refuses the payload by itself and takes that
/// (stop S17, boots). No manifest for this machine exists, and the stage
/// makes none: who reads one is the SEP, and no SEP firmware runs (KX2).
/// Any other file, a whole Image4 among them, is taken as it is.
pub fn sep_firmware(file: &[u8]) -> Result<Vec<u8>, String> {
    let bytes = im4p::img4(file).unwrap_or_else(|_| file.to_vec());
    if bytes.len() > MAX_SEP_FIRMWARE {
        return Err(format!(
            "the SEP firmware holds {:#x} bytes, more than {MAX_SEP_FIRMWARE:#x}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// The user's tree, from its file: the payload of an `IM4P`, packed or not,
/// or the tree itself when the file is no `IM4P`.
pub fn device_tree(file: &[u8]) -> Result<adt::Foreign, String> {
    let bytes = match im4p::parse(file) {
        Ok(_) => im4p::unwrap(file, MAX_DEVICE_TREE)?.bytes,
        Err(_) => file.to_vec(),
    };
    if bytes.len() > MAX_DEVICE_TREE {
        return Err(format!(
            "the device tree holds {:#x} bytes, more than {MAX_DEVICE_TREE:#x}",
            bytes.len()
        ));
    }
    adt::decode_foreign(&bytes).map_err(|e| format!("the device tree: {e}"))
}

#[cfg(test)]
mod tests;
