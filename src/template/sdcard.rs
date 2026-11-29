//! The SD card of a board template (phase raspi RV2): a published raw image,
//! `.img` or `.img.xz`, unpacked into the build's work directory, and the
//! files that get the vmlab agent into it before its first boot.
//!
//! A board has no CD drive, so the bootstrap ISO cannot reach it. The route
//! that keeps the image as published is the one Raspberry Pi Imager and
//! Ubuntu use: files on the FAT boot partition that the image's cloud-init
//! reads at its first boot (its NoCloud seed: `user-data`, `meta-data`,
//! `network-config`). The current Raspberry Pi OS image carries that seed,
//! as Ubuntu for Pi does (RU2, answered in `hv/docs/plans/phase-raspi/
//! RC8-REPORT.md`). The build copies the agent binary and the bootstrap's
//! `install.sh` to `vmlab/` on the partition and adds to `user-data` one
//! `runcmd` entry that runs it and, where the image names no users, the
//! image's default user, which Raspberry Pi OS needs before cloud-init's final
//! stage runs at all. Nothing else of the image changes.
//!
//! The partition is written with mtools, which the floppy builder already
//! needs; the decisions (where the partition is, what `user-data` becomes)
//! are pure functions below.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

/// The magic at the start of an xz stream.
const XZ_MAGIC: &[u8] = &[0xfd, b'7', b'z', b'X', b'Z', 0x00];

/// The directory on the boot partition the agent's files go to.
pub const FIRST_BOOT_DIR: &str = "vmlab";

/// The line that marks the entry vmlab adds to `user-data`.
const MARKER: &str = "# vmlab: install the vmlab agent from the boot partition (phase raspi RV2)";

/// Unpack the published image at `src` to `dest`: an xz stream through the
/// host's `xz`, anything else copied as it is. `src` is never written.
pub async fn unpack(src: &Path, dest: &Path) -> Result<()> {
    let (src, dest) = (src.to_path_buf(), dest.to_path_buf());
    tokio::task::spawn_blocking(move || unpack_blocking(&src, &dest))
        .await
        .context("the unpack task panicked")?
}

fn unpack_blocking(src: &Path, dest: &Path) -> Result<()> {
    use std::io::Read;
    let mut head = [0u8; 6];
    let n = std::fs::File::open(src)
        .with_context(|| format!("opening {}", src.display()))?
        .read(&mut head)
        .with_context(|| format!("reading {}", src.display()))?;
    if head[..n] != *XZ_MAGIC {
        std::fs::copy(src, dest)
            .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
        return Ok(());
    }
    let out =
        std::fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?;
    let status = std::process::Command::new("xz")
        .arg("-dc")
        .arg(src)
        .stdout(out)
        .status()
        .context("running xz (is xz installed?)")?;
    if !status.success() {
        let _ = std::fs::remove_file(dest);
        bail!("xz could not unpack {} ({status})", src.display());
    }
    Ok(())
}

/// The byte offset of the first FAT partition of an MBR partition table,
/// the boot partition of every Raspberry Pi image. `sector0` is the first
/// 512 bytes of the card.
pub fn boot_partition_offset(sector0: &[u8]) -> Result<u64> {
    ensure!(
        sector0.len() >= 512 && sector0[510] == 0x55 && sector0[511] == 0xaa,
        "the image has no MBR partition table, so it has no boot partition to write the agent's \
         first-boot files to"
    );
    for entry in sector0[446..510].as_chunks::<16>().0 {
        let kind = entry[4];
        if kind == 0xee {
            bail!(
                "the image has a GPT partition table; a board image's boot partition is found \
                 in an MBR table only"
            );
        }
        // FAT12, FAT16 (<32M, >32M, LBA) and FAT32 (CHS, LBA).
        if matches!(kind, 0x01 | 0x04 | 0x06 | 0x0b | 0x0c | 0x0e) {
            let lba = u32::from_le_bytes(entry[8..12].try_into().expect("4 bytes"));
            ensure!(lba != 0, "the image's FAT partition starts at sector 0");
            return Ok(u64::from(lba) * 512);
        }
    }
    bail!("the image's partition table has no FAT partition, so no boot partition")
}

