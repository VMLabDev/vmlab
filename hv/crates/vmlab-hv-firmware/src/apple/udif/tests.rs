//! The UDIF reader over made-up images (rule C2), and the fuzz body for a
//! fixed number of iterations, with no wall-clock limit.

use super::fuzzing::{self, Mode};
use super::testing::{self, Plan, mish};
use super::*;

const FSE: &[u8] = include_bytes!("../lzfse/fixtures/fse.lzfse");

fn all(src: &dyn Source) -> Vec<u8> {
    let mut out = vec![0u8; src.size() as usize];
    src.read_at(0, &mut out).unwrap();
    out
}

#[test]
fn a_wrapped_disk_reads_back_byte_for_byte() {
    let disk = fuzzing::disk();
    let img = testing::wrap(&disk, &fuzzing::plan());
    let u = Udif::open(&img).unwrap();
    assert!(is_udif(&img).unwrap());
    assert!(!is_udif(&disk).unwrap());
    assert_eq!(u.size(), disk.len() as u64);
    assert_eq!(all(&u), disk);
    let names: Vec<_> = u.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["MBR", "disk", "end"]);
    let kinds = u.kinds();
    for k in [Kind::Zero, Kind::Ignore, Kind::Raw, Kind::Zlib, Kind::Lzfse] {
        assert!(
            kinds.iter().any(|(x, n)| *x == k && *n > 0),
            "{k:?}: {kinds:?}"
        );
    }
    // Reads of every length at every offset that cross chunks and tables.
    for at in (0..disk.len()).step_by(509) {
        for len in [1usize, 511, 512, 2049, 5000] {
            let len = len.min(disk.len() - at);
            let mut buf = vec![0xaa; len];
            u.read_at(at as u64, &mut buf).unwrap();
            assert_eq!(buf, disk[at..at + len], "{at} {len}");
        }
    }
    let err = u.read_at(disk.len() as u64 - 1, &mut [0; 2]).unwrap_err();
    assert!(err.contains("ends at byte"), "{err}");
}

#[test]
fn a_real_lzfse_stream_is_a_chunk() {
    // The fixture of the reference encoder (lzfse/fixtures) as one chunk.
    let want = lzfse::decode(FSE, 1 << 22).unwrap();
    let sectors = want.len().div_ceil(512) as u64;
    if want.len() as u64 != sectors * 512 {
        // The chunk must decode to whole sectors: such a fixture is refused.
        let t = mish(
            0,
            sectors,
            &[
                (LZFSE, 0, sectors, 0, FSE.len() as u64),
                (END, sectors, 0, 0, 0),
            ],
        );
        let img = testing::assemble(FSE, testing::plist(&[("d".into(), t)]).as_bytes(), sectors);
        let u = Udif::open(&img).unwrap();
        let err = u.read_at(0, &mut [0; 1]).unwrap_err();
        assert!(err.contains("decodes to"), "{err}");
        return;
    }
    let t = mish(
        0,
        sectors,
        &[
            (LZFSE, 0, sectors, 0, FSE.len() as u64),
            (END, sectors, 0, 0, 0),
        ],
    );
    let img = testing::assemble(FSE, testing::plist(&[("d".into(), t)]).as_bytes(), sectors);
    assert_eq!(all(&Udif::open(&img).unwrap()), want);
}

/// An image of one table of the given chunks over a data fork of `data`.
fn one_table(data: &[u8], sectors: u64, chunks: &[(u32, u64, u64, u64, u64)]) -> Vec<u8> {
    let t = mish(0, sectors, chunks);
    testing::assemble(
        data,
        testing::plist(&[("part".into(), t)]).as_bytes(),
        sectors,
    )
}

fn refused(img: &[u8]) -> String {
    match Udif::open(&img) {
        Ok(_) => panic!("accepted"),
        Err(e) => e,
    }
}

#[test]
fn the_kinds_not_built_are_refused_by_name() {
    for (word, name) in [(ADC, "ADC"), (BZIP2, "bzip2"), (LZMA, "LZMA")] {
        let img = one_table(&[0; 16], 1, &[(word, 0, 1, 0, 16), (END, 1, 0, 0, 0)]);
        let err = refused(&img);
        assert!(err.contains(name) && err.contains("\"part\""), "{err}");
    }
    let img = one_table(&[0; 16], 1, &[(0x1234, 0, 1, 0, 16), (END, 1, 0, 0, 0)]);
    assert!(refused(&img).contains("unknown kind 0x00001234"));
}

