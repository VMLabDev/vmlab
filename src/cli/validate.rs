//! `vmlab validate` — full PRD §5.1 validation, no side effects.

use std::path::Path;

use anyhow::{Context, Result};

use crate::config::{self, ConfigErrors, ValidationContext};
use crate::scripting::ScriptEntry;

/// Real validation context: consults the on-disk template store and the
/// profile set. Script compile checking is wired to the wscript host module.
pub struct HostContext {
    pub(super) profiles: crate::profiles::ProfileSet,
    pub(super) store: crate::template::TemplateStore,
    state: crate::labd::state::LabState,
    lab_local: std::path::PathBuf,
    /// The host config, read one time. A file that does not load fails the
    /// context, for every lab: each check below would else run on defaults
    /// the file does not state.
    pub(super) host: crate::config::host::HostConfig,
}

impl HostContext {
    pub fn new() -> Result<Self> {
        let root = match super::lab::lab_root_here() {
            Ok(root) => root,
            Err(_) => std::env::current_dir()?,
        };
        Self::at(&root)
    }

    pub(super) fn at(root: &Path) -> Result<Self> {
        let lab_local = crate::paths::lab_local_dir(root);
        Ok(Self {
            profiles: crate::profiles::ProfileSet::load_default()?,
            store: crate::template::TemplateStore::new(crate::paths::template_store_dir()),
            state: crate::labd::state::LabState::load(&lab_local)?,
            lab_local,
            host: host_config(crate::config::host::HostConfig::load_default())?,
        })
    }
}

/// The host config as it loaded, or the error validation gives for one that
/// did not.
pub(crate) fn host_config(
    loaded: Result<crate::config::host::HostConfig>,
) -> Result<crate::config::host::HostConfig> {
    loaded.context("the host config is unreadable")
}

impl HostContext {
    /// Whether the host GPU of `vm` imports its RAM (card #3272). A GPU that
    /// does not resolve is refused by `check_host_gpu`.
    fn gpu_ram(&self, vm: &crate::qemu::ResolvedVm) -> crate::qemu::gpu_ram::Verdict {
        use crate::qemu::gpu_ram::{Machine, Verdict, judge_on_host};
        let Some(machine) = Machine::of(vm) else {
            return Verdict::Imports;
        };
        let render = crate::qemu::hostgpu::render_plan(
            vm.gpu.as_ref(),
            Some(&vm.arch),
            &self.host,
            &crate::qemu::hostgpu::Sysfs::host(),
            &crate::paths::data_dir(),
            crate::config::hypervisor::HypervisorKind::Vmlab,
        );
        let Ok(render) = render else {
            return Verdict::Imports;
        };
        let binary = self.host.vmlab_hv.as_deref();
        let binary = binary.unwrap_or(Path::new(crate::labd::hypervisor::vmlab_hv::BINARY));
        judge_on_host(&machine, binary, &render)
    }
}

impl ValidationContext for HostContext {
    fn check_gpu_ram(&self, vm: &crate::qemu::ResolvedVm) -> Result<(), String> {
        match self.gpu_ram(vm) {
            crate::qemu::gpu_ram::Verdict::Refused(why) => Err(why),
            _ => Ok(()),
        }
    }

    fn container_virtiofsd(&self) -> crate::labd::share_plan::HostVirtiofsd {
        crate::labd::share_plan::HostVirtiofsd::of(crate::qemu::virtiofsd::found().as_ref())
    }

    fn existing_hypervisor(
        &self,
        machine: &str,
    ) -> Option<crate::config::hypervisor::HypervisorKind> {
        self.state
            .machines
            .get(machine)
            .cloned()
            .unwrap_or_default()
            .existing_hypervisor(&self.lab_local.join("vms").join(machine))
    }

    fn check_apple_smc_osk(&self) -> Result<(), String> {
        self.host
            .apple
            .smc_osk
            .as_ref()
            .ok_or_else(|| crate::config::host::APPLE_SMC_OSK_REQUIRED.to_string())
            .map(|_| ())
    }
    /// Resolved through the store, so a version pin resolves the same way
    /// it will at `up` (PRD §6.2) and a half-installed entry — metadata
    /// without its disk, or the reverse — reads as absent rather than
    /// present-but-unusable. A variant whose overlay is missing is likewise
    /// absent from the answer (§6.6).
    fn template_meta(
        &self,
        arch: &str,
        name: &str,
        version: Option<&str>,
    ) -> Option<crate::template::TemplateMeta> {
        self.store
            .resolve_clone_version(arch, name, version)
            .ok()
            .map(|t| t.meta)
    }

