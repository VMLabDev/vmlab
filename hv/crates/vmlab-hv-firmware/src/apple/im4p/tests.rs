//! The container reader on containers built here in memory from made-up
//! payloads (F1): no file of these tests has an Image4 header at rest.

use super::super::testing::der;
use super::*;

const RUN: &[u8] = include_bytes!("../lzfse/fixtures/run.lzfse");

fn ia5(text: &str) -> Vec<u8> {
    der(IA5_STRING, text.as_bytes())
}

fn int(value: u64) -> Vec<u8> {
    let mut digits: Vec<u8> = value
        .to_be_bytes()
        .into_iter()
        .skip_while(|digit| *digit == 0)
        .collect();
    if digits.first().is_none_or(|digit| digit & 0x80 != 0) {
        digits.insert(0, 0);
    }
    der(INTEGER, &digits)
}

/// An `IM4P` of `kind` around `payload`, with a key bag and a compression
/// field when given.
fn im4p(kind: &str, payload: &[u8], keybag: bool, compression: Option<(u64, u64)>) -> Vec<u8> {
    let mut body = [
        ia5("IM4P"),
        ia5(kind),
        ia5("made up by vmlab-hv's tests"),
        der(OCTET_STRING, payload),
    ]
    .concat();
    if keybag {
        body.extend(der(OCTET_STRING, &[0x5a; 40]));
    }
    if let Some((algorithm, size)) = compression {
        body.extend(der(SEQUENCE, &[int(algorithm), int(size)].concat()));
    }
    der(SEQUENCE, &body)
}

#[test]
fn a_plain_payload_comes_out_as_it_went_in() {
    for length in [0usize, 1, 0x7f, 0x80, 0xff, 0x100, 0x1_0000, 0x1_0001] {
        let payload: Vec<u8> = (0..length).map(|at| (at * 7) as u8).collect();
        let file = im4p("trst", &payload, false, None);
        let found = parse(&file).unwrap();
        assert_eq!(found.kind, "trst");
        assert_eq!(found.description, "made up by vmlab-hv's tests");
        assert_eq!(found.payload, payload.as_slice());
        assert!(!found.encrypted);
        assert_eq!(found.compression, None);
        let unwrapped = unwrap(&file, MAX_UNPACKED).unwrap();
        assert_eq!(unwrapped.bytes, payload);
        assert_eq!(unwrapped.kind.as_deref(), Some("trst"));
        assert!(!unwrapped.unpacked);
    }
}

#[test]
fn an_lzfse_payload_is_unpacked_with_and_without_its_size() {
    for compression in [None, Some((COMPRESSION_LZFSE, 100_000))] {
        let file = im4p("krnl", RUN, false, compression);
        let unwrapped = unwrap(&file, MAX_UNPACKED).unwrap();
        assert_eq!(unwrapped.bytes, vec![b'a'; 100_000]);
        assert!(unwrapped.unpacked);
        assert_eq!(
            parse(&file).unwrap().compression.is_some(),
            compression.is_some()
        );
    }
}

#[test]
fn an_img4_gives_its_payload_and_its_manifest_is_not_read() {
    let manifest = der(0xa0, &der(SEQUENCE, &[ia5("IM4M"), int(0)].concat()));
    let file = der(
        SEQUENCE,
        &[ia5("IMG4"), im4p("krnl", b"payload", false, None), manifest].concat(),
    );
    let found = parse(&file).unwrap();
    assert_eq!(found.kind, "krnl");
    assert_eq!(found.payload, b"payload");
}

#[test]
fn a_mach_o_file_is_taken_as_it_is() {
    let mut file = 0xfeed_facf_u32.to_le_bytes().to_vec();
    file.extend_from_slice(b"the rest");
    let unwrapped = unwrap(&file, MAX_UNPACKED).unwrap();
    assert_eq!(unwrapped.bytes, file);
    assert_eq!(unwrapped.kind, None);
}

