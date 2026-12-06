//! The agent of a `board = "j274"` template (card #1676): written into the
//! root of the distribution's disk before its first boot, as the Fedora
//! Asahi acceptance writes it (`hv/scripts/asahi-fedora.sh`, card Z16).
//!
//! The M1 machine has no CD drive, and Fedora Asahi Remix reads no
//! cloud-init seed, so neither the bootstrap ISO nor a Raspberry Pi's
//! boot-partition files reach it. Its root is btrfs under the image's
//! targeted SELinux policy: the build writes it with guestfish (libguestfs)
//! on the host, the one tool here that a j274 build needs and no other
//! build does. What lands is what the bootstrap's `install.sh --root`
//! installs: the binary at `/usr/local/lib/vmlab/vmlab-agent` and the unit
//! `vmlab-agent.service`, enabled; the device timeout drop-in, because the
//! machine is emulated; and a drop-in that keeps the image's
//! `initial-setup` on the serial console and off the agent's port (card
//! #1519). Each file carries the label the image's policy gives its path.
//!
//! The disk is a GPT in blocks of 4096 bytes, the M1's own (Z16-REPORT.md,
//! F1), so guestfish adds it with `blocksize:4096`. The decisions (which
//! file system is the root, the script) are pure functions below.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

/// The unit the bootstrap's `install.sh` writes.
const UNIT: &str = "[Unit]
Description=vmlab guest agent (terminals/exec/files over virtio-serial)

[Service]
ExecStart=/usr/local/lib/vmlab/vmlab-agent
Restart=always
RestartSec=2

[Install]
WantedBy=multi-user.target
";

/// The bootstrap's device timeout drop-in (card #1491): the machine runs
/// on an emulated CPU, where the first boot's hwdb rebuild outlasts the 45 s
/// systemd waits for the disks of fstab.
const DEVICE_TIMEOUT: &str =
    "# vmlab: this guest runs on an emulated CPU, where udev can take longer
# than the distro's device timeout to name a disk that is there, and a
# mount longer than its start timeout.
[Manager]
DefaultDeviceTimeoutSec=5min
DefaultTimeoutStartSec=5min
";

/// The image's first-boot setup runs on every tty, the agent's port
/// `ttySAC2` among them, and answers the host's bytes there (card #1519):
/// this drop-in keeps it on the serial console.
const SETUP_PORT: &str = "# vmlab: the Initial Setup TUI on the serial console only, not on every
# tty: the second serial port (ttySAC2) is the vmlab agent's channel.
[Service]
ExecStart=
ExecStart=/usr/libexec/initial-setup/initial-setup-text --no-stdout-log --no-multi-tty
StandardInput=tty
StandardOutput=tty
TTYPath=/dev/ttySAC0
";

/// The labels of the image's targeted policy.
const LIB_T: &str = "system_u:object_r:lib_t:s0";
const BIN_T: &str = "system_u:object_r:bin_t:s0";
const UNIT_T: &str = "system_u:object_r:systemd_unit_file_t:s0";
const ETC_T: &str = "system_u:object_r:etc_t:s0";

/// The subvolume of the btrfs file system that is the image's root, as
/// Fedora lays it out.
const ROOT_SUBVOLUME: &str = "root";

/// A path in a guestfish script, quoted. guestfish reads `"…"` with
/// backslash escapes; a path that needs one is refused instead.
fn quote(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .with_context(|| format!("{} is not UTF-8", path.display()))?;
    ensure!(
        !text.contains(['"', '\\', '\n']),
        "the path {text} cannot be given to guestfish"
    );
    Ok(format!("\"{text}\""))
}

/// The commands that add the disk and start the appliance.
fn add_disk(disk: &Path) -> Result<String> {
    Ok(format!(
        "add-drive {} format:raw blocksize:4096\nrun\n",
        quote(disk)?
    ))
}

/// The image's root, from guestfish's `list-filesystems`: its one btrfs
/// file system. Fedora Asahi Remix has an ESP (vfat), a boot partition
/// (ext4) and the root (btrfs).
pub fn root_filesystem(list: &str) -> Result<String> {
    let btrfs: Vec<&str> = list
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(_, kind)| kind.trim() == "btrfs")
        .map(|(dev, _)| dev.trim())
        .collect();
    match btrfs.as_slice() {
        [one] => Ok((*one).to_string()),
        [] => bail!(
            "the image has no btrfs file system; a j274 build writes the agent into a btrfs root \
             with a `{ROOT_SUBVOLUME}` subvolume, as Fedora Asahi Remix lays it out (file systems: \
             {})",
            list.trim().replace('\n', ", ")
        ),
        many => bail!(
            "the image has {} btrfs file systems ({}), and the build cannot tell which is the root",
            many.len(),
            many.join(", ")
        ),
    }
}

