//! Apple files in a template (PRD §22.9, rules C2 and C3): `vmlab template
//! push` refuses a template holding a file licensed by Apple.
//!
//! The same rule as `scripts/apple_assets.py`, which the merge bar and the
//! release apply: a file is an Apple file when it has an Apple extension, an
//! Apple container signature (an Image4 header, an IPSW archive, an Apple
//! disk image), or the size and sha256 an entry of
//! `hv/apple-assets/MANIFEST.toml` records. The manifest is compiled in.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// `hv/apple-assets/MANIFEST.toml`, as this binary was built with it.
const MANIFEST: &str = include_str!("../../hv/apple-assets/MANIFEST.toml");

/// The extensions of Apple's restore images, Image4 files and trust caches.
pub const EXTENSIONS: [&str; 5] = [".ipsw", ".im4p", ".img4", ".im4m", ".trustcache"];

/// The IA5String tags an Image4 container opens with.
const IMAGE4_TAGS: [&[u8; 4]; 4] = [b"IMG4", b"IM4P", b"IM4M", b"IM4R"];

/// The members at the top of an IPSW, a zip archive.
const IPSW_MEMBERS: [&str; 2] = ["BuildManifest.plist", "Restore.plist"];

const HEAD: usize = 64;
const TAIL: usize = 512;
/// How much of a zip's end is searched for its end-of-central-directory
/// record: the record and the longest comment it can carry.
const ZIP_END: u64 = 22 + 0xffff;
/// The largest central directory read; an IPSW's is far smaller.
const ZIP_DIRECTORY_MAX: u64 = 64 << 20;

/// One manifest entry, the fields the refusal reads.
#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub path: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    asset: Vec<Asset>,
}

impl Asset {
    /// The path relative to the repository, `{version}` filled once known.
    pub fn repo_path(&self) -> String {
        let path = if self.version.is_empty() {
            self.path.clone()
        } else {
            self.path.replace("{version}", &self.version)
        };
        format!("hv/apple-assets/{path}")
    }
}

/// The compiled-in manifest's entries.
pub fn manifest() -> Result<Vec<Asset>> {
    parse_manifest(MANIFEST)
}

/// The name of the manifest entry of the restore image of macOS 13.5, which
/// a macOS template build reads (phase macos-m1, A2).
pub const RESTORE_IMAGE: &str = "restore-image";

/// The name of the manifest entry of the restore image of macOS 27.3.1
/// (card #3258).
pub const RESTORE_IMAGE_27_3_1: &str = "restore-image-27.3.1";

/// The compiled-in manifest's entry `name`.
pub fn entry(name: &str) -> Result<Asset> {
    manifest()?
        .into_iter()
        .find(|a| a.name == name)
        .with_context(|| format!("hv/apple-assets/MANIFEST.toml has no entry {name:?}"))
}

/// Where the user puts the restore image, relative to the repository, for
/// the words of a refusal.
pub fn restore_image_path() -> String {
    entry(RESTORE_IMAGE)
        .map(|a| a.repo_path())
        .unwrap_or_else(|_| "hv/apple-assets/macos/<version>/restore.ipsw".into())
}

