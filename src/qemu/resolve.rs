//! Hardware inheritance (PRD §5.2): VM block > template > profile. The
//! profile's defaults are the floor; `scratch` VMs have no template layer
//! (§6.5), and containers have no template layer either — a container is
//! declaration > profile.
//!
//! This is the only implementation of that precedence, for both machine
//! kinds, and nothing mirrors it (ADR-0008). The resolved shapes differ
//! because the hardware surfaces differ: a container micro-VM has no
//! firmware, TPM, display or disk bus to choose.

use std::path::PathBuf;

use crate::config::model::{
    AccelMode, Board, Container, Firmware, Gpu, InputDevices, SecureBootKeys, TemplateRef, TscMode,
    Vm,
};
use crate::profiles::{
    AgentTransport, DiskBus, FirmwareKind, InputTransport, Machine, Profile, ProfileSet,
};
use crate::qemu::cmdline::qemu_arch;
use crate::template::TemplateMeta;

/// Fully resolved hardware for one VM — input to the cmdline builder.
#[derive(Debug, Clone)]
pub struct ResolvedVm {
    pub name: String,
    /// Effective profile name (vm.profile > template.profile), if any —
    /// consumers like SMB mount-command selection key off it.
    pub profile: Option<String>,
    pub guest_os: crate::profiles::GuestOs,
    pub arch: String,
    pub cpus: u32,
    /// Bytes.
    pub memory: u64,
    pub balloon: bool,
    pub machine: String,
    /// The single-board computer the VM is (phase raspi RV1), VM >
    /// template. A board decides its machine, its devices and its boot:
    /// `machine` is `raspi`, there is no firmware, and its disk is the SD
    /// card.
    pub board: Option<Board>,
    pub root_ramdisk: Option<crate::config::model::RootRamDisk>,
    /// The VM's own `apple_pmp_clpc_name` (card #2915), never inherited.
    pub apple_pmp_clpc_name: Option<vmlab_hv_proto::machine::ApplePmpName>,
    pub firmware: Option<FirmwareKind>,
    pub secure_boot: bool,
    /// The VM boots the UEFI build that can do secure boot: under
    /// `secure_boot`, or under OVMF with it off where the profile asks for
    /// `secure_boot_capable` (setup mode on a blank store, enforcing
    /// nothing). Off for SeaBIOS.
    pub secure_boot_firmware: bool,
    /// What the VM's UEFI variable store starts from under secure boot
    /// (§5.2). Read only when `secure_boot` is on.
    pub key_store: KeyStore,
    pub tpm: bool,
    /// Boot with the hot-plug xHCI controller (`id=usbx`) host USB devices
    /// attach to (§5.2.1). VM > profile: a template does not carry it, since
    /// what a VM may have plugged into it is a property of the lab, not of
    /// the image.
    pub usb: bool,
    /// A sound card on the host's audio session (§11), and the host
    /// microphone as its capture stream. The VM's own, never inherited: a
    /// lab says whether its machines make noise, not the image.
    pub audio: bool,
    pub microphone: bool,
    /// The window device of the apps console, as its shared-memory size in
    /// bytes (None = absent). The VM's own, never inherited, like `audio`.
    pub window_device: Option<u64>,
    pub disk_bus: DiskBus,
    pub nic_model: String,
    /// VGA/display device QEMU name (None = profile said nothing and the
    /// gpu block supplies the display device instead).
    pub display_device: Option<String>,
    /// The agent channel's device (§7.4) — see [`AgentTransport`].
    pub agent_transport: AgentTransport,
    /// How scripted input reaches the guest (QMP vs VNC).
    pub input_transport: InputTransport,
    /// The guest shuts down on an ACPI power-button press (§7.2) — the
    /// profile's, true when it says nothing. What the stop ladder plans
    /// from ([`crate::labd::stop_plan`]).
    pub acpi_shutdown: bool,
    /// Allow emulator quit when sealing a guest that cannot power itself off.
    pub seal_allow_quit: bool,
    /// The guest mounts virtiofs natively (profile capability) — with a
    /// host virtiofsd, `transport = "auto"` shares attach as vhost-user-fs
    /// devices instead of SMB (§7.5).
    pub virtiofs: bool,
    /// The `nested` flag from the vm block (§5.2). Under KVM on x86 it
    /// decides whether the guest's CPU carries VMX/SVM: `-cpu host` exposes
    /// them, so without it the builder masks both. A VM-only setting — a
    /// template's `nested` reaches its build VM, never the VMs made from it
    /// (ADR-0009), and profiles do not carry it.
    pub nested: bool,
    /// QEMU `-rtc base=` (§7.3): the clock is declared on the VM alone,
    /// never inherited; what the guest reads the RTC as — UTC, or local time
    /// for the profiles that cannot read it any other way — is the profile's.
    /// `None` keeps QEMU's default, the host's UTC time.
    pub rtc_base: Option<String>,
    /// What the PIT does with ticks the guest missed (§5.3). The profile's:
    /// it is a property of the guest OS, like `rtc`.
    pub pit_ticks: crate::profiles::PitTicks,
    /// The QEMU `-cpu` model (§5.2), VM > template > profile. `None` keeps
    /// the accelerator default — the host CPU under KVM, `max` under TCG.
    /// Named for guests the host CPU's CPUID breaks (Windows 9x Setup on a
    /// modern host), and exclusive with `nested`: the model decides the
    /// CPU features, so there is no host VMX/SVM left to pass through.
    pub cpu_model: Option<String>,
    /// Hyper-V enlightenments (§5.2), VM > template > profile, off when no
    /// layer says. What it asks for; whether the `-cpu` string carries them
    /// is the builder's call, which needs the accelerator and the model.
    pub hyperv: bool,
    /// The Apple SMC device a macOS guest checks for (§5.2), VM > template >
    /// profile, off when no layer says.
    pub apple_smc: bool,
    /// The keyboard and pointer devices (§5.2), VM > template > profile,
    /// PS/2 keyboard and USB tablet when no layer says.
    pub input: InputDevices,
    /// The guest's TSC (§5.2), VM > template > profile, QEMU's default when
    /// no layer says. What it asks for: the frequency `host` pins is read
    /// from KVM by the lab daemon at start and handed to the builder.
    pub tsc: Option<TscMode>,
    /// The accelerator a layer asked for (§5.2), VM > template > profile,
    /// with the layer that asked. vmlab-hv takes none as a choice: what a
    /// guest runs under is [`crate::qemu::Accel::for_guest`], and a request
    /// that disagrees is one of the refusals of §22.
    pub accel: Option<AccelRequest>,
    pub gpu: Option<Gpu>,
    pub qemu_args: Vec<String>,
}

/// Fully resolved hardware for one container micro-VM — input to vmlab-hv's
/// container description.
///
/// Deliberately smaller than [`ResolvedVm`]: firmware, secure boot, TPM,
/// disk bus, NIC model, display and GPU do not apply to a micro-VM that
/// direct-boots the guest asset, so they are absent here rather than
/// defaulted somewhere else (ADR-0008).
#[derive(Debug, Clone)]
pub struct ResolvedContainer {
    pub name: String,
    pub arch: String,
    pub cpus: u32,
    /// Bytes.
    pub memory: u64,
    /// The RTC base for a fixed clock (§7.3).
    pub rtc_base: Option<String>,
}

/// A declared `accel`, and where it was declared — rendered for messages,
/// because a launch refusing on it has to say which layer to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccelRequest {
    pub mode: AccelMode,
    /// How the declaring layer reads in a message ("the template", …).
    pub from: String,
}

/// What a secure-boot VM's per-VM UEFI variable store is first copied from
/// (§5.2) — resolved VM > template > profile like every other hardware
/// field, with Microsoft's enrolled keys as vmlab's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStore {
    /// The bundled VARS with Microsoft's (and Debian's) keys enrolled.
    Microsoft,
    /// The blank VARS: the firmware starts in setup mode and the guest
    /// enrolls its own keys, which the per-VM copy then keeps.
    Setup,
    /// A pre-enrolled VARS file the vm block names, as declared — relative
    /// to the lab root (the lab daemon roots it).
    File(PathBuf),
    /// The pre-enrolled VARS file the template carries beside its disk.
    Template,
}

