//! Made-up archives for the tests and the fuzz seeds (rule C2: no Apple
//! file): a file sealed with a key that the caller makes up, in the layout
//! that [`super`] describes.

use super::super::testing::lzfse_raw;
use super::{
    Checksum, Compression, KEY, Keys, MAGIC, PROFILE, PartKey, ROOT, header_key, mac_of,
    segment_key,
};
use hmac::Mac;

/// How [`Parts::cut`] makes an archive.
#[derive(Clone, Debug)]
pub struct Plan {
    pub segment: u32,
    pub per_cluster: u32,
    pub compression: Compression,
    pub checksum: Checksum,
    pub padding: usize,
    pub fields: Vec<(String, Vec<u8>)>,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan {
            segment: 1000,
            per_cluster: 4,
            compression: Compression::Lzfse,
            checksum: Checksum::Sha256,
            padding: 100,
            fields: vec![("made-up".into(), b"field".to_vec())],
        }
    }
}

/// One cluster before it is sealed: the table of its segments and the bytes
/// of each.
#[derive(Clone, Debug)]
pub struct Cluster {
    pub table: Vec<u8>,
    pub segments: Vec<Vec<u8>>,
}

/// An archive before it is sealed.
#[derive(Clone, Debug)]
pub struct Parts {
    pub fields: Vec<u8>,
    pub root: [u8; ROOT],
    pub clusters: Vec<Cluster>,
    pub padding: usize,
}

/// `bytes` compressed, or as they are where that is not shorter.
fn compress(bytes: &[u8], how: Compression) -> Vec<u8> {
    let small = match how {
        Compression::None => return bytes.to_vec(),
        Compression::Zlib => {
            use std::io::Write;
            let mut e =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(bytes).unwrap();
            e.finish().unwrap()
        }
        Compression::Lzfse => run(bytes, |lzvn| {
            let mut out = b"bvxn".to_vec();
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend((lzvn.len() as u32).to_le_bytes());
            out.extend(lzvn);
            out.extend(b"bvx$");
            out
        })
        .unwrap_or_else(|| lzfse_raw(bytes)),
        Compression::Lzvn => run(bytes, |lzvn| lzvn).unwrap_or_default(),
        Compression::Lzbitmap => super::super::lzbitmap::testing::encode(bytes),
    };
    if small.is_empty() || small.len() >= bytes.len() {
        bytes.to_vec()
    } else {
        small
    }
}

/// The LZVN stream of `bytes`, wrapped by `wrap`, when they are one byte
/// again and again: one literal, then matches at the distance 1.
fn run(bytes: &[u8], wrap: impl FnOnce(Vec<u8>) -> Vec<u8>) -> Option<Vec<u8>> {
    let (first, rest) = bytes.split_first()?;
    if rest.len() < 3 || rest.iter().any(|b| b != first) {
        return None;
    }
    // One literal and a match of 3 with its distance, then long matches of
    // 16 to 271 and short ones of 1 to 15 at the same distance.
    let mut out = vec![0x40, 1, *first];
    let mut left = rest.len() - 3;
    while left > 0 {
        if left >= 16 {
            let n = left.min(271);
            out.extend([0xf0, (n - 16) as u8]);
            left -= n;
        } else {
            out.push(0xf0 | left as u8);
            left = 0;
        }
    }
    out.extend([6, 0, 0, 0, 0, 0, 0, 0]);
    Some(wrap(out))
}

