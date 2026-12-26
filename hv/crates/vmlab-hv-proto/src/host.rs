//! Host facts returned as JSON by `vmlab-hv --probe`, without running a guest.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostFacts {
    pub kvm: bool,
    /// The unscaled KVM vCPU frequency. Absent when KVM or a stable TSC is unavailable.
    pub tsc_khz: Option<u32>,
    /// CPUID.80000007H:EDX[8] on the host CPU.
    pub invariant_tsc: bool,
    /// KVM trusts the host TSC as a clock (`KVM_CLOCK_TSC_STABLE`) and knows
    /// its frequency.
    pub stable_tsc: bool,
}

impl HostFacts {
    /// Whether a guest may be shown the invariant TSC. The CPUID bit alone is
    /// not enough: on a host whose TSC Linux marked unstable, KVM moves the
    /// TSC offset of each vCPU.
    pub fn offers_invariant_tsc(&self) -> bool {
        self.kvm && self.invariant_tsc && self.stable_tsc
    }
}

/// What `vmlab-hv --probe-gpu-ram <render node>` prints as JSON. `Err` says
/// why the GPU cannot render the jobs of the M1's GPU at all, by the check
/// and in the words of a start (card #3274).
pub type GpuRamAnswer = Result<GpuRamFacts, String>;

/// What a host GPU does with a pointer into guest RAM (card #3272). A GPU that imports
/// it needs no udmabuf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuRamFacts {
    /// The Vulkan device's name.
    pub device: String,
    pub host_pointer: bool,
    /// Why the device does not import one.
    pub why: Option<String>,
}
