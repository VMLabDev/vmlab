//! Stage the build-only "VMLAB" guest ISO: the vmlab-agent binaries plus a
//! per-OS install script, attached as an extra `media {}` ISO to build VMs
//! only. The template's own unattended-install hook (cloud-init runcmd,
//! subiquity late-commands, autounattend FirstLogonCommands) mounts the ISO
//! and runs the script — the guest installs the agent itself, so no host
//! channel is needed before the agent exists. Sealed templates and clones
//! never see this ISO.
//!
//! Layout:
//!
//! ```text
//! install.sh                    POSIX sh, all Linux distros
//! install.cmd                   Windows batch (FirstLogonCommands); on a
//!                               5.x/4.x kernel it defers to install-nt.cmd
//! install-nt.cmd                NT4 through XP/2003: the legacy agent as a service
//! install-9x.bat                Windows 95/98/ME: the legacy agent via RunServices
//! INSTALL.BAT                   DOS: the legacy agent from FDAUTO.BAT / AUTOEXEC.BAT
//! linux/<arch>/vmlab-agent      static musl binary (when built)
//! windows/x86_64/vmlab-agent.exe  (when built)
//! windows/ivshmem/install-ivshmem.ps1  the apps console's Red Hat IVSHMEM
//! windows/ivshmem/ivshmem/*     driver (H8), x86_64 only and when the guest
//!                               bundle holds it; install.cmd stages it in
//!                               the driver store with `-Stage`
//! macos/vmlab-agent             Intel macOS (when built, x86_64 only), with
//! macos/install.sh              its installer, run from the Recovery
//! macos/firstboot.sh            Terminal, and the one-shot first-boot
//!                               account creation that installer arms
//! legacy/nt/vmlab-agent-legacy.exe  (when built; PRD §7.4's legacy tier)
//! legacy/9x/vmlab-agent-legacy.exe  (when built)
//! legacy/dos/VMLABAGT.EXE       (when built; 8.3 throughout, DOS reads no Joliet)
//! legacy/temple/VmlabAgt.HC     (the HolyC source; TempleOS reads no ISO 9660,
//!                               so a provision types it — for the record only)
//! VERSION                       staged asset stamps, one `<os> <stamp>` line each
//! ```
//!
//! The install scripts are embedded in the vmlab binary (version-locked —
//! no asset-sync problem) from `bootstrap/`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::agent_asset::{AgentOs, candidate_dirs, ensure_agent_asset_in};

const INSTALL_SH: &str = include_str!("bootstrap/install.sh");
const INSTALL_CMD: &str = include_str!("bootstrap/install.cmd");
const INSTALL_NT_CMD: &str = include_str!("bootstrap/install-nt.cmd");
const INSTALL_9X_BAT: &str = include_str!("bootstrap/install-9x.bat");
const INSTALL_DOS_BAT: &str = include_str!("bootstrap/INSTALL.BAT");
const MACOS_INSTALL_SH: &str = include_str!("bootstrap/macos-install.sh");
const MACOS_FIRSTBOOT_SH: &str = include_str!("bootstrap/macos-firstboot.sh");
/// The IVSHMEM installer of `vmlab machine install-window-driver`, which
/// install.cmd runs with `-Stage` at the template build (apps console H8).
const IVSHMEM_SCRIPT: &str = include_str!("../../guest/vdisplay-windows/install-ivshmem.ps1");
/// The Red Hat files of the guest bundle's `vdisplay-windows/x86_64/ivshmem/`.
const IVSHMEM_FILES: &[&str] = &["ivshmem.inf", "ivshmem.cat", "ivshmem.sys"];

/// A staged guest-ISO folder, ready for the media cache to pack.
#[derive(Debug)]
pub struct StagedGuestIso {
    pub dir: PathBuf,
    /// Asset version stamp per staged OS flavour, for the sealed metadata
    /// (pick by the verified handshake's `os`).
    pub versions: Vec<(AgentOs, String)>,
}

