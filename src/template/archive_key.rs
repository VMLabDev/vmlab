//! The keys of the encrypted images of a macOS restore image (card #3259).
//!
//! The restore image of macOS 27.3.1 holds its system image and its OS
//! cryptex as Apple Encrypted Archives (`vmlab_hv_firmware::apple::aea`).
//! Apple gives the key of such an image to anyone: the archive names, in
//! data that is not encrypted, a key file on a public server of Apple and
//! the archive's own key, wrapped for that key file. The build makes one
//! request for the key file of each image that it needs, by HTTPS, and
//! unwraps the key itself. The server sends it on to a download server of
//! Apple ([`fetch`]).
//!
//! The request is a GET of the address in the archive with no account, no
//! cookie, no name of a program and nothing about the machine. The key of
//! the archive stays in a private folder beside the user's restore image,
//! so a later build makes no request. It is in no log and no message.
//!
//! The wrapping is HPKE (RFC 9180) in the base mode with DHKEM(P-256,
//! HKDF-SHA256), HKDF-SHA256 and AES-256-GCM. The names of the two fields
//! and the empty `info` come from the public descriptions that
//! `aea.rs` names.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use aws_lc_rs::{aead, agreement};
use hkdf::Hkdf;
use sha2_10::Sha256;
use vmlab_hv_firmware::apple::{aea, apfs::Source, udif::base64};

/// The server of the key files.
pub const HOST: &str = "wkms-public.apple.com";
/// The field with the address of the key file, and the one with the wrapped
/// key.
pub const URL_FIELD: &str = "com.apple.wkms.fcs-key-url";
pub const RESPONSE_FIELD: &str = "com.apple.wkms.fcs-response";
/// The folder of the keys, beside the restore image.
pub const DIR: &str = "keys";
/// The most bytes of a key file that are read.
const MAX_KEY_FILE: usize = 1 << 16;

/// Where the keys of a restore image are kept, and how a key file is got.
#[derive(Clone, Copy)]
pub struct Keys<'a> {
    pub dir: &'a Path,
    pub fetch: &'a dyn Fn(&str) -> Result<Vec<u8>>,
}

impl Keys<'_> {
    /// The key of the archive `src`, the member `member` of the restore
    /// image: the one that is kept, or one request for it.
    pub fn of(&self, member: &str, src: &dyn Source) -> Result<[u8; aea::KEY]> {
        let base = member.rsplit('/').next().unwrap_or(member);
        let path = self.dir.join(format!("{base}.key"));
        if let Some(key) = kept(&path)? {
            return Ok(key);
        }
        let fields = aea::fields(src).map_err(|e| anyhow!("{member}: {e}"))?;
        let field = |name: &str| {
            let mut found = fields.iter().filter(|f| f.0 == name);
            match (found.next(), found.next()) {
                (Some(f), None) => Ok(f.1.as_slice()),
                _ => bail!("{member} does not name {name} once, so there is no way to its key"),
            }
        };
        let response = field(RESPONSE_FIELD)?;
        let url = std::str::from_utf8(field(URL_FIELD)?).unwrap_or_default();
        check_url(url).with_context(|| format!("{member}: the address of its key"))?;
        // The place for the key first: no request for one that cannot be
        // kept.
        let part = Part::create(self.dir, &path)?;
        let file = (self.fetch)(url).with_context(|| format!("the key of {member}"))?;
        let key = unwrap(&file, response).with_context(|| format!("the key of {member}"))?;
        part.keep(&key, &path)?;
        Ok(key)
    }
}

/// The key in the file `path`, `None` without one. A file that others can
/// read is refused.
fn kept(path: &Path) -> Result<Option<[u8; aea::KEY]>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.mode() & 0o077 == 0,
        "{} can be read by others: give it the mode 600",
        path.display()
    );
    let mut key = [0; aea::KEY];
    ensure!(
        meta.len() == key.len() as u64,
        "{} is no key: it has {} bytes, not {}",
        path.display(),
        meta.len(),
        key.len()
    );
    file.read_exact(&mut key)?;
    Ok(Some(key))
}

/// A key file in the making: removed unless it is kept.
struct Part {
    path: PathBuf,
    file: File,
}

