//! How the guest TSC follows from the host TSC, for the exact offsets of a
//! snapshot.
//!
//! KVM and the CPU work out `guest = host * ratio + offset`: the offset
//! (`KVM_VCPU_TSC_OFFSET`) is added after the scaling (`kvm_scale_tsc` and
//! `kvm_compute_l1_tsc_offset` in arch/x86/kvm/x86.c). A sum of offsets and
//! host TSCs is right only with each host TSC scaled first, by the ratio of
//! the host it was read on.

use kvm_bindings::{Msrs, kvm_msr_entry};
use kvm_ioctls::VcpuFd;

use super::{TscState, tsc_offset};
use crate::diagnostics::flight::ordered_tsc;

pub(super) const IA32_TSC: u32 = 0x10;

/// The ratio KVM multiplies the host TSC of a vCPU with, in fixed point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Scaling {
    ratio: u64,
    fraction_bits: u32,
}

impl Scaling {
    /// The guest runs at the TSC of the host.
    pub(super) const NONE: Self = Self {
        ratio: 1,
        fraction_bits: 0,
    };

    /// The ratio as `set_tsc_khz` in arch/x86/kvm/x86.c rounds it.
    fn new(guest_khz: u32, host_khz: u32, fraction_bits: u32) -> Self {
        Self {
            ratio: ((u128::from(guest_khz) << fraction_bits) / u128::from(host_khz)) as u64,
            fraction_bits,
        }
    }

    /// The scaled TSC. The product needs 128 bits: with 48 fraction bits it
    /// is over 64 bits once the host TSC passes 65536.
    pub(super) fn apply(self, host_tsc: u64) -> u64 {
        ((u128::from(host_tsc) * u128::from(self.ratio)) >> self.fraction_bits) as u64
    }

    /// The scaling of `fd`, or `None` when the host TSC is not stable. The
    /// frequency of the guest does not say whether KVM scales: it leaves a
    /// frequency within `tsc_tolerance_ppm` of the host's alone, and it cannot
    /// scale on a CPU without the feature. A read of the guest TSC does.
    pub(super) fn of_vcpu(
        kvm: &kvm_ioctls::Kvm,
        fd: &VcpuFd,
    ) -> Result<Option<Self>, kvm_ioctls::Error> {
        let mut offset = 0;
        tsc_offset(fd, &mut offset, false)?;
        let before = ordered_tsc();
        let guest = guest_tsc(fd)?;
        let span = ordered_tsc().wrapping_sub(before);
        if guest.wrapping_sub(offset).wrapping_sub(before) <= span {
            return Ok(Some(Self::NONE));
        }
        let guest_khz = fd.get_tsc_khz()?;
        Ok(crate::host::kvm_tsc_khz(kvm)
            .map(|host_khz| Self::new(guest_khz, host_khz, fraction_bits())))
    }
}

/// The fraction bits of the TSC ratio: 32 in the MSR of AMD
/// (`svm_hardware_setup`), 48 in the VMCS of Intel (`vmx_hardware_setup`).
fn fraction_bits() -> u32 {
    let vendor = std::arch::x86_64::__cpuid(0);
    let mut name = [0; 12];
    let registers = [vendor.ebx, vendor.edx, vendor.ecx];
    for (bytes, register) in name.as_chunks_mut::<4>().0.iter_mut().zip(registers) {
        *bytes = register.to_le_bytes();
    }
    match &name {
        b"AuthenticAMD" | b"HygonGenuine" => 32,
        _ => 48,
    }
}

pub(super) fn guest_tsc(fd: &VcpuFd) -> Result<u64, kvm_ioctls::Error> {
    let mut msrs = Msrs::from_entries(&[kvm_msr_entry {
        index: IA32_TSC,
        ..Default::default()
    }])
    .expect("one MSR entry");
    match fd.get_msrs(&mut msrs)? {
        1 => Ok(msrs.as_slice()[0].data),
        _ => Err(kvm_ioctls::Error::new(libc::EIO)),
    }
}

/// The host TSC of `saved` with the scaling of the host it was read on. A
/// snapshot without `scaled_tsc` is of a version that ignored the scaling.
/// There `guest_tsc`, the IA32_TSC of the vCPU with `offset`, tells: it was
/// read just after `host_tsc`, so without scaling the two give the same time.
/// With it, that later read is as near as the snapshot comes.
pub(super) fn saved_scaled_tsc(saved: &TscState, offset: u64, guest_tsc: Option<u64>) -> u64 {
    if let Some(scaled) = saved.scaled_tsc {
        return scaled;
    }
    let one_second = u64::from(saved.khz) * 1000;
    match guest_tsc.map(|tsc| tsc.wrapping_sub(offset)) {
        Some(read) if read.wrapping_sub(saved.host_tsc) > one_second => read,
        _ => saved.host_tsc,
    }
}

