//! The GUID partition table around a container (AW1), and its reader.
//!
//! Source: the UEFI specification 2.10, section 5.3 (the GPT disk layout)
//! and 5.2.3 (the protective MBR), for the layout and the CRC32 of the
//! header and of the entry array; the APFS partition type
//! `7C3457EF-0000-11AA-AA11-00306543ECAC` from the reference, which names
//! it for a container's partition (O29 names what it leaves out). The
//! disk is a protective MBR at LBA 0, the primary header at LBA 1 and its
//! 128 entries of 128 bytes from LBA 2, the backup entries and the backup
//! header at the end. The one partition starts at a multiple of the
//! container's block size, and holds the container.

use super::super::Source;
use super::{Image, put16, put32, put64};

pub mod fuzzing;

/// The rules the reader refuses by, each from section 5.3 of the UEFI
/// specification.
pub mod rules {
    pub const SECTOR_SIZE: &str = "gpt-sector-size";
    pub const IMAGE_SIZE: &str = "gpt-image-size";
    pub const ENTRY_COUNT: &str = "gpt-entry-count";
    pub const ENTRY_SIZE: &str = "gpt-entry-size";
    pub const LBA_RANGE: &str = "gpt-lba-range";
    pub const PROTECTIVE_MBR: &str = "gpt-protective-mbr";
    pub const SIGNATURE: &str = "gpt-signature";
    pub const HEADER_CRC: &str = "gpt-header-crc";
    pub const ENTRIES_CRC: &str = "gpt-entries-crc";
    pub const MY_LBA: &str = "gpt-my-lba";
    pub const BACKUP: &str = "gpt-backup";
    pub const PARTITION: &str = "gpt-partition";
}

/// The APFS partition type (the reference), as GPT stores a GUID:
/// the first three fields little-endian.
pub const APFS_TYPE: [u8; 16] = guid(
    0x7c34_57ef,
    0x0000,
    0x11aa,
    [0xaa, 0x11, 0x00, 0x30, 0x65, 0x43, 0xec, 0xac],
);

/// The partition type of the iSC container, the small APFS container at
/// the side of the main one on the disk of an Apple silicon Mac (the
/// Asahi Linux documentation of the partition layout, and the type's entry
/// in the tables of gdisk), stored as [`APFS_TYPE`] is.
pub const ISC_TYPE: [u8; 16] = guid(
    0x6964_6961,
    0x6700,
    0x11aa,
    [0xaa, 0x11, 0x00, 0x30, 0x65, 0x43, 0xec, 0xac],
);

pub const ENTRY_COUNT: u32 = 128;
pub const ENTRY_LEN: u32 = 128;
pub const HEADER_LEN: u32 = 92;
pub const REVISION: u32 = 0x0001_0000;

/// A GUID's bytes as GPT stores them.
pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

/// What the disk is.
#[derive(Clone, Debug)]
pub struct DiskSpec {
    /// The logical block size of the disk: 512, or 4096 as the ANS2's
    /// namespace has.
    pub sector: u32,
    /// The disk's size in bytes, a multiple of the sector.
    pub size: u64,
    pub disk_guid: [u8; 16],
    pub partition_guid: [u8; 16],
    /// The partition's name, at most 36 UTF-16 units.
    pub name: String,
}

/// A partition as the reader finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    pub type_guid: [u8; 16],
    pub guid: [u8; 16],
    pub first_lba: u64,
    pub last_lba: u64,
    pub attributes: u64,
    pub name: String,
}

impl Partition {
    pub fn offset(&self, sector: u32) -> u64 {
        self.first_lba * u64::from(sector)
    }

    pub fn len(&self, sector: u32) -> u64 {
        (self.last_lba + 1 - self.first_lba) * u64::from(sector)
    }

    pub fn is_empty(&self) -> bool {
        self.last_lba < self.first_lba
    }
}

fn entry_sectors(sector: u32) -> u64 {
    u64::from(ENTRY_COUNT * ENTRY_LEN).div_ceil(u64::from(sector))
}

/// The first sector of the one partition: the first usable sector, past
/// the protective MBR, the header and the entry array, rounded up to the
/// container's block size.
fn first_sector(sector: u32, block_size: u32) -> u64 {
    let s = u64::from(sector);
    let first_usable = 2 + entry_sectors(sector);
    let align = u64::from(block_size).max(s);
    (first_usable * s).next_multiple_of(align) / s
}