/// The Apple file of manifest entry `name` for a test (rule F3 of phase
/// macos-m1, the Rust side of `scripts/apple_assets.py`'s `require`): the
/// file in the directory `VMLAB_APPLE_ASSETS` names, else in this
/// checkout's `hv/apple-assets/`. `Err` holds the words of the skip, which
/// name the manifest path; a test prints them and returns.
pub fn require(name: &str) -> std::result::Result<std::path::PathBuf, String> {
    let asset = entry(name).map_err(|e| format!("{e:#}"))?;
    if asset.path.contains("{version}") && asset.version.is_empty() {
        return Err(format!(
            "needs the Apple file {} (its version is open, QM1)",
            asset.repo_path()
        ));
    }
    let rel = asset
        .repo_path()
        .trim_start_matches("hv/apple-assets/")
        .to_string();
    let dirs = std::env::var_os("VMLAB_APPLE_ASSETS")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain([Path::new(env!("CARGO_MANIFEST_DIR")).join("hv/apple-assets")]);
    for dir in dirs {
        let path = dir.join(&rel);
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(format!(
        "needs the Apple file {}, absent",
        asset.repo_path()
    ))
}

/// The directory `rel` of the user's Apple files for a test, as [`require`]
/// looks a file up: under `VMLAB_APPLE_ASSETS`, else under this checkout's
/// `hv/apple-assets/`. `Err` holds the words of the skip, which name the
/// path (card MC12r: the install folder of a version with no restore
/// image).
pub fn require_dir(rel: &str) -> std::result::Result<std::path::PathBuf, String> {
    let dirs = std::env::var_os("VMLAB_APPLE_ASSETS")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain([Path::new(env!("CARGO_MANIFEST_DIR")).join("hv/apple-assets")]);
    for dir in dirs {
        let path = dir.join(rel);
        if path.is_dir() {
            return Ok(path);
        }
    }
    Err(format!(
        "needs the folder hv/apple-assets/{rel} of the user's Apple files, absent"
    ))
}

fn parse_manifest(text: &str) -> Result<Vec<Asset>> {
    let manifest: Manifest = toml::from_str(text).context("hv/apple-assets/MANIFEST.toml")?;
    anyhow::ensure!(
        manifest.schema == 1,
        "hv/apple-assets/MANIFEST.toml: schema must be 1"
    );
    Ok(manifest.asset)
}

/// The Image4 tag a DER SEQUENCE opening `head` carries.
fn image4_tag(head: &[u8]) -> Option<&'static str> {
    if head.len() < 2 || head[0] != 0x30 {
        return None;
    }
    let mut offset = 2;
    if head[1] & 0x80 != 0 {
        let count = usize::from(head[1] & 0x7f);
        if !(1..=4).contains(&count) {
            return None;
        }
        offset += count;
    }
    if head.get(offset..offset + 2)? != b"\x16\x04" {
        return None;
    }
    let tag = head.get(offset + 2..offset + 6)?;
    IMAGE4_TAGS
        .iter()
        .find(|t| t.as_slice() == tag)
        .map(|t| std::str::from_utf8(t.as_slice()).expect("ASCII tag"))
}

/// Which Apple container a file with this `head` (its first bytes) and
/// `tail` (its last 512) is.
pub fn signature(head: &[u8], tail: &[u8]) -> Option<String> {
    if let Some(tag) = image4_tag(head) {
        return Some(format!("an {tag} container"));
    }
    // UDIF: a disk image ends in a 512-byte trailer opening with `koly`.
    if tail.len() >= TAIL && &tail[tail.len() - TAIL..tail.len() - TAIL + 4] == b"koly" {
        return Some("an Apple disk image (UDIF)".into());
    }
    if head.get(32..36) == Some(b"NXSB") {
        return Some("an APFS container".into());
    }
    None
}

/// Why a file named `name` is an Apple file by its extension.
pub fn name_refusal(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if let Some(e) = EXTENSIONS.iter().find(|e| lower.ends_with(*e)) {
        return Some(format!("has the Apple extension {e}"));
    }
    // The mark file of a template made from the user's Apple files (phase
    // macos-m1, A3).
    (Path::new(name).file_name() == Some(std::ffi::OsStr::new(super::store::APPLE_DERIVED_FILE)))
        .then(|| "is the mark of a template made from Apple files (apple-derived)".to_string())
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u16::from_le_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u32::from_le_bytes(
        b.get(at..at + 4)?.try_into().ok()?,
    )))
}

pub(crate) fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// The central directory of the zip archive `file` (of `size` bytes), with
/// ZIP64's records followed. `None` for a file that is not a well-formed
/// zip, or whose directory is larger than [`ZIP_DIRECTORY_MAX`].
pub(crate) fn zip_directory(file: &mut File, size: u64) -> Result<Option<Vec<u8>>> {
    let start = size.saturating_sub(ZIP_END);
    file.seek(SeekFrom::Start(start))?;
    let mut end = Vec::new();
    file.by_ref().take(ZIP_END).read_to_end(&mut end)?;
    let Some(eocd) = end.windows(4).rposition(|w| w == b"PK\x05\x06") else {
        return Ok(None);
    };
    let record = &end[eocd..];
    let (Some(mut dir_size), Some(mut dir_offset)) = (u32_at(record, 12), u32_at(record, 16))
    else {
        return Ok(None);
    };
    if dir_size == 0xffff_ffff || dir_offset == 0xffff_ffff {
        // ZIP64: the locator sits just before the end record.
        let Some(locator) = eocd.checked_sub(20).map(|at| &end[at..eocd]) else {
            return Ok(None);
        };
        if &locator[..4] != b"PK\x06\x07" {
            return Ok(None);
        }
        let Some(record_at) = u64_at(locator, 8) else {
            return Ok(None);
        };
        let mut record = [0u8; 56];
        file.seek(SeekFrom::Start(record_at))?;
        if file.read_exact(&mut record).is_err() || &record[..4] != b"PK\x06\x06" {
            return Ok(None);
        }
        dir_size = u64_at(&record, 40).unwrap_or(0);
        dir_offset = u64_at(&record, 48).unwrap_or(0);
    }
    if dir_size > ZIP_DIRECTORY_MAX || dir_offset.saturating_add(dir_size) > size {
        return Ok(None);
    }
    let mut dir = vec![0u8; dir_size as usize];
    file.seek(SeekFrom::Start(dir_offset))?;
    file.read_exact(&mut dir)?;
    Ok(Some(dir))
}

