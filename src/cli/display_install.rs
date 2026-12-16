//! Explicit installation through the existing agent file and execution channels.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::daemon::remote;
use super::lab::{lab_client_for, lab_status, load_lab_here, push_via_agent, rt};
use crate::config::model::{GpuMode, Vm};
use crate::proto::LabRequest;

const GUEST_PACKAGE: &str = r"C:\ProgramData\vmlab\display";
const REQUIRED: &[&str] = &[
    "vmlab-display.inf",
    "vmlab-display.cat",
    "vmlab-display.dll",
    "vmlab-display.cer",
    "install.exe",
    "install.ps1",
    "ivshmem/ivshmem.inf",
    "ivshmem/ivshmem.cat",
    "ivshmem/ivshmem.sys",
];

fn eligible(vm: &Vm) -> Result<()> {
    let Some(gpu) = &vm.gpu else {
        bail!(
            "{} does not enable gpu.virtual_display; no guest changes made",
            vm.name
        );
    };
    if !gpu.virtual_display || gpu.mode != GpuMode::Passthrough {
        bail!(
            "{} requires gpu {{ mode = \"passthrough\" virtual_display = true }}; no guest changes made",
            vm.name
        );
    }
    Ok(())
}

fn package_path(explicit: Option<&Path>) -> Result<PathBuf> {
    let candidates = match explicit {
        Some(path) => vec![path.to_path_buf()],
        None => crate::agent_asset::candidate_dirs()
            .iter()
            .map(|root| root.join("vdisplay-windows/x86_64"))
            .collect(),
    };
    for path in &candidates {
        if REQUIRED.iter().all(|name| path.join(name).is_file()) {
            return path
                .canonicalize()
                .with_context(|| format!("opening {}", path.display()));
        }
    }
    bail!(
        "signed Windows display package is incomplete or absent in {candidates:?}; build and sign guest/vdisplay-windows first"
    )
}

pub(super) fn install(machine: &str, package: Option<&Path>) -> Result<()> {
    if machine.contains('/') {
        bail!("run install-display from the target lab and use its local VM name");
    }
    let (file, _) = load_lab_here()?;
    let vm = file
        .lab
        .vms
        .iter()
        .find(|vm| vm.name == machine)
        .with_context(|| format!("no VM named {machine}"))?;
    eligible(vm)?;
    let package = package_path(package)?;
    rt()?.block_on(async {
        let (_, client) = lab_client_for(None).await?;
        let status = lab_status(&client).await?;
        if status.host_stale || status.config_digest != crate::config::digest(&file) {
            bail!("the running lab has different configuration; run vmlab up before installing display drivers");
        }
        let info = client.send(LabRequest::MachineOsInfo { machine: machine.into(), timeout: 30 })
            .await.map_err(remote)?;
        if info["id"].as_str() != Some("windows") || info["arch"].as_str() != Some("x86_64") {
            bail!("display installation requires a Windows agent; no guest changes made");
        }
        // The installer runs as SYSTEM and the package goes under
        // ProgramData, which a machine's default login may not write.
        push_via_agent(&client, machine, &package, GUEST_PACKAGE, Some("SYSTEM")).await?;
        let result = client.send(LabRequest::MachineExec {
            machine: machine.into(),
            cmd: "powershell.exe".into(),
            args: vec!["-NoProfile".into(), "-NonInteractive".into(), "-ExecutionPolicy".into(),
                "Bypass".into(), "-File".into(), format!(r"{GUEST_PACKAGE}\install.ps1"),
                "-VirtualDisplayEnabled".into()],
            timeout: 180,
            user: Some("SYSTEM".into()),
            password: None,
        }).await.map_err(remote)?;
        let stdout = result["stdout"].as_str().unwrap_or("");
        print!("{}", super::text::report(stdout));
        let code = result["exit_code"].as_i64().context("agent omitted installer exit code")?;
        if code != 0 {
            bail!("display installation exited {code}: {}", result["stderr"].as_str().unwrap_or(""));
        }
        Ok(())
    })
}

