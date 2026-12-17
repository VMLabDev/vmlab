//! S2: `vmlab-disk` against `qemu-img` (the spec's acceptance seam).
//!
//! Images written by the crate pass `qemu-img check` and their content
//! matches; images and snapshots written by qemu-img read back identically
//! through the crate, including backing chains, compressed clusters and
//! internal snapshots with vmstate. Skipped with a reason when qemu-img is
//! missing.

use std::io::Write as _;
use std::path::Path;
use std::process::Command;

use vmlab_disk::ops;
use vmlab_disk::qcow2::Qcow2Image;
use vmlab_disk::{DiskImage, Format, SnapshotInfo};

const QEMU_IMG: &str = "/usr/bin/qemu-img";
const QEMU_IO: &str = "qemu-io";

#[derive(Default)]
struct ReadTarget(Vec<u8>);

impl vmlab_disk::ReadTarget for ReadTarget {
    fn write_all(&mut self, bytes: &[u8]) -> vmlab_disk::Result<()> {
        self.0.extend_from_slice(bytes);
        Ok(())
    }
}

fn qemu_img_available() -> bool {
    Path::new(QEMU_IMG).exists() || which(QEMU_IMG.split('/').next_back().unwrap())
}

fn which(bin: &str) -> bool {
    Command::new(bin)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// A scratch directory per test under the workspace target dir.
fn tmpdir(tag: &str) -> tempfile::TempDir {
    let base = env!("CARGO_TARGET_TMPDIR");
    std::fs::create_dir_all(base).unwrap();
    tempfile::Builder::new()
        .prefix(&format!("s2-{tag}-"))
        .tempdir_in(base)
        .unwrap()
}

#[test]
fn linked_clone_records_a_raw_base() {
    let dir = tmpdir("raw-clone");
    let base = dir.path().join("disk.qcow2");
    let clone = dir.path().join("clone");
    let bytes = vec![0x31; 65536];
    std::fs::write(&base, &bytes).unwrap();
    ops::create_linked_clone(&base, &clone).unwrap();
    let header = ops::info_header(&clone).unwrap();
    assert_eq!(header.backing_file_format.as_deref(), Some("raw"));
    assert_eq!(read_all(&clone, Format::Qcow2), bytes);
    if qemu_img_available() {
        qemu_check(&clone);
        qemu_img(&["compare", &clone.to_string_lossy(), &base.to_string_lossy()]);
    }
}

#[test]
fn explicit_raw_input_preserves_an_entire_qcow2_header() {
    let dir = tmpdir("explicit-raw");
    let src = dir.path().join("src");
    let dest = dir.path().join("dest");
    ops::create_qcow2(&src, 1 << 20, None, None).unwrap();
    let bytes = std::fs::read(&src).unwrap();
    run(
        env!("CARGO_BIN_EXE_vmlab-disk"),
        &[
            "convert",
            &src.to_string_lossy(),
            &dest.to_string_lossy(),
            "--format",
            "raw",
        ],
    );
    assert_eq!(read_all(&dest, Format::Qcow2), bytes);
    let info = ops::info_header_with_format(&src, Format::Raw).unwrap();
    assert_eq!(info.virtual_size, bytes.len() as u64);
    ops::resize_with_format(&src, Format::Raw, 2 << 20).unwrap();
    assert_eq!(std::fs::metadata(&src).unwrap().len(), 2 << 20);
}

#[test]
fn chain_walks_stop_at_recorded_raw_even_with_a_valid_backing_name() {
    let dir = tmpdir("raw-chain");
    let unrelated = dir.path().join("unrelated");
    let raw = dir.path().join("raw");
    let middle = dir.path().join("middle");
    let top = dir.path().join("top");
    std::fs::write(&unrelated, [0; 512]).unwrap();
    ops::create_qcow2(&raw, 1 << 20, Some(&unrelated), Some("raw")).unwrap();
    let bytes = std::fs::read(&raw).unwrap();
    ops::create_qcow2(&middle, bytes.len() as u64, Some(&raw), Some("raw")).unwrap();
    ops::create_linked_clone(&middle, &top).unwrap();
    let chain = ops::info(&top).unwrap().chain;
    assert_eq!(chain.len(), 3);
    assert_eq!(chain[2].format, "raw");
    assert_eq!(chain[2].virtual_size, bytes.len() as u64);
    // The name embedded in guest data is not a conversion input.
    ops::convert(&top, &unrelated, None, None, None).unwrap();
    assert_eq!(read_all(&unrelated, Format::Qcow2), bytes);
}

#[test]
fn snapshot_refuses_an_l2_mapping_beyond_refcount_table_coverage() {
    let dir = tmpdir("refcount-limit");
    let path = dir.path().join("disk.qcow2");
    let mut image = Qcow2Image::create(&path, 1 << 20, 16, None).unwrap();
    image.write_at(0, &[0x55]).unwrap();
    drop(image);
    if qemu_img_available() {
        qemu_check(&path);
    }

    // With 64 KiB clusters and 16-bit refcounts, each of the 2^20
    // permitted table entries covers 2^15 clusters. Map the first
    // cluster beyond that range without growing the file.
    let mut bytes = std::fs::read(&path).unwrap();
    let l1 = u64::from_be_bytes(bytes[40..48].try_into().unwrap()) as usize;
    let entry = u64::from_be_bytes(bytes[l1..l1 + 8].try_into().unwrap());
    let l2 = (entry & 0x00ff_ffff_ffff_fe00) as usize;
    bytes[l2..l2 + 8].copy_from_slice(&(1u64 << 51).to_be_bytes());
    std::fs::write(&path, bytes).unwrap();

    let mut image = Qcow2Image::open(&path, false).unwrap();
    let err = image.snapshot_create("limit", 0, 0).unwrap_err();
    assert!(matches!(err, vmlab_disk::Error::Unsupported(s) if s.contains("refcount table")));
}

#[test]
fn vmstate_alignment_cannot_wrap_into_guest_data() {
    let dir = tmpdir("vmstate-alignment");
    let path = dir.path().join("disk.qcow2");
    let mut image = Qcow2Image::create(&path, 1 << 20, 16, None).unwrap();
    image.write_at(0, &[0x55]).unwrap();
    drop(image);

    // A sector-aligned header size whose next L1 boundary is 2^64.
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[24..32].copy_from_slice(&(u64::MAX - 511).to_be_bytes());
    std::fs::write(&path, bytes).unwrap();
    let mut image = Qcow2Image::open(&path, false).unwrap();
    assert!(image.write_vmstate(0, &[0xaa]).is_err());
    assert!(image.read_vmstate(0, &mut [0]).is_err());
    assert!(image.discard_vmstate(1).is_err());
    assert!(image.snapshot_create("overflow", 1, 0).is_err());
    let mut guest = [0];
    image.read_at(0, &mut guest).unwrap();
    assert_eq!(guest, [0x55]);
}

#[test]
fn empty_vmstate_write_on_a_zero_size_disk_is_a_noop() {
    let dir = tmpdir("empty-vmstate");
    let path = dir.path().join("disk.qcow2");
    let mut image = Qcow2Image::create(&path, 0, 16, None).unwrap();
    image.flush().unwrap();
    let before = std::fs::read(&path).unwrap();
    image.write_vmstate(0, &[]).unwrap();
    image.flush().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(image);
    if qemu_img_available() {
        qemu_check(&path);
    }
}

#[test]
fn qcow2_excludes_other_writers_until_close() {
    let dir = tmpdir("writer");
    let path = dir.path().join("disk.qcow2");
    let alias = dir.path().join("alias");
    let mut image = Qcow2Image::create(&path, 1 << 20, 16, None).unwrap();
    image.flush().unwrap();
    std::fs::hard_link(&path, &alias).unwrap();
    assert!(matches!(
        Qcow2Image::open(&alias, false),
        Err(vmlab_disk::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock
    ));
    drop(image);

    let writer = Qcow2Image::open(&path, false).unwrap();
    drop(Qcow2Image::open(&alias, true).unwrap());
    let output = Command::new(env!("CARGO_BIN_EXE_vmlab-disk"))
        .arg("snapshot")
        .arg(&alias)
        .args(["--create", "busy"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("already open for writing"));
    drop(writer);
    ops::snapshot_create(&alias, "busy").unwrap();
    if qemu_img_available() {
        qemu_check(&path);
    }
}

#[test]
fn raw_excludes_writers_and_resize_until_close() {
    let dir = tmpdir("raw-writer");
    let path = dir.path().join("disk.raw");
    std::fs::write(&path, [0; 512]).unwrap();
    let mut writer = vmlab_disk::open(&path, Format::Raw, false).unwrap();
    drop(vmlab_disk::open(&path, Format::Raw, true).unwrap());
    assert!(vmlab_disk::open(&path, Format::Raw, false).is_err());
    assert!(ops::resize(&path, 1024).is_err());
    assert_eq!(path.metadata().unwrap().len(), 512);
    let sync = writer.flush_start().unwrap();
    drop(writer);
    ops::resize(&path, 1024).unwrap();
    drop(sync);
}

#[test]
fn scratch_directories_are_isolated_across_processes() {
    let dir = tmpdir("isolation");
    let marker = dir.path().join("marker");
    if std::env::var_os("VMLAB_S2_TEMP_CHILD").is_some() {
        std::fs::write(&marker, b"child").unwrap();
        return;
    }
    std::fs::write(&marker, b"parent").unwrap();
    let second = tmpdir("isolation");
    assert_ne!(dir.path(), second.path());
    let children: Vec<_> = (0..4)
        .map(|_| {
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "scratch_directories_are_isolated_across_processes",
                ])
                .env("VMLAB_S2_TEMP_CHILD", "1")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(std::fs::read(&marker).unwrap(), b"parent");
    let second_path = second.path().to_path_buf();
    drop(second);
    assert!(!second_path.exists());
    assert_eq!(std::fs::read(&marker).unwrap(), b"parent");
}

#[test]
fn s2_snapshot_rewrite_frees_exactly_the_stored_table() {
    if !qemu_img_available() {
        eprintln!("skipping S2: qemu-img is unavailable");
        return;
    }
    let dir = tmpdir("snapshot-length");
    // Keep the allocated length fixed by trading eight bytes between the
    // name and extra data. With a one-byte ID, the entries occupy 512 and
    // 520 bytes respectively. Serializing with 24 extra bytes reverses that.
    for (stored_len, extra) in [(512usize, 16usize), (520, 32)] {
        let path = dir.path().join(format!("disk-{extra}.qcow2"));
        qemu_img(&[
            "create",
            "-f",
            "qcow2",
            "-o",
            "cluster_size=512",
            path.to_str().unwrap(),
            "8M",
        ]);
        ops::snapshot_create(&path, &"a".repeat(stored_len - 65)).unwrap();
        let mut disk = std::fs::read(&path).unwrap();
        let offset = u64::from_be_bytes(disk[64..72].try_into().unwrap()) as usize;
        let entry = &mut disk[offset..offset + stored_len];
        let name = "b".repeat(stored_len - 41 - extra);
        entry[14..16].copy_from_slice(&(name.len() as u16).to_be_bytes());
        entry[36..40].copy_from_slice(&(extra as u32).to_be_bytes());
        entry[56..40 + extra].fill(0);
        entry[40 + extra] = b'1';
        entry[41 + extra..].copy_from_slice(name.as_bytes());
        std::fs::write(&path, disk).unwrap();

        ops::snapshot_delete(&path, &name).unwrap();
        qemu_check(&path);
    }
}

#[test]
fn s2_vmstate_grows_refcount_coverage_without_recursive_table_growth() {
    if !qemu_img_available() {
        eprintln!("skipping S2: qemu-img is unavailable");
        return;
    }
    let dir = tmpdir("refcount-growth");
    for size in [512 << 10, 10 << 20] {
        let path = dir.path().join(format!("disk-{size}.qcow2"));
        qemu_img(&[
            "create",
            "-f",
            "qcow2",
            "-o",
            "cluster_size=512",
            path.to_str().unwrap(),
            "8M",
        ]);
        let data = pattern(size, 37);
        let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        image.write_vmstate(0, &data).unwrap();
        image
            .snapshot_create("growth", data.len() as u64, 0)
            .unwrap();
        image.flush().unwrap();
        drop(image);
        qemu_check(&path);
        let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        image.snapshot_apply("growth").unwrap();
        let mut restored = vec![0; data.len()];
        image.read_vmstate(0, &mut restored).unwrap();
        assert_eq!(restored, data);
        image.flush().unwrap();
        drop(image);
        qemu_check(&path);
        assert!(std::fs::metadata(&path).unwrap().len() < 2 * size as u64);
    }
}

fn run(bin: &str, args: &[&str]) -> std::process::Output {
    let out = Command::new(bin).args(args).output().expect(bin);
    assert!(
        out.status.success(),
        "{bin} {} failed: {}\n---\n{}",
        args.join(" "),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    out
}

fn qemu_img(args: &[&str]) -> std::process::Output {
    let bin = if Path::new(QEMU_IMG).exists() {
        QEMU_IMG
    } else {
        "qemu-img"
    };
    run(bin, args)
}

fn qemu_io(args: &[&str]) -> std::process::Output {
    run(QEMU_IO, args)
}

fn stdout_of(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn qemu_check(path: &Path) {
    let out = qemu_img(&["check", &path.to_string_lossy()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("No errors were found"),
        "qemu-img check did not pass for {}: {}",
        path.display(),
        stdout
    );
}

/// Read the whole guest-visible content of an image through the crate.
fn read_all(path: &Path, format: Format) -> Vec<u8> {
    let mut img = vmlab_disk::open(path, format, true).unwrap();
    let mut buf = vec![0u8; img.size() as usize];
    img.read_at(0, &mut buf).unwrap();
    let mut target = ReadTarget::default();
    img.read_into(0, buf.len(), &mut target).unwrap();
    assert_eq!(target.0, buf, "read target differs from buffered read");
    buf
}

fn write_pattern(path: &Path, format: Format, offset: u64, data: &[u8]) {
    let mut img = vmlab_disk::open(path, format, false).unwrap();
    img.write_at(offset, data).unwrap();
    img.flush().unwrap();
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(len);
    let mut x = seed;
    for _ in 0..len {
        x = x.wrapping_mul(31).wrapping_add(17);
        v.push(x);
    }
    v
}

/// Dump an image's guest content to a raw file (via the crate).
fn to_raw(path: &Path, format: Format, dest: &Path) {
    let content = read_all(path, format);
    std::fs::write(dest, content).unwrap();
}

fn assert_same_file(a: &Path, b: &Path, what: &str) {
    let (ca, cb) = (std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    assert_eq!(ca.len(), cb.len(), "{what}: length mismatch");
    let mut diff = None;
    for (i, (x, y)) in ca.iter().zip(cb.iter()).enumerate() {
        if x != y {
            diff = Some(i);
            break;
        }
    }
    assert!(
        diff.is_none(),
        "{what}: first difference at byte {:?}",
        diff
    );
}

macro_rules! require_qemu_img {
    () => {
        if !qemu_img_available() {
            eprintln!("SKIP: qemu-img not found (looked at {QEMU_IMG} and PATH)");
            return;
        }
    };
}

// --------------------------------------------------------------------------

/// Crate-created images pass `qemu-img check`; content matches a raw file
/// with the same writes, verified by `qemu-img compare`.
#[test]
fn s2_crate_written_images_pass_check_and_compare() {
    require_qemu_img!();
    let temp = tmpdir("check-compare");
    let dir = temp.path();
    let img_path = dir.join("made.qcow2");
    ops::create_qcow2(&img_path, 32 * 1024 * 1024, None, None).unwrap();

    let a = pattern(300_000, 1);
    let b = pattern(7, 2);
    write_pattern(&img_path, Format::Qcow2, 1_000_003, &a);
    write_pattern(&img_path, Format::Qcow2, 0, &b);
    // Overwrite part of `a` to exercise in-place and COW-free paths.
    write_pattern(&img_path, Format::Qcow2, 1_500_000, &[9u8; 10]);

    qemu_check(&img_path);

    // Expected raw content.
    let expected = dir.join("expected.raw");
    {
        let mut buf = vec![0u8; 32 * 1024 * 1024];
        buf[0..7].copy_from_slice(&b);
        buf[1_000_003..1_000_003 + a.len()].copy_from_slice(&a);
        buf[1_500_000..1_500_010].fill(9);
        std::fs::write(&expected, buf).unwrap();
    }
    let got = dir.join("got.raw");
    to_raw(&img_path, Format::Qcow2, &got);
    assert_same_file(&expected, &got, "crate-written content");
    qemu_img(&[
        "compare",
        &img_path.to_string_lossy(),
        &expected.to_string_lossy(),
    ]);
}

/// Backing chains: relative and absolute backing paths, raw and qcow2
/// backing formats, recursive reads through the crate.
#[test]
fn s2_backing_reads_preserve_offsets_within_clusters() {
    require_qemu_img!();
    let temp = tmpdir("backing-offsets");
    let base = temp.path().join("base.raw");
    let content: Vec<u8> = (0..262144)
        .map(|i| ((i / 512 + i % 251) % 256) as u8)
        .collect();
    std::fs::write(&base, &content).unwrap();
    let overlay = temp.path().join("overlay.qcow2");
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-b",
        &base.to_string_lossy(),
        "-F",
        "raw",
        &overlay.to_string_lossy(),
    ]);
    for allocated_l2 in [false, true] {
        if allocated_l2 {
            write_pattern(&overlay, Format::Qcow2, 196608, &[0x33; 512]);
        }
        let oracle = temp.path().join("oracle.raw");
        qemu_img(&[
            "convert",
            "-O",
            "raw",
            &overlay.to_string_lossy(),
            &oracle.to_string_lossy(),
        ]);
        let expected = std::fs::read(&oracle).unwrap();
        let mut disk = vmlab_disk::open(&overlay, Format::Qcow2, true).unwrap();
        for (offset, len) in [(512, 512), (65535, 1026), (66048, 4096)] {
            let mut got = vec![0; len];
            disk.read_at(offset as u64, &mut got).unwrap();
            assert_eq!(
                got,
                expected[offset..offset + len],
                "offset {offset}, allocated L2 {allocated_l2}"
            );
        }
    }
}

#[test]
fn s2_backing_chains() {
    require_qemu_img!();
    let temp = tmpdir("backing");
    let dir = temp.path();
    let base = dir.join("base.qcow2");
    qemu_img(&["create", "-f", "qcow2", &base.to_string_lossy(), "16M"]);
    qemu_io(&["-c", "write -P 0x5a 0 1M", &base.to_string_lossy()]);

    // Linked clone via the crate records an absolute backing path.
    let clone = dir.join("clone.qcow2");
    ops::create_linked_clone(&base, &clone).unwrap();
    let d = pattern(1000, 3);
    write_pattern(&clone, Format::Qcow2, 5 * 1024 * 1024, &d);
    qemu_check(&clone);

    // Content: base pattern everywhere plus the delta.
    let mut expect = vec![0x5au8; 1024 * 1024];
    expect.extend_from_slice(&vec![0u8; 16 * 1024 * 1024 - 1024 * 1024]);
    expect[5 * 1024 * 1024..5 * 1024 * 1024 + d.len()].copy_from_slice(&d);
    let got = read_all(&clone, Format::Qcow2);
    assert_eq!(got.len(), 16 * 1024 * 1024);
    assert_eq!(&got[..16], &[0x5au8; 16]);
    assert_eq!(&got[5 * 1024 * 1024..5 * 1024 * 1024 + 16], &d[..16]);
    assert!(
        got[2 * 1024 * 1024..2 * 1024 * 1024 + 16]
            .iter()
            .all(|&b| b == 0)
    );

    // A raw backing file referenced by a relative path.
    let raw_base = dir.join("rawbase.raw");
    std::fs::write(&raw_base, pattern(4 * 1024 * 1024, 9)).unwrap();
    let overlay = dir.join("overlay.qcow2");
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-b",
        "rawbase.raw",
        "-F",
        "raw",
        &overlay.to_string_lossy(),
    ]);
    // Opened through the crate from a different cwd-less relative resolution:
    // the relative name resolves against the image's directory.
    let content = read_all(&overlay, Format::Qcow2);
    assert_eq!(content, std::fs::read(&raw_base).unwrap());

    // A chain with data in three layers, created by both implementations.
    let mid = dir.join("mid.qcow2");
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-b",
        &base.to_string_lossy(),
        "-F",
        "qcow2",
        &mid.to_string_lossy(),
    ]);
    qemu_io(&["-c", "write -P 0x77 4M 512k", &mid.to_string_lossy()]);
    let top = dir.join("top.qcow2");
    ops::create_linked_clone(&mid, &top).unwrap();
    write_pattern(&top, Format::Qcow2, 6 * 1024 * 1024, &[0x33u8; 512]);
    let got = read_all(&top, Format::Qcow2);
    assert_eq!(got.len(), 16 * 1024 * 1024);
    assert!(got[..1024 * 1024].iter().all(|&b| b == 0x5a)); // base
    assert!(
        got[4 * 1024 * 1024..4 * 1024 * 1024 + 512 * 1024]
            .iter()
            .all(|&b| b == 0x77)
    ); // mid
    assert!(
        got[6 * 1024 * 1024..6 * 1024 * 1024 + 512]
            .iter()
            .all(|&b| b == 0x33)
    ); // top
    qemu_check(&top);

    let mut previous = top.clone();
    for index in 3..12 {
        let overlay = dir.join(format!("layer-{index}.qcow2"));
        ops::create_linked_clone(&previous, &overlay).unwrap();
        previous = overlay;
    }
    assert_eq!(read_all(&previous, Format::Qcow2), got);
    qemu_img(&["compare", previous.to_str().unwrap(), top.to_str().unwrap()]);
}

#[test]
fn s2_bulk_reads_match_qemu_across_mapping_and_backing_boundaries() {
    require_qemu_img!();
    let temp = tmpdir("bulk-reads");
    let raw = temp.path().join("base.raw");
    std::fs::write(&raw, pattern(3 << 20, 29)).unwrap();
    let compressed = temp.path().join("compressed.qcow2");
    qemu_img(&[
        "convert",
        "-c",
        "-O",
        "qcow2",
        &raw.to_string_lossy(),
        &compressed.to_string_lossy(),
    ]);
    for (base, format) in [(&raw, "raw"), (&compressed, "qcow2")] {
        for cluster in [512, 65536] {
            let overlay = temp.path().join(format!("{format}-{cluster}.qcow2"));
            qemu_img(&[
                "create",
                "-f",
                "qcow2",
                "-o",
                &format!("cluster_size={cluster}"),
                "-b",
                &base.to_string_lossy(),
                "-F",
                format,
                &overlay.to_string_lossy(),
                "4M",
            ]);
            qemu_io(&[
                "-c",
                "write -P 0xa5 2M 256k",
                "-c",
                "write -P 0x7e 64k 128k",
                "-c",
                "write -z 512k 128k",
                &overlay.to_string_lossy(),
            ]);
            let oracle = temp.path().join(format!("{format}-{cluster}.raw"));
            qemu_img(&[
                "convert",
                "-O",
                "raw",
                &overlay.to_string_lossy(),
                &oracle.to_string_lossy(),
            ]);
            let expected = std::fs::read(&oracle).unwrap();
            let mut image = vmlab_disk::open(&overlay, Format::Qcow2, true).unwrap();
            for (offset, len) in [
                (0, 4 << 20),
                (1, (4 << 20) - 1),
                (65535, (2 << 20) + 3),
                ((3 << 20) - 17, (1 << 20) + 17),
            ] {
                let mut received = vec![0; len];
                image.read_at(offset as u64, &mut received).unwrap();
                assert_eq!(
                    received,
                    expected[offset..offset + len],
                    "{format}, cluster {cluster}, offset {offset}, length {len}"
                );
                let mut target = ReadTarget::default();
                image.read_into(offset as u64, len, &mut target).unwrap();
                assert_eq!(
                    target.0, received,
                    "target read, {format}, cluster {cluster}, offset {offset}"
                );
            }
            let mut target = ReadTarget::default();
            assert!(image.read_into(image.size() - 1, 2, &mut target).is_err());
            assert!(image.read_into(u64::MAX, 2, &mut target).is_err());
            assert!(target.0.is_empty());
            qemu_check(&overlay);
        }
    }
}

/// Images and snapshots created by qemu-img read back identically through
/// the crate: compressed clusters (deflate), version 2, refcount widths.
#[test]
fn s2_reads_qemu_created_images() {
    require_qemu_img!();
    let temp = tmpdir("qemu-made");
    let dir = temp.path();
    let size = 8 * 1024 * 1024;
    let expected = pattern(size as usize, 42);

    let raw = dir.join("src.raw");
    std::fs::write(&raw, &expected).unwrap();

    // Compressed clusters.
    let compressed = dir.join("compressed.qcow2");
    qemu_img(&[
        "convert",
        "-c",
        "-O",
        "qcow2",
        &raw.to_string_lossy(),
        &compressed.to_string_lossy(),
    ]);
    assert_eq!(read_all(&compressed, Format::Qcow2), expected);

    // Version 2 (compat 0.10): reads and writes.
    let v2 = dir.join("v2.qcow2");
    qemu_img(&[
        "convert",
        "-o",
        "compat=0.10",
        "-O",
        "qcow2",
        &raw.to_string_lossy(),
        &v2.to_string_lossy(),
    ]);
    assert_eq!(read_all(&v2, Format::Qcow2), expected);
    {
        let patch = pattern(250_000, 5);
        let mut img = vmlab_disk::open(&v2, Format::Qcow2, false).unwrap();
        img.write_at(3_000_007, &patch).unwrap();
        img.snapshot_create("v2snap", 0, 0).unwrap();
        img.flush().unwrap();
        drop(img);
        qemu_check(&v2);
        let mut view = read_all(&v2, Format::Qcow2);
        assert_eq!(&view[3_000_007..3_000_007 + 64], &patch[..64]);
        ops::snapshot_apply(&v2, "v2snap").unwrap();
        qemu_check(&v2);
        view = read_all(&v2, Format::Qcow2);
        assert_eq!(&view[3_000_007..3_000_007 + 64], &patch[..64]);
        ops::snapshot_delete(&v2, "v2snap").unwrap();
        qemu_check(&v2);
    }

    // Unusual refcount widths: qemu creates, crate writes, check passes.
    for bits in ["1", "64"] {
        let img = dir.join(format!("rc{bits}.qcow2"));
        qemu_img(&[
            "create",
            "-f",
            "qcow2",
            "-o",
            &format!("refcount_bits={bits}"),
            &img.to_string_lossy(),
            "8M",
        ]);
        write_pattern(&img, Format::Qcow2, 123_457, &pattern(200_000, 7));
        let mut back = vec![0u8; 200_000];
        {
            let mut r = vmlab_disk::open(&img, Format::Qcow2, true).unwrap();
            r.read_at(123_457, &mut back).unwrap();
        }
        assert_eq!(back, pattern(200_000, 7), "refcount_bits={bits}");
        qemu_check(&img);
    }

    // Cluster sizes other than 64 KiB.
    let small = dir.join("cluster4k.qcow2");
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-o",
        "cluster_size=4096",
        &small.to_string_lossy(),
        "8M",
    ]);
    write_pattern(&small, Format::Qcow2, 999, &pattern(100_000, 11));
    qemu_check(&small);
    let mut back = vec![0u8; 100_000];
    vmlab_disk::open(&small, Format::Qcow2, true)
        .unwrap()
        .read_at(999, &mut back)
        .unwrap();
    assert_eq!(back, pattern(100_000, 11));
}

