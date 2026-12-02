//! The boot partition of an SD card image (phase raspi, RF2): the first FAT
//! partition of an MBR or a GPT table, read with a read-only FAT12, FAT16
//! and FAT32 reader that knows long file names.
//!
//! The reader is our own and not the `fatfs` crate: the firmware stage only
//! finds a file by its path and reads it, the image is never written, and
//! `fatfs` 0.3 asks for storage that is `Read + Write + Seek` and brings a
//! writer, a formatter and a time source that this stage has no use for.
//! The reader is about 300 lines over `DiskImage::read_at`.
//!
//! Sources read: the Microsoft "FAT32 File System Specification" (FAT:
//! General Overview of On-Disk Format, 1.03) for the BPB, the count of
//! clusters that decides the FAT type, the directory entry and the long name
//! entries with their checksum; the UEFI specification, chapter 5, for the
//! protective MBR, the GPT header and its partition entries.

use vmlab_disk::DiskImage;

use super::Error;

const SECTOR: u64 = 512;
/// The GPT partition types that hold a FAT file system: the EFI system
/// partition and Microsoft basic data, as they are stored on disk.
pub(crate) const GPT_FAT_TYPES: [[u8; 16]; 2] = [
    guid(
        0xc12a_7328,
        0xf81f,
        0x11d2,
        [0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b],
    ),
    guid(
        0xebd0_a0a2,
        0xb9e5,
        0x4433,
        [0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7],
    ),
];
/// The MBR partition types of FAT: FAT12, FAT16 below 32 MiB, FAT16, FAT32
/// with CHS, FAT32 with LBA, FAT16 with LBA.
const MBR_FAT_TYPES: [u8; 6] = [0x01, 0x04, 0x06, 0x0b, 0x0c, 0x0e];
/// The largest directory that is read, in bytes.
const MAX_DIRECTORY: u64 = 4 << 20;
/// The most directories a path walks through. A directory entry can name
/// its own directory, and a path from `config.txt` can be a megabyte of
/// `a/a/a/...` over it: without the bound each part reads a directory again.
const MAX_PATH_PARTS: usize = 32;

/// `sector * SECTOR`, refused where it passes the last byte of a `u64`. The
/// sector comes from a partition table the guest can write.
fn sector_bytes(sector: u64, what: &str) -> Result<u64, Error> {
    sector
        .checked_mul(SECTOR)
        .ok_or_else(|| Error::Partition(format!("{what} at sector {sector:#x} is past any image")))
}

/// `a + b` for offsets on the image, refused on an overflow.
fn offset_add(a: u64, b: u64) -> Result<u64, Error> {
    a.checked_add(b)
        .ok_or_else(|| Error::Fat(format!("the offset {a:#x} + {b:#x} is past any image")))
}

pub(crate) const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

fn read(disk: &mut dyn DiskImage, offset: u64, len: usize) -> Result<Vec<u8>, Error> {
    if offset
        .checked_add(len as u64)
        .is_none_or(|end| end > disk.size())
    {
        return Err(Error::Partition(format!(
            "a read of {len} bytes at {offset:#x} is past the end of the image"
        )));
    }
    // Allocated after the check: a hostile length never gets its buffer.
    let mut buf = vec![0; len];
    disk.read_at(offset, &mut buf)
        .map_err(|e| Error::Partition(format!("reading the image at {offset:#x}: {e}")))?;
    Ok(buf)
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

/// The byte offset of the first FAT partition of the image.
pub fn first_fat_partition(disk: &mut dyn DiskImage) -> Result<u64, Error> {
    let mbr = read(disk, 0, SECTOR as usize)?;
    if mbr[510..512] != [0x55, 0xaa] {
        return Err(Error::Partition(
            "the image has no partition table: its first sector has no boot signature".into(),
        ));
    }
    let entries: Vec<(u8, u64)> = (0..4)
        .map(|n| {
            let entry = &mbr[0x1be + 16 * n..0x1be + 16 * (n + 1)];
            (entry[4], u64::from(le32(entry, 8)))
        })
        .collect();
    if entries.iter().any(|(kind, _)| *kind == 0xee) {
        return gpt(disk);
    }
    let start = entries
        .iter()
        .find(|(kind, start)| MBR_FAT_TYPES.contains(kind) && *start != 0)
        .map(|(_, start)| *start)
        .ok_or_else(|| Error::Partition("the MBR has no FAT partition".into()))?;
    sector_bytes(start, "the FAT partition")
}

fn gpt(disk: &mut dyn DiskImage) -> Result<u64, Error> {
    let header = read(disk, SECTOR, SECTOR as usize)?;
    if &header[..8] != b"EFI PART" {
        return Err(Error::Partition(
            "a protective MBR without a GPT header at LBA 1".into(),
        ));
    }
    let entries_lba = le64(&header, 72);
    let count = le32(&header, 80).min(1024) as usize;
    let size = le32(&header, 84) as usize;
    if !(128..=4096).contains(&size) {
        return Err(Error::Partition(format!(
            "a GPT partition entry of {size} bytes"
        )));
    }
    let table = read(
        disk,
        sector_bytes(entries_lba, "the GPT partition entries")?,
        count * size,
    )?;
    let start = table
        .chunks(size)
        .find(|entry| GPT_FAT_TYPES.iter().any(|kind| entry[..16] == kind[..]))
        .map(|entry| le64(entry, 32))
        .ok_or_else(|| Error::Partition("the GPT has no FAT partition".into()))?;
    sector_bytes(start, "the FAT partition")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Fat12,
    Fat16,
    Fat32,
}

/// A directory entry, with its long name when it has one.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    pub size: u32,
    cluster: u32,
}

