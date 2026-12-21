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

/// Why a `boot_logo` on a board machine is refused (card #2888).
pub const BOARD_REFUSAL: &str = "boot_logo is shown by SeaBIOS and by vmlab's EDK2 firmware \
     (OVMF, AAVMF, RISCV_VIRT), and a `board` machine boots neither: a Raspberry Pi shows \
     its own firmware's screen, and the Apple M1 (`board = \"j274\"`) the logo built into \
     the m1n1 Mach-O the lab supplies, which vmlab does not build — remove boot_logo";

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

/// `bytes`, a checked logo, decoded with its transparency showing the
/// black it sits on.
fn decode_over_black(bytes: &[u8]) -> Result<RgbImage, String> {
    let (format, _, _) = inspect(bytes)?;
    let decoded = image::ImageReader::with_format(Cursor::new(bytes), format.image())
        .decode()
        .map_err(|e| format!("cannot be read as a {}: {e}", format.name()))?
        .to_rgba8();
    Ok(RgbImage::from_fn(
        decoded.width(),
        decoded.height(),
        |x, y| {
            let [r, g, b, a] = decoded.get_pixel(x, y).0;
            let over = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            image::Rgb([over(r), over(g), over(b)])
        },
    ))
}

/// `rgb` scaled down to fit `max_w`x`max_h` with its aspect kept, when it
/// is larger.
fn fit(rgb: RgbImage, max_w: u32, max_h: u32) -> RgbImage {
    let (width, height) = rgb.dimensions();
    if width <= max_w && height <= max_h {
        return rgb;
    }
    let scale = (f64::from(max_w) / f64::from(width)).min(f64::from(max_h) / f64::from(height));
    let w = ((f64::from(width) * scale).round() as u32).clamp(1, max_w);
    let h = ((f64::from(height) * scale).round() as u32).clamp(1, max_h);
    image::imageops::resize(&rgb, w, h, image::imageops::FilterType::Lanczos3)
}

/// `bytes`, a checked logo, as the splash SeaBIOS shows: 640x480, the
/// image centred on black, scaled down to fit when it is larger.
pub fn convert(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let fitted = fit(decode_over_black(bytes)?, WIDTH, HEIGHT);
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
    convert_file_for(Kind::Seabios, owner, path)
}

/// `owner`'s `boot_logo` at `path` (rooted) in the form `kind` shows, with
/// an error that names both.
pub fn convert_file_for(kind: Kind, owner: &str, path: &Path) -> Result<Vec<u8>> {
    if let Some(why) = problem(owner, path, path) {
        anyhow::bail!("{why}");
    }
    let bytes = std::fs::read(path)
        .with_context(|| format!("{owner}: reading boot_logo {}", path.display()))?;
    kind.convert(&bytes)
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

/// Which firmware shows a VM's boot logo, and so the form vmlab stages it
/// in (card #2888).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// SeaBIOS on x86_64: the 640x480 JPEG splash, `bootsplash.jpg` on
    /// fw_cfg, always staged (this build's logo when the VM has none).
    Seabios,
    /// vmlab's EDK2 builds (OVMF, AAVMF, RISCV_VIRT): a 24-bit BMP on fw_cfg
    /// as [`EDK2_FW_CFG`], staged only for a logo of the VM's own. Without
    /// it the firmware shows the logo compiled into it.
    Edk2,
}

/// The fw_cfg file vmlab's EDK2 builds read their boot logo from
/// (`guest/edk2/boot-logo-fw-cfg.patch`).
pub const EDK2_FW_CFG: &str = "etc/vmlab/boot-logo.bmp";
/// The staged EDK2 logo, in the VM's state folder.
pub const EDK2_FILE: &str = "bootlogo.bmp";
const EDK2_SOURCE_FILE: &str = "bootlogo.source";

