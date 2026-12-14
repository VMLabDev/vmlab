//! Guest OS profiles (PRD §5.3): named bundles of known-good hardware
//! defaults. Profiles are data — shipped as WCL, user-overridable and
//! user-extensible from `~/.config/vmlab/profiles/*.wcl`. Inheritance
//! precedence is VM block > template > profile; the profile is the floor.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow};
use wcl_lang::{Block, Document, Environment, Registry, disk_loader};

use crate::config::IssueList;
use crate::config::block::{Reader, Unspan, finish, place};

pub const PROFILE_SCHEMA_WCL: &str = include_str!("profile_schema.wcl");
pub const SHIPPED_PROFILES_WCL: &str = include_str!("shipped.wcl");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Machine {
    Q35,
    I440fx,
}

impl Machine {
    pub fn qemu_name(self) -> &'static str {
        match self {
            Machine::Q35 => "q35",
            Machine::I440fx => "pc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskBus {
    Virtio,
    Ide,
    Sata,
}

/// How scripted input (`vm.send_keys`/`mouse_*`) reaches the guest. QMP
/// `send-key` reaches whichever keyboard QEMU routes unbound input to — the
/// PS/2 one, or a USB keyboard where `input = "usb"` adds one, which is how
/// macOS and OpenCore are driven. `Vnc` routes input over the VM's VNC socket
/// instead — the path a real viewer uses (PRD §10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputTransport {
    #[default]
    Qmp,
    Vnc,
}

/// The device the vmlab guest agent's channel rides (PRD §7.4). One host
/// socket, one wire protocol; only the guest-facing device differs.
/// `VirtioSerial` is the `vmlab.agent.0` port a modern guest drives.
/// `IsaSerial` is a 16550 UART on COM1 for guests with no virtio drivers
/// (NT4 through XP/2003, Windows 9x, DOS, pre-virtio Linux) — the legacy
/// agent speaks the same protocol over it. `None` is a guest nothing can
/// run an agent on: never ready by handshake, screen-driven only.
/// `BoardUart` is the second UART of a board machine (a Raspberry Pi's mini
/// UART, phase raspi RV3), which the board's tree names in
/// `/chosen/vmlab,agent-uart`: the Rust agent serves on it with the framing
/// of its serial fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentTransport {
    #[default]
    VirtioSerial,
    IsaSerial,
    BoardUart,
    None,
}

impl AgentTransport {
    /// Whether the guest has an agent channel at all — the question every
    /// consumer short of the QEMU builder actually asks.
    pub fn has_channel(self) -> bool {
        !matches!(self, AgentTransport::None)
    }

    /// Whether the channel is a UART, where the guest speaks first so the
    /// host never leaves a hello in the device before an agent reads it.
    pub fn is_uart(self) -> bool {
        matches!(self, AgentTransport::IsaSerial | AgentTransport::BoardUart)
    }

    /// The schema spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            AgentTransport::VirtioSerial => "virtio-serial",
            AgentTransport::IsaSerial => "isa-serial",
            AgentTransport::BoardUart => "board-uart",
            AgentTransport::None => "none",
        }
    }
}

/// What the guest reads its real-time clock as (PRD §7.3), and so what the
/// RTC is started at. `Utc` is QEMU's default and what every Linux guest
/// expects; Windows guests on the Rust agent are made to expect it too
/// (`RealTimeIsUniversal`). `Localtime` is for guests that cannot be — DOS,
/// Windows 9x, NT4 through XP/2003 — whose RTC then holds the host's local
/// time (QEMU `-rtc base=localtime`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rtc {
    #[default]
    Utc,
    Localtime,
}

/// What the x86 timer (the PIT) does with ticks the guest was too late to
/// take (PRD §5.3). `Replay` is KVM's default: every missed tick is delivered
/// later, one straight after another, which keeps the clock of a guest that
/// counts ticks. `Discard` drops them, for a guest that does not survive the
/// burst: the standard-mode DOS extender of Windows 9x Setup faults in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PitTicks {
    #[default]
    Replay,
    Discard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareKind {
    Ovmf,
    Seabios,
}

/// Guest family used by validation, hardware selection and guest commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestOs {
    Linux,
    Windows,
    Macos,
}

impl GuestOs {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            p if p.starts_with("windows") => Some(Self::Windows),
            p if p.starts_with("linux") => Some(Self::Linux),
            p if p.starts_with("macos") => Some(Self::Macos),
            _ => None,
        }
    }
}

impl Profile {
    /// Older profiles signal their family through their name. Leave an
    /// unclassified profile unknown until a runtime command needs a default.
    pub fn guest_os(&self) -> Option<GuestOs> {
        self.family.or_else(|| GuestOs::from_name(&self.name))
    }
}

