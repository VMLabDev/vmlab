//! Artefact cache (PRD §6.1): URL sources are downloaded to a cache and
//! verified against a required sha256 before use; local paths pass through.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::config::model::ArtefactSource;

/// `~/.local/share/vmlab/cache/artefacts`
pub fn cache_dir() -> PathBuf {
    crate::paths::data_dir().join("cache").join("artefacts")
}

/// Called while the supervisor holds its singleton guard, before it can accept builds.
pub(crate) fn sweep_abandoned_downloads(dir: &Path) -> Result<usize> {
    crate::staging::sweep_files(dir, |name| {
        let Some((digest, stamp)) = name
            .strip_prefix('.')
            .and_then(|name| name.strip_suffix(".part"))
            .and_then(|name| name.split_once('.'))
        else {
            return false;
        };
        let mut stamp = stamp.split('-');
        digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit())
            && stamp.next().is_some_and(|pid| pid.parse::<u32>().is_ok())
            && stamp.next().is_some_and(|n| n.parse::<u64>().is_ok())
            && stamp
                .next()
                .is_some_and(|nanos| nanos.len() == 9 && nanos.bytes().all(|b| b.is_ascii_digit()))
            && stamp.next().is_none()
    })
}

/// Resolve an artefact source to a local file path, downloading + verifying
/// URL sources. Reports progress via `log`.
pub async fn resolve(source: &ArtefactSource, log: impl Fn(String)) -> Result<PathBuf> {
    resolve_in(&cache_dir(), source, log, DOWNLOAD_LIMITS).await
}

/// [`resolve`] against a cache directory and limits the caller names.
async fn resolve_in(
    dir: &Path,
    source: &ArtefactSource,
    log: impl Fn(String),
    limits: DownloadLimits,
) -> Result<PathBuf> {
    match source {
        ArtefactSource::Path { path, .. } => {
            if !path.is_file() {
                bail!("source file {} does not exist", path.display());
            }
            Ok(path.clone())
        }
        ArtefactSource::Url { url, sha256, .. } => {
            // The digest names the cache files, so it is checked here too,
            // for a source that did not come through the lab file.
            let sha256 = &digest_name(sha256)?;
            std::fs::create_dir_all(dir)?;
            let comp = Compression::from_url(url);
            // The same digest can name a raw download or an image decoded
            // according to the URL suffix. Each representation has its own file.
            let cached = match comp {
                None => dir.join(format!("{sha256}.artefact")),
                Some(c) => dir.join(format!("{sha256}.{}.artefact", c.name())),
            };
            match comp {
                // Uncompressed: the cached artefact's own hash is the key, so
                // we can re-verify it directly on a cache hit.
                None => {
                    if cached.is_file() && verify_file(&cached, sha256).await.is_ok() {
                        log(format!("using cached artefact {sha256}"));
                        return Ok(cached);
                    }
                    log(format!("downloading {url}"));
                    let dl = Scratch::new(dir, sha256);
                    download(url, dl.path(), limits).await?;
                    verify_file(dl.path(), sha256)
                        .await
                        .with_context(|| format!("hash mismatch for {url}"))?;
                    dl.publish(&cached)?;
                    log(format!("verified sha256 {sha256}"));
                }
                // The codec-specific file is published only after the
                // download is verified and decompression succeeds.
                Some(c) => {
                    if cached.is_file() {
                        log(format!("using cached artefact {sha256}"));
                        return Ok(cached);
                    }
                    log(format!("downloading {url}"));
                    let dl = Scratch::new(dir, sha256);
                    download(url, dl.path(), limits).await?;
                    verify_file(dl.path(), sha256)
                        .await
                        .with_context(|| format!("hash mismatch for {url}"))?;
                    log(format!(
                        "verified sha256 {sha256}; decompressing ({})",
                        c.name()
                    ));
                    let image = Scratch::new(dir, sha256);
                    let budget = byte_budget(limits.max_bytes, free_space(dir));
                    c.decompress(dl.path(), image.path(), budget).await?;
                    image.publish(&cached)?;
                }
            }
            Ok(cached)
        }
    }
}

