//! The build of a macOS template for the Apple M1 machine (phase macos-m1,
//! A2 and A3 of `hv/docs/plans/phase-macos-m1/DESIGN.md`, card MC14).
//!
//! A macOS template is a `board = "j274"` template on the `macos-m1`
//! profile, built from the user's restore image of the release that its
//! `version` names ([`Version::declared`]): the file of a manifest entry
//! `restore-image…` (`hv/apple-assets/MANIFEST.toml`), which the user
//! fetched and names by path. vmlab downloads no Apple file (C2). The build:
//!
//! 1. checks that the file is that restore image, by its size and its
//!    SHA-256, and that the host configuration has the key of each
//!    encrypted image in it ([`archive_key`]);
//! 2. takes the macOS boot set out of it as the image holds it (RA1): the
//!    kernel file, the device tree, the static trust cache and the SEP
//!    firmware that the J274's build identity selects, and the two
//!    [`MONITORS`] of 27.3.1. Those of 13.5 are checked by the size and
//!    SHA-256 that card MC2 measured (`MC2-REPORT.md`, "The boot set"),
//!    those of 27.3.1 by the digests of the image's build manifest. They are sealed beside the disk, as `store::M1N1_FILE` sits
//!    beside an Asahi disk, and the boot stage of vmlab-hv reads them
//!    (`Boot::AppleKernelCollection`);
//! 3. composes the disk with the disk composer of B6b (MN20, card MC12;
//!    `vmlab_hv_firmware::apple::apfs::write::disk`): the user's system
//!    volume from the image's `OS` member ([`OS_MEMBER`]), made again
//!    sealed and with a snapshot, its file data in place (card MC12d,
//!    #2787), the data volume with the firmlink targets and the agent of
//!    MC13 with its launch description, the Preboot volume with the four
//!    files of the boot set and the root hash file of the `OS` member
//!    (FB9), and an empty VM volume, behind a GPT. The parts of the
//!    composer are a list here ([`COMPOSER`]); while one is missing the
//!    build refuses, naming it and its card. The `OS` member of the restore
//!    image is a UDIF disk image (MU18), which the composer reads through
//!    the UDIF reader of card MC12-u (`vmlab_hv_firmware::apple::udif`),
//!    decoding its chunks as it reads; what it cannot read it refuses by
//!    name.
//!
//! The template the build seals carries the mark `apple-derived` (A3,
//! `store::APPLE_DERIVED_FILE`): `template push`, `export` and the release
//! refuse it.
//!
//! The zip reader here reads the restore image's central directory
//! (ZIP64 included) and one member at a time, stored or deflated: the
//! members of the boot set are small, and nothing else of the image is read.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256, Sha384};

use super::apple_assets::{self, Asset, u16_at, u32_at, u64_at};
use super::archive_key::{self, APP_CRYPTEX, OS_CRYPTEX, SYSTEM};
use super::build_manifest;
use crate::config::host::{AppleHost, HostConfig};
use vmlab_disk::shared;
use vmlab_hv_firmware::apple::aea::{self, Aea};
use vmlab_hv_firmware::apple::apfs::write::{content, disk};
use vmlab_hv_firmware::apple::apfs::{Source, Window};

pub mod checks;

/// One file of the macOS boot set, as the restore image of the manifest
/// holds it, and the name it is sealed under beside the template's disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootFile<'a> {
    /// The key of the build identity that selects it.
    pub key: &'a str,
    /// Its path in the restore image.
    pub member: &'a str,
    /// The name it is sealed under in the version directory.
    pub file: &'a str,
    /// Its size in bytes, as card MC2 measured it.
    pub size: u64,
    /// Its SHA-256, as card MC2 measured it.
    pub sha256: &'a str,
}

/// The key of the SEP firmware in a build identity and in [`BOOT_SET`].
pub const SEP_KEY: &str = "SEP";

/// The boot set of macOS 13.5 (22G74) for the J274 (`j274ap`), from the
/// table "The boot set" of `MC2-REPORT.md` (card #1726): names, sizes and
/// digests, facts of the user's file and none of its content.
pub const BOOT_SET: [BootFile<'static>; 4] = [
    BootFile {
        key: "KernelCache",
        member: "kernelcache.release.mac13g",
        file: "macos-kernelcache.im4p",
        size: 25_579_919,
        sha256: "49847f11a6880e37867ef85fce54ea80e8a15cd41074182a25b0496eafb00bd8",
    },
    BootFile {
        key: "DeviceTree",
        member: "Firmware/all_flash/DeviceTree.j274ap.im4p",
        file: "macos-devicetree.im4p",
        size: 36_581,
        sha256: "7a5e91b880a3b5623e6255bd0c724b676e58358543b489d45b8eb1669cf4a27b",
    },
    BootFile {
        key: "StaticTrustCache",
        member: "Firmware/096-63007-081.dmg.trustcache",
        file: "macos-static.trustcache",
        size: 329_161,
        sha256: "aa1e7c6c505c10656d0adfafed1b6cc6e298079b191857a75662151a5979cd9f",
    },
    BootFile {
        key: SEP_KEY,
        member: "Firmware/all_flash/sep-firmware.j274.RELEASE.im4p",
        file: "macos-sep-firmware.im4p",
        size: 6_179_054,
        sha256: "021bea9c01646b2ffb17c910a4fda886a585d8c9a086a20405d7089f1e5a9acb",
    },
];

/// The device class of the J274 in the build identities of a restore image.
pub const DEVICE_CLASS: &str = "j274ap";

/// The two monitors that a later kernel needs beside the files of
/// [`BOOT_SET`], each by its key in a build identity and the name it is
/// taken out under: the page table monitor and the trusted execution
/// monitor (card #3258). A version without them, as 13.5, has neither key.
pub const MONITORS: [(&str, &str); 2] = [
    ("Ap,SecurePageTableMonitor", "macos-sptm.im4p"),
    ("Ap,TrustedExecutionMonitor", "macos-txm.im4p"),
];

/// Every file that a macOS version can have beside its disk.
pub(super) const FILES: [&str; 8] = [
    BOOT_SET[0].file,
    BOOT_SET[1].file,
    BOOT_SET[2].file,
    BOOT_SET[3].file,
    MONITORS[0].1,
    MONITORS[1].1,
    crate::freeze::plan::SEP_STATE,
    crate::freeze::plan::SEP_SESSION,
];

/// The macOS boot set a version directory carries: the paths that the boot
/// stage of vmlab-hv reads (`Boot::AppleKernelCollection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootSet {
    pub kernelcache: PathBuf,
    pub device_tree: PathBuf,
    pub trust_cache: PathBuf,
    pub sep_firmware: PathBuf,
    /// The files of [`MONITORS`], in their order, for a release whose
    /// kernel runs under them.
    pub monitors: Option<[PathBuf; 2]>,
    /// The macOS release that the files are of.
    pub release: Version,
}

impl BootSet {
    /// The boot set's files in the version directory `dir`, without the
    /// monitors: the set of 13.5.
    pub fn in_dir(dir: &Path) -> BootSet {
        let [kernel, tree, trust, sep] = BOOT_SET.map(|f| dir.join(f.file));
        BootSet {
            kernelcache: kernel,
            device_tree: tree,
            trust_cache: trust,
            sep_firmware: sep,
            monitors: None,
            release: Version::V13_5,
        }
    }

    /// The boot set of `release` in the directory `dir`.
    pub fn of_release(dir: &Path, release: Version) -> BootSet {
        BootSet {
            monitors: release
                .monitored()
                .then(|| MONITORS.map(|(_, file)| dir.join(file))),
            release,
            ..BootSet::in_dir(dir)
        }
    }

    /// The boot set of a template of the version `version` in its directory
    /// `dir`. A template from before the version named the release is of
    /// 13.5.
    pub fn of_version(dir: &Path, version: &str) -> BootSet {
        BootSet::of_release(dir, Version::built(version).unwrap_or_default())
    }

    /// The release that the set boots.
    pub fn release(&self) -> Version {
        self.release
    }

    /// Whether the kernel of the release puts its key store requests in the
    /// form that vmlab-hv's key bags read (card #3678): not that of 13.
    pub fn has_key_bags(&self) -> bool {
        self.release.has_key_bags()
    }

    /// The key bags' state that belongs to the disk beside this set. There
    /// when the build of the template booted it.
    pub fn sep_state(&self) -> PathBuf {
        self.sep_firmware
            .with_file_name(crate::freeze::plan::SEP_STATE)
    }

    /// The fields for the state of a session beside [`BootSet::sep_state`]
    /// (card #3694). There when the template names a `sep_session`.
    pub fn sep_session(&self) -> PathBuf {
        self.sep_state()
            .with_file_name(crate::freeze::plan::SEP_SESSION)
    }

    /// Put a copy of [`BootSet::sep_state`] at `state` and one of
    /// [`BootSet::sep_session`] beside it, readable by their owner only, or
    /// leave nothing there of what the set has not.
    pub fn copy_sep_files(&self, state: &Path) -> Result<()> {
        copy_private(&self.sep_state(), state)?;
        let session = state.with_file_name(crate::freeze::plan::SEP_SESSION);
        copy_private(&self.sep_session(), &session)
    }

    /// Copy the files of the set into the staging directory `staging`
    /// under their sealed names, so that the version the store installs
    /// from it carries them beside its disk (F4 of the review of MC14). A
    /// file of the set that is not there is refused by its name.
    pub fn seal_into(&self, staging: &Path) -> Result<()> {
        let missing = self.missing();
        ensure!(
            missing.is_empty(),
            "the macOS boot set to seal lacks {}",
            missing
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        for from in self.files() {
            let to = staging.join(from.file_name().context("a boot file has a name")?);
            shared::copy(from, &to).with_context(|| {
                format!(
                    "sealing the boot set's {} as {}",
                    from.display(),
                    to.display()
                )
            })?;
        }
        self.copy_sep_files(&staging.join(crate::freeze::plan::SEP_STATE))
    }

    /// The files of the set, in the order of [`BOOT_SET`] and then of
    /// [`MONITORS`].
    pub fn files(&self) -> Vec<&Path> {
        let four = [
            &self.kernelcache,
            &self.device_tree,
            &self.trust_cache,
            &self.sep_firmware,
        ];
        four.into_iter()
            .chain(self.monitors.iter().flatten())
            .map(PathBuf::as_path)
            .collect()
    }

    /// The files of the set that are not there.
    pub fn missing(&self) -> Vec<&Path> {
        self.files().into_iter().filter(|p| !p.is_file()).collect()
    }
}

/// Check the user's file `from`, a `sep_session` (card #3694), and replace
/// the file `to`, readable by its owner only, with its fields.
pub(crate) fn keep_sep_session(from: &Path, to: &Path) -> Result<()> {
    let keep = || -> std::io::Result<()> {
        let session = vmlab_hv_proto::sep_session::SepSession::read(from)?;
        // A temporary file has mode 600 from the start.
        let mut file = tempfile::NamedTempFile::new_in(to.parent().unwrap_or(Path::new(".")))?;
        std::io::Write::write_all(&mut file, session.text().as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(to).map_err(|error| error.error)?;
        Ok(())
    };
    keep().with_context(|| format!("sep_session {}", from.display()))
}

/// Replace the file `to` with a copy of `from` of mode 600, or remove it when
/// there is no `from`.
pub(super) fn copy_private(from: &Path, to: &Path) -> Result<()> {
    let copy = || -> std::io::Result<()> {
        let mut source = match shared::open(from) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return match std::fs::remove_file(to) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                };
            }
            source => source?,
        };
        // A temporary file has mode 600 from the start.
        let mut file = tempfile::NamedTempFile::new_in(to.parent().unwrap_or(Path::new(".")))?;
        std::io::copy(&mut source, &mut file)?;
        file.as_file().sync_all()?;
        file.persist(to).map_err(|error| error.error)?;
        Ok(())
    };
    copy().with_context(|| format!("copying {} to {}", from.display(), to.display()))
}

/// One part of the disk composer of B6b (the APFS writer, card MC12, the
/// table "The APFS writer of B6b, by its parts" of the design).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// The code of the part in the design.
    pub code: &'static str,
    /// What it writes.
    pub what: &'static str,
    /// The card that builds it.
    pub card: &'static str,
    /// Whether it is built, and where.
    pub built: Option<&'static str>,
}

/// The parts of the disk composer the build needs, as they stand. A part
/// is marked built when its writer is merged (in
/// `hv/crates/vmlab-hv-firmware/src/apple/apfs/write/`); the card that
/// builds a part flips its line.
pub const COMPOSER: [Part; 10] = [
    Part {
        code: "AW1",
        what: "the GPT, the container superblock, the checkpoint areas and maps",
        card: "MC12b1",
        built: Some("apfs::write, apfs::write::gpt"),
    },
    Part {
        code: "AW2",
        what: "the space manager",
        card: "MC12b2",
        built: Some("apfs::write::spaceman"),
    },
    Part {
        code: "AW3",
        what: "the object maps",
        card: "MC12b1",
        built: Some("apfs::write"),
    },
    Part {
        code: "AW4",
        what: "the B-tree writer",
        card: "MC12b1",
        built: Some("apfs::write::btree"),
    },
    Part {
        code: "AW5",
        what: "the volume superblocks and the volume group",
        card: "MC12b1",
        built: Some("apfs::write::volume"),
    },
    Part {
        code: "AW6",
        what: "the records of a writable volume: inodes, directory entries, data streams, extents",
        card: "MC12c-w1, MC12c-w2",
        built: Some("apfs::write::files, apfs::write::volume"),
    },
    Part {
        code: "AW7",
        what: "the sealed system volume in place, from the user's container",
        card: "MC12a, MC12c-w4",
        built: Some("apfs::write::inplace"),
    },
    Part {
        code: "AW8",
        what: "the snapshot the system boots from",
        card: "MC12c-w3",
        built: Some("apfs::write::volume"),
    },
    Part {
        code: "AW11",
        what: "the content: the Preboot volume, the data volume, the agent with its launch \
               description",
        card: "MC12d-w, MC12d-w2",
        built: Some("apfs::write::content"),
    },
    Part {
        code: "MN20",
        what: "the composer of the whole disk from its inputs",
        card: "MC12c-c",
        built: Some("apfs::write::disk"),
    },
];

/// Why the composer cannot write the disk of a macOS template from
/// `parts`: each missing part by its code, what it writes and its card.
/// `None` once every part is built.
pub fn composer_refusal(parts: &[Part]) -> Option<String> {
    let missing: Vec<String> = parts
        .iter()
        .filter(|p| p.built.is_none())
        .map(|p| format!("{} ({}, card {})", p.code, p.what, p.card))
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "the disk composer of B6b (phase macos-m1, card MC12) cannot write a macOS disk \
             yet: it lacks {}",
            missing.join("; ")
        )
    })
}

/// SHA-256 of what `reader` yields, in lower-case hex.
fn digest(reader: impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    crate::hashing::feed(reader, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

/// Check that `path` has the size of the restore image of the manifest entry
/// `asset`. The words name the manifest path, and the release of the entry
/// of `known` that the file is of by its size.
pub fn check_image_size(path: &Path, asset: &Asset, known: &[Asset]) -> Result<()> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("reading the restore image {}", path.display()))?
        .len();
    if asset.size == 0 || size == asset.size {
        return Ok(());
    }
    let other = known
        .iter()
        .find(|a| a.name != asset.name && a.size == size && a.name.starts_with("restore-image"));
    if let Some(other) = other {
        bail!(
            "{} has the size of the restore image of macOS {}, and the template is of macOS {}: \
             name the image of {}, or set version = \"{}\" (phase macos-m1, TB14)",
            path.display(),
            other.version,
            asset.version,
            asset.repo_path(),
            other.version
        );
    }
    bail!(
        "{} is not the restore image of {}: it has {size} bytes, the manifest {} — fetch it with \
         `just apple-assets::fetch {}` (phase macos-m1, A2)",
        path.display(),
        asset.repo_path(),
        asset.size,
        asset.name
    )
}

/// Check that `path` is the restore image of the manifest entry `asset` by
/// the SHA-256 of the whole file.
pub fn check_image_digest(path: &Path, asset: &Asset) -> Result<()> {
    if asset.sha256.is_empty() {
        return Ok(());
    }
    let found = digest(File::open(path)?)?;
    ensure!(
        found == asset.sha256,
        "{} is not the restore image of {}: its SHA-256 is {found}, the manifest's {} (phase \
         macos-m1, A2)",
        path.display(),
        asset.repo_path(),
        asset.sha256
    );
    Ok(())
}

/// One member of a zip archive's central directory.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Member {
    name: String,
    method: u16,
    compressed: u64,
    size: u64,
    local: u64,
}

/// The members of a central directory, with ZIP64's sizes and offsets.
fn members(dir: &[u8]) -> Result<Vec<Member>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while dir.get(at..at + 4) == Some(b"PK\x01\x02") {
        let field = |off: usize, width: usize| -> Result<u64> {
            match width {
                2 => u16_at(dir, at + off),
                _ => u32_at(dir, at + off),
            }
            .context("a central directory entry is cut short")
        };
        let method = field(10, 2)? as u16;
        let mut compressed = field(20, 4)?;
        let mut size = field(24, 4)?;
        let name_len = field(28, 2)? as usize;
        let extra_len = field(30, 2)? as usize;
        let comment_len = field(32, 2)? as usize;
        let mut local = field(42, 4)?;
        let name_at = at + 46;
        let name = dir
            .get(name_at..name_at + name_len)
            .context("a central directory name is cut short")?;
        let extra = dir
            .get(name_at + name_len..name_at + name_len + extra_len)
            .context("a central directory extra field is cut short")?;
        // ZIP64's extended information (header 0x0001): the fields whose
        // 32-bit slot holds 0xffffffff, in this order.
        let mut x = 0usize;
        while x + 4 <= extra.len() {
            let id = u16_at(extra, x).unwrap_or(0);
            let len = u16_at(extra, x + 2).unwrap_or(0) as usize;
            let body = extra.get(x + 4..x + 4 + len).unwrap_or(&[]);
            if id == 1 {
                let mut y = 0usize;
                for slot in [&mut size, &mut compressed, &mut local] {
                    if *slot == 0xffff_ffff {
                        *slot = u64_at(body, y).context("a ZIP64 field is cut short")?;
                        y += 8;
                    }
                }
            }
            x += 4 + len;
        }
        out.push(Member {
            name: String::from_utf8_lossy(name).into_owned(),
            method,
            compressed,
            size,
            local,
        });
        at = name_at + name_len + extra_len + comment_len;
    }
    Ok(out)
}

/// The offset of the data of the member `m` in the archive `file`: past its
/// local header, its name and its extra field.
fn data_offset(file: &mut File, m: &Member) -> Result<u64> {
    let mut header = [0u8; 30];
    file.seek(SeekFrom::Start(m.local))?;
    file.read_exact(&mut header)
        .with_context(|| format!("reading the local header of {}", m.name))?;
    ensure!(
        &header[..4] == b"PK\x03\x04",
        "{} has no local header at {}",
        m.name,
        m.local
    );
    let skip = u16_at(&header, 26).unwrap_or(0) + u16_at(&header, 28).unwrap_or(0);
    Ok(m.local + 30 + skip)
}

