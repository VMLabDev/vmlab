//! One pass over file contents. K7 needs the total before the first byte,
//! including the two JSON entries. SHA-256 hex strings have fixed width.

use std::fs::File;
use std::io::{self, Read};

use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};

use super::{Plan, Source};
use crate::freeze::base::{BaseManifest, DIGESTS_FILE, DigestEntry, Digests, MANIFEST_FILE};

fn size(source: &Source) -> Result<u64> {
    Ok(match source {
        Source::File(path) => path.metadata()?.len(),
        Source::Record(bytes) => bytes.len() as u64,
        Source::Directory => 0,
        Source::Disk(..) => unreachable!("disks staged before streaming"),
    })
}

fn placeholder(name: &str, size: u64) -> DigestEntry {
    DigestEntry {
        path: name.into(),
        sha256: "0".repeat(64),
        size,
    }
}

fn measure(plan: &mut Plan) -> Result<(Vec<u8>, Digests)> {
    let mut digests = Digests::default();
    let mut payload = 0u64;
    for (name, source) in &plan.entries {
        if !matches!(source, Source::Directory) {
            let len = size(source)?;
            payload = payload
                .checked_add(len)
                .ok_or_else(|| anyhow::anyhow!("archive too large"))?;
            digests.insert(placeholder(name, len));
        }
    }
    // Adding a digit to unpacked_bytes can grow both JSON entries.
    loop {
        let manifest = plan.manifest.to_json();
        digests.insert(placeholder(MANIFEST_FILE, manifest.len() as u64));
        let index = digests.to_json();
        let total = payload
            .checked_add((manifest.len() + index.len()) as u64)
            .ok_or_else(|| anyhow::anyhow!("archive too large"))?;
        if total == plan.manifest.unpacked_bytes {
            BaseManifest::parse(&manifest)?;
            Digests::parse(&index)?;
            return Ok((manifest, digests));
        }
        plan.manifest.unpacked_bytes = total;
    }
}

struct HashingReader<R> {
    inner: R,
    hash: Sha256,
    bytes: u64,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
}

fn append(
    tar: &mut tar::Builder<impl io::Write>,
    digests: &mut Digests,
    name: &str,
    input: impl Read,
    mode: u32,
) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    let Some(entry) = digests.get(name) else {
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        tar.append_data(&mut header, name, io::empty())?;
        return Ok(());
    };
    let size = entry.size;
    header.set_size(size);
    let mut reader = HashingReader {
        inner: input,
        hash: Sha256::new(),
        bytes: 0,
    };
    tar.append_data(&mut header, name, &mut reader)?;
    ensure!(
        reader.bytes == size,
        "frozen file changed size during export"
    );
    digests.insert(DigestEntry {
        path: name.into(),
        sha256: hex::encode(reader.hash.finalize()),
        size,
    });
    Ok(())
}

pub(super) fn write(mut plan: Plan, file: &File) -> Result<()> {
    let (manifest, mut digests) = measure(&mut plan)?;
    let mut tar = tar::Builder::new(zstd::Encoder::new(file, 3)?);
    append(
        &mut tar,
        &mut digests,
        MANIFEST_FILE,
        manifest.as_slice(),
        0o600,
    )?;
    for (name, source) in plan.entries {
        match source {
            Source::File(path) => {
                use std::os::unix::fs::PermissionsExt;
                let input = File::open(path)?;
                let mode = input.metadata()?.permissions().mode() & 0o777;
                append(&mut tar, &mut digests, &name, input, mode)?;
            }
            Source::Record(bytes) => {
                append(&mut tar, &mut digests, &name, bytes.as_slice(), 0o600)?
            }
            Source::Directory => append(&mut tar, &mut digests, &name, io::empty(), 0o700)?,
            Source::Disk(..) => unreachable!("disks staged before streaming"),
        }
    }
    let index = digests.to_json();
    let mut header = tar::Header::new_gnu();
    header.set_size(index.len() as u64);
    header.set_mode(0o600);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    tar.append_data(&mut header, DIGESTS_FILE, index.as_slice())?;
    tar.into_inner()?.finish()?;
    Ok(())
}
