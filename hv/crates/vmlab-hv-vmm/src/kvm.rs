//! KVM VM setup: the `/dev/kvm` fd, one VM, in-kernel irqchip and PIT, and
//! CPUID passthrough.

use std::sync::Arc;

use kvm_bindings::{CpuId, KVM_MAX_CPUID_ENTRIES, kvm_pit_config};
use kvm_ioctls::{Cap, Kvm, VcpuFd, VmFd};

use crate::error::{VmmError, VmmError as E};

/// Addresses KVM manages inside the PCI hole for real-mode emulation
/// (kernel memory mapped there, not guest RAM).
const KVM_TSS_ADDR: usize = 0xFEFFD000;
const KVM_IDENTITY_MAP_ADDR: u64 = 0xFEFF_C000;

/// Make the in-kernel PIT drop the ticks the guest was too late to take
/// (`pit_reinject = 0`). KVM's default replays each of them, one straight
/// after another, once the guest takes interrupts again. `needed_by` names
/// the feature in the error of a host without the capability.
pub fn discard_missed_pit_ticks(
    kvm: &Kvm,
    vm: &VmFd,
    needed_by: &'static str,
) -> Result<(), VmmError> {
    use std::os::fd::AsRawFd;
    if !kvm.check_extension(Cap::ReinjectControl) {
        return Err(E::KvmCap(needed_by));
    }
    let control = kvm_bindings::kvm_reinject_control::default();
    // Linux x86 _IO(KVMIO, 0x71), with a pointer despite its _IO encoding.
    // SAFETY: vm is live and control is an initialized UAPI input structure.
    let result = unsafe { libc::ioctl(vm.as_raw_fd(), 0xae71 as libc::c_ulong, &control) };
    if result < 0 {
        return Err(VmmError::Other(format!(
            "KVM_REINJECT_CONTROL: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

/// One KVM virtual machine.
pub struct KvmVm {
    pub kvm: Kvm,
    pub vm: Arc<VmFd>,
    cpuid: CpuId,
}

impl KvmVm {
    pub fn new() -> Result<Self, VmmError> {
        let kvm = Kvm::new().map_err(|e| E::KvmOpen(e.to_string()))?;
        if !kvm.check_extension(Cap::UserMemory) {
            return Err(E::KvmCap("user memory regions"));
        }
        if !kvm.check_extension(Cap::Irqchip) {
            return Err(E::KvmCap("in-kernel irqchip"));
        }
        let vm = kvm.create_vm().map_err(|e| E::ioctl("KVM_CREATE_VM", e))?;
        // Must precede KVM_CREATE_IRQCHIP + vCPUs.
        vm.set_tss_address(KVM_TSS_ADDR)
            .map_err(|e| E::ioctl("KVM_SET_TSS_ADDR", e))?;
        vm.set_identity_map_address(KVM_IDENTITY_MAP_ADDR)
            .map_err(|e| E::ioctl("KVM_SET_IDENTITY_MAP_ADDR", e))?;
        vm.create_irq_chip()
            .map_err(|e| E::ioctl("KVM_CREATE_IRQCHIP", e))?;
        vm.create_pit2(kvm_pit_config::default())
            .map_err(|e| E::ioctl("KVM_CREATE_PIT2", e))?;
        let cpuid = kvm
            .get_supported_cpuid(KVM_MAX_CPUID_ENTRIES)
            .map_err(|e| E::ioctl("KVM_GET_SUPPORTED_CPUID", e))?;
        Ok(KvmVm {
            kvm,
            vm: Arc::new(vm),
            cpuid,
        })
    }

    /// Maximum vCPU count the kernel allows.
    pub fn max_vcpus(&self) -> usize {
        self.kvm.get_max_vcpus()
    }

    pub fn processor_id(
        &self,
        count: u32,
        policy: vmlab_hv_proto::machine::CpuPolicy,
        model: Option<&str>,
    ) -> Result<[u8; 8], VmmError> {
        let cpuid = self.guest_cpuid(0, count, policy, model)?;
        let leaf = cpuid
            .as_slice()
            .iter()
            .find(|entry| entry.function == 1)
            .ok_or_else(|| VmmError::Other("CPUID lacks processor identity".into()))?;
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&leaf.eax.to_le_bytes());
        bytes[4..].copy_from_slice(&leaf.edx.to_le_bytes());
        Ok(bytes)
    }

    /// The value of `etc/msr_feature_control`, which the firmware writes to
    /// IA32_FEATURE_CONTROL on every CPU: `None` unless the machine is
    /// nested and its vCPUs see VMX.
    pub fn feature_control(
        &self,
        count: u32,
        policy: vmlab_hv_proto::machine::CpuPolicy,
        model: Option<&str>,
    ) -> Result<Option<u64>, VmmError> {
        if policy != vmlab_hv_proto::machine::CpuPolicy::Nested {
            return Ok(None);
        }
        let cpuid = self.guest_cpuid(0, count, policy, model)?;
        Ok(feature_control(cpuid.as_slice()))
    }

    /// The CPUID vCPU `id` of `count` is given under `policy` and `model`.
    pub(crate) fn guest_cpuid(
        &self,
        id: u8,
        count: u32,
        policy: vmlab_hv_proto::machine::CpuPolicy,
        model: Option<&str>,
    ) -> Result<CpuId, VmmError> {
        let mut cpuid = self.cpuid.clone();
        filter_cpuid(&mut cpuid, id, count, policy)?;
        if model == Some("pentium3") {
            pentium3_cpuid(&mut cpuid, id)?;
        }
        if model == Some("Skylake-Client-v4") {
            cpuid = crate::macos::skylake_cpuid(id, count)?;
        }
        Ok(cpuid)
    }

    pub fn physical_address_bits(&self, model: Option<&str>) -> u8 {
        if model == Some("pentium3") {
            32
        } else if model == Some("Skylake-Client-v4") {
            40
        } else {
            self.cpuid
                .as_slice()
                .iter()
                .find(|entry| entry.function == 0x8000_0008)
                .map_or(36, |leaf| (leaf.eax & 0xff) as u8)
        }
    }

    pub(crate) fn amd_hypertransport(&self, model: Option<&str>) -> bool {
        model != Some("Skylake-Client-v4")
            && self.cpuid.as_slice().iter().any(|entry| {
                entry.function == 0
                    && (entry.ebx, entry.ecx, entry.edx) == (0x68747541, 0x444d4163, 0x69746e65)
            })
    }

    /// SeaBIOS places this platform's small prefetchable BARs near the top
    /// of its usable physical address space, with padding when high RAM exists.
    pub(crate) fn seabios_pci64_base(&self, high_ram: bool) -> u64 {
        let bits = self
            .cpuid
            .as_slice()
            .iter()
            .find(|e| e.function == 0x8000_0008)
            .map_or(36, |e| e.eax & 0xff)
            .clamp(32, 44);
        let top = 1u64 << bits;
        top - if high_ram { top / 8 } else { 1 << 30 }
    }

    pub(crate) fn ovmf_pci64_base(&self, model: Option<&str>) -> u64 {
        if model == Some("Skylake-Client-v4") {
            return 32 << 30;
        }
        let bits = self.physical_address_bits(model).clamp(32, 46);
        let top = 1u64 << bits;
        top - top / 8
    }

    /// Create vCPU `id` with the host's supported CPUID passed through.
    pub fn create_vcpu(&self, id: u8) -> Result<VcpuFd, VmmError> {
        self.create_vcpu_with_policy(id, 1, vmlab_hv_proto::machine::CpuPolicy::Host)
    }

    pub fn create_vcpu_with_policy(
        &self,
        id: u8,
        count: u32,
        policy: vmlab_hv_proto::machine::CpuPolicy,
    ) -> Result<VcpuFd, VmmError> {
        self.create_vcpu_with_model(id, count, policy, None)
    }

    pub fn create_vcpu_with_model(
        &self,
        id: u8,
        count: u32,
        policy: vmlab_hv_proto::machine::CpuPolicy,
        model: Option<&str>,
    ) -> Result<VcpuFd, VmmError> {
        let vcpu = self
            .vm
            .create_vcpu(id as u64)
            .map_err(|e| E::ioctl("KVM_CREATE_VCPU", e))?;
        let cpuid = self.guest_cpuid(id, count, policy, model)?;
        vcpu.set_cpuid2(&cpuid)
            .map_err(|e| E::ioctl("KVM_SET_CPUID2", e))?;
        Ok(vcpu)
    }

    /// Raise or lower a legacy GSI line (in-kernel PIC/IOAPIC input).
    pub fn set_irq_line(&self, gsi: u32, active: bool) -> Result<(), VmmError> {
        self.vm
            .set_irq_line(gsi, active)
            .map_err(|e| E::ioctl("KVM_IRQ_LINE", e))
    }

    /// Deliver one MSI/MSI-X message; returns whether it was routed.
    pub fn signal_msi(&self, address: u64, data: u32) -> Result<bool, VmmError> {
        let msi = kvm_bindings::kvm_msi {
            address_lo: address as u32,
            address_hi: (address >> 32) as u32,
            data,
            ..Default::default()
        };
        match self.vm.signal_msi(msi) {
            Ok(delivered) => Ok(delivered > 0),
            Err(e) => Err(E::ioctl("KVM_SIGNAL_MSI", e)),
        }
    }
}

fn pentium3_cpuid(cpuid: &mut CpuId, id: u8) -> Result<(), VmmError> {
    let mut entries = cpuid
        .as_slice()
        .iter()
        .filter(|entry| entry.function <= 3 || (0x4000_0000..0x5000_0000).contains(&entry.function))
        .copied()
        .collect::<Vec<_>>();
    for entry in &mut entries {
        match entry.function {
            0 => {
                entry.eax = 3;
                entry.ebx = 0x756e6547;
                entry.edx = 0x49656e69;
                entry.ecx = 0x6c65746e;
            }
            1 => {
                entry.eax = 0x673;
                entry.ebx = u32::from(id) << 24;
                entry.ecx = 1 << 31;
                entry.edx &= 0x0383_fbff;
            }
            2 => {
                entry.eax = 0x0302_0101;
                entry.ebx = 0;
                entry.ecx = 0;
                entry.edx = 0x0c04_0843;
            }
            3 => {
                entry.eax = 0;
                entry.ebx = 0;
                entry.ecx = 0;
                entry.edx = 0;
            }
            _ => {}
        }
    }
    entries.push(kvm_bindings::kvm_cpuid_entry2 {
        function: 0x8000_0000,
        eax: 0x8000_0000,
        ..Default::default()
    });
    *cpuid = CpuId::from_entries(&entries)
        .map_err(|e| VmmError::Other(format!("pentium3 CPUID: {e}")))?;
    Ok(())
}

/// IA32_FEATURE_CONTROL's lock bit.
pub const FEATURE_CONTROL_LOCKED: u64 = 1;
/// VMXON allowed outside SMX operation.
pub const FEATURE_CONTROL_VMX_OUTSIDE_SMX: u64 = 1 << 2;
/// SGX launch control writable (IA32_SGXLEPUBKEYHASHn).
pub const FEATURE_CONTROL_SGX_LC: u64 = 1 << 17;
/// SGX enabled.
pub const FEATURE_CONTROL_SGX: u64 = 1 << 18;

/// What a firmware writes to IA32_FEATURE_CONTROL for a vCPU of this
/// CPUID: locked, with VMX outside SMX, and the SGX bits only where CPUID
/// leaf 7 shows SGX. A vCPU without VMX gets `None` and no fw_cfg file:
/// Windows reads an unlocked MSR, or a locked one without VMX, as
/// virtualization turned off in the firmware. LMCE stays clear: vmlab-hv
/// never sets up MCE with `KVM_X86_SETUP_MCE`, so MCG_CAP lacks LMCE_P.
pub(crate) fn feature_control(entries: &[kvm_bindings::kvm_cpuid_entry2]) -> Option<u64> {
    let leaf = |function, index| {
        entries
            .iter()
            .find(|entry| entry.function == function && entry.index == index)
    };
    if leaf(1, 0).is_none_or(|entry| entry.ecx & (1 << 5) == 0) {
        return None;
    }
    let mut value = FEATURE_CONTROL_LOCKED | FEATURE_CONTROL_VMX_OUTSIDE_SMX;
    if let Some(entry) = leaf(7, 0) {
        if entry.ebx & (1 << 2) != 0 {
            value |= FEATURE_CONTROL_SGX;
        }
        if entry.ecx & (1 << 30) != 0 {
            value |= FEATURE_CONTROL_SGX_LC;
        }
    }
    Some(value)
}

/// One socket, `count` cores, one thread per core. Preserve KVM's supported
/// feature set while removing host topology and nested virtualization leaks.
fn filter_cpuid(
    cpuid: &mut CpuId,
    id: u8,
    count: u32,
    policy: vmlab_hv_proto::machine::CpuPolicy,
) -> Result<(), VmmError> {
    let mut entries = cpuid.as_slice().to_vec();
    // KVM_GET_SUPPORTED_CPUID describes capabilities, not the host brand.
    for function in 0x8000_0002..=0x8000_0004 {
        let brand = std::arch::x86_64::__cpuid(function);
        let entry = kvm_bindings::kvm_cpuid_entry2 {
            function,
            eax: brand.eax,
            ebx: brand.ebx,
            ecx: brand.ecx,
            edx: brand.edx,
            ..Default::default()
        };
        if let Some(existing) = entries.iter_mut().find(|e| e.function == function) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
    }
    for function in [0xb, 0x1f] {
        if entries.iter().any(|entry| entry.function == function) {
            for index in 0..=2 {
                if !entries
                    .iter()
                    .any(|entry| entry.function == function && entry.index == index)
                {
                    entries.push(kvm_bindings::kvm_cpuid_entry2 {
                        function,
                        index,
                        flags: kvm_bindings::KVM_CPUID_FLAG_SIGNIFCANT_INDEX,
                        ..Default::default()
                    });
                }
            }
        }
    }
    *cpuid = CpuId::from_entries(&entries)
        .map_err(|e| VmmError::Other(format!("building CPUID topology: {e}")))?;
    let shift = count.next_power_of_two().trailing_zeros();
    let amd = cpuid.as_slice().iter().any(|entry| {
        entry.function == 0
            && (entry.ebx, entry.ecx, entry.edx) == (0x68747541, 0x444d4163, 0x69746e65)
    });
    // XSAVES in a nested VMX guest stops the Windows hypervisor: it does not
    // start, or the guest resets at its launch (#2508, seen on KVM with an
    // i7-13700H under vmlab-hv and QEMU's `-cpu host` alike). QEMU's named
    // models leave XSAVES out, and with it hidden Hyper-V, WSL 2 and VBS run.
    let nested_vmx = policy == vmlab_hv_proto::machine::CpuPolicy::Nested
        && cpuid
            .as_slice()
            .iter()
            .any(|entry| entry.function == 1 && entry.ecx & (1 << 5) != 0);
    for entry in cpuid.as_mut_slice() {
        match entry.function {
            0xd if nested_vmx && entry.index == 1 => {
                // XSAVES, and the IA32_XSS components only XSAVES manages.
                entry.eax &= !(1 << 3);
                entry.ecx = 0;
                entry.edx = 0;
            }
            1 => {
                entry.ebx =
                    (entry.ebx & 0x0000_ffff) | (count.min(255) << 16) | ((id as u32) << 24);
                if count > 1 {
                    entry.edx |= 1 << 28;
                } else {
                    entry.edx &= !(1 << 28);
                }
                if policy != vmlab_hv_proto::machine::CpuPolicy::Nested {
                    entry.ecx &= !(1 << 5);
                }
            }
            4 if entry.eax & 31 != 0 => {
                entry.eax = (entry.eax & 0x3fff) | ((count.min(64) - 1) << 26);
            }
            0xb | 0x1f => {
                let (width, cpus, level) = match entry.index {
                    0 => (0, 1, 1),
                    1 => (shift, count, 2),
                    _ => (0, 0, 0),
                };
                entry.eax = width;
                entry.ebx = cpus;
                entry.ecx = (level << 8) | entry.index;
                entry.edx = id as u32;
            }
            0x8000_0001 if policy != vmlab_hv_proto::machine::CpuPolicy::Nested => {
                entry.ecx &= !(1 << 2)
            }
            0x8000_0008 => entry.ecx = (entry.ecx & !0xf0ff) | (count - 1).min(255) | (shift << 12),
            0x8000_0005 if amd => {
                // Legacy descriptors of the captured QEMU host CPU model.
                (entry.eax, entry.ebx, entry.ecx, entry.edx) =
                    (0x01ff01ff, 0x01ff01ff, 0x40020140, 0x40020140);
            }
            0x8000_0006 if amd => {
                (entry.eax, entry.ebx, entry.ecx, entry.edx) =
                    (0, 0x42004200, 0x02008140, 0x00808140);
            }
            0x8000_0007 => entry.edx &= !(1 << 8),
            0x8000_001d if amd => {
                // One private L1/L2 per core and one shared 16 MiB L3.
                (entry.eax, entry.ebx, entry.ecx, entry.edx) = match entry.index {
                    0 => (0x121, 0x0040003f, 0x1ff, 1),
                    1 => (0x122, 0x0040003f, 0x1ff, 1),
                    2 => (0x43, 0x03c0003f, 0x1ff, 0),
                    3 => (0x163 | ((count - 1) << 14), 0x03c0003f, 0x3fff, 2),
                    _ => (0, 0, 0, 0),
                };
            }
            0x8000_001e => {
                entry.eax = id as u32;
                entry.ebx = id as u32;
                entry.ecx = 0;
            }
            0x8000_000a if policy != vmlab_hv_proto::machine::CpuPolicy::Nested => {
                entry.eax = 0;
                entry.ebx = 0;
                entry.ecx = 0;
                entry.edx = 0;
            }
            _ => {}
        }
    }
    Ok(())
}

/// A legacy interrupt line routed into the in-kernel irqchip.
pub struct KvmIrqLine {
    vm: Arc<VmFd>,
    gsi: u32,
}

impl KvmIrqLine {
    pub fn new(vm: Arc<VmFd>, gsi: u32) -> Self {
        KvmIrqLine { vm, gsi }
    }
}

impl vmlab_hv_devices::IrqLine for KvmIrqLine {
    fn set_level(&self, high: bool) {
        if let Err(e) = self.vm.set_irq_line(self.gsi, high) {
            // A failed line assertion means the VM is going away; log and
            // carry on rather than unwinding on a device path.
            log::error!("kvm: KVM_IRQ_LINE({}) failed: {}", self.gsi, e);
        }
    }
}

/// MSI delivery through KVM_SIGNAL_MSI.
pub struct KvmMsiSink {
    vm: Arc<VmFd>,
}

impl KvmMsiSink {
    pub fn new(vm: Arc<VmFd>) -> Self {
        KvmMsiSink { vm }
    }
}

/// Queue kicks delivered in the kernel: each doorbell is a KVM ioeventfd
/// on its notify address, of length zero, which matches a write of any
/// length and value.
pub struct KvmDoorbells {
    vm: Arc<VmFd>,
    registered: Vec<vmlab_hv_devices::QueueDoorbell>,
}

impl KvmDoorbells {
    pub fn new(vm: Arc<VmFd>) -> Self {
        KvmDoorbells {
            vm,
            registered: Vec::new(),
        }
    }

    fn clear(&mut self) {
        for doorbell in self.registered.drain(..) {
            if let Err(e) = self.vm.unregister_ioevent(
                &doorbell.event,
                &kvm_ioctls::IoEventAddress::Mmio(doorbell.address),
                kvm_ioctls::NoDatamatch,
            ) {
                log::error!(
                    "kvm: removing the ioeventfd at {:#x} failed: {e}",
                    doorbell.address
                );
            }
        }
    }
}

impl vmlab_hv_devices::QueueDoorbells for KvmDoorbells {
    fn set(&mut self, doorbells: &[vmlab_hv_devices::QueueDoorbell]) -> std::io::Result<()> {
        self.clear();
        for doorbell in doorbells {
            if let Err(e) = self.vm.register_ioevent(
                &doorbell.event,
                &kvm_ioctls::IoEventAddress::Mmio(doorbell.address),
                kvm_ioctls::NoDatamatch,
            ) {
                self.clear();
                return Err(std::io::Error::other(e));
            }
            self.registered.push(doorbell.clone());
        }
        Ok(())
    }
}

impl Drop for KvmDoorbells {
    fn drop(&mut self) {
        self.clear();
    }
}

impl vmlab_hv_devices::MsiSink for KvmMsiSink {
    fn signal(&self, msg: vmlab_hv_devices::MsiMessage) {
        let msi = kvm_bindings::kvm_msi {
            address_lo: msg.address as u32,
            address_hi: (msg.address >> 32) as u32,
            data: msg.data,
            ..Default::default()
        };
        if let Err(e) = self.vm.signal_msi(msi) {
            log::error!("kvm: KVM_SIGNAL_MSI failed: {}", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pentium3_cpuid_removes_64_bit_and_modern_features() {
        let mut cpuid =
            CpuId::from_entries(&[0, 1, 2, 3, 4, 7, 0x80000000, 0x80000001, 0x80000008].map(
                |function| kvm_bindings::kvm_cpuid_entry2 {
                    function,
                    eax: u32::MAX,
                    ebx: u32::MAX,
                    ecx: u32::MAX,
                    edx: u32::MAX,
                    ..Default::default()
                },
            ))
            .unwrap();
        pentium3_cpuid(&mut cpuid, 1).unwrap();
        let leaf = |function| {
            cpuid
                .as_slice()
                .iter()
                .find(|entry| entry.function == function)
        };
        assert_eq!(leaf(0).unwrap().eax, 3);
        assert_eq!(leaf(1).unwrap().eax, 0x673);
        assert_eq!(leaf(1).unwrap().edx, 0x0383fbff);
        assert_eq!(leaf(1).unwrap().ecx, 1 << 31);
        assert_eq!(leaf(1).unwrap().ebx, 1 << 24);
        assert_eq!(leaf(0x80000000).unwrap().eax, 0x80000000);
        for absent in [4, 7, 0x80000001, 0x80000008] {
            assert!(leaf(absent).is_none());
        }
    }

    #[test]
    fn host_cpu_policy_includes_the_native_brand_string() {
        let mut cpuid = CpuId::from_entries(&[]).unwrap();
        filter_cpuid(&mut cpuid, 0, 2, vmlab_hv_proto::machine::CpuPolicy::Host).unwrap();
        for function in 0x8000_0002..=0x8000_0004 {
            let native = std::arch::x86_64::__cpuid(function);
            let e = cpuid
                .as_slice()
                .iter()
                .find(|e| e.function == function)
                .unwrap();
            assert_eq!(
                (e.eax, e.ebx, e.ecx, e.edx),
                (native.eax, native.ebx, native.ecx, native.edx)
            );
        }
    }

    #[test]
    fn amd_cache_descriptors_and_migratable_tsc_match_the_reference_model() {
        use kvm_bindings::kvm_cpuid_entry2;
        let mut entries = vec![kvm_cpuid_entry2 {
            function: 0,
            ebx: 0x68747541,
            ecx: 0x444d4163,
            edx: 0x69746e65,
            ..Default::default()
        }];
        entries.extend(
            [0x80000005, 0x80000006, 0x80000007].map(|function| kvm_cpuid_entry2 {
                function,
                eax: u32::MAX,
                ebx: u32::MAX,
                ecx: u32::MAX,
                edx: u32::MAX,
                ..Default::default()
            }),
        );
        entries.extend((0..5).map(|index| kvm_cpuid_entry2 {
            function: 0x8000001d,
            index,
            ..Default::default()
        }));
        let mut cpuid = CpuId::from_entries(&entries).unwrap();
        filter_cpuid(&mut cpuid, 0, 2, vmlab_hv_proto::machine::CpuPolicy::Host).unwrap();
        let leaves = cpuid.as_slice();
        assert_eq!(
            (leaves[1].eax, leaves[1].ebx, leaves[1].ecx, leaves[1].edx),
            (0x01ff01ff, 0x01ff01ff, 0x40020140, 0x40020140)
        );
        assert_eq!(
            (leaves[2].eax, leaves[2].ebx, leaves[2].ecx, leaves[2].edx),
            (0, 0x42004200, 0x02008140, 0x00808140)
        );
        assert_eq!(leaves[3].edx & (1 << 8), 0);
        assert_eq!(
            (leaves[4].eax, leaves[4].ebx, leaves[4].ecx, leaves[4].edx),
            (0x121, 0x0040003f, 0x1ff, 1)
        );
        assert_eq!(
            (leaves[7].eax, leaves[7].ebx, leaves[7].ecx, leaves[7].edx),
            (0x4163, 0x03c0003f, 0x3fff, 2)
        );
        assert_eq!(
            (leaves[8].eax, leaves[8].ebx, leaves[8].ecx, leaves[8].edx),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn topology_adds_core_level_when_kvm_supplies_only_thread_level() {
        let mut cpuid = CpuId::from_entries(&[kvm_bindings::kvm_cpuid_entry2 {
            function: 0xb,
            flags: kvm_bindings::KVM_CPUID_FLAG_SIGNIFCANT_INDEX,
            ..Default::default()
        }])
        .unwrap();
        filter_cpuid(&mut cpuid, 1, 2, vmlab_hv_proto::machine::CpuPolicy::Host).unwrap();
        let core = cpuid
            .as_slice()
            .iter()
            .find(|entry| entry.function == 0xb && entry.index == 1)
            .unwrap();
        assert_eq!((core.eax, core.ebx, core.ecx, core.edx), (1, 2, 0x201, 1));
        let end = cpuid
            .as_slice()
            .iter()
            .find(|entry| entry.function == 0xb && entry.index == 2)
            .unwrap();
        assert_eq!((end.eax, end.ebx, end.ecx, end.edx), (0, 0, 2, 1));
    }

    #[test]
    fn cpuid_masks_nested_features_and_replaces_host_topology() {
        use kvm_bindings::kvm_cpuid_entry2;
        use vmlab_hv_proto::machine::CpuPolicy;
        let entries = [
            kvm_cpuid_entry2 {
                function: 1,
                ecx: u32::MAX,
                edx: u32::MAX,
                ..Default::default()
            },
            kvm_cpuid_entry2 {
                function: 0x80000001,
                ecx: u32::MAX,
                ..Default::default()
            },
            kvm_cpuid_entry2 {
                function: 0xb,
                index: 0,
                ..Default::default()
            },
            kvm_cpuid_entry2 {
                function: 0xb,
                index: 1,
                ..Default::default()
            },
            kvm_cpuid_entry2 {
                function: 0x80000008,
                ..Default::default()
            },
            kvm_cpuid_entry2 {
                function: 0x8000001e,
                ..Default::default()
            },
        ];
        let mut cpuid = CpuId::from_entries(&entries).unwrap();
        filter_cpuid(&mut cpuid, 5, 6, CpuPolicy::Host).unwrap();
        let e = cpuid.as_slice();
        assert_eq!(e[0].ecx & (1 << 5), 0);
        assert_eq!(e[1].ecx & (1 << 2), 0);
        assert_eq!(e[0].ebx >> 16, 0x0506);
        assert_eq!((e[2].eax, e[2].ebx, e[2].edx), (0, 1, 5));
        assert_eq!((e[3].eax, e[3].ebx, e[3].edx), (3, 6, 5));
        assert_eq!(e[4].ecx, 0x3005);
        assert_eq!((e[5].eax, e[5].ebx, e[5].ecx), (5, 5, 0));
        let mut cpuid = CpuId::from_entries(&entries).unwrap();
        filter_cpuid(&mut cpuid, 0, 1, CpuPolicy::Nested).unwrap();
        assert_ne!(cpuid.as_slice()[0].ecx & (1 << 5), 0);
        assert_ne!(cpuid.as_slice()[1].ecx & (1 << 2), 0);
        assert_eq!(cpuid.as_slice()[0].edx & (1 << 28), 0);
    }

    /// A nested VMX guest does not see XSAVES or IA32_XSS components (#2508).
    /// The host policy, and a nested guest without VMX, keep them.
    #[test]
    fn nested_vmx_hides_xsaves() {
        use kvm_bindings::kvm_cpuid_entry2;
        use vmlab_hv_proto::machine::CpuPolicy;
        let entries = |vmx: bool| {
            [
                kvm_cpuid_entry2 {
                    function: 1,
                    ecx: if vmx { 1 << 5 } else { 0 },
                    ..Default::default()
                },
                kvm_cpuid_entry2 {
                    function: 0xd,
                    index: 1,
                    flags: kvm_bindings::KVM_CPUID_FLAG_SIGNIFCANT_INDEX,
                    eax: 0xf,
                    ecx: 0x1900,
                    edx: 0,
                    ..Default::default()
                },
            ]
        };
        let xsave = |vmx, policy| {
            let mut cpuid = CpuId::from_entries(&entries(vmx)).unwrap();
            filter_cpuid(&mut cpuid, 0, 1, policy).unwrap();
            let leaf = *cpuid
                .as_slice()
                .iter()
                .find(|entry| entry.function == 0xd && entry.index == 1)
                .unwrap();
            (leaf.eax, leaf.ecx, leaf.edx)
        };
        assert_eq!(xsave(true, CpuPolicy::Nested), (0x7, 0, 0));
        assert_eq!(xsave(true, CpuPolicy::Host), (0xf, 0x1900, 0));
        assert_eq!(xsave(false, CpuPolicy::Nested), (0xf, 0x1900, 0));
    }

    /// `etc/msr_feature_control` (#2508): locked with VMX outside SMX when
    /// the vCPU sees VMX, the SGX bits only where leaf 7 shows SGX, and no
    /// value at all without VMX.
    #[test]
    fn feature_control_needs_vmx_and_adds_sgx_only_when_exposed() {
        use kvm_bindings::kvm_cpuid_entry2;
        let entries = |vmx: bool, sgx: bool, sgx_lc: bool| {
            [
                kvm_cpuid_entry2 {
                    function: 1,
                    ecx: if vmx { 1 << 5 } else { 0 },
                    ..Default::default()
                },
                kvm_cpuid_entry2 {
                    function: 7,
                    index: 0,
                    ebx: if sgx { 1 << 2 } else { 0 },
                    ecx: if sgx_lc { 1 << 30 } else { 0 },
                    ..Default::default()
                },
            ]
        };
        assert_eq!(feature_control(&entries(false, true, true)), None);
        assert_eq!(feature_control(&[]), None);
        assert_eq!(feature_control(&entries(true, false, false)), Some(0x5));
        assert_eq!(
            feature_control(&entries(true, true, false)),
            Some(0x5 | 1 << 18)
        );
        assert_eq!(
            feature_control(&entries(true, true, true)),
            Some(0x5 | 1 << 17 | 1 << 18)
        );
    }

    /// Only a nested machine whose vCPUs see VMX gets the value: the host
    /// policy clears VMX, and an AMD host has none.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn feature_control_only_for_nested_vmx() {
        use vmlab_hv_proto::machine::CpuPolicy;
        let Some(kvm) = kvm_or_skip() else {
            return;
        };
        assert_eq!(kvm.feature_control(2, CpuPolicy::Host, None).unwrap(), None);
        let vmx = kvm
            .guest_cpuid(0, 2, CpuPolicy::Nested, None)
            .unwrap()
            .as_slice()
            .iter()
            .any(|entry| entry.function == 1 && entry.ecx & (1 << 5) != 0);
        let value = kvm.feature_control(2, CpuPolicy::Nested, None).unwrap();
        assert_eq!(value.is_some(), vmx);
        if let Some(value) = value {
            assert_eq!(
                value & (FEATURE_CONTROL_LOCKED | FEATURE_CONTROL_VMX_OUTSIDE_SMX),
                FEATURE_CONTROL_LOCKED | FEATURE_CONTROL_VMX_OUTSIDE_SMX
            );
        }
    }

    fn kvm_or_skip() -> Option<KvmVm> {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping: /dev/kvm is not available");
            return None;
        }
        match KvmVm::new() {
            Ok(vm) => Some(vm),
            // Skip (rather than fail) when the host kernel or permissions
            // deny KVM: the test environment, not the code, is the cause.
            Err(e) => {
                eprintln!("skipping: cannot create KVM VM: {e}");
                None
            }
        }
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn creates_vm_with_irqchip_and_vcpu() {
        let Some(vm) = kvm_or_skip() else { return };
        assert!(vm.max_vcpus() >= 1);
        let vcpu = vm.create_vcpu(0);
        assert!(vcpu.is_ok(), "BSP creation: {:?}", vcpu.err());
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn irq_line_round_trip() {
        let Some(vm) = kvm_or_skip() else { return };
        assert!(vm.set_irq_line(4, true).is_ok());
        assert!(vm.set_irq_line(4, false).is_ok());
    }
}

#[cfg(test)]
mod doorbell_tests {
    use super::*;
    use kvm_ioctls::VcpuExit;
    use vm_memory::{Bytes, GuestAddress, GuestMemoryBackend};
    use vmlab_hv_devices::{QueueDoorbell, QueueDoorbells};
    use vmm_sys_util::eventfd::EventFd;

    /// Run `mov dword [address], 0` and then `out 0xf4, al` on a fresh vCPU
    /// state, and return the first exit as text.
    fn write_then_port(
        cpu: &mut kvm_ioctls::VcpuFd,
        memory: &vmlab_hv_devices::GuestMemory,
        address: u32,
    ) -> String {
        let mut code = vec![0x67, 0x66, 0xc7, 0x05];
        code.extend(address.to_le_bytes());
        code.extend(0u32.to_le_bytes());
        code.extend([0xe6, 0xf4]);
        memory.write_slice(&code, GuestAddress(0x1000)).unwrap();
        cpu.set_regs(&kvm_bindings::kvm_regs {
            rip: 0x1000,
            rflags: 2,
            ..Default::default()
        })
        .unwrap();
        let exit = match cpu.run().unwrap() {
            VcpuExit::IoOut(port, _) => format!("out {port:#x}"),
            VcpuExit::MmioWrite(address, _) => format!("mmio {address:#x}"),
            exit => format!("{exit:?}"),
        };
        if exit.starts_with("mmio") {
            // KVM completes the write on the next entry. Let it, so that
            // the next call starts with no instruction in flight.
            assert!(matches!(cpu.run().unwrap(), VcpuExit::IoOut(0xf4, _)));
        }
        exit
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM")]
    fn a_registered_doorbell_write_signals_its_event_without_a_userspace_exit() {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("SKIP queue doorbells: /dev/kvm missing");
            return;
        }
        let kvm = KvmVm::new().unwrap();
        let memory =
            vmlab_hv_devices::GuestMemory::from_ranges(&[(GuestAddress(0), 0x2000)]).unwrap();
        let registration = kvm_bindings::kvm_userspace_memory_region {
            slot: 0,
            guest_phys_addr: 0,
            memory_size: 0x2000,
            userspace_addr: memory.get_host_address(GuestAddress(0)).unwrap() as u64,
            flags: 0,
        };
        // SAFETY: this test retains memory until after the vCPU is dropped.
        unsafe { kvm.vm.set_user_memory_region(registration) }.unwrap();
        let mut cpu = kvm.vm.create_vcpu(0).unwrap();
        let mut segments = cpu.get_sregs().unwrap();
        segments.cs.base = 0;
        segments.cs.selector = 0;
        segments.ds.limit = u32::MAX;
        segments.ds.g = 1;
        cpu.set_sregs(&segments).unwrap();

        let events: Vec<_> = (0..2)
            .map(|_| Arc::new(EventFd::new(libc::EFD_NONBLOCK).unwrap()))
            .collect();
        let at = |base: u64| -> Vec<QueueDoorbell> {
            events
                .iter()
                .enumerate()
                .map(|(queue, event)| QueueDoorbell {
                    address: base + 0x1000 + 4 * queue as u64,
                    event: event.clone(),
                })
                .collect()
        };
        let pending = |queue: usize| events[queue].read().ok();
        let mut doorbells = KvmDoorbells::new(kvm.vm.clone());

        doorbells.set(&at(0x9000_0000)).unwrap();
        assert_eq!(write_then_port(&mut cpu, &memory, 0x9000_1004), "out 0xf4");
        assert_eq!((pending(0), pending(1)), (None, Some(1)));
        assert_eq!(write_then_port(&mut cpu, &memory, 0x9000_1000), "out 0xf4");
        assert_eq!((pending(0), pending(1)), (Some(1), None));
        // Beside the notify registers the write still exits.
        assert_eq!(
            write_then_port(&mut cpu, &memory, 0x9000_1008),
            "mmio 0x90001008"
        );

        // A new set replaces the old one.
        doorbells.set(&at(0xa000_0000)).unwrap();
        assert_eq!(
            write_then_port(&mut cpu, &memory, 0x9000_1000),
            "mmio 0x90001000"
        );
        assert_eq!(write_then_port(&mut cpu, &memory, 0xa000_1000), "out 0xf4");
        assert_eq!((pending(0), pending(1)), (Some(1), None));

        // A set the kernel refuses leaves nothing registered: the second
        // doorbell repeats the address and event of the first.
        let mut twice = at(0xb000_0000);
        twice[1] = twice[0].clone();
        assert!(doorbells.set(&twice).is_err());
        assert_eq!(
            write_then_port(&mut cpu, &memory, 0xb000_1000),
            "mmio 0xb0001000"
        );
        assert_eq!(
            write_then_port(&mut cpu, &memory, 0xa000_1000),
            "mmio 0xa0001000"
        );

        doorbells.set(&at(0xa000_0000)).unwrap();
        drop(doorbells);
        assert_eq!(
            write_then_port(&mut cpu, &memory, 0xa000_1000),
            "mmio 0xa0001000"
        );
        assert_eq!((pending(0), pending(1)), (None, None));
    }
}

#[cfg(test)]
mod pit_tick_tests {
    use super::*;
    use kvm_ioctls::VcpuExit;
    use std::time::{Duration, Instant};
    use vm_memory::{Bytes, GuestAddress};

    /// The PIT period the guest programs, and how long the host keeps the
    /// vCPU off the CPU with interrupts disabled: 50 ticks go undelivered.
    const PERIOD: Duration = Duration::from_millis(20);
    const STALL: Duration = Duration::from_secs(1);
    /// Timer interrupts timed after the stall.
    const TAKEN: u32 = 30;

    /// A real-mode guest that sets up the PIC, runs PIT channel 0 at
    /// `PERIOD`, reports on port 0xe9 with interrupts still off, and from
    /// then on reports each IRQ 0 it takes on the same port.
    fn guest() -> Vec<u8> {
        let divisor = (1_193_182 * PERIOD.as_millis() as u32 / 1000) as u16;
        let [low, high] = divisor.to_le_bytes();
        let mut code = vec![
            0xfa, // cli
            0x31, 0xc0, // xor ax, ax
            0x8e, 0xd0, // mov ss, ax
            0x8e, 0xd8, // mov ds, ax
            0xbc, 0x00, 0x70, // mov sp, 0x7000
            0xc7, 0x06, 0x20, 0x00, 0x00, 0x00, // mov word [0x20], handler
            0xc7, 0x06, 0x22, 0x00, 0x00, 0x00, // mov word [0x22], 0
            0xb0, 0x11, 0xe6, 0x20, 0xe6, 0xa0, // ICW1 to both PICs
            0xb0, 0x08, 0xe6, 0x21, // ICW2: IRQ 0 is vector 8
            0xb0, 0x70, 0xe6, 0xa1, //
            0xb0, 0x04, 0xe6, 0x21, // ICW3
            0xb0, 0x02, 0xe6, 0xa1, //
            0xb0, 0x01, 0xe6, 0x21, 0xe6, 0xa1, // ICW4
            0xb0, 0xfe, 0xe6, 0x21, // unmask IRQ 0 alone
            0xb0, 0xff, 0xe6, 0xa1, //
            0xb0, 0x34, 0xe6, 0x43, // channel 0, low then high, mode 2
            0xb0, low, 0xe6, 0x40, //
            0xb0, high, 0xe6, 0x40, //
            0xe6, 0xe9, // out 0xe9, al: armed, interrupts off
            0xfb, // sti
            0xf4, // hlt
            0xeb, 0xfd, // jmp to the hlt
        ];
        let handler = (0x8000 + code.len()) as u16;
        code[14..16].copy_from_slice(&handler.to_le_bytes());
        code.extend([
            0x50, // push ax
            0xb0, 0x20, 0xe6, 0x20, // end of interrupt
            0xe6, 0xe9, // out 0xe9, al: one tick taken
            0x58, // pop ax
            0xcf, // iret
        ]);
        code
    }

    /// How long the guest needs to take `TAKEN` timer interrupts after the
    /// stall.
    fn time_to_take_ticks(discard: bool) -> Option<Duration> {
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping PIT tick policy: /dev/kvm is unavailable");
            return None;
        }
        let vm = KvmVm::new().expect("create PIT test VM");
        if discard {
            discard_missed_pit_ticks(&vm.kvm, &vm.vm, "PIT reinjection control").unwrap();
        }
        let ram =
            crate::memory::GuestRam::anonymous(crate::layout::MemLayout::new(16).unwrap()).unwrap();
        crate::memory::register_memslots(&vm.vm, &ram).unwrap();
        let mut cpu = vm.create_vcpu(0).unwrap();
        ram.mem.write_slice(&guest(), GuestAddress(0x8000)).unwrap();
        crate::loader::init_real_mode(&mut cpu, 0x8000).unwrap();
        assert!(matches!(cpu.run().unwrap(), VcpuExit::IoOut(0xe9, _)));
        std::thread::sleep(STALL);
        let start = Instant::now();
        for _ in 0..TAKEN {
            assert!(matches!(cpu.run().unwrap(), VcpuExit::IoOut(0xe9, _)));
        }
        Some(start.elapsed())
    }

    /// KVM's default replays the ticks of the stall one straight after
    /// another, so the guest takes thirty at once. With them discarded it
    /// takes one per period, which no host load can shorten.
    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn discarded_pit_ticks_are_not_replayed_after_a_stall() {
        let Some(replayed) = time_to_take_ticks(false) else {
            return;
        };
        let discarded = time_to_take_ticks(true).unwrap();
        let live = PERIOD * (TAKEN - 1);
        assert!(
            discarded >= live - 2 * PERIOD,
            "discarded ticks arrived in {discarded:?}, faster than the timer runs"
        );
        assert!(
            replayed < live / 2,
            "replayed ticks took {replayed:?}, as long as live ones"
        );
    }
}