/// Snapshot interop in both directions, disk-only: qemu-img snapshots read
/// and apply through the crate; crate snapshots list, apply and delete
/// through qemu-img. `qemu-img check` passes after every step.
#[test]
fn s2_snapshot_interop_disk_only() {
    require_qemu_img!();
    let temp = tmpdir("snap-interop");
    let dir = temp.path();
    let path = dir.join("s.qcow2");
    ops::create_qcow2(&path, 16 * 1024 * 1024, None, None).unwrap();
    let v1 = pattern(4096, 1);
    write_pattern(&path, Format::Qcow2, 0, &v1);

    // qemu-img creates a snapshot; crate lists it.
    qemu_img(&["snapshot", "-c", "qsnap", &path.to_string_lossy()]);
    let v2 = pattern(4096, 2);
    write_pattern(&path, Format::Qcow2, 0, &v2);
    qemu_check(&path);

    {
        let img = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        let snaps = img.snapshots().unwrap();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].name, "qsnap");
        assert_eq!(snaps[0].vm_state_size, 0);
    }

    // Crate applies qemu's snapshot: content reverts to v1.
    ops::snapshot_apply(&path, "qsnap").unwrap();
    qemu_check(&path);
    assert_eq!(&read_all(&path, Format::Qcow2)[..64], &v1[..64]);

    // Crate creates a snapshot; qemu-img lists and applies it.
    ops::snapshot_create(&path, "csnap").unwrap();
    let v3 = pattern(4096, 3);
    write_pattern(&path, Format::Qcow2, 8 * 1024 * 1024, &v3);
    qemu_check(&path);
    let listing = stdout_of(&qemu_img(&["snapshot", "-l", &path.to_string_lossy()]));
    assert!(listing.contains("qsnap"), "listing: {listing}");
    assert!(listing.contains("csnap"), "listing: {listing}");

    qemu_img(&["snapshot", "-a", "csnap", &path.to_string_lossy()]);
    assert_eq!(&read_all(&path, Format::Qcow2)[..64], &v1[..64]);
    qemu_check(&path);

    // Deletes in both directions.
    qemu_img(&["snapshot", "-d", "qsnap", &path.to_string_lossy()]);
    ops::snapshot_delete(&path, "csnap").unwrap();
    qemu_check(&path);
    assert!(
        vmlab_disk::open(&path, Format::Qcow2, true)
            .unwrap()
            .snapshots()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn foreign_snapshot_bytes_survive_create_and_delete() {
    require_qemu_img!();
    let temp = tmpdir("foreign-entry");
    let path = temp.path().join("disk.qcow2");
    ops::create_qcow2(&path, 8 << 20, None, None).unwrap();
    qemu_img(&["snapshot", "-c", "x", path.to_str().unwrap()]);
    let mut disk = std::fs::read(&path).unwrap();
    let table = |disk: &[u8]| u64::from_be_bytes(disk[64..72].try_into().unwrap()) as usize;
    let start = table(&disk);
    // Nonzero icount, an unknown extension and non-UTF-8 ID and name.
    disk.resize(disk.len().max(start + 74), 0);
    disk[start + 36..start + 40].copy_from_slice(&32u32.to_be_bytes());
    disk[start + 56..start + 72].fill(0x47);
    disk[start + 72..start + 74].copy_from_slice(&[0xfe, 0xff]);
    let original = disk[start..start + 74].to_vec();
    std::fs::write(&path, disk).unwrap();
    for create in [true, false] {
        if create {
            ops::snapshot_create(&path, "local").unwrap();
        } else {
            ops::snapshot_delete(&path, "local").unwrap();
        }
        let disk = std::fs::read(&path).unwrap();
        let start = table(&disk);
        assert_eq!(&disk[start..start + 74], original);
        qemu_check(&path);
    }
}

#[test]
fn foreign_duplicate_snapshot_names_refuse_selection() {
    require_qemu_img!();
    let temp = tmpdir("duplicate-name");
    let path = temp.path().join("disk.qcow2");
    ops::create_qcow2(&path, 8 << 20, None, None).unwrap();
    for _ in 0..2 {
        qemu_img(&["snapshot", "-c", "x", path.to_str().unwrap()]);
    }
    let before = ops::snapshot_list(&path).unwrap();
    assert_eq!(before.len(), 2);
    for err in [
        ops::snapshot_apply(&path, "x").unwrap_err(),
        ops::snapshot_delete(&path, "x").unwrap_err(),
        ops::convert(&path, &temp.path().join("out"), Some("x"), None, None).unwrap_err(),
    ] {
        assert!(err.to_string().contains("ambiguous"), "{err}");
    }
    assert_eq!(ops::snapshot_list(&path).unwrap(), before);
    qemu_check(&path);
}

#[test]
fn a_name_wins_over_another_snapshots_id() {
    require_qemu_img!();
    let temp = tmpdir("snapshot-name-collision");
    let path = temp.path().join("disk.qcow2");
    let exported = temp.path().join("exported.qcow2");
    ops::create_qcow2(&path, 1024 * 1024, None, None).unwrap();
    let first = pattern(4096, 1);
    let second = pattern(4096, 2);
    write_pattern(&path, Format::Qcow2, 0, &first);
    qemu_img(&["snapshot", "-c", "2", &path.to_string_lossy()]);
    write_pattern(&path, Format::Qcow2, 0, &second);
    qemu_img(&["snapshot", "-c", "b", &path.to_string_lossy()]);

    let snapshots = ops::snapshot_list(&path).unwrap();
    assert_eq!(snapshots[0].name, "2");
    assert_eq!(snapshots[1].name, "b");
    assert_eq!(snapshots[1].id, "2");

    assert_eq!(ops::snapshot_apply(&path, "2").unwrap().name, "2");
    assert_eq!(&read_all(&path, Format::Qcow2)[..first.len()], &first);
    ops::convert(&path, &exported, Some("2"), None, None).unwrap();
    assert_eq!(&read_all(&exported, Format::Qcow2)[..first.len()], &first);

    ops::snapshot_delete(&path, "2").unwrap();
    assert!(matches!(
        ops::snapshot_apply(&path, "2"),
        Err(vmlab_disk::Error::SnapshotNotFound(_))
    ));
    assert!(matches!(
        ops::snapshot_delete(&path, "2"),
        Err(vmlab_disk::Error::SnapshotNotFound(_))
    ));
    let remaining = ops::snapshot_list(&path).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].name, "b");
    qemu_check(&path);
}

