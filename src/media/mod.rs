//! Media building (PRD §6.3).
//!
//! Builds ISO and floppy images from folders on disk — unattend files,
//! driver bundles, agent installers, offline payload delivery — with a
//! content-addressed cache so unchanged folders never rebuild.

mod cache;
mod floppy;
mod hash;
mod iso;

pub use cache::{MediaCache, private_floppy};

use crate::config::model::MediaKind;

/// Use the label that the image tool receives as the cache key.
pub(crate) fn validated_label(kind: MediaKind, label: &str) -> anyhow::Result<String> {
    match kind {
        MediaKind::Iso => iso::validate_iso_label(label).map(|()| label.to_owned()),
        MediaKind::Floppy => floppy::validate_floppy_label(label),
    }
}
