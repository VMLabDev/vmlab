//! The comparison of BD4: the root hash that the sealed system volume
//! holds in its integrity metadata (the reference, pages 150 and 151)
//! against the payload of the root hash file on the Preboot volume (T1,
//! the stock partition layout, names such files among the boot objects).
//!
//! By RA3 nobody runs the boot loader's check, so the template build makes
//! the same comparison itself. It verifies no signature of Apple: it
//! compares two values that are both on the disk. What the payload of the
//! root hash file holds is not in the reference (O20): the comparison takes
//! it as the bare root hash. The path of the file is the caller's: it is a fact of the
//! user's image (MC2), not of the format.

use super::Source;
use super::check::{fail, rules};
use super::container::Container;
use super::im4p_payload;
use super::volume::{self, HashType, Volume};

/// What the comparison found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The payload is the root hash.
    Match { hash_type: HashType, hash: Vec<u8> },
    /// The payload is not the root hash.
    Differs {
        hash_type: HashType,
        volume: Vec<u8>,
        file: Vec<u8>,
    },
}

/// Which volumes and which file to compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inputs<'a> {
    /// The path of the root hash file on the Preboot volume.
    pub root_hash_file: &'a str,
    /// The name of the system volume when the container has more than
    /// one sealed system volume.
    pub system_volume: Option<&'a str>,
}

fn pick<'v>(
    volumes: &'v [Volume],
    role: u16,
    name: Option<&str>,
    what: &str,
) -> Result<&'v Volume, String> {
    let found: Vec<&Volume> = volumes
        .iter()
        .filter(|v| v.sb.role == role && name.is_none_or(|n| v.sb.volname == n))
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("the container has no {what} volume")),
        _ => Err(format!(
            "the container has {} {what} volumes: name one",
            found.len()
        )),
    }
}

/// Compare the root hash of the sealed system volume with the root hash
/// file on the Preboot volume of the container in `src`.
pub fn compare(src: &dyn Source, inputs: &Inputs<'_>) -> Result<Outcome, String> {
    let c = Container::open(src)?;
    let volumes: Vec<Volume> = volume::volumes(&c)?
        .into_iter()
        .filter_map(Result::ok)
        .collect();
    let system = pick(
        &volumes,
        volume::APFS_VOL_ROLE_SYSTEM,
        inputs.system_volume,
        "system",
    )?;
    let preboot = pick(&volumes, volume::APFS_VOL_ROLE_PREBOOT, None, "Preboot")?;
    if !system.sb.sealed() || system.sb.integrity_meta_oid == 0 {
        return Err(fail(
            &rules::SEALED_VOLUME,
            format!("the system volume {} is not sealed", system.sb.volname),
        ));
    }
    let integrity = system.integrity(&c)?;
    if integrity.flags & volume::APFS_SEAL_BROKEN != 0 {
        return Err(format!(
            "the seal of {} was broken at transaction {}: there is no root hash to compare",
            system.sb.volname, integrity.broken_xid
        ));
    }
    let hash_type = HashType::of(integrity.hash_type).ok_or_else(|| {
        fail(
            &rules::INTEGRITY_META,
            format!("hash type {}", integrity.hash_type),
        )
    })?;
    let hash = integrity.root_hash.ok_or_else(|| {
        fail(
            &rules::INTEGRITY_META,
            "the root hash is outside the integrity metadata",
        )
    })?;
    let id = preboot.lookup(&c, inputs.root_hash_file)?;
    let file = preboot.read_file(&c, id)?;
    let payload = im4p_payload(&file)?;
    Ok(if payload == hash {
        Outcome::Match { hash_type, hash }
    } else {
        Outcome::Differs {
            hash_type,
            volume: hash,
            file: payload,
        }
    })
}
