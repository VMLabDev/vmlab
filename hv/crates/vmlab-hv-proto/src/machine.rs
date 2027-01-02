//! The machine description: everything `vmlab-hv` needs to build one machine.
//!
//! vmlab writes it as JSON and passes its path with `--machine`. It replaces the
//! QEMU argv for this hypervisor; vmlab's resolver produces it, so it carries
//! resolved values only (no defaults are applied here).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The architecture version of the interrupt controller of an aarch64
/// `virt` machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GicVersion {
    /// A GICv2 with its GICv2m MSI frame: 1 to 8 vCPUs.
    V2,
    /// A GICv3 with affinity routing and its ITS, as QEMU's
    /// `gic-version=3`: PCI functions send MSIs that the ITS translates to
    /// LPIs.
    V3,
    /// A GICv3 without an ITS, as QEMU's `gic-version=3,its=off`: PCI
    /// functions use INTx.
    #[serde(rename = "v3-noits")]
    V3NoIts,
}

/// One machine, fully resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineDescription {
    /// Read-only firmware inputs, loaded once at launch. Requires firmware boot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fw_cfg: Vec<FwCfgFile>,
    /// Exit cleanly with shutdown{guest_reset} instead of resetting in place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exit_on_reset: bool,
    /// Request Linux same-page merging on private anonymous guest RAM.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ksm: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vfio: Vec<VfioDevice>,
    #[serde(default, skip_serializing_if = "Machine::is_microvm")]
    pub machine: Machine,
    #[serde(default, skip_serializing_if = "CpuPolicy::is_host")]
    pub cpu: CpuPolicy,
    /// The CPU model by name. On the aarch64 `virt` machine: `vmlab-v8.0`,
    /// the default, or `vmlab-v8.5` (phase-aarch64-v8x B3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_model: Option<String>,
    /// The interrupt controller of an aarch64 `virt` machine
    /// (phase-aarch64-v8x DESIGN.md V8). `None` chooses by the vCPU count:
    /// a GICv2 up to 8 vCPUs and a GICv3 with its ITS above. Another
    /// machine refuses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gic: Option<GicVersion>,
    /// The callbacks that the display coprocessor of an `apple` machine
    /// leads with on IOMFB (phase macos-m1, card YC2 of MC16): the tags of
    /// the callbacks its model makes, as `D111`, in the order in which it
    /// makes them when the guest's driver starts it. Empty is the default:
    /// `D120`, `D126`, `D127`, `D128` and `D589`, the five that Linux's
    /// driver needs, with the packets the model always sent. A list makes
    /// every packet the length of a real firmware's. Another machine
    /// refuses it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dcp_callbacks: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invtsc: bool,
    /// Per-vCPU KVM TSC frequency, also recorded in online snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tsc_khz: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vmware_cpuid_freq: bool,
    #[serde(default, skip_serializing_if = "MsrPolicy::is_fault")]
    pub msr_policy: MsrPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applesmc: Option<AppleSmc>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usb_keyboard: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smbios_type2: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hyperv: Vec<HyperV>,
    /// What KVM's PIT does with timer ticks the guest was too late to take.
    #[serde(default, skip_serializing_if = "PitTicks::is_replay")]
    pub pit_ticks: PitTicks,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<Display>,
    /// Optional shared-memory virtual monitor. Absent means disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_display: Option<VirtualDisplay>,
    /// Optional shared-memory window device (apps console, version 2 of the
    /// VMLABDSP layout). Absent means disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_display: Option<WindowDisplay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tablet: Option<PciAddress>,
    /// The xHCI controller for host USB passthrough (the VM's `usb = true`):
    /// the controller vmlab names `usbx`, whose root ports `device_add`
    /// addresses as `usbx.0`. One controller carries the tablet and the
    /// passthrough ports; when both this and `tablet` are set they name the
    /// same PCI function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb: Option<PciAddress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tpm: Option<Tpm>,
    /// PCI address of the shared multiport virtio-serial controller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_pci: Option<PciAddress>,
    /// PCI address of the AHCI controller, whose ports carry AHCI disks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahci_pci: Option<PciAddress>,
    /// Stable name used for the SMBIOS system UUID, logs and process title.
    /// vmlab supplies `vmlab:<effective lab>/<machine>`.
    pub name: String,
    pub arch: Arch,
    pub accel: Accel,
    pub vcpus: u32,
    /// Guest RAM in MiB.
    pub memory_mib: u64,
    pub boot: Boot,
    /// Disks in guest enumeration order (`/dev/vda`, `/dev/vdb`, ...).
    pub disks: Vec<Disk>,
    pub nics: Vec<Nic>,
    /// File the selected log UART's output is appended to.
    pub serial_log: PathBuf,
    #[serde(default, skip_serializing_if = "ComPort::is_com1")]
    pub serial_log_port: ComPort,
    /// Named virtio-serial ports, each served on its own unix socket.
    pub ports: Vec<SerialPort>,
    /// virtio-fs shares: `socket` is served by an external virtiofsd over
    /// vhost-user, `path` by the hypervisor's in-process device.
    #[serde(default)]
    pub shares: Vec<FsShare>,
    /// Guest audio device; absent means the machine has no audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    /// RTC start: RFC 3339 or `localtime`. `None` means host UTC time.
    #[serde(default)]
    pub rtc_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floppy: Option<PathBuf>,
    /// A virtio-balloon with free page reporting. Only a KVM machine (q35,
    /// pc, microvm) takes one, and none with VFIO passthrough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balloon: Option<Balloon>,
    /// The EPIC endpoints of the display coprocessor that are announced
    /// beside the four it serves (phase macos-m1, card YC4). Each one is in
    /// the coprocessor's endpoint map, starts AFK, announces its service
    /// and answers every command with the EPIC error. Empty, the default:
    /// the map holds the four alone. Only an `apple` machine takes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apple_dcp_endpoints: Vec<AppleDcpEndpoint>,
    /// The type C port, 0 or 1, that has a USB host on its cable (phase
    /// macos-m1 MC6p, card #2813): its port controller reports a plug and
    /// takes the data role swap, its USB controller has a device half,
    /// and a host inside the model enumerates the gadget that the guest
    /// runs there. The host is a fake: no USB device of the machine that
    /// runs vmlab-hv is opened. Absent, the default: no port has one.
    /// Only an `apple` machine that boots m1n1 takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_typec_host: Option<u8>,
    /// The USB 2.0 wires of the port of `apple_typec_host` carry the host
    /// only while that port's USB 2.0 PHY is in the state that Linux's
    /// driver leaves it in for the device role, with its APB reset
    /// released (phase macos-m1 MC6q, card #2840): a model of a Mac on
    /// which m1n1's own PHY bring-up is not enough. False, the default:
    /// the wires follow the port controller alone. Only with
    /// `apple_typec_host`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apple_usb2_phy_gate: bool,
    /// The USB 2.0 wires of the port of `apple_typec_host` also pass an
    /// eUSB2 repeater that is in step with the port's USB 2.0 PHY only
    /// after the port controller made a new connection while that PHY was
    /// off (phase macos-m1 MC6s, card #2857, after Linux's
    /// `dwc3-apple.c`): a model of a Mac on which the connection made
    /// before m1n1 ran leaves the repeater out of step, and the port
    /// controller's soft reset `Gaid` makes a new one. False, the default:
    /// no repeater. Only with `apple_typec_host`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apple_usb2_repeater_gate: bool,
    /// The device name that the CLPC of macOS asks the PMP's device
    /// information for (phase macos-m1, MS5j, card #2915): three printable
    /// ASCII characters that the PMP model adds as a record of the second
    /// list. It is a constant of Apple's kernel extensions, so it comes
    /// from the user's host config and is a secret as the SMC key is: it
    /// reaches vmlab-hv only in the description handed over through the
    /// private pipe, and [`MachineDescription::redacted`] hides it.
    /// Absent, the default: the CLPC does not start. Only the macOS boot of
    /// an `apple` machine takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_pmp_clpc_name: Option<ApplePmpName>,
    /// A value of the display firmware of macOS 27.3.1 (phase macos-m1, card
    /// #3267), from the user's host config, and a secret as the PMP device
    /// name is. It may stay empty, and a machine of that release then has no
    /// display. Only the macOS boot of an `apple` machine takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_dcp_interface: Option<AppleDcpInterface>,
    /// The file in which the SEP model of macOS 27.3.1 keeps the root key of
    /// the user's key bags and what it knows of each bag (phase macos-m1,
    /// card #3678). vmlab-hv makes it, with mode 600, when it is not there.
    /// It belongs to the disk: another file refuses the bags on that disk.
    /// Absent, the default: the key store keeps no key bags. Only the macOS
    /// boot of an `apple` machine takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_sep_state: Option<PathBuf>,
    /// The file with the fields that the SEP model gives for the state of a
    /// user's session ([`crate::sep_session`], card #3694). The user supplies
    /// it, and vmlab ships none. Absent, the default: that request of the key
    /// store fails. It needs [`Self::apple_sep_state`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_sep_session: Option<PathBuf>,
    /// Template stores that other accounts write into. Each file below one is
    /// opened through no link, and a disk there has only the backing file
    /// that a template may have, at the start and at each later open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_stores: Vec<PathBuf>,
    /// Where the guest files of vmlab's install are, such as the firmware.
    /// Absent, the default: the digest takes each path as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_files: Option<GuestFiles>,
}

