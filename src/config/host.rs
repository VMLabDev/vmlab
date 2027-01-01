//! Host-level daemon configuration (PRD §9.4 pool override, §9.5 suffix,
//! §9.2 PSK, §8.1 watchdog threshold, §11 viewer, §6.4 chunk size, §20.4
//! shared-app clients), read from `~/.config/vmlab/config.wcl`. Every field
//! optional; defaults apply.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use vmlab_hv_firmware::apple::{aea, udif};
use vmlab_hv_proto::machine::{AppleDcpInterface, ApplePmpName};
use wcl_lang::Value;

use super::block::{Reader, Unspan, finish};

pub const HOST_SCHEMA_WCL: &str = include_str!("host_schema.wcl");

/// The workspace size guard's default cap (PRD §19.6). Sized to catch the
/// 4 GB `.vhdx` nobody wrote an ignore rule for while leaving room for the
/// large-but-legitimate files a source tree does hold, because the guard's
/// job is to refuse *unwanted* work — a build burst is wanted work that
/// happens to be large, and that warns rather than refuses.
pub const DEFAULT_WORKSPACE_MAX_FILE: u64 = 256 << 20;

pub const APPLE_SMC_OSK_REQUIRED: &str = "apple_smc = true requires host.apple.smc_osk in \
    ~/.config/vmlab/config.wcl; obtain it from your own Apple hardware. \
    See docs/manual/pages/reference/host-config.wcl (Apple SMC OSK)";

/// What a host config that still names the SMC key by its old place earns
/// (card #2915): the key works, and the warning says where it goes.
pub const APPLE_SMC_OSK_MOVED: &str = "host.apple_smc_osk is deprecated: move the key into the \
    apple block of ~/.config/vmlab/config.wcl, as host { apple { smc_osk = ... } }";

/// The `apple {}` block of the host config (card #2915): the values of
/// Apple's that a macOS guest needs and vmlab cannot ship. The user takes
/// each from their own Mac or restore image. Each is optional and a secret:
/// its type redacts `Debug`, errors and logs say only set or unset, no lab
/// file or template names it, and a launch hands it to vmlab-hv in the
/// description that goes through the private pipe
/// ([`vmlab_hv_proto::MachineDescription::has_secrets`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppleHost {
    /// The SMC key of `apple_smc = true`; `host.apple_smc_osk` is its old
    /// place.
    pub smc_osk: Option<AppleSmcOsk>,
    /// The PMP device name that macOS's CLPC asks for on the M1 machine
    /// (phase macos-m1, MS5j): every macos-m1 VM on this host gets it.
    /// `None` = the CLPC stays off.
    pub pmp_clpc_name: Option<ApplePmpName>,
    /// The value of the display firmware that a later macOS asks for (card
    /// #3267). Its `Debug` is redacted.
    pub dcp_interface: Option<AppleDcpInterface>,
    /// The keys of the encrypted images of macOS restore images (card
    /// #3264), each by its release and its image. A template build alone
    /// reads them ([`crate::template::archive_key`]), and vmlab-hv gets none.
    pub image_keys: BTreeMap<(String, String), AppleImageKey>,
}

/// The key of one encrypted image. Debug output must never expose it.
#[derive(Clone, PartialEq, Eq)]
pub struct AppleImageKey([u8; aea::KEY]);

impl std::fmt::Debug for AppleImageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl AppleImageKey {
    /// The key that `text` is, else the rule it breaks. The message never
    /// quotes it.
    pub fn parse(text: &str) -> Result<Self> {
        udif::base64(text)
            .ok()
            .filter(|_| text.len() == Self::CHARS && !text.contains(char::is_whitespace))
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or_else(|| {
                anyhow!(
                    "`key` must be {} bytes in base64, {} characters",
                    aea::KEY,
                    Self::CHARS
                )
            })
    }

    /// The characters of a key in base64 with its padding.
    const CHARS: usize = aea::KEY.div_ceil(3) * 4;

    pub fn expose(&self) -> &[u8; aea::KEY] {
        &self.0
    }
}

/// The PMP device name `value` is, else the rule it breaks. The message
/// never quotes it.
fn parse_pmp_clpc_name(value: String) -> Result<ApplePmpName> {
    let name = ApplePmpName::new(value);
    anyhow::ensure!(
        name.bytes().is_some(),
        "host.apple.pmp_clpc_name must be exactly {} printable ASCII characters",
        ApplePmpName::LEN
    );
    Ok(name)
}

/// The value of the display firmware `value` is, else the rule it breaks. The
/// message never quotes it.
fn parse_dcp_interface(value: String) -> Result<AppleDcpInterface> {
    let value = AppleDcpInterface::new(value);
    anyhow::ensure!(
        value.number().is_some(),
        "host.apple.dcp_interface must be a hexadecimal number of at most {} digits",
        AppleDcpInterface::DIGITS
    );
    Ok(value)
}

/// A host-supplied key. Debug output must never expose its contents.
#[derive(Clone, PartialEq, Eq)]
pub struct AppleSmcOsk(String);