#[test]
fn a_digit_name_is_not_refused_for_an_unrelated_id() {
    let temp = tmpdir("snapshot-digit-name");
    let path = temp.path().join("disk.qcow2");
    ops::create_qcow2(&path, 1024 * 1024, None, None).unwrap();
    ops::snapshot_create(&path, "a").unwrap();
    ops::snapshot_create(&path, "b").unwrap();
    assert_eq!(ops::snapshot_list(&path).unwrap()[1].id, "2");

    ops::snapshot_create(&path, "2").unwrap();
    assert_eq!(ops::snapshot_list(&path).unwrap()[2].name, "2");
    assert!(ops::snapshot_create(&path, "2").is_err());
}

/// A snapshot with vmstate written by the crate is listed by
/// `qemu-img snapshot -l` with the right VM SIZE, reads back identically
/// after apply, and every step passes `qemu-img check`.
#[test]
fn s2_vmstate_round_trip() {
    require_qemu_img!();
    let temp = tmpdir("vmstate");
    let dir = temp.path();
    let path = dir.join("vm.qcow2");
    ops::create_qcow2(&path, 10 * 1024 * 1024, None, None).unwrap();
    let disk_data = pattern(4096, 5);
    write_pattern(&path, Format::Qcow2, 1_000_000, &disk_data);

    let state = pattern(3 * 1024 * 1024 + 12345, 0xee);
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        // Stream the state into the vmstate area in chunks, as the VMM will.
        for (i, chunk) in state.chunks(256 * 1024).enumerate() {
            img.write_vmstate((i * 256 * 1024) as u64, chunk).unwrap();
        }
        img.snapshot_create("online", state.len() as u64, 13_700_000_000_000)
            .unwrap();
        img.flush().unwrap();
    }
    qemu_check(&path);

    // qemu-img lists it with the right VM SIZE.
    let listing = stdout_of(&qemu_img(&["snapshot", "-l", &path.to_string_lossy()]));
    assert!(listing.contains("online"), "listing: {listing}");
    // qemu-img prints human sizes; ask it for exact bytes via info json.
    let info = stdout_of(&qemu_img(&[
        "info",
        "--output=json",
        &path.to_string_lossy(),
    ]));
    let json: serde_json::Value = serde_json::from_str(&info).unwrap();
    let snaps = json["snapshots"].as_array().unwrap();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0]["name"].as_str().unwrap(), "online");
    assert_eq!(
        snaps[0]["vm-state-size"].as_u64().unwrap(),
        state.len() as u64
    );

    // The vmstate area is punched out of the active layer after create, so
    // disk reads still work and a second snapshot does not carry stale state.
    assert_eq!(
        &read_all(&path, Format::Qcow2)[1_000_000..1_000_064],
        &disk_data[..64]
    );

    // Apply restores disk content and vmstate.
    let info: SnapshotInfo = ops::snapshot_apply(&path, "online").unwrap();
    assert_eq!(info.vm_state_size, state.len() as u64);
    qemu_check(&path);
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        let mut got = vec![0u8; state.len()];
        img.read_vmstate(0, &mut got).unwrap();
        assert_eq!(got, state);
    }

    // qemu-img can apply our vmstate snapshot too.
    qemu_img(&["snapshot", "-a", "online", &path.to_string_lossy()]);
    qemu_check(&path);
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        let mut got = vec![0u8; state.len()];
        img.read_vmstate(0, &mut got).unwrap();
        assert_eq!(got, state);
    }

    ops::snapshot_delete(&path, "online").unwrap();
    qemu_check(&path);
}

