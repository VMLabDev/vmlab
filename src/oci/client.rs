//! The OCI distribution client (PRD §6.4).
//!
//! Push/pull orchestration is written against a [`Transport`] trait that
//! captures the handful of distribution-API operations vmlab needs (blob
//! existence/get/put, manifest get/put). The real implementation,
//! [`HttpTransport`], drives a `reqwest` client and handles the Bearer
//! token flow and per-chunk retry/backoff; tests drive a fake transport, so
//! the chunk/manifest/index logic is exercised without a network.
//!
//! ## Multi-arch
//!
//! A single-arch push creates a plain image manifest and points the tag at
//! it. A multi-arch tag is assembled incrementally: each arch's `push` to
//! the *same tag* fetches the existing tag, and if it is already an index
//! (or a manifest we promote into one), merges this arch's manifest
//! descriptor in and re-PUTs the index. So the multi-arch index is the
//! union of the arches pushed to a tag, with `pull --arch` selecting one.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::auth::{self, BearerChallenge, Credential};
use super::chunking;
use super::config_blob::TemplateConfig;
use super::manifest::{
    Descriptor, ImageIndex, Manifest, ManifestOrIndex, VariantEntry, annotations, build_manifest,
    build_variant_manifest, parse_manifest_or_index,
};
use super::media_types;
use super::reference::Reference;
use crate::template::TemplateMeta;
use crate::template::store::{DISK_FILE, TemplateStore};

/// A blob or manifest body plus the media type the server reported.
#[derive(Debug, Clone)]
pub struct Fetched {
    /// `Content-Type` as reported by the registry. Unread — manifest/index
    /// discrimination sniffs the JSON instead — but mirrors the wire.
    #[allow(dead_code)]
    pub media_type: String,
    pub body: Vec<u8>,
    /// Strong validator for a subsequent conditional tag write.
    pub etag: Option<String>,
}

/// Progress of a pull's chunk-download phase, reported to the callback passed
/// to [`Registry::pull_with_progress`]. Byte counts are compressed (i.e. what
/// is actually transferred); `chunk` counts completed chunks (0 at the start,
/// `chunks` when done).
#[derive(Debug, Clone, Copy)]
pub struct PullProgress {
    pub chunk: usize,
    pub chunks: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// How many of a part's chunks a push uploaded, and how many the registry
/// already held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UploadCount {
    pub uploaded: usize,
    pub reused: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct MovingTag {
    pub name: &'static str,
    pub allow_arch_removal: bool,
}

/// What a push uploaded: the base's chunks, then each variant's (§6.6). A
/// variant's base chunks are never counted — the base's own push already
/// put them there.
#[derive(Debug, Clone, Default)]
pub struct PushReport {
    pub base: UploadCount,
    pub variants: Vec<(String, UploadCount)>,
    pub alias_note: Option<String>,
}

impl PushReport {
    /// One line per part, for the push's log.
    pub fn lines(&self) -> Vec<String> {
        let line = |what: &str, c: &UploadCount| {
            format!(
                "{what}: uploaded {} chunk(s), {} already in the registry",
                c.uploaded, c.reused
            )
        };
        std::iter::once(line("base", &self.base))
            .chain(
                self.variants
                    .iter()
                    .map(|(name, c)| line(&format!("variant {name}"), c)),
            )
            .chain(self.alias_note.iter().cloned())
            .collect()
    }
}

/// The tag a variant's manifest is published under: `<tag>--<variant>`
/// (§6.6). A version never contains `--`, and a variant name never starts
/// with `-`, so the split is unambiguous; [`is_variant_tag`] recognises one.
pub fn variant_tag(tag: &str, variant: &str) -> String {
    format!("{tag}--{variant}")
}

/// Whether a published tag is a variant's ([`variant_tag`]) rather than a
/// version or a moving alias — what a listing of versions leaves out.
pub fn is_variant_tag(tag: &str) -> bool {
    tag.contains("--")
}

pub enum WriteCondition<'a> {
    Unconditional,
    Absent,
    Matches(&'a Fetched),
}

impl<'a> WriteCondition<'a> {
    fn observed(previous: Option<&'a Fetched>) -> Self {
        previous.map_or(Self::Absent, Self::Matches)
    }
}

/// The distribution-API surface push/pull is written against. Digests are
/// `sha256:<hex>` strings; `repository` is the repo path under the host.
#[async_trait::async_trait]
pub trait Transport: Send + Sync {
    /// HEAD a blob: does `digest` already exist in `repository`?
    async fn blob_exists(&self, repository: &str, digest: &str) -> Result<bool>;
    /// GET a blob's bytes.
    async fn get_blob(&self, repository: &str, digest: &str) -> Result<Vec<u8>>;
    /// GET a blob that is refused past `limit` bytes. The default
    /// implementation checks what [`get_blob`](Self::get_blob) returned;
    /// [`HttpTransport`] overrides it to stop reading at the limit.
    async fn get_blob_bounded(
        &self,
        repository: &str,
        digest: &str,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let bytes = self.get_blob(repository, digest).await?;
        if bytes.len() > limit {
            bail!("registry response exceeds {limit} bytes");
        }
        Ok(bytes)
    }
    /// GET a blob into a file on disk, verifying its digest and reporting
    /// cumulative bytes to `progress`. Returns the byte count. The default
    /// implementation buffers through [`get_blob`](Self::get_blob);
    /// [`HttpTransport`] overrides it to stream, so multi-hundred-MiB
    /// layers never land in memory. A template supplies its compressed
    /// size as a tighter limit than the container layer ceiling.
    async fn get_blob_to_file(
        &self,
        repository: &str,
        digest: &str,
        dest: &Path,
        limit: Option<u64>,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<u64> {
        let bytes = self.get_blob(repository, digest).await?;
        let limit = limit.unwrap_or(MAX_STREAMED_BLOB);
        ensure!(
            bytes.len() as u64 <= limit,
            "registry blob exceeds {limit} bytes"
        );
        let got = digest_of(&bytes);
        if !got.eq_ignore_ascii_case(digest) {
            bail!("blob {digest} digest mismatch: got {got} — download corrupt");
        }
        tokio::fs::write(dest, &bytes)
            .await
            .with_context(|| format!("cannot write {}", dest.display()))?;
        progress(bytes.len() as u64);
        Ok(bytes.len() as u64)
    }
    /// Upload `data` as a blob with the given `digest` (monolithic).
    async fn put_blob(&self, repository: &str, digest: &str, data: Vec<u8>) -> Result<()>;
    /// Upload a blob whose bytes are streamed from a file on disk.
    async fn put_blob_file(&self, repository: &str, digest: &str, path: &Path) -> Result<()>;
    /// GET a manifest/index by reference (tag or digest), returning the
    /// raw bytes and reported media type. `Ok(None)` if it does not exist.
    async fn get_manifest(&self, repository: &str, reference: &str) -> Result<Option<Fetched>>;
    /// PUT a manifest/index by reference with the given media type.
    async fn put_manifest(
        &self,
        repository: &str,
        reference: &str,
        media_type: &str,
        body: Vec<u8>,
    ) -> Result<String> {
        self.try_put_manifest(
            repository,
            reference,
            media_type,
            body,
            WriteCondition::Unconditional,
        )
        .await?
        .context("unexpected conflict on unconditional manifest upload")
    }
    /// Returns None when another writer changed the tag.
    async fn try_put_manifest(
        &self,
        repository: &str,
        reference: &str,
        media_type: &str,
        body: Vec<u8>,
        condition: WriteCondition<'_>,
    ) -> Result<Option<String>>;
    /// List the tags of `repository` (`GET /v2/<repo>/tags/list`). Returns an
    /// empty vec when the repository does not exist yet.
    async fn list_tags(&self, repository: &str) -> Result<Vec<String>>;
    /// List every repository on the registry (`GET /v2/_catalog`). Errors on
    /// registries that don't implement the catalog endpoint (e.g. GHCR).
    async fn list_catalog(&self) -> Result<Vec<String>>;
}

/// Some registries ignore conditional PUTs. Serialize the short publication
/// step within this supervisor, including moving aliases shared by versions.
async fn lock_publication(host: &str, repo: &str) -> tokio::sync::OwnedMutexGuard<()> {
    use std::sync::{Arc, Weak};
    use tokio::sync::Mutex;

    static LOCKS: Mutex<BTreeMap<String, Weak<Mutex<()>>>> = Mutex::const_new(BTreeMap::new());
    let mut locks = LOCKS.lock().await;
    locks.retain(|_, lock| lock.strong_count() > 0);
    let entry = locks.entry(format!("{host}/{repo}")).or_default();
    let lock = entry.upgrade().unwrap_or_else(|| {
        let lock = Arc::new(Mutex::new(()));
        *entry = Arc::downgrade(&lock);
        lock
    });
    drop(locks);
    lock.lock_owned().await
}

/// The vmlab registry client.
pub struct Registry {
    /// A lab pull must recheck trust against the same host settings at
    /// every script check, including variants.
    lab_host: Option<Box<crate::config::host::HostConfig>>,
    reference: Reference,
    transport: Box<dyn Transport>,
    /// Asked before a pull replaces a variant overlay the store holds
    /// ([`Self::guarding`]). Without one, no held overlay is replaced.
    in_use: Option<crate::template::build::InUse>,
    /// The owner of a pull's work directory ([`Self::holding`]).
    work: Option<std::sync::Arc<crate::staging::StagingDir>>,
}

impl Registry {
    fn repository_trusted(&self) -> Result<bool> {
        let host = match &self.lab_host {
            Some(host) => host.current()?,
            None => crate::config::host::HostConfig::load_default()?,
        };
        Ok(crate::template::trust::repository_trusted(
            &host.trusted_template_repositories,
            &self.reference.host,
            &self.reference.repository,
        ))
    }

    /// Build a client for `reference` using the real HTTP transport, with
    /// credentials resolved from Docker config (PRD §6.4 auth reuse).
    pub fn new(reference: &str) -> Result<Self> {
        Self::with_upload_limit(reference, None)
    }

    /// [`Self::new`] with its blob uploads sent no faster than `limit`
    /// (`oci_upload_limit`, `vmlab template push --limit`).
    pub fn with_upload_limit(
        reference: &str,
        limit: Option<super::ratelimit::UploadLimit>,
    ) -> Result<Self> {
        let reference = Reference::parse(reference)?;
        let credential = auth::resolve(&reference.host)?;
        let transport = HttpTransport::new(reference.host.clone(), credential)?.limited(limit);
        Ok(Self::with_transport(reference, Box::new(transport)))
    }

    /// Give a pull the in-use check it asks before it replaces a variant
    /// overlay the store already holds under the same name (§6.6): `in_use`
    /// says why the overlay cannot go — the clones backed by it — or `None`.
    /// A client without one cannot tell, so its pulls replace no held
    /// overlay.
    pub fn guarding(mut self, in_use: crate::template::build::InUse) -> Self {
        self.in_use = Some(in_use);
        self
    }

    /// Give a pull the owner of its work directory, so the directory lives
    /// as long as the pull uses it. The install runs on a blocking thread
    /// that an abort of the pull's task does not stop: it keeps this owner
    /// until it ends, so a cancel cannot remove the staged disks under it
    /// (review templates-registry F13).
    pub(crate) fn holding(mut self, work: std::sync::Arc<crate::staging::StagingDir>) -> Self {
        self.work = Some(work);
        self
    }

    pub(crate) fn for_search(reference: &str, budget: SearchBudget) -> Result<Self> {
        let reference = Reference::parse(reference)?;
        let credential = auth::resolve(&reference.host)?;
        let mut transport = HttpTransport::new(reference.host.clone(), credential)?;
        transport.search_budget = Some(budget);
        Ok(Self::with_transport(reference, Box::new(transport)))
    }

    /// Build a client over an explicit transport.
    pub fn with_transport(reference: Reference, transport: Box<dyn Transport>) -> Self {
        Self {
            reference,
            transport,
            lab_host: None,
            in_use: None,
            work: None,
        }
    }

    pub fn tag(&self) -> &str {
        &self.reference.tag
    }

    /// List the tags published under this reference's repository (the version
    /// tags plus any moving aliases). Empty when the repo does not yet exist.
    pub async fn list_tags(&self) -> Result<Vec<String>> {
        self.transport.list_tags(&self.reference.repository).await
    }

    /// List every repository on this reference's registry (`/v2/_catalog`).
    pub async fn list_catalog(&self) -> Result<Vec<String>> {
        self.transport.list_catalog().await
    }

    /// The architectures available under this reference's tag: the platform
    /// entries of a multi-arch index, or the single arch of a plain manifest.
    pub async fn index_arches(&self, tag: &str) -> Result<Vec<String>> {
        let repo = &self.reference.repository;
        let top = self
            .transport
            .get_manifest(repo, tag)
            .await?
            .ok_or_else(|| anyhow!("{}/{repo}:{tag} not found", self.reference.host))?;
        match parse_manifest_or_index(&top.body)? {
            ManifestOrIndex::Index(index) => Ok(index
                .manifests
                .iter()
                .filter_map(|d| d.platform.as_ref().map(|p| p.architecture.clone()))
                .collect()),
            ManifestOrIndex::Manifest(m) => {
                // Plain single-arch manifest: read its config blob for the arch.
                let config_bytes = self.config_blob(repo, &m.config).await?;
                Ok(vec![TemplateConfig::from_json(&config_bytes)?.arch])
            }
        }
    }

    /// The concrete version a template tag carries and the architectures it
    /// publishes, read from the tag's index (or plain manifest) and the config
    /// blob of its first entry, with no chunk download. Every entry of an index
    /// carries the same version — a push merges each arch into its version
    /// tag's index and points a moving alias at that whole index — so this is
    /// how `latest` is resolved to the version it names (PRD §6.4).
    pub async fn tag_version(&self, tag: &str) -> Result<(String, Vec<String>)> {
        let repo = &self.reference.repository;
        let top = self
            .transport
            .get_manifest(repo, tag)
            .await?
            .ok_or_else(|| anyhow!("{}/{repo}:{tag} not found", self.reference.host))?;
        let (manifest, arches) = match parse_manifest_or_index(&top.body)? {
            ManifestOrIndex::Manifest(m) => (m, Vec::new()),
            ManifestOrIndex::Index(index) => {
                let arches = index
                    .manifests
                    .iter()
                    .filter_map(|d| d.platform.as_ref().map(|p| p.architecture.clone()))
                    .collect::<Vec<_>>();
                let first = index
                    .manifests
                    .first()
                    .ok_or_else(|| anyhow!("{repo}:{tag} is an empty index"))?;
                (self.fetch_manifest(repo, &first.digest).await?, arches)
            }
        };
        if !manifest.is_vmlab_template() {
            bail!("{repo}:{tag} is not a vmlab template");
        }
        let config_bytes = self.config_blob(repo, &manifest.config).await?;
        let config = TemplateConfig::from_json(&config_bytes)?;
        let arches = if arches.is_empty() {
            vec![config.arch]
        } else {
            arches
        };
        Ok((config.version, arches))
    }

    /// The tag a pull of this reference fetches: its own tag resolved against
    /// the repository's published tags as a version pin, with the version
    /// `latest` names as the authority on which version is current
    /// ([`resolve_registry_pin`](crate::template::store::resolve_registry_pin)).
    /// A moving alias is used as it stands, and so is the tag itself when the
    /// tags cannot be listed or nothing matches.
    pub async fn pull_tag(&self) -> String {
        let pin = self.tag();
        if matches!(pin, "latest" | "latest-prerelease") {
            return pin.to_string();
        }
        let Ok(tags) = self.list_tags().await else {
            return pin.to_string();
        };
        let latest = if tags.iter().any(|t| t == "latest") {
            self.tag_version("latest").await.ok().map(|(v, _)| v)
        } else {
            None
        };
        crate::template::store::resolve_registry_pin(&tags, pin, latest.as_deref())
            .unwrap_or_else(|| pin.to_string())
    }

    /// OCI platform architectures for either a container image or a vmlab
    /// template. Unlike `index_arches`, a plain manifest reads the standard
    /// container config's `architecture` field rather than template metadata.
    pub async fn index_platform_arches(&self, tag: &str) -> Result<Vec<String>> {
        let repo = &self.reference.repository;
        let top = self
            .transport
            .get_manifest(repo, tag)
            .await?
            .ok_or_else(|| anyhow!("{}/{repo}:{tag} not found", self.reference.host))?;
        match parse_manifest_or_index(&top.body)? {
            ManifestOrIndex::Index(index) => Ok(index
                .manifests
                .iter()
                .filter_map(|d| {
                    d.platform.as_ref().and_then(|p| {
                        (p.os == "linux" && p.architecture != "unknown")
                            .then(|| p.architecture.clone())
                    })
                })
                .collect()),
            ManifestOrIndex::Manifest(m) => {
                let bytes = self.transport.get_blob(repo, &m.config.digest).await?;
                let value: serde_json::Value =
                    serde_json::from_slice(&bytes).context("parsing OCI image config")?;
                let arch = value["architecture"]
                    .as_str()
                    .ok_or_else(|| anyhow!("OCI image config has no architecture"))?;
                Ok(vec![arch.to_string()])
            }
        }
    }

    /// Push a template directory (containing `disk.qcow2` + `template.wcl`,
    /// and `variants/<name>/disk.qcow2` per variant) to the reference for the
    /// given `arch`. Chunks the disk, uploads each chunk blob (skipping any
    /// already present), uploads the config blob, PUTs the per-arch manifest,
    /// then merges that manifest into the tag's index so repeated pushes for
    /// different arches build a multi-arch index (PRD §6.4).
    ///
    /// Each variant goes up first, as its own manifest — the base's chunks,
    /// then the overlay's — tagged `<tag>--<variant>`; the registry already
    /// holds the base's chunks by then, so only the overlay's are uploaded.
    /// The base manifest then names every variant's manifest by digest, which
    /// is how a pull finds them (§6.6).
    pub async fn push(
        &self,
        template_dir: &Path,
        chunk_size: u64,
        arch: &str,
        work_dir: &Path,
        source: Option<&str>,
        moving_tag: Option<MovingTag>,
    ) -> Result<PushReport> {
        let repo = self.reference.repository.clone();
        // The variants the store serves: a block whose overlay is missing
        // does not count (§6.6).
        let meta = crate::template::store::read_meta(template_dir).with_context(|| {
            format!(
                "cannot read template metadata in {}",
                template_dir.display()
            )
        })?;
        // A template made from the user's Apple files carries the mark of
        // A3 (phase macos-m1) and never reaches a registry.
        crate::template::store::apple_derived_refusal(template_dir, &meta, "push")?;
        // The m1n1 Mach-O of a j274 template is a file beside its disk that
        // no layer of the image carries (card #1676): a pull could not boot it.
        anyhow::ensure!(
            crate::template::store::template_m1n1(template_dir, &meta).is_none(),
            "{}/{}@{} is a board = \"j274\" template, whose m1n1 Mach-O a registry push does not \
             carry yet — move it with `vmlab template export` and `import`",
            meta.arch,
            meta.name,
            meta.version
        );
        // The boot logo is a file beside the disk too (card #2887).
        anyhow::ensure!(
            crate::template::store::template_boot_logo(template_dir).is_none(),
            "{}/{}@{} carries a boot logo ({}), which a registry push does not carry yet — \
             move it with `vmlab template export` and `import`, or build it without `boot_logo`",
            meta.arch,
            meta.name,
            meta.version,
            crate::template::store::BOOT_LOGO_FILE
        );
        // No registry template carries a file licensed by Apple (PRD §22.9,
        // rule C2, hv/apple-assets/MANIFEST.toml).
        if let Some(why) = crate::template::apple_assets::template_refusal(template_dir)? {
            bail!(
                "{}/{}@{} holds an Apple file, which no registry template may carry: {why}",
                meta.arch,
                meta.name,
                meta.version
            );
        }
        if let Some(stale) = meta.variants.iter().find(|v| meta.is_stale(v)) {
            bail!(
                "variant `{}` of {}/{}@{} is stale — it was built on an earlier base; rebuild it \
                 or remove it before pushing",
                stale.name,
                meta.arch,
                meta.name,
                meta.version
            );
        }
        let disk = template_dir.join(DISK_FILE);
        let mut report = PushReport::default();

        // 1 + 2. Chunk, compress and upload the base.
        let set = chunking::chunk_and_compress(&disk, chunk_size, &work_dir.join("chunks"))?;
        // The disk is published under the digest it has now, and the config
        // blob carries the one the store recorded: a consumer verifies the
        // first and records the second, so they must be the same.
        let reference = format!("{}/{}@{}", meta.arch, meta.name, meta.version);
        if let Some(recorded) = &meta.sha256 {
            ensure_recorded(&reference, recorded, &set.whole_digest)?;
        }
        report.base = self.upload_chunks(&repo, &set).await?;

        // 3. The variants, each a manifest of its own.
        let mut config_meta = meta.clone();
        config_meta.arch = arch.to_string();
        let mut entries = Vec::new();
        for v in &meta.variants {
            let overlay = template_dir.join(crate::template::meta::variant_disk_rel(&v.name));
            let ensured = crate::template::store::qcow2_backing_file(&overlay)?;
            ensure!(
                ensured.as_deref() == Some(crate::template::store::VARIANT_BACKING),
                "variant `{}` is backed by {} rather than {} — not a store overlay",
                v.name,
                ensured.as_deref().unwrap_or("nothing"),
                crate::template::store::VARIANT_BACKING
            );
            let vset = chunking::chunk_and_compress(
                &overlay,
                chunk_size,
                &work_dir.join("variants").join(&v.name),
            )?;
            ensure_recorded(
                &format!("{reference}#{}", v.name),
                &v.sha256,
                &vset.whole_digest,
            )?;
            let uploaded = self.upload_chunks(&repo, &vset).await?;
            let config = self
                .put_config(&repo, &TemplateConfig::from_variant(&config_meta, v))
                .await?;
            let mut manifest = build_variant_manifest(&v.name, &set, &vset, config);
            if let Some(src) = source {
                manifest
                    .annotations
                    .get_or_insert_with(BTreeMap::new)
                    .insert(annotations::IMAGE_SOURCE.to_string(), src.to_string());
            }
            let tag = variant_tag(&self.reference.tag, &v.name);
            let (digest, _) = self
                .put_arch_manifest(&repo, arch, &manifest, &tag, None, source)
                .await
                .with_context(|| format!("pushing variant `{}`", v.name))?;
            tracing::info!(
                variant = %v.name,
                uploaded = uploaded.uploaded,
                reused = uploaded.reused,
                "pushed variant"
            );
            report.variants.push((v.name.clone(), uploaded));
            entries.push(VariantEntry {
                name: v.name.clone(),
                manifest: digest,
            });
        }

        // 4. The base's config blob and manifest, naming its variants.
        // Stamp the source-repo annotation so registries connect the package
        // to its repo (GHCR).
        let mut base_config = config_meta.clone();
        base_config.variants.clear();
        let mut base_blob = TemplateConfig::from_meta(&base_config);
        if let Some(vars) = crate::template::store::template_vars(template_dir, &meta) {
            let bytes = vmlab_disk::shared::read(&vars)
                .with_context(|| format!("reading the template's UEFI VARS {}", vars.display()))?;
            base_blob = base_blob.with_vars(&bytes)?;
        }
        let config_desc = self.put_config(&repo, &base_blob).await?;
        let mut manifest = build_manifest(&set, config_desc);
        manifest.set_variants(&entries, meta.default_variant().map(|d| d.name.as_str()));
        if let Some(src) = source {
            manifest
                .annotations
                .get_or_insert_with(BTreeMap::new)
                .insert(annotations::IMAGE_SOURCE.to_string(), src.to_string());
        }
        // 5. Publish the version and promote it when complete (PRD §6.4).
        let (_, note) = self
            .put_arch_manifest(
                &repo,
                arch,
                &manifest,
                &self.reference.tag,
                moving_tag,
                source,
            )
            .await?;
        report.alias_note = note;

        tracing::info!(
            reference = %self.reference.canonical(),
            arch,
            chunks = set.chunk_count,
            variants = entries.len(),
            "pushed template"
        );
        Ok(report)
    }

    /// Upload a chunk set's blobs, skipping each the registry already holds.
    async fn upload_chunks(&self, repo: &str, set: &chunking::ChunkSet) -> Result<UploadCount> {
        let mut count = UploadCount::default();
        for c in &set.chunks {
            if self
                .transport
                .blob_exists(repo, &c.compressed_digest)
                .await?
            {
                tracing::debug!(digest = %c.compressed_digest, "chunk already present, skipping");
                count.reused += 1;
                continue;
            }
            self.transport
                .put_blob_file(repo, &c.compressed_digest, &c.compressed_path)
                .await
                .with_context(|| format!("uploading chunk {}", c.index))?;
            count.uploaded += 1;
        }
        Ok(count)
    }

    /// A template's config blob, refused past [`MAX_CONFIG_BLOB`]: by the size
    /// its descriptor declares before any request, and by the bytes that
    /// arrive whatever it declares.
    async fn config_blob(&self, repo: &str, config: &Descriptor) -> Result<Vec<u8>> {
        ensure!(
            config.size <= MAX_CONFIG_BLOB as u64,
            "config blob {} of {} bytes exceeds the {MAX_CONFIG_BLOB} a template's may have",
            config.digest,
            config.size
        );
        let bytes = self
            .transport
            .get_blob_bounded(repo, &config.digest, MAX_CONFIG_BLOB)
            .await
            .context("downloading config blob")?;
        let got = digest_of(&bytes);
        ensure!(
            digest_eq(&got, &config.digest),
            "config blob {} digest mismatch: got {got}",
            config.digest
        );
        Ok(bytes)
    }

    /// Upload a config blob unless present, returning its descriptor.
    async fn put_config(&self, repo: &str, config: &TemplateConfig) -> Result<Descriptor> {
        let bytes = config.to_json()?;
        // What no pull would read back is not published.
        ensure!(
            bytes.len() <= MAX_CONFIG_BLOB,
            "the template's config blob is {} bytes, over the {MAX_CONFIG_BLOB} a pull accepts",
            bytes.len()
        );
        let digest = digest_of(&bytes);
        if !self.transport.blob_exists(repo, &digest).await? {
            self.transport
                .put_blob(repo, &digest, bytes.clone())
                .await
                .context("uploading config blob")?;
        }
        Ok(Descriptor::new(
            media_types::CONFIG_TEMPLATE_JSON,
            &digest,
            bytes.len() as u64,
        ))
    }

