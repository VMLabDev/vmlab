//! The machine state of the `virt` machine in a snapshot (phase 3d, F6 and
//! D13): each emulated CPU with its system registers and its generic
//! timers, which CPUs are on, the system counter, and the devices that are
//! no PCI function: the GICv2 or the GICv3, the PL011, the PL031, the GED, fw_cfg, the
//! flash bank of the variables and the host bridge. A Raspberry Pi (phase
//! raspi, RG7) has its interrupt controllers and the PL011 here: the GIC of
//! group B2 (RC7), or the ARM-local and the legacy controller of group B1
//! (RC13); its other devices are nodes of the registry (`raspi.rs`). The
//! Apple M1 (phase asahi, card Z5) has its CPUs, which CPUs are on and the
//! counter here, and every device of its own in the registry (`apple.rs`).
//! A CPU with EL2 keeps its level up to EL2 and the two timers of EL2
//! beside the two of EL1&0. The virtio functions,
//! the BARs of the PCI root and RAM go through the common path of
//! `snapshot.rs`.
//!
//! A restore puts the counter back first, so that the timers and the PL031
//! compare against the time of the save, then the devices, then the CPUs.
//! The GIC drives the interrupt inputs of the CPUs as it restores. A CPU
//! that takes its state builds its caches again (`Cpu::replace_state`).
//!
//! Sources read (phase 3d DESIGN.md, "Sources"): none for the CPU: the
//! state is the one of `vmlab-hv-tcg-aarch64`, written out field by field.

use serde::{Deserialize, Serialize};
use vmlab_hv_devices::Snapshot;
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::state::{Context, slot};
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel};
use vmlab_hv_tcg_aarch64::timer::Timer;

use super::Virt;
use crate::snapshot::SavedSections;
use crate::vcpu::{VcpuBackend, VcpuState};

/// The layout of [`SavedCpu`]. A change of the layout is a new version.
const CPU_VERSION: u32 = 1;

const POWERED: &str = "virt/powered";
const CLOCK: &str = "virt/clock";
const BRIDGE: &str = "virt/host-bridge";

fn cpu_key(id: usize) -> String {
    format!("virt/cpu{id}")
}

/// The slots of a saved CPU: the architectural slots of the register file
/// of version 1, with the flags as four slots of one bit, N to V, at
/// `FLAG_SLOT`. The copies after them follow from the system registers
/// (`State::refresh`), and a snapshot does not keep them. The CPU keeps
/// its flags lazy (card #1142), and a save computes them.
const SAVED_SLOTS: usize = slot::ARCHITECTURAL + 1;
const FLAG_SLOT: usize = slot::FLAGS_KIND;
/// The slots of the CPU that follow the flags, as saved.
const AFTER_FLAGS: usize = slot::FLAGS_B + 1;

