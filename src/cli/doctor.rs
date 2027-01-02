//! Offline prerequisite checks. Never start a daemon, pull an image or boot a guest.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use super::validate::HostContext;
use crate::config::host::available_memory;
use crate::config::{self, model::TemplateRef};
use crate::host_devices::{self, Access, Devices};
use crate::labd::hypervisor::vmlab_hv;
use crate::labd::playbook_vars::{
    SECRET_VAR_FILE_SINCE, SecretVarFile, secret_var_file_by_version,
};
use crate::labd::{self, playbook};
use crate::profiles::GuestOs;
use crate::proto::SupRequest;
use crate::proto::client::SupClient;
use crate::{paths, qemu};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

#[derive(Default)]
struct Report {
    lines: Vec<String>,
    failed: bool,
}

impl Report {
    fn check(&mut self, ok: bool, name: &str, fix: &str) {
        self.failed |= !ok;
        let line = if ok {
            format!("ok: {name}")
        } else {
            format!("missing: {name} — {fix}")
        };
        self.lines.push(line.replace(['\r', '\n'], " "));
    }

    fn warn(&mut self, message: &str) {
        self.failed = true;
        self.lines.push(format!("warning: {message}"));
    }

    /// A fact that is no fault.
    fn note(&mut self, message: &str) {
        let line = format!("note: {message}");
        self.lines.push(line.replace(['\r', '\n'], " "));
    }

    fn finish(self) -> ExitCode {
        for line in self.lines {
            println!("{line}");
        }
        ExitCode::from(u8::from(self.failed))
    }
}

#[derive(Default)]
struct Needs {
    memory: u64,
    disk: u64,
    tpm: bool,
    nested: bool,
    incomplete: bool,
}

impl Needs {
    fn lab(
        file: &config::LabFile,
        profiles: &crate::profiles::ProfileSet,
        store: &crate::template::TemplateStore,
        dir: &Path,
        report: &mut Report,
    ) -> Self {
        let mut needs = Self::default();
        let lab = &file.lab;
        let guest = |report: &mut Report, name: &str, os, arch: &str| {
            if playbook::needs_binary(lab, name) {
                let binary = playbook::weave_binary(dir, os, arch);
                report.check(
                    binary.is_ok(),
                    &format!("{name} config-weave guest binary"),
                    &binary.err().map(|e| e.to_string()).unwrap_or_default(),
                );
            }
        };
        for vm in &lab.vms {
            let local = labd::local_template(vm, store).ok().flatten();
            if vm.template != TemplateRef::Scratch {
                let fix = match &vm.template {
                    TemplateRef::Registry { .. } => format!("run vmlab pull {}", vm.name),
                    _ => "run vmlab template import <archive> or build the template locally".into(),
                };
                report.check(
                    local.is_some(),
                    &format!("{} template {}", vm.name, vm.template),
                    &fix,
                );
            }
            let meta = local.as_ref().map(|t| &t.meta);
            let disk = vm.disk.or_else(|| meta.and_then(|m| m.disk));
            if disk.is_none() {
                needs.incomplete = true;
            }
            needs.disk = needs.disk.saturating_add(disk.unwrap_or_default());
            for extra in &vm.extra_disks {
                let size = match &extra.from {
                    Some(folder) => {
                        labd::vm::fat_disk_size(&file.root.join(folder), extra.size).ok()
                    }
                    None => extra.size,
                };
                needs.incomplete |= size.is_none();
                needs.disk = needs.disk.saturating_add(size.unwrap_or_default());
            }
            needs.nested |= vm.nested;
            match qemu::resolve_vm(vm, meta, profiles) {
                Ok(hw) => {
                    needs.tpm |= hw.tpm;
                    needs.memory = needs.memory.saturating_add(hw.memory);
                    guest(report, &vm.name, hw.guest_os, &hw.arch);
                }
                Err(_) => {
                    needs.incomplete = true;
                    needs.memory = needs.memory.saturating_add(vm.memory.unwrap_or_default());
                    report.warn(&format!(
                        "{} hardware unresolved — restore its template and run vmlab validate",
                        vm.name
                    ));
                }
            }
        }
        for container in &lab.containers {
            needs.disk = needs.disk.saturating_add(labd::container::SCRATCH_SIZE);
            match qemu::resolve_container(container, std::env::consts::ARCH, profiles) {
                Ok(hw) => {
                    needs.memory = needs.memory.saturating_add(hw.memory);
                    guest(report, &container.name, GuestOs::Linux, &hw.arch);
                }
                Err(_) => {
                    needs.incomplete = true;
                    report.warn(&format!(
                        "{} hardware unresolved — run vmlab validate",
                        container.name
                    ));
                }
            }
        }
        needs
    }
}

