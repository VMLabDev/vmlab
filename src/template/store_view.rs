//! What a `store.*` command answers with (ADR-0010), in the shape ADR-0004
//! settled on for lab status.
//!
//! The supervisor builds these values and the CLI renders them. Neither side
//! reads a key out of an untyped map, which is the whole point: rename a field
//! here and every consumer stops compiling, where a hand-built
//! `json!` object and a `v["freed"].as_u64().unwrap_or(0)` on the far side
//! would have rendered a confident zero instead.
//!
//! [`TemplateSummary`] is a published contract as well as an internal one:
//! it is exactly what `vmlab template list --json` prints, so every field is
//! always present and `null` stands for "the template does not record this".

use serde::{Deserialize, Serialize};

use super::meta::TemplateMeta;

/// One exact version in the store, as `<arch>/<name>@<version>` — or one
/// variant of it, `…#<variant>`, where a command acted on just that (§6.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredVersion {
    pub arch: String,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

impl StoredVersion {
    pub fn of(meta: &TemplateMeta) -> Self {
        Self {
            arch: meta.arch.clone(),
            name: meta.name.clone(),
            version: meta.version.clone(),
            variant: None,
        }
    }
}

impl std::fmt::Display for StoredVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}@{}", self.arch, self.name, self.version)?;
        match &self.variant {
            Some(v) => write!(f, "#{v}"),
            None => Ok(()),
        }
    }
}

/// A version a pull or an import installed, with the variants it now holds
/// (§6.6) — those already there included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledVersion {
    #[serde(flatten)]
    pub version: StoredVersion,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
}

impl InstalledVersion {
    pub fn of(meta: &TemplateMeta) -> Self {
        Self {
            version: StoredVersion::of(meta),
            variants: meta.variants.iter().map(|v| v.name.clone()).collect(),
            default_variant: meta.default_variant().map(|d| d.name.clone()),
        }
    }
}

impl std::fmt::Display for InstalledVersion {
    /// `x86_64/win@1`, then ` with variants standard (default), win3d` when
    /// it has any.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.version)?;
        if self.variants.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = self
            .variants
            .iter()
            .map(|v| {
                if self.default_variant.as_deref() == Some(v.as_str()) {
                    format!("{v} (default)")
                } else {
                    v.clone()
                }
            })
            .collect();
        write!(f, " with variants {}", names.join(", "))
    }
}

/// A template's recorded metadata, in the fixed shape `--json` prints.
///
/// Field for field what `template.wcl` holds, minus the two a listing has no
/// use for (the first-boot script's whole source, and the baked agent's
/// version).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateSummary {
    pub arch: String,
    pub name: String,
    pub version: String,
    /// `<arch>/<name>@<version>`, so a script can pass one field straight
    /// back to another verb.
    #[serde(rename = "ref")]
    pub reference: String,
    pub profile: Option<String>,
    pub cpus: Option<u32>,
    pub memory: Option<u64>,
    pub disk: Option<u64>,
    pub firmware: Option<String>,
    pub tpm: Option<bool>,
    pub secure_boot: Option<bool>,
    /// The key store secure boot starts from (§5.2): `microsoft`, `setup`, or
    /// `vars` for a template carrying its own pre-enrolled VARS file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secure_boot_keys: Option<String>,
    pub display: Option<String>,
    pub cpu_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hyperv: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_smc: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tsc: Option<String>,
    pub accel: Option<String>,
    /// RFC 3339.
    pub created: String,
    pub origin: Option<String>,
    pub registry: Option<String>,
    pub sha256: Option<String>,
    /// Built from a definition with variants (§6.6): with no default variant
    /// among `variants`, a lab refuses every reference to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub variants_expected: bool,
}

impl From<&TemplateMeta> for TemplateSummary {
    fn from(t: &TemplateMeta) -> Self {
        Self {
            arch: t.arch.clone(),
            name: t.name.clone(),
            version: t.version.clone(),
            reference: StoredVersion::of(t).to_string(),
            profile: t.profile.clone(),
            cpus: t.cpus,
            memory: t.memory,
            disk: t.disk,
            firmware: t.firmware.clone(),
            tpm: t.tpm,
            secure_boot: t.secure_boot,
            secure_boot_keys: t.secure_boot_keys.map(|k| k.as_str().to_string()),
            display: t.display.clone(),
            cpu_model: t.cpu_model.clone(),
            hyperv: t.hyperv,
            apple_smc: t.apple_smc,
            input: t.input.map(|i| i.as_str().to_string()),
            tsc: t.tsc.map(|t| t.as_str().to_string()),
            accel: t.accel.map(|a| a.as_str().to_string()),
            created: t.created.to_rfc3339(),
            origin: t.origin.clone(),
            registry: t.registry.clone(),
            sha256: t.sha256.clone(),
            variants_expected: t.variants_expected,
        }
    }
}

/// Whether the registry a template names already carries this exact version
/// and architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteStatus {
    /// Published: nothing to upload.
    #[serde(rename = "yes")]
    Published,
    /// The registry is reachable and does not have it.
    #[serde(rename = "no")]
    Missing,
    /// The template names no registry, so there is nothing to compare against.
    #[serde(rename = "local")]
    Local,
    /// The registry reference is malformed and could not be asked.
    #[serde(rename = "?")]
    Unknown,
}