impl std::fmt::Debug for AppleSmcOsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl AppleSmcOsk {
    pub fn parse(value: String) -> Result<Self> {
        anyhow::ensure!(
            value.len() == 64 && value.bytes().all(|b| (b' '..=b'~').contains(&b)),
            "host.apple.smc_osk must be exactly 64 printable ASCII characters"
        );
        Ok(Self(value))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// The pre-shared key that authenticates cross-host trunks (§9.2). Debug
/// output must never expose its contents.
#[derive(Clone, PartialEq, Eq)]
pub struct TrunkPsk(String);

impl std::fmt::Debug for TrunkPsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl TrunkPsk {
    /// The fewest characters a PSK may have. The trunk handshake gives a
    /// peer an HMAC under the PSK over values it can see, so a PSK must
    /// survive guessing offline at any rate (docs/reviews/networking.md N1):
    /// 32 random characters from `openssl rand -base64 32` do.
    pub const MIN_CHARS: usize = 32;

    /// A PSK of at least [`TrunkPsk::MIN_CHARS`] characters, else why not.
    pub fn parse(value: String) -> Result<Self> {
        Self::check(&value)?;
        Ok(Self(value))
    }

    /// Refuses a PSK shorter than [`TrunkPsk::MIN_CHARS`] characters. The
    /// message never quotes the key.
    pub fn check(value: &str) -> Result<()> {
        let chars = value.chars().count();
        anyhow::ensure!(
            chars >= Self::MIN_CHARS,
            "host.psk must be at least {} characters, and this one has {chars}: \
             a captured or dialled trunk handshake lets a peer test guesses offline, \
             so use a random key such as the output of `openssl rand -base64 32`",
            Self::MIN_CHARS
        );
        Ok(())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostConfig {
    /// Repository names or slash-terminated namespaces trusted for host scripts.
    pub trusted_template_repositories: Vec<String>,
    pub subnet_pool: ipnet::Ipv4Net,
    pub dns_suffix: String,
    pub dns_upstream: Option<String>,
    pub disk_low_percent: u8,
    pub psk: Option<TrunkPsk>,
    /// Apple's values that vmlab cannot ship, from the user (card #2915).
    pub apple: AppleHost,
    /// TCP listen port for inbound cross-host segment trunks (§9.2).
    pub trunk_port: u16,
    pub viewer: Option<String>,
    /// The host's waypipe client for shared apps (PRD §20.4); `None` =
    /// `waypipe` on `PATH`.
    pub waypipe: Option<std::path::PathBuf>,
    /// Whether `vmlab app run` may fall back from waypipe to X11 when the
    /// guest says it has no waypipe (PRD §20.1). Off by default: the guest
    /// answers that question, and X11 opens the host's X server to it.
    pub app_x11_fallback: bool,
    /// The ffmpeg console recordings are encoded with (PRD §11.1); `None` =
    /// `ffmpeg` on `PATH`. Read by the lab daemon when a recording starts.
    pub ffmpeg: Option<std::path::PathBuf>,
    pub oci_chunk_size: u64,
    /// The speed limit of template pushes in bytes per second
    /// (`oci_upload_limit`, written in bits or bytes per second); `None` =
    /// no limit.
    pub oci_upload_limit: Option<u64>,
    /// Network fast-path tier selection (§9.1 substitutable backend).
    pub fastpath: crate::net::fastpath::FastpathMode,
    /// Directory holding config-weave guest binaries; `None` = env var /
    /// XDG default (see `labd::playbook::resolve_bin_dir`).
    pub config_weave_bin_dir: Option<std::path::PathBuf>,
    /// The folder of the template store (PRD §6.2); `None` = the shared store
    /// of the machine where there is one, else the data folder of the account
    /// (see `template::place`).
    pub template_store: Option<std::path::PathBuf>,
    /// The workspace syncer's per-file size guard (PRD §19.6). Host config
    /// rather than a `@dev` argument: the cap is about this developer's link
    /// to this guest, not about the lab everyone shares — and the refusal
    /// message names it, because "raise the cap" has to point somewhere.
    pub workspace_max_file: u64,
    /// UEFI firmware override (PRD §5.2): `<dir>/<arch>/`, laid out like the
    /// bundled `firmware/` set. `None` = vmlab's bundled firmware, then the
    /// host's (see `qemu::firmware`).
    pub firmware_dir: Option<std::path::PathBuf>,
    /// The vmlab-hv binary (PRD §22); `None` = the one of this vmlab's
    /// install, then `vmlab-hv` on `PATH` (`own_parts::hypervisor`).
    pub vmlab_hv: Option<std::path::PathBuf>,
    /// Native console viewer (PRD §11); otherwise beside `vmlab_hv`, then
    /// in this vmlab's install, then PATH.
    pub vmlab_hv_viewer: Option<std::path::PathBuf>,
    /// Native viewer grab release chord; `None` keeps the viewer's default.
    pub viewer_release_chord: Option<String>,
    /// The hypervisor a machine that names none runs on, by kind (PRD §22,
    /// `host { hypervisor { … } }`). Automatic VMs and containers.
    pub hypervisor: crate::config::hypervisor::HypervisorDefaults,
    /// Set NOCOW on a machine's disk directory on btrfs before its disks
    /// are created (PRD §7.1, `nocow.rs`); `false` keeps them copy-on-write.
    pub btrfs_nocow: bool,
    /// The host GPUs (PRD §5.2), in declaration order: every host-specific
    /// GPU fact lives here, named, so a lab file names a GPU rather than a
    /// PCI address and stays portable between hosts.
    pub gpus: Vec<HostGpu>,
}

/// One declared host GPU (PRD §5.2): `gpu "<name>" { address = … }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostGpu {
    /// The label; a lab's `host_gpu` matches it case-insensitively.
    pub name: String,
    /// Host PCI address, `0000:72:00.0`.
    pub address: String,
    /// Vulkan ICD JSON overriding the driver-derived loader filter.
    pub vulkan_icd: Option<std::path::PathBuf>,
    /// Marked `default = true`. [`HostConfig::default_gpu`] is the one to
    /// ask: a lone block is the default without it.
    pub default: bool,
    /// The QEMU every VM on this GPU runs in place of `qemu-system-<arch>`
    /// on PATH — a patched build the GPU's driver needs. Absolute; whether
    /// it exists, runs and suits the VM's arch is asked at resolution
    /// (`qemu::hostgpu::render_plan`), since a host config is read on
    /// machines that never start a VM.
    pub qemu_binary: Option<std::path::PathBuf>,
    /// Variables set in the QEMU process's own environment, in key order,
    /// after vmlab's derived Vulkan loader variables — so these win.
    pub qemu_env: Vec<(String, String)>,
    /// Whether the supervisor holds this GPU out of runtime suspend while
    /// VMs render on it (ADR-0018).
    pub keepawake: KeepAwake,
    /// Hide this GPU's uncached host-visible memory types from a `vulkan`
    /// guest where the same heap has a cached one (PRD §5.2).
    /// None means automatic, based on the selected GPU's kernel driver.
    pub hide_uncached_memory: Option<bool>,
    /// The card's other PCI functions `passthrough` hands a vmlab-hv guest
    /// with it — its HDMI/DP audio (PRD §5.2). `None`, the key left out,
    /// takes every function of the slot already bound to `vfio-pci`; a list
    /// is exactly what goes, each entry refused at resolution
    /// (`qemu::hostgpu::render_plan`) unless it is bound to `vfio-pci`.
    pub passthrough_functions: Option<Vec<String>>,
}

/// A host GPU's `keepawake` (PRD §5.2, ADR-0018): whether the supervisor
/// runs a helper that keeps the GPU out of runtime suspend from the first
/// `virgl`/`vulkan` VM started on it until the supervisor stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeepAwake {
    /// Only an NVIDIA GPU that can runtime-suspend: `power/control` is
    /// `auto` and the driver does not report runtime D3 disabled.
    #[default]
    Auto,
    /// Always, on any driver with EGL.
    On,
    /// Never.
    Off,
}

impl KeepAwake {
    /// The spelling of each value, once, for the extractor.
    pub const NAMES: &'static [(&'static str, Self)] =
        &[("auto", Self::Auto), ("on", Self::On), ("off", Self::Off)];
}

/// Why `key` cannot name an environment variable: empty, or carrying the
/// `=` that ends a name in `environ`. `None` for a usable name.
pub fn env_key_problem(key: &str) -> Option<&'static str> {
    if key.is_empty() {
        Some("an empty variable name")
    } else if key.contains('=') {
        Some("a variable name containing `=`")
    } else {
        None
    }
}

/// What `gpu_address` says now that it is gone (PRD §5.2).
pub const GPU_ADDRESS_MOVED: &str = "host `gpu_address` was replaced by named host GPUs: \
     declare `gpu \"<name>\" { address = \"0000:01:00.0\" }` beside `host {}` in \
     ~/.config/vmlab/config.wcl — a lone block is the default, or mark one `default = true` (PRD §5.2)";

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            subnet_pool: "10.213.0.0/16".parse().expect("valid default pool"),
            trusted_template_repositories: vec!["ghcr.io/vmlabdev/vmlab-templates/".into()],
            dns_suffix: "vmlab.internal".to_string(),
            dns_upstream: None,
            disk_low_percent: 10,
            psk: None,
            apple: AppleHost::default(),
            trunk_port: 13947,
            viewer: None,
            waypipe: None,
            app_x11_fallback: false,
            ffmpeg: None,
            oci_chunk_size: crate::oci::chunking::DEFAULT_CHUNK_SIZE,
            oci_upload_limit: None,
            fastpath: crate::net::fastpath::FastpathMode::Auto,
            config_weave_bin_dir: None,
            workspace_max_file: DEFAULT_WORKSPACE_MAX_FILE,
            template_store: None,
            firmware_dir: None,
            vmlab_hv: None,
            vmlab_hv_viewer: None,
            viewer_release_chord: None,
            hypervisor: Default::default(),
            btrfs_nocow: true,
            gpus: Vec::new(),
        }
    }
}

fn valid_trust_entry(entry: &str) -> bool {
    let source = entry.strip_suffix('/').unwrap_or(entry);
    let Ok(reference) = crate::oci::reference::Reference::parse(source) else {
        return false;
    };
    // Parsing accepts tags and trims whitespace, but trust matches literal sources.
    if reference.source() != source {
        return false;
    }
    let host = reference.host.as_str();
    if host.starts_with('[') {
        return host.parse::<std::net::SocketAddrV6>().is_ok()
            || host
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .is_some_and(|s| s.parse::<std::net::Ipv6Addr>().is_ok());
    }
    let name = match host.split_once(':') {
        Some((name, port)) if port.parse::<u16>().is_ok() => name,
        Some(_) => return false,
        None => host,
    };
    let name = name.strip_suffix('.').unwrap_or(name);
    name.len() <= 253 && name.split('.').all(super::validate::is_dns_label)
}

impl HostConfig {
    /// Recheck sensitive settings at use without mixing revisions in a lab.
    pub(crate) fn current(&self) -> Result<Self> {
        let current = Self::load_default()?;
        if self != &current {
            anyhow::bail!("host configuration changed. Run `vmlab down`, then `vmlab up`");
        }
        Ok(current)
    }

    /// Load from the XDG config dir; absent file = all defaults.
    pub fn load_default() -> Result<Self> {
        Self::load(&crate::paths::config_dir().join("config.wcl"))
    }

