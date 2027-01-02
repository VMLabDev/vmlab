//! Semantic validation (PRD §5.1): everything that can be caught without
//! touching QEMU. Runs after schema checking and extraction.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::Path;

use super::hypervisor::{
    HostFacts, HypervisorDefaults, HypervisorKind, qemu_refusals, vmlab_refusals,
};
use super::model::*;
use super::{Issue, IssueList};
use crate::labd::network::NAT_SEGMENT;
use crate::labd::share_plan::{HostVirtiofsd, Transport, container_volume_transport};
use crate::profiles::{GuestOs, Profile};
use crate::qemu::resolve::{
    Layer, default_profile, effective_profile_name, key_store_conflict, nested_cpu_model_conflict,
    nested_tcg_conflict, resolve_accel, resolve_cpu_model, resolve_firmware, resolve_key_store,
    vm_arch,
};
use crate::scripting::ScriptEntry;
use crate::template::TemplateMeta;
use crate::template::meta::Purpose;
use crate::wsl::words::has_drive;

/// Host facilities the validator consults. The CLI wires the real template
/// store and Jarrah compiler; tests substitute fakes.
///
/// The lookups return the template's recorded hardware and the profile
/// itself rather than a bare "it exists", because §5.1 checks that reason
/// about hardware have to resolve it first — a VM's firmware or secure boot
/// may have been inherited from either layer (§5.2).
pub trait ValidationContext {
    /// Container volumes use the host daemon even when VMs serve virtiofs in process.
    fn container_virtiofsd(&self) -> HostVirtiofsd {
        HostVirtiofsd::Absent
    }

    fn check_apple_smc_osk(&self) -> Result<(), String> {
        Err(super::host::APPLE_SMC_OSK_REQUIRED.into())
    }
    /// Recorded metadata for a template version in the store, if it is there,
    /// with its installed variants (§6.6). Validation selects the variant a
    /// reference names itself, through [`TemplateMeta::select_variant`].
    fn template_meta(&self, arch: &str, name: &str, version: Option<&str>) -> Option<TemplateMeta>;
    /// Why a version that a shared store has cannot be used, when it is there
    /// and [`Self::template_meta`] gives nothing.
    fn template_refused(&self, _arch: &str, _name: &str, _version: Option<&str>) -> Option<String> {
        None
    }
    /// A named guest OS profile, if it is known.
    fn profile(&self, name: &str) -> Option<Profile>;
    /// Run a container's micro-VM hardware through the real resolver
    /// (declaration > profile) and report what it says. Delegated rather
    /// than restated: precedence has one implementation, and the message a
    /// missing layer produces is the message the user should read
    /// (ADR-0008). A permissive context may answer `Ok`.
    fn check_container_hardware(&self, container: &Container) -> Result<(), String>;
    /// Check a Jarrah script and its required entry point at an absolute path.
    fn check_script(&self, path: &Path, entry: ScriptEntry) -> Result<(), String>;
    /// Can this host give a `gpu {}` its host GPU (PRD §5.2)? The same
    /// pick and sysfs resolution a start runs: a passthrough `host_gpu` this
    /// host lacks, or nothing to pick, or a picked GPU sysfs or its
    /// `vulkan_icd` or `qemu_binary` does not bear out — the latter judged
    /// against `arch`, the VM's arch where it is known, and only on QEMU
    /// (`hypervisor`), since vmlab-hv ignores it. The reason when not.
    /// A paravirtual
    /// name this host lacks is a warning, not this. A permissive context
    /// answers `Ok`.
    fn check_host_gpu(
        &self,
        _gpu: &Gpu,
        _arch: Option<&str>,
        _hypervisor: HypervisorKind,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Does the host GPU of an Apple M1 machine with the M1's GPU import the
    /// machine's RAM (card #3272)? The refusal when macOS cannot have it. A
    /// permissive context, and a host that cannot tell, answer `Ok`.
    fn check_gpu_ram(&self, _vm: &crate::qemu::ResolvedVm) -> Result<(), String> {
        Ok(())
    }

    /// The host config's default hypervisor per machine kind (PRD §22). A
    /// permissive context uses automatic VM selection and QEMU containers.
    fn hypervisor_defaults(&self) -> HypervisorDefaults {
        HypervisorDefaults::default()
    }

    fn existing_hypervisor(&self, _machine: &str) -> Option<HypervisorKind> {
        None
    }

    /// The host facts vmlab-hv's refusals read: the host's arch and whether
    /// KVM is usable (PRD §22). A permissive context answers an x86_64 KVM
    /// host, which refuses nothing a lab file alone does not.
    fn host_facts(&self) -> HostFacts {
        HostFacts {
            arch: "x86_64".into(),
            kvm: true,
        }
    }

    fn template_exists(&self, arch: &str, name: &str, version: Option<&str>) -> bool {
        self.template_meta(arch, name, version).is_some()
    }
    fn profile_exists(&self, name: &str) -> bool {
        self.profile(name).is_some()
    }
}

/// What a lab on a server cannot have yet (server mode, PRD §23.4): folders that
/// the host and a guest change together, other than a share of a Linux or Windows
/// guest.
/// `family` gives the family of a guest where it is known.
pub(crate) fn server_refusals(
    file: &LabFile,
    family: impl Fn(&Vm) -> Option<GuestOs>,
) -> IssueList {
    let mut issues = IssueList::new();
    let mut refuse = |span, machine: MachineCfg<'_>, what: &str| {
        let kind = match machine {
            MachineCfg::Vm(_) => "vm",
            MachineCfg::Container(_) => "container",
        };
        let name = machine.name();
        let text =
            format!("{kind} \"{name}\" has {what}, and this does not work with a server yet");
        issues.push(Issue::at(span, text));
    };
    for machine in file.lab.machines() {
        match machine {
            MachineCfg::Vm(vm) => {
                if let Some(what) = server_share_problem(vm, family(vm)) {
                    refuse(vm.span, machine, what);
                }
            }
            MachineCfg::Container(container) => {
                let is_host = |volume: &&Volume| matches!(volume.source, VolumeSource::Host(_));
                if container.volumes.iter().any(|volume| is_host(&volume)) {
                    refuse(container.span, machine, "a volume in a folder of the host");
                }
            }
        }
        if let Some(dev) = machine.dev().filter(|dev| dev.workspace.is_some()) {
            refuse(dev.span, machine, "a workspace (`@dev`)");
        }
    }
    issues
}

/// Why the shares of this VM do not work on a server. With an unknown family
/// the start of the VM asks again.
fn server_share_problem(vm: &Vm, family: Option<GuestOs>) -> Option<&'static str> {
    match family {
        _ if vm.shares.is_empty() => None,
        Some(GuestOs::Macos) => Some("a shared folder (`share`) and a macOS guest"),
        Some(GuestOs::Linux | GuestOs::Windows) | None => None,
    }
}

/// The family as the lab file alone tells it. The template can say another one.
pub(crate) fn declared_family(vm: &Vm) -> Option<GuestOs> {
    vm.profile.as_deref().and_then(GuestOs::from_name)
}

/// The same as an error, when the lab is one of a client.
pub(crate) fn check_server(file: &LabFile) -> anyhow::Result<()> {
    if crate::client_paths::Client::of(&file.root).is_none() {
        return Ok(());
    }
    let refused: Vec<_> = server_refusals(file, declared_family)
        .into_iter()
        .map(|it| it.message)
        .collect();
    anyhow::ensure!(refused.is_empty(), "{}", refused.join("\n"));
    Ok(())
}

/// The same for the start of one VM, whose family is known now. `shares` are the
/// real paths of its shared folders.
pub(crate) fn check_server_shares(
    vm: &Vm,
    family: GuestOs,
    shares: &[std::path::PathBuf],
) -> anyhow::Result<()> {
    let is_of_client = |path: &std::path::PathBuf| crate::client_paths::Client::of(path).is_some();
    if shares.iter().any(is_of_client)
        && let Some(what) = server_share_problem(vm, Some(family))
    {
        anyhow::bail!(
            "vm \"{}\" has {what}, and this does not work with a server yet",
            vm.name
        );
    }
    Ok(())
}

/// Paths of Windows in a lab file, which WSL does not know in this form (F5 of
/// `docs/plans/windows-install/DESIGN.md`).
fn windows_paths(file: &LabFile) -> IssueList {
    let mut issues = IssueList::new();
    super::host_paths::each(&mut file.clone(), &mut |named| {
        let Some(path) = named.path.to_str().filter(|path| has_drive(path)) else {
            return;
        };
        let (drive, rest) = path.split_at(2);
        let drive = drive[..1].to_ascii_lowercase();
        issues.push(Issue::new(format!(
            "{}: {path} is a path of Windows. In WSL it is /mnt/{drive}{}",
            named.by,
            rest.replace('\\', "/")
        )));
    });
    issues
}

/// Validate a parsed lab file. Returns every problem found (never short-
/// circuits — the goal is one complete report).
pub fn validate(file: &LabFile, ctx: &dyn ValidationContext) -> IssueList {
    let mut issues = IssueList::new();
    let lab = &file.lab;

    check_dns_label(&lab.name, lab.span, "lab name", &mut issues);
    if crate::client_paths::Client::of(&file.root).is_some() {
        let family = |vm: &Vm| {
            let name = effective_profile_name(vm, TemplateLayer::of(vm, ctx).meta())?;
            ctx.profile(&name)?.guest_os()
        };
        issues.extend(server_refusals(file, family));
    }

    if crate::wsl::is_wsl() {
        issues.extend(windows_paths(file));
    }

    // -- segments -------------------------------------------------------
    check_dns_rules(&lab.records, &lab.sinkholes, &mut issues);
    let mut seg_names = HashSet::new();
    for seg in &lab.segments {
        if !seg_names.insert(seg.name.to_ascii_lowercase()) {
            issues.push(Issue::at(
                seg.span,
                format!("duplicate segment \"{}\"", seg.name),
            ));
        }
        check_dns_label(&seg.name, seg.span, "segment name", &mut issues);
        check_dns_rules(&seg.records, &seg.sinkholes, &mut issues);
        check_segment_addresses(seg, &mut issues);
        if seg.name == NAT_SEGMENT && lab.machines().any(|m| m.nics().iter().any(|n| n.nat)) {
            issues.push(Issue::at(
                seg.span,
                "segment \"nat\" is reserved when a machine uses `nic { nat = true }`",
            ));
        }
        // A /0 covers the entire auto-subnet pool. At the other end, a
        // segment needs at least two usable addresses for a gateway and guest.
        if let Some(subnet) = seg.subnet
            && !(1..=30).contains(&subnet.prefix_len())
        {
            issues.push(Issue::at(
                seg.span,
                format!(
                    "segment \"{}\" subnet {subnet} must have a prefix length from /1 to /30",
                    seg.name
                ),
            ));
        }
        for other in &lab.segments {
            if !std::ptr::eq(seg, other)
                && let (Some(a), Some(b)) = (seg.subnet, other.subnet)
                && seg.name <= other.name
                && (a.contains(&b.network()) || b.contains(&a.network()))
            {
                issues.push(Issue::at(
                    seg.span,
                    format!(
                        "segments \"{}\" ({a}) and \"{}\" ({b}) have overlapping subnets",
                        seg.name, other.name
                    ),
                ));
            }
        }
        // Daemon inter-segment routing is lab-local (§9.6): a global segment
        // has no daemon gateway in this lab to route through.
        if seg.global && !seg.routes_to.is_empty() {
            issues.push(Issue::at(
                seg.span,
                format!(
                    "segment \"{}\" is global and declares routes_to — daemon inter-segment \
                     routing is lab-local (PRD §9.6)",
                    seg.name
                ),
            ));
        }
        for target in &seg.routes_to {
            match lab.segments.iter().find(|s| &s.name == target) {
                None => issues.push(Issue::at(
                    seg.span,
                    format!(
                        "segment \"{}\" routes_to undeclared segment \"{target}\"",
                        seg.name
                    ),
                )),
                Some(t) if t.name == seg.name => issues.push(Issue::at(
                    seg.span,
                    format!("segment \"{}\" routes_to itself", seg.name),
                )),
                Some(t) if t.global => issues.push(Issue::at(
                    seg.span,
                    format!(
                        "segment \"{}\" routes_to global segment \"{target}\" — daemon \
                         inter-segment routing is lab-local (PRD §9.6)",
                        seg.name
                    ),
                )),
                Some(_) => {}
            }
        }
        for fwd in &seg.forwards {
            let Some(machine) = lab.machine(&fwd.vm) else {
                issues.push(Issue::at(
                    fwd.span,
                    format!("forward references undefined vm/container \"{}\"", fwd.vm),
                ));
                continue;
            };
            if !machine
                .nics()
                .iter()
                .any(|nic| nic.segment.as_ref() == Some(&seg.name))
            {
                issues.push(Issue::at(
                    fwd.span,
                    format!(
                        "forward target \"{}\" has no NIC on segment \"{}\"",
                        fwd.vm, seg.name
                    ),
                ));
            }
        }
        // Cross-host peering rides the supervisor's shared switch, so a
        // connect {} on a lab-local segment would be silently ignored.
        if let Some(c) = &seg.connect {
            if !seg.global {
                issues.push(Issue::at(
                    c.span,
                    format!(
                        "segment \"{}\" declares connect {{ }} but is not global — cross-host \
                         peering requires `global = true` (PRD §9.2)",
                        seg.name
                    ),
                ));
            }
            if c.host.trim().is_empty() {
                issues.push(Issue::at(
                    c.span,
                    format!("segment \"{}\": connect host must not be empty", seg.name),
                ));
            } else if !valid_peer(&c.host) {
                issues.push(Issue::at(
                    c.span,
                    "connect host must be a hostname or IP with an optional port from 1 to 65535",
                ));
            }
        }
    }

    // -- duplicate forward host ports across the lab ----------------------
    // Container `port` blocks compile into the same forward machinery, so
    // they share the uniqueness space with segment forwards. Only declared
    // ports can collide: an omitted one is picked free at install time. Two
    // forwards on one port collide when their protocols and bind addresses
    // overlap (§9.8).
    let mut fwd_ports: Vec<(u16, Ipv4Addr, Proto)> = Vec::new();
    let mut claim = |port: u16, bind: Option<Ipv4Addr>, proto: Proto| {
        let bind = bind.unwrap_or(Ipv4Addr::LOCALHOST);
        let taken = fwd_ports.iter().any(|(used_port, used_bind, used_proto)| {
            *used_port == port
                && used_proto.overlaps(proto)
                && forward_binds_overlap(*used_bind, bind)
        });
        fwd_ports.push((port, bind, proto));
        taken
    };
    for seg in &lab.segments {
        for fwd in &seg.forwards {
            let Some(port) = fwd.host_port else { continue };
            if claim(port, fwd.bind, fwd.proto) {
                issues.push(Issue::at(
                    fwd.span,
                    format!("duplicate forward host_port {port}"),
                ));
            }
        }
    }
    for c in &lab.containers {
        for p in &c.ports {
            let Some(port) = p.host_port else { continue };
            if claim(port, p.bind, p.proto) {
                issues.push(Issue::at(
                    p.span,
                    format!("duplicate forward host port {port}"),
                ));
            }
        }
    }

    // -- VMs --------------------------------------------------------------
    // VMs and containers share one name namespace, and DNS folds ASCII case.
    let mut machine_names = HashSet::new();
    let mut static_ips: HashMap<Ipv4Addr, Span> = HashMap::new();
    let mut macs: HashMap<MacAddr, Span> = HashMap::new();
    let mut segment_gateways: HashMap<String, Span> = HashMap::new();
    for vm in &lab.vms {
        let vm_hypervisor = selected_hypervisor(MachineCfg::Vm(vm), ctx);
        if !machine_names.insert(vm.name.to_ascii_lowercase()) {
            issues.push(Issue::at(
                vm.span,
                format!(
                    "duplicate name \"{}\" — VM and container names share one namespace",
                    vm.name
                ),
            ));
        }
        check_dns_label(&vm.name, vm.span, "vm name", &mut issues);
        check_vm_template(file, vm, ctx, &mut issues);
        check_vm_hardware(file, vm, ctx, &mut issues);
        check_nics(
            lab,
            &vm.nics,
            &mut static_ips,
            &mut macs,
            &mut segment_gateways,
            &mut issues,
        );

        check_machine_refs(
            lab,
            &format!("vm \"{}\"", vm.name),
            &vm.name,
            vm.span,
            [
                ("depends_on", &vm.depends_on),
                ("depends_on_provision", &vm.depends_on_provision),
            ],
            &mut issues,
        );

        // virtiofs is a vhost-user device, so it needs no guest networking. Every
        // other transport lands on SMB, which is reachable only over a segment
        // (PRD §7.5) — and `auto` can still fall back to it at VM start.
        if vm.nics.is_empty()
            && vm
                .shares
                .iter()
                .any(|s| s.transport != ShareTransport::Virtiofs)
        {
            issues.push(Issue::at(
                vm.span,
                format!(
                    "vm \"{}\" declares shares but has no NICs — SMB shares are reachable only \
                     over a segment (PRD §7.5); set `transport = \"virtiofs\"` to share without \
                     one",
                    vm.name
                ),
            ));
        }
        let profile_name = effective_profile_name(vm, TemplateLayer::of(vm, ctx).meta());
        let profile = profile_name.as_deref().and_then(|name| ctx.profile(name));
        let family = profile.as_ref().and_then(Profile::guest_os);
        for share in &vm.shares {
            // The path the server is given: `~` is the home directory there,
            // so it is here too (docs/reviews/config-2.md F19).
            let served = crate::labd::share_plan::resolve_share_host(
                &file.root,
                Some(&crate::paths::home()),
                &share.host,
            );
            if !served.is_dir() {
                issues.push(Issue::at(
                    share.span,
                    format!(
                        "share host path {} is not a directory",
                        share.host.display()
                    ),
                ));
            }
            if share.name.is_empty() {
                issues.push(Issue::at(
                    share.span,
                    format!(
                        "cannot derive a share name from guest path `{}` — set `name`",
                        share.guest
                    ),
                ));
            } else if let Some(problem) = crate::smb::config::share_name_problem(&share.name) {
                // A derived name is already `[a-z0-9_]`; an explicit one is
                // taken as written and becomes an `smb.conf` section header.
                issues.push(Issue::at(
                    share.span,
                    format!("share name \"{}\": {problem}", share.name.escape_debug()),
                ));
            }
            let target_problem = share_guest_problem(&share.guest, family, profile_name.as_deref());
            if let Some(problem) = target_problem {
                issues.push(Issue::at(share.span, format!("share guest path {problem}")));
            }
            // Whatever the transport: `auto` can land on SMB, and a virtiofs
            // guest writes the same files (docs/reviews/smb.md F1).
            if let Some(problem) = crate::smb::config::share_host_problem(
                &served,
                share.transport != ShareTransport::Virtiofs,
            ) {
                issues.push(Issue::at(share.span, format!("share {problem}")));
            }
            if let Some(problem) = share_over_lab_state(&file.root, &served) {
                issues.push(Issue::at(share.span, format!("share {problem}")));
            }
            // vmlab-hv serves a VM's shares itself (§22, phase 2e): the
            // host's virtiofsd is never asked.
        }
        // The family a VM's logins are judged against is the §5.2 resolved
        // profile, so a lab that names its profile only on the template still
        // gets the Windows rules.
        check_logins("vm", &vm.name, &vm.logins, family, &mut issues);
        if let Some(dev) = &vm.dev {
            check_dev_arguments(dev, &file.root, family, profile.as_ref(), &mut issues);
        }
        for m in &vm.media {
            check_media(&file.root, m, &mut issues);
        }
        for d in &vm.extra_disks {
            check_disk_block(&file.root, d, &mut issues);
        }
        check_disk_names(&format!("vm \"{}\"", vm.name), &vm.extra_disks, &mut issues);
        if let Some(min) = vm.memory_min {
            let name = &vm.name;
            if !vm.balloon {
                issues.push(Issue::at(
                    vm.span,
                    format!("vm \"{name}\": memory_min requires balloon = true"),
                ));
            } else if min == 0 || !min.is_multiple_of(1 << 20) {
                issues.push(Issue::at(
                    vm.span,
                    format!("vm \"{name}\": memory_min must be a positive whole number of MiB"),
                ));
            }
        }
        check_window_device(vm, profile_name.as_deref(), family, &mut issues);
        if let Some(gpu) = &vm.gpu {
            check_virtual_display_family(gpu, family, &mut issues);
            check_gpu(
                &format!("vm \"{}\"", vm.name),
                gpu,
                vm_arch(vm).as_deref(),
                vm_hypervisor,
                ctx,
                &mut issues,
            );
        }
        // The VM's `gpu {}` or its template's.
        if let Some(Ok(hardware)) = vm_hardware(vm, ctx)
            && let Err(why) = ctx.check_gpu_ram(&hardware)
        {
            issues.push(Issue::at(vm.gpu.as_ref().map_or(vm.span, |g| g.span), why));
        }
        check_key_store_declaration(
            &format!("vm \"{}\"", vm.name),
            vm.span,
            vm.secure_boot_keys,
            vm.secure_boot_vars.as_deref(),
            &file.root,
            &mut issues,
        );
        let layer = TemplateLayer::of(vm, ctx);
        let macos = macos_vm_issues(vm, layer.meta());
        if macos.is_empty()
            && !crate::config::model::is_macos_m1(
                vm.board.or(layer.meta().and_then(|m| m.board)),
                effective_profile_name(vm, layer.meta()).as_deref(),
            )
        {
            for why in m1n1_issues(vm, &file.root) {
                issues.push(Issue::at(vm.span, why));
            }
        }
        for why in macos {
            issues.push(Issue::at(vm.span, why));
        }
        if let Some(path) = &vm.sep_session
            && let Err(why) = sep_session_check(
                &format!("vm \"{}\"", vm.name),
                path,
                &file.root,
                crate::config::model::is_macos_m1(
                    vm.board.or(layer.meta().and_then(|m| m.board)),
                    effective_profile_name(vm, layer.meta()).as_deref(),
                ),
                layer.meta().map(|m| m.version.as_str()),
            )
        {
            issues.push(Issue::at(vm.span, why));
        }
        if vm.boot_logo.is_some() && vm.board.is_some() {
            issues.push(Issue::at(
                vm.span,
                format!(
                    "vm \"{}\": {}",
                    vm.name,
                    crate::qemu::bootsplash::BOARD_REFUSAL
                ),
            ));
        } else if let Some(logo) = &vm.boot_logo
            && let Some(why) = crate::qemu::bootsplash::problem(
                &format!("vm \"{}\"", vm.name),
                logo,
                &file.root.join(logo),
            )
        {
            issues.push(Issue::at(vm.span, why));
        }
        for path in [&vm.cdrom, &vm.floppy].into_iter().flatten() {
            if !file.root.join(path).is_file() {
                issues.push(Issue::at(
                    vm.span,
                    format!(
                        "vm \"{}\": attachment {} does not exist",
                        vm.name,
                        path.display()
                    ),
                ));
            }
        }
    }

    // -- containers ---------------------------------------------------------
    for c in &lab.containers {
        if !machine_names.insert(c.name.to_ascii_lowercase()) {
            issues.push(Issue::at(
                c.span,
                format!(
                    "duplicate name \"{}\" — VM and container names share one namespace",
                    c.name
                ),
            ));
        }
        check_dns_label(&c.name, c.span, "container name", &mut issues);

        // Micro-VM hardware, through the same chain as a VM's. An unknown
        // profile is reported here rather than by the resolver's own error,
        // so it reads like every other unknown-profile issue.
        if let Some(p) = &c.profile
            && !ctx.profile_exists(p)
        {
            issues.push(Issue::at(c.span, format!("unknown profile \"{p}\"")));
        } else if let Err(msg) = ctx.check_container_hardware(c) {
            issues.push(Issue::at(c.span, msg));
        }

        if c.mode == ContainerMode::Idle {
            if c.entrypoint.is_some() || c.command.is_some() {
                issues.push(Issue::at(
                    c.span,
                    format!(
                        "idle container \"{}\" cannot declare `entrypoint` or `command`",
                        c.name
                    ),
                ));
            }
            if c.healthcheck.is_some() {
                issues.push(Issue::at(
                    c.span,
                    format!("idle container \"{}\" cannot declare a healthcheck", c.name),
                ));
            }
        }
        check_nics(
            lab,
            &c.nics,
            &mut static_ips,
            &mut macs,
            &mut segment_gateways,
            &mut issues,
        );

        check_machine_refs(
            lab,
            &format!("container \"{}\"", c.name),
            &c.name,
            c.span,
            [
                ("depends_on", &c.depends_on),
                ("depends_on_provision", &c.depends_on_provision),
            ],
            &mut issues,
        );

        if !c.ports.is_empty() && c.nics.is_empty() {
            issues.push(Issue::at(
                c.span,
                format!(
                    "container \"{}\" declares ports but has no NICs — forwards need a segment \
                     to reach the container over",
                    c.name
                ),
            ));
        }

        if c.nics.is_empty()
            && !c.volumes.is_empty()
            && container_volume_transport(
                ctx.container_virtiofsd(),
                c.volumes.iter().any(|v| v.read_only),
            ) == Transport::Smb
        {
            issues.push(Issue::at(
                c.span,
                format!(
                    "container \"{}\" declares volumes but has no NICs — SMB volumes need a \
                     segment gateway. Add a NIC or install virtiofsd with support for all \
                     declared volumes (PRD §18)",
                    c.name
                ),
            ));
        }

        // A container's guest is the OCI image inside a Linux micro-VM, so
        // its family is fixed regardless of the profile it names — the
        // `container` profile carries micro-VM size, not a guest OS.
        check_logins(
            "container",
            &c.name,
            &c.logins,
            Some(GuestOs::Linux),
            &mut issues,
        );
        if let Some(dev) = &c.dev {
            check_dev_arguments(
                dev,
                &file.root,
                Some(GuestOs::Linux),
                c.profile
                    .as_deref()
                    .and_then(|name| ctx.profile(name))
                    .as_ref(),
                &mut issues,
            );
        }

        let mut env_names = HashSet::new();
        for var in &c.env {
            if !env_names.insert(&var.name) {
                issues.push(Issue::at(
                    var.span,
                    format!("duplicate environment variable `{}`", var.name),
                ));
            }
        }

        let mut targets = HashSet::new();
        for v in &c.volumes {
            let target = volume_target_components(&v.target);
            if target.is_empty() {
                issues.push(Issue::at(
                    v.span,
                    "volume cannot mount over the container root",
                ));
            } else if !targets.insert(target) {
                issues.push(Issue::at(
                    v.span,
                    format!("duplicate volume target `{}`", v.target),
                ));
            }
            if let VolumeSource::Host(host) = &v.source {
                let path = file.root.join(host);
                if !path.is_dir() {
                    issues.push(Issue::at(
                        v.span,
                        format!("volume host path {} is not a directory", host.display()),
                    ));
                }
                // A volume can ride CIFS, where smb.conf takes the path as
                // a line and Samba expands a `%` in it (docs/reviews/smb-2.md
                // F18): refuse it here, not at `up`.
                if let Some(problem) = crate::smb::config::share_host_problem(&path, true) {
                    issues.push(Issue::at(v.span, format!("volume {problem}")));
                }
                // A named volume lives under the state directory by vmlab's
                // own hand; a host bind over it is the guest's way in.
                if let Some(problem) = share_over_lab_state(&file.root, &path) {
                    issues.push(Issue::at(v.span, format!("volume {problem}")));
                }
            }
        }
    }

    // The two keys are separate graphs (§7.2): a loop that crosses them
    // cannot deadlock, since starting a machine never waits for provisioning.
    check_dependency_cycles(lab, "depends_on", |m| m.depends_on(), &mut issues);
    check_dependency_cycles(
        lab,
        "depends_on_provision",
        |m| m.depends_on_provision(),
        &mut issues,
    );
    check_dev_defaults(lab, &mut issues);
    check_hypervisors(lab, ctx, &mut issues);

    // -- per-machine configuration steps ------------------------------------
    // `provision`/`playbook` blocks live inside the vm/container they
    // configure; the machine is the target, so there is nothing to
    // cross-reference here beyond the folders and scripts themselves.
    let mut scripts = Vec::new();
    for vm in &lab.vms {
        for p in &vm.provisions {
            scripts.push((&p.script, p.span, ScriptEntry::Main));
        }
        // config-weave ships guest binaries only for x86_64; reject machines
        // whose arch is statically known to differ. Unknown archs (registry
        // templates without `arch`) are caught by the daemon's preflight.
        let arch = match &vm.template {
            TemplateRef::Store { arch, .. } => Some(arch.as_str()),
            _ => vm.arch.as_deref(),
        };
        let profile = effective_profile_name(vm, TemplateLayer::of(vm, ctx).meta());
        let family = profile_family(ctx, profile.as_deref());
        for p in &vm.playbooks {
            check_playbook(p, &file.root, family, &mut issues);
            // A guest-resident binary is the guest's own business; only a
            // pushed one has to be config-weave's x86_64 build.
            if let Some(arch) = arch
                && arch != "x86_64"
                && p.guest_bin.is_none()
            {
                issues.push(Issue::at(
                    p.span,
                    format!(
                        "playbook {} runs on \"{}\" ({arch}) — config-weave ships binaries only for x86_64",
                        p.path.display(),
                        vm.name
                    ),
                ));
            }
        }
    }
    for c in &lab.containers {
        for p in &c.provisions {
            scripts.push((&p.script, p.span, ScriptEntry::Main));
        }
        // A container always runs vmlab's own Linux guest (§18).
        for p in &c.playbooks {
            check_playbook(p, &file.root, Some(GuestOs::Linux), &mut issues);
        }
    }

    for h in &lab.handlers {
        scripts.push((&h.run, h.span, ScriptEntry::Handler));
        if !EVENT_NAMES.contains(&h.event.as_str()) {
            issues.push(Issue::at(
                h.span,
                format!(
                    "unknown event \"{}\" (known: {})",
                    h.event,
                    EVENT_NAMES.join(", ")
                ),
            ));
        }
        let target_kind = if h.event.starts_with("vm.") {
            Some("vm")
        } else if h.event.starts_with("container.") {
            Some("container")
        } else if h.event.starts_with("snapshot.") {
            Some("machine")
        } else {
            None
        };
        if !h.targets.is_empty() && target_kind.is_none() {
            issues.push(Issue::at(
                h.span,
                format!(
                    "event \"{}\" is lab-wide and cannot declare targets",
                    h.event
                ),
            ));
        }
        for target in &h.targets {
            if !machine_exists(lab, target) {
                issues.push(Issue::at(
                    h.span,
                    format!("event handler targets undefined vm/container \"{target}\""),
                ));
            } else if target_kind == Some("vm") && !lab.vms.iter().any(|vm| vm.name == *target) {
                issues.push(Issue::at(
                    h.span,
                    format!(
                        "event \"{}\" can target only VMs, not \"{target}\"",
                        h.event
                    ),
                ));
            } else if target_kind == Some("container")
                && !lab
                    .containers
                    .iter()
                    .any(|container| container.name == *target)
            {
                issues.push(Issue::at(
                    h.span,
                    format!(
                        "event \"{}\" can target only containers, not \"{target}\"",
                        h.event
                    ),
                ));
            }
        }
    }
    for t in &file.templates {
        for p in &t.provisions {
            scripts.push((&p.script, p.span, ScriptEntry::Main));
        }
        if let Some(fb) = &t.first_boot {
            scripts.push((fb, t.span, ScriptEntry::Main));
        }
        for v in &t.variants {
            for p in &v.provisions {
                scripts.push((&p.script, p.span, ScriptEntry::Main));
            }
            if let Some(fb) = &v.first_boot {
                scripts.push((fb, v.span, ScriptEntry::Main));
            }
        }
    }
    for (script, span, entry) in scripts {
        let path = file.root.join(script);
        if !path.is_file() {
            issues.push(Issue::at(
                span,
                format!(
                    "script {} does not exist{}",
                    script.display(),
                    crate::scripting::files::rename_hint(&path)
                ),
            ));
        } else if let Err(e) = ctx.check_script(&path, entry) {
            issues.push(Issue::at(span, format!("{}: {e}", script.display())));
        }
    }

    // -- template definitions -----------------------------------------------
    let mut tdefs: HashSet<(&str, &str, &str)> = HashSet::new();
    // A build VM names no hypervisor, so it runs on the host's VM default.
    let build_hypervisor = ctx
        .hypervisor_defaults()
        .vm
        .unwrap_or(HypervisorKind::Vmlab);
    for t in &file.templates {
        if !tdefs.insert((&t.arch, &t.name, &t.version)) {
            issues.push(Issue::at(
                t.span,
                format!(
                    "duplicate template definition {}/{}@{}",
                    t.arch, t.name, t.version
                ),
            ));
        }
        if t.version.is_empty() {
            issues.push(Issue::at(t.span, "template version must not be empty"));
        }
        if let Some(p) = &t.profile
            && !ctx.profile_exists(p)
        {
            issues.push(Issue::at(t.span, format!("unknown profile \"{p}\"")));
        }
        // A template's `nested` reaches its build VM, and so does its
        // `cpu_model`: the same conflict as on a vm block (§5.2). One the
        // build inherits from a layered source is refused by the build's
        // hardware pre-flight, which resolves the rendered lab.
        if t.nested
            && let Some(model) = &t.cpu_model
        {
            issues.push(Issue::at(
                t.span,
                format!(
                    "template \"{}\": nested = true but cpu_model = \"{model}\" — a named CPU \
                     model decides the guest's CPU features, so there is no host VMX/SVM for \
                     `nested` to pass through; drop `nested` or the `cpu_model` (PRD §5.2)",
                    t.name
                ),
            ));
        }
        let what = format!("template \"{}\"", t.name);
        check_key_store_declaration(
            &what,
            t.span,
            t.secure_boot_keys,
            t.secure_boot_vars.as_deref(),
            &file.root,
            &mut issues,
        );
        // What the block decides by itself; a secure boot the build inherits
        // is checked by its hardware pre-flight, which resolves the render.
        let declares_store = t.secure_boot_vars.is_some()
            || t.secure_boot_keys
                .is_some_and(|k| k != SecureBootKeys::Microsoft);
        if declares_store {
            check_template_key_store(&what, t.span, t.secure_boot, t.firmware, &mut issues);
        }
        for v in &t.variants {
            if v.secure_boot_keys
                .is_some_and(|k| k != SecureBootKeys::Microsoft)
            {
                check_template_key_store(
                    &format!("template \"{}\" variant \"{}\"", t.name, v.name),
                    v.span,
                    v.secure_boot,
                    v.firmware,
                    &mut issues,
                );
            }
        }
        // Likewise its `accel`: nested virtualisation needs KVM (§5.2).
        if t.nested && t.accel == Some(AccelMode::Tcg) {
            issues.push(Issue::at(
                t.span,
                format!(
                    "template \"{}\": nested = true but accel = \"tcg\" — nested \
                     virtualisation passes the host CPU's VMX/SVM through, which needs KVM; \
                     drop `nested` or the `accel` (PRD §5.2)",
                    t.name
                ),
            ));
        }
        let mut source_meta = None;
        match &t.source {
            TemplateSource::Template {
                from:
                    TemplateRef::Store {
                        arch,
                        name,
                        version,
                        variant,
                    },
                span,
            } => {
                if let Some(meta) = ctx.template_meta(arch, name, version.as_deref()) {
                    // A layered `from` is a build context, so `#base` passes.
                    match meta.select_variant(variant.as_ref(), Purpose::Build) {
                        Ok(chosen) => source_meta = Some(meta.effective(chosen)),
                        Err(why) => {
                            issues.push(Issue::at(*span, format!("layered build source: {why}")));
                        }
                    }
                } else {
                    let why = match ctx.template_refused(arch, name, version.as_deref()) {
                        Some(why) => format!("cannot be used: {why}"),
                        None => "not in the template store".into(),
                    };
                    issues.push(Issue::at(
                        *span,
                        format!(
                            "layered build source {arch}/{name}{} {why}",
                            version
                                .as_ref()
                                .map(|v| format!("@{v}"))
                                .unwrap_or_default()
                        ),
                    ));
                }
            }
            TemplateSource::Iso(a) | TemplateSource::Qcow2(a) | TemplateSource::Image(a) => {
                if let ArtefactSource::Path { path, span } = a
                    && !file.root.join(path).is_file()
                {
                    issues.push(Issue::at(
                        *span,
                        format!("source file {} does not exist", path.display()),
                    ));
                }
            }
            TemplateSource::Scratch { span } if t.disk.is_none() => {
                issues.push(Issue::at(
                    *span,
                    format!("scratch-built template \"{}\" requires `disk`", t.name),
                ));
            }
            _ => {}
        }
        if let Some(board) = t.board {
            for why in board_template_refusals(t, board, &file.root) {
                issues.push(Issue::at(t.span, why));
            }
        }
        for why in macos_template_issues(t) {
            issues.push(Issue::at(t.span, why));
        }
        if let Some(why) = template_m1n1_refusal(t) {
            issues.push(Issue::at(t.span, why));
        }
        if let Some(why) = template_sep_session_refusal(t, &file.root) {
            issues.push(Issue::at(t.span, why));
        }
        if t.boot_logo.is_some() && t.board.is_some() {
            issues.push(Issue::at(
                t.span,
                format!(
                    "template \"{}\": {}",
                    t.name,
                    crate::qemu::bootsplash::BOARD_REFUSAL
                ),
            ));
        } else if let Some(logo) = &t.boot_logo
            && let Some(why) = crate::qemu::bootsplash::problem(
                &format!("template \"{}\"", t.name),
                logo,
                &file.root.join(logo),
            )
        {
            issues.push(Issue::at(t.span, why));
        }
        for m in &t.media {
            check_media(&file.root, m, &mut issues);
        }
        for d in &t.extra_disks {
            check_disk_block(&file.root, d, &mut issues);
        }
        check_disk_names(
            &format!("template \"{}\"", t.name),
            &t.extra_disks,
            &mut issues,
        );
        // A build VM's `gpu {}` (§6.1) is a lab VM's, resolved on the host
        // that builds: the same check, including `passthrough`, which a
        // build may ask for on the same terms a lab VM may.
        if let Some(gpu) = &t.gpu {
            check_gpu(
                &format!("template \"{}\"", t.name),
                gpu,
                Some(&t.arch),
                build_hypervisor,
                ctx,
                &mut issues,
            );
        }
        for v in &t.variants {
            if let Some(gpu) = &v.gpu {
                check_gpu(
                    &format!("template \"{}\" variant \"{}\"", t.name, v.name),
                    gpu,
                    Some(&t.arch),
                    build_hypervisor,
                    ctx,
                    &mut issues,
                );
            }
        }
        // Build playbooks run on the synthetic "build" VM, and config-weave
        // is x86_64-only (§10.4).
        let base_profile = t.profile.as_deref().or_else(|| {
            source_meta
                .as_ref()
                .and_then(|meta| meta.profile.as_deref())
        });
        let base_family = profile_family(ctx, base_profile);
        if let Some(gpu) = &t.gpu {
            check_virtual_display_family(gpu, base_family, &mut issues);
        }
        for variant in &t.variants {
            if let Some(gpu) = variant.gpu.as_ref().or(t.gpu.as_ref()) {
                let family = variant
                    .profile
                    .as_deref()
                    .map_or(base_family, |p| profile_family(ctx, Some(p)));
                check_virtual_display_family(gpu, family, &mut issues);
            }
        }
        // What a template block says here is recorded in its metadata, and a
        // VM cloned from the template takes it from there, where only a
        // display device by name is accepted (`TEMPLATE_DISPLAYS`). Say so at
        // the block, not after the build.
        let displays = std::iter::once((t.span, String::new(), &t.display)).chain(
            t.variants
                .iter()
                .map(|v| (v.span, format!(" variant \"{}\"", v.name), &v.display)),
        );
        for (span, variant, display) in displays {
            let known = crate::qemu::resolve::TEMPLATE_DISPLAYS;
            if let Some(d) = display
                && !known.contains(&d.as_str())
            {
                issues.push(Issue::at(
                    span,
                    format!(
                        "template \"{}\"{variant}: display = \"{d}\" is not a display device a template can record; use one of {}",
                        t.name,
                        known.join(", ")
                    ),
                ));
            }
        }
        check_logins("template", &t.name, &t.logins, base_family, &mut issues);
        let variant_playbooks = t.variants.iter().flat_map(|v| {
            let family = match &v.profile {
                Some(p) => profile_family(ctx, Some(p)),
                None => base_family,
            };
            v.playbooks.iter().map(move |p| (p, family))
        });
        for (p, family) in t
            .playbooks
            .iter()
            .map(|p| (p, base_family))
            .chain(variant_playbooks)
        {
            check_playbook(p, &file.root, family, &mut issues);
            if t.arch != "x86_64" && p.guest_bin.is_none() {
                issues.push(Issue::at(
                    p.span,
                    format!(
                        "playbook {} on a {} template — config-weave ships binaries only for x86_64",
                        p.path.display(),
                        t.arch
                    ),
                ));
            }
        }
        check_template_variants(t, ctx, &file.root, &mut issues);
    }

    issues
}