impl Part {
    fn create(dir: &Path, path: &Path) -> Result<Part> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("cannot create the folder of the keys {}", dir.display()))?;
        let path = path.with_extension(format!("part{}", std::process::id()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Part { path, file })
    }

    fn keep(mut self, key: &[u8], path: &Path) -> Result<()> {
        self.file.write_all(key)?;
        self.file.sync_all()?;
        std::fs::rename(&self.path, path)
            .with_context(|| format!("cannot write {}", path.display()))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).ok();
    }
}

/// Refuse an address that is not a plain HTTPS one of [`HOST`]. It comes
/// out of a file that nothing has authenticated yet.
fn check_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|_| anyhow!("it is no address"))?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.host_str() == Some(HOST)
            && parsed.port().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "it is no plain https address of {HOST}"
    );
    Ok(())
}

/// The domains whose hosts a redirect may lead to: the key server sends a
/// request on to Apple's download servers.
const DOMAINS: [&str; 2] = ["apple.com", "cdn-apple.com"];
/// The most redirects that are followed for one key file.
const MAX_REDIRECTS: usize = 5;

/// Get the key file at `url` with one GET and no retry. A redirect is
/// followed to an https address on a host of [`DOMAINS`] and to no other
/// ([`next_address`]). `log` gets the host and the status of each answer,
/// and nothing of the address or the answer beside them.
pub fn fetch(url: &str, log: &dyn Fn(String)) -> Result<Vec<u8>> {
    let client = reqwest::Client::builder().https_only(true);
    fetch_through(client, |url| url.clone(), url, log)
}

/// [`fetch`] with the client `client`, which asks `route(address)` for each
/// address: a test sends the requests to a server of its own.
fn fetch_through(
    client: reqwest::ClientBuilder,
    route: impl Fn(&reqwest::Url) -> reqwest::Url,
    url: &str,
    log: &dyn Fn(String),
) -> Result<Vec<u8>> {
    use futures::StreamExt;
    let get = async {
        let client = client
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        let mut at = reqwest::Url::parse(url).map_err(|_| anyhow!("it is no address"))?;
        for _ in 0..=MAX_REDIRECTS {
            let host = at.host_str().unwrap_or("?").to_string();
            let answer = client
                .get(route(&at))
                .send()
                .await
                .with_context(|| format!("no answer of {host}"))?;
            let status = answer.status();
            log(format!("the key server {host} answered {status}"));
            if status.is_redirection() {
                let to = answer.headers().get(reqwest::header::LOCATION);
                at = next_address(&at, to.and_then(|l| l.to_str().ok()))
                    .with_context(|| format!("{host} answered {status}"))?;
                continue;
            }
            ensure!(
                status == reqwest::StatusCode::OK,
                "{host} answered {status}"
            );
            let mut body = Vec::new();
            let mut stream = answer.bytes_stream();
            while let Some(chunk) = stream.next().await {
                body.extend_from_slice(&chunk?);
                ensure!(body.len() <= MAX_KEY_FILE, "the answer is no key file");
            }
            log(format!("the answer has {} bytes", body.len()));
            return Ok(body);
        }
        bail!("more than {MAX_REDIRECTS} redirects")
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(get)
        // The address names the key, so the words leave it out.
        .map_err(|e: anyhow::Error| match e.downcast::<reqwest::Error>() {
            Ok(e) => e.without_url().into(),
            Err(e) => e,
        })
}

/// The address that the `location` of an answer from `at` names, refused
/// unless it is an https one on a host of [`DOMAINS`]. The words name its
/// scheme and host only.
fn next_address(at: &reqwest::Url, location: Option<&str>) -> Result<reqwest::Url> {
    let to = location
        .and_then(|l| at.join(l).ok())
        .context("a redirect without an address")?;
    let host = to.host_str().unwrap_or("?");
    let ours = |domain: &str| {
        host.strip_suffix(domain)
            .is_some_and(|h| h.is_empty() || h.ends_with('.'))
    };
    ensure!(
        to.scheme() == "https"
            && DOMAINS.into_iter().any(ours)
            && to.port().is_none()
            && to.username().is_empty()
            && to.password().is_none(),
        "a redirect to {}://{host} is refused: only an https address on a host of {} is \
         followed",
        to.scheme(),
        DOMAINS.join(" or ")
    );
    Ok(to)
}

/// The key that `response` holds, wrapped for the private key in the PEM
/// file `key_file`.
fn unwrap(key_file: &[u8], response: &[u8]) -> Result<[u8; aea::KEY]> {
    let text = std::str::from_utf8(key_file).map_err(|_| anyhow!("the key file is no PEM file"))?;
    let body: String = text
        .lines()
        .skip_while(|l| !l.starts_with("-----BEGIN "))
        .skip(1)
        .take_while(|l| !l.starts_with("-----END "))
        .collect();
    ensure!(!body.is_empty(), "the key file is no PEM file");
    let der = base64(&body).map_err(|e| anyhow!("the key file: {e}"))?;
    let response: serde_json::Value = serde_json::from_slice(response)
        .map_err(|_| anyhow!("the wrapped key is not in the form that is read"))?;
    let part = |name: &str| {
        let text = response.get(name).and_then(|v| v.as_str());
        base64(text.with_context(|| format!("the wrapped key has no {name}"))?)
            .map_err(|e| anyhow!("{name} of the wrapped key: {e}"))
    };
    let key = open(&der, &part("enc-request")?, &part("wrapped-key")?, b"", b"")?;
    key.try_into()
        .map_err(|k: Vec<u8>| anyhow!("the key has {} bytes, not {}", k.len(), aea::KEY))
}

/// One label of RFC 9180, section 4, for the suite `suite`.
struct Labels<'a> {
    suite: &'a [u8],
}

