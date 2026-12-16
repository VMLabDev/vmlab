//! Resolving and pulling container images into the [`ImageCache`].
//!
//! [`ensure_container_image`] mirrors the template path's
//! [`crate::oci::client::ensure_registry_template`]: a digest selector (or a
//! tag whose cached resolution is still installed) is satisfied fully
//! offline; a tag is otherwise re-resolved against the registry, falling
//! back to the cached resolution — with a warning — when the registry is
//! unreachable. A fresh pull resolves the platform manifest (multi-arch
//! index aware), verifies every blob digest as it streams, flattens the
//! layers to a squashfs (verifying `diff_ids`), and installs the result
//! under the manifest digest.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail, ensure};

use super::cache::{CONFIG_FILE, ImageCache, MANIFEST_FILE, ROOTFS_FILE};
use super::flatten::{CancelOnDrop, flatten_to_squashfs};
use super::model::{ImageConfig, oci_arch};
use super::reference::{ImageReference, Selector, parse_image_reference};
use crate::oci::auth;
use crate::oci::client::{HttpTransport, Transport, digest_of, sum_sizes};
use crate::oci::manifest::{Descriptor, ImageIndex, ManifestOrIndex, parse_manifest_or_index};

/// Progress of an image pull's layer-download phase (the shape mirrors the
/// template pull's [`crate::oci::client::PullProgress`]). Byte counts are
/// compressed (what is actually transferred); `layer` counts completed
/// layers (0 at the start, `layers` when done), with intra-layer byte
/// updates streamed in between.
#[derive(Debug, Clone, Copy)]
pub struct ImagePullProgress {
    pub layer: usize,
    pub layers: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// A resolved, cached container image.
#[derive(Debug, Clone)]
pub struct PulledImage {
    /// The `sha256:<hex>` digest of the platform manifest — the image's
    /// cache identity.
    pub manifest_digest: String,
    /// The parsed image config (runtime defaults, platform).
    pub config: ImageConfig,
    /// The flattened root filesystem (`rootfs.sqfs`) in the cache.
    pub rootfs_image: PathBuf,
}

/// Offline-only check: `Some` when `reference` pins a digest that is already
/// flattened in the cache. Tag references always return `None` — without the
/// registry we cannot know what they point at (the digest pin persisted in
/// lab state is what makes previously-pulled containers hit this).
pub fn cached_container_image(
    reference: &str,
    arch: &str,
    cache: &ImageCache,
) -> Result<Option<PulledImage>> {
    let reference = parse_image_reference(reference)?;
    match &reference.selector {
        Selector::Digest(d) => load_cached_selector(cache, d, oci_arch(arch)?),
        Selector::Tag(_) => Ok(None),
    }
}

/// Resolve `reference` for vmlab `arch` against `cache`, pulling from the
/// registry only when the image is not already installed. `progress` fires
/// during the layer download (never when the image is cached).
pub async fn ensure_container_image(
    reference: &str,
    arch: &str,
    cache: &ImageCache,
    progress: &mut (dyn FnMut(ImagePullProgress) + Send),
) -> Result<PulledImage> {
    let reference = parse_image_reference(reference)?;
    // A cached digest selector needs no transport (and no credentials).
    if let Selector::Digest(digest) = &reference.selector
        && let Some(image) = load_cached_selector(cache, digest, oci_arch(arch)?)?
    {
        return Ok(image);
    }
    let credential = auth::resolve(&reference.host)?;
    let transport = HttpTransport::new(reference.host.clone(), credential)?;
    pull_with_transport(&reference, arch, cache, &transport, progress).await
}

/// The transport-injectable core of [`ensure_container_image`] (tests drive
/// it with a fake registry, mirroring `Registry::with_transport`).
pub(crate) async fn pull_with_transport(
    reference: &ImageReference,
    arch: &str,
    cache: &ImageCache,
    transport: &dyn Transport,
    progress: &mut (dyn FnMut(ImagePullProgress) + Send),
) -> Result<PulledImage> {
    let repo = &reference.repository;
    let want_arch = oci_arch(arch)?;

    // 1. Resolve the selector to the top-level manifest/index bytes.
    let fetched = match &reference.selector {
        Selector::Digest(d) => {
            if let Some(image) = load_cached_selector(cache, d, want_arch)? {
                return Ok(image); // content-addressed: fully offline
            }
            let f = transport
                .get_manifest(repo, d)
                .await
                .with_context(|| format!("resolving {reference}"))?
                .ok_or_else(|| anyhow!("{reference} not found in the registry"))?;
            let got = digest_of(&f.body);
            if !got.eq_ignore_ascii_case(d) {
                bail!("{reference}: registry returned a document with digest {got}");
            }
            f
        }
        Selector::Tag(tag) => match transport.get_manifest(repo, tag).await {
            Ok(Some(f)) => f,
            Ok(None) => bail!("{reference} not found in the registry"),
            Err(e) => {
                // Offline fallback: the digest this tag last resolved to.
                if let Some(d) = cache.resolved_ref(&reference.host, repo, tag)
                    && let Some(image) = load_cached(cache, &d)?
                {
                    tracing::warn!(
                        "cannot reach {}: {e:#} — using cached {d} for {reference}",
                        reference.host
                    );
                    return Ok(image);
                }
                return Err(e).with_context(|| format!("resolving {reference}"));
            }
        },
    };
    let top_digest = digest_of(&fetched.body);

    // 2. Resolve to the single platform manifest (index-aware).
    let (manifest, manifest_digest, manifest_bytes) = match parse_manifest_or_index(&fetched.body)?
    {
        ManifestOrIndex::Manifest(m) => (m, top_digest.clone(), fetched.body),
        ManifestOrIndex::Index(index) => {
            let desc = resolve_platform(&index, want_arch).ok_or_else(|| {
                let platforms: Vec<String> = index
                    .manifests
                    .iter()
                    .filter_map(|d| d.platform.as_ref())
                    .map(|p| format!("{}/{}", p.os, p.architecture))
                    .collect();
                anyhow!(
                    "{reference} has no linux/{want_arch} image (available: {})",
                    platforms.join(", ")
                )
            })?;
            let digest = desc.digest.clone();
            if let Some(image) = load_cached(cache, &digest)? {
                record_resolution(cache, reference, &top_digest, want_arch, &digest)?;
                return Ok(image);
            }
            let f = transport
                .get_manifest(repo, &digest)
                .await?
                .ok_or_else(|| anyhow!("manifest {digest} missing from registry"))?;
            let got = digest_of(&f.body);
            if !got.eq_ignore_ascii_case(&digest) {
                bail!("manifest {digest} digest mismatch: got {got}");
            }
            match parse_manifest_or_index(&f.body)? {
                ManifestOrIndex::Manifest(m) => (m, digest, f.body),
                ManifestOrIndex::Index(_) => bail!("index entry {digest} is itself an index"),
            }
        }
    };
    if let Some(image) = load_cached(cache, &manifest_digest)? {
        record_resolution(cache, reference, &top_digest, want_arch, &manifest_digest)?;
        return Ok(image);
    }

    // 3. Config blob: verify, parse, and refuse anything but linux.
    let config_bytes = transport
        .get_blob(repo, &manifest.config.digest)
        .await
        .context("downloading image config blob")?;
    let got = digest_of(&config_bytes);
    if !got.eq_ignore_ascii_case(&manifest.config.digest) {
        bail!("image config blob digest mismatch: got {got}");
    }
    let config: ImageConfig = serde_json::from_slice(&config_bytes)
        .with_context(|| format!("malformed image config for {reference}"))?;
    if config.os != "linux" {
        bail!(
            "{reference} is a {} image — vmlab containers only run linux images",
            config.os
        );
    }
    // Defence in depth for the plain-manifest path, which has no index keying.
    if config.architecture != want_arch {
        bail!(
            "{reference} is linux/{} but linux/{want_arch} was requested",
            config.architecture
        );
    }
    ensure!(
        config.rootfs.diff_ids.len() == manifest.layers.len(),
        "{reference}: manifest has {} layers but the config lists {} diff_ids",
        manifest.layers.len(),
        config.rootfs.diff_ids.len()
    );

    // 4. Hold each layer blob by a hard link in this pull's staging dir,
    // downloading the ones the cache does not have (a failed earlier attempt
    // keeps its blobs), verifying each compressed digest as it streams. The
    // flatten reads only these links, so another pull removing a shared
    // blob from the cache cannot take it away (F14). The links get a staging
    // dir of their own: `staging` becomes the image directory.
    let staging = std::sync::Arc::new(cache.staging_dir()?);
    let holds = cache.staging_dir()?;
    let layers_total = manifest.layers.len();
    let bytes_total = sum_sizes(manifest.layers.iter().map(|d| d.size))?;
    let mut bytes_done: u64 = 0;
    progress(ImagePullProgress {
        layer: 0,
        layers: layers_total,
        bytes_done,
        bytes_total,
    });
    let mut layer_files: Vec<(PathBuf, String)> = Vec::new();
    for (i, layer) in manifest.layers.iter().enumerate() {
        let hold = holds.path().join(format!("layer-{i:04}"));
        if !cache.hold_blob(&layer.digest, &hold)? {
            // The checked total bounds every prefix, but the server can
            // stream more than it declared for this layer.
            let mut on_bytes = |n: u64| {
                progress(ImagePullProgress {
                    layer: i,
                    layers: layers_total,
                    bytes_done: bytes_done + n.min(layer.size),
                    bytes_total,
                });
            };
            transport
                .get_blob_to_file(repo, &layer.digest, &hold, None, &mut on_bytes)
                .await
                .with_context(|| format!("downloading layer {i} of {reference}"))?;
            cache.install_blob(&hold, &layer.digest)?;
        }
        layer_files.push((hold, layer.media_type.clone()));
        bytes_done += layer.size;
        progress(ImagePullProgress {
            layer: i + 1,
            layers: layers_total,
            bytes_done,
            bytes_total,
        });
    }

    // 5. Flatten to a squashfs, verifying diff_ids (blocking work). The
    // blobs stay in the cache on failure so a retry resumes. Aborting this
    // task does not stop a blocking thread. Signal it to stop and have the
    // thread keep both staging directories until it exits.
    let rootfs_tmp = staging.path().join(ROOTFS_FILE);
    {
        let layer_files = layer_files.clone();
        let diff_ids = config.rootfs.diff_ids.clone();
        let dest = rootfs_tmp.clone();
        let output = staging.clone();
        let (_cancel_on_drop, cancel) = CancelOnDrop::pair();
        tokio::task::spawn_blocking(move || {
            let (_output, _holds) = (output, holds);
            flatten_to_squashfs(&layer_files, &diff_ids, &dest, &cancel)
        })
        .await
        .context("flatten task panicked")?
        .with_context(|| format!("flattening {reference}"))?;
    }

    // 6. Install the image atomically, then drop the now-redundant blobs
    // from the cache and record the reference resolution. A pull still flattening
    // a shared blob holds its own link; this pull's went with `holds`.
    std::fs::write(staging.path().join(MANIFEST_FILE), &manifest_bytes)
        .context("cannot stage manifest.json")?;
    std::fs::write(staging.path().join(CONFIG_FILE), &config_bytes)
        .context("cannot stage config.json")?;
    let dir = cache.install_image(staging.path(), &manifest_digest)?;
    for layer in &manifest.layers {
        let _ = cache.remove_blob(&layer.digest);
    }
    record_resolution(cache, reference, &top_digest, want_arch, &manifest_digest)?;
    tracing::info!(reference = %reference, digest = %manifest_digest, "pulled container image");
    Ok(PulledImage {
        manifest_digest,
        config,
        rootfs_image: dir.join(ROOTFS_FILE),
    })
}

fn record_resolution(
    cache: &ImageCache,
    reference: &ImageReference,
    top_digest: &str,
    arch: &str,
    manifest: &str,
) -> Result<()> {
    if top_digest != manifest {
        cache.record_index(top_digest, arch, manifest)?;
    }
    if let Selector::Tag(tag) = &reference.selector {
        cache.record_ref(&reference.host, &reference.repository, tag, manifest)?;
    }
    Ok(())
}

fn load_cached_selector(
    cache: &ImageCache,
    digest: &str,
    arch: &str,
) -> Result<Option<PulledImage>> {
    if let Some(image) = load_cached(cache, digest)? {
        return Ok(Some(image));
    }
    match cache.resolved_index(digest, arch) {
        Some(manifest) => load_cached(cache, &manifest),
        None => Ok(None),
    }
}

/// Pick the index entry for `linux/<want_arch>`. For `arm64` only the `v8`
/// (or unstated) variant matches — a 32-bit `arm/v7` entry never does.
fn resolve_platform<'a>(index: &'a ImageIndex, want_arch: &str) -> Option<&'a Descriptor> {
    index.manifests.iter().find(|d| {
        d.platform.as_ref().is_some_and(|p| {
            p.os == "linux"
                && p.architecture == want_arch
                && (want_arch != "arm64" || matches!(p.variant.as_deref(), None | Some("v8")))
        })
    })
}