/// Copy the member `m` of the archive `file` to `dest`, inflating it when
/// it is deflated, and return the SHA-256 of what was written.
fn extract(file: &mut File, m: &Member, dest: &Path) -> Result<String> {
    let at = data_offset(file, m)?;
    file.seek(SeekFrom::Start(at))?;
    let raw = Read::by_ref(file).take(m.compressed);
    let mut reader: Box<dyn Read + '_> = match m.method {
        0 => Box::new(raw),
        8 => Box::new(flate2::read::DeflateDecoder::new(raw)),
        other => bail!(
            "{} is compressed with method {other}, not stored or deflated",
            m.name
        ),
    };
    let mut out =
        File::create(dest).with_context(|| format!("cannot create {}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut written = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        written += n as u64;
        ensure!(
            written <= m.size,
            "{} inflates past its recorded size {}",
            m.name,
            m.size
        );
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    ensure!(
        written == m.size,
        "{} holds {written} bytes, its directory {}",
        m.name,
        m.size
    );
    out.sync_all()?;
    Ok(hex::encode(hasher.finalize()))
}

/// Take the files of `set` out of the restore image `ipsw` into `dest`,
/// each under its sealed name and checked by its size and SHA-256. A file
/// that the image lacks, or that differs, is refused by its key and path.
pub fn extract_boot_set(ipsw: &Path, set: &[BootFile], dest: &Path) -> Result<()> {
    let mut file = File::open(ipsw)
        .with_context(|| format!("reading the restore image {}", ipsw.display()))?;
    let size = file.metadata()?.len();
    let dir = apple_assets::zip_directory(&mut file, size)?.with_context(|| {
        format!(
            "{} is not a zip archive, as a restore image is",
            ipsw.display()
        )
    })?;
    let found = members(&dir)?;
    std::fs::create_dir_all(dest).with_context(|| format!("cannot create {}", dest.display()))?;
    for want in set {
        let m = found
            .iter()
            .find(|m| m.name == want.member)
            .with_context(|| {
                format!(
                    "the restore image has no {} ({}), which the J274 boots",
                    want.member, want.key
                )
            })?;
        ensure!(
            m.size == want.size,
            "the restore image's {} ({}) has {} bytes, the boot set of 13.5 {}",
            want.member,
            want.key,
            m.size,
            want.size
        );
        let to = dest.join(want.file);
        let sha = extract(&mut file, m, &to)?;
        ensure!(
            sha == want.sha256,
            "the restore image's {} ({}) has the SHA-256 {sha}, the boot set of 13.5 {}",
            want.member,
            want.key,
            want.sha256
        );
    }
    Ok(())
}

/// Take the boot set of the board `device_class` out of the restore image
/// `ipsw` into `dest`, each file under its sealed name, as the image's own
/// build manifest selects it (card #3258): the four files of [`BOOT_SET`]
/// by their keys, and the [`MONITORS`] where the version has them. Each is
/// checked by the SHA-384 that the build manifest records, so no fact of
/// the files is in the repository. A file that the image lacks, or that
/// differs, is refused by its key and path. Returns the sealed name, the
/// path in the image and the size of each file.
pub fn extract_manifest_boot_set(
    ipsw: &Path,
    device_class: &str,
    dest: &Path,
) -> Result<Vec<(&'static str, String, u64)>> {
    let mut file = File::open(ipsw)
        .with_context(|| format!("reading the restore image {}", ipsw.display()))?;
    let size = file.metadata()?.len();
    let dir = apple_assets::zip_directory(&mut file, size)?.with_context(|| {
        format!(
            "{} is not a zip archive, as a restore image is",
            ipsw.display()
        )
    })?;
    let found = members(&dir)?;
    std::fs::create_dir_all(dest).with_context(|| format!("cannot create {}", dest.display()))?;
    let m = found
        .iter()
        .find(|m| m.name == build_manifest::MEMBER)
        .with_context(|| format!("the restore image has no {}", build_manifest::MEMBER))?;
    ensure!(
        m.size <= build_manifest::MAX,
        "{} has {} bytes, more than {}",
        build_manifest::MEMBER,
        m.size,
        build_manifest::MAX
    );
    let to = dest.join(build_manifest::MEMBER);
    extract(&mut file, m, &to)?;
    let xml = std::fs::read_to_string(&to).with_context(|| format!("reading {}", to.display()))?;
    std::fs::remove_file(&to).ok();
    let board = build_manifest::Board::read(&xml, device_class)?;
    let wanted = BOOT_SET
        .iter()
        .map(|f| (f.key, f.file))
        .chain(MONITORS.into_iter().filter(|(key, _)| board.has(key)));
    let mut taken = Vec::new();
    for (key, name) in wanted {
        let want = board.file(key)?;
        let m = found
            .iter()
            .find(|m| m.name == want.member)
            .with_context(|| {
                format!(
                    "the restore image has no {} ({key}), which {device_class} boots",
                    want.member
                )
            })?;
        let to = dest.join(name);
        extract(&mut file, m, &to)?;
        let mut hasher = Sha384::new();
        crate::hashing::feed(File::open(&to)?, &mut hasher)?;
        ensure!(
            hasher.finalize().as_slice() == want.digest,
            "the restore image's {} ({key}) is not the file that its build manifest names: the \
             SHA-384 differs",
            want.member
        );
        taken.push((name, want.member.clone(), m.size));
    }
    Ok(taken)
}

/// Why the template `name` cannot be macOS on another template.
pub fn layered_refusal(name: &str) -> String {
    format!(
        "template \"{name}\": a macOS template is not built on another template — start it from \
         the user's restore image, `source \"image\" {{ path = \"{}\" }}` (phase macos-m1, A7)",
        apple_assets::restore_image_path()
    )
}

/// The restore image a macOS template definition names: a local path,
/// relative to the template root, absolute, or a link out of it (TB15). Validation refuses every other source.
pub fn restore_image_of(def: &crate::config::model::TemplateDef, root: &Path) -> Result<PathBuf> {
    use crate::config::model::{ArtefactSource, TemplateSource};
    let image = apple_assets::restore_image_path();
    match &def.source {
        TemplateSource::Image(ArtefactSource::Path { path, .. }) => Ok(root.join(path)),
        TemplateSource::Image(ArtefactSource::Url { .. }) => bail!(
            "template \"{}\": vmlab downloads no Apple file — fetch the restore image with `just \
             apple-assets::fetch` and name it by path, `source \"image\" {{ path = \"{image}\" }}` \
             (phase macos-m1, C2)",
            def.name
        ),
        TemplateSource::Template { .. } => bail!(layered_refusal(&def.name)),
        _ => bail!(
            "template \"{}\": a macOS build starts from the user's restore image — `source \
             \"image\" {{ path = \"{image}\" }}` (phase macos-m1, A2)",
            def.name
        ),
    }
}

/// The member of the restore image that holds the system volume: the
/// build identity's `OS`, a UDIF disk image of 7,481,685,376 bytes stored
/// in the zip (`MC2-REPORT.md`, "The boot set" and MU18).
pub const OS_MEMBER: &str = "096-63007-081.dmg";

/// The member of the restore image that holds the OS cryptex: the build
/// identity's `Cryptex1,SystemOS`, an APFS container with one sealed volume
/// and no partition table, deflated in the zip.
/// The dyld shared cache of macOS 13 is in it and not on the system
/// volume: the guest attaches the image, and only for a user's image
/// without the ticket of the board does the composer put the cache on the
/// system volume (card MC12e, #2793, stop S13; card #3100).
pub const OS_CRYPTEX_MEMBER: &str = "096-62994-081.dmg";

/// The members of the restore image that hold the two cryptexes, and the
/// ticket that covers both for one board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CryptexMembers<'a> {
    pub os: &'a str,
    pub app: &'a str,
    pub ticket: &'a str,
}

/// The cryptexes of the 13.5 restore image: the OS cryptex, the App
/// cryptex with Safari (the build identity's `Cryptex1,AppOS`), and the
/// ticket of the J274's board, which Apple signed for the board and not
/// for one machine (card #3092).
pub const CRYPTEXES: CryptexMembers<'static> = CryptexMembers {
    os: OS_CRYPTEX_MEMBER,
    app: "096-63034-082.dmg",
    ticket: "Firmware/Manifests/restore/cryptex1/macOS Customer/apticket.j274ap.im4m",
};

/// The size of a macOS template's disk when the definition names none.
/// The form with the dyld shared cache on the system volume does not fit a
/// disk of 20 GiB (card MC12e, measured on the build).
pub const DEFAULT_DISK: u64 = 40 << 30;

/// The macOS version a disk is composed of (card MC12r): 13.5, the
/// default, from the restore image of the manifest; 13.7.8 from an install
/// folder ([`InstallFolder`]), since Apple publishes no restore image of
/// it and the trace of the real SEP (MC12h) is of it; 27.3.1 from its own
/// restore image (card #3258), whose system images are encrypted
/// ([`prepare_by_manifest`], card #3259).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Version {
    #[default]
    V13_5,
    V13_7_8,
    V27_3_1,
}

/// The environment variable that selects the [`Version`] of the tests that
/// compose the user's files; unset or empty is the default.
pub const VERSION_ENV: &str = "VMLAB_MACOS_VERSION";

impl Version {
    /// Every version, the default first.
    pub const ALL: [Version; 3] = [Version::V13_5, Version::V13_7_8, Version::V27_3_1];

    /// The version's name, as the selector takes it.
    pub fn name(self) -> &'static str {
        match self {
            Version::V13_5 => "13.5",
            Version::V13_7_8 => "13.7.8",
            Version::V27_3_1 => "27.3.1",
        }
    }

    /// The version of `name`; another name is refused with the list.
    pub fn parse(name: &str) -> Result<Version> {
        Version::ALL
            .into_iter()
            .find(|v| v.name() == name.trim())
            .with_context(|| {
                format!(
                    "macOS {name:?} is not a version the composer takes: {}",
                    Version::ALL.map(Version::name).join(" or ")
                )
            })
    }

    /// Whether the kernel of the version runs under the two [`MONITORS`],
    /// so that its boot set has six files.
    pub fn monitored(self) -> bool {
        matches!(self, Version::V27_3_1)
    }

    /// Whether the kernel of the release puts its key store requests in the
    /// form that vmlab-hv's key bags read (card #3678): not that of 13.
    pub fn has_key_bags(self) -> bool {
        self.monitored()
    }

    /// The volume whose identifier names the volume group on the disk of the
    /// version. 27.3.1 needs the one of a Mac (card #3262, stop G1610), and
    /// the disks of the other versions stay as they are.
    pub fn group_by(self) -> disk::GroupBy {
        match self {
            Version::V13_5 | Version::V13_7_8 => disk::GroupBy::System,
            Version::V27_3_1 => disk::GroupBy::Data,
        }
    }

    /// The releases that a template is built of: those with a restore image.
    fn templates() -> impl Iterator<Item = Version> {
        Version::ALL
            .into_iter()
            .filter(|v| v.restore_image().is_some())
    }

    /// The names of the releases of a template, for a refusal.
    pub fn template_names() -> String {
        let names: Vec<_> = Version::templates().map(Version::name).collect();
        names.join(" or ")
    }

    /// The release that the declared `version` of a template names: exactly
    /// its name (TB14). The build counter adds its number to that, so
    /// `13.5.2` as a declared version would read like another release.
    pub fn declared(version: &str) -> Option<Version> {
        Version::templates().find(|v| v.name() == version)
    }

    /// The release of a built template: its name, alone or with the number
    /// of the build counter behind it (`27.3.1.2`).
    pub fn built(version: &str) -> Option<Version> {
        Version::templates().find(|v| {
            let Some(rest) = version.strip_prefix(v.name()) else {
                return false;
            };
            rest.is_empty()
                || rest
                    .strip_prefix('.')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
    }

    /// The version [`VERSION_ENV`] selects: the default when it is unset
    /// or empty.
    pub fn from_env() -> Result<Version> {
        match std::env::var(VERSION_ENV) {
            Ok(v) if !v.trim().is_empty() => {
                Version::parse(&v).with_context(|| format!("{VERSION_ENV}={v}"))
            }
            _ => Ok(Version::default()),
        }
    }

    /// The folder of the version's files, relative to the directory of
    /// the user's Apple files (`hv/apple-assets/`).
    pub fn folder(self) -> String {
        format!("macos/{}", self.name())
    }

    /// Whether the version comes from an install folder rather than from
    /// the restore image of the manifest.
    pub fn from_install(self) -> bool {
        self.restore_image().is_none()
    }

    /// The entry of `hv/apple-assets/MANIFEST.toml` with the restore image
    /// of the version; `None` for one from an install folder.
    pub fn restore_image(self) -> Option<&'static str> {
        match self {
            Version::V13_5 => Some(apple_assets::RESTORE_IMAGE),
            Version::V13_7_8 => None,
            Version::V27_3_1 => Some(apple_assets::RESTORE_IMAGE_27_3_1),
        }
    }
}

/// The list of an install folder: a line `<sha256>  <name>` per file, as
/// `sha256sum` writes it, made on the machine that holds the files.
pub const INSTALL_SUMS: &str = "SHA256SUMS";

/// The file of an install folder that holds the system volume: a disk
/// image (raw, or UDIF as `hdiutil` makes a read/write one) of a GPT disk
/// whose one APFS container holds the installed volume group, replicated
/// out of the Mac's internal storage, where it is encrypted at rest, into
/// an image of its own (card MC12r).
pub const INSTALL_SYSTEM: &str = "system.dmg";

/// The file of an install folder that holds the OS cryptex, as the
/// install's Preboot volume holds it.
pub const INSTALL_CRYPTEX: &str = "os-cryptex.dmg";

/// The file of an install folder that holds the root hash file of the
/// image the installer made the system volume from.
pub const INSTALL_ROOT_HASH: &str = "os.root_hash";

/// The name an install's system image goes under on the Preboot volume,
/// for the path of its root hash file ([`disk::root_hash_member`]), where
/// the boot stage finds it by its suffix.
pub const INSTALL_OS_MEMBER: &str = "os.dmg";

/// The boot set of an install folder: the four files under the names they
/// are sealed under ([`BootFile::file`]), and on the Preboot volume at the
/// paths of [`BOOT_SET`]. Their sizes and digests are in the folder's list
/// ([`INSTALL_SUMS`]): no fact of the files is in the repository (Q35 =
/// O2).
pub const INSTALL_SET: [BootFile<'static>; 4] = {
    let mut set = BOOT_SET;
    let mut i = 0;
    while i < set.len() {
        set[i].size = 0;
        set[i].sha256 = "";
        i += 1;
    }
    set[2].member = "Firmware/os.dmg.trustcache";
    set
};

/// An install folder (card MC12r): the files of a macOS version that has
/// no restore image, taken from an installer and from a system installed
/// by it, under fixed names: the boot set ([`INSTALL_SET`]), the root
/// hash file ([`INSTALL_ROOT_HASH`]), the system image
/// ([`INSTALL_SYSTEM`]), the OS cryptex ([`INSTALL_CRYPTEX`]) and the list
/// of their digests ([`INSTALL_SUMS`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallFolder {
    pub dir: PathBuf,
    /// The digest of each file the list names, by its name.
    sums: std::collections::BTreeMap<String, String>,
}

impl InstallFolder {
    /// The files an install folder holds, the list aside.
    pub fn files() -> Vec<&'static str> {
        INSTALL_SET
            .iter()
            .map(|f| f.file)
            .chain([INSTALL_ROOT_HASH, INSTALL_SYSTEM, INSTALL_CRYPTEX])
            .collect()
    }

    /// The install folder `dir`: its list read, and each of its files
    /// there and named by the list. What is missing is refused by name.
    pub fn open(dir: &Path) -> Result<InstallFolder> {
        let list = dir.join(INSTALL_SUMS);
        let text = std::fs::read_to_string(&list).with_context(|| {
            format!(
                "{} is no install folder: it has no readable {INSTALL_SUMS}",
                dir.display()
            )
        })?;
        let mut sums = std::collections::BTreeMap::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (sum, name) = line
                .split_once(char::is_whitespace)
                .with_context(|| format!("{}: line {} has no name", list.display(), n + 1))?;
            let name = name.trim_start().trim_start_matches('*');
            ensure!(
                sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()),
                "{}: line {} has no SHA-256",
                list.display(),
                n + 1
            );
            ensure!(
                !name.is_empty() && !name.contains('/'),
                "{}: line {} names no file of the folder",
                list.display(),
                n + 1
            );
            sums.insert(name.to_string(), sum.to_ascii_lowercase());
        }
        let unlisted: Vec<_> = InstallFolder::files()
            .into_iter()
            .filter(|f| !sums.contains_key(*f))
            .collect();
        ensure!(
            unlisted.is_empty(),
            "{}: {INSTALL_SUMS} does not list {}",
            dir.display(),
            unlisted.join(", ")
        );
        let absent: Vec<_> = InstallFolder::files()
            .into_iter()
            .filter(|f| !dir.join(f).is_file())
            .collect();
        ensure!(
            absent.is_empty(),
            "the install folder {} lacks {}",
            dir.display(),
            absent.join(", ")
        );
        Ok(InstallFolder {
            dir: dir.to_path_buf(),
            sums,
        })
    }

    /// The path of the folder's file `name`.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Check the folder's files against its list: the boot set and the
    /// root hash file always, the two images (some GB each) only when
    /// `full`. A file that differs is refused by its name.
    pub fn check(&self, full: bool) -> Result<()> {
        for name in InstallFolder::files() {
            if !full && (name == INSTALL_SYSTEM || name == INSTALL_CRYPTEX) {
                continue;
            }
            let path = self.path(name);
            let found =
                digest(File::open(&path).with_context(|| format!("reading {}", path.display()))?)?;
            ensure!(
                Some(&found) == self.sums.get(name),
                "the install folder's {name} is not the file its {INSTALL_SUMS} lists"
            );
        }
        Ok(())
    }

    /// The root hash file, by its path on the Preboot volume and its
    /// bytes.
    fn root_hash(&self) -> Result<(String, Vec<u8>)> {
        let path = self.path(INSTALL_ROOT_HASH);
        let size = std::fs::metadata(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .len();
        ensure!(
            size <= MAX_ROOT_HASH,
            "{INSTALL_ROOT_HASH} has {size} bytes, more than a root hash file ({MAX_ROOT_HASH})"
        );
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        Ok((disk::root_hash_member(INSTALL_OS_MEMBER), bytes))
    }

    /// Copy the boot set into `dest` under its sealed names, as
    /// [`extract_boot_set`] takes it out of a restore image.
    pub fn copy_boot_set(&self, dest: &Path) -> Result<()> {
        std::fs::create_dir_all(dest)
            .with_context(|| format!("cannot create {}", dest.display()))?;
        for f in INSTALL_SET {
            std::fs::copy(self.path(f.file), dest.join(f.file))
                .with_context(|| format!("copying the install folder's {} ({})", f.file, f.key))?;
        }
        Ok(())
    }
}

