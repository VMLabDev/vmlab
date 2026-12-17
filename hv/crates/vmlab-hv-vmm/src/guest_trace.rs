//! The guest trace of a debug run (card MC6b): the spec that `vmlab-hv
//! --trace` gives, which every emulated aarch64 vCPU made after it takes
//! (`vcpu::emulated`), and the regions that the machine names for it. The
//! trace itself is `vmlab_hv_tcg_aarch64::trace`; `hv/docs/guest-trace.md`
//! says how to use it.
//!
//! The regions are the machine's: the apple machine names the segments of
//! the kernel collection at their slid addresses at each boot
//! (`apple::kernel_collection_images`), so a trace reads the same offsets
//! whatever the slide.

use std::sync::{Arc, LazyLock, OnceLock, RwLock};

pub use vmlab_hv_tcg_aarch64::trace::{Place, Region, Regions, Spec, Trace};

static SPEC: OnceLock<Spec> = OnceLock::new();
static REGIONS: LazyLock<Regions> = LazyLock::new(|| Arc::new(RwLock::new(Vec::new())));

/// Turn the trace on for the vCPUs made from now on. The first spec stays.
pub fn set_spec(spec: Spec) {
    let _ = SPEC.set(spec);
}

/// The spec of the run, when the trace is on.
pub fn spec() -> Option<&'static Spec> {
    SPEC.get()
}

/// The regions that every vCPU's trace names its addresses in.
pub fn regions() -> Regions {
    REGIONS.clone()
}

/// Name `regions` in place of those named before, and log them when the
/// trace is on.
pub fn set_regions(regions: Vec<Region>) {
    if spec().is_some() {
        for region in &regions {
            log::info!(
                "guest trace: region {} at {:#x}, {:#x} bytes",
                region.name,
                region.start,
                region.end - region.start
            );
        }
    }
    if let Ok(mut held) = REGIONS.write() {
        *held = regions;
    }
}