    fn profile(&self, name: &str) -> Option<crate::profiles::Profile> {
        self.profiles.get(name).cloned()
    }

    fn check_container_hardware(
        &self,
        container: &crate::config::model::Container,
    ) -> Result<(), String> {
        // Containers run the host architecture (v1), which is also what the
        // lab runtime resolves them on.
        crate::qemu::resolve_container(container, std::env::consts::ARCH, &self.profiles)
            .map(|_| ())
            .map_err(|e| format!("{e:#}"))
    }

    fn hypervisor_defaults(&self) -> crate::config::hypervisor::HypervisorDefaults {
        self.host.hypervisor
    }

    fn host_facts(&self) -> crate::config::hypervisor::HostFacts {
        crate::config::hypervisor::HostFacts::probe()
    }

    fn check_script(&self, path: &Path, entry: ScriptEntry) -> Result<(), String> {
        let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        crate::scripting::check_script_entry(&source, entry)
    }

    fn check_host_gpu(
        &self,
        gpu: &crate::config::model::Gpu,
        arch: Option<&str>,
        hypervisor: crate::config::hypervisor::HypervisorKind,
    ) -> Result<(), String> {
        crate::qemu::hostgpu::render_plan(
            Some(gpu),
            arch,
            &self.host,
            &crate::qemu::hostgpu::Sysfs::host(),
            &crate::paths::data_dir(),
            hypervisor,
        )
        .map(|_| ())
        .map_err(|e| format!("{e:#}"))
    }
}

/// A validation problem reduced for the web editor: a message and an optional
/// 1-based line number (derived from the issue's source span).
pub struct SourceIssue {
    pub message: String,
    pub line: Option<usize>,
}

impl SourceIssue {
    pub fn from_issue(source: &str, issue: &config::Issue) -> Self {
        // A line of `source` only for an issue in it: not for one in a file
        // it imports, and not for a span that is in no text at hand.
        let line = issue
            .span
            .filter(|s| issue.origin.is_none() && s.offset() <= source.len())
            .map(|s| {
                source.as_bytes()[..s.offset()]
                    .iter()
                    .filter(|&&b| b == b'\n')
                    .count()
                    + 1
            });
        Self {
            message: issue.message.clone(),
            line,
        }
    }
}

/// Validate an in-memory lab source against the host (parse + schema + §5.1
/// semantic checks) without touching disk. `Ok(())` means it's safe to write;
/// `Err` carries the issues (with best-effort line numbers) for the editor.
pub fn validate_source(content: &str, root: &Path) -> std::result::Result<(), Vec<SourceIssue>> {
    let file = match config::load_lab_source(content, crate::paths::LAB_FILE, root) {
        Ok(f) => f,
        Err(errs) => {
            return Err(errs
                .issues
                .iter()
                .map(|i| SourceIssue::from_issue(content, i))
                .collect());
        }
    };
    let ctx = match HostContext::at(root) {
        Ok(c) => c,
        Err(e) => {
            return Err(vec![SourceIssue {
                message: format!("validation context: {e}"),
                line: None,
            }]);
        }
    };
    let issues = config::validate(&file, &ctx);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues
            .iter()
            .map(|i| SourceIssue::from_issue(content, i))
            .collect())
    }
}

pub fn cmd_validate() -> Result<()> {
    let file = validate_current()?;
    for warning in crate::config::host::HostConfig::deprecations() {
        eprintln!("WARNING: {warning}");
    }
    for warning in gpu_warnings(&file, |_| true) {
        eprintln!("WARNING: {warning}");
    }
    for warning in gpu_ram_warnings(&file) {
        eprintln!("WARNING: {warning}");
    }
    for line in nocow_notes(&file) {
        println!("{line}");
    }
    println!(
        "ok: lab \"{}\" — {} vm(s), {} container(s), {} segment(s)",
        file.lab.name,
        file.lab.vms.len(),
        file.lab.containers.len(),
        file.lab.segments.len()
    );
    Ok(())
}

/// The warning of each VM whose GPU the host cannot give the machine's RAM
/// (card #3272), or cannot say so. A start gives it from the lab daemon, so
/// `up` does not say it here as well.
fn gpu_ram_warnings(file: &crate::config::LabFile) -> Vec<String> {
    let Ok(ctx) = HostContext::at(&file.root) else {
        return Vec::new();
    };
    let vms = file.lab.vms.iter();
    vms.filter_map(|vm| config::validate::vm_hardware(vm, &ctx)?.ok())
        .filter_map(|hardware| match ctx.gpu_ram(&hardware) {
            crate::qemu::gpu_ram::Verdict::Warned(why) => Some(why),
            _ => None,
        })
        .collect()
}

