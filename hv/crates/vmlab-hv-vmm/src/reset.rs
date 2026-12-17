//! In-place reset, serviced outside vCPU threads after deferred I/O completes.

use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::{DeviceError, Resettable, Snapshot};
use vmlab_hv_proto::machine::{Boot, MachineDescription};

use crate::snapshot::{DeviceNode, SavedSections};
use crate::vm::VmShared;

struct PowerOnDevice {
    device: Arc<Mutex<dyn Snapshot>>,
    state: Vec<u8>,
}

impl Resettable for PowerOnDevice {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.device.lock().restore_state(&self.state)
    }
}

enum ResetNode {
    Plain(PowerOnDevice),
    Native(Arc<Mutex<dyn crate::snapshot::ResetSnapshot>>),
    Pci(Arc<Mutex<dyn vmlab_hv_devices::PciSnapshot>>),
}

impl Resettable for ResetNode {
    fn reset(&mut self) -> Result<(), DeviceError> {
        match self {
            Self::Plain(device) => device.reset(),
            Self::Native(device) => device.lock().reset(),
            Self::Pci(device) => device.lock().reset(),
        }
    }
}

pub(crate) struct ResetState {
    kernel: SavedSections,
    devices: Vec<ResetNode>,
    extra: Vec<(u8, kvm_bindings::kvm_debugregs, kvm_bindings::kvm_xcrs)>,
    msrs: Vec<(u8, Vec<kvm_bindings::kvm_msr_entry>)>,
}

fn reset_sections(sections: Vec<(String, Vec<u8>)>) -> SavedSections {
    let mut kernel = SavedSections::default();
    for (key, bytes) in sections {
        // Reset starts a new TSC epoch and keeps the current MSR log.
        if key == "tsc-offsets" || key == "ignored-msrs" {
            continue;
        }
        // The same vCPU keeps its CPU model. KVM can reject SET_CPUID2
        // after KVM_RUN when CR4.OSXSAVE has changed. Restoring sregs
        // resets CR4 and lets KVM update the dynamic CPUID bits.
        if key.ends_with("/cpuid") {
            continue;
        }
        kernel.insert(key, bytes);
    }
    kernel
}

impl ResetState {
    pub(crate) fn capture(shared: &VmShared) -> Result<Self, String> {
        let mut sections = Vec::new();
        crate::snapshot::save_kernel_state(shared, &mut sections).map_err(|e| e.to_string())?;
        let kernel = reset_sections(sections);
        let mut devices = Vec::new();
        if let Some(registry) = shared.snapshot_registry() {
            for node in &registry.nodes {
                devices.push(match node {
                    DeviceNode::Plain(device) => ResetNode::Plain(PowerOnDevice {
                        state: device.lock().save_state().map_err(|e| e.to_string())?,
                        device: device.clone(),
                    }),
                    DeviceNode::PersistentStorage(_) => continue,
                    DeviceNode::Resettable(device) | DeviceNode::NewResettable(device) => {
                        ResetNode::Native(device.clone())
                    }
                    DeviceNode::Virtio(device) => ResetNode::Pci(device.clone()),
                });
            }
        }
        let mut extra = Vec::new();
        let mut msrs = Vec::new();
        let indices = shared
            .kvm
            .kvm
            .get_msr_index_list()
            .map_err(|e| e.to_string())?;
        for (id, fd) in shared.vcpus.lock().iter() {
            let fd = fd.lock();
            extra.push((
                *id,
                fd.get_debug_regs().map_err(|e| e.to_string())?,
                fd.get_xcrs().map_err(|e| e.to_string())?,
            ));
            let mut initial = Vec::new();
            for &index in indices.as_slice() {
                let mut entry = kvm_bindings::Msrs::from_entries(&[kvm_bindings::kvm_msr_entry {
                    index,
                    ..Default::default()
                }])
                .map_err(|e| e.to_string())?;
                // KVM's system-wide list includes optional MSRs unavailable
                // under this vCPU's CPUID policy. A short read denotes those.
                if fd.get_msrs(&mut entry).map_err(|e| e.to_string())? == 1 {
                    initial.push(entry.as_slice()[0]);
                }
            }
            msrs.push((*id, initial));
        }
        Ok(Self {
            kernel,
            devices,
            extra,
            msrs,
        })
    }