/// What `user-data` becomes: the image's own, with one `runcmd` entry
/// appended that runs the agent's install script from the boot partition,
/// wherever the image mounts it. `existing` is the file the image ships, or
/// `None` when it has none. A file that already carries the entry is kept
/// as it is.
pub fn first_boot_user_data(existing: Option<&str>) -> Result<String> {
    let runcmd = format!(
        "runcmd:\n- [sh, -c, 'for d in /boot/firmware /boot; do if [ -f \"$d/{FIRST_BOOT_DIR}/install.sh\" ]; then exec sh \"$d/{FIRST_BOOT_DIR}/install.sh\"; fi; done; echo vmlab: no install.sh on the boot partition >&2; exit 1']\n"
    );
    // Raspberry Pi OS creates no user of its own, and its first-user dialog
    // (`userconfig.service`) holds `multi-user.target`, which cloud-init's
    // final stage, where `runcmd` runs, is ordered after. cloud-init's
    // raspberry-pi-os distro masks that dialog when it adds a user, so the
    // entry asks for the image's default user (`pi` there, with its password
    // locked); on Ubuntu `default` is what cloud-init does anyway.
    let users = "users:\n- default\n";
    let has_key = |text: &str, key: &str| {
        text.lines().any(|l| {
            l.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with(':'))
        })
    };
    let Some(existing) = existing.filter(|s| !s.trim().is_empty()) else {
        return Ok(format!("#cloud-config\n{MARKER}\n{users}{runcmd}"));
    };
    if existing.contains(MARKER) {
        return Ok(existing.to_string());
    }
    let first = existing.lines().next().unwrap_or_default().trim_end();
    ensure!(
        first == "#cloud-config",
        "the image's user-data is not a #cloud-config document (it starts with `{first}`), so \
         vmlab cannot add the agent's install to it"
    );
    // A top-level key starts in the first column; a second `runcmd` would
    // replace the image's own.
    if has_key(existing, "runcmd") {
        bail!(
            "the image's user-data already has a `runcmd`, and a second one would replace it; \
             vmlab adds the agent's install only to a user-data without one"
        );
    }
    let mut out = existing.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(MARKER);
    out.push('\n');
    // The image's own `users`, where it names some, stays the one.
    if !has_key(existing, "users") {
        out.push_str(users);
    }
    out.push_str(&runcmd);
    Ok(out)
}

/// Write the agent's first-boot files to the boot partition of the raw
/// card at `card`: `vmlab/install.sh` and `vmlab/linux/<arch>/vmlab-agent`
/// from the staged bootstrap directory, and the `user-data` of
/// [`first_boot_user_data`].
pub async fn write_first_boot(card: &Path, staged: &Path, arch: &str) -> Result<()> {
    let (card, staged, arch) = (card.to_path_buf(), staged.to_path_buf(), arch.to_string());
    tokio::task::spawn_blocking(move || write_first_boot_blocking(&card, &staged, &arch))
        .await
        .context("the first-boot task panicked")?
}

fn write_first_boot_blocking(card: &Path, staged: &Path, arch: &str) -> Result<()> {
    use std::io::Read;
    let mut sector0 = [0u8; 512];
    std::fs::File::open(card)
        .and_then(|mut f| f.read_exact(&mut sector0))
        .with_context(|| format!("reading the partition table of {}", card.display()))?;
    let offset = boot_partition_offset(&sector0)?;
    let image = format!("{}@@{offset}", card.display());

    let agent = staged.join("linux").join(arch).join("vmlab-agent");
    ensure!(
        agent.is_file(),
        "no {arch} Linux agent was staged at {} to write to the boot partition",
        agent.display()
    );
    // The tree that lands at `::/vmlab`, laid out as the bootstrap ISO is,
    // so `install.sh` finds the binary beside it.
    let parent = card
        .parent()
        .context("the card image has no parent directory")?;
    let tree = parent.join("firstboot").join(FIRST_BOOT_DIR);
    if tree.exists() {
        std::fs::remove_dir_all(&tree).with_context(|| format!("clearing {}", tree.display()))?;
    }
    let bin_dir = tree.join("linux").join(arch);
    std::fs::create_dir_all(&bin_dir).with_context(|| format!("creating {}", bin_dir.display()))?;
    std::fs::copy(staged.join("install.sh"), tree.join("install.sh"))
        .context("staging install.sh for the boot partition")?;
    std::fs::copy(&agent, bin_dir.join("vmlab-agent"))
        .context("staging the agent for the boot partition")?;
    mtool(
        std::process::Command::new("mcopy")
            .args(["-i", &image, "-s", "-o", "-D", "o"])
            .arg(&tree)
            .arg("::/"),
        "mcopy",
    )?;

    // `mtype` fails on a missing file; that is a card without `user-data`.
    let existing = std::process::Command::new("mtype")
        .env("MTOOLS_SKIP_CHECK", "1")
        .args(["-i", &image, "::/user-data"])
        .output()
        .context("running mtype (are mtools installed?)")?;
    let existing = existing
        .status
        .success()
        .then(|| String::from_utf8_lossy(&existing.stdout).into_owned());
    let user_data = first_boot_user_data(existing.as_deref())?;
    let file = parent.join("firstboot").join("user-data");
    std::fs::write(&file, user_data).with_context(|| format!("writing {}", file.display()))?;
    mtool(
        std::process::Command::new("mcopy")
            .args(["-i", &image, "-o", "-D", "o"])
            .arg(&file)
            .arg("::/user-data"),
        "mcopy",
    )
}

