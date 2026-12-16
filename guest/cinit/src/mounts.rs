//! Filesystem assembly: early pseudo-filesystems, the squashfs + ext4-scratch
//! overlay that becomes the container root, CIFS volume mounts, and the
//! runtime mounts inside the container rootfs.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use nix::mount::{MsFlags, mount};

use crate::util::{Ctx, Result, copy_in_root, in_root, write_in_root};

/// Container rootfs mount point (overlay of squashfs + scratch).
pub const ROOTFS: &str = "/rootfs";
const ROOTFS_RO: &str = "/rootfs-ro";
const SCRATCH: &str = "/scratch";

pub fn ensure_dir<P: AsRef<Path> + ?Sized>(path: &P) -> Result<()> {
    let path = path.as_ref();
    fs::create_dir_all(path).ctx(&format!("mkdir -p {}", path.display()))
}

/// The directory `path` names inside the container rootfs, resolved there
/// (F56: an image symlink cannot point a mount outside the rootfs) and
/// created if absent.
pub(crate) fn rootfs_dir(path: &str) -> Result<PathBuf> {
    let dir = in_root(ROOTFS, path)?;
    ensure_dir(&dir)?;
    Ok(dir)
}

fn do_mount<P: AsRef<Path> + ?Sized>(
    source: &str,
    target: &P,
    fstype: &str,
    flags: MsFlags,
    data: Option<&str>,
) -> Result<()> {
    let target = target.as_ref();
    mount(Some(source), target, Some(fstype), flags, data).ctx(&format!(
        "mount -t {fstype} {source} {target} ({data})",
        target = target.display(),
        data = data.unwrap_or("-")
    ))
}

/// Mount /proc, /sys and devtmpfs /dev in the initramfs root.
pub fn mount_early() -> Result<()> {
    for d in ["/proc", "/sys", "/dev", "/run"] {
        ensure_dir(d)?;
    }
    do_mount("proc", "/proc", "proc", MsFlags::empty(), None)?;
    do_mount("sysfs", "/sys", "sysfs", MsFlags::empty(), None)?;
    do_mount("devtmpfs", "/dev", "devtmpfs", MsFlags::empty(), None)?;
    // devpts in the init namespace too: the interactive-shell PTY (tty.rs)
    // is allocated here, not inside the container root — without this,
    // openpty fails with ENODEV.
    ensure_dir("/dev/pts")?;
    do_mount(
        "devpts",
        "/dev/pts",
        "devpts",
        MsFlags::empty(),
        Some("mode=0620,ptmxmode=0666"),
    )?;
    Ok(())
}

/// Private to cinit's mount namespace. Only one probe runs at a time.
pub fn mount_health_cgroup() -> Result<()> {
    ensure_dir("/run/cgroup")?;
    do_mount("none", "/run/cgroup", "cgroup2", MsFlags::empty(), None)?;
    ensure_dir("/run/cgroup/health")
}

/// Load the kernel modules listed (dependency-first) in /etc/vmlab-modules,
/// written by guest/build-asset.sh alongside the trimmed /lib/modules tree.
pub fn load_modules() -> Result<()> {
    let list = fs::read_to_string("/etc/vmlab-modules").ctx("read /etc/vmlab-modules")?;
    for name in list.lines().map(str::trim) {
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        let st = Command::new("/bin/busybox")
            .args(["modprobe", name])
            .status()
            .ctx(&format!("run modprobe {name}"))?;
        if !st.success() {
            return Err(format!("modprobe {name} failed ({st})"));
        }
    }
    Ok(())
}

/// True when `dev` carries an ext4 (ext2/3/4 family) superblock: magic
/// 0xEF53, little-endian at byte offset 1080 (superblock at 1024 + 56).
pub fn has_ext4_superblock(dev: &Path) -> Result<bool> {
    let mut f = fs::File::open(dev).ctx(&format!("open {}", dev.display()))?;
    f.seek(SeekFrom::Start(1080))
        .ctx(&format!("seek {}", dev.display()))?;
    let mut magic = [0u8; 2];
    match f.read_exact(&mut magic) {
        Ok(()) => Ok(magic == [0x53, 0xEF]),
        // Shorter than a superblock — certainly not ext4.
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(format!("read {}: {e}", dev.display())),
    }
}

