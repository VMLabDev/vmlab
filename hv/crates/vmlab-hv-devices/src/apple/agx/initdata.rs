//! The init data of the M1's GPU firmware at 13.5 (phase asahi GS1, GP-a
//! step 3, GF6 and GF7, card GZ2): the one table of offsets of G13 at 13.5
//! (GD2), written by us, and the reader of the fields the model needs.
//!
//! Sources: GW1, the Asahi fork's `drivers/gpu/drm/asahi/fw/initdata.rs`
//! (`InitData`, `RuntimePointers`, `FwStatus`, `ChannelRing` and the fields
//! that exist from 13.0 beta 4), `fw/channels.rs` (`ChannelState`,
//! `FwCtlChannelState`, the device control messages and their order, and
//! the sizes the driver asserts), `initdata.rs` (the version words of G13 at
//! 13.5 and the UAT fields) and `channel.rs` (the count of each ring). Read
//! for facts under D3, nothing copied: each offset below is ours, counted
//! from the order and the sizes of the fields there.
//!
//! The model reads the rings' addresses and the buffer manager's control
//! pointers, and none of the power, thermal and performance tables (GX1).

use super::uat::{Fault, KernelVm};

/// The four version words at the start of the init data of G13 at 13.5:
/// the driver writes them, and a model of another version refuses.
pub const VER_INFO: [u16; 4] = [0x6ba0, 0x1f28, 0x601, 0xb0];

/// `InitData`, from 13.0 beta 4 on.
pub mod init {
    pub const VER_INFO: u64 = 0x00;
    pub const UNK_BUF: u64 = 0x08;
    pub const RUNTIME_POINTERS: u64 = 0x18;
    pub const GLOBALS: u64 = 0x20;
    pub const FW_STATUS: u64 = 0x28;
    pub const UAT_PAGE_SIZE: u64 = 0x30;
    pub const UAT_PAGE_BITS: u64 = 0x32;
    pub const UAT_NUM_LEVELS: u64 = 0x33;
    pub const UAT_LEVEL_INFO: u64 = 0x34;
    /// Each level's information: four bytes, two 16-bit words and three
    /// 64-bit words.
    pub const UAT_LEVEL_INFO_SIZE: u64 = 0x20;
    pub const HOST_MAPPED_FW_ALLOCATIONS: u64 = UAT_LEVEL_INFO + 3 * UAT_LEVEL_INFO_SIZE + 0x14;
}

/// `RuntimePointers` of G13 at 13.5.
pub mod runtime {
    /// Four sets of the three pipes (vertex, fragment, compute), each a
    /// ring.
    pub const PIPES: u64 = 0x00;
    pub const PIPE_SETS: usize = 4;
    pub const PIPES_PER_SET: usize = 3;
    pub const DEVICE_CONTROL: u64 = PIPES + (PIPE_SETS * PIPES_PER_SET) as u64 * super::RING;
    pub const EVENT: u64 = DEVICE_CONTROL + super::RING;
    pub const FW_LOG: u64 = EVENT + super::RING;
    pub const KTRACE: u64 = FW_LOG + super::RING;
    pub const STATS: u64 = KTRACE + super::RING;
    /// After 0x50 bytes of padding: two words, then the pointers.
    pub const UNK_160: u64 = STATS + super::RING + 0x50;
    pub const HWDATA_A: u64 = UNK_160 + 0x28;
    pub const HWDATA_B: u64 = HWDATA_A + 0x18;
    pub const FWLOG_BUF: u64 = HWDATA_B + 0x10;
    /// G13 has the two pointers that G14X lacks before these.
    pub const UNK_1D0: u64 = FWLOG_BUF + 0x20;
    pub const BUFFER_MGR_CTL_GPU_ADDR: u64 = UNK_1D0 + 8 + 0x3c;
    pub const BUFFER_MGR_CTL_FW_ADDR: u64 = BUFFER_MGR_CTL_GPU_ADDR + 8;
}

/// `FwStatus`: the firmware control channel's ring, then the flags.
pub mod fw_status {
    pub const FWCTL: u64 = 0x00;
    pub const FLAGS: u64 = super::RING;
    pub const HALT_COUNT: u64 = FLAGS;
    pub const HALTED: u64 = FLAGS + 0x10;
    pub const RESUME: u64 = FLAGS + 0x20;
}

/// The fields of the device control messages the firmware reads, from
/// the start of the message (its type at 0).
pub mod device_control_fields {
    /// `RecoverChannel`.
    pub const RECOVER_PIPE: u64 = 0x04;
    pub const RECOVER_QUEUE: u64 = 0x08;
    pub const RECOVER_VALUE: u64 = 0x10;
    /// `DestroyContext` at 13.3 and later.
    pub const DESTROY_CTX_0: u64 = 0x11;
    pub const DESTROY_CTX_1: u64 = 0x12;
    pub const DESTROY_GPU_CONTEXT: u64 = 0x14;
}

