//! Template store and supporting machinery (PRD §4, §6, §7.1).
//!
//! - [`meta`] — `template.wcl` metadata read/written beside each disk image.
//! - [`qimg`] — image operations behind one trait: `vmlab-disk`, or `qemu-img`.
//! - [`place`] — which store is in use: the shared one of the machine or the account's own.
//! - [`store`] — the store on disk.

pub mod agent_install;
pub mod apple_assets;
pub mod archive_key;
pub mod artefact;
pub mod asahi;
pub mod bootstrap;
pub mod build;
pub mod build_manifest;
pub mod catalog;
pub mod cli;
pub mod macos;
mod macos_setup;
pub mod meta;
pub mod oci_bridge;
pub mod place;
pub mod qimg;
pub mod registries;
pub mod sdcard;
pub mod store;
pub mod store_view;
pub(crate) mod trust;

pub use meta::{META_FILE, TemplateMeta};
pub use store::TemplateStore;

/// Join the worker before build cleanup. If the build task itself is dropped,
/// the child token still stops the worker at the next chunk.
async fn blocking_build_io<T: Send + 'static>(
    cancel: &tokio_util::sync::CancellationToken,
    work: impl FnOnce(&mut dyn FnMut() -> std::io::Result<()>) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    anyhow::ensure!(!cancel.is_cancelled(), "build cancelled");
    let stop = cancel.child_token();
    let _guard = stop.clone().drop_guard();
    let result = tokio::task::spawn_blocking(move || {
        work(&mut || {
            if stop.is_cancelled() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        })
    })
    .await?;
    anyhow::ensure!(!cancel.is_cancelled(), "build cancelled");
    result
}
