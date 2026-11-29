//! How a VM's UEFI variable store was last booted (PRD §5.2).
//!
//! A VM's `OVMF_VARS.fd` is copied once and kept, so it outlives an edit of
//! `secure_boot`. The secure-boot firmware trusts whatever store it is given:
//! one copied from the blank template leaves it in setup mode, where it
//! verifies nothing, and one a guest ran on without secure boot may hold keys
//! that guest wrote, because the flash is only protected while secure boot is
//! on. Neither can be told from an enrolled store by its size.
//!
//! So each start writes, beside the store, whether it boots with secure boot.
//! A secure-boot start on a store whose last start had none is refused. The
//! record travels with the store: an offline snapshot keeps it, a freeze
//! carries it.
//!
//! A start on the secure-boot build with secure boot off (a profile's
//! `secure_boot_capable`) says `setup`: like `plain` it vouches for nothing,
//! but it names the CODE build the store was booted under, so a store last
//! booted by the plain build keeps that build ([`keeps_plain_build`]) — a
//! different CODE image changes what the TPM measures, which BitLocker reads.
//!
//! A store with no record is one from before vmlab kept it. It is taken at
//! its word, unless it is byte for byte the blank template under a pairing
//! that asked for enrolled keys, which no enrolled store is.

use std::path::Path;

use anyhow::{Context, Result};

/// The record's file name, beside `OVMF_VARS.fd`.
pub(super) const FILE: &str = "OVMF_VARS.boot";

/// What the store's last start was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LastBoot {
    /// Without secure boot: the guest could write every variable.
    Plain,
    /// With secure boot, from the first start on or since the store was made.
    Secure,
    /// On the secure-boot build without secure boot (`secure_boot_capable`):
    /// a blank store in setup mode, where the guest could enroll any key.
    Setup,
}

impl LastBoot {
    /// What a start records: `secure_boot`, else whether it boots the
    /// secure-boot build (`secure_boot_firmware`).
    pub(super) fn of(secure_boot: bool, secure_boot_firmware: bool) -> Self {
        match (secure_boot, secure_boot_firmware) {
            (true, _) => LastBoot::Secure,
            (false, true) => LastBoot::Setup,
            (false, false) => LastBoot::Plain,
        }
    }

    fn word(self) -> &'static str {
        match self {
            LastBoot::Plain => "plain",
            LastBoot::Secure => "secure",
            LastBoot::Setup => "setup",
        }
    }
}

/// Whether a start that would boot the secure-boot build with secure boot
/// off (`secure_boot_capable`) keeps the plain build instead: its store
/// exists and was last booted by the plain build. Swapping the CODE image
/// under an existing store changes the TPM's firmware measurement, which
/// can send BitLocker to recovery, so a store keeps the build it has. A
/// store with no record predates the record and is taken as the secure-boot
/// build's, which is what `windows-11` booted then.
pub(super) fn keeps_plain_build(store_exists: bool, record: Option<LastBoot>) -> bool {
    store_exists && record == Some(LastBoot::Plain)
}

/// The record at `path`, or `None` where there is none. A record that does
/// not say `secure` vouches for nothing, whatever else it says; one that
/// says `setup` still names the build it was booted under.
pub(super) fn read(path: &Path) -> Result<Option<LastBoot>> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim() == LastBoot::Secure.word() => Ok(Some(LastBoot::Secure)),
        Ok(text) if text.trim() == LastBoot::Setup.word() => Ok(Some(LastBoot::Setup)),
        Ok(_) => Ok(Some(LastBoot::Plain)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// Write the record, by a rename, so a reader never sees half of one.
pub(super) fn write(path: &Path, boot: LastBoot) -> Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let staged = path.with_file_name(name);
    std::fs::write(&staged, format!("{}\n", boot.word()))
        .and_then(|()| std::fs::rename(&staged, path))
        .with_context(|| format!("writing {}", path.display()))
}

/// Why a secure-boot start must not use the store at `store`, or `None`
/// when it may. `blank` is the blank VARS template of the store's layout,
/// asked for only under a pairing that wants enrolled keys.
pub(super) fn refusal(
    vm: &str,
    store: &Path,
    record: Option<LastBoot>,
    blank: Option<&Path>,
) -> Result<Option<String>> {
    let why = match record {
        Some(LastBoot::Secure) => return Ok(None),
        Some(LastBoot::Plain | LastBoot::Setup) => {
            "was last booted without secure boot, when the guest could write every variable in \
             it, its keys included"
        }
        None => {
            let Some(blank) = blank else {
                return Ok(None);
            };
            let same = std::fs::read(store)
                .with_context(|| format!("reading {}", store.display()))?
                == std::fs::read(blank).with_context(|| format!("reading {}", blank.display()))?;
            if !same {
                return Ok(None);
            }
            "is the blank template with no keys enrolled, which leaves the firmware in setup \
             mode, verifying nothing"
        }
    };
    Ok(Some(format!(
        "vm \"{vm}\": secure_boot = true, but its UEFI variable store {} {why}. vmlab will not \
         boot the secure-boot firmware on it. Delete that OVMF_VARS.fd to start with a freshly \
         enrolled store (the VM loses its UEFI boot entries and variables), or set \
         secure_boot = false",
        store.display()
    )))
}