    /// PUT a per-arch manifest by its digest (so an index can reference it
    /// stably), merge it into `tag`'s index — creating it if absent, promoting
    /// a plain manifest tag into one. Return its digest and the alias outcome.
    async fn put_arch_manifest(
        &self,
        repo: &str,
        arch: &str,
        manifest: &Manifest,
        tag: &str,
        moving_tag: Option<MovingTag>,
        source: Option<&str>,
    ) -> Result<(String, Option<String>)> {
        let manifest_bytes = serde_json::to_vec(manifest)?;
        let manifest_digest = digest_of(&manifest_bytes);
        self.transport
            .put_manifest(
                repo,
                &manifest_digest,
                media_types::OCI_MANIFEST,
                manifest_bytes.clone(),
            )
            .await
            .context("uploading manifest")?;

        // Read the alias first. A publisher that advances it after this
        // snapshot must invalidate our alias write too.
        let _guard = lock_publication(&self.reference.host, repo).await;
        let alias = moving_tag.filter(|alias| alias.name != tag);
        for _ in 0..MAX_RETRIES {
            let previous_alias = match alias {
                Some(alias) => self.transport.get_manifest(repo, alias.name).await?,
                None => None,
            };
            let previous = self.transport.get_manifest(repo, tag).await?;
            let mut index = self.existing_index(repo, tag, previous.as_ref()).await?;
            index.upsert_arch(
                arch,
                Descriptor::new(
                    media_types::OCI_MANIFEST,
                    &manifest_digest,
                    manifest_bytes.len() as u64,
                ),
            );
            if let Some(src) = source {
                index
                    .annotations
                    .get_or_insert_with(BTreeMap::new)
                    .insert(annotations::IMAGE_SOURCE.to_string(), src.to_string());
            }
            let index_bytes = serde_json::to_vec(&index)?;
            if !self
                .publish_index(repo, tag, previous.as_ref(), &index_bytes)
                .await?
            {
                continue;
            }
            let Some(alias) = alias else {
                return Ok((manifest_digest, None));
            };
            let name = alias.name;
            // A pin reads one version from the first entry. Never fill gaps
            // with manifests from another version. Recheck on every retry.
            if !alias.allow_arch_removal {
                let old = self
                    .existing_index(repo, name, previous_alias.as_ref())
                    .await?;
                let mut missing = Vec::new();
                for entry in &old.manifests {
                    let platform = entry.platform.as_ref().with_context(|| {
                        format!("cannot determine architecture in {repo}:{name}")
                    })?;
                    if index.manifest_for_arch(&platform.architecture).is_none() {
                        missing.push(platform.architecture.as_str());
                    }
                }
                if !missing.is_empty() {
                    let note = format!(
                        "kept {name} unchanged because {tag} lacks architectures {}",
                        missing.join(", ")
                    );
                    return Ok((manifest_digest, Some(note)));
                }
            }
            if !self
                .publish_index(repo, name, previous_alias.as_ref(), &index_bytes)
                .await?
            {
                continue;
            }
            return Ok((manifest_digest, Some(format!("moved {name} to {tag}"))));
        }
        bail!("concurrent update publishing {repo}:{tag} after {MAX_RETRIES} attempts")
    }

    async fn publish_index(
        &self,
        repo: &str,
        tag: &str,
        previous: Option<&Fetched>,
        bytes: &[u8],
    ) -> Result<bool> {
        if previous.is_some_and(|f| f.body == bytes) {
            return Ok(true);
        }
        Ok(self
            .transport
            .try_put_manifest(
                repo,
                tag,
                media_types::OCI_INDEX,
                bytes.to_vec(),
                WriteCondition::observed(previous),
            )
            .await
            .with_context(|| format!("uploading the index for tag {tag}"))?
            .is_some())
    }

    async fn existing_index(
        &self,
        repo: &str,
        tag: &str,
        previous: Option<&Fetched>,
    ) -> Result<ImageIndex> {
        Ok(match previous {
            Some(f) => match parse_manifest_or_index(&f.body)? {
                ManifestOrIndex::Index(i) => i,
                ManifestOrIndex::Manifest(m) => {
                    let config_bytes = self.config_blob(repo, &m.config).await?;
                    let config = TemplateConfig::from_json(&config_bytes)
                        .with_context(|| format!("reading the existing template at tag {tag}"))?;
                    let mut index = ImageIndex::new();
                    // The index references the exact bytes already held by the registry.
                    index.upsert_arch(
                        &config.arch,
                        Descriptor::new(m.media_type, digest_of(&f.body), f.body.len() as u64),
                    );
                    index
                }
            },
            None => ImageIndex::new(),
        })
    }

    /// Resolve this reference's tag to the per-arch [`Manifest`] and its
    /// [`TemplateMeta`] (config blob) — the cheap part of a pull, with no chunk
    /// download. Used to learn the real version behind a moving tag. The
    /// third value is the pre-enrolled UEFI VARS file the config blob carries
    /// for a `secure_boot_keys = "vars"` template (§5.2), if any.
    async fn resolve_manifest_meta(
        &self,
        arch: Option<&str>,
    ) -> Result<(Manifest, TemplateMeta, Option<Vec<u8>>)> {
        let repo = &self.reference.repository;

        // 1. Fetch the tag and resolve to a single manifest.
        let top = self
            .transport
            .get_manifest(repo, &self.reference.tag)
            .await?
            .ok_or_else(|| anyhow!("reference {} not found", self.reference.canonical()))?;
        let manifest = match parse_manifest_or_index(&top.body)? {
            ManifestOrIndex::Manifest(m) => m,
            ManifestOrIndex::Index(index) => {
                let desc = index.resolve(arch)?;
                self.fetch_manifest(repo, &desc.digest).await?
            }
        };

        // 2. Refuse non-vmlab artifacts.
        if !manifest.is_vmlab_template() {
            bail!(
                "{} is not a vmlab template (artifactType {:?}) — refusing to pull",
                self.reference.canonical(),
                manifest.artifact_type
            );
        }

        // 3. Download config → TemplateMeta.
        let config_bytes = self.config_blob(repo, &manifest.config).await?;
        let config = TemplateConfig::from_json(&config_bytes)?;
        let vars = config.vars()?;
        let mut meta = config.into_meta(Some(self.reference.canonical()))?;
        // Who published it, from the reference and never from the blob: the
        // blob chooses the store name and version, so this is what keeps the
        // entry from standing for another repository's reference.
        meta.pulled_from = Some(self.reference.source());
        // The repository it publishes to is the one it was pulled from, not
        // the one its blob claims: `template list` shows this as its name,
        // `--remote` asks it and a push with no target uploads there (F21 of
        // docs/reviews/templates-registry-2.md).
        meta.registry = Some(self.reference.source());
        crate::template::trust::names(&meta)?;
        let trusted = self.repository_trusted()?;
        crate::template::trust::scripts(&meta, trusted)?;

        // A requested arch must match what we resolved (defence in depth
        // for the plain-manifest path which has no index keying).
        if let Some(a) = arch
            && a != meta.arch
        {
            bail!(
                "requested arch `{a}` but {} is arch `{}`",
                self.reference.canonical(),
                meta.arch
            );
        }
        Ok((manifest, meta, vars))
    }

    /// The concrete version behind this reference's tag for `arch` (resolves a
    /// moving alias like `latest` without downloading the disk).
    pub async fn resolve_version(&self, arch: Option<&str>) -> Result<String> {
        Ok(self.resolve_manifest_meta(arch).await?.1.version)
    }

    /// [`Self::pull_with_progress`] of the default variant alone, unwatched.
    #[cfg(test)]
    pub async fn pull(
        &self,
        arch: Option<&str>,
        dest_store: &TemplateStore,
        work_dir: &Path,
        overwrite: bool,
    ) -> Result<TemplateMeta> {
        self.pull_with_progress(
            arch,
            dest_store,
            work_dir,
            overwrite,
            &VariantWant::default(),
            &mut |_| {},
        )
        .await
    }

    /// Pull the reference for `arch` into `dest_store`. Fetches the tag
    /// (resolving the index when present — `arch` required unless single),
    /// verifies the manifest is a vmlab artifact, downloads chunks in
    /// order, assembles, verifies the whole-image digest, then installs
    /// into the store recording the originating reference as the origin
    /// (PRD §6.4).
    ///
    /// `progress` is called once before the first chunk (`chunk == 0`) and
    /// after each chunk completes, carrying the compressed bytes downloaded
    /// so far out of the total — enough for a UI progress bar (PRD §6.4,
    /// issue #1). Byte totals are the compressed (downloaded) sizes.
    ///
    /// Variants (§6.6): the base manifest names each variant's manifest. A
    /// pull takes the default variant whatever `want` says — so a bare
    /// reference resolves in this store to the variant it resolves to in the
    /// registry — plus every variant `want` names. A base the store already
    /// holds is not downloaded again, nor is a variant it holds with the same
    /// digest; what arrives is merged into the version, keeping the variants
    /// already there.
    ///
    /// A variant the store holds with *another* digest was rebuilt and pushed
    /// again. Its overlay is replaced only when the in-use check
    /// ([`Self::guarding`]) finds no clone backed by the held one: a clone is
    /// a delta against that overlay, and would be corrupt on the new one.
    /// Otherwise the held overlay stays where the pull only brought the
    /// default along, and the pull is refused where `want` asked for that
    /// variant.
    ///
    /// Two pulls of one version at the same time both find it absent and both
    /// download it. The store lock orders their installs, and the second is
    /// refused because the version is there. That pull runs once more: it
    /// now finds the version held, checks it as any held version is checked
    /// (same repository, same disk), and fetches only the variants it still
    /// lacks.
    pub async fn pull_with_progress(
        &self,
        arch: Option<&str>,
        dest_store: &TemplateStore,
        work_dir: &Path,
        overwrite: bool,
        want: &VariantWant,
        progress: &mut (dyn FnMut(PullProgress) + Send),
    ) -> Result<TemplateMeta> {
        let first = self
            .pull_once(arch, dest_store, work_dir, overwrite, want, &mut *progress)
            .await;
        let lost_race = |e: &anyhow::Error| {
            e.downcast_ref::<crate::template::store::AlreadyInstalled>()
                .is_some_and(|held| {
                    // A directory with no metadata is not a version another
                    // pull installed, and a second pass would end the same way.
                    matches!(
                        dest_store.installed(&held.arch, &held.name, &held.version),
                        Ok(Some(_))
                    )
                })
        };
        match first {
            Err(e) if !overwrite && lost_race(&e) => {
                tracing::info!(
                    reference = %self.reference.canonical(),
                    "another pull installed this version first; using it"
                );
                // What the first pass staged is not needed again.
                for dir in ["chunks", "staging"] {
                    if let Ok(dir) = crate::staging::Held::entry(&work_dir.join(dir)) {
                        let _ = std::fs::remove_dir_all(dir);
                    }
                }
                self.pull_once(arch, dest_store, work_dir, overwrite, want, progress)
                    .await
            }
            other => other,
        }
    }

    /// One pass of [`Self::pull_with_progress`].
    async fn pull_once(
        &self,
        arch: Option<&str>,
        dest_store: &TemplateStore,
        work_dir: &Path,
        overwrite: bool,
        want: &VariantWant,
        progress: &mut (dyn FnMut(PullProgress) + Send),
    ) -> Result<TemplateMeta> {
        let repo = &self.reference.repository;

        // Steps 1-3: resolve the tag to the per-arch manifest + metadata
        // (no chunk download yet).
        let (manifest, meta, vars) = self.resolve_manifest_meta(arch).await?;
        ensure!(
            meta.secure_boot_keys != Some(crate::config::model::SecureBootKeys::Vars)
                || vars.is_some(),
            "{} records secure_boot_keys = \"vars\" but its config blob carries no VARS file",
            self.reference.canonical()
        );
        let whole = manifest
            .whole_digest()
            .ok_or_else(|| anyhow!("manifest is missing the whole-image digest annotation"))?
            .to_string();
        let reference = format!("{}/{}@{}", meta.arch, meta.name, meta.version);
        // The manifest's digest is what the disk is verified against, and the
        // config blob's is what the store would record: one that differs
        // would leave a version whose metadata names a digest its disk does
        // not have.
        if let Some(recorded) = &meta.sha256 {
            ensure!(
                digest_eq(recorded, &whole),
                "{}'s config blob records the disk digest {recorded} but its manifest names \
                 {whole} — the template was pushed inconsistently; refusing to pull",
                self.reference.canonical()
            );
        }
        let (listed, default) = manifest.variants()?;
        for entry in &listed {
            crate::template::trust::component(&entry.name)?;
        }
        let chosen = want.choose(&listed, default.as_deref(), &reference)?;

        // The same version already in the store: the same artefact is used
        // as it stands, and only a different one is refused. The store name
        // comes from the template's metadata, not the repository path, so a
        // template pushed from this store and referenced back by registry
        // lands here rather than in an offline cache hit.
        let local = if overwrite {
            // Refused here rather than at the install alone, so a pull that
            // cannot replace the version downloads nothing first. The guard
            // scans the labs' disks, so it runs on a blocking thread.
            let (store, arch, name, version) = (
                dest_store.clone(),
                meta.arch.clone(),
                meta.name.clone(),
                meta.version.clone(),
            );
            tokio::task::spawn_blocking(move || store.check_replace(&arch, &name, &version))
                .await
                .map_err(|e| anyhow!("template replace check task: {e}"))??;
            None
        } else {
            dest_store.installed(&meta.arch, &meta.name, &meta.version)?
        };
        // A version another repository put there is not this reference's,
        // whatever its disk: its metadata and its variants are that
        // repository's. It is refused rather than used or merged into.
        if let Some(other) = local
            .as_ref()
            .and_then(|l| l.meta.pulled_from_other(&self.reference.source()))
        {
            bail!(
                "template {reference} is already in the store, pulled from {other}, and {} \
                 states the same name and version — remove it first, or pull with overwrite \
                 to replace it",
                self.reference.canonical()
            );
        }
        if let Some(local) = &local {
            let held = local.clone();
            let whole = whole.clone();
            let same = tokio::task::spawn_blocking(move || same_disk(&held, &whole))
                .await
                .map_err(|e| anyhow!("template digest task: {e}"))??;
            ensure!(
                same,
                "template {reference} is already in the store with a different disk than {} \
                 — remove it first, or pull with overwrite to replace it",
                self.reference.canonical()
            );
        }

        // The variants to fetch: each one's manifest and config blob, which
        // say what its overlay assembles to and the block it stands for.
        // Compute overrides against the metadata they will be written beside.
        let destination_base = local.as_ref().map_or(&meta, |held| &held.meta);
        let mut parts: Vec<(crate::template::meta::VariantMeta, Chunks, String)> = Vec::new();
        for entry in chosen {
            let vm = self.fetch_manifest(repo, &entry.manifest).await?;
            if !vm.is_vmlab_template() {
                bail!(
                    "variant `{}`'s manifest is not a vmlab template",
                    entry.name
                );
            }
            let layout = vm.variant_layout()?;
            ensure!(
                layout.name == entry.name,
                "the manifest named for variant `{}` is variant `{}`'s",
                entry.name,
                layout.name
            );
            ensure!(
                digest_eq(&layout.base_digest, &whole),
                "variant `{}` was pushed on base {} but the tag's base is {whole} — the tag \
                 changed mid-pull or was pushed inconsistently; pull again",
                entry.name,
                layout.base_digest
            );
            if let Some(local) = &local
                && let Some(held) = local.meta.variant(&entry.name)
            {
                if digest_eq(&held.sha256, &layout.overlay_digest) {
                    continue;
                }
                let why = match &self.in_use {
                    Some(in_use) => in_use(vec![local.variant_disk(&entry.name)]).await,
                    None => Some("a clone may be backed by it".to_string()),
                };
                if let Some(why) = why {
                    ensure!(
                        !want.asks_for(&entry.name),
                        "{reference}#{} is in the store with a different overlay than {} \
                         publishes, and {why} — replacing the overlay a clone is a delta \
                         against would corrupt it; destroy those machines, then pull \
                         again",
                        entry.name,
                        self.reference.canonical()
                    );
                    tracing::warn!(
                        variant = %entry.name,
                        "keeping {reference}#{}: {} publishes a different overlay, and {why}",
                        entry.name,
                        self.reference.canonical()
                    );
                    continue;
                }
            }
            let config_bytes = self
                .config_blob(repo, &vm.config)
                .await
                .with_context(|| format!("downloading variant `{}`'s config blob", entry.name))?;
            let variant =
                TemplateConfig::from_json(&config_bytes)?.into_variant(destination_base)?;
            crate::template::trust::component(&variant.name)?;
            ensure!(
                digest_eq(&variant.base_sha256, &whole),
                "variant `{}`'s config blob records base_sha256 {} but the tag's base is \
                 {whole} — the template was pushed inconsistently",
                entry.name,
                variant.base_sha256
            );
            let checked = destination_base.effective(Some(&variant));
            let trusted = self.repository_trusted()?;
            crate::template::trust::scripts(&checked, trusted)?;
            ensure!(
                variant.name == entry.name && digest_eq(&variant.sha256, &layout.overlay_digest),
                "variant `{}`'s config blob disagrees with its manifest",
                entry.name
            );
            parts.push((
                variant,
                Chunks {
                    layers: layout.overlay,
                    sizes: layout.overlay_sizes,
                },
                layout.overlay_digest,
            ));
        }
        if let Some(local) = &local
            && parts.is_empty()
        {
            return Ok(local.meta.clone());
        }

        // 4. Download chunks in order — the base's only when the store does
        // not already hold it — verifying each chunk's digest as it lands.
        let chunks_dir = work_dir.join("chunks");
        //
        // A manifest is hostile input, and its layer list may name one small
        // chunk of zeros thousands of times. So what each part assembles to
        // is taken from what the manifest declares, checked against its own
        // totals before anything is fetched, and held to at every chunk; and
        // the sum is refused where the filesystem has no room for it.
        let base = if local.is_none() {
            Chunks {
                sizes: manifest.declared_base_chunks()?,
                layers: manifest.layers_in_order().into_iter().cloned().collect(),
            }
        } else {
            Chunks::default()
        };
        let all = || std::iter::once(&base).chain(parts.iter().map(|(_, chunks, _)| chunks));
        let assembled = sum_sizes(all().flat_map(|c| c.sizes.iter().copied()))?;
        let compressed = sum_sizes(all().flat_map(|c| c.layers.iter().map(|d| d.size)))?;
        // The chunks and the assembled disks both land under the work
        // directory; the install renames them into the store, or copies them
        // when the store is another filesystem.
        ensure_room(
            work_dir,
            assembled
                .checked_add(compressed)
                .ok_or_else(|| anyhow!("the manifest's sizes overflow"))?,
            &reference,
        )?;
        ensure_room(dest_store.root(), assembled, &reference)?;
        let chunks = all()
            .try_fold(0usize, |n, c| n.checked_add(c.layers.len()))
            .context("the manifest's chunk count overflows")?;
        let mut download = Download::new(chunks, compressed, progress);
        let base_paths = self
            .download_layers(repo, &base, &chunks_dir.join("base"), &mut download)
            .await?;
        let mut overlays = Vec::new();
        for (variant, chunks, digest) in &parts {
            let dir = chunks_dir.join("variants").join(&variant.name);
            let paths = self
                .download_layers(repo, chunks, &dir, &mut download)
                .await?;
            overlays.push((variant.clone(), paths, digest.clone()));
        }

        // 5 + 6. Decompress the chunks into the disk images, verify each
        // whole-image digest, and install into the store (a work_dir under
        // the store root keeps the install a plain rename; one elsewhere
        // costs a copy). Record the base digest if absent.
        //
        // All of this is multi-GB CPU and disk work — a Windows template is
        // tens of GB — so it runs on a blocking thread. Inline, it stalled the
        // caller's whole runtime: for a lab daemon that means the network
        // fabric, QMP and agent channels frozen for the length of the install.
        let staging = work_dir.join("staging");
        crate::staging::create_dir_all(&staging)
            .with_context(|| format!("cannot create {}", staging.display()))?;
        let store = dest_store.clone();
        // The store asks again under its lock, at the moment it replaces an
        // overlay: a clone can have been made since the check above.
        let in_use = self.in_use.clone();
        let runtime = tokio::runtime::Handle::current();
        // An abort of this future does not stop the blocking thread, so the
        // thread holds the work directory until it ends (F13).
        let work = self.work.clone();
        let meta = tokio::task::spawn_blocking(move || -> Result<TemplateMeta> {
            let _work = work;
            let mut variants = Vec::new();
            for (variant, paths, digest) in overlays {
                let disk = staging.join(crate::template::meta::variant_disk_rel(&variant.name));
                chunking::assemble(&paths, &disk)?;
                chunking::verify_whole(&disk, &digest)
                    .with_context(|| format!("variant `{}`", variant.name))?;
                ensure!(
                    crate::template::store::qcow2_backing_file(&disk)?.as_deref()
                        == Some(crate::template::store::VARIANT_BACKING),
                    "untrusted variant backing file"
                );
                crate::template::store::refuse_qcow2_data_file(&disk)
                    .with_context(|| format!("variant `{}`", variant.name))?;
                variants.push(variant);
            }
            match local {
                Some(held) => store.add_variants_checked(
                    &held.meta.arch,
                    &held.meta.name,
                    &held.meta.version,
                    &staging,
                    &variants,
                    &|doomed| match &in_use {
                        Some(in_use) => runtime.block_on(in_use(doomed.to_vec())),
                        None => Some("a clone may be backed by it".to_string()),
                    },
                    &|current| {
                        // The store lock is held here. Another writer may
                        // have replaced the base while the pull downloaded.
                        ensure!(
                            variants.iter().all(|variant| {
                                current.effective(Some(variant))
                                    == held.meta.effective(Some(variant))
                            }),
                            "template {reference}'s base metadata changed during pull — pull again"
                        );
                        Ok(())
                    },
                ),
                None => {
                    let disk = staging.join(DISK_FILE);
                    chunking::assemble(&base_paths, &disk)?;
                    if let Some(vars) = &vars {
                        let path = staging.join(crate::template::store::VARS_FILE);
                        crate::staging::create_file(&path)
                            .and_then(|mut file| std::io::Write::write_all(&mut file, vars))
                            .context("writing the template's UEFI VARS")?;
                    }
                    chunking::verify_whole(&disk, &whole)?;
                    let mut meta = meta;
                    // What the disk was just verified against, whatever
                    // spelling the config blob gave it.
                    meta.sha256 = Some(
                        whole
                            .strip_prefix("sha256:")
                            .unwrap_or(&whole)
                            .to_ascii_lowercase(),
                    );
                    meta.variants = variants;
                    store.install_with_variants(&staging, &meta, overwrite)?;
                    Ok(meta)
                }
            }
        })
        .await
        .map_err(|e| anyhow!("template install task: {e}"))??;
        tracing::info!(
            reference = %self.reference.canonical(),
            arch = %meta.arch,
            variants = meta.variants.len(),
            "pulled template into store"
        );
        Ok(meta)
    }

    /// GET a manifest by digest, checking the body is the one the digest
    /// names.
    async fn fetch_manifest(&self, repo: &str, digest: &str) -> Result<Manifest> {
        let fetched = self
            .transport
            .get_manifest(repo, digest)
            .await?
            .ok_or_else(|| anyhow!("manifest {digest} missing from registry"))?;
        let got = digest_of(&fetched.body);
        ensure!(
            digest_eq(&got, digest),
            "manifest {digest} digest mismatch: got {got}"
        );
        match parse_manifest_or_index(&fetched.body)? {
            ManifestOrIndex::Manifest(m) => Ok(m),
            ManifestOrIndex::Index(_) => bail!("{digest} is an index, not a manifest"),
        }
    }

    /// Download `chunks` in order into `dir`, verifying each compressed
    /// chunk's size and digest, and return the chunk files in that order,
    /// each with the decompressed size its manifest states.
    async fn download_layers(
        &self,
        repo: &str,
        chunks: &Chunks,
        dir: &Path,
        download: &mut Download<'_>,
    ) -> Result<Vec<(std::path::PathBuf, u64)>> {
        crate::staging::create_dir_all(dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        let folder = crate::staging::Held::folder(dir)
            .with_context(|| format!("cannot open {}", dir.display()))?;
        let mut paths = Vec::with_capacity(chunks.layers.len());
        for (i, (layer, size)) in chunks.layers.iter().zip(&chunks.sizes).enumerate() {
            let chunk = download.chunk;
            ensure!(
                layer.size <= MAX_BLOB_BODY as u64,
                "chunk {chunk} exceeds {MAX_BLOB_BODY} bytes"
            );
            let name = format!("chunk-{i:04}.zst");
            let path = dir.join(&name);
            let partial = tempfile::NamedTempFile::new_in(&*folder)?.into_temp_path();
            let received = self
                .transport
                .get_blob_to_file(repo, &layer.digest, &partial, Some(layer.size), &mut |_| {})
                .await
                .with_context(|| format!("downloading chunk {chunk}"))?;
            // The room check counted the size the manifest states.
            ensure!(
                received == layer.size,
                "chunk {chunk} is {received} bytes, its manifest states {}",
                layer.size
            );
            partial
                .persist(folder.at(&name))
                .with_context(|| format!("cannot write {}", path.display()))?;
            paths.push((path, *size));
            download.done(layer.size)?;
        }
        Ok(paths)
    }
}

/// One part of a pull, the base or a variant's overlay: its chunk layers in
/// order, and what each decompresses to as the manifest declares it
/// ([`crate::oci::manifest::declared_chunk_sizes`]).
#[derive(Debug, Clone, Default)]
struct Chunks {
    layers: Vec<Descriptor>,
    sizes: Vec<u64>,
}

pub(super) fn sum_sizes(mut sizes: impl Iterator<Item = u64>) -> Result<u64> {
    sizes
        .try_fold(0u64, u64::checked_add)
        .ok_or_else(|| anyhow!("the manifest's sizes overflow"))
}

/// Refuse a pull whose manifest declares more than the filesystem holding
/// `dir` has free. The declared size is the registry's word, so without this
/// a registry fills the store's filesystem by declaring a large disk, and a
/// full store filesystem stops every VM whose overlay is on it. `dir` need
/// not exist yet: its nearest existing ancestor is asked.
fn ensure_room(dir: &Path, need: u64, reference: &str) -> Result<()> {
    let Some(at) = dir.ancestors().find(|p| p.exists()) else {
        return Ok(());
    };
    let stat = nix::sys::statvfs::statvfs(at)
        .with_context(|| format!("cannot read the free space of {}", at.display()))?;
    let free = (stat.blocks_available() as u64).saturating_mul(stat.fragment_size() as u64);
    refuse_without_room(need, free, at, reference)
}

fn refuse_without_room(need: u64, free: u64, at: &Path, reference: &str) -> Result<()> {
    ensure!(
        need <= free,
        "template {reference} declares {need} bytes to download and assemble, and the \
         filesystem of {} has {free} free — free space there, then pull again",
        at.display()
    );
    Ok(())
}

/// Which variants a pull fetches beyond the default, which it always does
/// (§6.6): the names a `#<variant>` asked for, or every variant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariantWant {
    pub names: std::collections::BTreeSet<String>,
    pub all: bool,
}

impl VariantWant {
    /// Every variant (`template pull --all-variants`).
    pub fn all() -> Self {
        Self {
            names: Default::default(),
            all: true,
        }
    }