/// `Globals` of G13 at 13.5: the stamps of the jobs in flight, which the
/// driver reads after a fault or a timeout (`mark_pending_events` of
/// `gpu.rs`). The offset is ours, counted from the order, the types and
/// the version conditions of the fields of `fw/initdata.rs` (card GZ4).
pub mod globals {
    pub const PENDING_STAMPS: u64 = 0x1_11a8;
    /// Each is `info` (bit 0 valid, the slot in bits 10:4 at 13.5) and the
    /// value the driver waits for.
    pub const PENDING_STAMP_SIZE: u64 = 8;
    pub const PENDING_STAMP_COUNT: u32 = 0x100;
    pub const PENDING_VALID: u32 = 1;
    pub const PENDING_SLOT_SHIFT: u32 = 4;
    /// The driver's request to sleep (G87, card #2958). No text names it:
    /// it lies in `unk_10e54` of T2 and GW1. Measured on the model: it is
    /// 0 from the init on, Apple's driver of 13.5 writes 1 just before it
    /// sets the AP's power to idle for the system's sleep, and it panics
    /// when it still reads 1 after the firmware went to sleep.
    pub const SLEEP_REQUEST: u64 = 0x1_0fb0;
}

/// A `ChannelRing`: the address of its state and of its messages.
pub const RING: u64 = 16;

/// A `ChannelState`: the read pointer, then the write pointer, each in its
/// own block.
pub mod state {
    pub const READ_PTR: u64 = 0x00;
    pub const WRITE_PTR: u64 = 0x20;
    pub const SIZE: u64 = 0x30;
    /// The firmware control channel's state is smaller.
    pub const FWCTL_WRITE_PTR: u64 = 0x10;
    pub const FWCTL_SIZE: u64 = 0x20;
}

/// The messages of the device control channel: a 32-bit type and 0x2c
/// bytes, as the driver asserts for G13.
pub mod device_control {
    pub const SIZE: u64 = 4 + 0x2c;
    pub const COUNT: u32 = 0x100;
    pub const GROW_TVB_ACK: u32 = 0x0e;
    pub const RECOVER_CHANNEL: u32 = 0x0f;
    pub const IDLE_POWER_OFF: u32 = 0x10;
    pub const DESTROY_CONTEXT: u32 = 0x18;
    pub const INITIALIZE: u32 = 0x1a;
    /// The 27 types of 13.5: 0 to 0x1a.
    pub const TYPES: u32 = 0x1b;
    /// What Apple's driver of 13.5 sends right after `Initialize` (card
    /// YC4, measured on the model: one message, after the model took
    /// `Initialize`). It is past the 27 types above. T2 has a message with
    /// no name one below this number for the firmware before 13.3, where
    /// `Initialize` is one lower too, and its client sends it with zeros
    /// and waits for nothing but the read pointer.
    pub const AFTER_INITIALIZE: u32 = 0x1f;
}

/// The messages of the event channel: a 32-bit type and 0x34 bytes, as
/// the driver asserts.
pub mod event {
    pub const SIZE: u64 = 4 + 0x34;
    pub const COUNT: u32 = 0x100;
}

/// The count of messages of each of the other rings (`channel.rs`).
pub const PIPE_COUNT: u32 = 0x100;
pub const FWCTL_COUNT: u32 = 0x100;
pub const FW_LOG_COUNT: u32 = 0x100;
pub const KTRACE_COUNT: u32 = 0x200;
pub const STATS_COUNT: u32 = 0x100;

/// A ring of the init data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ring {
    /// The kernel VA of its `ChannelState`.
    pub state: u64,
    /// The kernel VA of its first message.
    pub ring: u64,
    /// How many messages it holds.
    pub count: u32,
}

/// What the model takes from the init data.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InitData {
    /// The kernel VA the init message gave.
    pub address: u64,
    pub runtime_pointers: u64,
    pub globals: u64,
    pub fw_status: u64,
    /// The pipes to the firmware, by set: vertex, fragment, compute.
    pub pipes: Vec<[Ring; runtime::PIPES_PER_SET]>,
    pub device_control: Ring,
    pub event: Ring,
    pub fw_log: Ring,
    pub ktrace: Ring,
    pub stats: Ring,
    pub fwctl: Ring,
    pub buffer_mgr_ctl_gpu: u64,
    pub buffer_mgr_ctl_fw: u64,
}