impl StagedGuestIso {
    pub fn version_for(&self, os: AgentOs) -> Option<&str> {
        self.versions
            .iter()
            .find(|(o, _)| *o == os)
            .map(|(_, v)| v.as_str())
    }
}

/// Stage `<work>/guest-iso` with every agent binary available for `arch`.
/// The guest OS isn't known at stage time (profiles carry no OS field), so
/// every flavour rides along when built — the legacy ones only for an x86
/// guest, the only kind they run on, and the macOS one only for x86_64, the
/// only Mac vmlab runs; at least one must exist — a build
/// that wants an agent but has no binary at all is an error, not a silently
/// agent-less template (set `agent = false` to opt out).
pub fn stage_guest_iso_dir(work: &Path, arch: &str) -> Result<StagedGuestIso> {
    stage_with_dirs(work, arch, &candidate_dirs())
}

fn stage_with_dirs(work: &Path, arch: &str, asset_dirs: &[PathBuf]) -> Result<StagedGuestIso> {
    let dir = work.join("guest-iso");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;

    write_script(&dir.join("install.sh"), INSTALL_SH)?;
    std::fs::write(dir.join("install.cmd"), INSTALL_CMD)?;
    std::fs::write(dir.join("install-nt.cmd"), INSTALL_NT_CMD)?;
    std::fs::write(dir.join("install-9x.bat"), dos_batch(INSTALL_9X_BAT))?;
    std::fs::write(dir.join("INSTALL.BAT"), dos_batch(INSTALL_DOS_BAT))?;

    let legacy_capable = matches!(arch, "x86" | "x86_64");
    let mut flavours = vec![AgentOs::Linux, AgentOs::Windows];
    if arch == "x86_64" {
        flavours.push(AgentOs::Macos);
    }
    if legacy_capable {
        flavours.extend([
            AgentOs::WindowsNt,
            AgentOs::Windows9x,
            AgentOs::Dos,
            AgentOs::TempleOs,
        ]);
    }
    let mut versions = Vec::new();
    let mut missing = Vec::new();
    for os in flavours {
        match ensure_agent_asset_in(asset_dirs, os, arch) {
            Ok(asset) => {
                let sub = match os {
                    AgentOs::Linux => dir.join("linux").join(arch),
                    AgentOs::Windows => dir.join("windows").join(arch),
                    AgentOs::Macos => dir.join("macos"),
                    AgentOs::WindowsNt => dir.join("legacy").join("nt"),
                    AgentOs::Windows9x => dir.join("legacy").join("9x"),
                    AgentOs::Dos => dir.join("legacy").join("dos"),
                    AgentOs::TempleOs => dir.join("legacy").join("temple"),
                }
                .join(os.binary());
                std::fs::create_dir_all(sub.parent().unwrap())?;
                std::fs::copy(&asset.path, &sub)
                    .with_context(|| format!("staging {}", asset.path.display()))?;
                // Recovery runs these from the ISO, which keeps Rock Ridge
                // modes: they ride along only with the binary they install.
                if os == AgentOs::Macos {
                    let macos = dir.join("macos");
                    write_script(&macos.join("install.sh"), MACOS_INSTALL_SH)?;
                    write_script(&macos.join("firstboot.sh"), MACOS_FIRSTBOOT_SH)?;
                }
                versions.push((os, asset.version));
            }
            Err(e) if e.is::<crate::agent_asset::MissingAgent>() => missing.push(format!("{e:#}")),
            Err(e) => return Err(e),
        }
    }
    if versions.is_empty() {
        bail!(
            "template wants a vmlab-agent but no binary exists for {arch}: {}",
            missing.join("; ")
        );
    }

    let stamp: String = versions
        .iter()
        .map(|(os, v)| format!("{} {v}\n", os.key()))
        .collect();
    std::fs::write(dir.join("VERSION"), stamp)?;
    if arch == "x86_64" {
        stage_window_driver(&dir, asset_dirs)?;
    }
    Ok(StagedGuestIso { dir, versions })
}