impl Kind {
    /// The staged file, in the VM's state folder.
    pub fn file(self) -> &'static str {
        match self {
            Self::Seabios => FILE,
            Self::Edk2 => EDK2_FILE,
        }
    }

    fn source_file(self) -> &'static str {
        match self {
            Self::Seabios => SOURCE_FILE,
            Self::Edk2 => EDK2_SOURCE_FILE,
        }
    }

    /// What is staged for this build's logo: SeaBIOS's splash, or nothing
    /// for EDK2, which has its logo compiled in.
    pub fn default_logo(self) -> Option<&'static [u8]> {
        match self {
            Self::Seabios => Some(JPEG),
            Self::Edk2 => None,
        }
    }

    /// The extension a snapshot keeps this form of logo under.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Seabios => "jpg",
            Self::Edk2 => "bmp",
        }
    }

    /// `bytes`, a checked logo or a template's sealed splash, in the form
    /// this firmware shows.
    pub fn convert(self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Self::Seabios => convert(bytes),
            Self::Edk2 => convert_edk2(bytes),
        }
    }
}

/// The largest EDK2 logo, in pixels: the size of SeaBIOS's splash, which
/// fits every display mode the firmwares start in.
pub const EDK2_MAX_WIDTH: u32 = WIDTH;
pub const EDK2_MAX_HEIGHT: u32 = HEIGHT;
/// A pixel no channel of which is above this is the black the logo sits on.
const BLACK: u8 = 16;

/// `bytes`, a checked logo, as the logo vmlab's EDK2 builds show: a 24-bit
/// bottom-up BMP with a 40-byte header, which BmpSupportLib reads. The
/// black border is trimmed, since the firmware centres the image on black
/// and its BGRT should hold the logo and not the border: so a template's
/// sealed SeaBIOS splash converts back to the logo inside it. A larger
/// image is scaled down to fit 640x480 with its aspect kept, and an image
/// that is all black stays one black pixel.
pub fn convert_edk2(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let rgb = decode_over_black(bytes)?;
    let lit = |x: u32, y: u32| rgb.get_pixel(x, y).0.iter().any(|&c| c > BLACK);
    let (width, height) = rgb.dimensions();
    let rows: Vec<u32> = (0..height)
        .filter(|&y| (0..width).any(|x| lit(x, y)))
        .collect();
    let cols: Vec<u32> = (0..width)
        .filter(|&x| (0..height).any(|y| lit(x, y)))
        .collect();
    let trimmed = match (rows.first(), rows.last(), cols.first(), cols.last()) {
        (Some(&top), Some(&bottom), Some(&left), Some(&right)) => {
            image::imageops::crop_imm(&rgb, left, top, right - left + 1, bottom - top + 1)
                .to_image()
        }
        _ => RgbImage::new(1, 1),
    };
    let fitted = fit(trimmed, EDK2_MAX_WIDTH, EDK2_MAX_HEIGHT);
    Ok(bmp24(&fitted))
}

/// `img` as an uncompressed 24-bit BMP: BITMAPFILEHEADER, BITMAPINFOHEADER,
/// rows bottom-up in BGR, each padded to four bytes.
fn bmp24(img: &RgbImage) -> Vec<u8> {
    let (width, height) = img.dimensions();
    let row = (width as usize * 3).div_ceil(4) * 4;
    let data = row * height as usize;
    let offset = 14 + 40;
    let mut out = Vec::with_capacity(offset + data);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((offset + data) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(data as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    for y in (0..height).rev() {
        let start = out.len();
        for x in 0..width {
            let [r, g, b] = img.get_pixel(x, y).0;
            out.extend_from_slice(&[b, g, r]);
        }
        out.resize(start + row, 0);
    }
    out
}

/// Put `logo` in place as `kind`'s staged file, or remove it for `None`,
/// without rewriting an identical copy. The staged path, when one is.
fn place(kind: Kind, dir: &Path, logo: Option<&[u8]>) -> Result<Option<PathBuf>> {
    let path = dir.join(kind.file());
    let Some(logo) = logo else {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).with_context(|| format!("removing {}", path.display()));
            }
        }
        return Ok(None);
    };
    if std::fs::read(&path).is_ok_and(|bytes| bytes == logo) {
        return Ok(Some(path));
    }
    write_atomic(dir, kind.file(), logo).map(Some)
}