/// One CPU as a snapshot keeps it.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedCpu {
    version: u32,
    /// The name of the CPU model: a restore into another one refuses.
    model: String,
    /// Each slot as its low and its high 64 bits, in the layout of
    /// `SAVED_SLOTS`.
    slots: Vec<[u64; 2]>,
    el: u8,
    sp_sel: bool,
    daif: u8,
    il: bool,
    pstate13: bool,
    /// PSTATE.DIT and PSTATE.SSBS (phase-aarch64-v8x N9, N13). A snapshot
    /// from before they existed has neither, and both are clear there.
    #[serde(default)]
    dit: bool,
    #[serde(default)]
    ssbs: bool,
    /// PSTATE.BTYPE (phase-aarch64-v8x N16), on a model with BTI. A
    /// snapshot from before it existed has none, and it is 0 there.
    #[serde(default)]
    btype: u8,
    /// PSTATE.PAN and PSTATE.UAO (N1, N6), each on a model that has it
    /// (phase macos-m1, card #2833, stop Y9-1). A snapshot from before the
    /// card has neither, and both are clear there, as every restore left
    /// them until then: a kernel that checks PAN at a switch of stacks
    /// stopped within 30 ms of the resume.
    #[serde(default)]
    pan: bool,
    #[serde(default)]
    uao: bool,
    /// The system registers as (row name, value), in the order of the table.
    regs: Vec<(String, u64)>,
    /// The physical and the virtual timer: control and compare value.
    timers: [(u8, u64); 2],
    /// The physical and the virtual timer of EL2, on a model with EL2
    /// (phase asahi E7, card Z5). A snapshot from before them has none,
    /// and both are off there.
    #[serde(default)]
    hyp_timers: [(u8, u64); 2],
    /// SPRR and GXF on a model with them (phase asahi N21, N22, card Z18),
    /// as the words of `gxf::Gxf::words`. A snapshot from before them has
    /// none, and both are off there.
    #[serde(default)]
    gxf: Vec<u64>,
    /// An SError that the machine raised and the CPU has not taken yet
    /// (phase asahi N29, card Z22). A snapshot from before it has none.
    #[serde(default)]
    serror: bool,
    /// `State::pac_el0_enables` (phase macos-m1, card #2836): the Apple
    /// mode of pointer authentication on `apple-m1`. A snapshot from
    /// before it has none, and it is off there.
    #[serde(default)]
    pac_el0_enables: bool,
    /// The matrix instructions on a model with them (phase macos-m1, card
    /// #2974), as the words of `amx::Amx::words`. A snapshot from before
    /// them has none: no SET ran there, and the control registers come from
    /// the rows of the cores (`apple::cpu::amx_controls`).
    #[serde(default)]
    amx: Vec<u64>,
}

impl SavedCpu {
    pub(crate) fn of(state: &State) -> Self {
        let nzcv = state.nzcv();
        let flags = (0..4).rev().map(|bit| u128::from(nzcv >> bit & 1));
        let slots = state.slots[..FLAG_SLOT].iter().copied().chain(flags).chain(
            state.slots[AFTER_FLAGS..slot::ARCHITECTURAL]
                .iter()
                .copied(),
        );
        Self {
            version: CPU_VERSION,
            model: state.system.model.name.into(),
            slots: slots
                .map(|value| [value as u64, (value >> 64) as u64])
                .collect(),
            el: state.context.el,
            sp_sel: state.context.sp_sel,
            daif: state.daif,
            il: state.il,
            pstate13: state.pstate13,
            dit: state.dit,
            ssbs: state.ssbs,
            btype: state.btype,
            pan: state.pan,
            uao: state.uao,
            regs: sysreg::ROWS
                .iter()
                .zip(state.system.regs)
                .map(|(row, value)| (row.name.into(), value))
                .collect(),
            timers: [0, 1].map(|at| {
                let timer = state.system.timers[at];
                (timer.control, timer.compare)
            }),
            hyp_timers: [2, 3].map(|at| {
                let timer = state.system.timers[at];
                (timer.control, timer.compare)
            }),
            gxf: if vmlab_hv_tcg_aarch64::gxf::present(state) {
                state.gxf.words()
            } else {
                Vec::new()
            },
            serror: state.serror,
            pac_el0_enables: state.pac_el0_enables,
            amx: if vmlab_hv_tcg_aarch64::amx::present(state) {
                state.amx.words()
            } else {
                Vec::new()
            },
        }
    }

    /// The row of each saved register, in the order of the save: the saved
    /// names are the rows of the table in order, but for rows that the
    /// model of `state` does not have (phase-aarch64-v8x B2), which a
    /// snapshot from before their card leaves out and which keep their
    /// reset. `None`: another register file.
    fn rows(&self, state: &State) -> Option<Vec<usize>> {
        let mut saved = self.regs.iter().peekable();
        let mut rows = Vec::with_capacity(self.regs.len());
        for (at, row) in sysreg::ROWS.iter().enumerate() {
            if saved.peek().is_some_and(|(name, _)| name == row.name) {
                saved.next();
                rows.push(at);
            } else if row.requires.is_none_or(|field| field.holds(&state.system))
                && state.system.model.extensions.contains(row.needs)
            {
                return None;
            }
        }
        saved.next().is_none().then_some(rows)
    }

