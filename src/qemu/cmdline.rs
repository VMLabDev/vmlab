//! A VM's launch inputs and the host facts read for it (PRD §3, §5.2): the
//! runtime paths the lab daemon hands the hypervisor seam, the accelerator,
//! and the warnings `up` prints for what a launch drops. QEMU's argv builder
//! is gone with QEMU as a hypervisor (phase 3d C16); vmlab-hv's
//! `describe.rs` composes the machine from these.

use std::path::{Path, PathBuf};

use super::resolve::ResolvedVm;
use crate::config::model::MacAddr;
use crate::profiles::FirmwareKind;

/// One virtio-fs share a hypervisor serves in process
/// ([`VmPaths::hypervisor_shares`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HypervisorShare {
    /// The mount tag the guest mounts by.
    pub tag: String,
    /// The host directory exported.
    pub host: PathBuf,
    pub readonly: bool,
}

/// Per-VM runtime paths and attachments supplied by the lab daemon.
#[derive(Debug, Clone, Default)]
pub struct VmPaths {
    /// The host's Apple SMC key for a machine with `apple_smc` (§5.2), which
    /// vmlab-hv's description carries; its `Debug` is redacted.
    pub apple_smc_osk: Option<crate::config::host::AppleSmcOsk>,
    /// The host's PMP device name for macOS's CLPC on a macos-m1 VM (card
    /// #2915), which vmlab-hv's description carries; its `Debug` is
    /// redacted. `None` for every other VM and where the host sets none.
    pub apple_pmp_clpc_name: Option<vmlab_hv_proto::machine::ApplePmpName>,
    /// The host's value of the display firmware for a macos-m1 VM of a later
    /// macOS (card #3267), handled as the name above is.
    pub apple_dcp_interface: Option<vmlab_hv_proto::machine::AppleDcpInterface>,
    /// Where vmlab-hv keeps the key bags' state of a macOS that has them
    /// (card #3678): `sep-state` beside the disk.
    pub apple_sep_state: Option<PathBuf>,
    /// The user's fields for the state of a session (card #3694), when the
    /// machine has them: `sep-session` beside the disk.
    pub apple_sep_session: Option<PathBuf>,
    /// vmlab-agent channel (`vmlab.agent.0`): interactive terminals,
    /// streaming exec, file transfer, metrics — see `guest/agent-proto`.
    pub agent_sock: PathBuf,
    pub vnc_sock: PathBuf,
    /// vmlab-hv's native frame socket (§22, phase 2b), beside `vnc_sock`.
    /// QEMU has none and ignores it.
    pub display_sock: PathBuf,
    /// Primary disk qcow2 (linked clone or blank).
    pub primary_disk: PathBuf,
    /// The build of a macOS template syncs its primary disk itself after the
    /// boot (phase macos-m1, TB7). Never of a lab's VM: nothing that a user
    /// writes sets it.
    pub synced_by_build: bool,
    /// Additional disks in declaration order: (name, path).
    pub extra_disks: Vec<(String, PathBuf)>,
    /// CD-ROM attachments (paths to ISOs, including built media).
    pub cdroms: Vec<PathBuf>,
    /// Floppy attachment.
    pub floppy: Option<PathBuf>,
    /// NIC attachments in declaration order.
    pub nics: Vec<NicSpec>,
    /// Read-only UEFI CODE image for this VM's arch and secure-boot setting
    /// (`firmware::UefiFirmware::code`). Discovery probes the host, so the
    /// lab daemon does it once when it assembles these paths — this builder
    /// stays a pure function of what it is handed (ADR-0008).
    pub firmware_code: Option<PathBuf>,
    /// Reproducible SeaBIOS selected for q35 or legacy PC hardware.
    pub seabios_code: Option<PathBuf>,
    /// The selected firmware accepts connection hints without rewriting BootOrder.
    pub firmware_boot_hints: bool,
    pub firmware_resolution: Option<(u32, u32)>,
    /// Writable OVMF VARS copy for this VM (created by the lab daemon from
    /// the template in `firmware::UefiFirmware::vars_template`).
    pub ovmf_vars: Option<PathBuf>,
    /// The SBI firmware a riscv64 VM on vmlab-hv starts in M-mode before
    /// EDK2: OpenSBI's `fw_dynamic.bin` (`firmware::Sources::sbi`, phase 3b
    /// DESIGN.md F4). `None` for every other VM, and for a riscv64 VM on
    /// QEMU, which loads its own.
    pub sbi_firmware: Option<PathBuf>,
    /// The m1n1 Mach-O that vmlab-hv's boot stage loads on a `board =
    /// "j274"` VM (phase asahi B3, card Z15): the VM's `m1n1`, against the
    /// lab root. `None` for every other VM.
    pub m1n1: Option<PathBuf>,
    /// The macOS boot set a `board = "j274"` VM on the `macos-m1` profile
    /// boots (phase macos-m1, A1, A2): the files its template carries beside
    /// its disk. `None` for every other VM.
    pub macos_boot: Option<crate::template::macos::BootSet>,
    /// SeaBIOS JPEG splash, staged by the daemon for x86 SeaBIOS guests only.
    pub bootsplash: Option<PathBuf>,
    /// The VM's own boot logo as the 24-bit BMP vmlab's EDK2 builds read
    /// from fw_cfg (`bootsplash::EDK2_FW_CFG`, card #2888): OVMF, AAVMF and
    /// RISCV_VIRT. `None` shows the logo compiled into the firmware.
    pub boot_logo: Option<PathBuf>,
    /// swtpm control socket (when tpm enabled).
    pub tpm_sock: Option<PathBuf>,
    /// Serial console log file.
    pub serial_log: Option<PathBuf>,
    /// virtio-fs shares a hypervisor serves itself, in process, from the
    /// host directory (vmlab-hv, §22 phase 2e): no virtiofsd, no socket.
    /// QEMU has no such device and is never handed any.
    pub hypervisor_shares: Vec<HypervisorShare>,
    /// The host render node a `virgl`/`vulkan` GPU's `egl-headless` display
    /// renders on (`hostgpu::Sysfs::resolve`). Resolved by the lab daemon from
    /// sysfs; `None` leaves QEMU's choice.
    pub gpu_render_node: Option<PathBuf>,
    /// The host PCI address a `passthrough` GPU hands the guest: the
    /// declared host GPU the lab daemon picked (`hostgpu::render_plan`).
    pub gpu_passthrough: Option<String>,
    /// The other functions of that card that go with it on vmlab-hv, in
    /// function order ([`super::hostgpu::RenderPlan::passthrough_functions`]).
    /// This argv hands over the one address above.
    pub gpu_passthrough_functions: Vec<String>,
    /// The TSC frequency, in Hz, a `tsc = "host"` VM is pinned at under KVM
    /// (§5.2): the host's, read from KVM by the lab daemon at the VM's first
    /// start and kept (`tsc::probe_host_hz`). Required there; read nowhere
    /// else.
    pub tsc_hz: Option<u64>,
    /// The host's KVM virtualises the APIC — Intel APICv or AMD AVIC
    /// ([`host_apic_virtualization`]). A host fact the lab daemon reads once,
    /// like the firmware, so the builder stays pure: it decides whether a
    /// `hyperv` guest gets [`HYPERV_APICV_FLAG`] (§5.2).
    pub apic_virtualization: bool,
}