    fn load(path: &Path) -> Result<Self> {
        let context = || format!("cannot read host config {}", path.display());
        let metadata = match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result.with_context(context)?,
        };
        let metadata = if metadata.is_symlink() {
            path.metadata().with_context(context)?
        } else {
            metadata
        };
        if !metadata.is_file() {
            return Err(anyhow!("{} is not a regular file", path.display()));
        }
        let source = std::fs::read_to_string(path).with_context(context)?;
        Self::parse(&source, &path.display().to_string())
    }

    /// [`HostConfig::load_default`] for a person-facing command that only
    /// looks for a program to start (a viewer, a shared-app client) and has
    /// nothing to refuse: a file that does not load is said on stderr, with
    /// what it then runs on. Never silent: the defaults are not what the
    /// file says.
    pub fn load_default_or_warn() -> Self {
        Self::or_warn(Self::load_default(), |warning| eprintln!("{warning}"))
    }

    fn or_warn(loaded: Result<Self>, warn: impl FnOnce(String)) -> Self {
        loaded.unwrap_or_else(|e| {
            warn(format!(
                "warning: the host config is unreadable, so its defaults are used: {e:#}"
            ));
            Self::default()
        })
    }

    /// The deprecated settings the host config names, one warning each, for
    /// whoever reports to a person or a log. A file that does not load says
    /// nothing here: loading it already did.
    pub fn deprecations() -> Vec<String> {
        let path = crate::paths::config_dir().join("config.wcl");
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|source| Self::parse_warned(&source, &path.display().to_string()).ok())
            .map(|(_, warnings)| warnings)
            .unwrap_or_default()
    }

    pub fn parse(source: &str, name: &str) -> Result<Self> {
        Self::parse_warned(source, name).map(|(cfg, _)| cfg)
    }

    /// [`HostConfig::parse`], with the deprecation warnings it earns. They
    /// are no part of the config: a value that moves to its new place is no
    /// change that a running lab must be restarted for.
    fn parse_warned(source: &str, name: &str) -> Result<(Self, Vec<String>)> {
        let mut warnings = Vec::new();
        let doc = super::open_schema(
            source,
            name,
            Path::new(name).parent(),
            "vmlab-host.wcl",
            HOST_SCHEMA_WCL,
        )?;
        let mut issues = super::schema_issues(&doc);
        let mut cfg = Self::default();
        let mut moved = Vec::new();
        let mut hosts = doc.blocks().filter(|b| b.kind() == "host");
        if let Some(block) = hosts.next() {
            let mut r = Reader::new(&block, &mut issues);
            // Every field is an override: absent (or malformed, which is
            // reported) leaves the default in place.
            if let Some(pool) = r.parse_as::<ipnet::Ipv4Net>("subnet_pool", "CIDR") {
                // Check the whole range because any of its /24s may be allocated.
                let network = pool.value.network();
                let broadcast = pool.value.broadcast();
                if !(1..=24).contains(&pool.value.prefix_len()) {
                    r.issue_at(
                        pool.span,
                        "`subnet_pool` must have a prefix length from /1 to /24",
                    );
                } else if network.octets()[0] == 0
                    || network.is_loopback()
                    || broadcast.is_loopback()
                    || broadcast.octets()[0] >= 224
                {
                    r.issue_at(
                        pool.span,
                        "`subnet_pool` must exclude 0.0.0.0/8, loopback, multicast, and reserved addresses at or above 240.0.0.0",
                    );
                } else {
                    cfg.subnet_pool = pool.value;
                }
            }
            if let Some(suffix) = r.string("dns_suffix") {
                let name = suffix.value.strip_suffix('.').unwrap_or(&suffix.value);
                if name.len() <= 253 && name.split('.').all(super::validate::is_dns_label) {
                    cfg.dns_suffix = suffix.value;
                } else {
                    r.issue_at(suffix.span, "`dns_suffix` must be a valid DNS domain name");
                }
            }
            if let Some(upstream) = r.string("dns_upstream") {
                match parse_upstream(&upstream.value) {
                    Some(addr) if addr.port() != 0 && !addr.ip().is_unspecified() => {
                        cfg.dns_upstream = Some(upstream.value);
                    }
                    Some(_) => r.issue_at(
                        upstream.span,
                        "`dns_upstream` must have a specified IP address and a nonzero port",
                    ),
                    None => r.issue_at(
                        upstream.span,
                        "`dns_upstream` must be an IP address, optionally with a port",
                    ),
                }
            }
            if let Some(v) = r.int_in("disk_low_percent", 0, 100).unspan() {
                cfg.disk_low_percent = v;
            }
            if let Some(v) = r.string("psk") {
                match TrunkPsk::parse(v.value) {
                    Ok(psk) => cfg.psk = Some(psk),
                    Err(why) => r.issue_at(v.span, why.to_string()),
                }
            }
            let old_osk = r.field_span("apple_smc_osk");
            if let Some(v) = r.string("apple_smc_osk") {
                warnings.push(APPLE_SMC_OSK_MOVED.to_string());
                match AppleSmcOsk::parse(v.value) {
                    Ok(key) => cfg.apple.smc_osk = Some(key),
                    Err(why) => r.issue_at(v.span, why.to_string()),
                }
            }
            for child in r.children().filter(|c| c.kind() == "apple") {
                let mut a = Reader::new(&child, r.issues());
                if let Some(v) = a.string("smc_osk") {
                    if old_osk.is_some() {
                        a.issue_at(
                            v.span,
                            "host.apple.smc_osk and the deprecated host.apple_smc_osk are both \
                             set: remove host.apple_smc_osk",
                        );
                    }
                    match AppleSmcOsk::parse(v.value) {
                        Ok(key) => cfg.apple.smc_osk = Some(key),
                        Err(why) => a.issue_at(v.span, why.to_string()),
                    }
                }
                if let Some(v) = a.string("pmp_clpc_name") {
                    match parse_pmp_clpc_name(v.value) {
                        Ok(name) => cfg.apple.pmp_clpc_name = Some(name),
                        Err(why) => a.issue_at(v.span, why.to_string()),
                    }
                }
                if let Some(v) = a.string("dcp_interface") {
                    match parse_dcp_interface(v.value) {
                        Ok(value) => cfg.apple.dcp_interface = Some(value),
                        Err(why) => a.issue_at(v.span, why.to_string()),
                    }
                }
                for block in a.children().filter(|c| c.kind() == "image_key") {
                    let mut k = Reader::new(&block, a.issues());
                    let release = k.label_at(0, "the macOS release as its first label");
                    let image = k.label_at(1, "the name of the image as its second label");
                    let key = k.required_string("key");
                    let (Some(release), Some(image)) = (release, image) else {
                        continue;
                    };
                    let name = format!("host.apple.image_key {release:?} {image:?}");
                    if let Some(v) = key {
                        match AppleImageKey::parse(&v.value) {
                            Ok(key) => {
                                if cfg.apple.image_keys.insert((release, image), key).is_some() {
                                    k.issue(format!("{name} is there twice"));
                                }
                            }
                            Err(why) => k.issue_at(v.span, format!("{name}: {why}")),
                        }
                    }
                }
            }
            if let Some(v) = r.port("trunk_port").unspan() {
                cfg.trunk_port = v;
            }
            cfg.viewer = r.string("viewer").unspan();
            let field = "trusted_template_repositories";
            if let Some(span) = r.field_span(field) {
                cfg.trusted_template_repositories = r.string_list(field);
                for (index, entry) in cfg.trusted_template_repositories.iter().enumerate() {
                    if !valid_trust_entry(entry) {
                        r.issue_at(
                            span,
                            format!(
                                "`{field}[{index}]` must be registry/repository or registry/namespace/ without a tag or wildcard"
                            ),
                        );
                    }
                }
            }
            cfg.waypipe = r.path("waypipe").unspan();
            cfg.ffmpeg = r.path("ffmpeg").unspan();
            if let Some(v) = r.bool("app_x11_fallback").unspan() {
                cfg.app_x11_fallback = v;
            }
            if let Some(v) = r
                .keyword("fastpath", crate::net::fastpath::FastpathMode::NAMES)
                .unspan()
            {
                cfg.fastpath = v;
            }
            cfg.config_weave_bin_dir = r.path("config_weave_bin_dir").unspan();
            cfg.firmware_dir = r.path("firmware_dir").unspan();
            if let Some(dir) = r.path("template_store") {
                if dir.value.is_absolute() {
                    cfg.template_store = Some(dir.value);
                } else {
                    r.issue_at(dir.span, "`template_store` must be an absolute path");
                }
            }
            cfg.vmlab_hv = r.path("vmlab_hv").unspan();
            cfg.vmlab_hv_viewer = r.path("vmlab_hv_viewer").unspan();
            cfg.viewer_release_chord = r.string("viewer_release_chord").unspan();
            if let Some(v) = r.bool("btrfs_nocow").unspan() {
                cfg.btrfs_nocow = v;
            }
            for child in r.children().filter(|c| c.kind() == "hypervisor") {
                use crate::config::hypervisor::HypervisorKind;
                let mut h = Reader::new(&child, r.issues());
                if let Some(v) = h.keyword("container", HypervisorKind::NAMES).unspan() {
                    cfg.hypervisor.container = Some(v);
                }
                if let Some(v) = h.keyword("vm", HypervisorKind::NAMES).unspan() {
                    cfg.hypervisor.vm = Some(v);
                }
            }
            if let Some(span) = r.field_span("gpu_address") {
                moved.push(super::Issue::at(span, GPU_ADDRESS_MOVED));
            }
            if let Some(size) = r.size("oci_chunk_size") {
                let max = crate::oci::chunking::MAX_CHUNK_SIZE;
                if (1..=max).contains(&size.value) {
                    cfg.oci_chunk_size = size.value;
                } else {
                    r.issue_at(
                        size.span,
                        format!("`oci_chunk_size` must be between 1 and {max} bytes"),
                    );
                }
            }
            if let Some(bits) = r.size("oci_upload_limit") {
                match crate::config::rate::bytes_per_second(bits.value) {
                    Ok(rate) => cfg.oci_upload_limit = Some(rate),
                    Err(e) => r.issue_at(bits.span, format!("`oci_upload_limit`: {e}")),
                }
            }
            if let Some(size) = r.int_at_least("workspace_max_file", 1).unspan() {
                cfg.workspace_max_file = size;
            }
        }
        for extra in hosts {
            Reader::new(&extra, &mut issues).issue("only one `host` block is allowed");
        }
        for block in doc.blocks().filter(|b| b.kind() == "gpu") {
            let mut r = Reader::new(&block, &mut issues);
            let (Some(name), Some(mut address)) = (r.label(), r.required_string("address")) else {
                continue;
            };
            if !normalize_pci_address(&mut address.value) {
                r.issue_at(
                    address.span,
                    format!(
                        "host gpu \"{name}\": `address` must be a PCI address like 0000:01:00.0"
                    ),
                );
            }
            let mut passthrough_functions = r.opt_string_list("passthrough_functions");
            if let Some(functions) = &mut passthrough_functions {
                for (index, function) in functions.iter_mut().enumerate() {
                    if !normalize_pci_address(function) {
                        r.issue_at(
                            r.field_span("passthrough_functions")
                                .unwrap_or(address.span),
                            format!(
                                "host gpu \"{name}\": `passthrough_functions` entry {} must be a \
                                 PCI address like 0000:01:00.1",
                                index + 1
                            ),
                        );
                    }
                }
            }
            let qemu_binary = r.path("qemu_binary");
            if let Some(path) = &qemu_binary
                && !path.value.is_absolute()
            {
                r.issue_at(
                    path.span,
                    format!(
                        "host gpu \"{name}\": `qemu_binary` must be an absolute path, got `{}`",
                        path.value.display()
                    ),
                );
            }
            let mut qemu_env = r.string_map("qemu_env");
            qemu_env.retain(|(key, _)| match env_key_problem(key) {
                Some(why) => {
                    r.issue(format!(
                        "host gpu \"{name}\": `qemu_env` has {why}: `{key}`"
                    ));
                    false
                }
                None => true,
            });
            let hide_uncached_memory =
                r.value("hide_uncached_memory").and_then(|v| match v.value {
                    Value::Bool(enabled) => Some(enabled),
                    Value::Utf8(s) if s == "auto" => None,
                    _ => {
                        r.issue_at(
                            v.span,
                            "`hide_uncached_memory` must be true, false, or \"auto\"",
                        );
                        None
                    }
                });
            let gpu = HostGpu {
                name,
                address: address.value,
                vulkan_icd: r.path("vulkan_icd").unspan(),
                default: r.bool("default").unspan().unwrap_or(false),
                qemu_binary: qemu_binary.unspan(),
                qemu_env,
                keepawake: r
                    .keyword("keepawake", KeepAwake::NAMES)
                    .unspan()
                    .unwrap_or_default(),
                hide_uncached_memory,
                passthrough_functions,
            };
            if let Some(prev) = cfg
                .gpus
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(&gpu.name))
            {
                r.issue(format!(
                    "host gpu \"{}\" is declared twice (as \"{}\" too); names match case-insensitively",
                    gpu.name, prev.name
                ));
                continue;
            }
            if gpu.default
                && let Some(prev) = cfg.gpus.iter().find(|g| g.default)
            {
                r.issue(format!(
                    "host gpu \"{}\" is marked `default = true`, and so is \"{}\": at most one may be",
                    gpu.name, prev.name
                ));
            }
            cfg.gpus.push(gpu);
        }
        super::supersede(&mut issues, moved);
        // Preserve byte offsets and lines without retaining secret-bearing
        // source excerpts in diagnostics, of this file or of one it imports.
        super::block::place(&doc, &mut issues, false);
        let diagnostic_source = super::sources::blank(source);
        let cfg = finish(name, &diagnostic_source, issues, Some(cfg))?;
        Ok((cfg, warnings))
    }

    /// The host GPU named `name`, matched case-insensitively.
    pub fn gpu(&self, name: &str) -> Option<&HostGpu> {
        self.gpus.iter().find(|g| g.name.eq_ignore_ascii_case(name))
    }

    /// The host GPU a lab gets when it names none, or names one this host
    /// lacks: the one marked `default = true`, else a lone declared GPU.
    pub fn default_gpu(&self) -> Option<&HostGpu> {
        self.gpus
            .iter()
            .find(|g| g.default)
            .or(match self.gpus.as_slice() {
                [only] => Some(only),
                _ => None,
            })
    }

    /// Where a segment's DNS forwards what it cannot answer (PRD §9.5):
    /// `dns_upstream` when set, else the host's own resolver. `None` leaves
    /// unmatched names NXDOMAIN.
    pub fn upstream_resolver(&self) -> Option<std::net::SocketAddr> {
        match self.dns_upstream.as_deref() {
            Some(upstream) => parse_upstream(upstream),
            None => host_resolver(),
        }
    }
}

