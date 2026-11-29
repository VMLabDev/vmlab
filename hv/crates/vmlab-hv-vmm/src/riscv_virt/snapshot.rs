//! The machine state of the riscv64 `virt` machine in a snapshot (phase
//! 3b, DESIGN.md E3h, card C9): each hart with its CSRs, the clock of the
//! machine, and the devices that are no PCI function: the PLIC, the CLINT,
//! the goldfish RTC, the 16550, fw_cfg, the flash bank of the variables and
//! the host bridge. The virtio functions, the BARs of the PCI root and RAM
//! go through the common path of `snapshot.rs`, as on the aarch64 `virt`
//! machine. The test device holds nothing between two accesses: the
//! machine takes its request at the write.
//!
//! A restore puts the clock back first, so that the CLINT's `mtime` and the
//! RTC read the time of the save, then the PLIC with the level of every
//! handle of its sources, then the devices that drive those handles (which
//! so assert nothing that they held at the save), then the harts. A hart
//! that takes its state builds its translations, its TLBs, its compiled
//! code links and its jump cache again (`Rv64Vcpu::set_state`).
//!
//! Sources read (DESIGN.md, "Sources and licences"): none. The state is
//! the one of `vmlab-hv-tcg-rv64`, written out field by field.

use serde::{Deserialize, Serialize};
use vmlab_hv_devices::Snapshot;
use vmlab_hv_devices::riscv::clint::ClintRegisters;
use vmlab_hv_tcg_rv64::csr::{self, Csrs, PMP_ENTRIES};
use vmlab_hv_tcg_rv64::state::MSTATUS_RESET;
use vmlab_hv_tcg_rv64::{Privilege, State};

use super::RiscvVirt;
use crate::snapshot::SavedSections;
use crate::vcpu::{VcpuBackend, VcpuState};

/// The layout of [`SavedHart`]. A change of the layout is a new version.
const HART_VERSION: u32 = 1;

const CLOCK: &str = "riscv-virt/clock";
const BRIDGE: &str = "riscv-virt/host-bridge";

fn hart_key(id: usize) -> String {
    format!("riscv-virt/hart{id}")
}

/// The CSRs of a hart as a snapshot keeps them: every field of
/// [`Csrs`] but `mhartid`, which is the place of the hart in the machine.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCsrs {
    medeleg: u64,
    mideleg: u64,
    mie: u64,
    /// The stored `mip`: what software wrote of SSIP, STIP and SEIP, and
    /// MSIP and MTIP as the lines were at the last step. The lines are
    /// the devices', which drive them again as they restore.
    mip: u64,
    mtvec: u64,
    mcounteren: u64,
    menvcfg: u64,
    mcountinhibit: u64,
    mscratch: u64,
    mepc: u64,
    mcause: u64,
    mtval: u64,
    stvec: u64,
    scounteren: u64,
    senvcfg: u64,
    sscratch: u64,
    sepc: u64,
    scause: u64,
    stval: u64,
    satp: u64,
    pmpcfg: Vec<u8>,
    pmpaddr: Vec<u64>,
    mhpmevent: Vec<u64>,
    mhpmcounter: Vec<u64>,
}

/// One hart as a snapshot keeps it.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedHart {
    version: u32,
    x: Vec<u64>,
    pc: u64,
    /// The architectural encoding: 0 U, 1 S, 3 M.
    privilege: u8,
    cycle: u64,
    instret: u64,
    f: Vec<u64>,
    fcsr: u64,
    mstatus: u64,
    csr: SavedCsrs,
}

fn privilege(encoding: u8) -> Option<Privilege> {
    match encoding {
        0 => Some(Privilege::User),
        1 => Some(Privilege::Supervisor),
        3 => Some(Privilege::Machine),
        _ => None,
    }
}

impl SavedHart {
    pub(crate) fn of(state: &State) -> Self {
        let c = &state.csr;
        Self {
            version: HART_VERSION,
            x: state.x.to_vec(),
            pc: state.pc,
            privilege: state.privilege as u8,
            cycle: state.cycle,
            instret: state.instret,
            f: state.f.to_vec(),
            fcsr: state.fcsr,
            mstatus: state.mstatus,
            csr: SavedCsrs {
                medeleg: c.medeleg,
                mideleg: c.mideleg,
                mie: c.mie,
                mip: c.mip,
                mtvec: c.mtvec,
                mcounteren: c.mcounteren,
                menvcfg: c.menvcfg,
                mcountinhibit: c.mcountinhibit,
                mscratch: c.mscratch,
                mepc: c.mepc,
                mcause: c.mcause,
                mtval: c.mtval,
                stvec: c.stvec,
                scounteren: c.scounteren,
                senvcfg: c.senvcfg,
                sscratch: c.sscratch,
                sepc: c.sepc,
                scause: c.scause,
                stval: c.stval,
                satp: c.satp,
                pmpcfg: c.pmpcfg.to_vec(),
                pmpaddr: c.pmpaddr.to_vec(),
                mhpmevent: c.mhpmevent.to_vec(),
                mhpmcounter: c.mhpmcounter.to_vec(),
            },
        }
    }

