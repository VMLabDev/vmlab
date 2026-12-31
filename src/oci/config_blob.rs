//! The template-metadata config blob (PRD §6.4).
//!
//! The OCI config blob carries the template's recorded hardware / profile /
//! provenance as JSON (media type
//! [`media_types::CONFIG_TEMPLATE_JSON`]). `TemplateMeta` itself is rendered
//! as WCL on disk and is not `serde`-derivable, so this module owns a
//! flat JSON mirror that round-trips to and from it. The JSON encoding is
//! deliberately independent of the on-disk WCL form so generic registry
//! tooling can introspect the config.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::template::TemplateMeta;
use crate::template::meta::VariantMeta;

/// The largest VARS file a config blob carries, unpacked: the 64 MiB of an
/// AAVMF variable store (OVMF's is 528 KiB). [`TemplateConfig::vars`] reads
/// no further, whatever the frame says.
pub const MAX_VARS_BYTES: u64 = 64 * 1024 * 1024;

/// JSON form of [`TemplateMeta`] for the config blob. Field names are
/// stable wire keys; absent optionals are omitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateConfig {
    pub name: String,
    pub arch: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cpus: Option<u32>,
    /// RAM in bytes.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub memory: Option<u64>,
    /// Primary disk virtual size in bytes.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub disk: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub firmware: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tpm: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub secure_boot: Option<bool>,
    /// The key store secure boot starts from (§5.2), by its metadata
    /// spelling. Free text, like `accel`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub secure_boot_keys: Option<String>,
    /// The template's pre-enrolled UEFI VARS file, zstd-compressed and then
    /// base64-encoded — set on the base's config blob when
    /// `secure_boot_keys = "vars"`. It rides in the config rather than as a
    /// layer because every layer is a disk chunk to a client that predates
    /// it; a VARS store is mostly erased flash and compresses to a few KiB.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub secure_boot_vars: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub display: Option<String>,
    /// QEMU `-cpu` model (§5.2).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cpu_model: Option<String>,
    /// Hyper-V enlightenments (§5.2).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hyperv: Option<bool>,
    /// The Apple SMC device (§5.2).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub apple_smc: Option<bool>,
    /// Keyboard and pointer devices (§5.2), by their schema spelling. Free
    /// text, like `accel`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub input: Option<String>,
    /// The guest's TSC (§5.2), by its schema spelling. Free text, like
    /// `accel`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tsc: Option<String>,
    /// QEMU accelerator (§5.2), by its schema spelling. Free text so a
    /// spelling a newer build wrote reads as unset rather than failing.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub accel: Option<String>,
    /// The single-board computer (phase raspi RV1), by its schema spelling.
    /// Free text, like `accel`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub board: Option<String>,
    /// RFC 3339 creation timestamp.
    pub created: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub registry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub sha256: Option<String>,
    /// Embedded first-boot wscript script source (PRD §6.1).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub first_boot_script: Option<String>,
    /// vmlab-agent stamp baked into the image by the template build.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub agent_version: Option<String>,
    /// Host wscript surface used by embedded scripts.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub wscript_surface: Option<crate::scripting::WscriptSurfaceVersion>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub logins: Vec<crate::config::model::Login>,
    /// A base built from a definition with variants (§6.6): with no default
    /// variant installed, a lab never clones it. A client that predates the
    /// marker ignores it and pulls a base-only template.
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub variants_expected: bool,
    /// Set on a variant's config blob only (§6.6): which variant the
    /// effective metadata above belongs to. A client that predates variants
    /// ignores it.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub variant: Option<VariantConfig>,
}

/// What a variant's config blob adds to its effective metadata: the
/// variant's identity and the base it was built on. Its `created` and
/// `sha256` are the config's own, the variant's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantConfig {
    pub name: String,
    /// `sha256` of the base the overlay was built on.
    pub base_sha256: String,
    #[serde(default)]
    pub default: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
}

