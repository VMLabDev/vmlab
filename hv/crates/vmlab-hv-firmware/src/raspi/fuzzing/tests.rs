//! The firmware stage fuzzed for a fixed number of iterations (card #1525):
//! a seeded mutator over the seeds of each mode and the checked-in corpus,
//! and a regression test for each crash that the review of the stage's
//! arithmetic (RC3 review F3) and the fuzzer found. No test here has a
//! wall-clock limit: each runs a fixed count of inputs.

use super::super::config;
use super::super::overlay;
use super::super::testing::{disable_bt_overlay, dwc2_overlay, pi4_tree, pi5_tree};
use super::super::tree::{MAX_DEPTH, Node, Tree};
use super::super::{Error, Log};
use super::*;

const RASPIOS_CONFIG: &str = include_str!("../fixtures/raspios-lite-2026-10-06/config.txt");
const RASPIOS_CMDLINE: &str = include_str!("../fixtures/raspios-lite-2026-10-06/cmdline.txt");
const UBUNTU_CONFIG: &str = include_str!("../fixtures/ubuntu-server-26.04.1/config.txt");

/// xorshift64*: the mutator's only source of choices, seeded per test, so a
/// failure reproduces from its iteration number.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The values at the edges of the arithmetic.
const NUMBERS: &[u64] = &[
    0,
    1,
    2,
    15,
    16,
    17,
    255,
    256,
    511,
    512,
    1023,
    1024,
    0xfff,
    0x1000,
    0x1f_ffff,
    0x20_0000,
    0x3fff_ffff,
    0x4000_0000,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0x1_0000_0000,
    0x7fff_ffff_ffff_ffff,
    0x8000_0000_0000_0000,
    0xffff_ffff_ffe0_0000,
    0xffff_ffff_ffff_f000,
    u64::MAX - 1,
    u64::MAX,
];

/// The lines of `config.txt` that the text mutator inserts; `{}` takes a
/// number of [`NUMBERS`].
const LINES: &[&str] = &[
    "kernel=kernel8.img",
    "kernel=a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/k",
    "initramfs initramfs8 followkernel",
    "initramfs initramfs8 {}",
    "auto_initramfs=1",
    "total_mem={}",
    "gpu_mem={}",
    "gpu_mem_256={}",
    "gpu_mem_512={}",
    "gpu_mem_1024={}",
    "framebuffer_width={}",
    "framebuffer_height={}",
    "framebuffer_depth={}",
    "os_prefix=overlays/",
    "overlay_prefix=over/",
    "device_tree=overlays/fuzz.dtbo",
    "device_tree=",
    "cmdline=bt.txt",
    "arm_64bit={}",
    "enable_uart={}",
    "otg_mode={}",
    "disable_commandline_tags={}",
    "dtoverlay=disable-bt",
    "dtoverlay=dwc2,dr_mode=host",
    "dtoverlay=fuzz",
    "dtoverlay=fuzz,x={}",
    "dtoverlay=",
    "dtparam=audio=on",
    "dtparam=uart0=off",
    "dtparam=i2c_arm={}",
    "dtparam=spi=on,i2c_arm=on",
    "include bt.txt",
    "include config.txt",
    "[pi4]",
    "[pi5]",
    "[cm4]",
    "[pi02]",
    "[all]",
    "[none]",
    "[tryboot]",
    "[board-type=0x11]",
    "[unknown]",
];

fn line(rng: &mut Rng) -> String {
    let line = rng.pick(LINES);
    let number = *rng.pick(NUMBERS);
    let number = if rng.below(2) == 0 {
        format!("{number}")
    } else {
        format!("{number:#x}")
    };
    line.replace("{}", &number)
}

/// An arm64 kernel header with `text_offset` and `image_size`.
fn kernel(text_offset: u64, image_size: u64) -> Vec<u8> {
    let mut image = vec![0u8; 128];
    image[8..16].copy_from_slice(&text_offset.to_le_bytes());
    image[16..24].copy_from_slice(&image_size.to_le_bytes());
    image[0x38..0x3c].copy_from_slice(b"ARM\x64");
    image
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// The checked-in corpus of the cargo-fuzz target, as inputs.
fn corpus() -> Vec<(String, Vec<u8>)> {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fuzz/corpus/raspi_stage");
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&path).unwrap())
        })
        .collect();
    out.sort();
    out
}

