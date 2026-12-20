//! The SeaBIOS splash a VM boots, staged beside its VARS: this build's
//! vmlab logo, or the VM's own `boot_logo` converted to the one form
//! SeaBIOS shows.
//!
//! A `boot_logo` is checked at lab load ([`problem`]) and converted at each
//! start ([`convert`]) into a 640x480 baseline JPEG of the form
//! `guest/logo/render.sh` makes: sRGB, 4:2:0, no interlace, a smaller image
//! centred on black and a larger one scaled down with its aspect kept.
//! SeaBIOS shows a splash only in a VESA mode of exactly its size, so the
//! canvas is always 640x480.
//!
//! The staged file is the VM's logo, so snapshots keep it and a restore
//! puts it back ([`pin`]). A record beside it says which logo the VM's
//! settings asked for when it was staged, so a start after a restore keeps
//! the restored logo until those settings ask for another one.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::{ImageFormat, RgbImage};
use sha2::Digest;

pub const JPEG: &[u8] = include_bytes!("../../guest/logo/bootsplash.jpg");

/// The staged splash, in the VM's state folder.
pub const FILE: &str = "bootsplash.jpg";
/// The digest of the splash the VM's settings last asked for. Absent for a
/// VM that has only ever booted this build's logo, which is then staged as
/// it always was.
const SOURCE_FILE: &str = "bootsplash.source";

/// The largest `boot_logo` accepted, in pixels and in bytes.
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;
pub const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The size of every splash vmlab hands SeaBIOS.
pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 480;
const QUALITY: u8 = 90;

/// The rule every `boot_logo` error ends with.
pub const RULE: &str = "a boot logo must be a PNG, JPEG or 24-bit BMP image, judged by its \
                        content and not its extension, of at most 1920x1080 pixels and 4 MiB";

/// The image formats a `boot_logo` may be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Bmp,
}

impl Format {
    fn image(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Bmp => ImageFormat::Bmp,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Bmp => "BMP",
        }
    }
}

/// The format of `bytes` by their content, or why they are none of the
/// three.
fn sniff(bytes: &[u8]) -> Result<Format, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(Format::Png);
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Ok(Format::Jpeg);
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        // BITMAPCOREHEADER (12 bytes) keeps the bit count at 24, every
        // later header at 28.
        let header = u32::from_le_bytes(bytes[14..18].try_into().unwrap_or_default());
        let at = if header == 12 { 24 } else { 28 };
        let bits = bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .unwrap_or(0);
        if bits != 24 {
            return Err(format!(
                "is a {bits}-bit BMP, and a BMP boot logo must be 24-bit"
            ));
        }
        return Ok(Format::Bmp);
    }
    Err("is not a PNG, JPEG or BMP image by its content".into())
}

/// The format and size of a logo held in `bytes`, or why it is not one.
pub fn inspect(bytes: &[u8]) -> Result<(Format, u32, u32), String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!(
            "is {} bytes, over the limit of 4 MiB ({MAX_BYTES} bytes)",
            bytes.len()
        ));
    }
    let format = sniff(bytes)?;
    let (width, height) = image::ImageReader::with_format(Cursor::new(bytes), format.image())
        .into_dimensions()
        .map_err(|e| format!("cannot be read as a {}: {e}", format.name()))?;
    if width > MAX_WIDTH || height > MAX_HEIGHT {
        return Err(format!(
            "is {width}x{height} pixels, over the limit of {MAX_WIDTH}x{MAX_HEIGHT}"
        ));
    }
    Ok((format, width, height))
}

/// Why `path` cannot be a boot logo, or `None` when it can: what is wrong
/// with it, for a sentence that starts with the file's name.
fn file_problem(path: &Path) -> Option<String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some("does not exist".into());
        }
        Err(e) => return Some(format!("cannot be read: {e}")),
    };
    if !meta.is_file() {
        return Some("is not a file".into());
    }
    if meta.len() > MAX_BYTES {
        return Some(format!(
            "is {} bytes, over the limit of 4 MiB ({MAX_BYTES} bytes)",
            meta.len()
        ));
    }
    match std::fs::read(path) {
        Ok(bytes) => inspect(&bytes).err(),
        Err(e) => Some(format!("cannot be read: {e}")),
    }
}

/// The lab-load error for `owner`'s (`vm "web"`, `template "base"`)
/// `boot_logo = "<shown>"`, which resolves to `path`: `None` when the file
/// is a logo vmlab can show.
pub fn problem(owner: &str, shown: &Path, path: &Path) -> Option<String> {
    file_problem(path)
        .map(|why| format!("{owner}: boot_logo \"{}\" {why} — {RULE}", shown.display()))
}