/// One NIC attachment of a VM launch.
#[derive(Debug, Clone)]
pub struct NicSpec {
    pub mac: MacAddr,
    /// Segment MTU; drives `host_mtu=` on virtio NICs so the guest can use
    /// a jumbo segment. `None`/1500 leaves the link at the default.
    pub mtu: Option<u16>,
    pub backend: NicBackend,
}

/// The network backend carried by the typed VM launch.
#[derive(Debug, Clone)]
pub enum NicBackend {
    /// Stream socket into the userspace switch (§9.1); the daemon listens,
    /// the hypervisor connects.
    Stream { sock: PathBuf },
    /// Descriptors retained by vmlab and sent to vmlab-hv over its control socket.
    /// The entries name `LaunchSpec::fds` mappings, not inherited descriptors.
    TapQueues {
        tap_fds: Vec<i32>,
        vhost_fds: Vec<i32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accel {
    Kvm,
    Tcg,
}

impl Accel {
    /// The accelerator vmlab-hv runs a guest of `arch` under: its emulator
    /// for an aarch64 or riscv64 guest (phases 3d, 3b), KVM for every other.
    /// The refusals of §22 vouch that KVM is usable before a start gets here;
    /// there is no TCG fallback for an x86 guest.
    pub fn for_guest(arch: &str) -> Self {
        if crate::config::hypervisor::emulated_guest(arch) {
            Accel::Tcg
        } else {
            Accel::Kvm
        }
    }
}

/// The QEMU system emulator arch for a template arch. `x86` (32-bit Windows
/// and friends) is a display-only alias: it runs on the x86_64 emulator/machine
/// (a 64-bit QEMU runs 32-bit guests), so it shows as `x86` in the store/list
/// but behaves like x86_64 everywhere below.
pub fn qemu_arch(arch: &str) -> &str {
    if arch == "x86" { "x86_64" } else { arch }
}

/// Whether this process can open KVM with the read/write access vmlab-hv needs.
/// This catches container/device permission failures that a path check misses.
pub fn kvm_available() -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(Path::new("/dev/kvm"))
        .is_ok()
}

/// Why a `nested = true` guest will not see VMX/SVM on this host, with the
/// fix — or None when there is nothing to say. The loaded x86 KVM module's
/// `nested` parameter is the whole question: off, `-cpu host` has no VMX/SVM
/// to pass through however the VM is declared (§5.2). No module loaded means
/// no x86 KVM at all, which the TCG fallback warning already covers.
pub fn host_nested_problem() -> Option<String> {
    host_nested_problem_in(Path::new("/sys/module"))
}

fn host_nested_problem_in(sys_module: &Path) -> Option<String> {
    for (module, feature) in [("kvm_intel", "VMX"), ("kvm_amd", "SVM")] {
        let param = sys_module.join(module).join("parameters/nested");
        let Ok(value) = std::fs::read_to_string(&param) else {
            continue;
        };
        let value = value.trim();
        // `Y`/`N` from kvm_intel, `1`/`0` from kvm_amd.
        if matches!(value, "Y" | "y" | "1") {
            return None;
        }
        return Some(format!(
            "nested = true, but the host's {module} has nested virtualisation off \
             ({} = {value}), so the guest sees no {feature} — enable it with \
             `echo \"options {module} nested=1\" | sudo tee /etc/modprobe.d/kvm-nested.conf` \
             and reload the module with no VM running \
             (`sudo modprobe -r {module} && sudo modprobe {module}`)",
            param.display(),
        ));
    }
    None
}

/// Whether the host's KVM virtualises the APIC: `kvm_intel`'s
/// `enable_apicv` or `kvm_amd`'s `avic`. Read where the runtime paths are
/// assembled and handed to the builder as
/// [`VmPaths::apic_virtualization`].
pub fn host_apic_virtualization() -> bool {
    host_apic_virtualization_in(Path::new("/sys/module"))
}

fn host_apic_virtualization_in(sys_module: &Path) -> bool {
    [("kvm_intel", "enable_apicv"), ("kvm_amd", "avic")]
        .iter()
        .any(|(module, param)| {
            std::fs::read_to_string(sys_module.join(module).join("parameters").join(param))
                .is_ok_and(|v| matches!(v.trim(), "Y" | "y" | "1"))
        })
}

/// Why a VM that resolved `hyperv = true` boots without the enlightenments
/// under `accel` — `None` when it gets them, or never asked. They are KVM's
/// (TCG does not implement them), x86's, and an addition to the host CPU, so
/// a named `cpu_model`, which decides the CPU alone, goes without (§5.2).
fn hyperv_skipped(vm: &ResolvedVm, accel: Accel) -> Option<&'static str> {
    if !vm.hyperv {
        None
    } else if qemu_arch(&vm.arch) != "x86_64" {
        Some("the enlightenments are x86 only")
    } else if accel == Accel::Tcg {
        Some("it runs under TCG, and the enlightenments are KVM's")
    } else if vm.cpu_model.is_some() {
        Some("a `cpu_model` names the CPU, and the enlightenments are added to the host CPU only")
    } else {
        None
    }
}