impl TemplateConfig {
    pub fn from_meta(meta: &TemplateMeta) -> Self {
        Self {
            name: meta.name.clone(),
            arch: meta.arch.clone(),
            version: meta.version.clone(),
            profile: meta.profile.clone(),
            cpus: meta.cpus,
            memory: meta.memory,
            disk: meta.disk,
            firmware: meta.firmware.clone(),
            tpm: meta.tpm,
            secure_boot: meta.secure_boot,
            secure_boot_keys: meta.secure_boot_keys.map(|k| k.as_str().to_string()),
            secure_boot_vars: None,
            display: meta.display.clone(),
            cpu_model: meta.cpu_model.clone(),
            hyperv: meta.hyperv,
            apple_smc: meta.apple_smc,
            input: meta.input.map(|i| i.as_str().to_string()),
            tsc: meta.tsc.map(|t| t.as_str().to_string()),
            accel: meta.accel.map(|a| a.as_str().to_string()),
            board: meta.board.map(|b| b.as_str().to_string()),
            created: meta.created.to_rfc3339(),
            origin: meta
                .origin
                .as_deref()
                .map(crate::template::meta::public_origin),
            registry: meta.registry.clone(),
            sha256: meta.sha256.clone(),
            first_boot_script: meta.first_boot_script.clone(),
            agent_version: meta.agent_version.clone(),
            wscript_surface: meta.wscript_surface,
            logins: meta.logins.clone(),
            variants_expected: meta.variants_expected,
            variant: None,
        }
    }

    /// A variant's config blob (§6.6): `base`'s metadata as the variant
    /// sees it ([`TemplateMeta::effective`]), plus the variant's name,
    /// default flag, description and the base digest it was built on.
    pub fn from_variant(base: &TemplateMeta, variant: &VariantMeta) -> Self {
        let mut config = Self::from_meta(&base.effective(Some(variant)));
        config.variant = Some(VariantConfig {
            name: variant.name.clone(),
            base_sha256: variant.base_sha256.clone(),
            default: variant.default,
            description: variant.description.clone(),
        });
        config
    }

    /// The `variant` block a variant's config blob stands for, against the
    /// `base` it is pulled onto. The blob carries effective metadata, so a
    /// field is an override exactly where it differs from the base's — which
    /// resolves to the same effective metadata as the block it was pushed
    /// from.
    pub fn into_variant(self, base: &TemplateMeta) -> Result<VariantMeta> {
        let Some(v) = self.variant.clone() else {
            anyhow::bail!("the config blob is a base's, not a variant's");
        };
        let sha256 = self
            .sha256
            .clone()
            .ok_or_else(|| anyhow::anyhow!("variant `{}`'s config blob has no sha256", v.name))?;
        let m = self.into_meta(None)?;
        macro_rules! variant {
            ($($field:ident),+ $(,)?) => {{
                // An omitted override normally inherits. If any published field
                // is absent but present in the destination base, store all the
                // published fields so the omission stays an absence.
                let replace_fields = $( (m.$field.is_none() && base.$field.is_some()) )||+;
                VariantMeta {
                    name: v.name,
                    default: v.default,
                    created: m.created,
                    sha256,
                    base_sha256: v.base_sha256,
                    description: v.description,
                    replace_fields,
                    $($field: if replace_fields || m.$field != base.$field {
                        m.$field
                    } else {
                        None
                    }),+
                }
            }};
        }
        Ok(variant!(
            first_boot_script,
            agent_version,
            wscript_surface,
            profile,
            cpus,
            memory,
            firmware,
            tpm,
            secure_boot,
            secure_boot_keys,
            display,
            cpu_model,
            hyperv,
            apple_smc,
            input,
            tsc,
            accel,
        ))
    }