/// `bytes`, a checked logo, as the splash SeaBIOS shows: 640x480, the
/// image centred on black, scaled down to fit when it is larger.
pub fn convert(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (format, _, _) = inspect(bytes)?;
    let decoded = image::ImageReader::with_format(Cursor::new(bytes), format.image())
        .decode()
        .map_err(|e| format!("cannot be read as a {}: {e}", format.name()))?
        .to_rgba8();
    // Transparency shows the black the splash sits on.
    let rgb = RgbImage::from_fn(decoded.width(), decoded.height(), |x, y| {
        let [r, g, b, a] = decoded.get_pixel(x, y).0;
        let over = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    });
    let (width, height) = rgb.dimensions();
    let fitted = if width > WIDTH || height > HEIGHT {
        let scale =
            (f64::from(WIDTH) / f64::from(width)).min(f64::from(HEIGHT) / f64::from(height));
        let w = ((f64::from(width) * scale).round() as u32).clamp(1, WIDTH);
        let h = ((f64::from(height) * scale).round() as u32).clamp(1, HEIGHT);
        image::imageops::resize(&rgb, w, h, image::imageops::FilterType::Lanczos3)
    } else {
        rgb
    };
    let mut canvas = RgbImage::new(WIDTH, HEIGHT);
    image::imageops::overlay(
        &mut canvas,
        &fitted,
        i64::from((WIDTH - fitted.width()) / 2),
        i64::from((HEIGHT - fitted.height()) / 2),
    );
    Ok(super::baseline_jpeg::encode(&canvas, QUALITY))
}