/// The folder of the guest files of vmlab's own install, and the name of it
/// in [`MachineDescription::snapshot_digest`]. An install for the whole
/// machine has its version in the path of that folder, and an update must
/// not change which machine a snapshot is of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestFiles {
    pub folder: PathBuf,
    /// The place that was the same for every version before: a snapshot
    /// from then has it in its digest.
    pub digest_as: PathBuf,
}

impl GuestFiles {
    /// The description `json` with `digest_as` in each path below `folder`.
    fn in_digest(&self, json: String) -> String {
        let start = |path: &PathBuf| {
            let text = serde_json::to_string(path).unwrap_or_default();
            format!("{}/", text.trim_end_matches('"'))
        };
        json.replace(&start(&self.folder), &start(&self.digest_as))
    }
}

/// The value of [`MachineDescription::apple_dcp_interface`], a hexadecimal
/// number as text. Its `Debug` never shows it; vmlab-hv checks its form at boot.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AppleDcpInterface(String);

impl AppleDcpInterface {
    /// The most digits.
    pub const DIGITS: usize = 8;

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The number, `None` when the text is not 1 to [`Self::DIGITS`]
    /// hexadecimal digits, with or without `0x` before them.
    pub fn number(&self) -> Option<u32> {
        let digits = self.0.strip_prefix("0x").unwrap_or(&self.0);
        let plain = digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        (plain && digits.len() <= Self::DIGITS)
            .then(|| u32::from_str_radix(digits, 16).ok())
            .flatten()
    }
}

impl std::fmt::Debug for AppleDcpInterface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppleDcpInterface([redacted])")
    }
}

/// The PMP device name of [`MachineDescription::apple_pmp_clpc_name`]. Its
/// `Debug` never shows the value; vmlab-hv checks its form at boot.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ApplePmpName(String);

impl ApplePmpName {
    /// The number of characters of the name.
    pub const LEN: usize = 3;

    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The name's bytes when it is exactly [`Self::LEN`] printable ASCII
    /// characters; `None` otherwise.
    pub fn bytes(&self) -> Option<[u8; Self::LEN]> {
        let bytes: [u8; Self::LEN] = self.0.as_bytes().try_into().ok()?;
        bytes
            .iter()
            .all(|byte| (0x20..=0x7e).contains(byte))
            .then_some(bytes)
    }
}