fn mtool(cmd: &mut std::process::Command, name: &str) -> Result<()> {
    let output = cmd
        .env("MTOOLS_SKIP_CHECK", "1")
        .output()
        .with_context(|| format!("running {name} (are mtools installed?)"))?;
    if !output.status.success() {
        bail!(
            "{name} failed on the boot partition ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mbr(entries: &[(u8, u32)]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        for (i, (kind, lba)) in entries.iter().enumerate() {
            let e = 446 + i * 16;
            s[e + 4] = *kind;
            s[e + 8..e + 12].copy_from_slice(&lba.to_le_bytes());
        }
        s[510] = 0x55;
        s[511] = 0xaa;
        s
    }

    /// The table of the pinned Raspberry Pi OS image: FAT32 (LBA) at sector
    /// 16384, then Linux.
    #[test]
    fn the_boot_partition_is_the_first_fat_one() {
        assert_eq!(
            boot_partition_offset(&mbr(&[(0x0c, 16384), (0x83, 1_064_960)])).unwrap(),
            16384 * 512
        );
        assert_eq!(
            boot_partition_offset(&mbr(&[(0x83, 2048), (0x0e, 8192)])).unwrap(),
            8192 * 512
        );
    }

    #[test]
    fn a_card_without_a_fat_partition_or_with_gpt_is_refused() {
        let no_fat = boot_partition_offset(&mbr(&[(0x83, 2048)])).unwrap_err();
        assert!(no_fat.to_string().contains("no FAT partition"), "{no_fat}");
        let gpt = boot_partition_offset(&mbr(&[(0xee, 1)])).unwrap_err();
        assert!(gpt.to_string().contains("GPT"), "{gpt}");
        let mut blank = mbr(&[(0x0c, 2048)]);
        blank[510] = 0;
        assert!(boot_partition_offset(&blank).is_err());
    }

    /// The image's own user-data (all comments, as Raspberry Pi OS ships it)
    /// keeps every line, and gains one `runcmd` that runs the install script
    /// from either mount point.
    #[test]
    fn user_data_gains_one_runcmd_and_keeps_the_rest() {
        let shipped = "#cloud-config\n\n# comments only\n#runcmd:\n#- [ ls, -l, / ]\n";
        let out = first_boot_user_data(Some(shipped)).unwrap();
        assert!(out.starts_with(shipped), "{out}");
        assert_eq!(out.matches("\nruncmd:").count(), 1, "{out}");
        assert!(out.contains("/boot/firmware /boot"), "{out}");
        assert!(out.contains("vmlab/install.sh"), "{out}");
        // The default user, so Raspberry Pi OS's first-user dialog is masked
        // and cloud-init's final stage runs.
        assert_eq!(out.matches("\nusers:\n- default\n").count(), 1, "{out}");
        // An image that names its users keeps them, and gains no second key.
        let named = "#cloud-config\nusers:\n- name: robot\n";
        let kept = first_boot_user_data(Some(named)).unwrap();
        assert_eq!(kept.matches("users:").count(), 1, "{kept}");
        assert!(kept.contains("\nruncmd:"), "{kept}");
        // A second build of the same card adds nothing.
        assert_eq!(first_boot_user_data(Some(&out)).unwrap(), out);
        // No file at all: a document of its own.
        let fresh = first_boot_user_data(None).unwrap();
        assert!(fresh.starts_with("#cloud-config\n"), "{fresh}");
    }

    #[test]
    fn user_data_that_cannot_take_the_entry_is_refused() {
        let script = first_boot_user_data(Some("#!/bin/sh\necho hi\n")).unwrap_err();
        assert!(script.to_string().contains("#cloud-config"), "{script}");
        let own = first_boot_user_data(Some("#cloud-config\nruncmd:\n- [ls]\n")).unwrap_err();
        assert!(own.to_string().contains("already has a `runcmd`"), "{own}");
    }
}