impl KeyStore {
    /// How template metadata records this store: a file — the vm block's or
    /// a template's — is `vars`, stored beside the disk.
    pub fn recorded(&self) -> SecureBootKeys {
        match self {
            KeyStore::Microsoft => SecureBootKeys::Microsoft,
            KeyStore::Setup => SecureBootKeys::Setup,
            KeyStore::File(_) | KeyStore::Template => SecureBootKeys::Vars,
        }
    }

    /// Microsoft's keys — what secure boot meant before the store was a
    /// choice, and still means when nothing names one.
    pub fn is_default(&self) -> bool {
        *self == KeyStore::Microsoft
    }

    /// How the declaration reads in a message.
    fn describe(&self) -> String {
        match self {
            KeyStore::Microsoft => "secure_boot_keys = \"microsoft\"".to_string(),
            KeyStore::Setup => "secure_boot_keys = \"setup\"".to_string(),
            KeyStore::File(p) => format!("secure_boot_vars = \"{}\"", p.display()),
            KeyStore::Template => "a pre-enrolled VARS file".to_string(),
        }
    }

    pub(crate) fn of_keys(keys: SecureBootKeys) -> Self {
        match keys {
            SecureBootKeys::Microsoft => KeyStore::Microsoft,
            SecureBootKeys::Setup => KeyStore::Setup,
            SecureBootKeys::Vars => KeyStore::Template,
        }
    }
}

/// Which layer of the §5.2 precedence chain supplied a resolved value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Vm,
    Template,
    Profile,
    /// Nothing declared it — vmlab's own fallback applied.
    Default,
}

/// Firmware and secure boot, each tagged with the layer it came from. The
/// two resolve together because they only mean anything together: secure
/// boot is a property of the UEFI build, and a caller reporting a conflict
/// between them has to name where each side was inherited from — either may
/// have come from a layer the lab author never looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareChoice {
    pub firmware: Option<FirmwareKind>,
    pub firmware_layer: Layer,
    pub secure_boot: bool,
    pub secure_boot_layer: Layer,
}

impl FirmwareChoice {
    /// Secure boot was asked for but the resolved firmware cannot deliver
    /// it. SeaBIOS has no secure boot at all, and unset firmware means
    /// SeaBIOS on x86 — the QEMU default the cmdline builder relies on.
    pub fn secure_boot_unsupported(&self) -> bool {
        self.secure_boot && self.firmware != Some(FirmwareKind::Ovmf)
    }

    /// Why the combination cannot work, naming the layer each side came
    /// from — either may have been inherited from somewhere the lab author
    /// never looked. One wording, whether validation reports it against a
    /// source span or the resolver refuses to boot on it.
    pub fn conflict_message(&self, machine: &str, profile_name: Option<&str>) -> String {
        let from_secure_boot = self.secure_boot_layer.label(profile_name);
        match self.firmware {
            Some(_) => format!(
                "vm \"{machine}\": secure_boot = true (from {from_secure_boot}) but firmware = \
                 \"seabios\" (from {}) — secure boot needs UEFI, so it would be ignored silently \
                 (PRD §5.2)",
                self.firmware_layer.label(profile_name),
            ),
            None => format!(
                "vm \"{machine}\": secure_boot = true (from {from_secure_boot}) but no firmware \
                 is set, so the VM boots SeaBIOS (the QEMU default on x86) — secure boot needs \
                 UEFI, set `firmware = \"ovmf\"` (PRD §5.2)"
            ),
        }
    }
}

impl Layer {
    /// Precedence: lower outranks higher (the vm block is 0).
    fn rank(self) -> u8 {
        match self {
            Layer::Vm => 0,
            Layer::Template => 1,
            Layer::Profile => 2,
            Layer::Default => 3,
        }
    }

    /// How this layer reads in an error message.
    pub fn label(self, profile_name: Option<&str>) -> String {
        match self {
            Layer::Vm => "the vm block".to_string(),
            Layer::Template => "the template".to_string(),
            Layer::Profile => match profile_name {
                Some(name) => format!("profile \"{name}\""),
                None => "the profile".to_string(),
            },
            Layer::Default => "vmlab's default".to_string(),
        }
    }
}

/// First layer that declared a value, and which layer that was.
pub fn resolve_apple_smc(
    vm: &Vm,
    template: Option<&TemplateMeta>,
    profile: &Profile,
) -> Option<(bool, Layer)> {
    pick(
        vm.apple_smc,
        template.and_then(|t| t.apple_smc),
        profile.apple_smc,
    )
}

fn pick<T>(vm: Option<T>, template: Option<T>, profile: Option<T>) -> Option<(T, Layer)> {
    vm.map(|v| (v, Layer::Vm))
        .or_else(|| template.map(|v| (v, Layer::Template)))
        .or_else(|| profile.map(|v| (v, Layer::Profile)))
}

/// The effective profile name: the VM's own, else the one its template
/// recorded (§5.2).
pub fn effective_profile_name(lab_vm: &Vm, template: Option<&TemplateMeta>) -> Option<String> {
    lab_vm
        .profile
        .clone()
        .or_else(|| template.and_then(|t| t.profile.clone()))
}

/// The profiles whose VMs get the apps console's window device when the vm
/// block does not say (apps console AC11, Q1): the Windows guests the console
/// path serves, Windows 11 and Windows Server 2022 and later (Q6). Every
/// machine runs on vmlab-hv (§22.8), so this is the whole of "a Windows
/// profile on vmlab-hv". A VM of another profile has it only with
/// `window_device = true`.
pub fn window_device_by_default(profile: Option<&str>) -> bool {
    matches!(profile, Some("windows-11" | "windows-server"))
}

/// Whether a VM has the window device: `window_device` when the vm block
/// says, else [`window_device_by_default`] for an x86_64 q35 machine on
/// OVMF that boots with Secure Boot off, the one place the device can run
/// (D9). The default never turns on a device that validation would refuse.
fn window_device_on(
    declared: Option<bool>,
    profile: Option<&str>,
    arch: &str,
    machine: &str,
    firmware: Option<FirmwareKind>,
    secure_boot: bool,
) -> bool {
    declared.unwrap_or_else(|| {
        window_device_by_default(profile)
            && arch == "x86_64"
            && machine == Machine::Q35.qemu_name()
            && firmware == Some(FirmwareKind::Ovmf)
            && !secure_boot
    })
}

/// The arch a VM runs at: a store template names it in its reference,
/// every other kind has to declare it (§6.4/§6.5). `None` is a validation
/// error elsewhere.
pub fn vm_arch(lab_vm: &Vm) -> Option<String> {
    match &lab_vm.template {
        TemplateRef::Scratch | TemplateRef::Registry { .. } => lab_vm.arch.clone(),
        TemplateRef::Store { arch, .. } => Some(arch.clone()),
    }
}

/// The floor for a VM that names no profile: `custom`'s "assume nothing"
/// (§5.3), except that the agent channel is vmlab's own, not the guest's.
pub fn default_profile() -> Profile {
    Profile {
        agent_transport: AgentTransport::VirtioSerial,
        ..Profile::default()
    }
}

/// The QEMU `-cpu` model a VM resolves to, and the layer that named it —
/// `None` when no layer does. Split out of [`resolve_vm`] so validation can
/// name the layer a `nested` conflict was inherited from (§5.1).
pub fn resolve_cpu_model(
    lab_vm: &Vm,
    template: Option<&TemplateMeta>,
    profile: &Profile,
) -> Option<(String, Layer)> {
    pick(
        lab_vm.cpu_model.clone(),
        template.and_then(|t| t.cpu_model.clone()),
        profile.cpu_model.clone(),
    )
}

/// The accelerator a VM asks for, and the layer that asked — `None` when
/// no layer does. Split out of [`resolve_vm`] so validation can name the
/// layer a `nested` conflict was inherited from (§5.1).
pub fn resolve_accel(
    lab_vm: &Vm,
    template: Option<&TemplateMeta>,
    profile: &Profile,
) -> Option<(AccelMode, Layer)> {
    pick(lab_vm.accel, template.and_then(|t| t.accel), profile.accel)
}

