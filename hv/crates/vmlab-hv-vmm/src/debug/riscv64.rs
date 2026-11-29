//! The debug port of the riscv64 `virt` machine (phase 3b, card C9): its
//! harts run in the process, as the CPUs of the aarch64 `virt` machine do
//! (`emulated.rs`), so their state is read and written straight, a virtual
//! address is translated by the walk of the hart's page tables, and a step
//! runs one instruction on the thread of the request while the machine
//! stays paused. Breakpoints are not built for an emulated hart.
//!
//! Sources read: none beyond the state and the CSR table of
//! `vmlab-hv-tcg-rv64`.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_proto::debug::Riscv64Registers;
use vmlab_hv_tcg_rv64::csr;
use vmlab_hv_tcg_rv64::{Privilege, State};

use super::{Result, internal, invalid};
use crate::vcpu::emulated::riscv64::Rv64Vcpu;
use crate::vcpu::{VcpuBackend, VcpuState};
use crate::vm::VmShared;

pub(super) fn vcpu(shared: &VmShared, id: u8) -> Result<Arc<Mutex<Rv64Vcpu>>> {
    shared
        .riscv
        .get()
        .and_then(|riscv| riscv.vcpus.get(usize::from(id)).cloned())
        .ok_or_else(|| invalid(format!("no vCPU {id}")))
}

pub(super) fn ids(shared: &VmShared) -> Vec<u8> {
    shared
        .riscv
        .get()
        .map(|riscv| (0..riscv.vcpus() as u8).collect())
        .unwrap_or_default()
}

fn state(vcpu: &Mutex<Rv64Vcpu>) -> Result<State> {
    match vcpu.lock().state().map_err(internal)? {
        VcpuState::Riscv64(state) => Ok(*state),
        _ => Err(internal("a riscv64 hart gave the state of another CPU")),
    }
}

pub(super) fn pc(shared: &VmShared, id: u8) -> Result<u64> {
    let vcpu = vcpu(shared, id)?;
    Ok(state(&vcpu)?.pc)
}

/// The CSRs that the debug port names: every CSR of the table but the
/// views of U-mode (`cycle`, `time`, `instret`, `hpmcounterN`, which read
/// the M-mode counters) and `fflags` and `frm` (fields of `fcsr`).
fn csrs() -> impl Iterator<Item = (u16, String)> {
    csr::TABLE
        .iter()
        .flat_map(|row| row.first..row.first + row.count)
        .filter(|number| !(0xc00..=0xc1f).contains(number) && !matches!(number, 1 | 2))
        .filter_map(|number| csr::name(number).map(|name| (number, name)))
}

/// The registers of `state` as the debug port shows them. `time` is what
/// the hart's `time` reads now.
pub(super) fn registers(state: &State, time: u64) -> Riscv64Registers {
    Riscv64Registers {
        x: state.x,
        pc: state.pc,
        privilege: state.privilege as u8,
        f: state.f,
        csr: csrs()
            .map(|(number, name)| (name, csr::read(state, number, time)))
            .collect(),
        instructions: state.instret,
    }
}

/// Write the named registers into `state`. A CSR takes what a write of the
/// guest in M-mode makes of the value. Nothing is written when one name or
/// value is refused.
pub(super) fn set(state: &mut State, values: &BTreeMap<String, u64>) -> Result<()> {
    let mut next = state.clone();
    let numbered = |prefix: &str, name: &str| {
        name.strip_prefix(prefix)
            .filter(|n| !n.starts_with('0') || *n == "0")
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| *n < 32)
    };
    for (name, value) in values {
        let value = *value;
        let lower = name.to_ascii_lowercase();
        if let Some(n) = numbered("x", &lower) {
            if n == 0 {
                return Err(invalid("x0 is zero and takes no write"));
            }
            next.x[n] = value;
        } else if let Some(n) = numbered("f", &lower) {
            next.f[n] = value;
        } else if lower == "pc" {
            if value & 1 != 0 {
                return Err(invalid(format!("pc {value:#x} is not an even address")));
            }
            next.pc = value;
        } else if lower == "privilege" {
            next.privilege = match value {
                0 => Privilege::User,
                1 => Privilege::Supervisor,
                3 => Privilege::Machine,
                _ => {
                    return Err(invalid(format!(
                        "privilege {value} names no mode: 0, 1 or 3"
                    )));
                }
            };
        } else {
            let (number, _) = csrs()
                .find(|(_, csr)| *csr == lower)
                .ok_or_else(|| invalid(format!("unknown register {name:?}")))?;
            if number >> 10 == 3 {
                return Err(invalid(format!("{name} is read-only")));
            }
            csr::write(&mut next, number, value);
        }
    }
    *state = next;
    Ok(())
}