/// The line `up` prints for a VM whose own block set `hyperv = true` and
/// that boots without the enlightenments under `accel` (§5.2). `declared` is
/// the vm block's `hyperv`: one inherited from a template or a profile says
/// nothing, because a profile default is not something the lab author asked
/// for.
pub fn hyperv_not_applied(declared: Option<bool>, vm: &ResolvedVm, accel: Accel) -> Option<String> {
    if declared != Some(true) {
        return None;
    }
    hyperv_skipped(vm, accel).map(|why| {
        format!(
            "vm \"{}\": hyperv = true is not applied — {why}; it boots without the Hyper-V \
             enlightenments (PRD §5.2)",
            vm.name
        )
    })
}

/// Why a VM that resolved `tsc = "host"` boots without a pinned TSC under
/// `accel` — `None` when it gets one, or never asked. The frequency is read
/// from KVM, and `tsc-frequency` is an x86 CPU property (§5.2).
fn tsc_skipped(vm: &ResolvedVm, accel: Accel) -> Option<&'static str> {
    if vm.tsc.is_none() {
        None
    } else if accel == Accel::Tcg {
        Some("it runs under TCG, and the frequency is read from KVM")
    } else {
        None
    }
}

/// The line `up` prints for a VM that resolved `tsc = "host"` and boots
/// without a pinned TSC under `accel` (§5.2). Unlike `hyperv`, said for an
/// inherited one too: a guest that needs an invariant TSC — macOS — does not
/// boot without one, and its profile is where the setting usually comes
/// from.
pub fn tsc_not_applied(vm: &ResolvedVm, accel: Accel) -> Option<String> {
    tsc_skipped(vm, accel).map(|why| {
        format!(
            "vm \"{}\": tsc = \"host\" is not applied — {why}; it boots with QEMU's default \
             TSC, which a macOS guest does not boot with (PRD §5.2)",
            vm.name
        )
    })
}