fn capacity(
    report: &mut Report,
    name: &str,
    available: Option<u64>,
    need: u64,
    incomplete: bool,
    fix: &str,
) {
    let Some(bytes) = available else {
        report.warn(&format!("cannot measure {name} — {fix}"));
        return;
    };
    if incomplete && bytes >= need {
        report.warn(&format!(
            "{name} {} MiB available, lab total unknown — check templates and disk sources, then rerun vmlab doctor",
            bytes / MIB
        ));
        return;
    }
    report.check(
        bytes >= need,
        &format!(
            "{name} {} MiB available, {} MiB required",
            bytes / MIB,
            need.div_ceil(MIB)
        ),
        fix,
    );
}

fn disk(path: &Path) -> Option<u64> {
    let parent = path.ancestors().find(|p| p.exists())?;
    let stat = nix::sys::statvfs::statvfs(parent).ok()?;
    stat.blocks_available().checked_mul(stat.fragment_size())
}

#[derive(Debug, PartialEq)]
enum Platform {
    Linux,
    Wsl1,
    Wsl2,
    Unsupported,
}

fn platform(os: &str, arch: &str, release: &str) -> Platform {
    let release = release.to_ascii_lowercase();
    if os != "linux" || arch != "x86_64" {
        Platform::Unsupported
    } else if release.contains("wsl2") || release.contains("microsoft-standard") {
        Platform::Wsl2
    } else if release.contains("microsoft") || release.contains("wsl") {
        Platform::Wsl1
    } else {
        Platform::Linux
    }
}

fn virtualization(report: &mut Report, host: Platform, nested: bool) {
    match host {
        Platform::Linux => report.check(true, "Linux x86_64", ""),
        Platform::Unsupported => report.check(false, "Linux x86_64", "use Linux x86_64 or WSL2"),
        Platform::Wsl1 => report.check(
            false,
            "WSL2 (found WSL1)",
            "run wsl --set-version <distro> 2 in PowerShell",
        ),
        Platform::Wsl2 => {
            report.check(true, "Linux x86_64 on WSL2", "");
            report.check(nested, "WSL2 nested virtualization", "set nestedVirtualization=true under [wsl2] in %UserProfile%\\.wslconfig, run wsl --shutdown and retry vmlab-hv --probe");
        }
    }
}

/// What apt writes when it has looked for updates by itself, and what each installed
/// package changes. The newest one is the last update.
const UPDATED: [&str; 2] = [
    "var/lib/apt/periodic/unattended-upgrades-stamp",
    "var/lib/dpkg/status",
];

/// Updates of a distribution in WSL come only while it runs, and nobody sees when they
/// stay away (D5 of `docs/plans/windows-install/DESIGN.md`).
fn updates(report: &mut Report, root: &Path, now: SystemTime) {
    const LATE: u64 = 30;
    let changed = |path: &&str| std::fs::metadata(root.join(path)).ok()?.modified().ok();
    let Some(last) = UPDATED.iter().filter_map(changed).max() else {
        return;
    };
    let days = now.duration_since(last).unwrap_or_default().as_secs() / (24 * 60 * 60);
    if days > LATE {
        report.note(&format!(
            "the last update of this distribution is {days} days old. To update it: \
             sudo apt-get update && sudo apt-get upgrade"
        ));
    }
}