pub(super) fn read_registers(shared: &VmShared, id: u8) -> Result<Riscv64Registers> {
    let vcpu = vcpu(shared, id)?;
    let state = state(&vcpu)?;
    let time = vcpu.lock().time();
    Ok(registers(&state, time))
}

/// Write the registers. The hart builds its translations again from the
/// new state (`Rv64Vcpu::set_state`).
pub(super) fn set_registers(
    shared: &VmShared,
    id: u8,
    values: &BTreeMap<String, u64>,
) -> Result<()> {
    let vcpu = vcpu(shared, id)?;
    let mut state = state(&vcpu)?;
    set(&mut state, values)?;
    vcpu.lock()
        .set_state(&VcpuState::Riscv64(Box::new(state)))
        .map_err(internal)
}

/// One instruction of a hart. Its PC after the step.
pub(super) fn step(shared: &VmShared, id: u8) -> Result<u64> {
    let vcpu = vcpu(shared, id)?;
    let mut vcpu = vcpu.lock();
    vcpu.debug_step().map_err(internal)?;
    Ok(vcpu.cpu().state.pc)
}

/// The physical address of the virtual address `va` of a hart, in the
/// translation of the mode that it runs in now.
pub(super) fn translate(vcpu: &Mutex<Rv64Vcpu>, va: u64) -> Result<u64> {
    vcpu.lock()
        .physical_address(va)
        .ok_or_else(|| invalid(format!("unmapped virtual address {va:#x}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_registers_are_written_as_the_hart_holds_them_and_a_bad_name_writes_nothing() {
        let mut state = State::default();
        let values = BTreeMap::from([
            ("x5".to_string(), 7),
            ("f31".to_string(), 9),
            ("pc".to_string(), 0x8020_0000),
            ("privilege".to_string(), 1),
            ("stvec".to_string(), 0x8020_1000),
            // `mepc` holds no bit 0.
            ("mepc".to_string(), 0x8000_0001),
        ]);
        set(&mut state, &values).unwrap();
        let shown = registers(&state, 5);
        assert_eq!(shown.x[5], 7);
        assert_eq!(shown.f[31], 9);
        assert_eq!(shown.pc, 0x8020_0000);
        assert_eq!(shown.privilege, 1);
        assert_eq!(shown.csr["stvec"], 0x8020_1000);
        assert_eq!(shown.csr["mepc"], 0x8000_0000);
        assert_eq!(shown.csr["pmpaddr15"], 0);
        assert!(!shown.csr.contains_key("time"));
        assert!(!shown.csr.contains_key("fflags"));
        let before = state.clone();
        for bad in [
            BTreeMap::from([("x1".to_string(), 1), ("nope".to_string(), 0)]),
            BTreeMap::from([("x0".to_string(), 1)]),
            BTreeMap::from([("x32".to_string(), 1)]),
            BTreeMap::from([("privilege".to_string(), 2)]),
            BTreeMap::from([("pc".to_string(), 0x8000_0001)]),
            BTreeMap::from([("mhartid".to_string(), 1)]),
        ] {
            assert!(set(&mut state, &bad).is_err(), "{bad:?}");
            assert_eq!(state, before);
        }
    }
}