/// Whether the zip archive `file` (of `size` bytes) has an IPSW's manifest
/// at its top. A file that is not a well-formed zip is not one.
fn is_ipsw(file: &mut File, size: u64) -> Result<bool> {
    let Some(dir) = zip_directory(file, size)? else {
        return Ok(false);
    };
    let mut at = 0usize;
    while dir.get(at..at + 4) == Some(b"PK\x01\x02") {
        let (Some(name_len), Some(extra), Some(comment)) = (
            u16_at(&dir, at + 28),
            u16_at(&dir, at + 30),
            u16_at(&dir, at + 32),
        ) else {
            break;
        };
        let name_end = at + 46 + name_len as usize;
        let Some(name) = dir.get(at + 46..name_end) else {
            break;
        };
        if IPSW_MEMBERS.iter().any(|m| m.as_bytes() == name) {
            return Ok(true);
        }
        at = name_end + (extra + comment) as usize;
    }
    Ok(false)
}

/// Why the regular file at `path` is an Apple file.
pub fn file_refusal(path: &Path, entries: &[Asset]) -> Result<Option<String>> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    if let Some(why) = name.as_deref().and_then(name_refusal) {
        return Ok(Some(why));
    }
    let mut file = vmlab_disk::shared::open(path)
        .with_context(|| format!("reading {}", path.display()))?;
    let size = file.metadata()?.len();
    let mut head = Vec::with_capacity(HEAD);
    (&mut file).take(HEAD as u64).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL as u64)))?;
    let mut tail = Vec::with_capacity(TAIL);
    (&mut file).take(TAIL as u64).read_to_end(&mut tail)?;
    if let Some(found) = signature(&head, &tail) {
        return Ok(Some(format!("is {found}")));
    }
    if head.starts_with(b"PK") && is_ipsw(&mut file, size)? {
        return Ok(Some("is an IPSW archive".into()));
    }
    let mut digest = None;
    for entry in entries {
        if entry.sha256.is_empty() || entry.size != size {
            continue;
        }
        if digest.is_none() {
            file.seek(SeekFrom::Start(0))?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            digest = Some(hex::encode(hasher.finalize()));
        }
        if digest.as_deref() == Some(entry.sha256.as_str()) {
            return Ok(Some(format!(
                "is the manifest entry {} ({})",
                entry.name,
                entry.repo_path()
            )));
        }
    }
    Ok(None)
}