    /// Convert back into a [`TemplateMeta`]. `origin_override`, when set,
    /// replaces the recorded origin (pull records the originating registry
    /// reference, PRD §6.4).
    pub fn into_meta(self, origin_override: Option<String>) -> Result<TemplateMeta> {
        let created = chrono::DateTime::parse_from_rfc3339(&self.created)
            .map_err(|e| anyhow::anyhow!("malformed `created` timestamp `{}`: {e}", self.created))?
            .with_timezone(&chrono::Utc);
        let meta = TemplateMeta {
            name: self.name,
            arch: self.arch,
            version: self.version,
            profile: self.profile,
            cpus: self.cpus,
            memory: self.memory,
            disk: self.disk,
            firmware: self.firmware,
            tpm: self.tpm,
            secure_boot: self.secure_boot,
            secure_boot_keys: self
                .secure_boot_keys
                .as_deref()
                .and_then(crate::config::model::SecureBootKeys::parse),
            display: self.display,
            cpu_model: self.cpu_model,
            hyperv: self.hyperv,
            apple_smc: self.apple_smc,
            input: self
                .input
                .as_deref()
                .and_then(crate::config::model::InputDevices::parse),
            tsc: self
                .tsc
                .as_deref()
                .and_then(crate::config::model::TscMode::parse),
            accel: self
                .accel
                .as_deref()
                .and_then(crate::config::model::AccelMode::parse),
            board: self
                .board
                .as_deref()
                .and_then(crate::config::model::Board::parse),
            created,
            origin: origin_override.or(self.origin),
            registry: self.registry,
            pulled_from: None,
            sha256: self.sha256,
            first_boot_script: self.first_boot_script,
            agent_version: self.agent_version,
            wscript_surface: self.wscript_surface,
            logins: self.logins,
            variants_expected: self.variants_expected,
            apple_derived: false,
            // Variants travel as their own manifests (§6.6), not in the
            // base's config blob.
            variants: Vec::new(),
        };
        meta.ensure_logins()?;
        meta.ensure_resource_limits()?;
        meta.ensure_known_display()?;
        Ok(meta)
    }

    /// Carry `vars` — the template's pre-enrolled VARS file — in this blob.
    pub fn with_vars(mut self, vars: &[u8]) -> Result<Self> {
        use base64::Engine as _;
        anyhow::ensure!(
            vars.len() as u64 <= MAX_VARS_BYTES,
            "a VARS file of {} bytes is over the {MAX_VARS_BYTES} a config blob carries",
            vars.len()
        );
        let packed = zstd::encode_all(vars, 19)?;
        self.secure_boot_vars = Some(base64::engine::general_purpose::STANDARD.encode(packed));
        Ok(self)
    }

