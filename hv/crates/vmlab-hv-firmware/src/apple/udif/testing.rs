//! Made-up UDIF images for the tests and the fuzz seeds (rule C2: no Apple
//! file): a raw disk wrapped in the layout of [`super::FACTS`], one block
//! table for each part the caller names, its chunks of every kind the
//! reader reads.

use super::{Kind, SECTOR};

/// How [`wrap`] cuts a disk.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The sectors of a chunk.
    pub chunk: u64,
    /// The parts, each its name and its first sector; the first is at
    /// sector 0, and each runs to the next or to the disk's end.
    pub parts: Vec<(String, u64)>,
    /// The kinds of the chunks with data, taken in turn; a chunk of zeros
    /// takes zero fill and ignored in turn.
    pub kinds: Vec<Kind>,
}

impl Plan {
    /// One part, chunks of `chunk` sectors, every kind with data.
    pub fn simple(chunk: u64) -> Plan {
        Plan {
            chunk,
            parts: vec![("whole disk".into(), 0)],
            kinds: vec![Kind::Lzfse, Kind::Raw, Kind::Zlib],
        }
    }
}

/// An LZFSE stream of `bytes`: one raw block (the reader's decoder reads
/// it as any other).
fn lzfse(bytes: &[u8]) -> Vec<u8> {
    super::super::testing::lzfse_raw(bytes)
}

fn zlib(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// Encode `bytes` as base64, broken into lines as a property list has them.
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for (n, c) in bytes.chunks(3).enumerate() {
        if n > 0 && n % 18 == 0 {
            out.push_str("\n\t\t\t");
        }
        let w = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(w >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The parts of an image before they are put together: the data fork and
/// each block table with its name.
pub struct Parts {
    pub data: Vec<u8>,
    pub tables: Vec<(String, Vec<u8>)>,
    pub sectors: u64,
}

/// Cut `disk` (a whole number of sectors) as `plan` says.
pub fn parts(disk: &[u8], plan: &Plan) -> Parts {
    assert_eq!(disk.len() as u64 % SECTOR, 0);
    let sectors = disk.len() as u64 / SECTOR;
    let mut data = Vec::new();
    let mut tables = Vec::new();
    let mut turn = 0usize;
    let mut zero_turn = 0usize;
    for (p, (name, first)) in plan.parts.iter().enumerate() {
        let end = plan.parts.get(p + 1).map_or(sectors, |n| n.1);
        let count = end - first;
        let mut chunks = Vec::new();
        let mut s = 0;
        while s < count {
            let n = plan.chunk.min(count - s);
            let at = ((first + s) * SECTOR) as usize;
            let bytes = &disk[at..at + (n * SECTOR) as usize];
            let (kind, body) = if bytes.iter().all(|b| *b == 0) {
                zero_turn += 1;
                let k = if zero_turn % 2 == 1 {
                    Kind::Zero
                } else {
                    Kind::Ignore
                };
                (k, Vec::new())
            } else {
                let k = plan.kinds[turn % plan.kinds.len()];
                turn += 1;
                let body = match k {
                    Kind::Raw => bytes.to_vec(),
                    Kind::Zlib => zlib(bytes),
                    Kind::Lzfse => lzfse(bytes),
                    Kind::Zero | Kind::Ignore => Vec::new(),
                };
                (k, body)
            };
            chunks.push((kind.word(), s, n, data.len() as u64, body.len() as u64));
            data.extend_from_slice(&body);
            s += n;
        }
        chunks.push((super::END, count, 0, data.len() as u64, 0));
        tables.push((name.clone(), mish(*first, count, &chunks)));
    }
    Parts {
        data,
        tables,
        sectors,
    }
}

/// A block table (F3) of `chunks`: kind, first sector, count, offset,
/// length.
pub fn mish(first: u64, count: u64, chunks: &[(u32, u64, u64, u64, u64)]) -> Vec<u8> {
    let mut t = vec![0u8; 204];
    t[..4].copy_from_slice(b"mish");
    t[4..8].copy_from_slice(&1u32.to_be_bytes());
    t[8..16].copy_from_slice(&first.to_be_bytes());
    t[16..24].copy_from_slice(&count.to_be_bytes());
    t[36..40].copy_from_slice(&(chunks.len() as u32).to_be_bytes());
    t[200..204].copy_from_slice(&(chunks.len() as u32).to_be_bytes());
    for &(kind, sector, sectors, offset, len) in chunks {
        t.extend_from_slice(&kind.to_be_bytes());
        t.extend_from_slice(&0u32.to_be_bytes());
        for v in [sector, sectors, offset, len] {
            t.extend_from_slice(&v.to_be_bytes());
        }
    }
    t
}

/// The property list of `tables` (F2), with the keys a real one has.
pub fn plist(tables: &[(String, Vec<u8>)]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>resource-fork</key>\n\t<dict>\n\t\t<key>blkx</key>\n\t\t<array>\n",
    );
    for (i, (name, bytes)) in tables.iter().enumerate() {
        x.push_str(&format!(
            "\t\t\t<dict>\n\t\t\t\t<key>Attributes</key>\n\t\t\t\t<string>0x0050</string>\n\t\t\t\t<key>CFName</key>\n\t\t\t\t<string>{name}</string>\n\t\t\t\t<key>Data</key>\n\t\t\t\t<data>\n\t\t\t{}\n\t\t\t\t</data>\n\t\t\t\t<key>ID</key>\n\t\t\t\t<string>{i}</string>\n\t\t\t\t<key>Name</key>\n\t\t\t\t<string>{name}</string>\n\t\t\t</dict>\n",
            base64(bytes)
        ));
    }
    x.push_str("\t\t</array>\n\t</dict>\n</dict>\n</plist>\n");
    x
}

/// An image of the data fork `data`, the property list `xml` and a disk of
/// `sectors`: the data fork, the list and the trailer (F1).
pub fn assemble(data: &[u8], xml: &[u8], sectors: u64) -> Vec<u8> {
    let mut out = data.to_vec();
    let xml_offset = out.len() as u64;
    out.extend_from_slice(xml);
    let mut k = [0u8; 512];
    k[..4].copy_from_slice(b"koly");
    k[4..8].copy_from_slice(&4u32.to_be_bytes());
    k[8..12].copy_from_slice(&512u32.to_be_bytes());
    k[12..16].copy_from_slice(&1u32.to_be_bytes());
    k[32..40].copy_from_slice(&(data.len() as u64).to_be_bytes());
    k[56..60].copy_from_slice(&1u32.to_be_bytes());
    k[60..64].copy_from_slice(&1u32.to_be_bytes());
    k[216..224].copy_from_slice(&xml_offset.to_be_bytes());
    k[224..232].copy_from_slice(&(xml.len() as u64).to_be_bytes());
    k[488..492].copy_from_slice(&2u32.to_be_bytes());
    k[492..500].copy_from_slice(&sectors.to_be_bytes());
    out.extend_from_slice(&k);
    out
}

/// `disk` wrapped in a UDIF image as `plan` says.
pub fn wrap(disk: &[u8], plan: &Plan) -> Vec<u8> {
    let p = parts(disk, plan);
    assemble(&p.data, plist(&p.tables).as_bytes(), p.sectors)
}
