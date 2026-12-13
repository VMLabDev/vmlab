//! Template store and supporting machinery (PRD §4, §6, §7.1).
//!
//! - [`meta`] — `template.wcl` metadata read/written beside each disk image.
//! - [`qimg`] — image operations behind one trait: `vmlab-disk`, or `qemu-img`.
//! - [`store`] — the on-disk store at `~/.local/share/vmlab/templates`.

pub mod agent_install;
pub mod apple_assets;
pub mod artefact;
pub mod asahi;
pub mod bootstrap;
pub mod build;
pub mod catalog;
pub mod cli;
pub mod macos;
pub mod meta;
pub mod oci_bridge;
pub mod qimg;
pub mod registries;
pub mod sdcard;
pub mod store;
pub mod store_view;
pub(crate) mod trust;

pub use meta::{META_FILE, TemplateMeta};
pub use store::TemplateStore;