/// Load an installed image from the cache, if complete.
fn load_cached(cache: &ImageCache, manifest_digest: &str) -> Result<Option<PulledImage>> {
    let Some(dir) = cache.cached_image(manifest_digest) else {
        return Ok(None);
    };
    let config_path = dir.join(CONFIG_FILE);
    let bytes = std::fs::read(&config_path)
        .with_context(|| format!("cannot read {}", config_path.display()))?;
    let config: ImageConfig = serde_json::from_slice(&bytes)
        .with_context(|| format!("malformed cached config {}", config_path.display()))?;
    Ok(Some(PulledImage {
        manifest_digest: manifest_digest.to_string(),
        config,
        rootfs_image: dir.join(ROOTFS_FILE),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oci::client::Fetched;
    use crate::oci::media_types;
    use crate::qemu::process::binary_on_path;
    use std::collections::HashMap;
    use std::io::Write as _;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// True when `bin` is on PATH; tests skip (with a note) otherwise.
    fn have(bin: &str) -> bool {
        let found = binary_on_path(bin);
        if !found {
            eprintln!("skipping: {bin} not on PATH");
        }
        found
    }

    /// An in-memory fake image registry: read-only Transport over maps, with
    /// a switchable "network down" mode and a blob-fetch counter.
    #[derive(Default)]
    struct FakeHub {
        blobs: Mutex<HashMap<String, Vec<u8>>>,
        manifests: Mutex<HashMap<String, (String, Vec<u8>)>>,
        offline: AtomicBool,
        blob_gets: AtomicUsize,
        /// A blob whose fetch waits: `reached` is signalled when the fetch
        /// starts, and it returns once `release` is.
        gate: Mutex<Option<Gate>>,
    }

    #[derive(Clone)]
    struct Gate {
        digest: String,
        reached: std::sync::Arc<tokio::sync::Notify>,
        release: std::sync::Arc<tokio::sync::Notify>,
    }

    fn key(repo: &str, id: &str) -> String {
        format!("{repo}@{id}")
    }

    impl FakeHub {
        fn put_blob(&self, repo: &str, bytes: Vec<u8>) -> String {
            let digest = digest_of(&bytes);
            self.blobs.lock().unwrap().insert(key(repo, &digest), bytes);
            digest
        }

        fn put_manifest(&self, repo: &str, reference: &str, media_type: &str, body: Vec<u8>) {
            self.manifests
                .lock()
                .unwrap()
                .insert(key(repo, reference), (media_type.to_string(), body));
        }

        fn check_online(&self) -> Result<()> {
            if self.offline.load(Ordering::SeqCst) {
                bail!("network down (fake)");
            }
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl Transport for FakeHub {
        async fn blob_exists(&self, repo: &str, digest: &str) -> Result<bool> {
            self.check_online()?;
            Ok(self.blobs.lock().unwrap().contains_key(&key(repo, digest)))
        }
        async fn get_blob(&self, repo: &str, digest: &str) -> Result<Vec<u8>> {
            self.check_online()?;
            self.blob_gets.fetch_add(1, Ordering::SeqCst);
            let gate = self.gate.lock().unwrap().clone();
            if let Some(gate) = gate.filter(|g| g.digest == digest) {
                gate.reached.notify_one();
                gate.release.notified().await;
            }
            self.blobs
                .lock()
                .unwrap()
                .get(&key(repo, digest))
                .cloned()
                .ok_or_else(|| anyhow!("no blob {digest}"))
        }
        async fn put_blob(&self, _: &str, _: &str, _: Vec<u8>) -> Result<()> {
            bail!("not used")
        }
        async fn put_blob_file(&self, _: &str, _: &str, _: &Path) -> Result<()> {
            bail!("not used")
        }
        async fn get_manifest(&self, repo: &str, reference: &str) -> Result<Option<Fetched>> {
            self.check_online()?;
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
            _: &str,
            _: &str,
            _: &str,
            _: Vec<u8>,
            _: crate::oci::client::WriteCondition<'_>,
        ) -> Result<Option<String>> {
            bail!("not used")
        }
        async fn list_tags(&self, _: &str) -> Result<Vec<String>> {
            bail!("not used")
        }
        async fn list_catalog(&self) -> Result<Vec<String>> {
            bail!("not used")
        }
    }

    /// A single-file gzipped layer: returns (gz bytes, diff_id).
    fn gz_layer(path: &str, contents: &str) -> (Vec<u8>, String) {
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_size(contents.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, path, contents.as_bytes()).unwrap();
        let tar_bytes = tar.into_inner().unwrap();
        let diff_id = digest_of(&tar_bytes);
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&tar_bytes).unwrap();
        (enc.finish().unwrap(), diff_id)
    }

    /// Seed `hub` with a hand-built two-layer docker-style image. Returns
    /// the platform manifest's digest. When `tag` is set, a multi-arch
    /// index (amd64 + a dangling arm64/v8 entry) is stored under it.
    fn seed_image(
        hub: &FakeHub,
        repo: &str,
        tag: Option<&str>,
        os: &str,
        arch: &str,
        corrupt_diff_ids: bool,
    ) -> String {
        let (gz1, diff1) = gz_layer("etc/marker", "one");
        let (gz2, diff2) = gz_layer("etc/marker", "two");
        let layer_media = "application/vnd.docker.image.rootfs.diff.tar.gzip";
        let (size1, size2) = (gz1.len() as u64, gz2.len() as u64);
        let d1 = hub.put_blob(repo, gz1);
        let d2 = hub.put_blob(repo, gz2);

        let diff2_recorded = if corrupt_diff_ids {
            format!("sha256:{}", "0".repeat(64))
        } else {
            diff2
        };
        let config = serde_json::json!({
            "architecture": arch,
            "os": os,
            "config": { "Env": ["FOO=bar"], "Cmd": ["/bin/sh"] },
            "rootfs": { "type": "layers", "diff_ids": [diff1, diff2_recorded] }
        });
        let config_bytes = serde_json::to_vec(&config).unwrap();
        let config_size = config_bytes.len() as u64;
        let config_digest = hub.put_blob(repo, config_bytes);

        let manifest = serde_json::json!({
            "schemaVersion": 2,
            "mediaType": media_types::DOCKER_MANIFEST,
            "config": {
                "mediaType": "application/vnd.oci.image.config.v1+json",
                "digest": config_digest,
                "size": config_size
            },
            "layers": [
                { "mediaType": layer_media, "digest": d1, "size": size1 },
                { "mediaType": layer_media, "digest": d2, "size": size2 }
            ]
        });
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let manifest_digest = digest_of(&manifest_bytes);
        hub.put_manifest(
            repo,
            &manifest_digest,
            media_types::DOCKER_MANIFEST,
            manifest_bytes.clone(),
        );

        if let Some(tag) = tag {
            let index = serde_json::json!({
                "schemaVersion": 2,
                "mediaType": media_types::DOCKER_MANIFEST_LIST,
                "manifests": [
                    {
                        "mediaType": media_types::DOCKER_MANIFEST,
                        "digest": manifest_digest,
                        "size": manifest_bytes.len(),
                        "platform": { "architecture": arch, "os": os }
                    },
                    {
                        // Dangling entry for another platform: resolving the
                        // wrong one would fail loudly on the missing manifest.
                        "mediaType": media_types::DOCKER_MANIFEST,
                        "digest": format!("sha256:{}", "d".repeat(64)),
                        "size": 1,
                        "platform": { "architecture": "arm64", "os": "linux", "variant": "v8" }
                    }
                ]
            });
            let bytes = serde_json::to_vec(&index).unwrap();
            hub.put_manifest(repo, tag, media_types::DOCKER_MANIFEST_LIST, bytes.clone());
            hub.put_manifest(
                repo,
                &digest_of(&bytes),
                media_types::DOCKER_MANIFEST_LIST,
                bytes,
            );
        }
        manifest_digest
    }

    fn new_cache() -> (tempfile::TempDir, ImageCache) {
        let tmp = tempfile::tempdir().unwrap();
        let cache = ImageCache::new(tmp.path().join("oci"));
        (tmp, cache)
    }

    #[tokio::test]
    async fn an_index_digest_resolves_offline_after_its_first_pull() {
        let hub = FakeHub::default();
        let repo = "library/nginx";
        let manifest = seed_image(&hub, repo, Some("latest"), "linux", "amd64", false);
        let index = digest_of(
            &hub.get_manifest(repo, "latest")
                .await
                .unwrap()
                .unwrap()
                .body,
        );
        let raw = format!("nginx@{index}");
        let reference = parse_image_reference(&raw).unwrap();
        let (_tmp, cache) = new_cache();
        let image = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(image.manifest_digest, manifest);

        hub.offline.store(true, Ordering::SeqCst);
        let cached = cached_container_image(&raw, "x86_64", &cache).unwrap();
        let pulled = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {}).await;
        assert!(
            cached.as_ref().map(|image| image.manifest_digest.as_str()) == Some(manifest.as_str())
                && pulled
                    .as_ref()
                    .is_ok_and(|image| image.manifest_digest == manifest),
            "cache probe: {cached:?}, offline pull: {pulled:?}"
        );
        assert!(
            cached_container_image(&raw, "aarch64", &cache)
                .unwrap()
                .is_none()
        );

        // Simulate a cache that already has the platform image, but has
        // never resolved the index.
        let (_warm_tmp, warm_cache) = new_cache();
        hub.offline.store(false, Ordering::SeqCst);
        let platform = parse_image_reference(&format!("nginx@{manifest}")).unwrap();
        pull_with_transport(&platform, "x86_64", &warm_cache, &hub, &mut |_| {})
            .await
            .unwrap();
        pull_with_transport(&reference, "x86_64", &warm_cache, &hub, &mut |_| {})
            .await
            .unwrap();
        hub.offline.store(true, Ordering::SeqCst);
        assert_eq!(
            pull_with_transport(&reference, "x86_64", &warm_cache, &hub, &mut |_| {})
                .await
                .unwrap()
                .manifest_digest,
            manifest
        );
    }

    #[tokio::test]
    async fn pull_rejects_overflowing_layer_total_before_progress() {
        let hub = FakeHub::default();
        let repo = "library/nginx";
        let digest = seed_image(&hub, repo, None, "linux", "amd64", false);
        let raw = hub.get_manifest(repo, &digest).await.unwrap().unwrap();
        let mut manifest: serde_json::Value = serde_json::from_slice(&raw.body).unwrap();
        manifest["layers"][0]["size"] = u64::MAX.into();
        hub.put_manifest(
            repo,
            "latest",
            media_types::DOCKER_MANIFEST,
            serde_json::to_vec(&manifest).unwrap(),
        );
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("nginx").unwrap();
        let result = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {
            panic!("unexpected progress")
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("overflow"));
    }

    #[tokio::test]
    async fn pull_resolves_platform_flattens_and_goes_offline() {
        if !have("sqfstar") {
            return;
        }
        let hub = FakeHub::default();
        let md = seed_image(
            &hub,
            "library/nginx",
            Some("latest"),
            "linux",
            "amd64",
            false,
        );
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("nginx").unwrap();

        let mut updates: Vec<ImagePullProgress> = Vec::new();
        let image =
            pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |p| updates.push(p))
                .await
                .unwrap();

        // The amd64 platform manifest was chosen and its config parsed.
        assert_eq!(image.manifest_digest, md);
        assert_eq!(image.config.config.env, vec!["FOO=bar"]);
        assert_eq!(image.config.config.cmd, vec!["/bin/sh"]);
        assert!(image.rootfs_image.is_file());

        // Progress: initial 0-of-N, byte updates, complete final report.
        let first = updates.first().copied().expect("progress reported");
        let last = updates.last().copied().unwrap();
        assert_eq!((first.layer, first.bytes_done), (0, 0));
        assert_eq!(last.layer, last.layers);
        assert_eq!(last.layers, 2);
        assert_eq!(last.bytes_done, last.bytes_total);
        assert!(last.bytes_total > 0);
        for w in updates.windows(2) {
            assert!(w[1].bytes_done >= w[0].bytes_done, "monotonic bytes");
        }

        // Layer blobs were deleted after the successful flatten.
        assert!(
            !cache.root().join("blobs/sha256").is_dir() || {
                std::fs::read_dir(cache.root().join("blobs/sha256"))
                    .unwrap()
                    .next()
                    .is_none()
            }
        );

        // The flattened rootfs has the upper layer's content.
        if have("unsquashfs") {
            let out = std::process::Command::new("unsquashfs")
                .args(["-cat", image.rootfs_image.to_str().unwrap(), "etc/marker"])
                .output()
                .unwrap();
            assert!(out.status.success());
            assert_eq!(out.stdout, b"two", "last layer wins");
        }

        // Online second call: resolves the tag, finds the platform image
        // cached, downloads no blobs.
        let gets_before = hub.blob_gets.load(Ordering::SeqCst);
        let again = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(again.manifest_digest, md);
        assert_eq!(hub.blob_gets.load(Ordering::SeqCst), gets_before);

        // Registry unreachable: the tag falls back to its cached resolution…
        hub.offline.store(true, Ordering::SeqCst);
        let offline = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(offline.manifest_digest, md);

        // …and a digest selector is satisfied with no registry at all.
        let by_digest = parse_image_reference(&format!("nginx@{md}")).unwrap();
        let pinned = pull_with_transport(&by_digest, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(pinned.manifest_digest, md);

        // The offline-only probe behind deferred pulls: a digest reference
        // hits the cache, a tag reference never does (even when its digest
        // is cached — without the registry a tag's target is unknowable).
        let probe = cached_container_image(&format!("nginx@{md}"), "x86_64", &cache)
            .unwrap()
            .expect("digest-pinned probe should hit the cache");
        assert_eq!(probe.manifest_digest, md);
        assert!(
            cached_container_image("nginx:latest", "x86_64", &cache)
                .unwrap()
                .is_none()
        );
    }

    /// Seed `hub` with a plain manifest under `repo:tag` whose layers are
    /// `layers` (gz bytes, diff_id), bottom first. Returns the digests of
    /// the manifest and of each layer.
    fn seed_layers(
        hub: &FakeHub,
        repo: &str,
        tag: &str,
        layers: &[(Vec<u8>, String)],
    ) -> (String, Vec<String>) {
        let layer_media = "application/vnd.docker.image.rootfs.diff.tar.gzip";
        let mut descriptors = Vec::new();
        let mut digests = Vec::new();
        for (gz, _) in layers {
            let size = gz.len() as u64;
            let digest = hub.put_blob(repo, gz.clone());
            descriptors.push(serde_json::json!({
                "mediaType": layer_media, "digest": digest, "size": size
            }));
            digests.push(digest);
        }
        let diff_ids: Vec<&String> = layers.iter().map(|(_, d)| d).collect();
        let config = serde_json::json!({
            "architecture": "amd64",
            "os": "linux",
            "config": { "Cmd": ["/bin/sh"] },
            "rootfs": { "type": "layers", "diff_ids": diff_ids }
        });
        let config_bytes = serde_json::to_vec(&config).unwrap();
        let config_size = config_bytes.len() as u64;
        let config_digest = hub.put_blob(repo, config_bytes);
        let manifest = serde_json::json!({
            "schemaVersion": 2,
            "mediaType": media_types::DOCKER_MANIFEST,
            "config": {
                "mediaType": "application/vnd.oci.image.config.v1+json",
                "digest": config_digest,
                "size": config_size
            },
            "layers": descriptors
        });
        let body = serde_json::to_vec(&manifest).unwrap();
        let digest = digest_of(&body);
        hub.put_manifest(repo, tag, media_types::DOCKER_MANIFEST, body);
        (digest, digests)
    }

    /// F14: two pulls of different images share a base layer. The second
    /// pull holds the shared blob, then waits on a barrier before it opens
    /// it to flatten; meanwhile the first pull finishes and removes the
    /// shared blob from the cache. Both pulls still succeed, and no blob or
    /// staging dir is left behind once both are done.
    #[tokio::test]
    async fn concurrent_pulls_keep_a_shared_layer_until_both_flatten() {
        if !have("sqfstar") {
            return;
        }
        let hub = FakeHub::default();
        let base = gz_layer("etc/base", "shared");
        let (first_md, first_layers) = seed_layers(
            &hub,
            "owner/app",
            "first",
            &[base.clone(), gz_layer("etc/marker", "first")],
        );
        let (second_md, second_layers) = seed_layers(
            &hub,
            "owner/app",
            "second",
            &[base, gz_layer("etc/marker", "second")],
        );
        assert_eq!(
            first_layers[0], second_layers[0],
            "the base layer is shared"
        );
        let gate = Gate {
            digest: second_layers[1].clone(),
            reached: Default::default(),
            release: Default::default(),
        };
        *hub.gate.lock().unwrap() = Some(gate.clone());
        let (_tmp, cache) = new_cache();
        let first_ref = parse_image_reference("owner/app:first").unwrap();
        let second_ref = parse_image_reference("owner/app:second").unwrap();

        // The second pull downloads and holds the shared base layer, then
        // stops at the barrier (its own top layer) before any flatten.
        let mut no_progress = |_: ImagePullProgress| {};
        let second = pull_with_transport(&second_ref, "x86_64", &cache, &hub, &mut no_progress);
        let first = async {
            gate.reached.notified().await;
            assert!(
                cache.blob_path(&first_layers[0]).unwrap().is_file(),
                "the second pull cached the shared layer"
            );
            let image = pull_with_transport(&first_ref, "x86_64", &cache, &hub, &mut |_| {})
                .await
                .expect("first pull");
            // The first pull cleaned up the shared blob while the second
            // still needs it.
            assert!(!cache.blob_path(&first_layers[0]).unwrap().exists());
            gate.release.notify_one();
            image
        };
        let (second, first) = tokio::join!(second, first);
        let second = second.expect("second pull after the first cleaned up");
        assert_eq!(first.manifest_digest, first_md);
        assert_eq!(second.manifest_digest, second_md);
        assert!(first.rootfs_image.is_file() && second.rootfs_image.is_file());

        if have("unsquashfs") {
            let cat = |image: &PulledImage, path: &str| {
                let out = std::process::Command::new("unsquashfs")
                    .args(["-cat", image.rootfs_image.to_str().unwrap(), path])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{path}");
                out.stdout
            };
            assert_eq!(cat(&second, "etc/base"), b"shared");
            assert_eq!(cat(&second, "etc/marker"), b"second");
            assert_eq!(cat(&first, "etc/marker"), b"first");
        }

        // Nothing either pull needed is left: no blobs, no staging dirs, and
        // each image directory holds only its three files.
        let blobs = cache.root().join("blobs/sha256");
        assert!(
            std::fs::read_dir(&blobs)
                .map(|mut d| d.next().is_none())
                .unwrap_or(true),
            "blobs left in the cache"
        );
        let staging: Vec<_> = std::fs::read_dir(cache.root())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".staging-"))
            .collect();
        assert!(staging.is_empty(), "staging dirs left: {staging:?}");
        for image in [&first, &second] {
            let dir = image.rootfs_image.parent().unwrap();
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            assert_eq!(names, [CONFIG_FILE, MANIFEST_FILE, ROOTFS_FILE]);
        }
    }

    #[tokio::test]
    async fn uncached_tag_fails_when_offline() {
        let hub = FakeHub::default();
        hub.offline.store(true, Ordering::SeqCst);
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("nginx").unwrap();
        let err = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("resolving"), "{err}");
    }

    #[tokio::test]
    async fn rejects_non_linux_image() {
        let hub = FakeHub::default();
        // A plain (non-index) manifest under the tag, config os=windows.
        let md = seed_image(&hub, "owner/winapp", None, "windows", "amd64", false);
        // Bind before the call: the guard temporary must not overlap the
        // re-lock inside put_manifest.
        let body = hub.manifests.lock().unwrap()[&key("owner/winapp", &md)]
            .1
            .clone();
        hub.put_manifest("owner/winapp", "v1", media_types::DOCKER_MANIFEST, body);
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("owner/winapp:v1").unwrap();
        let err = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("windows"), "{text}");
        assert!(
            text.contains("owner/winapp"),
            "error names the image: {text}"
        );
    }

    #[tokio::test]
    async fn rejects_wrong_arch_plain_manifest() {
        let hub = FakeHub::default();
        let md = seed_image(&hub, "owner/armapp", None, "linux", "arm64", false);
        let body = hub.manifests.lock().unwrap()[&key("owner/armapp", &md)]
            .1
            .clone();
        hub.put_manifest("owner/armapp", "v1", media_types::DOCKER_MANIFEST, body);
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("owner/armapp:v1").unwrap();
        let err = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("amd64"), "{err}");
    }

    #[tokio::test]
    async fn rejects_missing_platform_in_index() {
        let hub = FakeHub::default();
        seed_image(
            &hub,
            "library/nginx",
            Some("latest"),
            "linux",
            "amd64",
            false,
        );
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("nginx").unwrap();
        // The index has amd64 + arm64 only.
        let err = pull_with_transport(&reference, "riscv64", &cache, &hub, &mut |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("riscv64"), "{err}");
    }

    #[tokio::test]
    async fn rejects_diff_id_mismatch() {
        if !have("sqfstar") {
            return;
        }
        let hub = FakeHub::default();
        seed_image(&hub, "library/bad", Some("latest"), "linux", "amd64", true);
        let (_tmp, cache) = new_cache();
        let reference = parse_image_reference("bad").unwrap();
        let err = pull_with_transport(&reference, "x86_64", &cache, &hub, &mut |_| {})
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("diff_id mismatch"), "{err:#}");
        // nothing installed, and the verified blobs are kept for a retry
        assert!(
            !cache.root().join("images/sha256").is_dir()
                || std::fs::read_dir(cache.root().join("images/sha256"))
                    .unwrap()
                    .next()
                    .is_none(),
            "no image installed on failure"
        );
        assert!(
            std::fs::read_dir(cache.root().join("blobs/sha256"))
                .map(|d| d.count() > 0)
                .unwrap_or(false),
            "layer blobs kept on failure"
        );
    }

    #[test]
    fn resolve_platform_honours_arm64_variant() {
        let index: ImageIndex = serde_json::from_value(serde_json::json!({
            "schemaVersion": 2,
            "mediaType": media_types::OCI_INDEX,
            "manifests": [
                { "mediaType": media_types::OCI_MANIFEST, "digest": "sha256:v7", "size": 1,
                  "platform": { "architecture": "arm", "os": "linux", "variant": "v7" } },
                { "mediaType": media_types::OCI_MANIFEST, "digest": "sha256:v8", "size": 1,
                  "platform": { "architecture": "arm64", "os": "linux", "variant": "v8" } },
                { "mediaType": media_types::OCI_MANIFEST, "digest": "sha256:win", "size": 1,
                  "platform": { "architecture": "amd64", "os": "windows" } },
                { "mediaType": media_types::OCI_MANIFEST, "digest": "sha256:amd", "size": 1,
                  "platform": { "architecture": "amd64", "os": "linux" } }
            ]
        }))
        .unwrap();
        assert_eq!(
            resolve_platform(&index, "amd64").unwrap().digest,
            "sha256:amd"
        );
        assert_eq!(
            resolve_platform(&index, "arm64").unwrap().digest,
            "sha256:v8"
        );
        assert!(resolve_platform(&index, "riscv64").is_none());

        // arm64 with an unstated variant also matches; an explicit non-v8
        // variant does not.
        let odd: ImageIndex = serde_json::from_value(serde_json::json!({
            "schemaVersion": 2,
            "mediaType": media_types::OCI_INDEX,
            "manifests": [
                { "mediaType": media_types::OCI_MANIFEST, "digest": "sha256:bare", "size": 1,
                  "platform": { "architecture": "arm64", "os": "linux" } }
            ]
        }))
        .unwrap();
        assert_eq!(
            resolve_platform(&odd, "arm64").unwrap().digest,
            "sha256:bare"
        );
    }
}