/// ops parity with qemu-img: info fields, linked clone content, rebase
/// (safe and unsafe), resize, convert (full, from a snapshot with a backing
/// file), commit.
#[test]
fn s2_ops_info_matches_qemu_img() {
    require_qemu_img!();
    let temp = tmpdir("ops-info");
    let dir = temp.path();
    let base = dir.join("base.qcow2");
    qemu_img(&["create", "-f", "qcow2", &base.to_string_lossy(), "16M"]);
    qemu_io(&["-c", "write -P 0x21 0 512k", &base.to_string_lossy()]);
    let top = dir.join("top.qcow2");
    ops::create_linked_clone(&base, &top).unwrap();
    write_pattern(&top, Format::Qcow2, 0, &[0x99u8; 4096]);
    ops::snapshot_create(&top, "snap").unwrap();

    let mine = ops::info(&top).unwrap();
    let theirs: serde_json::Value = serde_json::from_str(&stdout_of(&qemu_img(&[
        "info",
        "--output=json",
        &top.to_string_lossy(),
    ])))
    .unwrap();
    assert_eq!(mine.format, "qcow2");
    assert_eq!(mine.virtual_size, theirs["virtual-size"].as_u64().unwrap());
    assert_eq!(
        mine.backing_file.as_deref(),
        theirs["backing-filename"].as_str()
    );
    let q_full_backing = theirs["full-backing-filename"].as_str().map(str::to_string);
    assert_eq!(
        mine.full_backing_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        q_full_backing
    );
    assert_eq!(mine.chain.len(), 2, "chain includes base");
    assert_eq!(mine.chain[1].filename, base.canonicalize().unwrap());
    assert_eq!(mine.snapshots.len(), 1);
    assert_eq!(mine.snapshots[0].name, "snap");
    assert_eq!(
        mine.snapshots[0].vm_state_size,
        theirs["snapshots"][0]["vm-state-size"].as_u64().unwrap()
    );
}

#[test]
fn s2_ops_rebase() {
    require_qemu_img!();
    let temp = tmpdir("ops-rebase");
    let dir = temp.path();

    // Unsafe rebase rewrites the reference as given, relative stays relative.
    let base = dir.join("base.qcow2");
    qemu_img(&["create", "-f", "qcow2", &base.to_string_lossy(), "8M"]);
    qemu_io(&["-c", "write -P 0x41 0 256k", &base.to_string_lossy()]);
    let overlay = dir.join("overlay.qcow2");
    ops::create_linked_clone(&base, &overlay).unwrap();
    ops::rebase_unsafe(&overlay, "base.qcow2", Some("qcow2")).unwrap();
    let info = ops::info(&overlay).unwrap();
    assert_eq!(info.backing_file.as_deref(), Some("base.qcow2"));
    let theirs: serde_json::Value = serde_json::from_str(&stdout_of(&qemu_img(&[
        "info",
        "--output=json",
        &overlay.to_string_lossy(),
    ])))
    .unwrap();
    assert_eq!(theirs["backing-filename"].as_str().unwrap(), "base.qcow2");
    // Content still reads through the relative reference.
    assert!(
        read_all(&overlay, Format::Qcow2)[..4096]
            .iter()
            .all(|&b| b == 0x41)
    );
    qemu_check(&overlay);

    // Like `qemu-img rebase -u`, an unsafe rebase needs no old backing
    // file: an overlay naming one that is gone is rebound all the same.
    let orphan = dir.join("orphan.qcow2");
    ops::create_linked_clone(&base, &orphan).unwrap();
    ops::rebase_unsafe(&orphan, "gone.qcow2", Some("qcow2")).unwrap();
    let theirs_orphan = dir.join("theirs-orphan.qcow2");
    std::fs::copy(&orphan, &theirs_orphan).unwrap();
    ops::rebase_unsafe(&orphan, "base.qcow2", Some("qcow2")).unwrap();
    qemu_img(&[
        "rebase",
        "-u",
        "-F",
        "qcow2",
        "-b",
        "base.qcow2",
        &theirs_orphan.to_string_lossy(),
    ]);
    for image in [&orphan, &theirs_orphan] {
        assert_eq!(
            ops::info(image).unwrap().backing_file.as_deref(),
            Some("base.qcow2")
        );
        assert!(
            read_all(image, Format::Qcow2)[..4096]
                .iter()
                .all(|&b| b == 0x41)
        );
        qemu_check(image);
    }

    // Safe rebase onto a different base keeps the visible content.
    let base2 = dir.join("base2.qcow2");
    std::fs::copy(&base, &base2).unwrap();
    qemu_io(&["-c", "write -P 0x42 128k 64k", &base2.to_string_lossy()]);
    let before = read_all(&overlay, Format::Qcow2);
    ops::rebase_safe(&overlay, Path::new("base2.qcow2"), Some("qcow2")).unwrap();
    let after = read_all(&overlay, Format::Qcow2);
    assert_eq!(before, after, "safe rebase changed visible content");
    // Only the differing cluster was written into the overlay: 128k..192k.
    let info = ops::info(&overlay).unwrap();
    assert_eq!(info.backing_file.as_deref(), Some("base2.qcow2"));
    assert_eq!(
        info.full_backing_file.as_deref(),
        Some(base2.canonicalize().unwrap().as_path())
    );
    qemu_check(&overlay);
}

#[test]
fn grow_refuses_a_snapshot_without_a_disk_size() {
    let temp = tmpdir("grow-old-snapshot");
    let path = temp.path().join("disk.qcow2");
    let size = 8 << 20;
    {
        let mut image = Qcow2Image::create(&path, size, 16, None).unwrap();
        image.write_vmstate(0, &[0x77; 512]).unwrap();
        image.snapshot_create("a", 512, 0).unwrap();
        image.flush().unwrap();
    }
    // Keep only the vmstate size in the extra data, as in an old snapshot.
    let mut disk = std::fs::read(&path).unwrap();
    let table = u64::from_be_bytes(disk[64..72].try_into().unwrap()) as usize;
    let entry = &mut disk[table..];
    let extra = u32::from_be_bytes(entry[36..40].try_into().unwrap()) as usize;
    entry.copy_within(40 + extra..42 + extra, 48); // ID "1" and name "a"
    entry[36..40].copy_from_slice(&8u32.to_be_bytes());
    std::fs::write(&path, &disk).unwrap();

    ops::resize(&path, size).unwrap();
    let err = ops::resize(&path, 1 << 30).unwrap_err();
    assert!(err.to_string().contains("snapshot"), "{err}");
    assert!(std::fs::read(&path).unwrap() == disk);
    assert_eq!(ops::snapshot_apply(&path, "a").unwrap().vm_state_size, 512);
    // Current qemu-img check rejects the legacy entry itself as incomplete.
    // Once it is removed, growth is safe and the image must pass check.
    ops::snapshot_delete(&path, "a").unwrap();
    ops::resize(&path, 1 << 30).unwrap();
    if qemu_img_available() {
        qemu_check(&path);
    }
}

#[test]
fn grow_clears_the_copied_tail_after_rebase() {
    let temp = tmpdir("grow-rebase");
    let long = temp.path().join("long.raw");
    let short = temp.path().join("short.raw");
    let path = temp.path().join("overlay.qcow2");
    std::fs::write(&long, [0x55; 4096]).unwrap();
    std::fs::write(&short, [0; 1024]).unwrap();
    ops::create_qcow2(&path, 1024, Some(&long), Some("raw")).unwrap();
    // A partial write copies the whole backing cluster into the overlay.
    write_pattern(&path, Format::Qcow2, 0, &[0x33; 512]);
    ops::rebase_safe(&path, &short, Some("raw")).unwrap();
    ops::resize(&path, 4096).unwrap();
    let bytes = read_all(&path, Format::Qcow2);
    assert_eq!(&bytes[..512], &[0x33; 512]);
    assert_eq!(&bytes[512..1024], &[0x55; 512]);
    assert!(bytes[1024..].iter().all(|&b| b == 0));
    if qemu_img_available() {
        qemu_check(&path);
    }
}

#[test]
fn s2_ops_resize_and_convert() {
    require_qemu_img!();
    let temp = tmpdir("ops-resize-convert");
    let dir = temp.path();
    let img = dir.join("r.qcow2");
    ops::create_qcow2(&img, 4 * 1024 * 1024, None, None).unwrap();
    write_pattern(&img, Format::Qcow2, 0, &[1, 2, 3, 4]);

    ops::resize(&img, 12 * 1024 * 1024).unwrap();
    let info = ops::info(&img).unwrap();
    assert_eq!(info.virtual_size, 12 * 1024 * 1024);
    qemu_check(&img);
    // The grown region is writable and zero.
    write_pattern(&img, Format::Qcow2, 8 * 1024 * 1024, &[7u8; 512]);
    let mut tail = [0u8; 512];
    vmlab_disk::open(&img, Format::Qcow2, true)
        .unwrap()
        .read_at(8 * 1024 * 1024, &mut tail)
        .unwrap();
    assert_eq!(tail, [7u8; 512]);
    qemu_check(&img);

    // Full convert from raw matches the source exactly.
    let raw = dir.join("src.raw");
    std::fs::write(&raw, pattern(6 * 1024 * 1024, 3)).unwrap();
    let conv = dir.join("conv.qcow2");
    ops::convert(&raw, &conv, None, None, None).unwrap();
    qemu_img(&["compare", &conv.to_string_lossy(), &raw.to_string_lossy()]);
    qemu_check(&conv);
}