/// One guest OS profile. Every field is optional: `custom` assumes nothing
/// (PRD §5.3) and the QEMU defaults apply for whatever stays unset.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub name: String,
    pub family: Option<GuestOs>,
    /// Human-readable summary from the profile's WCL `description`. Nothing
    /// surfaces it yet (there is no `profile list` verb); parsed for schema
    /// parity.
    pub description: Option<String>,
    pub machine: Option<Machine>,
    pub firmware: Option<FirmwareKind>,
    pub secure_boot: Option<bool>,
    /// Under OVMF with secure boot off, boot the secure-boot firmware build
    /// on a blank store (setup mode, enforcing nothing) rather than the plain
    /// build, so the guest sees firmware that can do secure boot — what
    /// Windows 11 setup checks for. None = the plain build.
    pub secure_boot_capable: Option<bool>,
    /// The key store secure boot starts from (§5.2): `microsoft` or `setup`.
    /// None = Microsoft's, unless a higher layer names one.
    pub secure_boot_keys: Option<crate::config::model::SecureBootKeys>,
    pub tpm: Option<bool>,
    /// Boot with the hot-plug xHCI controller USB passthrough attaches to
    /// (§5.2.1). None = off.
    pub usb: Option<bool>,
    pub disk_bus: Option<DiskBus>,
    pub nic_model: Option<String>,
    pub display: Option<String>,
    /// QEMU `-cpu` model (§5.2) — for guests that cannot run on the host
    /// CPU's CPUID, such as Windows 9x. None = the accelerator default.
    pub cpu_model: Option<String>,
    /// Hyper-V enlightenments (§5.2) under KVM. None = off.
    pub hyperv: Option<bool>,
    /// The Apple SMC device (§5.2). None = off.
    pub apple_smc: Option<bool>,
    /// Keyboard and pointer devices (§5.2). None = PS/2 keyboard, USB
    /// tablet.
    pub input: Option<crate::config::model::InputDevices>,
    /// The guest's TSC (§5.2). None = QEMU's default.
    pub tsc: Option<crate::config::model::TscMode>,
    /// QEMU accelerator (§5.2). None = KVM when usable, else TCG.
    pub accel: Option<crate::config::model::AccelMode>,
    pub cpus: Option<u32>,
    pub memory: Option<u64>,
    /// The agent channel's device (§7.4). `agent_channel = false` in an
    /// older profile file still reads as [`AgentTransport::None`].
    pub agent_transport: AgentTransport,
    pub input_transport: InputTransport,
    /// The guest acts on an ACPI power-button press (§7.2). `None` = it
    /// does.
    pub acpi_shutdown: Option<bool>,
    /// A template build may seal after emulator quit for a guest that
    /// halts without powering itself off.
    pub seal_allow_quit: bool,
    /// The guest OS mounts virtiofs natively (`mount -t virtiofs` on Linux,
    /// the virtio-win driver + WinFsp on Windows) — makes it a candidate
    /// for `transport = "auto"` shares (§7.5).
    pub virtiofs: bool,
    /// What the guest reads the RTC as (§7.3).
    pub rtc: Rtc,
    /// What the PIT does with ticks the guest missed (§5.3).
    pub pit_ticks: PitTicks,
    /// Guest path an `@dev` workspace lands at when the decorator names none
    /// (§19.1). Guest-OS-shaped — `C:\src` on Windows, `/src` on Linux —
    /// which is why it is profile-sourced rather than a constant. `None`
    /// means the floor applies, never that the profile cannot host a dev
    /// machine ([`crate::dev`]).
    pub workspace_guest: Option<String>,
    /// Guest directory a `playbook {}` block pushes config-weave and its
    /// playbook folders into when the block names no `guest_dir`. `None`
    /// means the family default ([`crate::labd::playbook::resolve_guest_dir`]).
    pub playbook_dir: Option<String>,
}

/// The full profile set: shipped profiles plus user overrides/extensions.
#[derive(Debug, Clone)]
pub struct ProfileSet {
    profiles: BTreeMap<String, Profile>,
}

impl ProfileSet {
    /// Shipped profiles only.
    pub fn shipped() -> Result<Self> {
        let mut set = Self {
            profiles: BTreeMap::new(),
        };
        set.merge_source(SHIPPED_PROFILES_WCL, "<shipped profiles>")?;
        Ok(set)
    }