/// The files the script uploads, staged on the host.
pub struct Staged<'a> {
    pub agent: &'a Path,
    pub unit: &'a Path,
    pub device_timeout: &'a Path,
    pub setup_port: &'a Path,
}

/// The guestfish script that writes the agent into the root on `device`.
pub fn install_script(disk: &Path, device: &str, files: &Staged<'_>) -> Result<String> {
    ensure!(
        device.starts_with("/dev/") && !device.contains([' ', '"', '\n']),
        "unexpected root device {device}"
    );
    let mut s = add_disk(disk)?;
    let label = |s: &mut String, cmd: &str, label: &str, path: &str| {
        writeln!(s, "{cmd} security.selinux {label} {} {path}", label.len()).unwrap();
    };
    let agent = "/usr/local/lib/vmlab/vmlab-agent";
    let unit = "/etc/systemd/system/vmlab-agent.service";
    let wants = "/etc/systemd/system/multi-user.target.wants/vmlab-agent.service";
    let conf_d = "/etc/systemd/system.conf.d";
    let timeout = "/etc/systemd/system.conf.d/90-vmlab-device-timeout.conf";
    let setup_d = "/etc/systemd/system/initial-setup.service.d";
    let setup = "/etc/systemd/system/initial-setup.service.d/10-vmlab-agent-port.conf";
    writeln!(s, "mount btrfsvol:{device}/{ROOT_SUBVOLUME} /").unwrap();
    writeln!(s, "mkdir-p /usr/local/lib/vmlab").unwrap();
    writeln!(s, "upload {} {agent}", quote(files.agent)?).unwrap();
    writeln!(s, "chmod 0755 {agent}").unwrap();
    writeln!(s, "upload {} {unit}", quote(files.unit)?).unwrap();
    writeln!(s, "chmod 0644 {unit}").unwrap();
    writeln!(s, "mkdir-p /etc/systemd/system/multi-user.target.wants").unwrap();
    writeln!(s, "ln-sf {unit} {wants}").unwrap();
    label(&mut s, "setxattr", LIB_T, "/usr/local/lib/vmlab");
    label(&mut s, "setxattr", BIN_T, agent);
    label(&mut s, "setxattr", UNIT_T, unit);
    label(&mut s, "lsetxattr", UNIT_T, wants);
    writeln!(s, "mkdir-p {conf_d}").unwrap();
    writeln!(s, "upload {} {timeout}", quote(files.device_timeout)?).unwrap();
    writeln!(s, "chmod 0644 {timeout}").unwrap();
    label(&mut s, "setxattr", ETC_T, conf_d);
    label(&mut s, "setxattr", ETC_T, timeout);
    writeln!(s, "mkdir-p {setup_d}").unwrap();
    writeln!(s, "upload {} {setup}", quote(files.setup_port)?).unwrap();
    writeln!(s, "chmod 0644 {setup}").unwrap();
    label(&mut s, "setxattr", UNIT_T, setup_d);
    label(&mut s, "setxattr", UNIT_T, setup);
    writeln!(s, "umount-all").unwrap();
    Ok(s)
}

/// Write the agent of the staged bootstrap directory into the root of the
/// raw disk at `disk`, which is the build's own copy.
pub async fn install_agent(
    disk: &Path,
    staged: &Path,
    arch: &str,
    log: &crate::scripting::OutputSink,
) -> Result<()> {
    let (disk, staged, arch) = (disk.to_path_buf(), staged.to_path_buf(), arch.to_string());
    let log = log.clone();
    tokio::task::spawn_blocking(move || install_agent_blocking(&disk, &staged, &arch, &log))
        .await
        .context("the agent install task panicked")?
}

fn install_agent_blocking(
    disk: &Path,
    staged: &Path,
    arch: &str,
    log: &crate::scripting::OutputSink,
) -> Result<()> {
    let agent = staged.join("linux").join(arch).join("vmlab-agent");
    ensure!(
        agent.is_file(),
        "no {arch} Linux agent was staged at {} to write into the image's root",
        agent.display()
    );
    let dir = disk
        .parent()
        .context("the disk image has no parent directory")?
        .join("asahi-agent");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let unit = dir.join("vmlab-agent.service");
    let device_timeout = dir.join("90-vmlab-device-timeout.conf");
    let setup_port = dir.join("10-vmlab-agent-port.conf");
    for (path, text) in [
        (&unit, UNIT),
        (&device_timeout, DEVICE_TIMEOUT),
        (&setup_port, SETUP_PORT),
    ] {
        std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    }

    let list = guestfish(&format!("{}list-filesystems\n", add_disk(disk)?))?;
    let device = root_filesystem(&list)?;
    log(format!("j274: the image's root is {device}\n"));
    let script = install_script(
        disk,
        &device,
        &Staged {
            agent: &agent,
            unit: &unit,
            device_timeout: &device_timeout,
            setup_port: &setup_port,
        },
    )?;
    guestfish(&script)?;
    Ok(())
}

