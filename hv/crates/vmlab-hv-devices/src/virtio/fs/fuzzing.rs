//! The body of the fuzz target `fuse` (card #2467, finding N1 of
//! `docs/reviews/fuzz-coverage.md`): a session of FUSE requests, every byte
//! from the input, through [`Server::handle_message`] into a
//! [`PassthroughFs`] that serves a fresh temporary directory, as the
//! in-process virtio-fs device hands them over.
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! nothing outside the share changes, and no reply carries the bytes of a
//! file outside it. Beside the share lies `outside/`, which a symlink in the
//! share names, holding a file whose contents are random for each process,
//! so an input cannot hold them. After each request no reply may contain
//! them, and after the session the temporary directory holds `share` and
//! `outside` alone, and `outside/` its one file with its contents, mode and
//! times untouched.
//!
//! The input: one byte of flags (bit 0: a read-only share; bit 1: no INIT
//! first), then up to [`MAX_REQUESTS`] requests, each `split: u8`,
//! `reply: u16` (little-endian), `len: u16` and `len` bytes. The bytes are
//! the readable descriptors of a chain, split in two at `split`; the
//! writable side is `reply` bytes, split in two at its middle. The header's
//! own `len` field is whatever the input says.
//!
//! `fuzz/fuzz_targets/fuse.rs` compiles this module with the FUSE server
//! and the passthrough file system by their paths, and `scripts/fuzz.sh`
//! runs it only inside a bwrap sandbox whose shares are on a private tmpfs.
//! The tests run it over a seeded mutator of [`seed`], so the merge bar
//! fuzzes the server too.

use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::OnceLock;

use vm_memory::ByteValued;

use super::fuse::Server;
use super::fuse::abi::fuse_abi::{InHeader, InitIn, KERNEL_MINOR_VERSION, KERNEL_VERSION, Opcode};
use super::fuse::transport::{Reader, Writer};
use super::passthrough::PassthroughFs;

/// The most requests one input sends.
pub const MAX_REQUESTS: usize = 64;

/// The contents of the file outside the share: random for each process.
fn marker() -> &'static [u8] {
    static MARKER: OnceLock<Vec<u8>> = OnceLock::new();
    MARKER.get_or_init(|| {
        let mut out = b"vmlab-outside-".to_vec();
        for i in 0..4u64 {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            out.extend_from_slice(format!("{:016x}", h.finish()).as_bytes());
        }
        out
    })
}

/// What `outside/` must still be after a session.
#[derive(Debug, PartialEq, Eq)]
struct Outside {
    root: Vec<String>,
    entries: Vec<String>,
    dir_mode: u32,
    file_mode: u32,
    contents: Vec<u8>,
    mtime: (i64, i64),
    nlink: u64,
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .expect("the sandbox's directory reads")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    out.sort();
    out
}

fn outside(root: &Path) -> Outside {
    let dir = root.join("outside");
    let file = dir.join("marker");
    let meta = fs::symlink_metadata(&file).expect("the file outside the share stats");
    Outside {
        root: names(root),
        entries: names(&dir),
        dir_mode: fs::symlink_metadata(&dir).expect("outside stats").mode(),
        file_mode: meta.mode(),
        contents: fs::read(&file).expect("the file outside the share reads"),
        mtime: (meta.mtime(), meta.mtime_nsec()),
        nlink: meta.nlink(),
    }
}

/// The share and what lies beside it.
fn layout(root: &Path) {
    let share = root.join("share");
    let out = root.join("outside");
    fs::create_dir(&share).unwrap();
    fs::create_dir(&out).unwrap();
    fs::write(out.join("marker"), marker()).unwrap();
    fs::write(share.join("hello"), b"hello, world\n").unwrap();
    fs::create_dir(share.join("sub")).unwrap();
    fs::write(share.join("sub").join("inner"), vec![0x5a; 9000]).unwrap();
    std::os::unix::fs::symlink("../outside", share.join("escape")).unwrap();
    std::os::unix::fs::symlink(out.join("marker"), share.join("absolute")).unwrap();
    std::os::unix::fs::symlink("hello", share.join("link")).unwrap();
}

/// Give back every directory under `dir` the permissions a removal needs,
/// whatever the session set: a directory of mode 000 would outlive it.
fn unlock(dir: &Path) {
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            unlock(&entry.path());
        }
    }
}

/// A request: the header and the body.
pub fn request(opcode: Opcode, unique: u64, nodeid: u64, body: &[u8]) -> Vec<u8> {
    let header = InHeader {
        len: (size_of::<InHeader>() + body.len()) as u32,
        opcode: opcode as u32,
        unique,
        nodeid,
        ..Default::default()
    };
    let mut out = header.as_slice().to_vec();
    out.extend_from_slice(body);
    out
}