/// A FAT file system at a byte offset of an image, read only.
pub struct Fat<'a> {
    disk: &'a mut dyn DiskImage,
    base: u64,
    kind: Kind,
    cluster_bytes: u64,
    /// The byte offset of the first data cluster (cluster 2), from `base`.
    data: u64,
    /// The FAT, the first copy, whole.
    table: Vec<u8>,
    clusters: u32,
    /// FAT12 and FAT16: the fixed root directory, offset and size.
    root: (u64, u64),
    root_cluster: u32,
}

impl<'a> Fat<'a> {
    /// Open the first FAT partition of the image.
    pub fn open(disk: &'a mut dyn DiskImage) -> Result<Self, Error> {
        let base = first_fat_partition(disk)?;
        Self::at(disk, base)
    }

    /// Open the FAT file system that starts at `base`.
    pub fn at(disk: &'a mut dyn DiskImage, base: u64) -> Result<Self, Error> {
        let bpb = read(disk, base, SECTOR as usize)?;
        let fat = |m: String| Error::Fat(m);
        if bpb[510..512] != [0x55, 0xaa] {
            return Err(fat("the boot partition has no FAT boot sector".into()));
        }
        let sector = u64::from(le16(&bpb, 11));
        let per_cluster = u64::from(bpb[13]);
        let reserved = u64::from(le16(&bpb, 14));
        let fats = u64::from(bpb[16]);
        let root_entries = u64::from(le16(&bpb, 17));
        let total = match le16(&bpb, 19) {
            0 => u64::from(le32(&bpb, 32)),
            n => u64::from(n),
        };
        let fat_sectors = match le16(&bpb, 22) {
            0 => u64::from(le32(&bpb, 36)),
            n => u64::from(n),
        };
        if ![512, 1024, 2048, 4096].contains(&sector)
            || !per_cluster.is_power_of_two()
            || per_cluster > 128
            || reserved == 0
            || fats == 0
            || fat_sectors == 0
        {
            return Err(fat("the boot sector is no FAT BPB".into()));
        }
        let root_sectors = (root_entries * 32).div_ceil(sector);
        let first_data = reserved + fats * fat_sectors + root_sectors;
        let clusters = total
            .checked_sub(first_data)
            .map(|data| data / per_cluster)
            .ok_or_else(|| fat("the BPB leaves no data region".into()))?;
        let kind = match clusters {
            0..4085 => Kind::Fat12,
            4085..65525 => Kind::Fat16,
            _ => Kind::Fat32,
        };
        let table_len = (fat_sectors * sector).min(64 << 20) as usize;
        // The products and sums of BPB fields fit a u64 (no field is wider
        // than 32 bits); the sums with `base` are checked.
        let table = read(disk, offset_add(base, reserved * sector)?, table_len)?;
        Ok(Self {
            disk,
            base,
            kind,
            cluster_bytes: per_cluster * sector,
            data: first_data * sector,
            table,
            // Two below the last `u32`, so that `clusters + 2`, the end of
            // the cluster numbers, is one too.
            clusters: u32::try_from(clusters)
                .unwrap_or(u32::MAX)
                .min(u32::MAX - 2),
            root: ((reserved + fats * fat_sectors) * sector, root_entries * 32),
            root_cluster: if kind == Kind::Fat32 {
                le32(&bpb, 44)
            } else {
                0
            },
        })
    }

    /// The next cluster of a chain, or `None` at its end.
    fn next(&self, cluster: u32) -> Option<u32> {
        let index = cluster as usize;
        let value = match self.kind {
            Kind::Fat12 => {
                let at = index + index / 2;
                let pair = u16::from_le_bytes([*self.table.get(at)?, *self.table.get(at + 1)?]);
                u32::from(if index.is_multiple_of(2) {
                    pair & 0xfff
                } else {
                    pair >> 4
                })
            }
            Kind::Fat16 => u32::from(le16(self.table.get(index * 2..index * 2 + 2)?, 0)),
            Kind::Fat32 => le32(self.table.get(index * 4..index * 4 + 4)?, 0) & 0x0fff_ffff,
        };
        (2..self.clusters + 2).contains(&value).then_some(value)
    }