/// The devices as the daemon may open them. Without a daemon that answers,
/// this process opens them, and a line says so. None is started for it.
async fn devices(report: &mut Report) -> Devices {
    const WAIT: Duration = Duration::from_secs(5);
    let ask = async {
        let client = SupClient::connect(&paths::supervisor_socket()).await.ok()?;
        Some(client.send(SupRequest::HostDevices {}).await)
    };
    let why = match tokio::time::timeout(WAIT, ask).await {
        Ok(None) => "the daemon does not run",
        Err(_) => "the daemon does not answer",
        Ok(Some(Err(_))) => "the daemon is of an older version",
        Ok(Some(Ok(answer))) => match serde_json::from_value(answer) {
            Ok(devices) => return devices,
            Err(_) => "the daemon is of another version",
        },
    };
    report.note(&format!(
        "{why}, so this shell opened the devices. The daemon can have other groups"
    ));
    host_devices::inspect()
}

/// KVM is needed by each x86_64 machine. What only some machines need is a
/// note, which changes no exit code.
fn device_rights(report: &mut Report, found: &Devices) {
    for device in &found.devices {
        let name = format!("{} read/write", device.path.display());
        let kvm = device.path == Path::new(host_devices::KVM);
        let problem = match &device.access {
            Access::Usable => {
                report.check(true, &name, "");
                continue;
            }
            Access::Absent if kvm => "enable hardware virtualization and load kvm_intel or \
                                      kvm_amd with sudo modprobe"
                .into(),
            Access::Absent => continue,
            Access::Denied(denied) => found.remedy(&device.path, denied),
            Access::Failed { error } => error.clone(),
        };
        if kvm {
            report.check(false, &name, &problem);
        } else {
            let user = used_by(&device.path);
            report.note(&format!("no {name}, which {user} needs — {problem}"));
        }
    }
    if let Some(steps) = found.new_groups() {
        report.note(&steps);
    }
}

fn used_by(path: &Path) -> &'static str {
    match path.to_str() {
        Some("/dev/vhost-net" | "/dev/net/tun") => "the network fast path",
        Some("/dev/udmabuf") => "the GPU of an Apple M1 machine",
        _ => "a machine with a GPU",
    }
}

fn weave(report: &mut Report, version: &str) {
    let (major, minor, patch) = SECRET_VAR_FILE_SINCE;
    report.check(
        secret_var_file_by_version(version) == Some(SecretVarFile::Supported),
        &format!("config-weave >= {major}.{minor}.{patch}"),
        "install the matching release with just install in the config-weave repository",
    );
}

fn binaries(report: &mut Report, hv: &str, hv_fix: &str, tpm: bool, found: impl Fn(&str) -> bool) {
    for bin in labd::machine::boot_binaries(hv.to_owned(), tpm) {
        let fix = match bin.as_str() {
            "swtpm" => "run sudo apt install swtpm",
            "qemu-img" => "run sudo apt install qemu-utils",
            _ => hv_fix,
        };
        report.check(found(&bin), &bin, fix);
    }
}