/// Compare absolute guest paths lexically. As in cinit, `..` stops at the
/// container root. Image symlinks are unavailable during validation.
fn volume_target_components(target: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    parts
}

/// §5.1 for a template's `variant` blocks (§6.6): each name is a legal,
/// unreserved and unique variant name, and the declaration says which one a
/// bare reference selects — exactly one `default = true`, or a lone variant
/// that does not refuse it.
fn check_template_variants(
    t: &TemplateDef,
    ctx: &dyn ValidationContext,
    root: &Path,
    issues: &mut IssueList,
) {
    if t.variants.is_empty() {
        return;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for v in &t.variants {
        if let Err(why) = check_variant_name(&v.name) {
            issues.push(Issue::at(
                v.span,
                format!("template \"{}\" variant \"{}\": {why}", t.name, v.name),
            ));
        }
        if !seen.insert(&v.name) {
            issues.push(Issue::at(
                v.span,
                format!(
                    "template \"{}\" declares variant \"{}\" twice",
                    t.name, v.name
                ),
            ));
        }
        if let Some(p) = &v.profile
            && !ctx.profile_exists(p)
        {
            issues.push(Issue::at(
                v.span,
                format!("variant \"{}\": unknown profile \"{p}\"", v.name),
            ));
        }
        if t.nested
            && let Some(model) = &v.cpu_model
        {
            issues.push(Issue::at(
                v.span,
                format!(
                    "variant \"{}\": cpu_model = \"{model}\" on a template with nested = true \
                     — a named CPU model leaves no host VMX/SVM for `nested` to pass through \
                     (PRD §5.2)",
                    v.name
                ),
            ));
        }
        if t.nested && v.accel == Some(AccelMode::Tcg) {
            issues.push(Issue::at(
                v.span,
                format!(
                    "variant \"{}\": accel = \"tcg\" on a template with nested = true — nested \
                     virtualisation needs KVM (PRD §5.2)",
                    v.name
                ),
            ));
        }
        for m in &v.media {
            check_media(root, m, issues);
        }
    }
    let defaults: Vec<&TemplateVariantDef> = t
        .variants
        .iter()
        .filter(|v| v.default == Some(true))
        .collect();
    match (t.variants.as_slice(), defaults.as_slice()) {
        ([only], []) if only.default == Some(false) => issues.push(Issue::at(
            only.span,
            format!(
                "template \"{}\": its only variant \"{}\" sets default = false, so a reference \
                 with no `#` would select nothing — drop the `default = false` (PRD §6.6)",
                t.name, only.name
            ),
        )),
        ([_], _) | (_, [_]) => {}
        (_, []) => issues.push(Issue::at(
            t.span,
            format!(
                "template \"{}\" declares {} variants and none sets default = true — mark the \
                 one a reference with no `#` selects (PRD §6.6)",
                t.name,
                t.variants.len()
            ),
        )),
        (_, several) => issues.push(Issue::at(
            several[1].span,
            format!(
                "template \"{}\": variants {} all set default = true — exactly one may (PRD §6.6)",
                t.name,
                several
                    .iter()
                    .map(|v| format!("\"{}\"", v.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

fn check_vm_template(file: &LabFile, vm: &Vm, ctx: &dyn ValidationContext, issues: &mut IssueList) {
    match &vm.template {
        TemplateRef::Scratch => {
            // §6.5: scratch demands explicit arch, profile, and disk.
            for (missing, what) in [
                (vm.arch.is_none(), "`arch`"),
                (vm.profile.is_none(), "`profile`"),
                (vm.disk.is_none(), "`disk`"),
            ] {
                if missing {
                    issues.push(Issue::at(
                        vm.template_span,
                        format!("scratch vm \"{}\" requires {what} (PRD §6.5)", vm.name),
                    ));
                }
            }
            if let Some(arch) = &vm.arch
                && !KNOWN_ARCHES.contains(&arch.as_str())
            {
                issues.push(Issue::at(
                    vm.span,
                    format!("unknown arch `{arch}` (known: {})", KNOWN_ARCHES.join(", ")),
                ));
            }
        }
        TemplateRef::Store {
            arch,
            name,
            version,
            variant,
        } => {
            if let Some(vm_arch) = &vm.arch
                && vm_arch != arch
            {
                issues.push(Issue::at(
                    vm.span,
                    format!(
                        "vm \"{}\" sets arch = \"{vm_arch}\" but its template is {arch}/{name}",
                        vm.name
                    ),
                ));
            }
            let meta = ctx.template_meta(arch, name, version.as_deref());
            if let Some(meta) = &meta
                && let Err(why) = meta.select_variant(variant.as_ref(), Purpose::Lab)
            {
                issues.push(Issue::at(
                    vm.template_span,
                    format!("vm \"{}\": {why}", vm.name),
                ));
            }
            if meta.is_none() {
                let local_def = file
                    .templates
                    .iter()
                    .any(|t| &t.arch == arch && &t.name == name);
                let hint = if local_def {
                    " (defined in this file — run `vmlab template build` first)"
                } else {
                    ""
                };
                let why = match ctx.template_refused(arch, name, version.as_deref()) {
                    Some(why) => format!("cannot be used: {why}"),
                    None => format!("not in the template store{hint}"),
                };
                issues.push(Issue::at(
                    vm.template_span,
                    format!(
                        "template {arch}/{name}{} {why}",
                        version
                            .as_ref()
                            .map(|v| format!("@{v}"))
                            .unwrap_or_default()
                    ),
                ));
            }
            if vm.disk.is_some() {
                issues.push(Issue::at(
                    vm.span,
                    format!(
                        "vm \"{}\": `disk` sets the primary disk size for scratch VMs only — \
                         clones inherit the template's disk (PRD §6.5); use `disk \"name\" {{}}` \
                         blocks for additional disks",
                        vm.name
                    ),
                ));
            }
        }
        TemplateRef::Registry { reference, .. } => {
            if let Err(error) = crate::oci::reference::Reference::parse(reference) {
                issues.push(Issue::at(
                    vm.template_span,
                    format!("invalid registry template: {error}"),
                ));
            }
            if vm.arch.is_none() {
                issues.push(Issue::at(
                    vm.template_span,
                    format!(
                        "registry template `{reference}` requires an explicit `arch` (PRD §6.4)"
                    ),
                ));
            }
        }
    }
}

fn check_vm_hardware(
    _file: &LabFile,
    vm: &Vm,
    ctx: &dyn ValidationContext,
    issues: &mut IssueList,
) {
    if let Some(p) = &vm.profile
        && !ctx.profile_exists(p)
    {
        issues.push(Issue::at(vm.span, format!("unknown profile \"{p}\"")));
    }
    check_secure_boot(vm, ctx, issues);
    check_key_store(vm, ctx, issues);
    check_nested_cpu_model(vm, ctx, issues);
    check_nested_tcg(vm, ctx, issues);
    let layer = TemplateLayer::of(vm, ctx);
    let profile = effective_profile_name(vm, layer.meta())
        .as_deref()
        .and_then(|name| ctx.profile(name))
        .unwrap_or_else(default_profile);
    if crate::qemu::resolve::resolve_apple_smc(vm, layer.meta(), &profile)
        .is_some_and(|(enabled, _)| enabled)
        && let Err(why) = ctx.check_apple_smc_osk()
    {
        issues.push(Issue::at(vm.span, why));
    }
}

/// `nested = true` passes the host CPU's VMX/SVM through, which only KVM
/// has, so `accel = "tcg"` cannot stand beside it (§5.2). The `accel` may be
/// inherited; unlike a CPU model, a template validation cannot see could
/// replace an inherited `tcg` with `kvm`, so below the vm block it is
/// reported only when the template layer is known. The resolver catches the
/// rest at start.
fn check_nested_tcg(vm: &Vm, ctx: &dyn ValidationContext, issues: &mut IssueList) {
    if !vm.nested {
        return;
    }
    let layer = TemplateLayer::of(vm, ctx);
    let profile_name = effective_profile_name(vm, layer.meta());
    let profile = profile_name
        .as_deref()
        .and_then(|name| ctx.profile(name))
        .unwrap_or_else(default_profile);
    let Some((AccelMode::Tcg, from)) = resolve_accel(vm, layer.meta(), &profile) else {
        return;
    };
    if from != Layer::Vm && !layer.is_known() {
        return;
    }
    issues.push(Issue::at(
        vm.span,
        nested_tcg_conflict(&vm.name, from, profile_name.as_deref()),
    ));
}

/// `nested = true` passes the host CPU's VMX/SVM through; a named
/// `cpu_model` replaces the host CPU, so the two cannot both hold (§5.2).
/// `nested` is vm-block only, but the model may be inherited, so this
/// resolves the chain and names the layer that supplied it.
fn check_nested_cpu_model(vm: &Vm, ctx: &dyn ValidationContext, issues: &mut IssueList) {
    if !vm.nested {
        return;
    }
    let layer = TemplateLayer::of(vm, ctx);
    let profile_name = effective_profile_name(vm, layer.meta());
    let profile = match &profile_name {
        Some(name) => match ctx.profile(name) {
            Some(p) => p,
            // Unknown profile: reported on its own. The vm block's own
            // model is still certain.
            None => default_profile(),
        },
        None => default_profile(),
    };
    let Some((model, from)) = resolve_cpu_model(vm, layer.meta(), &profile) else {
        return;
    };
    // Certain even with the template layer unknown: a template validation
    // cannot see could swap the model for another, never remove it.
    issues.push(Issue::at(
        vm.span,
        nested_cpu_model_conflict(&vm.name, &model, from, profile_name.as_deref()),
    ));
}

/// Secure boot exists only under UEFI: with SeaBIOS the cmdline builder has
/// no pflash to load a secboot OVMF into, so `secure_boot = true` would be
/// read nowhere and the VM would boot without it, silently. Either value may
/// have been inherited, so this resolves the §5.2 chain and names the layer
/// each side came from.
fn check_secure_boot(vm: &Vm, ctx: &dyn ValidationContext, issues: &mut IssueList) {
    let layer = TemplateLayer::of(vm, ctx);
    // The arch only decides which firmware applies when no layer names one;
    // a VM without one is already an error.
    let Some(arch) = vm_arch(vm) else { return };
    let profile_name = effective_profile_name(vm, layer.meta());
    let profile = match &profile_name {
        // An unknown profile name is reported on its own; without the
        // profile there is no floor to resolve against.
        Some(name) => match ctx.profile(name) {
            Some(p) => p,
            None => return,
        },
        None => default_profile(),
    };

    let choice = resolve_firmware(vm, layer.meta(), &profile, &arch);
    if vm.firmware_width.is_some() != vm.firmware_height.is_some() {
        issues.push(Issue::at(
            vm.span,
            format!(
                "vm \"{}\": firmware_width and firmware_height must be set together",
                vm.name
            ),
        ));
    }
    if vm.firmware_width.is_some_and(|width| width > 8192)
        || vm.firmware_height.is_some_and(|height| height > 8192)
    {
        issues.push(Issue::at(
            vm.span,
            format!(
                "vm \"{}\": firmware dimensions must not exceed 8192",
                vm.name
            ),
        ));
    }
    if (vm.firmware_network_stack
        || vm.firmware_debug
        || vm.firmware_width.is_some()
        || vm.firmware_height.is_some())
        && (crate::qemu::qemu_arch(&arch) != "x86_64"
            || (choice.firmware != Some(crate::profiles::FirmwareKind::Ovmf)
                && (layer.is_known() || choice.firmware_layer == Layer::Vm)))
    {
        issues.push(Issue::at(
            vm.span,
            format!(
                "vm \"{}\": firmware network, debug and resolution options need x86_64 OVMF",
                vm.name
            ),
        ));
    }
    if !choice.secure_boot_unsupported() {
        return;
    }
    // With the template layer unknown, only a conflict the vm block decided
    // by itself is certain — nothing below it can override the vm block.
    let certain = layer.is_known()
        || (choice.firmware_layer == Layer::Vm && choice.secure_boot_layer == Layer::Vm);
    if !certain {
        return;
    }
    issues.push(Issue::at(
        vm.span,
        choice.conflict_message(&vm.name, profile_name.as_deref()),
    ));
}

/// A UEFI key store (`secure_boot_keys` other than Microsoft's, or
/// `secure_boot_vars`) only means anything under secure boot (§5.2). Either
/// side may have been inherited, so this resolves the chain and names the
/// layer each came from; a store inherited from below the layer that turned
/// secure boot off is no conflict ([`key_store_conflict`]).
fn check_key_store(vm: &Vm, ctx: &dyn ValidationContext, issues: &mut IssueList) {
    let layer = TemplateLayer::of(vm, ctx);
    let Some(arch) = vm_arch(vm) else { return };
    let profile_name = effective_profile_name(vm, layer.meta());
    let profile = match &profile_name {
        Some(name) => match ctx.profile(name) {
            Some(p) => p,
            None => return,
        },
        None => default_profile(),
    };
    let choice = resolve_firmware(vm, layer.meta(), &profile, &arch);
    let (store, store_layer) = resolve_key_store(vm, layer.meta(), &profile);
    // With the template layer unknown, the template could turn secure boot
    // on, or supply the store: only the vm block deciding both is certain.
    let certain =
        layer.is_known() || (store_layer == Layer::Vm && choice.secure_boot_layer == Layer::Vm);
    if !certain {
        return;
    }
    if let Some(why) = key_store_conflict(
        &vm.name,
        &store,
        store_layer,
        &choice,
        profile_name.as_deref(),
    ) {
        issues.push(Issue::at(vm.span, why));
    }
}

/// The checks a key-store declaration needs on its own block, wherever it
/// is declared: `secure_boot_vars` replaces the store `secure_boot_keys`
/// picks, so the two cannot both be set, and the file has to be there.
fn check_key_store_declaration(
    what: &str,
    span: Span,
    keys: Option<SecureBootKeys>,
    vars: Option<&Path>,
    root: &Path,
    issues: &mut IssueList,
) {
    let Some(vars) = vars else { return };
    if let Some(keys) = keys {
        issues.push(Issue::at(
            span,
            format!(
                "{what}: secure_boot_keys = \"{}\" and secure_boot_vars are both set — \
                 secure_boot_vars is a pre-enrolled key store of its own, and setup mode a \
                 blank one; set one or the other (PRD §5.2)",
                keys.as_str()
            ),
        ));
    }
    if !root.join(vars).is_file() {
        issues.push(Issue::at(
            span,
            format!(
                "{what}: secure_boot_vars {} does not exist or is not a file",
                vars.display()
            ),
        ));
    }
}

/// A template or variant block declaring a key store beside its own
/// `secure_boot = false` or `firmware = "seabios"`: the store would be read
/// nowhere (§5.2).
fn check_template_key_store(
    what: &str,
    span: Span,
    secure_boot: Option<bool>,
    firmware: Option<Firmware>,
    issues: &mut IssueList,
) {
    let why = if secure_boot == Some(false) {
        "secure_boot = false"
    } else if firmware == Some(Firmware::Seabios) {
        "firmware = \"seabios\""
    } else {
        return;
    };
    issues.push(Issue::at(
        span,
        format!(
            "{what}: a UEFI key store (secure_boot_keys / secure_boot_vars) but {why} on the same \
             block — a key store only means anything under secure boot (PRD §5.2)"
        ),
    ));
}

/// What validation knows about a VM's template layer — §5.2's middle layer,
/// which it can only sometimes see.
enum TemplateLayer {
    /// A `scratch` VM has no template layer at all (§6.5).
    Absent,
    /// Boxed: the metadata dwarfs the other two variants.
    Known(Box<TemplateMeta>),
    /// The layer exists but its contents do not: a registry template is not
    /// pulled at validate time, and a store template that is missing is
    /// reported by `check_vm_template`. Either could have supplied any
    /// hardware value, so nothing below the vm block can be trusted.
    Unknown,
}

impl TemplateLayer {
    fn of(vm: &Vm, ctx: &dyn ValidationContext) -> Self {
        match &vm.template {
            TemplateRef::Scratch => Self::Absent,
            // The effective metadata of the variant the reference selects
            // (§6.6). One it cannot select is reported by
            // `check_vm_template`, and leaves the layer unknown.
            TemplateRef::Store {
                arch,
                name,
                version,
                variant,
            } => match ctx.template_meta(arch, name, version.as_deref()) {
                Some(meta) => match meta.select_variant(variant.as_ref(), Purpose::Lab) {
                    Ok(chosen) => Self::Known(Box::new(meta.effective(chosen))),
                    Err(_) => Self::Unknown,
                },
                None => Self::Unknown,
            },
            TemplateRef::Registry { .. } => Self::Unknown,
        }
    }

    fn meta(&self) -> Option<&TemplateMeta> {
        match self {
            Self::Known(meta) => Some(meta.as_ref()),
            Self::Absent | Self::Unknown => None,
        }
    }

    fn is_known(&self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

/// Only enforce family rules for a known guest. A custom profile may
/// declare no family and a registry template may still be unavailable.
fn profile_family(ctx: &dyn ValidationContext, name: Option<&str>) -> Option<GuestOs> {
    ctx.profile(name?)?.guest_os()
}

/// §19.2's identity rules. Imported metadata has no resolved guest family,
/// but must still have usable account names, distinct labels and one default at most.
pub(crate) fn check_logins(
    kind: &str,
    machine: &str,
    logins: &[Login],
    family: Option<GuestOs>,
    issues: &mut IssueList,
) {
    let mut labels: HashSet<&str> = HashSet::new();
    let mut default: Option<&Login> = None;
    for login in logins {
        // Linux passes the account as an argument to su -l. Allow spaces
        // inside Windows account names and domain-qualified spellings.
        let user = login.user.trim();
        if user.is_empty() || user.starts_with('-') || login.user.chars().any(char::is_control) {
            issues.push(Issue::at(
                login.span,
                format!(
                    "{kind} \"{machine}\": login \"{}\" needs a nonblank `user` without control \
                     characters or a leading hyphen (PRD §19.2)",
                    login.label
                ),
            ));
        }
        // A Windows agent runs as LocalSystem and mints the logon with
        // `LogonUser`, so there is no credential-free route to the account —
        // every one of them is an S4U logon, which carries no network credentials.
        if family == Some(GuestOs::Windows) && login.password.is_none() {
            issues.push(Issue::at(
                login.span,
                format!(
                    "{kind} \"{machine}\": login \"{}\" has no `password` — a Windows guest has no \
                     credential-free logon (PRD §19.2)",
                    login.label
                ),
            ));
        }
        // Elevation is a Windows concept: it selects the linked token. On
        // Linux and macOS root is root, and a non-root user is not
        // elevatable without sudo — so the field could only be read nowhere.
        if matches!(family, Some(GuestOs::Linux | GuestOs::Macos)) && login.elevated.is_some() {
            issues.push(Issue::at(
                login.span,
                format!(
                    "{kind} \"{machine}\": login \"{}\" declares `elevated`, which is Windows-only \
                     (PRD §19.2)",
                    login.label
                ),
            ));
        }
        // The label is what `--user` and `as_login` select by (§19.2), so two
        // of them on one machine is an identity that cannot be addressed.
        if !labels.insert(&login.label) {
            issues.push(Issue::at(
                login.span,
                format!(
                    "{kind} \"{machine}\": duplicate login \"{}\" — the label is what `--user` \
                     and `as_login` select a login by (PRD §19.2)",
                    login.label
                ),
            ));
        }
        if login.default == Some(true) {
            if let Some(first) = default {
                issues.push(Issue::at(
                    login.span,
                    format!(
                        "{kind} \"{machine}\": logins \"{}\" and \"{}\" both set `default = true` \
                         — a machine has one default identity (PRD §19.2)",
                        first.label, login.label
                    ),
                ));
            } else {
                default = Some(login);
            }
        }
        // Autologon is Winlogon's (apps console H7), and it logs on the one
        // account the console session belongs to.
        if login.autologon {
            if matches!(family, Some(GuestOs::Linux | GuestOs::Macos)) {
                issues.push(Issue::at(
                    login.span,
                    format!(
                        "{kind} \"{machine}\": login \"{}\" declares `autologon`, which is \
                         Windows-only",
                        login.label
                    ),
                ));
            } else if kind == "template" {
                issues.push(Issue::at(
                    login.span,
                    format!(
                        "{kind} \"{machine}\": login \"{}\" declares `autologon`, which only a \
                         machine's default login can — a template login is never one (PRD §19.2)",
                        login.label
                    ),
                ));
            }
        }
    }
    // Only the default login may log on at the console: `app run` without
    // `--user` runs as the default login, and in the console session.
    if kind != "template" {
        let chosen = crate::config::model::default_login(logins).map(|l| l.label.as_str());
        for login in logins.iter().filter(|l| l.autologon) {
            if Some(login.label.as_str()) != chosen {
                issues.push(Issue::at(
                    login.span,
                    format!(
                        "{kind} \"{machine}\": login \"{}\" declares `autologon` but is not the \
                         machine's default login — set `default = true` on it",
                        login.label
                    ),
                ));
            }
        }
    }
}

/// Structural checks shared by every `playbook {}` block, wherever it is
/// declared: the play is named, the folder is a real playbook, the
/// variables can survive the trip to config-weave's `--var KEY=VALUE`, and
/// the guest paths are absolute for the machine's `family`.
fn check_playbook(p: &Playbook, root: &Path, family: Option<GuestOs>, issues: &mut IssueList) {
    if p.play.is_empty() {
        issues.push(Issue::at(
            p.span,
            format!("playbook {} has an empty play name", p.path.display()),
        ));
    }
    for (key, value) in [("guest_dir", &p.guest_dir), ("guest_bin", &p.guest_bin)] {
        if let Some(path) = value
            && let Some(why) = guest_path_problem(path, family)
        {
            issues.push(Issue::at(
                p.span,
                format!("playbook {}: `{key}` {why}", p.path.display()),
            ));
        }
    }
    // config-weave cross-builds Linux and Windows guests only, so a macOS
    // guest has nothing vmlab could push.
    if family == Some(GuestOs::Macos) && p.guest_bin.is_none() {
        issues.push(Issue::at(
            p.span,
            format!(
                "playbook {}: config-weave ships no macOS binary — install one in the guest and \
                 name it with `guest_bin`",
                p.path.display()
            ),
        ));
    }
    if family == Some(GuestOs::Windows)
        && let Some(bin) = &p.guest_bin
        && !bin.to_ascii_lowercase().ends_with(".exe")
    {
        issues.push(Issue::at(
            p.span,
            format!(
                "playbook {}: `guest_bin` \"{bin}\" must end in `.exe` on a Windows guest",
                p.path.display()
            ),
        ));
    }
    let dir = root.join(&p.path);
    if !dir.is_dir() {
        issues.push(Issue::at(
            p.span,
            format!("playbook {} is not a directory", p.path.display()),
        ));
    } else if !dir.join("playbook.wcl").is_file() {
        issues.push(Issue::at(
            p.span,
            format!("playbook {} has no playbook.wcl", p.path.display()),
        ));
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for var in &p.vars {
        // config-weave binds each override as a `let <name> = …`, so the name
        // has to be a WCL identifier or the run fails inside the guest.
        if !is_wcl_identifier(&var.name) {
            issues.push(Issue::at(
                var.span,
                format!(
                    "playbook variable \"{}\" is not a valid identifier (letters, digits and \
                     underscores, not starting with a digit)",
                    var.name
                ),
            ));
        }
        if !seen.insert(var.name.as_str()) {
            issues.push(Issue::at(
                var.span,
                format!(
                    "playbook {} play {} sets variable \"{}\" twice",
                    p.path.display(),
                    p.play,
                    var.name
                ),
            ));
        }
    }
}

/// Why `path` is not an absolute guest path for `family`, or `None` when it
/// is. A known family takes only its own form; an unknown one either, since
/// validation cannot reject a path based on a guess.
fn guest_path_problem(path: &str, family: Option<GuestOs>) -> Option<String> {
    use crate::config::model::{is_unix_absolute, is_windows_absolute};
    let ok = match family {
        Some(GuestOs::Linux | GuestOs::Macos) => is_unix_absolute(path),
        Some(GuestOs::Windows) => is_windows_absolute(path),
        None => is_unix_absolute(path) || is_windows_absolute(path),
    };
    (!ok).then(|| {
        let form = match family {
            Some(GuestOs::Linux | GuestOs::Macos) => "an absolute path (`/…`)",
            Some(GuestOs::Windows) => "an absolute drive-letter path (`C:\\…`)",
            None => "an absolute guest path (`/…` or `C:\\…`)",
        };
        format!("must be {form}, got \"{path}\"")
    })
}

/// Why `guest` is not somewhere `family` can mount a share, or `None` when it
/// is: an absolute path, or on Windows a drive letter (`S:`), which is mapped
/// with `net use` (§7.5). A relative path would be made and mounted under the
/// agent's working directory.
fn share_guest_problem(
    guest: &str,
    family: Option<GuestOs>,
    profile: Option<&str>,
) -> Option<String> {
    let drive = crate::smb::mount::is_drive_letter(guest);
    match family {
        Some(GuestOs::Windows) if drive => None,
        Some(os) if crate::smb::guest_os_hint(os, profile) == crate::smb::OsHint::WindowsXp => {
            Some(format!(
                "must be a drive letter (like S:) for XP-era SMB mappings, got \"{guest}\""
            ))
        }
        Some(GuestOs::Windows) => guest_path_problem(guest, family).map(|_| {
            format!(
                "must be a drive letter (`S:`) or an absolute drive-letter path (`C:\\…`), got \
                 \"{guest}\""
            )
        }),
        None if drive => None,
        None => guest_path_problem(guest, family).map(|_| {
            format!(
                "must be an absolute guest path (`/…` or `C:\\…`) or a drive letter (`S:`), got \
                 \"{guest}\""
            )
        }),
        Some(GuestOs::Linux | GuestOs::Macos) => guest_path_problem(guest, family),
    }
}

/// Mirrors config-weave's own `is_identifier` gate on `--var` keys.
fn is_wcl_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `name` resolves against the unified VM + container namespace.
fn machine_exists(lab: &Lab, name: &str) -> bool {
    lab.vms.iter().any(|v| v.name == name) || lab.containers.iter().any(|c| c.name == name)
}

/// Every entry of a machine's ordering keys (§7.2) names another declared
/// machine. `who` is the block as the issue names it (`vm "a"`).
fn check_machine_refs(
    lab: &Lab,
    who: &str,
    name: &str,
    span: Span,
    keys: [(&str, &[String]); 2],
    issues: &mut IssueList,
) {
    for (key, deps) in keys {
        for dep in deps {
            if dep == name {
                issues.push(Issue::at(span, format!("{who} names itself in {key}")));
            } else if !machine_exists(lab, dep) {
                issues.push(Issue::at(
                    span,
                    format!("{who} {key} names undefined vm/container \"{dep}\""),
                ));
            }
        }
    }
}

fn check_nics(
    lab: &Lab,
    nics: &[Nic],
    static_ips: &mut HashMap<Ipv4Addr, Span>,
    macs: &mut HashMap<MacAddr, Span>,
    segment_gateways: &mut HashMap<String, Span>,
    issues: &mut IssueList,
) {
    for nic in nics {
        let seg = match (&nic.segment, nic.nat) {
            (Some(_), true) => {
                issues.push(Issue::at(
                    nic.span,
                    "nic declares both `segment` and `nat = true` — `nat = true` is the shorthand \
                     for the built-in NAT segment; pick one (PRD §9.7)",
                ));
                continue;
            }
            (None, false) => {
                issues.push(Issue::at(
                    nic.span,
                    "nic needs `segment = \"...\"` or `nat = true` (a machine with no nic blocks \
                     is air-gapped — an empty nic is meaningless)",
                ));
                continue;
            }
            (Some(name), false) => {
                let Some(seg) = lab.segments.iter().find(|s| &s.name == name) else {
                    issues.push(Issue::at(
                        nic.span,
                        format!("nic references undeclared segment \"{name}\""),
                    ));
                    continue;
                };
                Some(seg)
            }
            (None, true) => None, // built-in NAT segment
        };

        if nic.gateway {
            match seg {
                None => issues.push(Issue::at(
                    nic.span,
                    "`gateway = true` requires a declared segment and cannot be used with the \
                     built-in NAT interface",
                )),
                Some(segment) => {
                    if nic.ip.is_none() {
                        issues.push(Issue::at(
                            nic.span,
                            format!(
                                "gateway NIC on segment \"{}\" needs a static `ip`",
                                segment.name
                            ),
                        ));
                    }
                    if let (Some(ip), Some(net)) = (nic.ip, segment.subnet)
                        && ip != gateway_ip(net)
                    {
                        issues.push(Issue::at(
                            nic.span,
                            format!(
                                "gateway NIC on segment \"{}\" must use the segment router address {}",
                                segment.name,
                                gateway_ip(net)
                            ),
                        ));
                    }
                    if segment.nat {
                        issues.push(Issue::at(
                            nic.span,
                            format!(
                                "segment \"{}\" has a machine gateway, so built-in `nat` must be disabled",
                                segment.name
                            ),
                        ));
                    }
                    if segment.global {
                        issues.push(Issue::at(
                            nic.span,
                            format!(
                                "machine gateways are not supported on global segment \"{}\"",
                                segment.name
                            ),
                        ));
                    }
                    if segment_gateways
                        .insert(segment.name.clone(), nic.span)
                        .is_some()
                    {
                        issues.push(Issue::at(
                            nic.span,
                            format!("segment \"{}\" has more than one gateway NIC", segment.name),
                        ));
                    }
                }
            }
        }

        if let Some(ip) = nic.ip {
            match seg {
                None => issues.push(Issue::at(
                    nic.span,
                    "static `ip` is not supported on the built-in NAT segment — declare a \
                     segment with a subnet instead",
                )),
                Some(seg) => match seg.subnet {
                    None => issues.push(Issue::at(
                        nic.span,
                        format!(
                            "static ip {ip} on segment \"{}\" which has no declared subnet — \
                             deterministic addresses need `subnet = ...`",
                            seg.name
                        ),
                    )),
                    Some(net) => {
                        if !net.contains(&ip) {
                            issues.push(Issue::at(
                                nic.span,
                                format!(
                                    "static ip {ip} is outside segment \"{}\" subnet {net}",
                                    seg.name
                                ),
                            ));
                        } else if ip == net.network()
                            || ip == net.broadcast()
                            || (ip == gateway_ip(net) && !nic.gateway)
                        {
                            issues.push(Issue::at(
                                nic.span,
                                format!(
                                    "static ip {ip} collides with a reserved address on {net} \
                                     (network/broadcast/gateway {})",
                                    gateway_ip(net)
                                ),
                            ));
                        }
                    }
                },
            }
            if let Some(_prev) = static_ips.insert(ip, nic.span) {
                issues.push(Issue::at(nic.span, format!("duplicate static ip {ip}")));
            }
        }
        if let Some(mac) = nic.mac {
            if mac.0 == [0; 6] || mac.0[0] & 1 != 0 {
                issues.push(Issue::at(
                    nic.span,
                    format!("`mac` must be a nonzero unicast MAC address, got {mac}"),
                ));
            } else if macs.insert(mac, nic.span).is_some() {
                issues.push(Issue::at(nic.span, format!("duplicate MAC {mac}")));
            }
        }
    }
}

/// The daemon claims the first usable address of every segment as its
/// gateway (DHCP/DNS/NAT/share endpoint).
/// Saturate at the final IPv4 address so NIC validation can report issues
/// even when a segment declares an invalid prefix.
pub fn gateway_ip(net: ipnet::Ipv4Net) -> Ipv4Addr {
    let base = u32::from(net.network());
    Ipv4Addr::from(base.saturating_add(1))
}

/// One ordering key's graph (§7.2) is acyclic. `key` names it in the issue;
/// `edges` reads it off a machine. A machine naming itself is reported by
/// [`check_machine_refs`] and skipped here, so it is not said twice.
fn check_dependency_cycles(
    lab: &Lab,
    key: &str,
    edges: impl for<'m> Fn(&MachineCfg<'m>) -> &'m [String],
    issues: &mut IssueList,
) {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Visiting,
        Done,
    }
    // Dependency waves span VMs and containers, so cycles are detected over
    // the unified graph.
    fn visit<'a>(
        name: &'a str,
        deps: &HashMap<&'a str, &'a [String]>,
        state: &mut HashMap<&'a str, State>,
        stack: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        match state.get(name) {
            Some(State::Done) => return None,
            Some(State::Visiting) => {
                let start = stack.iter().position(|n| *n == name).unwrap_or(0);
                let mut cycle: Vec<String> = stack[start..].iter().map(|s| s.to_string()).collect();
                cycle.push(name.to_string());
                return Some(cycle);
            }
            None => {}
        }
        state.insert(name, State::Visiting);
        stack.push(name);
        if let Some(names) = deps.get(name) {
            for dep in names.iter().filter(|d| d.as_str() != name) {
                if let Some(cycle) = visit(dep, deps, state, stack) {
                    return Some(cycle);
                }
            }
        }
        stack.pop();
        state.insert(name, State::Done);
        None
    }

    let mut deps: HashMap<&str, &[String]> = HashMap::new();
    let mut roots: Vec<(&str, Span)> = Vec::new();
    for vm in &lab.vms {
        deps.insert(&vm.name, edges(&MachineCfg::Vm(vm)));
        roots.push((&vm.name, vm.span));
    }
    for c in &lab.containers {
        deps.insert(&c.name, edges(&MachineCfg::Container(c)));
        roots.push((&c.name, c.span));
    }

    let mut state = HashMap::new();
    for (name, span) in roots {
        let mut stack = Vec::new();
        if let Some(cycle) = visit(name, &deps, &mut state, &mut stack) {
            issues.push(Issue::at(
                span,
                format!("dependency cycle in {key}: {}", cycle.join(" -> ")),
            ));
            return; // one cycle report is enough to act on
        }
    }
}

/// The version-one driver supports Windows guests.
fn check_virtual_display_family(gpu: &Gpu, family: Option<GuestOs>, issues: &mut IssueList) {
    if gpu.virtual_display && matches!(family, Some(GuestOs::Linux | GuestOs::Macos)) {
        issues.push(Issue::at(gpu.span, "virtual_display requires a Windows guest driver in version 1; this guest profile is not Windows"));
    }
}

/// The window device of the apps console, as the vm block declares it: its
/// memory only with it, a size vmlab-hv takes, and a Windows guest, whose
/// helper is the only writer there is. What the resolved hardware decides
/// (the hypervisor, q35, Secure Boot) is in [`super::hypervisor`]'s lists.
fn check_window_device(
    vm: &Vm,
    profile: Option<&str>,
    family: Option<GuestOs>,
    issues: &mut IssueList,
) {
    use vmlab_hv_proto::machine::WindowDisplay;
    let name = &vm.name;
    // Unsaid, a profile that has the device by default (AC11) may size it.
    let declared = vm
        .window_device
        .unwrap_or_else(|| crate::qemu::resolve::window_device_by_default(profile));
    if let Some(size) = vm.window_device_memory {
        if !declared {
            issues.push(Issue::at(
                vm.span,
                format!("vm \"{name}\": window_device_memory requires window_device = true"),
            ));
        }
        if !WindowDisplay::valid_memory_bytes(size, WindowDisplay::MAX_SLOTS) {
            issues.push(Issue::at(
                vm.span,
                format!(
                    "vm \"{name}\": window_device_memory must be a power of two that holds the \
                     slot table and two 3840x2160 XRGB buffers; use at least 64MiB"
                ),
            ));
        }
    }
    if vm.window_device == Some(true) && matches!(family, Some(GuestOs::Linux | GuestOs::Macos)) {
        issues.push(Issue::at(
            vm.span,
            format!(
                "vm \"{name}\": window_device = true is for Windows guests (a Linux guest keeps \
                 waypipe and X11); this guest profile is not Windows"
            ),
        ));
    }
}

/// A `gpu {}` (PRD §5.2) — a VM's, or the build VM's a template or variant
/// declares (§6.1): `host_gpu`, when written, names something, and this host
/// can give the block its host GPU. `who` is the block it sits in, as the
/// issue names it (`vm "a"`, `template "t" variant "v"`).
fn check_gpu(
    who: &str,
    gpu: &Gpu,
    arch: Option<&str>,
    hypervisor: HypervisorKind,
    ctx: &dyn ValidationContext,
    issues: &mut IssueList,
) {
    if let Some(size) = gpu.vram {
        let error = if gpu.mode == super::model::GpuMode::Passthrough {
            Some("`vram` is meaningless for GPU passthrough".to_string())
        } else if gpu.mode == GpuMode::Agx {
            Some(
                "`vram` is meaningless for gpu mode = \"agx\": the M1's GPU renders into the \
                 machine's own memory"
                    .to_string(),
            )
        } else {
            vmlab_hv_proto::machine::validate_gpu_vram_bytes(size).err()
        };
        if let Some(error) = error {
            issues.push(Issue::at(gpu.span, format!("{who}: {error}")));
        }
    }
    if gpu.virtual_display && gpu.mode != GpuMode::Passthrough {
        issues.push(Issue::at(gpu.span, format!("{who}: virtual_display requires gpu mode = \"passthrough\"; virgl, vulkan and agx are not supported")));
    }
    if let Some(size) = gpu.virtual_display_memory {
        if !gpu.virtual_display {
            issues.push(Issue::at(
                gpu.span,
                format!("{who}: virtual_display_memory requires virtual_display = true"),
            ));
        }
        if !vmlab_hv_proto::machine::VirtualDisplay::valid_memory_bytes(size) {
            issues.push(Issue::at(gpu.span, format!("{who}: virtual_display_memory must be a power of two large enough for three 3840x2160 XRGB frames and the cursor; use at least 128MiB")));
        }
    }
    if gpu.host_gpu.as_deref().is_some_and(|n| n.trim().is_empty()) {
        issues.push(Issue::at(
            gpu.span,
            format!("{who}: `host_gpu` must name a host GPU, got an empty string"),
        ));
        return;
    }
    if let Err(why) = ctx.check_host_gpu(gpu, arch, hypervisor) {
        issues.push(Issue::at(gpu.span, format!("{who}: {why}")));
    }
}

fn check_media(root: &Path, m: &Media, issues: &mut IssueList) {
    if let Some(label) = &m.label
        && let Err(err) = crate::media::validated_label(m.kind, label)
    {
        issues.push(Issue::at(m.span, err.to_string()));
    }
    if !root.join(&m.from).is_dir() {
        issues.push(Issue::at(
            m.span,
            format!("media source folder {} does not exist", m.from.display()),
        ));
    }
}

/// A `disk` block's image is `disk-<name>.qcow2` in the machine's directory,
/// so two blocks with one name would be two drives on one image file. QEMU's
/// image lock refuses the second; vmlab-hv takes no lock, and writes through
/// both corrupt the image. `who` is the block they sit in (`vm "a"`).
fn check_disk_names(who: &str, disks: &[DiskBlock], issues: &mut IssueList) {
    for (i, d) in disks.iter().enumerate() {
        if disks[..i].iter().any(|e| e.name == d.name) {
            issues.push(Issue::at(
                d.span,
                format!(
                    "{who}: disk \"{}\" is declared twice; each `disk` block needs its own name, \
                     because the name is its image file",
                    d.name
                ),
            ));
        }
    }
}

fn check_disk_block(root: &Path, d: &DiskBlock, issues: &mut IssueList) {
    match (&d.size, &d.from) {
        (None, None) => issues.push(Issue::at(
            d.span,
            format!("disk \"{}\" needs `size` and/or `from`", d.name),
        )),
        _ => {
            if let Some(from) = &d.from
                && !root.join(from).is_dir()
            {
                issues.push(Issue::at(
                    d.span,
                    format!(
                        "disk \"{}\" source folder {} does not exist",
                        d.name,
                        from.display()
                    ),
                ));
            }
        }
    }
}

/// RFC-1035-ish label check for names that become DNS labels
/// (`<vm>.<lab>.<suffix>`, §9.5).
/// A lab has at most one default dev machine (§19.1).
///
/// This is the only `@dev` rule that spans machines; each machine's own
/// arguments are [`check_dev_arguments`]'s. The decorator's own errors — an
/// undeclared `@dve`, a wrong-typed or unknown argument, `@dev` on a `nic {}`,
/// a repeated `@dev @dev` — come from WCL, which validates an instance
/// decorator against its declaration. What WCL cannot see is this one, because
/// it spans two machine blocks: the same class as the duplicate-static-IP rule
/// above. The message names both machines, since the point is that the reader
/// has to choose between them.
/// Every machine that runs on vmlab-hv, against what it cannot run yet (PRD
/// §22) — a field it names or a default the host config gave it. The list is
/// [`vmlab_refusals`]'s, so the daemon refuses the same machines for the same
/// words.
fn check_hypervisors(lab: &Lab, ctx: &dyn ValidationContext, issues: &mut IssueList) {
    let mut host = None;
    for m in lab.machines() {
        if let MachineCfg::Vm(vm) = m
            && vm.microphone
            && !vm.audio
        {
            issues.push(Issue::at(
                vm.span,
                format!(
                    "vm \"{}\": microphone = true is the sound card's capture stream, and \
                     the VM has no sound card — set audio = true as well",
                    vm.name
                ),
            ));
        }
        let host = host.get_or_insert_with(|| ctx.host_facts());
        let hardware = match m {
            MachineCfg::Vm(vm) => match vm_hardware(vm, ctx).transpose() {
                Ok(hw) => hw,
                Err(err) => {
                    // Some conflicts are also checked before all layers are known.
                    let issue = Issue::at(vm.span, err.to_string());
                    if !issues
                        .iter()
                        .any(|i| i.span == issue.span && i.message == issue.message)
                    {
                        issues.push(issue);
                    }
                    None
                }
            },
            MachineCfg::Container(_) => None,
        };
        let selection = ctx.hypervisor_defaults().select(
            m,
            host,
            hardware.as_ref(),
            ctx.existing_hypervisor(m.name()),
        );
        // QEMU runs no machine: a setting that names it is an error, and on
        // vmlab-hv what it refuses is one too.
        let removed = qemu_refusals(m, &selection);
        if !removed.is_empty() {
            for why in removed {
                issues.push(Issue::at(m.span(), why));
            }
            continue;
        }
        for why in vmlab_refusals(m, host, hardware.as_ref()) {
            issues.push(Issue::at(m.span(), why));
        }
    }
}

/// What a board template (phase raspi RV1, RV2) declares that a board build
/// cannot do: a board is aarch64, boots its SD card and has no CD drive, so
/// its build starts from a published image (or a prepared card, or another
/// board template) and attaches no media or second disk.
/// The boot file of an Apple M1 machine (phase asahi B3, card Z15): a
/// `board = "j274"` VM names its m1n1 Mach-O in `m1n1`, which must be a
/// file, unless it clones a template, whose stored m1n1 it boots then
/// (card #1676); no other VM names one.
fn m1n1_issues(vm: &Vm, root: &Path) -> Vec<String> {
    let name = &vm.name;
    let apple = vm.board.is_some_and(|b| b.is_apple());
    let mut why = Vec::new();
    match &vm.m1n1 {
        // A clone of a j274 template boots the m1n1 the template stored
        // (card #1676); the start says so when the store holds none.
        None if apple && vm.template == crate::config::model::TemplateRef::Scratch => {
            why.push(format!(
                "vm \"{name}\": a board = \"j274\" machine boots an m1n1 Mach-O with its \
                 payloads appended, as Asahi installs it (phase asahi B3) — set `m1n1 = \
                 \"<path>\"`, or clone a j274 template, which carries one"
            ))
        }
        None => {}
        Some(path) if !apple => why.push(format!(
            "vm \"{name}\": `m1n1 = \"{}\"` is the boot file of a board = \"j274\" machine \
             only — remove it, or set board = \"j274\"",
            path.display()
        )),
        Some(path) if !root.join(path).is_file() => why.push(format!(
            "vm \"{name}\": the m1n1 Mach-O {} does not exist",
            path.display()
        )),
        Some(_) => {}
    }
    why
}

fn board_template_refusals(
    t: &TemplateDef,
    board: crate::config::model::Board,
    root: &Path,
) -> Vec<String> {
    let name = &t.name;
    let b = board.as_str();
    let apple = board.is_apple();
    let macos = crate::config::model::is_macos_m1(Some(board), t.profile.as_deref());
    let mut why = Vec::new();
    if t.arch != "aarch64" {
        why.push(format!(
            "template \"{name}\": board = \"{b}\" is aarch64, and this template is {} — set \
             arch = \"aarch64\"",
            t.arch
        ));
    }
    // The M1 machine boots its one disk, the ANS2's namespace, through
    // m1n1 (card #1676); a Raspberry Pi its SD card. Neither has a CD drive.
    let (disk, start) = if apple {
        (
            "boots its one disk, the ANS2's namespace, through m1n1",
            "a raw GPT disk in blocks of 4096 bytes (`source \"image\" { url = … }`), a \
             prepared disk (`qcow2`) or another j274 template",
        )
    } else {
        (
            "boots its SD card",
            "a published image (`source \"image\" { url = … }`), a prepared card (`qcow2`) \
             or another board template",
        )
    };
    // macOS starts from the restore image, which `macos_template_issues`
    // checks with its own words.
    if !macos
        && matches!(
            t.source,
            TemplateSource::Iso(_) | TemplateSource::Scratch { .. }
        )
    {
        why.push(format!(
            "template \"{name}\": a board = \"{b}\" build {disk} and has no CD drive — start \
             it from {start}"
        ));
    }
    if !t.media.is_empty() || !t.extra_disks.is_empty() {
        let one = if apple {
            "its one disk"
        } else {
            "one disk, its SD card,"
        };
        why.push(format!(
            "template \"{name}\": a board = \"{b}\" build has {one} and no drive for media \
             — remove the `media` and `disk` blocks"
        ));
    }
    // macOS boots its boot set and no m1n1 (phase macos-m1, A1).
    if apple && !macos {
        let layered = matches!(t.source, TemplateSource::Template { .. });
        match &t.m1n1 {
            // A layered build boots the m1n1 its source template stored.
            None if !layered => why.push(format!(
                "template \"{name}\": a board = \"{b}\" build boots an m1n1 Mach-O with its \
                 payloads appended (phase asahi B3) — set `m1n1 = \"<path>\"`"
            )),
            Some(path) if !root.join(path).is_file() => why.push(format!(
                "template \"{name}\": the m1n1 Mach-O {} does not exist",
                path.display()
            )),
            _ => {}
        }
    }
    why
}

/// What a VM on the `macos-m1` profile declares that macOS on the Apple M1
/// machine cannot have (phase macos-m1, A1 and A7 of
/// `hv/docs/plans/phase-macos-m1/DESIGN.md`): the profile without the
/// board; and on that machine an m1n1 Mach-O, a `display`, a blank disk or a
/// registry template. A `gpu { mode = "agx" }` is allowed (card #3019), and
/// every other mode is refused as on any `j274`. The machine boots the macOS boot set its template
/// carries, and a template made from the user's restore image never
/// reaches a registry (A3).
fn macos_vm_issues(vm: &Vm, meta: Option<&TemplateMeta>) -> Vec<String> {
    use crate::config::model::{MACOS_M1_PROFILE, is_macos_m1};
    let name = &vm.name;
    let profile = effective_profile_name(vm, meta);
    let board = vm.board.or(meta.and_then(|m| m.board));
    let mut why = Vec::new();
    if let Some(root) = &vm.root_ramdisk {
        if !is_macos_m1(board, profile.as_deref()) {
            why.push(format!(
                "vm \"{name}\": root_ramdisk requires the macos-m1 profile on board j274"
            ));
        }
        for (field, path) in [("image", &root.image), ("trust_cache", &root.trust_cache)] {
            use std::path::Component;
            if path.file_name().is_none()
                || path.is_absolute()
                || path.components().any(|part| part == Component::ParentDir)
            {
                why.push(format!(
                    "vm \"{name}\": root_ramdisk {field} must name a file relative to the boot set directory without `..`"
                ));
            }
        }
    }
    if profile.as_deref() != Some(MACOS_M1_PROFILE) {
        return why;
    }
    if !is_macos_m1(board, profile.as_deref()) {
        why.push(format!(
            "vm \"{name}\": the profile \"{MACOS_M1_PROFILE}\" is macOS on the Apple M1 machine \
             — set board = \"j274\" (phase macos-m1, A1)"
        ));
        return why;
    }
    if let Some(path) = &vm.m1n1 {
        why.push(format!(
            "vm \"{name}\": a macOS machine boots the macOS boot set of its template, not an \
             m1n1 Mach-O — remove `m1n1 = \"{}\"` (phase macos-m1, A1, A7)",
            path.display()
        ));
    }
    if let Some(display) = &vm.display {
        why.push(macos_display_refusal(&format!("vm \"{name}\""), display));
    }
    match &vm.template {
        TemplateRef::Scratch => why.push(format!(
            "vm \"{name}\": a macOS machine boots the boot set its template carries — clone a \
             template built from the restore image on the `{MACOS_M1_PROFILE}` profile (phase \
             macos-m1, A2)"
        )),
        TemplateRef::Registry { reference, .. } => why.push(format!(
            "vm \"{name}\": a macOS template is made from the user's restore image and never \
             reaches a registry, so `{reference}` cannot be one — build it locally (phase \
             macos-m1, A3, A7)"
        )),
        TemplateRef::Store { .. } => {}
    }
    why
}

/// A `display` on a macOS machine of the Apple M1 (phase macos-m1, MS6,
/// card YC9): the board has one display and no display device to choose. A
/// VM's `gpu { mode = "agx" }` is what puts the picture of Apple's display
/// driver on it (card #3019); without one it shows the kernel's console. So
/// a declared display is refused, not ignored.
fn macos_display_refusal(who: &str, display: &str) -> String {
    format!(
        "{who}: display = \"{display}\" — a macOS machine on the Apple M1 has one display, the \
         board's own, and no display device to choose: remove `display`. It shows the kernel's \
         console on the boot framebuffer, and the desktop with `gpu {{ mode = \"agx\" }}` on the \
         VM (phase macos-m1, MS6)"
    )
}

/// Why a template on the `macos-m1` profile cannot be built, for the build,
/// which reads its file without [`validate`]: the rules of its board and
/// those of macOS. Empty for every other template.
pub(crate) fn macos_template_refusals(t: &TemplateDef, root: &Path) -> Vec<String> {
    if t.profile.as_deref() != Some(crate::config::model::MACOS_M1_PROFILE) {
        return Vec::new();
    }
    let board = t.board.map(|b| board_template_refusals(t, b, root));
    let mut why = board.unwrap_or_default();
    why.extend(macos_template_issues(t));
    why.extend(template_sep_session_refusal(t, root));
    why
}

/// Check the `sep_session` of `who`, a VM or a template (card #3694): it is a
/// setting of macOS on the Apple M1 machine alone, of a release that asks for
/// it, and its file is a good one. `version` is that of the template, when it
/// is known. The error names the line and the rule, and no word of the file.
fn sep_session_check(
    who: &str,
    path: &Path,
    root: &Path,
    macos: bool,
    version: Option<&str>,
) -> Result<(), String> {
    use crate::template::macos::Version;
    let named = format!("{who}: sep_session = \"{}\"", path.display());
    if !macos {
        return Err(format!(
            "{named} is a setting of macOS on the Apple M1 machine only — remove it, or set \
             board = \"j274\" and the profile `macos-m1`"
        ));
    }
    if let Some(release) = version.and_then(Version::built)
        && !release.has_key_bags()
    {
        return Err(format!(
            "{named} — macOS {} does not ask for this data: remove the setting",
            release.name()
        ));
    }
    match vmlab_hv_proto::sep_session::SepSession::read(&root.join(path)) {
        Ok(_) => Ok(()),
        Err(error) => Err(format!("{named}: {error}")),
    }
}

/// What is wrong with the `sep_session` of a template.
fn template_sep_session_refusal(t: &TemplateDef, root: &Path) -> Option<String> {
    let macos = crate::config::model::is_macos_m1(t.board, t.profile.as_deref());
    let who = format!("template \"{}\"", t.name);
    sep_session_check(&who, t.sep_session.as_ref()?, root, macos, Some(&t.version)).err()
}

/// The names that macOS has for itself: its accounts without the leading
/// `_` that no user of a template can have, the guest account, and the
/// folder `/Users/Shared`, which the home of a `shared` would be.
const MACOS_ACCOUNTS: [&str; 5] = ["root", "daemon", "nobody", "guest", "shared"];

/// What is wrong with the one `login` of a macOS template, whose account the
/// build makes (TB9 of `hv/docs/plans/phase-macos-m1/DESIGN.md`).
fn macos_login_issues(login: &Login) -> Vec<String> {
    let label = &login.label;
    let mut why = Vec::new();
    let user = login.user.as_str();
    let plain = user.starts_with(|c: char| c.is_ascii_lowercase())
        && user.len() <= 31
        && user
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if !plain {
        why.push(format!(
            "login \"{label}\": `user` is the short name of a macOS account — 1 to 31 characters, \
             a lower-case letter first, then lower-case letters, digits, `_` or `-`"
        ));
    } else if MACOS_ACCOUNTS.contains(&user) {
        why.push(format!(
            "login \"{label}\": user = \"{user}\" is a name that macOS has for itself — choose \
             another one"
        ));
    }
    // The build types it into the login window. The words never hold it.
    let typed = |c: char| !c.is_control() && crate::labd::display::keymap::char_keys(c).is_ok();
    match login.password.as_deref() {
        None => why.push(format!(
            "login \"{label}\": a macOS account needs a `password`"
        )),
        Some(p) if !(1..=64).contains(&p.chars().count()) || !p.chars().all(typed) => {
            why.push(format!(
                "login \"{label}\": `password` must be 1 to 64 characters that a US keyboard has, \
                 because the build types it into the login window"
            ));
        }
        Some(_) => {}
    }
    why
}

/// What a template on the `macos-m1` profile declares that the build of
/// macOS on the Apple M1 machine cannot do (phase macos-m1, A1, A2, A7 and
/// "The finished template" of the design): the profile without the board;
/// on that machine an m1n1 Mach-O, a `display`, a `variant`, a `version`
/// that names no release, and every source but the user's restore image as a
/// local file. vmlab downloads no Apple file (C2). A `login` and a
/// `gpu { mode = "agx" }` go together, since macOS makes the account and
/// logs it in at the screen, and without them no build VM boots, so a step
/// or a `nic` would have no use.
fn macos_template_issues(t: &TemplateDef) -> Vec<String> {
    use crate::config::model::{MACOS_M1_PROFILE, is_macos_m1};
    use crate::template::macos::Version;
    let name = &t.name;
    let mut why = Vec::new();
    if t.profile.as_deref() != Some(MACOS_M1_PROFILE) {
        return why;
    }
    if matches!(t.source, TemplateSource::Template { .. }) {
        // It inherits its board from its source, so this is said first.
        why.push(crate::template::macos::layered_refusal(name));
        return why;
    }
    if !is_macos_m1(t.board, t.profile.as_deref()) {
        why.push(format!(
            "template \"{name}\": the profile \"{MACOS_M1_PROFILE}\" is macOS on the Apple M1 \
             machine — set board = \"j274\" (phase macos-m1, A1)"
        ));
        return why;
    }
    if Version::declared(&t.version).is_none() {
        why.push(format!(
            "template \"{name}\": version = \"{}\" names no macOS release that the build knows — \
             set {}. The build adds a number of its own to it (phase macos-m1, TB14)",
            t.version,
            Version::template_names()
        ));
    }
    if let Some(path) = &t.m1n1 {
        why.push(format!(
            "template \"{name}\": a macOS build boots the boot set of the restore image, not an \
             m1n1 Mach-O — remove `m1n1 = \"{}\"` (phase macos-m1, A1, A7)",
            path.display()
        ));
    }
    if !t.variants.is_empty() {
        why.push(format!(
            "template \"{name}\": a macOS template has no variants — remove each `variant` block \
             (phase macos-m1, A7)"
        ));
    }
    match &t.gpu {
        Some(gpu) if gpu.mode != GpuMode::Agx => why.push(format!(
            "template \"{name}\": gpu mode = \"{}\" — macOS on the Apple M1 has the M1's own GPU \
             and no other: set mode = \"agx\" (phase macos-m1, A7)",
            gpu.mode.as_str()
        )),
        Some(_) if t.logins.is_empty() => why.push(format!(
            "template \"{name}\": a `gpu {{}}` is for the login of the account that the build \
             makes, and there is no `login` — add one, or remove the `gpu {{}}`. A clone does not \
             inherit it: set `gpu {{ mode = \"agx\" }}` on the VM (phase macos-m1, TB1)"
        )),
        None if !t.logins.is_empty() => why.push(format!(
            "template \"{name}\": a `login` makes the build boot macOS and log the account in at \
             the screen, which needs the M1's GPU — add `gpu {{ mode = \"agx\" }}`, or remove the \
             `login` (phase macos-m1, TB1)"
        )),
        _ => {}
    }
    match t.logins.as_slice() {
        // Without a `login` no build VM boots, so nothing would run these.
        [] => {
            for (block, there) in [
                ("provision", !t.provisions.is_empty()),
                ("playbook", !t.playbooks.is_empty()),
                ("nic", !t.nics.is_empty()),
            ] {
                if there {
                    why.push(format!(
                        "template \"{name}\": a macOS build without a `login` composes the disk and \
                         boots no VM, so a `{block}` has no use in it — remove it, or add a \
                         `login` and `gpu {{ mode = \"agx\" }}` (phase macos-m1, A7)"
                    ));
                }
            }
        }
        [login] => why.extend(
            macos_login_issues(login)
                .into_iter()
                .map(|w| format!("template \"{name}\": {w} (phase macos-m1, TB9)")),
        ),
        several => why.push(format!(
            "template \"{name}\": {} logins — a macOS build makes one account: keep one `login` \
             (phase macos-m1, TB9)",
            several.len()
        )),
    }
    if let Some(display) = &t.display {
        why.push(macos_display_refusal(
            &format!("template \"{name}\""),
            display,
        ));
    }
    let image = crate::template::apple_assets::restore_image_path();
    match &t.source {
        TemplateSource::Image(ArtefactSource::Path { .. }) => {}
        TemplateSource::Image(ArtefactSource::Url { .. }) => why.push(format!(
            "template \"{name}\": vmlab downloads no Apple file — fetch the restore image with \
             `just apple-assets::fetch` and name it by path, `source \"image\" {{ path = \
             \"{image}\" }}` (phase macos-m1, C2)"
        )),
        _ => why.push(format!(
            "template \"{name}\": a macOS build starts from the user's restore image — \
             `source \"image\" {{ path = \"{image}\" }}` (phase macos-m1, A2)"
        )),
    }
    why
}

/// The warning of each VM of `vms` that clones a macOS template with a user
/// and has no `gpu {}` (TB2 of the design of phase macos-m1). A clone does
/// not inherit the block of the template. It is no refusal: such a VM runs
/// and its agent answers (`reports/card-3050.md`).
pub(crate) fn macos_gpu_warnings<'a>(
    vms: impl Iterator<Item = &'a Vm>,
    ctx: &dyn ValidationContext,
) -> Vec<String> {
    vms.filter(|vm| vm.gpu.is_none())
        .filter_map(|vm| {
            let layer = TemplateLayer::of(vm, ctx);
            let meta = layer.meta()?;
            let profile = effective_profile_name(vm, Some(meta));
            let macos =
                crate::config::model::is_macos_m1(vm.board.or(meta.board), profile.as_deref());
            (macos && !meta.logins.is_empty()).then(|| {
                format!(
                    "vm \"{}\": its template has a user, and without the M1's GPU macOS shows no \
                     login window: its window server ends and starts again about every 36 s. Add \
                     `gpu {{ mode = \"agx\" }}` to the VM",
                    vm.name
                )
            })
        })
        .collect()
}

/// A template's `m1n1` without `board = "j274"`: the boot file of the M1
/// machine only (card #1676). A layered template inherits its board, so
/// the build checks that one against its source.
fn template_m1n1_refusal(t: &TemplateDef) -> Option<String> {
    let path = t.m1n1.as_ref()?;
    match t.board {
        Some(b) if b.is_apple() => None,
        None if matches!(t.source, TemplateSource::Template { .. }) => None,
        _ => Some(format!(
            "template \"{}\": `m1n1 = \"{}\"` is the boot file of a board = \"j274\" machine \
             only — remove it, or set board = \"j274\"",
            t.name,
            path.display()
        )),
    }
}

fn selected_hypervisor(machine: MachineCfg<'_>, ctx: &dyn ValidationContext) -> HypervisorKind {
    let hardware = match machine {
        MachineCfg::Vm(vm) => vm_hardware(vm, ctx).and_then(Result::ok),
        MachineCfg::Container(_) => None,
    };
    ctx.hypervisor_defaults()
        .select(
            machine,
            &ctx.host_facts(),
            hardware.as_ref(),
            ctx.existing_hypervisor(machine.name()),
        )
        .kind
}

/// The hypervisor each VM of `lab` runs on, selected the way validation
/// selects it.
pub fn vm_hypervisors(lab: &Lab, ctx: &dyn ValidationContext) -> Vec<(String, HypervisorKind)> {
    lab.vms
        .iter()
        .map(|vm| {
            (
                vm.name.clone(),
                selected_hypervisor(MachineCfg::Vm(vm), ctx),
            )
        })
        .collect()
}

/// A VM's resolved hardware, when this context can resolve it: a store
/// template it holds, and the profile that names. `None` otherwise — a
/// registry template not pulled yet, an unknown profile (reported
/// elsewhere) — and the daemon's own check, which always resolves, finishes
/// the refusal.
pub(crate) fn vm_hardware(
    vm: &Vm,
    ctx: &dyn ValidationContext,
) -> Option<anyhow::Result<crate::qemu::ResolvedVm>> {
    let layer = TemplateLayer::of(vm, ctx);
    if !layer.is_known() {
        return None;
    }
    let meta = layer.meta();
    let profiles = match effective_profile_name(vm, meta) {
        Some(name) => crate::profiles::ProfileSet::of([ctx.profile(&name)?]),
        None => crate::profiles::ProfileSet::of([]),
    };
    Some(crate::qemu::resolve_vm(vm, meta, &profiles))
}

/// Why the directory `served` cannot be handed to a guest of the lab at
/// `root`, or `None` when it can: it holds the lab's state directory or lies
/// inside it (PRD §7.5, docs/reviews/smb.md F1).
fn share_over_lab_state(root: &Path, served: &Path) -> Option<String> {
    crate::smb::config::share_state_problem(
        served,
        &crate::paths::lab_local_dir(root),
        "the lab's state directory",
    )
}

/// One machine's `@dev` arguments (§19.1, §19.6), held to what a share is held
/// to: the host `workspace` must be a directory now, not at `up`, where a
/// missing one only stops the syncer, and may not hold the lab's state
/// directory or lie inside it (docs/reviews/dev-machines.md F1) — the syncer
/// writes guest changes back, so a workspace over the state is a guest's way
/// to the lab's own files; and `workspace_guest` must be an absolute path for
/// the guest's family, and not the root of its file system, which would make
/// the whole guest the workspace.
///
/// `profile` is the machine's effective profile. Its `workspace_guest` is what
/// a declaration without one resolves to (`dev::resolve`), so it is held to
/// the same two rules, and the issue names the profile.
fn check_dev_arguments(
    dev: &DevDecl,
    root: &Path,
    family: Option<GuestOs>,
    profile: Option<&Profile>,
    issues: &mut IssueList,
) {
    if let Some(workspace) = &dev.workspace {
        let state = crate::paths::lab_local_dir(root);
        if let Err(problem) = crate::dev::workspace_root(root, workspace, &state) {
            issues.push(Issue::at(dev.span, format!("@dev workspace: {problem}")));
        }
    }
    let (guest, what) = match (&dev.workspace_guest, profile) {
        (Some(guest), _) => (guest, "@dev workspace_guest".to_string()),
        (None, Some(profile)) => match &profile.workspace_guest {
            Some(guest) => (
                guest,
                format!("profile \"{}\" workspace_guest", profile.name),
            ),
            None => return,
        },
        (None, None) => return,
    };
    if let Some(problem) = guest_path_problem(guest, family) {
        issues.push(Issue::at(dev.span, format!("{what} {problem}")));
    } else if is_guest_root(guest) {
        issues.push(Issue::at(
            dev.span,
            format!(
                "{what} \"{guest}\" is the root of the guest's file system — the workspace \
                 syncer would own the whole guest; name a directory below it"
            ),
        ));
    }
}

/// `/`, `C:\` and the like: an absolute guest path with nothing below the
/// root once `.` and `..` are taken out of it, so `/.`, `/tmp/..` and
/// `C:\Users\..` are roots too (docs/reviews/config-2.md F20). The reading is
/// of the text alone: a link in the guest is not something validation sees.
/// A drive-letter path separates on `\` and `/`, any other on `/` only, where
/// `\` is a character of a name.
fn is_guest_root(path: &str) -> bool {
    let (rest, windows) = match path.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => (&path[2..], true),
        _ => (path, false),
    };
    let mut depth = 0usize;
    for part in rest.split(|c| c == '/' || (windows && c == '\\')) {
        match part {
            "" | "." => {}
            ".." => depth = depth.saturating_sub(1),
            _ => depth += 1,
        }
    }
    depth == 0
}

fn check_dev_defaults(lab: &Lab, issues: &mut IssueList) {
    let mut declared = lab
        .machines()
        .filter_map(|m| m.dev().filter(|d| d.default).map(|d| (m.name(), d.span)));
    let Some((first, _)) = declared.next() else {
        return;
    };
    for (name, span) in declared {
        issues.push(Issue::at(
            span,
            format!(
                "\"{name}\" and \"{first}\" both declare `@dev(default = true)` — a lab has at \
                 most one default dev machine (PRD §19.1)"
            ),
        ));
    }
}

fn check_segment_addresses(seg: &Segment, issues: &mut IssueList) {
    if let Some(net) = seg.subnet
        && net.addr() != net.network()
    {
        issues.push(Issue::at(
            seg.span,
            format!("subnet {net} has host bits set, use {}", net.trunc()),
        ));
    }

    for route in &seg.routes {
        let ip = route.via;
        if !unicast_address(ip) {
            issues.push(Issue::at(
                route.span,
                format!("route via {ip} must be unicast"),
            ));
        } else if let Some(net) = seg.subnet
            && (!net.contains(&ip) || ip == net.network() || ip == net.broadcast())
        {
            issues.push(Issue::at(
                route.span,
                format!(
                    "route via {ip} must be a usable host on segment \"{}\" subnet {net}",
                    seg.name
                ),
            ));
        }
    }
    // DHCP can advertise a routed resolver (§9.5). DNAT can also point off-link (§9.7).
    let mut check_target = |what: &str, ip: Ipv4Addr, span: Span| {
        if !unicast_address(ip)
            || seg
                .subnet
                .is_some_and(|net| ip == net.network() || ip == net.broadcast())
        {
            issues.push(Issue::at(
                span,
                format!("{what} {ip} must be a unicast host address"),
            ));
        }
    };
    if let Some(ip) = seg.dns.server {
        check_target("dns server", ip, seg.dns.span.unwrap_or(seg.span));
    }
    for rule in &seg.redirect_rules {
        check_target("redirect target", rule.to.ip, rule.span);
    }
}

fn unicast_address(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast()
}

fn check_dns_rules(records: &[DnsRecord], sinkholes: &[SinkholeRule], issues: &mut IssueList) {
    for record in records {
        let name = record.name.strip_suffix('.').unwrap_or(&record.name);
        if name.len() > 253 || !valid_domain(name.strip_prefix("*.").unwrap_or(name)) {
            issues.push(Issue::at(record.span, "record name must be a DNS name"));
        }
    }
    for rule in sinkholes {
        if rule.pattern.trim().is_empty() {
            issues.push(Issue::at(rule.span, "empty sinkhole pattern"));
        }
    }
}

fn valid_domain(name: &str) -> bool {
    name.len() <= 253 && name.split('.').all(is_dns_label)
}

fn valid_peer(peer: &str) -> bool {
    if let Ok(addr) = peer.parse::<std::net::SocketAddrV6>() {
        return addr.port() != 0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast();
    }
    let host = match peer.split_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok_and(|p| p != 0) => host,
        Some(_) => return false,
        None => peer,
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return host.parse().is_ok_and(unicast_address);
    }
    valid_domain(host)
}

pub(crate) fn is_dns_label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

fn check_dns_label(name: &str, span: Span, what: &str, issues: &mut IssueList) {
    if !is_dns_label(name) {
        issues.push(Issue::at(
            span,
            format!(
                "{what} \"{name}\" must be a DNS label (letters, digits, hyphens; max 63 chars) — \
                 it becomes part of guest hostnames (PRD §9.5)"
            ),
        ));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::load_lab_source;

    /// A template that records no hardware of its own — the store entry
    /// exists, so every layer below it decides.
    pub(crate) fn blank_meta(arch: &str, name: &str, version: Option<&str>) -> TemplateMeta {
        TemplateMeta {
            name: name.to_string(),
            arch: arch.to_string(),
            version: version.unwrap_or("1").to_string(),
            profile: None,
            cpus: None,
            memory: None,
            disk: None,
            firmware: None,
            tpm: None,
            secure_boot: None,
            secure_boot_keys: None,
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
            board: None,
            created: chrono::Utc::now(),
            origin: None,
            registry: None,
            pulled_from: None,
            sha256: None,
            first_boot_script: None,
            agent_version: None,
            wscript_surface: None,
            variants_expected: false,
            apple_derived: false,
            logins: Vec::new(),
            variants: Vec::new(),
        }
    }

    /// Context where everything exists and compiles. Templates record no
    /// hardware and profiles assume nothing, so resolved-hardware checks
    /// see a blank slate.
    pub struct Permissive;
    impl ValidationContext for Permissive {
        fn template_meta(
            &self,
            arch: &str,
            name: &str,
            version: Option<&str>,
        ) -> Option<TemplateMeta> {
            Some(blank_meta(arch, name, version))
        }
        fn profile(&self, name: &str) -> Option<Profile> {
            Some(Profile {
                name: name.to_string(),
                ..Profile::default()
            })
        }
        /// Permissive by name and by nature: hardware resolution has its own
        /// tests, and the container fixtures below are about other rules.
        /// `container_without_a_size_layer_is_rejected` uses a real one.
        fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
            Ok(())
        }
        fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
            Ok(())
        }
    }

    /// Context backed by the real shipped profiles, with the store
    /// template's recorded hardware supplied by the test — what the
    /// resolved-hardware checks need to resolve against (§5.2).
    struct Hardware {
        virtiofsd: HostVirtiofsd,
        profiles: crate::profiles::ProfileSet,
        meta: Option<TemplateMeta>,
        host: crate::config::host::HostConfig,
    }

    impl Hardware {
        /// A store template that records nothing.
        fn blank() -> Self {
            Self::with_meta(blank_meta("x86_64", "t", None))
        }
        fn with_meta(meta: TemplateMeta) -> Self {
            Self {
                profiles: crate::profiles::ProfileSet::shipped().expect("shipped profiles"),
                meta: Some(meta),
                virtiofsd: HostVirtiofsd::Absent,
                host: Default::default(),
            }
        }
        /// No such template in the store — the template layer is unknown.
        fn missing_template() -> Self {
            Self {
                profiles: crate::profiles::ProfileSet::shipped().expect("shipped profiles"),
                meta: None,
                virtiofsd: HostVirtiofsd::Absent,
                host: Default::default(),
            }
        }
    }

    impl ValidationContext for Hardware {
        fn container_virtiofsd(&self) -> HostVirtiofsd {
            self.virtiofsd
        }
        fn check_apple_smc_osk(&self) -> Result<(), String> {
            self.host
                .apple
                .smc_osk
                .as_ref()
                .map(|_| ())
                .ok_or_else(|| super::super::host::APPLE_SMC_OSK_REQUIRED.into())
        }
        fn template_meta(&self, _: &str, _: &str, _: Option<&str>) -> Option<TemplateMeta> {
            self.meta.clone()
        }
        fn profile(&self, name: &str) -> Option<Profile> {
            self.profiles.get(name).cloned()
        }
        fn check_container_hardware(&self, container: &Container) -> Result<(), String> {
            crate::qemu::resolve_container(container, "x86_64", &self.profiles)
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        }
        fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
            Ok(())
        }
    }

    /// Validation messages against a real-profile context.
    fn hw_errs(ctx: &Hardware, src: &str) -> Vec<String> {
        validate(&lab(src), ctx)
            .into_iter()
            .map(|i| i.message)
            .collect()
    }

    #[test]
    fn f5_a_path_of_windows_names_its_form_in_wsl() {
        let file = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "a" {
    vm "web" {
        template = "x86_64/debian@13"
        cdrom = "C:\\iso\\a b.iso"
        share "src" { host = "d:/src" guest = "/src" }
        provision "setup" { script = "setup.jrh" }
    }
}
"#,
            "vmlab.wcl",
            Path::new("/lab"),
        )
        .unwrap();
        let issues = windows_paths(&file);
        let texts: Vec<_> = issues.iter().map(|issue| issue.message.as_str()).collect();
        assert_eq!(
            texts,
            [
                "vm \"web\": cdrom: C:\\iso\\a b.iso is a path of Windows. In WSL it is /mnt/c/iso/a \
                 b.iso",
                "vm \"web\": share: d:/src is a path of Windows. In WSL it is /mnt/d/src",
            ]
        );
    }

    #[test]
    fn local_template_resolver_errors_reach_validation() {
        let mut ctx = Hardware::blank();
        ctx.meta.as_mut().unwrap().cpus = Some(256);
        let src = r#"import <vmlab.wcl>
lab "l" { vm "v" { template = "x86_64/t" } }"#;
        let errors = hw_errs(&ctx, src);
        assert!(errors.iter().any(|e| e.contains("cpus must")), "{errors:?}");
    }

    #[test]
    fn firmware_dimensions_are_paired_and_bounded_before_start() {
        let ctx = Hardware::blank();
        for (settings, message) in [
            ("firmware_width = 1024", "must be set together"),
            (
                "firmware_width = 8193 firmware_height = 768",
                "must not exceed 8192",
            ),
            (
                "firmware_width = 1024 firmware_height = 8193",
                "must not exceed 8192",
            ),
        ] {
            let source = format!(
                "import <vmlab.wcl>\nlab \"l\" {{ vm \"v\" {{ template = \"scratch\" arch = \"x86_64\" profile = \"linux-modern\" disk = 1GiB {settings} }} }}"
            );
            let errors = hw_errs(&ctx, &source);
            assert!(
                errors.iter().any(|error| error.contains(message)),
                "{errors:?}"
            );
        }
    }

    #[test]
    fn apple_smc_requires_host_configuration_through_every_hardware_layer() {
        let refusal = super::super::host::APPLE_SMC_OSK_REQUIRED;
        let ctx = Hardware::blank();
        for declaration in [
            "template = \"scratch\" arch = \"x86_64\" disk = 10GiB profile = \"macos\"",
            "template = \"scratch\" arch = \"x86_64\" disk = 10GiB apple_smc = true",
        ] {
            let source =
                format!("import <vmlab.wcl>\nlab \"l\" {{ vm \"a\" {{ {declaration} }} }}");
            assert!(hw_errs(&ctx, &source).iter().any(|e| e == refusal));
            let source = source.replace("vm \"a\" {", "vm \"a\" { apple_smc = false");
            // The profile case exercises an explicit false overriding the floor.
            if !declaration.contains("apple_smc") {
                assert!(!hw_errs(&ctx, &source).iter().any(|e| e == refusal));
            }
        }
        let mut meta = blank_meta("x86_64", "t", None);
        meta.apple_smc = Some(true);
        let inherited = Hardware::with_meta(meta);
        let source = "import <vmlab.wcl>\nlab \"l\" { vm \"a\" { template = \"x86_64/t\" } }";
        assert!(hw_errs(&inherited, source).iter().any(|e| e == refusal));
        let mut configured = Hardware::with_meta(inherited.meta.clone().unwrap());
        configured.host = crate::config::host::HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { apple { smc_osk = \"TESTTESTTESTTESTTESTTESTTESTTESTTESTTESTTESTTESTTESTTESTTESTTEST\" } }",
            "<test>",
        ).unwrap();
        assert!(!hw_errs(&configured, source).iter().any(|e| e == refusal));
        let override_source = source.replace("template =", "apple_smc = false template =");
        assert!(
            !hw_errs(&inherited, &override_source)
                .iter()
                .any(|e| e == refusal)
        );
    }

    fn assert_secure_boot_conflict(ctx: &Hardware, src: &str, needles: &[&str]) {
        let es = hw_errs(ctx, src);
        let found = es
            .iter()
            .find(|m| m.contains("secure boot needs UEFI"))
            .unwrap_or_else(|| panic!("expected a secure-boot conflict, got: {es:#?}"));
        for needle in needles {
            assert!(found.contains(needle), "missing {needle:?} in {found:?}");
        }
    }

    fn assert_no_secure_boot_conflict(ctx: &Hardware, src: &str) {
        let es = hw_errs(ctx, src);
        assert!(
            !es.iter().any(|m| m.contains("secure boot needs UEFI")),
            "unexpected secure-boot conflict: {es:#?}"
        );
    }

    /// A template version with variants (§6.6): `standard` (the default),
    /// which records OVMF, and `legacy`, which records SeaBIOS.
    fn variant_meta() -> TemplateMeta {
        let mut meta = blank_meta("x86_64", "t", None);
        meta.sha256 = Some("ab".repeat(32));
        let variant = |name: &str, default: bool| crate::template::meta::VariantMeta {
            name: name.into(),
            default,
            created: chrono::Utc::now(),
            sha256: "cd".repeat(32),
            base_sha256: "ab".repeat(32),
            description: None,
            replace_fields: false,
            first_boot_script: None,
            agent_version: None,
            wscript_surface: None,
            profile: None,
            cpus: None,
            memory: None,
            firmware: None,
            tpm: None,
            secure_boot: None,
            secure_boot_keys: None,
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
        };
        let mut legacy = variant("legacy", false);
        legacy.firmware = Some("seabios".into());
        let mut standard = variant("standard", true);
        standard.firmware = Some("ovmf".into());
        meta.variants = vec![standard, legacy];
        meta
    }

    /// `vmlab validate` reports a variant reference the template cannot
    /// serve, naming the template's variants; and `#base` is refused for a
    /// lab machine.
    #[test]
    fn a_bad_variant_reference_lists_the_templates_variants() {
        let ctx = Hardware::with_meta(variant_meta());
        let es = hw_errs(
            &ctx,
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t#ghost" } }"#,
        );
        let found = es
            .iter()
            .find(|m| m.contains("no variant `ghost`"))
            .unwrap_or_else(|| panic!("expected an unknown-variant error, got: {es:#?}"));
        assert!(found.contains("standard (default), legacy"), "{found}");
        assert!(found.contains("vm \"a\""), "{found}");

        let es = hw_errs(
            &ctx,
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t#base" } }"#,
        );
        assert!(es.iter().any(|m| m.contains("#base is refused")), "{es:#?}");

        // A good reference, bare or named, raises nothing about variants.
        for t in ["x86_64/t", "x86_64/t#legacy", "x86_64/t#standard"] {
            let es = hw_errs(
                &ctx,
                &format!("import <vmlab.wcl>\nlab \"l\" {{ vm \"a\" {{ template = \"{t}\" }} }}"),
            );
            assert!(!es.iter().any(|m| m.contains("variant")), "{t}: {es:#?}");
        }

        // `#name` on a base-only template.
        let es = hw_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t#standard" } }"#,
        );
        assert!(es.iter().any(|m| m.contains("has no variants")), "{es:#?}");
    }

    /// The hardware checks read the selected variant's effective metadata:
    /// `legacy`'s SeaBIOS conflicts with secure boot, the default's does not.
    #[test]
    fn hardware_checks_read_the_variants_effective_metadata() {
        let ctx = Hardware::with_meta(variant_meta());
        assert_secure_boot_conflict(
            &ctx,
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t#legacy" secure_boot = true } }"#,
            ["firmware = \"seabios\" (from the template)"].as_slice(),
        );
        assert_no_secure_boot_conflict(
            &ctx,
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" secure_boot = true } }"#,
        );
    }

    /// The reported combination: SeaBIOS from one layer, secure boot from
    /// another. Each side names where it came from, since either may have
    /// been inherited.
    #[test]
    fn secure_boot_on_seabios_is_rejected_whichever_layer_it_came_from() {
        // Profile supplies SeaBIOS, VM block asks for secure boot.
        assert_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-legacy" secure_boot = true } }"#,
            [
                "secure_boot = true (from the vm block)",
                "profile \"windows-legacy\"",
            ]
            .as_slice(),
        );

        // VM block supplies SeaBIOS, the template records secure boot.
        let mut meta = blank_meta("x86_64", "t", None);
        meta.secure_boot = Some(true);
        assert_secure_boot_conflict(
            &Hardware::with_meta(meta),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" firmware = "seabios" } }"#,
            [
                "secure_boot = true (from the template)",
                "firmware = \"seabios\" (from the vm block)",
            ]
            .as_slice(),
        );

        // No shipped profile turns secure boot on, so windows-11 on SeaBIOS
        // is no conflict.
        assert_no_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" firmware = "seabios" } }"#,
        );

        // The template records SeaBIOS; the VM asks for secure boot.
        let mut meta = blank_meta("x86_64", "t", None);
        meta.firmware = Some("seabios".into());
        assert_secure_boot_conflict(
            &Hardware::with_meta(meta),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" secure_boot = true } }"#,
            ["firmware = \"seabios\" (from the template)"].as_slice(),
        );

        // The template records secure boot on top of a SeaBIOS profile.
        let mut meta = blank_meta("x86_64", "t", None);
        meta.profile = Some("windows-legacy".into());
        meta.secure_boot = Some(true);
        assert_secure_boot_conflict(
            &Hardware::with_meta(meta),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" } }"#,
            [
                "secure_boot = true (from the template)",
                "profile \"windows-legacy\"",
            ]
            .as_slice(),
        );

        // Scratch VMs have no template layer at all (§6.5).
        assert_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "scratch" arch = "x86_64" profile = "windows-legacy"
  disk = 10GiB secure_boot = true } }"#,
            ["profile \"windows-legacy\""].as_slice(),
        );
    }

    /// Validate `src` with `keys/v.fd` (540 bytes) present under the root.
    fn key_store_errs(ctx: &Hardware, src: &str) -> Vec<String> {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("keys")).unwrap();
        std::fs::write(root.path().join("keys/v.fd"), vec![0u8; 540]).unwrap();
        let f = load_lab_source(src, "<test>", root.path()).expect("source should parse");
        validate(&f, ctx).into_iter().map(|i| i.message).collect()
    }

    /// `secure_boot_keys` / `secure_boot_vars` only mean anything under
    /// secure boot: declared where it is off — by the vm block, a profile or
    /// vmlab's default — validation names both layers; under it they pass.
    #[test]
    fn a_key_store_without_secure_boot_is_rejected_naming_the_layers() {
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "linux-modern" secure_boot_keys = "setup" } }"#,
        );
        assert!(
            es.iter().any(
                |m| m.contains("secure_boot_keys = \"setup\" (from the vm block)")
                    && m.contains("secure_boot = false (from profile \"linux-modern\")")
            ),
            "{es:#?}"
        );

        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" secure_boot = false
  secure_boot_vars = "keys/v.fd" } }"#,
        );
        assert!(
            es.iter().any(
                |m| m.contains("secure_boot_vars = \"keys/v.fd\" (from the vm block)")
                    && m.contains("secure_boot = false (from the vm block)")
            ),
            "{es:#?}"
        );

        // SeaBIOS with nothing turning secure boot on: vmlab's default.
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-legacy" secure_boot_keys = "setup" } }"#,
        );
        assert!(es.iter().any(|m| m.contains("UEFI key store")), "{es:#?}");

        // Under secure boot, both forms validate.
        for decl in [
            r#"secure_boot_keys = "setup""#,
            r#"secure_boot_vars = "keys/v.fd""#,
        ] {
            let es = key_store_errs(
                &Hardware::blank(),
                &format!(
                    "import <vmlab.wcl>\nlab \"l\" {{ vm \"a\" {{ template = \"x86_64/t\" \
                     profile = \"windows-11\" secure_boot = true {decl} }} }}"
                ),
            );
            assert!(
                !es.iter()
                    .any(|m| m.contains("key store") || m.contains("secure_boot_vars")),
                "{decl}: {es:#?}"
            );
        }

        // An unknown template layer could turn secure boot on: not certain.
        let es = key_store_errs(
            &Hardware::missing_template(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" secure_boot_keys = "setup" } }"#,
        );
        assert!(!es.iter().any(|m| m.contains("UEFI key store")), "{es:#?}");
    }

    /// `secure_boot_vars` is a key store of its own: naming
    /// `secure_boot_keys` beside it is refused, and the file has to exist.
    #[test]
    fn secure_boot_vars_is_exclusive_and_must_exist() {
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" secure_boot = true
  secure_boot_keys = "setup" secure_boot_vars = "keys/v.fd" } }"#,
        );
        assert!(
            es.iter()
                .any(|m| m
                    .contains("secure_boot_keys = \"setup\" and secure_boot_vars are both set")),
            "{es:#?}"
        );
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" secure_boot = true
  secure_boot_vars = "keys/missing.fd" } }"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("secure_boot_vars keys/missing.fd does not exist")),
            "{es:#?}"
        );
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" secure_boot = true
  secure_boot_vars = "keys" } }"#,
        );
        assert!(es.iter().any(|m| m.contains("is not a file")), "{es:#?}");
    }

    /// A template block declaring a key store beside its own
    /// `secure_boot = false` is refused, as is the pair on one block.
    #[test]
    fn a_template_key_store_needs_secure_boot_on_its_block() {
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { }
template "t" { arch = "x86_64" version = "1" disk = 10GiB secure_boot = false
  secure_boot_keys = "setup" source "scratch" {} }"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("template \"t\": a UEFI key store")
                    && m.contains("secure_boot = false")),
            "{es:#?}"
        );
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { }
template "t" { arch = "x86_64" version = "1" disk = 10GiB secure_boot = true firmware = "ovmf"
  secure_boot_keys = "setup" secure_boot_vars = "keys/v.fd" source "scratch" {} }"#,
        );
        assert!(es.iter().any(|m| m.contains("are both set")), "{es:#?}");
        let es = key_store_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { }
template "t" { arch = "x86_64" version = "1" disk = 10GiB secure_boot = true firmware = "ovmf"
  secure_boot_vars = "keys/v.fd" source "scratch" {} }"#,
        );
        assert!(
            !es.iter()
                .any(|m| m.contains("key store") || m.contains("secure_boot_vars")),
            "{es:#?}"
        );
    }

    /// Unset firmware is SeaBIOS on x86 (the QEMU default), so it swallows
    /// secure boot just as silently as naming SeaBIOS does.
    #[test]
    fn secure_boot_without_any_firmware_is_rejected_on_x86() {
        assert_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "custom" secure_boot = true } }"#,
            ["no firmware is set", "SeaBIOS"].as_slice(),
        );
        // Non-x86 has no SeaBIOS to fall back to, so firmware defaults to
        // UEFI and secure boot stands.
        assert_no_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "aarch64/t" profile = "custom" secure_boot = true } }"#,
        );
    }

    #[test]
    fn uefi_secure_boot_and_plain_seabios_validate() {
        // windows-11: OVMF, with secure boot off by default or turned on.
        assert_no_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" } }"#,
        );
        assert_no_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" secure_boot = true } }"#,
        );
        // SeaBIOS with secure boot switched off at the VM is fine.
        assert_no_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-11" firmware = "seabios"
  secure_boot = false } }"#,
        );
    }

    /// With the template layer unavailable, only a conflict written on the
    /// VM block itself is certain — the template could have supplied either
    /// value.
    #[test]
    fn unknown_template_layer_reports_only_vm_block_conflicts() {
        let registry = r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "ghcr.io/acme/win:1" arch = "x86_64" profile = "windows-legacy"
  secure_boot = true } }"#;
        assert_no_secure_boot_conflict(&Hardware::blank(), registry);

        assert_secure_boot_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "ghcr.io/acme/win:1" arch = "x86_64" firmware = "seabios"
  secure_boot = true } }"#,
            ["from the vm block"].as_slice(),
        );

        // Same for a store template that is not there: the missing template
        // is the error to fix, not a hardware conflict inferred without it.
        assert_no_secure_boot_conflict(
            &Hardware::missing_template(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-legacy" secure_boot = true } }"#,
        );
    }

    /// `cpu_model` names any QEMU model — QEMU owns the catalogue — but
    /// never nothing, on whichever block declares it.
    #[test]
    fn an_empty_cpu_model_is_rejected() {
        for body in [
            r#"lab "l" { vm "a" { template = "x86_64/t" cpu_model = "" } }"#,
            r#"lab "l" { vm "a" { template = "x86_64/t" cpu_model = "  " } }"#,
            r#"lab "l" { }
template "t" { arch = "x86" version = "1" disk = 1GiB cpu_model = ""
  source "scratch" { } }"#,
        ] {
            assert_any_err(
                &format!("import <vmlab.wcl>\n{body}"),
                "`cpu_model` must name a QEMU CPU model",
            );
        }
        // Any non-empty name is QEMU's to judge, not vmlab's.
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "aarch64/t" hypervisor = "qemu" cpu_model = "Westmere,+aes" } }"#,
        );
        assert!(es.iter().all(|m| !m.contains("cpu_model")), "{es:#?}");
    }

    /// A template block's `display` ends up in template metadata, which
    /// carries a display device by name only (docs/reviews/config.md F1).
    #[test]
    fn a_template_block_display_is_a_known_device() {
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" { }
template "t" { arch = "x86" version = "1" disk = 1GiB display = "bochs-display,vgamem=8M"
  source "scratch" { } }"#,
            "template \"t\": display = \"bochs-display,vgamem=8M\" is not a display device",
        );
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" { }
template "t" { arch = "x86" version = "1" disk = 1GiB display = "cirrus-vga"
  source "scratch" { } }"#,
        );
        assert!(es.iter().all(|m| !m.contains("display")), "{es:#?}");
    }

    fn assert_nested_cpu_model_conflict(ctx: &Hardware, src: &str, needle: &str) {
        let es = hw_errs(ctx, src);
        let found = es
            .iter()
            .find(|m| m.contains("nested = true but cpu_model"))
            .unwrap_or_else(|| panic!("expected a nested/cpu_model conflict, got: {es:#?}"));
        assert!(found.contains(needle), "missing {needle:?} in {found:?}");
        assert!(
            found.contains("decides the guest's CPU features"),
            "{found}"
        );
    }

    /// `nested = true` and a named `cpu_model` cannot both hold: the model
    /// decides the CPU features, so there is no host VMX/SVM to pass through.
    /// The model may be inherited, so the message names its layer.
    #[test]
    fn nested_with_a_cpu_model_is_rejected_whichever_layer_named_it() {
        assert_nested_cpu_model_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" nested = true cpu_model = "pentium3" } }"#,
            "(from the vm block)",
        );
        let mut meta = blank_meta("x86_64", "t", None);
        meta.cpu_model = Some("pentium3".into());
        assert_nested_cpu_model_conflict(
            &Hardware::with_meta(meta),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" nested = true } }"#,
            "(from the template)",
        );
        // A registry template is not pulled at validate time, but the vm
        // block's own model is certain.
        assert_nested_cpu_model_conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "ghcr.io/acme/w98:1" arch = "x86" nested = true
  cpu_model = "pentium3" } }"#,
            "(from the vm block)",
        );
        // A template block's `nested` and `cpu_model` both reach its build VM.
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" { }
template "w98" { arch = "x86" version = "1" disk = 1GiB nested = true cpu_model = "pentium3"
  source "scratch" { } }"#,
            "template \"w98\": nested = true but cpu_model = \"pentium3\"",
        );
    }

    /// Either alone is fine, and `nested` without a model is untouched.
    #[test]
    fn nested_or_a_cpu_model_alone_validates() {
        for src in [
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" nested = true } }"#,
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "aarch64/t" hypervisor = "qemu" cpu_model = "pentium3" } }"#,
        ] {
            let es = hw_errs(&Hardware::blank(), src);
            assert!(es.iter().all(|m| !m.contains("cpu_model")), "{es:#?}");
        }
    }

    /// `accel` is one of two spellings, on whichever block declares it.
    #[test]
    fn an_unknown_accel_is_rejected() {
        for body in [
            r#"lab "l" { vm "a" { template = "x86_64/t" accel = "hvf" } }"#,
            r#"lab "l" { }
template "t" { arch = "x86" version = "1" disk = 1GiB accel = "whpx"
  source "scratch" { } }"#,
        ] {
            assert_any_err(
                &format!("import <vmlab.wcl>\n{body}"),
                "`accel` must be one of kvm, tcg",
            );
        }
        for ok in ["kvm", "tcg"] {
            let es = errs(&format!(
                "import <vmlab.wcl>\nlab \"l\" {{ vm \"a\" {{ template = \"aarch64/t\" hypervisor = \"qemu\" accel = \"{ok}\" }} }}"
            ));
            assert!(es.iter().all(|m| !m.contains("accel")), "{es:#?}");
        }
    }

    /// `nested = true` needs KVM, so `accel = "tcg"` beside it is refused,
    /// naming the layer the `tcg` came from; `accel = "kvm"` is fine.
    #[test]
    fn nested_with_tcg_is_rejected_whichever_layer_named_it() {
        let conflict = |ctx: &Hardware, src: &str, needle: &str| {
            let es = hw_errs(ctx, src);
            let found = es
                .iter()
                .find(|m| m.contains("nested = true but accel = \"tcg\""))
                .unwrap_or_else(|| panic!("expected a nested/tcg conflict, got: {es:#?}"));
            assert!(found.contains(needle), "missing {needle:?} in {found:?}");
        };
        conflict(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" nested = true accel = "tcg" } }"#,
            "(from the vm block)",
        );
        let mut meta = blank_meta("x86_64", "t", None);
        meta.accel = Some(AccelMode::Tcg);
        conflict(
            &Hardware::with_meta(meta),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" nested = true } }"#,
            "(from the template)",
        );
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" { }
template "w95" { arch = "x86" version = "1" disk = 1GiB nested = true accel = "tcg"
  source "scratch" { } }"#,
            "template \"w95\": nested = true but accel = \"tcg\"",
        );
        let es = hw_errs(
            &Hardware::blank(),
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" nested = true accel = "kvm" } }"#,
        );
        assert!(es.iter().all(|m| !m.contains("accel")), "{es:#?}");
    }

    fn lab(src: &str) -> LabFile {
        let tmp = std::env::temp_dir();
        load_lab_source(src, "<test>", &tmp).expect("source should parse")
    }

    /// The §5.1 messages for a lab declaring one template whose body (beside
    /// its source) is `variants`.
    fn variant_errs(variants: &str) -> Vec<String> {
        errs(&format!(
            r#"import <vmlab.wcl>
lab "l" {{ }}
template "t" {{
  arch = "x86_64"
  version = "1"
  disk = 1GiB
  source "scratch" {{ }}
  {variants}
}}"#
        ))
    }

    #[test]
    fn validates_media_labels_by_format() {
        let errors = variant_errs(
            r#"media { kind = "floppy" from = "." label = "BAD/LABEL" }
               media { kind = "iso" from = "." label = "123456789012345678901234567890123" }"#,
        );
        assert!(
            errors.iter().any(|e| e.contains("floppy label")),
            "{errors:?}"
        );
        assert!(errors.iter().any(|e| e.contains("ISO label")), "{errors:?}");
    }

    /// The default rules (§6.6): exactly one `default = true`, or a lone
    /// variant that does not refuse it.
    #[test]
    fn template_variant_defaults() {
        for ok in [
            r#"variant "standard" { }"#,
            r#"variant "standard" { default = true }"#,
            r#"variant "standard" { default = true } variant "win3d" { secure_boot = false }"#,
            r#"variant "a" { default = false } variant "b" { default = true }"#,
        ] {
            let es = variant_errs(ok);
            assert!(es.is_empty(), "{ok}: {es:#?}");
        }
        let es = variant_errs(r#"variant "a" { } variant "b" { }"#);
        assert!(
            es.iter().any(|m| m.contains("none sets default = true")),
            "{es:#?}"
        );
        let es = variant_errs(r#"variant "a" { default = true } variant "b" { default = true }"#);
        assert!(
            es.iter()
                .any(|m| m.contains("\"a\", \"b\" all set default = true")),
            "{es:#?}"
        );
        let es = variant_errs(r#"variant "a" { default = false }"#);
        assert!(es.iter().any(|m| m.contains("only variant")), "{es:#?}");
    }

    /// Names follow the reference grammar, `base` is reserved, and none
    /// repeats.
    #[test]
    fn template_variant_names() {
        let es = variant_errs(r#"variant "base" { }"#);
        assert!(es.iter().any(|m| m.contains("reserved")), "{es:#?}");
        let es = variant_errs(r#"variant "Win3D" { }"#);
        assert!(
            es.iter().any(|m| m.contains("malformed variant name")),
            "{es:#?}"
        );
        let es = variant_errs(r#"variant "a" { default = true } variant "a" { }"#);
        assert!(es.iter().any(|m| m.contains("twice")), "{es:#?}");
    }

    /// A variant's steps and first-boot script are checked like the
    /// template's own.
    #[test]
    fn template_variant_scripts_must_exist() {
        let es = variant_errs(
            r#"variant "a" { first_boot = "nope/fb.jrh" provision "nope/step.jrh" { } }"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("script nope/step.jrh does not exist")),
            "{es:#?}"
        );
        assert!(
            es.iter()
                .any(|m| m.contains("script nope/fb.jrh does not exist")),
            "{es:#?}"
        );
    }

    /// A variant block parses into the model with its overrides and steps in
    /// declaration order.
    #[test]
    fn template_variant_block_parses() {
        let f = lab(r#"import <vmlab.wcl>
lab "l" { }
template "t" {
  arch = "x86_64"
  version = "1"
  disk = 1GiB
  source "scratch" { }
  variant "standard" { default = true description = "generalized" }
  variant "win3d" {
    secure_boot = false
    memory = 8GiB
    qemu_args = ["-no-hpet"]
    provision "a.jrh" { }
    provision "b.jrh" { }
  }
}"#);
        let t = &f.templates[0];
        assert_eq!(t.variants.len(), 2);
        assert_eq!(
            t.default_variant().map(|v| v.name.as_str()),
            Some("standard")
        );
        let w = t.variant("win3d").unwrap();
        assert_eq!(w.secure_boot, Some(false));
        assert_eq!(w.memory, Some(8 << 30));
        assert_eq!(w.qemu_args.as_deref(), Some(&["-no-hpet".to_string()][..]));
        let steps: Vec<_> = w
            .provisions
            .iter()
            .map(|p| p.script.display().to_string())
            .collect();
        assert_eq!(steps, ["a.jrh", "b.jrh"]);
        assert_eq!(
            t.variant("standard").unwrap().description.as_deref(),
            Some("generalized")
        );
        assert_eq!(t.variant("standard").unwrap().qemu_args, None);
    }

    fn errs(src: &str) -> Vec<String> {
        validate(&lab(src), &Permissive)
            .into_iter()
            .map(|i| i.message)
            .collect()
    }

    fn assert_err(src: &str, needle: &str) {
        let es = errs(src);
        assert!(
            es.iter().any(|m| m.contains(needle)),
            "expected error containing {needle:?}, got: {es:#?}"
        );
    }

    /// Collect issues whether they surface at extraction or validation —
    /// some structural container rules (volume shape, image syntax) are
    /// reported while extracting.
    fn assert_any_err(src: &str, needle: &str) {
        let tmp = std::env::temp_dir();
        let es: Vec<String> = match load_lab_source(src, "<test>", &tmp) {
            Ok(f) => validate(&f, &Permissive)
                .into_iter()
                .map(|i| i.message)
                .collect(),
            Err(e) => e.issues.into_iter().map(|i| i.message).collect(),
        };
        assert!(
            es.iter().any(|m| m.contains(needle)),
            "expected error containing {needle:?}, got: {es:#?}"
        );
    }

    /// G8 (docs/reviews/containers-2.md): cinit enters the workdir after
    /// `chroot`, so a relative one lands in the micro-VM's own tree.
    #[test]
    fn a_relative_container_workdir_is_refused() {
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx" workdir = "app" } }"#,
            "workdir `app` must be an absolute path",
        );
        let absolute = r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx" workdir = "/app" } }"#;
        assert!(errs(absolute).is_empty(), "{:#?}", errs(absolute));
    }

    /// F4 (docs/reviews/config.md): two `disk` blocks with one name would
    /// give the VM two writable drives on one image file.
    #[test]
    fn two_disks_with_one_name_are_refused() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    disk "data" { size = 10GiB }
    disk "data" { size = 10GiB }
  }
}"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("vm \"a\"") && m.contains("disk \"data\" is declared twice")),
            "expected the duplicate disk name to be refused, got: {es:#?}"
        );
        let distinct = errs(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    disk "data" { size = 10GiB }
    disk "logs" { size = 10GiB }
  }
}"#,
        );
        assert!(
            !distinct.iter().any(|m| m.contains("declared twice")),
            "two names are two images: {distinct:#?}"
        );
    }

    #[test]
    fn undeclared_segment() {
        assert_err(
            "import <vmlab.wcl>\nlab \"l\" { vm \"a\" { template = \"x86_64/t\" nic { segment = \"nope\" } } }",
            "undeclared segment",
        );
    }

    #[test]
    fn a_subnet_too_small_for_a_gateway_and_a_guest_is_refused() {
        for subnet in ["255.255.255.255/32", "10.1.1.0/31", "0.0.0.0/0"] {
            assert_err(
                &format!(
                    "import <vmlab.wcl>\nlab \"l\" {{ segment \"s\" {{ subnet = \"{subnet}\" }} }}"
                ),
                &format!("segment \"s\" subnet {subnet} must have a prefix length from /1 to /30"),
            );
        }
    }

    #[test]
    fn gateway_ip_does_not_overflow() {
        let last = Ipv4Addr::new(255, 255, 255, 255);
        assert_eq!(gateway_ip("255.255.255.255/32".parse().unwrap()), last);
        assert_eq!(
            gateway_ip("255.255.255.252/30".parse().unwrap()),
            Ipv4Addr::new(255, 255, 255, 253)
        );
    }

    #[test]
    fn static_ip_outside_subnet() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "s" ip = "10.2.0.5" } }
}"#,
            "outside segment",
        );
    }

    #[test]
    fn a_mac_is_a_unicast_address() {
        for mac in [
            "01:00:5e:00:00:01",
            "00:00:00:00:00:00",
            "ff:ff:ff:ff:ff:ff",
        ] {
            assert_err(
                &format!(
                    r#"import <vmlab.wcl>
lab "l" {{
  vm "a" {{ template = "x86_64/t" nic {{ nat = true mac = "{mac}" }} }}
}}"#
                ),
                "unicast MAC",
            );
        }
    }

    #[test]
    fn a_registry_reference_is_parsed_at_validation() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "ghcr.io/a/../b:1" arch = "x86_64" }
}"#,
            "invalid registry template",
        );
    }

    #[test]
    fn a_tcp_and_a_udp_forward_share_a_host_port() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" nat = true
    forward { host_port = 5353 to = "a:53" proto = "tcp" }
    forward { host_port = 5353 to = "a:5353" proto = "udp" }
  }
  vm "a" { template = "x86_64/t" nic { segment = "s" } }
}"#,
        );
        assert!(es.is_empty(), "{es:#?}");
    }

    #[test]
    fn duplicate_static_ips_and_macs() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "s" ip = "10.1.1.10" } }
  vm "b" { template = "x86_64/t" nic { segment = "s" ip = "10.1.1.10" } }
}"#,
            "duplicate static ip",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { }
  vm "a" { template = "x86_64/t" nic { segment = "s" mac = "52:54:00:00:00:01" } }
  vm "b" { template = "x86_64/t" nic { segment = "s" mac = "52:54:00:00:00:01" } }
}"#,
            "duplicate MAC",
        );
    }

    /// §19.1's one cross-block rule: two default dev machines, named. Both
    /// kinds carry `@dev`, so the pair may straddle them.
    #[test]
    fn two_default_dev_machines_are_rejected_naming_both() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  @dev(default = true) vm "dev01" { template = "x86_64/t" }
  @dev(default = true) container "buildbox" { image = "sdk:9.0" }
}"#;
        let es = errs(src);
        let found = es
            .iter()
            .find(|m| m.contains("default dev machine"))
            .unwrap_or_else(|| panic!("expected a duplicate-default error, got: {es:#?}"));
        assert!(
            found.contains("dev01") && found.contains("buildbox"),
            "{found}"
        );

        // The issue points at the second decorator, not at the machine block.
        let second = src.rfind("@dev(default = true)").unwrap();
        let issue = validate(&lab(src), &Permissive)
            .into_iter()
            .find(|i| i.message.contains("default dev machine"))
            .expect("the issue");
        assert_eq!(issue.span.map(|s| s.offset()), Some(second));
    }

    /// **`validate` says nothing about agent capability.** It is a config
    /// check with no side effects, and the only statically available signal
    /// is the template's sealed `agent_version` — a free-form string, so
    /// comparing it is *inference*, which the capability doctrine rejects,
    /// and it would be `validate`'s first guest-content check. A dev machine on a template that records an
    /// ancient agent, or none at all, validates clean; what the agent can do
    /// is probed once it runs.
    #[test]
    fn validate_says_nothing_about_agent_capability() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  @dev(default = true) vm "dev01" { template = "x86_64/t" }
}"#;
        for agent_version in [None, Some("agent=ancient".to_string())] {
            let ctx = Hardware::with_meta(TemplateMeta {
                agent_version,
                ..blank_meta("x86_64", "t", None)
            });
            let issues: Vec<String> = hw_errs(&ctx, src);
            assert!(
                issues.is_empty(),
                "validate grew a guest-content check: {issues:#?}"
            );
        }
    }

    /// Review F13 (config): `@dev`'s arguments are checked as a share's are.
    /// A missing host `workspace` and a relative `workspace_guest` are each an
    /// issue, and so is a guest root, which would make the whole guest the
    /// workspace. The guest path is judged by the machine's family.
    #[test]
    fn dev_arguments_are_checked_like_a_share() {
        let dev_errs = |dev: &str, machine: &str| {
            errs(&format!(
                "import <vmlab.wcl>\nlab \"l\" {{\n@dev({dev}) {machine}\n}}"
            ))
        };
        let linux = r#"vm "dev01" { template = "x86_64/t" profile = "linux" }"#;
        let es = dev_errs(r#"workspace = "./nope", workspace_guest = "src""#, linux);
        assert_eq!(es.len(), 2, "{es:#?}");
        assert!(es.iter().any(|m| m.contains("./nope")), "{es:#?}");
        assert!(es.iter().any(|m| m.contains("\"src\"")), "{es:#?}");

        let windows = r#"vm "dev01" { template = "x86_64/t" profile = "windows-11" }"#;
        let container = r#"container "dev01" { image = "sdk:9.0" }"#;
        for (dev, machine) in [
            (r#"workspace_guest = "/""#, linux),
            (r#"workspace_guest = "C:\\""#, windows),
            (r#"workspace_guest = "/src""#, windows),
            (r#"workspace_guest = "C:\\src""#, container),
            // Review config-2 F20: a root is a root however it is spelled.
            (r#"workspace_guest = "/.""#, linux),
            (r#"workspace_guest = "/..""#, linux),
            (r#"workspace_guest = "/tmp/..""#, linux),
            (r#"workspace_guest = "C:\\.""#, windows),
            (r#"workspace_guest = "C:\\Users\\..""#, windows),
        ] {
            let es = dev_errs(dev, machine);
            assert_eq!(es.len(), 1, "{dev} on {machine} → {es:#?}");
        }
        for (dev, machine) in [
            (r#"workspace_guest = "/src""#, linux),
            (r#"workspace_guest = "C:\\src""#, windows),
            (r#"workspace_guest = "/home/dev/src""#, container),
        ] {
            let es = dev_errs(dev, machine);
            assert!(es.is_empty(), "{dev} on {machine} → {es:#?}");
        }
    }

    /// Review config-2 F20: a profile's `workspace_guest` is the path a
    /// machine that names none syncs into (§19.1), so it is held to the same
    /// rule as the argument, and the issue names the profile.
    #[test]
    fn a_profile_workspace_guest_is_checked_like_the_argument() {
        struct ProfileGuest(&'static str);
        impl ValidationContext for ProfileGuest {
            fn template_meta(&self, a: &str, n: &str, v: Option<&str>) -> Option<TemplateMeta> {
                Permissive.template_meta(a, n, v)
            }
            fn profile(&self, name: &str) -> Option<Profile> {
                Some(Profile {
                    name: name.to_string(),
                    workspace_guest: Some(self.0.to_string()),
                    ..Profile::default()
                })
            }
            fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
                Ok(())
            }
            fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
                Ok(())
            }
        }
        let errs_with = |profile_guest: &'static str, dev: &str| -> Vec<String> {
            let src = format!(
                "import <vmlab.wcl>\nlab \"l\" {{\n@dev({dev}) vm \"dev01\" \
                 {{ template = \"x86_64/t\" profile = \"linux\" }}\n}}"
            );
            validate(&lab(&src), &ProfileGuest(profile_guest))
                .into_iter()
                .map(|i| i.message)
                .collect()
        };
        for bad in ["/", "/tmp/..", "src", "C:\\src"] {
            let es = errs_with(bad, "default = true");
            assert_eq!(es.len(), 1, "{bad} → {es:#?}");
            assert!(es[0].contains("profile \"linux\""), "{bad} → {es:#?}");
        }
        assert!(errs_with("/src", "default = true").is_empty());
        // The argument wins (§19.1), so the profile's value is not what runs.
        let es = errs_with("/", r#"workspace_guest = "/src""#);
        assert!(es.is_empty(), "{es:#?}");
    }

    /// Review config-2 F19: a share's host path is tested where it is served.
    /// `~` is the home directory at run time (`resolve_share_host`), so the
    /// existence check reads it there and not as a directory named `~` under
    /// the lab root.
    #[test]
    fn a_tilde_share_is_checked_where_it_is_served() {
        let root = tempfile::tempdir().unwrap();
        let share_errs = |host: &str| -> Vec<String> {
            let src = format!(
                "import <vmlab.wcl>\nlab \"l\" {{\n segment \"s\" {{ }}\n vm \"a\" {{ template = \
                 \"x86_64/t\" nic {{ segment = \"s\" }}\n share {{ host = \"{host}\" guest = \
                 \"/mnt/h\" }} }}\n}}"
            );
            let f = load_lab_source(&src, "<test>", root.path()).expect("source should parse");
            validate(&f, &Permissive)
                .into_iter()
                .map(|i| i.message)
                .collect()
        };
        assert!(crate::paths::home().is_dir(), "the test needs a home");
        let es = share_errs("~");
        assert!(
            !es.iter().any(|m| m.contains("is not a directory")),
            "{es:#?}"
        );

        // The other way round: a directory under `<root>/~` does not stand in
        // for one the home directory lacks.
        let name = format!(
            "vmlab-card-977-{}",
            root.path().file_name().unwrap().to_string_lossy()
        );
        assert!(!crate::paths::home().join(&name).exists());
        std::fs::create_dir_all(root.path().join("~").join(&name)).unwrap();
        let es = share_errs(&format!("~/{name}"));
        assert!(
            es.iter().any(|m| m.contains("is not a directory")),
            "{es:#?}"
        );
    }

    /// Review config-2 F24: a share's `guest` is where the guest mounts it, so
    /// it is an absolute path for the guest's family, as a playbook's
    /// `guest_dir` and `workspace_guest` are. A relative one would be made
    /// under the agent's working directory. On Windows a drive letter is the
    /// other form (`net use S:`).
    #[test]
    fn a_share_guest_path_is_absolute_for_the_family() {
        let share_errs = |guest: &str, profile: &str| {
            errs(&format!(
                r#"import <vmlab.wcl>
lab "l" {{
  segment "s" {{ }}
  vm "a" {{ template = "x86_64/t" {profile} nic {{ segment = "s" }}
    share {{ host = "/usr" guest = "{guest}" name = "n" }} }}
}}"#
            ))
        };
        let linux = r#"profile = "linux""#;
        let windows = r#"profile = "windows-11""#;
        for profile in [r#"profile = "windows-xp""#, r#"profile = "windows-legacy""#] {
            for guest in [r"C:\\share", "C:/share"] {
                let es = share_errs(guest, profile);
                assert_eq!(es.len(), 1, "{guest:?} with {profile:?} → {es:#?}");
                assert!(es[0].contains("must be a drive letter"), "{es:#?}");
            }
            for guest in ["Z:", r"z:\\"] {
                let es = share_errs(guest, profile);
                assert!(es.is_empty(), "{guest:?} with {profile:?} → {es:#?}");
            }
        }
        for (guest, profile) in [
            ("mnt/src", linux),
            ("", linux),
            ("S:", linux),
            ("/mnt/x", windows),
            ("data", windows),
            ("", windows),
            ("mnt/src", ""),
            ("", ""),
        ] {
            let es = share_errs(guest, profile);
            assert_eq!(es.len(), 1, "{guest:?} with {profile:?} → {es:#?}");
            assert!(es[0].contains("share guest path"), "{es:#?}");
        }
        for (guest, profile) in [
            ("/mnt/x", linux),
            ("S:", windows),
            (r"S:\\", windows),
            (r"C:\\data", windows),
            ("C:/data", windows),
            ("/mnt/x", ""),
            ("S:", ""),
            (r"C:\\data", ""),
        ] {
            let es = share_errs(guest, profile);
            assert!(es.is_empty(), "{guest:?} with {profile:?} → {es:#?}");
        }
    }

    /// Review dev-machines F1 (card 690): a workspace is held to what a share
    /// is held to (§7.5). The syncer copies host files into the guest and
    /// writes guest changes back, so a workspace that holds the lab's state
    /// directory, or lies inside it, hands a guest `state.json`, the sync
    /// ledgers and other machines' SMB credentials. `workspace = "."` in a
    /// lab root is the common spelling of it.
    #[test]
    fn a_dev_workspace_over_the_lab_state_is_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("lab/.vmlab/smb")).unwrap();
        std::fs::create_dir_all(root.path().join("lab/src")).unwrap();
        // A link into the state directory is the state directory.
        std::os::unix::fs::symlink(".vmlab", root.path().join("lab/link")).unwrap();
        let lab_root = root.path().join("lab");
        let dev_errs = |workspace: &str| -> Vec<String> {
            let src = format!(
                "import <vmlab.wcl>\nlab \"l\" {{\n@dev(workspace = \"{workspace}\") vm \"dev01\" \
                 {{ template = \"x86_64/t\" }}\n}}"
            );
            let f = load_lab_source(&src, "<test>", &lab_root).expect("source should parse");
            validate(&f, &Permissive)
                .into_iter()
                .map(|i| i.message)
                .collect()
        };
        let parent = root.path().display().to_string();
        for workspace in [".", "..", parent.as_str(), ".vmlab", ".vmlab/smb", "link"] {
            let es = dev_errs(workspace);
            assert!(
                es.iter()
                    .any(|m| m.contains("@dev workspace") && m.contains("state directory")),
                "{workspace} → {es:#?}"
            );
        }
        // N10: these paths reach directories that do not overlap state.
        let outside = root.path().join("lab-other");
        std::fs::create_dir(&outside).unwrap();
        std::fs::create_dir(lab_root.join("~")).unwrap();
        std::os::unix::fs::symlink(&outside, lab_root.join("escape")).unwrap();
        std::os::unix::fs::symlink("src", lab_root.join("alias")).unwrap();
        for workspace in [
            outside.to_str().unwrap(),
            "../lab-other",
            "escape",
            "~",
            "src/../src",
        ] {
            let es = dev_errs(workspace);
            assert!(
                es.iter().any(|m| m.contains("below the lab root")),
                "{workspace} → {es:#?}"
            );
        }
        for workspace in ["src", "./src", "alias"] {
            let es = dev_errs(workspace);
            assert!(es.is_empty(), "{workspace} → {es:#?}");
        }
    }

    /// Review F12 (config): an explicit share name becomes an `smb.conf`
    /// section header, so it is held to a plain share name. `global` would
    /// rewrite the server's settings, and `]` or a line break writes a
    /// directive of its own.
    #[test]
    fn an_explicit_share_name_is_a_plain_share_name() {
        let share_errs = |name: &str| {
            errs(&format!(
                r#"import <vmlab.wcl>
lab "l" {{
  segment "s" {{ }}
  vm "a" {{ template = "x86_64/t" nic {{ segment = "s" }}
    share {{ host = "/usr" guest = "/mnt/x" name = "{name}" }} }}
}}"#
            ))
        };
        for bad in ["global", "Homes", "IPC$", "a]b", "a\\nb"] {
            let es = share_errs(bad);
            assert!(
                es.iter().any(|m| m.contains("share name")),
                "{bad} → {es:#?}"
            );
        }
        for good in ["src", "Data-2", "my.share"] {
            let es = share_errs(good);
            assert!(es.is_empty(), "{good} → {es:#?}");
        }
    }

    /// Everything else about `@dev` is legal: any number of dev machines,
    /// none or one declaring the default, and a bare `@dev` on either kind.
    #[test]
    fn dev_machines_are_otherwise_unconstrained() {
        for lab_src in [
            r#"@dev vm "dev01" { template = "x86_64/t" }"#,
            r#"@dev vm "dev01" { template = "x86_64/t" }
               @dev container "buildbox" { image = "sdk:9.0" }"#,
            r#"@dev(default = true) vm "dev01" { template = "x86_64/t" }
               @dev container "buildbox" { image = "sdk:9.0" }"#,
        ] {
            let es = errs(&format!("import <vmlab.wcl>\nlab \"l\" {{\n{lab_src}\n}}"));
            assert!(es.is_empty(), "{lab_src} → {es:#?}");
        }
    }

    #[test]
    fn machine_gateway_is_unique_static_and_disables_segment_nat() {
        let valid = r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "router" {
    template = "x86_64/t"
    nic { segment = "s" ip = "10.1.1.1" gateway = true }
    nic { nat = true }
  }
}"#;
        assert!(errs(valid).is_empty(), "valid machine gateway was rejected");

        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "s" ip = "10.1.1.1" gateway = true } }
  container "b" { image = "alpine" nic { segment = "s" ip = "10.1.1.1" gateway = true } }
}"#,
            "more than one gateway",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" nat = true }
  vm "a" { template = "x86_64/t" nic { segment = "s" ip = "10.1.1.1" gateway = true } }
}"#,
            "built-in `nat` must be disabled",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "s" gateway = true } }
}"#,
            "needs a static `ip`",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "s" ip = "10.1.1.10" gateway = true } }
}"#,
            "must use the segment router address 10.1.1.1",
        );
    }

    #[test]
    fn dependency_cycle() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on = ["b"] }
  vm "b" { template = "x86_64/t" depends_on = ["a"] }
}"#,
            "dependency cycle",
        );
    }

    #[test]
    fn depends_on_provision_cycle_reports_the_whole_path() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on_provision = ["b"] }
  vm "b" { template = "x86_64/t" depends_on_provision = ["c"] }
  container "c" { image = "nginx" depends_on_provision = ["a"] }
}"#,
            "dependency cycle in depends_on_provision: a -> b -> c -> a",
        );
    }

    #[test]
    fn depends_on_cycle_names_its_key() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on = ["b"] }
  vm "b" { template = "x86_64/t" depends_on = ["a"] }
}"#,
            "dependency cycle in depends_on: a -> b -> a",
        );
    }

    /// The two keys are separate graphs: `a` starts after `b`, and `b`
    /// provisions after `a`. Starting never waits for provisioning, so the
    /// loop cannot deadlock (§5.1).
    #[test]
    fn a_loop_across_the_two_keys_is_allowed() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on = ["b"] }
  vm "b" { template = "x86_64/t" depends_on_provision = ["a"] }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    #[test]
    fn ordering_keys_name_declared_machines() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on = ["ghost"] }
  container "c" { image = "nginx" depends_on_provision = ["phantom"] }
}"#,
        );
        for needle in [
            "vm \"a\" depends_on names undefined vm/container \"ghost\"",
            "container \"c\" depends_on_provision names undefined vm/container \"phantom\"",
        ] {
            assert!(
                es.iter().any(|m| m.contains(needle)),
                "missing {needle} in {es:#?}"
            );
        }
    }

    #[test]
    fn a_machine_cannot_name_itself_in_either_key() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on = ["a"] }
  container "c" { image = "nginx" depends_on_provision = ["c"] }
}"#,
        );
        for needle in [
            "vm \"a\" names itself in depends_on",
            "container \"c\" names itself in depends_on_provision",
        ] {
            assert!(
                es.iter().any(|m| m.contains(needle)),
                "missing {needle} in {es:#?}"
            );
        }
        assert!(
            !es.iter().any(|m| m.contains("cycle")),
            "a self-reference is said once, not again as a cycle: {es:#?}"
        );
    }

    #[test]
    fn scratch_requirements() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "scratch" } }"#,
        );
        for needle in ["`arch`", "`profile`", "`disk`"] {
            assert!(
                es.iter().any(|m| m.contains(needle)),
                "missing {needle} in {es:#?}"
            );
        }
    }

    #[test]
    fn missing_template_in_store() {
        struct NoTemplates;
        impl ValidationContext for NoTemplates {
            fn template_meta(&self, _: &str, _: &str, _: Option<&str>) -> Option<TemplateMeta> {
                None
            }
            fn profile(&self, name: &str) -> Option<Profile> {
                Some(Profile {
                    name: name.to_string(),
                    ..Profile::default()
                })
            }
            fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
                Ok(())
            }
            fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
                Ok(())
            }
        }
        let f = lab("import <vmlab.wcl>\nlab \"l\" { vm \"a\" { template = \"x86_64/win\" } }");
        let es = validate(&f, &NoTemplates);
        assert!(
            es.iter()
                .any(|i| i.message.contains("not in the template store"))
        );
    }

    #[test]
    fn nat_and_segment_conflict() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { }
  vm "a" { template = "x86_64/t" nic { segment = "s" nat = true } }
}"#,
            "pick one",
        );
    }

    #[test]
    fn missing_script() {
        assert_err(
            "import <vmlab.wcl>\nlab \"l\" { vm \"a\" { template = \"x86_64/t\"\n  provision \"no/such/script.jrh\" { } } }",
            "does not exist",
        );
    }

    #[test]
    fn shares_need_nics() {
        // Default transport is `auto`, which can still land on SMB at VM start.
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" share { host = "." guest = "/mnt/x" } }
}"#,
            "no NICs",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t"
    share { host = "." guest = "/mnt/x" transport = "smb" } }
}"#,
            "no NICs",
        );
    }

    /// A share's host directory may not hold the lab's state directory, or
    /// lie inside it: the guest would reach `.vmlab/smb/smb.conf`, which
    /// `smbd` reads again when it changes, and every machine's disks
    /// (docs/reviews/smb.md F1). The transport does not matter — `auto` can
    /// land on SMB, and a virtiofs guest writes the same files.
    #[test]
    fn a_share_over_the_lab_state_directory_is_refused() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { }
  vm "a" { template = "x86_64/t" nic { segment = "s" }
    share { host = "." guest = "/mnt/x" transport = "smb" } }
}"#,
            "state directory",
        );

        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("lab/.vmlab/smb")).unwrap();
        std::fs::create_dir_all(root.path().join("lab/src")).unwrap();
        // A link into the state directory is the state directory.
        std::os::unix::fs::symlink(".vmlab", root.path().join("lab/link")).unwrap();
        let lab_root = root.path().join("lab");
        let share_errs = |block: &str| -> Vec<String> {
            let src = format!(
                r#"import <vmlab.wcl>
lab "l" {{
  segment "s" {{ }}
  {block}
}}"#
            );
            let f = load_lab_source(&src, "<test>", &lab_root).expect("source should parse");
            validate(&f, &Permissive)
                .into_iter()
                .map(|i| i.message)
                .collect()
        };
        let vm = |host: &str, transport: &str| {
            format!(
                r#"vm "a" {{ template = "x86_64/t" nic {{ segment = "s" }}
    share {{ host = "{host}" guest = "/mnt/x" transport = "{transport}" }} }}"#
            )
        };
        let parent = root.path().display().to_string();
        for host in [".", "..", parent.as_str(), ".vmlab", ".vmlab/smb", "link"] {
            for transport in ["smb", "auto", "virtiofs"] {
                let es = share_errs(&vm(host, transport));
                assert!(
                    es.iter().any(|m| m.contains("state directory")),
                    "{host} over {transport} → {es:#?}"
                );
            }
            let es = share_errs(&format!(
                r#"container "c" {{ image = "nginx" nic {{ segment = "s" }}
    volume {{ host = "{host}" target = "/data" }} }}"#
            ));
            assert!(
                es.iter().any(|m| m.contains("state directory")),
                "volume {host} → {es:#?}"
            );
        }
        // A directory beside the state directory is what a share is for, and
        // a named volume lives under the state directory by vmlab's own hand.
        for transport in ["smb", "auto", "virtiofs"] {
            let es = share_errs(&vm("src", transport));
            assert!(es.is_empty(), "src over {transport} → {es:#?}");
        }
        let es = share_errs(
            r#"container "c" { image = "nginx" nic { segment = "s" }
    volume { host = "src" target = "/data" }
    volume { name = "data" target = "/named" } }"#,
        );
        assert!(es.is_empty(), "{es:#?}");
    }

    /// docs/reviews/smb-2.md F18: a container volume can ride CIFS, where
    /// Samba expands a `%` in its host path, so validation refuses it as it
    /// refuses one in a VM share's host path, rather than leaving the render
    /// to refuse it at `up` and take every machine's shares down with it.
    #[test]
    fn a_percent_in_a_volume_host_path_is_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("a%Ub")).unwrap();
        let f = load_lab_source(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { }
  container "c" { image = "nginx" nic { segment = "s" }
    volume { host = "a%Ub" target = "/data" } }
}"#,
            "<test>",
            root.path(),
        )
        .expect("source should parse");
        let es: Vec<String> = validate(&f, &Permissive)
            .into_iter()
            .map(|i| i.message)
            .collect();
        assert!(
            es.iter()
                .any(|m| m.starts_with("volume ") && m.contains("contains %")),
            "{es:#?}"
        );
    }

    #[test]
    fn virtiofs_shares_do_not_need_nics() {
        // vhost-user-fs is a local device — no segment involved (PRD §7.5).
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t"
    share { host = "." guest = "/mnt/x" transport = "virtiofs" } }
}"#,
        );
        assert!(
            !es.iter().any(|m| m.contains("no NICs")),
            "virtiofs share should not require a NIC, got: {es:#?}"
        );
    }

    /// A context whose host declares this brief's GPUs over a fake sysfs
    /// tree, so `gpu {}` is checked by the same pick and resolution `up`
    /// runs.
    struct FakeGpus(crate::qemu::hostgpu::Sysfs, crate::config::host::HostConfig);
    impl ValidationContext for FakeGpus {
        fn template_meta(&self, a: &str, n: &str, v: Option<&str>) -> Option<TemplateMeta> {
            Permissive.template_meta(a, n, v)
        }
        fn profile(&self, name: &str) -> Option<Profile> {
            Permissive.profile(name)
        }
        fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
            Ok(())
        }
        fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
            Ok(())
        }
        fn check_host_gpu(
            &self,
            gpu: &Gpu,
            arch: Option<&str>,
            hypervisor: HypervisorKind,
        ) -> Result<(), String> {
            crate::qemu::hostgpu::render_plan(
                Some(gpu),
                arch,
                &self.1,
                &self.0,
                Path::new("/data"),
                hypervisor,
            )
            .map(|_| ())
            .map_err(|e| format!("{e:#}"))
        }
    }

    fn gpu_errs(gpu: &str) -> Vec<String> {
        let sys = crate::qemu::hostgpu::testing::fake_host();
        let host = crate::config::host::HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1"    { address = "0000:72:00.0" }
gpu "Nvidia1" { address = "0000:01:00.0"  default = true }
gpu "Vfio1"   { address = "0000:03:00.0" }
"#,
            "<host>",
        )
        .unwrap();
        let f = lab(&format!(
            r#"import <vmlab.wcl>
lab "l" {{ vm "a" {{ template = "x86_64/t" gpu {{ {gpu} }} }} }}"#
        ));
        validate(
            &f,
            &FakeGpus(crate::qemu::hostgpu::Sysfs::new(sys.path()), host),
        )
        .into_iter()
        .map(|i| i.message)
        .collect()
    }

    #[test]
    fn gpu_vram_validates_size_and_mode() {
        for size in ["256MiB", "4GiB", "16GiB", "256GiB"] {
            for mode in ["virgl", "vulkan"] {
                assert!(gpu_errs(&format!("mode = \"{mode}\" vram = {size}")).is_empty());
            }
        }
        for size in ["0MiB", "128MiB", "3GiB", "512GiB"] {
            let errors = gpu_errs(&format!("mode = \"vulkan\" vram = {size}"));
            assert!(
                errors
                    .iter()
                    .any(|e| e.contains("power of two") && e.contains("256 GiB")),
                "{errors:?}"
            );
        }
        let errors = gpu_errs("mode = \"passthrough\" host_gpu = \"Vfio1\" vram = 16GiB");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("meaningless for GPU passthrough"))
        );
    }

    /// A declared host GPU passes, and so does a paravirtual name this host
    /// lacks — that warns rather than fails; passthrough refuses one, and a
    /// paravirtual GPU with no render node fails naming it.
    #[test]
    fn a_gpu_host_gpu_is_checked_against_this_hosts_gpus() {
        assert!(gpu_errs(r#"mode = "vulkan" host_gpu = "amd1""#).is_empty());
        assert!(gpu_errs(r#"mode = "vulkan""#).is_empty());
        assert!(gpu_errs(r#"mode = "virgl" host_gpu = "Nope""#).is_empty());
        let es = gpu_errs(r#"mode = "passthrough" host_gpu = "Nope""#);
        assert!(
            es.len() == 1 && es[0].contains("`Nope` is not declared on this host"),
            "{es:#?}"
        );
        let es = gpu_errs(r#"mode = "virgl" host_gpu = "Vfio1""#);
        assert!(
            es.len() == 1
                && es[0].contains("host GPU `Vfio1`")
                && es[0].contains("no DRM render node"),
            "{es:#?}"
        );
        // passthrough's device is bound to vfio and has no render node.
        assert!(gpu_errs(r#"mode = "passthrough" host_gpu = "Vfio1""#).is_empty());
        let es = gpu_errs(r#"mode = "vulkan" host_gpu = """#);
        assert!(es.len() == 1 && es[0].contains("empty string"), "{es:#?}");
    }

    #[test]
    fn virtual_display_validates_memory_and_mode() {
        for (body, kind, expected) in [
            (
                r#"mode = "virgl" virtual_display = true"#,
                HypervisorKind::Vmlab,
                "passthrough",
            ),
            (
                r#"mode = "vulkan" virtual_display = true"#,
                HypervisorKind::Vmlab,
                "passthrough",
            ),
            (
                r#"mode = "passthrough" virtual_display_memory = 128MiB"#,
                HypervisorKind::Vmlab,
                "requires virtual_display",
            ),
            (
                r#"mode = "passthrough" virtual_display = true virtual_display_memory = 64MiB"#,
                HypervisorKind::Vmlab,
                "power of two",
            ),
            (
                r#"mode = "passthrough" virtual_display = true virtual_display_memory = 192MiB"#,
                HypervisorKind::Vmlab,
                "power of two",
            ),
        ] {
            let file = lab(&format!(
                r#"import <vmlab.wcl> lab "l" {{ vm "a" {{ template = "x86_64/t" gpu {{ {body} }} }} }}"#
            ));
            let mut issues = Vec::new();
            check_gpu(
                "test VM",
                file.lab.vms[0].gpu.as_ref().unwrap(),
                Some("x86_64"),
                kind,
                &Permissive,
                &mut issues,
            );
            assert!(
                issues.iter().any(|issue| issue.message.contains(expected)),
                "{body}: {issues:?}"
            );
        }
        let file = lab(
            r#"import <vmlab.wcl> lab "l" { vm "a" { template = "x86_64/t" gpu { mode = "passthrough" virtual_display = true virtual_display_memory = 256MiB } } }"#,
        );
        let gpu = file.lab.vms[0].gpu.as_ref().unwrap();
        let mut issues = Vec::new();
        check_gpu(
            "test VM",
            gpu,
            Some("x86_64"),
            HypervisorKind::Vmlab,
            &Permissive,
            &mut issues,
        );
        check_virtual_display_family(gpu, Some(GuestOs::Windows), &mut issues);
        assert!(issues.is_empty(), "{issues:?}");
        check_virtual_display_family(gpu, Some(GuestOs::Linux), &mut issues);
        assert!(issues.iter().any(|i| i.message.contains("Windows")));
    }

    /// A template's build-VM `gpu {}` and a variant's are checked against
    /// this host's GPUs exactly as a lab VM's (PRD §6.1), each issue naming
    /// the block it sits in: passthrough of a GPU this host lacks is refused
    /// for a build as for a lab, an empty `host_gpu` likewise, and a
    /// paravirtual name the host lacks passes — it warns at the build.
    #[test]
    fn a_templates_build_gpu_is_checked_against_this_hosts_gpus() {
        let sys = crate::qemu::hostgpu::testing::fake_host();
        let host = crate::config::host::HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1"    { address = "0000:72:00.0" }
gpu "Nvidia1" { address = "0000:01:00.0"  default = true }
"#,
            "<host>",
        )
        .unwrap();
        let errs = |template_gpu: &str, variant_gpu: &str| -> Vec<String> {
            let f = lab(&format!(
                r#"import <vmlab.wcl>
lab "l" {{ }}
template "t" {{
  arch = "x86_64"  version = "1"  disk = 1GiB
  source "scratch" {{ }}
  gpu {{ {template_gpu} }}
  variant "win3d" {{ gpu {{ {variant_gpu} }} }}
}}"#
            ));
            validate(
                &f,
                &FakeGpus(crate::qemu::hostgpu::Sysfs::new(sys.path()), host.clone()),
            )
            .into_iter()
            .map(|i| i.message)
            .collect()
        };
        assert!(errs(r#"mode = "virgl""#, r#"mode = "vulkan" host_gpu = "amd1""#).is_empty());
        assert!(errs(r#"mode = "vulkan" host_gpu = "Nope""#, r#"mode = "virgl""#).is_empty());
        let es = errs(
            r#"mode = "passthrough" host_gpu = "Nope""#,
            r#"mode = "vulkan" host_gpu = """#,
        );
        assert_eq!(es.len(), 2, "{es:#?}");
        assert!(
            es[0].starts_with("template \"t\": ")
                && es[0].contains("`Nope` is not declared on this host"),
            "{es:#?}"
        );
        assert!(
            es[1].starts_with("template \"t\" variant \"win3d\": ")
                && es[1].contains("empty string"),
            "{es:#?}"
        );
    }

    #[test]
    fn custom_windows_family_checks_inherited_logins_and_workspace_paths() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("desk.wcl"),
            r#"import <vmlab-profile.wcl>
profile "desk" { family = "windows" }"#,
        )
        .unwrap();
        let mut ctx = Hardware::with_meta(TemplateMeta {
            profile: Some("desk".into()),
            ..blank_meta("x86_64", "t", None)
        });
        ctx.profiles = crate::profiles::ProfileSet::load(dir.path()).unwrap();
        let file = lab(r#"import <vmlab.wcl>
lab "l" {
  @dev(workspace_guest = "/src")
  vm "a" { template = "x86_64/t" login "dev" { user = "dev" } }
}"#);
        let errors = validate(&file, &ctx);
        for expected in ["has no `password`", "absolute drive-letter path"] {
            assert!(
                errors.iter().any(|i| i.message.contains(expected)),
                "{errors:#?}"
            );
        }
        let hw = vm_hardware(&file.lab.vms[0], &ctx).unwrap().unwrap();
        assert_eq!(hw.guest_os, GuestOs::Windows);
    }

    #[test]
    fn macos_variant_checks_both_login_and_cpu_without_an_smc() {
        let mut meta = variant_meta();
        meta.variants[0].profile = Some("macos-15".into());
        let mut ctx = Hardware::with_meta(meta);
        ctx.profiles = crate::profiles::ProfileSet::of([Profile {
            name: "macos-15".into(),
            ..Profile::default()
        }]);
        let errors = hw_errs(
            &ctx,
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t#standard"
  login "dev" { user = "dev" elevated = true }
} }"#,
        );
        for expected in ["declares `elevated`", "macos profile's cpu_model only"] {
            assert!(errors.iter().any(|m| m.contains(expected)), "{errors:#?}");
        }
    }

    /// §19.2's first rule: the Windows agent is LocalSystem and mints the
    /// logon with a credential, so a passwordless `login` on a Windows-family
    /// profile has no route to the account at all.
    #[test]
    fn a_windows_login_needs_a_password() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-server"
  login "dev" { user = "PROBE\\dev" } } }"#,
            "login \"dev\" has no `password`",
        );
        // The family resolves through §5.2, so a lab that names its profile
        // only on the template is judged the same way.
        let from_template = Hardware::with_meta(TemplateMeta {
            profile: Some("windows-11".into()),
            ..blank_meta("x86_64", "t", None)
        });
        assert!(
            hw_errs(
                &from_template,
                r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" login "dev" { user = "dev" } } }"#,
            )
            .iter()
            .any(|m| m.contains("has no `password`")),
            "the template's profile decides the family too"
        );
        // A password makes it legal, and nothing else about the login does.
        assert!(
            errs(
                r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "windows-server"
  login "dev" { user = "PROBE\\dev" password = "vmlab123!" } } }"#
            )
            .is_empty(),
            "a declared secret is all the rule wants"
        );
    }

    /// §19.2's second rule. Elevation selects a Windows linked token; on Linux
    /// root is root, so the field could only be read nowhere.
    #[test]
    fn elevated_is_windows_only() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "linux-modern"
  login "dev" { user = "dev" elevated = false } } }"#,
            "declares `elevated`, which is Windows-only",
        );
        // A container's guest is Linux whatever profile it names — the
        // `container` profile is micro-VM size, not a guest OS.
        assert_err(
            r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx:1" profile = "container"
  login "dev" { user = "dev" elevated = true } } }"#,
            "container \"c\": login \"dev\" declares `elevated`",
        );
        // Its absence is not the error — a Linux login without the field is
        // ordinary, and needs no password either.
        assert!(
            errs(
                r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "linux-modern"
  login "dev" { user = "dev" } } }"#
            )
            .is_empty(),
            "a plain Linux login is legal"
        );
    }

    /// §19.2's third rule, which names both offenders — the point of the
    /// message is to show the author the pair they have to choose between.
    #[test]
    fn one_machine_has_one_default_login() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "linux-modern"
  login "dev"   { user = "dev"   default = true }
  login "admin" { user = "admin" default = true } } }"#,
        );
        let named = es
            .iter()
            .find(|m| m.contains("default = true"))
            .unwrap_or_else(|| panic!("expected a duplicate-default error, got: {es:#?}"));
        assert!(named.contains("\"dev\""), "{named}");
        assert!(named.contains("\"admin\""), "{named}");
        // One `default = true` among several is the ordinary case.
        assert!(
            errs(
                r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "linux-modern"
  login "dev"   { user = "dev" default = true }
  login "admin" { user = "admin" } } }"#
            )
            .is_empty()
        );
    }

    /// Autologon is Windows-only, and only on the machine's default login.
    #[test]
    fn autologon_is_on_a_windows_machines_default_login_only() {
        let lab = |profile: &str, logins: &str| {
            format!(
                "import <vmlab.wcl>\nlab \"l\" {{ vm \"a\" {{ template = \"x86_64/t\" \
                 profile = \"{profile}\"\n{logins} }} }}"
            )
        };
        assert!(
            errs(&lab(
                "windows-11",
                r#"login "dev" { user = "dev" password = "pw" autologon = true }"#
            ))
            .is_empty(),
            "a lone Windows login is the default"
        );
        assert!(
            errs(&lab(
                "windows-11",
                r#"login "dev" { user = "dev" password = "pw" default = true autologon = true }
                   login "admin" { user = "admin" password = "pw" }"#
            ))
            .is_empty()
        );
        let es = errs(&lab(
            "windows-11",
            r#"login "dev" { user = "dev" password = "pw" default = true }
               login "admin" { user = "admin" password = "pw" autologon = true }"#,
        ));
        assert!(
            es.iter().any(|m| m.contains(
                "login \"admin\" declares `autologon` but is not the machine's default login"
            )),
            "{es:#?}"
        );
        let es = errs(&lab(
            "linux-modern",
            r#"login "dev" { user = "dev" autologon = true }"#,
        ));
        assert!(
            es.iter()
                .any(|m| m.contains("`autologon`, which is Windows-only")),
            "{es:#?}"
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {}
template "t" { arch = "x86_64" version = "1" profile = "windows-11" source "scratch" {}
  login "dev" { user = "dev" password = "pw" autologon = true }
}"#,
            "a template login is never one",
        );
    }

    #[test]
    fn login_user_must_name_an_account() {
        for user in ["", "   ", "-l", " -admin", r"dev\nname"] {
            assert_err(
                &format!(
                    r#"import <vmlab.wcl>
lab "l" {{
  vm "test" {{ template = "x86_64/t" profile = "linux-modern"
    login "dev" {{ user = "{user}" }}
  }}
}}"#
                ),
                "needs a nonblank `user`",
            );
        }
    }

    #[test]
    fn template_logins_use_the_same_validation_as_machine_logins() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {}
