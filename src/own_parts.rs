//! The parts of this vmlab's own install (PRD §4, rules L3 and L4 of
//! `docs/plans/machine-install/DESIGN.md`).
//!
//! An install for the whole machine is one folder for each version, with
//! `bin/vmlab` and its parts beside `bin/`: `guest/`, `hv/bin/` and
//! `config-weave/`. They come before every other place, so a vmlab never runs
//! the parts of another version by accident. A build from source and an
//! install in a home have no such folders, and look where they always did.
//! The helper of the fast path and the port service are in `bin/` itself,
//! where `vmlab` looks for them in every install.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::host::HostConfig;
use crate::labd::hypervisor::vmlab_hv;

/// The folder of the versions of an install for the whole machine (L1).
const MACHINE: &str = "/usr/local/lib/vmlab";

/// The version of this vmlab, which a vmlab-hv of the same release has too.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long a vmlab-hv may take to say its version.
const ANSWER: Duration = Duration::from_secs(10);

/// The folder of a version, from the real path of its `bin/vmlab`.
#[derive(Debug, Clone)]
pub(crate) struct OwnParts {
    root: Option<PathBuf>,
}

impl OwnParts {
    /// Those of the running vmlab. `/proc/self/exe` has no links in it.
    pub(crate) fn of_this_vmlab() -> Self {
        match crate::paths::self_exe() {
            Ok(exe) => Self::beside(&exe),
            Err(_) => Self { root: None },
        }
    }

    pub(crate) fn beside(exe: &Path) -> Self {
        let root = exe.parent().and_then(Path::parent);
        Self {
            root: root.map(Path::to_path_buf),
        }
    }

    /// Whether `install.sh` put this vmlab there for the whole machine.
    pub(crate) fn is_of_the_machine(&self) -> bool {
        self.root.as_deref().and_then(Path::parent) == Some(Path::new(MACHINE))
    }

    /// What mends a vmlab-hv that is not there. An install for the whole
    /// machine brings its own, unless `vmlab_hv` names another one.
    pub(crate) fn missing_hypervisor(&self, host: &HostConfig) -> &'static str {
        if self.is_of_the_machine() && host.vmlab_hv.is_none() {
            concat!(
                "This install for the whole machine is not complete. Install it again: \
                 curl -fsSL https://vmlab.io/install.sh | sh -s -- --version ",
                env!("CARGO_PKG_VERSION")
            )
        } else {
            "Install vmlab-hv-<version>-linux-x86_64.tar.gz from the same vmlab \
             GitHub release; keep its directories together and add bin/ to PATH, \
             or set host.vmlab_hv in ~/.config/vmlab/config.wcl to bin/vmlab-hv."
        }
    }

    fn folder(&self, name: &str) -> Option<PathBuf> {
        let folder = self.root.as_ref()?.join(name);
        folder.is_dir().then_some(folder)
    }

    /// The kernels, agents and firmware of the guests.
    pub(crate) fn guest(&self) -> Option<PathBuf> {
        self.folder("guest")
    }

    /// The folder with the config-weave binaries.
    pub(crate) fn config_weave(&self) -> Option<PathBuf> {
        self.folder("config-weave")
    }

    /// A program of the vmlab-hv bundle.
    pub(crate) fn hv_program(&self, name: &str) -> Option<PathBuf> {
        let program = self.folder("hv/bin")?.join(name);
        program.is_file().then_some(program)
    }

    /// The vmlab-hv that runs the machines: the one of the host configuration,
    /// else the own one, else the one on `PATH`.
    pub(crate) fn hypervisor(&self, host: &HostConfig) -> PathBuf {
        host.vmlab_hv
            .clone()
            .or_else(|| self.hv_program(vmlab_hv::BINARY))
            .unwrap_or_else(|| PathBuf::from(vmlab_hv::BINARY))
    }
}

/// [`OwnParts::hypervisor`] for the running vmlab.
pub(crate) fn hypervisor(host: &HostConfig) -> PathBuf {
    OwnParts::of_this_vmlab().hypervisor(host)
}

/// What to say when `vmlab_hv` in the host configuration names a vmlab-hv of
/// another version (L4). Nothing without the setting, and nothing for a
/// program that does not run: the start itself fails on that one.
pub(crate) async fn other_hypervisor(host: &HostConfig) -> Option<String> {
    let binary = host.vmlab_hv.as_deref()?;
    let asked = tokio::process::Command::new(binary)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(ANSWER, asked).await.ok()?.ok()?;
    let answer = String::from_utf8_lossy(&out.stdout);
    other_version(binary, VERSION, out.status.code(), &answer)
}