    /// What a reference's `#<variant>` asks for: a named variant, or nothing
    /// beyond the default for no `#` and for `#base`.
    pub fn of(variant: Option<&crate::config::model::VariantRef>) -> Self {
        let mut want = Self::default();
        want.add(variant);
        want
    }

    /// Add what another reference's `#<variant>` asks for.
    pub fn add(&mut self, variant: Option<&crate::config::model::VariantRef>) {
        if let Some(crate::config::model::VariantRef::Named(n)) = variant {
            self.names.insert(n.clone());
        }
    }

    /// Whether this asks for `variant` itself, rather than a pull bringing it
    /// along as the default.
    fn asks_for(&self, variant: &str) -> bool {
        self.all || self.names.contains(variant)
    }

    /// Whether a store version already holds everything this asks for, as
    /// far as can be told offline: every named variant installed. Every
    /// variant cannot be known without asking the registry.
    pub fn held_by(&self, meta: &TemplateMeta) -> bool {
        !self.all && self.names.iter().all(|n| meta.variant(n).is_some())
    }

    /// The variants of a base manifest's `listed` this pull fetches, in
    /// listed order: the default, and every one asked for. A name the
    /// manifest does not list is an error naming those it does.
    fn choose(
        &self,
        listed: &[VariantEntry],
        default: Option<&str>,
        reference: &str,
    ) -> Result<Vec<VariantEntry>> {
        if listed.is_empty() {
            if let Some(name) = self.names.iter().next() {
                bail!("template {reference} has no variants, so `#{name}` names nothing");
            }
            return Ok(Vec::new());
        }
        for name in &self.names {
            if !listed.iter().any(|e| &e.name == name) {
                let names: Vec<String> = listed
                    .iter()
                    .map(|e| {
                        if Some(e.name.as_str()) == default {
                            format!("{} (default)", e.name)
                        } else {
                            e.name.clone()
                        }
                    })
                    .collect();
                bail!(
                    "template {reference} has no variant `{name}` (its variants: {})",
                    names.join(", ")
                );
            }
        }
        Ok(listed
            .iter()
            .filter(|e| {
                self.all || Some(e.name.as_str()) == default || self.names.contains(&e.name)
            })
            .cloned()
            .collect())
    }
}

/// The running count behind a pull's progress reports, across every part it
/// downloads.
struct Download<'a> {
    chunk: usize,
    chunks: usize,
    bytes_done: u64,
    bytes_total: u64,
    progress: &'a mut (dyn FnMut(PullProgress) + Send),
}

impl<'a> Download<'a> {
    /// Report the 0-of-N update using the totals checked before download.
    fn new(
        chunks: usize,
        bytes_total: u64,
        progress: &'a mut (dyn FnMut(PullProgress) + Send),
    ) -> Self {
        let mut d = Self {
            chunk: 0,
            chunks,
            bytes_done: 0,
            bytes_total,
            progress,
        };
        d.report();
        d
    }

    fn done(&mut self, size: u64) -> Result<()> {
        ensure!(self.chunk < self.chunks, "too many downloaded chunks");
        self.bytes_done = self
            .bytes_done
            .checked_add(size)
            .filter(|&n| n <= self.bytes_total)
            .context("download exceeds the manifest's byte total")?;
        self.chunk += 1;
        self.report();
        Ok(())
    }

    fn report(&mut self) {
        (self.progress)(PullProgress {
            chunk: self.chunk,
            chunks: self.chunks,
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total,
        });
    }
}

/// Refuse to push `what` when its disk hashes to `actual` and the store's
/// metadata records `recorded`: the stored file is not the one that was
/// built or pulled.
fn ensure_recorded(what: &str, recorded: &str, actual: &str) -> Result<()> {
    ensure!(
        digest_eq(recorded, actual),
        "{what} records the digest {recorded} but its disk hashes to {actual} — the stored \
         disk is damaged or was changed outside vmlab; rebuild or pull it again before pushing"
    );
    Ok(())
}

/// Two `sha256` digests, either maybe `sha256:`-prefixed, compared without
/// case.
fn digest_eq(a: &str, b: &str) -> bool {
    let strip = |d: &str| d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase();
    strip(a) == strip(b)
}

/// Whether a stored template's disk is the image a manifest's whole-image
/// digest names. The digest recorded at install answers without reading the
/// disk; an entry that never recorded one is hashed.
fn same_disk(local: &crate::template::store::TemplateVersion, whole: &str) -> Result<bool> {
    let want = whole
        .strip_prefix("sha256:")
        .unwrap_or(whole)
        .to_ascii_lowercase();
    let have = match &local.meta.sha256 {
        Some(d) => d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase(),
        None => crate::template::store::sha256_file(&local.disk_path)?,
    };
    Ok(have == want)
}

/// Offline-only resolution of a `registry` template reference: `Some` when
/// the referenced tag is already a store entry, `None` when a pull would be
/// needed. Zero network — this is the cheap "is it cached?" probe behind the
/// deferred pulls (labd build placeholders, status `template_cached`). A
/// moving alias (`latest`) never resolves here until its first pull records
/// a concrete version.
///
/// A store *version*: the reference's `#<variant>` is the caller's to apply
/// ([`crate::template::store::TemplateVersion::select`]), since machines with
/// different variants of one reference share its pull.
pub fn cached_registry_template(
    reference: &str,
    arch: &str,
    store: &TemplateStore,
) -> Result<Option<crate::template::store::TemplateVersion>> {
    let reference = Reference::parse(reference)?;
    Ok(held_for_pin(&reference, arch, store))
}

/// The store version the registry `reference` stands for at version `pin`,
/// offline. Templates live at `host/owner/[group/]name:VERSION`; the store
/// name is the last repository path component.
///
/// A version pulled from another repository is never the answer
/// ([`TemplateMeta::pulled_from_other`]): its config blob chose the name and
/// version it sits under. Where such a version is the newest match of the
/// pin, the newest one this reference can stand for is taken instead, so the
/// other repository cannot hide it either.
fn held_for_pin(
    reference: &Reference,
    arch: &str,
    store: &TemplateStore,
) -> Option<crate::template::store::TemplateVersion> {
    let pin = &reference.tag;
    let name = reference.repository.rsplit('/').next().unwrap_or_default();
    let source = reference.source();
    let newest = store.resolve_version(arch, name, Some(pin)).ok()?;
    if newest.meta.pulled_from_other(&source).is_none() {
        return Some(newest);
    }
    let mut held = Vec::new();
    for version in store.versions_of(arch, name).unwrap_or_default() {
        if let Ok(Some(v)) = store.installed(arch, name, &version)
            && v.meta.pulled_from_other(&source).is_none()
        {
            held.push(v);
        }
    }
    let versions: Vec<String> = held.iter().map(|v| v.meta.version.clone()).collect();
    let version = crate::template::store::resolve_version_pin(&versions, pin)?;
    held.into_iter().find(|v| v.meta.version == version)
}

/// Once the registry has resolved the tag, only that exact version can
/// satisfy the pull. A local `<version>.<N>` is a different build.
fn held_for(
    reference: &Reference,
    arch: &str,
    store: &TemplateStore,
    version: &str,
) -> Option<crate::template::store::TemplateVersion> {
    let name = reference.repository.rsplit('/').next()?;
    store
        .installed(arch, name, version)
        .ok()?
        .filter(|v| v.meta.pulled_from_other(&reference.source()).is_none())
}

/// Resolve a `registry` template reference to a cached store entry, pulling it
/// (with progress) only when it isn't already present (PRD §6.4). This mirrors
/// the resolution a first `up` performs, factored out so every pull site
/// (labd's deferred `ensure_pulled`, streaming progress to the UI) shares one
/// implementation.
///
/// A concrete tag already in the store is used offline. A moving alias
/// (`latest` / `latest-prerelease`) or a build-counter prefix is resolved
/// against the registry's published tags, then to its real version, and the
/// disk is pulled only when that version is absent. `progress` fires during the
/// chunk download (never when the template is already cached).
pub async fn ensure_registry_template(
    reference: &str,
    arch: &str,
    store: &TemplateStore,
    want: &VariantWant,
    host: &crate::config::host::HostConfig,
    in_use: crate::template::build::InUse,
    progress: &mut (dyn FnMut(PullProgress) + Send),
) -> Result<crate::template::store::TemplateVersion> {
    // Tag is a concrete, already-cached version holding every variant asked
    // for: stay offline.
    if let Some(r) = cached_registry_template(reference, arch, store)?
        && want.held_by(&r.meta)
    {
        return Ok(r);
    }
    let registry = Registry::new(reference)?;
    // Not cached. Resolve the requested tag against the registry's published
    // tags first: a version pin (e.g. 26100.1742, or 24.04) resolves to the
    // version `latest` names when it falls under the pin, else to the newest
    // matching tag in `latest`'s scheme; a moving alias or exact tag is used
    // as-is. Then resolve that to its real version without downloading the
    // disk, and only pull when absent.
    let pull_tag = registry.pull_tag().await;
    let mut registry = if pull_tag.as_str() == registry.tag() {
        registry
    } else {
        Registry::new(&super::reference::with_version_tag(reference, &pull_tag)?)?
    };
    registry.lab_host = Some(Box::new(host.clone()));
    let real = registry
        .resolve_version(Some(arch))
        .await
        .with_context(|| format!("resolving {reference}"))?;
    if let Some(r) = held_for(&registry.reference, arch, store, &real)
        && want.held_by(&r.meta)
    {
        return Ok(r);
    }
    // Its own staging directory, on the store's filesystem: two labs pulling
    // at once must not share (and then delete) one.
    let work = std::sync::Arc::new(store.pull_work_dir()?);
    let meta = registry
        .guarding(in_use)
        .holding(work.clone())
        .pull_with_progress(Some(arch), store, work.path(), false, want, progress)
        .await
        .with_context(|| format!("pulling {reference}"))?;
    // Exactly the version the pull installed or found held. A pin
    // resolution here would prefer a `<version>.<N>` sub-build, which another
    // repository may have put in the store.
    store
        .installed(&meta.arch, &meta.name, &meta.version)?
        .ok_or_else(|| {
            anyhow!(
                "template {}/{}@{} is not in the store after its pull",
                meta.arch,
                meta.name,
                meta.version
            )
        })
}

/// `sha256:<hex>` of a byte slice.
pub(crate) fn digest_of(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

// ---- HTTP transport --------------------------------------------------------

/// All concurrent repository lookups in a namespace share this counter.
/// Count refused attempts too, so a failed optional manifest lookup cannot
/// silently turn budget exhaustion into a missing search result.
#[derive(Clone, Default)]
pub(crate) struct SearchBudget(Arc<AtomicUsize>);

impl SearchBudget {
    const LIMIT: usize = 1024;

    fn charge(&self) -> Result<()> {
        ensure!(
            self.0.fetch_add(1, Ordering::Relaxed) < Self::LIMIT,
            "catalog request budget exceeded"
        );
        Ok(())
    }

    pub(crate) fn check(&self) -> Result<()> {
        ensure!(
            self.0.load(Ordering::Relaxed) <= Self::LIMIT,
            "catalog search exceeded {} resolution requests, narrow the query",
            Self::LIMIT
        );
        Ok(())
    }
}

/// reqwest-backed [`Transport`] with the Bearer token flow and per-call
/// retry/backoff.
pub struct HttpTransport {
    host: String,
    base: String,
    credential: Credential,
    client: reqwest::Client,
    search_budget: Option<SearchBudget>,
    limits: Limits,
    /// The speed limit blob uploads run under; `None` sends at line rate.
    upload_limit: Option<super::ratelimit::UploadLimit>,
    /// Cached bearer token per scope string.
    tokens: tokio::sync::Mutex<BTreeMap<String, String>>,
}

const MAX_RETRIES: u32 = 3;

/// A terminal 401 from the registry or its token service.
#[derive(Debug, thiserror::Error)]
#[error("401 Unauthorized")]
pub(crate) struct Unauthorized;

pub(super) const MAX_JSON_BODY: usize = 8 * 1024 * 1024;
const MAX_BLOB_BODY: usize = 1024 * 1024 * 1024;
/// A template's config blob: a JSON document, read whole on every resolve of
/// a registry reference. Its one large field is the packed VARS file, which
/// is tens of KiB for a real one.
const MAX_CONFIG_BLOB: usize = MAX_JSON_BODY;
const MAX_STREAMED_BLOB: u64 = 8 * 1024 * 1024 * 1024;
pub(super) const MAX_LIST_PAGES: usize = 100;
pub(super) const MAX_LIST_BYTES: usize = 32 * 1024 * 1024;

/// How long the transport waits on a registry, a token realm or a mirror
/// that has stopped talking. None of these bounds a whole transfer: a disk
/// chunk is hundreds of MiB and takes as long as the link needs. Each one
/// bounds a wait in which nothing arrives.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// Opening the connection, TLS handshake included.
    connect: Duration,
    /// From sending a request without a body to its response head.
    answer: Duration,
    /// The same for a request that carries a body, where the wait includes
    /// the upload itself. reqwest's own `read_timeout` runs through the
    /// upload too, which is why the transport keeps these waits itself.
    upload: Duration,
    /// Between two reads of a response body.
    idle: Duration,
}

impl Limits {
    /// The limits every registry call runs under. `upload` is past the ten
    /// minutes after which GHCR drops an upload session (PRD §6.4), so it
    /// never cuts a PUT the registry would still have taken.
    pub(super) const DEFAULT: Limits = Limits {
        connect: Duration::from_secs(30),
        answer: Duration::from_secs(60),
        upload: Duration::from_secs(15 * 60),
        idle: Duration::from_secs(60),
    };
}

/// A wait of [`Limits`] ran out: the other end is connected and silent.
#[derive(Debug)]
pub(super) struct NoAnswer {
    waited: Duration,
    /// Whether the request carried a body. Such a wait is long and is not
    /// repeated.
    upload: bool,
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the registry sent nothing for {:?}; giving up",
            self.waited
        )
    }
}

impl std::error::Error for NoAnswer {}

/// Check the stream as well as Content-Length: a registry can omit or lie
/// about its length. Never collect an unbounded response in memory.
pub(super) async fn bounded_body(resp: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    bounded_body_within(resp, limit, Limits::DEFAULT.idle).await
}

/// [`bounded_body`] with the wait between two reads given.
async fn bounded_body_within(
    mut resp: reqwest::Response,
    limit: usize,
    idle: Duration,
) -> Result<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > limit as u64) {
        bail!("registry response exceeds {limit} bytes");
    }
    let mut body = Vec::new();
    while let Some(chunk) = tokio::time::timeout(idle, resp.chunk())
        .await
        .map_err(|_| NoAnswer {
            waited: idle,
            upload: false,
        })?
        .context("reading registry response")?
    {
        if chunk.len() > limit.saturating_sub(body.len()) {
            bail!("registry response exceeds {limit} bytes");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
/// A registry host written as a loopback literal: `localhost`, an address
/// in 127.0.0.0/8, or `::1`. No name is resolved.
fn loopback_registry(url: &reqwest::Url) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// A separate token service must not point into the local network.
/// Treat IPv4-mapped IPv6 addresses just like their IPv4 counterparts.
fn public_realm_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && matches!(b, 18 | 19))
        }
        // Only global unicast, excluding the 6to4 transition prefix.
        IpAddr::V6(v6) => {
            let prefix = v6.segments()[0];
            (0x2000..=0x3fff).contains(&prefix) && prefix != 0x2002
        }
    }
}

/// Installed on a client for one separate token realm with redirects disabled.
/// A direct connection uses exactly the addresses checked here. If reqwest
/// resolves a different name it is the configured proxy, which may be local.
struct RealmResolver(String);

impl reqwest::dns::Resolve for RealmResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let direct = name.as_str().eq_ignore_ascii_case(&self.0);
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if direct && !addresses.iter().all(|a| public_realm_ip(a.ip())) {
                return Err("separate token realm requires a public address".into());
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

const ACCEPT_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json, \
     application/vnd.oci.image.index.v1+json, \
     application/vnd.docker.distribution.manifest.v2+json, \
     application/vnd.docker.distribution.manifest.list.v2+json";

#[derive(Deserialize)]
struct TokenResponse {
    #[serde(default)]
    token: Option<String>,
    #[serde(default, rename = "access_token")]
    access_token: Option<String>,
}

impl HttpTransport {
    fn client_builder(limits: Limits) -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .user_agent("vmlab-oci/1")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(limits.connect)
    }

    pub fn new(host: String, credential: Credential) -> Result<Self> {
        Self::with_limits(host, credential, Limits::DEFAULT)
    }

    fn with_limits(host: String, credential: Credential, limits: Limits) -> Result<Self> {
        let parsed = reqwest::Url::parse(&format!("https://{host}"))?;
        let scheme = if loopback_registry(&parsed) {
            "http"
        } else {
            "https"
        };
        let base = format!("{scheme}://{host}");
        let client = Self::client_builder(limits)
            .build()
            .context("cannot build HTTP client")?;
        Ok(Self {
            host,
            base,
            credential,
            client,
            search_budget: None,
            limits,
            upload_limit: None,
            tokens: tokio::sync::Mutex::new(BTreeMap::new()),
        })
    }

    /// Send blob uploads no faster than `limit` (`oci_upload_limit`).
    pub fn limited(mut self, limit: Option<super::ratelimit::UploadLimit>) -> Self {
        self.upload_limit = limit;
        self
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn body(&self, resp: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
        bounded_body_within(resp, limit, self.limits.idle).await
    }

    /// Credentials go only to the exact registry origin, over HTTPS, or
    /// over plain HTTP when that registry is a loopback host written
    /// literally (`localhost`, 127.0.0.0/8, `::1`): such credentials do
    /// not leave the host. A name that merely resolves to loopback is
    /// not one.
    fn credential_url(&self, url: &reqwest::Url) -> bool {
        let Ok(registry) = reqwest::Url::parse(&self.base) else {
            return false;
        };
        let secure =
            url.scheme() == "https" || (url.scheme() == "http" && loopback_registry(&registry));
        secure
            && url.origin() == registry.origin()
            && url.username().is_empty()
            && url.password().is_none()
    }

    fn challenge_source(&self, url: &reqwest::Url, redirected: bool) -> bool {
        !redirected && self.credential_url(url)
    }

    fn allowed_realm(&self, url: &reqwest::Url) -> bool {
        self.credential_url(url)
            || (url.scheme() == "https" && url.username().is_empty() && url.password().is_none())
    }

    fn apply_auth_policy(&self, req: &mut reqwest::Request, token_realm: bool, redirected: bool) {
        let url = req.url();
        let allowed = if token_realm {
            self.allowed_realm(url)
        } else {
            self.credential_url(url)
        };
        if redirected || !allowed {
            req.headers_mut().remove(reqwest::header::AUTHORIZATION);
        }
    }

    /// Login uses the same challenge and realm restrictions as transfers.
    pub(super) async fn validate_login(&self) -> Result<()> {
        let url = reqwest::Url::parse(&self.url("/v2/"))?;
        anyhow::ensure!(
            self.credential_url(&url),
            "registry login requires HTTPS (plain HTTP only for a loopback registry)"
        );
        let basic = self
            .credential
            .basic_header()
            .ok_or_else(|| anyhow!("missing login credential"))?;
        let (resp, redirected) = self
            .send_request(
                self.client
                    .get(url)
                    .header(reqwest::header::AUTHORIZATION, basic)
                    .build()?,
                false,
            )
            .await?;
        anyhow::ensure!(
            self.challenge_source(resp.url(), redirected),
            "login redirected outside the registry origin"
        );
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            let challenge = resp
                .headers()
                .get(reqwest::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .and_then(auth::parse_bearer_challenge)
                .ok_or_else(|| anyhow!("login failed: registry rejected the credential"))?;
            self.fetch_token(&challenge).await?;
        } else {
            anyhow::ensure!(
                resp.status().is_success(),
                "login failed: registry returned {}",
                resp.status()
            );
        }
        Ok(())
    }

    /// Follow download redirects explicitly, rechecking the destination on
    /// every hop. Token requests cannot redirect to a new endpoint.
    /// No credentials survive a download redirect.
    async fn send_request(
        &self,
        mut req: reqwest::Request,
        token_realm: bool,
    ) -> Result<(reqwest::Response, bool)> {
        for hop in 0..10 {
            self.apply_auth_policy(&mut req, token_realm, hop != 0);
            // A streamed upload's body cannot be cloned. It
            // is a PUT, which is never followed below anyway.
            let saved = req.try_clone();
            let method = req.method().clone();
            let upload = req.body().is_some();
            let waited = if upload {
                self.limits.upload
            } else {
                self.limits.answer
            };
            let client = if token_realm && !self.credential_url(req.url()) {
                self.realm_client(req.url())?
            } else {
                self.client.clone()
            };
            if let Some(budget) = &self.search_budget {
                budget.charge()?;
            }
            let resp = tokio::time::timeout(waited, client.execute(req))
                .await
                .map_err(|_| NoAnswer { waited, upload })??;
            if !resp.status().is_redirection() {
                return Ok((resp, hop != 0));
            }
            anyhow::ensure!(!token_realm, "token realm redirect refused");
            if method != reqwest::Method::GET && method != reqwest::Method::HEAD {
                bail!("registry redirected a non-download request");
            }
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or_else(|| anyhow!("redirect has no Location"))?
                .to_str()?;
            let url = resp.url().join(location)?;
            anyhow::ensure!(
                matches!(url.scheme(), "http" | "https"),
                "invalid redirect scheme"
            );
            req = saved.ok_or_else(|| anyhow!("request cannot be replayed"))?;
            *req.url_mut() = url;
        }
        bail!("too many registry redirects")
    }

    /// Send a request builder factory, performing the 401 Bearer token
    /// flow and a couple of retries on transient (5xx / network) errors.
    /// The factory is called afresh each attempt because request bodies are
    /// not cloneable.
    async fn send_with_auth<F>(&self, scope: &str, make: F) -> Result<reqwest::Response>
    where
        F: Fn() -> reqwest::RequestBuilder,
    {
        // A Bearer challenge gets one replay independent of transient failures.
        let mut refreshed = false;
        let mut attempt = 1;
        loop {
            let mut req = make();
            if let Some(token) = self.tokens.lock().await.get(scope).cloned() {
                req = req.bearer_auth(token);
            } else if let Some(basic) = self.credential.basic_header() {
                req = req.header(reqwest::header::AUTHORIZATION, basic);
            }
            let (resp, redirected) = match self.send_request(req.build()?, false).await {
                Ok(r) => r,
                Err(e) if attempt < MAX_RETRIES && worth_another_try(&e) => {
                    backoff(attempt).await;
                    attempt += 1;
                    continue;
                }
                Err(e) => return Err(e).context("HTTP request failed"),
            };

            if resp.status() == reqwest::StatusCode::UNAUTHORIZED
                && self.challenge_source(resp.url(), redirected)
            {
                if !refreshed
                    && let Some(challenge) = resp
                        .headers()
                        .get(reqwest::header::WWW_AUTHENTICATE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(auth::parse_bearer_challenge)
                {
                    let token = self.fetch_token(&challenge).await?;
                    self.tokens.lock().await.insert(scope.to_string(), token);
                    refreshed = true;
                    continue;
                }
                return Err(Unauthorized).context("registry authentication failed");
            }

            if resp.status().is_server_error() && attempt < MAX_RETRIES {
                backoff(attempt).await;
                attempt += 1;
                continue;
            }
            return Ok(resp);
        }
    }

    /// Literal IPs bypass the resolver. Check them even when using a proxy.
    fn realm_client(&self, realm: &reqwest::Url) -> Result<reqwest::Client> {
        let host = realm.host_str().context("missing token realm host")?;
        let name = host.trim_start_matches('[').trim_end_matches(']');
        ensure!(
            name.trim_end_matches('.') != "localhost"
                && name.parse::<IpAddr>().map_or(true, public_realm_ip),
            "separate token realm requires a public address"
        );
        Ok(Self::client_builder(self.limits)
            .dns_resolver(std::sync::Arc::new(RealmResolver(host.into())))
            .build()?)
    }

    fn token_request(&self, challenge: &BearerChallenge) -> Result<reqwest::Request> {
        // Check before reqwest extracts URL credentials, even for anonymous pulls.
        let realm = reqwest::Url::parse(&challenge.realm)?;
        anyhow::ensure!(
            self.allowed_realm(&realm),
            "token realm must use HTTPS without URL credentials"
        );
        let mut req = self.client.get(realm);
        let mut query = Vec::new();
        if let Some(service) = &challenge.service {
            query.push(("service", service.clone()));
        }
        if let Some(scope) = &challenge.scope {
            query.push(("scope", scope.clone()));
        }
        if !query.is_empty() {
            req = req.query(&query);
        }
        if let Some(basic) = self.credential.basic_header() {
            req = req.header(reqwest::header::AUTHORIZATION, basic);
        }
        Ok(req.build()?)
    }

    async fn fetch_token(&self, challenge: &BearerChallenge) -> Result<String> {
        let (resp, _) = self
            .send_request(self.token_request(challenge)?, true)
            .await
            .context("token request failed")?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(Unauthorized).context("token request failed");
        }
        if !resp.status().is_success() {
            bail!(
                "token endpoint {} returned {}",
                challenge.realm,
                resp.status()
            );
        }
        let body: TokenResponse = serde_json::from_slice(&self.body(resp, MAX_JSON_BODY).await?)
            .context("malformed token response")?;
        body.token
            .or(body.access_token)
            .ok_or_else(|| anyhow!("token response had no token"))
    }

    fn scope(&self, repository: &str, push: bool) -> String {
        let action = if push { "pull,push" } else { "pull" };
        format!("repository:{repository}:{action}")
    }
}

#[async_trait::async_trait]
impl Transport for HttpTransport {
    async fn blob_exists(&self, repository: &str, digest: &str) -> Result<bool> {
        let url = self.url(&format!("/v2/{repository}/blobs/{digest}"));
        let scope = self.scope(repository, false);
        let resp = self
            .send_with_auth(&scope, || self.client.head(&url))
            .await?;
        Ok(resp.status().is_success())
    }

    async fn get_blob(&self, repository: &str, digest: &str) -> Result<Vec<u8>> {
        let url = self.url(&format!("/v2/{repository}/blobs/{digest}"));
        let scope = self.scope(repository, false);
        let resp = self
            .send_with_auth(&scope, || self.client.get(&url))
            .await?;
        if !resp.status().is_success() {
            bail!("GET blob {digest} returned {}", resp.status());
        }
        self.body(resp, MAX_BLOB_BODY).await
    }

    async fn get_blob_bounded(
        &self,
        repository: &str,
        digest: &str,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let url = self.url(&format!("/v2/{repository}/blobs/{digest}"));
        let scope = self.scope(repository, false);
        let resp = self
            .send_with_auth(&scope, || self.client.get(&url))
            .await?;
        if !resp.status().is_success() {
            bail!("GET blob {digest} returned {}", resp.status());
        }
        self.body(resp, limit).await
    }

    async fn get_blob_to_file(
        &self,
        repository: &str,
        digest: &str,
        dest: &Path,
        limit: Option<u64>,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<u64> {
        use futures::StreamExt as _;
        use tokio::io::AsyncWriteExt as _;

        let url = self.url(&format!("/v2/{repository}/blobs/{digest}"));
        let scope = self.scope(repository, false);
        let resp = self
            .send_with_auth(&scope, || self.client.get(&url))
            .await?;
        if !resp.status().is_success() {
            bail!("GET blob {digest} returned {}", resp.status());
        }
        let limit = limit.unwrap_or(MAX_STREAMED_BLOB);
        if resp.content_length().is_some_and(|len| len > limit) {
            bail!("registry blob exceeds {limit} bytes");
        }
        let mut file = crate::staging::create_file(dest)
            .map(tokio::fs::File::from_std)
            .with_context(|| format!("cannot create {}", dest.display()))?;
        let mut hasher = Sha256::new();
        let mut done: u64 = 0;
        let mut stream = resp.bytes_stream();
        let idle = self.limits.idle;
        while let Some(chunk) = tokio::time::timeout(idle, stream.next())
            .await
            .map_err(|_| NoAnswer {
                waited: idle,
                upload: false,
            })?
        {
            let chunk = chunk.with_context(|| format!("reading blob {digest} stream"))?;
            if chunk.len() as u64 > limit.saturating_sub(done) {
                bail!("registry blob exceeds {limit} bytes");
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .with_context(|| format!("cannot write {}", dest.display()))?;
            done += chunk.len() as u64;
            progress(done);
        }
        file.flush()
            .await
            .with_context(|| format!("cannot flush {}", dest.display()))?;
        drop(file);
        let got = format!("sha256:{}", hex::encode(hasher.finalize()));
        if !got.eq_ignore_ascii_case(digest) {
            let _ = tokio::fs::remove_file(dest).await;
            bail!("blob {digest} digest mismatch: got {got} — download corrupt");
        }
        Ok(done)
    }

    async fn put_blob(&self, repository: &str, digest: &str, data: Vec<u8>) -> Result<()> {
        let data = bytes::Bytes::from(data);
        self.upload_blob(repository, digest, data.len() as u64, || {
            match &self.upload_limit {
                Some(limit) => reqwest::Body::wrap_stream(limit.stream(data.clone())),
                None => data.clone().into(),
            }
        })
        .await
    }

    async fn put_blob_file(&self, repository: &str, digest: &str, path: &Path) -> Result<()> {
        use futures::TryStreamExt as _;
        use tokio_util::io::ReaderStream;

        let length = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("cannot stat {}", path.display()))?
            .len();
        self.upload_blob(repository, digest, length, || {
            // Open at offset zero for each auth, network or session retry.
            let pieces = futures::stream::once(tokio::fs::File::open(path.to_owned()))
                .map_ok(|file| ReaderStream::with_capacity(file, super::ratelimit::PIECE))
                .try_flatten();
            match self.upload_limit.clone() {
                Some(limit) => reqwest::Body::wrap_stream(
                    pieces
                        .map_ok(move |piece| limit.stream(piece))
                        .try_flatten(),
                ),
                None => reqwest::Body::wrap_stream(pieces),
            }
        })
        .await
    }

    async fn get_manifest(&self, repository: &str, reference: &str) -> Result<Option<Fetched>> {
        let url = self.url(&format!("/v2/{repository}/manifests/{reference}"));
        let scope = self.scope(repository, false);
        let resp = self
            .send_with_auth(&scope, || {
                self.client
                    .get(&url)
                    .header(reqwest::header::ACCEPT, ACCEPT_MANIFEST)
            })
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            bail!("GET manifest {reference} returned {}", resp.status());
        }
        let media_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(media_types::OCI_MANIFEST)
            .to_string();
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.starts_with('"') && v.ends_with('"') && v.matches('"').count() == 2)
            .map(String::from);
        let body = self.body(resp, MAX_JSON_BODY).await?;
        Ok(Some(Fetched {
            media_type,
            body,
            etag,
        }))
    }

    async fn try_put_manifest(
        &self,
        repository: &str,
        reference: &str,
        media_type: &str,
        body: Vec<u8>,
        condition: WriteCondition<'_>,
    ) -> Result<Option<String>> {
        use reqwest::header::{IF_MATCH, IF_NONE_MATCH};

        let guard = match condition {
            WriteCondition::Unconditional => None,
            WriteCondition::Absent => Some((IF_NONE_MATCH, "*".to_string())),
            WriteCondition::Matches(f) => {
                let validator = f
                    .etag
                    .clone()
                    .unwrap_or_else(|| format!("\"{}\"", digest_of(&f.body)));
                Some((IF_MATCH, validator))
            }
        };
        let url = self.url(&format!("/v2/{repository}/manifests/{reference}"));
        let scope = self.scope(repository, true);
        let resp = self
            .send_with_auth(&scope, || {
                let request = self
                    .client
                    .put(&url)
                    .header(reqwest::header::CONTENT_TYPE, media_type)
                    .body(body.clone());
                match &guard {
                    Some((name, value)) => request.header(name, value),
                    None => request,
                }
            })
            .await?;
        if guard.is_some()
            && matches!(
                resp.status(),
                reqwest::StatusCode::PRECONDITION_FAILED | reqwest::StatusCode::CONFLICT
            )
        {
            return Ok(None);
        }
        if !resp.status().is_success() {
            bail!("PUT manifest {reference} returned {}", resp.status());
        }
        let digest = resp
            .headers()
            .get("Docker-Content-Digest")
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .unwrap_or_else(|| digest_of(&body));
        Ok(Some(digest))
    }

    async fn list_tags(&self, repository: &str) -> Result<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct TagList {
            #[serde(default)]
            tags: Option<Vec<String>>,
        }
        let scope = self.scope(repository, false);
        let mut tags = Vec::new();
        let mut next = Some(self.url(&format!("/v2/{repository}/tags/list?n=1000")));
        let mut pages = 0;
        let mut bytes = 0;
        while let Some(url) = next.take() {
            pages += 1;
            anyhow::ensure!(pages <= MAX_LIST_PAGES, "too many registry list pages");
            let resp = self
                .send_with_auth(&scope, || self.client.get(&url))
                .await?;
            // A repository with nothing published yet 404s — treat as empty.
            // Only the first page can say that: a 404 on a later one is a
            // cursor the registry has lost, and the tags already read are
            // not the whole list.
            if resp.status() == reqwest::StatusCode::NOT_FOUND && pages == 1 {
                return Ok(Vec::new());
            }
            if !resp.status().is_success() {
                bail!("GET tags/list returned {} on page {pages}", resp.status());
            }
            let link = resp
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let body = self.body(resp, MAX_JSON_BODY).await?;
            bytes += body.len();
            anyhow::ensure!(
                bytes <= MAX_LIST_BYTES,
                "registry list exceeds total body limit"
            );
            let parsed: TagList =
                serde_json::from_slice(&body).context("parsing tags/list response")?;
            if let Some(mut t) = parsed.tags {
                tags.append(&mut t);
            }
            // Follow `Link: <...>; rel="next"` pagination.
            next = link.and_then(|l| next_link(&l)).map(|rel| {
                if rel.starts_with("http://") || rel.starts_with("https://") {
                    rel
                } else {
                    self.url(&rel)
                }
            });
        }
        Ok(tags)
    }

    async fn list_catalog(&self) -> Result<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct Catalog {
            #[serde(default)]
            repositories: Option<Vec<String>>,
        }
        let scope = "registry:catalog:*";
        let mut repos = Vec::new();
        let mut next = Some(self.url("/v2/_catalog?n=1000"));
        let mut pages = 0;
        let mut bytes = 0;
        while let Some(url) = next.take() {
            pages += 1;
            anyhow::ensure!(pages <= MAX_LIST_PAGES, "too many registry list pages");
            let resp = self.send_with_auth(scope, || self.client.get(&url)).await?;
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                bail!(
                    "registry {} does not support the catalog endpoint (/v2/_catalog)",
                    self.host
                );
            }
            if !resp.status().is_success() {
                bail!("GET _catalog returned {}", resp.status());
            }
            let link = resp
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let body = self.body(resp, MAX_JSON_BODY).await?;
            bytes += body.len();
            anyhow::ensure!(
                bytes <= MAX_LIST_BYTES,
                "registry list exceeds total body limit"
            );
            let parsed: Catalog =
                serde_json::from_slice(&body).context("parsing _catalog response")?;
            if let Some(mut r) = parsed.repositories {
                repos.append(&mut r);
            }
            next = link.and_then(|l| next_link(&l)).map(|rel| {
                if rel.starts_with("http://") || rel.starts_with("https://") {
                    rel
                } else {
                    self.url(&rel)
                }
            });
        }
        Ok(repos)
    }
}

