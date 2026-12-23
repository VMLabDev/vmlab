//! Host facts from CPUID and an unstarted, memoryless KVM vCPU.

use std::sync::OnceLock;

use kvm_bindings::{KVM_CLOCK_TSC_STABLE, kvm_clock_data};
use kvm_ioctls::Kvm;
use vmlab_hv_proto::host::HostFacts;

use crate::VmmError;

/// The host CPU's invariant TSC, CPUID 0x80000007 EDX bit 8.
fn invariant_tsc() -> bool {
    std::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0007
        && std::arch::x86_64::__cpuid(0x8000_0007).edx & (1 << 8) != 0
}

pub fn probe() -> Result<HostFacts, VmmError> {
    match Kvm::new() {
        Ok(kvm) => probe_kvm(&kvm),
        Err(error)
            if matches!(
                error.errno(),
                libc::ENOENT | libc::ENODEV | libc::EACCES | libc::EPERM
            ) =>
        {
            Ok(HostFacts {
                kvm: false,
                tsc_khz: None,
                invariant_tsc: invariant_tsc(),
                stable_tsc: false,
            })
        }
        Err(error) => Err(VmmError::KvmOpen(error.to_string())),
    }
}

/// The facts of a host with KVM, read from a scratch VM.
///
/// `KVM_GET_TSC_KHZ` says nothing about stability: the vCPU ioctl returns the
/// stored frequency and never fails (`kvm_arch_vcpu_ioctl` in Linux 5.4 to
/// 7.3). `KVM_CLOCK_TSC_STABLE` does. KVM sets it while the VM uses the master
/// clock (`__get_kvmclock`), which needs the clock source of the host to be
/// the TSC or the Hyper-V TSC page (`gtod_is_based_on_tsc`), and Linux stops
/// using a TSC that it marks unstable. The Hyper-V page is the clock source
/// of a Hyper-V guest, such as WSL 2, whose TSC Linux does not trust by
/// itself, and KVM does not count that TSC as unstable
/// (`kvm_check_tsc_unstable`). A host set to another clock source by hand
/// counts as not stable.
fn probe_kvm(kvm: &Kvm) -> Result<HostFacts, VmmError> {
    let vm = kvm
        .create_vm()
        .map_err(|e| VmmError::ioctl("KVM_CREATE_VM (host probe)", e))?;
    let cpu = vm
        .create_vcpu(0)
        .map_err(|e| VmmError::ioctl("KVM_CREATE_VCPU (host probe)", e))?;
    let khz = cpu
        .get_tsc_khz()
        .map_err(|e| VmmError::ioctl("KVM_GET_TSC_KHZ (host probe)", e))?;
    // KVM decides on the master clock when a vCPU runs or the clock is set
    // (`pvclock_update_vm_gtod_copy`), and this vCPU never runs.
    vm.set_clock(&kvm_clock_data::default())
        .map_err(|e| VmmError::ioctl("KVM_SET_CLOCK (host probe)", e))?;
    let clock = vm
        .get_clock()
        .map_err(|e| VmmError::ioctl("KVM_GET_CLOCK (host probe)", e))?;
    Ok(kvm_facts(invariant_tsc(), khz, clock.flags))
}

fn kvm_facts(invariant_tsc: bool, khz: u32, clock_flags: u32) -> HostFacts {
    let stable_tsc = khz > 0 && clock_flags & KVM_CLOCK_TSC_STABLE != 0;
    HostFacts {
        kvm: true,
        tsc_khz: stable_tsc.then_some(khz),
        invariant_tsc,
        stable_tsc,
    }
}

/// Whether KVM trusts the host TSC as a clock now. Asked again on each call:
/// Linux can mark the TSC unstable while a machine runs.
pub(crate) fn stable_tsc(kvm: &Kvm) -> bool {
    probe_kvm(kvm).is_ok_and(|facts| facts.stable_tsc)
}

/// The TSC frequency KVM measured on the host, or `None` without a stable TSC.
pub(crate) fn kvm_tsc_khz(kvm: &Kvm) -> Option<u32> {
    probe_kvm(kvm).ok().and_then(|facts| facts.tsc_khz)
}

/// Whether a nested guest is offered the host's invariant TSC. The host is
/// probed once per process, so a machine logs at most one line.
pub(crate) fn offers_invariant_tsc(kvm: &Kvm) -> bool {
    static OFFERS: OnceLock<bool> = OnceLock::new();
    *OFFERS.get_or_init(|| {
        let facts = probe_kvm(kvm);
        if let Some(line) = withheld(invariant_tsc(), &facts) {
            log::warn!("{line}");
        }
        facts.is_ok_and(|facts| facts.offers_invariant_tsc())
    })
}

/// The log line when the host CPU has an invariant TSC that is not offered.
fn withheld(invariant_tsc: bool, facts: &Result<HostFacts, VmmError>) -> Option<String> {
    let reason = match facts {
        _ if !invariant_tsc => return None,
        Ok(facts) if facts.offers_invariant_tsc() => return None,
        Ok(_) => "KVM does not report the host TSC as stable".to_owned(),
        Err(error) => format!("the host TSC could not be checked: {error}"),
    };
    Some(format!(
        "the nested guest is not offered the invariant TSC of the host CPU by default: {reason}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_invariant_tsc_needs_the_cpuid_bit_and_a_stable_clock() {
        for (invariant, khz, flags, stable, offers) in [
            (true, 3_000_000, KVM_CLOCK_TSC_STABLE, true, true),
            // The other flags of KVM_GET_CLOCK do not count.
            (true, 3_000_000, !KVM_CLOCK_TSC_STABLE, false, false),
            (true, 3_000_000, 0, false, false),
            (true, 0, KVM_CLOCK_TSC_STABLE, false, false),
            (false, 3_000_000, KVM_CLOCK_TSC_STABLE, true, false),
            (false, 3_000_000, 0, false, false),
        ] {
            let facts = kvm_facts(invariant, khz, flags);
            assert_eq!(facts.stable_tsc, stable, "{facts:?}");
            assert_eq!(facts.tsc_khz, stable.then_some(khz), "{facts:?}");
            assert_eq!(facts.offers_invariant_tsc(), offers, "{facts:?}");
            // A CPU without the bit has nothing to withhold.
            let line = withheld(invariant, &Ok(facts));
            assert_eq!(line.is_some(), invariant && !offers, "{line:?}");
        }
        let failed = || Err(VmmError::Other("no VM".into()));
        assert!(withheld(true, &failed()).unwrap().contains("no VM"));
        assert_eq!(withheld(false, &failed()), None);
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn the_probe_agrees_with_the_clock_source_of_the_host() {
        let facts = probe().unwrap();
        if !facts.kvm {
            eprintln!("skipping the TSC probe: /dev/kvm unavailable");
            return;
        }
        let source = std::fs::read_to_string(
            "/sys/devices/system/clocksource/clocksource0/current_clocksource",
        )
        .unwrap();
        let tsc_based = ["tsc", "hyperv_clocksource_tsc_page"].contains(&source.trim());
        assert_eq!(facts.stable_tsc, tsc_based, "{source}: {facts:?}");
    }
}