/// The record of a logo: the digest of its bytes, of none for EDK2's
/// compiled-in one.
fn key(logo: Option<&[u8]>) -> String {
    digest(logo.unwrap_or_default())
}

/// Stage the logo a start boots and return its path, `None` when the
/// firmware shows its own. `wanted` is the logo the VM's settings ask for
/// (its `boot_logo` converted, or the one its template stored), `None` for
/// this build's. The staged logo stays when the settings ask for what they
/// asked for when it was staged — a restore stages the snapshot's ([`pin`])
/// under the settings of the time.
pub fn stage(kind: Kind, dir: &Path, wanted: Option<&[u8]>) -> Result<Option<PathBuf>> {
    let record = dir.join(kind.source_file());
    let Ok(recorded) = std::fs::read_to_string(&record) else {
        // Only ever this build's logo: exactly the staging of before.
        let Some(wanted) = wanted else {
            return place(kind, dir, kind.default_logo());
        };
        let path = write_atomic(dir, kind.file(), wanted)?;
        write_atomic(dir, kind.source_file(), digest(wanted).as_bytes())?;
        return Ok(Some(path));
    };
    let logo = wanted.or(kind.default_logo());
    let key = key(logo);
    let path = dir.join(kind.file());
    if recorded.trim() == key {
        if path.is_file() {
            return Ok(Some(path));
        }
        if kind.default_logo().is_none() {
            // A restore put the compiled-in logo back.
            return Ok(None);
        }
    }
    let path = place(kind, dir, logo)?;
    write_atomic(dir, kind.source_file(), key.as_bytes())?;
    Ok(path)
}

/// Put a snapshot's logo `logo` in place (`None`: this build's), owed to
/// `wanted`, what the VM's settings ask for now: the next start keeps
/// `logo` until they ask for something else.
pub fn pin(kind: Kind, dir: &Path, logo: Option<&[u8]>, wanted: Option<&[u8]>) -> Result<()> {
    place(kind, dir, logo.or(kind.default_logo()))?;
    write_atomic(
        dir,
        kind.source_file(),
        key(wanted.or(kind.default_logo())).as_bytes(),
    )?;
    Ok(())
}

/// The logo staged in `dir`, as the firmware reads it: `None` when EDK2
/// shows its compiled-in one.
pub fn staged(kind: Kind, dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(dir.join(kind.file())).ok()
}

/// The staged logo in `dir`, when it is not this build's: what a snapshot
/// keeps.
pub fn custom(kind: Kind, dir: &Path) -> Option<Vec<u8>> {
    staged(kind, dir).filter(|bytes| Some(bytes.as_slice()) != kind.default_logo())
}

/// Whether the VM in `dir` has ever staged a logo of its own.
pub fn ever_custom(kind: Kind, dir: &Path) -> bool {
    dir.join(kind.source_file()).is_file()
}