    /// The state of the hart `id`. A state that this hart cannot be in is
    /// refused: one that a write of the guest could not have made.
    pub(crate) fn state(&self, id: u8) -> Result<State, String> {
        if self.version != HART_VERSION {
            return Err(format!(
                "the hart state has version {}, and this vmlab-hv reads version {HART_VERSION}",
                self.version
            ));
        }
        let outside = || "the hart state is outside what this hart can be in".to_string();
        let words = |values: &[u64], len: usize| -> Result<Vec<u64>, String> {
            (values.len() == len)
                .then(|| values.to_vec())
                .ok_or_else(|| "the snapshot has another register file than this hart".into())
        };
        let x: [u64; 32] = words(&self.x, 32)?.try_into().expect("32 words");
        let f: [u64; 32] = words(&self.f, 32)?.try_into().expect("32 words");
        let pmpaddr: [u64; PMP_ENTRIES] = words(&self.csr.pmpaddr, PMP_ENTRIES)?
            .try_into()
            .expect("the PMP entries");
        let mhpmevent: [u64; 32] = words(&self.csr.mhpmevent, 32)?
            .try_into()
            .expect("32 words");
        let mhpmcounter: [u64; 32] = words(&self.csr.mhpmcounter, 32)?
            .try_into()
            .expect("32 words");
        let pmpcfg: [u8; PMP_ENTRIES] = self
            .csr
            .pmpcfg
            .clone()
            .try_into()
            .map_err(|_| "the snapshot has another register file than this hart".to_string())?;
        let privilege = privilege(self.privilege).ok_or_else(outside)?;
        if x[0] != 0
            || self.pc & 1 != 0
            || self.fcsr > 0xff
            || csr::legalize_mstatus(MSTATUS_RESET, self.mstatus) != self.mstatus
            || !matches!(self.csr.satp >> 60, 0 | 8 | 9)
        {
            return Err(outside());
        }
        let c = &self.csr;
        Ok(State {
            x,
            pc: self.pc,
            privilege,
            cycle: self.cycle,
            instret: self.instret,
            f,
            fcsr: self.fcsr,
            mstatus: self.mstatus,
            csr: Csrs {
                medeleg: c.medeleg,
                mideleg: c.mideleg,
                mie: c.mie,
                mip: c.mip,
                mtvec: c.mtvec,
                mcounteren: c.mcounteren,
                menvcfg: c.menvcfg,
                mcountinhibit: c.mcountinhibit,
                mscratch: c.mscratch,
                mepc: c.mepc,
                mcause: c.mcause,
                mtval: c.mtval,
                stvec: c.stvec,
                scounteren: c.scounteren,
                senvcfg: c.senvcfg,
                sscratch: c.sscratch,
                sepc: c.sepc,
                scause: c.scause,
                stval: c.stval,
                satp: c.satp,
                pmpcfg,
                pmpaddr,
                mhpmevent,
                mhpmcounter,
                mhartid: u64::from(id),
            },
        })
    }
}

fn json<T: Serialize + ?Sized>(value: &T, what: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|e| format!("{what}: {e}"))
}

fn section<'a>(sections: &'a SavedSections, key: &str) -> Result<&'a [u8], String> {
    sections
        .get(key)
        .ok_or_else(|| format!("snapshot lacks section {key:?}"))
}

fn parse<T: for<'de> Deserialize<'de>>(sections: &SavedSections, key: &str) -> Result<T, String> {
    serde_json::from_slice(section(sections, key)?).map_err(|e| format!("{key}: {e}"))
}

fn save_device(device: &dyn Snapshot, sections: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let id = device.state_id();
    let state = device.save_state().map_err(|e| format!("{id}: {e}"))?;
    sections.push((id, state));
    Ok(())
}

fn restore_device(device: &mut dyn Snapshot, sections: &SavedSections) -> Result<(), String> {
    let id = device.state_id();
    device
        .restore_state(section(sections, &id)?)
        .map_err(|e| format!("{id}: {e}"))
}