/// Assemble the container root: squashfs (RO) + ext4 scratch (formatted on
/// first boot) merged by overlayfs at [`ROOTFS`].
pub fn mount_container_root(root_dev: &str, scratch_dev: &str) -> Result<()> {
    ensure_dir(ROOTFS_RO)?;
    do_mount(root_dev, ROOTFS_RO, "squashfs", MsFlags::MS_RDONLY, None)?;

    if !has_ext4_superblock(Path::new(scratch_dev))? {
        println!("vmlab-cinit: formatting scratch {scratch_dev}");
        let st = Command::new("/sbin/mkfs.ext4")
            .args(["-q", "-F", scratch_dev])
            .status()
            .ctx("run mkfs.ext4")?;
        if !st.success() {
            return Err(format!("mkfs.ext4 {scratch_dev} failed ({st})"));
        }
    }
    ensure_dir(SCRATCH)?;
    do_mount(scratch_dev, SCRATCH, "ext4", MsFlags::empty(), None)?;
    ensure_dir("/scratch/upper")?;
    ensure_dir("/scratch/work")?;

    ensure_dir(ROOTFS)?;
    do_mount(
        "overlay",
        ROOTFS,
        "overlay",
        MsFlags::empty(),
        Some("lowerdir=/rootfs-ro,upperdir=/scratch/upper,workdir=/scratch/work"),
    )
}

/// Mount one virtiofs volume inside the container rootfs, from the
/// vhost-user-fs device the host attached for it (proto v4). Native FUSE
/// over shared memory — no network, no credentials — so these mount before
/// DHCP. Snapshot-safe: virtiofsd migrates its state through QEMU's
/// migration stream (the host runs it with `--migration-mode` where its
/// virtiofsd has the flag, and refuses online snapshots where not), which is
/// exactly what an online snapshot stores.
pub fn mount_virtiofs(tag: &str, target: &str, read_only: bool) -> Result<()> {
    let inside = rootfs_dir(target)?;
    let flags = if read_only {
        MsFlags::MS_RDONLY
    } else {
        MsFlags::empty()
    };
    do_mount(tag, &inside, "virtiofs", flags, None)
}

/// Mount one volume share inside the container rootfs over CIFS, from the
/// lab's SMB server at the segment gateway (PRD §18: volumes are network
/// mounts precisely so no filesystem device state lands in snapshots).
/// Requires the network to be up. Options mirror the VM shared-folder mount
/// (§7.5, `vers=3.0`); `ip=` skips in-kernel name resolution — the source is
/// already the gateway address. `echo_interval=5` makes the client notice a
/// dead session in ~10s instead of the 2-minute default: after an online
/// snapshot restore the rewound TCP session is stale, and the first volume
/// access stalls until the client re-establishes it (same semantics as VM
/// shares across restore, §7.5).
pub fn mount_volume(
    smb: &vmlab_cinit_proto::SmbInfo,
    share: &str,
    target: &str,
    read_only: bool,
) -> Result<()> {
    let inside = rootfs_dir(target)?;
    let source = format!("//{}/{}", smb.gateway, share);
    let opts = format!(
        "username={},password={},vers=3.0,ip={},echo_interval=5",
        smb.username, smb.password, smb.gateway
    );
    let flags = if read_only {
        MsFlags::MS_RDONLY
    } else {
        MsFlags::empty()
    };
    // Not do_mount: its error context echoes the option string, which here
    // carries the SMB credential — keep that out of the console log.
    mount(
        Some(source.as_str()),
        inside.as_path(),
        Some("cifs"),
        flags,
        Some(opts.as_str()),
    )
    .ctx(&format!("mount -t cifs {source} {}", inside.display()))
}

/// The runtime mounts every container expects: /proc, /sys, /dev, /dev/pts,
/// /dev/shm and a tmpfs /tmp under the container rootfs. Each target is
/// resolved inside the rootfs just before it is mounted (F56), so an image
/// symlink such as `/tmp -> /` cannot put a mount on the micro-VM's own tree.
pub fn mount_rootfs_runtime() -> Result<()> {
    rootfs_dir("/etc")?;
    do_mount(
        "proc",
        &rootfs_dir("/proc")?,
        "proc",
        MsFlags::empty(),
        None,
    )?;
    do_mount(
        "sysfs",
        &rootfs_dir("/sys")?,
        "sysfs",
        MsFlags::empty(),
        None,
    )?;
    do_mount(
        "devtmpfs",
        &rootfs_dir("/dev")?,
        "devtmpfs",
        MsFlags::empty(),
        None,
    )?;
    do_mount(
        "devpts",
        &rootfs_dir("/dev/pts")?,
        "devpts",
        MsFlags::empty(),
        Some("gid=5,mode=620,ptmxmode=666"),
    )?;
    do_mount(
        "tmpfs",
        &rootfs_dir("/dev/shm")?,
        "tmpfs",
        MsFlags::empty(),
        Some("mode=1777"),
    )?;
    do_mount(
        "tmpfs",
        &rootfs_dir("/tmp")?,
        "tmpfs",
        MsFlags::empty(),
        Some("mode=1777"),
    )?;
    Ok(())
}