    pub(crate) fn reset(
        &mut self,
        shared: &VmShared,
        desc: Option<&MachineDescription>,
    ) -> Result<(), String> {
        for node in &mut self.devices {
            node.reset().map_err(|e| e.to_string())?;
        }
        for device in shared.vfio.lock().iter() {
            device.lock().reset()?;
        }
        shared.reset_platform();
        if let Some(MachineDescription {
            boot:
                Boot::Kernel {
                    kernel,
                    initrd,
                    cmdline,
                    ..
                },
            vcpus,
            ..
        }) = desc
        {
            let ram = shared.ram().ok_or("reset has no guest RAM")?;
            let layout = ram.layout();
            let acpi = crate::acpi::install(
                &ram.mem,
                &crate::acpi::AcpiConfig {
                    vcpus: *vcpus,
                    layout,
                },
            )
            .map_err(|e| e.to_string())?;
            crate::loader::load(
                &ram.mem,
                kernel,
                initrd.as_deref(),
                cmdline,
                &crate::e820::build_e820(layout),
                Some(acpi.rsdp),
                layout.low_ram_top(),
            )
            .map_err(|e| e.to_string())?;
        }
        // RTC time is battery-backed. Keep the KVM clock monotonic rather than
        // rolling it back to the construction instant on every reboot.
        let clock = shared.kvm.vm.get_clock().map_err(|e| e.to_string())?;
        self.kernel.insert(
            "kvmclock".into(),
            serde_json::to_vec(&clock).map_err(|e| e.to_string())?,
        );
        for (_, fd) in shared.vcpus.lock().iter() {
            let fd = fd.lock();
            let mut sregs = fd.get_sregs().map_err(|e| e.to_string())?;
            if sregs.cr0 & 1 == 0 {
                // An AMD hardware SHUTDOWN can leave cached execution state
                // behind despite GET_SREGS already showing reset CR0. Force a
                // mode transition before installing the saved boot state.
                sregs.cr0 |= 1;
                fd.set_sregs(&sregs).map_err(|e| e.to_string())?;
            }
        }
        for (id, entries) in &self.msrs {
            let cpus = shared.vcpus.lock();
            let fd = cpus
                .iter()
                .find(|(vcpu, _)| vcpu == id)
                .ok_or("reset lost vCPU")?
                .1
                .lock();
            let state = kvm_bindings::Msrs::from_entries(entries).map_err(|e| e.to_string())?;
            let written = fd.set_msrs(&state).map_err(|e| e.to_string())?;
            if written != entries.len() {
                return Err(format!(
                    "vcpu {id}: resetting MSR {:#x} failed",
                    entries[written].index
                ));
            }
        }
        if let Some(chipset) = shared.chipset.lock().as_ref() {
            chipset.sync_pirqs();
        }
        crate::snapshot::restore_irq_wiring(shared, &self.kernel).map_err(|e| e.to_string())?;
        crate::snapshot::restore_kernel_state(shared, &self.kernel).map_err(|e| e.to_string())?;
        shared.restore_pci_bars(self.kernel.get("pci-root").ok_or("reset lacks PCI state")?)?;
        for (id, debug, xcrs) in &self.extra {
            let fds = shared.vcpus.lock();
            let fd = fds
                .iter()
                .find(|(vcpu, _)| vcpu == id)
                .ok_or("reset lost vCPU")?
                .1
                .lock();
            fd.set_debug_regs(debug).map_err(|e| e.to_string())?;
            fd.set_xcrs(xcrs).map_err(|e| e.to_string())?;
            let mp = serde_json::from_slice(
                self.kernel
                    .get(&format!("vcpu{id}/mp_state"))
                    .ok_or("reset lacks MP state")?,
            )
            .map_err(|e| e.to_string())?;
            fd.set_mp_state(mp).map_err(|e| e.to_string())?;
        }
        shared.sync_vga_mapping().map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmlab_hv_devices::{BusDevice, GuestMemory};

    #[test]
    fn reset_restores_control_registers_without_reinstalling_cpuid() {
        let kernel = reset_sections(vec![
            ("vcpu0/cpuid".into(), vec![1]),
            ("vcpu0/sregs".into(), vec![2]),
            ("vcpu12/cpuid".into(), vec![3]),
            ("vcpu12/sregs".into(), vec![4]),
        ]);
        assert!(kernel.get("vcpu0/cpuid").is_none());
        assert!(kernel.get("vcpu12/cpuid").is_none());
        assert_eq!(kernel.get("vcpu0/sregs").unwrap(), &[2]);
        assert_eq!(kernel.get("vcpu12/sregs").unwrap(), &[4]);
    }

    #[test]
    fn fw_cfg_power_on_reset_preserves_extra_inputs_and_rewinds_the_stream() {
        let memory = GuestMemory::from_ranges(&[(Default::default(), 0x10000)]).unwrap();
        let mut firmware = vmlab_hv_firmware::FwCfg::new(memory.clone());
        let selector = firmware
            .add_file("opt/vmlab/gop-width", b"1024".to_vec(), false)
            .unwrap();
        let device = Arc::new(Mutex::new(
            crate::smm::SmiFwCfg::new(firmware, memory).unwrap(),
        ));
        let mut power_on = PowerOnDevice {
            state: device.lock().save_state().unwrap(),
            device: device.clone(),
        };
        for _ in 0..2 {
            device.lock().write(0, &selector.to_le_bytes());
            for expected in b"1024" {
                let mut byte = [0];
                device.lock().read(1, &mut byte);
                assert_eq!(byte[0], *expected);
            }
            power_on.reset().unwrap();
            let mut signature = [0];
            device.lock().read(1, &mut signature);
            assert_eq!(signature[0], b'Q');
        }
    }
}