#[test]
fn every_length_and_offset_is_checked() {
    let end = (END, 2, 0, 0, 0);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        // A raw chunk whose length is not its sectors'.
        (
            one_table(&[0; 1024], 2, &[(RAW, 0, 2, 0, 1000), end]),
            "raw chunk",
        ),
        // Bytes past the data fork.
        (
            one_table(&[0; 1024], 2, &[(RAW, 0, 2, 1, 1024), end]),
            "outside the data fork",
        ),
        (
            one_table(&[0; 1024], 2, &[(ZLIB, 0, 2, u64::MAX, 4), end]),
            "outside the data fork",
        ),
        // A gap and an overlap between chunks.
        (
            one_table(&[], 2, &[(ZERO, 0, 1, 0, 0), (ZERO, 2, 0, 0, 0), end]),
            "starts at sector 2",
        ),
        (
            one_table(&[], 2, &[(ZERO, 0, 3, 0, 0), end]),
            "past the table's 2",
        ),
        // No end, or chunks short of the table.
        (one_table(&[], 2, &[(ZERO, 0, 2, 0, 0)]), "no end chunk"),
        (
            one_table(&[], 2, &[(ZERO, 0, 1, 0, 0), (END, 1, 0, 0, 0)]),
            "cover 1 of its 2",
        ),
        // A compressed chunk past the decoder's bound.
        (
            one_table(
                &[0; 8],
                1 << 20,
                &[(ZLIB, 0, 1 << 20, 0, 8), (END, 1 << 20, 0, 0, 0)],
            ),
            "decodes at once",
        ),
        (
            one_table(&[], 1, &[(ZLIB, 0, 1, 0, 0), (END, 1, 0, 0, 0)]),
            "compressed chunk of 0 bytes",
        ),
        // A chunk with no sectors.
        (
            one_table(
                &[],
                1,
                &[(ZERO, 0, 0, 0, 0), (ZERO, 0, 1, 0, 0), (END, 1, 0, 0, 0)],
            ),
            "no sectors",
        ),
    ];
    for (img, why) in cases {
        let err = refused(&img);
        assert!(err.contains(why), "{why}: {err}");
    }

    // A table that claims sectors past the disk, and tables that do not
    // cover it.
    let t = mish(0, 4, &[(ZERO, 0, 4, 0, 0), (END, 4, 0, 0, 0)]);
    let img = testing::assemble(
        &[],
        testing::plist(&[("a".into(), t.clone())]).as_bytes(),
        2,
    );
    assert!(refused(&img).contains("past the disk's 2"));
    let img = testing::assemble(
        &[],
        testing::plist(&[("a".into(), t.clone())]).as_bytes(),
        6,
    );
    assert!(refused(&img).contains("hold 4 sectors"));
    let img = testing::assemble(
        &[],
        testing::plist(&[("a".into(), t.clone()), ("b".into(), t.clone())]).as_bytes(),
        8,
    );
    assert!(refused(&img).contains("both hold sector 0"));
    let late = mish(5, 3, &[(ZERO, 0, 3, 0, 0), (END, 3, 0, 0, 0)]);
    let img = testing::assemble(
        &[],
        testing::plist(&[("a".into(), t), ("b".into(), late)]).as_bytes(),
        8,
    );
    assert!(refused(&img).contains("sectors 4 to 4"));

    // A chunk count the table's bytes do not hold.
    let mut t = mish(0, 1, &[(ZERO, 0, 1, 0, 0), (END, 1, 0, 0, 0)]);
    t[200..204].copy_from_slice(&7u32.to_be_bytes());
    let img = testing::assemble(&[], testing::plist(&[("a".into(), t)]).as_bytes(), 1);
    assert!(refused(&img).contains("7 chunks"));
}

#[test]
fn the_trailer_is_checked() {
    let good = testing::wrap(&fuzzing::disk(), &Plan::simple(8));
    let at = good.len() - 512;
    let edit = |off: usize, bytes: &[u8]| {
        let mut img = good.clone();
        img[at + off..at + off + bytes.len()].copy_from_slice(bytes);
        img
    };
    for (img, why) in [
        (edit(4, &5u32.to_be_bytes()), "version 5"),
        (edit(8, &500u32.to_be_bytes()), "500 bytes"),
        (edit(60, &2u32.to_be_bytes()), "of 2"),
        (edit(32, &u64::MAX.to_be_bytes()), "data fork"),
        (edit(216, &(at as u64).to_be_bytes()), "property list"),
        (edit(224, &(MAX_XML + 1).to_be_bytes()), "more than"),
        (edit(224, &0u64.to_be_bytes()), "no property list"),
        (edit(492, &u64::MAX.to_be_bytes()), "overflows"),
    ] {
        let err = refused(&img);
        assert!(err.contains(why), "{why}: {err}");
    }
    let mut img = edit(224, &0u64.to_be_bytes());
    img[at + 48..at + 56].copy_from_slice(&100u64.to_be_bytes());
    assert!(refused(&img).contains("resource fork"));
    assert!(refused(&[0u8; 100]).contains("fewer than"));
    assert!(refused(&[0u8; 600]).contains("koly"));
}

