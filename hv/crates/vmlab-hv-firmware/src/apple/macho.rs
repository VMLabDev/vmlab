//! The Mach-O loader of the boot stage (phase asahi B4): the 64-bit header
//! for arm64, the `LC_SEGMENT_64` commands, and the entry point of the
//! `LC_UNIXTHREAD` command, as an m1n1 Mach-O has them (W2, `m1n1.ld`) and
//! as LLVM documents the format (W8).
//!
//! A segment is placed by its virtual address; the boot stage gives the
//! physical address that the lowest one goes to. Its file bytes are loaded,
//! and the part of its `vmsize` past its `filesize` is zeros. A file may end
//! inside a segment: m1n1 declares a payload segment of 64 MiB at the end of
//! its file, and the payloads that are appended fill only a part of it, or
//! none (B3). The bytes past the end of the file are not loaded, so they
//! are what RAM holds.
//!
//! A kernel collection (phase macos-m1, L2c) is a Mach-O file set
//! (`MH_FILESET`): its outer header names every segment of every file in
//! it, and its `LC_UNIXTHREAD` the entry, so it loads as any other Mach-O,
//! and no fixup is applied (M3: the kernel slides and signs its own image).
//! The `LC_FILESET_ENTRY` commands name the files in it; [`parse`] lists
//! them and reads nothing of their own headers.

/// `MH_MAGIC_64`.
pub const MAGIC: u32 = 0xfeed_facf;
/// `CPU_TYPE_ARM64`.
pub const CPU_TYPE_ARM64: u32 = 0x0100_000c;
const HEADER: usize = 32;
const LC_UNIXTHREAD: u32 = 0x5;
const LC_SEGMENT_64: u32 = 0x19;
const LC_FILESET_ENTRY: u32 = 0x8000_0035;
/// The file type of a file set, which a kernel collection is.
pub const MH_FILESET: u32 = 0xc;
/// `ARM_THREAD_STATE64`: x0 to x28, fp, lr, sp, pc, cpsr.
const ARM_THREAD_STATE64: u32 = 6;
/// The offset of `pc` in that state: after 32 registers of 8 bytes.
const PC_OFFSET: usize = 32 * 8;

/// The most that a file may span in memory, from its lowest segment to
/// the end of its highest.
pub const MAX_SPAN: u64 = 1 << 30;

/// One segment to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    /// The bytes of the file, and the zeros past `filesize` up to
    /// `vmsize` when the file holds the whole of `filesize`.
    pub bytes: Vec<u8>,
}

/// One file of a file set, by its `LC_FILESET_ENTRY`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesetEntry {
    pub id: String,
    pub vmaddr: u64,
    pub fileoff: u64,
}

/// A parsed Mach-O.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// The file type of the header: [`MH_FILESET`] for a kernel collection.
    pub filetype: u32,
    pub segments: Vec<Segment>,
    /// The virtual address of the entry point.
    pub entry: u64,
    /// The files of a file set, in the order of their commands.
    pub entries: Vec<FilesetEntry>,
}

impl Image {
    /// The lowest virtual address of a segment.
    pub fn base(&self) -> u64 {
        self.segments.iter().map(|s| s.vmaddr).min().unwrap_or(0)
    }

    /// The end of the highest segment, by its `vmsize`.
    pub fn end(&self) -> u64 {
        self.segments
            .iter()
            .map(|s| s.vmaddr + s.vmsize)
            .max()
            .unwrap_or(0)
    }
}

fn u32_at(file: &[u8], at: usize) -> Result<u32, String> {
    file.get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| {
            format!(
                "the Mach-O ends at {:#x}, inside a field at {at:#x}",
                file.len()
            )
        })
}

fn u64_at(file: &[u8], at: usize) -> Result<u64, String> {
    file.get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| {
            format!(
                "the Mach-O ends at {:#x}, inside a field at {at:#x}",
                file.len()
            )
        })
}