/// Why `nested = true` cannot stand beside `accel = "tcg"`: nested
/// virtualisation is the host CPU's VMX/SVM passed through, which only KVM
/// has. One wording, whether validation or the resolver refuses.
pub fn nested_tcg_conflict(machine: &str, layer: Layer, profile_name: Option<&str>) -> String {
    format!(
        "vm \"{machine}\": nested = true but accel = \"tcg\" (from {}) — nested \
         virtualisation passes the host CPU's VMX/SVM through, which needs KVM; drop `nested` \
         or the `accel` (PRD §5.2)",
        layer.label(profile_name),
    )
}

/// Why `nested = true` cannot stand beside a named CPU model. `nested` is a
/// vm-block flag only, but the model may have been inherited from a layer
/// the lab author never looked at, so the message names it. One wording,
/// whether validation reports it against a span or the resolver refuses.
pub fn nested_cpu_model_conflict(
    machine: &str,
    model: &str,
    layer: Layer,
    profile_name: Option<&str>,
) -> String {
    format!(
        "vm \"{machine}\": nested = true but cpu_model = \"{model}\" (from {}) — a named CPU \
         model decides the guest's CPU features, so there is no host VMX/SVM for `nested` to \
         pass through; drop `nested` or the `cpu_model` (PRD §5.2)",
        layer.label(profile_name),
    )
}

/// Resolve firmware and secure boot for one VM. Split out of
/// [`resolve_vm`] so validation can reach the same chain — and the layers
/// behind it — without a template store or a full resolve (§5.1).
pub fn resolve_firmware(
    lab_vm: &Vm,
    template: Option<&TemplateMeta>,
    profile: &Profile,
    arch: &str,
) -> FirmwareChoice {
    let (firmware, firmware_layer) = match pick(
        lab_vm.firmware.map(firmware_kind),
        template.and_then(|t| t.firmware.as_deref().and_then(meta_firmware)),
        profile.firmware,
    ) {
        Some((f, layer)) => (Some(f), layer),
        // The `virt` machine (non-x86) has no SeaBIOS fallback, so a guest
        // that named no firmware would be unbootable — default it to UEFI.
        None => (
            (arch != "x86_64").then_some(FirmwareKind::Ovmf),
            Layer::Default,
        ),
    };
    let (secure_boot, secure_boot_layer) = pick(
        lab_vm.secure_boot,
        template.and_then(|t| t.secure_boot),
        profile.secure_boot,
    )
    .unwrap_or((false, Layer::Default));
    FirmwareChoice {
        firmware,
        firmware_layer,
        secure_boot,
        secure_boot_layer,
    }
}

/// The key store a VM's secure boot starts from, and the layer that named
/// it (§5.2). A layer names one through `secure_boot_vars` (the vm block
/// only — a pre-enrolled file the lab carries) or `secure_boot_keys`; a
/// template recording `vars` names the file stored beside its disk. Split
/// out of [`resolve_vm`] so validation can name the layer (§5.1).
pub fn resolve_key_store(
    lab_vm: &Vm,
    template: Option<&TemplateMeta>,
    profile: &Profile,
) -> (KeyStore, Layer) {
    pick(
        lab_vm
            .secure_boot_vars
            .clone()
            .map(KeyStore::File)
            .or(lab_vm.secure_boot_keys.map(KeyStore::of_keys)),
        template.and_then(|t| t.secure_boot_keys.map(KeyStore::of_keys)),
        profile.secure_boot_keys.map(KeyStore::of_keys),
    )
    .unwrap_or((KeyStore::Microsoft, Layer::Default))
}

/// Why a key store cannot stand where it was declared: it only means
/// anything under secure boot, and secure boot is off — or there is no UEFI
/// to run it, which [`FirmwareChoice::conflict_message`] already reports
/// when secure boot is on. `None` when there is nothing to report.
///
/// A key store inherited from below the layer that turned secure boot off
/// is not a conflict: a vm block saying `secure_boot = false` over a template
/// built with `setup` has decided, and the template's store is moot.
pub fn key_store_conflict(
    machine: &str,
    store: &KeyStore,
    store_layer: Layer,
    firmware: &FirmwareChoice,
    profile_name: Option<&str>,
) -> Option<String> {
    if store.is_default()
        || firmware.secure_boot
        || store_layer.rank() > firmware.secure_boot_layer.rank()
    {
        return None;
    }
    let secure_boot = match firmware.secure_boot_layer {
        Layer::Default => "secure_boot is not set (vmlab's default is false)".to_string(),
        layer => format!("secure_boot = false (from {})", layer.label(profile_name)),
    };
    Some(format!(
        "vm \"{machine}\": {} (from {}) but {secure_boot} — a UEFI key store only means anything \
         under secure boot; set `secure_boot = true` (with `firmware = \"ovmf\"`) or drop it \
         (PRD §5.2)",
        store.describe(),
        store_layer.label(profile_name),
    ))
}

fn firmware_kind(f: Firmware) -> FirmwareKind {
    match f {
        Firmware::Ovmf => FirmwareKind::Ovmf,
        Firmware::Seabios => FirmwareKind::Seabios,
    }
}

/// Template metadata records a firmware as free text, so a store entry can name
/// a spelling this build cannot read — that one resolves to nothing and the
/// layer below decides.
fn meta_firmware(s: &str) -> Option<FirmwareKind> {
    Firmware::parse(s).map(firmware_kind)
}

/// The `display` values a template's metadata may carry: vmlab's own names
/// and QEMU's display devices by name, with no properties. Template metadata
/// comes from any registry, and whatever passes here becomes the whole value
/// of a `-device` argument, so this is a closed list and not a syntax check —
/// `loader,file=…` is a device too. A lab file's `display` is not held to it:
/// a lab file already has `qemu_args`.
pub const TEMPLATE_DISPLAYS: &[&str] = &[
    "std",
    "qxl",
    "virtio-vga",
    "virtio-gpu",
    "vmware",
    "VGA",
    "cirrus-vga",
    "qxl-vga",
    "virtio-gpu-pci",
    "vmware-svga",
    "bochs-display",
    "ramfb",
    "ati-vga",
];

fn display_device_name(d: &str, arch: &str) -> String {
    let x86 = arch == "x86_64" || arch == "x86";
    match d {
        "qxl" => "qxl-vga".to_string(),
        // VGA-compatible virtio GPU: a real WDDM/DRM device the in-guest virtio
        // driver binds, while still exposing a legacy VGA framebuffer so the VNC
        // console / build OCR work before that driver loads. Preferred default
        // for guests that have a virtio GPU driver (Windows' modern shell
        // fail-fasts on the Basic Display Adapter). The non-x86 `virt` machine
        // has no legacy VGA, so virtio-vga is unavailable there — fall back to
        // the pure virtio GPU, which the same driver binds.
        "virtio-vga" if !x86 => "virtio-gpu-pci".to_string(),
        "virtio-vga" => "virtio-vga".to_string(),
        // Pure virtio GPU, no VGA compatibility.
        "virtio-gpu" => "virtio-gpu-pci".to_string(),
        "std" => "VGA".to_string(),
        // VMware's SVGA II: what macOS drives without a GPU driver of its
        // own — there is no Apple virtio GPU driver on x86.
        "vmware" => "vmware-svga".to_string(),
        other => other.to_string(), // power users may name a QEMU device directly
    }
}