/// Start vmlab-hv once. What is wrong with it is often a shared library that
/// the computer does not have, which the program itself cannot say.
async fn starts(report: &mut Report, hv: &Path) {
    let run = |trace: bool| {
        let mut command = tokio::process::Command::new(hv);
        command.arg("--version").kill_on_drop(true);
        command.stdin(std::process::Stdio::null());
        if trace {
            // The loader lists the libraries and does not start the program.
            command.env("LD_TRACE_LOADED_OBJECTS", "1");
        }
        async move {
            tokio::time::timeout(Duration::from_secs(10), command.output())
                .await
                .map_err(|_| "no answer in 10 seconds".to_owned())?
                .map_err(|error| error.to_string())
        }
    };
    let name = format!("{} starts", hv.display());
    let problem = match run(false).await {
        // 2 is the answer of one from before it knew `--version`.
        Ok(out) if matches!(out.status.code(), Some(0 | 2)) => {
            return report.check(true, &name, "");
        }
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            format!("{}: {}", out.status, said.trim())
        }
        Err(problem) => problem,
    };
    let loaded = match run(true).await {
        Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
        Err(_) => String::new(),
    };
    let libraries = missing_libraries(&loaded);
    let fix = if libraries.is_empty() {
        format!("it ends with {problem}")
    } else {
        format!(
            "these shared libraries are not on this computer: {}. On Debian and Ubuntu, \
             libpulse.so.0 is in the package libpulse0, and libpipewire-0.3.so.0 in \
             libpipewire-0.3-0t64 or libpipewire-0.3-0. To find another one: apt-file search <name>",
            libraries.join(", ")
        )
    };
    report.check(false, &name, &fix);
}