/// Parse a Mach-O file for arm64.
pub fn parse(file: &[u8]) -> Result<Image, String> {
    if u32_at(file, 0)? != MAGIC {
        return Err("no 64-bit Mach-O: the magic is not 0xfeedfacf".into());
    }
    let cputype = u32_at(file, 4)?;
    if cputype != CPU_TYPE_ARM64 {
        return Err(format!(
            "the Mach-O is for CPU type {cputype:#x}, not arm64"
        ));
    }
    let filetype = u32_at(file, 12)?;
    let ncmds = u32_at(file, 16)? as usize;
    let sizeofcmds = u32_at(file, 20)? as usize;
    let commands_end = HEADER
        .checked_add(sizeofcmds)
        .filter(|end| *end <= file.len())
        .ok_or("the Mach-O load commands run past the end of the file")?;
    let mut segments = Vec::new();
    let mut entry = None;
    let mut entries = Vec::new();
    let mut at = HEADER;
    for _ in 0..ncmds {
        let cmd = u32_at(file, at)?;
        let cmdsize = u32_at(file, at + 4)? as usize;
        if cmdsize < 8 || at + cmdsize > commands_end {
            return Err(format!(
                "the Mach-O load command at {at:#x} has the size {cmdsize:#x}"
            ));
        }
        match cmd {
            LC_SEGMENT_64 => {
                if cmdsize < 72 {
                    return Err(format!("the segment command at {at:#x} is too short"));
                }
                let name = &file[at + 8..at + 24];
                let name = String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or(&[]))
                    .into_owned();
                let vmaddr = u64_at(file, at + 24)?;
                let vmsize = u64_at(file, at + 32)?;
                let fileoff = u64_at(file, at + 40)?;
                let filesize = u64_at(file, at + 48)?;
                if filesize > vmsize {
                    return Err(format!(
                        "segment {name}: its file size {filesize:#x} is larger than its size {vmsize:#x}"
                    ));
                }
                if vmsize > MAX_SPAN || vmaddr.checked_add(vmsize).is_none() {
                    return Err(format!("segment {name}: the size {vmsize:#x} is too large"));
                }
                let start = usize::try_from(fileoff)
                    .unwrap_or(usize::MAX)
                    .min(file.len());
                let end = usize::try_from(fileoff.saturating_add(filesize))
                    .unwrap_or(usize::MAX)
                    .min(file.len());
                let mut bytes = file[start..end].to_vec();
                if bytes.len() as u64 == filesize {
                    bytes.resize(vmsize as usize, 0);
                }
                if vmsize > 0 {
                    segments.push(Segment {
                        name,
                        vmaddr,
                        vmsize,
                        bytes,
                    });
                }
            }
            LC_UNIXTHREAD => {
                let flavor = u32_at(file, at + 8)?;
                if flavor != ARM_THREAD_STATE64 {
                    return Err(format!(
                        "the thread command has the flavor {flavor}, not arm64"
                    ));
                }
                if cmdsize < 16 + PC_OFFSET + 8 {
                    return Err("the thread command is too short for a pc".into());
                }
                entry = Some(u64_at(file, at + 16 + PC_OFFSET)?);
            }
            LC_FILESET_ENTRY => {
                if cmdsize < 32 {
                    return Err(format!("the file set entry at {at:#x} is too short"));
                }
                let vmaddr = u64_at(file, at + 8)?;
                let fileoff = u64_at(file, at + 16)?;
                let name_at = u32_at(file, at + 24)? as usize;
                if !(32..cmdsize).contains(&name_at) {
                    return Err(format!(
                        "the file set entry at {at:#x} has its name at {name_at:#x}, outside it"
                    ));
                }
                let name = &file[at + name_at..at + cmdsize];
                let id = String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or(&[]))
                    .into_owned();
                entries.push(FilesetEntry {
                    id,
                    vmaddr,
                    fileoff,
                });
            }
            _ => {}
        }
        at += cmdsize;
    }
    let entry = entry.ok_or("the Mach-O has no LC_UNIXTHREAD with an entry point")?;
    if segments.is_empty() {
        return Err("the Mach-O has no segment".into());
    }
    let image = Image {
        filetype,
        segments,
        entry,
        entries,
    };
    if image.end() - image.base() > MAX_SPAN {
        return Err(format!("the Mach-O spans more than {MAX_SPAN:#x} bytes"));
    }
    let mut sorted: Vec<&Segment> = image.segments.iter().collect();
    sorted.sort_by_key(|s| s.vmaddr);
    for pair in sorted.windows(2) {
        if pair[0].vmaddr + pair[0].vmsize > pair[1].vmaddr {
            return Err(format!(
                "the Mach-O segments {} and {} overlap",
                pair[0].name, pair[1].name
            ));
        }
    }
    if !image
        .segments
        .iter()
        .any(|s| (s.vmaddr..s.vmaddr + s.bytes.len() as u64).contains(&entry))
    {
        return Err(format!(
            "the entry point {entry:#x} is in no loaded segment"
        ));
    }
    Ok(image)
}

#[cfg(test)]
mod tests;