#[test]
fn the_property_list_is_checked() {
    assert!(tables("<plist/>").unwrap_err().contains("resource-fork"));
    assert!(
        tables("<key>resource-fork</key><dict></dict>")
            .unwrap_err()
            .contains("blkx")
    );
    assert!(
        tables("<key>resource-fork</key><key>blkx</key><array></array>")
            .unwrap_err()
            .contains("no table")
    );
    let err = tables("<key>resource-fork</key><key>blkx</key><array><dict><key>Name</key><string>x</string></dict></array>").unwrap_err();
    assert!(err.contains("\"x\" has no Data"), "{err}");
    let err = tables("<key>resource-fork</key><key>blkx</key><array><dict><key>Data</key><data>!!</data></dict></array>").unwrap_err();
    assert!(err.contains("base64"), "{err}");
    assert_eq!(super::base64("aGVs\n\tbG8=").unwrap(), b"hello");
    assert_eq!(
        super::base64(&testing::base64(&[1, 2, 3, 4, 5])).unwrap(),
        [1, 2, 3, 4, 5]
    );
    assert!(super::base64("aGVsbG8=x").is_err());
    assert!(super::base64("a").is_err());
}

#[test]
fn a_chunk_that_decodes_wrong_is_refused_when_read() {
    // A zlib chunk of one sector holding 100 bytes, and an LZFSE one that
    // is not a stream.
    let short = {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(&[1; 100]).unwrap();
        e.finish().unwrap()
    };
    let img = one_table(
        &short,
        1,
        &[(ZLIB, 0, 1, 0, short.len() as u64), (END, 1, 0, 0, 0)],
    );
    let err = Udif::open(&img)
        .unwrap()
        .read_at(0, &mut [0; 4])
        .unwrap_err();
    assert!(err.contains("decodes to 100 bytes"), "{err}");
    let img = one_table(b"junk", 1, &[(LZFSE, 0, 1, 0, 4), (END, 1, 0, 0, 0)]);
    assert!(Udif::open(&img).unwrap().read_at(0, &mut [0; 4]).is_err());
}

#[test]
fn the_cache_stays_within_its_bound() {
    // Chunks of 4 MiB, more of them than the cache holds, read twice.
    let chunk = 8192u64;
    let disk: Vec<u8> = (0..(chunk * SECTOR * 20))
        .map(|i| (i / 4093) as u8)
        .collect();
    let plan = Plan {
        chunk,
        parts: vec![("d".into(), 0)],
        kinds: vec![Kind::Zlib],
    };
    let img = testing::wrap(&disk, &plan);
    let u = Udif::open(&img).unwrap();
    for _ in 0..2 {
        for at in (0..disk.len()).step_by(1 << 20) {
            let mut b = [0u8; 16];
            u.read_at(at as u64, &mut b).unwrap();
            assert_eq!(b, disk[at..at + 16]);
            assert!(u.cache.lock().unwrap().bytes <= CACHE);
        }
    }
}

/// xorshift64*: the mutator's only source of choices.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const NUMBERS: &[u64] = &[
    0,
    1,
    2,
    4,
    0x1ff,
    0x200,
    0xffff_ffff,
    0x8000_0005,
    0x8000_0007,
    u64::MAX,
];

#[test]
fn the_seeds_open_and_the_reader_survives_the_mutator() {
    for mode in Mode::ALL {
        if mode != Mode::Image {
            let img = fuzzing::image(mode, &[]);
            assert_eq!(all(&Udif::open(&img).unwrap()), fuzzing::disk(), "{mode:?}");
        }
    }
    let seed_len = fuzzing::seed().len();
    let mut rng = Rng(0x2223);
    for iteration in 0..6_000 {
        let mode = Mode::ALL[iteration % Mode::ALL.len()];
        let mut input = vec![mode.byte()];
        if mode == Mode::Image {
            input.extend_from_slice(fuzzing::seed());
            let at = rng.below(seed_len);
            input[1 + at] ^= 1 << rng.below(8);
        } else {
            for _ in 0..1 + rng.below(3) {
                let span = match mode {
                    Mode::Bytes => seed_len,
                    _ => 4096,
                };
                let at = rng.below(span) as u16;
                input.extend_from_slice(&at.to_be_bytes());
                if rng.below(2) == 0 {
                    let v = NUMBERS[rng.below(NUMBERS.len())];
                    let bytes = if rng.below(2) == 0 {
                        (v as u32).to_be_bytes().to_vec()
                    } else {
                        v.to_be_bytes().to_vec()
                    };
                    input.push(bytes.len() as u8);
                    input.extend(bytes);
                } else {
                    let n = 1 + rng.below(4);
                    input.push(n as u8);
                    input.extend((0..n).map(|_| rng.next() as u8));
                }
            }
        }
        fuzzing::one(&input);
    }
}