/// Compose the disk of a macOS version from the install folder `folder`
/// into the raw image `out`, as [`compose_disk`] does from a restore image:
/// the system volume from [`INSTALL_SYSTEM`], whose one volume of the
/// system role the composer takes, the OS cryptex's dyld shared cache from
/// [`INSTALL_CRYPTEX`], the root hash file from [`INSTALL_ROOT_HASH`], and
/// the boot set from `plan.boot_dir`. `plan.os_member` and
/// `plan.cryptexes` are not read: the folder names its files.
pub fn compose_install(
    folder: &InstallFolder,
    plan: &DiskPlan<'_>,
    out: &Path,
) -> Result<Composed> {
    let root_hash = folder.root_hash()?;
    let system_path = folder.path(INSTALL_SYSTEM);
    let system =
        File::open(&system_path).with_context(|| format!("reading {}", system_path.display()))?;
    let container = disk::user_container(&system)
        .map_err(|e| anyhow::anyhow!("{INSTALL_SYSTEM} (the system image): {e}"))?;
    let cryptex_path = folder.path(INSTALL_CRYPTEX);
    let cryptex =
        File::open(&cryptex_path).with_context(|| format!("reading {}", cryptex_path.display()))?;
    compose_container(
        &container,
        &root_hash,
        Some(&TakenCryptexes {
            os: (INSTALL_CRYPTEX, Box::new(cryptex)),
            rest: Err(
                "an install folder has no cryptex ticket of the board, so Safari is missing".into(),
            ),
        }),
        &DiskPlan {
            os_member: INSTALL_OS_MEMBER,
            ..*plan
        },
        out,
    )
}

/// The steps of a build up to the seal on the install folder `folder`, as
/// [`prepare_from`] runs them on a restore image: the folder checked
/// against its list (the images only when `full`), the boot set into
/// `work`, then the disk composed into `work`.
pub fn prepare_install(
    folder: &Path,
    agent: &[u8],
    size: u64,
    full: bool,
    work: &Path,
    log: &dyn Fn(String),
) -> Result<Prepared> {
    let folder = InstallFolder::open(folder)?;
    log(format!(
        "macos-m1: checking the install folder {} against its {INSTALL_SUMS}\n",
        folder.dir.display()
    ));
    folder.check(full)?;
    let dest = work.join("boot-set");
    folder.copy_boot_set(&dest)?;
    if let Some(why) = composer_refusal(&COMPOSER) {
        bail!("{why}");
    }
    let disk = work.join("macos-disk.img");
    log(format!(
        "macos-m1: composing the disk ({size} bytes) into {}\n",
        disk.display()
    ));
    let composed = compose_install(
        &folder,
        &DiskPlan {
            set: &INSTALL_SET,
            boot_dir: &dest,
            os_member: INSTALL_OS_MEMBER,
            cryptexes: None,
            agent,
            size,
            work,
            keys: None,
            group: disk::GroupBy::default(),
        },
        &disk,
    )?;
    Ok(prepared(composed, BootSet::in_dir(&dest), disk, log))
}

/// What the steps of a macOS build up to the seal leave in the work
/// directory: the boot set, and the composed disk, a raw image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub boot: BootSet,
    pub disk: PathBuf,
    /// The Preboot volume's directory of the volume group (FB7, FB12).
    pub preboot_dir: String,
    /// The files of the dyld shared cache on the system volume, by name
    /// and size.
    pub cache: Vec<(String, u64)>,
}

/// What [`compose_disk`] made beside the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composed {
    /// The Preboot volume's directory of the volume group.
    pub preboot_dir: String,
    /// The files of the dyld shared cache on the system volume, each by
    /// its name and its size in bytes; empty where the guest attaches the
    /// OS cryptex, and without one.
    pub cache: Vec<(String, u64)>,
    /// The files of the cryptex's cache directory left out, each by its
    /// name and the reason.
    pub cache_left_out: Vec<String>,
    /// What the disk has of the cryptexes, in words for the log; empty for
    /// a disk made without them.
    pub cryptexes: String,
}

/// The inputs of [`compose_disk`] that are not the restore image.
#[derive(Clone, Copy)]
pub struct DiskPlan<'a> {
    /// The boot set's table and the directory its files were taken into.
    pub set: &'a [BootFile<'a>],
    pub boot_dir: &'a Path,
    /// The member of the image that holds the system volume.
    pub os_member: &'a str,
    /// The members that hold the cryptexes ([`compose_disk`]); `None` for
    /// an image without them.
    pub cryptexes: Option<CryptexMembers<'a>>,
    /// The agent binary for `aarch64-apple-darwin` (MC13).
    pub agent: &'a [u8],
    /// The disk's size in bytes.
    pub size: u64,
    /// The work directory, for a deflated `os_member` taken out first.
    pub work: &'a Path,
    /// The keys of the encrypted images ([`archive_key`]); `None` for an
    /// image without any, whose encrypted member is then refused.
    pub keys: Option<archive_key::Keys<'a>>,
    /// The volume whose identifier names the volume group.
    pub group: disk::GroupBy,
}

/// The boot objects of the Preboot volume: the files of the boot set and
/// the root hash file of the image `os_member`, each at its path in the
/// restore image under `restore/` (FB8, FB9; N1 of the review of #2214).
/// The boot stage reads the root hash file's header from there at each
/// start (card MC12d, #2787, stop S9).
pub fn boot_objects(set: &[BootFile], os_member: &str) -> Vec<content::BootObject> {
    let root_hash = disk::root_hash_member(os_member);
    content::restore_objects(
        set.iter()
            .map(|f| f.member)
            .chain(std::iter::once(root_hash.as_str())),
    )
}

/// The most bytes the build reads of a root hash file: the user's has a
/// few hundred.
const MAX_ROOT_HASH: u64 = 1 << 16;

/// The most bytes the build reads of a root hash file, a trust cache or a
/// ticket of the restore image.
const MAX_SMALL_MEMBER: u64 = 1 << 24;

/// The bytes of the member `name` of the restore image, `what` it is for
/// the words, read through the work directory; a restore image without it
/// is refused by its name.
fn small_member(
    file: &mut File,
    dir: &[Member],
    name: &str,
    what: &str,
    work: &Path,
) -> Result<Vec<u8>> {
    let m = dir
        .iter()
        .find(|m| m.name == name)
        .with_context(|| format!("the restore image has no {name}, {what}"))?;
    ensure!(
        m.size <= MAX_SMALL_MEMBER,
        "{name} has {} bytes, more than {what} ({MAX_SMALL_MEMBER})",
        m.size
    );
    let to = work.join("member.part");
    extract(file, m, &to)?;
    let bytes = std::fs::read(&to).with_context(|| format!("reading {}", to.display()))?;
    std::fs::remove_file(&to).ok();
    Ok(bytes)
}

/// Fresh identifiers for a composed disk.
fn fresh_uuids() -> disk::Uuids {
    disk::Uuids {
        disk: rand::random(),
        partition: rand::random(),
        container: rand::random(),
        data: rand::random(),
        preboot: rand::random(),
        vm: rand::random(),
        isc: disk::IscUuids {
            partition: rand::random(),
            container: rand::random(),
            preboot: rand::random(),
            xart: rand::random(),
            hardware: rand::random(),
        },
    }
}

/// Compose the disk of a macOS template into the raw image `out` with the
/// disk composer of B6b: the system volume from the member `os_member` of
/// the restore image `ipsw`, the boot set's files from `plan.boot_dir` on
/// the Preboot volume, the agent on the data volume. A stored member is
/// read where it lies in the image; a deflated one is taken out into the
/// work directory first. What the composer cannot read or refuses it names.
/// With `plan.cryptexes`, the Preboot volume holds both cryptexes with the
/// ticket of the board, as an install does (FB17). An image without the
/// ticket is composed without them, and the words say so: then the system
/// volume gains the dyld shared cache of the OS cryptex.
pub fn compose_disk(ipsw: &Path, plan: &DiskPlan<'_>, out: &Path) -> Result<Composed> {
    let mut file = File::open(ipsw)
        .with_context(|| format!("reading the restore image {}", ipsw.display()))?;
    let size = file.metadata()?.len();
    let dir = apple_assets::zip_directory(&mut file, size)?.with_context(|| {
        format!(
            "{} is not a zip archive, as a restore image is",
            ipsw.display()
        )
    })?;
    let dir = members(&dir)?;
    let what = "OS, which holds the system volume";
    let os = MemberImage::take(&mut file, &dir, plan.os_member, what, plan.work)?;
    let name = disk::root_hash_member(plan.os_member);
    let what = "the root hash file of the system volume";
    let bytes = small_member(&mut file, &dir, &name, what, plan.work)?;
    let root_hash = (name, bytes);
    let image = os.open(SYSTEM, plan.keys.as_ref())?;
    let container =
        disk::user_container(&image).map_err(|e| anyhow::anyhow!("{} (OS): {e}", os.name))?;
    let members = plan.cryptexes.as_ref();
    let images = members
        .map(|m| CryptexImages::take(&mut file, &dir, m, plan.work))
        .transpose()?;
    let taken = members
        .zip(images.as_ref())
        .map(|(m, images)| take_cryptexes(&mut file, &dir, m, images, plan))
        .transpose()?;
    compose_container(&container, &root_hash, taken.as_ref(), plan, out)
}

/// An image of the restore image as it lies there: a stored member in its
/// place, a deflated one taken out into a file without a name.
struct MemberImage {
    name: String,
    file: File,
    offset: u64,
    len: u64,
}

impl MemberImage {
    /// The member `name`, `what` it is for the words. One that the restore
    /// image lacks is refused by its name.
    fn take(
        file: &mut File,
        dir: &[Member],
        name: &str,
        what: &str,
        work: &Path,
    ) -> Result<MemberImage> {
        let m = dir
            .iter()
            .find(|m| m.name == name)
            .with_context(|| format!("the restore image has no {name} ({what})"))?;
        let (file, offset) = if m.method == 0 {
            ensure!(
                m.compressed == m.size,
                "{name} is stored with {} bytes in the zip and {} in its directory",
                m.compressed,
                m.size
            );
            let at = data_offset(file, m)?;
            (file.try_clone()?, at)
        } else {
            // The file has no name once it is open, so nothing of it stays.
            let to = work.join("image.part");
            let taken = extract(file, m, &to)
                .and_then(|_| File::open(&to).with_context(|| format!("reading {}", to.display())));
            std::fs::remove_file(&to).ok();
            (taken?, 0)
        };
        Ok(MemberImage {
            name: name.to_string(),
            file,
            offset,
            len: m.size,
        })
    }

    /// The image inside: the member itself, or what an Apple Encrypted
    /// Archive holds, read through the key of `keys` for `image`, its name
    /// in the host configuration (card #3259).
    fn open(&self, image: &str, keys: Option<&archive_key::Keys<'_>>) -> Result<OpenImage<'_>> {
        let named = |e: String| anyhow::anyhow!("{}: {e}", self.name);
        if !aea::is_aea(self).map_err(named)? {
            return Ok(OpenImage::Plain(self));
        }
        let keys = keys.with_context(|| {
            format!(
                "{} is encrypted, and the build has no keys for this restore image",
                self.name
            )
        })?;
        let archive = keys.open(image, self)?;
        Ok(OpenImage::Archive(&self.name, Box::new(archive)))
    }
}

impl Source for MemberImage {
    fn size(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::result::Result<(), String> {
        Window {
            inner: &self.file,
            offset: self.offset,
            len: self.len,
        }
        .read_at(offset, buf)
    }
}

/// What [`MemberImage::open`] gives.
enum OpenImage<'a> {
    Plain(&'a MemberImage),
    Archive(&'a str, Box<Aea<'a>>),
}

impl Source for OpenImage<'_> {
    fn size(&self) -> u64 {
        match self {
            OpenImage::Plain(image) => image.size(),
            OpenImage::Archive(_, archive) => archive.size(),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::result::Result<(), String> {
        match self {
            OpenImage::Plain(image) => image.read_at(offset, buf),
            OpenImage::Archive(name, archive) => archive
                .read_at(offset, buf)
                .map_err(|e| format!("{name}: {e}")),
        }
    }
}

/// The images of the cryptexes: the App image only where the restore image
/// has the ticket of the board.
struct CryptexImages {
    os: MemberImage,
    app: Option<MemberImage>,
}

impl CryptexImages {
    fn take(
        file: &mut File,
        dir: &[Member],
        members: &CryptexMembers<'_>,
        work: &Path,
    ) -> Result<CryptexImages> {
        let mut image = |name, what| MemberImage::take(file, dir, name, what, work);
        let os = image(members.os, "the OS cryptex")?;
        let app = dir
            .iter()
            .any(|m| m.name == members.ticket)
            .then(|| image(members.app, "the App cryptex"))
            .transpose()?;
        Ok(CryptexImages { os, app })
    }
}

/// The cryptexes as they come out of the user's files.
struct TakenCryptexes<'a> {
    /// The OS cryptex: its name for the words, and its image.
    os: (&'a str, Box<dyn Source + 'a>),
    /// What the form of an install needs beside it, or why it is not there.
    rest: std::result::Result<InstalledForm<'a>, String>,
}

/// The parts of the cryptexes beside the OS image: the App image, the root
/// hash file and the trust cache of each, and the ticket of the board.
struct InstalledForm<'a> {
    app: Box<dyn Source + 'a>,
    os_parts: [Vec<u8>; 2],
    app_parts: [Vec<u8>; 2],
    ticket: Vec<u8>,
}

/// The cryptexes `members` of the restore image, whose images are `images`.
/// A part of an image whose ticket is there is refused by its name when the
/// restore image lacks it.
fn take_cryptexes<'a>(
    file: &mut File,
    dir: &[Member],
    members: &CryptexMembers<'a>,
    images: &'a CryptexImages,
    plan: &DiskPlan<'_>,
) -> Result<TakenCryptexes<'a>> {
    let work = plan.work;
    let open = |image: &'a MemberImage, name: &str| -> Result<Box<dyn Source + 'a>> {
        Ok(Box::new(image.open(name, plan.keys.as_ref())?))
    };
    let os = (members.os, open(&images.os, OS_CRYPTEX)?);
    let Some(app) = &images.app else {
        return Ok(TakenCryptexes {
            os,
            rest: Err(format!(
                "the restore image has no {}, the cryptex ticket of the board, so the disk has \
                 neither the OS nor the App cryptex, and Safari is missing",
                members.ticket
            )),
        });
    };
    let app = open(app, APP_CRYPTEX)?;
    let mut part = |name: String| small_member(file, dir, &name, "a part of the cryptexes", work);
    let mut parts = |name: &str| -> Result<[Vec<u8>; 2]> {
        Ok([
            part(disk::root_hash_member(name))?,
            part(format!("{}/{name}.trustcache", disk::ROOT_HASH_DIR))?,
        ])
    };
    let (os_parts, app_parts) = (parts(members.os)?, parts(members.app)?);
    Ok(TakenCryptexes {
        os,
        rest: Ok(InstalledForm {
            app,
            os_parts,
            app_parts,
            ticket: part(members.ticket.to_string())?,
        }),
    })
}

/// The common half of [`compose_disk`] and [`compose_install`]: the disk
/// composed from the user's `container` (the one that holds the system
/// volume), the root hash file `root_hash` (its path on the Preboot volume
/// and its bytes), the cryptexes `taken`, and the boot set of `plan`,
/// written to `out`.
fn compose_container(
    container: &dyn Source,
    root_hash: &(String, Vec<u8>),
    taken: Option<&TakenCryptexes<'_>>,
    plan: &DiskPlan<'_>,
    out: &Path,
) -> Result<Composed> {
    // Without the ticket the guest attaches no cryptex, so the system
    // volume gains the dyld shared cache (S13).
    let cryptex = match taken.filter(|t| t.rest.is_err()).map(|t| &t.os) {
        None => None,
        Some((name, file)) => Some(
            disk::user_container(file.as_ref())
                .map_err(|e| anyhow::anyhow!("{name} (the OS cryptex): {e}"))?,
        ),
    };
    // The form of an install, whose files the composer copies unchanged.
    let parts = |image, [root_hash, trust_cache]: &[Vec<u8>; 2]| content::Cryptex {
        image,
        root_hash: root_hash.clone(),
        trust_cache: trust_cache.clone(),
    };
    let cryptexes = taken.and_then(|t| {
        let rest = t.rest.as_ref().ok()?;
        Some(content::Cryptexes {
            os: parts(t.os.1.as_ref(), &rest.os_parts),
            app: parts(rest.app.as_ref(), &rest.app_parts),
            ticket: rest.ticket.clone(),
        })
    });
    let inputs = disk::Inputs {
        container,
        firmlinks: None,
        boot_objects: boot_objects(plan.set, plan.os_member),
        agent: plan.agent,
        cryptex: cryptex.as_ref().map(|c| c as &dyn Source),
        cryptexes,
        // The SEP firmware of the boot set, which the guest loads from
        // the iSCPreboot volume (card MC12g, stop S17).
        sep_firmware: plan
            .set
            .iter()
            .find(|f| f.key == SEP_KEY)
            .map(|f| f.member.to_string()),
        group: plan.group,
        size: plan.size,
        uuids: fresh_uuids(),
        time: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    };
    let mut read = |name: &str| -> std::result::Result<Option<Vec<u8>>, String> {
        if name == root_hash.0 {
            return Ok(Some(root_hash.1.clone()));
        }
        let Some(f) = plan.set.iter().find(|f| f.member == name) else {
            return Ok(None);
        };
        let path = plan.boot_dir.join(f.file);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    };
    let composed = disk::compose(&inputs, &mut read)
        .map_err(|e| anyhow::anyhow!("the disk composer of B6b: {e}"))?;
    let out_file = File::create(out).with_context(|| format!("cannot create {}", out.display()))?;
    composed
        .write_to(&out_file)
        .map_err(|e| anyhow::anyhow!("writing the composed disk {}: {e}", out.display()))?;
    out_file.sync_all()?;
    Ok(Composed {
        preboot_dir: content::group_dir(composed.group),
        cache: composed.system.cache.clone(),
        cache_left_out: composed.system.cache_left_out.clone(),
        cryptexes: match taken.map(|t| &t.rest) {
            None => String::new(),
            Some(Ok(_)) => "the Preboot volume holds the OS and the App cryptex with the ticket \
                            of the board"
                .into(),
            Some(Err(why)) => why.clone(),
        },
    })
}