/// The judgement of [`other_hypervisor`]. Exit code 2 is the answer of a
/// vmlab-hv from before it knew `--version`.
fn other_version(binary: &Path, mine: &str, code: Option<i32>, answer: &str) -> Option<String> {
    let theirs = match code {
        Some(0) => match answer.trim().strip_prefix("vmlab-hv ") {
            Some(theirs) if theirs == mine => return None,
            Some(theirs) => format!("vmlab-hv {theirs}"),
            None => "a program that does not say which vmlab-hv it is".into(),
        },
        Some(2) => "an older vmlab-hv, which does not say its version".into(),
        _ => return None,
    };
    Some(format!(
        "`vmlab_hv` in the host configuration (~/.config/vmlab/config.wcl) names {}, which is \
         {theirs}, but this is vmlab {mine}. Machines can fail with a vmlab-hv of another \
         version. Remove the setting, or set it to the vmlab-hv of this version",
        binary.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn a_version_folder_has_its_own_parts_and_a_setting_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(&root.join("guest/x86_64/vmlinuz"));
        put(&root.join("hv/bin/vmlab-hv"));
        put(&root.join("config-weave/config-weave-linux-x86_64"));
        let own = OwnParts::beside(&root.join("bin/vmlab"));
        assert_eq!(own.guest(), Some(root.join("guest")));
        assert_eq!(own.config_weave(), Some(root.join("config-weave")));
        assert_eq!(own.hv_program("vmlab-hv-viewer"), None);
        let mut host = HostConfig::default();
        assert_eq!(own.hypervisor(&host), root.join("hv/bin/vmlab-hv"));
        host.vmlab_hv = Some("/opt/hv/bin/vmlab-hv".into());
        assert_eq!(own.hypervisor(&host), Path::new("/opt/hv/bin/vmlab-hv"));
    }

    #[test]
    fn a_missing_hypervisor_of_the_machine_needs_the_installer_again() {
        let mut host = HostConfig::default();
        let machine = OwnParts::beside(Path::new("/usr/local/lib/vmlab/1.2.3-0123abcd/bin/vmlab"));
        let again = format!("install.sh | sh -s -- --version {VERSION}");
        assert!(machine.missing_hypervisor(&host).contains(&again));
        for other in ["/usr/local/bin/vmlab", "/home/ann/.local/bin/vmlab"] {
            let text = OwnParts::beside(Path::new(other)).missing_hypervisor(&host);
            assert!(text.contains("add bin/ to PATH"), "{other}: {text}");
        }
        // The setting names a program that the installer does not bring.
        host.vmlab_hv = Some("/opt/hv/bin/vmlab-hv".into());
        assert!(machine.missing_hypervisor(&host).contains("vmlab_hv"));
    }

    #[test]
    fn a_build_from_source_has_none() {
        let tmp = tempfile::tempdir().unwrap();
        // What `build/hv.py` leaves in target/ is no bundle.
        put(&tmp.path().join("hv/release/vmlab-hv"));
        let own = OwnParts::beside(&tmp.path().join("release/vmlab"));
        assert_eq!(own.guest(), None);
        assert_eq!(own.config_weave(), None);
        assert_eq!(
            own.hypervisor(&HostConfig::default()),
            Path::new("vmlab-hv")
        );
    }

    #[test]
    fn another_version_is_named_with_the_setting() {
        let say = |code, answer| other_version(Path::new("/opt/hv"), "1.2.3-alpha", code, answer);
        assert_eq!(say(Some(0), "vmlab-hv 1.2.3-alpha\n"), None);
        // It does not run, which is another fault.
        assert_eq!(say(Some(127), ""), None);
        assert_eq!(say(None, ""), None);
        for (code, answer, theirs) in [
            (0, "vmlab-hv 1.2.3\n", "vmlab-hv 1.2.3,"),
            (0, "hello", "does not say which"),
            (2, "", "an older vmlab-hv"),
        ] {
            let text = say(Some(code), answer).unwrap();
            for part in [theirs, "`vmlab_hv`", "/opt/hv", "vmlab 1.2.3-alpha"] {
                assert!(text.contains(part), "{text}");
            }
        }
    }

    #[tokio::test]
    async fn only_a_set_hypervisor_is_asked() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let hv = tmp.path().join("vmlab-hv");
        let mut host = HostConfig::default();
        assert_eq!(other_hypervisor(&host).await, None);
        host.vmlab_hv = Some(hv.clone());
        assert_eq!(other_hypervisor(&host).await, None);
        let script = "#!/bin/sh\n[ \"$1\" = --version ] && echo vmlab-hv 0.0.1\n";
        // Written by a child: a fork of another test must not hold it open.
        let wrote = std::process::Command::new("sh")
            .args(["-c", "printf %s \"$1\" > \"$2\"", "sh", script])
            .arg(&hv)
            .status()
            .unwrap();
        assert!(wrote.success());
        std::fs::set_permissions(&hv, std::fs::Permissions::from_mode(0o755)).unwrap();
        let text = other_hypervisor(&host).await.unwrap();
        assert!(text.contains("vmlab-hv 0.0.1"), "{text}");
    }
}