impl std::fmt::Debug for ApplePmpName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApplePmpName([redacted])")
    }
}

/// An EPIC endpoint of the display coprocessor of an Apple machine that the
/// model has no service for (phase macos-m1, YD2 of the section "MC16" of
/// its design). The names are those that m1n1's tracer of the coprocessor
/// gives the endpoints (m1n1 v1.9.9, `proxyclient/hv/trace_dcp.py`). The
/// endpoints `system`, `disp0`, `dpavserv` and `iomfb` are not here: the
/// model serves them on every machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppleDcpEndpoint {
    /// Endpoint `0x21`.
    Test,
    /// Endpoint `0x22`.
    Dcpexpert,
    /// Endpoint `0x24`.
    Dpavctrl,
    /// Endpoint `0x25`.
    DcpavPower,
    /// Endpoint `0x26`.
    Dpsac,
    /// Endpoint `0x27`.
    Dpdev,
    /// Endpoint `0x29`.
    Av,
    /// Endpoint `0x2a`.
    Dptxport,
    /// Endpoint `0x2b`.
    Hdcp,
    /// Endpoint `0x2c`.
    CbApToDcpService,
    /// Endpoint `0x2d`.
    Remotealloc,
}

impl AppleDcpEndpoint {
    /// Every endpoint, in the order of their numbers.
    pub const ALL: [Self; 11] = [
        Self::Test,
        Self::Dcpexpert,
        Self::Dpavctrl,
        Self::DcpavPower,
        Self::Dpsac,
        Self::Dpdev,
        Self::Av,
        Self::Dptxport,
        Self::Hdcp,
        Self::CbApToDcpService,
        Self::Remotealloc,
    ];

    /// The number of the endpoint.
    pub fn number(self) -> u8 {
        match self {
            Self::Test => 0x21,
            Self::Dcpexpert => 0x22,
            Self::Dpavctrl => 0x24,
            Self::DcpavPower => 0x25,
            Self::Dpsac => 0x26,
            Self::Dpdev => 0x27,
            Self::Av => 0x29,
            Self::Dptxport => 0x2a,
            Self::Hdcp => 0x2b,
            Self::CbApToDcpService => 0x2c,
            Self::Remotealloc => 0x2d,
        }
    }

    /// The name of the endpoint, as the description spells it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Dcpexpert => "dcpexpert",
            Self::Dpavctrl => "dpavctrl",
            Self::DcpavPower => "dcpav-power",
            Self::Dpsac => "dpsac",
            Self::Dpdev => "dpdev",
            Self::Av => "av",
            Self::Dptxport => "dptxport",
            Self::Hdcp => "hdcp",
            Self::CbApToDcpService => "cb-ap-to-dcp-service",
            Self::Remotealloc => "remotealloc",
        }
    }
}

/// The virtio-balloon of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Balloon {
    /// Its PCI function. q35 and pc require one; microvm places it itself
    /// and refuses one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pci: Option<PciAddress>,
    /// The guest RAM in MiB the balloon asks the guest to keep from boot:
    /// the balloon asks for the rest of `memory_mib`. Absent: all of it,
    /// so the balloon starts empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_mib: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FwCfgFile {
    pub name: String,
    pub source: FwCfgSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FwCfgSource {
    Inline { bytes: Vec<u8> },
    File { path: PathBuf },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MsrPolicy {
    /// KVM's own behaviour: an MSR it has no model for raises #GP.
    #[default]
    Fault,
    /// A macOS guest: vmlab-hv answers the MSRs XNU touches that KVM has no
    /// model for, from a fixed table (`hv/docs/macos-msrs.md`). Every other
    /// unknown MSR still raises #GP. `ignore` is the name this had while it
    /// answered every unknown MSR.
    #[serde(alias = "ignore")]
    Macos,
}

impl MsrPolicy {
    pub fn is_fault(&self) -> bool {
        *self == Self::Fault
    }
}

/// Serialize only for the private launch transport. Use `redacted()` for dumps.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppleSmc {
    pub osk: String,
}

impl<'de> Deserialize<'de> for AppleSmc {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            osk: String,
        }
        Fields::deserialize(deserializer)
            .map(|fields| Self { osk: fields.osk })
            .map_err(|_| serde::de::Error::custom("applesmc requires an object with an osk string"))
    }
}

impl std::fmt::Debug for AppleSmc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppleSmc { osk: [redacted] }")
    }
}

impl MachineDescription {
    /// Whether the description holds a secret of the user's (the SMC key
    /// or the PMP device name), so that vmlab hands it over through the
    /// private pipe and never writes it to a file.
    pub fn has_secrets(&self) -> bool {
        self.applesmc.is_some()
            || self.apple_pmp_clpc_name.is_some()
            || self.apple_dcp_interface.is_some()
    }
}

impl MachineDescription {
    /// In-process shares on Arm virt still use anonymous guest RAM.
    pub fn uses_memfd_ram(&self) -> bool {
        matches!(self.machine, Machine::Pc | Machine::Apple(_))
            || (matches!(self.machine, Machine::Microvm | Machine::Q35) && !self.shares.is_empty())
    }

    pub fn ksm_warning(&self) -> Option<String> {
        if !self.ksm {
            return None;
        }
        let reason = if !self.vfio.is_empty() {
            "VFIO pins guest RAM"
        } else if self.uses_memfd_ram() {
            "guest RAM is backed by a shared memfd"
        } else {
            return None;
        };
        Some(format!("{}: KSM has no effect because {reason}", self.name))
    }