/// The line `up` prints for a VM whose secure boot rests on a variable store
/// the guest's own kernel can rewrite (§5.2) — `None` for a VM without
/// secure boot, and for an x86_64 one. vmlab-hv opens an x86_64 store so
/// that only SMM writes it. A `virt` machine, vmlab-hv's for aarch64 or
/// QEMU's, gets the store as plain NOR flash ([`build_args`]) and has no
/// secure world to keep it in, so nothing above the guest kernel guards PK,
/// KEK, db and dbx. Said for an inherited `secure_boot` too: the profile or
/// the template is where it usually comes from.
pub fn secure_boot_store_unprotected(vm: &ResolvedVm) -> Option<String> {
    let exposed = vm.secure_boot
        && vm.firmware == Some(FirmwareKind::Ovmf)
        && qemu_arch(&vm.arch) != "x86_64";
    exposed.then(|| {
        format!(
            "vm \"{}\": secure_boot = true verifies what the firmware boots, but on {} the \
             UEFI variable store is flash the guest's own kernel can write — code running in \
             the guest kernel can replace its secure-boot keys or turn secure boot off, and \
             the change survives a reset; only an x86_64 guest's store is protected from its \
             OS (PRD §5.2)",
            vm.name, vm.arch
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::resolve::testing::resolved_vm as resolved;
    use super::*;

    /// `up` speaks only for a `hyperv = true` the vm block itself set and
    /// the launch drops; a profile's default that does not apply is silent.
    #[test]
    fn hyperv_not_applied_speaks_for_the_vm_block_only() {
        let profiles = crate::profiles::ProfileSet::shipped().unwrap();
        let resolve = |extra: &str| {
            let v = super::super::resolve::testing::vm(&format!(
                "vm \"w\" {{ template = \"scratch\" arch = \"x86_64\" profile = \"windows-11\" \
                 disk = 1GiB {extra} }}"
            ));
            let vm = super::super::resolve::resolve_vm(&v, None, &profiles).unwrap();
            (v.hyperv, vm)
        };
        // From the profile: silent under TCG and with a model.
        let (declared, inherited) = resolve("");
        assert_eq!(declared, None);
        assert_eq!(hyperv_not_applied(declared, &inherited, Accel::Tcg), None);
        let (declared, model) = resolve("cpu_model = \"Skylake-Client\"");
        assert_eq!(hyperv_not_applied(declared, &model, Accel::Kvm), None);
        // From the vm block: applied under KVM, said under TCG or a model.
        let (declared, own) = resolve("hyperv = true");
        assert_eq!(hyperv_not_applied(declared, &own, Accel::Kvm), None);
        let line = hyperv_not_applied(declared, &own, Accel::Tcg).unwrap();
        assert!(
            line.starts_with("vm \"w\": hyperv = true is not applied"),
            "{line}"
        );
        assert!(line.contains("TCG"), "{line}");
        let (declared, own_model) = resolve("hyperv = true cpu_model = \"Skylake-Client\"");
        let line = hyperv_not_applied(declared, &own_model, Accel::Kvm).unwrap();
        assert!(line.contains("cpu_model"), "{line}");
        // Turned off on the vm block: nothing to say.
        let (declared, off) = resolve("hyperv = false");
        assert_eq!(hyperv_not_applied(declared, &off, Accel::Tcg), None);
    }

    /// `tsc = "host"` is said when TCG leaves it off.
    #[test]
    fn a_pinned_tsc_is_said_under_tcg() {
        let vm = resolved("macos", "x86_64");
        let said = tsc_not_applied(&vm, Accel::Tcg).unwrap();
        assert!(said.contains("tsc = \"host\" is not applied"), "{said}");
        assert_eq!(tsc_not_applied(&vm, Accel::Kvm), None);
        assert_eq!(
            tsc_not_applied(&resolved("linux-modern", "x86_64"), Accel::Tcg),
            None
        );
    }

    #[test]
    fn host_nested_off_is_named_with_its_fix() {
        let sys = tempfile::tempdir().unwrap();
        assert_eq!(
            host_nested_problem_in(sys.path()),
            None,
            "no module: nothing to say"
        );

        let params = sys.path().join("kvm_amd/parameters");
        std::fs::create_dir_all(&params).unwrap();
        std::fs::write(params.join("nested"), "1\n").unwrap();
        assert_eq!(host_nested_problem_in(sys.path()), None);

        std::fs::write(params.join("nested"), "0\n").unwrap();
        let msg = host_nested_problem_in(sys.path()).unwrap();
        assert!(
            msg.contains("kvm_amd") && msg.contains("= 0") && msg.contains("SVM"),
            "{msg}"
        );
        assert!(msg.contains("options kvm_amd nested=1"), "{msg}");

        let sys = tempfile::tempdir().unwrap();
        let params = sys.path().join("kvm_intel/parameters");
        std::fs::create_dir_all(&params).unwrap();
        std::fs::write(params.join("nested"), "N\n").unwrap();
        let msg = host_nested_problem_in(sys.path()).unwrap();
        assert!(msg.contains("kvm_intel") && msg.contains("VMX"), "{msg}");
        std::fs::write(params.join("nested"), "Y\n").unwrap();
        assert_eq!(host_nested_problem_in(sys.path()), None);
    }

    #[test]
    fn host_apic_virtualization_reads_either_vendors_parameter() {
        let sys = tempfile::tempdir().unwrap();
        assert!(!host_apic_virtualization_in(sys.path()), "no module");

        let amd = sys.path().join("kvm_amd/parameters");
        std::fs::create_dir_all(&amd).unwrap();
        std::fs::write(amd.join("avic"), "N\n").unwrap();
        assert!(!host_apic_virtualization_in(sys.path()));
        std::fs::write(amd.join("avic"), "Y\n").unwrap();
        assert!(host_apic_virtualization_in(sys.path()));

        let sys = tempfile::tempdir().unwrap();
        let intel = sys.path().join("kvm_intel/parameters");
        std::fs::create_dir_all(&intel).unwrap();
        std::fs::write(intel.join("enable_apicv"), "N\n").unwrap();
        assert!(!host_apic_virtualization_in(sys.path()));
        std::fs::write(intel.join("enable_apicv"), "Y\n").unwrap();
        assert!(host_apic_virtualization_in(sys.path()));
    }
}