/// The bodies a mode starts from: the corpus's inputs of that mode, and
/// what the tests of the stage build.
fn seeds(mode: Mode) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = corpus()
        .into_iter()
        .filter(|(_, data)| data.first().is_some_and(|b| Mode::of(*b) == mode))
        .map(|(_, data)| data[1..].to_vec())
        .collect();
    match mode {
        Mode::Tree | Mode::Overlay => {
            out.extend([pi4_tree(), pi5_tree(), disable_bt_overlay(), dwc2_overlay()]);
        }
        Mode::Config => {
            out.extend([RASPIOS_CONFIG, UBUNTU_CONFIG].map(|t| t.as_bytes().to_vec()));
        }
        Mode::Kernel => {
            out.extend([kernel(0, 0x20_0000), gzip(&kernel(0x8_0000, 0x40_0000))]);
        }
        Mode::Disk => {
            let files: Vec<(&str, &[u8])> = vec![
                ("config.txt", RASPIOS_CONFIG.as_bytes()),
                ("cmdline.txt", RASPIOS_CMDLINE.as_bytes()),
            ];
            out.push(build(&files, FatKind::Fat16, Table::Mbr));
            out.push(build(&files, FatKind::Fat16, Table::Gpt));
        }
        Mode::Stage => {
            out.push(stage_body(&[
                RASPIOS_CONFIG.as_bytes(),
                RASPIOS_CMDLINE.as_bytes(),
            ]));
            out.push(stage_body(&[
                b"dtoverlay=fuzz\ndtparam=x=on\n",
                b"console=serial0,115200",
                &[],
                &[],
                &dwc2_overlay(),
            ]));
        }
    }
    out
}

/// Change `body` a few times: flip a bit, write an edge value as a byte or
/// as a 32- or 64-bit field of either order, insert, delete or repeat a
/// run, splice in a piece of another seed, or insert a line of
/// `config.txt`.
fn mutate(rng: &mut Rng, body: &[u8], seeds: &[Vec<u8>]) -> Vec<u8> {
    let mut out = body.to_vec();
    for _ in 0..1 + rng.below(6) {
        let at = rng.below(out.len() + 1);
        match rng.below(9) {
            0 if !out.is_empty() => {
                let i = rng.below(out.len());
                out[i] ^= 1 << rng.below(8);
            }
            1 if !out.is_empty() => {
                let i = rng.below(out.len());
                out[i] = *rng.pick(&[0, 1, 0x7f, 0x80, 0xff, b'/', b'\n', b'=']);
            }
            2 | 3 => {
                let value = *rng.pick(NUMBERS);
                let bytes: Vec<u8> = match rng.below(4) {
                    0 => (value as u32).to_be_bytes().to_vec(),
                    1 => (value as u32).to_le_bytes().to_vec(),
                    2 => value.to_be_bytes().to_vec(),
                    _ => value.to_le_bytes().to_vec(),
                };
                // Fields of the formats sit on 4-byte boundaries.
                let at = at & !3;
                for (i, b) in bytes.into_iter().enumerate() {
                    if let Some(slot) = out.get_mut(at + i) {
                        *slot = b;
                    }
                }
            }
            4 => {
                let len = 1 + rng.below(16);
                let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                out.splice(at..at, bytes);
            }
            5 if !out.is_empty() => {
                let start = rng.below(out.len());
                let len = (1 + rng.below(64)).min(out.len() - start);
                out.drain(start..start + len);
            }
            6 if !out.is_empty() => {
                let start = rng.below(out.len());
                let len = (1 + rng.below(32)).min(out.len() - start);
                let run = out[start..start + len].to_vec();
                for _ in 0..1 + rng.below(4) {
                    out.splice(at..at, run.iter().copied());
                }
            }
            7 => {
                let other = rng.pick(seeds);
                if !other.is_empty() {
                    let start = rng.below(other.len());
                    let len = (1 + rng.below(256)).min(other.len() - start);
                    out.splice(at..at, other[start..start + len].iter().copied());
                }
            }
            _ => {
                let mut text = line(rng).into_bytes();
                text.push(b'\n');
                out.splice(at..at, text);
            }
        }
    }
    out
}

/// Run `iterations` mutated inputs of `mode` through [`one`]. A failure
/// names the iteration and the input, which can go into the corpus.
fn fuzz(mode: Mode, seed: u64, iterations: usize) {
    let seeds = seeds(mode);
    let mut rng = Rng(seed);
    for i in 0..iterations {
        let base = rng.pick(&seeds).clone();
        let body = mutate(&mut rng, &base, &seeds);
        let data = input(mode, rng.below(4) as u8, &body);
        let outcome = std::panic::catch_unwind(|| one(&data));
        if outcome.is_err() {
            let path = std::env::temp_dir().join(format!("raspi-stage-{mode:?}-{seed}-{i}"));
            let _ = std::fs::write(&path, &data);
            panic!(
                "{mode:?} iteration {i} of seed {seed:#x} fails; the input is in {}",
                path.display()
            );
        }
    }
}

