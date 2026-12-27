//! The init data of the M1's GPU firmware (phase asahi GS1, GP-a step 3, GF6
//! and GF7, card GZ2): the table of offsets of G13 at 13.5 (GD2), written by
//! us, the one of 27.3.1 (card #3261, [`Version`]), and the reader of the
//! fields the model needs. The text below and the modules are of 13.5.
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

use super::jobs::{JOBS_13_5, JOBS_27_3, Jobs};
use super::queue::event_msg;
use super::uat::{Fault, KernelVm};

/// The four version words at the start of the init data of G13 at 13.5:
/// the driver writes them, and a model of another version refuses.
pub const VER_INFO: [u16; 4] = [0x6ba0, 0x1f28, 0x601, 0xb0];

/// The interfaces of the GPU firmware that the model speaks. The macOS
/// release of the boot set chooses one ([`Version::of_release`]). A snapshot
/// from before card #3261 names none: 13.5.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Version {
    #[default]
    V13_5,
    V27_3,
}

/// Where one interface has what the model reads of the init data, the
/// runtime pointers and the channels.
#[derive(Debug, PartialEq, Eq)]
pub struct Table {
    /// The number that the driver and the firmware each write into the
    /// handoff.
    pub magic: u64,
    /// The version words that the init data must have. `None` where the model
    /// does not know them: it takes any and says so.
    pub ver_info: Option<[u16; 4]>,
    /// The firmware status in the init data. At 13.5 it begins with the ring of
    /// the firmware control channel.
    pub fw_status: u64,
    pub halt_words: HaltWords,
    /// In the runtime pointers: the channels to the firmware, each
    /// `tx_size` bytes, the twelve pipes and then the device control. The
    /// address of the messages is at `tx_ring` of each.
    pub pipes: u64,
    pub tx_size: u64,
    pub tx_ring: u64,
    /// In the runtime pointers: the channels to the driver, a state and the
    /// messages each ([`RING`]).
    pub event: u64,
    pub fw_log: u64,
    pub ktrace: u64,
    pub stats: u64,
    /// The control pointers of the buffer manager, where they are known.
    pub buffer_mgr_ctl: Option<u64>,
    /// The type of `Initialize` and the size of an event.
    pub initialize: u32,
    pub event_size: u64,
    /// The type of `ChannelError`, and the kind of error that a refused job
    /// gives.
    pub channel_error: u32,
    pub aborted: u32,
    /// The size of a device control message.
    pub device_control_size: u64,
    pub destroy_context: DestroyContext,
    pub recover_channel: RecoverChannel,
    /// The pipe messages, the work queues and the jobs.
    pub jobs: &'static Jobs,
    /// The types of the driver's messages on the doorbell endpoint: a
    /// channel's doorbell, the doorbell of the pipes alone where the interface
    /// has one, the firmware control channel's and the halt, where they are
    /// known.
    pub tx_doorbell: u64,
    pub pipe_doorbell: Option<u64>,
    pub fwctl_doorbell: Option<u64>,
    pub halt: Option<u64>,
    pub sleep_request: SleepRequest,
}

/// The driver's request to sleep: a word that is 0 until the driver writes 1
/// before it sets the AP's power to idle for the system's sleep. The driver
/// panics when it still reads 1 after the firmware went to sleep.
#[derive(Debug, PartialEq, Eq)]
pub struct SleepRequest {
    /// Where the init data has the address of the word's structure.
    pub structure: u64,
    pub word: u64,
}

/// The words of the firmware status by which the firmware tells the driver that
/// it halted.
#[derive(Debug, PartialEq, Eq)]
pub struct HaltWords {
    /// The count of the halts, 64 bits.
    pub count: u64,
    /// Not 0 while the firmware is halted at the driver's request.
    pub requested: u64,
    /// Not 0 while the firmware is halted on a job, and the word by which the
    /// driver ends a halt, where they are known.
    pub job: Option<JobHalt>,
    /// The word of a stop in two stages, where the interface has it: see
    /// [`stage`].
    pub stage: Option<u64>,
}