impl RemoteStatus {
    /// The one-word spelling the `REMOTE` column shows, which is also the
    /// wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            RemoteStatus::Published => "yes",
            RemoteStatus::Missing => "no",
            RemoteStatus::Local => "local",
            RemoteStatus::Unknown => "?",
        }
    }
}

/// What `store.trust` answers: the scripts of one version that run on the
/// host as the account that uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateScripts {
    /// `<arch>/<name>@<version>`.
    pub template: String,
    /// The version is in a store that members share. Only there does a
    /// script need an agreement.
    pub shared: bool,
    pub scripts: Vec<TemplateScript>,
}

/// One script of a [`TemplateScripts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateScript {
    /// The variant that has it, absent for the base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub sha256: String,
    /// As the template has it, control characters included.
    pub text: String,
    pub agreed: bool,
}

/// One row of `store.list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreEntry {
    pub meta: TemplateSummary,
    /// Size of the base `disk.qcow2` in bytes; 0 when it cannot be read.
    pub size: u64,
    /// Absent unless the caller asked for the registry check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteStatus>,
    /// The version is in the private store of the account, beside the store
    /// that the group shares. False where there is no shared store.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    /// The version's installed variants (§6.6), in metadata order; empty for
    /// a base-only template.
    #[serde(default)]
    pub variants: Vec<VariantSummary>,
}

/// One installed variant of a listed version (§6.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantSummary {
    pub name: String,
    /// The variant a reference with no `#` selects.
    pub default: bool,
    /// Built on a base other than the version's current one; refused until
    /// rebuilt.
    pub stale: bool,
    pub description: Option<String>,
    /// RFC 3339.
    pub created: String,
    pub sha256: String,
    /// Size of the overlay alone, in bytes.
    pub size: u64,
}

/// What `store.prune` would do, or did.
///
/// The plan is the answer whether or not it was carried out (ADR-0003): a dry
/// run is the same computation stopped one step earlier, not a second code
/// path.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrunePlan {
    /// Superseded builds, oldest first.
    pub remove: Vec<StoredVersion>,
    /// Superseded builds held back because a clone still leans on them.
    pub skipped: Vec<StoredVersion>,
    /// Superseded builds that another account of the shared store needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needed: Vec<NeededVersion>,
    /// Bytes the `remove` list accounts for.
    pub freed: u64,
    /// Whether the removals actually happened.
    pub applied: bool,
}

/// A version that another account needs, and the text that names the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeededVersion {
    pub version: StoredVersion,
    pub why: String,
}

/// A disk of this account and the template that it needs: one row of
/// `store.uses`, and of `vmlab template uses --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateUse {
    /// `<arch>/<name>@<version>`.
    pub template: String,
    /// The folder of the lab.
    pub lab: std::path::PathBuf,
    pub disk: std::path::PathBuf,
    /// Whether the disk is there. When it is not, the folder of the lab is
    /// missing or cannot be read.
    pub there: bool,
    /// The account moved the version into the shared store, and labs from
    /// before can need it. `lab` and `disk` are empty then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
}

/// What `store.scan_uses` found.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScannedUses {
    /// Each lab, with how many disk chains were read to the end.
    pub labs: Vec<(std::path::PathBuf, usize)>,
    /// Folders that could not be read.
    pub unread: Vec<std::path::PathBuf>,
    /// Disks whose backing chains could not be read to the end.
    pub unread_disks: Vec<std::path::PathBuf>,
    /// The versions that are held for labs which nobody knows of.
    pub moved: Vec<StoredVersion>,
}

impl ScannedUses {
    /// An unknown backing file could be any of the moved versions.
    pub(crate) fn can_forget_moved(&self) -> bool {
        self.unread_disks.is_empty() && !self.moved.is_empty()
    }
}

/// What `store.forget_uses` did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ForgottenUses {
    pub dropped: Vec<TemplateUse>,
    /// Disks that are still there, so they still need their template.
    pub kept: Vec<TemplateUse>,
}

/// What `store.push` answers as soon as the upload is claimed and running —
/// everything the caller needs to report the result it is about to wait for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushStarted {
    pub pushing: StoredVersion,
    /// The version-tagged registry reference being written.
    pub target: String,
    /// Source repository the package will be linked to, when the caller
    /// supplied or detected one.
    pub source: Option<String>,
    /// The alias considered for promotion: `latest` or `latest-prerelease`.
    pub moving_tag: String,
}

/// One running template operation, as `template.status` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningOp {
    /// The lab the operation was filed under — the directory it was started
    /// from, empty outside a lab.
    pub lab: String,
    pub arch: String,
    pub template: String,
    /// `build` or `push`.
    pub kind: String,
    /// RFC 3339.
    pub started: String,
    /// The variant a build is on, once it is past the base (§6.6).
    pub variant: Option<String>,
    /// The build VM's `<lab>/<vm>` reference while `vmlab vm screenshot`,
    /// `vmlab console` and `vmlab vm sendkeys` can reach it (§6.1).
    pub machine: Option<String>,
    /// The speed limit a push runs under, in bytes per second; `None` for a
    /// build and for a push with no limit.
    #[serde(default)]
    pub upload_limit: Option<u64>,
}
