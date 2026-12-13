//! Shared by the apple_gpt target and the fixed iteration CI test.

use std::sync::OnceLock;

use super::{DiskSpec, HEADER_LEN, Image, Source, compose, crc32, partitions, put32};

const SECTOR: usize = 512;
const DISK: usize = 81 * SECTOR;
const BACKUP: usize = DISK - SECTOR;

fn seed() -> &'static [u8] {
    static SEED: OnceLock<Vec<u8>> = OnceLock::new();
    SEED.get_or_init(|| {
        let spec = DiskSpec {
            sector: SECTOR as u32,
            size: DISK as u64,
            disk_guid: [1; 16],
            partition_guid: [2; 16],
            name: "Test".into(),
        };
        let (disk, _) = compose(&spec, &Image::new(4096), 4096).unwrap();
        let mut bytes = vec![0; DISK];
        disk.read_at(0, &mut bytes).unwrap();
        bytes
    })
}

fn seal(header: &mut [u8]) {
    put32(header, 16, 0);
    let crc = crc32(&header[..HEADER_LEN as usize]);
    put32(header, 16, crc);
}

/// Read raw bytes or patch a header or the first entries of the writer's
/// disk. Repair the CRCs so mutations reach the geometry and partition checks.
pub fn one(data: &[u8]) {
    let (&mode, input) = data.split_first().unwrap_or((&0, &[]));
    let mut disk;
    let (bytes, sector) = match mode % 5 {
        0 => (input, 512),
        1 => (input, 4096),
        mode => {
            disk = seed().to_vec();
            let start = match mode {
                2 => SECTOR,
                3 => BACKUP,
                _ => 2 * SECTOR,
            };
            if let Some((&offset, patch)) = input.split_first() {
                let at = start + usize::from(offset);
                let len = patch.len().min(start + SECTOR - at);
                disk[at..at + len].copy_from_slice(&patch[..len]);
            }
            if mode == 4 {
                let len = (super::ENTRY_COUNT * super::ENTRY_LEN) as usize;
                let entries = start..start + len;
                let crc = crc32(&disk[entries.clone()]);
                disk.copy_within(entries, BACKUP - len);
                for header in [SECTOR, BACKUP] {
                    put32(&mut disk, header + 88, crc);
                    seal(&mut disk[header..]);
                }
            } else {
                seal(&mut disk[start..]);
            }
            (disk.as_slice(), 512)
        }
    };
    if let Ok(parts) = partitions(&bytes, sector) {
        for p in parts {
            assert!(!p.is_empty());
            assert!(p.offset(sector) + p.len(sector) <= bytes.len() as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{put64, rules};
    use super::*;

    #[test]
    fn fuzz_writer_disk() {
        assert_eq!(partitions(&seed(), 512).unwrap().len(), 1);
        for mode in 0..5 {
            for offset in 0..128 {
                for value in [0, 1, 0x80, 0xff] {
                    let mut input = [value; 10];
                    input[0] = mode;
                    input[1] = offset;
                    one(&input);
                }
            }
        }
    }

    fn refused(disk: &[u8], sector: u32, rule: &str) {
        let err = partitions(&disk, sector).unwrap_err();
        assert!(err.starts_with(&format!("[{rule}]")), "{err}");
    }

    #[test]
    fn invalid_sector_and_short_images() {
        for sector in [0, 511, u32::MAX] {
            refused(seed(), sector, rules::SECTOR_SIZE);
        }
        for len in [0, 511] {
            refused(&seed()[..len], 512, rules::IMAGE_SIZE);
        }
        refused(&seed()[..512], 512, rules::LBA_RANGE);
    }

    #[test]
    fn invalid_entry_dimensions() {
        for (field, values, rule) in [
            (80, [0, 4097, u32::MAX], rules::ENTRY_COUNT),
            (84, [0, 129, 8192], rules::ENTRY_SIZE),
        ] {
            for value in values {
                let mut disk = seed().to_vec();
                let header = &mut disk[SECTOR..];
                put32(header, field, value);
                seal(header);
                refused(&disk, 512, rule);
            }
        }
    }

    #[test]
    fn invalid_header_lbas() {
        let total = (DISK / SECTOR) as u64;
        for start in [SECTOR, BACKUP] {
            for (field, value) in [
                (32, total),
                (40, total),
                (48, total),
                (48, 1),
                (72, total - 1), // The first sector fits, the rest do not.
                (72, u64::MAX / 512),
                (72, u64::MAX),
            ] {
                let mut disk = seed().to_vec();
                let header = &mut disk[start..];
                put64(header, field, value);
                seal(header);
                refused(&disk, 512, rules::LBA_RANGE);
            }
        }
    }
}
