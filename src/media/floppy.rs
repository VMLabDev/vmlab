//! Floppy image building from folders (PRD §6.3).
//!
//! Creates a blank 1.44 MB image, FAT12-formats it with `mformat`, and
//! copies the folder contents in with `mcopy -s`. mcopy handles VFAT long
//! names itself; failures surface mtools stderr verbatim.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

/// Raw size of a 1.44 MB floppy image: 2880 sectors of 512 bytes.
const FLOPPY_IMAGE_BYTES: u64 = 2880 * SECTOR;
/// FAT12 sector / cluster size on a 1.44 MB floppy.
const SECTOR: u64 = 512;
/// Usable data area: 2880 sectors minus 1 boot sector, two 9-sector FATs,
/// and the 14-sector root directory.
const FLOPPY_DATA_BYTES: u64 = (2880 - 1 - 2 * 9 - 14) * SECTOR;
/// Maximum FAT volume label length.
const FLOPPY_LABEL_MAX: usize = 11;

/// Builds a 1.44 MB FAT12 floppy image at `out` from the contents of
/// `src_folder`.
pub fn build_floppy(src_folder: &Path, out: &Path, label: Option<&str>) -> Result<()> {
    ensure!(
        src_folder.is_dir(),
        "floppy source {} is not a directory",
        src_folder.display()
    );
    let label = label.map(validate_floppy_label).transpose()?;
    check_capacity(src_folder, label.is_some())?;

    // Blank image first; mformat formats in place.
    fs::write(out, vec![0u8; FLOPPY_IMAGE_BYTES as usize])
        .with_context(|| format!("creating blank floppy image {}", out.display()))?;

    let mut mformat = Command::new("mformat");
    mformat.arg("-i").arg(out).args(["-f", "1440"]);
    if let Some(label) = &label {
        mformat.arg("-v").arg(label);
    }
    mformat.arg("::");
    run_mtool(mformat, "mformat")?;

    let mut entries: Vec<_> = fs::read_dir(src_folder)
        .with_context(|| format!("reading floppy source {}", src_folder.display()))?
        .map(|item| item.map(|item| item.path()))
        .collect::<Result<_, _>>()
        .with_context(|| format!("reading floppy source {}", src_folder.display()))?;
    entries.sort();
    if entries.is_empty() {
        return Ok(());
    }

    let mut mcopy = Command::new("mcopy");
    mcopy.arg("-i").arg(out).arg("-s");
    mcopy.args(&entries);
    mcopy.arg("::/");
    run_mtool(mcopy, "mcopy")?;
    Ok(())
}