    /// Read the chain that starts at `cluster`, at most `limit` bytes.
    fn chain(&mut self, cluster: u32, limit: u64) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        let mut current = Some(cluster).filter(|c| (2..self.clusters + 2).contains(c));
        let mut steps = 0u32;
        while let Some(cluster) = current {
            if out.len() as u64 >= limit {
                break;
            }
            steps += 1;
            if steps > self.clusters {
                return Err(Error::Fat(format!("the cluster chain at {cluster} loops")));
            }
            let offset = offset_add(
                offset_add(self.base, self.data)?,
                u64::from(cluster - 2) * self.cluster_bytes,
            )?;
            let want = self.cluster_bytes.min(limit - out.len() as u64) as usize;
            out.extend(read(self.disk, offset, want)?);
            current = self.next(cluster);
        }
        Ok(out)
    }

    fn directory(&mut self, cluster: u32) -> Result<Vec<Entry>, Error> {
        let raw = if cluster == 0 && self.kind != Kind::Fat32 {
            let (offset, size) = self.root;
            read(self.disk, offset_add(self.base, offset)?, size as usize)?
        } else {
            let start = if cluster == 0 {
                self.root_cluster
            } else {
                cluster
            };
            self.chain(start, MAX_DIRECTORY)?
        };
        Ok(entries(&raw))
    }

    /// The entries of the directory at `path` ("" or "/" is the root).
    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>, Error> {
        let mut cluster = 0;
        if path.split('/').filter(|p| !p.is_empty()).count() > MAX_PATH_PARTS {
            return Err(Error::NotFound(path.to_string()));
        }
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let entry = self
                .directory(cluster)?
                .into_iter()
                .find(|e| e.name.eq_ignore_ascii_case(part))
                .ok_or_else(|| Error::NotFound(path.to_string()))?;
            if !entry.directory {
                return Err(Error::NotFound(path.to_string()));
            }
            cluster = entry.cluster;
        }
        self.directory(cluster)
    }

    /// The entry at `path`, compared without case as the firmware does.
    pub fn find(&mut self, path: &str) -> Result<Option<Entry>, Error> {
        let path = path.trim_start_matches('/');
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let entries = match self.list(dir) {
            Ok(entries) => entries,
            Err(Error::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(entries
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(name)))
    }

    /// Read the file at `path`, refusing one larger than `limit` bytes.
    /// `None` when there is no such file.
    pub fn read_file(&mut self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.find(path)?.filter(|e| !e.directory) else {
            return Ok(None);
        };
        if u64::from(entry.size) > limit {
            return Err(Error::TooLarge {
                file: path.to_string(),
                limit,
            });
        }
        let data = self.chain(entry.cluster, u64::from(entry.size))?;
        if data.len() != entry.size as usize {
            return Err(Error::Fat(format!(
                "{path}: its cluster chain ends after {} of {} bytes",
                data.len(),
                entry.size
            )));
        }
        Ok(Some(data))
    }
}

/// The checksum of an 8.3 name that each of its long name entries carries.
fn short_checksum(name: &[u8]) -> u8 {
    name.iter()
        .fold(0u8, |sum, b| sum.rotate_right(1).wrapping_add(*b))
}

/// The 8.3 name of an entry, with the lower-case flags of byte 12.
fn short_name(entry: &[u8]) -> String {
    let flags = entry[12];
    let part = |bytes: &[u8], lower: bool| {
        let text: String = bytes
            .iter()
            .map(|b| if *b == 0x05 { 0xe5 } else { *b })
            .map(char::from)
            .collect::<String>()
            .trim_end()
            .to_string();
        if lower {
            text.to_ascii_lowercase()
        } else {
            text
        }
    };
    let base = part(&entry[..8], flags & 0x08 != 0);
    let ext = part(&entry[8..11], flags & 0x10 != 0);
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}

fn entries(raw: &[u8]) -> Vec<Entry> {
    let mut out = Vec::new();
    // The long name being gathered: its pieces by order, and its checksum.
    let mut long: Vec<(u8, String)> = Vec::new();
    let mut checksum = None;
    for entry in raw.as_chunks::<32>().0 {
        match entry[0] {
            0 => break,
            0xe5 => {
                long.clear();
                continue;
            }
            _ => {}
        }
        let attributes = entry[11];
        if attributes & 0x3f == 0x0f {
            let order = entry[0] & 0x1f;
            if entry[0] & 0x40 != 0 {
                long.clear();
                checksum = Some(entry[13]);
            }
            let units: Vec<u16> = [(1, 5), (14, 6), (28, 2)]
                .iter()
                .flat_map(|(at, count)| (0..*count).map(move |i| le16(entry, at + 2 * i)))
                .take_while(|u| *u != 0 && *u != 0xffff)
                .collect();
            long.push((order, String::from_utf16_lossy(&units)));
            continue;
        }
        let name = if !long.is_empty() && checksum == Some(short_checksum(&entry[..11])) {
            long.sort_by_key(|(order, _)| *order);
            long.iter().map(|(_, part)| part.as_str()).collect()
        } else {
            short_name(entry)
        };
        long.clear();
        checksum = None;
        if attributes & 0x08 != 0 || name == "." || name == ".." {
            continue;
        }
        out.push(Entry {
            name,
            directory: attributes & 0x10 != 0,
            size: le32(entry, 28),
            cluster: (u32::from(le16(entry, 20)) << 16) | u32::from(le16(entry, 26)),
        });
    }
    out
}