    /// The state of a CPU of `model`.
    pub(crate) fn state(&self, model: &'static CpuModel) -> Result<State, String> {
        if self.version != CPU_VERSION {
            return Err(format!(
                "the CPU state has version {}, and this vmlab-hv reads version {CPU_VERSION}",
                self.version
            ));
        }
        if self.model != model.name {
            return Err(format!(
                "the snapshot is of the CPU {}, and this machine has the CPU {}",
                self.model, model.name
            ));
        }
        let mut state = State::reset_as(0, model);
        let rows = match self.rows(&state) {
            Some(rows) if self.slots.len() == SAVED_SLOTS => rows,
            _ => return Err("the snapshot has another register file than this CPU".into()),
        };
        let top = if state.has_el2() { 2 } else { 1 };
        if self.el > top
            || self.daif > 0xf
            || self.btype > 3
            || self.timers.iter().any(|(control, _)| *control > 3)
            || self.hyp_timers.iter().any(|(control, _)| *control > 3)
            || (!state.has_el2() && self.hyp_timers.iter().any(|timer| *timer != (0, 0)))
        {
            return Err("the CPU state is outside what this CPU can be in".into());
        }
        let value = |&[low, high]: &[u64; 2]| u128::from(low) | u128::from(high) << 64;
        let flags = &self.slots[FLAG_SLOT..FLAG_SLOT + 4];
        if flags.iter().any(|saved| value(saved) > 1) {
            return Err("the CPU state is outside what this CPU can be in".into());
        }
        let others = self.slots[..FLAG_SLOT]
            .iter()
            .chain(&self.slots[FLAG_SLOT + 4..]);
        let places = (0..FLAG_SLOT).chain(AFTER_FLAGS..slot::ARCHITECTURAL);
        for (index, saved) in places.zip(others) {
            // A slot of one word has no high half: compiled code counts on
            // it (`slot::NARROW`).
            if slot::NARROW >> index & 1 == 1 && saved[1] != 0 {
                return Err("the CPU state is outside what this CPU can be in".into());
            }
            state.slots[index] = value(saved);
        }
        state.set_nzcv(
            flags
                .iter()
                .fold(0, |nzcv, saved| nzcv << 1 | value(saved) as u8),
        );
        state.context = Context {
            el: self.el,
            sp_sel: self.sp_sel,
            ..state.context
        };
        state.daif = self.daif;
        state.il = self.il;
        state.pstate13 = self.pstate13;
        state.serror = self.serror;
        state.pac_el0_enables = self.pac_el0_enables;
        for (row, (_, value)) in rows.into_iter().zip(&self.regs) {
            state.system.regs[row] = *value;
        }
        if !self.gxf.is_empty() {
            if !vmlab_hv_tcg_aarch64::gxf::present(&state) {
                return Err("the CPU state is outside what this CPU can be in".into());
            }
            state.gxf = vmlab_hv_tcg_aarch64::gxf::Gxf::of_words(&self.gxf)
                .ok_or("the CPU state is outside what this CPU can be in")?;
        }
        if !self.amx.is_empty() {
            if !vmlab_hv_tcg_aarch64::amx::present(&state) {
                return Err("the CPU state is outside what this CPU can be in".into());
            }
            state.amx = vmlab_hv_tcg_aarch64::amx::Amx::of_words(&self.amx)
                .ok_or("the CPU state is outside what this CPU can be in")?;
        }
        state.take_dit_ssbs(u64::from(self.dit) << 24 | u64::from(self.ssbs) << 12);
        state.take_btype(u64::from(self.btype) << 10);
        // The refresh below copies UAO into the context.
        state.set_pan_uao(u32::from(self.pan) << 22 | u32::from(self.uao) << 23);
        for (timer, (control, compare)) in state
            .system
            .timers
            .iter_mut()
            .zip(self.timers.into_iter().chain(self.hyp_timers))
        {
            *timer = Timer { control, compare };
        }
        // FP access and the tag bits of the context follow from the
        // registers.
        state.refresh();
        Ok(state)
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

impl Virt {
    /// The devices of the machine that are no PCI function, in the order of
    /// a restore.
    fn devices(&self) -> Vec<&parking_lot::Mutex<dyn Snapshot>> {
        let mut devices: Vec<&parking_lot::Mutex<dyn Snapshot>> = Vec::new();
        if let Some(gic) = &self.gic {
            devices.extend(gic.snapshot());
            if let Some(its) = gic.its() {
                devices.push(&**its);
            }
        }
        if let Some(uart) = &self.uart {
            devices.push(&**uart);
        }
        if let Some(rtc) = &self.rtc {
            devices.push(&**rtc);
        }
        if let Some(ged) = &self.ged {
            devices.push(&**ged);
        }
        if let Some(fw_cfg) = &self.fw_cfg {
            devices.push(&**fw_cfg);
        }
        if let Some(flash) = &self.flash {
            devices.push(&**flash);
        }
        devices
    }

    /// The sections of the machine. Every vCPU thread is parked.
    pub(crate) fn save_sections(
        &self,
        sections: &mut Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        // A Raspberry Pi of group B2 keeps its devices as sections of the
        // registry (raspi RG7, cards RC7 and RC13).
        if let Some(raspi) = &self.raspi {
            raspi.snapshots()?;
        }
        // A Raspberry Pi has no ECAM host bridge: its PCIe host is a
        // section of the registry. An Apple M1 has no PCI host at all.
        let bridge = match &self.bridge {
            Some(bridge) => Some(bridge),
            None if self.raspi.is_some() || self.apple.is_some() => None,
            None => return Err("the machine has no PCI host bridge".into()),
        };
        for (id, vcpu) in self.vcpus.iter().enumerate() {
            let VcpuState::Aarch64(state) = vcpu.lock().state()? else {
                return Err(format!("vcpu {id} is no aarch64 CPU"));
            };
            sections.push((cpu_key(id), json(&SavedCpu::of(&state), "CPU state")?));
        }
        sections.push((POWERED.into(), json(&*self.powered.lock(), POWERED)?));
        sections.push((CLOCK.into(), json(&self.clock.now_ns(), CLOCK)?));
        if let Some(bridge) = bridge {
            sections.push((BRIDGE.into(), json(&bridge.lock().registers, BRIDGE)?));
        }
        for device in self.devices() {
            let device = device.lock();
            let id = device.state_id();
            let state = device.save_state().map_err(|e| format!("{id}: {e}"))?;
            sections.push((id, state));
        }
        Ok(())
    }

    /// Put the machine into the state of `sections`. Every vCPU thread is
    /// parked. Nothing is changed when a section of a CPU cannot be read.
    pub(crate) fn restore_sections(&self, sections: &SavedSections) -> Result<(), String> {
        if let Some(raspi) = &self.raspi {
            raspi.snapshots()?;
        }
        let bridge_device = match &self.bridge {
            Some(bridge) => Some(bridge),
            None if self.raspi.is_some() || self.apple.is_some() => None,
            None => return Err("the machine has no PCI host bridge".into()),
        };
        let mut states = Vec::with_capacity(self.vcpus.len());
        for id in 0..self.vcpus.len() {
            let key = cpu_key(id);
            let saved: SavedCpu = parse(sections, &key)?;
            let mut state = saved
                .state(self.models[id])
                .map_err(|e| format!("{key}: {e}"))?;
            if saved.amx.is_empty()
                && vmlab_hv_tcg_aarch64::amx::present(&state)
                && let Some(controls) = sections
                    .get("apple/cores")
                    .and_then(|cores| crate::apple::cpu::amx_controls(cores, id))
            {
                state.amx.ctl = controls;
            }
            states.push(state);
        }
        if sections.get(&cpu_key(self.vcpus.len())).is_some() {
            return Err("the snapshot has more CPUs than this machine".into());
        }
        let powered: Vec<bool> = parse(sections, POWERED)?;
        if powered.len() != self.vcpus.len() {
            return Err(format!("{POWERED}: the snapshot has another count of CPUs"));
        }
        let clock: u64 = parse(sections, CLOCK)?;
        let bridge: Option<[u32; 16]> = match bridge_device {
            Some(_) => Some(parse(sections, BRIDGE)?),
            None => None,
        };

        self.clock.set_now_ns(clock);
        // The sound card goes on from the restored time.
        *self.audio_ns.lock() = None;
        if let (Some(device), Some(bridge)) = (bridge_device, bridge) {
            device.lock().registers = bridge;
        }
        for device in self.devices() {
            let mut device = device.lock();
            let id = device.state_id();
            device
                .restore_state(section(sections, &id)?)
                .map_err(|e| format!("{id}: {e}"))?;
        }
        *self.powered.lock() = powered;
        for (vcpu, state) in self.vcpus.iter().zip(states) {
            vcpu.lock()
                .set_state(&VcpuState::Aarch64(Box::new(state)))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cpu_state_comes_back_as_it_was_saved() {
        let mut state = State::reset(0x4000_0000);
        state.set_x(3, 0x1234);
        state.slots[slot::V0 + 5] = u128::MAX - 7;
        state.context.el = 0;
        state.context.sp_sel = false;
        state.daif = 0x5;
        // Lazy flags: the compare of 1 with 2 (N set, C clear), saved as
        // the four bits of version 1.
        state.slots[slot::FLAGS_KIND] = 0b1110;
        state.slots[slot::FLAGS_A] = 1;
        state.slots[slot::FLAGS_B] = 2;
        assert_eq!(state.nzcv(), 0b1000);
        state.system.regs[sysreg::reg::TCR_EL1] = 0x35_5551_0010;
        state.system.regs[sysreg::reg::CPACR_EL1] = 3 << 20;
        state.system.timers[1] = Timer {
            control: Timer::ENABLE,
            compare: 99,
        };
        state.refresh();
        let saved = SavedCpu::of(&state);
        let bytes = serde_json::to_vec(&saved).unwrap();
        let back: SavedCpu = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, saved);
        assert_eq!(saved.slots.len(), 73);
        assert_eq!(saved.slots[35..39], [[1, 0], [0, 0], [0, 0], [0, 0]]);
        assert_eq!(saved.slots[39 + 5], [u64::MAX - 7, u64::MAX]);
        assert_eq!(back.state(&sysreg::V8_0).unwrap(), state);
    }

    /// Card Z5 of phase asahi: a CPU of `apple-m1` at EL2, with a timer of
    /// EL2 armed, comes back at EL2 with its timer; a level above EL2, or
    /// above EL1 on a model without EL2, is refused, and so is a timer of
    /// EL2 on a model without EL2.
    #[test]
    fn a_cpu_state_at_el2_comes_back_with_the_timers_of_el2() {
        let mut state = State::reset_at_el2(0x8_0080_0000, &sysreg::APPLE_M1_ICESTORM);
        state.set_x(1, 0x55);
        state.system.timers[2] = Timer {
            control: Timer::ENABLE,
            compare: 1234,
        };
        state.system.timers[3] = Timer {
            control: Timer::ENABLE | Timer::IMASK,
            compare: 77,
        };
        let saved = SavedCpu::of(&state);
        let bytes = serde_json::to_vec(&saved).unwrap();
        let back: SavedCpu = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.el, 2);
        assert_eq!(
            back.state(&sysreg::APPLE_M1_ICESTORM).unwrap(),
            state,
            "the same state at EL2"
        );
        let mut level = SavedCpu::of(&state);
        level.el = 3;
        assert!(level.state(&sysreg::APPLE_M1_ICESTORM).is_err());
        // A snapshot from before the timers of EL2 reads them as off.
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        old.as_object_mut().unwrap().remove("hyp_timers");
        let old: SavedCpu = serde_json::from_value(old).unwrap();
        assert_eq!(old.hyp_timers, [(0, 0); 2]);
        // A model without EL2 takes neither EL2 nor its timers.
        let mut el1 = SavedCpu::of(&State::reset(0));
        el1.el = 2;
        assert!(el1.state(&sysreg::V8_0).is_err());
        let mut timers = SavedCpu::of(&State::reset(0));
        timers.hyp_timers[0] = (1, 5);
        assert!(timers.state(&sysreg::V8_0).is_err());
    }

    /// Card #2974: the registers of AMX between SET and CLR come back, a
    /// snapshot from before the card restores with AMX as a reset leaves it,
    /// and a state of AMX that this CPU cannot have is refused.
    #[test]
    fn a_cpu_state_comes_back_with_its_live_matrix_registers() {
        use vmlab_hv_tcg_aarch64::amx;
        let model = &sysreg::APPLE_M1_FIRESTORM;
        let mut state = State::reset_at_el2(0x8_0080_0000, model);
        state.amx.ctl[1] = amx::ctl::EN;
        amx::toggle(&mut state, true);
        let file = state.amx.file.as_mut().unwrap();
        (file.x[1], file.y[511], file.z[4095]) = (1, 2, 3);
        let bytes = serde_json::to_vec(&SavedCpu::of(&state)).unwrap();
        let back: SavedCpu = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.state(model).unwrap(), state);
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        old.as_object_mut().unwrap().remove("amx");
        let old: SavedCpu = serde_json::from_value(old).unwrap();
        assert_eq!(old.state(model).unwrap().amx, amx::Amx::default());
        let mut short = SavedCpu::of(&state);
        short.amx.pop();
        assert!(short.state(model).is_err());
        let mut other = SavedCpu::of(&State::reset(0));
        assert!(other.amx.is_empty());
        other.amx = vec![0, 0];
        assert!(other.state(&sysreg::V8_0).is_err());
    }

    #[test]
    fn a_cpu_state_of_another_cpu_or_layout_is_refused() {
        let state = State::reset(0);
        let saved = SavedCpu::of(&state);
        assert!(
            saved
                .state(&sysreg::QEMU_CORTEX_A53)
                .unwrap_err()
                .contains("this machine has the CPU")
        );
        // The two models of the product have the same registers and are
        // still two CPUs (B3 of phase-aarch64-v8x): a restore under the
        // other refuses, both ways.
        assert!(saved.state(&sysreg::V8_5).is_err());
        let v8_5 = State::reset_as(0, &sysreg::V8_5);
        let saved_v8_5 = SavedCpu::of(&v8_5);
        assert_eq!(saved_v8_5.state(&sysreg::V8_5).unwrap(), v8_5);
        assert!(
            saved_v8_5
                .state(&sysreg::V8_0)
                .unwrap_err()
                .contains("the snapshot is of the CPU vmlab-v8.5")
        );
        let mut flags = SavedCpu::of(&state);
        flags.slots[FLAG_SLOT] = [2, 0];
        assert!(flags.state(&sysreg::V8_0).is_err());
        let mut short = SavedCpu::of(&state);
        short.regs.pop();
        assert!(short.state(&sysreg::V8_0).is_err());
        let mut level = SavedCpu::of(&state);
        level.el = 3;
        assert!(level.state(&sysreg::V8_0).is_err());
        let mut version = SavedCpu::of(&state);
        version.version = 2;
        assert!(version.state(&sysreg::V8_0).is_err());
    }
}