/// Linux sysfs names use lowercase domain:bus:device.function with a
/// five-bit device number and a three-bit function number.
fn normalize_pci_address(address: &mut str) -> bool {
    static PCI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\A[0-9a-f]{4}:[0-9a-f]{2}:[01][0-9a-f]\.[0-7]\z").unwrap()
    });
    address.make_ascii_lowercase();
    PCI.is_match(address)
}

fn parse_upstream(s: &str) -> Option<std::net::SocketAddr> {
    if let Ok(sa) = s.parse() {
        return Some(sa);
    }
    s.parse::<std::net::IpAddr>()
        .ok()
        .map(|ip| std::net::SocketAddr::new(ip, 53))
}

/// The host's own resolver, read from /etc/resolv.conf (PRD §9.5: upstream
/// defaults to the host's resolver).
fn host_resolver() -> Option<std::net::SocketAddr> {
    let content = std::fs::read_to_string("/etc/resolv.conf").ok()?;
    for line in content.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("nameserver")
            && let Ok(ip) = rest.trim().parse::<std::net::IpAddr>()
        {
            // A loopback systemd-resolved stub still works — it's the
            // host's resolver, reachable from the daemon's host sockets.
            return Some(std::net::SocketAddr::new(ip, 53));
        }
    }
    None
}

/// The available memory in bytes, from the text of `/proc/meminfo`.
pub fn available_memory(meminfo: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| {
        line.strip_prefix("MemAvailable:")?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    })
}

/// Percentage of free space on the filesystem holding `path`.
pub fn free_space_percent(path: &Path) -> Result<u8> {
    let stat = nix::sys::statvfs::statvfs(path)?;
    let total = stat.blocks() as u64;
    if total == 0 {
        return Ok(100);
    }
    let avail = stat.blocks_available() as u64;
    Ok(((avail * 100) / total) as u8)
}