    /// SHA-256 of the serialised description: the identity an online
    /// snapshot is bound to, which a load refuses to cross (D32). vmlab-hv
    /// writes it into each snapshot, and vmlab records it beside the
    /// snapshot so `vmlab snapshot list` can name the mismatch before a
    /// restore is tried. Field order is fixed by the struct, so the
    /// serialisation is deterministic for a given build.
    pub fn snapshot_digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut desc = self.redacted();
        // How late ticks are delivered is no part of the machine a snapshot
        // holds: KVM keeps it outside the PIT state, and a snapshot taken
        // before a profile changed it restores under the new policy.
        desc.pit_ticks = Default::default();
        // Host page merging changes no guest-visible state.
        desc.ksm = false;
        // Where the host keeps the key store's state is none either, and a
        // snapshot holds no key bag.
        desc.apple_sep_state = None;
        desc.apple_sep_session = None;
        // Nor does it matter which files of the host are checked.
        desc.template_stores = Vec::new();
        let guest_files = desc.guest_files.take();
        let mut json = serde_json::to_string(&desc).unwrap_or_default();
        if let Some(files) = guest_files {
            json = files.in_digest(json);
        }
        Sha256::digest(json.as_bytes()).into()
    }

    pub fn redacted(&self) -> Self {
        let mut description = self.clone();
        if let Some(smc) = &mut description.applesmc {
            smc.osk = "[redacted]".into();
        }
        if let Some(name) = &mut description.apple_pmp_clpc_name {
            *name = ApplePmpName::new("[redacted]");
        }
        if let Some(value) = &mut description.apple_dcp_interface {
            *value = AppleDcpInterface::new("[redacted]");
        }
        description
    }
}

/// A pre-bound host PCI function assigned at an explicit guest address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfioDevice {
    /// Canonical domain:bus:device.function, e.g. `0000:65:00.0`.
    pub host: String,
    pub pci: PciAddress,
}

/// Version-one VMLABDSP ivshmem device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualDisplay {
    pub pci: PciAddress,
    #[serde(default = "VirtualDisplay::default_memory_bytes")]
    pub memory_bytes: u64,
}

impl VirtualDisplay {
    pub const MAX_WIDTH: u32 = 3840;
    pub const MAX_HEIGHT: u32 = 2160;
    pub const BUFFERS_OFFSET: u64 = 4096 + 256 * 256 * 4;
    pub const BUFFER_STRIDE: u64 =
        (Self::MAX_WIDTH as u64 * Self::MAX_HEIGHT as u64 * 4 + 4095) & !4095;
    pub const MIN_MEMORY_BYTES: u64 = Self::BUFFERS_OFFSET + 3 * Self::BUFFER_STRIDE;

    pub const fn default_memory_bytes() -> u64 {
        128 << 20
    }

    pub fn valid_memory_bytes(size: u64) -> bool {
        size.is_power_of_two() && size >= Self::MIN_MEMORY_BYTES && size <= isize::MAX as u64
    }
}

/// Version-two VMLABDSP window device: one slot per guest window
/// (`hv/docs/plans/apps-console/CONTRACT.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowDisplay {
    pub pci: PciAddress,
    #[serde(default = "WindowDisplay::default_memory_bytes")]
    pub memory_bytes: u64,
    #[serde(default = "WindowDisplay::default_slots")]
    pub slots: u32,
}

impl WindowDisplay {
    pub const MAX_WIDTH: u32 = 3840;
    pub const MAX_HEIGHT: u32 = 2160;
    pub const MAX_SLOTS: u32 = 32;
    /// The header page and the cursor page of version 1, then the slot table.
    pub const TABLE_OFFSET: u64 = 4096 + 256 * 256 * 4;
    pub const SLOT_SIZE: u64 = 128;
    /// Two buffers of the largest window, page aligned.
    pub const LARGEST_WINDOW_BYTES: u64 =
        2 * ((Self::MAX_WIDTH as u64 * Self::MAX_HEIGHT as u64 * 4 + 4095) & !4095);

    pub const fn default_memory_bytes() -> u64 {
        256 << 20
    }

    /// One slot until the P1 build of the apps console (U1).
    pub const fn default_slots() -> u32 {
        1
    }

    /// Where the buffer heap starts for a slot count: after the table, page
    /// aligned.
    pub const fn heap_offset(slots: u32) -> u64 {
        (Self::TABLE_OFFSET + slots as u64 * Self::SLOT_SIZE + 4095) & !4095
    }

    pub fn valid_slots(slots: u32) -> bool {
        (1..=Self::MAX_SLOTS).contains(&slots)
    }

    /// A power of two that holds the header, the cursor, the table and the
    /// two buffers of one window of the largest size.
    pub fn valid_memory_bytes(size: u64, slots: u32) -> bool {
        Self::valid_slots(slots)
            && size.is_power_of_two()
            && size >= Self::heap_offset(slots) + Self::LARGEST_WINDOW_BYTES
            && size <= isize::MAX as u64
    }
}

/// The guest audio device and the host streams it plays into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audio {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pci: Option<PciAddress>,
    /// Guest device model presenting the audio hardware.
    pub device: AudioDevice,
    /// Whether the host microphone is attached to the guest. Default off.
    #[serde(default)]
    pub microphone: bool,
    /// Host-side node name (vmlab sets `vmlab.<lab>.<machine>`), used by
    /// PipeWire and PulseAudio to identify the machine's streams.
    pub node_name: String,
    /// Human-readable node description shown by volume mixers.
    pub node_description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioDevice {
    Hda,
    VirtioSnd,
    /// The USB sound device of the Apple M1 machine under macOS (card
    /// #3429). It plays only, and takes no `pci`.
    Usb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X86_64,
    Aarch64,
    Riscv64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accel {
    Kvm,
    Tcg,
}

/// The two monitors of a macOS boot set (card #3258), each an Image4
/// payload of the restore image, as it holds it (C2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppleMonitors {
    /// The page table monitor, `Ap,SecurePageTableMonitor`.
    pub sptm: PathBuf,
    /// The trusted execution monitor, `Ap,TrustedExecutionMonitor`.
    pub txm: PathBuf,
}

