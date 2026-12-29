//! The key pair of a side and the public key of the other one (C2, C3, K1, K2
//! of the design). Ed25519, in the forms that TLS uses for raw public keys.

use std::fmt;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use sha2::{Digest as _, Sha256};

/// The DER of an Ed25519 `SubjectPublicKeyInfo` up to the key (RFC 8410). It
/// has one form only, so a key is compared and parsed by its bytes.
const PUBLIC_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The DER of an Ed25519 private key in PKCS #8 up to the seed (RFC 8410).
const PRIVATE_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// More than any key file of this module has.
const FILE_LIMIT: u64 = 4096;

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("cannot use the key file {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("the key file {} is not a regular file", .0.display())]
    NotAFile(PathBuf),
    #[error(
        "the key file {} belongs to another account. Remove it or give it to this account",
        .0.display()
    )]
    Owner(PathBuf),
    #[error(
        "other accounts can read the key file {path}. If nobody has read it, repair it with: \
         chmod 600 {path}",
        path = .0.display()
    )]
    Readable(PathBuf),
    #[error("the key file {} does not hold an Ed25519 key", .0.display())]
    NotAKey(PathBuf),
    #[error(transparent)]
    NoRandom(#[from] NoRandom),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system gave no random numbers")]
pub struct NoRandom;

/// Random bytes that nobody can guess.
pub fn random<const N: usize>() -> Result<[u8; N], NoRandom> {
    let mut bytes = [0; N];
    aws_lc_rs::default_provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| NoRandom)?;
    Ok(bytes)
}

/// The public key of a side.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    /// Reads the DER `SubjectPublicKeyInfo`. `None` for another kind of key.
    pub fn from_der(der: &[u8]) -> Option<Self> {
        der.strip_prefix(&PUBLIC_PREFIX)?.try_into().ok().map(Self)
    }

    pub fn to_der(self) -> [u8; 44] {
        let mut der = [0; 44];
        der[..12].copy_from_slice(&PUBLIC_PREFIX);
        der[12..].copy_from_slice(&self.0);
        der
    }

    pub fn fingerprint(self) -> Fingerprint {
        Fingerprint(Sha256::digest(self.to_der()).into())
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({})", self.fingerprint())
    }
}

/// The text of a key in the lists on disk.
impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ed25519:{}", URL_SAFE_NO_PAD.encode(self.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this is not a public key: it has `ed25519:` and 43 characters")]
pub struct NotAPublicKey;

impl std::str::FromStr for PublicKey {
    type Err = NotAPublicKey;

    fn from_str(text: &str) -> Result<Self, NotAPublicKey> {
        text.strip_prefix("ed25519:")
            .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or(NotAPublicKey)
    }
}

impl serde::Serialize for PublicKey {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for PublicKey {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(from)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The SHA-256 of a public key in DER, all of it. Its text is `sha256:` and 43
/// characters of base64 in the form for URLs, which no shell changes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", URL_SAFE_NO_PAD.encode(self.0))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl serde::Serialize for Fingerprint {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Fingerprint {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(from)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this is not a fingerprint of a key: it has `sha256:` and 43 characters")]
pub struct NotAFingerprint;

impl std::str::FromStr for Fingerprint {
    type Err = NotAFingerprint;