/// Why the init data was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// An address of it does not map.
    Fault(&'static str, u64, Fault),
    /// A field has a value of another firmware or another UAT.
    Value(&'static str, String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Fault(what, va, fault) => write!(f, "{what} at {va:#x}: {fault}"),
            Refusal::Value(what, value) => write!(f, "{what} is {value}"),
        }
    }
}

fn ring(vm: &KernelVm, what: &'static str, at: u64, count: u32) -> Result<Ring, Refusal> {
    let fault = |fault| Refusal::Fault(what, at, fault);
    let state = vm.read_u64(at).map_err(fault)?;
    let ring = vm.read_u64(at + 8).map_err(fault)?;
    // Both must map: the first byte of the state and the whole first
    // message are enough to know the driver put them there.
    vm.translate(state)
        .map_err(|f| Refusal::Fault(what, state, f))?;
    vm.translate(ring)
        .map_err(|f| Refusal::Fault(what, ring, f))?;
    Ok(Ring { state, ring, count })
}

/// The init data at the kernel VA `address`, or why the model refuses it.
pub fn read(vm: &KernelVm, address: u64) -> Result<InitData, Refusal> {
    let fault = |what: &'static str, at: u64| move |f| Refusal::Fault(what, at, f);
    let mut ver = [0u16; 4];
    for (n, word) in ver.iter_mut().enumerate() {
        let at = address + init::VER_INFO + 2 * n as u64;
        *word = vm.read_u16(at).map_err(fault("the init data", at))?;
    }
    if ver != VER_INFO {
        return Err(Refusal::Value(
            "the version of the init data",
            format!("{ver:#x?}, not G13 at 13.5"),
        ));
    }
    let page_size = vm
        .read_u16(address + init::UAT_PAGE_SIZE)
        .map_err(fault("the init data", address))?;
    let mut bits = [0u8; 2];
    vm.read(address + init::UAT_PAGE_BITS, &mut bits)
        .map_err(fault("the init data", address))?;
    if (page_size, bits) != (super::uat::PAGE as u16, [14, 3]) {
        return Err(Refusal::Value(
            "the UAT of the init data",
            format!(
                "pages of {page_size:#x} with {} bits in {} levels",
                bits[0], bits[1]
            ),
        ));
    }
    let pointer = |what: &'static str, at: u64| -> Result<u64, Refusal> {
        let value = vm.read_u64(at).map_err(fault(what, at))?;
        vm.translate(value).map_err(fault(what, value))?;
        Ok(value)
    };
    let runtime_pointers = pointer("the runtime pointers", address + init::RUNTIME_POINTERS)?;
    let globals = pointer("the globals", address + init::GLOBALS)?;
    let fw_status = pointer("the firmware status", address + init::FW_STATUS)?;
    let rp = runtime_pointers;
    let mut pipes = Vec::with_capacity(runtime::PIPE_SETS);
    for set in 0..runtime::PIPE_SETS {
        let mut rings = [Ring::default(); runtime::PIPES_PER_SET];
        for (pipe, slot) in rings.iter_mut().enumerate() {
            let at = rp + runtime::PIPES + (set * runtime::PIPES_PER_SET + pipe) as u64 * RING;
            *slot = ring(vm, "a pipe channel", at, PIPE_COUNT)?;
        }
        pipes.push(rings);
    }
    Ok(InitData {
        address,
        runtime_pointers,
        globals,
        fw_status,
        pipes,
        device_control: ring(
            vm,
            "the device control channel",
            rp + runtime::DEVICE_CONTROL,
            device_control::COUNT,
        )?,
        event: ring(vm, "the event channel", rp + runtime::EVENT, event::COUNT)?,
        fw_log: ring(vm, "the firmware log", rp + runtime::FW_LOG, FW_LOG_COUNT)?,
        ktrace: ring(vm, "the trace channel", rp + runtime::KTRACE, KTRACE_COUNT)?,
        stats: ring(
            vm,
            "the statistics channel",
            rp + runtime::STATS,
            STATS_COUNT,
        )?,
        fwctl: ring(
            vm,
            "the firmware control channel",
            fw_status + fw_status::FWCTL,
            FWCTL_COUNT,
        )?,
        buffer_mgr_ctl_gpu: vm
            .read_u64(rp + runtime::BUFFER_MGR_CTL_GPU_ADDR)
            .map_err(fault("the runtime pointers", rp))?,
        buffer_mgr_ctl_fw: vm
            .read_u64(rp + runtime::BUFFER_MGR_CTL_FW_ADDR)
            .map_err(fault("the runtime pointers", rp))?,
    })
}