/// Resolve a VM's effective hardware. `template` is the store metadata for
/// its backing template (None for scratch). The effective profile comes
/// from vm.profile > template.profile; an unknown name is a validation
/// error long before this runs.
pub fn resolve_vm(
    lab_vm: &Vm,
    template: Option<&TemplateMeta>,
    profiles: &ProfileSet,
) -> anyhow::Result<ResolvedVm> {
    // Refused whether or not this VM restates `display`: the string would be
    // the device of the next VM that does not.
    if let Some(t) = template {
        t.ensure_resource_limits()?;
        t.ensure_known_display()?;
    }
    let profile_name = effective_profile_name(lab_vm, template);
    let default_profile = default_profile();
    let profile = match &profile_name {
        Some(name) => profiles
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("unknown profile \"{name}\""))?,
        None => &default_profile,
    };

    let arch = vm_arch(lab_vm)
        .ok_or_else(|| anyhow::anyhow!("vm \"{}\" needs an explicit arch", lab_vm.name))?;

    let machine = if arch == "x86_64" || arch == "x86" {
        // `x86` is a display-only alias that runs on the x86_64 emulator, so it
        // uses the same i440fx/q35 machines from the profile.
        profile
            .machine
            .unwrap_or(Machine::Q35)
            .qemu_name()
            .to_string()
    } else if arch == "riscv64" {
        // RISC-V Linux guests currently boot via device-tree; ACPI consumer
        // support is still WIP, so pin acpi=off on the generic virt platform.
        "virt,acpi=off".to_string()
    } else {
        // Other non-x86 system emulators use the generic virtual platform.
        "virt".to_string()
    };

    let board = lab_vm.board.or(template.and_then(|t| t.board));
    // A board's machine is the board: the firmware stage of vmlab-hv boots
    // a Raspberry Pi from its SD card, and its boot stage an Apple M1
    // machine from the m1n1 Mach-O, with no firmware a layer could choose.
    let machine = match board {
        Some(board) => board.machine_name().to_string(),
        None => machine,
    };
    let mut firmware_choice = resolve_firmware(lab_vm, template, profile, &arch);
    if board.is_some() {
        firmware_choice.firmware = None;
    }
    if (lab_vm.firmware_network_stack
        || lab_vm.firmware_debug
        || lab_vm.firmware_width.is_some()
        || lab_vm.firmware_height.is_some())
        && (qemu_arch(&arch) != "x86_64" || firmware_choice.firmware != Some(FirmwareKind::Ovmf))
    {
        anyhow::bail!(
            "vm \"{}\": firmware network, debug and resolution options need x86_64 OVMF",
            lab_vm.name
        );
    }
    if lab_vm.firmware_width.is_some() != lab_vm.firmware_height.is_some()
        || lab_vm
            .firmware_width
            .is_some_and(|width| !(320..=8192).contains(&width))
        || lab_vm
            .firmware_height
            .is_some_and(|height| !(200..=8192).contains(&height))
    {
        anyhow::bail!(
            "vm \"{}\": firmware_width and firmware_height must be paired within 320..8192 by 200..8192",
            lab_vm.name
        );
    }
    // Validation rejects this combination against the source span, but it
    // cannot always see the template layer — a registry template is not
    // pulled at validate time. By the time a machine resolves, every layer
    // is in hand: refuse rather than boot a VM whose secure boot would be
    // dropped on the floor (§5.2).
    if firmware_choice.secure_boot_unsupported() {
        anyhow::bail!(firmware_choice.conflict_message(&lab_vm.name, profile_name.as_deref()));
    }

    let (key_store, key_store_layer) = resolve_key_store(lab_vm, template, profile);
    // As for secure boot itself: validation cannot always see the template
    // layer, so the resolver refuses too.
    if let Some(why) = key_store_conflict(
        &lab_vm.name,
        &key_store,
        key_store_layer,
        &firmware_choice,
        profile_name.as_deref(),
    ) {
        anyhow::bail!(why);
    }

    let cpu_model = resolve_cpu_model(lab_vm, template, profile);
    // Validation reports this too, but like secure boot it cannot always see
    // the template layer; every layer is in hand here.
    if lab_vm.nested
        && let Some((model, layer)) = &cpu_model
    {
        anyhow::bail!(nested_cpu_model_conflict(
            &lab_vm.name,
            model,
            *layer,
            profile_name.as_deref()
        ));
    }

    let accel = resolve_accel(lab_vm, template, profile);
    // As for `cpu_model`: validation cannot always see the template layer.
    if lab_vm.nested
        && let Some((AccelMode::Tcg, layer)) = accel
    {
        anyhow::bail!(nested_tcg_conflict(
            &lab_vm.name,
            layer,
            profile_name.as_deref()
        ));
    }
    let accel = accel.map(|(mode, layer)| AccelRequest {
        mode,
        from: layer.label(profile_name.as_deref()),
    });

    let apple_smc = resolve_apple_smc(lab_vm, template, profile);
    let tsc = pick(lab_vm.tsc, template.and_then(|t| t.tsc), profile.tsc);
    // Both are x86 devices and properties — an ISA device and an x86 CPU
    // property — so a VM of another arch that inherited one cannot boot.
    if qemu_arch(&arch) != "x86_64" {
        let x86_only = [
            apple_smc
                .filter(|(on, _)| *on)
                .map(|(_, layer)| ("apple_smc = true", layer)),
            tsc.map(|(_, layer)| ("tsc = \"host\"", layer)),
        ];
        if let Some((what, layer)) = x86_only.into_iter().flatten().next() {
            anyhow::bail!(
                "vm \"{}\": {what} (from {}) is x86 only, and this VM is {arch} (PRD §5.2)",
                lab_vm.name,
                layer.label(profile_name.as_deref()),
            );
        }
    }

    let display_device = lab_vm
        .display
        .clone()
        .or_else(|| template.and_then(|t| t.display.clone()))
        .or_else(|| profile.display.clone())
        .map(|d| display_device_name(&d, &arch));

    let window_device = window_device_on(
        lab_vm.window_device,
        profile_name.as_deref(),
        &arch,
        &machine,
        firmware_choice.firmware,
        firmware_choice.secure_boot,
    )
    .then(|| {
        lab_vm
            .window_device_memory
            .unwrap_or_else(vmlab_hv_proto::machine::WindowDisplay::default_memory_bytes)
    });

    // A board only takes a profile default that matches one of its RAM sizes.
    let memory = lab_vm
        .memory
        .or(template.and_then(|t| t.memory))
        .or(profile
            .memory
            .filter(|m| board.is_none_or(|b| b.ram_sizes().contains(m))))
        .unwrap_or(board.map_or(2 << 30, Board::default_ram));
    if memory == 0 {
        anyhow::bail!("vm \"{}\": memory must be positive", lab_vm.name);
    }

    Ok(ResolvedVm {
        name: lab_vm.name.clone(),
        profile: profile_name,
        guest_os: profile
            .guest_os()
            .unwrap_or(crate::profiles::GuestOs::Linux),
        arch,
        balloon: lab_vm.balloon,
        cpus: lab_vm
            .cpus
            .or(template.and_then(|t| t.cpus))
            .or(profile.cpus)
            .unwrap_or(board.map_or(2, |_| Board::DEFAULT_CPUS)),
        memory,
        machine,
        board,
        root_ramdisk: lab_vm.root_ramdisk.clone(),
        apple_pmp_clpc_name: lab_vm.apple_pmp_clpc_name.clone(),
        firmware: firmware_choice.firmware,
        secure_boot: firmware_choice.secure_boot,
        secure_boot_firmware: firmware_choice.secure_boot
            || (firmware_choice.firmware == Some(FirmwareKind::Ovmf)
                && profile.secure_boot_capable == Some(true)),
        key_store,
        tpm: lab_vm
            .tpm
            .or(template.and_then(|t| t.tpm))
            .or(profile.tpm)
            .unwrap_or(false),
        usb: lab_vm.usb.or(profile.usb).unwrap_or(false),
        audio: lab_vm.audio,
        microphone: lab_vm.microphone,
        window_device,
        disk_bus: profile.disk_bus.unwrap_or(DiskBus::Virtio),
        nic_model: profile
            .nic_model
            .clone()
            .unwrap_or_else(|| "virtio-net-pci".to_string()),
        display_device,
        agent_transport: profile.agent_transport,
        input_transport: profile.input_transport,
        acpi_shutdown: profile.acpi_shutdown.unwrap_or(true),
        seal_allow_quit: profile.seal_allow_quit,
        virtiofs: profile.virtiofs,
        nested: lab_vm.nested,
        rtc_base: lab_vm.clock.rtc_base_for(profile.rtc),
        pit_ticks: profile.pit_ticks,
        cpu_model: cpu_model.map(|(model, _)| model),
        hyperv: pick(
            lab_vm.hyperv,
            template.and_then(|t| t.hyperv),
            profile.hyperv,
        )
        .is_some_and(|(on, _)| on),
        apple_smc: apple_smc.is_some_and(|(on, _)| on),
        input: pick(lab_vm.input, template.and_then(|t| t.input), profile.input)
            .map_or(InputDevices::Ps2, |(input, _)| input),
        tsc: tsc.map(|(tsc, _)| tsc),
        accel,
        gpu: lab_vm.gpu.clone(),
        qemu_args: lab_vm.qemu_args.clone(),
    })
}