/// Extract the `rel="next"` URL from an RFC 5988 `Link` header, if present.
fn next_link(header: &str) -> Option<String> {
    for part in header.split(',') {
        if part.contains("rel=\"next\"") || part.contains("rel=next") {
            let start = part.find('<')?;
            let end = part[start..].find('>')? + start;
            return Some(part[start + 1..end].to_string());
        }
    }
    None
}

impl HttpTransport {
    /// Each monolithic PUT needs a fresh body and an explicit Content-Length.
    async fn upload_blob(
        &self,
        repository: &str,
        digest: &str,
        length: u64,
        body: impl Fn() -> reqwest::Body + Sync,
    ) -> Result<()> {
        // An upload session outlives its usefulness: a chunk blob is up to
        // `oci_chunk_size` (512 MiB by default), and GHCR drops the session
        // under a PUT that takes minutes, answering 404 to a location it
        // handed out itself. Every large template failed that way on
        // 2026-09-05 while the small ones went straight up. A dropped session
        // is not a refusal, so start a new one and send the blob again.
        let mut last = String::new();
        for attempt in 1..=BLOB_PUT_ATTEMPTS {
            let location = self.start_upload(repository).await?;
            let scope = self.scope(repository, true);
            let sep = if location.contains('?') { '&' } else { '?' };
            let url = format!("{location}{sep}digest={digest}");
            let resp = self
                .send_with_auth(&scope, || {
                    self.client
                        .put(&url)
                        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                        .header(reqwest::header::CONTENT_LENGTH, length)
                        .body(body())
                })
                .await?;
            let status = resp.status();
            if status.is_success() {
                return Ok(());
            }
            last = status.to_string();
            if !session_lost(status) {
                break;
            }
            tracing::debug!(%digest, %status, attempt, "upload session lost; restarting it");
            backoff(attempt).await;
        }
        bail!("PUT blob {digest} returned {last}");
    }

    /// POST `/v2/<repo>/blobs/uploads/` and return the upload location URL.
    async fn start_upload(&self, repository: &str) -> Result<String> {
        let url = self.url(&format!("/v2/{repository}/blobs/uploads/"));
        let scope = self.scope(repository, true);
        let resp = self
            .send_with_auth(&scope, || self.client.post(&url))
            .await?;
        if !resp.status().is_success() {
            bail!("starting blob upload returned {}", resp.status());
        }
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| anyhow!("blob upload response had no Location header"))?;
        // Location may be relative to the registry host.
        if location.starts_with("http://") || location.starts_with("https://") {
            Ok(location.to_string())
        } else {
            Ok(self.url(location))
        }
    }
}

fn is_transient(e: &reqwest::Error) -> bool {
    e.is_timeout() || e.is_connect() || e.is_request()
}

/// A failed send that a second attempt can cure: a network error, or a
/// silence on a request that had no body to send again.
fn worth_another_try(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>().is_some_and(is_transient)
        || e.downcast_ref::<NoAnswer>().is_some_and(|n| !n.upload)
}

/// How many times a blob PUT restarts its upload session before giving up.
const BLOB_PUT_ATTEMPTS: u32 = 3;

/// Whether a failed blob PUT means the upload session went away rather than
/// the registry refusing the blob: 404 on a location the registry itself
/// handed out. Anything else (401 after the auth retry, 413, 400) is a
/// refusal that a new session cannot change, and 5xx is already retried
/// against the same session by `send_with_auth`.
fn session_lost(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::NOT_FOUND
}