#[test]
fn the_tree_parser_survives_mutated_trees() {
    fuzz(Mode::Tree, 0x5eed_0001, 20_000);
}

#[test]
fn config_txt_survives_mutated_text() {
    fuzz(Mode::Config, 0x5eed_0002, 10_000);
}

#[test]
fn overlays_survive_mutated_overlays() {
    fuzz(Mode::Overlay, 0x5eed_0003, 10_000);
}

#[test]
fn kernel_images_survive_mutated_headers() {
    fuzz(Mode::Kernel, 0x5eed_0004, 10_000);
}

#[test]
fn the_partition_and_fat_readers_survive_mutated_images() {
    fuzz(Mode::Disk, 0x5eed_0005, 1500);
}

#[test]
fn the_stage_survives_mutated_boot_partitions() {
    fuzz(Mode::Stage, 0x5eed_0006, 1500);
}

/// The stage over boot partitions made of edge values: a kernel header with
/// any `text_offset` and `image_size`, a RAM disk at any address, and
/// lines of `config.txt` with any number.
#[test]
fn the_stage_survives_generated_boot_partitions() {
    let mut rng = Rng(0x5eed_0007);
    for i in 0..1500 {
        let mut config = String::new();
        for _ in 0..rng.below(8) {
            config.push_str(&line(&mut rng));
            config.push('\n');
        }
        let kernel = kernel(*rng.pick(NUMBERS), *rng.pick(NUMBERS));
        let initramfs = vec![0x42u8; rng.below(3) * 0x1800];
        let body = stage_body(&[
            config.as_bytes(),
            b"console=serial0",
            &kernel,
            &[],
            &[],
            &initramfs,
        ]);
        let data = input(Mode::Stage, rng.below(4) as u8, &body);
        if std::panic::catch_unwind(|| one(&data)).is_err() {
            panic!("generated stage {i} fails with config.txt:\n{config}");
        }
    }
}

/// Every input of the checked-in corpus, the crashes among them, runs
/// through the stage without a panic.
#[test]
fn the_corpus_runs_clean() {
    let corpus = corpus();
    assert!(corpus.len() >= 10, "the corpus has {} inputs", corpus.len());
    for (name, data) in corpus {
        if std::panic::catch_unwind(|| one(&data)).is_err() {
            panic!("the corpus input {name} fails");
        }
    }
}

// ---- One test for each crash ----------------------------------------------

fn stage_error(parts: &[&[u8]]) -> Error {
    match stage(&stage_body(parts), &board(0)) {
        Ok(p) => panic!(
            "the stage succeeds, loading {:?}",
            p.loads.iter().map(|l| l.0).collect::<Vec<_>>()
        ),
        Err(e) => e,
    }
}

/// F1: `KERNEL_BASE + text_offset` overflowed (a panic with overflow checks,
/// a wrapped load address without them).
#[test]
fn a_kernel_whose_text_offset_passes_the_last_address_is_refused() {
    let err = stage_error(&[b"", b"", &kernel(u64::MAX, 0x20_0000)]);
    assert!(
        matches!(&err, Error::Layout(m) if m.contains("text_offset")),
        "{err:?}"
    );
}

/// F2: `kernel_at + image_size` overflowed.
#[test]
fn a_kernel_whose_image_size_passes_the_last_address_is_refused() {
    let err = stage_error(&[b"", b"", &kernel(0, u64::MAX - 0x1f_ffff)]);
    assert!(
        matches!(&err, Error::Layout(m) if m.contains("image_size")),
        "{err:?}"
    );
}

/// F3: the end of the kernel rounded up to the RAM disk's page, and to the
/// tree's 2 MiB, overflowed.
#[test]
fn a_kernel_that_ends_just_below_the_last_address_is_refused() {
    let size = u64::MAX - 0x20_0000 - 0x10;
    let err = stage_error(&[
        b"auto_initramfs=1\n",
        b"",
        &kernel(0, size),
        b"",
        b"",
        b"rd",
    ]);
    assert!(
        matches!(&err, Error::Layout(m) if m.contains("RAM disk")),
        "{err:?}"
    );
    let err = stage_error(&[b"", b"", &kernel(0, size)]);
    assert!(
        matches!(&err, Error::Layout(m) if m.contains("device tree")),
        "{err:?}"
    );
}

