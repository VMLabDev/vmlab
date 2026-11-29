//! The Mach-O loader on files laid out as m1n1's `m1n1.ld` lays out its
//! own: a thread command, then segments for the header, text, data with
//! its zeros, and a payload segment that runs past the end of the file.

use super::*;

const VA: u64 = 0xffff_fe00_0700_4000;

/// A file with these segments (name, offset from `VA`, vmsize, fileoff,
/// filesize), the entry at `VA + pc`, and `length` bytes in all, each byte
/// past the commands the low byte of its offset.
fn file(segments: &[(&str, u64, u64, u64, u64)], pc: u64, length: usize) -> Vec<u8> {
    let mut commands = Vec::new();
    commands.extend(LC_UNIXTHREAD.to_le_bytes());
    commands.extend(0x120u32.to_le_bytes());
    commands.extend(ARM_THREAD_STATE64.to_le_bytes());
    commands.extend(0x44u32.to_le_bytes());
    commands.extend([0u8; PC_OFFSET]);
    commands.extend((VA + pc).to_le_bytes());
    commands.extend([0u8; 8]);
    for (name, offset, vmsize, fileoff, filesize) in segments {
        commands.extend(LC_SEGMENT_64.to_le_bytes());
        commands.extend(72u32.to_le_bytes());
        let mut field = [0u8; 16];
        field[..name.len()].copy_from_slice(name.as_bytes());
        commands.extend(field);
        for value in [VA + offset, *vmsize, *fileoff, *filesize] {
            commands.extend(value.to_le_bytes());
        }
        commands.extend([0u8; 16]);
    }
    let mut bytes: Vec<u8> = (0..length).map(|at| at as u8).collect();
    let header = [
        MAGIC,
        CPU_TYPE_ARM64,
        2,
        0xc,
        1 + segments.len() as u32,
        commands.len() as u32,
        4,
        0,
    ];
    for (index, word) in header.iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes[HEADER..HEADER + commands.len()].copy_from_slice(&commands);
    bytes
}

fn m1n1_like(length: usize) -> Vec<u8> {
    file(
        &[
            ("_HDR", 0, 0x1000, 0, 0x1000),
            ("TEXT", 0x1000, 0x1000, 0x1000, 0x1000),
            // 0x1000 in the file, and 0x3000 of zeros (the bss, the stacks).
            ("DATA", 0x2000, 0x4000, 0x2000, 0x1000),
            // The payloads: 64 MiB declared, from the end of the file.
            ("PYLD", 0x6000, 64 << 20, 0x3000, 64 << 20),
        ],
        0x1000,
        length,
    )
}

#[test]
fn an_m1n1_like_file_loads_its_segments_and_its_entry() {
    let bytes = m1n1_like(0x3000);
    let image = parse(&bytes).unwrap();
    assert_eq!(image.entry, VA + 0x1000);
    assert_eq!(image.base(), VA);
    assert_eq!(image.end(), VA + 0x6000 + (64 << 20));
    let names: Vec<&str> = image.segments.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["_HDR", "TEXT", "DATA", "PYLD"]);
    let text = &image.segments[1];
    assert_eq!(text.bytes, bytes[0x1000..0x2000]);
    let data = &image.segments[2];
    assert_eq!(data.bytes.len(), 0x4000, "the zeros past the file size");
    assert_eq!(data.bytes[..0x1000], bytes[0x2000..0x3000]);
    assert!(data.bytes[0x1000..].iter().all(|b| *b == 0));
    // No payload: the segment loads nothing.
    assert!(image.segments[3].bytes.is_empty());
}

#[test]
fn an_appended_payload_loads_and_no_zeros_follow_it() {
    let bytes = m1n1_like(0x3000 + 0x800);
    let image = parse(&bytes).unwrap();
    assert_eq!(image.segments[3].bytes, bytes[0x3000..0x3800]);
}

#[test]
fn what_is_no_arm64_mach_o_is_refused() {
    let good = m1n1_like(0x3000);
    let mut magic = good.clone();
    magic[0] = 0;
    assert!(parse(&magic).unwrap_err().contains("magic"));
    let mut cpu = good.clone();
    cpu[4..8].copy_from_slice(&7u32.to_le_bytes());
    assert!(parse(&cpu).unwrap_err().contains("CPU type"));
    assert!(parse(&good[..40]).is_err());
    // An entry outside every segment.
    let lost = file(&[("TEXT", 0x1000, 0x1000, 0x1000, 0x1000)], 0x8000, 0x2000);
    assert!(parse(&lost).unwrap_err().contains("entry point"));
    // Two segments over each other.
    let overlap = file(
        &[
            ("TEXT", 0x1000, 0x2000, 0x1000, 0x1000),
            ("DATA", 0x2000, 0x1000, 0x1000, 0x1000),
        ],
        0x1000,
        0x2000,
    );
    assert!(parse(&overlap).unwrap_err().contains("overlap"));
    // More file than memory.
    let swollen = file(&[("TEXT", 0x1000, 0x800, 0x1000, 0x1000)], 0x1000, 0x2000);
    assert!(parse(&swollen).is_err());
}