    /// Shipped profiles plus `*.wcl` files from the user profile directory
    /// (`~/.config/vmlab/profiles`). A user profile with a shipped name
    /// replaces it.
    pub fn load(user_dir: &Path) -> Result<Self> {
        let mut set = Self::shipped()?;
        if user_dir.is_dir() {
            let mut paths: Vec<_> = std::fs::read_dir(user_dir)
                .with_context(|| format!("reading {}", user_dir.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "wcl"))
                .collect();
            paths.sort();
            for path in paths {
                let source = std::fs::read_to_string(&path)
                    .with_context(|| format!("reading {}", path.display()))?;
                set.merge_source(&source, &path.display().to_string())
                    .with_context(|| format!("loading profiles from {}", path.display()))?;
            }
        }
        Ok(set)
    }

    /// Standard load from the XDG config dir.
    pub fn load_default() -> Result<Self> {
        Self::load(&crate::paths::config_dir().join("profiles"))
    }

    /// Exactly these profiles — what a caller that looked one up elsewhere
    /// (validation's context) hands the resolver.
    pub fn of(profiles: impl IntoIterator<Item = Profile>) -> Self {
        Self {
            profiles: profiles.into_iter().map(|p| (p.name.clone(), p)).collect(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Profile> {
        self.profiles.get(name)
    }

    pub fn exists(&self, name: &str) -> bool {
        self.profiles.contains_key(name)
    }

    /// All profile names (the web catalog endpoint and tests use this).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.profiles.keys().map(String::as_str)
    }

    fn merge_source(&mut self, source: &str, name: &str) -> Result<()> {
        for profile in parse_profiles(source, name)? {
            self.profiles.insert(profile.name.clone(), profile);
        }
        Ok(())
    }
}

fn registry() -> Registry {
    let mut r = Registry::new();
    r.register("vmlab-profile.wcl", PROFILE_SCHEMA_WCL);
    r
}

fn parse_profiles(source: &str, name: &str) -> Result<Vec<Profile>> {
    if !source.contains("import <vmlab-profile.wcl>") {
        return Err(anyhow!(
            "profile file {name} is missing `import <vmlab-profile.wcl>` at the top"
        ));
    }
    let doc = Document::open_at_with_loader(
        source,
        name,
        None,
        &Environment::new(),
        registry().loader(disk_loader()),
    )
    .map_err(|e| anyhow!("parse error in {name}: {e}"))?;
    let mut issues = crate::config::schema_issues(&doc);
    let mut out = Vec::new();
    for block in doc.blocks() {
        if block.kind() == "profile"
            && let Some(p) = extract_profile(&block, &mut issues)
        {
            out.push(p);
        }
    }
    place(&doc, &mut issues, true);
    Ok(finish(name, source, issues, Some(out))?)
}

/// The profile field mapping. Reading, coercion, spans and wording all come
/// from [`crate::config::block`] (ADR-0006).
fn extract_profile(b: &Block, issues: &mut IssueList) -> Option<Profile> {
    let mut r = Reader::new(b, issues);
    // Read the label, but keep reading: a nameless profile should not
    // swallow the diagnostics for everything else wrong with it.
    let name = r.label();
    let profile = Profile {
        name: String::new(),
        family: r
            .keyword(
                "family",
                &[
                    ("windows", GuestOs::Windows),
                    ("linux", GuestOs::Linux),
                    ("macos", GuestOs::Macos),
                ],
            )
            .unspan(),
        description: r.string("description").unspan(),
        machine: r
            .keyword("machine", &[("q35", Machine::Q35), ("pc", Machine::I440fx)])
            .unspan(),
        firmware: r
            .keyword(
                "firmware",
                &[
                    ("ovmf", FirmwareKind::Ovmf),
                    ("seabios", FirmwareKind::Seabios),
                ],
            )
            .unspan(),
        secure_boot: r.bool("secure_boot").unspan(),
        secure_boot_capable: r.bool("secure_boot_capable").unspan(),
        secure_boot_keys: r
            .keyword("secure_boot_keys", crate::config::model::SECURE_BOOT_KEYS)
            .unspan(),
        tpm: r.bool("tpm").unspan(),
        usb: r.bool("usb").unspan(),
        disk_bus: r
            .keyword(
                "disk_bus",
                &[
                    ("virtio", DiskBus::Virtio),
                    ("ide", DiskBus::Ide),
                    ("sata", DiskBus::Sata),
                ],
            )
            .unspan(),
        nic_model: r.string("nic_model").unspan(),
        display: r.string("display").unspan(),
        cpu_model: r
            .parsed("cpu_model", crate::config::model::parse_cpu_model)
            .unspan(),
        hyperv: r.bool("hyperv").unspan(),
        apple_smc: r.bool("apple_smc").unspan(),
        input: r.keyword("input", crate::config::model::INPUTS).unspan(),
        tsc: r.keyword("tsc", crate::config::model::TSCS).unspan(),
        accel: r.keyword("accel", crate::config::model::ACCELS).unspan(),
        cpus: r.int_at_least("cpus", 1).unspan(),
        memory: r.size("memory").unspan(),
        agent_transport: {
            // `agent_channel` is the bool this key replaced; still accepted
            // so a user profile written against it keeps loading.
            let alias = r.bool("agent_channel").unspan().map(|on| {
                if on {
                    AgentTransport::VirtioSerial
                } else {
                    AgentTransport::None
                }
            });
            r.keyword(
                "agent_transport",
                &[
                    ("virtio-serial", AgentTransport::VirtioSerial),
                    ("isa-serial", AgentTransport::IsaSerial),
                    ("board-uart", AgentTransport::BoardUart),
                    ("none", AgentTransport::None),
                ],
            )
            .unspan()
            .or(alias)
            .unwrap_or_default()
        },
        input_transport: r
            .keyword(
                "input_transport",
                &[("qmp", InputTransport::Qmp), ("vnc", InputTransport::Vnc)],
            )
            .unspan()
            .unwrap_or_default(),
        acpi_shutdown: r.bool("acpi_shutdown").unspan(),
        seal_allow_quit: r.bool("seal_allow_quit").unspan().unwrap_or(false),
        virtiofs: r.bool("virtiofs").unspan().unwrap_or(false),
        rtc: r
            .keyword("rtc", &[("utc", Rtc::Utc), ("localtime", Rtc::Localtime)])
            .unspan()
            .unwrap_or_default(),
        pit_ticks: r
            .keyword(
                "pit_ticks",
                &[("replay", PitTicks::Replay), ("discard", PitTicks::Discard)],
            )
            .unspan()
            .unwrap_or_default(),
        workspace_guest: r.string("workspace_guest").unspan(),
        playbook_dir: {
            let dir = r.string("playbook_dir").unspan();
            if let Some(d) = &dir
                && !crate::config::model::is_unix_absolute(d)
                && !crate::config::model::is_windows_absolute(d)
            {
                r.issue(format!(
                    "`playbook_dir` must be an absolute guest path (`/…` or `C:\\…`), got \"{d}\""
                ));
            }
            dir
        },
    };
    Some(Profile {
        name: name?,
        ..profile
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile may pin a QEMU CPU model (§5.2), but not an empty one; no
    /// shipped profile pins one — templates opt in.
    #[test]
    fn cpu_model_is_read_and_an_empty_one_refused() {
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { cpu_model = \"pentium3\" }\n",
            "<test>",
        )
        .unwrap();
        assert_eq!(ok[0].cpu_model.as_deref(), Some("pentium3"));

        let err = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { cpu_model = \"\" }\n",
            "<test>",
        )
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("`cpu_model` must name a QEMU CPU model"),
            "{err:#}"
        );

        // Only `macos` pins one: macOS boots on a supported Intel model, not
        // on the host CPU.
        let shipped = ProfileSet::shipped().unwrap();
        for name in shipped.names().filter(|n| *n != "macos") {
            assert_eq!(shipped.get(name).unwrap().cpu_model, None, "{name}");
        }
    }

    /// A profile may pick an accelerator (§5.2), only from the two there
    /// are; no shipped profile picks one.
    #[test]
    fn accel_is_read_and_an_unknown_one_refused() {
        use crate::config::model::AccelMode;
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { accel = \"tcg\" }\n",
            "<test>",
        )
        .unwrap();
        assert_eq!(ok[0].accel, Some(AccelMode::Tcg));

        let err = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { accel = \"hvf\" }\n",
            "<test>",
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("accel"), "{err:#}");

        let shipped = ProfileSet::shipped().unwrap();
        for name in shipped.names() {
            assert_eq!(shipped.get(name).unwrap().accel, None, "{name}");
        }
    }

    /// The shipped Windows profiles from Vista on turn the Hyper-V
    /// enlightenments on (§5.2); `macos` turns them off by name, and
    /// `windows-xp`, `windows-9x` and every other profile leave them unset.
    #[test]
    fn hyperv_is_on_for_the_enlightened_windows_profiles_only() {
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { hyperv = false }\n",
            "<test>",
        )
        .unwrap();
        assert_eq!(ok[0].hyperv, Some(false));

        let shipped = ProfileSet::shipped().unwrap();
        let on = [
            "windows-11",
            "windows-10",
            "windows-server",
            "windows-legacy",
        ];
        for name in shipped.names() {
            let want = match name {
                "macos" => Some(false),
                name => on.contains(&name).then_some(true),
            };
            assert_eq!(shipped.get(name).unwrap().hyperv, want, "{name}");
        }
    }

    /// Phase raspi RV4: the two Raspberry Pi profiles put the agent on the
    /// board's UART, and only they and the Apple M1 machine's `asahi`
    /// (card Z15) do; the keyword reads back.
    #[test]
    fn the_raspberry_pi_profiles_put_the_agent_on_the_board_uart() {
        let set = ProfileSet::shipped().unwrap();
        for name in set.names() {
            let want = matches!(name, "raspios" | "ubuntu-raspi" | "asahi" | "macos-m1");
            let p = set.get(name).unwrap();
            assert_eq!(
                p.agent_transport == AgentTransport::BoardUart,
                want,
                "{name}"
            );
            if want {
                assert_eq!((p.machine, p.firmware), (None, None), "{name}");
            }
        }
        assert!(AgentTransport::BoardUart.has_channel());
        assert!(AgentTransport::BoardUart.is_uart() && AgentTransport::IsaSerial.is_uart());
        assert!(!AgentTransport::VirtioSerial.is_uart());
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { agent_transport = \"board-uart\" }\n",
            "<test>",
        )
        .unwrap();
        assert_eq!(ok[0].agent_transport, AgentTransport::BoardUart);
    }

    #[test]
    fn shipped_profiles_load() {
        let set = ProfileSet::shipped().unwrap();
        let names: Vec<&str> = set.names().collect();
        for expected in [
            "windows-11",
            "windows-10",
            "windows-server",
            "windows-legacy",
            "windows-xp",
            "windows-9x",
            "linux-modern",
            "linux-generic",
            "macos",
            "custom",
        ] {
            assert!(
                names.contains(&expected),
                "missing shipped profile {expected}"
            );
        }

        let win11 = set.get("windows-11").unwrap();
        assert_eq!(win11.machine, Some(Machine::Q35));
        assert_eq!(win11.firmware, Some(FirmwareKind::Ovmf));
        assert_eq!(win11.secure_boot, Some(false));
        assert_eq!(win11.secure_boot_capable, Some(true));
        assert_eq!(win11.tpm, Some(true));
        assert_eq!(win11.memory, Some(8 << 30));

        let legacy = set.get("windows-legacy").unwrap();
        assert_eq!(legacy.machine, Some(Machine::I440fx));
        assert_eq!(legacy.firmware, Some(FirmwareKind::Seabios));
        assert_eq!(legacy.disk_bus, Some(DiskBus::Ide));
        assert_eq!(legacy.nic_model.as_deref(), Some("e1000"));
        // Vista/7-era guests drive virtio-serial; NT4 through XP/2003 and
        // the 9x/DOS profile get the legacy agent's COM1.
        assert_eq!(legacy.agent_transport, AgentTransport::VirtioSerial);
        assert_eq!(
            set.get("windows-xp").unwrap().agent_transport,
            AgentTransport::IsaSerial
        );
        assert_eq!(
            set.get("windows-9x").unwrap().agent_transport,
            AgentTransport::IsaSerial
        );

        let custom = set.get("custom").unwrap();
        assert!(custom.machine.is_none());
        assert!(custom.firmware.is_none());
        assert_eq!(custom.agent_transport, AgentTransport::VirtioSerial);
    }

    /// `macos` carries everything Phase 0's working command line needed that
    /// no other profile does (§5.2), and none of the Windows extras.
    #[test]
    fn the_macos_profile_carries_what_macos_boots_on() {
        use crate::config::model::{InputDevices, TscMode};
        let set = ProfileSet::shipped().unwrap();
        let mac = set.get("macos").unwrap();
        assert_eq!(mac.machine, Some(Machine::Q35));
        assert_eq!(mac.firmware, Some(FirmwareKind::Ovmf));
        assert_eq!(mac.secure_boot, Some(false));
        assert_eq!(mac.tpm, Some(false));
        assert_eq!(mac.disk_bus, Some(DiskBus::Sata));
        assert_eq!(mac.nic_model.as_deref(), Some("virtio-net-pci"));
        assert_eq!(mac.display.as_deref(), Some("vmware"));
        assert_eq!(
            mac.cpu_model.as_deref(),
            Some("Skylake-Client-v4,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on")
        );
        assert_eq!(mac.hyperv, Some(false));
        assert_eq!(mac.apple_smc, Some(true));
        assert_eq!(mac.input, Some(InputDevices::Usb));
        assert_eq!(mac.tsc, Some(TscMode::Host));
        assert_eq!(mac.agent_transport, AgentTransport::VirtioSerial);
        assert!(!mac.virtiofs);
        assert_eq!(mac.workspace_guest.as_deref(), Some("/Users/Shared/src"));
        // No other shipped profile asks for any of the three.
        for name in set.names().filter(|n| *n != "macos") {
            let p = set.get(name).unwrap();
            assert_eq!((p.apple_smc, p.input, p.tsc), (None, None, None), "{name}");
        }
    }

    /// Phase macos-m1, A6: `macos-m1` is eight vCPUs, the 8 GiB of the base
    /// Mac mini, no display and no machine or firmware of its own (the board
    /// gives them), the agent on the board's second serial port (A5, AT1).
    #[test]
    fn the_macos_m1_profile_is_the_m1_mac_without_a_display() {
        let set = ProfileSet::shipped().unwrap();
        let p = set.get(crate::config::model::MACOS_M1_PROFILE).unwrap();
        assert_eq!((p.cpus, p.memory), (Some(8), Some(8 << 30)));
        assert_eq!(p.agent_transport, AgentTransport::BoardUart);
        assert_eq!(
            (p.machine, p.firmware, p.display.as_deref()),
            (None, None, None)
        );
        assert_eq!(p.acpi_shutdown, Some(false));
    }

    /// `input` and `tsc` read their keywords and refuse others.
    #[test]
    fn input_and_tsc_read_their_keywords_and_refuse_others() {
        use crate::config::model::{InputDevices, TscMode};
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"p\" { input = \"ps2\" tsc = \"host\" }\n",
            "<test>",
        )
        .unwrap();
        assert_eq!(ok[0].input, Some(InputDevices::Ps2));
        assert_eq!(ok[0].tsc, Some(TscMode::Host));
        for bad in ["input = \"serial\"", "tsc = \"auto\""] {
            let err = parse_profiles(
                &format!("import <vmlab-profile.wcl>\nprofile \"p\" {{ {bad} }}\n"),
                "<test>",
            )
            .unwrap_err();
            let key = bad.split(' ').next().unwrap();
            assert!(format!("{err:#}").contains(key), "{err:#}");
        }
    }

    /// Only the guests that cannot read the RTC as UTC — NT4 through XP/2003,
    /// DOS and 9x — start it at local time (#166); every other shipped
    /// profile, Windows on the Rust agent included, leaves it UTC.
    #[test]
    fn only_the_pre_vista_windows_profiles_keep_a_local_rtc() {
        let set = ProfileSet::shipped().unwrap();
        for name in set.names() {
            let want = if matches!(name, "windows-xp" | "windows-9x") {
                Rtc::Localtime
            } else {
                Rtc::Utc
            };
            assert_eq!(set.get(name).unwrap().rtc, want, "{name}");
        }
    }

    /// Only `windows-9x` drops the PIT ticks its guest missed (card #705:
    /// Windows 95 Setup's DOS extender faults in the replayed burst). The NT
    /// profiles and TempleOS keep KVM's replay, which holds the clock of a
    /// guest that counts ticks and which none of them is known to fail on.
    #[test]
    fn only_windows_9x_discards_missed_pit_ticks() {
        let set = ProfileSet::shipped().unwrap();
        for name in set.names() {
            let want = if name == "windows-9x" {
                PitTicks::Discard
            } else {
                PitTicks::Replay
            };
            assert_eq!(set.get(name).unwrap().pit_ticks, want, "{name}");
        }
    }

    /// `pit_ticks` takes `replay` or `discard`, and nothing else.
    #[test]
    fn pit_ticks_reads_its_two_keywords_and_refuses_others() {
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\n\
             profile \"drop\" { pit_ticks = \"discard\" }\n\
             profile \"keep\" { pit_ticks = \"replay\" }\n\
             profile \"unset\" {}\n",
            "<test>",
        )
        .unwrap();
        let of = |n: &str| ok.iter().find(|p| p.name == n).unwrap().pit_ticks;
        assert_eq!(of("drop"), PitTicks::Discard);
        assert_eq!(of("keep"), PitTicks::Replay);
        assert_eq!(of("unset"), PitTicks::Replay);

        let err = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"x\" { pit_ticks = \"delay\" }\n",
            "<test>",
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("replay, discard"), "{err:#}");
    }

    /// `rtc` takes `utc` or `localtime`, and nothing else.
    #[test]
    fn rtc_reads_its_two_keywords_and_refuses_others() {
        let ok = parse_profiles(
            "import <vmlab-profile.wcl>\n\
             profile \"local\" { rtc = \"localtime\" }\n\
             profile \"utc\" { rtc = \"utc\" }\n\
             profile \"unset\" {}\n",
            "<test>",
        )
        .unwrap();
        let of = |n: &str| ok.iter().find(|p| p.name == n).unwrap().rtc;
        assert_eq!(of("local"), Rtc::Localtime);
        assert_eq!(of("utc"), Rtc::Utc);
        assert_eq!(of("unset"), Rtc::Utc);

        let err = parse_profiles(
            "import <vmlab-profile.wcl>\nprofile \"x\" { rtc = \"gmt\" }\n",
            "<test>",
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("utc, localtime"), "{err:#}");
    }

    /// `transport = "auto"` puts a share on virtiofs only where the profile
    /// claims the capability, so every shipped Windows profile leaving it
    /// off is what keeps `auto` on SMB there: virtio-win's VioFS driver
    /// fails large reads at random (#137). `linux-modern` keeps it on.
    #[test]
    fn no_shipped_windows_profile_claims_virtiofs() {
        let set = ProfileSet::shipped().unwrap();
        for name in set.names().filter(|n| n.starts_with("windows")) {
            assert!(
                !set.get(name).unwrap().virtiofs,
                "{name} must not claim virtiofs"
            );
        }
        assert!(set.get("linux-modern").unwrap().virtiofs);
    }

    /// `agent_channel` is the bool `agent_transport` replaced: a user
    /// profile still written against it loads, and the keyword wins when
    /// both are present.
    #[test]
    fn agent_channel_bool_reads_as_a_transport() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("t.wcl"),
            "import <vmlab-profile.wcl>\n\
             profile \"off\" { agent_channel = false }\n\
             profile \"on\" { agent_channel = true }\n\
             profile \"serial\" { agent_transport = \"isa-serial\" }\n\
             profile \"both\" { agent_channel = false agent_transport = \"isa-serial\" }\n",
        )
        .unwrap();
        let set = ProfileSet::load(tmp.path()).unwrap();
        let of = |n: &str| set.get(n).unwrap().agent_transport;
        assert_eq!(of("off"), AgentTransport::None);
        assert_eq!(of("on"), AgentTransport::VirtioSerial);
        assert_eq!(of("serial"), AgentTransport::IsaSerial);
        assert_eq!(of("both"), AgentTransport::IsaSerial);
        assert!(!AgentTransport::None.has_channel());
        assert!(AgentTransport::IsaSerial.has_channel());
    }

    #[test]
    fn user_profiles_override_and_extend() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("mine.wcl"),
            r#"import <vmlab-profile.wcl>