/// `convert -l snapshot.name=… -B backing`: the dest holds only the delta
/// and matches what qemu-img's own export produces.
#[test]
fn s2_ops_convert_snapshot_with_backing() {
    require_qemu_img!();
    let temp = tmpdir("ops-export");
    let dir = temp.path();
    let base = dir.join("base.qcow2");
    qemu_img(&["create", "-f", "qcow2", &base.to_string_lossy(), "16M"]);
    qemu_io(&["-c", "write -P 0x50 0 1M", &base.to_string_lossy()]);

    let src = dir.join("src.qcow2");
    ops::create_linked_clone(&base, &src).unwrap();
    write_pattern(&src, Format::Qcow2, 2 * 1024 * 1024, &[0xau8; 300_000]);
    qemu_check(&src);
    ops::snapshot_create(&src, "point").unwrap();
    // Post-snapshot changes must not appear in the export.
    write_pattern(&src, Format::Qcow2, 2 * 1024 * 1024, &[0xbu8; 300_000]);
    write_pattern(&src, Format::Qcow2, 3 * 1024 * 1024, &[0xcu8; 100_000]);

    // Export via the crate; export via qemu-img; both must read the same.
    let mine = dir.join("mine.qcow2");
    ops::convert(&src, &mine, Some("point"), Some(&base), Some("qcow2")).unwrap();
    let theirs = dir.join("theirs.qcow2");
    qemu_img(&[
        "convert",
        "-O",
        "qcow2",
        "-l",
        "snapshot.name=point",
        "-B",
        &base.to_string_lossy(),
        "-F",
        "qcow2",
        &src.to_string_lossy(),
        &theirs.to_string_lossy(),
    ]);
    qemu_img(&[
        "compare",
        &mine.to_string_lossy(),
        &theirs.to_string_lossy(),
    ]);
    qemu_check(&mine);

    // And the exported view has the snapshot's content, not the later writes.
    let content = read_all(&mine, Format::Qcow2);
    assert!(content[..1024 * 1024].iter().all(|&b| b == 0x50)); // base through
    assert!(
        content[2 * 1024 * 1024..2 * 1024 * 1024 + 300_000]
            .iter()
            .all(|&b| b == 0x0a)
    ); // snapshot-time delta
    assert!(
        content[3 * 1024 * 1024..3 * 1024 * 1024 + 100_000]
            .iter()
            .all(|&b| b == 0)
    ); // post-snapshot write absent
    let info = ops::info(&mine).unwrap();
    assert_eq!(
        info.full_backing_file.as_deref(),
        Some(base.canonicalize().unwrap().as_path())
    );
}

#[test]
fn s2_overlay_and_commit_preserve_sparse_zero_clusters() {
    require_qemu_img!();
    let dir = tmpdir("sparse-zero");
    let raw = dir.path().join("raw");
    let base = dir.path().join("base");
    let top = dir.path().join("top");
    let export = dir.path().join("export");
    let mut expected = vec![0x41; 1 << 20];
    std::fs::write(&raw, &expected).unwrap();
    ops::create_linked_clone(&raw, &base).unwrap();
    write_pattern(&base, Format::Qcow2, 65536, &[0x42; 65536]);
    ops::snapshot_create(&base, "before").unwrap();
    // Two source clusters fit each destination cluster. The first zero
    // covers only half a cluster and must leave its neighbour intact.
    Qcow2Image::create(&top, 1 << 20, 15, Some((&base, Some("qcow2")))).unwrap();
    qemu_io(&["-c", "write -z 32k 480k", top.to_str().unwrap()]);
    expected[32768..524288].fill(0);

    ops::convert(&top, &export, None, Some(&base), Some("qcow2")).unwrap();
    for image in [&export, &base] {
        if image == &base {
            ops::commit(&top).unwrap();
        }
        qemu_check(image);
        assert!(read_all(image, Format::Qcow2) == expected);
        let map: serde_json::Value = serde_json::from_slice(
            &qemu_img(&["map", "--output=json", image.to_str().unwrap()]).stdout,
        )
        .unwrap();
        let zero = &map[1];
        assert_eq!(zero["start"], 65536);
        assert_eq!(zero["length"], 7 * 65536);
        assert_eq!(zero["depth"], 0);
        assert_eq!(zero["zero"], true);
        assert_eq!(zero["data"], false);
    }
    ops::snapshot_apply(&base, "before").unwrap();
    assert_eq!(
        &read_all(&base, Format::Qcow2)[65536..131072],
        &[0x42; 65536]
    );
}

/// `commit`: the top's active layer lands in its backing and the top is
/// left exactly as it was (`qemu-img commit -d` semantics).
#[test]
fn s2_ops_commit() {
    require_qemu_img!();
    let temp = tmpdir("ops-commit");
    let dir = temp.path();
    let base = dir.join("base.qcow2");
    qemu_img(&["create", "-f", "qcow2", &base.to_string_lossy(), "16M"]);
    qemu_io(&["-c", "write -P 0x60 0 512k", &base.to_string_lossy()]);
    let before_base = read_all(&base, Format::Qcow2);

    let top = dir.join("top.qcow2");
    ops::create_linked_clone(&base, &top).unwrap();
    write_pattern(&top, Format::Qcow2, 2 * 1024 * 1024, &[0xdu8; 200_000]);
    let before_top = read_all(&top, Format::Qcow2);

    ops::commit(&top).unwrap();

    let after_base = read_all(&base, Format::Qcow2);
    assert_eq!(&after_base[..512 * 1024], &before_base[..512 * 1024]);
    assert!(
        after_base[2 * 1024 * 1024..2 * 1024 * 1024 + 200_000]
            .iter()
            .all(|&b| b == 0x0d)
    );
    // The top is untouched.
    assert_eq!(read_all(&top, Format::Qcow2), before_top);
    qemu_check(&base);
    qemu_check(&top);

    // And the whole chain still reads consistently.
    qemu_img(&["compare", &top.to_string_lossy(), &base.to_string_lossy()]);
}

/// F11a: the source opens and the first MiB copies before a late read fails.
#[test]
fn convert_read_failure_never_publishes_partial_output() {
    require_qemu_img!();
    let temp = tmpdir("convert-read-error");
    let raw = temp.path().join("input.raw");
    let src = temp.path().join("source.qcow2");
    let dest = temp.path().join("existing.qcow2");
    let fresh = temp.path().join("fresh.qcow2");
    std::fs::write(&raw, vec![42; 2 << 20]).unwrap();
    qemu_img(&[
        "convert",
        "-O",
        "qcow2",
        &raw.to_string_lossy(),
        &src.to_string_lossy(),
    ]);
    std::fs::copy(&src, &dest).unwrap();
    let original = std::fs::read(&dest).unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&src).unwrap();
    file.set_len(file.metadata().unwrap().len() - 512).unwrap();
    let mut image = Qcow2Image::open(&src, true).unwrap();
    image.read_at(0, &mut vec![0; 1 << 20]).unwrap();
    assert!(image.read_at((2 << 20) - 512, &mut [0; 512]).is_err());

    for path in [&dest, &fresh] {
        assert!(ops::convert(&src, path, None, None, None).is_err());
        assert!(std::fs::read(&dest).unwrap() == original);
        assert!(!fresh.exists());
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 3);
    }
    qemu_check(&dest);
}

const PARTIAL_CLUSTER_START: u64 = 1024 * 1024;
const PARTIAL_CLUSTER_SIZE: u64 = PARTIAL_CLUSTER_START + 512;

/// Review vmlab-disk-2 F18: `qemu-img convert` rounds a raw source up to a
/// whole sector and fills the rest with zeros. QEMU reads a header size
/// rounded down, so an image of the byte count loses the last part.
#[test]
fn convert_of_a_raw_file_with_a_partial_last_sector() {
    require_qemu_img!();
    let temp = tmpdir("convert-partial-sector");
    let raw = temp.path().join("odd.raw");
    let ours = temp.path().join("ours.qcow2");
    let theirs = temp.path().join("theirs.qcow2");
    let back = temp.path().join("back.raw");
    std::fs::write(&raw, vec![b'U'; 1000]).unwrap();
    let mut expected = vec![b'U'; 1000];
    expected.resize(1024, 0);

    ops::convert(&raw, &ours, None, None, None).unwrap();

    qemu_check(&ours);
    assert_eq!(ops::info(&ours).unwrap().virtual_size, 1024);
    qemu_img(&[
        "convert",
        "-f",
        "qcow2",
        "-O",
        "raw",
        &ours.to_string_lossy(),
        &back.to_string_lossy(),
    ]);
    assert_eq!(std::fs::read(&back).unwrap(), expected);
    assert_eq!(read_all(&ours, Format::Qcow2), expected);

    // `qemu-img convert` of the same source gives the same disk.
    qemu_img(&[
        "convert",
        "-f",
        "raw",
        "-O",
        "qcow2",
        &raw.to_string_lossy(),
        &theirs.to_string_lossy(),
    ]);
    assert_eq!(read_all(&theirs, Format::Qcow2), expected);

    // `create` rounds the same way as `qemu-img create`.
    let made = temp.path().join("made.qcow2");
    let made_by_qemu = temp.path().join("made-by-qemu.qcow2");
    ops::create_qcow2(&made, 1000, None, None).unwrap();
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        &made_by_qemu.to_string_lossy(),
        "1000",
    ]);
    assert_eq!(ops::info(&made).unwrap().virtual_size, 1024);
    assert_eq!(ops::info(&made_by_qemu).unwrap().virtual_size, 1024);
}

#[test]
fn convert_with_backing_of_an_image_with_a_partial_last_cluster() {
    require_qemu_img!();
    let temp = tmpdir("convert-partial");
    let raw = temp.path().join("src.raw");
    let base = temp.path().join("base.qcow2");
    let dest = temp.path().join("dest.qcow2");
    std::fs::write(&raw, vec![b'U'; PARTIAL_CLUSTER_SIZE as usize]).unwrap();
    ops::convert(&raw, &base, None, None, None).unwrap();

    ops::convert(&base, &dest, None, Some(&base), Some("qcow2")).unwrap();

    qemu_check(&dest);
    qemu_img(&[
        "compare",
        "-s",
        "-f",
        "qcow2",
        "-F",
        "qcow2",
        &base.to_string_lossy(),
        &dest.to_string_lossy(),
    ]);
}

#[test]
fn commit_of_an_image_with_a_partial_last_cluster() {
    require_qemu_img!();
    let temp = tmpdir("commit-partial");
    let base = temp.path().join("base.qcow2");
    ops::create_qcow2(&base, PARTIAL_CLUSTER_SIZE, None, None).unwrap();
    check_commit_partial_cluster(temp.path(), &base, Format::Qcow2, "qcow2");
}

#[test]
fn commit_grows_a_shorter_backing_image() {
    require_qemu_img!();
    for (format, name) in [(Format::Raw, "raw"), (Format::Qcow2, "qcow2")] {
        let temp = tmpdir("commit-grow");
        let base = temp.path().join("base");
        match format {
            Format::Raw => std::fs::File::create(&base)
                .unwrap()
                .set_len(PARTIAL_CLUSTER_START)
                .unwrap(),
            Format::Qcow2 => {
                ops::create_qcow2(&base, PARTIAL_CLUSTER_START, None, None).unwrap();
            }
        }
        check_commit_partial_cluster(temp.path(), &base, format, name);
    }
}

fn check_commit_partial_cluster(dir: &Path, base: &Path, format: Format, format_name: &str) {
    let top = dir.join("top.qcow2");
    ops::create_qcow2(&top, PARTIAL_CLUSTER_SIZE, Some(base), Some(format_name)).unwrap();
    write_pattern(&top, Format::Qcow2, PARTIAL_CLUSTER_START, &[0xd]);
    let before = std::fs::read(&top).unwrap();

    ops::commit(&top).unwrap();

    assert_eq!(
        vmlab_disk::open(base, format, true).unwrap().size(),
        PARTIAL_CLUSTER_SIZE
    );
    assert_eq!(std::fs::read(&top).unwrap(), before);
    if format == Format::Qcow2 {
        qemu_check(base);
    }
    qemu_img(&[
        "compare",
        "-f",
        "qcow2",
        "-F",
        format_name,
        &top.to_string_lossy(),
        &base.to_string_lossy(),
    ]);
}