/// A second partition, which [`compose_with`] puts at the end of the
/// disk: its type, its identifier, its name and what it holds.
pub struct Second<'a> {
    pub type_guid: [u8; 16],
    pub guid: [u8; 16],
    /// At most 36 UTF-16 units.
    pub name: &'a str,
    /// Its size is the partition's: whole sectors and whole blocks.
    pub content: &'a Image,
}

/// The room a disk of `size` bytes with sectors of `sector` bytes leaves
/// for the container of [`compose`]: the bytes from the partition's start
/// to the last usable sector, in whole blocks of `block_size`.
pub fn room(sector: u32, size: u64, block_size: u32) -> Result<u64, String> {
    Ok(layout(sector, size, block_size, 0)?.0)
}

/// [`room`] on a disk whose end holds a second partition of `second`
/// bytes ([`compose_with`]).
pub fn room_with(sector: u32, size: u64, block_size: u32, second: u64) -> Result<u64, String> {
    Ok(layout(sector, size, block_size, second)?.0)
}

/// The room of the first partition in bytes, and the byte offset of a
/// second partition of `second` bytes at the end of the disk: it starts
/// on a block, and the first partition ends where it starts.
fn layout(sector: u32, size: u64, block_size: u32, second: u64) -> Result<(u64, u64), String> {
    let s = u64::from(sector);
    let total = size / s;
    let last_usable = total
        .checked_sub(2 + entry_sectors(sector))
        .ok_or_else(|| format!("a disk of {total} sectors"))?;
    let first = first_sector(sector, block_size) * s;
    let align = u64::from(block_size).max(s);
    let end = ((last_usable + 1) * s)
        .checked_sub(second)
        .ok_or_else(|| format!("a disk of {total} sectors has no room for {second} bytes"))?
        / align
        * align;
    let bytes = end
        .checked_sub(first)
        .ok_or_else(|| format!("a disk of {total} sectors has no room for a partition"))?;
    Ok((bytes / u64::from(block_size) * u64::from(block_size), end))
}

/// A disk with one APFS partition that holds `container`, whose block
/// size is `block_size`: the disk, and the byte offset of the container.
pub fn compose(
    spec: &DiskSpec,
    container: &Image,
    block_size: u32,
) -> Result<(Image, u64), String> {
    Ok(compose_with(spec, container, block_size, None)?.0)
}