/// The RAM disk that a macOS kernel collection takes as its root (phase
/// macos-m1, B6a, B1): the disk image of the restore image's installer
/// system, with the trust cache of that image. The boot stage unwraps both
/// (L2a), loads the image as the region that `/chosen/memory-map` names
/// `RAMDisk`, puts this trust cache in the trust cache region in place of
/// `trust_cache`, and asks the kernel for the root `md0` on the command
/// line (`rd=md0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppleRootRamDisk {
    /// The disk image: an Image4 payload, not packed or packed with LZFSE.
    pub image: PathBuf,
    /// The static trust cache of that image: an Image4 payload.
    pub trust_cache: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Boot {
    /// Direct kernel boot (container micro-VMs).
    Kernel {
        kernel: PathBuf,
        initrd: Option<PathBuf>,
        cmdline: String,
        /// The device tree that the kernel gets, loaded as it is: nothing
        /// in it is edited (phase raspi, RF8). Only a `raspi` machine takes
        /// one. Without it the machine builds its own tree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dtb: Option<PathBuf>,
    },
    /// vmlab-hv runs the board's firmware stage itself (phase raspi, RF):
    /// it reads the boot partition of the machine's one disk, the SD card
    /// image, loads the kernel, the initial RAM disk and the device tree
    /// that its `config.txt` names, edits the tree, and starts the kernel,
    /// at power-on and again at each reset. Only a `raspi` machine takes it.
    BoardFirmware {},
    /// vmlab-hv's boot stage enters a macOS kernel collection itself, in
    /// iBoot's place (phase macos-m1, L2): it unwraps the kernel file,
    /// unpacks it, lays out the device tree, the static trust cache, the
    /// kernel, the SEP firmware and the boot arguments, and starts the
    /// first CPU at the kernel's entry. The files are those of the user's
    /// restore image, as it holds them: no Apple file is in vmlab (C2).
    /// Only an `apple` machine with `cpu_model = "apple-m1"` takes it.
    AppleKernelCollection {
        /// The kernel file: an Image4 payload, packed with LZFSE or not, or
        /// the Mach-O file set itself.
        kernelcache: PathBuf,
        /// The static trust cache: an Image4 payload, or its bytes.
        trust_cache: PathBuf,
        /// The SEP firmware, loaded as the file holds it.
        sep_firmware: PathBuf,
        /// The user's device tree file of the J274: an Image4 payload or
        /// the tree itself (phase macos-m1, V1). The boot stage checks it
        /// against the machine and refuses the boot where they differ
        /// (V4), and fills in what iBoot fills (V3). Without it the kernel
        /// gets the tree that the machine makes for m1n1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_tree: Option<PathBuf>,
        /// The stop mode of the loud log (phase macos-m1, P2): the machine
        /// stops at the first access to an Apple register with no row, and
        /// at the first read of a row that nothing wrote whose reset value
        /// is vmlab-hv's own, with a line that names the access.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stop_at_unknown: bool,
        /// The root as a RAM disk (phase macos-m1, B6a). Without it, the
        /// default, the boot stage loads no RAM disk.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root_ramdisk: Option<AppleRootRamDisk>,
        /// The two monitors of a later kernel (card #3258), which the
        /// kernel file itself asks for: the page table monitor (SPTM) runs
        /// first and starts the kernel. A kernel without them, as the one
        /// of 13.5, takes none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        monitors: Option<AppleMonitors>,
        /// The macOS release that the files are of, as Apple writes it
        /// (`27.3.1`; card #3261). No file of the boot set names it. The GPU
        /// model chooses its firmware interface by it, and refuses the
        /// guest's driver for a release that it has no interface of. Without
        /// it, the files are of 13.5; with `monitors`, which 13.5 does not
        /// have, the release is unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release: Option<String>,
        /// The command line of the boot arguments.
        #[serde(default)]
        cmdline: String,
    },
    Firmware {
        /// Enable the firmware boot menu, including SeaBIOS's splash delay.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        boot_menu: bool,
        firmware: FirmwareKind,
        code: PathBuf,
        #[serde(default)]
        vars: Option<PathBuf>,
        #[serde(default)]
        secure_boot: bool,
        #[serde(default)]
        bootorder: Vec<String>,
        /// The SBI firmware of a riscv64 `virt` machine (`riscv_virt`),
        /// loaded at the base of RAM and started by the reset ROM in
        /// M-mode: OpenSBI's `fw_dynamic.bin` (phase 3b, DESIGN.md F4).
        /// Every other firmware takes none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sbi: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pci: Option<PciAddress>,
    #[serde(default, skip_serializing_if = "DiskBus::is_virtio")]
    pub bus: DiskBus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u8>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cdrom: bool,
    /// Stable id; also the snapshot node name (e.g. `rootfs`, `scratch`, `disk0`).
    pub id: String,
    /// Absent only for an AHCI CD-ROM drive with no inserted medium.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    pub format: DiskFormat,
    pub read_only: bool,
    /// The disk whose snapshot carries RAM and device state. Exactly one
    /// writable disk sets this when the machine supports online snapshots.
    #[serde(default)]
    pub vmstate: bool,
    /// Whoever made this image syncs it after the machine ended, and throws
    /// it away when the host or that sync fails. vmlab-hv then answers a
    /// flush of the guest when the data is with the kernel of the host.
    /// Only the build of a macOS template sets it (phase macos-m1, TB7).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub synced_by_maker: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskFormat {
    Raw,
    Qcow2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nic {
    #[serde(default, skip_serializing_if = "NicModel::is_virtio")]
    pub model: NicModel,
    /// PCI option ROM image; absent disables firmware network boot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rom: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pci: Option<PciAddress>,
    /// `aa:bb:cc:dd:ee:ff`.
    pub mac: String,
    /// Advertised MTU; `None` means 1500.
    #[serde(default)]
    pub mtu: Option<u16>,
    pub attachment: NicAttachment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NicAttachment {
    /// Client connection to vmlab's switch: each frame is a 4-byte big-endian
    /// length followed by one Ethernet frame (vmlab `src/net/framing.rs`).
    Stream { socket: PathBuf },
    /// Versioned virtio-net metadata followed by Ethernet, selected at attach.
    StreamVnet { socket: PathBuf, queue_pairs: u16 },
    /// TAP queues installed with SCM_RIGHTS while the machine is paused.
    Tap { queue_pairs: u16 },
    /// TAP on a raw kernel fabric that cannot preserve checksum/GSO metadata.
    TapRaw { queue_pairs: u16 },
}

impl NicAttachment {
    /// Queue pairs offered by this backend. The PCI transport supports at most 31.
    pub fn queue_pairs(&self) -> u16 {
        match self {
            Self::Stream { .. } => 1,
            Self::StreamVnet { queue_pairs, .. }
            | Self::Tap { queue_pairs }
            | Self::TapRaw { queue_pairs } => (*queue_pairs).clamp(1, 31),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialPort {
    #[serde(default, skip_serializing_if = "SerialTransport::is_virtio")]
    pub transport: SerialTransport,
    /// Port name the guest sees (e.g. `vmlab.agent.0`, `vmlab.ctl.0`).
    pub name: String,
    /// Unix socket the hypervisor listens on for the host side.
    pub socket: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsShare {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pci: Option<PciAddress>,
    /// Mount tag the guest uses.
    pub tag: String,
    /// virtiofsd's vhost-user socket: the share is served by an external
    /// daemon over vhost-user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,
    /// Host directory the hypervisor itself serves with the in-process
    /// virtio-fs device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Serve the share read-only: every mutating operation is refused with
    /// EROFS. The in-process device enforces it; an external virtiofsd is
    /// started read-only by its owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

/// Where a share's contents come from, resolved from an [`FsShare`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsBacking {
    /// An external virtiofsd on this vhost-user socket.
    Socket(PathBuf),
    /// The in-process device rooted at this host directory.
    Directory(PathBuf),
}

impl FsShare {
    /// The share's backing. `None` when the description sets both `socket`
    /// and `path` or neither: exactly one must name the server.
    pub fn backing(&self) -> Option<FsBacking> {
        match (self.socket.as_ref(), self.path.as_ref()) {
            (Some(socket), None) => Some(FsBacking::Socket(socket.clone())),
            (None, Some(path)) => Some(FsBacking::Directory(path.clone())),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Machine {
    #[default]
    Microvm,
    Q35,
    Pc,
    /// The aarch64 `virt` machine: a GICv2, a PL011, fw_cfg over MMIO, two
    /// flash banks and a generic PCIe host.
    Virt,
    /// A Raspberry Pi board as its own machine (phase raspi, RG1): the map,
    /// the devices and the CPU of the board.
    Raspi(RaspiBoard),
    /// An Apple silicon computer as its own machine (phase asahi, N1): the
    /// map, the boot stage that hands m1n1 its boot arguments and device
    /// tree, and the devices of the board.
    Apple(AppleBoard),
}

/// The Apple boards that the `apple` machine models (phase asahi B1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppleBoard {
    /// The Mac mini of 2020: board J274, the M1 (T8103).
    J274,
}

/// The Raspberry Pi boards that the `raspi` machine models (phase raspi,
/// RQ2). Group B2 comes first, then B1, then B3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RaspiBoard {
    /// The Raspberry Pi 4 Model B: a BCM2711 with four Cortex-A72.
    Pi4b,
    /// The Raspberry Pi 400: the Pi 4B's SoC and VL805 in a keyboard, with
    /// 4 GiB (card RC7).
    Pi400,
    /// The Compute Module 4: the BCM2711 without the VL805, whose USB host
    /// is the SoC's own xHCI behind an MMIO front end (card RC7, RG4).
    Cm4,
    /// The Raspberry Pi 3 Model B: a BCM2837 with four Cortex-A53 and the
    /// two interrupt controllers of the BCM2836 family (group B1, RC10).
    Pi3b,
    /// The Raspberry Pi 3 Model B+: the BCM2837B0, its LAN7800 behind two
    /// LAN7515 hubs (card RC13).
    Pi3bplus,
    /// The Raspberry Pi 3 Model A+: the BCM2837B0 with 512 MiB and no wired
    /// network, which gets a USB network adapter (Q4, card RC13).
    Pi3aplus,
    /// The Compute Module 3 on its IO board: no wired network (Q4, RC13).
    Cm3,
    /// The Compute Module 3+ on its IO board: no wired network (Q4, RC13).
    Cm3plus,
    /// The Raspberry Pi Zero 2 W: the RP3A0 with 512 MiB and no wired
    /// network (Q4, card RC13).
    Zero2w,
    /// The Raspberry Pi 5: a BCM2712 with four Cortex-A76, its GIC-400
    /// and PSCI on `SMC` (group B3, RC14), with RP1 behind its PCIe host
    /// (RC15, RC16).
    Pi5,
    /// The Raspberry Pi 500: the Pi 5's machine in a keyboard, on the D0
    /// stepping of the BCM2712, with 8 GiB (card RC17).
    Pi500,
    /// The Compute Module 5 on its IO board: the Pi 5's machine with its
    /// PHY at MDIO address 0 (card RC17).
    Cm5,
}

impl Machine {
    pub fn is_microvm(&self) -> bool {
        *self == Self::Microvm
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuPolicy {
    #[default]
    Host,
    Nested,
}

impl CpuPolicy {
    pub fn is_host(&self) -> bool {
        *self == Self::Host
    }
}

/// The in-kernel PIT's policy for ticks it could not deliver in time.
/// `Replay` is KVM's default: each missed tick is delivered later, one
/// straight after another, so a guest that counts ticks keeps its time.
/// `Discard` drops them (`KVM_REINJECT_CONTROL` with `pit_reinject = 0`),
/// for a guest that does not survive a burst of timer interrupts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PitTicks {
    #[default]
    Replay,
    Discard,
}

impl PitTicks {
    pub fn is_replay(&self) -> bool {
        *self == Self::Replay
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareKind {
    Seabios,
    Ovmf,
    /// The UEFI firmware of an aarch64 `virt` machine, in its two flash
    /// banks: `code` and `vars`.
    Aavmf,
    /// The firmware of a riscv64 `virt` machine: OpenSBI in M-mode
    /// (`sbi`), then EDK2 `RISCV_VIRT` in S-mode from the first flash bank
    /// (`code`), with its variables in the second (`vars`).
    RiscvVirt,
}

/// Bus-zero BDF. Range and collision checks belong to machine validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PciAddress {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskBus {
    #[default]
    Virtio,
    Ahci,
    Ide,
    /// The SD card of a Raspberry Pi machine (phase raspi, RD5).
    Sd,
    /// The namespace of an NVMe controller, one PCI function per disk, at
    /// `pci` or in the next free slot. A `virt` machine takes it (card Z10
    /// of phase asahi). The disk's `id` is the controller's serial number,
    /// so it is 1 to 20 bytes of printable ASCII.
    Nvme,
    /// The namespace of the ANS2, the NVMe controller of an Apple machine
    /// (card Z11 of phase asahi, K5): one such disk, the machine's internal
    /// storage, with no `pci`, `port` or `cdrom`. The disk's `id` is the
    /// controller's serial number, as for `nvme`.
    AppleNvme,
}

impl DiskBus {
    pub fn is_virtio(&self) -> bool {
        *self == Self::Virtio
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Display {
    pub device: DisplayDevice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuMode>,
    /// Host-visible virtio-gpu aperture in bytes, not reserved physical VRAM.
    #[serde(
        default = "default_gpu_vram_bytes",
        skip_serializing_if = "is_default_gpu_vram_bytes"
    )]
    pub vram_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_node: Option<PathBuf>,
    /// The host device of an `agx` GPU when it is not a render node (card
    /// GZ11b of phase asahi): `software` is the first Vulkan device of type
    /// CPU, lavapipe in the container of `ci::hv-gate`. Only the apple
    /// machine takes it, in place of `render_node`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_device: Option<RenderDevice>,
    pub pci: PciAddress,
    pub rom: Option<PathBuf>,
    /// Native display socket; absent uses display.sock beside the control socket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,
    /// RFB socket; absent uses vnc.sock beside the control socket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vnc_socket: Option<PathBuf>,
}

pub const MIN_GPU_VRAM_BYTES: u64 = 256 << 20;
pub const MAX_GPU_VRAM_BYTES: u64 = 256 << 30;

pub const fn default_gpu_vram_bytes() -> u64 {
    4 << 30
}

fn is_default_gpu_vram_bytes(size: &u64) -> bool {
    *size == default_gpu_vram_bytes()
}

pub fn validate_gpu_vram_bytes(size: u64) -> Result<(), String> {
    if !size.is_power_of_two() || !(MIN_GPU_VRAM_BYTES..=MAX_GPU_VRAM_BYTES).contains(&size) {
        return Err("GPU vram_bytes must be a power of two in 256 MiB..=256 GiB".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DisplayDevice {
    StdVga,
    VirtioVga,
    CirrusVga,
    VmwareSvga,
    /// virtio-gpu without VGA (QEMU's `virtio-gpu-pci`): the display of the
    /// aarch64 `virt` machine, which decodes no legacy VGA. 2D only.
    VirtioGpu,
    /// The framebuffer that the VideoCore firmware gives through the
    /// mailbox: the display of the Raspberry Pi machines (phase raspi RD7).
    /// It is not a PCI function: its `pci` is 00:00.0 and unused.
    Bcm2835Fb,
    /// The framebuffer that the boot stage of the Apple M1 machine hands
    /// over in the video record of the boot arguments, which m1n1 turns
    /// into a `simple-framebuffer` (phase asahi N23). It is not a PCI
    /// function: its `pci` is 00:00.0 and unused.
    AppleBootFb,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NicModel {
    #[default]
    Virtio,
    E1000,
    Pcnet,
    /// The GENET v5 of the BCM2711, the wired NIC of the Raspberry Pi 4B
    /// (phase raspi, RC6): no PCI address, the stream attachment.
    Genet,
    /// The Ethernet function of the LAN9514 behind its hub on the DWC2,
    /// the NIC of the Raspberry Pi 3B (phase raspi, RC12).
    Lan9514,
    /// The LAN7800 behind the two hubs of a LAN7515 on the DWC2, the NIC of
    /// the Raspberry Pi 3B+; the Pi 3B takes it too (phase raspi, RC12).
    Lan7800,
    /// The Cadence GEM of RP1, the wired NIC of the Raspberry Pi 5 (phase
    /// raspi, RC16): no PCI address, the stream attachment.
    CadenceGem,
    /// The Broadcom BCM57762 behind port 2 of the Apple PCIe host, the
    /// wired NIC of the Mac mini (phase asahi, Z21): no PCI address of the
    /// description's, the stream attachment.
    Bcm57762,
}

impl NicModel {
    pub fn is_virtio(&self) -> bool {
        *self == Self::Virtio
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComPort {
    #[default]
    Com1,
    Com2,
}

impl ComPort {
    pub fn is_com1(&self) -> bool {
        *self == Self::Com1
    }

    pub fn io_base(self) -> u16 {
        match self {
            Self::Com1 => 0x3f8,
            Self::Com2 => 0x2f8,
        }
    }

    pub fn irq(self) -> u32 {
        match self {
            Self::Com1 => 4,
            Self::Com2 => 3,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialTransport {
    #[default]
    Virtio,
    Com1,
    Com2,
}

impl SerialTransport {
    pub fn is_virtio(&self) -> bool {
        *self == Self::Virtio
    }

    pub fn com_port(self) -> Option<ComPort> {
        match self {
            Self::Virtio => None,
            Self::Com1 => Some(ComPort::Com1),
            Self::Com2 => Some(ComPort::Com2),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuMode {
    Virgl,
    Venus,
    /// The GPU of the Apple M1 (AGX, phase asahi GS1, card GZ2): the `sgx`
    /// block, its ASC with the firmware's conversation and the UAT regions,
    /// beside the boot framebuffer `apple-boot-fb`. Only the apple machine
    /// takes it, and every other machine refuses it.
    Agx,
}

/// A host Vulkan device named by its kind rather than by a render node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderDevice {
    /// The first physical device of type CPU (Mesa's lavapipe).
    Software,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tpm {
    pub socket: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HyperV {
    Relaxed,
    Vapic,
    Spinlocks,
    Vpindex,
    Runtime,
    Time,
    Synic,
    Stimer,
    Reset,
    Frequencies,
    Reenlightenment,
    Tlbflush,
    Ipi,
    Avic,
    Evmbcs,
}

#[cfg(test)]
mod hyperv_wire_tests {
    use super::{CpuPolicy, HyperV};

    #[test]
    fn pinned_hyperv_and_cpu_policy() {
        let features = [
            HyperV::Relaxed,
            HyperV::Vapic,
            HyperV::Spinlocks,
            HyperV::Vpindex,
            HyperV::Runtime,
            HyperV::Time,
            HyperV::Synic,
            HyperV::Stimer,
            HyperV::Frequencies,
            HyperV::Reset,
            HyperV::Tlbflush,
            HyperV::Ipi,
            HyperV::Avic,
        ];
        let json = r#"["relaxed","vapic","spinlocks","vpindex","runtime","time","synic","stimer","frequencies","reset","tlbflush","ipi","avic"]"#;
        assert_eq!(serde_json::to_string(&features).unwrap(), json);
        assert_eq!(serde_json::from_str::<Vec<HyperV>>(json).unwrap(), features);
        assert_eq!(serde_json::to_string(&CpuPolicy::Host).unwrap(), "\"host\"");
        assert_eq!(
            serde_json::to_string(&CpuPolicy::Nested).unwrap(),
            "\"nested\""
        );
    }
}

#[cfg(test)]
mod audio_wire_tests {
    use super::{Audio, AudioDevice, MachineDescription, PciAddress};

    /// The audio section's wire shape, pinned (hv-audio D7): `device`,
    /// `microphone` defaulting off, the node identity, and the optional
    /// q35 PCI address.
    #[test]
    fn pinned_audio_section() {
        let json = r#"{"device":"hda","microphone":true,"node_name":"vmlab.lab.machine",
                "node_description":"vmlab machine"}"#
            .replace('\n', "");
        let audio: Audio = serde_json::from_str(&json).unwrap();
        assert_eq!(audio.device, AudioDevice::Hda);
        assert!(audio.microphone);
        assert_eq!(audio.node_name, "vmlab.lab.machine");
        assert_eq!(audio.node_description, "vmlab machine");
        assert_eq!(audio.pci, None);

        let json = r#"{"device":"virtio_snd","microphone":false,
                "node_name":"n","node_description":"d",
                "pci":{"bus":0,"device":27,"function":0}}"#
            .replace('\n', "");
        let audio: Audio = serde_json::from_str(&json).unwrap();
        assert_eq!(audio.device, AudioDevice::VirtioSnd);
        assert!(!audio.microphone);
        assert_eq!(
            audio.pci,
            Some(PciAddress {
                bus: 0,
                device: 27,
                function: 0
            })
        );

        // `microphone` is optional and defaults off; nothing else is.
        let minimal: Audio =
            serde_json::from_str(r#"{"device":"hda","node_name":"n","node_description":"d"}"#)
                .unwrap();
        assert!(!minimal.microphone);
        assert!(serde_json::from_str::<Audio>(r#"{"device":"hda"}"#).is_err());
        // The wire name of the device variants is snake_case.
        assert_eq!(
            serde_json::to_string(&AudioDevice::VirtioSnd).unwrap(),
            "\"virtio_snd\""
        );
    }

    /// The audio section rides at the top level of the machine description
    /// and is absent by default.
    #[test]
    fn audio_section_of_the_machine_description() {
        let base = serde_json::json!({
            "name": "m", "arch": "x86_64", "accel": "kvm", "vcpus": 1, "memory_mib": 64,
            "boot": {"kind": "kernel", "kernel": "/k", "initrd": null, "cmdline": ""},
            "disks": [], "nics": [], "serial_log": "/log", "ports": [],
        });
        let plain: MachineDescription = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(plain.audio, None);

        let mut with_audio = base;
        with_audio["audio"] = serde_json::json!({
            "device": "hda", "node_name": "n", "node_description": "d",
            "pci": {"bus": 0, "device": 27, "function": 0},
        });
        let desc: MachineDescription = serde_json::from_value(with_audio).unwrap();
        let audio = desc.audio.unwrap();
        assert_eq!(audio.device, AudioDevice::Hda);
        assert_eq!(audio.node_name, "n");
    }
}
