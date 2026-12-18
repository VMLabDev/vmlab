//! The body of the fuzz target `apple_boot_set` (phase macos-m1, F1, card
//! MC3): the readers of the macOS boot set parse files from outside the
//! repository, the user's restore image, at each boot of the machine. [`one`]
//! runs one input through them and must neither panic nor hang on any
//! input. `fuzz/fuzz_targets/apple_boot_set.rs` compiles these modules by
//! their paths and calls [`one`]; the tests below run it for a fixed number
//! of iterations over a seeded mutator, so the merge bar fuzzes the readers
//! too, with no wall-clock limit.
//!
//! The first byte of an input chooses what the rest is ([`Mode`], modulo
//! its count): an Image4 container, an LZFSE stream, a Mach-O, a kernel
//! file, a trust cache file, or the user's tree file (card MC4).

use super::{adt, boot_set, im4p, lzfse, macho, trust_cache};

/// The most bytes that an input may unpack to: small, so that each input
/// runs in a short time.
pub const LIMIT: usize = 1 << 22;

/// What an input is, from its first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Container,
    Stream,
    MachO,
    Kernel,
    TrustCache,
    DeviceTree,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Mode::Container,
        Mode::Stream,
        Mode::MachO,
        Mode::Kernel,
        Mode::TrustCache,
        Mode::DeviceTree,
    ];

    fn of(byte: u8) -> Mode {
        Mode::ALL[usize::from(byte) % Mode::ALL.len()]
    }

    /// The first byte of an input of this mode.
    pub fn byte(self) -> u8 {
        Mode::ALL.iter().position(|m| *m == self).unwrap() as u8
    }
}

/// An input: its mode byte, then its body.
pub fn input(mode: Mode, body: &[u8]) -> Vec<u8> {
    let mut out = vec![mode.byte()];
    out.extend_from_slice(body);
    out
}

/// What every image that [`macho::parse`] gives holds.
fn image_holds(image: &macho::Image) {
    assert!(!image.segments.is_empty());
    assert!(image.end() - image.base() <= macho::MAX_SPAN);
    for segment in &image.segments {
        assert!(segment.bytes.len() as u64 <= segment.vmsize);
    }
    assert!(
        image
            .segments
            .iter()
            .any(|s| (s.vmaddr..s.vmaddr + s.bytes.len() as u64).contains(&image.entry))
    );
}

/// Run one input through the reader its first byte chooses.
pub fn one(data: &[u8]) {
    let Some((&first, body)) = data.split_first() else {
        return;
    };
    match Mode::of(first) {
        Mode::Container => {
            if let Ok(found) = im4p::parse(body) {
                assert_eq!(found.kind.len(), 4);
                assert!(found.payload.len() <= body.len());
            }
            if let Ok(unwrapped) = im4p::unwrap(body, LIMIT) {
                assert!(unwrapped.bytes.len() <= LIMIT.max(body.len()));
            }
            if let Ok(bytes) = boot_set::ramdisk_within(body, LIMIT) {
                assert!(!bytes.is_empty() && bytes.len() <= LIMIT);
                assert!(bytes.len().is_multiple_of(boot_set::RAMDISK_UNIT));
            }
        }
        Mode::Stream => {
            if let Ok(bytes) = lzfse::decode(body, LIMIT) {
                assert!(bytes.len() <= LIMIT);
            }
        }
        Mode::MachO => {
            if let Ok(image) = macho::parse(body) {
                image_holds(&image);
            }
        }
        Mode::Kernel => {
            if let Ok(collection) = boot_set::kernel_collection_within(body, LIMIT) {
                assert_eq!(collection.image.filetype, macho::MH_FILESET);
                image_holds(&collection.image);
            }
        }
        Mode::TrustCache => {
            if let Ok(bytes) = boot_set::trust_cache(body) {
                assert!(bytes.len() <= boot_set::MAX_TRUST_CACHE);
                // The region around the module reads back as the kernel
                // reads it, whatever the module holds.
                if !bytes.is_empty() {
                    let region = trust_cache::region(&[&bytes]).expect("a region");
                    let found = trust_cache::modules(&region, region.len()).expect("a table");
                    assert_eq!(found.len(), 1);
                    assert_eq!(&region[found[0].clone()], bytes.as_slice());
                }
                let _ = trust_cache::module_len(&bytes);
            }
            // The kernel's reading of a region, on the input itself.
            if let Ok(found) = trust_cache::modules(body, body.len()) {
                assert!(found.iter().all(|module| module.end == body.len()));
            }
            let _ = boot_set::sep_firmware(body);
        }
        Mode::DeviceTree => {
            if let Ok(tree) = boot_set::device_tree(body) {
                // What the writer writes of a tree that was read, the
                // reader reads again.
                if let Ok(bytes) = adt::encode_foreign(&tree) {
                    assert!(adt::decode_foreign(&bytes).is_ok());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