/// Periodic free-space watchdog (PRD §8.1): emits via `alert` when the
/// filesystem holding `path` drops below `threshold_percent` free —
/// edge-triggered, re-arming once space recovers. Exits when `cancel`
/// fires (daemon shutdown).
pub fn spawn_disk_watchdog(
    path: std::path::PathBuf,
    threshold_percent: u8,
    period: std::time::Duration,
    cancel: tokio_util::sync::CancellationToken,
    alert: impl Fn(u8) + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut alerted = false;
        loop {
            if let Ok(free) = free_space_percent(&path) {
                if free < threshold_percent && !alerted {
                    alerted = true;
                    alert(free);
                } else if free >= threshold_percent {
                    alerted = false;
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(period) => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_smc_osk_is_optional_validated_and_hidden() {
        assert!(HostConfig::default().apple.smc_osk.is_none());
        for value in ["T".repeat(64), " ".repeat(64), ",\"\\".repeat(21) + "~"] {
            let source = format!(
                "import <vmlab-host.wcl>\nhost {{ apple {{ smc_osk = {} }} }}",
                serde_json::to_string(&value).unwrap()
            );
            let host = HostConfig::parse(&source, "<test>").unwrap();
            assert_eq!(host.apple.smc_osk.as_ref().unwrap().expose(), value);
            assert!(!format!("{host:?}").contains(&value));
        }
        for value in [
            "T".repeat(63),
            "T".repeat(65),
            "é".repeat(32),
            "\t".repeat(64),
            "\n".repeat(64),
            "\u{7f}".repeat(64),
        ] {
            let source = format!(
                "import <vmlab-host.wcl>\nhost {{ apple {{ smc_osk = {} }} }}",
                serde_json::to_string(&value).unwrap()
            );
            let error = HostConfig::parse(&source, "<test>").unwrap_err();
            assert!(
                error.to_string().contains("exactly 64 printable ASCII"),
                "{error}"
            );
            assert!(!format!("{error:?}").contains(&source));
        }
    }

    /// Card #2915: the PMP device name of the `apple` block is optional,
    /// exactly 3 printable ASCII characters, and hidden from `Debug` and
    /// from the errors. "ZZZ" and the bad values are placeholders of ours,
    /// not the real name, which vmlab never ships.
    #[test]
    fn the_apple_block_validates_and_hides_the_pmp_clpc_name() {
        let parse = |value: &str| {
            HostConfig::parse(
                &format!("import <vmlab-host.wcl>\nhost {{ apple {{ pmp_clpc_name = {value} }} }}"),
                "<test>",
            )
        };
        assert_eq!(HostConfig::default().apple, AppleHost::default());
        let host = HostConfig::parse("import <vmlab-host.wcl>\nhost { apple { } }", "<test>");
        assert_eq!(host.unwrap().apple, AppleHost::default());
        let host = parse("\"ZZZ\"").unwrap();
        assert_eq!(host.apple.pmp_clpc_name.as_ref().unwrap().expose(), "ZZZ");
        assert!(host.apple.smc_osk.is_none());
        assert!(!format!("{host:?}").contains("ZZZ"));
        for bad in ["\"\"", "\"QQ\"", "\"QQQQ\"", "\"Q\\tQ\"", "\"Q\u{e9}\""] {
            let error = parse(bad).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("host.apple.pmp_clpc_name must be exactly 3 printable ASCII"),
                "{error}"
            );
            let value = bad.trim_matches('"');
            assert!(value.is_empty() || !format!("{error:?}").contains(value));
        }
        // Not a string: refused, and the value is not quoted either.
        let error = parse("987").unwrap_err();
        assert!(!format!("{error:?}").contains("987"), "{error:?}");
    }

    /// Card #3267: the value of the display firmware is optional, checked, and
    /// hidden from `Debug` and from the errors. The numbers are placeholders of
    /// ours, not the real value, which vmlab never ships.
    #[test]
    fn the_apple_block_validates_and_hides_the_dcp_interface() {
        let parse = |value: &str| {
            HostConfig::parse(
                &format!("import <vmlab-host.wcl>\nhost {{ apple {{ dcp_interface = {value} }} }}"),
                "<test>",
            )
        };
        let host = parse("\"0x12345678\"").unwrap();
        let value = host.apple.dcp_interface.as_ref().unwrap();
        assert_eq!(value.number(), Some(0x1234_5678));
        assert!(!format!("{host:?}").contains("12345678"));
        for bad in ["\"\"", "\"123456789\"", "\"98z\"", "987"] {
            let error = parse(bad).unwrap_err();
            let shown = format!("{error:?}");
            assert!(shown.contains("dcp_interface"), "{shown}");
            let value = bad.trim_matches('"');
            assert!(value.is_empty() || !shown.contains(value), "{shown}");
        }
    }

    /// Card #3264: the keys of encrypted images are optional, one for each
    /// release and image, also for a release and an image that this vmlab
    /// does not know. An error names the labels and the rule, never the
    /// text, and `Debug` hides a key. The keys are made up.
    #[test]
    fn the_apple_block_validates_and_hides_the_image_keys() {
        use base64::Engine as _;
        let base64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let parse = |blocks: &str| {
            let source = format!("import <vmlab-host.wcl>\nhost {{ apple {{\n{blocks}\n}} }}");
            HostConfig::parse(&source, "<test>")
        };
        let block = |release: &str, image: &str, key: &str| {
            format!("image_key \"{release}\" \"{image}\" {{ key = \"{key}\" }}\n")
        };
        assert!(HostConfig::default().apple.image_keys.is_empty());

        let keys = [
            ("27.3.1", "system", [0x11; 32]),
            ("27.3.1", "os-cryptex", [0x22; 32]),
            ("99.9", "system", [0x33; 32]),
            ("27.3.1", "made-up", [0x44; 32]),
        ];
        let blocks: String = keys
            .iter()
            .map(|k| block(k.0, k.1, &base64(&k.2)))
            .collect();
        let host = parse(&blocks).unwrap();
        assert_eq!(host.apple.image_keys.len(), keys.len());
        for (release, image, key) in &keys {
            let name = (release.to_string(), image.to_string());
            assert_eq!(host.apple.image_keys[&name].expose(), key);
            assert!(!format!("{host:?}").contains(&base64(key)));
        }
        assert!(!format!("{host:?}").contains("17, 17"), "{host:?}");

        let good = base64(&[0x55; 32]);
        for bad in [
            String::new(),
            base64(&[0x55; 31]),
            base64(&[0x55; 33]),
            good.trim_end_matches('=').to_string(),
            good.replacen('V', "-", 1),
            format!("{} {}", &good[..20], &good[20..]),
            hex::encode([0x55; 32]),
        ] {
            let error = format!("{:?}", parse(&block("27.3.1", "system", &bad)).unwrap_err());
            assert!(
                error
                    .contains("host.apple.image_key \"27.3.1\" \"system\": `key` must be 32 bytes"),
                "{error}"
            );
            assert!(bad.is_empty() || !error.contains(&bad), "{error}");
        }

        let twice = block("27.3.1", "system", &good).repeat(2);
        let error = format!("{:?}", parse(&twice).unwrap_err());
        assert!(
            error.contains("\"27.3.1\" \"system\" is there twice"),
            "{error}"
        );
        assert!(!error.contains(&good));
        for bad in [
            format!("image_key \"27.3.1\" {{ key = \"{good}\" }}"),
            format!("image_key {{ key = \"{good}\" }}"),
            "image_key \"27.3.1\" \"system\" { }".to_string(),
            "image_key \"27.3.1\" \"system\" { key = 987 }".to_string(),
        ] {
            let error = format!("{:?}", parse(&bad).unwrap_err());
            assert!(!error.contains(&good) && !error.contains("987"), "{error}");
        }
    }

    /// Card #2915: the SMC key's old place still works and earns a warning
    /// that does not show it; its new place earns none; the move is no
    /// change of the config; both at once are refused.
    #[test]
    fn the_old_apple_smc_osk_works_with_a_deprecation_warning() {
        let key = "T".repeat(64);
        let parse = |body: &str| {
            HostConfig::parse_warned(
                &format!("import <vmlab-host.wcl>\nhost {{ {body} }}"),
                "<test>",
            )
        };
        let old = format!("apple_smc_osk = \"{key}\"");
        let new = format!("apple {{ smc_osk = \"{key}\" }}");
        let (from_old, warnings) = parse(&old).unwrap();
        assert_eq!(warnings, [APPLE_SMC_OSK_MOVED]);
        let (from_new, warnings) = parse(&new).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(from_new.apple.smc_osk.as_ref().unwrap().expose(), key);
        assert_eq!(from_old, from_new);
        let error = parse(&format!("{old}\n{new}")).unwrap_err();
        assert!(
            error.to_string().contains("remove host.apple_smc_osk"),
            "{error}"
        );
        assert!(!format!("{error:?}").contains(&key));
    }

    /// The trunk PSK is a secret like the OSK (config review F6).
    #[test]
    fn the_psk_is_hidden_from_debug() {
        let host = HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { psk = \"sekrit-psk-0123456789abcdefghijklmn\" }",
            "<test>",
        )
        .unwrap();
        assert!(host.psk.is_some());
        assert!(!format!("{host:?}").contains("sekrit-psk"));
    }

    /// A short PSK is refused when the host config is read, not when a
    /// trunk first opens, and the error never quotes it (config review N5,
    /// networking review N1).
    #[test]
    fn a_short_psk_is_refused() {
        for value in ["", "k", &"p".repeat(TrunkPsk::MIN_CHARS - 1)] {
            let source = format!("import <vmlab-host.wcl>\nhost {{ psk = \"{value}\" }}");
            let error = HostConfig::parse(&source, "<test>").unwrap_err();
            assert!(
                error.to_string().contains("at least 32 characters"),
                "{error}"
            );
            if !value.is_empty() {
                assert!(!format!("{error:?}").contains(&format!("\"{value}\"")));
            }
        }
        let value = "p".repeat(TrunkPsk::MIN_CHARS);
        let source = format!("import <vmlab-host.wcl>\nhost {{ psk = \"{value}\" }}");
        let host = HostConfig::parse(&source, "<test>").unwrap();
        assert_eq!(
            host.psk.as_ref().map(TrunkPsk::expose),
            Some(value.as_str())
        );
    }

    #[test]
    fn only_a_missing_host_file_selects_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.wcl");
        assert_eq!(HostConfig::load(&path).unwrap().trunk_port, 13947);
        std::fs::create_dir(&path).unwrap();
        let err = HostConfig::load(&path).unwrap_err().to_string();
        assert!(err.contains("config.wcl is not a regular file"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_host_symlink_must_resolve_to_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.wcl");
        let target = dir.path().join("settings.wcl");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let err = HostConfig::load(&path).unwrap_err().to_string();
        assert!(err.contains("config.wcl"), "{err}");
        std::fs::write(
            target,
            "import <vmlab-host.wcl>\nhost { trunk_port = 1234 }\n",
        )
        .unwrap();
        assert_eq!(HostConfig::load(&path).unwrap().trunk_port, 1234);
    }

    #[test]
    fn duplicate_host_points_to_the_second_block() {
        let err = host_err("host {}\nhost { trunk_port = 1234 }");
        assert!(err.contains("config.wcl:3:1: only one"), "{err}");
    }

    #[test]
    fn malformed_trust_entries_are_reported_by_index() {
        let err = host_err(
            r#"host { trusted_template_repositories = ["", "/", "ghcr.io", "ghcr.io/"] }"#,
        );
        for index in 0..4 {
            let location = format!("config.wcl:2:8: `trusted_template_repositories[{index}]`");
            assert!(err.contains(&location), "{err}");
        }
        for bad in [
            "ghcr.io/org:latest",
            "ghcr.io/org/*",
            "ghcr.io/org//",
            "ghcr.io/../name",
            " ghcr.io/org",
            "bad host.io/org",
            "localhost:bad/org",
        ] {
            assert!(!valid_trust_entry(bad), "{bad}");
        }
        for good in ["ghcr.io/org/", "localhost:5000/org/name", "[::1]:5000/org/"] {
            assert!(valid_trust_entry(good), "{good}");
        }
    }

    #[test]
    fn defaults_when_absent() {
        let cfg = HostConfig::default();
        assert_eq!(cfg.subnet_pool.to_string(), "10.213.0.0/16");
        assert_eq!(cfg.dns_suffix, "vmlab.internal");
        assert_eq!(cfg.disk_low_percent, 10);
        assert_eq!(cfg.oci_chunk_size, 512 << 20);
        assert_eq!(cfg.oci_upload_limit, None, "unset is no limit");
        assert_eq!(cfg.workspace_max_file, DEFAULT_WORKSPACE_MAX_FILE);
        assert_eq!(cfg.firmware_dir, None);
        assert!(cfg.btrfs_nocow);
        assert!(cfg.gpus.is_empty() && cfg.default_gpu().is_none());
        assert!(crate::template::trust::repository_trusted(
            &cfg.trusted_template_repositories,
            "ghcr.io",
            "vmlabdev/vmlab-templates/windows-11"
        ));
    }

    #[test]
    fn parses_explicit_template_script_trust() {
        let cfg = HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { trusted_template_repositories = [\"ghcr.io/org/template\"] }",
            "config.wcl",
        ).unwrap();
        assert_eq!(cfg.trusted_template_repositories, ["ghcr.io/org/template"]);
        let cfg = HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { trusted_template_repositories = [] }",
            "config.wcl",
        )
        .unwrap();
        assert!(!crate::template::trust::repository_trusted(
            &cfg.trusted_template_repositories,
            "ghcr.io",
            "vmlabdev/vmlab-templates/windows-11"
        ));
    }

    /// The default hypervisor is keyed by machine kind (PRD §22) and starts
    /// at QEMU for both; the vmlab-hv binary is a tool path like the rest.
    #[test]
    fn parses_the_hypervisor_defaults_and_binary() {
        use crate::config::hypervisor::HypervisorKind;
        let none = HostConfig::default();
        assert_eq!(none.hypervisor.container, None);
        assert_eq!(none.hypervisor.vm, None);
        assert_eq!(none.vmlab_hv, None);
        assert_eq!(none.vmlab_hv_viewer, None);
        assert_eq!(none.viewer_release_chord, None);

        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
host {
  vmlab_hv = "/opt/vmlab-hv/bin/vmlab-hv"
  vmlab_hv_viewer = "/opt/viewer with spaces/vmlab-hv-viewer"
  viewer_release_chord = "ctrl_r+alt_r"
  hypervisor { container = "vmlab" }
}
"#,
            "<test>",
        )
        .unwrap();
        assert_eq!(cfg.hypervisor.container, Some(HypervisorKind::Vmlab));
        assert_eq!(cfg.hypervisor.vm, None);
        assert_eq!(
            cfg.vmlab_hv.as_deref(),
            Some(Path::new("/opt/vmlab-hv/bin/vmlab-hv"))
        );
        assert_eq!(
            cfg.vmlab_hv_viewer.as_deref(),
            Some(Path::new("/opt/viewer with spaces/vmlab-hv-viewer"))
        );
        assert_eq!(cfg.viewer_release_chord.as_deref(), Some("ctrl_r+alt_r"));

        let err = HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { hypervisor { vm = \"xen\" } }\n",
            "<test>",
        )
        .unwrap_err();
        assert!(format!("{err:?}").contains("xen"), "{err:?}");
    }

    #[test]
    fn the_template_store_is_an_absolute_path() {
        let parse = |dir: &str| {
            let text = format!("import <vmlab-host.wcl>\nhost {{ template_store = \"{dir}\" }}\n");
            HostConfig::parse(&text, "<test>")
        };
        assert_eq!(HostConfig::default().template_store, None);
        assert_eq!(
            parse("/srv/templates").unwrap().template_store.as_deref(),
            Some(Path::new("/srv/templates"))
        );
        let err = parse("templates").unwrap_err();
        assert!(format!("{err:?}").contains("absolute path"), "{err:?}");
    }

    #[test]
    fn parses_overrides() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
host {
  subnet_pool      = "10.99.0.0/16"
  dns_suffix       = "lab.local"
  disk_low_percent = 5
  psk              = "sekrit-0123456789abcdefghijklmnopq"
  trunk_port       = 13948
  oci_chunk_size   = 128MiB
  fastpath         = "sockmap"
  workspace_max_file = 2GiB
  firmware_dir     = "/opt/edk2"
  waypipe          = "/opt/waypipe/bin/waypipe"
  ffmpeg           = "/opt/ffmpeg/bin/ffmpeg"
  app_x11_fallback = true
  btrfs_nocow      = false
}
"#,
            "<test>",
        )
        .unwrap();
        assert_eq!(cfg.subnet_pool.to_string(), "10.99.0.0/16");
        assert_eq!(cfg.dns_suffix, "lab.local");
        assert_eq!(cfg.disk_low_percent, 5);
        assert_eq!(
            cfg.psk.as_ref().map(TrunkPsk::expose),
            Some("sekrit-0123456789abcdefghijklmnopq")
        );
        assert_eq!(cfg.trunk_port, 13948);
        assert_eq!(cfg.oci_chunk_size, 128 << 20);
        assert_eq!(cfg.fastpath, crate::net::fastpath::FastpathMode::Sockmap);
        assert_eq!(cfg.workspace_max_file, 2 << 30);
        assert!(!cfg.btrfs_nocow);
        assert!(cfg.app_x11_fallback);
        assert_eq!(cfg.firmware_dir.as_deref(), Some(Path::new("/opt/edk2")));
        assert_eq!(
            cfg.waypipe.as_deref(),
            Some(Path::new("/opt/waypipe/bin/waypipe"))
        );
        assert_eq!(
            cfg.ffmpeg.as_deref(),
            Some(Path::new("/opt/ffmpeg/bin/ffmpeg"))
        );
    }

    #[test]
    fn host_gpu_addresses_must_be_complete_pci_addresses() {
        for address in [
            "/tmp/gpu",
            "../0000:01:00.0",
            "01:00.0",
            "0000:gg:00.0",
            "0000:01:20.0",
            "0000:01:00.8",
            "0000:01:00.0,extra",
        ] {
            let err = host_err(&format!("gpu \"A\" {{ address = \"{address}\" }}\n"));
            assert!(err.contains("`address` must be a PCI address"), "{err}");
        }
        let err = host_err(
            r#"gpu "A" {
  address = "0000:01:00.0"
  passthrough_functions = ["0000:01:00.1", "0000:01:00.8"]
}
"#,
        );
        assert!(err.contains("`passthrough_functions` entry 2"), "{err}");
    }

    #[test]
    fn host_gpu_addresses_use_sysfs_case() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "A" { address = "FFFF:FF:1F.0" passthrough_functions = ["FFFF:FF:1F.7"] }
"#,
            "<test>",
        )
        .unwrap();
        let gpu = &cfg.gpus[0];
        assert_eq!(gpu.address, "ffff:ff:1f.0");
        assert_eq!(
            gpu.passthrough_functions.as_ref().unwrap()[0],
            "ffff:ff:1f.7"
        );
    }

    /// Host GPUs are named by their label, in declaration order, and the one
    /// marked `default = true` is the default.
    #[test]
    fn parses_named_host_gpus() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1"    { address = "0000:72:00.0" }