/// Best-effort: copy the initramfs' static busybox into the overlay at
/// [`vmlab_agent_proto::BUSYBOX_FALLBACK`] so the agent's interactive shell
/// has something to exec even in a distroless image (tiny, and it lands in
/// the scratch upper layer, never the read-only image). Failures only cost
/// the fallback.
pub fn install_shell_fallback() {
    if let Err(e) = install_shell_fallback_in(ROOTFS, "/bin/busybox") {
        eprintln!("vmlab-cinit: warning: busybox shell fallback not installed: {e}");
    }
}

/// [`install_shell_fallback`] for the container root `root`, from the
/// busybox binary at `busybox`.
fn install_shell_fallback_in(root: &str, busybox: &str) -> Result<()> {
    use std::os::unix::fs::symlink;
    // Paths resolved inside the rootfs (F56): an image's own `/.vmlab`
    // symlink must not aim this copy at the initramfs.
    ensure_dir(&in_root(root, "/.vmlab")?)?;
    // Not `fs::copy` (F7): the image, or an earlier run's scratch layer, can
    // hold a FIFO or a device node at this name.
    copy_in_root(root, busybox, vmlab_agent_proto::BUSYBOX_FALLBACK, 0o755)?;
    let bin_dir = in_root(root, vmlab_agent_proto::BUSYBOX_BIN_DIR)?;
    ensure_dir(&bin_dir)?;
    let output = Command::new(busybox)
        .arg("--list")
        .output()
        .ctx("run busybox --list")?;
    if !output.status.success() {
        return Err("busybox --list failed".into());
    }
    for applet in String::from_utf8_lossy(&output.stdout).lines() {
        match symlink("../busybox", bin_dir.join(applet)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("link {applet}: {e}")),
        }
    }
    Ok(())
}

/// Write /etc/hostname and /etc/hosts inside the rootfs and set the (shared —
/// v1 keeps the container in the init UTS namespace) kernel hostname.
///
/// The files are the image's (F56): resolved inside the rootfs, and a
/// failure to write one — an image whose `/etc/hosts` is a link to nowhere —
/// is a warning, not a reason to power the VM off.
pub fn write_identity(hostname: &str) -> Result<()> {
    nix::unistd::sethostname(hostname).ctx("sethostname")?;
    let files = [
        ("/etc/hostname", format!("{hostname}\n")),
        (
            "/etc/hosts",
            format!("127.0.0.1\tlocalhost\n127.0.1.1\t{hostname}\n"),
        ),
    ];
    for (path, contents) in &files {
        if let Err(e) = write_in_root(ROOTFS, path, contents) {
            eprintln!("vmlab-cinit: warning: {path} not written: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn ext4_probe_detects_magic() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("disk");
        let mut f = fs::File::create(&dev).unwrap();
        f.write_all(&[0u8; 1080]).unwrap();
        f.write_all(&[0x53, 0xEF]).unwrap();
        drop(f);
        assert!(has_ext4_superblock(&dev).unwrap());
    }

    #[test]
    fn ext4_probe_rejects_blank_and_short() {
        let dir = tempfile::tempdir().unwrap();
        let blank = dir.path().join("blank");
        fs::write(&blank, vec![0u8; 4096]).unwrap();
        assert!(!has_ext4_superblock(&blank).unwrap());

        let short = dir.path().join("short");
        fs::write(&short, b"tiny").unwrap();
        assert!(!has_ext4_superblock(&short).unwrap());
    }

    /// F7: a FIFO where the fallback busybox goes, shipped in the image or
    /// left in the scratch layer, is refused. Opening it for writing would
    /// block PID 1 until a reader came, and none does.
    #[test]
    fn shell_fallback_refuses_a_fifo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("rootfs");
        let busybox = dir.path().join("busybox");
        fs::write(&busybox, b"busybox bytes").unwrap();
        let fifo = in_root(root.to_str().unwrap(), vmlab_agent_proto::BUSYBOX_FALLBACK).unwrap();
        fs::create_dir_all(fifo.parent().unwrap()).unwrap();
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o644)).unwrap();

        let err = install_shell_fallback_in(root.to_str().unwrap(), busybox.to_str().unwrap())
            .unwrap_err();
        assert!(err.contains(vmlab_agent_proto::BUSYBOX_FALLBACK), "{err}");
        use std::os::unix::fs::FileTypeExt;
        assert!(fs::symlink_metadata(&fifo).unwrap().file_type().is_fifo());
    }
}