/// Run one guestfish script on its direct backend; its standard output.
fn guestfish(script: &str) -> Result<String> {
    use std::io::Write as _;
    let mut child = std::process::Command::new("guestfish")
        .env("LIBGUESTFS_BACKEND", "direct")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context(
            "running guestfish, which a board = \"j274\" build needs to write the agent into the \
             image's root (is libguestfs installed?)",
        )?;
    child
        .stdin
        .take()
        .context("guestfish has no standard input")?
        .write_all(script.as_bytes())
        .context("writing the guestfish script")?;
    let out = child.wait_with_output().context("waiting for guestfish")?;
    if !out.status.success() {
        bail!(
            "guestfish failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The listing of the Fedora Asahi Remix disk: the root is its btrfs.
    #[test]
    fn the_root_is_the_one_btrfs_file_system() {
        let list = "/dev/sda1: vfat\n/dev/sda2: ext4\n/dev/sda3: btrfs\n";
        assert_eq!(root_filesystem(list).unwrap(), "/dev/sda3");
        let none = root_filesystem("/dev/sda1: vfat\n/dev/sda2: ext4\n").unwrap_err();
        assert!(none.to_string().contains("no btrfs"), "{none}");
        let two = root_filesystem("/dev/sda2: btrfs\n/dev/sda3: btrfs\n").unwrap_err();
        assert!(two.to_string().contains("2 btrfs"), "{two}");
    }

    /// The script adds the disk in the M1's blocks, mounts the `root`
    /// subvolume, enables the unit and labels each file as the image's
    /// policy does, the length of each label beside it.
    #[test]
    fn the_script_writes_and_labels_the_agent() {
        let p = Path::new;
        let s = install_script(
            p("/w/sdcard.img"),
            "/dev/sda3",
            &Staged {
                agent: p("/s/vmlab-agent"),
                unit: p("/w/u"),
                device_timeout: p("/w/t"),
                setup_port: p("/w/s"),
            },
        )
        .unwrap();
        assert!(
            s.starts_with("add-drive \"/w/sdcard.img\" format:raw blocksize:4096\nrun\n"),
            "{s}"
        );
        assert!(s.contains("mount btrfsvol:/dev/sda3/root /\n"), "{s}");
        assert!(
            s.contains("upload \"/s/vmlab-agent\" /usr/local/lib/vmlab/vmlab-agent\n"),
            "{s}"
        );
        assert!(s.contains("ln-sf /etc/systemd/system/vmlab-agent.service /etc/systemd/system/multi-user.target.wants/vmlab-agent.service\n"), "{s}");
        assert!(
            s.contains(&format!(
                "setxattr security.selinux {BIN_T} {} /usr/local/lib/vmlab/vmlab-agent\n",
                BIN_T.len()
            )),
            "{s}"
        );
        assert!(s.contains("lsetxattr security.selinux system_u:object_r:systemd_unit_file_t:s0 40 /etc/systemd/system/multi-user.target.wants/vmlab-agent.service\n"), "{s}");
        assert!(
            s.contains("/etc/systemd/system/initial-setup.service.d/10-vmlab-agent-port.conf"),
            "{s}"
        );
        assert!(s.ends_with("umount-all\n"), "{s}");
    }

    #[test]
    fn a_path_guestfish_cannot_read_is_refused() {
        assert!(quote(Path::new("/w/a\"b")).is_err());
        assert!(add_disk(Path::new("/w/a\nb")).is_err());
        let bad = install_script(
            Path::new("/w/d"),
            "/dev/sda3 rm",
            &Staged {
                agent: Path::new("/a"),
                unit: Path::new("/u"),
                device_timeout: Path::new("/t"),
                setup_port: Path::new("/s"),
            },
        );
        assert!(bad.is_err());
    }

    /// The unit is the bootstrap's own, so an agent repair finds the
    /// install it knows.
    #[test]
    fn the_unit_is_the_bootstraps() {
        let install = include_str!("bootstrap/install.sh");
        assert!(install.contains(UNIT), "install.sh's unit differs");
        assert!(
            install.contains(DEVICE_TIMEOUT.trim_end()),
            "install.sh's drop-in differs"
        );
    }
}