template "t" { arch = "x86_64" version = "1" profile = "windows-11" source "scratch" {}
  login "dev" { user = "dev" }
}"#,
            "login \"dev\" has no `password`",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {}
template "t" { arch = "x86_64" version = "1" profile = "linux-modern" source "scratch" {}
  login "dev" { user = "dev" elevated = false }
}"#,
            "login \"dev\" declares `elevated`",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {}
template "t" { arch = "x86_64" version = "1" profile = "linux-modern" source "scratch" {}
  login "dev" { user = "dev" }
  login "dev" { user = "other" }
}"#,
            "duplicate login \"dev\"",
        );
    }

    #[test]
    fn layered_template_login_validation_uses_the_effective_source_profile() {
        let mut meta = blank_meta("x86_64", "t", None);
        meta.profile = Some("windows-11".into());
        let ctx = Hardware::with_meta(meta);
        let source = r#"import <vmlab.wcl>
lab "l" {}
template "child" { arch = "x86_64" version = "1"
  source "template" { from = "x86_64/t" }
  login "dev" { user = "dev" }
}"#;
        let errors = validate(&lab(source), &ctx);
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("login \"dev\" has no `password`")),
            "{errors:#?}"
        );
        let linux = source.replace(
            "version = \"1\"",
            "version = \"1\" profile = \"linux-modern\"",
        );
        assert!(validate(&lab(&linux), &ctx).is_empty());

        let mut meta = variant_meta();
        meta.profile = Some("windows-11".into());
        meta.variants[0].profile = Some("linux-modern".into());
        let ctx = Hardware::with_meta(meta);
        let variant = source.replace("x86_64/t\"", "x86_64/t#standard\"");
        assert!(validate(&lab(&variant), &ctx).is_empty());
        let elevated = variant.replace("user = \"dev\"", "user = \"dev\" elevated = false");
        let errors = validate(&lab(&elevated), &ctx);
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("declares `elevated`")),
            "{errors:#?}"
        );
    }

    /// The label is what `--user` and `as_login` select a login by, so two
    /// of them on one machine name an identity nothing can address.
    #[test]
    fn login_labels_are_unique_per_machine() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "linux-modern"
  login "dev" { user = "dev" }
  login "dev" { user = "root" } } }"#,
            "duplicate login \"dev\"",
        );
    }

    /// Both family rules are claims about a *known* family. A profile that
    /// names none — `custom`, or a registry template whose profile is not
    /// knowable until it is pulled — is left to fail loudly at logon time
    /// (§19.2) rather than rejected here on a guess.
    #[test]
    fn an_unclassifiable_profile_triggers_neither_family_rule() {
        for profile in ["profile = \"custom\"", ""] {
            let src = format!(
                r#"import <vmlab.wcl>
lab "l" {{ vm "a" {{ template = "x86_64/t" {profile}
  login "dev" {{ user = "dev" elevated = true }} }} }}"#
            );
            assert!(
                errs(&src).is_empty(),
                "{profile:?} classifies no family, so neither rule may fire: {:#?}",
                errs(&src)
            );
        }
    }

    /// Extract-stage share issues: bad transport values and the
    /// smb1/virtiofs conflict surface at parse, not validation.
    #[test]
    fn share_transport_parses_and_rejects_conflicts() {
        let parse_err = |src: &str| {
            load_lab_source(src, "<test>", &std::env::temp_dir())
                .expect_err("source should be rejected")
                .issues
                .iter()
                .map(|i| i.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        };
        let err = parse_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    nic { nat = true }
    share { host = "." guest = "/mnt/x" transport = "nfs" }
  }
}"#,
        );
        assert!(
            err.contains("`transport` must be one of auto, virtiofs, smb, got `nfs`"),
            "{err}"
        );
        let err = parse_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    nic { nat = true }
    share { host = "." guest = "/mnt/x" smb1 = true transport = "virtiofs" }
  }
}"#,
        );
        assert!(err.contains("conflicts"), "{err}");
    }

    #[test]
    fn unknown_event() {
        assert_err(
            "import <vmlab.wcl>\nlab \"l\" { vm \"a\" { template = \"x86_64/t\" }\n  on \"vm.exploded\" { run = \"x.jrh\" } }",
            "unknown event",
        );
    }

    #[test]
    fn container_vm_name_collision() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" }
  container "a" { image = "nginx:1.27" }
}"#,
            "share one namespace",
        );
    }

    #[test]
    fn names_that_differ_only_in_case_are_duplicates() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "Web" { template = "x86_64/t" }
  container "web" { image = "nginx:1.27" }
}"#,
            "duplicate name \"web\"",
        );
    }

    #[test]
    fn segment_names_that_differ_only_in_case_are_duplicates() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "Web" {}
  segment "web" {}
}"#,
            "duplicate segment \"web\"",
        );
    }

    #[test]
    fn container_cross_kind_cycle() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" depends_on = ["c"] }
  container "c" { image = "nginx" depends_on = ["a"] }
}"#,
            "dependency cycle",
        );
    }

    #[test]
    fn container_deps_resolve_across_kinds() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" depends_on = ["c"] nic { segment = "s" } }
  container "c" { image = "nginx:1.27" nic { segment = "s" ip = "10.1.1.20" } }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    #[test]
    fn forward_to_container_resolves() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { forward { host_port = 18080 to = "c:80" } }
  container "c" { image = "nginx" nic { segment = "s" } }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    #[test]
    fn container_port_collides_with_forward() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { forward { host_port = 18080 to = "c:80" } }
  vm "v" { template = "x86_64/t" nic { segment = "s" } }
  container "c" { image = "nginx" nic { segment = "s" } port { host = 18080 container = 80 } }
}"#,
            "duplicate forward host port",
        );
    }

    /// Omitted host ports are picked at install time, so any number of them
    /// sit beside each other and beside a declared one.
    #[test]
    fn auto_host_ports_never_duplicate() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" {
    forward { to = "c:80" }
    forward { to = "c:81" }
    forward { host_port = 18080 to = "c:82" }
  }
  container "c" { image = "nginx" nic { segment = "s" }
    port { container = 80 }
    port { container = 81 }
  }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    /// A declared port still collides with another declared one when auto
    /// ports sit between them.
    #[test]
    fn fixed_host_ports_still_duplicate_among_auto_ones() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" {
    forward { host_port = 18080 to = "c:80" }
    forward { to = "c:81" }
  }
  container "c" { image = "nginx" nic { segment = "s" }
    port { container = 80 }
    port { host = 18080 container = 82 }
  }
}"#,
            "duplicate forward host port",
        );
    }

    /// Two explicit addresses share a port; an address and every interface
    /// do not, nor does one address twice (§9.8).
    #[test]
    fn distinct_bind_addresses_share_a_host_port() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" {
    forward { bind = "127.0.0.1" host_port = 18080 to = "c:80" }
  }
  container "c" { image = "nginx" nic { segment = "s" }
    port { bind = "127.0.0.2" host = 18080 container = 80 }
  }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { forward { host_port = 18080 to = "c:80" } }
  container "c" { image = "nginx" nic { segment = "s" }
    port { bind = "127.0.0.2" host = 18080 container = 80 }
  }
}"#,
        );
        assert!(
            es.is_empty(),
            "implicit loopback must not collide with 127.0.0.2: {es:#?}"
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" {
    forward { bind = "127.0.0.1" host_port = 18080 to = "c:80" }
    forward { host_port = 18080 to = "c:81" }
  }
  container "c" { image = "nginx" nic { segment = "s" } }
}"#,
            "duplicate forward host_port 18080",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { forward { bind = "127.0.0.1" host_port = 18080 to = "c:80" } }
  container "c" { image = "nginx" nic { segment = "s" }
    port { bind = "127.0.0.1" host = 18080 container = 80 }
  }
}"#,
            "duplicate forward host port 18080",
        );
    }

    /// `bind` is an IPv4 literal: a hostname or an IPv6 address is refused,
    /// naming the block and the value.
    #[test]
    fn a_bind_that_is_not_an_ipv4_literal_is_refused() {
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { forward { bind = "localhost" host_port = 18080 to = "c:80" } }
  container "c" { image = "nginx" nic { segment = "s" } }
}"#,
            "forward {}: bind \"localhost\" is not an IPv4 address literal",
        );
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" {}
  container "c" { image = "nginx" nic { segment = "s" }
    port { bind = "::1" host = 18080 container = 80 }
  }
}"#,
            "port {}: bind \"::1\" is not an IPv4 address literal",
        );
    }

    #[test]
    fn container_ports_need_nics() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx" port { host = 18080 container = 80 } }
}"#,
            "no NICs",
        );
    }

    #[test]
    fn airgapped_container_is_valid() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "alpine" command = ["sleep", "infinity"] }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    #[test]
    fn idle_container_rules() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" { container "c" { image = "alpine" mode = :idle } }"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");

        for (extra, expected) in [
            (r#"entrypoint = ["/bin/sh"]"#, "entrypoint"),
            (r#"command = ["sleep", "infinity"]"#, "command"),
            (r#"healthcheck { command = ["true"] }"#, "healthcheck"),
        ] {
            assert_any_err(
                &format!(
                    "import <vmlab.wcl>\nlab \"l\" {{ container \"c\" {{ image = \"alpine\" mode = :idle {extra} }} }}"
                ),
                expected,
            );
        }
    }

    #[test]
    fn container_uniqueness_rejects_duplicate_env_names() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx"
    env { name = "MODE" value = "one" }
    env { name = "MODE" value = "two" }
  }
}"#,
            "duplicate environment variable `MODE`",
        );
    }

    #[test]
    fn container_uniqueness_rejects_duplicate_volume_targets() {
        for target in ["/data", "//data/./", "/tmp/../data"] {
            assert_err(
                &format!(
                    r#"import <vmlab.wcl>
lab "l" {{
  segment "s" {{ }}
  container "c" {{ image = "nginx" nic {{ segment = "s" }}
    volume {{ name = "first" target = "/data" }}
    volume {{ name = "second" target = "{target}" }}
  }}
}}"#
                ),
                "duplicate volume target",
            );
        }
    }

    #[test]
    fn container_uniqueness_reserves_the_root() {
        for target in ["/", "/./", "/data/.."] {
            assert_err(
                &format!(
                    r#"import <vmlab.wcl>
lab "l" {{
  segment "s" {{ }}
  container "c" {{ image = "nginx" nic {{ segment = "s" }}
    volume {{ name = "data" target = "{target}" }}
  }}
}}"#
                ),
                "cannot mount over the container root",
            );
        }
    }

    #[test]
    fn container_uniqueness_is_case_sensitive_and_per_container() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { }
  container "a" { image = "nginx" nic { segment = "s" }
    env { name = "MODE" value = "one" }
    env { name = "mode" value = "two" }
    volume { name = "shared" target = "/data" }
    volume { name = "other" target = "/Data" }
  }
  container "b" { image = "nginx" nic { segment = "s" }
    env { name = "MODE" value = "two" }
    volume { name = "shared" target = "/data" }
  }
}"#,
        );
        assert!(es.is_empty(), "{es:#?}");
    }

    #[test]
    fn container_volumes_need_a_nic_only_for_smb() {
        use HostVirtiofsd::{Absent, Full, WritableOnly};

        let mut host = Hardware::blank();
        for (daemon, read_only, needs_nic) in [
            (Absent, false, true),
            (WritableOnly, false, false),
            (WritableOnly, true, true),
            (Full, true, false),
        ] {
            host.virtiofsd = daemon;
            let file = lab(&format!(
                r#"import <vmlab.wcl>
lab "l" {{
  container "c" {{ image = "alpine" cpus = 1 memory = 512MiB
    volume {{ name = "data" target = "/data" }}
    volume {{ name = "assets" target = "/assets" read_only = {read_only} }}
  }}
}}"#
            ));
            let issues = validate(&file, &host);
            assert_eq!(
                issues.len(),
                usize::from(needs_nic),
                "{daemon:?}: {issues:?}"
            );
            if needs_nic {
                assert!(issues[0].message.contains("SMB volumes"), "{issues:?}");
            }
        }
    }

    #[test]
    fn container_volume_and_env_rules() {
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx" volume { target = "/data" } }
}"#,
            "volume needs",
        );
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx" volume { host = "x" name = "y" target = "/data" } }
}"#,
            "pick one",
        );
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx" volume { name = "data" target = "relative/path" } }
}"#,
            "absolute path",
        );
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx" volume { host = "no/such/dir" target = "/data" } }
}"#,
            "not a directory",
        );
    }

    /// A container's micro-VM size has no defensible default — what it needs
    /// depends on its image — so no layer supplying it is a validation error
    /// rather than a hardcoded guess the container silently OOMs under.
    #[test]
    fn container_without_a_size_layer_is_rejected() {
        let f = lab(r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx" } }"#);
        let es = validate(&f, &Hardware::blank());
        let msgs: Vec<&str> = es.iter().map(|i| i.message.as_str()).collect();
        assert!(
            msgs.iter().any(|m| m.contains("no `cpus`")),
            "expected a missing-hardware issue, got {msgs:?}"
        );
        // The message names both places the value can come from.
        let m = msgs.iter().find(|m| m.contains("no `cpus`")).unwrap();
        assert!(m.contains("declare `cpus`"), "{m}");
        assert!(m.contains("`profile`"), "{m}");
    }

    /// …and a container naming a profile that supplies one is fine, as is
    /// one declaring the values itself.
    #[test]
    fn container_sized_by_profile_or_declaration_validates() {
        for src in [
            r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx" profile = "container" } }"#,
            r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx" cpus = 2 memory = 512MiB } }"#,
        ] {
            let es = validate(&lab(src), &Hardware::blank());
            assert!(es.is_empty(), "{src}\n{es:?}");
        }
    }

    #[test]
    fn container_unknown_profile_is_rejected() {
        let f = lab(r#"import <vmlab.wcl>
lab "l" { container "c" { image = "nginx" profile = "no-such-profile" } }"#);
        let es = validate(&f, &Hardware::blank());
        assert!(
            es.iter().any(|i| i.message.contains("unknown profile")),
            "{es:?}"
        );
    }

    #[test]
    fn container_bad_image() {
        assert_any_err(
            r#"import <vmlab.wcl>
lab "l" { container "c" { image = "UPPER/Case" } }"#,
            "lowercase",
        );
    }

    #[test]
    fn container_events_bindable() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  container "c" { image = "nginx" }
  on "container.crashed" { run = "h.jrh" }
}"#,
        );
        // The handler script does not exist, but the event name must be known.
        assert!(
            !es.iter().any(|m| m.contains("unknown event")),
            "container.crashed should be bindable: {es:#?}"
        );
    }

    #[test]
    fn event_handler_targets_match_event_machine_kind() {
        let source = r#"import <vmlab.wcl>
lab "l" {
  vm "v" { template = "x86_64/t" }
  container "c" { image = "alpine" }
  on "vm.ready" { run = "missing.jrh" targets = ["c"] }
  on "lab.up" { run = "missing.jrh" targets = ["v"] }
}"#;
        let errors = errs(source);
        assert!(
            errors
                .iter()
                .any(|message| message.contains("can target only VMs"))
        );
        assert!(
            errors
                .iter()
                .any(|message| message.contains("lab-wide and cannot declare targets"))
        );
    }

    #[test]
    fn dns_rules_are_checked_at_both_scopes() {
        for rule in [
            r#"sinkhole { pattern = "" }"#,
            r#"record { name = "bad..name" ip = "10.0.0.2" }"#,
            r#"record { name = "bad.*.name" ip = "10.0.0.2" }"#,
        ] {
            let errors = errs(&format!(
                "import <vmlab.wcl>\nlab \"l\" {{ {rule} segment \"s\" {{ {rule} }} }}"
            ));
            assert_eq!(errors.len(), 2, "{rule}: {errors:?}");
            assert_eq!(errors[0], errors[1]);
        }
    }

    #[test]
    fn segment_addresses_are_checked_against_the_declared_network() {
        let errors = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" {
    subnet = "10.1.1.5/24"
    dns { server = "224.0.0.1" }
    route { dest = "10.2.0.0/16" via = "10.3.0.1" }
    route { dest = "10.4.0.0/16" via = "10.1.1.255" }
    redirect { from = "10.1.1.10" to = "0.0.0.0" }
  }
}"#,
        );
        for expected in [
            "host bits set, use 10.1.1.0/24",
            "dns server 224.0.0.1 must be a unicast host address",
            "route via 10.3.0.1",
            "route via 10.1.1.255",
            "redirect target 0.0.0.0",
        ] {
            assert!(errors.iter().any(|e| e.contains(expected)), "{errors:?}");
        }
    }

    #[test]
    fn dns_servers_can_be_reached_by_routing_or_nat() {
        let errors = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "corp" { subnet = "10.77.0.0/24" }
  segment "branch" {
    subnet = "10.60.0.0/24"
    routes_to = ["corp"]
    dns { server = "10.77.0.10" }
  }
  segment "internet" {
    subnet = "10.61.0.0/24"
    nat = true
    dns { server = "1.1.1.1" }
  }
}"#,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn valid_network_rules_allow_wildcards_and_loopback_redirects() {
        let errors = errs(
            r#"import <vmlab.wcl>
lab "l" {
  record { name = "*.Example.org." ip = "10.1.1.2" }
  segment "nat" {
    subnet = "10.1.1.0/24"
    dns { server = "10.1.1.2" }
    route { dest = "10.2.0.0/16" via = "10.1.1.1" }
    redirect { from = "10.1.1.10" to = "127.0.0.1:8080" }
  }
}"#,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn forward_requires_a_nic_on_its_segment() {
        let errors = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { forward { to = "v:80" } forward { to = "c:80" } }
  segment "other" {}
  vm "v" { template = "x86_64/t" nic { segment = "other" } }
  container "c" { image = "nginx" nic { nat = true } }
}"#,
        );
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].contains("forward target \"v\" has no NIC on segment \"s\""));
        assert!(errors[1].contains("forward target \"c\" has no NIC on segment \"s\""));
    }

    #[test]
    fn implicit_nat_conflicts_with_a_declared_nat_segment() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "nat" {}
  container "c" { image = "nginx" nic { nat = true } }
}"#,
            "segment \"nat\" is reserved",
        );
    }

    #[test]
    fn connect_checks_the_peer_without_resolving_it() {
        for host in ["bad host", ":99", "peer:0", "peer:65536", "999.1.1.1"] {
            assert_err(
                &format!(
                    r#"import <vmlab.wcl>
lab "l" {{ segment "s" {{ global = true connect {{ host = "{host}" }} }} }}"#
                ),
                "connect host must be a hostname",
            );
        }
        for host in ["peer", "peer.example:42", "127.0.0.1", "[::1]:13947"] {
            assert!(valid_peer(host), "{host}");
        }
    }

    #[test]
    fn connect_requires_global() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" connect { host = "otherhost:13947" } }
}"#,
            "requires `global = true`",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { global = true connect { host = "" } }
}"#,
            "connect host must not be empty",
        );
        // Global + a host: clean.
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { global = true connect { host = "otherhost:13947" } }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    /// Daemon inter-segment routing is lab-local (§9.6): a global segment is
    /// refused on either side of `routes_to`, by name, as is a segment
    /// routing to itself.
    #[test]
    fn routes_to_is_lab_local() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "a" { routes_to = ["shared"] }
  segment "shared" { global = true }
}"#,
            "segment \"a\" routes_to global segment \"shared\"",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "a" { }
  segment "shared" { global = true routes_to = ["a"] }
}"#,
            "segment \"shared\" is global and declares routes_to",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "a" { routes_to = ["a"] }
}"#,
            "segment \"a\" routes_to itself",
        );
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  segment "a" { routes_to = ["nowhere"] }
}"#,
            "routes_to undeclared segment \"nowhere\"",
        );
        // Two lab-local segments, declared on one side or both: clean.
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "a" { routes_to = ["b"] }
  segment "b" { routes_to = ["a"] }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    #[test]
    fn clean_lab_validates() {
        let es = errs(
            r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "s" ip = "10.1.1.10" } }
  vm "b" { template = "x86_64/t" depends_on = ["a"] nic { nat = true } }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    /// Validate against a root that actually contains `playbooks/base/playbook.wcl`.
    fn errs_with_playbook_dir(src: &str) -> (Vec<String>, tempfile::TempDir) {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("playbooks/base")).unwrap();
        std::fs::write(root.path().join("playbooks/base/playbook.wcl"), "").unwrap();
        let f = load_lab_source(src, "<test>", root.path()).expect("source should parse");
        let es = validate(&f, &Permissive)
            .into_iter()
            .map(|i| i.message)
            .collect();
        (es, root)
    }

    #[test]
    fn playbook_missing_dir() {
        assert_err(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" playbook "no/such/pb" { play = "base" } }
}"#,
            "is not a directory",
        );
    }

    #[test]
    fn playbook_missing_playbook_wcl() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("pb")).unwrap();
        let f = load_lab_source(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t" playbook "pb" { play = "base" } }
}"#,
            "<test>",
            root.path(),
        )
        .expect("source should parse");
        let es: Vec<String> = validate(&f, &Permissive)
            .into_iter()
            .map(|i| i.message)
            .collect();
        assert!(
            es.iter().any(|m| m.contains("has no playbook.wcl")),
            "expected playbook.wcl error, got: {es:#?}"
        );
    }

    #[test]
    fn playbook_non_x86_64_machine() {
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "aarch64/t"
    playbook "playbooks/base" { play = "base" }
  }
}"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("binaries only for x86_64") && m.contains("aarch64")),
            "expected arch error, got: {es:#?}"
        );
    }

    /// Variable names become `let` bindings inside config-weave, so a name it
    /// could not bind is caught here rather than in the guest.
    #[test]
    fn playbook_var_name_and_duplicate_rules() {
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    playbook "playbooks/base" {
      play = "base"
      var "new-name" { value = "A" }
      var "domain"   { value = "corp.example.com" }
      var "domain"   { value = "other.example.com" }
    }
  }
}"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("\"new-name\" is not a valid identifier")),
            "expected identifier error, got: {es:#?}"
        );
        assert!(
            es.iter()
                .any(|m| m.contains("sets variable \"domain\" twice")),
            "expected duplicate-var error, got: {es:#?}"
        );
    }

    /// Template playbooks reach the build VM and may carry variables too.
    #[test]
    fn template_playbook_vars_validate() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("scripts")).unwrap();
        std::fs::write(root.path().join("scripts/install.jrh"), "").unwrap();
        std::fs::create_dir_all(root.path().join("pb")).unwrap();
        std::fs::write(root.path().join("pb/playbook.wcl"), "").unwrap();
        let f = load_lab_source(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" } }
template "t" {
  arch = "x86_64"
  version = "1"
  source "scratch" { }
  disk = 10GiB
  provision "scripts/install.jrh" { }
  playbook "pb" { play = "base" var "1bad" { value = "x" } }
}"#,
            "<test>",
            root.path(),
        )
        .expect("source should parse");
        let es: Vec<String> = validate(&f, &Permissive)
            .into_iter()
            .map(|i| i.message)
            .collect();
        assert!(
            es.iter()
                .any(|m| m.contains("\"1bad\" is not a valid identifier")),
            "expected identifier error, got: {es:#?}"
        );
    }

    /// #169: `guest_dir`/`guest_bin` must be absolute in the machine's family's
    /// form, and a Windows `guest_bin` must be an `.exe`. A machine whose family
    /// is unknown takes either form; a container is always Linux.
    #[test]
    fn playbook_guest_paths_are_absolute_for_the_family() {
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "lin" {
    template = "x86_64/t"
    profile  = "linux-modern"
    playbook "playbooks/base" { play = "base" guest_dir = "var/weave" }
  }
  vm "win" {
    template = "x86_64/t"
    profile  = "windows-11"
    playbook "playbooks/base" {
      play      = "base"
      guest_dir = "/var/weave"
      guest_bin = "C:\\weave\\config-weave"
    }
  }
  vm "ok-win" {
    template = "x86_64/t"
    profile  = "windows-11"
    playbook "playbooks/base" {
      play      = "base"
      guest_dir = "D:\\weave"
      guest_bin = "C:/tools/Config-Weave.EXE"
    }
  }
  vm "unknown" {
    template = "x86_64/t"
    playbook "playbooks/base" { play = "base" guest_dir = "E:/w" }
    playbook "playbooks/base" { play = "base" guest_bin = "/usr/bin/config-weave" }
  }
  container "c" {
    image = "redis"
    playbook "playbooks/base" { play = "base" guest_dir = "C:\\weave" }
  }
}"#,
        );
        let has = |needle: &str| es.iter().any(|m| m.contains(needle));
        assert!(
            has("`guest_dir` must be an absolute path (`/…`), got \"var/weave\""),
            "{es:#?}"
        );
        assert!(
            has("`guest_dir` must be an absolute drive-letter path (`C:\\…`), got \"/var/weave\""),
            "{es:#?}"
        );
        assert!(
            has("`guest_bin` \"C:\\weave\\config-weave\" must end in `.exe`"),
            "{es:#?}"
        );
        assert!(
            has("`guest_dir` must be an absolute path (`/…`), got \"C:\\weave\""),
            "container is Linux: {es:#?}"
        );
        assert_eq!(es.len(), 4, "ok-win and unknown are clean: {es:#?}");
    }

    /// A guest-resident binary is not config-weave's x86_64 build, so the
    /// arch gate that guards the push does not apply to it.
    #[test]
    fn guest_bin_lifts_the_x86_64_gate() {
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "arm" {
    template = "aarch64/t"
    playbook "playbooks/base" { play = "base" guest_bin = "/usr/bin/config-weave" }
  }
}"#,
        );
        assert!(es.is_empty(), "{es:#?}");
    }

    /// config-weave ships no macOS binary, so a macOS playbook names the one
    /// the guest holds — and a macOS login, like a Linux one, takes no
    /// `elevated` and needs no password. The fixture's profiles are blank, so
    /// the VM declares the `macos` profile's `cpu_model`, which vmlab-hv
    /// requires of a macOS guest.
    #[test]
    fn a_macos_guest_runs_a_resident_config_weave_and_unix_logins() {
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "mac" {
    template = "x86_64/t"
    profile = "macos"
    cpu_model = "Skylake-Client-v4,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on"
    playbook "playbooks/base" { play = "base" }
  }
}"#,
        );
        assert!(
            es.len() == 1 && es[0].contains("config-weave ships no macOS binary"),
            "{es:#?}"
        );
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "mac" {
    template = "x86_64/t"
    profile = "macos"
    cpu_model = "Skylake-Client-v4,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on"
    playbook "playbooks/base" { play = "base" guest_bin = "/usr/local/bin/config-weave" }
    login "dev" { user = "dev" }
  }
}"#,
        );
        assert!(es.is_empty(), "{es:#?}");
        assert_err(
            r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/t" profile = "macos"
  login "dev" { user = "dev" elevated = true } } }"#,
            "declares `elevated`, which is Windows-only",
        );
    }

    #[test]
    fn playbook_clean() {
        let (es, _root) = errs_with_playbook_dir(
            r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    playbook "playbooks/base" {
      play = "base"
      var "domain"   { value = "corp.example.com" }
      var "new_name" { value = "A" }
    }
  }
  vm "b" { template = "aarch64/t" }
}"#,
        );
        assert!(es.is_empty(), "expected clean validation, got: {es:#?}");
    }

    // -- hypervisor (PRD §22) ------------------------------------------------

    /// A permissive context on a host with these hypervisor defaults and
    /// facts.
    struct HvHost {
        defaults: HypervisorDefaults,
        facts: HostFacts,
    }

    impl HvHost {
        fn kvm() -> Self {
            Self {
                defaults: HypervisorDefaults::default(),
                facts: HostFacts {
                    arch: "x86_64".into(),
                    kvm: true,
                },
            }
        }
    }

    impl ValidationContext for HvHost {
        fn template_meta(&self, a: &str, n: &str, v: Option<&str>) -> Option<TemplateMeta> {
            Permissive.template_meta(a, n, v)
        }
        /// The shipped profiles, so a VM's firmware and display resolve
        /// as they would on a real host.
        fn profile(&self, name: &str) -> Option<Profile> {
            crate::profiles::ProfileSet::shipped()
                .ok()?
                .get(name)
                .cloned()
        }
        fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
            Ok(())
        }
        fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
            Ok(())
        }
        fn hypervisor_defaults(&self) -> HypervisorDefaults {
            self.defaults
        }
        fn host_facts(&self) -> HostFacts {
            self.facts.clone()
        }
    }

    fn hv_errs(host: &HvHost, body: &str) -> Vec<String> {
        let src = format!("import <vmlab.wcl>\nlab \"l\" {{\n{body}\n}}");
        validate(&lab(&src), host)
            .into_iter()
            .map(|i| i.message)
            .collect()
    }

    #[test]
    fn balloon_requires_kvm_without_vfio_and_an_in_range_floor() {
        let host = HvHost::kvm();
        let check = |host: &HvHost, arch: &str, settings: &str| {
            hv_errs(
                host,
                &format!(r#"vm "v" {{ template = "{arch}/t" memory = 2GiB {settings} }}"#),
            )
        };
        let valid = check(&host, "x86_64", "balloon = true memory_min = 1GiB");
        assert!(valid.is_empty(), "{valid:?}");
        for (arch, settings, reason) in [
            ("aarch64", "balloon = true", "balloon = true requires KVM"),
            ("riscv64", "balloon = true", "balloon = true requires KVM"),
            (
                "x86",
                r#"balloon = true accel = "tcg""#,
                "balloon = true requires KVM",
            ),
            (
                "x86_64",
                r#"balloon = true gpu { mode = "passthrough" }"#,
                "balloon = true conflicts with VFIO",
            ),
            ("x86_64", "memory_min = 1GiB", "memory_min requires balloon"),
            (
                "x86_64",
                "balloon = true memory_min = 1KiB",
                "memory_min must",
            ),
            (
                "x86_64",
                "balloon = true memory_min = 3GiB",
                "memory_min exceeds",
            ),
        ] {
            let errors = check(&host, arch, settings);
            assert!(errors.iter().any(|e| e.contains(reason)), "{errors:?}");
        }
        let mut host = host;
        host.facts.kvm = false;
        let errors = check(&host, "x86_64", "balloon = true");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("balloon = true requires KVM"))
        );
    }

    /// QEMU runs no machine (phase 3d C16): a machine a setting puts there
    /// is an error naming the replacement, whatever its architecture, and an
    /// x86 machine without KVM is an error saying KVM is required.
    #[test]
    fn validation_refuses_every_machine_on_qemu() {
        let body = r#"vm "q" { template = "x86_64/t" hypervisor = "qemu" }
  vm "args" { template = "x86_64/t" qemu_args = ["-no-hpet"] }
  vm "arm" { template = "aarch64/t" hypervisor = "qemu" qemu_args = ["-no-hpet"] }
  container "c" { image = "alpine" }"#;
        let es = hv_errs(&HvHost::kvm(), body);
        assert_eq!(es.len(), 3, "{es:#?}");
        for name in ["q", "arm"] {
            assert!(
                es.iter().any(|e| e.contains(&format!("vm \"{name}\""))
                    && e.contains("set hypervisor = \"vmlab\"")),
                "{es:#?}"
            );
        }
        assert!(
            es.iter()
                .any(|e| e.contains("vm \"args\"") && e.contains("`qemu_args`")),
            "{es:#?}"
        );
        let by_host = HvHost {
            defaults: HypervisorDefaults {
                vm: Some(HypervisorKind::Qemu),
                container: None,
            },
            facts: HvHost::kvm().facts,
        };
        let es = hv_errs(&by_host, r#"vm "plain" { template = "x86_64/t" }"#);
        assert_eq!(es.len(), 1, "{es:#?}");
        assert!(es[0].contains("remove that default"), "{es:#?}");
        let no_kvm = HvHost {
            defaults: HypervisorDefaults::default(),
            facts: HostFacts {
                arch: "x86_64".into(),
                kvm: false,
            },
        };
        let es = hv_errs(
            &no_kvm,
            r#"vm "v" { template = "x86_64/t" }
  container "c" { image = "alpine" }"#,
        );
        assert_eq!(es.len(), 2, "{es:#?}");
        assert!(es.iter().all(|e| e.contains("KVM is required")), "{es:#?}");
    }

    #[test]
    fn a_container_on_vmlab_validates_on_an_x86_64_kvm_host() {
        let es = hv_errs(
            &HvHost::kvm(),
            r#"container "c" { image = "alpine" hypervisor = "vmlab" }"#,
        );
        assert!(es.is_empty(), "{es:#?}");
    }

    /// A Windows 11 VM — OVMF, secure boot, a TPM, Hyper-V, a sound card —
    /// validates on vmlab-hv from phase 2c to 2f; one the delivered phases
    /// cannot run is refused naming the phase that brings it, read from its
    /// resolved hardware.
    #[test]
    fn a_vm_on_vmlab_is_refused_only_what_a_later_phase_brings() {
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "scratch" arch = "x86_64" disk = 10GiB profile = "windows-11" hypervisor = "vmlab" usb = true audio = true microphone = true }"#,
        );
        assert!(es.is_empty(), "{es:#?}");
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "scratch" arch = "x86_64" disk = 10GiB profile = "linux-modern" hypervisor = "vmlab" tsc = "host" }"#,
        );
        assert!(es.is_empty(), "{es:#?}");
    }

    /// Phase raspi RV1: a Pi 4B on the `raspios` profile validates, and what
    /// its board does not have is refused naming the board: a RAM size it is
    /// not made with, a second disk, a sound card, a TPM, firmware settings,
    /// QEMU, an agent channel other than the board's UART.
    #[test]
    fn a_board_vm_is_refused_what_its_board_does_not_have() {
        let pi = |extra: &str| {
            hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "pi" {{ template = "scratch" arch = "aarch64" disk = 8GiB board = "pi4b" {extra} }}"#
                ),
            )
        };
        let es = pi(r#"profile = "raspios""#);
        assert!(es.is_empty(), "{es:#?}");
        let es = pi(r#"profile = "raspios" memory = 3GiB"#);
        assert!(
            es.iter().any(|e| e.contains("3072 MiB of memory")),
            "{es:#?}"
        );
        let es = pi(
            r#"profile = "raspios" audio = true tpm = true firmware = "ovmf" disk "d" { size = 1GiB }"#,
        );
        for want in ["a sound card", "a TPM", "`firmware`", "a second disk"] {
            assert!(es.iter().any(|e| e.contains(want)), "{want}: {es:#?}");
        }
        let es = pi(r#"profile = "raspios" hypervisor = "qemu""#);
        assert!(
            es.iter().any(|e| e.contains("QEMU runs no machine")),
            "{es:#?}"
        );
        let es = pi(r#"profile = "linux-modern""#);
        assert!(
            es.iter()
                .any(|e| e.contains("agent_transport = \"virtio-serial\"")),
            "{es:#?}"
        );
        // The boards of B3 validate since RC17; the Pi 500 is made with
        // 8 GiB only.
        for board in ["pi5", "pi500", "cm5"] {
            let es = hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "pi" {{ template = "scratch" arch = "aarch64" disk = 8GiB board = "{board}" profile = "raspios" }}"#
                ),
            );
            assert!(es.is_empty(), "{board}: {es:#?}");
        }
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "pi" { template = "scratch" arch = "aarch64" disk = 8GiB board = "pi500" profile = "raspios" memory = 4GiB }"#,
        );
        assert!(
            es.iter().any(|e| e.contains("4096 MiB of memory")),
            "{es:#?}"
        );
    }

    /// Card #2887: a `boot_logo` on a vm or a template block is checked at
    /// lab load, the error naming the block, the file and the rule; an
    /// absolute path and a good image pass.
    #[test]
    fn a_boot_logo_is_checked_at_lab_load() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("logo.png");
        image::RgbImage::new(64, 32).save(&good).unwrap();
        let gif = dir.path().join("logo.gif");
        std::fs::write(&gif, b"GIF89a\x01\x00\x01\x00\x00\x00\x00;").unwrap();
        let vm = |logo: &std::path::Path| {
            hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "web" {{ template = "scratch" arch = "x86_64" disk = 1GiB boot_logo = "{}" }}"#,
                    logo.display()
                ),
            )
        };
        let es = vm(&good);
        assert!(!es.iter().any(|e| e.contains("boot_logo")), "{es:#?}");
        let es = vm(&gif);
        assert!(
            es.iter().any(|e| e.starts_with("vm \"web\": boot_logo \"")
                && e.contains("logo.gif\" is not a PNG, JPEG or BMP image by its content")
                && e.ends_with(crate::qemu::bootsplash::RULE)),
            "{es:#?}"
        );
        let es = vm(&dir.path().join("gone.png"));
        assert!(
            es.iter()
                .any(|e| e.contains("vm \"web\": boot_logo")
                    && e.contains("gone.png\" does not exist")),
            "{es:#?}"
        );
        let es = errs(&format!(
            r#"import <vmlab.wcl>
lab "l" {{ }}
template "t" {{ arch = "x86_64" version = "1" boot_logo = "{}" source "scratch" {{}} }}"#,
            gif.display()
        ));
        assert!(
            es.iter().any(|e| e.starts_with("template \"t\": boot_logo")
                && e.ends_with(crate::qemu::bootsplash::RULE)),
            "{es:#?}"
        );
    }

    /// Card #2888: a `boot_logo` on a board machine is refused at lab load,
    /// the error naming the VM and why — the Apple M1's logo is m1n1's,
    /// which vmlab does not build, and a Raspberry Pi's is its firmware's.
    #[test]
    fn a_boot_logo_is_refused_on_a_board_machine() {
        let dir = tempfile::tempdir().unwrap();
        let m1n1 = dir.path().join("m1n1.macho");
        std::fs::write(&m1n1, b"macho").unwrap();
        let logo = dir.path().join("logo.png");
        image::RgbImage::new(64, 32).save(&logo).unwrap();
        let es = hv_errs(
            &HvHost::kvm(),
            &format!(
                r#"vm "mac" {{ template = "scratch" arch = "aarch64" disk = 8GiB board = "j274" profile = "asahi" m1n1 = "{}" cpus = 8 boot_logo = "{}" }}"#,
                m1n1.display(),
                logo.display()
            ),
        );
        assert!(
            es.iter()
                .any(|e| e == &format!("vm \"mac\": {}", crate::qemu::bootsplash::BOARD_REFUSAL)),
            "{es:#?}"
        );
        assert!(crate::qemu::bootsplash::BOARD_REFUSAL.contains("m1n1"));
        let es = errs(&format!(
            r#"import <vmlab.wcl>
lab "l" {{ }}
template "t" {{ arch = "aarch64" version = "1" board = "pi4b" boot_logo = "{}" source "scratch" {{}} }}"#,
            logo.display()
        ));
        assert!(
            es.iter()
                .any(|e| e.starts_with("template \"t\": boot_logo is shown by SeaBIOS")),
            "{es:#?}"
        );
        // The same logo on an aarch64 VM without a board (AAVMF) passes.
        let es = hv_errs(
            &HvHost::kvm(),
            &format!(
                r#"vm "arm" {{ template = "scratch" arch = "aarch64" disk = 8GiB boot_logo = "{}" }}"#,
                logo.display()
            ),
        );
        assert!(!es.iter().any(|e| e.contains("boot_logo")), "{es:#?}");
    }

    /// Card Z15 (phase asahi N27): a `board = "j274"` VM validates on the
    /// `asahi` profile with its m1n1 Mach-O; the Mach-O is required there,
    /// must exist and is refused on any other VM; the machine's limits are
    /// its own (eight cores, 8 or 16 GiB).
    #[test]
    fn a_j274_vm_names_its_m1n1_and_takes_the_limits_of_the_machine() {
        let dir = tempfile::tempdir().unwrap();
        let m1n1 = dir.path().join("m1n1.macho");
        std::fs::write(&m1n1, b"macho").unwrap();
        let mac = |body: &str| {
            hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "mac" {{ template = "scratch" arch = "aarch64" disk = 8GiB board = "j274" profile = "asahi" {body} }}"#
                ),
            )
        };
        let es = mac(&format!(r#"m1n1 = "{}" cpus = 8"#, m1n1.display()));
        assert!(es.is_empty(), "{es:#?}");
        let es = mac("");
        assert!(es.iter().any(|e| e.contains("set `m1n1 = ")), "{es:#?}");
        let es = mac(r#"m1n1 = "absent.macho""#);
        assert!(es.iter().any(|e| e.contains("does not exist")), "{es:#?}");
        let es = mac(&format!(
            r#"m1n1 = "{}" cpus = 9 memory = 4GiB tpm = true"#,
            m1n1.display()
        ));
        for want in ["9 vCPUs", "4096 MiB of memory", "a TPM", "phase asahi N27"] {
            assert!(es.iter().any(|e| e.contains(want)), "{want}: {es:#?}");
        }
        let es = hv_errs(
            &HvHost::kvm(),
            &format!(
                r#"vm "pi" {{ template = "scratch" arch = "aarch64" disk = 8GiB board = "pi4b" profile = "raspios" m1n1 = "{}" }}"#,
                m1n1.display()
            ),
        );
        assert!(
            es.iter()
                .any(|e| e.contains("board = \"j274\" machine only")),
            "{es:#?}"
        );
    }

    /// Card GZ12 (GS1-GPU.md): `gpu { mode = "agx" }` is the Apple M1
    /// machine's own GPU. It validates there, with a `host_gpu` or without;
    /// the M1 refuses every other mode, naming `agx`, and `vram`, which the
    /// M1's GPU does not have; a Raspberry Pi and an x86 VM refuse `agx`.
    #[test]
    fn agx_is_the_gpu_of_the_m1_and_of_no_other_vm() {
        let dir = tempfile::tempdir().unwrap();
        let m1n1 = dir.path().join("m1n1.macho");
        std::fs::write(&m1n1, b"macho").unwrap();
        let mac = |gpu: &str| {
            hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "mac" {{ template = "scratch" arch = "aarch64" disk = 8GiB board = "j274" profile = "asahi" m1n1 = "{}" gpu {{ {gpu} }} }}"#,
                    m1n1.display()
                ),
            )
        };
        for gpu in [r#"mode = "agx""#, r#"mode = "agx" host_gpu = "AMD1""#] {
            let es = mac(gpu);
            assert!(es.is_empty(), "{gpu}: {es:#?}");
        }
        for mode in ["virgl", "vulkan", "passthrough"] {
            let es = mac(&format!(r#"mode = "{mode}""#));
            assert!(
                es.iter()
                    .any(|e| e.contains(&format!("gpu mode = \"{mode}\""))
                        && e.contains("set mode = \"agx\"")),
                "{mode}: {es:#?}"
            );
        }
        let es = mac(r#"mode = "agx" vram = 1GiB"#);
        assert!(
            es.iter()
                .any(|e| e.contains("`vram` is meaningless for gpu mode = \"agx\"")),
            "{es:#?}"
        );
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "pi" { template = "scratch" arch = "aarch64" disk = 8GiB board = "pi4b" profile = "raspios" gpu { mode = "agx" } }"#,
        );
        assert!(es.iter().any(|e| e.contains("a `gpu {}` block")), "{es:#?}");
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "pc" { template = "x86_64/t" gpu { mode = "agx" } }"#,
        );
        assert!(
            es.iter()
                .any(|e| e.contains("vm \"pc\"") && e.contains("board = \"j274\") only")),
            "{es:#?}"
        );
    }

    /// Card #1676: a `board = "j274"` template validates with its m1n1
    /// Mach-O and a raw disk, and keeps the refusals of a board build that
    /// still hold, each with its reason: aarch64 only, no CD drive (so no
    /// `iso` or `scratch` source), no media or second disk, the m1n1
    /// required and existing. `m1n1` on any other template is refused, and
    /// a clone of a j274 template names no `m1n1` of its own.
    #[test]
    fn a_j274_template_names_its_m1n1_and_keeps_the_board_refusals() {
        let dir = tempfile::tempdir().unwrap();
        let m1n1 = dir.path().join("fedora.macho");
        let disk = dir.path().join("disk.img");
        std::fs::write(&m1n1, b"macho").unwrap();
        std::fs::write(&disk, b"gpt").unwrap();
        let errs = |template: &str| -> Vec<String> {
            let src = format!("import <vmlab.wcl>\n{template}\nlab \"l\" {{ }}");
            validate(&lab(&src), &HvHost::kvm())
                .into_iter()
                .map(|i| i.message)
                .collect()
        };
        let mac = |head: &str, tail: &str| {
            errs(&format!(
                r#"template "fedora-asahi" {{ version = "44" board = "j274" profile = "asahi" {head} {tail} }}"#
            ))
        };
        let image = format!(r#"source "image" {{ path = "{}" }}"#, disk.display());
        let named = format!(r#"arch = "aarch64" m1n1 = "{}""#, m1n1.display());
        let es = mac(&named, &image);
        assert!(es.is_empty(), "{es:#?}");
        assert!(
            !es.iter().any(|e| e.contains("builds no template")),
            "{es:#?}"
        );

        let es = mac(r#"arch = "aarch64""#, &image);
        assert!(es.iter().any(|e| e.contains("set `m1n1 = ")), "{es:#?}");
        let es = mac(r#"arch = "aarch64" m1n1 = "absent.macho""#, &image);
        assert!(
            es.iter()
                .any(|e| e.contains("the m1n1 Mach-O absent.macho does not exist")),
            "{es:#?}"
        );
        let es = mac(
            &format!(r#"arch = "x86_64" m1n1 = "{}""#, m1n1.display()),
            &image,
        );
        assert!(
            es.iter().any(|e| e.contains("set arch = \"aarch64\"")),
            "{es:#?}"
        );
        let es = mac(&named, r#"disk = 8GiB source "scratch" {}"#);
        assert!(
            es.iter()
                .any(|e| e.contains("has no CD drive") && e.contains("ANS2")),
            "{es:#?}"
        );
        let es = mac(&named, &format!(r#"{image} disk "data" {{ size = 1GiB }}"#));
        assert!(
            es.iter().any(|e| e.contains("no drive for media")),
            "{es:#?}"
        );

        let es = errs(&format!(
            r#"template "pi" {{ arch = "aarch64" version = "1" board = "pi4b" profile = "raspios" m1n1 = "{}" {image} }}"#,
            m1n1.display()
        ));
        assert!(
            es.iter()
                .any(|e| e.contains("board = \"j274\" machine only")),
            "{es:#?}"
        );

        // A clone takes the template's m1n1; a scratch VM still names one.
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "mac" { template = "aarch64/fedora-asahi" arch = "aarch64" board = "j274" profile = "asahi" }"#,
        );
        assert!(!es.iter().any(|e| e.contains("m1n1")), "{es:#?}");
    }

    #[test]
    fn root_ramdisk_requires_two_relative_files_on_macos_m1() {
        for (fields, error) in [
            (r#"image = "test.img""#, "trust_cache"),
            (r#"trust_cache = "test.cache""#, "image"),
            (
                r#"image = "" trust_cache = "test.cache""#,
                "root_ramdisk image",
            ),
            (
                r#"image = "/test.img" trust_cache = "test.cache""#,
                "root_ramdisk image",
            ),
            (
                r#"image = "test.img" trust_cache = "../test.cache""#,
                "root_ramdisk trust_cache",
            ),
        ] {
            assert_any_err(
                &format!(
                    r#"import <vmlab.wcl>
lab "l" {{
  vm "mac" {{ template = "aarch64/macos" arch = "aarch64" board = "j274"
    profile = "macos-m1" root_ramdisk {{ {fields} }}
  }}
}}"#
                ),
                error,
            );
        }
        assert_err(
            r#"import <vmlab.wcl>
lab "l" { vm "other" { template = "x86_64/t"
  root_ramdisk { image = "test.img" trust_cache = "test.cache" }
} }"#,
            "root_ramdisk requires",
        );
    }

    /// Phase macos-m1, A1 and A7: a VM on the `macos-m1` profile is macOS on
    /// the Apple M1 machine. It clones a local template, names no m1n1 and
    /// takes a `gpu {}` of the mode `agx` only; the profile needs the board; a registry template
    /// and a blank disk are refused by name.
    #[test]
    fn a_macos_m1_vm_clones_a_local_template_and_refuses_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let m1n1 = dir.path().join("m1n1.macho");
        std::fs::write(&m1n1, b"macho").unwrap();
        let vm = |template: &str, body: &str| {
            hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "mac" {{ template = "{template}" arch = "aarch64" board = "j274" profile = "macos-m1" {body} }}"#
                ),
            )
        };
        let es = vm("aarch64/macos", "");
        assert!(es.is_empty(), "{es:#?}");
        let es = vm(
            "aarch64/macos",
            r#"root_ramdisk { image = "test.img" trust_cache = "test.cache" }"#,
        );
        assert!(es.is_empty(), "{es:#?}");
        let es = vm("aarch64/macos", &format!(r#"m1n1 = "{}""#, m1n1.display()));
        assert!(
            es.iter()
                .any(|e| e.contains("not an m1n1 Mach-O") && e.contains("A7")),
            "{es:#?}"
        );
        // Card #3019: the M1's own GPU is allowed, and no other mode.
        let es = vm("aarch64/macos", r#"gpu { mode = "agx" }"#);
        assert!(es.is_empty(), "{es:#?}");
        let es = vm("aarch64/macos", r#"gpu { mode = "vulkan" }"#);
        assert!(
            es.iter().any(|e| e.contains("set mode = \"agx\"")),
            "{es:#?}"
        );
        // Card #3429: a sound card that plays, off by default, and no
        // microphone. Linux on the same board and a Raspberry Pi have none.
        let es = vm("aarch64/macos", "audio = true");
        assert!(es.is_empty(), "{es:#?}");
        let es = vm("aarch64/macos", "audio = true microphone = true");
        assert_eq!(es.len(), 1, "{es:#?}");
        assert!(
            es[0].contains("a microphone") && es[0].contains("plays only"),
            "{es:#?}"
        );
        for (body, words) in [
            (
                r#"board = "j274" profile = "asahi""#,
                "only the `macos-m1` profile",
            ),
            (r#"board = "pi4b" profile = "raspios""#, "a sound card"),
        ] {
            let es = hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "v" {{ template = "aarch64/t" arch = "aarch64" {body} audio = true }}"#
                ),
            );
            let said = es.iter().filter(|e| e.contains("a sound card")).count();
            assert!(said == 1 && es.iter().any(|e| e.contains(words)), "{es:#?}");
        }
        // Card #3277: the machine has one Ethernet port, so one `nic`.
        let es = vm(
            "aarch64/macos",
            r#"nic { segment = "lan" } nic { segment = "lan" }"#,
        );
        assert!(
            es.iter()
                .any(|e| e.contains("vm \"mac\": 2 NICs") && e.contains("keep one `nic {}`")),
            "{es:#?}"
        );
        let es = vm("aarch64/macos", r#"display = "virtio-vga""#);
        assert!(
            es.iter().any(|e| e.contains("display = \"virtio-vga\"")
                && e.contains("no display device to choose")
                && e.contains("mode = \"agx\"")
                && e.contains("MS6")),
            "{es:#?}"
        );
        let es = vm("ghcr.io/someone/macos:13.5", "");
        assert!(
            es.iter()
                .any(|e| e.contains("never reaches a registry") && e.contains("A3")),
            "{es:#?}"
        );
        let es = vm("scratch", "disk = 64GiB");
        assert!(
            es.iter()
                .any(|e| e.contains("clone a template built from the restore image")),
            "{es:#?}"
        );
        // Not the asahi refusal for a scratch j274 VM without m1n1.
        assert!(!es.iter().any(|e| e.contains("set `m1n1 = ")), "{es:#?}");
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "mac" { template = "aarch64/macos" arch = "aarch64" profile = "macos-m1" }"#,
        );
        assert!(
            es.iter().any(|e| e.contains("set board = \"j274\"")),
            "{es:#?}"
        );
    }

    /// Card #3272: validation refuses a macOS machine with the M1's GPU on a
    /// host whose GPU cannot import its RAM, here by a made-up udmabuf limit
    /// and a made-up GPU. It says the limit found, the size needed and the
    /// commands. A GPU that takes the host pointer, a macOS machine without a
    /// GPU and a Linux guest pass.
    #[test]
    fn a_macos_m1_gpu_that_cannot_import_the_ram_is_refused() {
        use crate::qemu::gpu_ram::{Machine, Verdict, judge};
        use vmlab_hv_proto::udmabuf::{Device, Udmabuf};
        struct Host {
            limit_mib: u64,
            host_pointer: bool,
        }
        impl ValidationContext for Host {
            fn template_meta(&self, a: &str, n: &str, v: Option<&str>) -> Option<TemplateMeta> {
                HvHost::kvm().template_meta(a, n, v)
            }
            fn profile(&self, name: &str) -> Option<Profile> {
                HvHost::kvm().profile(name)
            }
            fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
                Ok(())
            }
            fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
                Ok(())
            }
            fn check_gpu_ram(&self, vm: &crate::qemu::ResolvedVm) -> Result<(), String> {
                let Some(machine) = Machine::of(vm) else {
                    return Ok(());
                };
                let host = Udmabuf {
                    device: Device::Opens,
                    limit_mib: Some(self.limit_mib),
                };
                let gpu = || {
                    Ok(vmlab_hv_proto::host::GpuRamFacts {
                        device: "Test GPU".into(),
                        host_pointer: self.host_pointer,
                        why: None,
                    })
                };
                match judge(&machine, &host, gpu) {
                    Verdict::Refused(why) => Err(why),
                    _ => Ok(()),
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let m1n1 = dir.path().join("m1n1.macho");
        std::fs::write(&m1n1, b"macho").unwrap();
        let errs = |limit_mib: u64, host_pointer: bool, vm: &str| -> Vec<String> {
            let file = lab(&format!("import <vmlab.wcl>\nlab \"l\" {{ {vm} }}"));
            let host = Host {
                limit_mib,
                host_pointer,
            };
            let issues = validate(&file, &host).into_iter();
            issues.map(|issue| issue.message).collect()
        };
        let mac = |body: &str| {
            format!(
                r#"vm "mac" {{ template = "aarch64/macos" arch = "aarch64" board = "j274" profile = "macos-m1" {body} }}"#
            )
        };
        let gpu = r#"gpu { mode = "agx" }"#;
        let es = errs(64, false, &mac(gpu));
        assert_eq!(es.len(), 1, "{es:#?}");
        for says in [
            "vm \"mac\": the host GPU Test GPU",
            "is 64 MiB",
            "needs 8192 MiB",
            "echo 8192 | sudo tee",
            "/etc/tmpfiles.d/",
        ] {
            assert!(es[0].contains(says), "{says}: {es:#?}");
        }
        let es = errs(8192, false, &mac(&format!("memory = 16GiB {gpu}")));
        assert!(
            es.len() == 1 && es[0].contains("needs 16384 MiB"),
            "{es:#?}"
        );
        assert_eq!(errs(8192, false, &mac(gpu)), [] as [String; 0]);
        assert_eq!(errs(64, true, &mac(gpu)), [] as [String; 0]);
        assert_eq!(errs(64, false, &mac("")), [] as [String; 0]);
        let linux = format!(
            r#"vm "tux" {{ template = "scratch" disk = 8GiB arch = "aarch64" board = "j274" profile = "asahi" m1n1 = "{}" {gpu} }}"#,
            m1n1.display()
        );
        assert_eq!(errs(64, false, &linux), [] as [String; 0]);
    }

    /// Card #3694: `sep_session` on a VM and on a template. The file is read
    /// with the lab, and its error names the block, the file, the line and the
    /// rule, with no word of it. It may lie outside the folder of the lab.
    /// Another machine and a macOS that does not ask for it refuse it.
    #[test]
    fn a_sep_session_is_checked_with_the_lab_and_never_quoted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lab");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("restore.ipsw"), b"").unwrap();
        let session = dir.path().join("session.txt");
        let vm = |machine: &str| format!(r#"lab "l" {{ vm "mac" {{ {machine} }} }}"#);
        let mac =
            r#"template = "aarch64/macos" arch = "aarch64" board = "j274" profile = "macos-m1""#;
        let template = |version: &str| {
            format!(
                r#"template "macos" {{ version = "{version}" arch = "aarch64" board = "j274" profile = "macos-m1"
                  source "image" {{ path = "restore.ipsw" }} sep_session = "../session.txt" }} lab "l" {{ }}"#
            )
        };
        let errs = |body: &str| -> Vec<String> {
            let mut file = lab(&format!("import <vmlab.wcl>\n{body}"));
            file.root = root.clone();
            let issues = validate(&file, &HvHost::kvm()).into_iter();
            issues.map(|issue| issue.message).collect()
        };
        let own = format!(r#"sep_session = "{}""#, session.display());
        let on_vm = vm(&format!("{mac} {own}"));
        let on_template = template("27.3.1");

        std::fs::write(&session, "# made up\nshut locked\n").unwrap();
        for body in [&on_vm, &on_template] {
            assert_eq!(errs(body), [] as [String; 0]);
        }
        let es = errs(&template("13.5"));
        assert!(
            es.len() == 1 && es[0].contains("macOS 13.5 does not ask"),
            "{es:#?}"
        );
        let es = errs(&vm(&format!(r#"template = "x86_64/t" {own}"#)));
        assert!(
            es.len() == 1 && es[0].contains("macOS on the Apple M1 machine only"),
            "{es:#?}"
        );

        for (text, says) in [
            (
                Some("shut locked\nsesame maybe"),
                "session.txt\": line 2: a source is one of",
            ),
            (
                Some("sesame zero"),
                "session.txt\": one field of the file has the source",
            ),
            (None, "session.txt\": No such file"),
        ] {
            let _ = std::fs::remove_file(&session);
            if let Some(text) = text {
                std::fs::write(&session, text).unwrap();
            }
            for (body, who) in [(&on_vm, "vm \"mac\""), (&on_template, "template \"macos\"")] {
                let es = errs(body);
                assert_eq!(es.len(), 1, "{es:#?}");
                assert!(es[0].starts_with(who) && es[0].contains(says), "{es:#?}");
                assert!(
                    !es[0].contains("sesame") && !es[0].contains("maybe"),
                    "{es:#?}"
                );
            }
        }
    }

    /// Phase macos-m1, A1, A2, A7, C2: a template on the `macos-m1` profile
    /// starts from the user's restore image by path. A URL, a blank disk
    /// and an m1n1 are refused by name; the
    /// profile needs the board; and the asahi rules of a j274 build (the
    /// m1n1 it needs) do not apply.
    #[test]
    fn a_macos_m1_template_starts_from_the_restore_image_by_path() {
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("restore.ipsw");
        let m1n1 = dir.path().join("m1n1.macho");
        std::fs::write(&ipsw, b"made up").unwrap();
        std::fs::write(&m1n1, b"macho").unwrap();
        let errs = |template: &str| -> Vec<String> {
            let src = format!("import <vmlab.wcl>\n{template}\nlab \"l\" {{ }}");
            validate(&lab(&src), &HvHost::kvm())
                .into_iter()
                .map(|i| i.message)
                .collect()
        };
        let mac = |head: &str, tail: &str| {
            errs(&format!(
                r#"template "macos" {{ version = "13.5" arch = "aarch64" board = "j274" profile = "macos-m1" {head} {tail} }}"#
            ))
        };
        let image = format!(r#"source "image" {{ path = "{}" }}"#, ipsw.display());
        let es = mac("", &image);
        assert!(es.is_empty(), "{es:#?}");
        let es = mac(&format!(r#"m1n1 = "{}""#, m1n1.display()), &image);
        assert!(
            es.iter().any(|e| e.contains("not an m1n1 Mach-O")),
            "{es:#?}"
        );
        let es = mac(r#"display = "virtio-vga""#, &image);
        assert!(
            es.iter()
                .any(|e| e.contains("no display device to choose") && e.contains("MS6")),
            "{es:#?}"
        );
        let es = mac(
            "",
            r#"source "image" { url = "https://example.invalid/restore.ipsw" sha256 = "0000000000000000000000000000000000000000000000000000000000000000" }"#,
        );
        assert!(
            es.iter()
                .any(|e| e.contains("downloads no Apple file") && e.contains("restore.ipsw")),
            "{es:#?}"
        );
        let es = mac("disk = 64GiB", r#"source "scratch" {}"#);
        assert!(
            es.iter()
                .any(|e| e.contains("starts from the user's restore image")),
            "{es:#?}"
        );
        assert!(!es.iter().any(|e| e.contains("has no CD drive")), "{es:#?}");
        let es = errs(&format!(
            r#"template "macos" {{ version = "13.5" arch = "aarch64" profile = "macos-m1" {image} }}"#
        ));
        assert!(
            es.iter().any(|e| e.contains("set board = \"j274\"")),
            "{es:#?}"
        );
    }

    /// TS1 of phase macos-m1 (A7, TB1, TB9, TB14): what the template file of
    /// macOS may say, one row for each refusal with its words. The build
    /// refuses with the same words, since it reads its file without the
    /// validator. A refused password is in no message.
    #[test]
    fn a_macos_m1_template_is_refused_by_name_for_each_rule() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["restore.ipsw", "p.jrh"] {
            std::fs::write(dir.path().join(file), b"").unwrap();
        }
        let image = r#"source "image" { path = "restore.ipsw" }"#;
        let gpu = r#"gpu { mode = "agx" }"#;
        let login = r#"login "user" { user = "lab" password = "vmlab123!" }"#;
        let errs = |version: &str, body: &str| -> Vec<String> {
            let src = format!(
                r#"import <vmlab.wcl>
                template "macos" {{ version = "{version}" arch = "aarch64" board = "j274" profile = "macos-m1" {body} }}
                lab "l" {{ }}"#
            );
            let mut file = lab(&src);
            file.root = dir.path().to_path_buf();
            let said: Vec<String> = validate(&file, &HvHost::kvm())
                .into_iter()
                .map(|i| i.message)
                .collect();
            for why in macos_template_refusals(&file.templates[0], &file.root) {
                assert!(said.contains(&why), "only the build says: {why}");
            }
            said
        };
        for (version, body) in [
            ("13.5", image.to_string()),
            ("27.3.1", image.to_string()),
            ("27.3.1", format!("{image} {login} {gpu}")),
            (
                "13.5",
                format!(r#"{image} {login} {gpu} provision "p.jrh" {{ }} nic {{ nat = true }}"#),
            ),
        ] {
            let es = errs(version, &body);
            assert!(es.is_empty(), "{version} {body}: {es:#?}");
        }

        let user = |user: &str, password: &str| {
            format!(r#"{image} {gpu} login "u" {{ user = "{user}" password = "{password}" }}"#)
        };
        let secret = "sécret";
        let mut rows: Vec<(&str, String, Vec<&str>)> = vec![
            (
                "13.7.8",
                image.into(),
                vec!["version = \"13.7.8\"", "13.5 or 27.3.1"],
            ),
            (
                "13.5.2",
                image.into(),
                vec!["version = \"13.5.2\"", "13.5 or 27.3.1"],
            ),
            ("27.3.1.2", image.into(), vec!["version = \"27.3.1.2\""]),
            ("1", image.into(), vec!["version = \"1\"", "TB14"]),
            (
                "13.5",
                format!("{image} {login}"),
                vec!["add `gpu { mode = \"agx\" }`"],
            ),
            (
                "13.5",
                format!("{image} {gpu}"),
                vec!["there is no `login`"],
            ),
            (
                "13.5",
                format!(r#"{image} {login} gpu {{ mode = "vulkan" }}"#),
                vec!["gpu mode = \"vulkan\"", "set mode = \"agx\""],
            ),
            (
                "13.5",
                format!(r#"{image} {gpu} {login} login "b" {{ user = "b" password = "b" }}"#),
                vec!["2 logins", "keep one `login`"],
            ),
            (
                "13.5",
                format!(r#"{image} provision "p.jrh" {{ }}"#),
                vec!["a `provision` has no use"],
            ),
            (
                "13.5",
                format!(r#"{image} playbook "." {{ play = "p" }}"#),
                vec!["a `playbook` has no use"],
            ),
            (
                "13.5",
                format!("{image} nic {{ nat = true }}"),
                vec!["a `nic` has no use"],
            ),
            (
                "13.5",
                format!(r#"{image} variant "v" {{ }}"#),
                vec!["has no variants"],
            ),
            (
                "13.5",
                r#"source "template" { from = "aarch64/t" }"#.into(),
                vec!["not built on another template"],
            ),
            (
                "13.5",
                format!(r#"{image} {gpu} login "u" {{ user = "lab" }}"#),
                vec!["login \"u\"", "needs a `password`"],
            ),
        ];
        for name in ["root", "daemon", "nobody", "guest", "shared"] {
            rows.push(("13.5", user(name, "x"), vec!["a name that macOS has"]));
        }
        let long = "a".repeat(32);
        for name in ["Lab", "1ab", "_www", "a b", "a.b", long.as_str()] {
            rows.push((
                "13.5",
                user(name, "x"),
                vec!["short name of a macOS account"],
            ));
        }
        let many = "p".repeat(65);
        for password in ["", secret, "a\\tb", many.as_str()] {
            rows.push(("13.5", user("lab", password), vec!["1 to 64 characters"]));
        }
        for (version, body, wants) in rows {
            let es = errs(version, &body);
            for want in wants {
                assert!(es.iter().any(|e| e.contains(want)), "{want}: {es:#?}");
            }
            assert!(es.iter().all(|e| !e.contains(secret) && !e.contains(&many)));
        }
        let limits = [("a", "p"), (&long[1..], &many[1..])];
        for (name, password) in limits {
            let es = errs("13.5", &user(name, password));
            assert!(es.is_empty(), "{es:#?}");
        }
    }

    /// TB2 of phase macos-m1: a VM without a `gpu {}` on a macOS template
    /// with a `login` gets one warning with the line to add, and no refusal.
    #[test]
    fn a_clone_of_a_macos_template_with_a_user_is_warned_without_a_gpu() {
        struct Host(Vec<Login>);
        impl ValidationContext for Host {
            fn template_meta(&self, a: &str, n: &str, v: Option<&str>) -> Option<TemplateMeta> {
                let mut meta = HvHost::kvm().template_meta(a, n, v)?;
                meta.board = Some(crate::config::model::Board::J274);
                meta.profile = Some("macos-m1".into());
                meta.logins = self.0.clone();
                Some(meta)
            }
            fn profile(&self, name: &str) -> Option<Profile> {
                HvHost::kvm().profile(name)
            }
            fn check_container_hardware(&self, _: &Container) -> Result<(), String> {
                Ok(())
            }
            fn check_script(&self, _: &Path, _: ScriptEntry) -> Result<(), String> {
                Ok(())
            }
        }
        let user = lab(r#"import <vmlab.wcl>
            lab "l" { vm "a" { template = "x86_64/t" login "u" { user = "lab" password = "p" } } }"#);
        let user = user.lab.vms[0].logins.clone();
        let warned = |logins: &[Login], gpu: &str| {
            let file = lab(&format!(
                r#"import <vmlab.wcl>
                lab "l" {{ vm "mac" {{ template = "aarch64/macos" arch = "aarch64" {gpu} }} }}"#
            ));
            let host = Host(logins.to_vec());
            let es = validate(&file, &host);
            assert!(es.is_empty(), "{es:#?}");
            macos_gpu_warnings(file.lab.vms.iter(), &host)
        };
        let said = warned(&user, "");
        assert_eq!(said.len(), 1, "{said:#?}");
        for want in ["vm \"mac\"", "Add `gpu { mode = \"agx\" }`"] {
            assert!(said[0].contains(want), "{want}: {said:#?}");
        }
        assert!(warned(&user, r#"gpu { mode = "agx" }"#).is_empty());
        assert!(warned(&[], "").is_empty());
    }

    /// A microphone with no sound card is refused (hv-audio D7).
    #[test]
    fn a_microphone_needs_audio() {
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "x86_64/t" hypervisor = "vmlab" microphone = true }"#,
        );
        assert_eq!(es.len(), 1, "{es:#?}");
        assert!(es[0].contains("set audio = true"), "{es:#?}");
    }

    /// The window device of the apps console (AC4): a Windows VM on
    /// vmlab-hv takes it beside any `gpu {}` mode or none, with Secure Boot
    /// off; everything else is refused by name with its fix.
    #[test]
    fn the_window_device_is_a_windows_q35_vmlab_hv_setting_with_secure_boot_off() {
        let base = r#"template = "scratch" arch = "x86_64" disk = 10GiB"#;
        for gpu in [
            "",
            r#"gpu { mode = "virgl" }"#,
            r#"gpu { mode = "vulkan" }"#,
            r#"gpu { mode = "passthrough" virtual_display = true }"#,
        ] {
            let es = hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "v" {{ {base} profile = "windows-11" window_device = true window_device_memory = 512MiB {gpu} }}"#
                ),
            );
            assert!(
                es.iter().all(|e| !e.contains("window_device")),
                "{gpu}: {es:#?}"
            );
        }
        let refused = |body: &str, want: &[&str]| {
            let es = hv_errs(&HvHost::kvm(), &format!(r#"vm "v" {{ {base} {body} }}"#));
            let hits: Vec<_> = es.iter().filter(|e| e.contains("window_device")).collect();
            assert_eq!(hits.len(), 1, "{body}: {es:#?}");
            for word in want {
                assert!(hits[0].contains(word), "{body}: {word}: {es:#?}");
            }
        };
        refused(
            r#"profile = "windows-11" secure_boot = true window_device = true"#,
            &["needs Secure Boot off", "set secure_boot = false"],
        );
        refused(
            r#"profile = "linux-modern" window_device = true"#,
            &["is for Windows guests", "not Windows"],
        );
        refused(r#"profile = "windows-xp" window_device = true"#, &["q35"]);
        // The profiles with the device by default (AC11) may size it unsaid;
        // any other, or the device turned off, may not.
        for profile in ["windows-11", "windows-server"] {
            let es = hv_errs(
                &HvHost::kvm(),
                &format!(
                    r#"vm "v" {{ {base} profile = "{profile}" window_device_memory = 512MiB }}"#
                ),
            );
            assert!(es.iter().all(|e| !e.contains("window_device")), "{es:#?}");
        }
        refused(
            r#"profile = "windows-10" window_device_memory = 256MiB"#,
            &["requires window_device = true"],
        );
        refused(
            r#"profile = "windows-11" window_device = false window_device_memory = 256MiB"#,
            &["requires window_device = true"],
        );
        for size in ["32MiB", "192MiB"] {
            refused(
                &format!(
                    r#"profile = "windows-11" window_device = true window_device_memory = {size}"#
                ),
                &["power of two", "at least 64MiB"],
            );
        }
    }

    /// vmlab-hv serves a VM's virtio-fs itself, so an explicit virtiofs
    /// share validates whatever the host's virtiofsd.
    #[test]
    fn a_vms_virtiofs_share_does_not_ask_the_hosts_virtiofsd() {
        let f = lab(r#"import <vmlab.wcl>
lab "l" {
  vm "hv" { template = "x86_64/t" hypervisor = "vmlab"
    share { host = "/usr" guest = "/mnt/v" name = "v" transport = "virtiofs" } }
  vm "auto" { template = "aarch64/t"
    share { host = "/usr" guest = "/mnt/w" name = "w" transport = "virtiofs" } }
}"#);
        let es: Vec<String> = validate(&f, &Permissive)
            .into_iter()
            .map(|i| i.message)
            .collect();
        assert!(es.is_empty(), "{es:#?}");
    }

    /// An aarch64 VM vmlab-hv refuses is an error at `up` naming each
    /// device the `virt` machine lacks, with no QEMU fallback (§22.5); one
    /// with USB passthrough and a sound card validates (#1226), and an
    /// explicit QEMU is refused (phase 3d C16).
    #[test]
    fn an_aarch64_vm_vmlab_hv_refuses_is_an_error_naming_the_device() {
        let base = r#"template = "scratch" arch = "aarch64" profile = "linux-modern" disk = 10GiB"#;
        let es = hv_errs(
            &HvHost::kvm(),
            &format!(
                r#"vm "arm" {{ {base} cpu_model = "cortex-a72" tpm = true }}
  vm "plain" {{ {base} usb = true audio = true }}
  vm "pinned" {{ {base} hypervisor = "qemu" cpu_model = "cortex-a72" }}"#
            ),
        );
        assert_eq!(es.len(), 3, "{es:#?}");
        for word in ["a `cpu_model`", "a TPM"] {
            assert!(
                es.iter()
                    .any(|e| e.contains("vm \"arm\"") && e.contains(word) && e.contains("`virt`")),
                "{word}: {es:#?}"
            );
        }
        assert!(
            es.iter()
                .any(|e| e.contains("vm \"pinned\"") && e.contains("QEMU runs no machine")),
            "{es:#?}"
        );
    }

    #[test]
    fn qemu_args_on_vmlab_are_refused() {
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "x86_64/t" hypervisor = "vmlab" qemu_args = ["-no-hpet"] }"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("`qemu_args`") && m.contains("vm \"v\"")),
            "{es:#?}"
        );
        // QEMU runs no machine (phase 3d C16), so there is no escape hatch
        // left: naming it is the error.
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "aarch64/t" hypervisor = "qemu" qemu_args = ["-no-hpet"] }"#,
        );
        assert!(
            es.len() == 1 && es[0].contains("QEMU runs no machine"),
            "{es:#?}"
        );
    }

    #[test]
    fn automatic_x86_selection_refuses_what_vmlab_hv_cannot_run() {
        for setting in [
            r#"profile = "linux-modern" qemu_args = ["-no-hpet"]"#,
            r#"profile = "linux-modern" accel = "tcg""#,
        ] {
            let body = format!(
                r#"vm "v" {{ template = "scratch" arch = "x86_64" disk = 1GiB {setting} }}"#
            );
            let errors = hv_errs(&HvHost::kvm(), &body);
            assert_eq!(errors.len(), 1, "{body}: {errors:?}");
        }
        for setting in [
            r#"profile = "windows-legacy""#,
            r#"profile = "linux-modern" tsc = "host""#,
        ] {
            let body = format!(
                r#"vm "v" {{ template = "scratch" arch = "x86_64" disk = 1GiB {setting} }}"#
            );
            let errors = hv_errs(&HvHost::kvm(), &body);
            assert!(errors.is_empty(), "{body}: {errors:?}");
        }
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "scratch" arch = "x86_64" disk = 1GiB profile = "linux-modern" audio = true }"#,
        );
        assert!(es.is_empty(), "{es:?}");
    }

    #[test]
    fn tcg_and_another_arch_on_vmlab_are_refused() {
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "x86_64/t" hypervisor = "vmlab" accel = "tcg" }"#,
        );
        assert!(es.iter().any(|m| m.contains("accel = \"tcg\"")), "{es:#?}");
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "ppc64/t" hypervisor = "vmlab" }"#,
        );
        assert!(es.iter().any(|m| m.contains("ppc64")), "{es:#?}");
        // vmlab-hv emulates riscv64 too (phase 3b): `kvm` is refused there.
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "riscv64/t" hypervisor = "vmlab" accel = "kvm" }"#,
        );
        assert!(
            es.iter()
                .any(|m| m.contains("accel = \"kvm\"") && m.contains("riscv64")),
            "{es:#?}"
        );
        // vmlab-hv emulates aarch64 (phase 3d): `tcg` is accepted there, and
        // `kvm` is refused.
        let es = hv_errs(
            &HvHost::kvm(),
            r#"vm "v" { template = "aarch64/t" hypervisor = "vmlab" accel = "kvm" }"#,
        );
        assert!(es.iter().any(|m| m.contains("accel = \"kvm\"")), "{es:#?}");
        assert!(es.iter().all(|m| !m.contains("accel = \"tcg\"")), "{es:#?}");
    }

    #[test]
    fn a_container_on_vmlab_without_kvm_is_refused() {
        let host = HvHost {
            facts: HostFacts {
                arch: "x86_64".into(),
                kvm: false,
            },
            ..HvHost::kvm()
        };
        let es = hv_errs(
            &host,
            r#"container "c" { image = "alpine" hypervisor = "vmlab" }"#,
        );
        assert_eq!(es.len(), 1, "{es:#?}");
        assert!(es[0].contains("/dev/kvm"), "{es:#?}");
        // Automatic selection refuses it the same way: QEMU runs no x86
        // guest, so there is no fallback.
        let es = hv_errs(&host, r#"container "c" { image = "alpine" }"#);
        assert_eq!(es.len(), 1, "{es:#?}");
        assert!(es[0].contains("KVM is required"), "{es:#?}");
    }

    #[test]
    fn a_container_on_vmlab_on_another_arch_is_refused() {
        let host = HvHost {
            facts: HostFacts {
                arch: "aarch64".into(),
                kvm: true,
            },
            ..HvHost::kvm()
        };
        let es = hv_errs(
            &host,
            r#"container "c" { image = "alpine" hypervisor = "vmlab" }"#,
        );
        assert_eq!(es.len(), 1, "{es:#?}");
        assert!(es[0].contains("x86_64 only"), "{es:#?}");
    }

    /// A host default puts every machine of its kind on vmlab-hv, and the
    /// same refusals follow it there; a machine naming QEMU is refused for
    /// that alone.
    #[test]
    fn the_hosts_default_is_validated_like_a_declaration() {
        let host = HvHost {
            defaults: HypervisorDefaults {
                container: Some(HypervisorKind::Vmlab),
                vm: Some(HypervisorKind::Vmlab),
            },
            ..HvHost::kvm()
        };
        let es = hv_errs(
            &host,
            r#"container "c" { image = "alpine" }
vm "v" { template = "x86_64/t" accel = "tcg" }
vm "q" { template = "aarch64/t" hypervisor = "qemu" accel = "tcg" }"#,
        );
        assert_eq!(es.len(), 2, "{es:#?}");
        assert!(es[0].contains("vm \"v\""), "{es:#?}");
        assert!(
            es[1].contains("vm \"q\"") && es[1].contains("QEMU runs no machine"),
            "{es:#?}"
        );
    }

    #[test]
    fn an_unknown_hypervisor_is_a_schema_error() {
        let src = r#"import <vmlab.wcl>
lab "l" { container "c" { image = "alpine" hypervisor = "xen" } }"#;
        let tmp = std::env::temp_dir();
        assert!(load_lab_source(src, "<test>", &tmp).is_err());
    }
}