/// F4: `initramfs <file> <address>` plus the file's length overflowed.
#[test]
fn a_ram_disk_at_an_address_whose_end_passes_the_last_address_is_refused() {
    let rd = vec![0u8; 0x2000];
    let err = stage_error(&[
        b"initramfs initramfs8 0xfffffffffffff000\n",
        b"",
        b"",
        b"",
        b"",
        &rd,
    ]);
    assert!(
        matches!(&err, Error::Layout(m) if m.contains("RAM disk")),
        "{err:?}"
    );
}

/// F5: `total_mem` below `gpu_mem` made the VideoCore's base underflow.
#[test]
fn a_total_mem_below_gpu_mem_is_refused() {
    for config in [
        &b"total_mem=1\n"[..],
        b"total_mem=0\n",
        b"total_mem=15\ngpu_mem=16\n",
    ] {
        let err = stage_error(&[config]);
        assert!(
            matches!(&err, Error::Layout(m) if m.contains("total_mem")),
            "{err:?}"
        );
    }
    // A small memory that leaves the ARM room for the images still boots.
    stage(&stage_body(&[b"total_mem=64\ngpu_mem=16\n"]), &board(0)).unwrap();
}

/// F6: a `cpu@` node whose `reg` is shorter than a cell panicked on
/// `try_into().unwrap()`.
#[test]
fn a_cpu_whose_reg_is_shorter_than_a_cell_is_cpu_0() {
    let mut tree = Tree::parse(&pi4_tree()).unwrap();
    tree.node_mut("/cpus/cpu@1").unwrap().set("reg", vec![0, 1]);
    tree.node_mut("/cpus/cpu@2").unwrap().set("reg", vec![]);
    let body = stage_body(&[b"", b"", b"", &tree.to_blob()]);
    let prepared = stage(&body, &board(1)).unwrap();
    // The board has two vCPUs: cpu@3 goes, the two without a cell are CPU 0.
    assert!(prepared.tree.node("/cpus/cpu@1").is_some());
    assert!(prepared.tree.node("/cpus/cpu@2").is_some());
    assert!(prepared.tree.node("/cpus/cpu@3").is_none());
}