/// Read-only opens never modify the image.
#[test]
fn s2_read_only_never_modifies() {
    require_qemu_img!();
    let temp = tmpdir("ro");
    let dir = temp.path();
    let path = dir.join("ro.qcow2");
    ops::create_qcow2(&path, 8 * 1024 * 1024, None, None).unwrap();
    write_pattern(&path, Format::Qcow2, 0, &[3u8; 4096]);
    ops::snapshot_create(&path, "s").unwrap();
    let before = std::fs::read(&path).unwrap();

    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        assert!(img.read_only());
        let mut buf = vec![0u8; 8 * 1024 * 1024];
        img.read_at(0, &mut buf).unwrap();
        assert!(matches!(
            img.write_at(0, &[1]),
            Err(vmlab_disk::Error::ReadOnly)
        ));
        assert!(!img.snapshots().unwrap().is_empty());
        let mut out = vec![0u8; 128];
        img.read_vmstate(0, &mut out).unwrap(); // empty area reads zeros
        assert!(out.iter().all(|&b| b == 0));
    }
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "read-only open wrote"
    );
}

/// Discard frees clusters, reads as zeros (or backing), and keeps the image
/// checkable.
#[test]
fn s2_subcluster_discard_preserves_neighboring_metadata() {
    require_qemu_img!();
    let temp = tmpdir("partial-discard");
    let path = temp.path().join("active.qcow2");
    let reference = temp.path().join("qemu.qcow2");
    ops::create_qcow2(&path, 1 << 20, None, None).unwrap();
    write_pattern(&path, Format::Qcow2, 0, &vec![0x77; 1 << 20]);
    std::fs::copy(&path, &reference).unwrap();
    run(
        QEMU_IO,
        &[
            "-f",
            "qcow2",
            "-c",
            "discard 512 512",
            reference.to_str().unwrap(),
        ],
    );
    {
        let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        image.discard(512, 512).unwrap();
        image.flush().unwrap();
    }
    let actual = read_all(&path, Format::Qcow2);
    assert!(actual[..512].iter().all(|b| *b == 0x77));
    assert!(actual[1024..].iter().all(|b| *b == 0x77));
    assert_eq!(actual, read_all(&reference, Format::Qcow2));
    qemu_check(&path);
}

/// Review vmlab-disk F1 (#542). QEMU zeroes an allocated cluster in place:
/// the L2 entry keeps its host offset and gets the zero flag. A write to
/// such a cluster must clear the flag, and the old bytes of the host cluster
/// must not come back around a partial write.
#[test]
fn a_write_to_a_cluster_qemu_zeroed_in_place_reads_back() {
    require_qemu_img!();
    let temp = tmpdir("zero-in-place");
    let path = temp.path().join("z.qcow2");
    let raw = temp.path().join("z.raw");
    let cluster = 64 * 1024;
    qemu_img(&["create", "-f", "qcow2", path.to_str().unwrap(), "1M"]);
    qemu_io(&[
        "-f",
        "qcow2",
        "-c",
        "write -P 0x11 0 128k",
        "-c",
        "write -z 0 128k",
        path.to_str().unwrap(),
    ]);
    {
        let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        // A partial write to the first cluster, a whole-cluster write to
        // the second.
        image.write_at(512, &[0xaa; 512]).unwrap();
        image
            .write_at(cluster as u64, &vec![0xbb; cluster])
            .unwrap();
        image.flush().unwrap();
    }
    let mut expected = vec![0u8; 1 << 20];
    expected[512..1024].fill(0xaa);
    expected[cluster..2 * cluster].fill(0xbb);
    let actual = read_all(&path, Format::Qcow2);
    assert!(
        actual == expected,
        "the crate reads back something else: {:02x?} at 512, {:02x?} at 64k, {:02x?} at 0",
        &actual[512..520],
        &actual[cluster..cluster + 8],
        &actual[..8],
    );
    qemu_img(&[
        "convert",
        "-f",
        "qcow2",
        "-O",
        "raw",
        path.to_str().unwrap(),
        raw.to_str().unwrap(),
    ]);
    assert!(
        std::fs::read(&raw).unwrap() == expected,
        "qemu-img reads back something else than the crate"
    );
    qemu_check(&path);
}

/// F7 of docs/reviews/vmlab-disk.md: QEMU writes only the compressed bytes,
/// so a compressed cluster that is the last thing in the file can end inside
/// its last sector. The missing bytes of that sector read as zeros.
#[test]
fn a_compressed_cluster_at_the_end_of_the_file_reads() {
    require_qemu_img!();
    let temp = tmpdir("compressed-at-end");
    let path = temp.path().join("b.qcow2");
    let cluster = 64 * 1024;
    qemu_img(&["create", "-f", "qcow2", path.to_str().unwrap(), "64M"]);
    qemu_io(&[
        "-f",
        "qcow2",
        "-c",
        "write -c -P 3 0 64k",
        path.to_str().unwrap(),
    ]);
    let len = std::fs::metadata(&path).unwrap().len();
    assert_ne!(
        len % 512,
        0,
        "the file must end inside a sector, it is {len} bytes"
    );
    let mut image = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
    let mut buf = vec![0u8; cluster];
    image.read_at(0, &mut buf).unwrap();
    assert!(
        buf.iter().all(|&b| b == 3),
        "the cluster does not read as 0x03"
    );
}

/// Text like `base64 /dev/urandom`: it compresses to about three quarters,
/// so the compressed clusters start at many sector offsets.
fn base64_like(len: usize, seed: u64) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ALPHABET[(x >> 32) as usize & 63]
        })
        .collect()
}

/// F3 of docs/reviews/vmlab-disk.md: the refcount range of a compressed
/// cluster ends at the end of its last sector, so overwriting every cluster
/// of a `qemu-img convert -c` image takes no reference from a neighbour.
#[test]
fn overwriting_a_qemu_compressed_image_keeps_refcounts() {
    require_qemu_img!();
    let temp = tmpdir("compressed-refcounts");
    let dir = temp.path();
    let size = 64 << 20;
    let cluster = 64 << 10;
    let src = dir.join("src.raw");
    std::fs::write(&src, base64_like(size, 0x5eed)).unwrap();
    let written = base64_like(size, 0xf00d);
    let expected = dir.join("expected.raw");
    std::fs::write(&expected, &written).unwrap();
    for compat in ["1.1", "0.10"] {
        let path = dir.join(format!("c-{compat}.qcow2"));
        qemu_img(&[
            "convert",
            "-c",
            "-f",
            "raw",
            "-O",
            "qcow2",
            "-o",
            &format!("compat={compat}"),
            src.to_str().unwrap(),
            path.to_str().unwrap(),
        ]);
        {
            let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
            for offset in (0..size).step_by(cluster) {
                image
                    .write_at(offset as u64, &written[offset..offset + cluster])
                    .unwrap_or_else(|e| panic!("compat {compat}: write at {offset}: {e}"));
            }
            image.flush().unwrap();
        }
        qemu_check(&path);
        qemu_img(&[
            "compare",
            "-f",
            "qcow2",
            "-F",
            "raw",
            path.to_str().unwrap(),
            expected.to_str().unwrap(),
        ]);
    }
}

#[test]
fn s2_discard_and_zero_semantics() {
    require_qemu_img!();
    let temp = tmpdir("discard");
    let dir = temp.path();
    let path = dir.join("d.qcow2");
    ops::create_qcow2(&path, 8 * 1024 * 1024, None, None).unwrap();
    write_pattern(&path, Format::Qcow2, 0, &[0x77u8; 1024 * 1024]);
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        img.discard(128 * 1024, 256 * 1024).unwrap();
        img.flush().unwrap();
    }
    qemu_check(&path);
    let content = read_all(&path, Format::Qcow2);
    assert!(content[..128 * 1024].iter().all(|&b| b == 0x77));
    assert!(content[128 * 1024..384 * 1024].iter().all(|&b| b == 0));
    assert!(content[384 * 1024..1024 * 1024].iter().all(|&b| b == 0x77));
}

#[test]
fn s2_partial_discard_preserves_adjacent_filesystem_blocks() {
    require_qemu_img!();
    let temp = tmpdir("partial-discard");
    let disk = temp.path().join("disk.qcow2");
    let expected = temp.path().join("expected.raw");
    let data = vec![0x5a; 3 * 65536];
    std::fs::write(&expected, &data).unwrap();
    ops::create_qcow2(&disk, data.len() as u64, None, None).unwrap();
    let mut image = vmlab_disk::open(&disk, Format::Qcow2, false).unwrap();
    image.write_at(0, &data).unwrap();
    image.snapshot_create("before-trim", 0, 0).unwrap();
    // ext4 frees 4 KiB blocks, smaller than the image's 64 KiB clusters.
    // A discard hint may be ignored, but may never erase neighbouring blocks.
    for (offset, length) in [
        (0, 4096),
        (4096, 4096),
        (65536 - 4096, 8192),
        (131072, 0),
        (data.len() as u64 - 4096, 4096),
    ] {
        image.discard(offset, length).unwrap();
        let mut actual = vec![0; data.len()];
        image.read_at(0, &mut actual).unwrap();
        assert!(
            actual[..offset as usize] == data[..offset as usize],
            "discard damaged bytes before {offset}"
        );
        assert!(
            actual[(offset + length) as usize..] == data[(offset + length) as usize..],
            "discard damaged bytes after {}",
            offset + length
        );
    }
    image.flush().unwrap();
    drop(image);
    qemu_check(&disk);
    // The conservative implementation keeps partially covered clusters.
    qemu_img(&[
        "compare",
        "-f",
        "qcow2",
        "-F",
        "raw",
        &disk.to_string_lossy(),
        &expected.to_string_lossy(),
    ]);
    {
        let mut image = vmlab_disk::open(&disk, Format::Qcow2, false).unwrap();
        image.discard(4096, 2 * 65536).unwrap();
        image.flush().unwrap();
    }
    let mut trimmed = data.clone();
    trimmed[65536..131072].fill(0);
    std::fs::write(&expected, trimmed).unwrap();
    qemu_img(&[
        "compare",
        "-f",
        "qcow2",
        "-F",
        "raw",
        &disk.to_string_lossy(),
        &expected.to_string_lossy(),
    ]);
    ops::snapshot_apply(&disk, "before-trim").unwrap();
    assert_eq!(read_all(&disk, Format::Qcow2), data);
    qemu_check(&disk);
}

#[test]
fn an_online_snapshot_of_a_version_2_image_writes_no_zero_flag() {
    require_qemu_img!();
    let temp = tmpdir("v2-online-snapshot");
    let path = temp.path().join("disk.qcow2");
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-o",
        "compat=0.10,cluster_size=65536",
        path.to_str().unwrap(),
        "1M",
    ]);
    let state = [0x77; 4096];
    let mut image = Qcow2Image::open(&path, false).unwrap();
    image.write_vmstate(0, &state).unwrap();
    image.snapshot_create("s", state.len() as u64, 0).unwrap();
    image.flush().unwrap();
    drop(image);

    let bytes = std::fs::read(&path).unwrap();
    let l1_offset = u64::from_be_bytes(bytes[40..48].try_into().unwrap()) as usize;
    // The 1 MiB disk fits in L1 entry 0. Entry 1 maps the vmstate area.
    let vmstate_l1 = u64::from_be_bytes(bytes[l1_offset + 8..l1_offset + 16].try_into().unwrap());
    let l2_offset = (vmstate_l1 & 0x00ff_ffff_ffff_fe00) as usize;
    assert_ne!(l2_offset, 0);
    for (index, entry) in bytes[l2_offset..l2_offset + 65536]
        .as_chunks::<8>()
        .0
        .iter()
        .enumerate()
    {
        assert_eq!(u64::from_be_bytes(*entry) & 1, 0, "L2 entry {index}");
    }

    let mut image = Qcow2Image::open(&path, false).unwrap();
    image.snapshot_apply("s").unwrap();
    let mut restored = [0; 4096];
    image.read_vmstate(0, &mut restored).unwrap();
    assert_eq!(restored, state);
}

