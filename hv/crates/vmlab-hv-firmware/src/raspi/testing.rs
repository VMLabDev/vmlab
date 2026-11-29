//! Boot partitions and device trees that tests build: a FAT16 or FAT32
//! file system in one partition of an MBR or a GPT table, and a tree with
//! the parts of `bcm2711-rpi-4-b` that the firmware stage edits. The tests
//! of this crate and of the machine (`vmlab-hv-vmm`, RF9) use them; no
//! product code does.

use std::collections::BTreeMap;

use super::fat;
use super::tree::{Node, Tree};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FatKind {
    Fat16,
    Fat32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Table {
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
            Some((dir, rest)) => self
                .dirs
                .entry(dir.to_string())
                .or_default()
                .add(rest, data),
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
    };
    if !fits(base, 8) || !(ext.is_empty() || fits(ext, 3)) {
        return None;
    }
    let case = |s: &str| -> Option<bool> {
        let lower = s.bytes().any(|b| b.is_ascii_lowercase());
        let upper = s.bytes().any(|b| b.is_ascii_uppercase());
        if lower && upper { None } else { Some(lower) }
    };
    let flags = (if case(base)? { 0x08 } else { 0 })
        | (if !ext.is_empty() && case(ext)? {
            0x10
        } else {
            0
        });
    let mut out = [b' '; 11];
    out[..base.len()].copy_from_slice(base.to_ascii_uppercase().as_bytes());
    out[8..8 + ext.len()].copy_from_slice(ext.to_ascii_uppercase().as_bytes());
    Some((out, flags))
}

fn checksum(name: &[u8; 11]) -> u8 {
    name.iter()
        .fold(0u8, |sum, b| sum.rotate_right(1).wrapping_add(*b))
}

/// The 32-byte entries of one name: long name entries, then the short one.
fn name_entries(
    name: &str,
    serial: &mut u32,
    attributes: u8,
    cluster: u32,
    size: u32,
) -> Vec<[u8; 32]> {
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
                let mut chunk: Vec<u16> =
                    units[(order - 1) * 13..].iter().take(13).copied().collect();
                if chunk.len() < 13 {
                    chunk.push(0);
                }
                chunk.resize(13, 0xffff);
                let slots: Vec<usize> = (0..5)
                    .map(|i| 1 + 2 * i)
                    .chain((0..6).map(|i| 14 + 2 * i))
                    .chain((0..2).map(|i| 28 + 2 * i))
                    .collect();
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
            self.fat[cluster as usize] = if n + 1 == count {
                0x0fff_ffff
            } else {
                cluster + 1
            };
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
pub fn build(files: &[(&str, &[u8])], kind: FatKind, table: Table) -> Vec<u8> {
    let mut root = Dir::default();
    for (path, data) in files {
        root.add(path, data);
    }
    let payload: usize = files.iter().map(|(_, d)| d.len().div_ceil(512) + 4).sum();
    let min_clusters = if kind == FatKind::Fat32 {
        66_000
    } else {
        5_000
    };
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
            let linux = fat::guid(
                0x0fc6_3daf,
                0x8483,
                0x4772,
                [0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47, 0x7d, 0xe4],
            );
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

fn node(name: &str, properties: &[(&str, &[u8])], children: Vec<Node>) -> Node {
    Node {
        name: name.into(),
        properties: properties
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_vec()))
            .collect(),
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

pub const TREE_ARGS: &str = "coherent_pool=1M 8250.nr_uarts=1 snd_bcm2835.enable_headphones=0";

/// A tree with the parts of `bcm2711-rpi-4-b` that the stage edits, as
/// that tree has them (RM1): its aliases, `/chosen`, the empty `/memory@0`,
/// four spin-table CPUs, the PMU, both UARTs with their `bluetooth`
/// children, the radio's `wifi@1`, GENET, and the two USB hosts of the SoC
/// that `otg_mode` chooses between on a CM4, both disabled as in
/// `bcm2711-rpi-cm4` (RC7).
pub fn pi4_tree() -> Vec<u8> {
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
    let bluetooth = |status: &str| {
        node(
            "bluetooth",
            &[
                ("compatible", &s("brcm,bcm43438-bt")),
                ("status", &s(status)),
            ],
            vec![],
        )
    };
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
            node(
                "chosen",
                &[
                    ("stdout-path", &s("serial0:115200n8")),
                    ("bootargs", &s(TREE_ARGS)),
                ],
                vec![],
            ),
            node(
                "soc",
                &[],
                vec![
                    node(
                        "serial@7e201000",
                        &[
                            ("compatible", b"arm,pl011\0arm,primecell\0"),
                            ("status", &s("okay")),
                        ],
                        vec![bluetooth("okay")],
                    ),
                    node(
                        "serial@7e215040",
                        &[
                            ("compatible", &s("brcm,bcm2835-aux-uart")),
                            ("status", &s("disabled")),
                        ],
                        vec![bluetooth("disabled")],
                    ),
                    node(
                        "usb@7e980000",
                        &[
                            ("compatible", &s("brcm,bcm2708-usb")),
                            ("status", &s("disabled")),
                        ],
                        vec![],
                    ),
                    node(
                        "mmcnr@7e300000",
                        &[("status", &s("okay"))],
                        vec![node(
                            "wifi@1",
                            &[("compatible", &s("brcm,bcm4329-fmac"))],
                            vec![],
                        )],
                    ),
                ],
            ),
            node(
                "pmu",
                &[("compatible", b"arm,cortex-a72-pmu\0arm,armv8-pmuv3\0")],
                vec![],
            ),
            node(
                "cpus",
                &[("#address-cells", &be(&[1])), ("#size-cells", &be(&[0]))],
                (0..4).map(cpu).collect(),
            ),
            node(
                "scb",
                &[],
                vec![
                    node(
                        "ethernet@7d580000",
                        &[("compatible", &s("brcm,bcm2711-genet-v5"))],
                        vec![],
                    ),
                    node(
                        "xhci@7e9c0000",
                        &[
                            ("compatible", &s("generic-xhci")),
                            ("status", &s("disabled")),
                        ],
                        vec![],
                    ),
                ],
            ),
            node(
                "memory@0",
                &[("device_type", &s("memory")), ("reg", &[0; 12])],
                vec![],
            ),
        ],
    );
    Tree {
        reservations: vec![(0, 0x1000)],
        root,
        boot_cpu: 0,
    }
    .to_blob()
}