/// Why a start with the window device must not boot on this store, or
/// `None` when it may (apps console D9: the window device needs Secure Boot
/// off). A store last booted with secure boot keeps its keys, and the
/// secure-boot build that a `secure_boot_capable` profile boots with
/// `secure_boot = false` still enforces them; the plain build enforces
/// nothing. vmlab never replaces a store, so the fix it names is the
/// user's own.
pub(super) fn window_device_refusal(
    vm: &str,
    store: &Path,
    store_exists: bool,
    secure_boot_firmware: bool,
    record: Option<LastBoot>,
) -> Option<String> {
    (store_exists && secure_boot_firmware && record == Some(LastBoot::Secure)).then(|| {
        format!(
            "vm \"{vm}\": window_device = true needs Secure Boot off, but its UEFI variable \
             store {} was booted with Secure Boot on and keeps the keys enrolled then, so the \
             secure-boot firmware still enforces Secure Boot although secure_boot = false. vmlab \
             does not replace a variable store. Move that OVMF_VARS.fd aside to start on a \
             fresh store with no keys (the VM loses its UEFI boot entries and variables, and \
             BitLocker may ask for its recovery key), or drop `window_device`",
            store.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window device starts on no store whose keys the firmware still
    /// enforces: one booted with secure boot, under the secure-boot build.
    #[test]
    fn the_window_device_refuses_a_store_that_still_enforces_secure_boot() {
        let store = Path::new("/vm/OVMF_VARS.fd");
        let refused =
            window_device_refusal("w", store, true, true, Some(LastBoot::Secure)).expect("refused");
        assert!(refused.contains("vm \"w\""), "{refused}");
        assert!(refused.contains("/vm/OVMF_VARS.fd"), "{refused}");
        assert!(
            refused.contains("Move that OVMF_VARS.fd aside"),
            "{refused}"
        );
        assert!(refused.contains("does not replace"), "{refused}");
        // A fresh store, the plain build, or a store never booted with
        // secure boot: nothing enforces it.
        for (exists, firmware, record) in [
            (false, true, Some(LastBoot::Secure)),
            (true, false, Some(LastBoot::Secure)),
            (true, true, Some(LastBoot::Setup)),
            (true, true, Some(LastBoot::Plain)),
            (true, true, None),
        ] {
            assert_eq!(
                window_device_refusal("w", store, exists, firmware, record),
                None,
                "{exists} {firmware} {record:?}"
            );
        }
    }

    #[test]
    fn the_record_round_trips_and_anything_else_reads_as_plain() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE);
        assert_eq!(read(&path).unwrap(), None);
        for boot in [LastBoot::Secure, LastBoot::Plain, LastBoot::Setup] {
            write(&path, boot).unwrap();
            assert_eq!(read(&path).unwrap(), Some(boot));
        }
        std::fs::write(&path, "secure, honest").unwrap();
        assert_eq!(read(&path).unwrap(), Some(LastBoot::Plain));
    }

    #[test]
    fn a_store_with_no_record_is_refused_only_when_it_is_the_blank_template() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("OVMF_VARS.fd");
        let blank = tmp.path().join("blank.fd");
        std::fs::write(&blank, b"blank").unwrap();

        std::fs::write(&store, b"blank").unwrap();
        let said = refusal("dc01", &store, None, Some(&blank))
            .unwrap()
            .expect("the blank template is refused");
        assert!(
            said.contains("dc01") && said.contains("setup mode"),
            "{said}"
        );
        // `secure_boot_keys = "setup"` asks for exactly that store.
        assert_eq!(refusal("dc01", &store, None, None).unwrap(), None);

        std::fs::write(&store, b"keyed").unwrap();
        assert_eq!(refusal("dc01", &store, None, Some(&blank)).unwrap(), None);
        assert!(
            refusal("dc01", &store, Some(LastBoot::Plain), Some(&blank))
                .unwrap()
                .is_some()
        );
        assert!(
            refusal("dc01", &store, Some(LastBoot::Setup), Some(&blank))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            refusal("dc01", &store, Some(LastBoot::Secure), Some(&blank)).unwrap(),
            None
        );
    }

    /// A start on the secure-boot build with secure boot off records
    /// `setup`, and a store last booted by the plain build keeps it; a new
    /// store, or one booted by the secure-boot build, takes that build.
    #[test]
    fn a_store_keeps_the_build_it_was_booted_under() {
        assert_eq!(LastBoot::of(true, true), LastBoot::Secure);
        assert_eq!(LastBoot::of(false, true), LastBoot::Setup);
        assert_eq!(LastBoot::of(false, false), LastBoot::Plain);

        assert!(keeps_plain_build(true, Some(LastBoot::Plain)));
        for record in [None, Some(LastBoot::Secure), Some(LastBoot::Setup)] {
            assert!(!keeps_plain_build(true, record), "{record:?}");
        }
        assert!(!keeps_plain_build(false, Some(LastBoot::Plain)));
    }
}