#[test]
fn applying_a_snapshot_from_before_a_large_grow_leaks_nothing() {
    require_qemu_img!();
    let temp = tmpdir("snapshot-shorter-l1");
    let path = temp.path().join("disk.qcow2");
    let mut image = Qcow2Image::create(&path, 1 << 20, 16, None).unwrap();
    image.write_at(0, &[0x77; 4096]).unwrap();
    image.snapshot_create("s", 0, 0).unwrap();
    // At 64 KiB per cluster, 8 TiB needs two L1 clusters.
    image.resize_grow(8 << 40).unwrap();
    image.snapshot_apply("s").unwrap();
    assert_eq!(image.size(), 1 << 20);
    image.flush().unwrap();
    drop(image);
    qemu_check(&path);
}

#[test]
fn s2_new_snapshots_release_applied_vmstate_beyond_their_stream() {
    require_qemu_img!();
    let temp = tmpdir("vmstate-tail");
    let path = temp.path().join("disk.qcow2");
    // With 512-byte clusters each L2 covers 32 KiB. Leave stale data in
    // both the last partially used table and the next, shared table.
    let large = vec![0x77; 40 * 1024];
    let mut image = Qcow2Image::create(&path, 1 << 20, 9, None).unwrap();
    image.write_vmstate(0, &large).unwrap();
    image
        .snapshot_create("large", large.len() as u64, 0)
        .unwrap();
    drop(image);

    for (name, len) in [("short", 513usize), ("offline", 0)] {
        ops::snapshot_apply(&path, "large").unwrap();
        let mut image = Qcow2Image::open(&path, false).unwrap();
        let mut state = vec![0; large.len()];
        image.read_vmstate(0, &mut state).unwrap();
        assert_eq!(state, large);
        let new_state = vec![0x33; len];
        if len > 0 {
            image.write_vmstate(0, &new_state).unwrap();
        }
        image.snapshot_create(name, len as u64, 0).unwrap();
        image.read_vmstate(0, &mut state).unwrap();
        assert!(state.iter().all(|&b| b == 0), "{name} active layer");
        drop(image);
        qemu_check(&path);

        let mut image = Qcow2Image::open(&path, false).unwrap();
        image.snapshot_apply(name).unwrap();
        image.read_vmstate(0, &mut state).unwrap();
        assert_eq!(&state[..len], new_state);
        let tail = &state[len.next_multiple_of(512)..];
        assert!(tail.iter().all(|&b| b == 0), "{name} snapshot");
    }
    ops::snapshot_delete(&path, "large").unwrap();
    qemu_check(&path);
}

/// Snapshot lifecycle churn: create/apply/delete interleaved, with vmstate
/// of varying sizes, leaves a checkable image every time (mirrors what the
/// VMM does across a machine's life).
#[test]
fn s2_snapshot_churn() {
    require_qemu_img!();
    let temp = tmpdir("churn");
    let dir = temp.path();
    let path = dir.join("c.qcow2");
    ops::create_qcow2(&path, 64 * 1024 * 1024, None, None).unwrap();
    write_pattern(&path, Format::Qcow2, 7 * 1024 * 1024, &pattern(100_000, 4));

    let mut states = Vec::new();
    for round in 0..4u8 {
        let state = pattern(400_000 + round as usize * 100_000, round);
        {
            let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
            img.write_vmstate(0, &state).unwrap();
            img.snapshot_create(&format!("s{round}"), state.len() as u64, 0)
                .unwrap();
            // disk keeps moving between snapshots
            img.write_at(1024 * 1024 * (round as u64 + 1), &[round; 4096])
                .unwrap();
            img.flush().unwrap();
        }
        qemu_check(&path);
        states.push(state);
    }

    // Apply each snapshot in reverse order; vmstate and disk revert.
    for round in (0..4u8).rev() {
        let info = ops::snapshot_apply(&path, &format!("s{round}")).unwrap();
        assert_eq!(info.vm_state_size, states[round as usize].len() as u64);
        let mut img = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        let mut got = vec![0u8; states[round as usize].len()];
        img.read_vmstate(0, &mut got).unwrap();
        assert_eq!(got, states[round as usize]);
        let disk = read_all(&path, Format::Qcow2);
        assert_eq!(
            &disk[7 * 1024 * 1024..7 * 1024 * 1024 + 16],
            &pattern(100_000, 4)[..16]
        );
        if round > 0 {
            // writes from later rounds are gone
            assert!(
                disk[1024 * 1024 * (round as usize + 1)..][..4096]
                    .iter()
                    .all(|&b| b == 0)
            );
        }
    }
    qemu_check(&path);

    // Delete all, one by one; each step stays checkable.
    for round in 0..4u8 {
        ops::snapshot_delete(&path, &format!("s{round}")).unwrap();
        qemu_check(&path);
    }
}

/// A 16 MiB write/read at an unaligned offset preserves the data and
/// leaves a valid qcow2 image.
#[test]
fn s2_large_unaligned_io() {
    require_qemu_img!();
    let temp = tmpdir("large");
    let dir = temp.path();
    let path = dir.join("l.qcow2");
    ops::create_qcow2(&path, 32 * 1024 * 1024, None, None).unwrap();
    let data = pattern(16 * 1024 * 1024, 21);
    write_pattern(&path, Format::Qcow2, 123_457, &data);
    let mut got = vec![0u8; data.len()];
    vmlab_disk::open(&path, Format::Qcow2, true)
        .unwrap()
        .read_at(123_457, &mut got)
        .unwrap();
    assert_eq!(got, data);
    qemu_check(&path);
    let _ = std::io::stdout().flush();
}

/// Deterministic per-chunk pattern used by `vmlab-disk bench` (kept in
/// sync with `bench_fill` in src/bin/vmlab-disk.rs).
fn bench_fill(buf: &mut [u8], chunk_index: u64, seed: u8) {
    let mut x = seed.wrapping_add((chunk_index % 251) as u8);
    for b in buf.iter_mut() {
        x = x.wrapping_mul(31).wrapping_add(17);
        *b = x;
    }
}

#[test]
fn s2_snapshot_apply_then_write_same_handle() {
    require_qemu_img!();
    let temp = tmpdir("apply-write");
    let dir = temp.path();
    let path = dir.join("disk.qcow2");
    let amount = 4 * 1024 * 1024;
    ops::create_qcow2(&path, amount as u64, None, None).unwrap();
    let original = vec![0x31; amount];
    let changed = vec![0x72; amount];
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        img.write_at(0, &original).unwrap();
        img.write_vmstate(0, &vec![0x55; 128 * 1024]).unwrap();
        img.snapshot_create("saved", 128 * 1024, 0).unwrap();
        img.write_at(0, &changed).unwrap();
        img.snapshot_apply("saved").unwrap();
        qemu_check(&path);
        let mut vmstate = vec![0; 128 * 1024];
        img.read_vmstate(0, &mut vmstate).unwrap();
        assert_eq!(vmstate, vec![0x55; 128 * 1024]);
        let mut restored = vec![0; amount];
        img.read_at(0, &mut restored).unwrap();
        assert_eq!(restored, original);
        img.write_at(0, &changed).unwrap();
        img.flush().unwrap();
    }
    qemu_check(&path);
    assert_eq!(read_all(&path, Format::Qcow2), changed);
    let expected = dir.join("expected.raw");
    std::fs::write(&expected, &changed).unwrap();
    qemu_img(&[
        "compare",
        "-f",
        "qcow2",
        "-F",
        "raw",
        &path.to_string_lossy(),
        &expected.to_string_lossy(),
    ]);
    ops::snapshot_apply(&path, "saved").unwrap();
    qemu_check(&path);
    assert_eq!(read_all(&path, Format::Qcow2), original);
}

/// Holes freed by an earlier session are reused by a later process: fill,
/// snapshot, overwrite (the snapshot pins the old clusters), delete the
/// snapshot and discard the active range, then write the same amount from a separate `vmlab-disk`
/// process. The file must not grow beyond a little metadata, and
/// `qemu-img check` stays clean.
#[test]
fn s2_freed_clusters_reused_across_processes() {
    require_qemu_img!();
    let temp = tmpdir("reuse");
    let dir = temp.path();
    let path = dir.join("r.qcow2");
    ops::create_qcow2(&path, 64 * 1024 * 1024, None, None).unwrap();
    let amount = 4 * 1024 * 1024;
    write_pattern(&path, Format::Qcow2, 0, &pattern(amount, 1));
    ops::snapshot_create(&path, "s").unwrap();
    qemu_check(&path);
    write_pattern(&path, Format::Qcow2, amount as u64, &pattern(amount, 2));
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        img.discard(0, amount as u64).unwrap();
        img.flush().unwrap();
    }
    ops::snapshot_delete(&path, "s").unwrap();
    qemu_check(&path);
    let len_freed = std::fs::metadata(&path).unwrap().len();

    let out = Command::new(env!("CARGO_BIN_EXE_vmlab-disk"))
        .args([
            "bench",
            &path.to_string_lossy(),
            "write",
            &amount.to_string(),
            "--chunk",
            "1048576",
            "--seed",
            "90",
        ])
        .output()
        .expect("spawn vmlab-disk bench");
    assert!(
        out.status.success(),
        "vmlab-disk bench failed: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    println!("{}", String::from_utf8_lossy(&out.stdout).trim());

    let len_after = std::fs::metadata(&path).unwrap().len();
    assert!(
        len_after <= len_freed + 2 * 65536,
        "freed holes were not reused across processes: file grew \
         {len_freed} -> {len_after}"
    );
    qemu_check(&path);

    // The other process's data reads back through the crate.
    let content = read_all(&path, Format::Qcow2);
    let mut expect = vec![0u8; 1024 * 1024];
    for (i, chunk) in content[..amount].chunks(1024 * 1024).enumerate() {
        bench_fill(&mut expect, i as u64, 90);
        assert_eq!(chunk, &expect[..], "bench chunk {i} differs");
    }
    let _ = std::io::stdout().flush();
}

/// Long churn across reopen cycles: each cycle writes a stripe into the
/// filled area, records vmstate, takes a snapshot and deletes it, then
/// reopens — so every cycle's free map is rebuilt from disk. The file
/// stays bounded and every cycle remains checkable.
#[test]
fn s2_reuse_churn_across_reopens() {
    require_qemu_img!();
    let temp = tmpdir("churn-reuse");
    let dir = temp.path();
    let path = dir.join("c.qcow2");
    ops::create_qcow2(&path, 64 * 1024 * 1024, None, None).unwrap();
    write_pattern(&path, Format::Qcow2, 0, &pattern(8 * 1024 * 1024, 7));
    let len_start = std::fs::metadata(&path).unwrap().len();
    let mut prev_len = len_start;
    for round in 0..10u64 {
        {
            let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
            // A 1 MiB stripe rotating inside the filled area: in-place.
            let offset = (round % 8) * 1024 * 1024;
            img.write_at(offset, &pattern(1024 * 1024, round as u8))
                .unwrap();
            let vm = pattern(128 * 1024, round as u8 + 50);
            img.write_vmstate(0, &vm).unwrap();
            img.snapshot_create(&format!("t{round}"), vm.len() as u64, 0)
                .unwrap();
            img.snapshot_delete(&format!("t{round}")).unwrap();
            img.flush().unwrap();
        }
        let len = std::fs::metadata(&path).unwrap().len();
        // Round 0 legitimately builds the first vmstate structures (the
        // L2 past the guest area, two data clusters, a snapshot L1 and
        // table, the punch COW); every later round must reuse them.
        let slack = if round == 0 { 8 * 65536 } else { 65536 };
        assert!(
            len <= prev_len + slack,
            "round {round}: file grew {prev_len} -> {len}: freed holes \
             were not reused across the reopen"
        );
        prev_len = len;
        qemu_check(&path);
    }
    assert!(
        prev_len <= len_start + 8 * 65536,
        "churn grew the file {len_start} -> {prev_len}"
    );

    // The churn left the right bytes behind: stripe k was last written by
    // round k+8 for k in 0..2 (the wrap) and round k for k in 2..8.
    let content = read_all(&path, Format::Qcow2);
    for k in 0..8u64 {
        let last = if k < 2 { k + 8 } else { k };
        let stripe = &content[(k * 1024 * 1024) as usize..][..1024 * 1024];
        assert_eq!(stripe, &pattern(1024 * 1024, last as u8)[..], "stripe {k}");
    }
    let _ = std::io::stdout().flush();
}