/// Stage the apps console's IVSHMEM driver under `windows/ivshmem/` from the
/// first of `asset_dirs` whose `vdisplay-windows/x86_64/ivshmem/` holds every
/// file of it. The script always rides along so it can report missing files
/// on Windows versions that need the driver.
fn stage_window_driver(dir: &Path, asset_dirs: &[PathBuf]) -> Result<()> {
    let staged = dir.join("windows").join("ivshmem");
    std::fs::create_dir_all(&staged)?;
    std::fs::write(staged.join("install-ivshmem.ps1"), IVSHMEM_SCRIPT)?;
    let Some(source) = asset_dirs
        .iter()
        .map(|root| root.join("vdisplay-windows/x86_64/ivshmem"))
        .find(|path| IVSHMEM_FILES.iter().all(|name| path.join(name).is_file()))
    else {
        return Ok(());
    };
    let files = staged.join("ivshmem");
    std::fs::create_dir_all(&files).with_context(|| format!("creating {}", files.display()))?;
    for name in IVSHMEM_FILES {
        std::fs::copy(source.join(name), files.join(name))
            .with_context(|| format!("staging {}", source.join(name).display()))?;
    }
    Ok(())
}

/// A shell script, executable: Rock Ridge carries the mode into the guest,
/// which runs it straight off the ISO.
fn write_script(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// A batch file as COMMAND.COM reads it: CRLF line endings. Windows 9x's
/// COMMAND.COM runs an LF-only batch as one unparseable line ("Bad command or
/// file name"); FreeDOS tolerates LF, which is how this went unnoticed until a
/// 9x guest ran one.
fn dos_batch(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// COMMAND.COM on Windows 9x and MS-DOS reads CRLF, plain-ASCII batch
    /// files; an LF-only one fails as "Bad command or file name".
    #[test]
    fn dos_batch_files_are_staged_crlf_and_ascii() {
        let assets = tempfile::tempdir().unwrap();
        let agent_dir = assets.path().join("agent/linux-x86_64");
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::write(agent_dir.join("vmlab-agent"), b"elf").unwrap();
        std::fs::write(agent_dir.join("VERSION"), "agent=abc").unwrap();
        let work = tempfile::tempdir().unwrap();
        let staged =
            stage_with_dirs(work.path(), "x86_64", &[assets.path().to_path_buf()]).unwrap();
        for name in ["install-9x.bat", "INSTALL.BAT"] {
            let bytes = std::fs::read(staged.dir.join(name)).unwrap();
            assert!(bytes.is_ascii(), "{name} is not plain ASCII");
            let lf = bytes.iter().filter(|&&b| b == b'\n').count();
            let crlf = bytes.windows(2).filter(|w| w == b"\r\n").count();
            assert!(lf > 0, "{name} is empty");
            assert_eq!(lf, crlf, "{name} has a bare LF");
        }
        assert_eq!(dos_batch("a\r\nb\nc\n"), "a\r\nb\r\nc\r\n");
    }

    /// The apps console's IVSHMEM driver rides on an x86_64 ISO when the
    /// guest bundle holds every file of it, beside the script that stages it,
    /// and install.cmd stages it with `-Stage` before the agent starts, so
    /// the base is sealed with the driver in its store (apps console H8).
    #[test]
    fn the_ivshmem_driver_rides_an_x86_64_iso_and_install_cmd_stages_it() {
        let assets = tempfile::tempdir().unwrap();
        for key in ["windows-x86_64", "windows-x86"] {
            let agent_dir = assets.path().join("agent").join(key);
            std::fs::create_dir_all(&agent_dir).unwrap();
            std::fs::write(agent_dir.join("vmlab-agent.exe"), b"pe").unwrap();
            std::fs::write(agent_dir.join("VERSION"), "agent=abc").unwrap();
        }
        let driver = assets.path().join("vdisplay-windows/x86_64/ivshmem");
        std::fs::create_dir_all(&driver).unwrap();
        for name in IVSHMEM_FILES {
            std::fs::write(driver.join(name), name.as_bytes()).unwrap();
        }
        let dirs = [assets.path().to_path_buf()];

        let work = tempfile::tempdir().unwrap();
        let staged = stage_with_dirs(work.path(), "x86_64", &dirs).unwrap();
        let root = staged.dir.join("windows/ivshmem");
        assert_eq!(
            std::fs::read_to_string(root.join("install-ivshmem.ps1")).unwrap(),
            IVSHMEM_SCRIPT
        );
        for name in IVSHMEM_FILES {
            assert_eq!(
                std::fs::read(root.join("ivshmem").join(name)).unwrap(),
                name.as_bytes()
            );
        }

        // Another arch carries nothing. An incomplete bundle carries only the
        // script, which can report the missing package on a supported guest.
        let other = tempfile::tempdir().unwrap();
        let staged = stage_with_dirs(other.path(), "x86", &dirs).unwrap();
        assert!(!staged.dir.join("windows/ivshmem").exists());
        std::fs::remove_file(driver.join("ivshmem.sys")).unwrap();
        let partial = tempfile::tempdir().unwrap();
        stage_window_driver(partial.path(), &dirs).unwrap();
        let partial = partial.path().join("windows/ivshmem");
        assert!(partial.join("install-ivshmem.ps1").is_file());
        assert!(!partial.join("ivshmem").exists());

        let lines: Vec<&str> = INSTALL_CMD.lines().map(str::trim).collect();
        let stage = lines
            .iter()
            .position(|l| {
                l.starts_with("powershell.exe")
                    && l.contains(r"windows\ivshmem\install-ivshmem.ps1")
                    && l.ends_with("-Stage")
            })
            .expect("install.cmd runs the IVSHMEM script with -Stage");
        let start = lines
            .iter()
            .position(|l| *l == "sc start vmlab-agent")
            .unwrap();
        let install = lines.iter().position(|l| *l == ":install").unwrap();
        let call = lines
            .iter()
            .position(|l| l.starts_with("call :install >"))
            .unwrap();
        assert!(call < start && start < install && install < stage);
        assert!(lines[install + 1..stage].windows(5).any(|branch| {
            branch[0] == r#"ver | find "Version 6." >nul && ("#
                && branch[1] == "echo vmlab-ivshmem: skipped"
                && branch[3] == "exit /b 0"
                && branch[4] == ")"
        }));
        assert_eq!(lines[stage + 1], "exit /b %errorlevel%");
    }

    /// `-Stage` is the build machine's run: it refuses neither a missing
    /// window device, Secure Boot nor an older Windows, and still pins the
    /// Red Hat signer.
    #[test]
    fn the_ivshmem_script_stages_without_a_device() {
        let s = IVSHMEM_SCRIPT;
        // PowerShell takes `param` only as the script's first statement.
        let first = s
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'));
        assert_eq!(first, Some("param([switch]$Stage)"));
        assert!(s.contains("if ($pci.Count -eq 0 -and -not $Stage) { throw"));
        assert!(s.contains("if ($secureBoot -and -not $Stage) {"));
        assert!(s.contains("66ED6843B0F6DC9B636C6814E53A26983EF32B4E"));
        assert!(s.contains("this guest is build $build, so it is not staged"));
        assert!(s.contains("staged in the driver store"));
    }

    /// Run the Linux install script offline (`--root`) into a fresh tree, as
    /// a guest whose `uname -m` answers `arch`: the script finds its agent
    /// binary beside it, so one for `arch` is staged there.
    #[cfg(unix)]
    fn install_offline_as(arch: &str) -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let iso = tempfile::tempdir().unwrap();
        write_script(&iso.path().join("install.sh"), INSTALL_SH).unwrap();
        let bin = iso.path().join("linux").join(arch);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("vmlab-agent"), b"elf").unwrap();
        let fake = iso.path().join("fake-bin");
        std::fs::create_dir_all(&fake).unwrap();
        let uname = fake.join("uname");
        std::fs::write(&uname, format!("#!/bin/sh\necho {arch}\n")).unwrap();
        std::fs::set_permissions(&uname, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The tree of an installed systemd distro, as the offline mode finds it.
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc/systemd/system")).unwrap();
        let path = format!(
            "{}:{}",
            fake.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = std::process::Command::new("sh")
            .arg(iso.path().join("install.sh"))
            .arg("--root")
            .arg(root.path())
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "install.sh --root as {arch}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        root
    }

    /// A riscv64 guest runs on an emulated CPU, where udev can name a disk
    /// later than Fedora's 45 s device timeout, or a mount can outlast its
    /// 45 s start timeout, and the first boot of a clone then stops in
    /// emergency mode (card #1491). The installer gives a riscv64 systemd
    /// guest's device jobs and unit starts five minutes, and leaves every
    /// other arch's systemd as its distro made it.
    #[cfg(unix)]
    #[test]
    fn a_riscv64_guest_gets_a_device_timeout_that_an_emulated_boot_does_not_reach() {
        let dropin = "etc/systemd/system.conf.d/90-vmlab-device-timeout.conf";
        let riscv = install_offline_as("riscv64");
        let conf = std::fs::read_to_string(riscv.path().join(dropin)).unwrap();
        let settings: Vec<&str> = conf
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        assert_eq!(
            settings,
            [
                "[Manager]",
                "DefaultDeviceTimeoutSec=5min",
                "DefaultTimeoutStartSec=5min"
            ]
        );
        assert!(
            riscv
                .path()
                .join("etc/systemd/system/vmlab-agent.service")
                .exists()
        );

        let x86 = install_offline_as("x86_64");
        assert!(!x86.path().join(dropin).exists());
        assert!(
            !x86.path().join("etc/systemd/system.conf.d").exists(),
            "an x86_64 guest keeps its distro's device timeout"
        );
        assert!(
            x86.path()
                .join("etc/systemd/system/vmlab-agent.service")
                .exists()
        );
    }

    #[test]
    fn stages_scripts_and_available_binaries() {
        let assets = tempfile::tempdir().unwrap();
        let agent_dir = assets.path().join("agent/linux-x86_64");
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::write(agent_dir.join("vmlab-agent"), b"elf").unwrap();
        std::fs::write(agent_dir.join("VERSION"), "agent=abc\n").unwrap();

        let work = tempfile::tempdir().unwrap();
        let staged =
            stage_with_dirs(work.path(), "x86_64", &[assets.path().to_path_buf()]).unwrap();

        assert!(staged.dir.join("install.sh").exists());
        assert!(staged.dir.join("install.cmd").exists());
        assert!(staged.dir.join("install-nt.cmd").exists());
        assert!(staged.dir.join("install-9x.bat").exists());
        assert!(staged.dir.join("INSTALL.BAT").exists());
        assert!(staged.dir.join("linux/x86_64/vmlab-agent").exists());
        assert!(
            !staged.dir.join("legacy").exists(),
            "nothing legacy was built"
        );
        assert_eq!(staged.version_for(AgentOs::Linux), Some("agent=abc"));
        assert_eq!(staged.version_for(AgentOs::Windows), None);
        let stamp = std::fs::read_to_string(staged.dir.join("VERSION")).unwrap();
        assert_eq!(stamp, "linux agent=abc\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(staged.dir.join("install.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }
    }

    /// The NT install runs the agent as a LocalSystem service, so the
    /// directory it runs from must not keep the ACL it inherits from the root
    /// of `C:` (full control for Everyone on NT4 and Windows 2000). The script
    /// has the binary on the ISO take the directory for Administrators and
    /// SYSTEM before anything is copied into it and again after the copy, and
    /// stops when either fails
    /// (docs/reviews/legacy-agents.md F3).
    #[test]
    fn the_nt_install_secures_its_directory_before_the_service_binary_lands() {
        let lines: Vec<&str> = INSTALL_NT_CMD.lines().map(str::trim).collect();
        let at = |what: &str, wanted: &dyn Fn(&str) -> bool| {
            lines
                .iter()
                .position(|l| !l.starts_with("rem ") && wanted(l))
                .unwrap_or_else(|| panic!("install-nt.cmd has no line that {what}"))
        };
        let mkdir = at("creates the directory", &|l| {
            l.contains("mkdir %VMLAB_DIR%")
        });
        let secure = at("secures the directory", &|l| {
            l.starts_with("\"%~dp0legacy\\nt\\vmlab-agent-legacy.exe\"")
                && l.ends_with("--secure-dir %VMLAB_DIR%")
        });
        let copy = at("copies the binary", &|l| l.starts_with("copy "));
        let install = at("registers the service", &|l| l.ends_with("--install"));
        assert!(
            mkdir < secure && secure < copy && copy < install,
            "order is mkdir, --secure-dir, copy, --install: {lines:#?}"
        );
        // Once more after the copy, so the binary's own ACL is explicit.
        let again = lines[copy..install]
            .iter()
            .position(|l| *l == lines[secure])
            .map(|at| copy + at)
            .expect("install-nt.cmd secures the directory again after the copy");
        for at in [secure, again] {
            assert_eq!(
                lines[at + 1],
                "if errorlevel 1 exit /b 1",
                "a directory that could not be secured stops the install"
            );
        }
    }

    /// The Rust agent runs as a LocalSystem service from
    /// `C:\ProgramData\vmlab`, and a directory made with `mkdir` under
    /// `C:\ProgramData` inherits an access list in which every local account
    /// may create files. A DLL dropped beside the service executable is
    /// loaded into the service. So the script gives the directory to
    /// Administrators and sets an explicit list — nothing inherited, SYSTEM
    /// and Administrators full, Users read and execute — before the binary
    /// is copied into it, and stops when that fails
    /// (docs/reviews/guest-agents-2.md G2).
    #[test]
    fn the_windows_install_secures_its_directory_before_the_service_binary_lands() {
        let lines: Vec<&str> = INSTALL_CMD.lines().map(str::trim).collect();
        let at = |what: &str, wanted: &dyn Fn(&str) -> bool| {
            lines
                .iter()
                .position(|l| !l.starts_with("rem ") && wanted(l))
                .unwrap_or_else(|| panic!("install.cmd has no line that {what}"))
        };
        let mkdir = at("creates the directory", &|l| {
            l.contains("mkdir \"%VMLAB_DIR%\"")
        });
        let owner = at("gives the directory to Administrators", &|l| {
            l.starts_with("icacls \"%VMLAB_DIR%\" /setowner *S-1-5-32-544")
        });
        let acl = at("sets the access list", &|l| {
            l.starts_with("icacls \"%VMLAB_DIR%\" /inheritance:r /grant:r ")
        });
        let copy = at("copies the binary", &|l| l.starts_with("copy "));
        let create = at("registers the service", &|l| l.starts_with("sc create "));
        assert!(
            mkdir < owner && owner < acl && acl < copy && copy < create,
            "order is mkdir, owner, access list, copy, sc create: {lines:#?}"
        );
        let granted: Vec<&str> = lines[acl]
            .split_whitespace()
            .skip_while(|w| *w != "/grant:r")
            .skip(1)
            .take_while(|w| !w.starts_with('/'))
            .collect();
        assert_eq!(
            granted,
            [
                "*S-1-5-18:(OI)(CI)F",
                "*S-1-5-32-544:(OI)(CI)F",
                "*S-1-5-32-545:(OI)(CI)RX"
            ],
            "SYSTEM and Administrators full, Users read and execute, nobody else"
        );
        for at in [owner, acl] {
            assert_eq!(
                lines[at + 1],
                "if errorlevel 1 exit /b 1",
                "a directory that could not be secured stops the install"
            );
        }
    }

    /// The legacy flavours ride along for an x86 guest at their 8.3-safe
    /// paths, and are left out of an arch no legacy guest has.
    #[test]
    fn stages_legacy_flavours_for_x86_only() {
        let assets = tempfile::tempdir().unwrap();
        for (key, bin) in [
            ("windows-nt-x86", "vmlab-agent-legacy.exe"),
            ("windows-9x-x86", "vmlab-agent-legacy.exe"),
            ("dos-i386", "VMLABAGT.EXE"),
            ("templeos", "VmlabAgt.HC"),
            ("linux-aarch64", "vmlab-agent"),
        ] {
            let d = assets.path().join("agent").join(key);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(bin), b"bin").unwrap();
            std::fs::write(d.join("VERSION"), "agent-legacy=xyz\n").unwrap();
        }

        let work = tempfile::tempdir().unwrap();
        let staged = stage_with_dirs(work.path(), "x86", &[assets.path().to_path_buf()]).unwrap();
        assert!(staged.dir.join("legacy/nt/vmlab-agent-legacy.exe").exists());
        assert!(staged.dir.join("legacy/9x/vmlab-agent-legacy.exe").exists());
        assert!(staged.dir.join("legacy/dos/VMLABAGT.EXE").exists());
        assert!(staged.dir.join("legacy/temple/VmlabAgt.HC").exists());
        assert_eq!(
            staged.version_for(AgentOs::WindowsNt),
            Some("agent-legacy=xyz")
        );
        assert_eq!(staged.version_for(AgentOs::Dos), Some("agent-legacy=xyz"));
        let stamp = std::fs::read_to_string(staged.dir.join("VERSION")).unwrap();
        assert!(stamp.contains("windows-nt agent-legacy=xyz\n"), "{stamp}");
        assert!(stamp.contains("dos agent-legacy=xyz\n"), "{stamp}");

        let work = tempfile::tempdir().unwrap();
        let staged =
            stage_with_dirs(work.path(), "aarch64", &[assets.path().to_path_buf()]).unwrap();
        assert!(!staged.dir.join("legacy").exists());
        assert_eq!(staged.version_for(AgentOs::WindowsNt), None);
    }

    /// The macOS agent rides along for an x86_64 guest under `macos/`, with
    /// the installer Recovery runs and the first-boot script it arms, all
    /// executable; neither script is staged without the binary they install.
    #[test]
    fn stages_the_macos_flavour_and_its_scripts_for_x86_64_only() {
        use std::os::unix::fs::PermissionsExt;
        let assets = tempfile::tempdir().unwrap();
        for key in ["macos-x86_64", "linux-x86_64", "linux-aarch64"] {
            let d = assets.path().join("agent").join(key);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("vmlab-agent"), b"bin").unwrap();
            std::fs::write(d.join("VERSION"), "agent=mac\n").unwrap();
        }
        let work = tempfile::tempdir().unwrap();
        let staged =
            stage_with_dirs(work.path(), "x86_64", &[assets.path().to_path_buf()]).unwrap();
        for name in ["vmlab-agent", "install.sh", "firstboot.sh"] {
            let path = staged.dir.join("macos").join(name);
            assert!(path.exists(), "macos/{name} was not staged");
            if name != "vmlab-agent" {
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o755, "macos/{name}");
            }
        }
        assert_eq!(staged.version_for(AgentOs::Macos), Some("agent=mac"));
        let stamp = std::fs::read_to_string(staged.dir.join("VERSION")).unwrap();
        assert!(stamp.contains("macos agent=mac\n"), "{stamp}");

        let work = tempfile::tempdir().unwrap();
        let staged =
            stage_with_dirs(work.path(), "aarch64", &[assets.path().to_path_buf()]).unwrap();
        assert!(!staged.dir.join("macos").exists());
        assert_eq!(staged.version_for(AgentOs::Macos), None);
    }

    /// Both macOS scripts are POSIX sh that parses, and the installer writes
    /// exactly the paths the agent and the first-boot daemon are run from.
    #[test]
    fn the_macos_scripts_parse_and_agree_on_their_paths() {
        for (name, text) in [
            ("install.sh", MACOS_INSTALL_SH),
            ("firstboot.sh", MACOS_FIRSTBOOT_SH),
        ] {
            let out = std::process::Command::new("sh")
                .args(["-n", "-c", text])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        for path in [
            "/Library/vmlab/vmlab-agent",
            "/Library/LaunchDaemons/dev.vmlab.agent.plist",
            "/Library/vmlab/firstboot.conf",
            "/Library/LaunchDaemons/dev.vmlab.firstboot.plist",
        ] {
            assert!(MACOS_INSTALL_SH.contains(path), "install.sh: {path}");
        }
        for path in [
            "/Library/vmlab/firstboot.conf",
            "/Library/LaunchDaemons/dev.vmlab.firstboot.plist",
        ] {
            assert!(MACOS_FIRSTBOOT_SH.contains(path), "firstboot.sh: {path}");
        }
        assert!(MACOS_INSTALL_SH.contains(".AppleSetupDone"));
        assert!(
            MACOS_INSTALL_SH.contains("rm -f \"$data/private/var/db/.AppleSetupTermsOfService\"")
        );
        assert!(MACOS_FIRSTBOOT_SH.contains("sysadminctl -addUser"));
    }

    /// FreeDOS 1.2+ boots C:\FDAUTO.BAT and never reads AUTOEXEC.BAT, so the
    /// DOS script registers the agent in FDAUTO.BAT where it exists — a line
    /// in AUTOEXEC.BAT alone left a FreeDOS clone with no agent after its
    /// first reboot. The append is preceded by a bare line break, so a file
    /// ending without one cannot swallow it into its last line.
    #[test]
    fn dos_script_registers_in_fdauto_where_it_exists() {
        let lines: Vec<&str> = INSTALL_DOS_BAT.lines().map(str::trim).collect();
        let pos = |l: &str| {
            lines
                .iter()
                .position(|x| *x == l)
                .unwrap_or_else(|| panic!("INSTALL.BAT has no line {l:?}"))
        };
        let default = pos(r"SET VMLAUTO=C:\AUTOEXEC.BAT");
        let freedos = pos(r"IF EXIST C:\FDAUTO.BAT SET VMLAUTO=C:\FDAUTO.BAT");
        let find = pos(r#"FIND "VMLABAGT" %VMLAUTO% >NUL"#);
        let gap = pos(r"ECHO.>>%VMLAUTO%");
        let append = pos(r"ECHO C:\VMLAB\VMLABAGT.EXE>>%VMLAUTO%");
        assert!(default < freedos && freedos < find && find < gap && gap < append);
        assert!(
            !lines
                .iter()
                .any(|l| !l.starts_with("REM") && l.contains(">>C:\\AUTOEXEC.BAT")),
            "the agent line must follow VMLAUTO, not a fixed AUTOEXEC.BAT"
        );
    }

    #[test]
    fn a_stamped_flavour_does_not_hide_a_missing_stamp() {
        let assets = tempfile::tempdir().unwrap();
        let linux = assets.path().join("agent/linux-x86_64");
        let dos = assets.path().join("agent/dos-i386");
        std::fs::create_dir_all(&linux).unwrap();
        std::fs::create_dir_all(&dos).unwrap();
        std::fs::write(linux.join("vmlab-agent"), b"elf").unwrap();
        std::fs::write(linux.join("VERSION"), "agent=abc").unwrap();
        std::fs::write(dos.join("VMLABAGT.EXE"), b"dos").unwrap();
        let work = tempfile::tempdir().unwrap();
        let err =
            stage_with_dirs(work.path(), "x86_64", &[assets.path().to_path_buf()]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("dos-i386/VERSION"), "{msg}");
        assert!(msg.contains("build-agent-legacy.sh dos-i386"), "{msg}");
    }

    #[test]
    fn no_binaries_at_all_is_an_error() {
        let assets = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let err =
            stage_with_dirs(work.path(), "riscv64", &[assets.path().to_path_buf()]).unwrap_err();
        assert!(format!("{err}").contains("no binary exists for riscv64"));
    }
}