/// The steps of a macOS template build up to the seal, on the restore image
/// `image`: the boot set of `set` into `work`, then the disk composed into
/// `work`. The build's own check of the image against the manifest comes
/// before ([`prepare`]); the made-up machine of the tests starts here.
#[allow(clippy::too_many_arguments)]
pub fn prepare_from(
    image: &Path,
    set: &[BootFile],
    os_member: &str,
    cryptexes: Option<CryptexMembers<'_>>,
    agent: &[u8],
    size: u64,
    work: &Path,
    log: &dyn Fn(String),
) -> Result<Prepared> {
    let dest = work.join("boot-set");
    log(format!(
        "macos-m1: taking the boot set of the J274 out of the restore image into {}\n",
        dest.display()
    ));
    extract_boot_set(image, set, &dest)?;
    if let Some(why) = composer_refusal(&COMPOSER) {
        bail!("{why}");
    }
    let disk = work.join("macos-disk.img");
    log(format!(
        "macos-m1: composing the disk ({size} bytes) into {}\n",
        disk.display()
    ));
    let composed = compose_disk(
        image,
        &DiskPlan {
            set,
            boot_dir: &dest,
            os_member,
            cryptexes,
            agent,
            size,
            work,
            keys: None,
            group: disk::GroupBy::default(),
        },
        &disk,
    )?;
    Ok(prepared(composed, BootSet::in_dir(&dest), disk, log))
}

/// The build manifest of the restore image `ipsw`, read for the J274.
fn board_of(ipsw: &Path, work: &Path) -> Result<build_manifest::Board> {
    let mut file = File::open(ipsw)
        .with_context(|| format!("reading the restore image {}", ipsw.display()))?;
    let size = file.metadata()?.len();
    let dir = apple_assets::zip_directory(&mut file, size)?
        .with_context(|| format!("{} is not a zip archive", ipsw.display()))?;
    let name = build_manifest::MEMBER;
    let m = MemberImage::take(&mut file, &members(&dir)?, name, "its list of files", work)?;
    ensure!(
        m.len <= build_manifest::MAX,
        "{name} has {} bytes, more than {}",
        m.len,
        build_manifest::MAX
    );
    let mut xml = vec![0; m.len as usize];
    m.read_at(0, &mut xml)
        .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    let xml = String::from_utf8(xml).with_context(|| format!("{name} is no text"))?;
    build_manifest::Board::read(&xml, DEVICE_CLASS)
}

/// Refuse the restore image `ipsw`, whose build manifest says `board`, when
/// `keys` does not open each encrypted image that the disk needs
/// ([`archive_key::Keys::check`]). An image that is not in the zip is left to
/// the composer, which refuses it by its name.
fn check_keys(
    ipsw: &Path,
    board: &build_manifest::Board,
    keys: &archive_key::Keys<'_>,
    work: &Path,
) -> Result<()> {
    let mut file = File::open(ipsw)
        .with_context(|| format!("reading the restore image {}", ipsw.display()))?;
    let size = file.metadata()?.len();
    let dir = apple_assets::zip_directory(&mut file, size)?
        .with_context(|| format!("{} is not a zip archive", ipsw.display()))?;
    let dir = members(&dir)?;
    let mut images = Vec::new();
    for (key, name) in archive_key::IMAGES {
        let member = &board.file(key)?.member;
        if dir.iter().any(|m| m.name == *member) {
            let what = "an image of the disk";
            images.push((
                name,
                MemberImage::take(&mut file, &dir, member, what, work)?,
            ));
        }
    }
    let images: Vec<(&str, &dyn Source)> = images
        .iter()
        .map(|(name, image)| (*name, image as &dyn Source))
        .collect();
    keys.check(&images)
}

/// The steps of a macOS build up to the seal, as [`prepare_from`] runs them,
/// on a restore image whose own build manifest names its files (card #3259):
/// the boot set with its monitors, the system image and the two cryptexes of
/// the J274. Images that are encrypted are read in place through their keys
/// of `keys`, which are checked before anything is written; no decrypted copy
/// of one is written. `whole` is the manifest's entry of the image, whose
/// SHA-256 is checked after the keys, since that reads the whole file; a
/// test that names no entry leaves it out.
pub fn prepare_by_manifest(
    image: &Path,
    whole: Option<&Asset>,
    keys: archive_key::Keys<'_>,
    agent: &[u8],
    size: u64,
    work: &Path,
    log: &dyn Fn(String),
) -> Result<Prepared> {
    let board = board_of(image, work)?;
    for (key, _) in MONITORS {
        ensure!(
            board.has(key) || !keys.release.monitored(),
            "the build manifest of the restore image names no {key} for the {DEVICE_CLASS}, which \
             macOS {} boots",
            keys.release.name()
        );
    }
    check_keys(image, &board, &keys, work)?;
    if let Some(asset) = whole {
        log(format!(
            "macos-m1: checking the SHA-256 of {}\n",
            image.display()
        ));
        check_image_digest(image, asset)?;
    }
    let dest = work.join("boot-set");
    log(format!(
        "macos-m1: taking the boot set of the J274 out of the restore image into {}\n",
        dest.display()
    ));
    let taken = extract_manifest_boot_set(image, DEVICE_CLASS, &dest)?;
    let names = BOOT_SET.map(|f| (f.key, f.file));
    let set: Vec<BootFile<'_>> = taken
        .iter()
        .map(|(file, member, size)| BootFile {
            key: names
                .iter()
                .chain(&MONITORS)
                .find(|n| n.1 == *file)
                .map_or("", |n| n.0),
            member,
            file,
            size: *size,
            sha256: "",
        })
        .collect();
    let disk = work.join("macos-disk.img");
    log(format!(
        "macos-m1: composing the disk ({size} bytes) into {}\n",
        disk.display()
    ));
    let composed = compose_disk(
        image,
        &DiskPlan {
            set: &set,
            boot_dir: &dest,
            os_member: &board.file("OS")?.member,
            cryptexes: Some(CryptexMembers {
                os: &board.file("Cryptex1,SystemOS")?.member,
                app: &board.file("Cryptex1,AppOS")?.member,
                ticket: CRYPTEXES.ticket,
            }),
            agent,
            size,
            work,
            keys: Some(keys),
            group: keys.release.group_by(),
        },
        &disk,
    )?;
    let boot = BootSet::of_release(&dest, keys.release);
    Ok(prepared(composed, boot, disk, log))
}

/// What a composer run made, said by counts and names, as [`Prepared`].
fn prepared(composed: Composed, boot: BootSet, disk: PathBuf, log: &dyn Fn(String)) -> Prepared {
    if !composed.cryptexes.is_empty() {
        log(format!("macos-m1: {}\n", composed.cryptexes));
    }
    if !composed.cache.is_empty() {
        log(format!(
            "macos-m1: the system volume holds the dyld shared cache of the OS cryptex: {} files, {} bytes\n",
            composed.cache.len(),
            composed.cache.iter().map(|f| f.1).sum::<u64>()
        ));
    }
    if !composed.cache_left_out.is_empty() {
        log(format!(
            "macos-m1: files of the OS cryptex's dyld shared cache directories left out: {}\n",
            composed.cache_left_out.join(", ")
        ));
    }
    Prepared {
        boot,
        disk,
        preboot_dir: composed.preboot_dir,
        cache: composed.cache,
    }
}

/// The macOS step of a build as a value: by default [`prepare`]; a test of
/// the whole build gives one on made-up inputs (F3 of the review of
/// #2218), since the real one checks the image against the manifest and
/// takes the agent of MC13.
pub type Prepare = std::sync::Arc<
    dyn Fn(
            &crate::config::model::TemplateDef,
            &Path,
            &Path,
            &dyn Fn(String),
        ) -> Result<(Prepared, String)>
        + Send
        + Sync,
>;

/// How the build finds the files of the J274 in a restore image.
#[derive(Clone, Copy)]
pub enum Files<'a> {
    /// By a table of this build: 13.5.
    Table {
        set: &'a [BootFile<'a>],
        os_member: &'a str,
        cryptexes: Option<CryptexMembers<'a>>,
    },
    /// By the image's own build manifest.
    BuildManifest,
}

impl Files<'static> {
    fn of(release: Version) -> Files<'static> {
        match release {
            Version::V27_3_1 => Files::BuildManifest,
            Version::V13_5 | Version::V13_7_8 => Files::Table {
                set: &BOOT_SET,
                os_member: OS_MEMBER,
                cryptexes: Some(CRYPTEXES),
            },
        }
    }
}

/// The restore image of a release, and what the build knows of it.
pub struct ReleaseImage<'a> {
    pub release: Version,
    pub path: &'a Path,
    /// The entries of `hv/apple-assets/MANIFEST.toml`.
    pub known: &'a [Asset],
    pub files: Files<'a>,
    /// The host configuration, for the keys of the encrypted images.
    pub host: &'a AppleHost,
}

/// The steps of a macOS build up to the seal on the restore image `image`:
/// first the checks, the cheap ones first (the size, the keys, the SHA-256
/// of the whole file), so that a wrong image or key writes no disk; then
/// the boot set and the disk into `work`.
pub fn prepare_release(
    image: &ReleaseImage<'_>,
    agent: &[u8],
    size: u64,
    work: &Path,
    log: &dyn Fn(String),
) -> Result<Prepared> {
    let (release, path) = (image.release, image.path);
    let name = release
        .restore_image()
        .with_context(|| format!("macOS {} has no restore image", release.name()))?;
    let asset = image
        .known
        .iter()
        .find(|a| a.name == name)
        .with_context(|| format!("hv/apple-assets/MANIFEST.toml has no entry {name:?}"))?;
    log(format!(
        "macos-m1: checking {} against {} (macOS {}, size and SHA-256)\n",
        path.display(),
        asset.repo_path(),
        release.name()
    ));
    check_image_size(path, asset, image.known)?;
    match image.files {
        Files::Table {
            set,
            os_member,
            cryptexes,
        } => {
            check_image_digest(path, asset)?;
            prepare_from(path, set, os_member, cryptexes, agent, size, work, log)
        }
        Files::BuildManifest => {
            let keys = archive_key::Keys {
                release,
                host: image.host,
            };
            prepare_by_manifest(path, Some(asset), keys, agent, size, work, log)
        }
    }
}

/// Where a build puts its version, and what its build VM has.
#[derive(Debug, Clone)]
pub struct Target {
    /// The template store.
    pub store: PathBuf,
    /// The memory of the build VM in bytes.
    pub memory: u64,
}

/// The steps of a macOS template build up to the seal: [`prepare_release`]
/// on the restore image that the template names, with the agent of MC13 for
/// the template's arch and the keys of the host configuration. The checks of
/// the host come first ([`checks`]). Returns the boot set and the composed
/// disk, and the agent's version.
pub fn prepare(
    def: &crate::config::model::TemplateDef,
    root: &Path,
    work: &Path,
    target: &Target,
    log: &dyn Fn(String),
) -> Result<(Prepared, String)> {
    let path = restore_image_of(def, root)?;
    // The keys are in the memory of this process only, until the composer
    // ends: the build writes them into no file and no log.
    let host = HostConfig::load_default().context("the host config is unreadable")?;
    let gpu = def.gpu.as_ref();
    let boot = gpu.map(|gpu| checks::Boot::of_host(gpu, target.memory, &host));
    let boots = boot.is_some();
    let in_template = || format!("template \"{}\"", def.name);
    let warnings = checks::Host::of(work, &target.store, boot).check();
    for warning in warnings.with_context(in_template)? {
        log(format!("warning: macos-m1: {warning}\n"));
    }
    let release = Version::declared(&def.version).with_context(|| {
        format!(
            "template \"{}\": version = \"{}\" names no macOS release: {}",
            def.name,
            def.version,
            Version::template_names()
        )
    })?;
    if boots {
        checks::has_a_display(release, &host).with_context(in_template)?;
        checks::reads_the_setup(release, checks::TESSERACT).with_context(in_template)?;
    }
    // The agent first: a build without it refuses before the hash of the
    // restore image is taken (card MC14a).
    let agent = agent_in(&crate::agent_asset::candidate_dirs(), &def.arch)?;
    log(format!(
        "macos-m1: the agent {} ({} bytes, {})\n",
        agent.path.display(),
        agent.bytes.len(),
        agent.version
    ));
    let image = ReleaseImage {
        release,
        path: &path,
        known: &apple_assets::manifest()?,
        files: Files::of(release),
        host: &host.apple,
    };
    let size = def.disk.unwrap_or(DEFAULT_DISK);
    let prepared =
        prepare_release(&image, &agent.bytes, size, work, log).with_context(in_template)?;
    Ok((prepared, agent.version))
}

/// The agent a macOS M1 build puts on the data volume: the file
/// `guest/build-agent.sh` made, its bytes and the stamp of its `VERSION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub version: String,
}

/// The agent of MC13 for a macOS template of `arch`, under the base
/// directories `dirs` (the ones every guest's agent is looked up in,
/// `agent_asset::candidate_dirs`), checked to be what the machine can run
/// ([`check_agent`]). A build with no agent, or with a file that is not
/// one, refuses and names the command that makes it: the disk never gets
/// other bytes in the agent's place (card MC14a, Q4 of MC12d).
pub fn agent_in(dirs: &[PathBuf], arch: &str) -> Result<Agent> {
    use crate::agent_asset::AgentOs;
    let asset = crate::agent_asset::ensure_agent_asset_in(dirs, AgentOs::Macos, arch)
        .context("a macOS template needs the vmlab agent on its data volume")?;
    let bytes = asset.read()?;
    check_agent(&bytes).map_err(|why| {
        anyhow::anyhow!(
            "{} is not the agent of a macOS M1 machine: {why}. Build it again with \
             `guest/build-agent.sh macos-{arch}`",
            asset.path.display()
        )
    })?;
    Ok(Agent {
        path: asset.path,
        bytes,
        version: asset.version,
    })
}

/// `MH_MAGIC_64`, `CPU_TYPE_ARM64`, `MH_EXECUTE` and `LC_CODE_SIGNATURE` of
/// the published Mach-O format (`mach-o/loader.h`, `mach/machine.h`), as
/// `scripts/macho_signature.py` names them.
const MH_MAGIC_64: u32 = 0xfeed_facf;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;
const MH_EXECUTE: u32 = 2;
const LC_CODE_SIGNATURE: u32 = 0x1d;
/// The size of `mach_header_64`.
const MACH_HEADER_64: usize = 32;

/// Whether `bytes` are a program the M1 machine can start: a thin 64-bit
/// Mach-O executable for arm64 that names a code signature (the
/// Apple-silicon kernel runs no unsigned arm64 code). The signature's
/// hashes are the merge bar's to check (`scripts/macho_signature.py`,
/// `just ci::guest-macos-cross-build`); this is the check that keeps a
/// file of another kind off the disk.
pub fn check_agent(bytes: &[u8]) -> std::result::Result<(), String> {
    if bytes.len() < MACH_HEADER_64 {
        return Err(format!(
            "{} bytes, too short for a Mach-O header",
            bytes.len()
        ));
    }
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    if word(0) != MH_MAGIC_64 {
        return Err("not a thin 64-bit Mach-O".into());
    }
    if word(4) != CPU_TYPE_ARM64 {
        return Err(format!("its CPU type {:#x} is not arm64", word(4)));
    }
    if word(12) != MH_EXECUTE {
        return Err(format!("its file type {} is not an executable", word(12)));
    }
    let mut at = MACH_HEADER_64;
    for _ in 0..word(16) {
        if bytes.len() - at < 8 {
            return Err("its load commands run past the end of the file".into());
        }
        let size = word(at + 4) as usize;
        if size < 8 || size > bytes.len() - at {
            return Err(format!("the load command at {at} has size {size}"));
        }
        if word(at) == LC_CODE_SIGNATURE {
            return Ok(());
        }
        at += size;
    }
    Err("it has no code signature, and the machine runs no unsigned arm64 code".into())
}

#[cfg(test)]
pub(crate) mod tests {
    //! Every Apple file here is made-up bytes (rule C2): the archives are
    //! built in memory by the test, with names of the restore image and
    //! contents of the test's own.
    use super::*;

    /// G1610 (N3 of the review of #3262): on a Mac the data volume names the
    /// volume group. The setup of 27.3.1 needs that, and the disks of the
    /// other versions keep the system volume.
    #[test]
    fn the_data_volume_names_the_group_of_27_3_1_only() {
        for version in Version::ALL {
            let by_data = matches!(version.group_by(), disk::GroupBy::Data);
            assert_eq!(by_data, version == Version::V27_3_1, "{version:?}");
        }
    }