/// An image whose protective MBR leads to a GPT header at LBA 1.
fn gpt_image(entries_lba: u64, first_lba: u64) -> Vec<u8> {
    let mut image = vec![0u8; 4 * 512];
    image[0x1be + 4] = 0xee;
    image[510] = 0x55;
    image[511] = 0xaa;
    image[512..520].copy_from_slice(b"EFI PART");
    image[512 + 72..512 + 80].copy_from_slice(&entries_lba.to_le_bytes());
    image[512 + 80..512 + 84].copy_from_slice(&1u32.to_le_bytes());
    image[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
    image[1024..1040].copy_from_slice(&super::super::fat::GPT_FAT_TYPES[0]);
    image[1024 + 32..1024 + 40].copy_from_slice(&first_lba.to_le_bytes());
    image
}

/// F7: the GPT's LBAs times 512 overflowed, and so did the FAT's base plus
/// its offsets.
#[test]
fn gpt_sectors_past_the_last_byte_are_refused() {
    for (entries, first) in [
        (u64::MAX / 256, 2048),
        (2, u64::MAX / 256),
        (2, u64::MAX / 512),
    ] {
        let err = prepare(&mut MemDisk(gpt_image(entries, first)), &board(0)).unwrap_err();
        assert!(
            matches!(err, Error::Partition(_)),
            "{entries:#x} {first:#x}: {err:?}"
        );
        one(&input(Mode::Disk, 0, &gpt_image(entries, first)));
    }
}

/// A blob of `depth` empty nodes, each inside the last.
fn nested_blob(depth: usize) -> Vec<u8> {
    let mut structure = Vec::new();
    for _ in 0..depth {
        structure.extend_from_slice(&1u32.to_be_bytes());
        structure.extend_from_slice(&[0; 4]);
    }
    for _ in 0..depth {
        structure.extend_from_slice(&2u32.to_be_bytes());
    }
    structure.extend_from_slice(&9u32.to_be_bytes());
    let structure_at = 40 + 16;
    let total = structure_at + structure.len();
    let mut blob = Vec::new();
    for word in [
        0xd00d_feed,
        total as u32,
        structure_at as u32,
        total as u32,
        40,
        17,
        16,
        0,
        0,
        structure.len() as u32,
    ] {
        blob.extend_from_slice(&u32::to_be_bytes(word));
    }
    blob.extend_from_slice(&[0; 16]);
    blob.extend(structure);
    blob
}

/// F8: a tree of 100 000 nested nodes overflowed the stack in the walks,
/// the writer and the drop of the tree.
#[test]
fn a_tree_nested_deeper_than_its_limit_is_refused() {
    assert!(Tree::parse(&nested_blob(MAX_DEPTH)).is_ok());
    let err = Tree::parse(&nested_blob(MAX_DEPTH + 1)).unwrap_err();
    assert!(
        matches!(&err, Error::Tree(m) if m.contains("nest")),
        "{err:?}"
    );
    let deep = nested_blob(100_000);
    assert!(Tree::parse(&deep).is_err());
    one(&input(Mode::Tree, 0, &deep));
    let err = stage_error(&[b"", b"", b"", &deep]);
    assert!(matches!(err, Error::Tree(_)), "{err:?}");
}

/// F9: overlay after overlay can nest its body below the last one's: a
/// merge past the depth limit is refused and the tree stays as it was.
#[test]
fn an_overlay_that_nests_the_tree_past_its_limit_is_refused() {
    let mut body = Node {
        name: "__overlay__".into(),
        ..Node::default()
    };
    let mut leaf = &mut body;
    for n in 0..MAX_DEPTH {
        leaf.children.push(Node {
            name: format!("n{n}"),
            ..Node::default()
        });
        leaf = leaf.children.last_mut().unwrap();
    }
    let fragment = Node {
        name: "fragment@0".into(),
        properties: vec![("target-path".into(), b"/\0".to_vec())],
        children: vec![body],
    };
    let overlay = Tree {
        reservations: vec![],
        root: Node {
            name: String::new(),
            properties: vec![],
            children: vec![fragment],
        },
        boot_cpu: 0,
    };
    let mut base = Tree::parse(&pi4_tree()).unwrap();
    let before = base.clone();
    let err = overlay::apply_overlay(&mut base, overlay.clone()).unwrap_err();
    assert!(err.contains("deeper"), "{err}");
    assert_eq!(base, before);
    one(&input(Mode::Overlay, 0, &overlay.to_blob()));
}

/// F10: a `config.txt` that includes itself a thousand times was read a
/// thousand to the eighth times within the eight levels of `include`.
#[test]
fn includes_are_read_at_most_max_includes_times() {
    let text = "include config.txt\n".repeat(1000);
    let mut reads = 0;
    let mut read = |_: &str| {
        reads += 1;
        Some(text.clone())
    };
    let mut log = Log::default();
    config::parse(&text, &board(0), &mut read, &mut log);
    assert_eq!(reads, config::MAX_INCLUDES);
    assert!(
        log.ignored
            .iter()
            .any(|l| l.contains("past the 64 includes"))
    );
    one(&input(Mode::Config, 0, text.as_bytes()));
}

/// F11: each `dtoverlay` and `dtparam` line walks the tree and an overlay
/// copies it: past [`config::MAX_DIRECTIVES`] the lines are logged once and
/// not applied.
#[test]
fn directives_past_their_limit_are_logged_once() {
    let text = "dtparam=audio=on\n".repeat(config::MAX_DIRECTIVES + 500);
    let mut log = Log::default();
    let parsed = config::parse(&text, &board(0), &mut |_| None, &mut log);
    assert_eq!(parsed.overlays.len(), config::MAX_DIRECTIVES);
    assert_eq!(
        log.ignored
            .iter()
            .filter(|l| l.contains("dtoverlay and dtparam lines"))
            .count(),
        1
    );
}

/// F12: a path of a thousand parts over a directory that names itself read
/// that directory once per part; a path deeper than the limit is absent.
#[test]
fn a_path_of_too_many_parts_is_absent() {
    let files: Vec<(&str, &[u8])> = vec![("a/k", b"k")];
    let mut image = MemDisk(build(&files, FatKind::Fat16, Table::Mbr));
    let mut fat = super::super::fat::Fat::open(&mut image).unwrap();
    assert!(fat.find("a/k").unwrap().is_some());
    let deep = format!("{}k", "a/".repeat(10_000));
    assert!(fat.find(&deep).unwrap().is_none());
    let config = format!("kernel={deep}\n");
    let err = stage_error(&[config.as_bytes()]);
    assert!(matches!(err, Error::Kernel(_)), "{err:?}");
}