/// Resolve a container's micro-VM hardware: the same precedence chain as
/// [`resolve_vm`], minus the template layer a container does not have.
///
/// `cpus` and `memory` are **required** — there is no module-constant
/// fallback, because what a micro-VM needs depends entirely on its image and
/// a guessed default is wrong silently (the container OOMs inside the
/// micro-VM instead of reporting a misconfiguration). Ship the value in a
/// profile, or declare it. The error names both, and `vmlab validate`
/// surfaces it long before a start (§5.1).
pub fn resolve_container(
    container: &Container,
    arch: &str,
    profiles: &ProfileSet,
) -> anyhow::Result<ResolvedContainer> {
    let profile = match &container.profile {
        Some(name) => Some(
            profiles
                .get(name)
                .ok_or_else(|| anyhow::anyhow!("unknown profile \"{name}\""))?,
        ),
        None => None,
    };

    // A container micro-VM direct-boots the guest asset on a machine fixed
    // per arch: no profile layer, no firmware to match, and nothing for a
    // lab author to choose between.
    if !matches!(arch, "x86_64" | "aarch64" | "riscv64") {
        anyhow::bail!("containers do not run on arch {arch} (x86_64, aarch64, riscv64)");
    }

    let required = |field: &str| {
        anyhow::anyhow!(
            "container \"{}\" has no `{field}`: declare `{field}` on the container, or give it a \
             `profile` that sets one (e.g. profile = \"container\")",
            container.name
        )
    };
    // The same `pick` the VM chain runs, one layer short: `None` is the
    // template layer, which a container does not have.
    fn layered<T>(declared: Option<T>, from_profile: Option<T>) -> Option<T> {
        pick(declared, None, from_profile).map(|(v, _)| v)
    }

    Ok(ResolvedContainer {
        name: container.name.clone(),
        arch: arch.to_string(),
        cpus: layered(container.cpus, profile.and_then(|p| p.cpus))
            .ok_or_else(|| required("cpus"))?,
        memory: layered(container.memory, profile.and_then(|p| p.memory))
            .ok_or_else(|| required("memory"))?,
        rtc_base: container.clock.rtc_base(),
    })
}