/// [`compose`] with a second partition at the end of the disk: the disk,
/// the byte offset of the container, and that of the second partition's
/// content (zero without one).
pub fn compose_with(
    spec: &DiskSpec,
    container: &Image,
    block_size: u32,
    second: Option<&Second<'_>>,
) -> Result<((Image, u64), u64), String> {
    let s = u64::from(spec.sector);
    if !(spec.sector == 512 || spec.sector == 4096) {
        return Err(format!("a sector of {} bytes", spec.sector));
    }
    if !spec.size.is_multiple_of(s) || !container.size.is_multiple_of(s) {
        return Err(format!(
            "a disk of {} bytes or a container of {} bytes is not whole sectors of {s}",
            spec.size, container.size
        ));
    }
    let name: Vec<u16> = spec.name.encode_utf16().collect();
    if name.len() > 36 {
        return Err(format!("a partition name of {} UTF-16 units", name.len()));
    }
    let total = spec.size / s;
    let table = entry_sectors(spec.sector);
    let first_usable = 2 + table;
    let last_usable = total
        .checked_sub(2 + table)
        .ok_or_else(|| format!("a disk of {total} sectors"))?;
    let first = first_sector(spec.sector, block_size);
    let last = first + container.size / s - 1;
    let second_len = second.map_or(0, |p| p.content.size);
    if !second_len.is_multiple_of(s) || !second_len.is_multiple_of(u64::from(block_size)) {
        return Err(format!(
            "a second partition of {second_len} bytes is not whole sectors and blocks"
        ));
    }
    let (room, second_at) = layout(spec.sector, spec.size, block_size, second_len)?;
    if container.size == 0 || last > last_usable || container.size > room {
        return Err(format!(
            "a container of {} bytes from sector {first} does not fit a disk of {total} sectors",
            container.size
        ));
    }

    let mut entries = vec![0u8; (ENTRY_COUNT * ENTRY_LEN) as usize];
    entries[..16].copy_from_slice(&APFS_TYPE);
    entries[16..32].copy_from_slice(&spec.partition_guid);
    put64(&mut entries, 32, first);
    put64(&mut entries, 40, last);
    for (i, u) in name.iter().enumerate() {
        put16(&mut entries, 56 + 2 * i, *u);
    }
    if let Some(p) = second {
        let name: Vec<u16> = p.name.encode_utf16().collect();
        if name.len() > 36 || second_len == 0 {
            return Err(format!(
                "a second partition of {second_len} bytes with a name of {} UTF-16 units",
                name.len()
            ));
        }
        let e = ENTRY_LEN as usize;
        entries[e..e + 16].copy_from_slice(&p.type_guid);
        entries[e + 16..e + 32].copy_from_slice(&p.guid);
        put64(&mut entries, e + 32, second_at / s);
        put64(&mut entries, e + 40, (second_at + second_len) / s - 1);
        for (i, u) in name.iter().enumerate() {
            put16(&mut entries, e + 56 + 2 * i, *u);
        }
    }
    let entries_crc = crc32(&entries);
    let header = |my: u64, alternate: u64, entries_lba: u64| {
        let mut h = vec![0u8; spec.sector as usize];
        h[..8].copy_from_slice(b"EFI PART");
        put32(&mut h, 8, REVISION);
        put32(&mut h, 12, HEADER_LEN);
        put64(&mut h, 24, my);
        put64(&mut h, 32, alternate);
        put64(&mut h, 40, first_usable);
        put64(&mut h, 48, last_usable);
        h[56..72].copy_from_slice(&spec.disk_guid);
        put64(&mut h, 72, entries_lba);
        put32(&mut h, 80, ENTRY_COUNT);
        put32(&mut h, 84, ENTRY_LEN);
        put32(&mut h, 88, entries_crc);
        let crc = crc32(&h[..HEADER_LEN as usize]);
        put32(&mut h, 16, crc);
        h
    };

    let mut mbr = vec![0u8; spec.sector as usize];
    // One partition of type 0xEE from LBA 1 over the disk, or 0xFFFFFFFF
    // sectors when the disk is larger (section 5.2.3).
    let p = 0x1be;
    mbr[p + 1..p + 4].copy_from_slice(&[0x00, 0x02, 0x00]);
    mbr[p + 4] = 0xee;
    mbr[p + 5..p + 8].copy_from_slice(&[0xff, 0xff, 0xff]);
    put32(&mut mbr, p + 8, 1);
    put32(&mut mbr, p + 12, (total - 1).min(0xffff_ffff) as u32);
    mbr[510] = 0x55;
    mbr[511] = 0xaa;

    let mut disk = Image::new(spec.size);
    disk.put(0, mbr);
    disk.put(s, header(1, total - 1, 2));
    disk.put(2 * s, entries.clone());
    let backup_entries = total - 1 - table;
    disk.put(backup_entries * s, entries);
    disk.put((total - 1) * s, header(total - 1, 1, backup_entries));
    let offset = first * s;
    for (at, bytes) in &container.pieces {
        disk.put(offset + at, bytes.clone());
    }
    if let Some(p) = second {
        for (at, bytes) in &p.content.pieces {
            disk.put(second_at + at, bytes.clone());
        }
    }
    Ok(((disk, offset), if second.is_some() { second_at } else { 0 }))
}

fn fail(rule: &str, detail: impl Into<String>) -> String {
    format!("[{rule}] {}", detail.into())
}

