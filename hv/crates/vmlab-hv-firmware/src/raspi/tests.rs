//! RO6 of phase raspi: the firmware stage on FAT images that the test
//! builds: both FAT types and both partition tables, every filter, every
//! honoured key, each kernel form, and each edit of the tree, field by
//! field. The `config.txt` and `cmdline.txt` of the two images are fixtures
//! (`fixtures/`, RU7), read from the images pinned in
//! `hv/docs/plans/phase-raspi/RC3-REPORT.md`.

use std::collections::BTreeMap;
use std::io::Write as _;

use super::config::{self, Placement};
use super::tree::{Node, Tree};
use super::*;

const RASPIOS_CONFIG: &str = include_str!("fixtures/raspios-lite-2026-10-06/config.txt");
const RASPIOS_CMDLINE: &str = include_str!("fixtures/raspios-lite-2026-10-06/cmdline.txt");
const UBUNTU_CONFIG: &str = include_str!("fixtures/ubuntu-server-26.04.1/config.txt");
const UBUNTU_CMDLINE: &str = include_str!("fixtures/ubuntu-server-26.04.1/cmdline.txt");
const UBUNTU_AUTOBOOT: &str = include_str!("fixtures/ubuntu-server-26.04.1/autoboot.txt");

// ---- A FAT image builder -------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum FatKind {
    Fat16,
    Fat32,
}

#[derive(Clone, Copy, PartialEq)]
enum Table {
    Mbr,
    Gpt,
}

const PART_LBA: u64 = 2048;

#[derive(Default)]
struct Dir {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeMap<String, Dir>,
}

impl Dir {
    fn add(&mut self, path: &str, data: &[u8]) {
        match path.split_once('/') {
            Some((dir, rest)) => self.dirs.entry(dir.to_string()).or_default().add(rest, data),
            None => {
                self.files.insert(path.to_string(), data.to_vec());
            }
        }
    }
}

/// The 8.3 form of a name when it has one: the name, the extension, and
/// the lower-case flags (byte 12), as Linux writes it.
fn short_form(name: &str) -> Option<([u8; 11], u8)> {
    let (base, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let fits = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    } ;
    if !fits(base, 8) || !(ext.is_empty() || fits(ext, 3)) {
        return None;
    }
    let case = |s: &str| -> Option<bool> {
        let lower = s.bytes().any(|b| b.is_ascii_lowercase());
        let upper = s.bytes().any(|b| b.is_ascii_uppercase());
        if lower && upper { None } else { Some(lower) }
    };
    let flags = (if case(base)? { 0x08 } else { 0 }) | (if !ext.is_empty() && case(ext)? { 0x10 } else { 0 });
    let mut out = [b' '; 11];
    out[..base.len()].copy_from_slice(base.to_ascii_uppercase().as_bytes());
    out[8..8 + ext.len()].copy_from_slice(ext.to_ascii_uppercase().as_bytes());
    Some((out, flags))
}

fn checksum(name: &[u8; 11]) -> u8 {
    name.iter().fold(0u8, |sum, b| sum.rotate_right(1).wrapping_add(*b))
}

/// The 32-byte entries of one name: long name entries, then the short one.
fn name_entries(name: &str, serial: &mut u32, attributes: u8, cluster: u32, size: u32) -> Vec<[u8; 32]> {
    let mut out = Vec::new();
    let (short, flags) = match short_form(name) {
        Some(form) => form,
        None => {
            *serial += 1;
            let mut short = [b' '; 11];
            short[..8].copy_from_slice(format!("LFN{:05}", *serial).as_bytes());
            let units: Vec<u16> = name.encode_utf16().collect();
            let pieces = units.len().div_ceil(13);
            for order in (1..=pieces).rev() {
                let mut entry = [0u8; 32];
                entry[0] = order as u8 | if order == pieces { 0x40 } else { 0 };
                entry[11] = 0x0f;
                entry[13] = checksum(&short);
                let mut chunk: Vec<u16> = units[(order - 1) * 13..].iter().take(13).copied().collect();
                if chunk.len() < 13 {
                    chunk.push(0);
                }
                chunk.resize(13, 0xffff);
                let slots: Vec<usize> = (0..5).map(|i| 1 + 2 * i).chain((0..6).map(|i| 14 + 2 * i)).chain((0..2).map(|i| 28 + 2 * i)).collect();
                for (slot, unit) in slots.iter().zip(chunk) {
                    entry[*slot..*slot + 2].copy_from_slice(&unit.to_le_bytes());
                }
                out.push(entry);
            }
            (short, 0)
        }
    };
    let mut entry = [0u8; 32];
    entry[..11].copy_from_slice(&short);
    entry[11] = attributes;
    entry[12] = flags;
    entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    entry[28..32].copy_from_slice(&size.to_le_bytes());
    out.push(entry);
    out
}

struct Builder {
    kind: FatKind,
    image: Vec<u8>,
    fat: Vec<u32>,
    next: u32,
    data: usize,
    serial: u32,
}