/// What `up` will do to each machine's disk directory on btrfs (PRD §7.1,
/// `crate::nocow`): a line per directory it will set NOCOW on, or a
/// warning where the filesystem could not be asked. Nothing off btrfs,
/// opted out, or once set.
fn nocow_notes(file: &crate::config::LabFile) -> Vec<String> {
    let local = crate::paths::lab_local_dir(&file.root);
    let machines = file
        .lab
        .vms
        .iter()
        .map(|vm| (vm.name.as_str(), local.join("vms").join(&vm.name)))
        .chain(
            file.lab
                .containers
                .iter()
                .map(|c| (c.name.as_str(), local.join("containers").join(&c.name))),
        );
    machines
        .filter_map(
            |(name, dir)| match crate::nocow::decide_on_host(name, &dir) {
                Ok(plan) => plan.describe(name, &dir, false),
                Err(warning) => Some(warning),
            },
        )
        .collect()
}

/// What the chosen VMs' `gpu {}` blocks earn on this host short of an error
/// (PRD §5.2): a `host_gpu` this host lacks that a paravirtual mode falls
/// back from, and a render GPU nothing picked on a host with several. An
/// unreadable host config says nothing here; validation already said it.
pub fn gpu_warnings(
    file: &crate::config::LabFile,
    chosen: impl Fn(&crate::config::model::Vm) -> bool,
) -> Vec<String> {
    let Ok(host) = crate::config::host::HostConfig::load_default() else {
        return Vec::new();
    };
    let gpus = file
        .lab
        .vms
        .iter()
        .filter(|vm| chosen(vm))
        .filter_map(|vm| Some((vm.name.as_str(), vm.gpu.as_ref()?)));
    let mut out = crate::qemu::hostgpu::warnings(gpus, &host, &crate::qemu::hostgpu::Sysfs::host());
    // What a vmlab-hv VM's `gpu {}` earns besides (card #447): the host
    // GPU's `qemu_env` it ignores, and a render server that is not its
    // bundle's, judged by this process's `RENDER_SERVER_EXEC_PATH`. The lab
    // daemon judges its own environment again at the start and logs it.
    if let Ok(ctx) = HostContext::at(&file.root) {
        let vms = file.lab.vms.iter().filter(|vm| chosen(vm));
        out.extend(config::validate::macos_gpu_warnings(vms, &ctx));
        let on_vmlab: Vec<String> = config::validate::vm_hypervisors(&file.lab, &ctx)
            .into_iter()
            .filter(|(_, kind)| *kind == crate::config::hypervisor::HypervisorKind::Vmlab)
            .map(|(name, _)| name)
            .collect();
        let gpus = file
            .lab
            .vms
            .iter()
            .filter(|vm| chosen(vm) && on_vmlab.contains(&vm.name))
            .filter_map(|vm| vm.gpu.as_ref());
        let inherited = std::env::var(crate::qemu::hostgpu::RENDER_SERVER_VAR).ok();
        out.extend(crate::qemu::hostgpu::vmlab_hv_warnings(
            gpus,
            &host,
            std::env::var_os("PATH").as_deref(),
            inherited.as_deref(),
        ));
    }
    out
}

/// Full validation of the cwd's lab; every side-effecting verb runs this
/// first (PRD §5.1: implicitly every other verb).
pub fn validate_current() -> Result<crate::config::LabFile> {
    validate_at(&super::lab::lab_root_here()?)
}

/// The same for the lab in this directory.
fn validate_at(root: &Path) -> Result<crate::config::LabFile> {
    let mut file = config::load_lab_root(root).map_err(miette_to_anyhow)?;
    // Validation checks the name the file declares; the instance this
    // directory runs as (crate::instance) is applied after it.
    let issues = config::validate(&file, &HostContext::at(root)?);
    if issues.is_empty() {
        match super::lab::lab_of_client() {
            Some(lab) if lab.root == root => crate::instance::adopt(&mut file, &lab.name, root)?,
            _ => crate::instance::apply(&mut file, root)?,
        }
        return Ok(file);
    }
    Err(miette_to_anyhow(validation_error(root, issues)))
}

/// The issues validation raised about the lab file under `root`, renderable
/// against that file.
fn validation_error(root: &Path, issues: config::IssueList) -> ConfigErrors {
    let path = crate::paths::lab_file(root);
    let name = path.display().to_string();
    let source = std::fs::read_to_string(&path).unwrap_or_default();
    // The excerpts a report prints hold no password and no secret value, and
    // an issue about something an imported file declares is shown in that
    // file.
    config::diagnostic(&source, &name, root, issues)
}