/// Sequential throughput baseline: write then read 1 GiB through
/// `DiskImage` in 1 MiB chunks, printing MB/s so later virtio-blk work has
/// a number to compare against. Ignored by default: it needs 1 GiB of
/// scratch and tens of seconds.
#[test]
#[ignore = "slow: 1 GiB throughput baseline (run with cargo test -- --ignored)"]
fn s2_sequential_throughput_1gib() {
    require_qemu_img!();
    let temp = tmpdir("throughput");
    let dir = temp.path();
    let path = dir.join("t.qcow2");
    ops::create_qcow2(&path, 2 * 1024 * 1024 * 1024, None, None).unwrap();
    let chunk = 1024 * 1024;
    let chunks = 1024u64; // 1 GiB
    let mut buf = vec![0u8; chunk];
    let mut expect = vec![0u8; chunk];

    let t0 = std::time::Instant::now();
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        for i in 0..chunks {
            bench_fill(&mut buf, i, 1);
            img.write_at(i * chunk as u64, &buf).unwrap();
        }
        img.flush().unwrap();
    }
    let write_secs = t0.elapsed().as_secs_f64();

    let t1 = std::time::Instant::now();
    {
        let mut img = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        for i in 0..chunks {
            bench_fill(&mut expect, i, 1);
            img.read_at(i * chunk as u64, &mut buf).unwrap();
            assert_eq!(buf, expect, "chunk {i} differs");
        }
    }
    let read_secs = t1.elapsed().as_secs_f64();

    let total = (chunks as usize * chunk) as f64;
    println!(
        "sequential 1 GiB through DiskImage: write {:.0} MB/s, read {:.0} MB/s \
         (write {write_secs:.2}s, read {read_secs:.2}s)",
        total / 1e6 / write_secs,
        total / 1e6 / read_secs,
    );
    assert!(
        write_secs < 120.0 && read_secs < 120.0,
        "pathologically slow: write {write_secs:.2}s read {read_secs:.2}s"
    );
    qemu_check(&path);
    let _ = std::io::stdout().flush();
}

fn repeated_recovery(compat: &str) {
    use std::os::unix::fs::FileExt as _;

    let temp = tmpdir("repeated-recovery");
    let path = temp.path().join("disk.qcow2");
    let filename = path.to_str().unwrap();
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-o",
        &format!("compat={compat},cluster_size=65536"),
        filename,
        "64G",
    ]);
    qemu_io(&["-f", "qcow2", "-c", "write -P 0x77 0 64k", filename]);
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    // Only the first rebuild may need space for a second set of metadata.
    let mut limit = None;
    for value in 0..6 {
        if compat == "1.1" {
            file.write_all_at(&1u64.to_be_bytes(), 72).unwrap();
        }
        let mut image = Qcow2Image::open(&path, false).unwrap();
        image.write_at(0, &[value]).unwrap();
        image.flush().unwrap();
        drop(image);
        qemu_check(&path);
        let len = file.metadata().unwrap().len();
        assert_eq!(len, *limit.get_or_insert(len));
    }
    qemu_io(&["-f", "qcow2", "-c", "read -P 0x77 512 512", filename]);
}

#[test]
fn v2_writable_reopens_reuse_refcount_space() {
    require_qemu_img!();
    repeated_recovery("0.10");
}

#[test]
fn dirty_v3_reopens_reuse_refcount_space() {
    require_qemu_img!();
    repeated_recovery("1.1");
}

fn open_qemu_snapshot_table_at_eof(compat: &str) {
    use std::os::unix::fs::FileExt as _;

    let temp = tmpdir("snapshot-table-eof");
    let path = temp.path().join("disk.qcow2");
    let filename = path.to_str().unwrap();
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-o",
        &format!("compat={compat}"),
        filename,
        "64M",
    ]);
    qemu_io(&["-f", "qcow2", "-c", "write -P 0x77 0 8M", filename]);
    qemu_img(&["snapshot", "-c", "q1", filename]);
    qemu_check(&path);

    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    // QEMU leaves the last snapshot entry's alignment padding unwritten.
    assert_ne!(file.metadata().unwrap().len() % 8, 0);
    if compat == "1.1" {
        // Set the dirty incompatible-feature bit to trigger v3 recovery.
        file.write_all_at(&1u64.to_be_bytes(), 72).unwrap();
    }
    drop(file);

    let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
    image.write_at(0, &[0xaa; 512]).unwrap();
    image.flush().unwrap();
    drop(image);
    qemu_check(&path);
}

#[test]
fn a_dirty_image_with_a_qemu_snapshot_table_at_the_end_opens() {
    require_qemu_img!();
    open_qemu_snapshot_table_at_eof("1.1");
}

#[test]
fn a_v2_image_with_a_qemu_snapshot_table_at_the_end_opens() {
    require_qemu_img!();
    open_qemu_snapshot_table_at_eof("0.10");
}

/// F13 of docs/reviews/vmlab-disk-2.md: refcount recovery counts a
/// compressed cluster up to the end of its last sector. When QEMU wrote that
/// cluster last, the file ends inside the sector, and the writable open must
/// still work.
fn open_image_that_ends_in_a_compressed_cluster(compat: &str) {
    use std::os::unix::fs::FileExt as _;

    let temp = tmpdir("compressed-eof-recovery");
    let path = temp.path().join("b.qcow2");
    let filename = path.to_str().unwrap();
    let cluster = 64 * 1024;
    qemu_img(&[
        "create",
        "-f",
        "qcow2",
        "-o",
        &format!("compat={compat}"),
        filename,
        "64M",
    ]);
    qemu_io(&["-f", "qcow2", "-c", "write -c -P 3 0 64k", filename]);
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let len = file.metadata().unwrap().len();
    assert_ne!(
        len % 512,
        0,
        "the file must end inside a sector, it is {len} bytes"
    );
    if compat == "1.1" {
        // Set the dirty incompatible-feature bit to trigger v3 recovery.
        file.write_all_at(&1u64.to_be_bytes(), 72).unwrap();
    }
    drop(file);

    let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
    image.write_at(cluster as u64, &[0xaa; 512]).unwrap();
    image.flush().unwrap();
    drop(image);
    qemu_check(&path);

    let mut image = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
    let mut buf = vec![0u8; cluster + 512];
    image.read_at(0, &mut buf).unwrap();
    assert!(
        buf[..cluster].iter().all(|&b| b == 3),
        "the compressed cluster does not read as 0x03"
    );
    assert!(
        buf[cluster..].iter().all(|&b| b == 0xaa),
        "the new write does not read back"
    );
}

#[test]
fn a_dirty_image_that_ends_in_a_compressed_cluster_opens() {
    require_qemu_img!();
    open_image_that_ends_in_a_compressed_cluster("1.1");
}

#[test]
fn a_v2_image_that_ends_in_a_compressed_cluster_opens() {
    require_qemu_img!();
    open_image_that_ends_in_a_compressed_cluster("0.10");
}

/// VML-107: an owner that drops the image without `flush` keeps the writes.
/// New clusters get their L2 and refcount updates in the write-back caches;
/// closing the image must write them. The writes cover the first L2 table,
/// a cluster boundary, and a second L2 table (so the L1 changes too).
/// `qemu-img check` must be clean and qemu-img must read the data back.
#[test]
fn s2_drop_without_flush_keeps_new_clusters_mapped() {
    require_qemu_img!();
    let temp = tmpdir("drop-unflushed");
    let path = temp.path().join("d.qcow2");
    let size: u64 = 2 << 30;
    qemu_img(&["create", "-f", "qcow2", &path.to_string_lossy(), "2G"]);
    let writes: Vec<(u64, Vec<u8>)> = [
        (0u64, 512usize, 1u8),
        ((64 << 10) - 100, 200_000, 2),
        (1 << 30, 70_000, 3),
        ((3 << 29) + 4096, 4096, 4),
        (size - 512, 512, 5),
    ]
    .into_iter()
    .map(|(offset, len, seed)| (offset, pattern(len, seed)))
    .collect();
    {
        let mut image = vmlab_disk::open(&path, Format::Qcow2, false).unwrap();
        for (offset, data) in &writes {
            image.write_at(*offset, data).unwrap();
        }
        // No flush: the image is dropped here.
    }
    // qemu_img fails on a nonzero exit, so leaks (exit 3) fail here too.
    qemu_check(&path);
    let raw = temp.path().join("d.raw");
    qemu_img(&[
        "convert",
        "-f",
        "qcow2",
        "-O",
        "raw",
        &path.to_string_lossy(),
        &raw.to_string_lossy(),
    ]);
    let file = std::fs::File::open(&raw).unwrap();
    for (offset, data) in &writes {
        let mut actual = vec![0; data.len()];
        std::os::unix::fs::FileExt::read_exact_at(&file, &mut actual, *offset).unwrap();
        assert!(
            actual == *data,
            "qemu-img does not read back the write at {offset} after a drop without flush"
        );
    }
    let content = {
        let mut image = vmlab_disk::open(&path, Format::Qcow2, true).unwrap();
        let mut out = vec![0; 200_000];
        image.read_at((64 << 10) - 100, &mut out).unwrap();
        out
    };
    assert_eq!(content, writes[1].1);
}

/// A flush in steps (card #1625: the virtio-blk queue runs its syncs on a
/// helper thread and serves reads between them) leaves on disk, once it
/// reports done and before the image is closed, an image that passes
/// `qemu-img check` and holds every write: the state a host crash right
/// after the guest's flush completes would leave.
#[test]
fn s2_a_flush_in_steps_leaves_a_checkable_image_before_close() {
    require_qemu_img!();
    let temp = tmpdir("flush-steps");
    let dir = temp.path();
    let path = dir.join("disk.qcow2");
    // 4 KiB clusters: one L2 table maps 2 MiB.
    let mut made = Qcow2Image::create(&path, 64 << 20, 12, None).unwrap();
    made.flush().unwrap();
    drop(made);

    let mut image = Qcow2Image::open(&path, false).unwrap();
    // Two writes 40 MiB apart need two L2 tables and new refcounts.
    let a = pattern(200_000, 3);
    let b = pattern(70_001, 4);
    image.write_at(4096, &a).unwrap();
    image.write_at(40 << 20, &b).unwrap();

    let mut syncs = 0;
    let mut step = image.flush_start().unwrap();
    while let vmlab_disk::FlushStep::Sync(job) = step {
        job.run().unwrap();
        syncs += 1;
        // Reads may pass a flush between its steps.
        let mut back = vec![0u8; a.len()];
        image.read_at(4096, &mut back).unwrap();
        assert_eq!(back, a);
        step = image.flush_continue().unwrap();
    }
    assert!(syncs >= 1, "a flush after writes syncs at least once");

    let copy = dir.join("after-flush.qcow2");
    std::fs::copy(&path, &copy).unwrap();
    qemu_check(&copy);
    let expected_path = dir.join("expected.raw");
    {
        use std::os::unix::fs::FileExt as _;
        let raw = std::fs::File::create(&expected_path).unwrap();
        raw.set_len(64 << 20).unwrap();
        raw.write_all_at(&a, 4096).unwrap();
        raw.write_all_at(&b, 40 << 20).unwrap();
    }
    qemu_img(&[
        "compare",
        "-f",
        "qcow2",
        "-F",
        "raw",
        &copy.to_string_lossy(),
        &expected_path.to_string_lossy(),
    ]);
    drop(image);
    qemu_check(&path);
}