impl Labels<'_> {
    fn extract(&self, salt: &[u8], label: &[u8], from: &[u8]) -> Vec<u8> {
        let from = [b"HPKE-v1", self.suite, label, from].concat();
        Hkdf::<Sha256>::extract(Some(salt), &from).0.to_vec()
    }

    fn expand(&self, secret: &[u8], label: &[u8], info: &[u8], len: u16) -> Vec<u8> {
        let info = [&len.to_be_bytes()[..], b"HPKE-v1", self.suite, label, info].concat();
        let mut out = vec![0; usize::from(len)];
        Hkdf::<Sha256>::from_prk(secret)
            .expect("a secret of one hash")
            .expand(&info, &mut out)
            .expect("a length that HKDF gives");
        out
    }
}

/// The key and the nonce of the first message, from the shared secret `dh`
/// of the curve, the sender's public key `enc` and the receiver's `public`.
fn schedule(
    dh: &[u8],
    enc: &[u8],
    public: &[u8],
    info: &[u8],
) -> Result<(aead::LessSafeKey, aead::Nonce)> {
    let kem = Labels {
        suite: b"KEM\x00\x10",
    };
    let secret = kem.extract(b"", b"eae_prk", dh);
    let shared = kem.expand(&secret, b"shared_secret", &[enc, public].concat(), 32);
    let hpke = Labels {
        suite: b"HPKE\x00\x10\x00\x01\x00\x02",
    };
    let context = [
        &[0][..],
        &hpke.extract(b"", b"psk_id_hash", b""),
        &hpke.extract(b"", b"info_hash", info),
    ]
    .concat();
    let secret = hpke.extract(&shared, b"secret", b"");
    let key = hpke.expand(&secret, b"key", &context, 32);
    let nonce = hpke.expand(&secret, b"base_nonce", &context, aead::NONCE_LEN as u16);
    Ok((
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key)?),
        aead::Nonce::try_assume_unique_for_key(&nonce)?,
    ))
}