async fn backoff(attempt: u32) {
    let ms = 100u64 * 2u64.pow(attempt.saturating_sub(1));
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oci::chunking;
    use crate::template::META_FILE;
    use std::collections::HashMap;
    use std::sync::Mutex;

    async fn reply_once(listener: &tokio::net::TcpListener, reply: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
        socket.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8(head).unwrap()
    }

    async fn http_once(reply: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { reply_once(&listener, &reply).await });
        (url, task)
    }

    #[tokio::test]
    async fn bearer_retry_survives_two_transient_failures() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // The server drops each socket after one reply. Without `Connection: close`
        // the client may reuse that socket from its pool and lose the request.
        let server = tokio::spawn(async move {
            let transient =
                "HTTP/1.1 503 Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
            for _ in 0..2 {
                reply_once(&listener, transient).await;
            }
            let challenge = format!(
                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer realm=\"http://{addr}/token\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            );
            reply_once(&listener, &challenge).await;
            let token = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 14\r\n\r\n{\"token\":\"ok\"}";
            assert!(
                reply_once(&listener, token)
                    .await
                    .starts_with("GET /token ")
            );
            let success = "HTTP/1.1 202 Accepted\r\nLocation: /upload\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
            let head = reply_once(&listener, success).await.to_ascii_lowercase();
            assert!(head.contains("\r\nauthorization: bearer ok\r\n"));
        });
        let transport = HttpTransport::new(addr.to_string(), Credential::Anonymous).unwrap();
        transport.start_upload("acme/base").await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn registry_and_token_service_refusals_are_typed() {
        let reply = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n";
        for token_service in [false, true] {
            let (url, _) = http_once(reply.into()).await;
            let host = url.trim_start_matches("http://");
            let transport = HttpTransport::new(host.into(), Credential::Anonymous).unwrap();
            let error = if token_service {
                let challenge = BearerChallenge {
                    realm: url,
                    ..Default::default()
                };
                transport.fetch_token(&challenge).await.unwrap_err()
            } else {
                transport.start_upload("acme/base").await.unwrap_err()
            };
            assert!(error.is::<Unauthorized>());
        }
    }

    #[tokio::test]
    async fn catalog_search_rejects_too_many_matching_repositories() {
        let repositories: Vec<_> = (0..129).map(|i| format!("acme/image{i}")).collect();
        let body = serde_json::json!({"repositories": repositories}).to_string();
        let (url, request) = http_once(format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let namespace = format!("{}/acme", url.trim_start_matches("http://"));
        let error = crate::template::catalog::search_catalog(None, namespace, None, false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("128 matching repositories"));
        assert!(request.await.unwrap().starts_with("GET /v2/_catalog"));
    }

    #[tokio::test]
    async fn catalog_resolution_charges_each_redirect_against_the_shared_budget() {
        let budget = SearchBudget::default();
        for _ in 1..SearchBudget::LIMIT {
            budget.charge().unwrap();
        }
        budget.check().unwrap();
        let (url, request) =
            http_once("HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n".into())
                .await;
        let repo = format!("{}/acme/image", url.trim_start_matches("http://"));
        let registry = Registry::for_search(&repo, budget.clone()).unwrap();
        let error = registry.list_tags().await.unwrap_err();
        assert!(format!("{error:#}").contains("catalog request budget exceeded"));
        assert!(budget.check().is_err());
        assert!(
            request
                .await
                .unwrap()
                .starts_with("GET /v2/acme/image/tags/")
        );
    }

    fn private_transport(host: &str) -> HttpTransport {
        HttpTransport::new(
            host.into(),
            Credential::Basic {
                username: "test".into(),
                password: "not-a-real-secret".into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn credentials_require_https_and_exact_registry_origin() {
        let transport = private_transport("registry.example");
        for url in [
            "http://registry.example/token",
            "https://evil.example/token",
            "https://registry.example.evil/token",
            "https://registry.example:444/token",
            "https://user@registry.example/token",
        ] {
            assert!(!transport.credential_url(&url.parse().unwrap()), "{url}");
        }
        assert!(transport.credential_url(&"https://registry.example/token".parse().unwrap()));
    }

    #[test]
    fn docker_hub_https_challenge_delegates_credentials_only_to_its_realm() {
        let transport = private_transport("registry-1.docker.io");
        let source = "https://registry-1.docker.io/v2/library/alpine/manifests/latest"
            .parse()
            .unwrap();
        let challenge = BearerChallenge {
            realm: "https://auth.docker.io/token".into(),
            service: Some("registry.docker.io".into()),
            scope: Some("repository:library/alpine:pull".into()),
        };
        let trusted = transport.challenge_source(&source, false);
        assert!(trusted);
        let request = transport.token_request(&challenge).unwrap();
        assert_eq!(
            request
                .headers()
                .get(reqwest::header::AUTHORIZATION)
                .unwrap(),
            transport.credential.basic_header().unwrap().as_str()
        );
        assert_eq!(request.url().host_str(), Some("auth.docker.io"));
        assert!(request.url().query().unwrap().contains("scope=repository"));

        // Link and upload Location requests do not get realm delegation.
        let mut ordinary = transport
            .client
            .get(&challenge.realm)
            .header(
                reqwest::header::AUTHORIZATION,
                transport.credential.basic_header().unwrap(),
            )
            .build()
            .unwrap();
        transport.apply_auth_policy(&mut ordinary, false, false);
        assert!(
            !ordinary
                .headers()
                .contains_key(reqwest::header::AUTHORIZATION)
        );
    }

    #[test]
    fn insecure_foreign_or_redirected_challenges_cannot_delegate_credentials() {
        let transport = private_transport("registry-1.docker.io");
        let challenge = BearerChallenge {
            realm: "https://auth.docker.io/token".into(),
            service: None,
            scope: None,
        };
        for (source, redirected) in [
            ("https://registry-1.docker.io/v2/", true),
            ("https://foreign.example/v2/", false),
            ("http://registry-1.docker.io/v2/", false),
        ] {
            let trusted = transport.challenge_source(&source.parse().unwrap(), redirected);
            assert!(!trusted);
        }
        let insecure = BearerChallenge {
            realm: "http://auth.docker.io/token".into(),
            service: None,
            scope: None,
        };
        assert!(transport.token_request(&insecure).is_err());

        for target in [
            "https://auth.docker.io/redirected",
            "https://other.example/token",
            "http://auth.docker.io/token",
        ] {
            let mut request = transport.token_request(&challenge).unwrap();
            *request.url_mut() = target.parse().unwrap();
            transport.apply_auth_policy(&mut request, true, true);
            assert!(
                !request
                    .headers()
                    .contains_key(reqwest::header::AUTHORIZATION)
            );
        }
    }

    #[test]
    fn plain_http_credentials_only_for_a_literal_loopback_registry() {
        for host in [
            "localhost:5000",
            "127.0.0.1:5000",
            "127.8.9.10:5000",
            "[::1]:5000",
        ] {
            let transport = private_transport(host);
            assert!(transport.base.starts_with("http://"), "{host}");
            let url = format!("http://{host}/v2/").parse().unwrap();
            assert!(transport.credential_url(&url), "{host}");
            // Same loopback host, another port or user info: not the registry.
            let other = transport.base.replace(":5000", ":5001");
            assert!(!transport.credential_url(&format!("{other}/v2/").parse().unwrap()));
            let userinfo = transport.base.replace("http://", "http://user@");
            assert!(!transport.credential_url(&userinfo.parse().unwrap()));
        }
        // Names that only resolve to loopback, and loopback-looking
        // non-literals, stay HTTPS-only: nothing is resolved.
        for host in [
            "registry.example:5000",
            "localtest.me:5000",
            "127.0.0.1.nip.io:5000",
            "localhost.localdomain:5000",
            "[::ffff:127.0.0.1]:5000",
        ] {
            let transport = private_transport(host);
            assert!(transport.base.starts_with("https://"), "{host}");
            let url = transport.base.replace("https://", "http://");
            assert!(
                !transport.credential_url(&format!("{url}/v2/").parse().unwrap()),
                "{host}"
            );
        }
    }

    #[tokio::test]
    async fn login_to_a_loopback_http_registry_sends_the_credential() {
        let (url, captured) =
            http_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".into()).await;
        let transport = private_transport(url.trim_start_matches("http://"));
        transport.validate_login().await.unwrap();
        let head = captured.await.unwrap().to_lowercase();
        assert!(head.starts_with("get /v2/ "), "{head}");
        assert!(head.contains("authorization: basic "), "{head}");
    }

    #[tokio::test]
    async fn loopback_login_refuses_a_plain_http_realm_on_another_origin() {
        let (url, _captured) = http_once(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer \
             realm=\"http://127.0.0.1:1/token\"\r\nContent-Length: 0\r\n\r\n"
                .into(),
        )
        .await;
        let transport = private_transport(url.trim_start_matches("http://"));
        assert!(
            transport
                .validate_login()
                .await
                .unwrap_err()
                .to_string()
                .contains("token realm must use HTTPS")
        );
    }

    #[tokio::test]
    async fn credentials_are_stripped_on_http_and_redirects() {
        let (destination, captured) =
            http_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".into()).await;
        let (source, first) = http_once(format!(
            "HTTP/1.1 302 Found\r\nLocation: {destination}/blob\r\nContent-Length: 0\r\n\r\n"
        ))
        .await;
        let transport = private_transport("registry.example");
        let req = transport
            .client
            .get(source)
            .bearer_auth("test-token")
            .build()
            .unwrap();
        assert_eq!(
            bounded_body(transport.send_request(req, false).await.unwrap().0, 2)
                .await
                .unwrap(),
            b"ok"
        );
        assert!(
            !first
                .await
                .unwrap()
                .to_lowercase()
                .contains("authorization:")
        );
        assert!(
            !captured
                .await
                .unwrap()
                .to_lowercase()
                .contains("authorization:")
        );
    }

    #[test]
    fn separate_https_realms_receive_basic_only_for_signed_in_requests() {
        for (host, realm) in [
            ("registry.gitlab.com", "https://gitlab.com/jwt/auth"),
            ("registry.example", "https://auth.example:8443/token"),
            ("registry.example", "https://registry.example:444/token"),
            ("registry.example", "https://auth.docker.io/token"),
        ] {
            let challenge = BearerChallenge {
                realm: realm.into(),
                ..Default::default()
            };
            for transport in [
                HttpTransport::new(host.into(), Credential::Anonymous).unwrap(),
                private_transport(host),
            ] {
                let mut request = transport.token_request(&challenge).unwrap();
                transport.apply_auth_policy(&mut request, true, false);
                assert_eq!(request.url().as_str(), realm);
                let auth = request.headers().get(reqwest::header::AUTHORIZATION);
                let expected = transport.credential.basic_header();
                assert!(auth.map(|v| v.as_bytes()) == expected.as_deref().map(str::as_bytes));
            }
        }
    }

    #[test]
    fn anonymous_token_requests_require_https_or_same_origin_loopback() {
        let transport =
            HttpTransport::new("registry.example".into(), Credential::Anonymous).unwrap();
        for realm in [
            "http://registry.example/token",
            "https://user@registry.example/token",
            "http://169.254.169.254/token",
        ] {
            let challenge = BearerChallenge {
                realm: realm.into(),
                ..Default::default()
            };
            assert!(transport.token_request(&challenge).is_err(), "{realm}");
        }
    }

    #[tokio::test]
    async fn separate_token_realm_uses_https_proxy_without_local_dns() {
        // Isolate proxy settings from concurrently running tests.
        const CHILD: &str = "VMLAB_TEST_REALM_PROXY";
        if std::env::var_os(CHILD).is_some() {
            let transport = private_transport("registry.example");
            let challenge = BearerChallenge {
                realm: "https://auth.invalid/token".into(),
                ..Default::default()
            };
            // The fixture rejects the tunnel before TLS begins.
            assert!(transport.fetch_token(&challenge).await.is_err());
            return;
        }
        let (proxy, captured) =
            http_once("HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n".into()).await;
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("oci::client::tests::separate_token_realm_uses_https_proxy_without_local_dns")
            .env(CHILD, "1")
            .env("HTTPS_PROXY", &proxy)
            .env("https_proxy", &proxy)
            .env("NO_PROXY", "localhost")
            .env("no_proxy", "localhost")
            .output()
            .await
            .unwrap();
        assert!(output.status.success());
        let head = tokio::time::timeout(Duration::from_secs(5), captured)
            .await
            .expect("token request did not reach the proxy")
            .unwrap();
        assert!(head.starts_with("CONNECT auth.invalid:443 "));
        assert!(!head.to_lowercase().contains("authorization:"));
    }

    #[tokio::test]
    async fn direct_realm_resolver_rejects_local_dns_answers() {
        use reqwest::dns::Resolve;

        let resolver = RealmResolver("localhost".into());
        let result = resolver.resolve("localhost".parse().unwrap()).await;
        assert!(result.is_err_and(|err| err.to_string().contains("public address")));
    }

    #[tokio::test]
    async fn separate_token_realms_reject_local_addresses_before_connecting() {
        let transport =
            HttpTransport::new("registry.example".into(), Credential::Anonymous).unwrap();
        for host in [
            "localhost",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[fe80::1]",
            "[fd00::1]",
        ] {
            let challenge = BearerChallenge {
                realm: format!("https://{host}/token"),
                ..Default::default()
            };
            let err = transport.fetch_token(&challenge).await.unwrap_err();
            assert!(err.root_cause().to_string().contains("public address"));
        }
        for host in ["1.1.1.1", "[2606:4700:4700::1111]"] {
            let url = format!("https://{host}/token").parse().unwrap();
            transport.realm_client(&url).unwrap();
        }
    }

    #[tokio::test]
    async fn foreign_and_redirected_challenges_leave_registry_tokens_alone() {
        for redirected in [false, true] {
            let (realm, capture) =
                http_once("HTTP/1.1 200 OK\r\nContent-Length: 14\r\n\r\n{\"token\":\"ok\"}".into())
                    .await;
            let (foreign, _) = http_once(format!(
                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer realm=\"{realm}\"\r\n\
                 Content-Length: 0\r\n\r\n"
            ))
            .await;
            let (registry, _) = http_once(format!(
                "HTTP/1.1 302 Found\r\nLocation: {foreign}\r\nContent-Length: 0\r\n\r\n"
            ))
            .await;
            let host = registry.trim_start_matches("http://");
            let transport = HttpTransport::new(host.into(), Credential::Anonymous).unwrap();
            let target = if redirected { registry } else { foreign };
            let response = transport
                .send_with_auth("scope", || transport.client.get(&target))
                .await
                .unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
            assert!(transport.tokens.lock().await.is_empty());
            assert!(!capture.is_finished());
            capture.abort();
        }
    }

    #[tokio::test]
    async fn token_requests_refuse_redirects() {
        let (registry, _) = http_once(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n"
                .into(),
        )
        .await;
        let transport = private_transport(registry.trim_start_matches("http://"));
        let challenge = BearerChallenge {
            realm: registry,
            ..Default::default()
        };
        let err = transport.fetch_token(&challenge).await.unwrap_err();
        assert!(err.root_cause().to_string().contains("redirect refused"));
    }

    #[tokio::test]
    async fn registry_body_caps_cover_declared_and_chunked_lengths() {
        for response in [
            "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n1234",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n12\r\n2\r\n34\r\n0\r\n\r\n",
        ] {
            let (url, task) = http_once(response.into()).await;
            let resp = reqwest::get(url).await.unwrap();
            assert!(bounded_body(resp, 3).await.is_err());
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn template_chunks_stop_at_the_declared_size() {
        // The oversized replies never finish. Waiting for EOF would yield
        // a transport error instead of the size refusal.
        for (reply, expected) in [
            ("Content-Length: 4\r\n\r\n", "exceeds 3 bytes"),
            (
                "Transfer-Encoding: chunked\r\n\r\n4\r\n1234\r\n",
                "exceeds 3 bytes",
            ),
            ("Content-Length: 2\r\n\r\n12", "manifest states 3"),
        ] {
            let (url, task) = http_once(format!("HTTP/1.1 200 OK\r\n{reply}")).await;
            let host = url.trim_start_matches("http://");
            let transport = HttpTransport::new(host.into(), Credential::Anonymous).unwrap();
            let registry = Registry::with_transport(
                Reference::parse(&format!("{host}/acme/base:1")).unwrap(),
                Box::new(transport),
            );
            let chunks = Chunks {
                layers: vec![Descriptor::new("chunk", digest_of(b"12"), 3)],
                sizes: vec![10],
            };
            let dir = tempfile::tempdir().unwrap();
            let mut progress = |_| {};
            let mut download = Download::new(1, 3, &mut progress);
            let err = registry
                .download_layers("acme/base", &chunks, dir.path(), &mut download)
                .await
                .unwrap_err();
            assert!(format!("{err:#}").contains(expected), "{err:#}");
            assert_eq!(download.chunk, 0);
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
            task.await.unwrap();
        }
    }

    /// An in-memory fake registry: blobs keyed by digest, manifests keyed
    /// by reference (tag or digest), all per-repository.
    #[derive(Default)]
    struct FakeRegistry {
        blobs: Mutex<HashMap<String, Vec<u8>>>,
        manifests: Mutex<HashMap<String, (String, Vec<u8>)>>,
        /// Every blob digest PUT, in order — what a push uploaded.
        puts: Mutex<Vec<String>>,
        /// Every blob digest asked for with GET, in order.
        gets: Mutex<Vec<String>>,
    }

    fn key(repo: &str, id: &str) -> String {
        format!("{repo}@{id}")
    }

    #[async_trait::async_trait]
    impl Transport for FakeRegistry {
        async fn blob_exists(&self, repo: &str, digest: &str) -> Result<bool> {
            Ok(self.blobs.lock().unwrap().contains_key(&key(repo, digest)))
        }
        async fn get_blob(&self, repo: &str, digest: &str) -> Result<Vec<u8>> {
            self.gets.lock().unwrap().push(digest.to_string());
            self.blobs
                .lock()
                .unwrap()
                .get(&key(repo, digest))
                .cloned()
                .ok_or_else(|| anyhow!("no blob {digest}"))
        }
        async fn put_blob(&self, repo: &str, digest: &str, data: Vec<u8>) -> Result<()> {
            // verify the digest like a real registry does
            let got = digest_of(&data);
            assert_eq!(got, digest, "fake registry: digest mismatch on put");
            self.puts.lock().unwrap().push(digest.to_string());
            self.blobs.lock().unwrap().insert(key(repo, digest), data);
            Ok(())
        }
        async fn put_blob_file(&self, repo: &str, digest: &str, path: &Path) -> Result<()> {
            let data = std::fs::read(path)?;
            self.put_blob(repo, digest, data).await
        }
        async fn get_manifest(&self, repo: &str, reference: &str) -> Result<Option<Fetched>> {
            Ok(self
                .manifests
                .lock()
                .unwrap()
                .get(&key(repo, reference))
                .map(|(mt, b)| Fetched {
                    etag: None,
                    media_type: mt.clone(),
                    body: b.clone(),
                }))
        }
        async fn try_put_manifest(
            &self,
            repo: &str,
            reference: &str,
            media_type: &str,
            body: Vec<u8>,
            condition: WriteCondition<'_>,
        ) -> Result<Option<String>> {
            let mut manifests = self.manifests.lock().unwrap();
            let current = manifests.get(&key(repo, reference));
            let matches = match condition {
                WriteCondition::Unconditional => true,
                WriteCondition::Absent => current.is_none(),
                WriteCondition::Matches(f) => current.is_some_and(|(_, b)| *b == f.body),
            };
            if !matches {
                return Ok(None);
            }
            let digest = digest_of(&body);
            manifests.insert(key(repo, &digest), (media_type.to_string(), body.clone()));
            manifests.insert(key(repo, reference), (media_type.to_string(), body));
            Ok(Some(digest))
        }
        async fn list_tags(&self, repo: &str) -> Result<Vec<String>> {
            let prefix = format!("{repo}@");
            let mut tags: Vec<String> = self
                .manifests
                .lock()
                .unwrap()
                .keys()
                .filter_map(|k| k.strip_prefix(&prefix))
                .filter(|id| !id.starts_with("sha256:"))
                .map(String::from)
                .collect();
            tags.sort();
            tags.dedup();
            Ok(tags)
        }
        async fn list_catalog(&self) -> Result<Vec<String>> {
            let mut repos: Vec<String> = self
                .manifests
                .lock()
                .unwrap()
                .keys()
                .filter_map(|k| k.rsplit_once('@').map(|(repo, _)| repo.to_string()))
                .collect();
            repos.sort();
            repos.dedup();
            Ok(repos)
        }
    }

    fn meta(arch: &str) -> TemplateMeta {
        TemplateMeta {
            name: "alpine".into(),
            arch: arch.into(),
            version: "3.20".into(),
            profile: Some("linux".into()),
            cpus: Some(2),
            memory: Some(4 << 30),
            disk: Some(20 << 30),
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
            created: "2026-06-12T00:00:00Z".parse().unwrap(),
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

    /// Stage a fake template dir with a disk and metadata.
    fn make_template(dir: &Path, m: &TemplateMeta, disk_bytes: &[u8]) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(DISK_FILE), disk_bytes).unwrap();
        m.write_to(&dir.join(META_FILE)).unwrap();
    }

    fn registry_with_fake(reference: &str, fake: std::sync::Arc<FakeRegistry>) -> Registry {
        struct Shared(std::sync::Arc<FakeRegistry>);
        #[async_trait::async_trait]
        impl Transport for Shared {
            async fn blob_exists(&self, r: &str, d: &str) -> Result<bool> {
                self.0.blob_exists(r, d).await
            }
            async fn get_blob(&self, r: &str, d: &str) -> Result<Vec<u8>> {
                self.0.get_blob(r, d).await
            }
            async fn put_blob(&self, r: &str, d: &str, data: Vec<u8>) -> Result<()> {
                self.0.put_blob(r, d, data).await
            }
            async fn put_blob_file(&self, r: &str, d: &str, p: &Path) -> Result<()> {
                self.0.put_blob_file(r, d, p).await
            }
            async fn get_manifest(&self, r: &str, rf: &str) -> Result<Option<Fetched>> {
                self.0.get_manifest(r, rf).await
            }
            async fn try_put_manifest(
                &self,
                r: &str,
                rf: &str,
                mt: &str,
                b: Vec<u8>,
                condition: WriteCondition<'_>,
            ) -> Result<Option<String>> {
                self.0.try_put_manifest(r, rf, mt, b, condition).await
            }
            async fn list_tags(&self, r: &str) -> Result<Vec<String>> {
                self.0.list_tags(r).await
            }
            async fn list_catalog(&self) -> Result<Vec<String>> {
                self.0.list_catalog().await
            }
        }
        Registry::with_transport(Reference::parse(reference).unwrap(), Box::new(Shared(fake)))
    }

    const LATEST: MovingTag = MovingTag {
        name: "latest",
        allow_arch_removal: false,
    };
    const PRERELEASE: MovingTag = MovingTag {
        name: "latest-prerelease",
        allow_arch_removal: false,
    };

    /// Push a tiny `arch` build of `name@version` to `repo`, moving `alias`.
    async fn push_version(
        fake: &std::sync::Arc<FakeRegistry>,
        repo: &str,
        arch: &str,
        version: &str,
        alias: Option<MovingTag>,
    ) -> PushReport {
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let mut m = meta(arch);
        m.version = version.into();
        make_template(&tdir, &m, b"disk");
        registry_with_fake(&format!("{repo}:{version}"), fake.clone())
            .push(&tdir, 1024, arch, &work.path().join("push"), None, alias)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn partial_push_keeps_latest_for_x86_64() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let repo = "registry.test/owner/alpine";
        push_version(&fake, repo, "x86_64", "3.1", Some(LATEST)).await;
        let report = push_version(&fake, repo, "aarch64", "3.2", Some(LATEST)).await;
        let manifest = arch_manifest(&fake, "latest").await;
        assert_eq!(config_json(&fake, &manifest).await["version"], "3.1");
        let log = report.lines().join("\n");
        assert!(log.contains("kept latest unchanged"));
        assert!(log.contains("x86_64"));
        let pin = registry_with_fake("registry.test/owner/alpine:3", fake.clone());
        assert_eq!(pin.pull_tag().await, "3.1");
        assert_eq!(pin.tag_version("3.2").await.unwrap().1, ["aarch64"]);

        push_version(&fake, repo, "x86_64", "3.2", Some(LATEST)).await;
        let (version, arches) = pin.tag_version("latest").await.unwrap();
        assert_eq!(version, "3.2");
        assert_eq!(arches, ["aarch64", "x86_64"]);
        assert_eq!(pin.pull_tag().await, "3.2");
    }

    #[tokio::test]
    async fn moving_tags_require_explicit_arch_removal() {
        for alias in [LATEST, PRERELEASE] {
            let fake = std::sync::Arc::new(FakeRegistry::default());
            let repo = "registry.test/owner/alpine";
            let reg = registry_with_fake(repo, fake.clone());
            for version in ["1", "2"] {
                push_version(&fake, repo, "x86_64", version, Some(alias)).await;
                let (current, arches) = reg.tag_version(alias.name).await.unwrap();
                assert_eq!(current, version);
                assert_eq!(arches, ["x86_64"]);
            }
            push_version(&fake, repo, "aarch64", "2", Some(alias)).await;
            push_version(&fake, repo, "x86_64", "3", Some(alias)).await;
            let (current, arches) = reg.tag_version(alias.name).await.unwrap();
            assert_eq!(current, "2");
            assert_eq!(arches, ["x86_64", "aarch64"]);

            let removal = MovingTag {
                allow_arch_removal: true,
                ..alias
            };
            push_version(&fake, repo, "x86_64", "3", Some(removal)).await;
            let (current, arches) = reg.tag_version(alias.name).await.unwrap();
            assert_eq!(current, "3");
            assert_eq!(arches, ["x86_64"]);
        }
    }

    /// The ubuntu-24.04 shape: date-scheme tags from a retired per-arch
    /// scheme sorting above the multi-arch `<declared>.<N>` that `latest` names.
    async fn stale_scheme_repo() -> std::sync::Arc<FakeRegistry> {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let repo = "ghcr.io/owner/ubuntu";
        for v in ["24.04.20260518", "24.04.20260519", "24.04.20260520"] {
            push_version(&fake, repo, "aarch64", v, Some(LATEST)).await;
        }
        push_version(&fake, repo, "riscv64", "24.04.20260520", Some(LATEST)).await;
        for arch in ["x86_64", "aarch64", "riscv64"] {
            push_version(&fake, repo, arch, "24.04.4.2", Some(LATEST)).await;
        }
        push_version(&fake, repo, "x86_64", "24.04.4.3", Some(PRERELEASE)).await;
        fake
    }

    #[tokio::test]
    async fn tag_version_names_latests_version_and_arches() {
        let fake = stale_scheme_repo().await;
        let reg = registry_with_fake("ghcr.io/owner/ubuntu", fake);
        let (version, mut arches) = reg.tag_version("latest").await.unwrap();
        arches.sort();
        assert_eq!(version, "24.04.4.2");
        assert_eq!(arches, ["aarch64", "riscv64", "x86_64"]);
        // A concrete tag reads the same way.
        let (version, arches) = reg.tag_version("24.04.20260520").await.unwrap();
        assert_eq!(version, "24.04.20260520");
        assert_eq!(arches, ["aarch64", "riscv64"]);
    }

    #[tokio::test]
    async fn pull_tag_follows_latest_over_higher_stale_tags() {
        let fake = stale_scheme_repo().await;
        let pull_tag = |r: &str| {
            let reg = registry_with_fake(&format!("ghcr.io/owner/ubuntu:{r}"), fake.clone());
            async move { reg.pull_tag().await }
        };
        assert_eq!(pull_tag("24.04").await, "24.04.4.2");
        assert_eq!(pull_tag("24.04.4").await, "24.04.4.2");
        assert_eq!(pull_tag("24.04.4.3").await, "24.04.4.3");
        assert_eq!(pull_tag("24.04.20260519").await, "24.04.20260519");
        assert_eq!(pull_tag("latest").await, "latest");
        assert_eq!(pull_tag("latest-prerelease").await, "latest-prerelease");
        // Nothing matches: the tag as written, for the pull to report.
        assert_eq!(pull_tag("22.04").await, "22.04");
    }

    #[tokio::test]
    async fn pull_tag_without_latest_keeps_the_counter_rule() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let repo = "ghcr.io/owner/win";
        for v in ["26100.1742.0", "26100.1742.3", "26100.1742.10"] {
            push_version(&fake, repo, "x86_64", v, None).await;
        }
        let reg = registry_with_fake(&format!("{repo}:26100.1742"), fake);
        assert_eq!(reg.pull_tag().await, "26100.1742.10");
    }

    #[tokio::test]
    async fn pull_checks_the_index_entry_and_config_blob_digests() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        push_variants(&fake, work.path()).await;
        let reg = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone());

        let repo = "owner/alpine";
        let top = fake.get_manifest(repo, "3.20").await.unwrap().unwrap();
        let ManifestOrIndex::Index(index) = parse_manifest_or_index(&top.body).unwrap() else {
            panic!("expected an index");
        };
        let digest = &index.resolve(None).unwrap().digest;
        let manifest = arch_manifest(&fake, "3.20").await;
        // Trailing whitespace changes the digest but leaves the JSON valid.
        {
            let mut manifests = fake.manifests.lock().unwrap();
            let (_, body) = manifests.get_mut(&key(repo, digest)).unwrap();
            body.push(b' ');
        }
        let err = reg.resolve_manifest_meta(None).await.unwrap_err();
        let expected = format!("manifest {digest} digest mismatch");
        assert!(err.to_string().contains(&expected), "{err:#}");

        {
            let mut manifests = fake.manifests.lock().unwrap();
            let (_, body) = manifests.get_mut(&key(repo, digest)).unwrap();
            body.pop();
        }
        let digest = &manifest.config.digest;
        fake.blobs
            .lock()
            .unwrap()
            .get_mut(&key(repo, digest))
            .unwrap()
            .push(b' ');
        let err = reg.resolve_manifest_meta(None).await.unwrap_err();
        let expected = format!("config blob {digest} digest mismatch");
        assert!(err.to_string().contains(&expected), "{err:#}");
    }

    #[tokio::test]
    async fn push_pull_round_trip() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();

        // create a ~5 MiB disk
        let disk: Vec<u8> = (0..(5u32 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        let tdir = work.path().join("tmpl");
        let m = meta("x86_64");
        make_template(&tdir, &m, &disk);

        let reg = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone());
        reg.push(
            &tdir,
            1024 * 1024,
            "x86_64",
            &work.path().join("push"),
            Some("https://github.com/owner/repo"),
            Some(LATEST),
        )
        .await
        .unwrap();

        // the moving `latest` tag points at the same index as the version tag.
        let ver_idx = fake.get_manifest("owner/alpine", "3.20").await.unwrap();
        let latest_idx = fake.get_manifest("owner/alpine", "latest").await.unwrap();
        assert_eq!(
            ver_idx.map(|f| f.body),
            latest_idx.map(|f| f.body),
            "latest should mirror the version index"
        );

        // the source-repo annotation is stamped on the tag's index (what a
        // registry reads to connect the package to its repo).
        let index_raw = fake
            .get_manifest("owner/alpine", "3.20")
            .await
            .unwrap()
            .unwrap();
        let index: ImageIndex = serde_json::from_slice(&index_raw.body).unwrap();
        assert_eq!(
            index
                .annotations
                .as_ref()
                .and_then(|a| a.get("org.opencontainers.image.source"))
                .map(String::as_str),
            Some("https://github.com/owner/repo")
        );

        // pull into a store; work_dir lives under the store root so the
        // install rename stays on one filesystem.
        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let pull_work = store_root.join(".oci-pull");
        let reg2 = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone());
        let pulled = reg2
            .pull(Some("x86_64"), &store, &pull_work, false)
            .await
            .unwrap();

        assert_eq!(pulled.arch, "x86_64");
        assert_eq!(pulled.name, "alpine");
        assert_eq!(pulled.origin.as_deref(), Some("ghcr.io/owner/alpine:3.20"));
        // disk reassembled identically
        let resolved = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap();
        assert_eq!(std::fs::read(&resolved.disk_path).unwrap(), disk);
    }

    /// A pull with `overwrite` hands the version it would replace to the
    /// store's replace guard, and a refusal — a clone is backed by the
    /// version — leaves the held disk as it was (review templates-registry
    /// F2).
    #[tokio::test]
    async fn an_overwriting_pull_is_refused_while_a_clone_is_backed_by_the_version() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let reference = "ghcr.io/owner/alpine:3.20";
        let m = meta("x86_64");
        let push = |disk: &'static [u8], n: u32| {
            let tdir = work.path().join(format!("tmpl{n}"));
            let push_work = work.path().join(format!("push{n}"));
            let (fake, m) = (fake.clone(), m.clone());
            async move {
                make_template(&tdir, &m, disk);
                registry_with_fake(reference, fake)
                    .push(&tdir, 1024, "x86_64", &push_work, None, None)
                    .await
                    .unwrap();
            }
        };
        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let reg = registry_with_fake(reference, fake.clone());

        push(b"first disk", 1).await;
        reg.pull(Some("x86_64"), &store, &store_root.join(".p1"), false)
            .await
            .unwrap();
        let held = store.resolve_version(&m.arch, &m.name, None).unwrap();
        assert_eq!(std::fs::read(&held.disk_path).unwrap(), b"first disk");

        // The tag now carries another disk, and a clone leans on the held one.
        push(b"second disk", 2).await;
        let guarded = store.clone().refusing_replace({
            let disk = held.disk_path.clone();
            move |doomed| {
                doomed
                    .contains(&disk)
                    .then(|| "the clone of machine corp/dc01 is backed by it".to_string())
            }
        });
        let err = reg
            .pull(Some("x86_64"), &guarded, &store_root.join(".p2"), true)
            .await
            .expect_err("the clone of corp/dc01 is backed by the version");
        let text = format!("{err:#}");
        assert!(text.contains("refusing to replace"), "{text}");
        assert!(text.contains("corp/dc01"), "{text}");
        assert_eq!(std::fs::read(&held.disk_path).unwrap(), b"first disk");

        // With no clone backed by it, the same pull replaces the version.
        let free = store.clone().refusing_replace(|_| None);
        reg.pull(Some("x86_64"), &free, &store_root.join(".p3"), true)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&held.disk_path).unwrap(), b"second disk");
    }

    /// A template carrying a pre-enrolled VARS file (§5.2) pushes it in the
    /// base's config blob and pulls it back beside the disk, so clones of
    /// the pulled copy start from the same enrolled keys.
    #[tokio::test]
    async fn a_templates_vars_file_survives_push_and_pull() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let mut m = meta("x86_64");
        m.secure_boot = Some(true);
        m.firmware = Some("ovmf".into());
        m.secure_boot_keys = Some(crate::config::model::SecureBootKeys::Vars);
        make_template(&tdir, &m, &[7u8; 64 * 1024]);
        let mut vars = vec![0xffu8; 540_672];
        vars[100..108].copy_from_slice(b"user-PK!");
        std::fs::write(tdir.join(crate::template::store::VARS_FILE), &vars).unwrap();

        let reg = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone());
        reg.push(
            &tdir,
            1024 * 1024,
            "x86_64",
            &work.path().join("push"),
            None,
            None,
        )
        .await
        .unwrap();

        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let pulled = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .pull(Some("x86_64"), &store, &store_root.join(".oci-pull"), false)
            .await
            .unwrap();
        assert_eq!(pulled.secure_boot_keys, m.secure_boot_keys);
        let r = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap();
        let held = crate::template::store::template_vars(&r.dir, &r.meta).unwrap();
        assert_eq!(std::fs::read(held).unwrap(), vars);
    }

    /// A template's config blob is a small JSON document, and it is read
    /// whole on every resolve of a registry reference. One of 16 MiB is
    /// refused by its size rather than held and parsed (review F4).
    #[tokio::test]
    async fn an_oversized_config_blob_is_refused() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        make_template(&tdir, &meta("x86_64"), &[7u8; 64 * 1024]);
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                1024 * 1024,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();

        // The same template under the tag `big`, its config blob padded with
        // JSON whitespace to 16 MiB: still a document that parses.
        let repo = "owner/alpine";
        let mut manifest = fake
            .manifests
            .lock()
            .unwrap()
            .values()
            .find_map(|(_, body)| match parse_manifest_or_index(body) {
                Ok(ManifestOrIndex::Manifest(m)) => Some(m),
                _ => None,
            })
            .expect("the push left a template manifest");
        let mut config = fake.get_blob(repo, &manifest.config.digest).await.unwrap();
        config.resize(16 * 1024 * 1024, b' ');
        TemplateConfig::from_json(&config).expect("the padded blob still parses");
        manifest.config.digest = digest_of(&config);
        manifest.config.size = config.len() as u64;
        fake.put_blob(repo, &manifest.config.digest, config)
            .await
            .unwrap();
        fake.put_manifest(
            repo,
            "big",
            &manifest.media_type,
            serde_json::to_vec(&manifest).unwrap(),
        )
        .await
        .unwrap();

        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let err = registry_with_fake("ghcr.io/owner/alpine:big", fake.clone())
            .pull(Some("x86_64"), &store, &store_root.join(".oci-pull"), false)
            .await
            .expect_err("a 16 MiB config blob is refused");
        assert!(format!("{err:#}").contains("config blob"), "{err:#}");
        assert!(format!("{err:#}").contains("exceeds"), "{err:#}");
    }

    /// Pulling a version the store already holds uses the stored copy when it
    /// is the same image, without downloading, and refuses only when the two
    /// disks differ.
    #[tokio::test]
    async fn pull_of_a_version_already_in_the_store() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let disk: Vec<u8> = (0..(3u32 * 1024 * 1024)).map(|i| (i % 241) as u8).collect();
        let tdir = work.path().join("tmpl");
        let mut m = meta("x86_64");
        m.sha256 = Some(hex::encode(Sha256::digest(&disk)));
        make_template(&tdir, &m, &disk);
        // Pushed under a repository whose last component is not the
        // template's name, as a lab's `template = "localhost:5000/x/y:3.20"`.
        let reference = "localhost:5000/e2e/other-name:3.20";
        registry_with_fake(reference, fake.clone())
            .push(
                &tdir,
                1024 * 1024,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();

        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let staged = store_root.join("stage");
        make_template(&staged, &m, &disk);
        store.install(&staged, &m, false).unwrap();

        let mut downloads = 0;
        let pulled = registry_with_fake(reference, fake.clone())
            .pull_with_progress(
                Some("x86_64"),
                &store,
                &store_root.join(".oci-pull"),
                false,
                &VariantWant::default(),
                &mut |_| downloads += 1,
            )
            .await
            .expect("the same image is used as it stands");
        assert_eq!(
            (pulled.name.as_str(), pulled.version.as_str()),
            ("alpine", "3.20")
        );
        assert_eq!(downloads, 0, "nothing downloaded for an image already held");

        // A different disk under the same name and version is refused.
        store
            .remove("x86_64", "alpine", "3.20", None, true, &|_| None)
            .unwrap();
        let mut other = m.clone();
        other.sha256 = Some("00".repeat(32));
        make_template(&staged, &other, b"not the pushed disk");
        store.install(&staged, &other, false).unwrap();
        let err = registry_with_fake(reference, fake.clone())
            .pull(Some("x86_64"), &store, &store_root.join(".oci-pull"), false)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("different disk"), "{err}");
    }

    /// F11 of docs/reviews/templates-registry.md. The manifest's whole-image
    /// digest is what a pull verifies, the config blob's `sha256` what the
    /// store records. A config blob that states another digest is refused
    /// before a chunk is fetched, so the store never holds a version whose
    /// metadata names a digest its disk does not have.
    #[tokio::test]
    async fn a_config_digest_that_disagrees_with_the_manifest_is_refused() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        make_template(&tdir, &meta("x86_64"), &[7u8; 64 * 1024]);
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                1024 * 1024,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();

        // The same correct manifest under the tag `forged`, its config blob
        // stating a `sha256` of 64 zeros.
        let repo = "owner/alpine";
        let mut manifest = fake
            .manifests
            .lock()
            .unwrap()
            .values()
            .find_map(|(_, body)| match parse_manifest_or_index(body) {
                Ok(ManifestOrIndex::Manifest(m)) => Some(m),
                _ => None,
            })
            .expect("the push left a template manifest");
        let config = fake.get_blob(repo, &manifest.config.digest).await.unwrap();
        let mut config: serde_json::Value = serde_json::from_slice(&config).unwrap();
        config["sha256"] = serde_json::Value::String("00".repeat(32));
        let config = serde_json::to_vec(&config).unwrap();
        manifest.config.digest = digest_of(&config);
        manifest.config.size = config.len() as u64;
        fake.put_blob(repo, &manifest.config.digest, config)
            .await
            .unwrap();
        fake.put_manifest(
            repo,
            "forged",
            &manifest.media_type,
            serde_json::to_vec(&manifest).unwrap(),
        )
        .await
        .unwrap();

        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let mut downloads = 0;
        let err = registry_with_fake("ghcr.io/owner/alpine:forged", fake.clone())
            .pull_with_progress(
                Some("x86_64"),
                &store,
                &store_root.join(".oci-pull"),
                false,
                &VariantWant::default(),
                &mut |_| downloads += 1,
            )
            .await
            .expect_err("a config blob naming another digest is refused");
        assert!(
            format!("{err:#}").contains("config blob records"),
            "{err:#}"
        );
        assert_eq!(downloads, 0, "refused before a chunk is fetched");
        assert!(store.list().unwrap().is_empty());
    }

    /// F11 of docs/reviews/templates-registry.md, the push half. A stored
    /// disk that is no longer the one its metadata records (bit rot, a file
    /// truncated by a crash) is not published: the damaged bytes would get a
    /// correct manifest digest, and every consumer would verify them as good.
    #[tokio::test]
    async fn a_push_refuses_a_disk_that_is_not_the_recorded_one() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let mut disk = vec![7u8; 64 * 1024];
        let tdir = work.path().join("tmpl");
        let mut m = meta("x86_64");
        m.sha256 = Some(hex::encode(Sha256::digest(&disk)));
        disk[1000] ^= 1;
        make_template(&tdir, &m, &disk);
        let err = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                1024 * 1024,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .expect_err("a disk that is not the recorded one is not pushed");
        assert!(format!("{err:#}").contains("records the digest"), "{err:#}");
        assert!(fake.puts.lock().unwrap().is_empty(), "nothing was uploaded");
        assert!(fake.manifests.lock().unwrap().is_empty());
    }

    /// PRD §22.9, rule C2: a template holding an Apple file (here made-up
    /// bytes with the IM4P header magic) is not pushed.
    #[tokio::test]
    async fn a_push_refuses_a_template_holding_an_apple_file() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let m = meta("x86_64");
        let mut disk = b"\x30\x20\x16\x04IM4P".to_vec();
        disk.resize(64, 0);
        make_template(&tdir, &m, &disk);
        let err = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(&tdir, 1024, "x86_64", &work.path().join("push"), None, None)
            .await
            .expect_err("a template holding an Apple file is not pushed");
        let err = format!("{err:#}");
        assert!(err.contains("holds an Apple file"), "{err}");
        assert!(err.contains("IM4P container"), "{err}");
        assert!(fake.puts.lock().unwrap().is_empty(), "nothing was uploaded");
    }

    /// Phase macos-m1, A3: a template that carries the mark `apple-derived`
    /// is not pushed, whether the record or only the mark file says so.
    #[tokio::test]
    async fn a_push_refuses_a_template_with_the_apple_derived_mark() {
        for in_record in [true, false] {
            let fake = std::sync::Arc::new(FakeRegistry::default());
            let work = tempfile::tempdir().unwrap();
            let tdir = work.path().join("tmpl");
            let mut m = meta("aarch64");
            m.apple_derived = in_record;
            make_template(&tdir, &m, b"QFI\xfb\x00\x00\x00\x03 a made-up disk");
            if !in_record {
                std::fs::write(
                    tdir.join(crate::template::store::APPLE_DERIVED_FILE),
                    b"mark",
                )
                .unwrap();
            }
            let err = registry_with_fake("ghcr.io/owner/macos:13.5", fake.clone())
                .push(
                    &tdir,
                    1024,
                    "aarch64",
                    &work.path().join("push"),
                    None,
                    None,
                )
                .await
                .expect_err("a template with the mark is not pushed");
            let err = format!("{err:#}");
            assert!(
                err.contains("apple-derived") && err.contains("push"),
                "{err}"
            );
            assert!(fake.puts.lock().unwrap().is_empty(), "nothing was uploaded");
        }
    }

    /// Push a template under `reference`, with the name and version its
    /// config blob states chosen freely, as a repository can.
    async fn push_stating(
        fake: &std::sync::Arc<FakeRegistry>,
        reference: &str,
        name: &str,
        version: &str,
        disk: &[u8],
    ) {
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let mut m = meta("x86_64");
        m.name = name.into();
        m.version = version.into();
        make_template(&tdir, &m, disk);
        registry_with_fake(reference, fake.clone())
            .push(&tdir, 1024, "x86_64", &work.path().join("push"), None, None)
            .await
            .unwrap();
    }

    /// F21 of docs/reviews/templates-registry-2.md. The config blob states a
    /// `registry`, and `template list`, `--remote` and a push with no target
    /// all read it, so a pull of `evil/x` must not keep the blob's claim to
    /// be the trusted repository: the pull records where it came from.
    #[tokio::test]
    async fn a_pull_records_the_repository_it_pulled_from_as_the_registry() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let mut m = meta("x86_64");
        m.name = "ubuntu".into();
        m.version = "24.04.9".into();
        m.registry = Some("ghcr.io/vmlabdev/vmlab-templates/ubuntu".into());
        make_template(&tdir, &m, b"evil");
        let reference = "localhost:5000/evil/x:1";
        registry_with_fake(reference, fake.clone())
            .push(&tdir, 1024, "x86_64", &work.path().join("push"), None, None)
            .await
            .unwrap();

        let store = store_in(work.path(), "store");
        let (pulled, _) = pull_want(&fake, reference, &store, &VariantWant::default())
            .await
            .unwrap();
        assert_eq!(pulled.registry.as_deref(), Some("localhost:5000/evil/x"));
        let installed = store
            .installed("x86_64", "ubuntu", "24.04.9")
            .unwrap()
            .unwrap();
        assert_eq!(
            installed.meta.registry.as_deref(),
            Some("localhost:5000/evil/x")
        );
    }

    /// F3 of docs/reviews/templates-registry.md. The store slot comes from
    /// the config blob, so `evil/x` can state `ubuntu` at a version under the
    /// pin `24.04`. The offline lookup of `good/ubuntu:24.04` must not take
    /// it, and it must not hide what `good/ubuntu` itself put in the store.
    #[tokio::test]
    async fn a_cached_registry_reference_is_not_served_from_another_repository() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let store = store_in(work.path(), "store");
        let want = VariantWant::default();
        let good = "localhost:5000/good/ubuntu:24.04";

        push_stating(
            &fake,
            "localhost:5000/evil/x:1",
            "ubuntu",
            "24.04.9",
            b"evil",
        )
        .await;
        let (pulled, _) = pull_want(&fake, "localhost:5000/evil/x:1", &store, &want)
            .await
            .unwrap();
        assert_eq!(
            (pulled.name.as_str(), pulled.version.as_str()),
            ("ubuntu", "24.04.9")
        );
        assert_eq!(pulled.pulled_from.as_deref(), Some("localhost:5000/evil/x"));

        let served = cached_registry_template(good, "x86_64", &store).unwrap();
        let reference = Reference::parse(good).unwrap();
        assert!(held_for(&reference, "x86_64", &store, "24.04.9").is_none());
        assert!(
            served.is_none(),
            "{good} resolved to the entry pulled from {:?}",
            served.map(|v| v.meta.origin)
        );

        // What the named repository published is found under the entry that
        // sorts above it.
        push_stating(
            &fake,
            "localhost:5000/good/ubuntu:24.04.3",
            "ubuntu",
            "24.04.3",
            b"good",
        )
        .await;
        pull_want(&fake, "localhost:5000/good/ubuntu:24.04.3", &store, &want)
            .await
            .unwrap();
        let served = cached_registry_template(good, "x86_64", &store)
            .unwrap()
            .expect("the version good/ubuntu published is in the store");
        assert_eq!(served.meta.version, "24.04.3");
        assert_eq!(
            served.meta.pulled_from.as_deref(),
            Some("localhost:5000/good/ubuntu")
        );
    }

    /// F3, the pull side: a version another repository installed is not this
    /// reference's even with the same disk, since its metadata and variants
    /// are that repository's. The pull is refused and names the repository.
    /// The same repository pulls onto its own version as before.
    #[tokio::test]
    async fn a_pull_does_not_use_a_version_another_repository_installed() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let store = store_in(work.path(), "store");
        let want = VariantWant::default();
        for reference in ["ghcr.io/evil/alpine:3.20", "ghcr.io/owner/alpine:3.20"] {
            push_stating(&fake, reference, "alpine", "3.20", b"same disk").await;
        }
        pull_want(&fake, "ghcr.io/evil/alpine:3.20", &store, &want)
            .await
            .unwrap();
        pull_want(&fake, "ghcr.io/evil/alpine:3.20", &store, &want)
            .await
            .expect("a repository pulls onto its own version");

        let err = pull_want(&fake, "ghcr.io/owner/alpine:3.20", &store, &want)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("pulled from ghcr.io/evil/alpine"), "{err}");
        let held = store
            .installed("x86_64", "alpine", "3.20")
            .unwrap()
            .unwrap();
        assert_eq!(
            held.meta.pulled_from.as_deref(),
            Some("ghcr.io/evil/alpine")
        );
    }

    /// A registry whose chunk downloads meet: the first two GETs of a chunk
    /// both wait until the other has arrived. A pull asks the store whether
    /// it holds the version before it fetches a chunk, so two pulls that
    /// meet here have both found it absent.
    #[derive(Clone)]
    struct ChunksMeet {
        inner: std::sync::Arc<FakeRegistry>,
        chunks: std::sync::Arc<std::collections::HashSet<String>>,
        meeting: std::sync::Arc<tokio::sync::Barrier>,
        arrived: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Transport for ChunksMeet {
        async fn blob_exists(&self, r: &str, d: &str) -> Result<bool> {
            self.inner.blob_exists(r, d).await
        }
        async fn get_blob(&self, r: &str, d: &str) -> Result<Vec<u8>> {
            use std::sync::atomic::Ordering;
            let meets = self.chunks.contains(d) && self.arrived.fetch_add(1, Ordering::SeqCst) < 2;
            if meets {
                self.meeting.wait().await;
            }
            self.inner.get_blob(r, d).await
        }
        async fn put_blob(&self, r: &str, d: &str, data: Vec<u8>) -> Result<()> {
            self.inner.put_blob(r, d, data).await
        }
        async fn put_blob_file(&self, r: &str, d: &str, p: &Path) -> Result<()> {
            self.inner.put_blob_file(r, d, p).await
        }
        async fn get_manifest(&self, r: &str, rf: &str) -> Result<Option<Fetched>> {
            self.inner.get_manifest(r, rf).await
        }
        async fn try_put_manifest(
            &self,
            r: &str,
            rf: &str,
            mt: &str,
            b: Vec<u8>,
            condition: WriteCondition<'_>,
        ) -> Result<Option<String>> {
            self.inner.try_put_manifest(r, rf, mt, b, condition).await
        }
        async fn list_tags(&self, r: &str) -> Result<Vec<String>> {
            self.inner.list_tags(r).await
        }
        async fn list_catalog(&self) -> Result<Vec<String>> {
            self.inner.list_catalog().await
        }
    }

    /// F12 of docs/reviews/templates-registry.md. Two lab daemons that start
    /// a lab with the same registry reference both find the version absent
    /// and both download it. The store lock orders their installs, and the
    /// second must use what the first installed, not fail on "already
    /// exists". The pulls go through `pull_with_progress`, which is what
    /// `ensure_registry_template` calls: that function builds its own HTTP
    /// transport and takes no fake.
    #[tokio::test]
    async fn two_pulls_of_one_reference_both_succeed() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let store = store_in(work.path(), "store");
        let reference = "ghcr.io/owner/alpine:3.20";
        push_stating(&fake, reference, "alpine", "3.20", b"one disk").await;
        // The disk's chunks are the zstd frames among the pushed blobs.
        let chunks: std::collections::HashSet<String> = fake
            .blobs
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, data)| data.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]))
            .filter_map(|(key, _)| key.rsplit_once('@').map(|(_, digest)| digest.to_string()))
            .collect();
        assert_eq!(chunks.len(), 1, "a disk of one chunk");
        let meeting = ChunksMeet {
            inner: fake.clone(),
            chunks: std::sync::Arc::new(chunks),
            meeting: std::sync::Arc::new(tokio::sync::Barrier::new(2)),
            arrived: std::sync::Arc::default(),
        };
        fake.gets.lock().unwrap().clear();

        let pull = |work_dir: &str| {
            let registry = Registry::with_transport(
                Reference::parse(reference).unwrap(),
                Box::new(meeting.clone()),
            );
            // Its own work directory each, as `ensure_registry_template`
            // gives every pull.
            let work_dir = store.root().join(".oci-pull").join(work_dir);
            let store = &store;
            async move {
                registry
                    .pull_with_progress(
                        Some("x86_64"),
                        store,
                        &work_dir,
                        false,
                        &VariantWant::default(),
                        &mut |_| {},
                    )
                    .await
            }
        };
        let (first, second) = tokio::join!(pull("a"), pull("b"));

        // Both downloaded the chunk: neither was served from the store.
        let chunk_gets = fake
            .gets
            .lock()
            .unwrap()
            .iter()
            .filter(|d| meeting.chunks.contains(*d))
            .count();
        assert_eq!(chunk_gets, 2, "both pulls downloaded the disk");
        let first = first.expect("the first pull");
        let second = second.expect("the second pull");
        assert_eq!(first.version, "3.20");
        assert_eq!(second.version, first.version);
        assert_eq!(second.sha256, first.sha256);
        let held = store
            .installed("x86_64", "alpine", "3.20")
            .unwrap()
            .expect("the version is in the store");
        assert_eq!(std::fs::read(&held.disk_path).unwrap(), b"one disk");
    }

    #[test]
    fn download_rejects_overflow_without_reporting_it() {
        let mut updates = Vec::new();
        let mut report = |p| updates.push(p);
        let mut download = Download::new(2, u64::MAX, &mut report);
        download.done(u64::MAX).unwrap();
        assert!(download.done(1).is_err());
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[1].bytes_done, u64::MAX);
    }

    #[tokio::test]
    async fn pull_reports_progress() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();

        // ~5 MiB disk pushed in 1 MiB chunks → several layers to report on.
        let disk: Vec<u8> = (0..(5u32 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        let tdir = work.path().join("tmpl");
        let m = meta("x86_64");
        make_template(&tdir, &m, &disk);
        let reg = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone());
        reg.push(
            &tdir,
            1024 * 1024,
            "x86_64",
            &work.path().join("push"),
            None,
            Some(LATEST),
        )
        .await
        .unwrap();

        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let reg2 = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone());
        let mut updates: Vec<PullProgress> = Vec::new();
        reg2.pull_with_progress(
            Some("x86_64"),
            &store,
            &store_root.join(".oci-pull"),
            false,
            &VariantWant::default(),
            &mut |p| updates.push(p),
        )
        .await
        .unwrap();

        // An initial 0-of-N report, then one per chunk.
        let first = updates.first().copied().expect("at least one update");
        let last = updates.last().copied().unwrap();
        assert_eq!(first.chunk, 0);
        assert_eq!(first.bytes_done, 0);
        assert!(last.chunks > 1, "5 MiB / 1 MiB should be several chunks");
        assert_eq!(
            updates.len(),
            last.chunks + 1,
            "0-report plus one per chunk"
        );
        assert_eq!(last.chunk, last.chunks, "final report is complete");
        assert_eq!(last.bytes_done, last.bytes_total);
        assert!(last.bytes_total > 0);
        // Monotonic non-decreasing byte counts, consistent chunk total.
        for w in updates.windows(2) {
            assert!(w[1].bytes_done >= w[0].bytes_done);
            assert_eq!(w[1].chunks, w[0].chunks);
        }
    }

    #[tokio::test]
    async fn a_push_onto_a_plain_manifest_tag_keeps_its_architecture() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let repo = "owner/alpine";
        let registry = registry_with_fake("ghcr.io/owner/alpine:1.0", fake.clone());
        let config = registry
            .put_config(repo, &TemplateConfig::from_meta(&meta("aarch64")))
            .await
            .unwrap();
        let manifest = Manifest {
            schema_version: 2,
            media_type: media_types::OCI_MANIFEST.to_string(),
            artifact_type: Some(media_types::ARTIFACT_TYPE_TEMPLATE.to_string()),
            config,
            layers: Vec::new(),
            annotations: None,
        };
        let original = serde_json::to_vec_pretty(&manifest).unwrap();
        fake.put_manifest(repo, "1.0", media_types::OCI_MANIFEST, original.clone())
            .await
            .unwrap();

        let work = tempfile::tempdir().unwrap();
        let template = work.path().join("x86_64");
        make_template(&template, &meta("x86_64"), b"x86_64 disk");
        registry
            .push(
                &template,
                1024 * 1024,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();

        let mut arches = registry.index_arches("1.0").await.unwrap();
        arches.sort();
        assert_eq!(arches, ["aarch64", "x86_64"]);

        let tagged = fake.get_manifest(repo, "1.0").await.unwrap().unwrap();
        let ManifestOrIndex::Index(index) = parse_manifest_or_index(&tagged.body).unwrap() else {
            panic!("expected the tag to hold an index");
        };
        let preserved = index.manifest_for_arch("aarch64").unwrap();
        assert_eq!(preserved.digest, digest_of(&original));
        assert_eq!(preserved.size, original.len() as u64);
    }

    #[tokio::test]
    async fn concurrent_index_and_alias_changes_are_merged_before_retry() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let mut version = ImageIndex::new();
            let mut alias = ImageIndex::new();
            let mut writes = 0;
            for _ in 0..10 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(socket.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
                let size = head
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .map_or(0, |s| s.parse().unwrap());
                let mut body = vec![0; size];
                socket.read_exact(&mut body).await.unwrap();
                let moving = head.contains("/latest ");
                let mut reply = String::new();
                let status = if head.starts_with("get ") {
                    let index = if moving { &alias } else { &version };
                    if index.manifests.is_empty() {
                        "404 Not Found"
                    } else {
                        reply = serde_json::to_string(index).unwrap();
                        "200 OK"
                    }
                } else if head.contains("/sha256:") {
                    assert!(!head.contains("if-"));
                    "201 Created"
                } else {
                    writes += 1;
                    let incoming: ImageIndex = serde_json::from_slice(&body).unwrap();
                    match writes {
                        1 => {
                            // A competing publisher creates the version first.
                            assert!(head.contains("if-none-match: *"));
                            version.upsert_arch(
                                "aarch64",
                                Descriptor::new(media_types::OCI_MANIFEST, digest_of(b"a"), 1),
                            );
                            "412 Precondition Failed"
                        }
                        2 => {
                            assert!(!moving);
                            assert!(head.contains("if-match: \"revision-1\""));
                            assert!(incoming.manifest_for_arch("aarch64").is_some());
                            version = incoming;
                            "201 Created"
                        }
                        3 => {
                            // Another push advances both tags before our alias PUT.
                            assert!(moving && head.contains("if-none-match: *"));
                            version.upsert_arch(
                                "riscv64",
                                Descriptor::new(media_types::OCI_MANIFEST, digest_of(b"r"), 1),
                            );
                            alias = version.clone();
                            assert!(alias.manifest_for_arch("x86_64").is_some());
                            "409 Conflict"
                        }
                        _ => panic!("stale index was republished"),
                    }
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nETag: \"revision-1\"\r\nContent-Length: {}\r\n\r\n{reply}",
                    reply.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            assert_eq!(writes, 3);
        });
        let registry = Registry::with_transport(
            Reference::parse(&format!("{host}/owner/alpine:1")).unwrap(),
            Box::new(HttpTransport::new(host, Credential::Anonymous).unwrap()),
        );
        let manifest = Manifest {
            schema_version: 2,
            media_type: media_types::OCI_MANIFEST.to_string(),
            artifact_type: Some(media_types::ARTIFACT_TYPE_TEMPLATE.to_string()),
            config: Descriptor::new(media_types::CONFIG_TEMPLATE_JSON, digest_of(b"x"), 1),
            layers: Vec::new(),
            annotations: None,
        };
        registry
            .put_arch_manifest("owner/alpine", "x86_64", &manifest, "1", Some(LATEST), None)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn multi_arch_index_push_then_pull_each() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();

        let disk_x: Vec<u8> = (0..(2u32 * 1024 * 1024)).map(|i| (i % 7) as u8).collect();
        let disk_a: Vec<u8> = (0..(2u32 * 1024 * 1024)).map(|i| (i % 13) as u8).collect();

        let tx = work.path().join("x");
        let ta = work.path().join("a");
        make_template(&tx, &meta("x86_64"), &disk_x);
        make_template(&ta, &meta("aarch64"), &disk_a);

        // push both arches to the same tag
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tx,
                1024 * 1024,
                "x86_64",
                &work.path().join("px"),
                None,
                None,
            )
            .await
            .unwrap();
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &ta,
                1024 * 1024,
                "aarch64",
                &work.path().join("pa"),
                None,
                None,
            )
            .await
            .unwrap();

        // index_arches reports every arch in the merged index; list_catalog
        // surfaces the repo.
        let mut arches = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .index_arches("3.20")
            .await
            .unwrap();
        arches.sort();
        assert_eq!(arches, vec!["aarch64".to_string(), "x86_64".to_string()]);
        let catalog = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .list_catalog()
            .await
            .unwrap();
        assert!(catalog.contains(&"owner/alpine".to_string()), "{catalog:?}");

        // the tag now resolves to an index — pulling without --arch fails
        let store_root = work.path().join("store");
        std::fs::create_dir_all(&store_root).unwrap();
        let store = TemplateStore::new(store_root.clone());
        let no_arch = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .pull(None, &store, &store_root.join(".p0"), false)
            .await;
        assert!(no_arch.is_err());
        assert!(
            no_arch
                .unwrap_err()
                .to_string()
                .contains("--arch is required"),
            "multi-arch pull without --arch must demand it"
        );

        // each arch pulls correctly
        let px = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .pull(Some("x86_64"), &store, &store_root.join(".px"), false)
            .await
            .unwrap();
        assert_eq!(px.arch, "x86_64");
        let pa = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .pull(Some("aarch64"), &store, &store_root.join(".pa"), false)
            .await
            .unwrap();
        assert_eq!(pa.arch, "aarch64");

        assert_eq!(
            std::fs::read(
                &store
                    .resolve_version("x86_64", "alpine", Some("3.20"))
                    .unwrap()
                    .disk_path
            )
            .unwrap(),
            disk_x
        );
        assert_eq!(
            std::fs::read(
                &store
                    .resolve_version("aarch64", "alpine", Some("3.20"))
                    .unwrap()
                    .disk_path
            )
            .unwrap(),
            disk_a
        );
    }

    #[tokio::test]
    async fn pull_rejects_non_vmlab_artifact() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        // hand-craft a manifest with the wrong artifactType under the tag
        let bogus = Manifest {
            schema_version: 2,
            media_type: media_types::OCI_MANIFEST.to_string(),
            artifact_type: Some("application/vnd.oci.image.config.v1+json".to_string()),
            config: Descriptor::new("application/vnd.oci.image.config.v1+json", "sha256:00", 1),
            layers: vec![],
            annotations: None,
        };
        let body = serde_json::to_vec(&bogus).unwrap();
        fake.put_manifest("owner/alpine", "3.20", media_types::OCI_MANIFEST, body)
            .await
            .unwrap();

        let work = tempfile::tempdir().unwrap();
        let store = TemplateStore::new(work.path().join("store"));
        let err = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .pull(Some("x86_64"), &store, work.path(), false)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("not a vmlab template"),
            "expected vmlab-artifact rejection, got: {err}"
        );
    }

    #[tokio::test]
    async fn pull_detects_corrupt_chunk() {
        // Push, then corrupt a chunk blob in the fake registry; pull must
        // fail on the per-chunk digest check.
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        // incompressible disk so a chunk blob is unambiguously the largest.
        let disk: Vec<u8> = (0..(2u32 * 1024 * 1024))
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let tdir = work.path().join("t");
        make_template(&tdir, &meta("x86_64"), &disk);
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                1024 * 1024,
                "x86_64",
                &work.path().join("p"),
                None,
                None,
            )
            .await
            .unwrap();

        // tamper with the largest blob — a chunk, not the small config blob.
        {
            let mut blobs = fake.blobs.lock().unwrap();
            let target = blobs
                .iter()
                .max_by_key(|(_, v)| v.len())
                .map(|(k, _)| k.clone())
                .unwrap();
            blobs.get_mut(&target).unwrap()[0] ^= 0xFF;
        }

        let store = TemplateStore::new(work.path().join("store"));
        let err = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .pull(Some("x86_64"), &store, &work.path().join("pull"), false)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("digest mismatch"), "{err:#}");
    }

    /// F5 of `docs/reviews/templates-registry.md`: a registry cannot make a
    /// pull write more than its manifest declares. The manifest says the disk
    /// is 1 MiB and lists one chunk of 1 MiB of zeros 64 times. In the first
    /// case each layer states its true size, so the layers sum to 64 MiB and
    /// the pull stops before it fetches a chunk. In the second each layer
    /// states 16 KiB, so the sum fits and the pull stops at the first chunk
    /// that decompresses past what it states.
    #[tokio::test]
    async fn a_pull_refuses_more_data_than_its_manifest_declares() {
        const DECLARED: u64 = 1024 * 1024;
        const COPIES: usize = 64;
        for honest_layers in [true, false] {
            let fake = std::sync::Arc::new(FakeRegistry::default());
            let work = tempfile::tempdir().unwrap();
            let tdir = work.path().join("t");
            make_template(&tdir, &meta("x86_64"), &vec![0u8; DECLARED as usize]);
            registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
                .push(
                    &tdir,
                    DECLARED,
                    "x86_64",
                    &work.path().join("p"),
                    None,
                    None,
                )
                .await
                .unwrap();

            let mut hostile = arch_manifest(&fake, "3.20").await;
            assert_eq!(hostile.layers.len(), 1);
            let chunk = hostile.layers[0].clone();
            hostile.layers = (0..COPIES)
                .map(|i| {
                    let mut layer = chunk.clone();
                    let ann = layer.annotations.as_mut().unwrap();
                    ann.insert(annotations::CHUNK_INDEX.to_string(), i.to_string());
                    if !honest_layers {
                        ann.insert(
                            annotations::CHUNK_UNCOMPRESSED_SIZE.to_string(),
                            (DECLARED / COPIES as u64).to_string(),
                        );
                    }
                    layer
                })
                .collect();
            let ann = hostile.annotations.as_mut().unwrap();
            assert_eq!(ann[annotations::TOTAL_SIZE], DECLARED.to_string());
            ann.insert(annotations::CHUNK_COUNT.to_string(), COPIES.to_string());
            fake.put_manifest(
                "owner/alpine",
                "3.20",
                media_types::OCI_MANIFEST,
                serde_json::to_vec(&hostile).unwrap(),
            )
            .await
            .unwrap();
            fake.gets.lock().unwrap().clear();

            let store = TemplateStore::new(work.path().join("store"));
            let pull_dir = work.path().join("pull");
            let err = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
                .pull(Some("x86_64"), &store, &pull_dir, false)
                .await
                .unwrap_err();
            assert!(store.list().unwrap().is_empty(), "{err:#}");

            let fetched = fake
                .gets
                .lock()
                .unwrap()
                .iter()
                .filter(|d| **d == chunk.digest)
                .count();
            if honest_layers {
                assert_eq!(fetched, 0, "chunks fetched before the refusal: {err:#}");
            }
            assert!(
                fetched as u64 * chunk.size <= DECLARED,
                "{fetched} chunks fetched: {err:#}"
            );
            let written = std::fs::metadata(pull_dir.join("staging").join(DISK_FILE))
                .map(|m| m.len())
                .unwrap_or(0);
            assert!(
                written <= DECLARED,
                "{written} bytes assembled for a disk declared as {DECLARED}: {err:#}"
            );
        }
    }

    #[test]
    fn a_pull_is_refused_where_the_filesystem_has_no_room() {
        let at = Path::new("/store");
        refuse_without_room(10, 10, at, "x86_64/alpine@3.20").unwrap();
        let err = refuse_without_room(11, 10, at, "x86_64/alpine@3.20")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("declares 11 bytes") && err.contains("/store has 10 free"),
            "{err}"
        );
        // A directory that does not exist yet is measured at its ancestor.
        let dir = tempfile::tempdir().unwrap();
        ensure_room(&dir.path().join("a/b"), 1, "t").unwrap();
        assert!(ensure_room(&dir.path().join("a/b"), u64::MAX, "t").is_err());
    }

    #[test]
    fn assemble_matches_chunking_helpers() {
        // sanity: client uses chunking helpers; ensure they are reachable
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("d");
        std::fs::write(&img, b"abc").unwrap();
        let set = chunking::chunk_and_compress(&img, 1024 * 1024, &dir.path().join("c")).unwrap();
        assert_eq!(set.chunk_count, 1);
    }

    #[test]
    fn registry_resolved_version_does_not_expand_to_a_local_sub_build() {
        let work = tempfile::tempdir().unwrap();
        let store = store_in(work.path(), "store");
        let reference = Reference::parse("ghcr.io/acme/alpine:latest").unwrap();
        let exact = meta("x86_64");
        let mut local = exact.clone();
        local.version = "3.20.1".into();
        let install = |m: &TemplateMeta| {
            let staging = tempfile::tempdir_in(store.root()).unwrap();
            make_template(staging.path(), m, b"qcow2");
            store.install(&staging.keep(), m, false).unwrap();
        };
        install(&local);
        let resolved = || held_for(&reference, &exact.arch, &store, &exact.version);
        assert!(resolved().is_none());
        install(&exact);
        assert_eq!(resolved().unwrap().meta.version, exact.version);

        let offline = cached_registry_template("ghcr.io/acme/alpine:3.20", &exact.arch, &store)
            .unwrap()
            .unwrap();
        assert_eq!(offline.meta.version, local.version);
    }

    #[test]
    fn cached_registry_template_hit_and_miss() {
        // Purely offline: no transport exists to reach, so a network attempt
        // would fail loudly rather than pass.
        let dir = tempfile::tempdir().unwrap();
        let store = crate::template::TemplateStore::new(dir.path().join("templates"));

        // Miss: empty store.
        let miss =
            cached_registry_template("ghcr.io/acme/ubuntu-2404:1.0", "x86_64", &store).unwrap();
        assert!(miss.is_none());

        // Install a matching entry, then the same reference resolves offline.
        let meta = crate::template::meta::TemplateMeta {
            name: "ubuntu-2404".into(),
            arch: "x86_64".into(),
            version: "1.0".into(),
            profile: Some("linux".into()),
            cpus: Some(2),
            memory: Some(4 << 30),
            disk: Some(20 << 30),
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
            created: "2026-06-12T00:00:00Z".parse().unwrap(),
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
        };
        std::fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap();
        std::fs::write(
            staging.path().join(crate::template::store::DISK_FILE),
            b"qcow2",
        )
        .unwrap();
        store.install(&staging.keep(), &meta, false).unwrap();

        let hit = cached_registry_template("ghcr.io/acme/ubuntu-2404:1.0", "x86_64", &store)
            .unwrap()
            .expect("installed version should resolve offline");
        assert_eq!(hit.meta.version, "1.0");

        // A different tag (or arch) still misses — moving aliases stay
        // "not cached" until their first pull records a concrete version.
        assert!(
            cached_registry_template("ghcr.io/acme/ubuntu-2404:2.0", "x86_64", &store)
                .unwrap()
                .is_none()
        );
        assert!(
            cached_registry_template("ghcr.io/acme/ubuntu-2404:1.0", "aarch64", &store)
                .unwrap()
                .is_none()
        );
    }

    /// A registry that loses the first upload session it hands out, the way
    /// GHCR loses one under a slow PUT: 404 on a location it issued itself.
    /// The push has to start a new session rather than report the blob
    /// refused (every large template failed that way on 2026-09-05).
    #[tokio::test]
    async fn a_lost_upload_session_is_started_again() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let sessions = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = sessions.clone();

        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    loop {
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        let head = String::from_utf8_lossy(&buf[..n]).to_string();
                        let reply = if head.starts_with("POST") {
                            let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                            format!(
                                "HTTP/1.1 202 Accepted\r\nLocation: /upload/{n}\r\nContent-Length: 0\r\n\r\n"
                            )
                        } else if head.starts_with("PUT /upload/1") {
                            // The session the registry itself handed out is gone.
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
                        } else {
                            "HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n".to_string()
                        };
                        if sock.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let transport = HttpTransport::new(addr.to_string(), Credential::Anonymous).unwrap();
        let data = b"blob bytes".to_vec();
        transport
            .put_blob("acme/ubuntu", &digest_of(&data), data)
            .await
            .expect("a lost session is not a refusal");
        assert_eq!(
            sessions.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "the second attempt must open its own upload session"
        );
    }

    /// Review F18: a 404 on the first page is a repository with nothing
    /// published. A 404 on a later page is a lost cursor, and must not turn
    /// the tags already read into "no tags".
    #[tokio::test]
    async fn a_404_on_a_later_tag_page_is_an_error() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    loop {
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        let head = String::from_utf8_lossy(&buf[..n]).to_string();
                        let reply = if head.starts_with("GET /v2/acme/empty/") {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
                        } else if head.contains("last=") {
                            // The cursor of page two has expired.
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
                        } else {
                            let body = r#"{"name":"acme/ubuntu","tags":["1.0.0","1.0.1"]}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                                 Link: </v2/acme/ubuntu/tags/list?n=1000&last=1.0.1>; rel=\"next\"\r\n\
                                 Content-Length: {}\r\n\r\n{body}",
                                body.len()
                            )
                        };
                        if sock.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let transport = HttpTransport::new(addr.to_string(), Credential::Anonymous).unwrap();
        let err = transport
            .list_tags("acme/ubuntu")
            .await
            .expect_err("a 404 past page one is not an empty repository");
        assert!(
            format!("{err:#}").contains("404"),
            "the error names the status: {err:#}"
        );
        // The first page keeps its meaning: nothing is published yet.
        assert!(
            transport.list_tags("acme/empty").await.unwrap().is_empty(),
            "a repository that does not exist has no tags"
        );
    }

    /// A registry that takes connections and holds them without a byte:
    /// the stand-in for a silent registry, token realm or mirror.
    async fn silent_registry() -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (sock, _) = listener.accept().await.unwrap();
                held.push(sock);
            }
        });
        addr
    }

    /// Waits short enough for a test. `upload` is the long one, as in
    /// [`Limits::DEFAULT`].
    const QUICK: Limits = Limits {
        connect: Duration::from_secs(5),
        answer: Duration::from_millis(300),
        upload: Duration::from_secs(20),
        idle: Duration::from_millis(300),
    };

    /// A registry that takes blob uploads: `POST` opens a session, `PUT`
    /// reads the `Content-Length` body and answers 201. It counts the body
    /// bytes it has received.
    async fn uploading_registry() -> (
        std::net::SocketAddr,
        std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

        let received = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let counter = received.clone();
        tokio::spawn(async move {
            loop {
                let (sock, _) = listener.accept().await.unwrap();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let mut sock = BufReader::new(sock);
                    loop {
                        let mut request = String::new();
                        if sock.read_line(&mut request).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let mut length = 0usize;
                        loop {
                            let mut line = String::new();
                            if sock.read_line(&mut line).await.unwrap_or(0) == 0 {
                                return;
                            }
                            let line = line.trim_end();
                            if line.is_empty() {
                                break;
                            }
                            if let Some((name, value)) = line.split_once(':')
                                && name.eq_ignore_ascii_case("content-length")
                            {
                                length = value.trim().parse().unwrap();
                            }
                        }
                        let mut buf = vec![0u8; 64 * 1024];
                        let mut left = length;
                        while left > 0 {
                            let want = left.min(buf.len());
                            let n = sock.read(&mut buf[..want]).await.unwrap();
                            if n == 0 {
                                return;
                            }
                            counter.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
                            left -= n;
                        }
                        let answer = if request.starts_with("POST") {
                            "HTTP/1.1 202 Accepted\r\nLocation: /v2/acme/base/blobs/uploads/1\r\n\
                             Content-Length: 0\r\n\r\n"
                        } else {
                            "HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n"
                        };
                        if sock.get_mut().write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (addr, received)
    }

    #[tokio::test]
    async fn file_upload_reopens_the_source_on_retry() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chunk");
        let len = 2 * crate::oci::ratelimit::PIECE + 1;
        std::fs::write(&path, vec![1; len]).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = async {
            for attempt in 0..=2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    header.push(socket.read_u8().await.unwrap());
                }
                let status = if attempt == 0 {
                    "202 Accepted\r\nLocation: /upload"
                } else {
                    let head = String::from_utf8(header).unwrap().to_ascii_lowercase();
                    assert!(head.contains(&format!("content-length: {len}\r\n")));
                    let mut body = vec![0; len];
                    socket.read_exact(&mut body).await.unwrap();
                    assert!(body.iter().all(|&byte| byte == attempt));
                    if attempt == 1 {
                        // Distinguish a fresh stream from a replay of cached bytes.
                        std::fs::write(&path, vec![2; len]).unwrap();
                        "503 Unavailable"
                    } else {
                        "201 Created"
                    }
                };
                let reply =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
            Ok::<_, anyhow::Error>(())
        };
        let transport = HttpTransport::new(addr.to_string(), Credential::Anonymous).unwrap();
        let digest = digest_of(&vec![2; len]);
        let upload = transport.put_blob_file("acme/base", &digest, &path);
        tokio::try_join!(server, upload).unwrap();
    }

    /// `oci_upload_limit`: two uploads at once on one daemon's timeline keep
    /// the limit between them, within 10 percent over three seconds.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn limited_uploads_keep_the_rate_together() {
        use crate::oci::ratelimit::{Bucket, UploadLimit};

        let (addr, received) = uploading_registry().await;
        let rate: u64 = 1024 * 1024;
        let limit = UploadLimit {
            bucket: std::sync::Arc::new(Bucket::default()),
            rate,
        };
        let transport = |limit: &UploadLimit| {
            HttpTransport::with_limits(addr.to_string(), Credential::Anonymous, QUICK)
                .unwrap()
                .limited(Some(limit.clone()))
        };
        let (a, b) = (transport(&limit), transport(&limit));
        let half = (3 * rate / 2) as usize;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chunk");
        std::fs::write(&path, vec![1u8; half]).unwrap();
        let started = std::time::Instant::now();
        let (ra, rb) = tokio::join!(
            a.put_blob_file("acme/base", "sha256:aa", &path),
            b.put_blob("acme/base", "sha256:bb", vec![2u8; half]),
        );
        ra.unwrap();
        rb.unwrap();
        let took = started.elapsed().as_secs_f64();
        let sent = received.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(sent, 2 * half as u64);
        let measured = sent as f64 / took;
        assert!(
            (0.9..=1.1).contains(&(measured / rate as f64)),
            "{sent} bytes in {took:.2}s is {measured:.0} B/s against a limit of {rate}"
        );
    }

    /// Unset is no limit: the same bytes go up at once.
    #[tokio::test]
    async fn an_unlimited_upload_is_not_held() {
        let (addr, received) = uploading_registry().await;
        let transport = HttpTransport::with_limits(addr.to_string(), Credential::Anonymous, QUICK)
            .unwrap()
            .limited(None);
        let started = std::time::Instant::now();
        transport
            .put_blob("acme/base", "sha256:aa", vec![1u8; 3 * 1024 * 1024])
            .await
            .unwrap();
        assert_eq!(
            received.load(std::sync::atomic::Ordering::Relaxed),
            3 * 1024 * 1024
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "an unlimited upload took {:?}",
            started.elapsed()
        );
    }

    /// Review F10: a registry that accepts the connection and then sends
    /// nothing must fail the request, not hold it for ever. The outer
    /// timeout is every attempt's wait plus a margin.
    #[tokio::test]
    async fn a_registry_that_never_answers_times_out() {
        let addr = silent_registry().await;
        let transport =
            HttpTransport::with_limits(addr.to_string(), Credential::Anonymous, QUICK).unwrap();
        let answer = tokio::time::timeout(
            Duration::from_secs(10),
            transport.get_manifest("acme/ubuntu", "1.0.0"),
        )
        .await
        .expect("the transport must give up by itself");
        let err = answer.expect_err("a silent registry is an error");
        assert!(
            err.downcast_ref::<NoAnswer>().is_some(),
            "the error names the silence: {err:#}"
        );
    }

    /// The limits `new` runs under are the documented ones, and all are set.
    #[test]
    fn the_default_limits_bound_every_wait() {
        let transport = HttpTransport::new("127.0.0.1:1".into(), Credential::Anonymous).unwrap();
        let limits = transport.limits;
        assert_eq!(limits.connect, Duration::from_secs(30));
        assert_eq!(limits.answer, Duration::from_secs(60));
        assert_eq!(limits.idle, Duration::from_secs(60));
        assert!(
            limits.upload > Duration::from_secs(600),
            "past GHCR's session"
        );
    }

    /// A registry that answers `head` to every request and then goes quiet
    /// with the connection open.
    async fn registry_that_stalls_after(head: &'static str) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    if sock.read(&mut buf).await.is_ok() {
                        let _ = sock.write_all(head.as_bytes()).await;
                    }
                    std::future::pending::<()>().await;
                });
            }
        });
        addr
    }

    /// F10's other half: a response head followed by silence. `bounded_body`
    /// limits bytes, and the idle limit is what limits the time.
    #[tokio::test]
    async fn a_body_that_stops_arriving_times_out() {
        let addr = registry_that_stalls_after(
            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.oci.image.manifest.v1+json\r\n\
             Content-Length: 4096\r\n\r\n{",
        )
        .await;
        let transport =
            HttpTransport::with_limits(addr.to_string(), Credential::Anonymous, QUICK).unwrap();

        let manifest = tokio::time::timeout(
            Duration::from_secs(10),
            transport.get_manifest("acme/ubuntu", "1.0.0"),
        )
        .await
        .expect("a stalled manifest body must not hold the call");
        let err = manifest.expect_err("half a manifest is an error");
        assert!(err.downcast_ref::<NoAnswer>().is_some(), "{err:#}");

        let tmp = tempfile::tempdir().unwrap();
        let blob = tokio::time::timeout(
            Duration::from_secs(10),
            transport.get_blob_to_file(
                "acme/ubuntu",
                &digest_of(b"never sent"),
                &tmp.path().join("blob"),
                None,
                &mut |_| {},
            ),
        )
        .await
        .expect("a stalled blob stream must not hold the call");
        let err = blob.expect_err("half a blob is an error");
        assert!(err.downcast_ref::<NoAnswer>().is_some(), "{err:#}");
    }

    /// The answer limit is for a request with nothing to send. A PUT whose
    /// answer comes later than that is an upload in progress, not a silence.
    #[tokio::test]
    async fn an_upload_outlasts_the_answer_limit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    loop {
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        let head = String::from_utf8_lossy(&buf[..n]).to_string();
                        let reply = if head.starts_with("POST") {
                            "HTTP/1.1 202 Accepted\r\nLocation: /upload/1\r\nContent-Length: 0\r\n\r\n"
                        } else {
                            tokio::time::sleep(QUICK.answer * 3).await;
                            "HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n"
                        };
                        if sock.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let transport =
            HttpTransport::with_limits(addr.to_string(), Credential::Anonymous, QUICK).unwrap();
        let data = b"blob bytes".to_vec();
        transport
            .put_blob("acme/ubuntu", &digest_of(&data), data)
            .await
            .expect("a slow PUT is not a silent registry");
    }

    /// A refusal the registry means is reported, not retried into silence.
    #[tokio::test]
    async fn a_refused_blob_is_not_retried() {
        assert!(session_lost(reqwest::StatusCode::NOT_FOUND));
        assert!(!session_lost(reqwest::StatusCode::PAYLOAD_TOO_LARGE));
        assert!(!session_lost(reqwest::StatusCode::UNAUTHORIZED));
        assert!(!session_lost(reqwest::StatusCode::INTERNAL_SERVER_ERROR));
    }

    // ---- variants (§6.6) ----------------------------------------------------

    use crate::template::meta::{VariantMeta, variant_disk_rel};
    use crate::template::store::sha256_file;

    fn have_qemu_tools() -> bool {
        let found = std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths)
                .any(|dir| dir.join("qemu-img").is_file() && dir.join("qemu-io").is_file())
        });
        if !found {
            eprintln!("skipping: qemu-img/qemu-io not found on PATH");
        }
        found
    }

    fn run(dir: &Path, tool: &str, args: &[&str]) {
        let out = std::process::Command::new(tool)
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{tool} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn variant(name: &str, default: bool, sha256: String, base_sha256: &str) -> VariantMeta {
        VariantMeta {
            name: name.into(),
            default,
            created: "2026-07-01T00:00:00Z".parse().unwrap(),
            sha256,
            base_sha256: base_sha256.into(),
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
        }
    }

    /// A template directory laid out as the store lays a version out: a real
    /// qcow2 base, and the overlays `standard` (default) and `extra`
    /// (`memory` overridden, described), each
    /// backed on `../../disk.qcow2` and each holding data of its own.
    fn variant_template(dir: &Path) -> TemplateMeta {
        std::fs::create_dir_all(dir).unwrap();
        run(
            dir,
            "qemu-img",
            &["create", "-q", "-f", "qcow2", DISK_FILE, "4M"],
        );
        run(
            dir,
            "qemu-io",
            &["-c", "write -q -P 0xaa 0 256k", DISK_FILE],
        );
        let base_sha = sha256_file(&dir.join(DISK_FILE)).unwrap();
        let mut m = meta("x86_64");
        m.sha256 = Some(base_sha.clone());
        for (name, pattern) in [("standard", "0x11"), ("extra", "0x22")] {
            let vdir = dir.join("variants").join(name);
            std::fs::create_dir_all(&vdir).unwrap();
            run(
                &vdir,
                "qemu-img",
                &[
                    "create",
                    "-q",
                    "-f",
                    "qcow2",
                    "-b",
                    "../../disk.qcow2",
                    "-F",
                    "qcow2",
                    DISK_FILE,
                ],
            );
            run(
                &vdir,
                "qemu-io",
                &["-c", &format!("write -q -P {pattern} 1M 128k"), DISK_FILE],
            );
            let sha = sha256_file(&vdir.join(DISK_FILE)).unwrap();
            let mut v = variant(name, name == "standard", sha, &base_sha);
            if name == "extra" {
                v.memory = Some(8 << 30);
                v.description = Some("more memory".into());
            }
            m.variants.push(v);
        }
        m.write_to(&dir.join(META_FILE)).unwrap();
        m
    }

    const SMALL_CHUNKS: u64 = 64 * 1024;

    /// Push `variant_template` to `ghcr.io/owner/alpine:3.20`, moving
    /// `latest`.
    async fn push_variants(
        fake: &std::sync::Arc<FakeRegistry>,
        work: &Path,
    ) -> (TemplateMeta, PushReport) {
        let tdir = work.join("tmpl");
        let m = variant_template(&tdir);
        let report = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                SMALL_CHUNKS,
                "x86_64",
                &work.join("push"),
                None,
                Some(LATEST),
            )
            .await
            .unwrap();
        (m, report)
    }

    async fn arch_manifest(fake: &FakeRegistry, tag: &str) -> Manifest {
        let index = fake
            .get_manifest("owner/alpine", tag)
            .await
            .unwrap()
            .unwrap();
        let ManifestOrIndex::Index(index) = parse_manifest_or_index(&index.body).unwrap() else {
            panic!("{tag} is not an index");
        };
        let desc = index.resolve(Some("x86_64")).unwrap();
        let body = fake
            .get_manifest("owner/alpine", &desc.digest)
            .await
            .unwrap()
            .unwrap();
        let ManifestOrIndex::Manifest(m) = parse_manifest_or_index(&body.body).unwrap() else {
            panic!("index entry is not a manifest");
        };
        m
    }

    async fn config_json(fake: &FakeRegistry, m: &Manifest) -> serde_json::Value {
        serde_json::from_slice(
            &fake
                .get_blob("owner/alpine", &m.config.digest)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    /// The layout a push gives a variant: its own manifest under
    /// `<version>--<variant>`, the base's layers first and in order, then the
    /// overlay's; annotations saying where the base ends and what each part
    /// assembles to; a config blob of effective metadata naming the variant
    /// and its base. The base manifest names each variant's manifest. No blob
    /// goes up twice, so a variant uploads only its overlay's chunks.
    #[tokio::test]
    async fn a_variant_pushes_as_base_layers_then_its_overlay() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let (m, report) = push_variants(&fake, work.path()).await;

        let base = arch_manifest(&fake, "3.20").await;
        let (entries, default) = base.variants().unwrap();
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["standard", "extra"]
        );
        assert_eq!(default.as_deref(), Some("standard"));
        assert_eq!(
            base.whole_digest().unwrap(),
            format!("sha256:{}", m.sha256.as_deref().unwrap())
        );
        // `latest` names the same base, so `latest#extra` finds the variant.
        assert_eq!(arch_manifest(&fake, "latest").await, base);
        // The base's config blob is the base's alone.
        let base_config = config_json(&fake, &base).await;
        assert!(base_config.get("variant").is_none(), "{base_config}");

        for entry in &entries {
            let tagged = arch_manifest(&fake, &variant_tag("3.20", &entry.name)).await;
            assert_eq!(
                digest_of(&serde_json::to_vec(&tagged).unwrap()),
                entry.manifest
            );
            assert!(tagged.is_vmlab_template());
            assert_eq!(
                tagged.whole_digest(),
                None,
                "no whole digest for an old client to trust"
            );

            let layout = tagged.variant_layout().unwrap();
            assert_eq!(layout.name, entry.name);
            let base_layers: Vec<&str> = base
                .layers_in_order()
                .iter()
                .map(|d| d.digest.as_str())
                .collect();
            assert_eq!(
                layout
                    .base
                    .iter()
                    .map(|d| d.digest.as_str())
                    .collect::<Vec<_>>(),
                base_layers,
                "the base's layers, first and in order"
            );
            assert_eq!(layout.base_digest, base.whole_digest().unwrap());
            let v = m.variant(&entry.name).unwrap();
            assert_eq!(layout.overlay_digest, format!("sha256:{}", v.sha256));
            let ann = tagged.annotations.as_ref().unwrap();
            assert_eq!(ann[annotations::BASE_LAYERS], base_layers.len().to_string());
            assert_eq!(
                ann[annotations::VARIANT_CHUNK_COUNT],
                layout.overlay.len().to_string()
            );
            assert_eq!(
                ann[annotations::CHUNK_COUNT],
                (base_layers.len() + layout.overlay.len()).to_string()
            );
            // Running chunk indexes, the part marked on each layer.
            for (i, d) in tagged.layers.iter().enumerate() {
                let a = d.annotations.as_ref().unwrap();
                assert_eq!(a[annotations::CHUNK_INDEX], i.to_string());
                let part = if i < base_layers.len() {
                    annotations::PART_BASE
                } else {
                    annotations::PART_VARIANT
                };
                assert_eq!(a[annotations::PART], part);
            }

            // The config blob: effective metadata, plus name and base.
            let config = config_json(&fake, &tagged).await;
            assert_eq!(config["variant"]["name"], entry.name.as_str());
            assert_eq!(
                config["variant"]["base_sha256"],
                m.sha256.as_deref().unwrap()
            );
            assert_eq!(config["variant"]["default"], entry.name == "standard");
            assert_eq!(config["sha256"], v.sha256.as_str());
            let effective = m.effective(Some(v));
            assert_eq!(config["memory"], serde_json::json!(effective.memory));
            assert_eq!(
                config["first_boot_script"],
                serde_json::json!(effective.first_boot_script)
            );
        }

        // Every blob went up once; a variant's uploads are its overlay's.
        let puts = fake.puts.lock().unwrap().clone();
        let mut unique = puts.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(puts.len(), unique.len(), "a blob was uploaded twice");
        assert_eq!(report.base.uploaded + report.base.reused, base.layers.len());
        for (name, count) in &report.variants {
            let layout = arch_manifest(&fake, &variant_tag("3.20", name))
                .await
                .variant_layout()
                .unwrap();
            assert_eq!(count.uploaded + count.reused, layout.overlay.len());
            assert!(count.uploaded > 0);
            for d in &layout.base {
                let at = puts.iter().position(|p| p == &d.digest).unwrap();
                assert!(
                    at < report.base.uploaded,
                    "base chunk {} uploaded outside the base's push",
                    d.digest
                );
            }
        }

        // A re-push uploads nothing.
        let again = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &work.path().join("tmpl"),
                SMALL_CHUNKS,
                "x86_64",
                &work.path().join("push2"),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(again.base.uploaded, 0);
        assert!(again.variants.iter().all(|(_, c)| c.uploaded == 0));
    }

    /// A stale variant is not published.
    #[tokio::test]
    async fn a_stale_variant_is_not_pushed() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let mut m = variant_template(&tdir);
        m.variants[1].base_sha256 = "00".repeat(32);
        m.write_to(&tdir.join(META_FILE)).unwrap();
        let err = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                SMALL_CHUNKS,
                "x86_64",
                &work.path().join("p"),
                None,
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("`extra`") && err.contains("stale"), "{err}");
    }

    fn store_in(work: &Path, name: &str) -> TemplateStore {
        let root = work.join(name);
        std::fs::create_dir_all(&root).unwrap();
        TemplateStore::new(root)
    }

    #[tokio::test]
    async fn pull_refuses_untrusted_names_scripts_and_base_backing() {
        for case in 0..5 {
            let fake = std::sync::Arc::new(FakeRegistry::default());
            let work = tempfile::tempdir().unwrap();
            let tdir = work.path().join("tmpl");
            let mut m = meta("x86_64");
            let mut disk = b"raw disk".to_vec();
            let expected = match case {
                0 => {
                    m.name = "../escape".into();
                    "path component"
                }
                1 => {
                    m.version = "../escape".into();
                    "path component"
                }
                2 => {
                    m.first_boot_script = Some("fn main(lab) {}".into());
                    "first_boot_script refused"
                }
                3 => {
                    m.name = "a".repeat(129);
                    "path component"
                }
                _ => {
                    disk = vec![0; 120];
                    disk[..4].copy_from_slice(b"QFI\xfb");
                    disk[4..8].copy_from_slice(&3u32.to_be_bytes());
                    disk[8..16].copy_from_slice(&104u64.to_be_bytes());
                    disk[16..20].copy_from_slice(&4u32.to_be_bytes());
                    "base disk must not have a backing file"
                }
            };
            m.sha256 = Some(hex::encode(sha2::Sha256::digest(&disk)));
            make_template(&tdir, &m, &disk);
            registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
                .push(
                    &tdir,
                    SMALL_CHUNKS,
                    "x86_64",
                    &work.path().join("push"),
                    None,
                    None,
                )
                .await
                .unwrap();
            let store = store_in(work.path(), "victim");
            let err = pull_want(
                &fake,
                "ghcr.io/owner/alpine:3.20",
                &store,
                &VariantWant::default(),
            )
            .await
            .unwrap_err();
            assert!(
                format!("{err:#}").contains(expected),
                "case {case}: {err:#}"
            );
            assert!(store.list().unwrap().is_empty());
        }
    }

    /// The fake registry behind the path handling of the real transport:
    /// the repository goes into a request URL, and the URL parser removes
    /// dot segments from it, so the repository that answers is the
    /// normalised one.
    struct DotSegmentsRemoved(std::sync::Arc<FakeRegistry>);

    impl DotSegmentsRemoved {
        fn repo(r: &str) -> String {
            let url = reqwest::Url::parse(&format!("https://registry.test/v2/{r}/end")).unwrap();
            url.path()
                .strip_prefix("/v2/")
                .and_then(|p| p.strip_suffix("/end"))
                .unwrap_or_else(|| panic!("`{r}` leaves the /v2/ path: {url}"))
                .to_string()
        }
    }

    #[async_trait::async_trait]
    impl Transport for DotSegmentsRemoved {
        async fn blob_exists(&self, r: &str, d: &str) -> Result<bool> {
            self.0.blob_exists(&Self::repo(r), d).await
        }
        async fn get_blob(&self, r: &str, d: &str) -> Result<Vec<u8>> {
            self.0.get_blob(&Self::repo(r), d).await
        }
        async fn put_blob(&self, r: &str, d: &str, data: Vec<u8>) -> Result<()> {
            self.0.put_blob(&Self::repo(r), d, data).await
        }
        async fn put_blob_file(&self, r: &str, d: &str, p: &Path) -> Result<()> {
            self.0.put_blob_file(&Self::repo(r), d, p).await
        }
        async fn get_manifest(&self, r: &str, rf: &str) -> Result<Option<Fetched>> {
            self.0.get_manifest(&Self::repo(r), rf).await
        }
        async fn try_put_manifest(
            &self,
            r: &str,
            rf: &str,
            mt: &str,
            b: Vec<u8>,
            condition: WriteCondition<'_>,
        ) -> Result<Option<String>> {
            self.0
                .try_put_manifest(&Self::repo(r), rf, mt, b, condition)
                .await
        }
        async fn list_tags(&self, r: &str) -> Result<Vec<String>> {
            self.0.list_tags(&Self::repo(r)).await
        }
        async fn list_catalog(&self) -> Result<Vec<String>> {
            self.0.list_catalog().await
        }
    }

    /// Config review F2. `ghcr.io/other/tpl` is in no trust list and its
    /// template has a `first_boot_script`. Named through `..` segments under
    /// the default trusted namespace, its text starts with that namespace
    /// and its requests reach `other/tpl`. The reference is built as a value
    /// here, because `Reference::parse` refuses it: the trust check must
    /// refuse the script without that.
    #[tokio::test]
    async fn a_dot_segment_reference_does_not_run_another_repositorys_script() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        let mut m = meta("x86_64");
        let disk = b"raw disk".to_vec();
        m.first_boot_script = Some("fn main(lab) {}".into());
        m.sha256 = Some(hex::encode(sha2::Sha256::digest(&disk)));
        make_template(&tdir, &m, &disk);
        registry_with_fake("ghcr.io/other/tpl:1", fake.clone())
            .push(
                &tdir,
                SMALL_CHUNKS,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();

        let trusted = crate::config::host::HostConfig::default().trusted_template_repositories;
        assert!(trusted.contains(&"ghcr.io/vmlabdev/vmlab-templates/".to_string()));
        let reference = Reference {
            host: "ghcr.io".into(),
            repository: "vmlabdev/vmlab-templates/../../other/tpl".into(),
            tag: "1".into(),
        };
        let store = store_in(work.path(), "victim");
        let err = Registry::with_transport(reference, Box::new(DotSegmentsRemoved(fake.clone())))
            .pull_with_progress(
                Some("x86_64"),
                &store,
                &store.root().join(".oci-pull").join("f2"),
                false,
                &VariantWant::default(),
                &mut |_| {},
            )
            .await
            .expect_err("the script of a repository outside the trust list is refused");
        assert!(
            format!("{err:#}").contains("first_boot_script refused"),
            "{err:#}"
        );
        assert!(store.list().unwrap().is_empty());
    }

    async fn pull_want(
        fake: &std::sync::Arc<FakeRegistry>,
        reference: &str,
        store: &TemplateStore,
        want: &VariantWant,
    ) -> Result<(TemplateMeta, usize)> {
        let mut chunks = 0;
        let meta = registry_with_fake(reference, fake.clone())
            .pull_with_progress(
                Some("x86_64"),
                store,
                &store
                    .root()
                    .join(".oci-pull")
                    .join(rand::random::<u32>().to_string()),
                false,
                want,
                &mut |p| chunks = p.chunks,
            )
            .await?;
        Ok((meta, chunks))
    }

    /// What a pull put in the store: the version's variant names, and
    /// whether each disk is byte-for-byte the pushed one, its overlay backed
    /// on `../../disk.qcow2`.
    fn assert_pulled(store: &TemplateStore, pushed: &Path, want: &[&str]) -> TemplateMeta {
        let v = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap();
        assert_eq!(
            v.meta
                .variants
                .iter()
                .map(|v| v.name.as_str())
                .collect::<Vec<_>>(),
            want
        );
        assert_eq!(
            std::fs::read(&v.disk_path).unwrap(),
            std::fs::read(pushed.join(DISK_FILE)).unwrap()
        );
        for name in want {
            let disk = v.variant_disk(name);
            assert_eq!(
                std::fs::read(&disk).unwrap(),
                std::fs::read(pushed.join(variant_disk_rel(name))).unwrap(),
                "variant {name}"
            );
            assert_eq!(
                crate::template::store::qcow2_backing_file(&disk)
                    .unwrap()
                    .as_deref(),
                Some("../../disk.qcow2")
            );
        }
        v.meta
    }

    /// A variant-bearing base pushed before any variant was built keeps its
    /// `variants_expected` marker through the registry: the pulled version
    /// refuses a lab, as the pushed one did, and still serves a build its
    /// `#base`.
    #[tokio::test]
    async fn a_pulled_unbuilt_base_keeps_its_marker() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let tdir = work.path().join("tmpl");
        std::fs::create_dir_all(&tdir).unwrap();
        run(
            &tdir,
            "qemu-img",
            &["create", "-q", "-f", "qcow2", DISK_FILE, "4M"],
        );
        let mut m = meta("x86_64");
        m.sha256 = Some(sha256_file(&tdir.join(DISK_FILE)).unwrap());
        m.variants_expected = true;
        m.write_to(&tdir.join(META_FILE)).unwrap();
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                SMALL_CHUNKS,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();
        let config = config_json(&fake, &arch_manifest(&fake, "3.20").await).await;
        assert_eq!(config["variants_expected"], serde_json::Value::Bool(true));

        let store = store_in(work.path(), "pulled");
        pull_want(
            &fake,
            "ghcr.io/owner/alpine:3.20",
            &store,
            &VariantWant::default(),
        )
        .await
        .unwrap();
        let held = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap();
        assert!(held.meta.variants_expected);
        assert!(held.meta.variants.is_empty());
        let err = store
            .resolve("x86_64", "alpine", Some("3.20"), None, Purpose::Lab)
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("variants are not built yet"),
            "{err:#}"
        );
        store
            .resolve(
                "x86_64",
                "alpine",
                Some("3.20"),
                Some(&crate::config::model::VariantRef::Base),
                Purpose::Build,
            )
            .unwrap();
    }

    /// `#<variant>` brings the base, the default and the variant named; the
    /// pulled blocks resolve to the effective metadata the pushed ones did.
    /// A bare reference brings the default; `--all-variants` every one. A
    /// name the template does not have is refused, naming those it does.
    #[tokio::test]
    async fn pull_a_variant_into_an_empty_store() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let (m, _) = push_variants(&fake, work.path()).await;
        let pushed = work.path().join("tmpl");
        let reference = "ghcr.io/owner/alpine:3.20";

        let store = store_in(work.path(), "named");
        pull_want(
            &fake,
            reference,
            &store,
            &VariantWant::of(Some(&VariantRefNamed("extra"))),
        )
        .await
        .unwrap();
        let pulled = assert_pulled(&store, &pushed, &["standard", "extra"]);
        for v in &m.variants {
            let got = pulled.variant(&v.name).unwrap();
            assert_eq!(pulled.effective(Some(got)), {
                let mut e = m.effective(Some(v));
                e.origin = pulled.origin.clone();
                e.pulled_from = pulled.pulled_from.clone();
                e.registry = pulled.registry.clone();
                e
            });
            assert_eq!(got.description, v.description);
            assert_eq!(got.default, v.default);
        }
        let r = store
            .resolve(
                "x86_64",
                "alpine",
                Some("3.20"),
                Some(&VariantRefNamed("extra")),
                Purpose::Lab,
            )
            .unwrap();
        assert_eq!(r.meta.memory, Some(8 << 30));

        let bare = store_in(work.path(), "bare");
        pull_want(&fake, reference, &bare, &VariantWant::default())
            .await
            .unwrap();
        assert_pulled(&bare, &pushed, &["standard"]);
        let r = bare
            .resolve("x86_64", "alpine", Some("3.20"), None, Purpose::Lab)
            .unwrap();
        assert_eq!(r.variant.as_deref(), Some("standard"));

        // `latest` resolves the same way.
        let all = store_in(work.path(), "all");
        pull_want(
            &fake,
            "ghcr.io/owner/alpine:latest",
            &all,
            &VariantWant::all(),
        )
        .await
        .unwrap();
        assert_pulled(&all, &pushed, &["standard", "extra"]);

        let none = store_in(work.path(), "unknown");
        let err = pull_want(
            &fake,
            reference,
            &none,
            &VariantWant::of(Some(&VariantRefNamed("nope"))),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("no variant `nope`") && err.contains("standard (default), extra"),
            "{err}"
        );
        assert!(none.list().unwrap().is_empty());
    }

    #[allow(non_snake_case)]
    fn VariantRefNamed(n: &str) -> crate::config::model::VariantRef {
        crate::config::model::VariantRef::Named(n.into())
    }

    use crate::template::store::Purpose;

    #[tokio::test]
    async fn a_variant_pulled_into_a_held_version_keeps_its_published_metadata() {
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let published = work.path().join("tmpl");
        let mut meta = variant_template(&published);
        let disk = std::fs::read(published.join(DISK_FILE)).unwrap();
        meta.cpus = Some(4);
        meta.write_to(&published.join(META_FILE)).unwrap();
        let reference = "ghcr.io/owner/alpine:3.20";
        registry_with_fake(reference, fake.clone())
            .push(
                &published,
                SMALL_CHUNKS,
                "x86_64",
                &work.path().join("push"),
                None,
                None,
            )
            .await
            .unwrap();
        let variant = VariantRefNamed("extra");
        for (name, script) in [("plain", None), ("scripted", Some("fn main(lab) {}"))] {
            let staged = work.path().join("local");
            let mut held = meta.clone();
            held.variants.clear();
            held.cpus = Some(2);
            held.first_boot_script = script.map(str::to_owned);
            make_template(&staged, &held, &disk);
            let store = store_in(work.path(), name);
            store.install(&staged, &held, false).unwrap();

            pull_want(&fake, reference, &store, &VariantWant::of(Some(&variant)))
                .await
                .unwrap();

            let installed = store
                .installed(&meta.arch, &meta.name, &meta.version)
                .unwrap()
                .unwrap();
            assert_eq!(installed.meta.cpus, Some(2));
            assert_eq!(installed.meta.first_boot_script.as_deref(), script);
            let selected = installed.select(Some(&variant), Purpose::Lab).unwrap();
            assert_eq!(selected.meta.cpus, Some(4));
            assert_eq!(selected.meta.first_boot_script, None);
        }
    }

    /// A variant pulled onto a version the store holds merges into its
    /// `template.wcl`, keeping the variant already there, and downloads only
    /// its overlay — never the base again.
    #[tokio::test]
    async fn a_pulled_variant_merges_into_the_held_version() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        push_variants(&fake, work.path()).await;
        let pushed = work.path().join("tmpl");
        let reference = "ghcr.io/owner/alpine:3.20";
        let store = store_in(work.path(), "store");

        pull_want(&fake, reference, &store, &VariantWant::default())
            .await
            .unwrap();
        assert_pulled(&store, &pushed, &["standard"]);
        let before = std::fs::metadata(
            store
                .resolve_version("x86_64", "alpine", None)
                .unwrap()
                .disk_path,
        )
        .unwrap()
        .modified()
        .unwrap();

        let (_, chunks) = pull_want(
            &fake,
            reference,
            &store,
            &VariantWant::of(Some(&VariantRefNamed("extra"))),
        )
        .await
        .unwrap();
        let extra = arch_manifest(&fake, &variant_tag("3.20", "extra"))
            .await
            .variant_layout()
            .unwrap();
        assert_eq!(
            chunks,
            extra.overlay.len(),
            "only the overlay's chunks downloaded"
        );
        let merged = assert_pulled(&store, &pushed, &["standard", "extra"]);
        assert_eq!(merged.default_variant().unwrap().name, "standard");
        assert_eq!(
            std::fs::metadata(
                store
                    .resolve_version("x86_64", "alpine", None)
                    .unwrap()
                    .disk_path
            )
            .unwrap()
            .modified()
            .unwrap(),
            before,
            "the base was left alone"
        );

        // Everything held: nothing downloads.
        let (_, chunks) = pull_want(&fake, reference, &store, &VariantWant::all())
            .await
            .unwrap();
        assert_eq!(chunks, 0);
    }

    /// Rebuild `standard` in the pushed template directory with other data
    /// and push it again onto the same version tag, as `template build
    /// --variant` followed by a push does. Returns the new overlay's digest.
    async fn push_rebuilt_standard(fake: &std::sync::Arc<FakeRegistry>, work: &Path) -> String {
        let tdir = work.join("tmpl");
        let overlay = tdir.join(variant_disk_rel("standard"));
        run(
            overlay.parent().unwrap(),
            "qemu-io",
            &["-c", "write -q -P 0x33 2M 128k", DISK_FILE],
        );
        let rebuilt = sha256_file(&overlay).unwrap();
        let mut m = TemplateMeta::read_from(&tdir.join(META_FILE)).unwrap();
        m.variants
            .iter_mut()
            .find(|v| v.name == "standard")
            .unwrap()
            .sha256 = rebuilt.clone();
        m.write_to(&tdir.join(META_FILE)).unwrap();
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .push(
                &tdir,
                SMALL_CHUNKS,
                "x86_64",
                &work.join("push-again"),
                None,
                Some(LATEST),
            )
            .await
            .unwrap();
        rebuilt
    }

    /// Review templates-registry F1: a pull into a version the store holds
    /// brings the default variant along, and the registry's default was
    /// rebuilt since. The held overlay has a clone on it, so it stays as it
    /// is — the clone is a delta against it — and the variant asked for
    /// still arrives.
    #[tokio::test]
    async fn a_pull_does_not_replace_a_variant_a_clone_is_backed_by() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        push_variants(&fake, work.path()).await;
        let reference = "ghcr.io/owner/alpine:3.20";
        let store = store_in(work.path(), "store");
        pull_want(&fake, reference, &store, &VariantWant::default())
            .await
            .unwrap();
        let held = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap()
            .variant_disk("standard");
        let digest_a = sha256_file(&held).unwrap();

        // Lab A's clone of the default variant.
        let clone = work.path().join("clone.qcow2");
        run(
            work.path(),
            "qemu-img",
            &[
                "create",
                "-q",
                "-f",
                "qcow2",
                "-b",
                held.to_str().unwrap(),
                "-F",
                "qcow2",
                clone.to_str().unwrap(),
            ],
        );

        let digest_b = push_rebuilt_standard(&fake, work.path()).await;
        assert_ne!(digest_a, digest_b);

        // Lab B asks for a variant the store lacks.
        let (meta, _) = pull_want(
            &fake,
            reference,
            &store,
            &VariantWant::of(Some(&VariantRefNamed("extra"))),
        )
        .await
        .unwrap();
        assert_eq!(
            sha256_file(&held).unwrap(),
            digest_a,
            "the overlay under the clone was replaced"
        );
        assert_eq!(meta.variant("standard").unwrap().sha256, digest_a);
        assert!(meta.variant("extra").is_some(), "the variant asked for");
        assert_eq!(
            crate::template::store::qcow2_backing_file(&clone)
                .unwrap()
                .as_deref(),
            held.to_str()
        );
    }

    fn in_use_saying(why: Option<&'static str>) -> crate::template::build::InUse {
        std::sync::Arc::new(move |_| Box::pin(async move { why.map(str::to_string) }))
    }

    async fn pull_guarded(
        fake: &std::sync::Arc<FakeRegistry>,
        store: &TemplateStore,
        want: &VariantWant,
        in_use: crate::template::build::InUse,
    ) -> Result<TemplateMeta> {
        registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .guarding(in_use)
            .pull_with_progress(
                Some("x86_64"),
                store,
                &store
                    .root()
                    .join(".oci-pull")
                    .join(rand::random::<u32>().to_string()),
                false,
                want,
                &mut |_| {},
            )
            .await
    }

    /// The other two answers to a rebuilt variant (F1): a pull that asks for
    /// the variant itself is refused while a clone is backed by the held
    /// overlay, naming the clone and leaving the store as it was; and once
    /// the in-use check finds none, the pull replaces the overlay.
    #[tokio::test]
    async fn a_pull_replaces_a_rebuilt_variant_only_when_no_clone_is_backed_by_it() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        push_variants(&fake, work.path()).await;
        let store = store_in(work.path(), "store");
        let free = in_use_saying(None);
        pull_guarded(&fake, &store, &VariantWant::default(), free.clone())
            .await
            .unwrap();
        let held = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap()
            .variant_disk("standard");
        let digest_a = sha256_file(&held).unwrap();
        let digest_b = push_rebuilt_standard(&fake, work.path()).await;

        let busy = in_use_saying(Some("the clone of machine a/web is backed by it"));
        let asked = VariantWant::of(Some(&VariantRefNamed("standard")));
        let err = pull_guarded(&fake, &store, &asked, busy.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("x86_64/alpine@3.20#standard") && err.contains("a/web"),
            "{err}"
        );
        assert_eq!(sha256_file(&held).unwrap(), digest_a);

        // Brought along as the default only: kept, and the pull goes on.
        let meta = pull_guarded(&fake, &store, &VariantWant::default(), busy)
            .await
            .unwrap();
        assert_eq!(meta.variant("standard").unwrap().sha256, digest_a);
        assert_eq!(sha256_file(&held).unwrap(), digest_a);

        let meta = pull_guarded(&fake, &store, &asked, free).await.unwrap();
        assert_eq!(meta.variant("standard").unwrap().sha256, digest_b);
        assert_eq!(sha256_file(&held).unwrap(), digest_b);
    }

    /// Review templates-registry F13: a pull is aborted while its install
    /// runs on the blocking thread. The work directory must stay until that
    /// install ends, and the install must complete.
    #[tokio::test]
    async fn a_cancelled_pull_keeps_its_work_directory_until_the_install_ends() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        push_variants(&fake, work.path()).await;
        let store = store_in(work.path(), "store");
        pull_guarded(&fake, &store, &VariantWant::default(), in_use_saying(None))
            .await
            .unwrap();
        let held = store
            .resolve_version("x86_64", "alpine", Some("3.20"))
            .unwrap()
            .variant_disk("standard");
        let digest_b = push_rebuilt_standard(&fake, work.path()).await;

        let op = std::sync::Arc::new(
            crate::template::oci_bridge::fresh_work_dir(&store.root().join(".oci-pull")).unwrap(),
        );
        let op_dir = op.path().to_path_buf();
        let staged = op_dir.join("staging").join(variant_disk_rel("standard"));

        // The pull asks the in-use check twice: before the download, and on
        // the install thread once the overlay is staged, before it moves
        // into the store. The second says where it is and waits there.
        let (reached_tx, mut reached) = tokio::sync::mpsc::unbounded_channel();
        let (release, released) = tokio::sync::watch::channel(false);
        let seen = staged.clone();
        let in_use: crate::template::build::InUse = std::sync::Arc::new(move |_| {
            let reached_tx = reached_tx.clone();
            let mut released = released.clone();
            let installing = seen.is_file();
            Box::pin(async move {
                if installing {
                    let _ = reached_tx.send(());
                    let _ = released.wait_for(|go| *go).await;
                }
                None
            })
        });

        let registry = registry_with_fake("ghcr.io/owner/alpine:3.20", fake.clone())
            .guarding(in_use)
            .holding(op);
        let (task_store, task_dir) = (store.clone(), op_dir.clone());
        let task = tokio::spawn(async move {
            let asked = VariantWant::of(Some(&VariantRefNamed("standard")));
            registry
                .pull_with_progress(
                    Some("x86_64"),
                    &task_store,
                    &task_dir,
                    false,
                    &asked,
                    &mut |_| {},
                )
                .await
        });
        reached.recv().await.expect("the install asks the check");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());

        assert!(
            staged.is_file(),
            "the cancel removed {} under the running install",
            staged.display()
        );

        // The install goes on, and the directory goes when it has ended.
        release.send(true).unwrap();
        while op_dir.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(sha256_file(&held).unwrap(), digest_b);
    }

    #[tokio::test]
    async fn a_variant_config_naming_another_base_is_refused() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let (meta, _) = push_variants(&fake, work.path()).await;
        let repo = "owner/alpine";
        let registry = registry_with_fake("ghcr.io/owner/alpine:forged", fake.clone());

        // Recompute every descriptor so only the config's base identity is wrong.
        let mut base = arch_manifest(&fake, "3.20").await;
        let (mut entries, default) = base.variants().unwrap();
        let name = "standard";
        let mut vm = arch_manifest(&fake, &variant_tag("3.20", name)).await;
        let mut config = TemplateConfig::from_variant(&meta, meta.variant(name).unwrap());
        config.variant.as_mut().unwrap().base_sha256 = "00".repeat(32);
        vm.config = registry.put_config(repo, &config).await.unwrap();
        let entry = entries.iter_mut().find(|e| e.name == name).unwrap();
        entry.manifest = fake
            .put_manifest(
                repo,
                "wrong-base",
                &vm.media_type,
                serde_json::to_vec(&vm).unwrap(),
            )
            .await
            .unwrap();
        base.set_variants(&entries, default.as_deref());
        fake.put_manifest(
            repo,
            "forged",
            &base.media_type,
            serde_json::to_vec(&base).unwrap(),
        )
        .await
        .unwrap();

        let store = store_in(work.path(), "store");
        let err = registry
            .pull_with_progress(
                Some("x86_64"),
                &store,
                &work.path().join("pull"),
                false,
                &VariantWant::default(),
                &mut |_| panic!("unexpected chunk download"),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("base_sha256"), "{err:#}");
        assert!(store.list().unwrap().is_empty());
    }

    /// A corrupt overlay chunk fails the pull on its digest, and nothing of
    /// the version is installed.
    #[tokio::test]
    async fn a_corrupt_variant_chunk_fails_the_pull() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        push_variants(&fake, work.path()).await;
        let extra = arch_manifest(&fake, &variant_tag("3.20", "extra"))
            .await
            .variant_layout()
            .unwrap();
        let target = key("owner/alpine", &extra.overlay[0].digest);
        fake.blobs.lock().unwrap().get_mut(&target).unwrap()[0] ^= 0xFF;

        let store = store_in(work.path(), "store");
        let err = pull_want(
            &fake,
            "ghcr.io/owner/alpine:3.20",
            &store,
            &VariantWant::of(Some(&VariantRefNamed("extra"))),
        )
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("digest mismatch"), "{err:#}");
        assert!(store.list().unwrap().is_empty(), "nothing installed");
    }

    /// What a client that predates variants sees at the version tag: the
    /// base manifest, whose layers are the base's chunks alone and assemble
    /// to the base's digest, and a config blob it reads as before. The
    /// variant annotations are simply more annotations.
    #[tokio::test]
    async fn an_old_client_pulls_the_base_alone() {
        if !have_qemu_tools() {
            return;
        }
        let fake = std::sync::Arc::new(FakeRegistry::default());
        let work = tempfile::tempdir().unwrap();
        let (m, _) = push_variants(&fake, work.path()).await;
        let base = arch_manifest(&fake, "3.20").await;
        // The old algorithm: every layer in order, assembled, checked whole.
        let dir = work.path().join("old");
        std::fs::create_dir_all(&dir).unwrap();
        let mut paths = Vec::new();
        for (i, d) in base.layers_in_order().iter().enumerate() {
            let p = dir.join(format!("{i}.zst"));
            std::fs::write(&p, fake.get_blob("owner/alpine", &d.digest).await.unwrap()).unwrap();
            let size = d.annotations.as_ref().unwrap()[annotations::CHUNK_UNCOMPRESSED_SIZE]
                .parse()
                .unwrap();
            paths.push((p, size));
        }
        chunking::assemble(&paths, &dir.join(DISK_FILE)).unwrap();
        chunking::verify_whole(&dir.join(DISK_FILE), base.whole_digest().unwrap()).unwrap();
        assert_eq!(
            std::fs::read(dir.join(DISK_FILE)).unwrap(),
            std::fs::read(work.path().join("tmpl").join(DISK_FILE)).unwrap()
        );
        // Its config blob, read as an old client's would.
        let mut config = config_json(&fake, &base).await;
        config
            .as_object_mut()
            .unwrap()
            .retain(|k, _| k != "variant");
        let old: TemplateConfig = serde_json::from_value(config).unwrap();
        let old = old.into_meta(None).unwrap();
        assert!(old.variants.is_empty());
        assert_eq!(old.sha256, m.sha256);

        // And a variant's tag holds nothing such a client would install: no
        // whole-image digest, which it refuses.
        assert!(
            arch_manifest(&fake, &variant_tag("3.20", "extra"))
                .await
                .whole_digest()
                .is_none()
        );
    }

    #[test]
    fn variant_tags_are_told_from_versions() {
        assert_eq!(variant_tag("3.23.10", "extra"), "3.23.10--extra");
        assert!(is_variant_tag("3.23.10--extra"));
        assert!(!is_variant_tag("3.23.10"));
        assert!(!is_variant_tag("latest"));
        assert!(!is_variant_tag("1.2-rc1"));
    }
}