impl Builder {
    fn alloc(&mut self, bytes: &[u8]) -> u32 {
        if bytes.is_empty() {
            return 0;
        }
        let count = bytes.len().div_ceil(512) as u32;
        let first = self.next;
        for n in 0..count {
            let cluster = first + n;
            self.fat[cluster as usize] = if n + 1 == count { 0x0fff_ffff } else { cluster + 1 };
            let at = self.data + (cluster as usize - 2) * 512;
            let chunk = &bytes[n as usize * 512..bytes.len().min((n as usize + 1) * 512)];
            self.image[at..at + chunk.len()].copy_from_slice(chunk);
        }
        self.next += count;
        first
    }

    /// The entries of a directory, its children written first.
    fn directory(&mut self, dir: &Dir, sub: bool) -> Vec<u8> {
        let mut raw = Vec::new();
        if sub {
            // `.` and `..` are skipped by the reader; one is enough to test.
            let mut dot = [0u8; 32];
            dot[..11].copy_from_slice(b".          ");
            dot[11] = 0x10;
            raw.extend_from_slice(&dot);
            // A deleted entry, which the reader skips.
            let mut deleted = [0u8; 32];
            deleted[0] = 0xe5;
            deleted[1..11].copy_from_slice(b"ELETED TXT");
            raw.extend_from_slice(&deleted);
        }
        for (name, child) in &dir.dirs {
            let bytes = self.directory(child, true);
            let cluster = self.alloc(&bytes);
            for e in name_entries(name, &mut self.serial, 0x10, cluster, 0) {
                raw.extend_from_slice(&e);
            }
        }
        for (name, data) in &dir.files {
            let cluster = self.alloc(data);
            for e in name_entries(name, &mut self.serial, 0x20, cluster, data.len() as u32) {
                raw.extend_from_slice(&e);
            }
        }
        raw
    }
}