/// Runs an mtools command, surfacing stderr on failure.
fn run_mtool(mut cmd: Command, name: &str) -> Result<()> {
    let output = cmd
        .output()
        .with_context(|| format!("running {name} (are mtools installed?)"))?;
    if !output.status.success() {
        bail!(
            "{name} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// FAT can mark the stem and extension lowercase independently. Mixed
/// case within either part needs a VFAT name in addition to the alias.
fn directory_slots(name: &str) -> u64 {
    let short_part = |part: &str| {
        part.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"$%'-_@~`!(){}^#&".contains(&b))
            && !(part.bytes().any(|b| b.is_ascii_lowercase())
                && part.bytes().any(|b| b.is_ascii_uppercase()))
    };
    let (stem, ext) = name.split_once('.').unwrap_or((name, ""));
    if (1..=8).contains(&stem.len()) && ext.len() <= 3 && short_part(stem) && short_part(ext) {
        1
    } else {
        1 + (name.encode_utf16().count() as u64).div_ceil(13)
    }
}

/// The root has 14 dedicated sectors. Subdirectories use data clusters
/// for their 32-byte records, including "." and "..".
fn check_capacity(src_folder: &Path, labelled: bool) -> Result<()> {
    let entries = super::hash::source_entries(src_folder)?;
    let root = Path::new("");
    let mut slots = HashMap::from([(root, u64::from(labelled))]);
    let mut names = HashSet::new();
    let mut clusters = 0u128;
    for entry in &entries {
        let path = &entry.rel;
        let parent = path.parent().unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        ensure!(
            names.insert((parent, name.to_uppercase())),
            "case-insensitive FAT12 name collision at {}",
            path.display()
        );
        *slots.entry(parent).or_default() += directory_slots(&name);
        if let Some(len) = entry.file_len {
            clusters += u128::from(len.div_ceil(SECTOR));
        } else {
            *slots.entry(path.as_path()).or_default() += 2;
        }
    }
    let root_slots = slots.remove(root).unwrap();
    ensure!(
        root_slots <= 224,
        "FAT12 root directory of {} needs {root_slots} entries, maximum is 224",
        src_folder.display()
    );
    for count in slots.values() {
        clusters += u128::from(count.div_ceil(SECTOR / 32));
    }
    let used = clusters * u128::from(SECTOR);
    ensure!(
        used <= u128::from(FLOPPY_DATA_BYTES),
        "contents of {} need {used} bytes after FAT12 cluster rounding, but a 1.44MB floppy \
         holds {FLOPPY_DATA_BYTES} bytes: {} bytes over capacity",
        src_folder.display(),
        used - u128::from(FLOPPY_DATA_BYTES)
    );
    Ok(())
}

/// Validates a FAT volume label: at most 11 characters, uppercased, from a
/// conservative character set. Returns the uppercased label.
pub(super) fn validate_floppy_label(label: &str) -> Result<String> {
    ensure!(!label.is_empty(), "floppy label must not be empty");
    ensure!(
        label.len() <= FLOPPY_LABEL_MAX,
        "floppy label {label:?} is {} characters; the maximum is {FLOPPY_LABEL_MAX}",
        label.len()
    );
    let upper = label.to_ascii_uppercase();
    ensure!(
        upper.bytes().all(|b| b.is_ascii_uppercase()
            || b.is_ascii_digit()
            || matches!(b, b' ' | b'_' | b'-')),
        "floppy label {label:?} contains invalid characters: use A-Z, 0-9, space, '_', '-'"
    );
    Ok(upper)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    /// Recursive listing of a floppy image via `mdir -i <img> -/ ::`.
    fn floppy_listing(img: &Path) -> String {
        let output = Command::new("mdir")
            .arg("-i")
            .arg(img)
            .args(["-/", "::"])
            .output()
            .expect("mdir should be runnable");
        assert!(output.status.success(), "mdir failed: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn builds_floppy_with_nested_files() {
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("hello.txt"), b"hello floppy").unwrap();
        fs::create_dir_all(src.path().join("payload")).unwrap();
        fs::write(src.path().join("payload/nested.cfg"), b"key=value").unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let img = out_dir.path().join("media.img");
        build_floppy(src.path(), &img, Some("BOOTME")).expect("floppy build should succeed");

        assert_eq!(fs::metadata(&img).unwrap().len(), FLOPPY_IMAGE_BYTES);
        let listing = floppy_listing(&img).to_ascii_lowercase();
        assert!(listing.contains("hello"), "listing: {listing}");
        assert!(listing.contains("payload"), "listing: {listing}");
        assert!(listing.contains("nested"), "listing: {listing}");
    }

    #[test]
    fn root_counts_long_names_and_volume_label() {
        let src = tempfile::tempdir().unwrap();
        for i in 0..221 {
            fs::write(src.path().join(format!("f{i}.txt")), []).unwrap();
        }
        fs::write(src.path().join("longfilename.txt"), []).unwrap();
        let out = tempfile::tempdir().unwrap();
        let img = out.path().join("media.img");
        let err = build_floppy(src.path(), &img, Some("BOOT")).unwrap_err();
        assert!(err.to_string().contains("225 entries"), "{err}");
        assert!(!img.exists());
        build_floppy(src.path(), &img, None).unwrap();
    }

    #[test]
    fn subdirectory_grows_past_one_cluster() {
        let src = tempfile::tempdir().unwrap();
        let dir = src.path().join("dir");
        fs::create_dir(&dir).unwrap();
        fs::File::create(src.path().join("full"))
            .unwrap()
            .set_len(FLOPPY_DATA_BYTES - SECTOR)
            .unwrap();
        for i in 0..14 {
            fs::write(dir.join(format!("f{i}")), []).unwrap();
        }
        check_capacity(src.path(), false).unwrap();
        fs::write(dir.join("extra"), []).unwrap();
        let err = check_capacity(src.path(), false).unwrap_err();
        assert!(err.to_string().contains("512 bytes over capacity"), "{err}");
    }

    #[test]
    fn rejects_case_collisions_within_a_directory() {
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("Mixed.txt"), []).unwrap();
        fs::write(src.path().join("mixed.txt"), []).unwrap();
        let err = check_capacity(src.path(), false).unwrap_err();
        assert!(err.to_string().contains("name collision"), "{err}");
    }

    #[test]
    fn rejects_contents_over_capacity() {
        let src = tempfile::tempdir().unwrap();
        fs::write(
            src.path().join("big.bin"),
            vec![0xAAu8; (FLOPPY_DATA_BYTES + SECTOR) as usize],
        )
        .unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let err = build_floppy(src.path(), &out_dir.path().join("x.img"), None).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("over capacity"), "message: {msg}");
    }

    #[test]
    fn rejects_invalid_labels() {
        let src = tempfile::tempdir().unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let img = out_dir.path().join("x.img");

        let err = build_floppy(src.path(), &img, Some("TWELVECHARSX")).unwrap_err();
        assert!(err.to_string().contains("maximum is 11"));

        let err = build_floppy(src.path(), &img, Some("BAD/LABEL")).unwrap_err();
        assert!(err.to_string().contains("invalid characters"));
    }

    #[test]
    fn lowercase_label_is_uppercased_and_accepted() {
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("a.txt"), b"a").unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let img = out_dir.path().join("x.img");
        build_floppy(src.path(), &img, Some("bootme")).expect("lowercase label should be fine");
    }
}
