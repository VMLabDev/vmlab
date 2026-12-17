//! Made-up files of the macOS boot set for tests (phase macos-m1, F1, card
//! MC3): an Image4 payload built in memory, an LZFSE stream of one raw
//! block, and a kernel collection around a program of the test's own. No
//! Apple file and no byte of one: a test writes these to a temporary
//! directory at most, and nothing of them is in the repository at rest.

/// A DER element, its length in the shortest form.
pub fn der(tag: u8, contents: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let length = contents.len();
    if length < 0x80 {
        out.push(length as u8);
    } else {
        let digits: Vec<u8> = length
            .to_be_bytes()
            .into_iter()
            .skip_while(|digit| *digit == 0)
            .collect();
        out.push(0x80 | digits.len() as u8);
        out.extend(digits);
    }
    out.extend_from_slice(contents);
    out
}

fn ia5(text: &str) -> Vec<u8> {
    der(0x16, text.as_bytes())
}

fn integer(value: u64) -> Vec<u8> {
    let mut digits: Vec<u8> = value
        .to_be_bytes()
        .into_iter()
        .skip_while(|digit| *digit == 0)
        .collect();
    if digits.first().is_none_or(|digit| digit & 0x80 != 0) {
        digits.insert(0, 0);
    }
    der(0x02, &digits)
}

/// An `IM4P` of `kind` around `payload`, with the compression field
/// `(algorithm, size)` when given.
pub fn im4p(kind: &str, payload: &[u8], compression: Option<(u64, u64)>) -> Vec<u8> {
    let mut body = [
        ia5("IM4P"),
        ia5(kind),
        ia5("made up by vmlab-hv's tests"),
        der(0x04, payload),
    ]
    .concat();
    if let Some((algorithm, size)) = compression {
        body.extend(der(0x30, &[integer(algorithm), integer(size)].concat()));
    }
    der(0x30, &body)
}

/// A made-up trust cache module of `version` (0, 1 or 2) with `entries`
/// entries, by the published header (`trust_cache`): the version, an
/// identifier of 16 bytes, the count, then entries of made-up hashes in
/// rising order. No byte of an Apple file.
pub fn trust_cache_module(version: u32, entries: u32) -> Vec<u8> {
    let extra = match version {
        0 => 0,
        1 => 2,
        2 => 4,
        _ => panic!("no trust cache module of the version {version}"),
    };
    let mut out = version.to_le_bytes().to_vec();
    out.extend((0..16u8).map(|at| 0xa0 | at));
    out.extend(entries.to_le_bytes());
    for entry in 0..entries {
        let mut hash = [0u8; 20];
        hash[..4].copy_from_slice(&entry.to_be_bytes());
        hash[19] = 0x5a;
        out.extend(hash);
        out.extend(std::iter::repeat_n(0, extra));
    }
    out
}

/// An LZFSE stream of one raw block that holds `bytes`.
pub fn lzfse_raw(bytes: &[u8]) -> Vec<u8> {
    let mut out = b"bvx-".to_vec();
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"bvx$");
    out
}

/// The page of a kernel collection: 16K.
pub const PAGE: u64 = 0x4000;

/// A kernel collection (`MH_FILESET`) for arm64 linked at `base`: a
/// `__TEXT` segment of one page with the header and the commands, a
/// `__TEXT_EXEC` segment with `program`, padded to pages, and a `__DATA`
/// segment of `data_pages` pages of zeros that the file does not hold. The
/// entry is the first instruction of `program`, and the one file of the
/// set is `com.apple.kernel` at `base`.
pub fn kernel_collection(base: u64, program: &[u8], data_pages: u64) -> Vec<u8> {
    let text_size = (program.len() as u64).next_multiple_of(PAGE).max(PAGE);
    let exec = base + PAGE;
    let data = exec + text_size;
    let segment = |name: &str, vmaddr: u64, vmsize: u64, fileoff: u64, filesize: u64| {
        let mut out = Vec::new();
        out.extend(0x19u32.to_le_bytes());
        out.extend(72u32.to_le_bytes());
        let mut field = [0u8; 16];
        field[..name.len()].copy_from_slice(name.as_bytes());
        out.extend(field);
        for value in [vmaddr, vmsize, fileoff, filesize] {
            out.extend(value.to_le_bytes());
        }
        out.extend([0u8; 16]);
        out
    };
    let mut commands = Vec::new();
    commands.extend(segment("__TEXT", base, PAGE, 0, PAGE));
    commands.extend(segment("__TEXT_EXEC", exec, text_size, PAGE, text_size));
    commands.extend(segment(
        "__DATA",
        data,
        data_pages * PAGE,
        PAGE + text_size,
        0,
    ));
    // LC_FILESET_ENTRY: vmaddr, fileoff, the name's offset, reserved, the
    // name, padded to 8.
    let mut entry = Vec::new();
    entry.extend(0x8000_0035u32.to_le_bytes());
    let name = b"com.apple.kernel\0";
    let size = (32 + name.len()).next_multiple_of(8);
    entry.extend((size as u32).to_le_bytes());
    entry.extend(base.to_le_bytes());
    entry.extend(0u64.to_le_bytes());
    entry.extend(32u32.to_le_bytes());
    entry.extend(0u32.to_le_bytes());
    entry.extend_from_slice(name);
    entry.resize(size, 0);
    commands.extend(entry);
    // LC_UNIXTHREAD with ARM_THREAD_STATE64: x0 to x28, fp, lr, sp, pc,
    // cpsr and a pad, 68 words.
    let mut thread = Vec::new();
    thread.extend(0x5u32.to_le_bytes());
    thread.extend((16 + 68 * 4u32).to_le_bytes());
    thread.extend(6u32.to_le_bytes());
    thread.extend(68u32.to_le_bytes());
    thread.extend([0u8; 32 * 8]);
    thread.extend(exec.to_le_bytes());
    thread.extend([0u8; 8]);
    commands.extend(thread);

    let mut file = vec![0u8; (PAGE + text_size) as usize];
    let header = [
        0xfeed_facf_u32,
        0x0100_000c,
        0,
        0xc,
        5,
        commands.len() as u32,
        0,
        0,
    ];
    for (index, word) in header.iter().enumerate() {
        file[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    file[32..32 + commands.len()].copy_from_slice(&commands);
    file[PAGE as usize..PAGE as usize + program.len()].copy_from_slice(program);
    file
}