/// The first message `sealed` of an HPKE sender in the base mode, whose
/// encapsulated key is `enc`, opened with the private key `der`.
fn open(der: &[u8], enc: &[u8], sealed: &[u8], info: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let private = agreement::PrivateKey::from_private_key_der(&agreement::ECDH_P256, der)
        .map_err(|_| anyhow!("the key file holds no private key of the curve P-256"))?;
    let public = private.compute_public_key()?;
    let (key, nonce) = agreement::agree(
        &private,
        agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, enc),
        anyhow!("the wrapped key holds no public key of the curve P-256"),
        |dh| schedule(dh, enc, public.as_ref(), info),
    )?;
    let mut bytes = sealed.to_vec();
    let plain = key
        .open_in_place(nonce, aead::Aad::from(aad), &mut bytes)
        .map_err(|_| anyhow!("the key file does not open the wrapped key"))?;
    Ok(plain.to_vec())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;
    use vmlab_hv_firmware::apple::aea::testing::{Plan, seal};
    use vmlab_hv_firmware::apple::udif::testing::base64 as encode;

    /// A SEC1 private key of the curve P-256 (RFC 5915) as DER.
    fn sec1(secret: &[u8], public: &[u8]) -> Vec<u8> {
        let head = [&[0x30, 0x77, 2, 1, 1, 4, 32][..], secret].concat();
        let curve = [
            0xa0, 10, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7, 0xa1, 0x44, 3, 0x42, 0,
        ];
        [&head, &curve[..], public].concat()
    }

    /// The first message of the vector for the base mode with
    /// DHKEM(P-256), HKDF-SHA256 and AES-256-GCM in the test vectors of
    /// RFC 9180 (github.com/cfrg/draft-irtf-cfrg-hpke, `test-vectors.json`).
    #[test]
    fn the_vector_of_rfc_9180_opens() {
        let hex = |s: &str| hex::decode(s).unwrap();
        let der = sec1(
            &hex("317f915db7bc629c48fe765587897e01e282d3e8445f79f27f65d031a88082b2"),
            &hex(
                "04abc7e49a4c6b3566d77d0304addc6ed0e98512ffccf505e6a8e3eb25c685136f853148544876de76\
                 c0f2ef99cdc3a05ccf5ded7860c7c021238f9e2073d2356c",
            ),
        );
        let enc = hex(
            "04c06b4f6bebc7bb495cb797ab753f911aff80aefb86fd8b6fcc35525f3ab5f03e0b21bd31a86c6048af3c\
             b2d98e0d3bf01da5cc4c39ff5370d331a4f1f7d5a4e0",
        );
        let sealed = hex(
            "58c61a45059d0c5704560e9d88b564a8b63f1364b8d1fcb3c4c6ddc1d291742465e902cd216f8908da49f8\
             f96f",
        );
        let info = b"Ode on a Grecian Urn";
        let plain = open(&der, &enc, &sealed, info, b"Count-0").unwrap();
        assert_eq!(plain, b"Beauty is truth, truth beauty");
        assert!(open(&der, &enc, &sealed, b"", b"Count-0").is_err());
    }

    /// A made-up archive of `file` that names a key file, and that file.
    pub(crate) fn wrapped(file: &[u8], url: &str) -> (Vec<u8>, Vec<u8>) {
        let key = [0x21; aea::KEY];
        let make = || agreement::PrivateKey::generate(&agreement::ECDH_P256).unwrap();
        let (receiver, sender) = (make(), make());
        let public = receiver.compute_public_key().unwrap();
        let enc = sender.compute_public_key().unwrap();
        let (with, nonce) = agreement::agree(
            &sender,
            agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, public.as_ref()),
            anyhow!("the made-up keys"),
            |dh| schedule(dh, enc.as_ref(), public.as_ref(), b""),
        )
        .unwrap();
        let mut sealed = key.to_vec();
        with.seal_in_place_append_tag(nonce, aead::Aad::empty(), &mut sealed)
            .unwrap();
        let one_line = |b: &[u8]| encode(b).split_whitespace().collect::<String>();
        let response = format!(
            "{{\"enc-request\":\"{}\",\"wrapped-key\":\"{}\"}}",
            one_line(enc.as_ref()),
            one_line(&sealed)
        );
        let plan = Plan {
            fields: vec![
                (URL_FIELD.into(), url.as_bytes().to_vec()),
                (RESPONSE_FIELD.into(), response.into_bytes()),
            ],
            segment: 1 << 16,
            ..Plan::default()
        };
        use aws_lc_rs::encoding::{AsDer, EcPrivateKeyRfc5915Der};
        let der: EcPrivateKeyRfc5915Der = receiver.as_der().unwrap();
        let pem = format!(
            "-----BEGIN EC PRIVATE KEY-----\n{}\n-----END EC PRIVATE KEY-----\n",
            encode(der.as_ref())
        );
        (seal(file, &key, &plan), pem.into_bytes())
    }

    pub(crate) const URL: &str = "https://wkms-public.apple.com/fcs-keys/made-up";

    #[test]
    fn one_request_gives_the_key_and_it_stays_private() {
        let (archive, pem) = wrapped(b"made-up file", URL);
        let dir = tempfile::tempdir().unwrap();
        let keys_dir = dir.path().join(DIR);
        let requests = Cell::new(0);
        let fetch = |url: &str| {
            assert_eq!(url, URL);
            requests.set(requests.get() + 1);
            Ok(pem.clone())
        };
        let keys = Keys {
            dir: &keys_dir,
            fetch: &fetch,
        };
        for _ in 0..2 {
            let key = keys.of("a/image.dmg.aea", &archive).unwrap();
            assert_eq!(aea::Aea::open(&archive, &key).unwrap().size(), 12);
        }
        assert_eq!(requests.get(), 1);
        let path = keys_dir.join("image.dmg.aea.key");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o777;
        assert_eq!((mode(&keys_dir), mode(&path)), (0o700, 0o600));
        assert_eq!(std::fs::read_dir(&keys_dir).unwrap().count(), 1);

        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = format!("{:#}", keys.of("image.dmg.aea", &archive).unwrap_err());
        assert!(err.contains("mode 600"), "{err}");
        assert_eq!(requests.get(), 1);
    }

    #[test]
    fn an_address_that_is_not_the_key_servers_gets_no_request() {
        let dir = tempfile::tempdir().unwrap();
        let fetch = |_: &str| panic!("a request was made");
        let keys = Keys {
            dir: dir.path(),
            fetch: &fetch,
        };
        for url in [
            "",
            "http://wkms-public.apple.com/fcs-keys/x",
            "https://wkms-public.apple.com.example/x",
            "https://example.com/wkms-public.apple.com",
            "https://user@wkms-public.apple.com/x",
            "https://wkms-public.apple.com:444/x",
            "https://wkms-public.apple.com/x?id=1",
        ] {
            let (archive, _) = wrapped(b"x", url);
            let err = format!("{:#}", keys.of("image.dmg.aea", &archive).unwrap_err());
            assert!(err.contains("the address of its key"), "{url}: {err}");
        }
        let archive = seal(b"x", &[1; aea::KEY], &Plan::default());
        let err = format!("{:#}", keys.of("image.dmg.aea", &archive).unwrap_err());
        assert!(err.contains(RESPONSE_FIELD), "{err}");
    }

    /// Ask a made-up server for [`URL`]: it gives `answers` in turn, each a
    /// status and an address or a body. What came of it, the paths that were
    /// asked for with their headers, and the log.
    fn ask(answers: &[(u16, &str)]) -> (Result<Vec<u8>>, Vec<String>, Vec<String>) {
        use std::io::{BufRead, BufReader};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let asked = std::sync::Mutex::new(Vec::new());
        let log = std::cell::RefCell::new(Vec::new());
        let stop = std::sync::atomic::AtomicBool::new(false);
        let got = std::thread::scope(|s| {
            s.spawn(|| {
                let mut answers = answers.iter();
                for stream in server.incoming() {
                    if stop.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let mut stream = stream.unwrap();
                    let head: Vec<String> = BufReader::new(&stream)
                        .lines()
                        .map(Result::unwrap)
                        .take_while(|l| !l.is_empty())
                        .collect();
                    asked.lock().unwrap().push(head.join("\n").to_lowercase());
                    let (status, text) = answers.next().expect("a request too many");
                    let (location, body) = match status / 100 {
                        3 => (format!("Location: {text}\r\n"), ""),
                        _ => (String::new(), *text),
                    };
                    write!(
                        stream,
                        "HTTP/1.1 {status} X\r\n{location}Content-Length: {}\r\nConnection: \
                         close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            });
            let route = |url: &reqwest::Url| {
                let mut to = url.clone();
                to.set_scheme("http").unwrap();
                to.set_host(Some("127.0.0.1")).unwrap();
                to.set_port(Some(port)).unwrap();
                to
            };
            let client = reqwest::Client::builder().no_proxy();
            let got = fetch_through(client, route, URL, &|l| log.borrow_mut().push(l));
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(std::net::TcpStream::connect(("127.0.0.1", port)));
            got
        });
        (got, asked.into_inner().unwrap(), log.into_inner())
    }

    #[test]
    fn a_redirect_is_followed_to_https_hosts_of_apple_only() {
        let (got, asked, log) = ask(&[
            (301, "https://a.b.apple.com/other"),
            (302, "/third"),
            (301, "https://x.cdn-apple.com/fourth"),
            (200, "body"),
        ]);
        assert_eq!(got.unwrap(), b"body");
        let first: Vec<_> = asked.iter().map(|a| a.lines().next().unwrap()).collect();
        assert_eq!(
            first,
            [
                "get /fcs-keys/made-up http/1.1",
                "get /other http/1.1",
                "get /third http/1.1",
                "get /fourth http/1.1"
            ]
        );
        for a in &asked {
            for header in ["cookie", "authorization", "user-agent", "referer"] {
                assert!(!a.contains(header), "{a}");
            }
        }
        assert_eq!(log.len(), 5);
        assert!(log[0].contains(HOST) && log[0].contains("301"), "{log:?}");
        assert!(log[1].contains("a.b.apple.com") && log[1].contains("302"));

        for (to, host) in [
            ("http://wkms-public.apple.com/secret", "http://wkms-public"),
            ("https://example.com/secret", "https://example.com"),
            ("https://notapple.com/secret", "https://notapple.com"),
            ("https://x-cdn-apple.com/secret", "https://x-cdn-apple.com"),
            ("http://x.cdn-apple.com/secret", "http://x.cdn-apple.com"),
            (
                "https://apple.com.example/secret",
                "https://apple.com.example",
            ),
            ("https://user@x.apple.com/secret", "https://x.apple.com"),
            ("https://x.apple.com:444/secret", "https://x.apple.com"),
        ] {
            let (got, asked, log) = ask(&[(301, to)]);
            let err = format!("{:#}", got.unwrap_err());
            assert!(err.contains(host) && err.contains("refused"), "{err}");
            assert_eq!((asked.len(), log.len()), (1, 1), "{to}");
            assert!(!err.contains("secret") && !log[0].contains("secret"));
        }
    }

    #[test]
    fn an_error_and_a_redirect_without_end_give_no_key_file() {
        let (got, asked, log) = ask(&[(404, "secret")]);
        let err = format!("{:#}", got.unwrap_err());
        assert!(err.contains("404") && err.contains(HOST), "{err}");
        assert!(!err.contains("secret") && log[0].contains("404"));
        assert_eq!(asked.len(), 1);
        let (got, asked, _) = ask(&[(301, "/again"); MAX_REDIRECTS + 1]);
        assert!(got.unwrap_err().to_string().contains("redirects"));
        assert_eq!(asked.len(), MAX_REDIRECTS + 1);
    }

    /// An answer that gives no key is refused, nothing is kept, and the
    /// words hold neither the address nor the answer.
    #[test]
    fn an_answer_without_the_key_is_refused_and_not_kept() {
        let (archive, _) = wrapped(b"x", URL);
        let (_, other) = wrapped(b"x", URL);
        let dir = tempfile::tempdir().unwrap();
        for (answer, want) in [
            (Ok(other), "does not open the wrapped key"),
            (Ok(b"<html>secret</html>".to_vec()), "no PEM file"),
            (Err(()), "no answer"),
        ] {
            let fetch = |_: &str| answer.clone().map_err(|()| anyhow!("no answer"));
            let keys = Keys {
                dir: dir.path(),
                fetch: &fetch,
            };
            let err = format!("{:#}", keys.of("image.dmg.aea", &archive).unwrap_err());
            assert!(err.contains(want), "{err}");
            assert!(
                !err.contains("fcs-keys") && !err.contains("secret"),
                "{err}"
            );
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }
}