impl RiscvVirt {
    /// The sections of the machine. Every vCPU thread is parked.
    pub(crate) fn save_sections(
        &self,
        sections: &mut Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        for (id, vcpu) in self.vcpus.iter().enumerate() {
            let VcpuState::Riscv64(state) = vcpu.lock().state()? else {
                return Err(format!("vcpu {id} is no riscv64 hart"));
            };
            sections.push((hart_key(id), json(&SavedHart::of(&state), "hart state")?));
        }
        sections.push((CLOCK.into(), json(&self.clock.now_ns(), CLOCK)?));
        sections.push((BRIDGE.into(), json(&self.bridge.lock().registers, BRIDGE)?));
        save_device(&*self.plic.lock(), sections)?;
        save_device(&ClintRegisters(self.clint.clone()), sections)?;
        save_device(&*self.rtc.lock(), sections)?;
        save_device(&*self.uart.lock(), sections)?;
        save_device(&*self.fw_cfg.lock(), sections)?;
        save_device(&*self.flash.lock(), sections)?;
        Ok(())
    }

    /// Put the machine into the state of `sections`. Every vCPU thread is
    /// parked. Nothing is changed when a section of a hart cannot be read.
    pub(crate) fn restore_sections(&self, sections: &SavedSections) -> Result<(), String> {
        let mut states = Vec::with_capacity(self.vcpus.len());
        for id in 0..self.vcpus.len() {
            let key = hart_key(id);
            let saved: SavedHart = parse(sections, &key)?;
            states.push(saved.state(id as u8).map_err(|e| format!("{key}: {e}"))?);
        }
        if sections.get(&hart_key(self.vcpus.len())).is_some() {
            return Err("the snapshot has more harts than this machine".into());
        }
        let clock: u64 = parse(sections, CLOCK)?;
        let bridge: [u32; 16] = parse(sections, BRIDGE)?;

        self.clock.set_now_ns(clock);
        // The 16550 goes on from the restored time.
        *self.uart_ns.lock() = clock;
        self.bridge.lock().registers = bridge;
        restore_device(&mut *self.plic.lock(), sections)?;
        restore_device(&mut ClintRegisters(self.clint.clone()), sections)?;
        restore_device(&mut *self.rtc.lock(), sections)?;
        restore_device(&mut *self.uart.lock(), sections)?;
        restore_device(&mut *self.fw_cfg.lock(), sections)?;
        restore_device(&mut *self.flash.lock(), sections)?;
        for (vcpu, state) in self.vcpus.iter().zip(states) {
            vcpu.lock()
                .set_state(&VcpuState::Riscv64(Box::new(state)))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy() -> State {
        let mut state = State {
            pc: 0x8020_1002,
            privilege: Privilege::Supervisor,
            cycle: 77,
            instret: 70,
            fcsr: 0x41,
            mstatus: csr::legalize_mstatus(MSTATUS_RESET, 1 << 1 | 1 << 8 | 3 << 13),
            ..State::default()
        };
        state.x[5] = 0x1234;
        state.x[31] = u64::MAX;
        state.f[3] = 0xffff_ffff_3f80_0000;
        state.csr.satp = 8 << 60 | 0x8_0000;
        state.csr.stvec = 0x8020_0000;
        state.csr.mideleg = 0x222;
        state.csr.pmpcfg[0] = 0x1f;
        state.csr.pmpaddr[0] = u64::MAX >> 10;
        state.csr.mhpmcounter[3] = 9;
        state.csr.mhartid = 2;
        state
    }

    #[test]
    fn a_hart_state_comes_back_as_it_was_saved() {
        let state = busy();
        let saved = SavedHart::of(&state);
        let bytes = serde_json::to_vec(&saved).unwrap();
        let back: SavedHart = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, saved);
        assert_eq!(back.state(2).unwrap(), state);
        // `mhartid` is the place of the hart, not a part of the save.
        assert_eq!(back.state(0).unwrap().csr.mhartid, 0);
    }

    #[test]
    fn a_hart_state_that_the_hart_cannot_be_in_is_refused() {
        let state = busy();
        type Change = fn(&mut SavedHart);
        let cases: [(Change, &str); 7] = [
            (|s| s.version = 2, "version 2"),
            (|s| s.privilege = 2, "outside"),
            (|s| s.x[0] = 1, "outside"),
            (
                |s| {
                    s.x.pop();
                },
                "another register file",
            ),
            (|s| s.csr.pmpcfg.push(0), "another register file"),
            (|s| s.csr.satp = 10 << 60, "outside"),
            (|s| s.mstatus = 0, "outside"),
        ];
        for (change, expected) in cases {
            let mut saved = SavedHart::of(&state);
            change(&mut saved);
            let error = saved.state(0).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }
}