    /// One member of a made-up archive.
    struct Entry<'a> {
        name: &'a str,
        data: &'a [u8],
        deflate: bool,
        zip64: bool,
    }

    /// A zip archive of `entries`, each stored or deflated, its sizes and
    /// offset in ZIP64's extra field where asked.
    fn zip(entries: &[Entry<'_>]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for e in entries {
            let body = if e.deflate {
                let mut enc =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                enc.write_all(e.data).unwrap();
                enc.finish().unwrap()
            } else {
                e.data.to_vec()
            };
            let method: u16 = if e.deflate { 8 } else { 0 };
            let offset = out.len() as u64;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&[45, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 16]);
            out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(e.name.as_bytes());
            out.extend_from_slice(&body);
            let (c32, s32, o32, extra) = if e.zip64 {
                let mut x = Vec::new();
                x.extend_from_slice(&1u16.to_le_bytes());
                x.extend_from_slice(&24u16.to_le_bytes());
                x.extend_from_slice(&(e.data.len() as u64).to_le_bytes());
                x.extend_from_slice(&(body.len() as u64).to_le_bytes());
                x.extend_from_slice(&offset.to_le_bytes());
                (u32::MAX, u32::MAX, u32::MAX, x)
            } else {
                (
                    body.len() as u32,
                    e.data.len() as u32,
                    offset as u32,
                    Vec::new(),
                )
            };
            dir.extend_from_slice(b"PK\x01\x02");
            dir.extend_from_slice(&[45, 0, 45, 0, 0, 0]);
            dir.extend_from_slice(&method.to_le_bytes());
            dir.extend_from_slice(&[0; 8]);
            dir.extend_from_slice(&c32.to_le_bytes());
            dir.extend_from_slice(&s32.to_le_bytes());
            dir.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            // The comment's length, the disk, the internal and external
            // attributes: 10 bytes, then the local header's offset at 42.
            dir.extend_from_slice(&[0; 10]);
            dir.extend_from_slice(&o32.to_le_bytes());
            dir.extend_from_slice(e.name.as_bytes());
            dir.extend_from_slice(&extra);
        }
        let dir_offset = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&dir_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    /// A boot set of made-up files: each the members of [`BOOT_SET`] with
    /// the size and digest of the test's bytes.
    fn made_up_set(bodies: &[Vec<u8>; 4]) -> [BootFile<'static>; 4] {
        let mut set = BOOT_SET;
        for (f, body) in set.iter_mut().zip(bodies) {
            f.size = body.len() as u64;
            f.sha256 = Box::leak(hex::encode(Sha256::digest(body)).into_boxed_str());
        }
        set
    }

    fn bodies() -> [Vec<u8>; 4] {
        [
            b"made-up kernel file ".repeat(200),
            b"made-up tree".to_vec(),
            b"made-up trust cache ".repeat(50),
            b"made-up sep firmware".to_vec(),
        ]
    }

    /// A2: the build takes the four files of the J274's boot set out of the
    /// restore image, stored, deflated and behind ZIP64's fields alike, and
    /// seals each under its own name, unchanged.
    #[test]
    fn the_boot_set_comes_out_of_the_restore_image_as_it_holds_it() {
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let entries: Vec<Entry<'_>> = set
            .iter()
            .zip(&bodies)
            .enumerate()
            .map(|(i, (f, body))| Entry {
                name: f.member,
                data: body,
                deflate: i % 2 == 0,
                zip64: i >= 2,
            })
            .chain([Entry {
                name: "BuildManifest.plist",
                data: b"<plist/>",
                deflate: false,
                zip64: false,
            }])
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        std::fs::write(&ipsw, zip(&entries)).unwrap();
        let out = dir.path().join("boot-set");
        extract_boot_set(&ipsw, &set, &out).unwrap();
        let sealed = BootSet::in_dir(&out);
        assert!(sealed.missing().is_empty(), "{:?}", sealed.missing());
        assert_eq!(std::fs::read(&sealed.kernelcache).unwrap(), bodies[0]);
        assert_eq!(std::fs::read(&sealed.device_tree).unwrap(), bodies[1]);
        assert_eq!(std::fs::read(&sealed.trust_cache).unwrap(), bodies[2]);
        assert_eq!(std::fs::read(&sealed.sep_firmware).unwrap(), bodies[3]);
    }

    /// A file of the boot set that the image lacks, or that is not the one
    /// MC2 measured, is refused by its key and its path in the image.
    #[test]
    fn a_missing_or_different_boot_file_is_refused_by_name() {
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        let three: Vec<Entry<'_>> = set[..3]
            .iter()
            .zip(&bodies)
            .map(|(f, body)| Entry {
                name: f.member,
                data: body,
                deflate: false,
                zip64: false,
            })
            .collect();
        std::fs::write(&ipsw, zip(&three)).unwrap();
        let err = extract_boot_set(&ipsw, &set, &dir.path().join("a")).unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("sep-firmware.j274.RELEASE.im4p") && err.contains("SEP"),
            "{err}"
        );
        let mut changed = bodies.clone();
        changed[1] = b"made-up treE".to_vec();
        let entries: Vec<Entry<'_>> = set
            .iter()
            .zip(&changed)
            .map(|(f, body)| Entry {
                name: f.member,
                data: body,
                deflate: true,
                zip64: false,
            })
            .collect();
        std::fs::write(&ipsw, zip(&entries)).unwrap();
        let err = extract_boot_set(&ipsw, &set, &dir.path().join("b")).unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("DeviceTree.j274ap.im4p") && err.contains("SHA-256"),
            "{err}"
        );
        std::fs::write(&ipsw, b"not a zip").unwrap();
        assert!(extract_boot_set(&ipsw, &set, &dir.path().join("c")).is_err());
    }

    /// A2: a file that is not the manifest's restore image is refused by its
    /// size, then by its SHA-256, naming the manifest path.
    #[test]
    fn a_file_that_is_not_the_manifest_restore_image_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"a stand-in for the restore image";
        let path = dir.path().join("restore.ipsw");
        std::fs::write(&path, data).unwrap();
        let mut asset = Asset {
            name: "restore-image".into(),
            path: "macos/{version}/restore.ipsw".into(),
            version: "99.0".into(),
            size: data.len() as u64 + 1,
            sha256: hex::encode(Sha256::digest(data)),
        };
        let err = check_image_size(&path, &asset, &[]).unwrap_err();
        assert!(
            err.to_string()
                .contains("hv/apple-assets/macos/99.0/restore.ipsw"),
            "{err}"
        );
        asset.size = data.len() as u64;
        check_image_size(&path, &asset, &[]).unwrap();
        check_image_digest(&path, &asset).unwrap();
        asset.sha256 = "0".repeat(64);
        check_image_size(&path, &asset, &[]).unwrap();
        let err = check_image_digest(&path, &asset).unwrap_err();
        assert!(err.to_string().contains("SHA-256"), "{err}");
    }

    /// Every part of the composer is built (AW6, AW7, AW8 and AW11 among
    /// them, N2 of the review of #2214), so the build refuses none; a part
    /// marked missing is refused by its code and its card, and only it.
    #[test]
    fn the_composer_refuses_naming_each_missing_part() {
        assert_eq!(composer_refusal(&COMPOSER), None);
        for code in ["AW6", "AW7", "AW8", "AW11", "MN20"] {
            assert!(
                COMPOSER.iter().any(|p| p.code == code && p.built.is_some()),
                "{code}"
            );
        }
        let some = COMPOSER.map(|p| Part {
            built: (!matches!(p.code, "AW7" | "AW8")).then_some("here"),
            ..p
        });
        let why = composer_refusal(&some).expect("two parts are missing");
        for p in some.iter().filter(|p| p.built.is_none()) {
            assert!(why.contains(p.code) && why.contains(p.card), "{why}");
        }
        for p in some.iter().filter(|p| p.built.is_some()) {
            assert!(!why.contains(&format!("{} (", p.code)), "{why}");
        }
    }

    /// The made-up `OS` image: a GPT disk of 512-byte sectors whose one
    /// APFS partition holds a container of a system volume alone, with a
    /// made-up firmlink list, the form MU18 found (`MC2-REPORT.md`) but for
    /// the UDIF wrapping, which [`os_udif`] adds.
    fn os_image() -> Vec<u8> {
        use vmlab_hv_firmware::apple::apfs::Source;
        use vmlab_hv_firmware::apple::apfs::volume::APFS_VOL_ROLE_SYSTEM;
        use vmlab_hv_firmware::apple::apfs::write::{
            ContainerSpec, VolumeSpec, files::FileSpec, gpt, write,
        };
        let system = VolumeSpec {
            case_insensitive: true,
            files: vec![
                FileSpec::dir("usr"),
                FileSpec::dir("usr/share"),
                FileSpec::with_data(
                    content::FIRMLINKS_PATH,
                    b"/Library\tLibrary\n/Users\tUsers\n/private\tprivate\n",
                ),
            ],
            ..VolumeSpec::new("Made-up HD", APFS_VOL_ROLE_SYSTEM, [1; 16])
        };
        let container = write(&ContainerSpec {
            block_size: 4096,
            block_count: (8 << 20) / 4096,
            uuid: [5; 16],
            volumes: vec![system],
            time: 1_700_000_000_000_000_000,
            crypto_sw: false,
        })
        .unwrap();
        let (disk, _) = gpt::compose(
            &gpt::DiskSpec {
                sector: 512,
                size: 10 << 20,
                disk_guid: [7; 16],
                partition_guid: [8; 16],
                name: "Made-up HD".into(),
            },
            &container,
            4096,
        )
        .unwrap();
        let mut bytes = vec![0; disk.size() as usize];
        disk.read_at(0, &mut bytes).unwrap();
        bytes
    }

    /// The made-up `OS` image in its UDIF wrapping, as the real one is
    /// (MU18): its parts cut as the real image's, chunks of LZFSE, raw and
    /// zlib, and zero fill.
    fn os_udif(raw: &[u8]) -> Vec<u8> {
        use vmlab_hv_firmware::apple::udif::{
            Kind,
            testing::{Plan, wrap},
        };
        let sectors = raw.len() as u64 / 512;
        wrap(
            raw,
            &Plan {
                chunk: 2048,
                parts: vec![
                    ("Protective Master Boot Record".into(), 0),
                    ("GPT".into(), 1),
                    ("Apple_APFS".into(), 34),
                    ("Backup GPT".into(), sectors - 33),
                ],
                kinds: vec![Kind::Lzfse, Kind::Lzfse, Kind::Raw, Kind::Zlib],
            },
        )
    }

    /// A made-up restore image written to `path`, its `OS` member in UDIF:
    /// the boot set's table and the bytes of its four files. The build's
    /// test through the seal (`template::build`) starts from it.
    pub(crate) fn made_up_restore_image(path: &Path) -> ([BootFile<'static>; 4], [Vec<u8>; 4]) {
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let os = os_udif(&os_image());
        std::fs::write(path, made_up_ipsw(&bodies, &set, &os, false)).unwrap();
        (set, bodies)
    }

    /// A made-up root hash file: a header and three slots (the sizes of
    /// `disk::BLOB_HEADER` and `disk::BLOB_SLOT`), in the wrapping of a
    /// boot file.
    fn root_hash() -> Vec<u8> {
        let payload: Vec<u8> = (0..disk::BLOB_HEADER + 3 * disk::BLOB_SLOT)
            .map(|n| (n * 5 + 1) as u8)
            .collect();
        vmlab_hv_firmware::apple::testing::im4p("isys", &payload, None)
    }

    /// The made-up restore image of a made-up machine: the boot set's
    /// members, the `OS` member, stored or deflated, and its root hash
    /// file.
    fn made_up_ipsw(
        bodies: &[Vec<u8>; 4],
        set: &[BootFile; 4],
        os: &[u8],
        deflate: bool,
    ) -> Vec<u8> {
        made_up_ipsw_with(bodies, set, os, deflate, &[])
    }

    /// [`made_up_ipsw`] with the members `extra` behind the others, each
    /// deflated.
    fn made_up_ipsw_with(
        bodies: &[Vec<u8>; 4],
        set: &[BootFile; 4],
        os: &[u8],
        deflate: bool,
        extra: &[(&str, &[u8])],
    ) -> Vec<u8> {
        let mut entries: Vec<Entry<'_>> = set
            .iter()
            .zip(bodies)
            .map(|(f, body)| Entry {
                name: f.member,
                data: body,
                deflate: true,
                zip64: false,
            })
            .collect();
        entries.push(Entry {
            name: OS_MEMBER,
            data: os,
            deflate,
            zip64: false,
        });
        let name = disk::root_hash_member(OS_MEMBER);
        let root_hash = root_hash();
        entries.push(Entry {
            name: &name,
            data: &root_hash,
            deflate: true,
            zip64: false,
        });
        for (name, data) in extra {
            entries.push(Entry {
                name,
                data,
                deflate: true,
                zip64: false,
            });
        }
        zip(&entries)
    }

    /// A made-up OS cryptex: a container of one volume whose
    /// `System/Library/dyld` holds one made-up file.
    fn cryptex_image(cache: &[u8]) -> Vec<u8> {
        use vmlab_hv_firmware::apple::apfs::Source;
        use vmlab_hv_firmware::apple::apfs::write::{
            ContainerSpec, VolumeSpec, files::FileSpec, write,
        };
        let container = write(&ContainerSpec {
            block_size: 4096,
            block_count: (8 << 20) / 4096,
            uuid: [6; 16],
            volumes: vec![VolumeSpec {
                files: vec![
                    FileSpec::dir("System"),
                    FileSpec::dir("System/Library"),
                    FileSpec::dir("System/Library/dyld"),
                    FileSpec::with_data("System/Library/dyld/made-up_cache", cache),
                ],
                ..VolumeSpec::new("made-up cryptex", 0, [9; 16])
            }],
            time: 1_700_000_000_000_000_000,
            crypto_sw: false,
        })
        .unwrap();
        let mut bytes = vec![0; container.size() as usize];
        container.read_at(0, &mut bytes).unwrap();
        bytes
    }

    /// Stop S13 (card MC12e): with a cryptex member the build puts its
    /// dyld shared cache into `System/Library/dyld` of the system volume,
    /// says so by count and bytes, and leaves no copy of the member in the
    /// work directory; an image without the member it was told to take is
    /// refused by the member's name.
    #[test]
    fn the_build_puts_the_shared_cache_of_the_cryptex_member_on_the_system_volume() {
        use vmlab_hv_firmware::apple::apfs::volume as rvolume;
        use vmlab_hv_firmware::apple::apfs::write::gpt;
        use vmlab_hv_firmware::apple::apfs::{check, container::Container};

        const CRYPTEX: &str = "made-up-cryptex.dmg";
        const MEMBERS: CryptexMembers<'static> = CryptexMembers {
            os: CRYPTEX,
            app: "made-up-app.dmg",
            ticket: "made-up/ticket.im4m",
        };
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let cache: Vec<u8> = (0..70_000u32).map(|n| (n * 7 + 3) as u8).collect();
        let cryptex = cryptex_image(&cache);
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        std::fs::write(
            &ipsw,
            made_up_ipsw_with(&bodies, &set, &os_image(), true, &[(CRYPTEX, &cryptex)]),
        )
        .unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let lines = std::cell::RefCell::new(Vec::new());
        let prepared = prepare_from(
            &ipsw,
            &set,
            OS_MEMBER,
            Some(MEMBERS),
            b"agent",
            3 << 30,
            &work,
            &|line| lines.borrow_mut().push(line),
        )
        .unwrap();
        assert_eq!(
            prepared.cache,
            vec![("made-up_cache".to_string(), cache.len() as u64)]
        );
        assert!(
            lines
                .borrow()
                .iter()
                .any(|l| l.contains("1 files, 70000 bytes")),
            "{:?}",
            lines.borrow()
        );
        assert!(!work.join("image.part").exists());
        // The image has no ticket: the words say what is missing.
        assert!(
            lines
                .borrow()
                .iter()
                .any(|l| l.contains(MEMBERS.ticket) && l.contains("Safari")),
            "{:?}",
            lines.borrow()
        );
        assert_eq!(
            disk::boot_volume(&File::open(&prepared.disk).unwrap())
                .unwrap()
                .ticket,
            None
        );

        let file = File::open(&prepared.disk).unwrap();
        let parts = gpt::partitions(&file, 4096).unwrap();
        let part = Window {
            inner: &file,
            offset: parts[0].offset(4096),
            len: parts[0].len(4096),
        };
        let report = check::check(&part);
        assert!(report.accepted(), "{report}");
        let c = Container::open(&part).unwrap();
        let system = rvolume::volumes(&c)
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .find(|v| v.sb.role == rvolume::APFS_VOL_ROLE_SYSTEM)
            .unwrap();
        let id = system
            .lookup(&c, "System/Library/dyld/made-up_cache")
            .unwrap();
        assert!(system.read_file(&c, id).unwrap() == cache);

        // The member the build was told to take is not in the image.
        let err = prepare_from(
            &ipsw,
            &set,
            OS_MEMBER,
            Some(CryptexMembers {
                os: "no-such-cryptex.dmg",
                ..MEMBERS
            }),
            b"agent",
            3 << 30,
            &work,
            &|_| {},
        )
        .unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("no-such-cryptex.dmg") && err.contains("OS cryptex"),
            "{err}"
        );
    }

    /// Card #3100: from a restore image with the ticket of the board the
    /// build puts both cryptexes, their root hash files and trust caches
    /// and the ticket on the Preboot volume, unchanged, and leaves no copy
    /// in the work directory. An image that has the ticket and lacks a part
    /// is refused by the name of the part. Everything is made up.
    #[test]
    fn the_build_puts_the_cryptexes_and_the_ticket_on_the_preboot_volume() {
        use vmlab_hv_firmware::apple::apfs::volume as rvolume;
        use vmlab_hv_firmware::apple::apfs::write::gpt;
        use vmlab_hv_firmware::apple::apfs::{check, container::Container};

        const MEMBERS: CryptexMembers<'static> = CryptexMembers {
            os: "made-up-os.dmg",
            app: "made-up-app.dmg",
            ticket: "made-up/ticket.im4m",
        };
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let os = cryptex_image(&[7; 70_000]);
        let app = b"a made-up App image ".repeat(4000);
        let extra: [(&str, &[u8]); 7] = [
            (MEMBERS.os, &os),
            ("Firmware/made-up-os.dmg.root_hash", b"made-up OS root"),
            ("Firmware/made-up-os.dmg.trustcache", b"made-up OS trust"),
            (MEMBERS.app, &app),
            ("Firmware/made-up-app.dmg.root_hash", b"made-up App root"),
            ("Firmware/made-up-app.dmg.trustcache", b"made-up App trust"),
            (MEMBERS.ticket, b"a made-up ticket"),
        ];
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let build = |extra: &[(&str, &[u8])]| {
            std::fs::write(
                &ipsw,
                made_up_ipsw_with(&bodies, &set, &os_image(), true, extra),
            )
            .unwrap();
            prepare_from(
                &ipsw,
                &set,
                OS_MEMBER,
                Some(MEMBERS),
                b"agent",
                3 << 30,
                &work,
                &|_| {},
            )
        };
        let prepared = build(&extra).unwrap();
        for left in ["image.part", "member.part"] {
            assert!(!work.join(left).exists(), "{left}");
        }
        let file = File::open(&prepared.disk).unwrap();
        let parts = gpt::partitions(&file, 4096).unwrap();
        let part = Window {
            inner: &file,
            offset: parts[0].offset(4096),
            len: parts[0].len(4096),
        };
        let report = check::check(&part);
        assert!(report.accepted(), "{report}");
        let c = Container::open(&part).unwrap();
        let preboot = rvolume::volumes(&c)
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .find(|v| v.sb.role == rvolume::APFS_VOL_ROLE_PREBOOT)
            .unwrap();
        for (name, (_, body)) in [
            "os.dmg",
            "os.dmg.root_hash",
            "os.dmg.trustcache",
            "app.dmg",
            "app.dmg.root_hash",
            "app.dmg.trustcache",
            "apticket.j274ap.im4m",
        ]
        .into_iter()
        .zip(&extra)
        {
            let path = format!("{}/cryptex1/current/{name}", prepared.preboot_dir);
            let id = preboot.lookup(&c, &path).unwrap();
            assert!(preboot.read_file(&c, id).unwrap() == *body, "{path}");
        }
        for dir in ["Cryptexes/OS", "Cryptexes/App"] {
            preboot.lookup(&c, dir).unwrap();
        }
        assert!(disk::boot_volume(&file).unwrap().ticket.unwrap().is_ok());
        // The guest attaches the OS cryptex, so the system volume has no
        // copy of its dyld shared cache.
        assert!(prepared.cache.is_empty(), "{:?}", prepared.cache);

        for lacks in [3, 5] {
            let mut some = extra.to_vec();
            some.remove(lacks);
            let err = format!("{:#}", build(&some).unwrap_err());
            assert!(err.contains(extra[lacks].0), "{err}");
        }
    }

    /// Card #3259: from a restore image whose build manifest names an
    /// encrypted system image and an encrypted OS cryptex, the build reads
    /// both through the keys of the host configuration; the disk is accepted
    /// and holds the OS cryptex decrypted. Without a key the build is refused
    /// before it writes anything (card #3264), and with a changed image by
    /// the name of the image. Everything is made up.
    #[test]
    fn the_build_reads_the_encrypted_images_that_the_build_manifest_names() {
        use super::super::archive_key::tests::host;
        use vmlab_hv_firmware::apple::apfs::volume as rvolume;
        use vmlab_hv_firmware::apple::apfs::write::gpt;
        use vmlab_hv_firmware::apple::apfs::{check, container::Container};

        let made_up = LaterImage::new();
        let (os_key, sys_key) = (LaterImage::OS_KEY, LaterImage::SYS_KEY);
        let (os, cryptex, app) = (&made_up.os, &made_up.cryptex, &made_up.app);
        let image = |os: &[u8]| {
            let mut files = made_up.files();
            for file in &mut files {
                if file.0 == "OS" {
                    (file.2, file.3) = (os, os);
                }
            }
            manifest_ipsw(&files)
        };
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        std::fs::write(&ipsw, image(os)).unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let build = |keys: &[(&str, [u8; aea::KEY])]| {
            let keys = archive_key::Keys {
                release: Version::V27_3_1,
                host: &host("27.3.1", keys),
            };
            prepare_by_manifest(&ipsw, None, keys, b"agent", 3 << 30, &work, &|_| {})
        };
        let err = format!("{:#}", build(&[(SYSTEM, os_key)]).unwrap_err());
        assert!(
            err.contains("the image \"os-cryptex\" is encrypted")
                && err.contains(archive_key::SCRIPT),
            "{err}"
        );
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);

        let keys = [(SYSTEM, os_key), (OS_CRYPTEX, sys_key)];
        let prepared = build(&keys).unwrap();
        // The boot set and the disk, and nothing else.
        let mut left: Vec<_> = std::fs::read_dir(&work)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["boot-set", "macos-disk.img"]);

        let file = File::open(&prepared.disk).unwrap();
        let parts = gpt::partitions(&file, 4096).unwrap();
        let part = Window {
            inner: &file,
            offset: parts[0].offset(4096),
            len: parts[0].len(4096),
        };
        let report = check::check(&part);
        assert!(report.accepted(), "{report}");
        let c = Container::open(&part).unwrap();
        let preboot = rvolume::volumes(&c)
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .find(|v| v.sb.role == rvolume::APFS_VOL_ROLE_PREBOOT)
            .unwrap();
        for (path, body) in [
            ("cryptex1/current/os.dmg", cryptex),
            ("cryptex1/current/app.dmg", app),
            ("restore/Firmware/os.dmg.aea.root_hash", &made_up.small[0].1),
        ] {
            let path = format!("{}/{path}", prepared.preboot_dir);
            let id = preboot.lookup(&c, &path).unwrap();
            assert!(preboot.read_file(&c, id).unwrap() == *body, "{path}");
        }
        assert!(disk::boot_volume(&file).unwrap().ticket.unwrap().is_ok());

        let mut changed = os.clone();
        let middle = changed.len() / 2;
        changed[middle] ^= 1;
        std::fs::write(&ipsw, image(&changed)).unwrap();
        let err = format!("{:#}", build(&keys).unwrap_err());
        assert!(
            err.contains("os.dmg.aea") && err.contains("it was changed"),
            "{err}"
        );
    }

    /// The files of a made-up restore image in the form of 27.3.1: its build
    /// manifest names them, the system image and the OS cryptex are
    /// encrypted with made-up keys, and the boot set has the two monitors.
    pub(crate) struct LaterImage {
        bodies: [Vec<u8>; 4],
        os: Vec<u8>,
        cryptex: Vec<u8>,
        sys: Vec<u8>,
        app: Vec<u8>,
        small: [(&'static str, Vec<u8>); 6],
    }

    impl LaterImage {
        pub(crate) const OS_KEY: [u8; aea::KEY] = [0x21; aea::KEY];
        pub(crate) const SYS_KEY: [u8; aea::KEY] = [0x43; aea::KEY];
        pub(crate) const MONITORS: [&'static [u8]; 2] = [b"made-up monitor", b"the second one"];

        pub(crate) fn new() -> LaterImage {
            use vmlab_hv_firmware::apple::aea::testing::{Plan, seal};
            let plan = Plan {
                segment: 1 << 16,
                ..Plan::default()
            };
            let cryptex = cryptex_image(&[7; 70_000]);
            LaterImage {
                bodies: bodies(),
                os: seal(&os_image(), &Self::OS_KEY, &plan),
                sys: seal(&cryptex, &Self::SYS_KEY, &plan),
                cryptex,
                app: b"a made-up App image ".repeat(4000),
                small: [
                    ("Firmware/os.dmg.aea.root_hash", root_hash()),
                    ("Firmware/sys.dmg.aea.root_hash", b"OS root".to_vec()),
                    ("Firmware/sys.dmg.aea.trustcache", b"OS trust".to_vec()),
                    ("Firmware/app.dmg.root_hash", b"App root".to_vec()),
                    ("Firmware/app.dmg.trustcache", b"App trust".to_vec()),
                    (CRYPTEXES.ticket, b"a made-up ticket".to_vec()),
                ],
            }
        }

        /// The files as [`manifest_ipsw`] takes them.
        pub(crate) fn files(&self) -> Vec<(&str, &str, &[u8], &[u8])> {
            let mut files: Vec<(&str, &str, &[u8])> = BOOT_SET
                .iter()
                .zip(["k", "Firmware/t", "Firmware/c", "Firmware/s"])
                .zip(&self.bodies)
                .map(|((f, path), body)| (f.key, path, body.as_slice()))
                .collect();
            files.push((MONITORS[0].0, "Firmware/m1", Self::MONITORS[0]));
            files.push((MONITORS[1].0, "Firmware/m2", Self::MONITORS[1]));
            files.push(("OS", "os.dmg.aea", &self.os));
            files.push(("Cryptex1,SystemOS", "sys.dmg.aea", &self.sys));
            files.push(("Cryptex1,AppOS", "app.dmg", &self.app));
            files.extend(self.small.iter().map(|(p, b)| (*p, *p, b.as_slice())));
            files.into_iter().map(|(k, p, b)| (k, p, b, b)).collect()
        }

        /// The host configuration with both keys.
        pub(crate) fn host() -> AppleHost {
            let keys = [(SYSTEM, Self::OS_KEY), (OS_CRYPTEX, Self::SYS_KEY)];
            super::super::archive_key::tests::host("27.3.1", &keys)
        }
    }

    /// The manifest entry of `release` for the made-up image `bytes`.
    pub(crate) fn made_up_asset(release: Version, bytes: &[u8]) -> Asset {
        Asset {
            name: release.restore_image().unwrap().into(),
            path: "macos/{version}/restore.ipsw".into(),
            version: release.name().into(),
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        }
    }

    /// TS2 of phase macos-m1: the build takes the image of the release that
    /// the template names, in both forms, and puts four or six boot files
    /// beside the disk. A missing monitor, a changed file, a wrong image, a
    /// missing key and a wrong key are each refused by name, and there is no
    /// disk then. No key is in a refusal or in the log.
    #[test]
    fn the_build_takes_the_image_of_the_release_and_refuses_the_rest() {
        let later = LaterImage::new();
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let earlier = made_up_ipsw(&bodies, &set, &os_udif(&os_image()), false);
        let table = Files::Table {
            set: &set,
            os_member: OS_MEMBER,
            cryptexes: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        let said = std::cell::RefCell::new(String::new());
        // The image `bytes` as the one of `release`, where the manifest has
        // the entries `known`.
        let build = |release, bytes: &[u8], known: &[Asset], host: &AppleHost| {
            std::fs::write(&ipsw, bytes).unwrap();
            let work = tempfile::tempdir_in(dir.path()).unwrap();
            let files = match release {
                Version::V27_3_1 => Files::BuildManifest,
                _ => table,
            };
            let image = ReleaseImage {
                release,
                path: &ipsw,
                known,
                files,
                host,
            };
            let log = |line: String| said.borrow_mut().push_str(&line);
            let made = prepare_release(&image, b"agent", 3 << 30, work.path(), &log);
            let disk = work.path().join("macos-disk.img");
            assert_eq!(
                disk.exists(),
                made.is_ok(),
                "a disk exactly when it is built"
            );
            let files = made.map(|m| {
                assert!(m.boot.missing().is_empty());
                m.boot.files().len()
            });
            files.map_err(|e| {
                let e = format!("{e:#}");
                said.borrow_mut().push_str(&e);
                e
            })
        };
        let host = LaterImage::host();
        let none = AppleHost::default();
        let good = manifest_ipsw(&later.files());
        let known = [
            made_up_asset(Version::V13_5, &earlier),
            made_up_asset(Version::V27_3_1, &good),
        ];
        assert_eq!(build(Version::V13_5, &earlier, &known, &none), Ok(4));
        assert_eq!(build(Version::V27_3_1, &good, &known, &host), Ok(6));

        // The image of the other release, by its size, and a changed one.
        let err = build(Version::V27_3_1, &earlier, &known, &host).unwrap_err();
        for want in ["image of macOS 13.5", "template is of macOS 27.3.1"] {
            assert!(err.contains(want), "{want}: {err}");
        }
        let err = build(Version::V13_5, &good, &known, &none).unwrap_err();
        assert!(err.contains("image of macOS 27.3.1"), "{err}");
        let err = build(Version::V13_5, b"no image", &known, &none).unwrap_err();
        assert!(err.contains("it has 8 bytes"), "{err}");
        for (release, bytes) in [(Version::V13_5, &earlier), (Version::V27_3_1, &good)] {
            let mut changed = bytes.clone();
            let last = changed.len() - 1;
            // The length of the comment of the zip, which no other check reads.
            changed[last] ^= 1;
            let err = build(release, &changed, &known, &host).unwrap_err();
            assert!(err.contains("its SHA-256 is"), "{err}");
        }

        // A file of the image, in an image whose digest the manifest has.
        let refused = |files: &[(&str, &str, &[u8], &[u8])], host: &AppleHost| {
            let bytes = manifest_ipsw(files);
            let known = [made_up_asset(Version::V27_3_1, &bytes)];
            build(Version::V27_3_1, &bytes, &known, host).unwrap_err()
        };
        for (key, _) in MONITORS {
            let mut files = later.files();
            files.retain(|f| f.0 != key);
            let err = refused(&files, &host);
            assert!(err.contains(&format!("names no {key}")), "{err}");
        }
        let mut files = later.files();
        files[4].2 = b"made-up monitoR";
        let err = refused(&files, &host);
        for want in [MONITORS[0].0, "Firmware/m1", "SHA-384"] {
            assert!(err.contains(want), "{want}: {err}");
        }

        // The keys. They are asked for before the digest of the whole file.
        let entry = "verify restore-image-27.3.1,";
        let swapped = [
            (SYSTEM, LaterImage::SYS_KEY),
            (OS_CRYPTEX, LaterImage::OS_KEY),
        ];
        let swapped = super::super::archive_key::tests::host("27.3.1", &swapped);
        for (host, wants) in [
            (
                &none,
                [
                    "\"system\" and \"os-cryptex\" are encrypted",
                    archive_key::SCRIPT,
                ],
            ),
            (&swapped, ["\"27.3.1\" \"system\" does not open", entry]),
        ] {
            let mut known = known.clone();
            known[1].sha256 = "0".repeat(64);
            let err = build(Version::V27_3_1, &good, &known, host).unwrap_err();
            for want in wants {
                assert!(err.contains(want), "{want}: {err}");
            }
        }
        let said = said.into_inner();
        for key in [LaterImage::OS_KEY, LaterImage::SYS_KEY] {
            let text = vmlab_hv_firmware::apple::udif::testing::base64(&key);
            assert!(!said.contains(text.trim()) && !said.contains(&hex::encode(key)));
        }
    }

    /// An encrypted image without keys for its restore image is refused by
    /// its name (card #3259).
    #[test]
    fn an_encrypted_image_without_keys_is_refused_by_name() {
        use vmlab_hv_firmware::apple::aea::testing::{Plan, seal};
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let os = seal(b"made-up", &[1; aea::KEY], &Plan::default());
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        std::fs::write(&ipsw, made_up_ipsw(&bodies, &set, &os, false)).unwrap();
        let err = prepare_from(
            &ipsw,
            &set,
            OS_MEMBER,
            None,
            b"agent",
            3 << 30,
            dir.path(),
            &|_| {},
        )
        .unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains(OS_MEMBER) && err.contains("is encrypted"),
            "{err}"
        );
    }

    /// Card MC12r: the version selector takes 13.5, the default, 13.7.8
    /// and 27.3.1 (card #3258), and refuses another name with the list;
    /// 13.7.8 alone comes from an install folder, each under
    /// `macos/<version>`, and a restore image is the manifest's entry of
    /// that version.
    #[test]
    fn the_version_selector_defaults_to_13_5_and_takes_the_other_versions() {
        assert_eq!(Version::default(), Version::V13_5);
        assert_eq!(Version::parse("13.5").unwrap(), Version::V13_5);
        assert_eq!(Version::parse(" 13.7.8 ").unwrap(), Version::V13_7_8);
        let err = format!("{:#}", Version::parse("13.6").unwrap_err());
        assert!(
            err.contains("\"13.6\"") && err.contains("13.5 or 13.7.8 or 27.3.1"),
            "{err}"
        );
        assert!(!Version::V13_5.from_install());
        assert!(Version::V13_7_8.from_install());
        assert_eq!(Version::V13_5.folder(), "macos/13.5");
        assert_eq!(Version::V13_7_8.folder(), "macos/13.7.8");
        assert_eq!(Version::parse("27.3.1").unwrap(), Version::V27_3_1);
        for version in Version::ALL {
            let Some(name) = version.restore_image() else {
                assert_eq!(version, Version::V13_7_8);
                continue;
            };
            let asset = apple_assets::entry(name).unwrap();
            assert_eq!(asset.version, version.name());
            assert_eq!(
                asset.repo_path(),
                format!("hv/apple-assets/{}/restore.ipsw", version.folder())
            );
        }
    }

    /// TB14: a template declares exactly a release with a restore image, and
    /// a built one may have the number of the build counter behind it.
    #[test]
    fn the_version_of_a_template_names_a_release() {
        for version in [Version::V13_5, Version::V27_3_1] {
            let name = version.name();
            assert_eq!(Version::declared(name), Some(version));
            let first = super::super::store::next_subbuild(name, &[]).unwrap();
            assert_eq!(Version::declared(&first), None, "{first}");
            for built in [name, first.as_str(), &format!("{name}.12")] {
                assert_eq!(Version::built(built), Some(version), "{built}");
            }
        }
        for other in [
            "",
            "1",
            "13",
            "13.7.8",
            "13.50",
            "13.5.",
            "13.5.x",
            "27.3.1.2.3",
        ] {
            assert_eq!(Version::declared(other), None, "{other}");
            assert_eq!(Version::built(other), None, "{other}");
        }
    }

    /// A made-up restore image whose build manifest selects `files` for the
    /// J274, each by its key, its path, its bytes in the image and the
    /// bytes that its digest is of.
    pub(crate) fn manifest_ipsw(files: &[(&str, &str, &[u8], &[u8])]) -> Vec<u8> {
        let identity = files
            .iter()
            .map(|(key, path, _, named)| (*key, *path, Sha384::digest(named).to_vec()))
            .collect();
        let xml = build_manifest::tests::made_up(&[(DEVICE_CLASS, identity)]);
        let mut entries = vec![Entry {
            name: build_manifest::MEMBER,
            data: xml.as_bytes(),
            deflate: true,
            zip64: false,
        }];
        entries.extend(files.iter().map(|(_, path, body, _)| Entry {
            name: path,
            data: body,
            deflate: false,
            zip64: true,
        }));
        zip(&entries)
    }

    /// Card #3258: the boot set comes out by the image's own build
    /// manifest, with the two monitors where it names them and without
    /// them where it does not; a changed file and an absent one are
    /// refused by key and path.
    #[test]
    fn the_build_manifest_selects_the_boot_set_and_its_monitors() {
        let bodies = bodies();
        let paths = ["k", "Firmware/t", "Firmware/c", "Firmware/s"];
        let mut files: Vec<(&str, &str, &[u8], &[u8])> = BOOT_SET
            .iter()
            .zip(paths)
            .zip(&bodies)
            .map(|((f, path), body)| (f.key, path, body.as_slice(), body.as_slice()))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        let take = |files: &[(&str, &str, &[u8], &[u8])], to: &str| {
            std::fs::write(&ipsw, manifest_ipsw(files)).unwrap();
            extract_manifest_boot_set(&ipsw, DEVICE_CLASS, &dir.path().join(to))
        };
        assert_eq!(take(&files, "four").unwrap().len(), 4);
        assert!(
            BootSet::in_dir(&dir.path().join("four"))
                .missing()
                .is_empty()
        );

        files.push((MONITORS[0].0, "Firmware/m1", b"monitor", b"monitor"));
        files.push((MONITORS[1].0, "Firmware/m2", b"second", b"second"));
        let taken = take(&files, "six").unwrap();
        assert_eq!(taken[4], (MONITORS[0].1, "Firmware/m1".to_string(), 7));
        let six = dir.path().join("six");
        assert_eq!(std::fs::read(six.join(MONITORS[1].1)).unwrap(), b"second");
        assert_eq!(
            std::fs::read(six.join(BOOT_SET[0].file)).unwrap(),
            bodies[0]
        );
        assert!(!six.join(build_manifest::MEMBER).exists());

        let mut changed = files.clone();
        changed[4].2 = b"monitoR";
        let err = format!("{:#}", take(&changed, "changed").unwrap_err());
        assert!(
            err.contains(MONITORS[0].0) && err.contains("Firmware/m1") && err.contains("SHA-384"),
            "{err}"
        );
        files.remove(3);
        let err = format!("{:#}", take(&files, "absent").unwrap_err());
        assert!(err.contains(SEP_KEY), "{err}");
    }

    /// Card #3258 on the user's files: the boot set of each version with a
    /// restore image comes out by the image's build manifest. For 13.5 it
    /// is the table [`BOOT_SET`] that card MC2 measured, with no monitor;
    /// for 27.3.1 it has both. Names and sizes only. Without an image its
    /// version is skipped, naming the path. With `VMLAB_MACOS_BOOT_SETS`
    /// naming a folder, the sets are left there under their versions.
    #[test]
    fn the_users_restore_images_name_their_boot_sets() {
        let out = tempfile::tempdir().unwrap();
        let keep = std::env::var_os("VMLAB_MACOS_BOOT_SETS").map(PathBuf::from);
        for version in Version::ALL {
            let Some(name) = version.restore_image() else {
                continue;
            };
            let image = match apple_assets::require(name) {
                Ok(path) => path,
                Err(skip) => {
                    eprintln!("skipped: {skip}");
                    continue;
                }
            };
            check_image_size(&image, &apple_assets::entry(name).unwrap(), &[]).unwrap();
            let dest = keep.as_deref().unwrap_or(out.path()).join(version.name());
            let taken = extract_manifest_boot_set(&image, DEVICE_CLASS, &dest).unwrap();
            for (file, member, size) in &taken {
                println!("{}: {file} is {member}, {size} bytes", version.name());
            }
            assert!(BootSet::of_release(&dest, version).missing().is_empty());
            if version == Version::V13_5 {
                let table = BOOT_SET.map(|f| (f.file, f.member.to_string(), f.size));
                assert_eq!(taken, table);
            } else {
                assert_eq!(taken.len(), BOOT_SET.len() + MONITORS.len());
            }
        }
    }

    /// The install folder's boot set is [`BOOT_SET`] under the same sealed
    /// names with no fact of a file: sizes and digests come from the
    /// folder's list.
    #[test]
    fn the_install_set_carries_the_sealed_names_and_no_facts() {
        for (i, b) in INSTALL_SET.iter().zip(BOOT_SET) {
            assert_eq!((i.key, i.file), (b.key, b.file));
            assert_eq!((i.size, i.sha256), (0, ""));
        }
        assert_eq!(
            INSTALL_SET[2].member,
            format!("Firmware/{INSTALL_OS_MEMBER}.trustcache")
        );
    }

    /// A made-up install folder: the boot set of [`bodies`] under its
    /// sealed names, the made-up root hash file, the system image `system`,
    /// the OS cryptex `cryptex` and the list of their digests.
    fn made_up_install(dir: &Path, system: &[u8], cryptex: &[u8]) {
        let bodies = bodies();
        let mut files: Vec<(&str, Vec<u8>)> = INSTALL_SET
            .iter()
            .zip(bodies)
            .map(|(f, body)| (f.file, body))
            .collect();
        files.push((INSTALL_ROOT_HASH, root_hash()));
        files.push((INSTALL_SYSTEM, system.to_vec()));
        files.push((INSTALL_CRYPTEX, cryptex.to_vec()));
        std::fs::create_dir_all(dir).unwrap();
        let mut sums = String::new();
        for (name, bytes) in &files {
            std::fs::write(dir.join(name), bytes).unwrap();
            sums.push_str(&format!("{}  {name}\n", hex::encode(Sha256::digest(bytes))));
        }
        std::fs::write(dir.join(INSTALL_SUMS), sums).unwrap();
    }

    /// Card MC12r: a build from an install folder runs through the
    /// composer as one from a restore image does: the system image raw
    /// and in UDIF alike, the disk a GPT whose container the checker
    /// accepts, the system volume the image's, the cryptex's cache on it,
    /// the boot set beside the disk and on the Preboot volume, and the
    /// root hash file there under the folder's name for the image.
    #[test]
    fn a_build_from_an_install_folder_runs_through_the_composer() {
        use vmlab_hv_firmware::apple::apfs::volume::{
            self as rvolume, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_SYSTEM,
        };
        use vmlab_hv_firmware::apple::apfs::write::gpt;
        use vmlab_hv_firmware::apple::apfs::{check, container::Container};

        let bodies = bodies();
        let cache: Vec<u8> = (0..70_000u32).map(|n| (n * 7 + 3) as u8).collect();
        let cryptex = cryptex_image(&cache);
        let raw = os_image();
        for system in [raw.clone(), os_udif(&raw)] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("13.7.8");
            made_up_install(&folder, &system, &cryptex);
            let work = dir.path().join("work");
            std::fs::create_dir_all(&work).unwrap();
            let prepared =
                prepare_install(&folder, b"agent", 3 << 30, true, &work, &|_| {}).unwrap();
            assert_eq!(
                prepared.cache,
                vec![("made-up_cache".to_string(), cache.len() as u64)]
            );
            for (f, body) in prepared.boot.files().into_iter().zip(&bodies) {
                assert_eq!(&std::fs::read(f).unwrap(), body, "{}", f.display());
            }

            let file = File::open(&prepared.disk).unwrap();
            let parts = gpt::partitions(&file, 4096).unwrap();
            assert_eq!(parts.len(), 2);
            let part = Window {
                inner: &file,
                offset: parts[0].offset(4096),
                len: parts[0].len(4096),
            };
            let report = check::check(&part);
            assert!(report.accepted(), "{report}");
            let c = Container::open(&part).unwrap();
            let vols: Vec<_> = rvolume::volumes(&c)
                .unwrap()
                .into_iter()
                .map(Result::unwrap)
                .collect();
            let role = |r: u16| vols.iter().find(|v| v.sb.role == r).unwrap();
            let system = role(APFS_VOL_ROLE_SYSTEM);
            assert_eq!(system.sb.volname, "Made-up HD");
            assert!(system.sb.sealed());
            let id = system
                .lookup(&c, "System/Library/dyld/made-up_cache")
                .unwrap();
            assert!(system.read_file(&c, id).unwrap() == cache);
            let pre = role(APFS_VOL_ROLE_PREBOOT);
            for (f, body) in INSTALL_SET.iter().zip(&bodies) {
                let id = pre
                    .lookup(
                        &c,
                        &format!("{}/restore/{}", prepared.preboot_dir, f.member),
                    )
                    .unwrap();
                assert_eq!(&pre.read_file(&c, id).unwrap(), body, "{}", f.member);
            }
            let id = pre
                .lookup(
                    &c,
                    &format!(
                        "{}/restore/{}",
                        prepared.preboot_dir,
                        disk::root_hash_member(INSTALL_OS_MEMBER)
                    ),
                )
                .unwrap();
            assert_eq!(pre.read_file(&c, id).unwrap(), root_hash());
            let auth = disk::boot_volume(&file).unwrap().auth.unwrap();
            assert_eq!(auth.snapshot, system.snapshots(&c).unwrap()[0].name);
        }
    }

    /// Card MC12r: an install folder without its list, with a file its
    /// list does not name, without a file, or with a file that differs
    /// from its list is refused by the file's name; the images are checked
    /// only when the check is full.
    #[test]
    fn an_install_folder_that_lacks_or_differs_is_refused_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("13.7.8");
        made_up_install(&folder, b"made-up system image", b"made-up cryptex");
        InstallFolder::open(&folder).unwrap().check(true).unwrap();

        // A system image that differs: refused by the full check only.
        std::fs::write(folder.join(INSTALL_SYSTEM), b"another system image").unwrap();
        let f = InstallFolder::open(&folder).unwrap();
        f.check(false).unwrap();
        let err = format!("{:#}", f.check(true).unwrap_err());
        assert!(
            err.contains(INSTALL_SYSTEM) && err.contains(INSTALL_SUMS),
            "{err}"
        );

        // A boot file that differs: refused by either check.
        std::fs::write(folder.join(BOOT_SET[1].file), b"another tree").unwrap();
        let err = format!("{:#}", f.check(false).unwrap_err());
        assert!(err.contains(BOOT_SET[1].file), "{err}");

        // A file that is not there.
        std::fs::remove_file(folder.join(INSTALL_CRYPTEX)).unwrap();
        let err = format!("{:#}", InstallFolder::open(&folder).unwrap_err());
        assert!(
            err.contains("lacks") && err.contains(INSTALL_CRYPTEX),
            "{err}"
        );

        // A list that does not name a file.
        let list = folder.join(INSTALL_SUMS);
        let text = std::fs::read_to_string(&list).unwrap();
        let kept: String = text
            .lines()
            .filter(|l| !l.ends_with(INSTALL_ROOT_HASH))
            .map(|l| format!("{l}\n"))
            .collect();
        std::fs::write(&list, kept).unwrap();
        let err = format!("{:#}", InstallFolder::open(&folder).unwrap_err());
        assert!(
            err.contains("does not list") && err.contains(INSTALL_ROOT_HASH),
            "{err}"
        );

        // No list.
        std::fs::remove_file(&list).unwrap();
        let err = format!("{:#}", InstallFolder::open(&folder).unwrap_err());
        assert!(
            err.contains("no install folder") && err.contains(INSTALL_SUMS),
            "{err}"
        );
    }

    /// The MC14 build of a made-up machine runs through the composer: the
    /// disk it leaves is a GPT whose container the checker of MC12a
    /// accepts, the system volume is the image's, the agent is on the data
    /// volume and the four files of the boot set are on the Preboot volume
    /// byte for byte; the four files are also beside the disk, and the seal
    /// step keeps them (F4). Stored and deflated `OS` members alike, raw
    /// and in UDIF (card MC12-u).
    #[test]
    fn the_build_of_a_made_up_machine_runs_through_the_composer() {
        use vmlab_hv_firmware::apple::apfs::volume::{
            self as rvolume, APFS_VOL_ROLE_DATA, APFS_VOL_ROLE_PREBOOT, APFS_VOL_ROLE_SYSTEM,
            APFS_VOL_ROLE_VM,
        };
        use vmlab_hv_firmware::apple::apfs::write::gpt;
        use vmlab_hv_firmware::apple::apfs::{Window, check, container::Container};

        let bodies = bodies();
        let set = made_up_set(&bodies);
        let raw = os_image();
        let udif = os_udif(&raw);
        let agent = b"made-up agent for aarch64-apple-darwin".repeat(300);
        for (os, deflate) in [(&raw, false), (&raw, true), (&udif, false)] {
            let dir = tempfile::tempdir().unwrap();
            let ipsw = dir.path().join("restore.ipsw");
            std::fs::write(&ipsw, made_up_ipsw(&bodies, &set, os, deflate)).unwrap();
            let work = dir.path().join("work");
            std::fs::create_dir_all(&work).unwrap();
            let size = (3 << 30) + (2 << 20);
            let prepared =
                prepare_from(&ipsw, &set, OS_MEMBER, None, &agent, size, &work, &|_| {}).unwrap();

            // F4: the boot set is beside the disk, and the seal keeps it.
            let staging = work.join("staging");
            std::fs::create_dir_all(&staging).unwrap();
            prepared.boot.seal_into(&staging).unwrap();
            for (f, body) in BootSet::in_dir(&staging).files().into_iter().zip(&bodies) {
                assert_eq!(&std::fs::read(f).unwrap(), body, "{}", f.display());
            }

            let file = File::open(&prepared.disk).unwrap();
            assert_eq!(file.metadata().unwrap().len(), size);
            let parts = gpt::partitions(&file, 4096).unwrap();
            assert_eq!(parts.len(), 2);
            let part = Window {
                inner: &file,
                offset: parts[0].offset(4096),
                len: parts[0].len(4096),
            };
            let report = check::check(&part);
            assert!(report.accepted(), "{report}");
            let c = Container::open(&part).unwrap();
            let vols: Vec<_> = rvolume::volumes(&c)
                .unwrap()
                .into_iter()
                .map(Result::unwrap)
                .collect();
            let role = |r: u16| vols.iter().find(|v| v.sb.role == r).unwrap();
            assert_eq!(role(APFS_VOL_ROLE_SYSTEM).sb.volname, "Made-up HD");
            let data = role(APFS_VOL_ROLE_DATA);
            let id = data
                .lookup(&c, content::AGENT_PATH.trim_start_matches('/'))
                .unwrap();
            assert_eq!(data.read_file(&c, id).unwrap(), agent);
            let pre = role(APFS_VOL_ROLE_PREBOOT);
            for (f, body) in set.iter().zip(&bodies) {
                let id = pre
                    .lookup(
                        &c,
                        &format!("{}/restore/{}", prepared.preboot_dir, f.member),
                    )
                    .unwrap();
                assert_eq!(&pre.read_file(&c, id).unwrap(), body, "{}", f.member);
            }
            assert!(vols.iter().any(|v| v.sb.role == APFS_VOL_ROLE_VM));

            // Card MC12g (stop S17): the SEP firmware of the boot set is
            // on the iSCPreboot volume, in the form the boot stage puts
            // into the SEPFW region. The made-up one is no Image4
            // payload, so that form is the file as it is.
            let isc = Window {
                inner: &file,
                offset: parts[1].offset(4096),
                len: parts[1].len(4096),
            };
            let ic = Container::open(&isc).unwrap();
            let ivols: Vec<_> = rvolume::volumes(&ic)
                .unwrap()
                .into_iter()
                .map(Result::unwrap)
                .collect();
            let ipre = ivols
                .iter()
                .find(|v| v.sb.volname == disk::ISC_PREBOOT_NAME)
                .unwrap();
            let id = ipre.lookup(&ic, disk::SEP_FIRMWARE_PATH).unwrap();
            assert_eq!(
                ipre.read_file(&ic, id).unwrap(),
                vmlab_hv_firmware::apple::boot_set::sep_firmware(&bodies[3]).unwrap()
            );

            // Card MC12d (stop S9): the system volume is sealed and has a
            // snapshot, the root hash file is on the Preboot volume
            // unchanged, and the disk gives a boot stage the made-up
            // file's header with the root hash of the volume behind it.
            let system = role(APFS_VOL_ROLE_SYSTEM);
            assert!(system.sb.sealed());
            let id = pre
                .lookup(
                    &c,
                    &format!(
                        "{}/restore/{}",
                        prepared.preboot_dir,
                        disk::root_hash_member(OS_MEMBER)
                    ),
                )
                .unwrap();
            assert_eq!(pre.read_file(&c, id).unwrap(), root_hash());
            let auth = disk::boot_volume(&file).unwrap().auth.unwrap();
            assert_eq!(auth.snapshot, system.snapshots(&c).unwrap()[0].name);
            let hash = system.integrity(&c).unwrap().root_hash.unwrap();
            assert_eq!(auth.blob[disk::BLOB_HEADER..][..hash.len()], hash);
            assert!(!work.join("root-hash.im4p").exists());
        }
    }

    /// An `OS` member in UDIF with a chunk kind the reader does not read
    /// (LZMA) is refused by the kind's name and the member's, after the
    /// boot set is taken out. An image with no `OS` member is refused by the
    /// member's name.
    #[test]
    fn an_os_member_the_composer_cannot_read_is_refused_by_name() {
        use vmlab_hv_firmware::apple::udif::{END, LZMA, testing};
        let bodies = bodies();
        let set = made_up_set(&bodies);
        let table = testing::mish(0, 8, &[(LZMA, 0, 8, 0, 16), (END, 8, 0, 0, 0)]);
        let udif = testing::assemble(
            &[0; 16],
            testing::plist(&[("Apple_APFS".into(), table)]).as_bytes(),
            8,
        );
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        std::fs::write(&ipsw, made_up_ipsw(&bodies, &set, &udif, false)).unwrap();
        let err = prepare_from(
            &ipsw,
            &set,
            OS_MEMBER,
            None,
            b"agent",
            3 << 30,
            dir.path(),
            &|_| {},
        )
        .unwrap_err();
        let err = format!("{err:#}");
        assert!(
            err.contains("UDIF") && err.contains("LZMA") && err.contains(OS_MEMBER),
            "{err}"
        );
        assert!(
            BootSet::in_dir(&dir.path().join("boot-set"))
                .missing()
                .is_empty()
        );

        let err = prepare_from(
            &ipsw,
            &set,
            "no-such.dmg",
            None,
            b"agent",
            3 << 30,
            dir.path(),
            &|_| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("no-such.dmg"), "{err:#}");
    }

    /// The Preboot volume's list is the four files of the boot set and the
    /// root hash file of the image that holds the system volume, each at
    /// its path in the restore image under `restore/` (FB9).
    #[test]
    fn the_boot_objects_are_the_boot_set_and_the_root_hash_file() {
        let objects = boot_objects(&BOOT_SET, OS_MEMBER);
        assert_eq!(objects.len(), 5);
        for (o, f) in objects.iter().zip(BOOT_SET) {
            assert_eq!(o.source, f.member);
            assert_eq!(o.path, format!("restore/{}", f.member));
        }
        assert_eq!(objects[4].source, format!("Firmware/{OS_MEMBER}.root_hash"));
        assert_eq!(objects[4].path, format!("restore/{}", objects[4].source));
    }

    /// F4 of the review of MC14: the seal step copies the four files of
    /// the boot set into the staging directory under their sealed names,
    /// byte for byte, and refuses a set that lacks one, by its name.
    #[test]
    fn the_seal_step_keeps_the_four_boot_files() {
        let work = tempfile::tempdir().unwrap();
        let set = BootSet::in_dir(&work.path().join("boot-set"));
        std::fs::create_dir_all(work.path().join("boot-set")).unwrap();
        for (i, f) in set.files().into_iter().enumerate() {
            std::fs::write(f, format!("made-up boot file {i}")).unwrap();
        }
        let staging = work.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        set.seal_into(&staging).unwrap();
        let sealed = BootSet::in_dir(&staging);
        assert!(sealed.missing().is_empty(), "{:?}", sealed.missing());
        for (i, f) in sealed.files().into_iter().enumerate() {
            assert_eq!(
                std::fs::read_to_string(f).unwrap(),
                format!("made-up boot file {i}")
            );
        }

        // Card #3678: a set without the key bags' state seals none, and a
        // clone of it gets none, also in place of an old one. With one, the
        // clone has it for its owner only.
        use std::os::unix::fs::PermissionsExt as _;
        assert!(!sealed.sep_state().exists());
        let clone = work.path().join("clone");
        std::fs::write(&clone, "old").unwrap();
        let session = work.path().join("sep-session");
        std::fs::write(&session, "old").unwrap();
        sealed.copy_sep_files(&clone).unwrap();
        assert!(!clone.exists() && !session.exists());
        std::fs::write(set.sep_state(), "made-up state").unwrap();
        // Card #3694: the fields of the user's file go the same way.
        let user = work.path().join("user.txt");
        std::fs::write(&user, "# made up\nshut  locked").unwrap();
        keep_sep_session(&user, &set.sep_session()).unwrap();
        set.seal_into(&staging).unwrap();
        sealed.copy_sep_files(&clone).unwrap();
        assert_eq!(std::fs::read_to_string(&clone).unwrap(), "made-up state");
        assert_eq!(std::fs::read_to_string(&session).unwrap(), "shut locked\n");
        for file in [&clone, &session, &sealed.sep_state(), &sealed.sep_session()] {
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        std::fs::remove_file(&set.trust_cache).unwrap();
        let err = set.seal_into(&work.path().join("again")).unwrap_err();
        assert!(err.to_string().contains("macos-static.trustcache"), "{err}");
    }

    /// The table of the boot set is the four files the boot stage reads,
    /// each with a measured size and a SHA-256, sealed under names of their
    /// own.
    #[test]
    fn the_boot_set_table_names_four_files_with_their_facts() {
        let keys: Vec<_> = BOOT_SET.iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            ["KernelCache", "DeviceTree", "StaticTrustCache", "SEP"]
        );
        for f in BOOT_SET {
            assert!(f.size > 0 && f.sha256.len() == 64, "{f:?}");
            assert!(f.file.starts_with("macos-"), "{f:?}");
        }
    }

    /// F3: with the user's restore image at the manifest path (or in
    /// `VMLAB_APPLE_ASSETS`), the build's first two steps hold on the real
    /// file: it has the manifest's size, and the boot set of the J274 comes
    /// out of it with the sizes and digests MC2 measured. Without the file
    /// the test skips, naming the path. The full SHA-256 of the image is
    /// left to the build: it reads 13 GB.
    #[test]
    fn the_users_restore_image_yields_the_boot_set() {
        let image = match apple_assets::require(apple_assets::RESTORE_IMAGE) {
            Ok(path) => path,
            Err(skip) => {
                eprintln!("skipped: {skip}");
                return;
            }
        };
        let asset = apple_assets::entry(apple_assets::RESTORE_IMAGE).unwrap();
        check_image_size(&image, &asset, &[]).unwrap();
        let out = tempfile::tempdir().unwrap();
        extract_boot_set(&image, &BOOT_SET, out.path()).unwrap();
        assert!(BootSet::in_dir(out.path()).missing().is_empty());
    }

    /// MC12-u on the user's file (F5 of the design): with the restore image
    /// at the manifest path and `VMLAB_MACOS_COMPOSE_WORK` naming an ignored
    /// work folder, the build's steps up to the seal run on the real image,
    /// its `OS` member read through the UDIF reader, to the composed disk,
    /// and the checker of MC12a judges the disk's container. It prints
    /// names, counts, sizes and the checker's result only (V6, MD10).
    /// Without either the test skips, naming what it lacks: it writes a
    /// disk of [`DEFAULT_DISK`]. The agent is the one the build takes ([`agent_in`]):
    /// with the image and the work folder there and no agent the test
    /// fails with the build's refusal, and never composes with bytes of
    /// its own (card MC14a). On the build host the agent of the gate is
    /// under `VMLAB_GUEST_ASSET_DIR=$VMLAB_TARGET_ROOT/ci-agent-dist`
    /// (`just ci::guest-macos-cross-build`). The agent read back from the
    /// composed disk is left in the work folder as `agent-on-disk`, for
    /// `scripts/macho_signature.py`.
    #[test]
    fn the_users_restore_image_composes_a_disk_the_checker_accepts() {
        use vmlab_hv_firmware::apple::udif::Udif;

        let Some(work) = std::env::var_os("VMLAB_MACOS_COMPOSE_WORK") else {
            eprintln!("skipped: VMLAB_MACOS_COMPOSE_WORK names no work folder");
            return;
        };
        // Card MC12r: `VMLAB_MACOS_VERSION=13.7.8` composes the install
        // folder of that version instead.
        let version = Version::from_env().unwrap();
        if version.from_install() {
            the_users_install_folder_composes(PathBuf::from(work));
            return;
        }
        if version == Version::V27_3_1 {
            the_users_encrypted_images_compose(&PathBuf::from(work));
            return;
        }
        let image = match apple_assets::require(apple_assets::RESTORE_IMAGE) {
            Ok(path) => path,
            Err(skip) => {
                eprintln!("skipped: {skip}");
                return;
            }
        };
        let asset = apple_assets::entry(apple_assets::RESTORE_IMAGE).unwrap();
        check_image_size(&image, &asset, &[]).unwrap();
        let work = PathBuf::from(work);
        std::fs::create_dir_all(&work).unwrap();

        // The OS member's UDIF image: its tables and chunk kinds.
        let mut file = File::open(&image).unwrap();
        let size = file.metadata().unwrap().len();
        let dir = apple_assets::zip_directory(&mut file, size)
            .unwrap()
            .unwrap();
        let m = members(&dir)
            .unwrap()
            .into_iter()
            .find(|m| m.name == OS_MEMBER)
            .unwrap();
        let at = data_offset(&mut file, &m).unwrap();
        let window = Window {
            inner: &file,
            offset: at,
            len: m.size,
        };
        let udif = Udif::open(&window).unwrap();
        println!(
            "OS member {} bytes, disk of {} sectors",
            m.size, udif.trailer.sectors
        );
        for t in &udif.tables {
            println!(
                "  table {:?}: {} sectors, {} chunks",
                t.name, t.sectors, t.chunks
            );
        }
        println!("  chunks by kind: {:?}", udif.kinds());

        // The agent the build takes, or the build's refusal: no made-up
        // bytes on the user's image (card MC14a).
        let agent = agent_in(&crate::agent_asset::candidate_dirs(), "aarch64")
            .unwrap_or_else(|e| panic!("{e:#}"));
        println!(
            "agent of MC13: {} bytes, stamp {}, from {}",
            agent.bytes.len(),
            agent.version,
            agent.path.display()
        );
        let agent = agent.bytes;
        let started = std::time::Instant::now();
        let prepared = prepare_release(
            &ReleaseImage {
                release: version,
                path: &image,
                known: &apple_assets::manifest().unwrap(),
                files: Files::of(version),
                host: &AppleHost::default(),
            },
            &agent,
            DEFAULT_DISK,
            &work,
            &|line| print!("{line}"),
        )
        .unwrap_or_else(|e| panic!("{e:#}"));
        println!("composed in {} s", started.elapsed().as_secs());
        for (name, size) in &prepared.cache {
            println!("  cache file {name}: {size} bytes");
        }
        composed_disk_report(&prepared, &agent, &work);
    }

    /// The composed disk of a test on the user's files, judged and said by
    /// names, counts, sizes and the checker's result only (V6, MD10): its
    /// two containers, the volumes, the volume group, the data template,
    /// the agent with its launch description, and the SEP firmware on the
    /// iSCPreboot volume.
    fn composed_disk_report(prepared: &Prepared, agent: &[u8], work: &Path) {
        use vmlab_hv_firmware::apple::apfs::volume as rvolume;
        use vmlab_hv_firmware::apple::apfs::write::gpt;
        use vmlab_hv_firmware::apple::apfs::{check, container::Container};
        let disk = File::open(&prepared.disk).unwrap();
        println!("composed disk: {} bytes", disk.metadata().unwrap().len());
        let parts = gpt::partitions(&disk, 4096).unwrap();
        assert_eq!(parts.len(), 2);
        let part = Window {
            inner: &disk,
            offset: parts[0].offset(4096),
            len: parts[0].len(4096),
        };
        let started = std::time::Instant::now();
        let report = check::check(&part);
        println!(
            "checker: accepted {}, {} violations {:?}, {} notes, in {} s",
            report.accepted(),
            report.violations.len(),
            report.names(),
            report.notes.len(),
            started.elapsed().as_secs()
        );
        for v in report.violations.iter().take(8) {
            println!("  violation: {} {}", v.rule, v.detail);
        }
        let c = Container::open(&part).unwrap();
        let vols: Vec<_> = rvolume::volumes(&c)
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .collect();
        for v in &vols {
            println!("  volume {:?}: role {:#x}", v.sb.volname, v.sb.role);
        }
        assert!(report.accepted(), "{:?}", report.names());

        // The agent on the disk is the built Mach-O, byte for byte, and it
        // is left beside the disk for `scripts/macho_signature.py`.
        let data = vols
            .iter()
            .find(|v| v.sb.role == rvolume::APFS_VOL_ROLE_DATA)
            .unwrap();
        // Card MC12i (stop S22): the system and the data volume are one
        // volume group. Flags and equality only.
        let system = vols
            .iter()
            .find(|v| v.sb.role == rvolume::APFS_VOL_ROLE_SYSTEM)
            .unwrap();
        assert_ne!(system.sb.volume_group_id, [0; 16]);
        // Card MC12m: the compressed files of the composed system volume,
        // by decmpfs kind. Kinds and counts only.
        for (kind, (files, in_stream, bytes)) in
            vmlab_hv_firmware::apple::apfs::write::reseal::compressed_kinds(&c, system).unwrap()
        {
            println!(
                "compressed kind {kind}: {files} files, {in_stream} with a resource fork stream of {bytes} bytes in all"
            );
        }
        assert_eq!(system.sb.volume_group_id, data.sb.volume_group_id);
        println!(
            "volume group: the system and the data volume name one group; features {:#x} and {:#x}",
            system.sb.features, data.sb.features
        );
        // Card MC12j (stops S23 and S25): the container says that it uses
        // software cryptography, and the data volume holds the system
        // volume's data template, with the directory the guest's boot task
        // of the time zone asks for. Flags and counts only.
        assert_eq!(
            c.sb.flags,
            vmlab_hv_firmware::apple::apfs::container::NX_CRYPTO_SW
        );
        let template = system.lookup(&c, content::TEMPLATE_PATH).unwrap();
        let in_template = system.entries(&c, template).unwrap().len();
        let in_data = data.entries(&c, data.root_dir(&c)).unwrap().len();
        println!(
            "data template: {in_template} entries at its root, the data volume has {in_data} at its own"
        );
        assert!(in_data >= in_template);
        assert!(data.lookup(&c, "private/var/db/timezone").is_ok());
        let at = |path: &str| data.lookup(&c, path.trim_start_matches('/')).unwrap();
        let on_disk = data.read_file(&c, at(content::AGENT_PATH)).unwrap();
        assert!(on_disk == agent, "the agent on the disk differs");
        check_agent(&on_disk).unwrap();
        let inode = data.inode(&c, at(content::AGENT_PATH)).unwrap();
        println!(
            "agent on the disk: {} bytes, mode {:o}, owner {}:{}",
            on_disk.len(),
            inode.mode,
            inode.owner,
            inode.group
        );
        std::fs::write(work.join("agent-on-disk"), &on_disk).unwrap();
        let launch = data.inode(&c, at(content::LAUNCH_PATH)).unwrap();
        println!(
            "launch description: {} bytes, mode {:o}, owner {}:{}",
            data.read_file(&c, at(content::LAUNCH_PATH)).unwrap().len(),
            launch.mode,
            launch.owner,
            launch.group
        );
        let log = data.inode(&c, at(content::LOG_DIR)).unwrap();
        println!("log directory: mode {:o}", log.mode);

        // Card MC12g (stop S17): the SEP firmware on the iSCPreboot
        // volume is the member of the boot set as a whole Image4, the
        // form the boot stage puts into the SEPFW region. Sizes only.
        let isc = Window {
            inner: &disk,
            offset: parts[1].offset(4096),
            len: parts[1].len(4096),
        };
        let ic = Container::open(&isc).unwrap();
        let ivols: Vec<_> = rvolume::volumes(&ic)
            .unwrap()
            .into_iter()
            .map(Result::unwrap)
            .collect();
        let ipre = ivols
            .iter()
            .find(|v| v.sb.volname == disk::ISC_PREBOOT_NAME)
            .unwrap();
        let id = ipre.lookup(&ic, disk::SEP_FIRMWARE_PATH).unwrap();
        let on_disk = ipre.read_file(&ic, id).unwrap();
        let member = std::fs::read(&prepared.boot.sep_firmware).unwrap();
        let held = vmlab_hv_firmware::apple::boot_set::sep_firmware(&member).unwrap();
        assert!(on_disk == held, "the SEP firmware on the disk differs");
        assert!(on_disk.len() > member.len() && on_disk.ends_with(&member));
        let inode = ipre.inode(&ic, id).unwrap();
        println!(
            "SEP firmware on iSCPreboot: {} bytes at {} (the member has {}), mode {:o}, owner {}:{}",
            on_disk.len(),
            disk::SEP_FIRMWARE_PATH,
            member.len(),
            inode.mode,
            inode.owner,
            inode.group
        );
    }

    /// Card #3259 on the user's files: with `VMLAB_MACOS_VERSION=27.3.1` the
    /// test above composes the restore image of that version, whose system
    /// image and OS cryptex are encrypted. Their keys come from the host
    /// configuration of the user (`XDG_CONFIG_HOME`), as in a build. It
    /// prints names, counts and sizes only.
    fn the_users_encrypted_images_compose(work: &Path) {
        let name = Version::V27_3_1.restore_image().unwrap();
        let image = match apple_assets::require(name) {
            Ok(path) => path,
            Err(skip) => {
                eprintln!("skipped: {skip}");
                return;
            }
        };
        std::fs::create_dir_all(work).unwrap();
        let agent = agent_in(&crate::agent_asset::candidate_dirs(), "aarch64")
            .unwrap_or_else(|e| panic!("{e:#}"));
        println!("agent of MC13: stamp {}", agent.version);
        let host = HostConfig::load_default().unwrap();
        let size = std::env::var("VMLAB_MACOS_DISK")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_DISK);
        let started = std::time::Instant::now();
        let prepared = prepare_release(
            &ReleaseImage {
                release: Version::V27_3_1,
                path: &image,
                known: &apple_assets::manifest().unwrap(),
                files: Files::of(Version::V27_3_1),
                host: &host.apple,
            },
            &agent.bytes,
            size,
            work,
            &|line| print!("{line}"),
        )
        .unwrap_or_else(|e| panic!("{e:#}"));
        println!("composed in {} s", started.elapsed().as_secs());
        composed_disk_report(&prepared, &agent.bytes, work);
    }

    /// Card MC12r on the user's files: with `VMLAB_MACOS_VERSION=13.7.8`
    /// the test above composes the install folder `macos/13.7.8` (under
    /// `VMLAB_APPLE_ASSETS`, else the checkout's `hv/apple-assets/`),
    /// checked fully against its list, and judges the disk as it judges
    /// one of 13.5. Without the folder it skips, naming it.
    fn the_users_install_folder_composes(work: PathBuf) {
        let folder = match apple_assets::require_dir(&Version::V13_7_8.folder()) {
            Ok(path) => path,
            Err(skip) => {
                eprintln!("skipped: {skip}");
                return;
            }
        };
        std::fs::create_dir_all(&work).unwrap();
        let agent = agent_in(&crate::agent_asset::candidate_dirs(), "aarch64")
            .unwrap_or_else(|e| panic!("{e:#}"));
        println!(
            "agent of MC13: {} bytes, stamp {}, from {}",
            agent.bytes.len(),
            agent.version,
            agent.path.display()
        );
        let agent = agent.bytes;
        let size = std::env::var("VMLAB_MACOS_DISK")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_DISK);
        let started = std::time::Instant::now();
        let prepared =
            prepare_install(&folder, &agent, size, true, &work, &|line| print!("{line}")).unwrap();
        println!("composed in {} s", started.elapsed().as_secs());
        for (name, size) in &prepared.cache {
            println!("  cache file {name}: {size} bytes");
        }
        composed_disk_report(&prepared, &agent, &work);
    }

    /// A made-up Mach-O of `cpu` and `kind`: the header and, when `signed`,
    /// one command of the code signature. No Apple byte: the numbers are
    /// the published format's ([`MH_MAGIC_64`] and the others).
    fn made_up_macho(cpu: u32, kind: u32, signed: bool) -> Vec<u8> {
        let mut b = Vec::new();
        let cmds: &[(u32, u32)] = if signed {
            &[(0x19, 24), (LC_CODE_SIGNATURE, 16)]
        } else {
            &[(0x19, 24)]
        };
        let size: u32 = cmds.iter().map(|c| c.1).sum();
        for w in [MH_MAGIC_64, cpu, 0, kind, cmds.len() as u32, size, 0, 0] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        for (cmd, len) in cmds {
            b.extend_from_slice(&cmd.to_le_bytes());
            b.extend_from_slice(&len.to_le_bytes());
            b.resize(b.len() + *len as usize - 8, 0);
        }
        b.extend_from_slice(b"the made-up body of a made-up agent");
        b
    }

    /// A dist folder of the layout `guest/build-agent.sh` writes, holding
    /// `binary` and, when given, a stamp.
    fn agent_dist(base: &Path, binary: &[u8], stamp: Option<&str>) {
        let dir = base.join("agent").join("macos-aarch64");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("vmlab-agent"), binary).unwrap();
        if let Some(stamp) = stamp {
            std::fs::write(dir.join("VERSION"), format!("{stamp}\n")).unwrap();
        }
    }

    /// MC14a: the build takes the agent `guest/build-agent.sh` made, with
    /// its stamp, from the first base directory that holds one.
    #[test]
    fn the_build_takes_the_built_agent_with_its_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let (hi, lo) = (tmp.path().join("hi"), tmp.path().join("lo"));
        let built = made_up_macho(CPU_TYPE_ARM64, MH_EXECUTE, true);
        agent_dist(&lo, &built, Some("agent=made-up"));
        let agent = agent_in(&[hi.clone(), lo.clone()], "aarch64").unwrap();
        assert_eq!(agent.bytes, built);
        assert_eq!(agent.version, "agent=made-up");
        assert_eq!(agent.path, lo.join("agent/macos-aarch64/vmlab-agent"));
    }

    /// MC14a: with no agent the build refuses, naming the command that
    /// makes one and where it looked. It has no bytes of its own to put in
    /// the agent's place.
    #[test]
    fn a_build_without_the_agent_refuses_and_names_the_build_command() {
        let tmp = tempfile::tempdir().unwrap();
        // The Intel agent beside it is not taken for the M1 machine.
        let intel = tmp.path().join("agent").join("macos-x86_64");
        std::fs::create_dir_all(&intel).unwrap();
        std::fs::write(intel.join("vmlab-agent"), b"intel").unwrap();
        std::fs::write(intel.join("VERSION"), "agent=i\n").unwrap();
        let e = agent_in(&[tmp.path().to_path_buf()], "aarch64").unwrap_err();
        let msg = format!("{e:#}");
        assert!(msg.contains("build-agent.sh macos-aarch64"), "{msg}");
        assert!(
            msg.contains(&tmp.path().join("agent/macos-aarch64").display().to_string()),
            "{msg}"
        );
        assert!(
            msg.contains("a macOS template needs the vmlab agent"),
            "{msg}"
        );

        // A binary without its stamp is refused too, by the stamp's name.
        agent_dist(
            tmp.path(),
            &made_up_macho(CPU_TYPE_ARM64, MH_EXECUTE, true),
            None,
        );
        let msg = format!(
            "{:#}",
            agent_in(&[tmp.path().to_path_buf()], "aarch64").unwrap_err()
        );
        assert!(msg.contains("VERSION"), "{msg}");
        assert!(msg.contains("build-agent.sh macos-aarch64"), "{msg}");
    }

    /// MC14a: a file in the agent's place that the machine cannot run is
    /// refused by what is wrong with it: bytes that are no Mach-O (what the
    /// compose of MC12c put on the disk), another CPU, no executable, no
    /// signature, a table of commands past the end.
    #[test]
    fn a_file_that_is_not_the_agent_is_refused() {
        const X86_64: u32 = 0x0100_0007;
        let cut = {
            let mut b = made_up_macho(CPU_TYPE_ARM64, MH_EXECUTE, true);
            b.truncate(MACH_HEADER_64 + 30);
            b
        };
        let cases: [(Vec<u8>, &str); 6] = [
            (
                b"made-up agent for aarch64-apple-darwin".repeat(300),
                "not a thin 64-bit Mach-O",
            ),
            (b"short".to_vec(), "too short"),
            (made_up_macho(X86_64, MH_EXECUTE, true), "not arm64"),
            (made_up_macho(CPU_TYPE_ARM64, 6, true), "not an executable"),
            (
                made_up_macho(CPU_TYPE_ARM64, MH_EXECUTE, false),
                "no code signature",
            ),
            (cut, "load command"),
        ];
        for (bytes, why) in cases {
            let e = check_agent(&bytes).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
            let tmp = tempfile::tempdir().unwrap();
            agent_dist(tmp.path(), &bytes, Some("agent=made-up"));
            let msg = format!(
                "{:#}",
                agent_in(&[tmp.path().to_path_buf()], "aarch64").unwrap_err()
            );
            assert!(msg.contains(why), "{msg}");
            assert!(msg.contains("build-agent.sh macos-aarch64"), "{msg}");
        }
        check_agent(&made_up_macho(CPU_TYPE_ARM64, MH_EXECUTE, true)).unwrap();
    }
}