/// The values of [`HaltWords::stage`]. The firmware stops before the recovery
/// of a queue, the driver lets it go on, the firmware stops a second time, and
/// the driver ends the stop.
pub mod stage {
    pub const RUNS: u32 = 0;
    pub const STOPPED: u32 = 1;
    pub const GO_ON: u32 = 2;
    pub const STOPPED_AGAIN: u32 = 3;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobHalt {
    pub halted: u64,
    pub resume: u64,
}

/// The device control message that takes a failed job off its queue.
#[derive(Debug, PartialEq, Eq)]
pub struct RecoverChannel {
    pub kind: u32,
    pub pipe: u64,
    pub queue: u64,
    pub value: u64,
}

/// The device control message that ends a GPU context.
#[derive(Debug, PartialEq, Eq)]
pub struct DestroyContext {
    pub kind: u32,
    /// The kernel VA of the `GpuContextData`, 0 for a cache flush.
    pub context: u64,
    /// Two bytes of which a 0xff makes the message a cache flush alone, where
    /// the interface has that meaning.
    pub flush: Option<u64>,
}

/// G13 at 13.5, from the sources above.
const G13_13_5: Table = Table {
    magic: super::uat::MAGIC,
    ver_info: Some(VER_INFO),
    fw_status: init::FW_STATUS,
    halt_words: HaltWords {
        count: fw_status::HALT_COUNT,
        requested: fw_status::HALTED,
        job: Some(JobHalt {
            halted: fw_status::HALTED,
            resume: fw_status::RESUME,
        }),
        stage: None,
    },
    pipes: runtime::PIPES,
    tx_size: RING,
    tx_ring: 8,
    event: runtime::EVENT,
    fw_log: runtime::FW_LOG,
    ktrace: runtime::KTRACE,
    stats: runtime::STATS,
    buffer_mgr_ctl: Some(runtime::BUFFER_MGR_CTL_GPU_ADDR),
    initialize: device_control::INITIALIZE,
    event_size: event::SIZE,
    channel_error: event_msg::CHANNEL_ERROR,
    aborted: event_msg::ABORTED,
    device_control_size: device_control::SIZE,
    destroy_context: DestroyContext {
        kind: device_control::DESTROY_CONTEXT,
        context: device_control_fields::DESTROY_GPU_CONTEXT,
        flush: Some(device_control_fields::DESTROY_CTX_0),
    },
    recover_channel: RecoverChannel {
        kind: device_control::RECOVER_CHANNEL,
        pipe: device_control_fields::RECOVER_PIPE,
        queue: device_control_fields::RECOVER_QUEUE,
        value: device_control_fields::RECOVER_VALUE,
    },
    jobs: &JOBS_13_5,
    tx_doorbell: super::MSG_TX_DOORBELL,
    pipe_doorbell: None,
    fwctl_doorbell: Some(super::MSG_FWCTL),
    halt: Some(super::MSG_HALT),
    sleep_request: SleepRequest {
        structure: init::GLOBALS,
        word: globals::SLEEP_REQUEST,
    },
};

/// G13 at 27.3.1. No public source: each value is mark TR, read from what
/// Apple's driver writes to this model in our own boots (card #3261). A
/// channel to the firmware has three state words, each named by a pointer of
/// its own and 0x10 apart, where 13.5 names the state once. The space
/// between the rings gives the size of a message.
const G13_27_3: Table = Table {
    // G1971, TR: the page table monitor of this release takes no other.
    magic: 0x4b1d_0000_0000_0003,
    ver_info: None,
    // Card #3581, TR: the model counts a halt there and the driver goes on.
    fw_status: 0xb0,
    halt_words: HaltWords {
        count: 0x4bf0,
        requested: 0x4c10,
        job: None,
        stage: Some(0x4c00),
    },
    pipes: 0x20,
    tx_size: 0x20,
    tx_ring: 0x18,
    event: 0x1c0,
    fw_log: 0x1d0,
    ktrace: 0x1e0,
    stats: 0x1f0,
    buffer_mgr_ctl: None,
    initialize: 0x15,
    event_size: 0x48,
    channel_error: 7,
    aborted: 1,
    device_control_size: 0x40,
    // Card #3526, TR: in the memory of three boots, one such message names a
    // context for each time that its queues went away and were made anew, and
    // none names a context that lives on. The bytes in front of the address
    // are 0xff in all of them, so they mean no cache flush.
    destroy_context: DestroyContext {
        kind: 0x13,
        context: 0x0c,
        flush: None,
    },
    recover_channel: RecoverChannel {
        // Card #3581, TR: the driver's answer to the error event.
        kind: 0x09,
        pipe: 0x04,
        queue: 0x08,
        value: 0x10,
    },
    jobs: &JOBS_27_3,
    tx_doorbell: 0x84,
    // The driver rings it after a pipe message, with the number of the pipe.
    pipe_doorbell: Some(0x83),
    fwctl_doorbell: None,
    // One past that of 13.5, as the pipes have a doorbell of their own.
    halt: Some(0x86),
    // Card #3578, TR: the one status word that goes from 0 to 1 at the sleep,
    // and with it cleared the driver goes on.
    sleep_request: SleepRequest {
        structure: 0xa8,
        word: 0x08,
    },
};

impl Version {
    pub fn table(self) -> &'static Table {
        match self {
            Version::V13_5 => &G13_13_5,
            Version::V27_3 => &G13_27_3,
        }
    }