/// The splash of `owner`'s (`vm "web"`) `boot_logo` at `path` (rooted),
/// with an error that names both.
pub fn convert_file(owner: &str, path: &Path) -> Result<Vec<u8>> {
    if let Some(why) = problem(owner, path, path) {
        anyhow::bail!("{why}");
    }
    let bytes = std::fs::read(path)
        .with_context(|| format!("{owner}: reading boot_logo {}", path.display()))?;
    convert(&bytes)
        .map_err(|why| anyhow::anyhow!("{owner}: boot_logo \"{}\" {why} — {RULE}", path.display()))
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(bytes))
}

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = dir.join(name);
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, bytes)?;
    tmp.persist(&path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Atomically stage this build's splash without rewriting an identical copy.
pub fn install(dir: &Path) -> Result<PathBuf> {
    let path = dir.join(FILE);
    if std::fs::read(&path).is_ok_and(|bytes| bytes == JPEG) {
        return Ok(path);
    }
    write_atomic(dir, FILE, JPEG)
}

/// Stage the splash a start boots and return its path. `wanted` is the
/// splash the VM's settings ask for (its `boot_logo` converted, or the one
/// its template stored), `None` for this build's. The staged splash stays
/// when the settings ask for what they asked for when it was staged — a
/// restore stages the snapshot's ([`pin`]) under the settings of the time.
pub fn stage(dir: &Path, wanted: Option<&[u8]>) -> Result<PathBuf> {
    let record = dir.join(SOURCE_FILE);
    let recorded = std::fs::read_to_string(&record).ok();
    let Some(recorded) = recorded else {
        // Only ever this build's logo: exactly the staging of before.
        let Some(wanted) = wanted else {
            return install(dir);
        };
        let path = write_atomic(dir, FILE, wanted)?;
        write_atomic(dir, SOURCE_FILE, digest(wanted).as_bytes())?;
        return Ok(path);
    };
    let bytes = wanted.unwrap_or(JPEG);
    let key = digest(bytes);
    let path = dir.join(FILE);
    if recorded.trim() == key && path.is_file() {
        return Ok(path);
    }
    let path = write_atomic(dir, FILE, bytes)?;
    write_atomic(dir, SOURCE_FILE, key.as_bytes())?;
    Ok(path)
}

/// Put a snapshot's splash `logo` in place, owed to `wanted`, what the
/// VM's settings ask for now: the next start keeps `logo` until they ask
/// for something else.
pub fn pin(dir: &Path, logo: &[u8], wanted: Option<&[u8]>) -> Result<()> {
    write_atomic(dir, FILE, logo)?;
    write_atomic(dir, SOURCE_FILE, digest(wanted.unwrap_or(JPEG)).as_bytes())?;
    Ok(())
}

/// The staged splash in `dir`, when it is not this build's logo: what a
/// snapshot keeps.
pub fn custom(dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(dir.join(FILE))
        .ok()
        .filter(|bytes| bytes != JPEG)
}

/// Whether the VM in `dir` has ever staged a splash of its own.
pub fn ever_custom(dir: &Path) -> bool {
    dir.join(SOURCE_FILE).is_file()
}

/// The splash a VM in `dir` booted when a snapshot that kept `kept` was
/// taken, when a restore has to put it back: the kept one, or this build's
/// for a snapshot that kept none of a VM that has since staged its own.
pub fn for_restore(dir: &Path, kept: Option<Vec<u8>>) -> Option<Vec<u8>> {
    kept.or_else(|| ever_custom(dir).then(|| JPEG.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, px: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(width, height, |x, y| image::Rgba(px(x, y)));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn bmp(width: u32, height: u32) -> Vec<u8> {
        let img = RgbImage::from_pixel(width, height, image::Rgb([10, 200, 30]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Bmp)
            .unwrap();
        out
    }

    fn decode(jpeg: &[u8]) -> RgbImage {
        image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8()
    }

    /// The SOF0 of a splash: (height, width, components with sampling).
    fn sof0(jpeg: &[u8]) -> (u16, u16, Vec<(u8, u8)>) {
        let mut at = 2;
        loop {
            assert_eq!(jpeg[at], 0xff);
            let marker = jpeg[at + 1];
            let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            let body = &jpeg[at + 4..at + 2 + len];
            assert!(marker != 0xc2, "progressive");
            if marker == 0xc0 {
                let h = u16::from_be_bytes([body[1], body[2]]);
                let w = u16::from_be_bytes([body[3], body[4]]);
                let comps = (0..usize::from(body[5]))
                    .map(|i| (body[6 + 3 * i], body[7 + 3 * i]))
                    .collect();
                return (h, w, comps);
            }
            at += 2 + len;
        }
    }

    #[test]
    fn this_builds_logo_is_in_the_form_seabios_reads() {
        assert_eq!(
            sof0(JPEG),
            (480, 640, vec![(1, 0x22), (2, 0x11), (3, 0x11)])
        );
    }

    #[test]
    fn a_small_logo_is_centred_on_black_at_640x480() {
        let logo = png(100, 50, |_, _| [255, 255, 255, 255]);
        let jpeg = convert(&logo).unwrap();
        assert_eq!(
            sof0(&jpeg),
            (480, 640, vec![(1, 0x22), (2, 0x11), (3, 0x11)])
        );
        let img = decode(&jpeg);
        assert!(img.get_pixel(320, 240).0.iter().all(|&c| c > 230));
        assert!(img.get_pixel(5, 5).0.iter().all(|&c| c < 25));
        // 270..370 wide, 215..265 high.
        assert!(img.get_pixel(275, 240).0.iter().all(|&c| c > 200));
        assert!(img.get_pixel(260, 240).0.iter().all(|&c| c < 40));
        assert!(img.get_pixel(320, 220).0.iter().all(|&c| c > 200));
        assert!(img.get_pixel(320, 205).0.iter().all(|&c| c < 40));
    }

    #[test]
    fn a_large_logo_is_scaled_down_with_its_aspect_kept() {
        // 1920x480 scales to 640x160: black above and below, none beside.
        let logo = png(1920, 480, |_, _| [255, 255, 255, 255]);
        let img = decode(&convert(&logo).unwrap());
        assert_eq!(img.dimensions(), (640, 480));
        assert!(img.get_pixel(2, 240).0.iter().all(|&c| c > 200));
        assert!(img.get_pixel(637, 240).0.iter().all(|&c| c > 200));
        assert!(img.get_pixel(320, 170).0.iter().all(|&c| c > 200));
        assert!(img.get_pixel(320, 150).0.iter().all(|&c| c < 40));
        assert!(img.get_pixel(320, 330).0.iter().all(|&c| c < 40));
    }

    #[test]
    fn transparency_shows_black_and_every_format_converts() {
        let clear = png(64, 64, |_, _| [255, 255, 255, 0]);
        let img = decode(&convert(&clear).unwrap());
        assert!(img.get_pixel(320, 240).0.iter().all(|&c| c < 25));
        let img = decode(&convert(&bmp(64, 64)).unwrap());
        let [r, g, b] = img.get_pixel(320, 240).0;
        assert!(g > 170 && r < 60 && b < 70, "{r} {g} {b}");
        let jpeg = convert(&bmp(64, 64)).unwrap();
        // A JPEG logo converts too: the splash itself is one.
        assert_eq!(decode(&convert(&jpeg).unwrap()).dimensions(), (640, 480));
    }

    #[test]
    fn conversion_is_deterministic() {
        let logo = png(300, 200, |x, y| {
            [(x % 256) as u8, (y % 256) as u8, 128, 255]
        });
        assert_eq!(convert(&logo).unwrap(), convert(&logo).unwrap());
    }

    fn problem_of(bytes: &[u8]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logo.png");
        std::fs::write(&path, bytes).unwrap();
        problem("vm \"web\"", Path::new("./logo.png"), &path).expect("refused")
    }

    #[test]
    fn each_refusal_names_the_vm_the_file_and_the_rule() {
        let dir = tempfile::tempdir().unwrap();
        let missing = problem(
            "vm \"web\"",
            Path::new("./nope.png"),
            &dir.path().join("nope.png"),
        )
        .unwrap();
        assert!(
            missing.starts_with("vm \"web\": boot_logo \"./nope.png\" does not exist"),
            "{missing}"
        );
        let directory = problem("vm \"web\"", Path::new("."), dir.path()).unwrap();
        assert!(directory.contains("is not a file"), "{directory}");

        // GIF named .png: judged by content.
        let gif = problem_of(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;");
        assert!(
            gif.contains("is not a PNG, JPEG or BMP image by its content"),
            "{gif}"
        );

        let mut bmp32 = Vec::new();
        image::RgbaImage::new(4, 4)
            .write_to(&mut Cursor::new(&mut bmp32), ImageFormat::Bmp)
            .unwrap();
        let bits = problem_of(&bmp32);
        assert!(
            bits.contains("is a 32-bit BMP, and a BMP boot logo must be 24-bit"),
            "{bits}"
        );

        let wide = problem_of(&png(1921, 10, |_, _| [0, 0, 0, 255]));
        assert!(
            wide.contains("is 1921x10 pixels, over the limit of 1920x1080"),
            "{wide}"
        );
        let tall = problem_of(&png(10, 1081, |_, _| [0, 0, 0, 255]));
        assert!(tall.contains("is 10x1081 pixels"), "{tall}");

        let mut big = png(8, 8, |_, _| [0, 0, 0, 255]);
        big.resize(MAX_BYTES as usize + 1, 0);
        let heavy = problem_of(&big);
        assert!(heavy.contains("over the limit of 4 MiB"), "{heavy}");

        let broken = problem_of(b"\x89PNG\r\n\x1a\nnot really");
        assert!(broken.contains("cannot be read as a PNG"), "{broken}");

        for why in [missing, directory, gif, bits, wide, tall, heavy, broken] {
            assert!(why.contains("vm \"web\"") && why.ends_with(RULE), "{why}");
        }
    }

    #[test]
    fn the_largest_logo_and_each_format_pass() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [
            ("max.png", png(MAX_WIDTH, MAX_HEIGHT, |_, _| [9, 9, 9, 255])),
            ("logo.bmp", bmp(20, 20)),
            ("logo.jpg", JPEG.to_vec()),
            // The extension does not count either way.
            ("logo.gif", png(20, 20, |_, _| [9, 9, 9, 255])),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(problem("vm \"web\"", &path, &path), None, "{name}");
        }
    }

    #[test]
    fn the_default_is_staged_as_before_and_rewritten_only_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = stage(dir.path(), None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        stage(dir.path(), None).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        std::fs::write(&path, b"old splash").unwrap();
        stage(dir.path(), None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);
        // The splash only: no record for a VM that never had its own.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(!ever_custom(dir.path()) && custom(dir.path()).is_none());
    }

    #[test]
    fn a_logo_of_its_own_is_staged_and_dropped_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = stage(dir.path(), Some(b"mine")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(custom(dir.path()).as_deref(), Some(b"mine".as_slice()));
        stage(dir.path(), Some(b"other")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"other");
        stage(dir.path(), None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);
        assert!(custom(dir.path()).is_none() && ever_custom(dir.path()));
    }

    /// A restore puts the snapshot's logo back, and starts keep it until
    /// the VM's settings ask for another logo than at the restore.
    #[test]
    fn a_restored_logo_stays_until_the_settings_change() {
        let dir = tempfile::tempdir().unwrap();
        stage(dir.path(), Some(b"then")).unwrap();
        let kept = custom(dir.path());
        stage(dir.path(), Some(b"now")).unwrap();
        let logo = for_restore(dir.path(), kept).unwrap();
        pin(dir.path(), &logo, Some(b"now")).unwrap();
        let path = stage(dir.path(), Some(b"now")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"then");
        stage(dir.path(), Some(b"later")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"later");

        // A snapshot that kept none had this build's logo.
        assert_eq!(for_restore(dir.path(), None).as_deref(), Some(JPEG));
        pin(dir.path(), JPEG, Some(b"later")).unwrap();
        stage(dir.path(), Some(b"later")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);

        // A VM that never had its own has nothing to restore.
        let plain = tempfile::tempdir().unwrap();
        stage(plain.path(), None).unwrap();
        assert_eq!(for_restore(plain.path(), None), None);
    }
}