/// The first Apple file under the template directory `dir`, and why: a
/// registry push refuses the template (rule C2). Symlinks are not followed.
pub fn template_refusal(dir: &Path) -> Result<Option<String>> {
    let entries = manifest()?;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let mut children: Vec<_> = std::fs::read_dir(&next)
            .with_context(|| format!("listing {}", next.display()))?
            .collect::<std::io::Result<_>>()?;
        children.sort_by_key(|c| c.file_name());
        for child in children {
            let kind = child.file_type()?;
            let path = child.path();
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file()
                && let Some(why) = file_refusal(&path, &entries)?
            {
                let shown = path.strip_prefix(dir).unwrap_or(&path).display();
                return Ok(Some(format!("{shown} {why}")));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    //! Every Apple file here is made-up bytes with the header magic, never a
    //! real Apple file (rule C2).
    use super::*;

    fn image4(tag: &[u8; 4], body_len: usize) -> Vec<u8> {
        let mut inner = b"\x16\x04".to_vec();
        inner.extend_from_slice(tag);
        inner.extend(std::iter::repeat_n(b'x', body_len));
        let mut out = vec![0x30];
        if inner.len() < 0x80 {
            out.push(inner.len() as u8);
        } else {
            out.push(0x82);
            out.extend_from_slice(&(inner.len() as u16).to_be_bytes());
        }
        out.extend(inner);
        out
    }

    /// A stored (uncompressed) zip with the named empty members.
    fn zip(names: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for name in names {
            let offset = out.len() as u32;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&[0; 12]);
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            dir.extend_from_slice(b"PK\x01\x02");
            dir.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            dir.extend_from_slice(&[0; 12]);
            dir.extend_from_slice(&(name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 12]);
            dir.extend_from_slice(&offset.to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
        }
        let dir_offset = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&dir_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn write(dir: &Path, name: &str, data: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn the_compiled_manifest_parses_and_names_its_paths_under_the_directory() {
        let entries = manifest().unwrap();
        assert!(!entries.is_empty());
        for entry in &entries {
            assert!(entry.repo_path().starts_with("hv/apple-assets/"));
        }
        assert!(parse_manifest("schema = 2\nasset = []\n").is_err());
    }

    #[test]
    fn image4_headers_are_found_with_short_and_long_lengths() {
        for tag in IMAGE4_TAGS {
            assert!(image4_tag(&image4(tag, 10)).is_some());
            assert!(image4_tag(&image4(tag, 300)).is_some());
        }
        assert_eq!(image4_tag(b"\x30\x06\x16\x04ABCD"), None);
        assert_eq!(image4_tag(b"IMG4 in plain text"), None);
    }

    #[test]
    fn disk_images_are_found_and_ordinary_bytes_are_not() {
        let mut udif = vec![0u8; 4096];
        udif.extend_from_slice(b"koly");
        udif.extend(std::iter::repeat_n(0, 508));
        assert!(signature(b"", &udif[udif.len() - TAIL..]).is_some());
        let mut apfs = vec![0u8; 32];
        apfs.extend_from_slice(b"NXSB");
        assert!(signature(&apfs, b"").is_some());
        assert_eq!(signature(b"QFI\xfb\x00\x00\x00\x03", &[0; TAIL]), None);
    }

    #[test]
    fn extensions_are_refused_in_any_case() {
        for name in ["restore.ipsw", "x.IM4P", "k.img4", "a.im4m", "s.trustcache"] {
            assert!(name_refusal(name).is_some(), "{name}");
        }
        assert_eq!(name_refusal("disk.qcow2"), None);
    }

    #[test]
    fn an_ipsw_is_told_from_a_plain_zip() {
        let dir = tempfile::tempdir().unwrap();
        let ipsw = write(
            dir.path(),
            "a.zip",
            &zip(&["Firmware/x.txt", "BuildManifest.plist"]),
        );
        let plain = write(dir.path(), "b.zip", &zip(&["notes.txt"]));
        assert_eq!(
            file_refusal(&ipsw, &[]).unwrap().as_deref(),
            Some("is an IPSW archive")
        );
        assert_eq!(file_refusal(&plain, &[]).unwrap(), None);
    }

    #[test]
    fn a_manifest_digest_is_refused_by_size_and_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"stand-in for a known Apple file";
        let entry = Asset {
            name: "restore-image".into(),
            path: "macos/{version}/restore.ipsw".into(),
            version: "99.0".into(),
            size: data.len() as u64,
            sha256: hex::encode(Sha256::digest(data)),
        };
        let hit = write(dir.path(), "disk.qcow2", data);
        let why = file_refusal(&hit, std::slice::from_ref(&entry))
            .unwrap()
            .unwrap();
        assert!(
            why.contains("hv/apple-assets/macos/99.0/restore.ipsw"),
            "{why}"
        );
        let miss = write(dir.path(), "other", &[b'y'; 31]);
        assert_eq!(file_refusal(&miss, &[entry]).unwrap(), None);
    }

    #[test]
    fn a_template_holding_an_apple_file_is_refused_and_a_plain_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "meta.json", b"{}");
        write(dir.path(), "disk.qcow2", b"QFI\xfb\x00\x00\x00\x03");
        assert_eq!(template_refusal(dir.path()).unwrap(), None);
        write(dir.path(), "extra/kernel.bin", &image4(b"IM4P", 40));
        let why = template_refusal(dir.path()).unwrap().unwrap();
        assert!(why.starts_with("extra/kernel.bin is an IM4P"), "{why}");
    }
}