    /// The interface of the macOS release `release`, where the model has it.
    pub fn of_release(release: &str) -> Option<Version> {
        match release {
            "13.5" => Some(Version::V13_5),
            "27.3.1" => Some(Version::V27_3),
            _ => None,
        }
    }
}

impl Table {
    /// The device control channel, after the pipes.
    pub fn device_control(&self) -> u64 {
        self.pipes + (runtime::PIPE_SETS * runtime::PIPES_PER_SET) as u64 * self.tx_size
    }
}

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
    /// Right after the first one.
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
    /// it lies in `unk_10e54` of T2 and GW1. Measured on the model
    /// ([`super::SleepRequest`]).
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
    #[serde(default)]
    pub version: Version,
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
    /// Empty where the interface has none.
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

/// A channel to the firmware at `at` of the runtime pointers. Where the
/// interface names the three words of the state apart, they must lie as the
/// model reads them: the firmware's read pointer, a word that the model does
/// not know, and the driver's write pointer.
fn tx(
    vm: &KernelVm,
    table: &Table,
    what: &'static str,
    at: u64,
    count: u32,
) -> Result<Ring, Refusal> {
    let fault = |fault| Refusal::Fault(what, at, fault);
    let mut fields = [0u64; 2];
    for (field, offset) in fields.iter_mut().zip([0, table.tx_ring]) {
        *field = vm.read_u64(at + offset).map_err(fault)?;
        vm.translate(*field)
            .map_err(|f| Refusal::Fault(what, *field, f))?;
    }
    let [state, ring] = fields;
    for word in 1..table.tx_ring / 8 {
        let pointer = vm.read_u64(at + word * 8).map_err(fault)?;
        if pointer != state.wrapping_add(word * 0x10) {
            return Err(Refusal::Value(
                what,
                format!(
                    "a channel whose state word {word} is not {:#x} after the first",
                    word * 0x10
                ),
            ));
        }
    }
    Ok(Ring { state, ring, count })
}

/// The init data of the interface `version` at the kernel VA `address`, or
/// why the model refuses it.
pub fn read(vm: &KernelVm, address: u64, version: Version) -> Result<InitData, Refusal> {
    let fault = |what: &'static str, at: u64| move |f| Refusal::Fault(what, at, f);
    let mut ver = [0u16; 4];
    for (n, word) in ver.iter_mut().enumerate() {
        let at = address + init::VER_INFO + 2 * n as u64;
        *word = vm.read_u16(at).map_err(fault("the init data", at))?;
    }
    let table = version.table();
    if table.ver_info.is_some_and(|known| known != ver) {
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
    let fw_status = pointer("the firmware status", address + table.fw_status)?;
    let rp = runtime_pointers;
    let mut pipes = Vec::with_capacity(runtime::PIPE_SETS);
    for set in 0..runtime::PIPE_SETS {
        let mut rings = [Ring::default(); runtime::PIPES_PER_SET];
        for (pipe, slot) in rings.iter_mut().enumerate() {
            let n = (set * runtime::PIPES_PER_SET + pipe) as u64;
            let at = rp + table.pipes + n * table.tx_size;
            *slot = tx(vm, table, "a pipe channel", at, PIPE_COUNT)?;
        }
        pipes.push(rings);
    }
    let control = |offset: u64| match table.buffer_mgr_ctl {
        Some(at) => vm
            .read_u64(rp + at + offset)
            .map_err(fault("the runtime pointers", rp)),
        None => Ok(0),
    };
    Ok(InitData {
        address,
        version,
        runtime_pointers,
        globals,
        fw_status,
        pipes,
        device_control: tx(
            vm,
            table,
            "the device control channel",
            rp + table.device_control(),
            device_control::COUNT,
        )?,
        event: ring(vm, "the event channel", rp + table.event, event::COUNT)?,
        fw_log: ring(vm, "the firmware log", rp + table.fw_log, FW_LOG_COUNT)?,
        ktrace: ring(vm, "the trace channel", rp + table.ktrace, KTRACE_COUNT)?,
        stats: ring(vm, "the statistics channel", rp + table.stats, STATS_COUNT)?,
        fwctl: match table.fwctl_doorbell {
            Some(_) => ring(
                vm,
                "the firmware control channel",
                fw_status + fw_status::FWCTL,
                FWCTL_COUNT,
            )?,
            None => Ring::default(),
        },
        buffer_mgr_ctl_gpu: control(0)?,
        buffer_mgr_ctl_fw: control(8)?,
    })
}
