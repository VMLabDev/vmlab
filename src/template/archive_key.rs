//! The keys of the encrypted images of a macOS restore image (cards #3259
//! and #3264).
//!
//! The restore image of macOS 27.3.1 holds its system image and its OS
//! cryptex as Apple Encrypted Archives (`vmlab_hv_firmware::apple::aea`).
//! The user gets their keys on a Mac with [`SCRIPT`] and puts them into the
//! host configuration, one block `host { apple { image_key … } }` for each
//! image ([`AppleHost::image_keys`]). A build asks no server for a key: one
//! that lacks a key refuses, names the image and names the script.
//!
//! The labels of a block say where to look. The image itself decides: the
//! header of an archive has a MAC that only its own key gives, so a key
//! under the wrong label, or of another build of the same release, is found
//! before a byte of the image is used. A key is in no log and no message,
//! and the build writes it into no file.

use anyhow::{Result, anyhow, ensure};
use vmlab_hv_firmware::apple::{
    aea::{self, Aea},
    apfs::Source,
};

use super::macos::Version;
use crate::config::host::{AppleHost, AppleImageKey};

/// The script that gets the keys, and the restore image, on a Mac.
pub const SCRIPT: &str = "scripts/macos-image-keys.pl";
/// The page of the manual about it.
pub const MANUAL: &str = "docs/manual/pages/guide/macos-image-keys.wcl";

/// The system image, the OS cryptex and the App cryptex as an `image_key`
/// names them.
pub const SYSTEM: &str = "system";
pub const OS_CRYPTEX: &str = "os-cryptex";
pub const APP_CRYPTEX: &str = "app-cryptex";

/// The images that a disk needs: the key of the build manifest and the name
/// of an `image_key`. [`SCRIPT`] has the same table.
pub const IMAGES: [(&str, &str); 3] = [
    ("OS", SYSTEM),
    ("Cryptex1,SystemOS", OS_CRYPTEX),
    ("Cryptex1,AppOS", APP_CRYPTEX),
];

/// The keys of the images of one release, in the host configuration.
#[derive(Clone, Copy)]
pub struct Keys<'a> {
    /// The release, whose name is the first label.
    pub release: Version,
    pub host: &'a AppleHost,
}

impl Keys<'_> {
    /// The block of the key of `image`, for the words.
    fn field(&self, image: &str) -> String {
        format!("host.apple.image_key {:?} {image:?}", self.release.name())
    }

    fn of(&self, image: &str) -> Option<&AppleImageKey> {
        let name = (self.release.name().to_string(), image.to_string());
        self.host.image_keys.get(&name)
    }

    /// Refuse the encrypted ones of `images`, each by its name, that have no
    /// key or another one's. One refusal names every key that is missing.
    pub fn check(&self, images: &[(&str, &dyn Source)]) -> Result<()> {
        let mut encrypted = Vec::new();
        for (image, src) in images {
            if aea::is_aea(*src).map_err(|e| anyhow!("the image {image:?}: {e}"))? {
                encrypted.push((*image, *src));
            }
        }
        let missing: Vec<&str> = encrypted
            .iter()
            .map(|e| e.0)
            .filter(|image| self.of(image).is_none())
            .collect();
        ensure!(missing.is_empty(), self.missing(&missing));
        for (image, src) in encrypted {
            self.open(image, src)?;
        }
        Ok(())
    }

    /// The words for the encrypted images `images` without a key.
    fn missing(&self, images: &[&str]) -> String {
        let names: Vec<String> = images.iter().map(|i| format!("{i:?}")).collect();
        let fields: Vec<String> = images.iter().map(|i| self.field(i)).collect();
        let (image, is, key) = match images {
            [_] => ("image", "is", "no key for it"),
            _ => ("images", "are", "no keys for them"),
        };
        format!(
            "macOS {}: the {image} {} {is} encrypted, and the host configuration has {key} ({}). \
             Run {SCRIPT} on a Mac, and see {MANUAL}",
            self.release.name(),
            names.join(" and "),
            fields.join(", ")
        )
    }

    /// What the archive `src`, the image `image`, holds, read through its
    /// key.
    pub fn open<'s>(&self, image: &str, src: &'s dyn Source) -> Result<Aea<'s>> {
        let key = self
            .of(image)
            .ok_or_else(|| anyhow!(self.missing(&[image])))?;
        Aea::open(src, key.expose()).map_err(|e| {
            anyhow!(
                "macOS {}: the key in {} does not open the image {image:?}: {e}. It is the key of \
                 another image, or the file is damaged: check it with just apple-assets::verify \
                 {}, then run {SCRIPT} on a Mac",
                self.release.name(),
                self.field(image),
                self.release.restore_image().unwrap_or_default()
            )
        })
    }
}

