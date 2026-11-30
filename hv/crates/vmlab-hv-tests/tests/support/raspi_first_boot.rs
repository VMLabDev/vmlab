//! RV2's first-boot files for the tests of phase raspi that boot a
//! published image to agent ready (RO4 of RC9, the agent on RP1's UART of
//! RC16): the agent and the bootstrap's `install.sh` under `vmlab/` on the
//! FAT boot partition, and one `runcmd` entry appended to the image's own
//! cloud-init `user-data`, as a vmlab board template writes them
//! (`src/template/sdcard.rs`). The card is a qcow2 overlay on the image:
//! the files are written with mtools into a copy of the boot partition, and
//! the blocks that changed go into the overlay.

#![allow(dead_code)]

use std::io::Read;
use std::path::Path;
use std::process::Command;

/// The first-boot entry of RV2, as `src/template/sdcard.rs` writes it.
pub const MARKER: &str =
    "# vmlab: install the vmlab agent from the boot partition (phase raspi RV2)";

/// The installer of the bootstrap ISO, which the first-boot entry runs.
const INSTALL_SH: &str = include_str!("../../../../../src/template/bootstrap/install.sh");

/// The first FAT partition of an MBR table and the root partition after
/// it: (boot offset, boot length, root length), in bytes.
pub fn partitions(image: &Path) -> (u64, u64, u64) {
    let mut sector0 = [0u8; 512];
    std::fs::File::open(image)
        .and_then(|mut file| file.read_exact(&mut sector0))
        .expect("the image's partition table");
    assert_eq!(&sector0[510..], &[0x55, 0xaa], "an MBR partition table");
    let entry = |i: usize| {
        let e = &sector0[446 + i * 16..446 + i * 16 + 16];
        let lba = u64::from(u32::from_le_bytes(e[8..12].try_into().unwrap()));
        let len = u64::from(u32::from_le_bytes(e[12..16].try_into().unwrap()));
        (e[4], lba * 512, len * 512)
    };
    let (kind, offset, length) = entry(0);
    assert!(
        matches!(kind, 0x0b | 0x0c | 0x0e | 0x06),
        "the first partition is FAT: {kind:#x}"
    );
    let (_, _, root) = entry(1);
    (offset, length, root)
}

pub fn mtool(args: &[&str]) -> std::process::Output {
    Command::new(args[0])
        .env("MTOOLS_SKIP_CHECK", "1")
        .args(&args[1..])
        .output()
        .unwrap_or_else(|e| panic!("{} (mtools): {e}", args[0]))
}

/// What `user-data` becomes, as `first_boot_user_data` of
/// `src/template/sdcard.rs` makes it for these images: the image's own
/// lines, the image's default user where it names no users, and the one
/// `runcmd` entry.
pub fn user_data(existing: &str) -> String {
    let has_key = |key: &str| {
        existing.lines().any(|line| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with(':'))
        })
    };
    assert!(
        existing.starts_with("#cloud-config"),
        "a cloud-config user-data"
    );
    assert!(!has_key("runcmd"), "the image's user-data has no runcmd");
    let mut out = existing.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(MARKER);
    out.push('\n');
    if !has_key("users") {
        out.push_str("users:\n- default\n");
    }
    out.push_str(
        "runcmd:\n- [sh, -c, 'for d in /boot/firmware /boot; do if [ -f \"$d/vmlab/install.sh\" ]; then exec sh \"$d/vmlab/install.sh\"; fi; done; echo vmlab: no install.sh on the boot partition >&2; exit 1']\n",
    );
    out
}

/// Write RV2's first-boot files into the overlay `card` on `image`.
pub fn write_first_boot(image: &Path, card: &Path, agent: &Path, work: &Path) {
    let (offset, length, _) = partitions(image);
    let mut original = vec![0u8; length as usize];
    {
        use std::os::unix::fs::FileExt;
        std::fs::File::open(image)
            .unwrap()
            .read_exact_at(&mut original, offset)
            .unwrap();
    }
    let boot = work.join("boot.vfat");
    std::fs::write(&boot, &original).unwrap();
    let boot_arg = boot.to_str().unwrap();
    let tree = work.join("firstboot").join("vmlab");
    std::fs::create_dir_all(tree.join("linux").join("aarch64")).unwrap();
    std::fs::write(tree.join("install.sh"), INSTALL_SH).unwrap();
    std::fs::copy(
        agent,
        tree.join("linux").join("aarch64").join("vmlab-agent"),
    )
    .unwrap();
    let out = mtool(&[
        "mcopy",
        "-i",
        boot_arg,
        "-s",
        "-o",
        "-D",
        "o",
        tree.to_str().unwrap(),
        "::/",
    ]);
    assert!(out.status.success(), "mcopy: {out:?}");
    let out = mtool(&["mtype", "-i", boot_arg, "::/user-data"]);
    assert!(out.status.success(), "the image has a user-data: {out:?}");
    let file = work.join("firstboot").join("user-data");
    std::fs::write(&file, user_data(&String::from_utf8_lossy(&out.stdout))).unwrap();
    let out = mtool(&[
        "mcopy",
        "-i",
        boot_arg,
        "-o",
        "-D",
        "o",
        file.to_str().unwrap(),
        "::/user-data",
    ]);
    assert!(out.status.success(), "mcopy user-data: {out:?}");
    // The blocks of the partition that mtools changed go into the overlay.
    let written = std::fs::read(&boot).unwrap();
    assert_eq!(written.len(), original.len());
    let mut disk = vmlab_disk::open(card, vmlab_disk::Format::Qcow2, false).unwrap();
    const BLOCK: usize = 64 * 1024;
    let mut changed = 0;
    for (i, (new, old)) in written
        .chunks(BLOCK)
        .zip(original.chunks(BLOCK))
        .enumerate()
    {
        if new != old {
            disk.write_at(offset + (i * BLOCK) as u64, new).unwrap();
            changed += 1;
        }
    }
    disk.flush().unwrap();
    eprintln!("first-boot files: {changed} blocks of 64 KiB of the boot partition written");
}