/// The only supported way for a test to obtain a resolved machine: parse a
/// real declaration and run it through the real precedence chain. Argv tests
/// live in another module and use these rather than hand-building a resolved
/// shape — a hand-built fixture is a mirror of this file, and a mirror
/// drifts silently (ADR-0008). `resolution_is_never_mirrored` enforces it.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::config::load_lab_source;
    use std::path::Path;

    /// The machines declared in a lab-body fragment.
    pub fn lab(src: &str) -> crate::config::model::Lab {
        let full = format!("import <vmlab.wcl>\nlab \"t\" {{\n{src}\n}}\n");
        load_lab_source(&full, "<test>", Path::new("/tmp"))
            .unwrap()
            .lab
    }

    pub fn vm(src: &str) -> Vm {
        lab(src).vms.into_iter().next().unwrap()
    }

    pub fn container(src: &str) -> Container {
        lab(src).containers.into_iter().next().unwrap()
    }

    /// A scratch VM on one shipped profile and arch, resolved — the shape
    /// most argv tests want, with every hardware value coming from the real
    /// chain rather than from the test.
    pub fn resolved_vm(profile: &str, arch: &str) -> ResolvedVm {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(&format!(
            "vm \"t\" {{ template = \"scratch\" arch = \"{arch}\" profile = \"{profile}\" disk = 10GiB }}"
        ));
        resolve_vm(&v, None, &profiles).unwrap()
    }

    /// A container declaration resolved on `arch` against the shipped
    /// profiles — `src` is the full `container "…" { … }` block, so a test
    /// says what it declares and the chain decides the rest.
    pub fn resolved_container(src: &str, arch: &str) -> ResolvedContainer {
        let profiles = ProfileSet::shipped().unwrap();
        resolve_container(&container(src), arch, &profiles).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::vm;
    use super::*;
    use std::path::Path;

    fn meta() -> TemplateMeta {
        TemplateMeta {
            name: "win".into(),
            arch: "x86_64".into(),
            version: "1".into(),
            profile: Some("windows-11".into()),
            cpus: Some(8),
            memory: Some(16 << 30),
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

    #[test]
    fn precedence_vm_over_template_over_profile() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm("vm \"a\" { template = \"x86_64/win\" cpus = 2 }");
        let m = meta();
        let r = resolve_vm(&v, Some(&m), &profiles).unwrap();
        // cpus: VM block wins.
        assert_eq!(r.cpus, 2);
        // memory: template wins over the windows-11 profile's 8G.
        assert_eq!(r.memory, 16 << 30);
        // tpm: profile floor (windows-11 → true); secure boot stays off.
        assert!(r.tpm);
        assert!(!r.secure_boot);
        assert_eq!(r.machine, "q35");
        assert_eq!(r.firmware, Some(FirmwareKind::Ovmf));
    }

    /// A template's metadata comes from any registry, so its `display` is
    /// one of the names vmlab knows and never a QEMU `-device` value of the
    /// template's choosing (docs/reviews/config.md F1). The lab file's own
    /// `display` stays free: it is as trusted as `qemu_args`.
    #[test]
    fn a_template_display_names_a_known_device_or_is_refused() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm("vm \"a\" { template = \"x86_64/win\" }");
        let hostile = "loader,file=/etc/hostname,addr=0x1000000,force-raw=on";
        let mut m = meta();
        m.display = Some(hostile.into());
        let err =
            resolve_vm(&v, Some(&m), &profiles).expect_err("a template names its own QEMU device");
        let text = format!("{err:#}");
        assert!(text.contains("display"), "{text}");
        assert!(text.contains("x86_64/win@1"), "{text}");
        // A bare device name outside the display list is refused too.
        m.display = Some("loader".into());
        assert!(resolve_vm(&v, Some(&m), &profiles).is_err());
        // The names vmlab maps, and a display device by its QEMU name, pass.
        for (name, device) in [
            ("std", "VGA"),
            ("qxl", "qxl-vga"),
            ("virtio-vga", "virtio-vga"),
            ("virtio-gpu", "virtio-gpu-pci"),
            ("vmware", "vmware-svga"),
            ("cirrus-vga", "cirrus-vga"),
        ] {
            m.display = Some(name.into());
            let r = resolve_vm(&v, Some(&m), &profiles).unwrap();
            assert_eq!(r.display_device.as_deref(), Some(device), "{name}");
        }
        // The VM's own `display` wins and is taken as written.
        m.display = Some(hostile.into());
        let own =
            vm("vm \"a\" { template = \"x86_64/win\" display = \"bochs-display,vgamem=8M\" }");
        // The template's string is still refused: it would be the display of
        // the next VM that does not restate one.
        assert!(resolve_vm(&own, Some(&m), &profiles).is_err());
        m.display = None;
        let r = resolve_vm(&own, Some(&m), &profiles).unwrap();
        assert_eq!(r.display_device.as_deref(), Some("bochs-display,vgamem=8M"));
    }

    /// Shipped profiles plus one user profile, `period`, that pins a CPU
    /// model — no shipped profile does, and none should (templates opt in).
    fn profiles_with_a_cpu_model() -> (tempfile::TempDir, ProfileSet) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("period.wcl"),
            "import <vmlab-profile.wcl>\nprofile \"period\" { cpu_model = \"pentium2\" }\n",
        )
        .unwrap();
        let set = ProfileSet::load(dir.path()).unwrap();
        (dir, set)
    }

    /// `usb` (§5.2.1) resolves VM block > profile and is off when neither
    /// says; a template has no say in it.
    #[test]
    fn usb_precedence_vm_over_profile_default_off() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("lab.wcl"),
            "import <vmlab-profile.wcl>\nprofile \"usbby\" { usb = true }\n",
        )
        .unwrap();
        let profiles = ProfileSet::load(dir.path()).unwrap();
        let usb = |src: &str| resolve_vm(&vm(src), Some(&meta()), &profiles).unwrap().usb;
        assert!(!usb("vm \"a\" { template = \"x86_64/win\" }"));
        assert!(usb("vm \"a\" { template = \"x86_64/win\" usb = true }"));
        assert!(usb(
            "vm \"a\" { template = \"x86_64/win\" profile = \"usbby\" }"
        ));
        assert!(!usb(
            "vm \"a\" { template = \"x86_64/win\" profile = \"usbby\" usb = false }"
        ));
    }

    /// `cpu_model` resolves VM block > template > profile like every other
    /// §5.2 hardware field, and nothing naming one leaves it unset.
    #[test]
    fn cpu_model_precedence_vm_over_template_over_profile() {
        let (_dir, profiles) = profiles_with_a_cpu_model();
        let model = |src: &str, meta: Option<&TemplateMeta>| {
            resolve_vm(&vm(src), meta, &profiles).unwrap().cpu_model
        };
        let pinned = TemplateMeta {
            cpu_model: Some("pentium3".into()),
            profile: Some("period".into()),
            ..meta()
        };
        // Profile floor only.
        assert_eq!(
            model(
                "vm \"a\" { template = \"x86_64/win\" profile = \"period\" }",
                Some(&meta())
            )
            .as_deref(),
            Some("pentium2")
        );
        // The template wins over the profile.
        assert_eq!(
            model("vm \"a\" { template = \"x86_64/win\" }", Some(&pinned)).as_deref(),
            Some("pentium3")
        );
        // The vm block wins over both.
        assert_eq!(
            model(
                "vm \"a\" { template = \"x86_64/win\" cpu_model = \"qemu32\" }",
                Some(&pinned)
            )
            .as_deref(),
            Some("qemu32")
        );
        // No layer names one: the accelerator default stays in charge.
        assert_eq!(
            model("vm \"a\" { template = \"x86_64/win\" }", Some(&meta())),
            None
        );
    }

    /// `hyperv` resolves VM block > template > profile, and is off when no
    /// layer says — the shipped Windows profiles from Vista on say yes.
    #[test]
    fn hyperv_precedence_vm_over_template_over_profile() {
        let profiles = ProfileSet::shipped().unwrap();
        let hyperv = |src: &str, meta: &TemplateMeta| {
            resolve_vm(&vm(src), Some(meta), &profiles).unwrap().hyperv
        };
        let with = |profile: &str, hyperv: Option<bool>| TemplateMeta {
            profile: Some(profile.into()),
            hyperv,
            ..meta()
        };
        let bare = "vm \"a\" { template = \"x86_64/win\" }";
        // Profile floor: on for windows-11, off for windows-xp and Linux.
        assert!(hyperv(bare, &with("windows-11", None)));
        assert!(!hyperv(bare, &with("windows-xp", None)));
        assert!(!hyperv(bare, &with("linux-modern", None)));
        // The template wins over the profile, either way.
        assert!(!hyperv(bare, &with("windows-11", Some(false))));
        assert!(hyperv(bare, &with("windows-xp", Some(true))));
        // The vm block wins over both.
        let off = "vm \"a\" { template = \"x86_64/win\" hyperv = false }";
        let on = "vm \"a\" { template = \"x86_64/win\" hyperv = true }";
        assert!(!hyperv(off, &with("windows-11", Some(true))));
        assert!(hyperv(on, &with("windows-xp", Some(false))));
    }

    /// `apple_smc`, `input` and `tsc` resolve VM block > template > profile
    /// (§5.2): the `macos` profile asks for all three, a template or the vm
    /// block may say otherwise, and nothing saying leaves QEMU's shape.
    #[test]
    fn macos_hardware_precedence_vm_over_template_over_profile() {
        let profiles = ProfileSet::shipped().unwrap();
        let mac = |profile: &str| TemplateMeta {
            profile: Some(profile.into()),
            ..meta()
        };
        let hw = |src: &str, meta: &TemplateMeta| {
            let r = resolve_vm(&vm(src), Some(meta), &profiles).unwrap();
            (r.apple_smc, r.input, r.tsc)
        };
        let bare = "vm \"a\" { template = \"x86_64/mac\" }";
        assert_eq!(
            hw(bare, &mac("macos")),
            (true, InputDevices::Usb, Some(TscMode::Host))
        );
        assert_eq!(
            hw(bare, &mac("linux-modern")),
            (false, InputDevices::Ps2, None)
        );
        let pinned = TemplateMeta {
            apple_smc: Some(false),
            input: Some(InputDevices::Ps2),
            ..mac("macos")
        };
        assert_eq!(
            hw(bare, &pinned),
            (false, InputDevices::Ps2, Some(TscMode::Host))
        );
        assert_eq!(
            hw(
                "vm \"a\" { template = \"x86_64/mac\" apple_smc = true input = \"usb\" tsc = \"host\" }",
                &mac("linux-modern")
            ),
            (true, InputDevices::Usb, Some(TscMode::Host))
        );
    }

    /// The Apple SMC and a pinned TSC exist on x86 only; a VM of another
    /// arch that inherits either is refused, naming the layer.
    #[test]
    fn apple_smc_and_tsc_are_refused_off_x86() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"aarch64\" profile = \"macos\" disk = 10GiB }",
        );
        let err = resolve_vm(&v, None, &profiles).unwrap_err().to_string();
        assert!(
            err.contains("apple_smc = true (from profile \"macos\") is x86 only"),
            "{err}"
        );
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"aarch64\" profile = \"linux-modern\" disk = 10GiB tsc = \"host\" }",
        );
        let err = resolve_vm(&v, None, &profiles).unwrap_err().to_string();
        assert!(err.contains("tsc = \"host\" (from the vm block)"), "{err}");
    }

    /// `display = "vmware"` is VMware's SVGA II device.
    #[test]
    fn vmware_display_is_the_svga_device() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"macos\" disk = 10GiB }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert_eq!(r.display_device.as_deref(), Some("vmware-svga"));
        assert_eq!(r.disk_bus, DiskBus::Sata);
        assert!(!r.hyperv);
        assert!(!r.tpm && !r.secure_boot);
    }

    /// `nested` asks for the host CPU's VMX/SVM; a named model replaces the
    /// host CPU. The resolver refuses the pair, naming where the model came
    /// from — validation cannot always see the template layer.
    #[test]
    fn nested_with_an_inherited_cpu_model_is_refused() {
        let profiles = ProfileSet::shipped().unwrap();
        let pinned = TemplateMeta {
            cpu_model: Some("pentium3".into()),
            ..meta()
        };
        let v = vm("vm \"a\" { template = \"x86_64/win\" nested = true }");
        let err = resolve_vm(&v, Some(&pinned), &profiles)
            .unwrap_err()
            .to_string();
        assert!(err.contains("nested = true"), "{err}");
        assert!(
            err.contains("cpu_model = \"pentium3\" (from the template)"),
            "{err}"
        );
        // `nested` alone is untouched.
        assert!(resolve_vm(&v, Some(&meta()), &profiles).unwrap().nested);
    }

    /// `accel` resolves VM block > template > profile like every other
    /// §5.2 hardware field, carrying the layer that declared it.
    #[test]
    fn accel_precedence_vm_over_template_over_profile() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("emulated.wcl"),
            "import <vmlab-profile.wcl>\nprofile \"emulated\" { accel = \"tcg\" }\n",
        )
        .unwrap();
        let profiles = ProfileSet::load(dir.path()).unwrap();
        let accel = |src: &str, meta: Option<&TemplateMeta>| {
            resolve_vm(&vm(src), meta, &profiles).unwrap().accel
        };
        let req = |mode, from: &str| {
            Some(AccelRequest {
                mode,
                from: from.into(),
            })
        };
        let pinned = TemplateMeta {
            accel: Some(AccelMode::Kvm),
            profile: Some("emulated".into()),
            ..meta()
        };
        // Profile floor only.
        assert_eq!(
            accel(
                "vm \"a\" { template = \"x86_64/win\" profile = \"emulated\" }",
                Some(&meta())
            ),
            req(AccelMode::Tcg, "profile \"emulated\"")
        );
        // The template wins over the profile.
        assert_eq!(
            accel("vm \"a\" { template = \"x86_64/win\" }", Some(&pinned)),
            req(AccelMode::Kvm, "the template")
        );
        // The vm block wins over both.
        assert_eq!(
            accel(
                "vm \"a\" { template = \"x86_64/win\" accel = \"tcg\" }",
                Some(&pinned)
            ),
            req(AccelMode::Tcg, "the vm block")
        );
        // No layer names one: vmlab's choice stands.
        assert_eq!(
            accel("vm \"a\" { template = \"x86_64/win\" }", Some(&meta())),
            None
        );
    }

    /// `nested` needs KVM; an inherited `accel = "tcg"` is refused by the
    /// resolver, naming its layer. `nested` beside `accel = "kvm"` stands.
    #[test]
    fn nested_with_an_inherited_tcg_is_refused() {
        let profiles = ProfileSet::shipped().unwrap();
        let tcg = TemplateMeta {
            accel: Some(AccelMode::Tcg),
            ..meta()
        };
        let v = vm("vm \"a\" { template = \"x86_64/win\" nested = true }");
        let err = resolve_vm(&v, Some(&tcg), &profiles)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("nested = true but accel = \"tcg\" (from the template)"),
            "{err}"
        );
        let kvm = TemplateMeta {
            accel: Some(AccelMode::Kvm),
            ..meta()
        };
        assert!(resolve_vm(&v, Some(&kvm), &profiles).unwrap().nested);
    }

    /// Secure boot is off in every shipped profile (the apps console's
    /// IVSHMEM window driver and the test-signed win3d driver need it off),
    /// and `secure_boot = true` on the vm block still turns it on.
    #[test]
    fn every_shipped_profile_resolves_secure_boot_off_unless_the_vm_asks() {
        let profiles = ProfileSet::shipped().unwrap();
        let bare = vm("vm \"a\" { template = \"x86_64/t\" }");
        let asks =
            vm("vm \"a\" { template = \"x86_64/t\" firmware = \"ovmf\" secure_boot = true }");
        for name in profiles.names() {
            let profile = profiles.get(name).unwrap();
            assert_ne!(profile.secure_boot, Some(true), "profile {name}");
            for arch in ["x86_64", "aarch64"] {
                let off = resolve_firmware(&bare, None, profile, arch);
                assert!(!off.secure_boot, "profile {name} on {arch}");
                let on = resolve_firmware(&asks, None, profile, arch);
                assert!(on.secure_boot, "profile {name} on {arch}");
                assert_eq!(on.secure_boot_layer, Layer::Vm, "profile {name} on {arch}");
                assert!(!on.secure_boot_unsupported(), "profile {name} on {arch}");
            }
        }

        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"windows-11\" disk = 10GiB }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert_eq!(r.firmware, Some(FirmwareKind::Ovmf));
        assert!(r.tpm && !r.secure_boot);
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"windows-11\" disk = 10GiB secure_boot = true }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert!(r.tpm && r.secure_boot);
    }

    /// The window device is on by default for a `windows-11` or
    /// `windows-server` VM on q35 with Secure Boot off (apps console AC11,
    /// Q1): never where validation would refuse it, never for another
    /// profile, and `window_device` on the vm block decides either way.
    #[test]
    fn the_window_device_is_on_by_default_for_windows_11_and_server() {
        let profiles = ProfileSet::shipped().unwrap();
        let device = |body: &str| {
            let v = vm(&format!(
                "vm \"a\" {{ template = \"scratch\" arch = \"x86_64\" disk = 10GiB {body} }}"
            ));
            resolve_vm(&v, None, &profiles).unwrap().window_device
        };
        let default = Some(vmlab_hv_proto::machine::WindowDisplay::default_memory_bytes());
        for profile in ["windows-11", "windows-server"] {
            assert_eq!(
                device(&format!("profile = \"{profile}\"")),
                default,
                "{profile}"
            );
            assert_eq!(
                device(&format!(
                    "profile = \"{profile}\" window_device_memory = 1GiB"
                )),
                Some(1 << 30),
                "{profile}"
            );
            for off in [
                "window_device = false",
                "secure_boot = true",
                "firmware = \"seabios\"",
            ] {
                assert_eq!(
                    device(&format!("profile = \"{profile}\" {off}")),
                    None,
                    "{profile} {off}"
                );
            }
        }
        for profile in ["windows-10", "windows-legacy", "linux-modern"] {
            assert_eq!(
                device(&format!("profile = \"{profile}\"")),
                None,
                "{profile}"
            );
        }
        assert_eq!(
            device("profile = \"windows-10\" window_device = true"),
            default
        );
    }

    #[test]
    fn scratch_uses_profile_floor() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"windows-legacy\" disk = 10GiB }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert_eq!(r.machine, "pc");
        assert_eq!(r.firmware, Some(FirmwareKind::Seabios));
        assert_eq!(r.disk_bus, DiskBus::Ide);
        assert_eq!(r.nic_model, "e1000");
        assert!(!r.tpm);
    }

    #[test]
    fn aarch64_uses_virt_machine() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"aarch64\" profile = \"linux-modern\" disk = 10GiB }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert_eq!(r.machine, "virt");
    }

    #[test]
    fn riscv64_uses_virt_machine() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"riscv64\" profile = \"linux-modern\" disk = 10GiB }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert_eq!(r.machine, "virt,acpi=off");
    }

    /// The key store resolves VM > template > profile like the rest of the
    /// hardware, `secure_boot_vars` naming a file on the vm block, a
    /// template's recorded `vars` its own stored file — and Microsoft's keys
    /// when nothing names one.
    #[test]
    fn key_store_resolves_vm_over_template_over_profile() {
        let profiles = ProfileSet::shipped().unwrap();
        let win11 = profiles.get("windows-11").unwrap();
        let mut setup_profile = win11.clone();
        setup_profile.secure_boot_keys = Some(SecureBootKeys::Setup);

        let bare = vm("vm \"a\" { template = \"x86_64/t\" }");
        assert_eq!(
            resolve_key_store(&bare, None, win11),
            (KeyStore::Microsoft, Layer::Default)
        );
        assert_eq!(
            resolve_key_store(&bare, None, &setup_profile),
            (KeyStore::Setup, Layer::Profile)
        );

        let mut m = meta();
        m.secure_boot_keys = Some(SecureBootKeys::Vars);
        assert_eq!(
            resolve_key_store(&bare, Some(&m), &setup_profile),
            (KeyStore::Template, Layer::Template)
        );

        let keys = vm("vm \"a\" { template = \"x86_64/t\" secure_boot_keys = \"microsoft\" }");
        assert_eq!(
            resolve_key_store(&keys, Some(&m), &setup_profile),
            (KeyStore::Microsoft, Layer::Vm)
        );
        let file = vm("vm \"a\" { template = \"x86_64/t\" secure_boot_vars = \"keys/v.fd\" }");
        assert_eq!(
            resolve_key_store(&file, Some(&m), &setup_profile),
            (KeyStore::File("keys/v.fd".into()), Layer::Vm)
        );
    }

    /// A key store reaches the resolved VM; one declared where secure boot
    /// is off is refused naming both layers, but one inherited from below
    /// the layer that turned secure boot off is moot, not an error.
    #[test]
    fn resolve_refuses_a_key_store_without_secure_boot() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"windows-11\" disk = 10GiB secure_boot = true secure_boot_keys = \"setup\" }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert!(r.secure_boot);
        assert_eq!(r.key_store, KeyStore::Setup);

        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"linux-modern\" disk = 10GiB secure_boot_keys = \"setup\" }",
        );
        let err = resolve_vm(&v, None, &profiles).unwrap_err().to_string();
        assert!(
            err.contains("secure_boot_keys = \"setup\" (from the vm block)")
                && err.contains("secure_boot = false (from profile \"linux-modern\")"),
            "{err}"
        );

        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"windows-11\" disk = 10GiB secure_boot = false secure_boot_vars = \"k.fd\" }",
        );
        let err = resolve_vm(&v, None, &profiles).unwrap_err().to_string();
        assert!(
            err.contains("secure_boot_vars = \"k.fd\" (from the vm block)")
                && err.contains("secure_boot = false (from the vm block)"),
            "{err}"
        );

        // The template was built with setup mode; this VM turns secure boot
        // off, which leaves the template's store unread.
        let mut m = meta();
        m.secure_boot = Some(true);
        m.firmware = Some("ovmf".into());
        m.secure_boot_keys = Some(SecureBootKeys::Setup);
        let v = vm("vm \"a\" { template = \"x86_64/win\" secure_boot = false }");
        let r = resolve_vm(&v, Some(&m), &profiles).unwrap();
        assert!(!r.secure_boot);
        let v = vm("vm \"a\" { template = \"x86_64/win\" }");
        assert_eq!(
            resolve_vm(&v, Some(&m), &profiles).unwrap().key_store,
            KeyStore::Setup
        );
    }

    #[test]
    fn firmware_choice_reports_the_layer_each_value_came_from() {
        let profiles = ProfileSet::shipped().unwrap();
        let legacy = profiles.get("windows-legacy").unwrap();

        // Profile floor on both sides.
        let v = vm("vm \"a\" { template = \"x86_64/t\" }");
        let c = resolve_firmware(&v, None, legacy, "x86_64");
        assert_eq!(c.firmware, Some(FirmwareKind::Seabios));
        assert_eq!(c.firmware_layer, Layer::Profile);
        assert!(!c.secure_boot);
        assert_eq!(c.secure_boot_layer, Layer::Profile);
        assert!(!c.secure_boot_unsupported());

        // VM block over template over profile.
        let v = vm("vm \"a\" { template = \"x86_64/t\" secure_boot = true }");
        let mut m = meta();
        m.firmware = Some("ovmf".into());
        let c = resolve_firmware(&v, Some(&m), legacy, "x86_64");
        assert_eq!(c.firmware, Some(FirmwareKind::Ovmf));
        assert_eq!(c.firmware_layer, Layer::Template);
        assert!(c.secure_boot);
        assert_eq!(c.secure_boot_layer, Layer::Vm);
        assert!(!c.secure_boot_unsupported());
    }

    #[test]
    fn secure_boot_is_unsupported_without_uefi() {
        let profiles = ProfileSet::shipped().unwrap();
        let legacy = profiles.get("windows-legacy").unwrap();
        let custom = profiles.get("custom").unwrap();

        let v = vm("vm \"a\" { template = \"x86_64/t\" secure_boot = true }");
        assert!(resolve_firmware(&v, None, legacy, "x86_64").secure_boot_unsupported());

        // Nothing named a firmware and x86 has no UEFI default: SeaBIOS.
        let c = resolve_firmware(&v, None, custom, "x86_64");
        assert_eq!(c.firmware, None);
        assert_eq!(c.firmware_layer, Layer::Default);
        assert!(c.secure_boot_unsupported());

        // Non-x86 defaults to UEFI, so the same VM is fine there.
        assert!(!resolve_firmware(&v, None, custom, "aarch64").secure_boot_unsupported());
    }

    /// Validation cannot see a registry template's hardware — it is not
    /// pulled at validate time — so the resolver is the backstop: by the
    /// time a machine resolves, every layer is in hand.
    #[test]
    fn resolve_refuses_secure_boot_without_uefi() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"ghcr.io/acme/win:1\" arch = \"x86_64\" secure_boot = true }",
        );
        let mut m = meta();
        m.profile = Some("windows-legacy".into());
        let err = resolve_vm(&v, Some(&m), &profiles)
            .expect_err("secure boot on SeaBIOS must not resolve")
            .to_string();
        assert!(err.contains("secure boot needs UEFI"), "{err}");
        assert!(err.contains("profile \"windows-legacy\""), "{err}");

        // The same VM on a UEFI profile resolves as before.
        m.profile = Some("windows-11".into());
        let r = resolve_vm(&v, Some(&m), &profiles).expect("UEFI secure boot resolves");
        assert!(r.secure_boot);
        assert_eq!(r.firmware, Some(FirmwareKind::Ovmf));
    }

    #[test]
    fn vm_firmware_override_beats_profile() {
        let profiles = ProfileSet::shipped().unwrap();
        let v = vm(
            "vm \"a\" { template = \"scratch\" arch = \"x86_64\" profile = \"windows-11\" disk = 10GiB firmware = \"seabios\" secure_boot = false }",
        );
        let r = resolve_vm(&v, None, &profiles).unwrap();
        assert_eq!(r.firmware, Some(FirmwareKind::Seabios));
        assert!(!r.secure_boot);
    }

    // -- containers ------------------------------------------------------
    // Same chain, minus the template layer a container does not have.

    fn container(src: &str) -> Container {
        super::testing::container(src)
    }

    #[test]
    fn container_precedence_declaration_over_profile() {
        let profiles = ProfileSet::shipped().unwrap();
        let c = container(
            "container \"web\" { image = \"nginx\" profile = \"container\" memory = 1GiB }",
        );
        let r = resolve_container(&c, "x86_64", &profiles).unwrap();
        // memory: the declaration wins; cpus: the profile floor.
        assert_eq!(r.memory, 1 << 30);
        assert_eq!(r.cpus, 1);
    }

    /// The shipped `container` profile is where the micro-VM defaults live —
    /// an order of magnitude below the VM floor, on purpose and adjustable.
    #[test]
    fn shipped_container_profile_supplies_the_micro_vm_size() {
        let profiles = ProfileSet::shipped().unwrap();
        let c = container("container \"web\" { image = \"nginx\" profile = \"container\" }");
        let r = resolve_container(&c, "x86_64", &profiles).unwrap();
        assert_eq!(r.cpus, 1);
        assert_eq!(r.memory, 256 << 20);
    }

    /// No layer supplies the value and there is no constant to fall back on:
    /// the error names both places it can come from.
    #[test]
    fn container_without_any_size_layer_is_an_error() {
        let profiles = ProfileSet::shipped().unwrap();
        let c = container("container \"web\" { image = \"nginx\" cpus = 1 }");
        let err = resolve_container(&c, "x86_64", &profiles).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("no `memory`"), "{msg}");
        assert!(msg.contains("`profile`"), "{msg}");
        assert!(msg.contains("\"web\""), "{msg}");

        let c = container("container \"web\" { image = \"nginx\" memory = 512MiB }");
        let err = resolve_container(&c, "x86_64", &profiles).unwrap_err();
        assert!(err.to_string().contains("no `cpus`"), "{err}");
    }

    #[test]
    fn container_unknown_profile_is_an_error() {
        let profiles = ProfileSet::shipped().unwrap();
        let c = container("container \"web\" { image = \"nginx\" profile = \"nope\" }");
        let err = resolve_container(&c, "x86_64", &profiles).unwrap_err();
        assert!(err.to_string().contains("unknown profile"), "{err}");
    }

    #[test]
    fn a_container_runs_on_the_three_arches_only() {
        let profiles = ProfileSet::shipped().unwrap();
        let c = container("container \"web\" { image = \"nginx\" profile = \"container\" }");
        for arch in ["x86_64", "aarch64", "riscv64"] {
            let r = resolve_container(&c, arch, &profiles).unwrap();
            assert_eq!(r.arch, arch);
        }
        let err = resolve_container(&c, "s390x", &profiles).unwrap_err();
        assert!(err.to_string().contains("s390x"), "{err}");
    }

    /// Nothing outside this file may build a resolved machine by hand.
    ///
    /// The argv tests used to construct a `ResolvedVm` literal from a
    /// profile, display-device selection and all — so thirteen of them
    /// asserted against a copy of this module rather than against it, and a
    /// change here could not fail them. A comment saying "mirror of" did not
    /// stop that; this test does (ADR-0008). Resolved shapes come from
    /// [`resolve_vm`]/[`resolve_container`], or from `testing` above.
    #[test]
    fn resolution_is_never_mirrored() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let this_file = src.join("qemu").join("resolve.rs");
        let mut offenders = Vec::new();
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path == this_file {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (i, line) in text.lines().enumerate() {
                    // A struct literal, not a type mention: the name followed
                    // by a field list opening on the same line. Spaces are
                    // squeezed out first so `ResolvedVm{` cannot slip past.
                    let squeezed: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                    for ty in ["ResolvedVm{", "ResolvedContainer{"] {
                        if squeezed.contains(ty) {
                            offenders.push(format!("{}:{}", path.display(), i + 1));
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "resolved machines must come from the resolver, not be built by hand — \
             see qemu::resolve::testing. Offending lines:\n  {}",
            offenders.join("\n  ")
        );
    }
}