fn read(src: &dyn Source, lba: u64, sector: u64, len: u64) -> Result<Vec<u8>, String> {
    let at = lba
        .checked_mul(sector)
        .filter(|at| at.checked_add(len).is_some_and(|end| end <= src.size()))
        .ok_or_else(|| fail(rules::LBA_RANGE, format!("{len} bytes at LBA {lba}")))?;
    let mut b = vec![0u8; usize::try_from(len).map_err(|_| "a read too large")?];
    src.read_at(at, &mut b)?;
    Ok(b)
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn le64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

/// One header and its entry array, checked: the header's fields after
/// `my_lba`, and the entries.
fn header_at(src: &dyn Source, sector: u32, lba: u64) -> Result<(Vec<u8>, Vec<u8>), String> {
    let s = u64::from(sector);
    let h = read(src, lba, s, s)?;
    if &h[..8] != b"EFI PART" {
        return Err(fail(rules::SIGNATURE, format!("no header at LBA {lba}")));
    }
    let len = le32(&h, 12);
    if !(HEADER_LEN..=sector).contains(&len) {
        return Err(fail(rules::SIGNATURE, format!("a header of {len} bytes")));
    }
    let mut copy = h[..len as usize].to_vec();
    copy[16..20].fill(0);
    if crc32(&copy) != le32(&h, 16) {
        return Err(fail(rules::HEADER_CRC, format!("the header at LBA {lba}")));
    }
    if le64(&h, 24) != lba {
        return Err(fail(
            rules::MY_LBA,
            format!("the header at LBA {lba} names LBA {}", le64(&h, 24)),
        ));
    }
    let total = src.size() / s;
    let alternate = le64(&h, 32);
    let first = le64(&h, 40);
    let last = le64(&h, 48);
    if alternate >= total || first > last || last >= total {
        return Err(fail(
            rules::LBA_RANGE,
            format!("alternate {alternate}, usable {first} to {last} on {total} sectors"),
        ));
    }
    let count = u64::from(le32(&h, 80));
    let size = u64::from(le32(&h, 84));
    if !(1..=4096).contains(&count) {
        return Err(fail(rules::ENTRY_COUNT, format!("{count} entries")));
    }
    if !(128..=4096).contains(&size) || !size.is_power_of_two() {
        return Err(fail(rules::ENTRY_SIZE, format!("entries of {size} bytes")));
    }
    // Both factors are at most 4096, so the array is at most 16 MiB.
    let entries = read(src, le64(&h, 72), s, count * size)?;
    if crc32(&entries) != le32(&h, 88) {
        return Err(fail(
            rules::ENTRIES_CRC,
            format!("the entries of the header at LBA {lba}"),
        ));
    }
    Ok((h, entries))
}

/// The partitions of the disk in `src`, read and checked: the protective
/// MBR, both headers and both entry arrays with their CRC32, and each
/// partition inside the usable sectors, none overlapping another.
pub fn partitions(src: &dyn Source, sector: u32) -> Result<Vec<Partition>, String> {
    let s = u64::from(sector);
    if !matches!(sector, 512 | 4096) {
        return Err(fail(rules::SECTOR_SIZE, format!("{sector} bytes")));
    }
    let last = (src.size() / s).checked_sub(1).ok_or_else(|| {
        fail(
            rules::IMAGE_SIZE,
            format!("less than one sector of {s} bytes"),
        )
    })?;
    let mbr = read(src, 0, s, s)?;
    if mbr[510..512] != [0x55, 0xaa] || !(0..4).any(|i| mbr[0x1be + 16 * i + 4] == 0xee) {
        return Err(fail(rules::PROTECTIVE_MBR, "LBA 0 is not a protective MBR"));
    }
    let (primary, entries) = header_at(src, sector, 1)?;
    let alternate = le64(&primary, 32);
    if alternate != last {
        return Err(fail(
            rules::BACKUP,
            format!("the backup header is at LBA {alternate}, not the last, {last}"),
        ));
    }
    let (backup, backup_entries) = header_at(src, sector, alternate)?;
    let same =
        |a: &[u8], b: &[u8]| a[40..72] == b[40..72] && a[80..92] == b[80..92] && le64(b, 32) == 1;
    if !same(&primary, &backup) || entries != backup_entries {
        return Err(fail(
            rules::BACKUP,
            "the backup header or its entries differ from the primary",
        ));
    }
    let (first_usable, last_usable) = (le64(&primary, 40), le64(&primary, 48));
    let size = le32(&primary, 84) as usize;
    let mut found: Vec<Partition> = Vec::new();
    for e in entries.chunks(size) {
        if e[..16] == [0; 16] {
            continue;
        }
        let name: Vec<u16> = e[56..128]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|u| *u != 0)
            .collect();
        let p = Partition {
            type_guid: e[..16].try_into().unwrap_or([0; 16]),
            guid: e[16..32].try_into().unwrap_or([0; 16]),
            first_lba: le64(e, 32),
            last_lba: le64(e, 40),
            attributes: le64(e, 48),
            name: String::from_utf16_lossy(&name),
        };
        if p.first_lba < first_usable || p.last_lba > last_usable || p.is_empty() {
            return Err(fail(
                rules::PARTITION,
                format!(
                    "sectors {} to {} outside {first_usable} to {last_usable}",
                    p.first_lba, p.last_lba
                ),
            ));
        }
        if found
            .iter()
            .any(|q| q.first_lba <= p.last_lba && p.first_lba <= q.last_lba)
        {
            return Err(fail(
                rules::PARTITION,
                format!("sectors {} to {} overlap another", p.first_lba, p.last_lba),
            ));
        }
        found.push(p);
    }
    Ok(found)
}
