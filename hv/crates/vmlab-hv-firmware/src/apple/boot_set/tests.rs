//! The RAM disk reader (card MC6u), on made-up files: no byte of an Apple
//! file.

use super::*;
use crate::apple::testing;

/// A made-up disk image of `len` bytes.
fn image(len: usize) -> Vec<u8> {
    (0..len).map(|at| (at % 251) as u8).collect()
}

#[test]
fn a_ramdisk_is_the_payload_of_its_container() {
    let disk = image(3 * RAMDISK_UNIT);
    let file = testing::im4p("rdsk", &disk, None);
    assert_eq!(ramdisk(&file).unwrap(), disk);
    // Packed with LZFSE, the image is the unpacked stream.
    let packed = testing::lzfse_raw(&disk);
    let file = testing::im4p("rdsk", &packed, Some((1, disk.len() as u64)));
    assert_eq!(ramdisk(&file).unwrap(), disk);
}

#[test]
fn a_ramdisk_the_kernel_would_cut_is_refused() {
    for len in [0, 1, RAMDISK_UNIT - 1, RAMDISK_UNIT + 512] {
        let file = testing::im4p("rdsk", &image(len), None);
        let error = ramdisk(&file).unwrap_err();
        assert!(error.contains("not a multiple of 0x1000"), "{len}: {error}");
    }
    // No container: the reader takes no bare image.
    assert!(ramdisk(&image(RAMDISK_UNIT)).is_err());
}

#[test]
fn a_ramdisk_past_the_limit_is_refused() {
    let file = testing::im4p("rdsk", &image(2 * RAMDISK_UNIT), None);
    let error = ramdisk_within(&file, RAMDISK_UNIT).unwrap_err();
    assert!(error.contains("more than 0x1000"), "{error}");
    assert!(ramdisk_within(&file, 2 * RAMDISK_UNIT).is_ok());
}

/// Card MC12g, stops S17 and S18: the SEP firmware of a restore image, an
/// Image4 payload, is held as a whole Image4 around it, in the region and
/// on the disk alike. Other files are held as they are.
#[test]
fn the_sep_firmware_is_a_whole_image4_around_the_payload_file() {
    let member = testing::im4p("sepi", &image(5000), None);
    let held = sep_firmware(&member).unwrap();
    assert_eq!(held, im4p::img4(&member).unwrap());
    assert!(held.ends_with(&member));
    assert_eq!(im4p::parse(&held).unwrap().kind, "sepi");
    // A whole Image4 stays, and so do bytes that are no container.
    assert_eq!(sep_firmware(&held).unwrap(), held);
    assert_eq!(sep_firmware(b"made-up bytes").unwrap(), b"made-up bytes");
    assert_eq!(sep_firmware(&[]).unwrap(), b"");
}