/// A disk image with one FAT partition at LBA 2048 holding `files`.
fn build(files: &[(&str, &[u8])], kind: FatKind, table: Table) -> Vec<u8> {
    let mut root = Dir::default();
    for (path, data) in files {
        root.add(path, data);
    }
    let payload: usize = files.iter().map(|(_, d)| d.len().div_ceil(512) + 4).sum();
    let min_clusters = if kind == FatKind::Fat32 { 66_000 } else { 5_000 };
    let clusters = (payload + 64).max(min_clusters);
    let (entry_bytes, root_entries, reserved) = match kind {
        FatKind::Fat16 => (2, 512usize, 1usize),
        FatKind::Fat32 => (4, 0, 32),
    };
    if kind == FatKind::Fat16 {
        assert!(clusters < 65_525, "too much for the test's FAT16");
    }
    let fat_sectors = ((clusters + 2) * entry_bytes).div_ceil(512);
    let root_sectors = root_entries * 32 / 512;
    let total = reserved + 2 * fat_sectors + root_sectors + clusters;
    let base = PART_LBA as usize * 512;
    let mut b = Builder {
        kind,
        image: vec![0; base + total * 512],
        fat: vec![0; clusters + 2],
        next: 2,
        data: base + (reserved + 2 * fat_sectors + root_sectors) * 512,
        serial: 0,
    };
    b.fat[0] = 0x0fff_fff8;
    b.fat[1] = 0x0fff_ffff;
    let root_raw = b.directory(&root, false);
    let root_cluster = if kind == FatKind::Fat32 {
        b.alloc(&root_raw)
    } else {
        let at = base + (reserved + 2 * fat_sectors) * 512;
        b.image[at..at + root_raw.len()].copy_from_slice(&root_raw);
        0
    };
    // The BPB.
    let bpb = &mut b.image[base..base + 512];
    bpb[11..13].copy_from_slice(&512u16.to_le_bytes());
    bpb[13] = 1;
    bpb[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    bpb[16] = 2;
    bpb[17..19].copy_from_slice(&(root_entries as u16).to_le_bytes());
    if total < 0x10000 {
        bpb[19..21].copy_from_slice(&(total as u16).to_le_bytes());
    } else {
        bpb[32..36].copy_from_slice(&(total as u32).to_le_bytes());
    }
    match kind {
        FatKind::Fat16 => bpb[22..24].copy_from_slice(&(fat_sectors as u16).to_le_bytes()),
        FatKind::Fat32 => {
            bpb[36..40].copy_from_slice(&(fat_sectors as u32).to_le_bytes());
            bpb[44..48].copy_from_slice(&root_cluster.to_le_bytes());
        }
    }
    bpb[510] = 0x55;
    bpb[511] = 0xaa;
    // Both FAT copies.
    for copy in 0..2 {
        let at = base + (reserved + copy * fat_sectors) * 512;
        for (index, value) in b.fat.iter().enumerate() {
            let value = match b.kind {
                FatKind::Fat16 => (*value as u16).to_le_bytes().to_vec(),
                FatKind::Fat32 => value.to_le_bytes().to_vec(),
            };
            let o = at + index * entry_bytes;
            b.image[o..o + entry_bytes].copy_from_slice(&value);
        }
    }
    // The partition table.
    let mut image = b.image;
    match table {
        Table::Mbr => {
            let entry = &mut image[0x1be..0x1ce];
            entry[4] = if kind == FatKind::Fat32 { 0x0c } else { 0x0e };
            entry[8..12].copy_from_slice(&(PART_LBA as u32).to_le_bytes());
            entry[12..16].copy_from_slice(&(total as u32).to_le_bytes());
            // A Linux partition after it, as on the images.
            image[0x1ce + 4] = 0x83;
        }
        Table::Gpt => {
            image[0x1be + 4] = 0xee;
            image[0x1be + 8] = 1;
            image[512..520].copy_from_slice(b"EFI PART");
            image[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
            image[512 + 80..512 + 84].copy_from_slice(&4u32.to_le_bytes());
            image[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
            // A Linux file system entry first, then the basic data one.
            let linux = fat::guid(0x0fc6_3daf, 0x8483, 0x4772, [0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47, 0x7d, 0xe4]);
            image[1024..1040].copy_from_slice(&linux);
            image[1024 + 32..1024 + 40].copy_from_slice(&(PART_LBA + total as u64).to_le_bytes());
            image[1152..1168].copy_from_slice(&fat::GPT_FAT_TYPES[1]);
            image[1152 + 32..1152 + 40].copy_from_slice(&PART_LBA.to_le_bytes());
        }
    }
    image[510] = 0x55;
    image[511] = 0xaa;
    image
}

/// An image on a temporary file, opened read-only as the machine opens it.
struct Disk {
    _file: tempfile::NamedTempFile,
    image: vmlab_disk::raw::RawImage,
}

fn disk(bytes: &[u8]) -> Disk {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    file.flush().unwrap();
    let image = vmlab_disk::raw::RawImage::open(file.path(), true).unwrap();
    Disk { _file: file, image }
}

// ---- Inputs ----------------------------------------------------------------

/// An arm64 image: the header with `text_offset` and `image_size`, then
/// a body.
fn arm64_kernel(text_offset: u64, image_size: u64, body: usize) -> Vec<u8> {
    let mut image = vec![0u8; 64 + body];
    image[8..16].copy_from_slice(&text_offset.to_le_bytes());
    image[16..24].copy_from_slice(&image_size.to_le_bytes());
    image[0x38..0x3c].copy_from_slice(b"ARM\x64");
    for (i, b) in image[64..].iter_mut().enumerate() {
        *b = i as u8;
    }
    image
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn node(name: &str, properties: &[(&str, &[u8])], children: Vec<Node>) -> Node {
    Node {
        name: name.into(),
        properties: properties.iter().map(|(n, v)| (n.to_string(), v.to_vec())).collect(),
        children,
    }
}

fn s(text: &str) -> Vec<u8> {
    let mut v = text.as_bytes().to_vec();
    v.push(0);
    v
}

fn be(cells: &[u32]) -> Vec<u8> {
    cells.iter().flat_map(|c| c.to_be_bytes()).collect()
}

const TREE_ARGS: &str = "coherent_pool=1M 8250.nr_uarts=1 snd_bcm2835.enable_headphones=0";

/// A tree with the parts of `bcm2711-rpi-4-b` that the stage edits, as
/// that tree has them (RM1): its aliases, `/chosen`, the empty `/memory@0`,
/// four spin-table CPUs, the PMU, both UARTs with their `bluetooth`
/// children, the radio's `wifi@1`, and GENET.
fn pi4_tree() -> Vec<u8> {
    let cpu = |n: u32| {
        node(
            &format!("cpu@{n}"),
            &[
                ("device_type", &s("cpu")),
                ("reg", &be(&[n])),
                ("enable-method", &s("spin-table")),
                ("cpu-release-addr", &be(&[0, 0xd8 + 8 * n])),
            ],
            vec![],
        )
    };
    let bluetooth = |status: &str| node("bluetooth", &[("compatible", &s("brcm,bcm43438-bt")), ("status", &s(status))], vec![]);
    let root = node(
        "",
        &[
            ("compatible", b"raspberrypi,4-model-b\0brcm,bcm2711\0"),
            ("#address-cells", &be(&[2])),
            ("#size-cells", &be(&[1])),
        ],
        vec![
            node(
                "aliases",
                &[
                    ("serial0", &s("/soc/serial@7e215040")),
                    ("serial1", &s("/soc/serial@7e201000")),
                    ("ethernet0", &s("/scb/ethernet@7d580000")),
                    ("bluetooth", &s("/soc/serial@7e201000/bluetooth")),
                ],
                vec![],
            ),
            node("chosen", &[("stdout-path", &s("serial0:115200n8")), ("bootargs", &s(TREE_ARGS))], vec![]),
            node(
                "soc",
                &[],
                vec![
                    node("serial@7e201000", &[("compatible", b"arm,pl011\0arm,primecell\0"), ("status", &s("okay"))], vec![bluetooth("okay")]),
                    node("serial@7e215040", &[("compatible", &s("brcm,bcm2835-aux-uart")), ("status", &s("disabled"))], vec![bluetooth("disabled")]),
                    node("mmcnr@7e300000", &[("status", &s("okay"))], vec![node("wifi@1", &[("compatible", &s("brcm,bcm4329-fmac"))], vec![])]),
                ],
            ),
            node("pmu", &[("compatible", b"arm,cortex-a72-pmu\0arm,armv8-pmuv3\0")], vec![]),
            node("cpus", &[("#address-cells", &be(&[1])), ("#size-cells", &be(&[0]))], (0..4).map(cpu).collect()),
            node("scb", &[], vec![node("ethernet@7d580000", &[("compatible", &s("brcm,bcm2711-genet-v5"))], vec![])]),
            node("memory@0", &[("device_type", &s("memory")), ("reg", &[0; 12])], vec![]),
        ],
    );
    Tree { reservations: vec![(0, 0x1000)], root, boot_cpu: 0 }.to_blob()
}

fn board(memory_mib: u64, vcpus: u32) -> Board {
    let low = (memory_mib << 20).min(0xfc00_0000);
    let mut ram = vec![(0, low)];
    if memory_mib << 20 > low {
        ram.push((0x1_0000_0000, (memory_mib << 20) - low));
    }
    let mut seed = [0u8; 72];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = i as u8 + 1;
    }
    Board {
        model: Model::Pi4b,
        memory_mib,
        vcpus,
        revision: 0x00c0_3115,
        serial: 0x1000_0000_7a6b_0001,
        mac: [0xdc, 0xa6, 0x32, 0x7a, 0x6b, 0x01],
        ram,
        seed,
    }
}

/// The boot partition of Raspberry Pi OS Lite as the test makes it: its own
/// `config.txt` and `cmdline.txt`, a gzip kernel and an initramfs.
fn raspios_files(kernel: &[u8], initramfs: &[u8], tree: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![
        ("config.txt".into(), RASPIOS_CONFIG.as_bytes().to_vec()),
        ("cmdline.txt".into(), RASPIOS_CMDLINE.as_bytes().to_vec()),
        ("kernel8.img".into(), kernel.to_vec()),
        ("kernel7l.img".into(), b"32-bit".to_vec()),
        ("initramfs8".into(), initramfs.to_vec()),
        ("bcm2711-rpi-4-b.dtb".into(), tree.to_vec()),
        ("overlays/vc4-kms-v3d.dtbo".into(), b"not applied".to_vec()),
    ]
}

fn image_of(files: &[(String, Vec<u8>)], kind: FatKind, table: Table) -> Vec<u8> {
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    build(&refs, kind, table)
}

fn run(files: &[(String, Vec<u8>)], board: &Board) -> Result<Prepared, Error> {
    let mut d = disk(&image_of(files, FatKind::Fat32, Table::Mbr));
    prepare(&mut d.image, board)
}

fn reg_of(tree: &Tree, path: &str) -> Vec<u32> {
    tree.node(path)
        .and_then(|n| n.property("reg"))
        .unwrap()
        .chunks(4)
        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
        .collect()
}

fn u64_of(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().unwrap())
}

// ---- RF2: the partition and FAT --------------------------------------------

#[test]
fn both_fat_types_read_back_through_both_partition_tables() {
    let big: Vec<u8> = (0..70_000u32).map(|i| (i * 7) as u8).collect();
    let files: Vec<(&str, &[u8])> = vec![
        ("CONFIG.TXT", b"upper"),
        ("cmdline.txt", b"lower short name"),
        ("bcm2711-rpi-4-b.dtb", &big),
        ("a name of more than twenty-six characters.txt", b"three long entries"),
        ("current/vmlinuz", b"in a directory"),
        ("current/overlays/README", b"two deep"),
        ("empty", b""),
    ];
    for kind in [FatKind::Fat16, FatKind::Fat32] {
        for table in [Table::Mbr, Table::Gpt] {
            let mut d = disk(&build(&files, kind, table));
            let mut fat = fat::Fat::open(&mut d.image).unwrap();
            for (path, data) in &files {
                assert_eq!(fat.read_file(path, 1 << 20).unwrap().as_deref(), Some(*data), "{path}");
                // The firmware compares names without case.
                let upper = path.to_ascii_uppercase();
                assert_eq!(fat.read_file(&upper, 1 << 20).unwrap().as_deref(), Some(*data), "{upper}");
            }
            assert_eq!(fat.read_file("config.txt", 1 << 20).unwrap().as_deref(), Some(&b"upper"[..]));
            assert_eq!(fat.read_file("missing.txt", 1 << 20).unwrap(), None);
            assert_eq!(fat.read_file("nodir/file", 1 << 20).unwrap(), None);
            assert_eq!(fat.read_file("current", 1 << 20).unwrap(), None, "a directory is no file");
            let names: Vec<String> = fat.list("").unwrap().into_iter().map(|e| e.name).collect();
            assert!(names.contains(&"cmdline.txt".to_string()), "{names:?}");
            assert!(names.contains(&"a name of more than twenty-six characters.txt".to_string()));
            let sub: Vec<String> = fat.list("current").unwrap().into_iter().map(|e| e.name).collect();
            assert_eq!(sub, ["overlays", "vmlinuz"]);
            assert!(matches!(
                fat.read_file("bcm2711-rpi-4-b.dtb", 1000),
                Err(Error::TooLarge { .. })
            ));
        }
    }
}

#[test]
fn an_image_without_a_fat_partition_is_refused() {
    let mut d = disk(&vec![0u8; 1 << 20]);
    assert!(matches!(fat::Fat::open(&mut d.image), Err(Error::Partition(_))));
    let mut image = vec![0u8; 1 << 20];
    image[0x1be + 4] = 0x83;
    image[0x1be + 8] = 8;
    image[510] = 0x55;
    image[511] = 0xaa;
    let mut d = disk(&image);
    let err = fat::Fat::open(&mut d.image).err().unwrap();
    assert_eq!(err, Error::Partition("the MBR has no FAT partition".into()));
}

// ---- RF3: config.txt -------------------------------------------------------

fn parse(text: &str, files: &[(&str, &str)]) -> (config::Config, Log) {
    let mut log = Log::default();
    let mut read = |name: &str| files.iter().find(|(n, _)| *n == name).map(|(_, t)| t.to_string());
    let config = config::parse(text, &board(2048, 4), &mut read, &mut log);
    (config, log)
}

#[test]
fn every_filter_selects_what_a_pi_4b_reads() {
    let text = "\
gpu_mem=10
[pi3]
gpu_mem=30
[pi3+]
gpu_mem=31
[pi4]
gpu_mem=40
[pi400]
gpu_mem=400
[cm4]
gpu_mem=41
[pi5]
gpu_mem=50
[pi500]
gpu_mem=500
[cm5]
gpu_mem=51
[pi02]
gpu_mem=2
[all]
total_mem=1024
[board-type=0x11]
kernel=type.img
[board-type=0x8]
kernel=pi3.img
[none]
cmdline=none.txt
[all]
[tryboot]
os_prefix=new/
[all]
[pi4]
[tryboot]
enable_uart=0
[all]
[EDID=VSC-TD2220]
framebuffer_width=1
[all]
framebuffer_depth=16
";
    let (config, log) = parse(text, &[]);
    assert_eq!(config.get("gpu_mem"), Some("40"));
    assert_eq!(config.get("total_mem"), Some("1024"));
    assert_eq!(config.get("kernel"), Some("type.img"));
    assert_eq!(config.get("cmdline"), None, "[none]");
    assert_eq!(config.get("os_prefix"), None, "[tryboot] never holds");
    assert_eq!(config.get("enable_uart"), None, "[pi4] and [tryboot] are both needed");
    assert_eq!(config.get("framebuffer_width"), None, "an unknown filter holds nothing");
    assert_eq!(config.get("framebuffer_depth"), Some("16"), "[all] clears it");
    assert!(log.ignored.iter().any(|l| l.contains("[EDID=VSC-TD2220]")), "{log:?}");
}

#[test]
fn include_initramfs_and_ignored_keys() {
    let text = "\
include extra.txt
include missing.txt
initramfs initrd.img followkernel
arm_boost=1
arm_boost=0
dtoverlay=vc4-kms-v3d
dtparam=audio=on
not a setting
";
    let (config, log) = parse(text, &[("extra.txt", "kernel=from-include.img\ninclude extra.txt\n")]);
    assert_eq!(config.get("kernel"), Some("from-include.img"));
    assert_eq!(config.initramfs, Some(("initrd.img".into(), Placement::FollowKernel)));
    let arm_boost = log.ignored.iter().filter(|l| l.contains("arm_boost")).count();
    assert_eq!(arm_boost, 1, "an ignored key is named once: {log:?}");
    assert!(log.ignored.iter().any(|l| l.contains("dtoverlay=vc4-kms-v3d")));
    assert!(log.ignored.iter().any(|l| l.contains("dtparam=audio=on")));
    assert!(log.ignored.iter().any(|l| l.contains("include missing.txt")));
    assert!(log.ignored.iter().any(|l| l.contains("nests deeper")), "a loop of includes ends");
    let (config, _) = parse("initramfs rd 0x2000000\n", &[]);
    assert_eq!(config.initramfs, Some(("rd".into(), Placement::Address(0x200_0000))));
    let (config, _) = parse("initramfs rd\n", &[]);
    assert_eq!(config.initramfs, Some(("rd".into(), Placement::FollowKernel)));
}

/// RU7: the keys of the two images, and what the stage makes of them.
#[test]
fn the_config_txt_of_each_image() {
    let (config, log) = parse(RASPIOS_CONFIG, &[]);
    assert_eq!(config.get("auto_initramfs"), Some("1"));
    assert_eq!(config.get("arm_64bit"), Some("1"));
    assert_eq!(config.get("os_prefix"), None);
    assert_eq!(config.initramfs, None);
    for key in ["camera_auto_detect", "display_auto_detect", "max_framebuffers", "disable_fw_kms_setup", "disable_overscan", "arm_boost"] {
        assert!(log.ignored.iter().any(|l| l.contains(&format!("key {key} "))), "{key}: {log:?}");
    }
    assert!(log.ignored.iter().any(|l| l.contains("dtoverlay=vc4-kms-v3d")));
    // [cm4], [cm5] and [pi5] do not hold on a Pi 4B.
    assert!(!log.ignored.iter().any(|l| l.contains("otg_mode") || l.contains("nospi10") || l.contains("dwc2")), "{log:?}");

    let (config, log) = parse(UBUNTU_CONFIG, &[]);
    assert_eq!(config.get("os_prefix"), Some("current/"), "[tryboot] new/ does not hold");
    assert_eq!(config.get("kernel"), Some("vmlinuz"));
    assert_eq!(config.get("cmdline"), Some("cmdline.txt"));
    assert_eq!(config.get("enable_uart"), Some("1"));
    assert_eq!(config.initramfs, Some(("initrd.img".into(), Placement::FollowKernel)));
    assert!(log.ignored.iter().any(|l| l.contains("dtparam=watchdog=on")));
    // [pi4] holds: its keys are named; [pi3+], [pi02] and [cm4] do not.
    assert!(log.ignored.iter().any(|l| l.contains("key max_framebuffers")));
    assert!(!log.ignored.iter().any(|l| l.contains("cma-128") || l.contains("dr_mode=host")), "{log:?}");
    assert!(UBUNTU_AUTOBOOT.contains("tryboot_a_b=1"));
}

// ---- RF4 to RF6: the whole stage -------------------------------------------

#[test]
fn raspberry_pi_os_boots_its_kernel_initramfs_and_tree() {
    let kernel = arm64_kernel(0, 0x30_0000, 0x1_2345);
    let initramfs: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
    let files = raspios_files(&gzip(&kernel), &initramfs, &pi4_tree());
    for (kind, table) in [(FatKind::Fat32, Table::Mbr), (FatKind::Fat16, Table::Gpt)] {
        let mut d = disk(&image_of(&files, kind, table));
        let p = prepare(&mut d.image, &board(2048, 4)).unwrap();
        // The kernel unpacked at 0x20_0000 + text_offset, the initramfs
        // after the memory the kernel takes, the tree on the next 2 MiB.
        assert_eq!(p.entry, 0x20_0000);
        assert_eq!(p.loads[0], (0x20_0000, kernel.clone()));
        assert_eq!(p.loads[1], (0x50_0000, initramfs.clone()));
        assert_eq!(p.dtb, 0x60_0000);
        assert_eq!(p.loads[2].0, p.dtb);
        assert_eq!(Tree::parse(&p.loads[2].1).unwrap(), p.tree);

        let t = &p.tree;
        let chosen = t.node("/chosen").unwrap();
        let vc_base = (1u64 << 30) - (76 << 20);
        assert_eq!(
            chosen.string("bootargs").unwrap(),
            format!(
                "{TREE_ARGS} vc_mem.mem_base={vc_base:#x} vc_mem.mem_size=0x40000000 {}",
                RASPIOS_CMDLINE.trim().replace("console=serial0,", "console=ttyAMA0,")
            )
        );
        assert_eq!(p.cmdline, chosen.string("bootargs").unwrap());
        assert_eq!(u64_of(chosen.property("linux,initrd-start").unwrap()), 0x50_0000);
        assert_eq!(u64_of(chosen.property("linux,initrd-end").unwrap()), 0x50_0000 + 50_000);
        assert_eq!(chosen.property("kaslr-seed").unwrap(), &board(2048, 4).seed[..8]);
        assert_eq!(chosen.property("rng-seed").unwrap().len(), 64);
        assert_eq!(chosen.string("stdout-path"), Some("serial0:115200n8"));
        assert_eq!(chosen.string("vmlab,agent-uart"), Some("/soc/serial@7e215040"));
        // `/memory@0`: 2 GiB less gpu_mem, two cells of address, one of size.
        assert_eq!(reg_of(t, "/memory@0"), [0, 0, vc_base as u32, 0, 0x4000_0000, 0x4000_0000]);
        assert_eq!(p.arm_memory, (0, vc_base as u32));
        assert_eq!(p.vc_memory, (vc_base as u32, 76 << 20));
        // The identity of the board.
        assert_eq!(t.root.string("serial-number"), Some("100000007a6b0001"));
        assert_eq!(reg_of_prop(t, "/system", "linux,revision"), [0x00c0_3115]);
        assert_eq!(reg_of_prop(t, "/system", "linux,serial"), [0x1000_0000, 0x7a6b_0001]);
        assert_eq!(
            t.node("ethernet0").unwrap().property("local-mac-address"),
            Some(&[0xdc, 0xa6, 0x32, 0x7a, 0x6b, 0x01][..])
        );
        // The stub page reserved once (RK6), the PMU gone (RK2).
        assert_eq!(t.reservations, [(0, 0x1000)]);
        assert!(t.node("/pmu").is_none());
        assert_eq!(t.node("/cpus").unwrap().children.len(), 4);
        // RF6: no radio, the PL011 is serial0 and the mini UART serial1.
        for path in [
            "/soc/serial@7e201000/bluetooth",
            "/soc/serial@7e215040/bluetooth",
            "/soc/mmcnr@7e300000/wifi@1",
            "/soc/mmcnr@7e300000",
        ] {
            assert_eq!(t.node(path).unwrap().string("status"), Some("disabled"), "{path}");
        }
        assert_eq!(t.alias("serial0").as_deref(), Some("/soc/serial@7e201000"));
        assert_eq!(t.alias("serial1").as_deref(), Some("/soc/serial@7e215040"));
        assert_eq!(t.node("serial0").unwrap().string("status"), Some("okay"));
        assert_eq!(t.node("serial1").unwrap().string("status"), Some("okay"));
        // The log names what it honoured and what it ignored.
        assert!(p.log.honoured.iter().any(|l| l == "kernel: kernel8.img"));
        assert!(p.log.honoured.iter().any(|l| l.starts_with("initramfs: initramfs8")));
        assert!(p.log.ignored.iter().any(|l| l.contains("dtoverlay=vc4-kms-v3d")));
    }
}

fn reg_of_prop(tree: &Tree, path: &str, name: &str) -> Vec<u32> {
    tree.node(path)
        .and_then(|n| n.property(name))
        .unwrap()
        .chunks(4)
        .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
        .collect()
}

#[test]
fn ubuntu_boots_from_its_os_prefix() {
    let kernel = arm64_kernel(0, 0, 0x8000);
    let tree = pi4_tree();
    let files: Vec<(String, Vec<u8>)> = vec![
        ("config.txt".into(), UBUNTU_CONFIG.as_bytes().to_vec()),
        ("autoboot.txt".into(), UBUNTU_AUTOBOOT.as_bytes().to_vec()),
        ("current/vmlinuz".into(), gzip(&kernel)),
        ("current/initrd.img".into(), b"initrd".to_vec()),
        ("current/cmdline.txt".into(), UBUNTU_CMDLINE.as_bytes().to_vec()),
        ("current/bcm2711-rpi-4-b.dtb".into(), tree.clone()),
        ("new/vmlinuz".into(), b"the tryboot set".to_vec()),
    ];
    let p = run(&files, &board(4096, 4)).unwrap();
    assert_eq!(p.loads[0], (0x20_0000, kernel.clone()));
    // `image_size` 0: the kernel takes its file's size.
    let initrd_at = (0x20_0000 + kernel.len() as u64).next_multiple_of(0x1000);
    assert_eq!(p.loads[1], (initrd_at, b"initrd".to_vec()));
    assert!(
        p.cmdline.ends_with(&UBUNTU_CMDLINE.trim().replace("serial0", "ttyAMA0")),
        "{}",
        p.cmdline
    );
    assert!(p.cmdline.contains("panic=10"));
    assert_eq!(p.enable_uart, Some(true));
    // 4 GiB: the first gigabyte less gpu_mem, then up to the peripherals,
    // then the rest above 4 GiB.
    let vc_base = (1u32 << 30) - (76 << 20);
    assert_eq!(
        reg_of(&p.tree, "/memory@0"),
        [0, 0, vc_base, 0, 0x4000_0000, 0xbc00_0000, 1, 0, 0x0400_0000]
    );
    // Without os_prefix the same partition has no kernel8.img.
    let mut no_prefix = files.clone();
    no_prefix[0].1 = b"arm_64bit=1\n".to_vec();
    let err = run(&no_prefix, &board(4096, 4)).unwrap_err();
    assert_eq!(err, Error::Kernel("the boot partition has no 64-bit kernel kernel8.img".into()));
}

#[test]
fn a_32_bit_kernel_is_refused_by_its_name() {
    let tree = pi4_tree();
    let files = |config: &str, kernels: &[(&str, &[u8])]| {
        let mut f: Vec<(String, Vec<u8>)> = vec![
            ("config.txt".into(), config.as_bytes().to_vec()),
            ("bcm2711-rpi-4-b.dtb".into(), tree.clone()),
        ];
        f.extend(kernels.iter().map(|(n, d)| (n.to_string(), d.to_vec())));
        f
    };
    let arm32 = vec![0u8; 0x100];
    let err = run(&files("", &[("kernel7l.img", &arm32)]), &board(2048, 4)).unwrap_err();
    assert_eq!(
        err,
        Error::Kernel(
            "the boot partition has no 64-bit kernel kernel8.img: kernel7l.img is a 32-bit \
             kernel, which does not run here"
                .into()
        )
    );
    let err = run(&files("kernel=zImage\n", &[("zImage", &arm32)]), &board(2048, 4)).unwrap_err();
    assert_eq!(err, Error::Kernel("zImage is no arm64 image: a 32-bit kernel does not run here".into()));
    let err = run(&files("kernel=gz.img\n", &[("gz.img", &gzip(&arm32))]), &board(2048, 4)).unwrap_err();
    assert_eq!(err, Error::Kernel("gz.img is no arm64 image: a 32-bit kernel does not run here".into()));
    let k = arm64_kernel(0, 0, 16);
    let err = run(&files("arm_64bit=0\n", &[("kernel8.img", &k)]), &board(2048, 4)).unwrap_err();
    assert!(matches!(err, Error::Kernel(m) if m.contains("arm_64bit=0")));
}

#[test]
fn without_config_txt_the_defaults_apply() {
    let kernel = arm64_kernel(0x8_0000, 0, 0x100);
    let files: Vec<(String, Vec<u8>)> = vec![
        ("kernel8.img".into(), kernel.clone()),
        ("initramfs8".into(), b"not loaded".to_vec()),
        ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
    ];
    let p = run(&files, &board(1024, 4)).unwrap();
    // A plain image at 0x20_0000 + its text_offset; no auto_initramfs, no
    // initramfs; no cmdline.txt.
    assert_eq!(p.loads.len(), 2);
    assert_eq!(p.loads[0], (0x28_0000, kernel));
    assert!(p.log.honoured.iter().any(|l| l.contains("config.txt: absent")));
    assert!(p.log.ignored.iter().any(|l| l.contains("no cmdline.txt")));
    assert!(p.tree.node("/chosen").unwrap().property("linux,initrd-start").is_none());
    // 1 GiB: one region.
    assert_eq!(reg_of(&p.tree, "/memory@0"), [0, 0, (1 << 30) - (76 << 20)]);
}

#[test]
fn memory_keys_and_the_command_line_tags() {
    let files = |config: &str| -> Vec<(String, Vec<u8>)> {
        vec![
            ("config.txt".into(), config.as_bytes().to_vec()),
            ("kernel8.img".into(), arm64_kernel(0, 0, 0x100)),
            ("cmdline.txt".into(), b"root=/dev/mmcblk0p2\nsecond line is not read\n".to_vec()),
            ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
            ("my.dtb".into(), pi4_tree()),
            ("consoles.txt".into(), b"console=serial1 console=serial0,115200 console=tty1 console=serial2".to_vec()),
        ]
    };
    let p = run(&files("gpu_mem=128\ngpu_mem_1024=32\ntotal_mem=1024\n"), &board(8192, 4)).unwrap();
    let vc_base = (1u32 << 30) - (32 << 20);
    assert_eq!(reg_of(&p.tree, "/memory@0"), [0, 0, vc_base]);
    assert_eq!(p.vc_memory, (vc_base, 32 << 20));
    let p = run(&files("gpu_mem=128\n"), &board(8192, 4)).unwrap();
    assert_eq!(
        reg_of(&p.tree, "/memory@0"),
        [
            0, 0, (1 << 30) - (128 << 20),
            0, 0x4000_0000, 0xbc00_0000,
            // One size cell holds no more than 2 GiB a region.
            1, 0, 0x8000_0000,
            1, 0x8000_0000, 0x8000_0000,
            2, 0, 0x0400_0000,
        ]
    );
    let p = run(&files("cmdline=consoles.txt\n"), &board(2048, 4)).unwrap();
    assert!(
        p.cmdline.ends_with("console=ttyS0 console=ttyAMA0,115200 console=tty1 console=serial2"),
        "{}",
        p.cmdline
    );
    let p = run(&files("disable_commandline_tags=1\n"), &board(2048, 4)).unwrap();
    assert_eq!(p.cmdline, format!("{TREE_ARGS} root=/dev/mmcblk0p2"));
    let p = run(
        &files("framebuffer_width=1280\nframebuffer_height=720\nframebuffer_depth=32\ncmdline=nothing.txt\n"),
        &board(2048, 4),
    )
    .unwrap();
    assert_eq!(p.framebuffer, (Some(1280), Some(720), Some(32)));
    assert!(p.cmdline.contains("bcm2708_fb.fbwidth=1280 bcm2708_fb.fbheight=720 vc_mem"), "{}", p.cmdline);
    assert!(!p.cmdline.contains("root="));
    let p = run(&files("device_tree=my.dtb\n"), &board(2048, 4)).unwrap();
    assert!(p.log.honoured.iter().any(|l| l == "device tree: my.dtb"));
    let err = run(&files("device_tree=gone.dtb\n"), &board(2048, 4)).unwrap_err();
    assert_eq!(err, Error::NotFound("gone.dtb".into()));
}

#[test]
fn cpus_without_a_vcpu_leave_the_tree() {
    let files = raspios_files(&arm64_kernel(0, 0, 0x100), b"rd", &pi4_tree());
    let p = run(&files, &board(2048, 2)).unwrap();
    let cpus: Vec<&str> = p.tree.node("/cpus").unwrap().children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(cpus, ["cpu@0", "cpu@1"]);
}

#[test]
fn an_initramfs_on_the_kernel_is_refused_and_a_missing_one_named() {
    let files = |config: &str| -> Vec<(String, Vec<u8>)> {
        vec![
            ("config.txt".into(), config.as_bytes().to_vec()),
            ("kernel8.img".into(), arm64_kernel(0, 0x10_0000, 0x100)),
            ("rd".into(), b"ramdisk".to_vec()),
            ("bcm2711-rpi-4-b.dtb".into(), pi4_tree()),
        ]
    };
    let err = run(&files("initramfs rd 0x280000\n"), &board(2048, 4)).unwrap_err();
    assert!(matches!(err, Error::Layout(_)), "{err:?}");
    let p = run(&files("initramfs rd 0x1000000\n"), &board(2048, 4)).unwrap();
    assert_eq!(p.loads[1], (0x100_0000, b"ramdisk".to_vec()));
    assert_eq!(p.dtb, 0x120_0000);
    let err = run(&files("initramfs gone followkernel\n"), &board(2048, 4)).unwrap_err();
    assert!(matches!(err, Error::NotFound(m) if m.starts_with("gone")));
}

#[test]
fn a_tree_reads_back_as_it_was_written() {
    let blob = pi4_tree();
    let tree = Tree::parse(&blob).unwrap();
    assert_eq!(tree.to_blob(), blob);
    assert!(Tree::parse(&blob[..20]).is_err());
}