#[cfg(test)]
mod script_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aws_lc_rs::{aead, agreement};
    use hkdf::Hkdf;
    use sha2_10::Sha256;
    use vmlab_hv_firmware::apple::aea::testing::{Plan, seal};
    use vmlab_hv_firmware::apple::udif::testing::base64 as encode;

    /// The fields of an archive with the address of its key file and with
    /// its wrapped key, as [`SCRIPT`] reads them.
    const URL_FIELD: &str = "com.apple.wkms.fcs-key-url";
    const RESPONSE_FIELD: &str = "com.apple.wkms.fcs-response";

    /// The host configuration with the made-up `keys` of the release
    /// `release`, each by its image.
    pub(crate) fn host(release: &str, keys: &[(&str, [u8; aea::KEY])]) -> AppleHost {
        use base64::Engine as _;
        let mut host = AppleHost::default();
        for (image, key) in keys {
            let text = base64::engine::general_purpose::STANDARD.encode(key);
            host.image_keys.insert(
                (release.to_string(), image.to_string()),
                AppleImageKey::parse(&text).unwrap(),
            );
        }
        host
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

    /// A SEC1 private key of the curve P-256 (RFC 5915) as DER.
    fn sec1(secret: &[u8], public: &[u8]) -> Vec<u8> {
        let head = [&[0x30, 0x77, 2, 1, 1, 4, 32][..], secret].concat();
        let curve = [
            0xa0, 10, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7, 0xa1, 0x44, 3, 0x42, 0,
        ];
        [&head, &curve[..], public].concat()
    }

    /// What [`wrapped`] seals with is HPKE: it opens the first message of
    /// the vector for the base mode with DHKEM(P-256), HKDF-SHA256 and
    /// AES-256-GCM in the test vectors of RFC 9180 (github.com/cfrg/draft-irtf-cfrg-hpke, `test-vectors.json`).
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
        let private =
            agreement::PrivateKey::from_private_key_der(&agreement::ECDH_P256, &der).unwrap();
        let public = private.compute_public_key().unwrap();
        let (key, nonce) = agreement::agree(
            &private,
            agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &enc),
            anyhow!("the keys of the vector"),
            |dh| schedule(dh, &enc, public.as_ref(), info),
        )
        .unwrap();
        let mut bytes = sealed;
        let plain = key
            .open_in_place(nonce, aead::Aad::from(b"Count-0"), &mut bytes)
            .unwrap();
        assert_eq!(plain, b"Beauty is truth, truth beauty");
    }

    /// A made-up archive of `file` with the key `key` that names the key file
    /// `url`, and that key file.
    pub(crate) fn wrapped(file: &[u8], key: [u8; aea::KEY], url: &str) -> (Vec<u8>, Vec<u8>) {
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

    /// Card #3264, both refusals: a missing key names the image, the field,
    /// the script and the page, and one refusal names all that are missing.
    /// A key of another image is refused by the field. No refusal shows a
    /// key, and an image that is not encrypted needs none.
    #[test]
    fn a_missing_key_and_a_wrong_one_are_refused_by_the_name_of_the_image() {
        let archive = |key| seal(b"made-up file", &key, &Plan::default());
        let (one, two) = ([0x21; aea::KEY], [0x43; aea::KEY]);
        let (system, os) = (archive(one), archive(two));
        let plain = b"a made-up plain image".to_vec();
        let images: [(&str, &dyn Source); 3] =
            [(SYSTEM, &system), (OS_CRYPTEX, &os), (APP_CRYPTEX, &plain)];
        let check = |host: &AppleHost| {
            let release = Version::V27_3_1;
            Keys { release, host }.check(&images)
        };
        check(&host("27.3.1", &[(SYSTEM, one), (OS_CRYPTEX, two)])).unwrap();

        let err = check(&host("27.3.1", &[(SYSTEM, one)])).unwrap_err();
        assert_eq!(
            err.to_string(),
            "macOS 27.3.1: the image \"os-cryptex\" is encrypted, and the host configuration has \
             no key for it (host.apple.image_key \"27.3.1\" \"os-cryptex\"). Run \
             scripts/macos-image-keys.pl on a Mac, and see \
             docs/manual/pages/guide/macos-image-keys.wcl"
        );
        // The keys of another release are no keys of this one.
        let err = check(&host("13.5", &[(SYSTEM, one), (OS_CRYPTEX, two)])).unwrap_err();
        let err = err.to_string();
        for want in [
            "the images \"system\" and \"os-cryptex\" are encrypted",
            "host.apple.image_key \"27.3.1\" \"system\", host.apple.image_key",
        ] {
            assert!(err.contains(want), "{err}");
        }

        let err = check(&host("27.3.1", &[(SYSTEM, two), (OS_CRYPTEX, one)])).unwrap_err();
        let err = format!("{err:?}");
        for want in [
            "the key in host.apple.image_key \"27.3.1\" \"system\" does not open",
            "just apple-assets::verify restore-image-27.3.1, ",
            SCRIPT,
        ] {
            assert!(err.contains(want), "{err}");
        }
        for key in [one, two] {
            assert!(!err.contains(&hex::encode(key)) && !err.contains(&encode(&key)));
        }
    }

    /// The refusals send the user to files that are there.
    #[test]
    fn the_script_and_its_page_are_there() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for file in [SCRIPT, MANUAL] {
            assert!(root.join(file).is_file(), "{file}");
        }
    }
}