/// What a restore of a snapshot that kept `kept` has to put back in `dir`:
/// `Some(Some(logo))` the kept one, `Some(None)` this build's for a
/// snapshot that kept none of a VM that has since staged its own, and
/// `None` when there is nothing to put back.
pub fn for_restore(kind: Kind, dir: &Path, kept: Option<Vec<u8>>) -> Option<Option<Vec<u8>>> {
    match kept {
        Some(logo) => Some(Some(logo)),
        None => ever_custom(kind, dir).then_some(None),
    }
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

    const S: Kind = Kind::Seabios;
    const E: Kind = Kind::Edk2;

    #[test]
    fn the_default_is_staged_as_before_and_rewritten_only_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = stage(S, dir.path(), None).unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        stage(S, dir.path(), None).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        std::fs::write(&path, b"old splash").unwrap();
        stage(S, dir.path(), None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);
        // The splash only: no record for a VM that never had its own.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(!ever_custom(S, dir.path()) && custom(S, dir.path()).is_none());
    }

    #[test]
    fn a_logo_of_its_own_is_staged_and_dropped_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = stage(S, dir.path(), Some(b"mine")).unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(custom(S, dir.path()).as_deref(), Some(b"mine".as_slice()));
        stage(S, dir.path(), Some(b"other")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"other");
        stage(S, dir.path(), None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);
        assert!(custom(S, dir.path()).is_none() && ever_custom(S, dir.path()));
    }

    /// A restore puts the snapshot's logo back, and starts keep it until
    /// the VM's settings ask for another logo than at the restore.
    #[test]
    fn a_restored_logo_stays_until_the_settings_change() {
        let dir = tempfile::tempdir().unwrap();
        stage(S, dir.path(), Some(b"then")).unwrap();
        let kept = custom(S, dir.path());
        stage(S, dir.path(), Some(b"now")).unwrap();
        let logo = for_restore(S, dir.path(), kept).unwrap();
        pin(S, dir.path(), logo.as_deref(), Some(b"now")).unwrap();
        let path = stage(S, dir.path(), Some(b"now")).unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"then");
        stage(S, dir.path(), Some(b"later")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"later");

        // A snapshot that kept none had this build's logo.
        assert_eq!(for_restore(S, dir.path(), None), Some(None));
        pin(S, dir.path(), None, Some(b"later")).unwrap();
        stage(S, dir.path(), Some(b"later")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JPEG);

        // A VM that never had its own has nothing to restore.
        let plain = tempfile::tempdir().unwrap();
        stage(S, plain.path(), None).unwrap();
        assert_eq!(for_restore(S, plain.path(), None), None);
    }

    /// Card #2888: EDK2 stages nothing for this build's logo, which is
    /// compiled into the firmware, and a BMP for a logo of the VM's own.
    #[test]
    fn edk2_stages_only_a_logo_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(stage(E, dir.path(), None).unwrap(), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let path = stage(E, dir.path(), Some(b"mine")).unwrap().unwrap();
        assert_eq!(path, dir.path().join(EDK2_FILE));
        assert_eq!(custom(E, dir.path()).as_deref(), Some(b"mine".as_slice()));
        assert_eq!(stage(E, dir.path(), None).unwrap(), None);
        assert!(!path.exists() && ever_custom(E, dir.path()));
        // Neither form touches the other's files.
        assert!(!dir.path().join(FILE).exists());
    }

    /// Card #2888: an EDK2 restore puts back the kept BMP, or the compiled-in
    /// logo by removing the staged one, and starts keep either until the
    /// settings change.
    #[test]
    fn an_edk2_restore_keeps_its_logo_or_the_compiled_in_one() {
        let dir = tempfile::tempdir().unwrap();
        stage(E, dir.path(), Some(b"then")).unwrap();
        let kept = custom(E, dir.path());
        stage(E, dir.path(), Some(b"now")).unwrap();
        let logo = for_restore(E, dir.path(), kept).unwrap();
        pin(E, dir.path(), logo.as_deref(), Some(b"now")).unwrap();
        let path = stage(E, dir.path(), Some(b"now")).unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"then");

        // A snapshot from before the logo: the compiled-in one comes back
        // and stays over the same settings.
        assert_eq!(for_restore(E, dir.path(), None), Some(None));
        pin(E, dir.path(), None, Some(b"now")).unwrap();
        assert_eq!(stage(E, dir.path(), Some(b"now")).unwrap(), None);
        assert_eq!(staged(E, dir.path()), None);
        let path = stage(E, dir.path(), Some(b"later")).unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"later");
    }

    /// The pixel at (x, y) of a 24-bit BMP of the form [`bmp24`] writes.
    fn bmp_pixel(bmp: &[u8], x: u32, y: u32) -> [u8; 3] {
        let w = i32::from_le_bytes(bmp[18..22].try_into().unwrap()) as usize;
        let h = i32::from_le_bytes(bmp[22..26].try_into().unwrap()) as usize;
        let row = (w * 3).div_ceil(4) * 4;
        let at = 54 + (h - 1 - y as usize) * row + x as usize * 3;
        [bmp[at + 2], bmp[at + 1], bmp[at]]
    }

    fn bmp_size(bmp: &[u8]) -> (u32, u32) {
        (
            i32::from_le_bytes(bmp[18..22].try_into().unwrap()) as u32,
            i32::from_le_bytes(bmp[22..26].try_into().unwrap()) as u32,
        )
    }

    /// Card #2888: the EDK2 form is the BMP BmpSupportLib reads — a 40-byte
    /// header, 24 bits, no compression, rows bottom-up and padded — trimmed
    /// of its black border, and decodes back to the image.
    #[test]
    fn the_edk2_logo_is_a_trimmed_24_bit_bmp() {
        // 30x20 of black with a 7x3 logo at (5, 4): red top-left, blue
        // bottom-right.
        let logo = png(30, 20, |x, y| match (x, y) {
            (5, 4) => [255, 0, 0, 255],
            (11, 6) => [0, 0, 255, 255],
            (5..=11, 4..=6) => [200, 200, 200, 255],
            _ => [0, 0, 0, 255],
        });
        let bmp = convert_edk2(&logo).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize,
            bmp.len()
        );
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(u32::from_le_bytes(bmp[14..18].try_into().unwrap()), 40);
        assert_eq!(u16::from_le_bytes([bmp[28], bmp[29]]), 24);
        assert_eq!(u32::from_le_bytes(bmp[30..34].try_into().unwrap()), 0);
        assert_eq!(bmp_size(&bmp), (7, 3));
        // 7 pixels are 21 bytes, padded to 24.
        assert_eq!(bmp.len(), 54 + 24 * 3);
        assert_eq!(bmp_pixel(&bmp, 0, 0), [255, 0, 0]);
        assert_eq!(bmp_pixel(&bmp, 6, 2), [0, 0, 255]);
        assert_eq!(bmp_pixel(&bmp, 3, 1), [200, 200, 200]);
        // The image crate reads it as the same picture.
        let back = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp)
            .unwrap()
            .to_rgb8();
        assert_eq!(back.dimensions(), (7, 3));
        assert_eq!(back.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(back.get_pixel(6, 2).0, [0, 0, 255]);
        // And it is a boot logo itself.
        assert_eq!(inspect(&bmp).unwrap(), (Format::Bmp, 7, 3));
    }

    #[test]
    fn the_edk2_logo_fits_640x480_and_a_black_one_is_one_pixel() {
        let wide = convert_edk2(&png(1920, 480, |_, _| [255, 255, 255, 255])).unwrap();
        assert_eq!(bmp_size(&wide), (640, 160));
        let clear = convert_edk2(&png(64, 64, |_, _| [255, 255, 255, 0])).unwrap();
        assert_eq!(bmp_size(&clear), (1, 1));
        assert_eq!(bmp_pixel(&clear, 0, 0), [0, 0, 0]);
        assert_eq!(
            convert_edk2(&bmp(20, 10)).unwrap(),
            convert_edk2(&bmp(20, 10)).unwrap()
        );
    }

    /// A template seals SeaBIOS's splash; an EDK2 clone converts it back to
    /// about the logo inside it, not the 640x480 canvas.
    #[test]
    fn a_sealed_splash_converts_back_to_its_logo_for_edk2() {
        let splash = convert(&png(100, 50, |_, _| [255, 255, 255, 255])).unwrap();
        let bmp = Kind::Edk2.convert(&splash).unwrap();
        let (w, h) = bmp_size(&bmp);
        assert!((98..=104).contains(&w) && (48..=54).contains(&h), "{w}x{h}");
        assert!(bmp_pixel(&bmp, w / 2, h / 2).iter().all(|&c| c > 230));
    }
}