fn miette_to_anyhow(e: ConfigErrors) -> anyhow::Error {
    // The lab file of a client that is away. The report has nothing to add.
    let mut messages = e.issues.iter().map(|issue| issue.message.as_str());
    let away = |text| crate::client_paths::away(Path::new(&e.name), text);
    if let Some(text) = messages.find_map(away) {
        return anyhow::anyhow!(text);
    }
    // The lines after the first of a message are commands to copy (card
    // #3272), which a wrapped report cuts in two. It would cut the paths too
    // that a client gets in its own form (§23.4).
    if crate::client_paths::is_served()
        || e.issues.iter().any(|issue| issue.message.contains('\n'))
    {
        return anyhow::anyhow!("{:?}", Unwrapped(e));
    }
    anyhow::anyhow!("{:?}", miette::Report::new(e))
}

/// The report of the errors with no line wrapped.
struct Unwrapped(ConfigErrors);

impl std::fmt::Debug for Unwrapped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let handler = miette::MietteHandlerOpts::new().wrap_lines(false).build();
        miette::ReportHandler::debug(&handler, &self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Card #3272: the commands of a refusal stay whole in the report.
    #[test]
    fn a_report_does_not_wrap_the_commands_of_a_message() {
        let command = format!("echo 8192 | sudo tee /{}/size_limit_mb", "long/".repeat(30));
        let issue = config::Issue::new(format!("the limit is too low\n{command}"));
        let error = config::diagnostic("", "vmlab.wcl", Path::new("/"), vec![issue]);
        let shown = miette_to_anyhow(error).to_string();
        assert!(shown.contains(&command), "{shown}");
        assert!(shown.contains("the limit is too low"), "{shown}");
    }

    /// The lab file is in the mount of a client that is away (§23.4).
    #[test]
    fn a_lab_file_out_of_reach_names_the_client_and_its_path() {
        let file = "/state/clients/00112233445566778899aabbccddeeff/root/home/ann/web/vmlab.wcl";
        let read = |error: &str| {
            let issue = config::Issue::new(format!("cannot read {file}: {error}"));
            let error = config::diagnostic("", file, Path::new("/"), vec![issue]);
            miette_to_anyhow(error).to_string()
        };
        let shown = read("Input/output error (os error 5)");
        assert!(shown.contains("are out of reach"), "{shown}");
        assert!(shown.contains(" /home/ann/web/vmlab.wcl "), "{shown}");
        assert!(!shown.contains("/state/"), "{shown}");
        let shown = read("Permission denied (os error 13)");
        assert!(shown.contains("Permission denied"), "{shown}");
    }

    /// A host that knows no profile and no template.
    struct KnowsNothing;

    impl ValidationContext for KnowsNothing {
        fn template_meta(
            &self,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> Option<crate::template::TemplateMeta> {
            None
        }
        fn profile(&self, _: &str) -> Option<crate::profiles::Profile> {
            None
        }
        fn check_container_hardware(
            &self,
            _: &crate::config::model::Container,
        ) -> Result<(), String> {
            Ok(())
        }
        fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
            Ok(())
        }
    }

    /// An issue labelled with a whole `vm` block prints every line of it
    /// (config review F5). The login's password and a `secret = true`
    /// variable's value are in those lines and must not be in the report.
    #[test]
    fn a_diagnostic_does_not_show_a_secret_value() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(crate::paths::LAB_FILE),
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    profile = "no-such-profile"
    login "dev" { user = "dev" password = "hunter2-login" }
    playbook "pb" {
      play = "base"
      var "token" { value = "hunter2-var" secret = true }
      var "domain" { value = "plain-var" }
    }
  }
}
"#,
        )
        .unwrap();
        let file = config::load_lab_root(root.path()).expect("the lab file loads");
        let issues = config::validate(&file, &KnowsNothing);
        assert!(
            issues.iter().any(|i| i.message.contains("unknown profile")),
            "{issues:?}"
        );
        let err = validation_error(root.path(), issues);
        let shown = format!("{:?}", miette::Report::new(err));
        assert!(shown.contains("unknown profile"), "{shown}");
        // The excerpt is still there, with what is not a secret in it.
        assert!(shown.contains("plain-var"), "{shown}");
        assert!(shown.contains("password"), "{shown}");
        assert!(!shown.contains("hunter2-login"), "{shown}");
        assert!(!shown.contains("hunter2-var"), "{shown}");
    }
}