/// Where the IVSHMEM driver alone is staged in the guest.
const GUEST_DRIVER: &str = r"C:\ProgramData\vmlab\ivshmem";
/// The driver alone: the Red Hat files of the signed package's `ivshmem/`.
const DRIVER_FILES: &[&str] = &["ivshmem.inf", "ivshmem.cat", "ivshmem.sys"];
/// Installs [`DRIVER_FILES`] with the Red Hat signer check and without the
/// Test Mode check of `install.ps1` (apps console H8).
const DRIVER_SCRIPT: &str = include_str!("../../guest/vdisplay-windows/install-ivshmem.ps1");
/// Windows Server 2022, the oldest guest of the console path; every
/// Windows 11 build is later (apps console Q6).
const OLDEST_BUILD: u32 = 20348;

/// Refuse a Windows older than 11 or Server 2022 from the `kernel` the agent
/// reports (`10.0.<build>`), before anything is sent to the guest.
fn supported_windows(kernel: &str) -> Result<()> {
    let build = kernel
        .split('.')
        .nth(2)
        .and_then(|b| b.parse::<u32>().ok())
        .with_context(|| format!("the agent reports no Windows build (kernel {kernel:?})"))?;
    if build < OLDEST_BUILD {
        bail!(
            "the IVSHMEM driver needs Windows 11 or Windows Server 2022 (build {OLDEST_BUILD} or \
             later); this guest is build {build}; no guest changes made"
        );
    }
    Ok(())
}

/// The directory holding [`DRIVER_FILES`]: `explicit`'s `ivshmem/`, else the
/// installed guest bundle's.
fn driver_path(explicit: Option<&Path>) -> Result<PathBuf> {
    let candidates = match explicit {
        Some(path) => vec![path.join("ivshmem")],
        None => crate::agent_asset::candidate_dirs()
            .iter()
            .map(|root| root.join("vdisplay-windows/x86_64/ivshmem"))
            .collect(),
    };
    for path in &candidates {
        if DRIVER_FILES.iter().all(|name| path.join(name).is_file()) {
            return Ok(path.clone());
        }
    }
    bail!(
        "the IVSHMEM driver files ({}) are absent in {candidates:?}; build the Windows display \
         package first",
        DRIVER_FILES.join(", ")
    )
}

/// The staging directory pushed to [`GUEST_DRIVER`]: the script and the
/// driver files under `ivshmem/`, where the script looks for them.
fn stage_driver(driver: &Path) -> Result<tempfile::TempDir> {
    let stage = tempfile::tempdir().context("creating the staging directory")?;
    std::fs::write(stage.path().join("install-ivshmem.ps1"), DRIVER_SCRIPT)?;
    let files = stage.path().join("ivshmem");
    std::fs::create_dir(&files)?;
    for name in DRIVER_FILES {
        std::fs::copy(driver.join(name), files.join(name))
            .with_context(|| format!("staging {name}"))?;
    }
    Ok(stage)
}

/// `vmlab machine install-window-driver`: the Red Hat IVSHMEM driver alone,
/// through the SYSTEM agent, for the window device of the apps console
/// (H8). A second run changes nothing in the guest.
pub(super) fn install_window_driver(machine: &str, package: Option<&Path>) -> Result<()> {
    if machine.contains('/') {
        bail!("run install-window-driver from the target lab and use its local VM name");
    }
    let (file, _) = load_lab_here()?;
    file.lab
        .vms
        .iter()
        .find(|vm| vm.name == machine)
        .with_context(|| format!("no VM named {machine}"))?;
    rt()?.block_on(async {
        let (_, client) = lab_client_for(None).await?;
        install_driver(&client, machine, package).await
    })
}