/// The libraries that the list of the loader has as not found.
fn missing_libraries(loaded: &str) -> Vec<&str> {
    let missing = loaded.lines().filter(|line| line.ends_with("=> not found"));
    let mut names: Vec<_> = missing
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The template store in use, and what chose it (S5 of the design in
/// `docs/plans/machine-install/`).
fn template_store(report: &mut Report, place: &crate::template::place::Place) {
    let name = format!(
        "template store {} ({})",
        place.root.display(),
        place.reason()
    );
    match place.open() {
        Ok(store) if store.is_shared() => report.check(
            true,
            &format!(
                "{name}, shared by its group, with the private store {}",
                store.private_root().display()
            ),
            "",
        ),
        Ok(_) => report.check(true, &name, ""),
        Err(error) => report.check(false, &name, &format!("{error:#}")),
    }
}

async fn version(dir: &Path) -> String {
    let binary = playbook::weave_binary(dir, GuestOs::Linux, "x86_64")
        .unwrap_or_else(|_| "config-weave".into());
    let mut command = tokio::process::Command::new(binary);
    command.arg("version").kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(10), command.output()).await {
        Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    }
}

pub(super) fn run() -> ExitCode {
    let mut report = Report::default();
    let Ok(cwd) = std::env::current_dir() else {
        report.check(false, "working directory", "change to a readable directory");
        return report.finish();
    };
    let root = super::lab::lab_root_here().ok();
    let ctx = HostContext::at(root.as_deref().unwrap_or(&cwd)).ok();
    report.check(
        ctx.is_some(),
        "host configuration, profiles and state",
        "check ~/.config/vmlab and run vmlab validate",
    );
    // Before anything that needs the store, because the context above fails
    // with it and cannot say why in one line.
    if let Ok(host) = crate::config::host::HostConfig::load_default() {
        template_store(
            &mut report,
            &crate::template::place::Place::find(host.template_store.as_deref()),
        );
    }
    let dir = playbook::default_bin_dir(
        ctx.as_ref()
            .and_then(|c| c.host.config_weave_bin_dir.as_deref()),
    );
    let mut needs = Needs {
        memory: 2 * GIB,
        disk: 10 * GIB,
        ..Needs::default()
    };
    // A client of a server has no folder here.
    let mut storage = match crate::client_paths::is_served() {
        true => paths::data_dir(),
        false => cwd,
    };
    if let Some(root) = root {
        storage = paths::lab_local_dir(&root);
        if let (Ok(mut file), Some(ctx)) = (config::load_lab_root(&root), &ctx) {
            let valid = config::validate(&file, ctx).is_empty()
                && match super::lab::lab_of_client() {
                    Some(lab) => crate::instance::adopt(&mut file, &lab.name, &root).is_ok(),
                    None => crate::instance::apply(&mut file, &root).is_ok(),
                };
            report.check(valid, "lab validation", "run vmlab validate for details");
            needs = Needs::lab(&file, &ctx.profiles, &ctx.store, &dir, &mut report);
        } else {
            report.check(
                false,
                "lab configuration",
                "run vmlab validate and fix the reported errors",
            );
        }
    }
    let hv = ctx
        .as_ref()
        .map(|c| crate::own_parts::hypervisor(&c.host))
        .unwrap_or_else(|| vmlab_hv::BINARY.into());
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let host = platform(std::env::consts::OS, std::env::consts::ARCH, &release);
    let Ok(rt) = super::lab::rt() else {
        report.check(
            false,
            "probe runtime",
            "check process limits with ulimit -a",
        );
        return report.finish();
    };
    let nested = host == Platform::Wsl2
        && rt
            .block_on(vmlab_hv::tsc::probe_host(&hv))
            .ok()
            .and_then(|out| serde_json::from_slice::<vmlab_hv_proto::host::HostFacts>(&out).ok())
            .is_some_and(|facts| facts.kvm);
    let is_wsl = host == Platform::Wsl2;
    virtualization(&mut report, host, nested);
    if is_wsl {
        updates(&mut report, Path::new("/"), SystemTime::now());
    }
    let found = rt.block_on(devices(&mut report));
    device_rights(&mut report, &found);
    if needs.nested
        && let Some(problem) = qemu::cmdline::host_nested_problem()
    {
        report.warn(&problem);
    }
    let mem = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| available_memory(&s));
    capacity(
        &mut report,
        "RAM",
        mem,
        needs.memory,
        needs.incomplete,
        "free memory or increase the WSL2 memory limit",
    );
    capacity(
        &mut report,
        "disk",
        disk(&storage),
        needs.disk,
        needs.incomplete,
        "free space on the lab filesystem (df -h)",
    );
    binaries(
        &mut report,
        &hv.to_string_lossy(),
        crate::own_parts::OwnParts::of_this_vmlab()
            .missing_hypervisor(&ctx.as_ref().map(|c| c.host.clone()).unwrap_or_default()),
        needs.tpm,
        qemu::process::binary_on_path,
    );
    if qemu::process::binary_on_path(&hv.to_string_lossy()) {
        rt.block_on(starts(&mut report, &hv));
    }
    if let Some(warning) = ctx
        .as_ref()
        .and_then(|c| rt.block_on(crate::own_parts::other_hypervisor(&c.host)))
    {
        report.warn(&warning);
    }
    weave(&mut report, &rt.block_on(version(&dir)));
    for line in rt.block_on(super::daemon::start_report()) {
        report.note(&line);
    }
    report.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_devices::Device;

    /// A program of this computer, changed to need a library that is not there.
    #[tokio::test]
    async fn a_missing_library_is_named() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let program = tmp.path().join("vmlab-hv");
        let mut bytes = std::fs::read("/bin/true").unwrap();
        let (real, absent) = (b"libc.so.6", b"libq.so.6");
        let found: Vec<usize> = (0..bytes.len() - real.len())
            .filter(|at| bytes[*at..].starts_with(real))
            .collect();
        for at in &found {
            bytes[*at..at + absent.len()].copy_from_slice(absent);
        }
        assert!(!found.is_empty(), "/bin/true has no libc.so.6");
        std::fs::write(&program, bytes).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut report = Report::default();
        starts(&mut report, &program).await;
        assert!(report.failed);
        assert!(
            report.lines[0].contains("not on this computer: libq.so.6."),
            "{:?}",
            report.lines
        );

        let mut report = Report::default();
        starts(&mut report, Path::new("/bin/true")).await;
        assert!(!report.failed, "{:?}", report.lines);
    }

    #[test]
    fn linux_wsl_and_kvm() {
        for (release, expected) in [
            ("6.1", Platform::Linux),
            ("4.4.0-19041-Microsoft", Platform::Wsl1),
            ("5.4.72-microsoft-standard", Platform::Wsl2),
            ("6.6.87.2-microsoft-standard-WSL2", Platform::Wsl2),
        ] {
            assert_eq!(platform("linux", "x86_64", release), expected);
        }
        assert_eq!(platform("macos", "x86_64", ""), Platform::Unsupported);
        for (host, nested, ok) in [
            (Platform::Linux, false, true),
            (Platform::Unsupported, true, false),
            (Platform::Wsl1, true, false),
            (Platform::Wsl2, false, false),
            (Platform::Wsl2, true, true),
        ] {
            let mut r = Report::default();
            virtualization(&mut r, host, nested);
            assert_eq!(!r.failed, ok, "{:?}", r.lines);
        }
    }

    #[test]
    fn a_distribution_without_updates_for_a_month_is_named() {
        let tmp = tempfile::tempdir().unwrap();
        let day = Duration::from_secs(24 * 60 * 60);
        let now = SystemTime::now();
        let lines = || {
            let mut report = Report::default();
            updates(&mut report, tmp.path(), now);
            assert!(!report.failed);
            report.lines
        };
        // Another distribution than one with apt.
        assert!(lines().is_empty());
        let touch = |path: &str, days: u32| {
            let path = tmp.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let file = std::fs::File::create(path).unwrap();
            file.set_modified(now - day * days).unwrap();
        };
        touch(UPDATED[1], 45);
        assert!(lines()[0].contains("45 days old"), "{:?}", lines());
        touch(UPDATED[0], 30);
        assert!(lines().is_empty(), "{:?}", lines());
        touch(UPDATED[0], 31);
        assert!(lines()[0].contains("31 days old"), "{:?}", lines());
    }

    #[test]
    fn only_kvm_fails_and_each_refused_device_names_its_command() {
        let denied = |group: &str| {
            Access::Denied(crate::host_devices::Denied {
                mode: 0o660,
                group: group.into(),
                in_group: false,
                member: false,
            })
        };
        let run = |devices: &[(&str, Access)]| {
            let mut report = Report::default();
            let devices = devices.iter().map(|(path, access)| Device {
                path: path.into(),
                access: access.clone(),
            });
            let found = Devices {
                account: "alice".into(),
                uid: 1001,
                devices: devices.collect(),
            };
            device_rights(&mut report, &found);
            (report.failed, report.lines)
        };
        let (failed, lines) = run(&[("/dev/kvm", denied("kvm"))]);
        assert!(failed);
        assert!(lines[0].starts_with("missing: /dev/kvm"), "{lines:?}");
        assert!(lines[0].contains("sudo usermod -aG kvm alice"), "{lines:?}");
        assert!(run(&[("/dev/kvm", Access::Absent)]).0);

        let (failed, lines) = run(&[
            ("/dev/kvm", Access::Usable),
            ("/dev/vhost-net", Access::Absent),
            ("/dev/dri/renderD128", denied("render")),
        ]);
        assert!(!failed, "{lines:?}");
        assert_eq!(lines[0], "ok: /dev/kvm read/write");
        // The device, and the steps for the new group.
        assert_eq!(lines.len(), 3, "an absent device is no problem: {lines:?}");
        assert!(lines[1].starts_with("note: no /dev/dri/renderD128"));
        assert!(
            lines[1].contains("sudo usermod -aG render alice"),
            "{lines:?}"
        );
    }

    #[test]
    fn the_template_store_and_what_chose_it() {
        use crate::template::place::Place;
        let tmp = tempfile::tempdir().unwrap();

        let mut r = Report::default();
        template_store(&mut r, &Place::find(None));
        assert!(!r.failed, "{:?}", r.lines);
        assert!(r.lines[0].contains("the data folder of the account"));

        let mut r = Report::default();
        template_store(&mut r, &Place::find(Some(tmp.path())));
        assert!(!r.failed, "{:?}", r.lines);
        assert!(r.lines[0].contains(&tmp.path().display().to_string()));
        assert!(r.lines[0].contains("template_store in the host configuration"));

        let file = tmp.path().join("file");
        std::fs::write(&file, "").unwrap();
        let mut r = Report::default();
        template_store(&mut r, &Place::find(Some(&file)));
        assert!(r.failed);
        assert!(r.lines[0].contains("is not a folder"), "{:?}", r.lines);
    }

    #[test]
    fn available_resources_and_exit() {
        assert_eq!(
            available_memory("MemTotal: 4096 kB\nMemAvailable: 1024 kB"),
            Some(MIB)
        );
        assert_eq!(available_memory("MemFree: 1 kB"), None);
        for resource in ["RAM", "disk"] {
            for available in [Some(GIB), Some(GIB - 1), None] {
                let mut r = Report::default();
                capacity(&mut r, resource, available, GIB, false, "free space");
                assert_eq!(r.finish() == ExitCode::SUCCESS, available == Some(GIB));
            }
        }
    }

    #[test]
    fn tools_and_version() {
        for (version, ok) in [
            ("", false),
            ("unknown", false),
            ("config-weave 0.11.0", false),
            ("config-weave 0.12.2-alpha", true),
        ] {
            let mut r = Report::default();
            weave(&mut r, version);
            assert_eq!(!r.failed, ok);
        }
        let mut r = Report::default();
        binaries(&mut r, "/custom/hv", "fix", false, |b| b != "swtpm");
        assert!(!r.failed);
        binaries(&mut r, "/custom/hv", "install it", true, |_| false);
        assert!(
            r.lines
                .iter()
                .any(|l| l.starts_with("missing: /custom/hv") && l.contains("install it"))
        );
        assert!(r.lines.iter().any(|l| l.starts_with("missing: swtpm")));
    }

    #[test]
    fn offline_lab_resolves_inheritance_and_names_each_missing_template() {
        let tmp = tempfile::tempdir().unwrap();
        let store = crate::template::TemplateStore::new(tmp.path().join("store"));
        let stage = tempfile::tempdir_in(tmp.path()).unwrap();
        std::fs::write(stage.path().join("disk.qcow2"), []).unwrap();
        let mut meta = crate::template::TemplateMeta::from_wcl(
            r#"import <vmlab-meta.wcl>
            template_meta "base" {
                arch = "x86_64" version = "1" profile = "linux-modern"
                created = "2026-11-03T00:00:00Z"
            }"#,
            "test",
        )
        .unwrap();
        meta.disk = Some(8 * GIB);
        meta.memory = Some(GIB);
        meta.tpm = Some(true);
        store.install(stage.path(), &meta, false).unwrap();
        let file = config::load_lab_source(
            r#"import <vmlab.wcl>
            lab "test" {
                vm "one" { template = "x86_64/base@1" }
                vm "two" { template = "x86_64/other" memory = 1GiB }
                vm "three" { template = "x86_64/base@2" memory = 1GiB }
                vm "four" { template = "scratch" arch = "x86_64" profile = "linux-modern" memory = 1GiB disk = 1GiB }
            }"#, "test", tmp.path(),
        ).unwrap();
        let mut report = Report::default();
        let needs = Needs::lab(
            &file,
            &crate::profiles::ProfileSet::shipped().unwrap(),
            &store,
            tmp.path(),
            &mut report,
        );
        assert_eq!(needs.memory, 4 * GIB);
        assert_eq!(needs.disk, 9 * GIB);
        assert!(needs.tpm);
        assert!(needs.incomplete);
        let mut partial = Report::default();
        capacity(&mut partial, "disk", Some(20 * GIB), needs.disk, true, "");
        assert!(partial.lines[0].starts_with("warning: disk"));
        let lines = report.lines.join("\n");
        assert!(lines.contains("ok: one template x86_64/base@1"), "{lines}");
        assert!(lines.contains("missing: two template x86_64/other"));
        assert!(lines.contains("missing: three template x86_64/base@2"));
        assert!(!lines.contains("template scratch"));
    }
}