impl Parts {
    /// Cut `file` as `plan` says.
    pub fn cut(file: &[u8], plan: &Plan) -> Parts {
        let mut fields = Vec::new();
        for (name, value) in &plan.fields {
            let len = (4 + name.len() + 1 + value.len()) as u32;
            fields.extend(len.to_le_bytes());
            fields.extend(name.as_bytes());
            fields.push(0);
            fields.extend(value);
        }
        let segments: Vec<&[u8]> = file.chunks(plan.segment as usize).collect();
        let per = plan.per_cluster as usize;
        let clusters: Vec<Cluster> = segments
            .chunks(per)
            .map(|cluster| {
                let mut table = Vec::new();
                let mut bodies = Vec::new();
                for plain in cluster {
                    let body = compress(plain, plan.compression);
                    table.extend((plain.len() as u32).to_le_bytes());
                    table.extend((body.len() as u32).to_le_bytes());
                    table.extend(plan.checksum.sum(plain));
                    bodies.push(body);
                }
                table.resize(per * (8 + plan.checksum.len()), 0);
                Cluster {
                    table,
                    segments: bodies,
                }
            })
            .collect();
        let headers = 12 + fields.len() + 3 * KEY + ROOT;
        let archive = clusters.iter().fold(headers + plan.padding, |n, c| {
            let bodies: usize = c.segments.iter().map(Vec::len).sum();
            n + c.table.len() + KEY + per * KEY + bodies
        });
        let mut root = [0; ROOT];
        root[..8].copy_from_slice(&(file.len() as u64).to_le_bytes());
        root[8..16].copy_from_slice(&(archive as u64).to_le_bytes());
        root[16..20].copy_from_slice(&plan.segment.to_le_bytes());
        root[20..24].copy_from_slice(&plan.per_cluster.to_le_bytes());
        root[24] = plan.compression.byte();
        root[25] = Checksum::ALL
            .iter()
            .position(|c| *c == plan.checksum)
            .unwrap() as u8;
        Parts {
            fields,
            root,
            clusters,
            padding: plan.padding,
        }
    }

    /// The archive of the parts under `key`.
    pub fn seal(&self, key: &[u8; KEY]) -> Vec<u8> {
        let salt = [0x5a; KEY];
        let keys = Keys::new(key, &salt, PROFILE);
        let padding: Vec<u8> = (0..self.padding).map(|i| i as u8).collect();
        let mut mac = super::hmac(&keys.padding());
        mac.update(&padding);
        let mut next = tag(mac);
        // Each header holds the MAC of the next one, so from the last back.
        let mut sealed = Vec::new();
        for (index, c) in self.clusters.iter().enumerate().rev() {
            let cluster = keys.cluster(index as u32);
            let mut macs = next.to_vec();
            let mut bodies = Vec::new();
            // A table has one MAC for each segment, used or not.
            let per = super::u32_at(&self.root, 20) as usize;
            for i in 0..per.min(1 << 10) {
                let Some(body) = c.segments.get(i) else {
                    macs.extend([0; KEY]);
                    continue;
                };
                let (bytes, mac) = close(&segment_key(&cluster, i as u32), &[], body);
                bodies.extend(bytes);
                macs.extend(mac);
            }
            let (table, mac) = close(&header_key(&cluster), &[&macs], &c.table);
            next = mac;
            sealed.push([table, macs, bodies].concat());
        }
        let (root, mac) = close(&keys.root(), &[&next, &self.fields], &self.root);
        let mut out = MAGIC.to_vec();
        out.extend(PROFILE.to_le_bytes());
        out.extend((self.fields.len() as u32).to_le_bytes());
        for part in [&self.fields[..], &salt, &mac, &root, &next] {
            out.extend(part);
        }
        for c in sealed.iter().rev() {
            out.extend(c);
        }
        out.extend(padding);
        out
    }
}

fn tag(mac: hmac::Hmac<sha2::Sha256>) -> [u8; KEY] {
    mac.finalize().into_bytes().into()
}

/// `bytes` encrypted under `key`, and their MAC with `with`.
fn close(key: &PartKey, with: &[&[u8]], bytes: &[u8]) -> (Vec<u8>, [u8; KEY]) {
    let mut out = bytes.to_vec();
    key.apply(&mut out);
    let mac = tag(mac_of(key, with, &out));
    (out, mac)
}

/// `file` in an archive under `key`, as `plan` says.
pub fn seal(file: &[u8], key: &[u8; KEY], plan: &Plan) -> Vec<u8> {
    Parts::cut(file, plan).seal(key)
}