/// The offset that gives a vCPU the TSC of the snapshot plus `elapsed_ns` of
/// the clock of the VM. The host TSCs are scaled, each by its own host.
pub(super) fn restored_offset(
    offset: u64,
    saved_scaled: u64,
    destination_scaled: u64,
    elapsed_ns: i128,
    khz: u32,
) -> u64 {
    let cycles = elapsed_ns * i128::from(khz) / 1_000_000;
    offset
        .wrapping_add(saved_scaled)
        .wrapping_sub(destination_scaled)
        .wrapping_add(cycles as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST_KHZ: u32 = 4_291_956;
    const GUEST_KHZ: u32 = 2_995_200;
    /// The host TSC after about 100 days.
    const LONG_UPTIME: u64 = 37_000_000_000_000_000;

    fn state(host_tsc: u64, scaled_tsc: Option<u64>) -> TscState {
        TscState {
            host_tsc,
            scaled_tsc,
            clock: 0,
            khz: GUEST_KHZ,
            offsets: Vec::new(),
        }
    }

    #[test]
    fn the_scaled_tsc_keeps_its_width() {
        for bits in [32, 48] {
            let scaling = Scaling::new(GUEST_KHZ, HOST_KHZ, bits);
            let exact = u128::from(LONG_UPTIME) * u128::from(GUEST_KHZ) / u128::from(HOST_KHZ);
            let short = exact as u64 - scaling.apply(LONG_UPTIME);
            // KVM rounds the ratio down, by less than its last bit.
            assert!(short <= (LONG_UPTIME >> bits) + 1, "{bits} bits: {short}");
            assert_eq!(
                Scaling::new(HOST_KHZ, HOST_KHZ, bits).apply(u64::MAX),
                u64::MAX
            );
        }
        assert_eq!(Scaling::NONE.apply(u64::MAX), u64::MAX);
    }

    /// The guest TSC is `scaled host TSC + offset`. The snapshot is of a host
    /// at the frequency of the guest, and the load is on a faster one.
    #[test]
    fn a_restore_on_a_scaling_host_continues_the_guest_tsc() {
        let (saved_host, offset) = (5_000_000_000_000_u64, 0_u64.wrapping_sub(4_000_000_000_000));
        let saved_guest = saved_host.wrapping_add(offset);
        for bits in [32, 48] {
            let scaling = Scaling::new(GUEST_KHZ, HOST_KHZ, bits);
            let scaled = scaling.apply(LONG_UPTIME);
            let restored = restored_offset(offset, saved_host, scaled, 1_000_000_000, GUEST_KHZ);
            assert_eq!(
                scaled.wrapping_add(restored),
                saved_guest + u64::from(GUEST_KHZ) * 1000,
                "one second of the clock after the snapshot"
            );
        }
    }

    #[test]
    fn a_host_without_scaling_gets_the_offset_of_the_raw_host_tsc() {
        for (elapsed, cycles) in [(7_i128, 20_u64), (-7, 20_u64.wrapping_neg())] {
            let restored = restored_offset(
                11,
                saved_scaled_tsc(&state(1_000, Some(Scaling::NONE.apply(1_000))), 11, None),
                Scaling::NONE.apply(LONG_UPTIME),
                elapsed,
                GUEST_KHZ,
            );
            assert_eq!(
                restored,
                11_u64
                    .wrapping_add(1_000)
                    .wrapping_sub(LONG_UPTIME)
                    .wrapping_add(cycles)
            );
        }
    }

    #[test]
    fn an_older_snapshot_tells_its_scaling_by_the_guest_tsc() {
        let offset = 0_u64.wrapping_sub(12_345);
        let old = state(LONG_UPTIME, None);
        let guest = |scaled: u64| Some(scaled.wrapping_add(offset));
        // Unscaled: IA32_TSC was read 3000 cycles after the host TSC.
        assert_eq!(
            saved_scaled_tsc(&old, offset, guest(LONG_UPTIME + 3_000)),
            LONG_UPTIME
        );
        assert_eq!(saved_scaled_tsc(&old, offset, None), LONG_UPTIME);
        // Slower and faster than the host.
        for khz in [GUEST_KHZ, 5_000_000] {
            let scaled = Scaling::new(khz, HOST_KHZ, 32).apply(LONG_UPTIME + 3_000);
            assert_eq!(saved_scaled_tsc(&old, offset, guest(scaled)), scaled);
        }
        assert_eq!(
            saved_scaled_tsc(&state(LONG_UPTIME, Some(7)), offset, guest(9)),
            7
        );
    }
}