    fn from_str(text: &str) -> Result<Self, NotAFingerprint> {
        text.strip_prefix("sha256:")
            .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or(NotAFingerprint)
    }
}

/// The key pair of this side. The private key has no way out of here except
/// into its file and into TLS: `Debug` shows the public one.
#[derive(Clone)]
pub struct KeyPair {
    public: PublicKey,
    tls: Arc<CertifiedKey>,
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyPair({})", self.public.fingerprint())
    }
}

impl KeyPair {
    /// Reads the key pair of this side, or makes it when the file is not there.
    ///
    /// The file appears complete or not at all, and a file that is there is
    /// never written over. When two programs make it at once, both get the one
    /// that was first.
    pub fn load_or_create(path: &Path) -> Result<Self, KeyError> {
        match Self::load(path) {
            Err(KeyError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
            found => return found,
        }
        Self::write_new(path, |file| match file.persist_noclobber(path) {
            Err(e) if e.error.kind() != io::ErrorKind::AlreadyExists => Err(e.error),
            _ => Ok(()),
        })
    }

    /// Makes a new key pair in the place of the one in this file. The file has
    /// the old one or the new one at any time, and the new one when this
    /// returns.
    pub fn replace(path: &Path) -> Result<Self, KeyError> {
        Self::write_new(path, |file| {
            file.persist(path).map(|_| ()).map_err(|e| e.error)
        })
    }

    fn write_new(
        path: &Path,
        keep: impl FnOnce(tempfile::NamedTempFile) -> io::Result<()>,
    ) -> Result<Self, KeyError> {
        let error = |source| KeyError::Io {
            path: path.to_owned(),
            source,
        };
        let mut der = [0; 48];
        der[..16].copy_from_slice(&PRIVATE_PREFIX);
        der[16..].copy_from_slice(&random::<32>()?);

        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        // Made with mode 0600.
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
        write!(
            file,
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(der)
        )
        .and_then(|()| file.as_file().sync_all())
        .map_err(error)?;
        keep(file).map_err(error)?;
        std::fs::File::open(dir)
            .and_then(|dir| dir.sync_all())
            .map_err(error)?;
        // What is on disk counts, also when another program was first.
        Self::load(path)
    }

    /// Reads the key pair. Refuses a file that somebody else owns or can read.
    pub fn load(path: &Path) -> Result<Self, KeyError> {
        let error = |source| KeyError::Io {
            path: path.to_owned(),
            source,
        };
        // Judged by the open file, so that nobody can change it in between. A
        // pipe must not hold up the program.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits())
            .open(path)
            .map_err(error)?;
        let meta = file.metadata().map_err(error)?;
        if !meta.is_file() {
            return Err(KeyError::NotAFile(path.to_owned()));
        }
        if meta.uid() != nix::unistd::geteuid().as_raw() {
            return Err(KeyError::Owner(path.to_owned()));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(KeyError::Readable(path.to_owned()));
        }
        let mut pem = Vec::new();
        file.take(FILE_LIMIT).read_to_end(&mut pem).map_err(error)?;
        Self::from_pem(&pem).ok_or_else(|| KeyError::NotAKey(path.to_owned()))
    }

    fn from_pem(pem: &[u8]) -> Option<Self> {
        let der = PrivatePkcs8KeyDer::from_pem_slice(pem).ok()?;
        let key = aws_lc_rs::sign::any_eddsa_type(&der).ok()?;
        let public = PublicKey::from_der(key.public_key()?.as_ref())?;
        // rustls carries a raw public key in the type of a certificate.
        let carrier = CertificateDer::from(public.to_der().to_vec());
        Some(Self {
            public,
            tls: Arc::new(CertifiedKey::new(vec![carrier], key)),
        })
    }

    pub fn public(&self) -> PublicKey {
        self.public
    }

    pub(super) fn tls(&self) -> Arc<CertifiedKey> {
        self.tls.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_key_is_made_once_with_mode_0600_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let made = KeyPair::load_or_create(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
        let bytes = std::fs::read(&path).unwrap();
        let again = KeyPair::load_or_create(&path).unwrap();
        assert_eq!(made.public(), again.public());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let other = KeyPair::load_or_create(&dir.path().join("other")).unwrap();
        assert_ne!(made.public(), other.public());
    }

    #[test]
    fn a_key_is_replaced_by_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let old = KeyPair::load_or_create(&path).unwrap();
        let new = KeyPair::replace(&path).unwrap();
        assert_ne!(old.public(), new.public());
        assert_eq!(KeyPair::load(&path).unwrap().public(), new.public());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn programs_that_make_the_key_at_once_get_the_same_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let keys: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| KeyPair::load_or_create(&path).unwrap().public()))
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(keys.iter().all(|key| *key == keys[0]));
    }

    #[test]
    fn a_key_file_that_is_not_safe_is_refused_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        KeyPair::load_or_create(&path).unwrap();
        for mode in [0o640, 0o604, 0o620] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            let error = KeyPair::load_or_create(&path).unwrap_err();
            assert!(matches!(error, KeyError::Readable(_)), "{error}");
            assert!(error.to_string().contains("chmod 600"), "{error}");
        }

        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(KeyPair::load_or_create(&link).is_err());

        assert!(matches!(
            KeyPair::load(dir.path()).unwrap_err(),
            KeyError::NotAFile(_)
        ));

        let broken = dir.path().join("broken");
        std::fs::write(&broken, "-----BEGIN PRIVATE KEY-----\nAAAA\n").unwrap();
        std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(
            KeyPair::load_or_create(&broken).unwrap_err(),
            KeyError::NotAKey(_)
        ));
        assert!(std::fs::read(&broken).unwrap().starts_with(b"-----BEGIN"));
    }

    #[test]
    fn no_output_has_the_private_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let pair = KeyPair::load_or_create(&path).unwrap();
        let pem = std::fs::read_to_string(&path).unwrap();
        let secret = pem.lines().nth(1).unwrap();
        let shown = format!("{pair:?} {pair:#?}");
        assert!(shown.contains("sha256:"));
        assert!(!shown.contains(&secret[22..]), "{shown}");
        assert_eq!(
            shown,
            format!(
                "{0} {0}",
                format!("KeyPair({})", pair.public().fingerprint())
            )
        );
    }

    #[test]
    fn a_fingerprint_reads_back_from_its_text() {
        let dir = tempfile::tempdir().unwrap();
        let pair = KeyPair::load_or_create(&dir.path().join("key")).unwrap();
        let print = pair.public().fingerprint();
        let text = print.to_string();
        assert_eq!(text.len(), "sha256:".len() + 43);
        assert_eq!(text.parse(), Ok(print));
        for bad in ["", "sha256:", &text[7..], &text[..49], &format!("{text}A")] {
            assert_eq!(bad.parse::<Fingerprint>(), Err(NotAFingerprint), "{bad}");
        }
        let key = pair.public().to_string();
        assert_eq!(key.len(), "ed25519:".len() + 43);
        assert_eq!(key.parse(), Ok(pair.public()));
        assert_eq!(text.parse::<PublicKey>(), Err(NotAPublicKey));
        assert_eq!(key[..50].parse::<PublicKey>(), Err(NotAPublicKey));
        let der = pair.public().to_der();
        assert_eq!(PublicKey::from_der(&der), Some(pair.public()));
        assert_eq!(PublicKey::from_der(&der[..43]), None);
        assert_eq!(PublicKey::from_der(&[0; 44]), None);
    }
}