/// A `sha256` as the cache names files by it: 64 hex digits, in lower case.
/// Anything else is refused, because the value becomes a file name.
pub fn digest_name(sha256: &str) -> Result<String> {
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("`sha256` must be 64 hex digits, got `{sha256}`");
    }
    Ok(sha256.to_ascii_lowercase())
}

/// A file of the cache directory that one resolve writes and no other
/// resolve names: a download, or an image being decompressed. It gets its
/// digest-named place with [`Scratch::publish`], after it is verified, and
/// is removed when it does not get there.
struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(dir: &Path, sha256: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The process id and a counter separate the resolves of this host.
        // The clock separates this process from an earlier one with its id.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        Scratch {
            path: dir.join(format!(".{sha256}.{pid}-{n}-{nanos:09}.part")),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// Rename the file to `dest`. A rename replaces whole files, so a
    /// concurrent resolve that publishes the same artefact does no harm.
    fn publish(self, dest: &Path) -> Result<()> {
        std::fs::rename(&self.path, dest)
            .with_context(|| format!("moving the artefact to {}", dest.display()))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // After `publish` the name is gone and this is a no-op.
        std::fs::remove_file(&self.path).ok();
    }
}

/// Compression of a downloaded artefact, inferred from the URL extension.
/// Decompressed by shelling out (like qemu-img elsewhere) to avoid pulling
/// in codec crates.
#[derive(Clone, Copy)]
enum Compression {
    Xz,
    Gzip,
}

impl Compression {
    fn from_url(url: &str) -> Option<Self> {
        let path = url.split(['?', '#']).next().unwrap_or(url);
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".xz") {
            Some(Compression::Xz)
        } else if lower.ends_with(".gz") {
            Some(Compression::Gzip)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Compression::Xz => "xz",
            Compression::Gzip => "gzip",
        }
    }

    /// Decompress `src` into `dest`, which the caller owns and publishes.
    async fn decompress(self, src: &Path, dest: &Path, budget: u64) -> Result<()> {
        use tokio::io::AsyncReadExt;

        let prog = self.name();
        let mut out = tokio::fs::File::create(dest)
            .await
            .with_context(|| format!("creating {}", dest.display()))?;
        let mut child = tokio::process::Command::new(prog)
            .args(["--decompress", "--stdout"])
            .arg(src)
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("running `{prog}` (is it installed?)"))?;
        let mut stdout = child.stdout.take().context("missing decompressor stdout")?;
        let mut limited = (&mut stdout).take(budget);
        tokio::io::copy(&mut limited, &mut out).await?;
        // Distinguish an exact fit from a truncated stream without writing past the limit.
        if stdout.read(&mut [0]).await? != 0 {
            let _ = child.kill().await;
            bail!("decompressed artefact exceeds the cache limit of {budget} bytes");
        }
        let status = child.wait().await?;
        if !status.success() {
            bail!("`{prog}` failed to decompress {}", src.display());
        }
        Ok(())
    }
}

/// The bounds of an artefact download. `connect` and `read` are how long it
/// waits on a server that has stopped talking: to connect, and then for the
/// response head and between two reads of the body. Neither bounds the whole
/// download. `max_bytes` bounds its size: the `sha256` is compared when the
/// body has ended, so without it a server that never ends the body fills
/// the filesystem of the cache.
#[derive(Clone, Copy)]
struct DownloadLimits {
    connect: std::time::Duration,
    read: std::time::Duration,
    max_bytes: u64,
}

const DOWNLOAD_LIMITS: DownloadLimits = DownloadLimits {
    connect: std::time::Duration::from_secs(30),
    read: std::time::Duration::from_secs(60),
    max_bytes: 32 << 30,
};

/// What a download or decompression leaves free in the cache. The template
/// store, and usually the disks of running labs, are on it too.
const FREE_RESERVE: u64 = 1 << 30;

/// How many bytes one download or decompression may write: `max_bytes`, and never into the
/// last [`FREE_RESERVE`] of `free`, the free space where it writes.
fn byte_budget(max_bytes: u64, free: Option<u64>) -> u64 {
    match free {
        Some(free) => max_bytes.min(free.saturating_sub(FREE_RESERVE)),
        None => max_bytes,
    }
}