/// The install of [`install_window_driver`] on the lab daemon `client`
/// serves, for `machine` of that lab. `vmlab app run` calls it on the first
/// console session of a machine without the driver (apps console U4).
pub(super) async fn install_driver(
    client: &crate::proto::client::LabClient,
    machine: &str,
    package: Option<&Path>,
) -> Result<()> {
    let stage = stage_driver(&driver_path(package)?)?;
    let info = client
        .send(LabRequest::MachineOsInfo {
            machine: machine.into(),
            timeout: 30,
        })
        .await
        .map_err(remote)?;
    if info["id"].as_str() != Some("windows") || info["arch"].as_str() != Some("x86_64") {
        bail!("the IVSHMEM driver needs an x86_64 Windows guest; no guest changes made");
    }
    supported_windows(info["kernel"].as_str().unwrap_or(""))?;
    // As SYSTEM, which runs the script: a standard default login can
    // neither write under ProgramData nor be trusted with what SYSTEM runs.
    push_via_agent(client, machine, stage.path(), GUEST_DRIVER, Some("SYSTEM")).await?;
    let result = client
        .send(LabRequest::MachineExec {
            machine: machine.into(),
            cmd: "powershell.exe".into(),
            args: vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                format!(r"{GUEST_DRIVER}\install-ivshmem.ps1"),
            ],
            timeout: 180,
            user: Some("SYSTEM".into()),
            password: None,
        })
        .await
        .map_err(remote)?;
    let stdout = result["stdout"].as_str().unwrap_or("");
    print!("{}", super::text::report(stdout));
    let code = result["exit_code"]
        .as_i64()
        .context("agent omitted installer exit code")?;
    if code != 0 {
        bail!(
            "IVSHMEM driver installation exited {code}: {}",
            result["stderr"].as_str().unwrap_or("")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_driver_alone_refuses_windows_before_11_and_server_2022() {
        assert!(supported_windows("10.0.19045").is_err(), "Windows 10 22H2");
        assert!(supported_windows("6.3.9600").is_err());
        assert!(supported_windows("10.0.20348").is_ok(), "Server 2022");
        assert!(supported_windows("10.0.22000").is_ok(), "Windows 11 21H2");
        assert!(supported_windows("10.0.26100").is_ok());
        let err = supported_windows("windows").unwrap_err();
        assert!(err.to_string().contains("no Windows build"), "{err}");
    }

    #[test]
    fn the_driver_alone_stages_the_script_and_the_red_hat_files_only() {
        let package = tempfile::tempdir().unwrap();
        assert!(driver_path(Some(package.path())).is_err());
        let driver = package.path().join("ivshmem");
        std::fs::create_dir(&driver).unwrap();
        for name in DRIVER_FILES {
            std::fs::write(driver.join(name), name).unwrap();
        }
        let found = driver_path(Some(package.path())).unwrap();
        let stage = stage_driver(&found).unwrap();
        let mut staged: Vec<String> = walk(stage.path());
        staged.sort();
        assert_eq!(
            staged,
            [
                "install-ivshmem.ps1",
                "ivshmem/ivshmem.cat",
                "ivshmem/ivshmem.inf",
                "ivshmem/ivshmem.sys"
            ]
        );
        let script = std::fs::read_to_string(stage.path().join("install-ivshmem.ps1")).unwrap();
        assert!(script.contains("66ED6843B0F6DC9B636C6814E53A26983EF32B4E"));
        assert!(!script.contains("testsigning"));
    }

    fn walk(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.extend(
                    walk(&path)
                        .into_iter()
                        .map(|p| format!("{}/{p}", path.file_name().unwrap().to_string_lossy())),
                );
            } else {
                out.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
        out
    }

    fn lab(gpu: &str) -> crate::config::LabFile {
        let source = format!(
            "import <vmlab.wcl>\nlab \"test\" {{ vm \"win\" {{ template = \"scratch\" {gpu} }} }}"
        );
        crate::config::load_lab_source(&source, "vmlab.wcl", Path::new("/tmp/test")).unwrap()
    }

    #[test]
    fn installation_requires_explicit_passthrough_opt_in() {
        for gpu in [
            "",
            "gpu { mode = \"passthrough\" }",
            "gpu { mode = \"virgl\" virtual_display = true }",
        ] {
            assert!(eligible(&lab(gpu).lab.vms[0]).is_err());
        }
        assert!(
            eligible(
                &lab("gpu { mode = \"passthrough\" virtual_display = true }")
                    .lab
                    .vms[0]
            )
            .is_ok()
        );
    }

    #[test]
    fn unsigned_or_incomplete_package_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        assert!(package_path(Some(directory.path())).is_err());
        for name in REQUIRED {
            let path = directory.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "package member").unwrap();
        }
        assert_eq!(
            package_path(Some(directory.path())).unwrap(),
            directory.path()
        );
    }
}