    /// The VARS file this blob carries, unpacked; `None` when it carries none.
    pub fn vars(&self) -> Result<Option<Vec<u8>>> {
        use base64::Engine as _;
        let Some(text) = &self.secure_boot_vars else {
            return Ok(None);
        };
        let packed = base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|e| anyhow::anyhow!("malformed secure_boot_vars in the config blob: {e}"))?;
        // The frame says how far it expands, and a registry wrote the frame:
        // read one byte past the limit and no further.
        use std::io::Read as _;
        let mut vars = Vec::new();
        zstd::Decoder::new(packed.as_slice())
            .and_then(|frame| frame.take(MAX_VARS_BYTES + 1).read_to_end(&mut vars))
            .map_err(|e| anyhow::anyhow!("malformed secure_boot_vars in the config blob: {e}"))?;
        anyhow::ensure!(
            vars.len() as u64 <= MAX_VARS_BYTES,
            "secure_boot_vars in the config blob unpacks to more than {MAX_VARS_BYTES} bytes"
        );
        Ok(Some(vars))
    }

    /// Serialise to canonical JSON bytes.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(Into::into)
    }

    /// Parse from JSON bytes.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes)
            .map_err(|e| anyhow::anyhow!("malformed template config blob: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulled_resource_defaults_must_fit_the_hypervisor() {
        let mut blob = TemplateConfig::from_meta(&meta());
        blob.cpus = Some(255);
        blob.memory = Some(1 << 40);
        blob.clone().into_meta(None).unwrap();
        for n in [0, 256] {
            let mut bad = blob.clone();
            bad.cpus = Some(n);
            let err = bad.into_meta(None).unwrap_err();
            assert!(err.to_string().contains("cpus"), "{err}");
        }
        for n in [0, (1 << 40) + 1] {
            let mut bad = blob.clone();
            bad.memory = Some(n);
            let err = bad.into_meta(None).unwrap_err();
            assert!(err.to_string().contains("memory"), "{err}");
        }
    }

    /// A pull copies `display` out of a registry's config blob, and the
    /// string ends up as a QEMU `-device` value: a blob naming anything but
    /// a display device is refused (docs/reviews/config.md F1).
    #[test]
    fn a_blob_display_outside_the_known_devices_is_refused() {
        let mut m = meta();
        m.display = Some("loader,file=/etc/hostname,addr=0x1000000,force-raw=on".into());
        let json = TemplateConfig::from_meta(&m).to_json().unwrap();
        let err = TemplateConfig::from_json(&json)
            .unwrap()
            .into_meta(None)
            .expect_err("the blob names its own QEMU device");
        assert!(format!("{err:#}").contains("display"), "{err:#}");
        m.display = Some("virtio-vga".into());
        let json = TemplateConfig::from_meta(&m).to_json().unwrap();
        let back = TemplateConfig::from_json(&json).unwrap().into_meta(None);
        assert_eq!(back.unwrap().display.as_deref(), Some("virtio-vga"));
    }

    fn meta() -> TemplateMeta {
        TemplateMeta {
            name: "win11".into(),
            arch: "x86_64".into(),
            version: "26100.1".into(),
            profile: Some("windows11".into()),
            cpus: Some(4),
            memory: Some(8 << 30),
            disk: Some(64 << 30),
            firmware: Some("uefi".into()),
            tpm: Some(true),
            secure_boot: Some(true),
            secure_boot_keys: Some(crate::config::model::SecureBootKeys::Vars),
            display: Some("qxl".into()),
            cpu_model: Some("pentium3".into()),
            hyperv: Some(true),
            apple_smc: Some(true),
            input: Some(crate::config::model::InputDevices::Usb),
            tsc: Some(crate::config::model::TscMode::Host),
            accel: Some(crate::config::model::AccelMode::Tcg),
            board: None,
            created: "2026-06-12T10:20:30.123456Z".parse().unwrap(),
            origin: Some("https://example.com/win11.iso".into()),
            registry: Some("ghcr.io/vmlabdev/vmlab-templates/win11".into()),
            pulled_from: None,
            sha256: Some("ab".repeat(32)),
            first_boot_script: Some("use vmlab\nfn main(lab) { let vm = lab.this_vm() }\n".into()),
            agent_version: Some("agent=abc123".into()),
            wscript_surface: Some(crate::scripting::WSCRIPT_SURFACE_VERSION),
            variants_expected: false,
            apple_derived: false,
            logins: Vec::new(),
            variants: Vec::new(),
        }
    }

    #[test]
    fn meta_json_round_trip() {
        let m = meta();
        let cfg = TemplateConfig::from_meta(&m);
        let json = cfg.to_json().unwrap();
        let back = TemplateConfig::from_json(&json).unwrap();
        assert_eq!(cfg, back);
        let m2 = back.into_meta(None).unwrap();
        assert_eq!(m, m2);
    }

    #[test]
    fn first_boot_imports_survive_publish_pull_and_store() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("first.ws");
        std::fs::write(
            &entry,
            "use \"./setup.wscript\" as setup\nfn main(lab: Lab) { setup::run() }",
        )
        .unwrap();
        std::fs::write(dir.path().join("setup.wscript"), "fn run() {}").unwrap();
        let mut m = meta();
        m.first_boot_script = Some(crate::scripting::files::embed(&entry).unwrap());
        drop(dir);
        let json = TemplateConfig::from_meta(&m).to_json().unwrap();
        let pulled = TemplateConfig::from_json(&json)
            .unwrap()
            .into_meta(None)
            .unwrap();
        let stored = TemplateMeta::from_wcl(&pulled.to_wcl(), "template.wcl").unwrap();
        assert_eq!(
            stored.first_boot().unwrap().source,
            m.first_boot_script.unwrap()
        );
    }

    #[test]
    fn imported_logins_obey_declaration_rules_in_both_formats() {
        let mut m = meta();
        m.first_boot_script = None;
        let first = crate::config::model::Login {
            label: "dev".into(),
            user: "dev".into(),
            password: None,
            elevated: None,
            default: Some(true),
            autologon: false,
            origin: Default::default(),
            span: (0, 0),
        };
        for (label, user, default, expected) in [
            ("dev", "other", false, "duplicate login"),
            ("other", "other", true, "both set `default = true`"),
            ("other", "-l", false, "needs a nonblank `user`"),
        ] {
            let second = crate::config::model::Login {
                label: label.into(),
                user: user.into(),
                default: Some(default),
                ..first.clone()
            };
            m.logins = vec![first.clone(), second];
            let json = TemplateConfig::from_meta(&m).to_json().unwrap();
            let config = TemplateConfig::from_json(&json).unwrap();
            for result in [
                TemplateMeta::from_wcl(&m.to_wcl(), "<test>"),
                config.into_meta(None),
            ] {
                let error = result.unwrap_err();
                assert!(error.to_string().contains(expected), "{error:#}");
            }
        }
    }

    #[test]
    fn template_logins_survive_registry_config_round_trips() {
        let mut m = meta();
        m.first_boot_script = None;
        m.logins = vec![crate::config::model::Login {
            label: "stock".into(),
            user: "vmlab".into(),
            password: Some("template-secret".into()),
            elevated: Some(false),
            default: Some(true),
            autologon: false,
            origin: Default::default(),
            span: (0, 0),
        }];
        let config = TemplateConfig::from_meta(&m);
        let json = config.to_json().unwrap();
        let back = TemplateConfig::from_json(&json)
            .unwrap()
            .into_meta(None)
            .unwrap();
        assert_eq!(back, m);
        assert!(!String::from_utf8_lossy(&json).contains("span"));
        let mut old = config.clone();
        old.wscript_surface = Some(5.into());
        assert!(old.into_meta(None).is_err());
        let mut legacy = serde_json::to_value(TemplateConfig::from_meta(&meta())).unwrap();
        legacy.as_object_mut().unwrap().remove("logins");
        let legacy: TemplateConfig = serde_json::from_value(legacy).unwrap();
        assert!(legacy.into_meta(None).unwrap().logins.is_empty());
    }

    /// A template's pre-enrolled VARS file rides the base's config blob,
    /// compressed, and comes back byte for byte; the key store travels as
    /// its metadata spelling. A blob without one carries none.
    #[test]
    fn vars_ride_the_config_blob() {
        let m = meta();
        let mut vars = vec![0xffu8; 540_672];
        vars[..16].copy_from_slice(b"enrolled-PK-KEK!");
        let cfg = TemplateConfig::from_meta(&m).with_vars(&vars).unwrap();
        assert_eq!(cfg.secure_boot_keys.as_deref(), Some("vars"));
        let json = cfg.to_json().unwrap();
        assert!(json.len() < 64 * 1024, "{} bytes", json.len());
        let back = TemplateConfig::from_json(&json).unwrap();
        assert_eq!(back.vars().unwrap().as_deref(), Some(vars.as_slice()));
        assert_eq!(
            back.into_meta(None).unwrap().secure_boot_keys,
            Some(crate::config::model::SecureBootKeys::Vars)
        );
        assert_eq!(TemplateConfig::from_meta(&m).vars().unwrap(), None);
    }

    /// A config blob is the registry's word. A zstd frame of zeros expands
    /// by more than four orders of magnitude, so a few KiB of
    /// `secure_boot_vars` must not be allowed to ask for memory without end
    /// (review F4): the payload is refused past the largest VARS file there
    /// is, and one of exactly that size still comes back.
    #[test]
    fn an_oversized_vars_payload_is_refused() {
        use base64::Engine as _;
        let pack = |len: usize| {
            let packed = zstd::encode_all(vec![0u8; len].as_slice(), 3).unwrap();
            base64::engine::general_purpose::STANDARD.encode(packed)
        };
        let mut cfg = TemplateConfig::from_meta(&meta());
        let bomb = pack(256 * 1024 * 1024);
        assert!(bomb.len() < 64 * 1024, "{} bytes of text", bomb.len());
        cfg.secure_boot_vars = Some(bomb);
        // Not `expect_err`: a failure would print every byte it was handed.
        let err = match cfg.vars() {
            Err(e) => e,
            Ok(vars) => panic!("unpacked {} bytes", vars.map_or(0, |v| v.len())),
        };
        assert!(err.to_string().contains("secure_boot_vars"), "{err}");

        cfg.secure_boot_vars = Some(pack(64 * 1024 * 1024));
        assert_eq!(cfg.vars().unwrap().unwrap().len(), 64 * 1024 * 1024);
    }

    #[test]
    fn origin_override_records_reference() {
        let m = meta();
        let cfg = TemplateConfig::from_meta(&m);
        let m2 = cfg
            .into_meta(Some("ghcr.io/owner/win11:26100.1".into()))
            .unwrap();
        assert_eq!(m2.origin.as_deref(), Some("ghcr.io/owner/win11:26100.1"));
    }

    /// template-build N2: an entry sealed before origins were cleaned still
    /// publishes none of its URL's credentials.
    #[test]
    fn a_pushed_config_carries_no_url_credentials() {
        let mut m = meta();
        m.origin = Some("https://u:p@example.com/win11.iso?token=t0ken#f".into());
        let json = String::from_utf8(TemplateConfig::from_meta(&m).to_json().unwrap()).unwrap();
        assert!(!json.contains("t0ken") && !json.contains("u:p@"), "{json}");
        let cfg = TemplateConfig::from_meta(&m);
        assert_eq!(cfg.origin.as_deref(), Some("https://example.com/win11.iso"));
    }

    #[test]
    fn legacy_config_without_a_surface_version_is_accepted() {
        let mut value = serde_json::to_value(TemplateConfig::from_meta(&meta())).unwrap();
        value.as_object_mut().unwrap().remove("wscript_surface");
        let config: TemplateConfig = serde_json::from_value(value).unwrap();
        assert_eq!(config.wscript_surface, None);
        assert_eq!(config.into_meta(None).unwrap().wscript_surface, None);
    }

    /// The base's blob carries `variants_expected` as a JSON key only when
    /// set, and back; a variant's blob — sealed, effective metadata — never
    /// does. A blob without the key reads as an ordinary base.
    #[test]
    fn variants_expected_rides_the_base_blob() {
        let mut m = meta();
        let plain = TemplateConfig::from_meta(&m).to_json().unwrap();
        assert!(!String::from_utf8_lossy(&plain).contains("variants_expected"));
        m.variants_expected = true;
        let json = TemplateConfig::from_meta(&m).to_json().unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value["variants_expected"], serde_json::Value::Bool(true));
        let back = TemplateConfig::from_json(&json)
            .unwrap()
            .into_meta(None)
            .unwrap();
        assert_eq!(back, m);
        let v = VariantMeta {
            name: "standard".into(),
            default: true,
            created: "2026-07-01T00:00:00Z".parse().unwrap(),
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
        assert!(!TemplateConfig::from_variant(&m, &v).variants_expected);
    }

    /// A variant's config blob carries its effective metadata; turned back
    /// into a block against the same base, it resolves to the same effective
    /// metadata, and keeps the variant's identity.
    #[test]
    fn variant_config_round_trip() {
        let base = meta();
        let v = VariantMeta {
            name: "win3d".into(),
            default: false,
            created: "2026-07-01T00:00:00Z".parse().unwrap(),
            sha256: "cd".repeat(32),
            base_sha256: "ab".repeat(32),
            description: Some("3D".into()),
            replace_fields: false,
            first_boot_script: Some("variant script".into()),
            agent_version: None,
            wscript_surface: None,
            profile: None,
            cpus: Some(4), // the base's own value: no override
            memory: Some(16 << 30),
            firmware: None,
            tpm: None,
            secure_boot: Some(false),
            secure_boot_keys: Some(crate::config::model::SecureBootKeys::Microsoft),
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
        };
        let config = TemplateConfig::from_variant(&base, &v);
        assert_eq!(config.sha256.as_deref(), Some(v.sha256.as_str()));
        assert_eq!(config.memory, Some(16 << 30));
        assert_eq!(config.secure_boot, Some(false));
        let json = config.to_json().unwrap();
        let back = TemplateConfig::from_json(&json)
            .unwrap()
            .into_variant(&base)
            .unwrap();
        assert_eq!(base.effective(Some(&back)), base.effective(Some(&v)));
        assert_eq!(back.name, "win3d");
        assert_eq!(back.base_sha256, v.base_sha256);
        assert_eq!(back.description.as_deref(), Some("3D"));
        assert_eq!(back.cpus, None, "equal to the base's, so inherited");
        assert_eq!(back.memory, Some(16 << 30));

        // A base's blob is no variant's.
        assert!(
            TemplateConfig::from_meta(&base)
                .into_variant(&base)
                .is_err()
        );
        // Read as a client that predates variants reads it, it is a template.
        let mut value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        value.as_object_mut().unwrap().remove("variant");
        assert!(serde_json::from_value::<TemplateConfig>(value).is_ok());
    }
}