gpu "Nvidia1" { address = "0000:01:00.0"  default = true }
gpu "Nvidia2" { address = "0000:05:00.0"  vulkan_icd = "/usr/share/vulkan/icd.d/nvidia_icd.json" }
"#,
            "<test>",
        )
        .unwrap();
        let names: Vec<&str> = cfg.gpus.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["AMD1", "Nvidia1", "Nvidia2"]);
        assert_eq!(cfg.gpus[0].address, "0000:72:00.0");
        assert_eq!(
            cfg.gpus[2].vulkan_icd.as_deref(),
            Some(Path::new("/usr/share/vulkan/icd.d/nvidia_icd.json"))
        );
        assert_eq!(cfg.default_gpu().unwrap().name, "Nvidia1");
        assert_eq!(cfg.gpu("nvidia2").unwrap().name, "Nvidia2");
        assert!(cfg.gpu("Nope").is_none());
    }

    /// A host GPU carries its own QEMU and the variables that QEMU runs
    /// under; a GPU that names neither has neither.
    #[test]
    fn parses_a_host_gpus_qemu_binary_and_env() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1" { address = "0000:72:00.0" }
gpu "Nvidia1" {
  address     = "0000:01:00.0"
  default     = true
  qemu_binary = "/opt/qemu-vmlab/bin/qemu-system-x86_64"
  qemu_env    = { VKR_DEBUG: "validate", RENDER_SERVER_EXEC_PATH: "/opt/virgl/virgl_render_server" }
}
"#,
            "<test>",
        )
        .unwrap();
        let nv = cfg.gpu("Nvidia1").unwrap();
        assert_eq!(
            nv.qemu_binary.as_deref(),
            Some(Path::new("/opt/qemu-vmlab/bin/qemu-system-x86_64"))
        );
        assert_eq!(
            nv.qemu_env,
            [
                (
                    "RENDER_SERVER_EXEC_PATH".to_string(),
                    "/opt/virgl/virgl_render_server".to_string()
                ),
                ("VKR_DEBUG".into(), "validate".into()),
            ]
        );
        let amd = cfg.gpu("AMD1").unwrap();
        assert!(amd.qemu_binary.is_none() && amd.qemu_env.is_empty());
    }

    /// Omitting the setting selects the same policy as explicit "auto".
    #[test]
    fn parses_a_host_gpus_hide_uncached_memory() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1"    { address = "0000:72:00.0"  default = true }