profile "windows-11" { machine = "pc" }
profile "freebsd" { machine = "q35" firmware = "seabios" }
"#,
        )
        .unwrap();
        let set = ProfileSet::load(tmp.path()).unwrap();
        // Override replaces the shipped definition entirely.
        assert_eq!(
            set.get("windows-11").unwrap().machine,
            Some(Machine::I440fx)
        );
        assert!(set.get("windows-11").unwrap().firmware.is_none());
        // Extension adds a new name.
        assert!(set.exists("freebsd"));
        // Shipped names survive.
        assert!(set.exists("linux-modern"));
    }

    /// The diagnostics a profile author now gets — the same wording a lab
    /// author gets for the same mistake, anchored at the line (ADR-0006).
    fn profile_err(body: &str) -> String {
        let source = format!("import <vmlab-profile.wcl>\n{body}");
        let err = parse_profiles(&source, "p.wcl").expect_err("profile should be rejected");
        format!("{err:#}")
    }

    #[test]
    fn family_overrides_the_name_and_unknown_profiles_stay_unclassified() {
        let source = r#"import <vmlab-profile.wcl>
profile "windows-test" { family = "linux" }
profile "desktop" { family = "macos" }
profile "custom" {}
"#;
        let profiles = parse_profiles(source, "p.wcl").unwrap();
        assert_eq!(profiles[0].guest_os(), Some(GuestOs::Linux));
        assert_eq!(profiles[1].guest_os(), Some(GuestOs::Macos));
        assert_eq!(profiles[2].guest_os(), None);
        let err = profile_err(r#"profile "x" { family = "other" }"#);
        assert!(err.contains("`family` must be one of windows, linux, macos"));
    }

    #[test]
    fn bad_profile_rejected_with_the_shared_wording() {
        assert_eq!(
            profile_err("profile \"x\" { machine = \"vax\" }\n"),
            "1 error(s) in p.wcl\n  p.wcl:2:15: `machine` must be one of q35, pc, got `vax`"
        );
        assert!(
            profile_err("profile \"x\" { firmware = \"bios\" }\n")
                .contains("`firmware` must be one of ovmf, seabios, got `bios`")
        );
        assert!(
            profile_err("profile \"x\" { disk_bus = \"scsi\" }\n")
                .contains("`disk_bus` must be one of virtio, ide, sata, got `scsi`")
        );
        assert!(
            profile_err("profile \"x\" { input_transport = \"usb\" }\n")
                .contains("`input_transport` must be one of qmp, vnc, got `usb`")
        );
    }

    #[test]
    fn profile_type_errors_read_like_lab_file_ones() {
        assert!(
            profile_err("profile \"x\" { nic_model = 3 }\n")
                .contains("`nic_model` must be a string, got an integer")
        );
        assert!(
            profile_err("profile \"x\" { tpm = \"yes\" }\n")
                .contains("`tpm` must be a bool, got a string")
        );
        assert!(
            profile_err("profile \"x\" { cpus = 0 }\n")
                .contains("`cpus` must be at least 1, got 0")
        );
        assert!(
            profile_err("profile \"x\" { memory = -1 }\n")
                .contains("`memory` must be at least 0, got -1")
        );
    }

    #[test]
    fn every_mistake_in_a_profile_file_is_reported_at_once() {
        let err =
            profile_err("profile \"a\" { machine = \"vax\" }\nprofile \"b\" { tpm = \"yes\" }\n");
        // Both mistakes in one pass, each at its own line — the second is
        // no longer hidden behind the first.
        assert!(
            err.contains("p.wcl:2:15: `machine` must be one of"),
            "{err}"
        );
        assert!(err.contains("p.wcl:3:15: `tpm` must be a bool"), "{err}");
    }

    /// A profile with no name label still reports what else is wrong with
    /// it — the label failure does not swallow the rest of the pass.
    #[test]
    fn a_nameless_profile_still_reports_its_other_mistakes() {
        let err = profile_err("profile { machine = \"vax\" }\n");
        assert!(err.contains("`profile` requires a name label"), "{err}");
        assert!(err.contains("`machine` must be one of q35, pc"), "{err}");
    }

    /// A field the profile schema does not name is the schema's to reject,
    /// not the extractor's — but it must still reach the user, positioned.
    #[test]
    fn an_unknown_field_is_rejected_by_the_schema() {
        let err = profile_err("profile \"x\" { bogus = 1 }\n");
        assert!(err.contains("bogus"), "{err}");
        assert!(err.contains("p.wcl:2:"), "unpositioned: {err}");
    }

    /// Spans survive as spans, not just as rendered text, whichever config
    /// file they came from (ADR-0006, story 19).
    #[test]
    fn a_profile_issue_carries_a_span_a_surface_can_use() {
        let source = "import <vmlab-profile.wcl>\nprofile \"x\" { machine = \"vax\" }\n";
        let err = parse_profiles(source, "p.wcl").unwrap_err();
        let issues = err
            .downcast_ref::<crate::config::block::IssueError>()
            .expect("profile errors carry their issues")
            .diagnostic();
        let span = issues.issues[0].span.expect("positioned");
        assert_eq!(
            &source[span.offset()..span.offset() + span.len()],
            "machine = \"vax\""
        );
    }

    /// `playbook_dir` (#169) is read, and must be absolute in one of the two
    /// guest forms — a relative path has no meaning in the guest.
    #[test]
    fn playbook_dir_is_read_and_must_be_absolute() {
        let source = concat!(
            "import <vmlab-profile.wcl>\n",
            "profile \"ro\" { playbook_dir = \"/var/opt/weave\" }\n",
            "profile \"win\" { playbook_dir = \"D:\\\\weave\" }\n",
        );
        let ps = parse_profiles(source, "p.wcl").unwrap();
        assert_eq!(ps[0].playbook_dir.as_deref(), Some("/var/opt/weave"));
        assert_eq!(ps[1].playbook_dir.as_deref(), Some("D:\\weave"));

        let err = profile_err("profile \"x\" { playbook_dir = \"weave\" }\n");
        assert!(err.contains("`playbook_dir` must be an absolute"), "{err}");
    }

    #[test]
    fn missing_import_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("noimport.wcl"), "profile \"x\" { }\n").unwrap();
        let err = ProfileSet::load(tmp.path()).unwrap_err();
        assert!(format!("{err:#}").contains("vmlab-profile.wcl"));
    }

    /// Review finding F18: a span in an imported file counts in that file.
    /// Applied to this file, whose second line is longer in bytes than in
    /// characters, the offset is inside a character.
    #[test]
    fn an_issue_in_an_imported_profile_file_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let inc = dir.path().join("inc.wcl");
        std::fs::write(
            &inc,
            "import <vmlab-profile.wcl>\nprofile \"p\" { machine = \"bogus\" }\n",
        )
        .unwrap();
        let top = format!(
            "import <vmlab-profile.wcl>\n// {}\nimport \"{}\"\nprofile \"q\" {{ }}\n",
            "\u{e9}".repeat(40),
            inc.display()
        );
        let err = parse_profiles(&top, "main.wcl").unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("`machine` must be one of"), "{text}");
        // In the imported file, at the line and column it is on there.
        assert!(
            text.contains(&format!("{}:2:15: ", inc.display())),
            "{text}"
        );
        assert!(!text.contains("main.wcl:"), "{text}");
    }
}