#[test]
fn the_refusals_name_their_cause() {
    let refuse = |file: Vec<u8>, words: &str| {
        let error = unwrap(&file, MAX_UNPACKED).unwrap_err();
        assert!(error.contains(words), "{error} lacks {words:?}");
    };
    refuse(im4p("sepi", b"secret", true, None), "encrypted");
    refuse(im4p("krnl", RUN, false, Some((2, 100_000))), "algorithm 2");
    refuse(im4p("krnl", RUN, false, Some((1, 99_999))), "more than");
    refuse(
        im4p("krnl", RUN, false, Some((1, 100_001))),
        "container says",
    );
    refuse(
        im4p("krnl", b"plain", false, Some((1, 5))),
        "no LZFSE stream",
    );
    refuse(im4p("krnl", RUN, false, Some((1, 1 << 40))), "more than");
    refuse(im4p("krnl", b"complzss....", false, None), "LZSS");
    refuse(im4p("kernel", b"x", false, None), "four characters");
    refuse(
        der(SEQUENCE, &[ia5("IM4M"), int(0)].concat()),
        "not an IM4P",
    );
    refuse(der(OCTET_STRING, b"x"), "outer SEQUENCE");
    refuse(Vec::new(), "ends where an element starts");
    // The length 5 in two bytes, and the indefinite form.
    refuse(
        vec![SEQUENCE, 0x81, 0x05, 0, 0, 0, 0, 0],
        "form that DER does not use",
    );
    refuse(vec![SEQUENCE, 0x80, 0, 0], "length form 0x80");
    // An element that runs past its container.
    let mut file = im4p("krnl", b"payload", false, None);
    file.truncate(file.len() - 1);
    refuse(file, "more than its container");
    // A string that is not ASCII.
    refuse(
        der(
            SEQUENCE,
            &[
                ia5("IM4P"),
                ia5("krnl"),
                der(IA5_STRING, &[0xff]),
                der(OCTET_STRING, b""),
            ]
            .concat(),
        ),
        "not ASCII",
    );
    // A negative size.
    let body = [
        ia5("IM4P"),
        ia5("krnl"),
        ia5(""),
        der(OCTET_STRING, RUN),
        der(SEQUENCE, &[int(1), der(INTEGER, &[0x80])].concat()),
    ]
    .concat();
    refuse(der(SEQUENCE, &body), "negative");
}

#[test]
fn every_prefix_is_refused_and_none_panics() {
    let file = im4p("krnl", RUN, false, Some((1, 100_000)));
    for end in 0..file.len() {
        assert!(unwrap(&file[..end], MAX_UNPACKED).is_err(), "prefix {end}");
    }
}

/// Card MC12g, stop S17: the whole Image4 that the composer and the boot
/// stage make around a payload file. It has the payload's bytes unchanged
/// after the tag `IMG4`, no manifest, and the reader finds the payload in
/// it.
#[test]
fn an_img4_is_made_around_an_im4p_with_no_manifest() {
    // An encrypted payload of 300 bytes, as a SEP firmware is: a length
    // in the long form.
    let payload: Vec<u8> = (0..300u32).map(|i| (i * 7) as u8).collect();
    let file = im4p("sepi", &payload, true, None);
    let whole = img4(&file).unwrap();
    assert_eq!(whole, der(SEQUENCE, &[ia5("IMG4"), file.clone()].concat()));
    // The tag and the outer header: 4 bytes of a long length, and 6 of
    // the string.
    assert_eq!(whole.len(), file.len() + 4 + 6);
    let found = parse(&whole).unwrap();
    assert_eq!(found, parse(&file).unwrap());
    assert_eq!(found.kind, "sepi");
    assert!(found.encrypted);
    assert_eq!(found.payload, payload);
    // A short one has the short length.
    let short = im4p("sepi", b"abc", false, None);
    let whole = img4(&short).unwrap();
    assert_eq!(whole[1] as usize, whole.len() - 2);
    assert_eq!(parse(&whole).unwrap().payload, b"abc");
}

#[test]
fn an_img4_is_made_around_nothing_but_one_im4p() {
    let file = im4p("sepi", b"made up", false, None);
    // A whole Image4 already.
    let whole = img4(&file).unwrap();
    let err = img4(&whole).unwrap_err();
    assert!(err.contains("an IMG4"), "{err}");
    // Bytes after the payload file.
    let mut longer = file.clone();
    longer.extend([0, 0, 0]);
    let err = img4(&longer).unwrap_err();
    assert!(err.contains("0x3 bytes after"), "{err}");
    // No container, a cut one, and one that is no payload inside.
    assert!(img4(b"made-up bytes").is_err());
    assert!(img4(&file[..file.len() - 1]).is_err());
    assert!(img4(&der(SEQUENCE, &[ia5("IM4P"), ia5("sepi")].concat())).is_err());
    assert!(img4(&[]).is_err());
}