gpu "Nvidia1" { address = "0000:01:00.0"  hide_uncached_memory = true }
gpu "Nvidia2" { address = "0000:05:00.0"  hide_uncached_memory = false }
gpu "Intel"   { address = "0000:00:02.0"  hide_uncached_memory = "auto" }
"#,
            "<test>",
        )
        .unwrap();
        let policies: Vec<_> = cfg.gpus.iter().map(|g| g.hide_uncached_memory).collect();
        assert_eq!(policies, [None, Some(true), Some(false), None]);
        let err = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1" { address = "0000:72:00.0" hide_uncached_memory = "off" }
"#,
            "<test>",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("must be true, false, or \"auto\""),
            "{err}"
        );
    }

    /// `passthrough_functions` tells a key left out from an empty list:
    /// the first takes what is bound to `vfio-pci`, the second nothing.
    #[test]
    fn parses_a_host_gpus_passthrough_functions() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1"    { address = "0000:72:00.0"  default = true }
gpu "Nvidia1" { address = "0000:01:00.0"  passthrough_functions = [] }
gpu "Nvidia2" { address = "0000:05:00.0"  passthrough_functions = ["0000:05:00.1"] }
"#,
            "<test>",
        )
        .unwrap();
        let functions: Vec<_> = cfg
            .gpus
            .iter()
            .map(|g| g.passthrough_functions.clone())
            .collect();
        assert_eq!(
            functions,
            [None, Some(vec![]), Some(vec!["0000:05:00.1".to_string()])]
        );
    }

    /// `keepawake` reads `auto`, `on` or `off`, defaults to `auto`, and
    /// refuses anything else by name.
    #[test]
    fn parses_a_host_gpus_keepawake() {
        let cfg = HostConfig::parse(
            r#"import <vmlab-host.wcl>
gpu "AMD1"    { address = "0000:72:00.0"  keepawake = "on" }
gpu "Nvidia1" { address = "0000:01:00.0"  default = true }
gpu "Nvidia2" { address = "0000:05:00.0"  keepawake = "off" }
"#,
            "<test>",
        )
        .unwrap();
        let modes: Vec<KeepAwake> = cfg.gpus.iter().map(|g| g.keepawake).collect();
        assert_eq!(modes, [KeepAwake::On, KeepAwake::Auto, KeepAwake::Off]);
        let err = host_err("gpu \"Nvidia1\" { address = \"0000:01:00.0\"  keepawake = \"yes\" }\n");
        assert!(
            err.contains("`keepawake` must be one of auto, on, off, got `yes`"),
            "{err}"
        );
    }

    /// A relative `qemu_binary` would resolve against whatever directory
    /// the daemon runs in, and a `qemu_env` value must be a string.
    #[test]
    fn rejects_a_relative_qemu_binary_and_a_non_string_env_value() {
        let err = host_err(
            "gpu \"Nvidia1\" { address = \"0000:01:00.0\"  qemu_binary = \"bin/qemu\" }\n",
        );
        assert!(
            err.contains(
                "host gpu \"Nvidia1\": `qemu_binary` must be an absolute path, got `bin/qemu`"
            ),
            "{err}"
        );
        let err = host_err("gpu \"Nvidia1\" { address = \"0000:01:00.0\"  qemu_env = { N: 3 } }\n");
        assert!(err.contains("`qemu_env.N` must be a string"), "{err}");
        let err = host_err("gpu \"Nvidia1\" { address = \"0000:01:00.0\"  qemu_env = \"A=1\" }\n");
        assert!(
            err.contains("`qemu_env` must be a record of strings"),
            "{err}"
        );
    }

    /// An environment name may be neither empty nor carry `=`, which ends
    /// a name in `environ`.
    #[test]
    fn an_empty_or_equals_bearing_env_key_is_refused() {
        assert_eq!(env_key_problem(""), Some("an empty variable name"));
        assert_eq!(
            env_key_problem("A=B"),
            Some("a variable name containing `=`")
        );
        assert_eq!(env_key_problem("VKR_DEBUG"), None);
    }

    /// One declared GPU is the default without saying so; two unmarked
    /// ones leave no default.
    #[test]
    fn a_lone_host_gpu_is_the_default() {
        let one = HostConfig::parse(
            "import <vmlab-host.wcl>\ngpu \"Intel1\" { address = \"0000:00:02.0\" }\n",
            "<t>",
        )
        .unwrap();
        assert_eq!(one.default_gpu().unwrap().name, "Intel1");
        let two = HostConfig::parse(
            "import <vmlab-host.wcl>\n\
             gpu \"A\" { address = \"0000:00:02.0\" }\n\
             gpu \"B\" { address = \"0000:01:00.0\" }\n",
            "<t>",
        )
        .unwrap();
        assert!(two.default_gpu().is_none());
    }

    /// Names match case-insensitively, so two that differ only in case are
    /// one name declared twice; and at most one GPU is the default.
    #[test]
    fn rejects_duplicate_names_and_two_defaults() {
        let err = host_err(
            "gpu \"nvidia1\" { address = \"0000:01:00.0\" }\n\
             gpu \"Nvidia1\" { address = \"0000:05:00.0\" }\n",
        );
        assert!(err.starts_with("1 error(s)"), "{err}");
        assert!(
            err.contains(
                "config.wcl:3:1: host gpu \"Nvidia1\" is declared twice (as \"nvidia1\" too)"
            ),
            "{err}"
        );
        let err = host_err(
            "gpu \"A\" { address = \"0000:01:00.0\"  default = true }\n\
             gpu \"B\" { address = \"0000:05:00.0\"  default = true }\n",
        );
        assert!(
            err.contains("host gpu \"B\" is marked `default = true`, and so is \"A\""),
            "{err}"
        );
        let err = host_err("gpu \"A\" { default = true }\n");
        assert!(err.contains("address"), "{err}");
    }

    /// v0.24's `gpu_address` is refused with where it went, not the
    /// schema's bare unknown-field complaint.
    #[test]
    fn gpu_address_is_refused_with_the_migration() {
        let err = host_err("host { gpu_address = \"0000:72:00.0\" }\n");
        assert!(err.starts_with("1 error(s)"), "{err}");
        assert!(
            err.contains(&format!("config.wcl:2:8: {GPU_ADDRESS_MOVED}")),
            "{err}"
        );
    }

    /// The diagnostics a host-config author now gets — same wording as a
    /// lab file, anchored at the line (ADR-0006).
    fn host_err(body: &str) -> String {
        let source = format!("import <vmlab-host.wcl>\n{body}");
        let err = HostConfig::parse(&source, "config.wcl").expect_err("should be rejected");
        format!("{err:#}")
    }

    #[test]
    fn an_unusable_chunk_size_is_refused_at_load() {
        for size in ["0", "2GiB"] {
            assert!(
                host_err(&format!("host {{ oci_chunk_size = {size} }}\n"))
                    .contains("config.wcl:2:8: `oci_chunk_size`")
            );
        }
    }

    /// `oci_upload_limit` is a rate in bits or bytes per second, read into
    /// bytes per second.
    #[test]
    fn the_upload_limit_takes_bit_and_byte_units() {
        for (text, bytes) in [
            ("50Mbit", 6_250_000),
            ("20Mbit", 2_500_000),
            ("6MiB", 6 * 1024 * 1024),
            ("1.5MB", 1_500_000),
            ("800kbit", 100_000),
            ("8000", 1000),
        ] {
            let cfg = HostConfig::parse(
                &format!("import <vmlab-host.wcl>\nhost {{ oci_upload_limit = {text} }}\n"),
                "<test>",
            )
            .unwrap();
            assert_eq!(cfg.oci_upload_limit, Some(bytes), "{text}");
        }
    }

    #[test]
    fn a_bad_upload_limit_is_refused_at_load() {
        for rate in ["0", "4bit"] {
            let err = host_err(&format!("host {{ oci_upload_limit = {rate} }}\n"));
            assert!(
                err.contains("config.wcl:2:8: `oci_upload_limit`"),
                "{rate}: {err}"
            );
        }
        // A unit the rate does not have, and a negative rate.
        for rate in ["5km", "-5Mbit"] {
            let err = host_err(&format!("host {{ oci_upload_limit = {rate} }}\n"));
            assert!(err.contains("config.wcl:2:"), "{rate}: {err}");
        }
    }

    #[test]
    fn a_zero_workspace_cap_is_refused_at_load() {
        assert!(
            host_err("host { workspace_max_file = 0 }\n")
                .contains("config.wcl:2:8: `workspace_max_file`")
        );
    }

    #[test]
    fn an_unusable_subnet_pool_is_refused_at_load() {
        for pool in [
            "10.0.0.0/28",
            "0.0.0.0/0",
            "224.0.0.0/4",
            "0.0.0.0/8",
            "64.0.0.0/2",
            "127.1.0.0/16",
            "192.0.0.0/2",
        ] {
            let err = host_err(&format!("host {{ subnet_pool = \"{pool}\" }}\n"));
            assert!(err.contains("config.wcl:2:8: `subnet_pool`"), "{err}");
        }
    }

    #[test]
    fn an_unusable_dns_setting_is_refused() {
        for (field, value) in [
            ("dns_upstream", "10.0.0.1:0"),
            ("dns_upstream", "0.0.0.0"),
            ("dns_upstream", "::"),
            ("dns_suffix", ""),
            ("dns_suffix", "has space"),
            ("dns_suffix", "lab..local"),
            ("dns_suffix", "-lab.local"),
        ] {
            let err = host_err(&format!("host {{ {field} = \"{value}\" }}\n"));
            assert!(err.contains(&format!("config.wcl:2:8: `{field}`")), "{err}");
        }
    }

    #[test]
    fn a_malformed_dns_upstream_is_refused() {
        for upstream in ["dns.corp", "10.0.0.1:"] {
            assert!(
                host_err(&format!("host {{ dns_upstream = \"{upstream}\" }}\n"))
                    .contains("config.wcl:2:8: `dns_upstream`")
            );
        }
    }

    #[test]
    fn a_dns_upstream_ip_accepts_an_optional_port() {
        for (upstream, address) in [
            ("192.0.2.1", "192.0.2.1:53"),
            ("192.0.2.1:5353", "192.0.2.1:5353"),
            ("2001:db8::1", "[2001:db8::1]:53"),
            ("[2001:db8::1]:5353", "[2001:db8::1]:5353"),
        ] {
            let source =
                format!("import <vmlab-host.wcl>\nhost {{ dns_upstream = \"{upstream}\" }}");
            let host = HostConfig::parse(&source, "config.wcl").unwrap();
            assert_eq!(host.upstream_resolver(), Some(address.parse().unwrap()));
        }
    }

    #[test]
    fn rejects_bad_values() {
        assert_eq!(
            host_err("host { disk_low_percent = 200 }\n"),
            "1 error(s) in config.wcl\n  \
             config.wcl:2:8: `disk_low_percent` must be between 0 and 100, got 200"
        );
        assert!(
            host_err("host { trunk_port = 0 }\n")
                .contains("`trunk_port` must be between 1 and 65535, got 0")
        );
        assert!(
            host_err("host { trunk_port = 70000 }\n")
                .contains("`trunk_port` must be between 1 and 65535, got 70000")
        );
        assert!(
            host_err("host { fastpath = \"fast\" }\n")
                .contains("`fastpath` must be one of auto, off, sockmap, afxdp, got `fast`")
        );
        assert!(
            host_err("host { subnet_pool = \"10.213\" }\n").contains("malformed CIDR `10.213`")
        );
        assert!(
            host_err("host { dns_suffix = 3 }\n")
                .contains("`dns_suffix` must be a string, got an integer")
        );
        assert!(HostConfig::parse("host { }\n", "<t>").is_err());
    }

    #[test]
    fn every_mistake_in_a_host_config_is_reported_at_once() {
        let err = host_err("host {\n  trunk_port = 0\n  fastpath = \"fast\"\n}\n");
        assert!(err.starts_with("2 error(s) in config.wcl"), "{err}");
        assert!(
            err.contains("config.wcl:3:3: `trunk_port` must be"),
            "{err}"
        );
        assert!(err.contains("config.wcl:4:3: `fastpath` must be"), "{err}");
    }

    /// A field the host schema does not name is the schema's to reject, not
    /// the extractor's — but it must still reach the user, positioned.
    #[test]
    fn an_unknown_field_is_rejected_by_the_schema() {
        let err = host_err("host { bogus = 1 }\n");
        assert!(err.contains("bogus"), "{err}");
        assert!(err.contains("config.wcl:2:"), "unpositioned: {err}");
    }

    /// Spans survive as spans, not just as rendered text (ADR-0006, story 19).
    #[test]
    fn a_host_config_issue_carries_a_span_a_surface_can_use() {
        let source = "import <vmlab-host.wcl>\nhost { trunk_port = 0 }\n";
        let err = HostConfig::parse(source, "config.wcl").unwrap_err();
        let diag = err
            .downcast_ref::<crate::config::block::IssueError>()
            .expect("host config errors carry their issues")
            .diagnostic();
        let span = diag.issues[0].span.expect("positioned");
        assert_eq!(
            &source[span.offset()..span.offset() + span.len()],
            "trunk_port = 0"
        );
    }

    /// The one spelling of each fastpath mode: what the extractor accepts is
    /// what `FastpathMode::parse` accepts, by construction.
    #[test]
    fn fastpath_accepts_exactly_the_modes_parse_knows() {
        for (name, mode) in crate::net::fastpath::FastpathMode::NAMES {
            let cfg = HostConfig::parse(
                &format!("import <vmlab-host.wcl>\nhost {{ fastpath = \"{name}\" }}\n"),
                "<t>",
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(cfg.fastpath, *mode);
        }
    }

    #[test]
    fn free_space_works() {
        let pct = free_space_percent(Path::new("/")).unwrap();
        assert!(pct <= 100);
    }

    #[tokio::test]
    async fn watchdog_edge_triggers() {
        // Threshold 101% can't be satisfied → alert exactly once per arm.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = tokio_util::sync::CancellationToken::new();
        let handle = spawn_disk_watchdog(
            std::env::temp_dir(),
            101,
            std::time::Duration::from_millis(10),
            cancel.clone(),
            move |free| {
                let _ = tx.send(free);
            },
        );
        let first = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .unwrap();
        assert!(first.is_some());
        // No second alert while still below threshold.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(rx.try_recv().is_err());
        // Cancellation stops the loop (joinable, not aborted).
        cancel.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("watchdog exits on cancel")
            .unwrap();
    }

    /// Review finding F18: an issue in an imported file names that file and
    /// its line there, not a line of `config.wcl` where nothing is wrong.
    #[test]
    fn an_issue_in_an_imported_host_file_names_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let inc = dir.path().join("inc.wcl");
        std::fs::write(
            &inc,
            "import <vmlab-host.wcl>\n\n\n\n\n\n\n\ngpu \"g\" { address = \"0000:01:00.0\" keepawake = \"bogus\" }\n",
        )
        .unwrap();
        let top = "import <vmlab-host.wcl>\nimport \"inc.wcl\"\nhost { disk_low_percent = 10 }\n";
        let path = dir.path().join("config.wcl");
        let err = HostConfig::parse(top, path.to_str().unwrap()).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("`keepawake` must be one of"), "{text}");
        assert!(text.contains(&format!("{}:9:", inc.display())), "{text}");
        assert!(!text.contains("config.wcl:"), "{text}");
        // The host config holds secrets: no text of either file is kept.
        let diag = err
            .downcast_ref::<crate::config::block::IssueError>()
            .expect("host config errors carry their issues")
            .diagnostic();
        for issue in &diag.issues {
            let origin = issue.origin.as_ref().expect("in the imported file");
            assert!(
                origin.inner().chars().all(|c| c == ' ' || c == '\n'),
                "{:?}",
                origin.inner()
            );
        }
    }

    /// Review finding F17: where a command has nothing to refuse, a file
    /// that does not load is said, with the mistake. Never silent.
    #[test]
    fn an_unreadable_host_config_is_said_where_the_defaults_are_used() {
        let unreadable = HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { trunk_port = 0 }\n",
            "c.wcl",
        );
        let mut said = Vec::new();
        let cfg = HostConfig::or_warn(unreadable, |w| said.push(w));
        assert_eq!(cfg.trunk_port, HostConfig::default().trunk_port);
        assert_eq!(said.len(), 1);
        assert!(
            said[0].starts_with("warning: the host config is unreadable"),
            "{}",
            said[0]
        );
        assert!(said[0].contains("trunk_port"), "{}", said[0]);

        let mut said = Vec::new();
        HostConfig::or_warn(Ok(HostConfig::default()), |w: String| said.push(w));
        assert!(said.is_empty());
    }

    /// And `vmlab validate` reports it for every lab, not only for one with
    /// a `gpu {}` or an Apple SMC.
    #[test]
    fn validation_refuses_an_unreadable_host_config() {
        let unreadable = HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { trunk_port = 0 }\n",
            "c.wcl",
        );
        let error = crate::cli::validate::host_config(unreadable).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("the host config is unreadable"), "{text}");
        assert!(text.contains("trunk_port"), "{text}");
    }
}