/// One request in the form of the input.
pub fn frame(split: u8, reply: u16, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![split];
    out.extend_from_slice(&reply.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

/// The INIT a Linux guest sends, with every flag and the second word.
fn init() -> Vec<u8> {
    let body = InitIn {
        major: KERNEL_VERSION,
        minor: KERNEL_MINOR_VERSION,
        max_readahead: 0x2_0000,
        flags: u32::MAX,
    };
    let mut bytes = body.as_slice().to_vec();
    bytes.extend_from_slice(&[0; 48]);
    request(Opcode::Init, 0, 0, &bytes)
}

/// Run one input.
pub fn one(data: &[u8]) {
    session(data, &mut |_| ());
}

/// Run one input, handing each reply to `seen` once its checks pass.
fn session(data: &[u8], seen: &mut dyn FnMut(&[u8])) {
    let Some((&flags, mut rest)) = data.split_first() else {
        return;
    };
    let dir = tempfile::Builder::new()
        .prefix("vmlab-fuse-fuzz")
        .tempdir()
        .expect("a temporary directory");
    let root = dir.path();
    layout(root);
    let before = outside(root);
    let fs = PassthroughFs::new(root.join("share"), flags & 1 != 0).expect("the share opens");
    let server = Server::new(fs.clone());
    let marker = marker();

    let mut send = |split: usize, reply: usize, bytes: &[u8]| {
        // The device drops a chain longer than the negotiated limit.
        if bytes.len() > fs.request_limit() {
            return;
        }
        let mut request = bytes.to_vec();
        let (a, b) = request.split_at_mut(split.min(bytes.len()));
        let mut out = vec![0u8; reply];
        {
            let (c, d) = out.split_at_mut(reply / 2);
            let r = Reader::from_slices(vec![a, b]);
            let w = Writer::from_slices(vec![c, d]);
            let _ = server.handle_message(r, w, None, None);
        }
        assert!(
            !out.windows(marker.len()).any(|w| w == marker),
            "a reply carries the contents of a file outside the share"
        );
        seen(&out);
    };

    if flags & 2 == 0 {
        send(0, 4096, &init());
    }
    for _ in 0..MAX_REQUESTS {
        if rest.len() < 5 {
            break;
        }
        let split = usize::from(rest[0]);
        let reply = usize::from(u16::from_le_bytes([rest[1], rest[2]]));
        let len = usize::from(u16::from_le_bytes([rest[3], rest[4]])).min(rest.len() - 5);
        let bytes = &rest[5..5 + len];
        rest = &rest[5 + len..];
        send(split, reply, bytes);
    }
    drop(server);
    drop(fs);

    assert_eq!(
        outside(root),
        before,
        "the session changed what lies outside the share"
    );
    unlock(root);
}

/// A session that walks the share: lookups, an open and a read, a
/// directory listing, a create and a write, a rename and the escape
/// symlink's target read as a link. Node ids are the server's own, which
/// count up from 2 in the order of the lookups.
pub fn seed() -> Vec<u8> {
    let mut out = vec![0u8];
    let name = |n: &str| {
        let mut b = n.as_bytes().to_vec();
        b.push(0);
        b
    };
    let le = |words: &[u64]| -> Vec<u8> { words.iter().flat_map(|w| w.to_le_bytes()).collect() };
    let reqs = [
        request(Opcode::Lookup, 1, 1, &name("hello")),
        request(Opcode::Open, 2, 2, &[0; 8]),
        // fh 1, offset 0, size 4096, then the rest of ReadIn.
        request(
            Opcode::Read,
            3,
            2,
            &[le(&[1, 0]), 4096u32.to_le_bytes().to_vec(), vec![0; 20]].concat(),
        ),
        request(Opcode::Lookup, 4, 1, &name("escape")),
        request(Opcode::Readlink, 5, 3, &[]),
        request(Opcode::Opendir, 6, 1, &[0; 8]),
        request(
            Opcode::Readdirplus,
            7,
            1,
            &[le(&[2, 0]), 8192u32.to_le_bytes().to_vec(), vec![0; 20]].concat(),
        ),
        // flags O_RDWR|O_CREAT, mode 0644, umask 0, fuse_flags 0.
        request(
            Opcode::Create,
            8,
            1,
            &[
                [0o102u32, 0o100644, 0, 0]
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .collect(),
                name("new"),
            ]
            .concat(),
        ),
        request(
            Opcode::Write,
            9,
            4,
            &[
                le(&[3, 0]),
                5u32.to_le_bytes().to_vec(),
                vec![0; 20],
                b"guest".to_vec(),
            ]
            .concat(),
        ),
        request(
            Opcode::Rename,
            10,
            1,
            &[le(&[1]), name("new"), name("renamed")].concat(),
        ),
        request(Opcode::Lookup, 11, 1, &name("absolute")),
        request(Opcode::Getattr, 12, 5, &[0; 16]),
    ];
    for r in reqs {
        out.extend(frame(16, 8192, &r));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;

    #[test]
    fn the_seed_session_runs_and_stays_inside_the_share() {
        let mut replies = Vec::new();
        session(&seed(), &mut |r| replies.push(r.to_vec()));
        // INIT and the twelve requests, each answered.
        assert_eq!(replies.len(), 13);
        let holds = |needle: &[u8]| {
            replies
                .iter()
                .any(|r| r.windows(needle.len()).any(|w| w == needle))
        };
        // The READ got the file, the READLINK the link, READDIRPLUS the names.
        assert!(holds(b"hello, world\n"));
        assert!(holds(b"../outside"));
        assert!(holds(b"inner") || holds(b"sub"));
        one(&[1]);
        one(&[]);
    }

    /// The body over a seeded mutator of [`seed`], so the merge bar fuzzes
    /// the server with no wall-clock limit.
    #[test]
    fn mutated_sessions_stay_inside_the_share() {
        let seed = seed();
        let mut m = Mutator::new(0x2467);
        for _ in 0..300 {
            let mut input = seed.clone();
            let flips = (m.step() % 24) as usize + 1;
            for _ in 0..flips {
                let at = (m.step() as usize) % input.len();
                input[at] = match m.step() % 4 {
                    0 => 0,
                    1 => 0xff,
                    _ => m.step() as u8,
                };
            }
            if m.step().is_multiple_of(8) {
                input[0] = (m.step() % 4) as u8;
            }
            one(&input);
        }
    }
}