/// The free space of the filesystem that holds `dir`, when it can be read.
pub(super) fn free_space(dir: &Path) -> Option<u64> {
    let stat = nix::sys::statvfs::statvfs(dir).ok()?;
    Some((stat.blocks_available() as u64).saturating_mul(stat.fragment_size() as u64))
}

/// Whether a redirect from a URL of scheme `from` may go to one of scheme
/// `to`. A download that is on HTTPS stays on it. Only a source that did
/// not come through a lab file starts on another scheme.
fn redirect_keeps_scheme(from: &str, to: &str) -> bool {
    from != "https" || to == "https"
}

/// Whether `url` is one a definition may name: `https://` and nothing else.
/// The `sha256` pins the content. It does not keep someone on the path of a
/// plain HTTP request from answering in the server's place.
pub fn is_https(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

/// Download `url` into `dest`. The caller verifies the file before it gives
/// it a name that another resolve reads.
async fn download(url: &str, dest: &Path, limits: DownloadLimits) -> Result<()> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    // A User-Agent is required: some CDNs (e.g. Fastly fronting
    // cloud.centos.org) answer 403 to requests with an empty UA.
    let client = reqwest::Client::builder()
        .user_agent(concat!("vmlab/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(limits.connect)
        .read_timeout(limits.read)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let from = attempt.previous().last().map(|u| u.scheme().to_string());
            if attempt.previous().len() > 10 {
                attempt.error("too many redirects")
            } else if from.is_some_and(|from| !redirect_keeps_scheme(&from, attempt.url().scheme()))
            {
                attempt.error("a redirect from https:// to another scheme is refused")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .context("building HTTP client")?;
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        bail!("GET {url} returned {}", resp.status());
    }
    let budget = byte_budget(limits.max_bytes, dest.parent().and_then(free_space));
    let over = |what: String| {
        anyhow::anyhow!(
            "GET {url}: {what}, over the limit of {budget} bytes for one download \
             (at most {} bytes, and {FREE_RESERVE} bytes stay free in the artefact cache)",
            limits.max_bytes
        )
    };
    if let Some(declared) = resp.content_length().filter(|n| *n > budget) {
        return Err(over(format!("the server declares {declared} bytes")));
    }
    let mut file = tokio::fs::File::create(dest).await?;
    let mut stream = resp.bytes_stream();
    let mut written = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        written = written.saturating_add(chunk.len() as u64);
        if written > budget {
            return Err(over("the server sent more".to_string()));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

async fn verify_file(path: &Path, expected_hex: &str) -> Result<()> {
    let path = path.to_path_buf();
    let expected = expected_hex.to_ascii_lowercase();
    let actual = tokio::task::spawn_blocking(move || -> Result<String> {
        let f = std::fs::File::open(&path)?;
        let mut hasher = Sha256::new();
        crate::hashing::feed(f, &mut hasher)?;
        Ok(hex::encode(hasher.finalize()))
    })
    .await??;
    if actual != expected {
        bail!("sha256 mismatch: expected {expected}, got {actual}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review F10: a mirror that accepts the connection and sends nothing
    /// must fail the download, not hold it for ever.
    #[tokio::test]
    async fn a_mirror_that_never_answers_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (sock, _) = listener.accept().await.unwrap();
                held.push(sock);
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let limits = DownloadLimits {
            connect: std::time::Duration::from_secs(5),
            read: std::time::Duration::from_millis(300),
            ..DOWNLOAD_LIMITS
        };
        let done = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            download(
                &format!("http://{addr}/x.iso"),
                &tmp.path().join("x.iso"),
                limits,
            ),
        )
        .await
        .expect("the download must give up by itself");
        assert!(done.is_err(), "a silent mirror is an error");
    }

    /// What the loopback mirror below holds back, and for whom.
    struct Mirror {
        addr: std::net::SocketAddr,
        /// Sent to release the second half of the first connection's body.
        release_first: Option<tokio::sync::oneshot::Sender<()>>,
    }

    /// A loopback HTTP mirror that serves `body` to every connection. The
    /// first connection gets the head and the first half of the body, and the
    /// rest only when `release_first` fires. Later connections get it all.
    async fn mirror(body: Vec<u8>) -> Mirror {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (release_first, gate) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let mut gate = Some(gate);
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let gate = gate.take();
                let body = body.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let (first, second) = body.split_at(body.len() / 2);
                    sock.write_all(head.as_bytes()).await.ok();
                    sock.write_all(first).await.ok();
                    sock.flush().await.ok();
                    if let Some(gate) = gate {
                        gate.await.ok();
                    }
                    sock.write_all(second).await.ok();
                    sock.shutdown().await.ok();
                });
            }
        });
        Mirror {
            addr,
            release_first: Some(release_first),
        }
    }

    /// A loopback HTTP mirror for review F2. It answers every connection
    /// with a head that declares `declared` bytes, or no length at all, and
    /// then sends 64 KiB blocks until the client closes or `sent_at_most`
    /// bytes are out. The bound keeps a client with no limit from filling
    /// the disk of the test.
    async fn flood_mirror(declared: Option<u64>, sent_at_most: u64) -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let length = declared
                        .map(|n| format!("Content-Length: {n}\r\n"))
                        .unwrap_or_default();
                    let head = format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n");
                    if sock.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let block = [0x5au8; 64 * 1024];
                    let mut sent = 0u64;
                    while sent < sent_at_most {
                        if sock.write_all(&block).await.is_err() {
                            return;
                        }
                        sent += block.len() as u64;
                    }
                    sock.shutdown().await.ok();
                });
            }
        });
        addr
    }

    /// Review template-build F2: a mirror that sends data without end must
    /// not fill the filesystem of the cache. The download stops at its
    /// limit, and the cache keeps nothing of it.
    #[tokio::test]
    async fn a_download_that_never_ends_is_stopped_at_a_limit() {
        const LIMIT: u64 = 2 << 20;
        let limits = DownloadLimits {
            max_bytes: LIMIT,
            ..DOWNLOAD_LIMITS
        };
        let addr = flood_mirror(None, 16 * LIMIT).await;
        let tmp = tempfile::tempdir().unwrap();

        let part = tmp.path().join("x.part");
        let err = download(&format!("http://{addr}/x.iso"), &part, limits)
            .await
            .expect_err("a body past the limit is an error");
        assert!(format!("{err:#}").contains("limit"), "{err:#}");
        let written = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        assert!(written <= LIMIT, "{written} bytes written, limit {LIMIT}");

        let dir = tmp.path().join("artefacts");
        let source = url_source(format!("http://{addr}/x.iso"), &"0".repeat(64));
        let err = resolve_in(&dir, &source, |_| {}, limits)
            .await
            .expect_err("a body past the limit is an error");
        assert!(format!("{err:#}").contains("limit"), "{err:#}");
        assert_eq!(entries(&dir), Vec::<String>::new());
    }

    /// Review template-build F2: a declared length past the limit is
    /// refused from the head, before a byte of the body is written.
    #[tokio::test]
    async fn a_declared_length_past_the_limit_writes_nothing() {
        const LIMIT: u64 = 2 << 20;
        let limits = DownloadLimits {
            max_bytes: LIMIT,
            ..DOWNLOAD_LIMITS
        };
        let addr = flood_mirror(Some(LIMIT + 1), LIMIT + 1).await;
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("x.part");
        let err = download(&format!("http://{addr}/x.iso"), &part, limits)
            .await
            .expect_err("a declared length past the limit is an error");
        assert!(format!("{err:#}").contains("limit"), "{err:#}");
        let written = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        assert_eq!(written, 0);
    }

    /// Review template-build F2: a redirect may not take a download from
    /// HTTPS to another scheme.
    #[test]
    fn a_redirect_does_not_leave_https() {
        assert!(redirect_keeps_scheme("https", "https"));
        assert!(!redirect_keeps_scheme("https", "http"));
        assert!(!redirect_keeps_scheme("https", "ftp"));
        // Only a source that did not come through a lab file starts on
        // plain HTTP, and such a download has nothing to lose.
        assert!(redirect_keeps_scheme("http", "http"));
        assert!(redirect_keeps_scheme("http", "https"));
    }

    /// Review template-build F2: the limit never takes the last free space
    /// of the filesystem that holds the cache.
    #[test]
    fn the_byte_budget_leaves_a_reserve_free() {
        assert_eq!(byte_budget(100, Some(FREE_RESERVE + 500)), 100);
        assert_eq!(byte_budget(1000, Some(FREE_RESERVE + 500)), 500);
        assert_eq!(byte_budget(1000, Some(FREE_RESERVE - 1)), 0);
        assert_eq!(byte_budget(1000, None), 1000);
    }

    fn url_source(url: String, sha256: &str) -> ArtefactSource {
        ArtefactSource::Url {
            url,
            sha256: sha256.to_string(),
            span: (0, 0),
        }
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    /// Every entry of `dir`, by file name.
    fn entries(dir: &Path) -> Vec<String> {
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = read
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn decompression_stops_at_the_cache_budget() {
        use std::io::Write;

        let image = vec![0; 128 * 1024];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&image).unwrap();
        let gzip = encoder.finish().unwrap();
        let digest = sha256_hex(&gzip);
        let mut mirror = mirror(gzip).await;
        mirror.release_first.take().unwrap().send(()).unwrap();
        let source = url_source(format!("http://{}/disk.gz", mirror.addr), &digest);
        let tmp = tempfile::tempdir().unwrap();
        let mut limits = DownloadLimits {
            max_bytes: image.len() as u64 - 1,
            ..DOWNLOAD_LIMITS
        };
        let err = resolve_in(tmp.path(), &source, |_| {}, limits)
            .await
            .expect_err("even one extra decompressed byte must fail");
        assert!(err.to_string().contains("decompressed artefact"), "{err:#}");
        assert!(entries(tmp.path()).is_empty());

        limits.max_bytes += 1;
        let cached = resolve_in(tmp.path(), &source, |_| {}, limits)
            .await
            .unwrap();
        assert_eq!(std::fs::read(cached).unwrap(), image);
    }

    #[tokio::test]
    async fn one_digest_under_two_url_spellings_keeps_two_cache_entries() {
        let image = b"disk image";
        // Fixture generated with `printf 'disk image' | gzip -n`.
        let gzip = vec![
            31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 75, 201, 44, 206, 86, 200, 204, 77, 76, 79, 5, 0, 155,
            131, 155, 100, 10, 0, 0, 0,
        ];
        let digest = sha256_hex(&gzip);
        let mut mirror = mirror(gzip.clone()).await;
        mirror.release_first.take().unwrap().send(()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let compressed = url_source(format!("http://{}/a.img.gz", mirror.addr), &digest);
        let plain = url_source(format!("http://{}/a", mirror.addr), &digest);

        let first = resolve_in(dir, &compressed, |_| {}, DOWNLOAD_LIMITS)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), image);
        let raw = resolve_in(dir, &plain, |_| {}, DOWNLOAD_LIMITS)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&raw).unwrap(), gzip);

        let logs = std::cell::RefCell::new(Vec::new());
        let hit = resolve_in(
            dir,
            &compressed,
            |line| logs.borrow_mut().push(line),
            DOWNLOAD_LIMITS,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&hit).unwrap(), image);
        assert_eq!(
            logs.into_inner(),
            [format!("using cached artefact {digest}")]
        );
        assert_eq!(hit, first);
        assert_ne!(hit, raw);
    }

    /// Review F15, part 1: two builds that use one URL at the same time each
    /// download it. Neither may write into, or rename away, the file the
    /// other is still downloading.
    #[tokio::test]
    async fn two_resolves_of_one_url_both_succeed() {
        let body: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
        let half = (body.len() / 2) as u64;
        let mut mirror = mirror(body.clone()).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("artefacts");
        let source = url_source(format!("http://{}/x.iso", mirror.addr), &sha256_hex(&body));

        // The first resolve stops half way through its body.
        let first = {
            let (dir, source) = (dir.clone(), source.clone());
            tokio::spawn(async move { resolve_in(&dir, &source, |_| {}, DOWNLOAD_LIMITS).await })
        };
        // Let it put that half on disk. The bound is not a pass condition:
        // when it runs out the test goes on, and only proves less.
        for _ in 0..3000 {
            let written = std::fs::read_dir(&dir).into_iter().flatten().any(|e| {
                let e = e.unwrap();
                e.file_name().to_string_lossy().ends_with(".part")
                    && e.metadata().map(|m| m.len() >= half).unwrap_or(false)
            });
            if written {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        // The second runs from start to end while the first is held.
        let second = resolve_in(&dir, &source, |_| {}, DOWNLOAD_LIMITS).await;
        mirror.release_first.take().unwrap().send(()).unwrap();
        let first = first.await.unwrap();

        let second = second.expect("the second resolve");
        let first = first.expect("the first resolve");
        assert_eq!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), body);
        assert_eq!(
            entries(&dir),
            vec![format!("{}.artefact", sha256_hex(&body))],
            "the cache holds the artefact and no leftover"
        );
    }

    /// Review F15, part 2: a download is checked before it gets its
    /// digest-named place, so a failed check leaves nothing behind.
    #[tokio::test]
    async fn a_download_that_fails_its_hash_leaves_no_cache_entry() {
        let mut mirror = mirror(b"not what the definition names".to_vec()).await;
        mirror.release_first.take().unwrap().send(()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("artefacts");
        for name in ["x.iso", "x.qcow2.gz"] {
            let source = url_source(format!("http://{}/{name}", mirror.addr), &"0".repeat(64));
            let err = resolve_in(&dir, &source, |_| {}, DOWNLOAD_LIMITS)
                .await
                .expect_err("a wrong hash is an error");
            assert!(format!("{err:#}").contains("hash mismatch"), "{err:#}");
            assert_eq!(entries(&dir), Vec::<String>::new(), "after {name}");
        }
    }

    /// Review F15, part 3: the cache names its files by the digest, so a
    /// `sha256` that is not one is refused before anything is fetched.
    #[tokio::test]
    async fn a_sha256_that_is_not_a_digest_writes_nothing() {
        let mut mirror = mirror(b"body".to_vec()).await;
        mirror.release_first.take().unwrap().send(()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("cache").join("artefacts");
        let source = url_source(format!("http://{}/x.iso", mirror.addr), "../x");
        let err = resolve_in(&dir, &source, |_| {}, DOWNLOAD_LIMITS)
            .await
            .expect_err("`../x` is not a digest");
        assert!(format!("{err:#}").contains("64 hex digits"), "{err:#}");
        assert_eq!(entries(&tmp.path().join("cache")), Vec::<String>::new());
    }

    #[tokio::test]
    async fn local_path_passthrough() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("x.iso");
        std::fs::write(&f, b"hello").unwrap();
        let src = ArtefactSource::Path {
            path: f.clone(),
            span: (0, 0),
        };
        let resolved = resolve(&src, |_| {}).await.unwrap();
        assert_eq!(resolved, f);
    }

    #[tokio::test]
    async fn missing_local_path_errors() {
        let src = ArtefactSource::Path {
            path: PathBuf::from("/no/such.iso"),
            span: (0, 0),
        };
        assert!(resolve(&src, |_| {}).await.is_err());
    }

    #[test]
    fn compression_from_url() {
        assert!(matches!(
            Compression::from_url("https://x/y/FreeBSD-15.0-amd64.qcow2.xz"),
            Some(Compression::Xz)
        ));
        assert!(matches!(
            Compression::from_url("https://x/img.qcow2.gz?a=1"),
            Some(Compression::Gzip)
        ));
        assert!(Compression::from_url("https://x/img.qcow2").is_none());
    }

    #[tokio::test]
    async fn verify_detects_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("x");
        std::fs::write(&f, b"hello").unwrap();
        // sha256("hello")
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        verify_file(&f, good).await.unwrap();
        assert!(verify_file(&f, &"0".repeat(64)).await.is_err());
    }
}
