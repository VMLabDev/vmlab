//! IOMFB, the DCP's framebuffer service on RTKit endpoint `0x37` (phase
//! asahi, card Z25, I5 and I6 steps 1 to 3 of `DESIGN.md`): the shared
//! memory, the six contexts and the nesting of calls, the table of 13.5,
//! the boot that Linux's `apple-dcp` holds with the firmware, and the
//! modes of a display of ours, sent in the `0xd3` format (`dict.rs`).
//!
//! Sources: W5 at `asahi-7.3.4-2`, `drivers/gpu/drm/apple/iomfb.c` (the
//! message fields, `SET_SHMEM`, `INITIALIZED`, the contexts and where each
//! one's packets sit in the shared memory, the packet header with its
//! reversed tag, the alignment of 64 bytes, the depth of 8),
//! `iomfb_v13_3.c` (the tags of 13.5 and the callbacks the driver
//! handles), `iomfb_template.c` and `iomfb_template.h` (the order of the
//! boot, `boot_1` to `boot_done`, `dcp_started` to `res_is_main_display`,
//! the chunked transfer of `D126` to `D128`, the layouts of the requests
//! and answers), `iomfb.h` and `parser.c` (the keys of `TimingElements`,
//! `ColorModes` and `DisplayAttributes`). Read for facts under D3, nothing
//! copied. Where the driver does not say what the firmware answers, the
//! answer below is ours (mark D).
//!
//! The transport. The AP gives the DCP 1 MiB of memory with `SET_SHMEM`
//! and the DCP answers `INITIALIZED`. Every later message names a context,
//! an offset and a length. The AP writes its calls at the start of the
//! memory (contexts callback and command) or at +0x8000 (the out-of-band
//! pair) or, from inside its completion of an asynchronous message, at
//! +0x20000 (context 1), or, with a command open on both pairs, at +0x10000
//! (context 10), and reads what the DCP writes at its channel's offset: the
//! callbacks at +0x60000 (+0x68000 out of band), an asynchronous message
//! at +0x40000 (+0x48000). A packet is a header (the tag with its bytes
//! reversed, the input's length, the output's length), the input, then
//! room for the output; the next packet of a channel starts at the end of
//! the last one, aligned to 64 bytes. A call is answered by an ack on its
//! context, which names no offset and no length ([`ack`]): the AP knows
//! which call it is, the innermost one, and reads the output where it
//! wrote the call, after the input. That holds for a call that the AP made
//! inside a callback, in the callback context, too: its packet is in the
//! AP's region (`dcp_tx_offset`), not in the callback region. Linux aligns
//! its packets to 64 bytes and the 13.5 driver packs them; the model
//! takes a call wherever the message says it is.
//! Calls nest: inside a call the DCP may call back, and inside a callback
//! the AP may call, up to a depth of 8.
//!
//! The boot of 13.5 (I6). The AP calls `A401` start_signal. Inside it the
//! model calls back `D120` boot_1, inside which the AP calls `A373`,
//! `A445`, `A029`, `A466`, `A000` and `A463` before it acks `D120`. Then,
//! still inside `A401`, the model sends `DisplayAttributes` and
//! `TimingElements` through `D126`, `D127` and `D128`, and acks `A401`: the
//! modes have to arrive before the AP asks `A411`, whose answer makes the
//! driver count the connector connected when it has a mode. Linux prints
//! "DCP booted" at the ack of `A401`, calls `A426`, `A449`, `A456` and
//! `A411`, and the model answers 0 to the last: an external display.
//!
//! The model answers every call of the table, with zeros where nothing
//! else is said; a call outside the table too, with a warning.
//!
//! The whole table (phase macos-m1, card YC1 of MC16). `table.rs` holds
//! every call and callback that T2 names at 13.5, 53 and 74, each with its
//! name and its lengths. The log names every call by it, and a call whose
//! lengths are not the table's is logged, once for each tag, and answered
//! all the same. The model's own table above (`V13_5`) is the calls it has
//! an answer for, each of them in the whole table under the same tag. A
//! call that the whole table names and the model has no answer for gets
//! zeros and one warning with its name. The getters that Apple's driver
//! may read the display back with answer from the mode: `A442`, `A443`,
//! `A444` and `A414` its size, `A413` its power (0 with no display
//! connected, card #2828). `A419` returns 2 with the
//! table as it came, and `A410` returns 0, as T2's experiment sees them on
//! an external display.
//!
//! The mode set and the swaps of 13.5 (card Z26, I6 steps 4 and 5, I13).
//! `A412` names a timing mode of ours (`MODES`): the display takes its
//! size. `A407` answers a swap ID of the model's, and `A408` names up to
//! four surfaces, their bus addresses in `disp0_dart`, and a background
//! colour (`scanout.rs`). The model keeps the scene the swaps leave, which
//! the machine's display composes from guest memory on each frame
//! ([`Iomfb::scanout`]); until the first swap there is no scene, and the
//! display shows the boot framebuffer that the boot stage put in the video
//! record (I13). Each accepted swap is completed by `D589` on the
//! asynchronous context at a vertical blank of the mode, which completes
//! all the swaps before it, one after the other (G510): the
//! machine's clock drives [`Iomfb::tick`], and the blanks fall on the
//! multiples of the mode's frame time. The scene, the mode, the swaps
//! still owed a `D589` and the next blank are in the snapshot.
//!
//! Power and teardown (card Z27, I7). DPMS off is the driver's
//! `iomfb_poweroff`: a swap that clears every surface, `A467`
//! abort_swaps_dcp, `A457` last_client_close and `A472` set_power_state
//! with 0. DPMS on is `iomfb_poweron`: `A410` set_display_device, `A441`
//! set_parameter_dcp and `A472` with 1. An unbind of `apple-drm` powers
//! off the same way, and `iomfb_shutdown` sends `A472` with 0 once more.
//! The model keeps the power of the last `A472`: while it is off the
//! display shows black at the mode's size (mark D: no signal), and the
//! scene comes back as it was when it is on again. `A467` drops the swaps
//! still owed a `D589` (mark D: the driver waits for none of them). A
//! client of Apple's driver that closes sends `A468` remove_gain_maps
//! between `A467` and `A457` (card #2828): the scene stays. The
//! power, the mode and the scene are the display's and outlive the
//! conversation: when RTKit loses its context, as at the `HELLO` that a
//! driver bound again gets ([`Iomfb::forget_conversation`]), the calls in
//! progress, the swaps owed and the shared memory go, and the next
//! `SET_SHMEM` starts a new conversation on the same display.
//!
//! What the DCP says without a message (phase macos-m1, card #2997, stop
//! G220). Behind the channels, at +0x80000 of the shared memory ([`SHARED`]),
//! the firmware keeps two words that the driver reads by itself: whether the
//! display takes swaps, and the ID of the last swap it completed. A trace of
//! a real DCP under m1n1's hypervisor has them: the first is 1 from the ack
//! of `A401` on, before any `A472`, and the second has the ID of a swap when
//! its `D589` arrives. T2's tracer (`hv/trace_dcp.py`) watches the same place
//! and gives it no meaning, and no open driver reads it. With zeros there the
//! 13.5 driver answers every wait for a swap with "no power", and the window
//! server stops after its third swap.
//!
//! The fence of a swap (phase macos-m1, card #3178). The 13.5 driver can
//! submit a swap while the GPU still draws its surface, and says so in the
//! request ([`scanout::waits`]). When the GPU is done it calls
//! `A460` io_fence_notify (the name and the types are T2's) with the ID of
//! the swap first (mark TR, a trace). The swap goes on the display at that
//! call and not before it, and the swaps behind it wait, so that they come
//! in their order. Only a swap on the display is owed a `D589`. A swap that
//! stayed owed and got its `D589` too early made that driver end the fence of
//! the next one while the GPU still drew it (card #3182), so nothing of a
//! waiting swap is answered. A swap waits as long as the GPU ends jobs, for
//! 30 s at most, and one that is given up leaves the last finished picture on
//! the display (card #3573, [`scanout::FENCE_TOTAL_NS`]). Linux gives no times,
//! and its swaps are on the display at `A408`. The 13.5 desktop does so for
//! each window, with vsync and without it. Without it, it draws all these swaps
//! in one surface, which is on the display already: a picture can still be torn
//! there, as on a real display. A request of 27.3.1 names the surfaces that are
//! drawn, and its call is `A520` (card #3546, mark TR).
//!
//! The colour matrix (card Z30, I7). `A422` set_matrix carries the CTM of
//! a DRM commit that changes it, or the identity, before that commit's
//! swap. The display applies the last one to the blended frame
//! (`scanout::apply_matrix`), and keeps it, as it keeps its mode, over a
//! new conversation and in the snapshot.
//!
//! The callbacks a firmware leads with (phase macos-m1, card YC2 of MC16,
//! YD4 groups a, b, c and h). The model can make 31 more callbacks: the
//! services (`D108` to `D113`, `D100`, `D206`, `D207`), the boot and the
//! power (`D000` to `D002`, `D121`, `D122`, `D574`, `D577`), what a
//! firmware publishes (`D552`, `D561`, `D563`, `D565`, `D567`, `D102`,
//! `D104`, `D107`, `D413` to `D415`, `D404`, `D406`, `D300`) and hotplug
//! (`D576`). The machine names which and in what order
//! ([`Iomfb::leading_with`]), and with no list the model makes the five
//! above with the packets it always had. `lead.rs` has the list, the
//! packets and when each is made.
//!
//! A DCP with no display (phase macos-m1, card YC3 of MC16, YD7): the
//! second coprocessor of the T8103, `dcpext`, whose display `dispext0` is
//! a type C port with nothing in it ([`Iomfb::without_display`]). It is
//! the same model with one fact changed, and every difference is ours
//! (mark D), because no text records a real firmware with no display: the
//! boot is `D120` alone, with no dictionary of modes and no hotplug; `A412`
//! names no mode and returns 1; a swap request is refused with status 1,
//! keeps no scene and owes no `D589`; and the display shows nothing.
//! Linux's driver counts a connector connected from its modes, so it finds
//! this one disconnected (`res_is_main_display`).

pub mod dict;
pub mod elements;
pub mod lead;
pub mod scanout;
mod screen;
pub mod table;

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::apple::rtkit::{Dma, Rtkit};
pub use elements::IMAGE_SIZE_CM;
use lead::Lead;
use scanout::{Scene, Swap};
pub use screen::{Reading, Scanout};

/// The endpoint of IOMFB.
pub const ENDPOINT: u8 = 0x37;

/// The size of the shared memory.
pub const SHMEM_SIZE: u64 = 0x10_0000;

/// Where the DCP keeps the two words that the driver reads without a
/// message ([`Iomfb::share`]): behind the last channel's room.
pub const SHARED: u64 = 0x8_0000;

/// The coprocessor reads guest memory at a bus address: `false` when
/// nothing is there.
pub type DmaRead = Arc<dyn Fn(u64, &mut [u8]) -> bool + Send + Sync>;

/// The type of an endpoint message, in bits 3 to 0.
pub const TYPE_SET_SHMEM: u64 = 0;
pub const TYPE_INITIALIZED: u64 = 1;
/// Where `INITIALIZED` has the checksum of the interface, 32 bits (stop
/// G1650, card #3267, mark TR). The driver of 13.5 reads nothing there.
pub const CHECKSUM_SHIFT: u32 = 16;
pub const TYPE_MSG: u64 = 2;
/// A message to the AP as a log line may show it: without the checksum of the
/// interface, which is a value of the user's (card #3267).
pub fn loggable(ep: u8, msg: u64) -> u64 {
    if ep == ENDPOINT && msg & 0xf == TYPE_INITIALIZED {
        TYPE_INITIALIZED
    } else {
        msg
    }
}
/// The flag of `SET_SHMEM` in bits 7 to 4.
pub const SHMEM_FLAG: u64 = 4;
/// The ack bit of a message.
pub const MSG_ACK: u64 = 1 << 6;

/// The contexts. No open text has context 1: the 13.5 driver calls `A500`
/// on it from inside its completion of a `D589`, a callback of the
/// asynchronous context, as it calls on context 0 from inside a callback of
/// context 0 (stop G165, card #2973, mark TR).
pub const CONTEXT_CB: u8 = 0;
pub const CONTEXT_ASYNC_CB: u8 = 1;
pub const CONTEXT_CMD: u8 = 2;
pub const CONTEXT_ASYNC: u8 = 3;
pub const CONTEXT_OOBCB: u8 = 4;
pub const CONTEXT_OOBCMD: u8 = 6;
pub const CONTEXT_OOBASYNC: u8 = 7;
/// No open text has this context either. The 13.5 driver takes it for a
/// command while two others of its threads wait for theirs, on contexts 2 and
/// 6 (stop G1162, card #3182). Its place is the next step of 0x8000 after
/// those two and below context 1: in a trace the packet there had the length
/// of its message (mark TR).
pub const CONTEXT_CMD_3: u8 = 10;

/// The deepest nesting of calls and callbacks.
pub const MAX_DEPTH: usize = 8;
/// The alignment of a packet.
pub const ALIGN: u64 = 0x40;
/// The size of a packet header.
pub const HEADER: u64 = 12;
/// The size of a chunk of `D127`.
pub const CHUNK: usize = 0x1000;
/// The size of the key of `D128`.
pub const KEY: usize = 0x40;
/// The size of the gamma table that `A419` carries in and out, with its
/// return after it (T2).
pub const GAMMA_TABLE: usize = 0xc0c;
/// What `A419` returns on T2's real firmware, for a panel and for an
/// external display alike: T2's experiment asserts it and gives it no name.
pub const GAMMA_TABLE_RET: u32 = 2;

/// `bytes` into `output` at `at`, as far as the output the AP gave room
/// for reaches.
fn put(output: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(room) = output.get_mut(at..) {
        let n = room.len().min(bytes.len());
        room[..n].copy_from_slice(&bytes[..n]);
    }
}

/// Where the AP writes a packet of `context`.
pub fn tx_offset(context: u8) -> Option<u64> {
    match context {
        CONTEXT_CB | CONTEXT_CMD => Some(0),
        CONTEXT_OOBCB | CONTEXT_OOBCMD => Some(0x8000),
        CONTEXT_CMD_3 => Some(0x10000),
        // The one place of 0x20000 bytes that no other context has. The
        // lengths of a packet have to be those of its message
        // ([`Iomfb::call`]), so another place would be refused.
        CONTEXT_ASYNC_CB => Some(0x20000),
        _ => None,
    }
}

/// Where the AP reads a packet of `context`.
pub fn channel_offset(context: u8) -> Option<u64> {
    match context {
        CONTEXT_ASYNC => Some(0x40000),
        CONTEXT_OOBASYNC => Some(0x48000),
        CONTEXT_CB => Some(0x60000),
        CONTEXT_OOBCB => Some(0x68000),
        _ => tx_offset(context),
    }
}

/// A message of a call or an ack.
pub fn msg(context: u8, length: u32, offset: u16, ack: bool) -> u64 {
    TYPE_MSG
        | (u64::from(context) << 8)
        | (u64::from(offset) << 16)
        | (u64::from(length) << 32)
        | if ack { MSG_ACK } else { 0 }
}

/// The ack of a call or a callback of `context`. It names no offset and no
/// length: m1n1 acks so and asserts a length of 0 in every ack it traces
/// (T2, `fw/dcp/dcpep.py` and `hv/trace_dcp.py`), Linux acks so
/// (`dcpep_ack`), and the 13.5 driver takes the bits above the context of
/// an ack of the DCP for the status of its call, which fails on any that
/// is set (card #2812, stop D8; a trace: the code of the failure was the
/// offset and the length that the model put there, mark TR).
pub fn ack(context: u8) -> u64 {
    msg(context, 0, 0, true)
}

/// `SET_SHMEM` with the bus address of the memory.
pub fn set_shmem(iova: u64) -> u64 {
    TYPE_SET_SHMEM | (SHMEM_FLAG << 4) | (iova << 16)
}

/// `x` rounded up to [`ALIGN`].
pub fn align(x: u64) -> u64 {
    x.div_ceil(ALIGN) * ALIGN
}

/// The tag of a packet header from the tag as written: its bytes reversed.
pub fn wire_tag(tag: &str) -> [u8; 4] {
    let b = tag.as_bytes();
    [b[3], b[2], b[1], b[0]]
}

/// The tag as written from a packet header.
pub fn tag_of(wire: [u8; 4]) -> String {
    wire.iter().rev().map(|b| char::from(*b)).collect()
}

/// The calls of the AP that the model knows (the names are the driver's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    LateInitSignal,
    SetupVideoLimits,
    PmuServiceMatched,
    BacklightServiceMatched,
    SetCreateDfb,
    ViSetTemperatureHint,
    StartSignal,
    SwapStart,
    SwapSubmit,
    SetDisplayDevice,
    IsMainDisplay,
    SetDigitalOutMode,
    SetMatrix,
    GetColorRemapMode,
    SetParameterDcp,
    CreateDefaultFb,
    EnableDisableVideoPowerSavings,
    FirstClientOpen,
    LastClientClose,
    SetDisplayRefreshProperties,
    FlushSupportsPower,
    AbortSwapsDcp,
    RemoveGainMaps,
    SetPowerState,
    /// `A460`, `A520` of 27.3.1 (cards #3178, #3546): the GPU has drawn the
    /// surface of a swap.
    IoFenceNotify,
    /// The getters that Linux does not call (card YC1 of macos-m1).
    GetDfbInfo,
    GetDfbCompressionInfo,
    GetSystemType,
    GetDigitalOutState,
    GetDisplayArea,
    GetGammaTable,
    DisplayWidth,
    DisplayHeight,
    GetDisplaySize,
    IsKeepOnScreen,
    /// `A500`, `A550` of 27.3.1 (card #3578): the driver makes it before it
    /// puts the DCP to idle. No open text has it, so the name is ours, and it
    /// is not in `table.rs`.
    BeforeIdle,
}

/// The callbacks the model makes: the five of cards Z25 and Z26, and the
/// ones a firmware leads with (card YC2 of macos-m1, `lead.rs`). The names
/// are T2's, and `Boot1` the driver's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callback {
    Boot1,
    PropStart,
    PropChunk,
    PropEnd,
    SwapComplete,
    DidBootSignal,
    DidPowerOnSignal,
    WillPowerOffSignal,
    MatchPmuService,
    SetNumberProperty,
    SetBooleanProperty,
    RemoveProperty,
    CreateProviderService,
    CreateProductService,
    CreatePmuService,
    CreateIomfbService,
    CreateBacklightService,
    CreateNvramService,
    IsDarkBoot,
    IsWakingFromHibernate,
    MatchPmuService2,
    MatchBacklightService,
    PrPublish,
    SrSetUintProp,
    SetFxProp,
    SrSetPropertyDict,
    SrSetPropertyInt,
    SrSetPropertyBool,
    /// `D552`, the first of T2's two `setProperty_dict`.
    SetPropertyDict0,
    SetPropertyDict,
    SetPropertyInt,
    SetPropertyBool,
    SetPropertyStr,
    PowerUpDart,
    HotPlug,
    PowerstateNotify,
}

/// One version of the firmware interface (I3): its tags, its lengths and the
/// places of the fields that the model reads and writes.
pub struct Table {
    pub version: &'static str,
    pub calls: &'static [(&'static str, Call)],
    pub callbacks: &'static [(&'static str, Callback)],
    /// Every method whose lengths are known, in the order of the tags.
    pub methods: &'static [table::Method],
    pub layout: &'static scanout::Layout,
    /// The AP compares a checksum of the interface with its own, and stops
    /// the guest on a difference (card #3267): a machine without the value
    /// has no display.
    pub checksum: bool,
}

/// The versions the model speaks, by the release of the boot set.
pub const TABLES: [&Table; 2] = [&V13_5, &V27_3_1];

/// The table of a release of macOS; an unknown one is an error that names it
/// (card #3267).
pub fn table_of(release: &str) -> Result<&'static Table, String> {
    TABLES
        .into_iter()
        .find(|table| table.version == release)
        .ok_or_else(|| {
            format!(
                "the display coprocessor's model does not speak the interface of macOS {release}: it has {}",
                TABLES.map(|table| table.version).join(" and ")
            )
        })
}

impl Table {
    /// The call of a tag.
    pub fn call(&self, tag: &str) -> Option<Call> {
        self.calls.iter().find(|(t, _)| *t == tag).map(|(_, c)| *c)
    }

    /// The tag of a call.
    pub fn call_tag(&self, call: Call) -> &'static str {
        self.calls
            .iter()
            .find(|(_, c)| *c == call)
            .map(|(t, _)| *t)
            .expect("every call has a tag")
    }

    /// The callback of a tag.
    pub fn callback(&self, tag: &str) -> Option<Callback> {
        self.callbacks
            .iter()
            .find(|(t, _)| *t == tag)
            .map(|(_, c)| *c)
    }

    /// The tag of a callback.
    pub fn callback_tag(&self, callback: Callback) -> &'static str {
        self.callbacks
            .iter()
            .find(|(_, c)| *c == callback)
            .map(|(t, _)| *t)
            .expect("every callback has a tag")
    }

    /// Whether the interface has `callback`.
    pub fn has(&self, callback: Callback) -> bool {
        self.callbacks.iter().any(|(_, c)| *c == callback)
    }

    /// The method of a tag.
    pub fn method(&self, tag: &str) -> Option<&'static table::Method> {
        self.methods
            .binary_search_by(|method| method.tag.cmp(tag))
            .ok()
            .map(|at| &self.methods[at])
    }

    /// The name of a tag, for a log line: `?` outside the table.
    pub fn name(&self, tag: &str) -> &'static str {
        self.method(tag).map_or("?", |method| method.name)
    }
}

/// The table of 13.5 (U5): the driver's `iomfb_v13_3.c`, which it uses for
/// `apple,firmware-compat = 13.5.0`.
pub const V13_5: Table = Table {
    version: "13.5",
    calls: &[
        ("A000", Call::LateInitSignal),
        ("A029", Call::SetupVideoLimits),
        ("A037", Call::GetDfbInfo),
        ("A038", Call::GetDfbCompressionInfo),
        ("A131", Call::PmuServiceMatched),
        ("A132", Call::BacklightServiceMatched),
        ("A353", Call::GetSystemType),
        ("A373", Call::SetCreateDfb),
        ("A374", Call::ViSetTemperatureHint),
        ("A401", Call::StartSignal),
        ("A407", Call::SwapStart),
        ("A408", Call::SwapSubmit),
        ("A410", Call::SetDisplayDevice),
        ("A411", Call::IsMainDisplay),
        ("A412", Call::SetDigitalOutMode),
        ("A413", Call::GetDigitalOutState),
        ("A414", Call::GetDisplayArea),
        ("A419", Call::GetGammaTable),
        ("A422", Call::SetMatrix),
        ("A426", Call::GetColorRemapMode),
        ("A441", Call::SetParameterDcp),
        ("A442", Call::DisplayWidth),
        ("A443", Call::DisplayHeight),
        ("A444", Call::GetDisplaySize),
        ("A445", Call::CreateDefaultFb),
        ("A449", Call::EnableDisableVideoPowerSavings),
        ("A456", Call::FirstClientOpen),
        ("A457", Call::LastClientClose),
        ("A460", Call::IoFenceNotify),
        ("A463", Call::SetDisplayRefreshProperties),
        ("A466", Call::FlushSupportsPower),
        ("A467", Call::AbortSwapsDcp),
        ("A468", Call::RemoveGainMaps),
        ("A472", Call::SetPowerState),
        ("A473", Call::IsKeepOnScreen),
        ("A500", Call::BeforeIdle),
    ],
    callbacks: &[
        ("D000", Callback::DidBootSignal),
        ("D001", Callback::DidPowerOnSignal),
        ("D002", Callback::WillPowerOffSignal),
        ("D100", Callback::MatchPmuService),
        ("D102", Callback::SetNumberProperty),
        ("D104", Callback::SetBooleanProperty),
        ("D107", Callback::RemoveProperty),
        ("D108", Callback::CreateProviderService),
        ("D109", Callback::CreateProductService),
        ("D110", Callback::CreatePmuService),
        ("D111", Callback::CreateIomfbService),
        ("D112", Callback::CreateBacklightService),
        ("D113", Callback::CreateNvramService),
        ("D120", Callback::Boot1),
        ("D121", Callback::IsDarkBoot),
        ("D122", Callback::IsWakingFromHibernate),
        ("D126", Callback::PropStart),
        ("D127", Callback::PropChunk),
        ("D128", Callback::PropEnd),
        ("D206", Callback::MatchPmuService2),
        ("D207", Callback::MatchBacklightService),
        ("D300", Callback::PrPublish),
        ("D404", Callback::SrSetUintProp),
        ("D406", Callback::SetFxProp),
        ("D413", Callback::SrSetPropertyDict),
        ("D414", Callback::SrSetPropertyInt),
        ("D415", Callback::SrSetPropertyBool),
        ("D552", Callback::SetPropertyDict0),
        ("D561", Callback::SetPropertyDict),
        ("D563", Callback::SetPropertyInt),
        ("D565", Callback::SetPropertyBool),
        ("D567", Callback::SetPropertyStr),
        ("D574", Callback::PowerUpDart),
        ("D576", Callback::HotPlug),
        ("D577", Callback::PowerstateNotify),
        ("D589", Callback::SwapComplete),
    ],
    methods: &table::METHODS,
    layout: &scanout::L13_5,
    checksum: false,
};

/// The table of 27.3.1 (card #3267): what our boots have shown, up to the first
/// frame of a guest with a RAM disk root (mark TR, stops G1650 to G1652).
pub const V27_3_1: Table = Table {
    version: "27.3.1",
    calls: &[
        ("A000", Call::LateInitSignal),
        ("A027", Call::SetupVideoLimits),
        ("A136", Call::PmuServiceMatched),
        ("A390", Call::SetCreateDfb),
        ("A451", Call::StartSignal),
        ("A456", Call::SwapStart),
        ("A457", Call::SwapSubmit),
        ("A461", Call::SetDisplayDevice),
        ("A462", Call::IsMainDisplay),
        ("A463", Call::SetDigitalOutMode),
        ("A464", Call::GetDigitalOutState),
        ("A503", Call::GetDisplaySize),
        ("A504", Call::CreateDefaultFb),
        ("A516", Call::FirstClientOpen),
        ("A517", Call::LastClientClose),
        ("A520", Call::IoFenceNotify),
        ("A526", Call::SetDisplayRefreshProperties),
        ("A529", Call::FlushSupportsPower),
        ("A531", Call::AbortSwapsDcp),
        ("A532", Call::RemoveGainMaps),
        ("A535", Call::SetPowerState),
        ("A536", Call::IsKeepOnScreen),
        // Card #3578, TR: the driver makes it right before it puts the DCP to
        // idle, as 13.5 makes `A500`.
        ("A550", Call::BeforeIdle),
    ],
    callbacks: &[
        ("D100", Callback::MatchPmuService),
        ("D102", Callback::SetNumberProperty),
        ("D104", Callback::SetBooleanProperty),
        ("D106", Callback::RemoveProperty),
        ("D107", Callback::CreateProviderService),
        ("D108", Callback::CreateProductService),
        ("D109", Callback::CreatePmuService),
        ("D110", Callback::CreateIomfbService),
        ("D111", Callback::CreateBacklightService),
        ("D112", Callback::CreateNvramService),
        ("D120", Callback::Boot1),
        ("D121", Callback::IsDarkBoot),
        ("D122", Callback::IsWakingFromHibernate),
        ("D126", Callback::PropStart),
        ("D127", Callback::PropChunk),
        ("D128", Callback::PropEnd),
        ("D206", Callback::MatchPmuService2),
        ("D207", Callback::MatchBacklightService),
        ("D300", Callback::PrPublish),
        ("D404", Callback::SrSetUintProp),
        ("D406", Callback::SetFxProp),
        ("D413", Callback::SrSetPropertyDict),
        ("D414", Callback::SrSetPropertyInt),
        ("D415", Callback::SrSetPropertyBool),
        ("D552", Callback::SetPropertyDict0),
        ("D561", Callback::SetPropertyDict),
        ("D563", Callback::SetPropertyInt),
        ("D565", Callback::SetPropertyBool),
        ("D567", Callback::SetPropertyStr),
        ("D572", Callback::PowerUpDart),
        ("D575", Callback::HotPlug),
        ("D576", Callback::PowerstateNotify),
        ("D594", Callback::SwapComplete),
    ],
    methods: &table::METHODS_27_3_1,
    layout: &scanout::L27_3_1,
    checksum: true,
};

/// One axis of a mode's timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Axis {
    pub active: u32,
    pub front_porch: u32,
    pub sync_width: u32,
    pub total: u32,
}

/// A mode of the display of ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    /// The timing mode ID that `A412` names.
    pub id: u32,
    pub horizontal: Axis,
    pub vertical: Axis,
    /// The refresh rate in Hz.
    pub refresh: u32,
    pub preferred: bool,
    pub score: i64,
    /// The standard that the timings are of.
    pub standard: Standard,
}

/// The standard of a mode's timings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standard {
    /// VESA DMT.
    Vesa,
    /// CTA-861, once CEA-861.
    Cea,
}

/// The ID of the one colour mode of each mode: RGB of 8 bits, SDR, full
/// range.
pub const COLOR_MODE: u32 = 1;

const fn axis(active: u32, front_porch: u32, sync_width: u32, total: u32) -> Axis {
    Axis {
        active,
        front_porch,
        sync_width,
        total,
    }
}

/// The modes of the display of ours (mark D): the boot framebuffer's
/// 1024x768, preferred, and two more, each at 60 Hz with the timings of
/// VESA DMT (1024x768) and CEA-861 (1280x720, 1920x1080).
pub const MODES: [Mode; 3] = [
    Mode {
        id: 1,
        horizontal: axis(1024, 24, 136, 1344),
        vertical: axis(768, 3, 6, 806),
        refresh: 60,
        preferred: true,
        score: 300,
        standard: Standard::Vesa,
    },
    Mode {
        id: 2,
        horizontal: axis(1280, 110, 40, 1650),
        vertical: axis(720, 5, 5, 750),
        refresh: 60,
        preferred: false,
        score: 200,
        standard: Standard::Cea,
    },
    Mode {
        id: 3,
        horizontal: axis(1920, 88, 44, 2200),
        vertical: axis(1080, 4, 5, 1125),
        refresh: 60,
        preferred: false,
        score: 100,
        standard: Standard::Cea,
    },
];

impl Mode {
    /// The time of one frame, in nanoseconds.
    pub fn frame_ns(&self) -> u64 {
        1_000_000_000 / u64::from(self.refresh.max(1))
    }

    /// Whether the sync pulses are positive. DMT's 1024x768 at 60 Hz has
    /// both negative, CTA-861's 1280x720 and 1920x1080 both positive.
    pub fn positive_syncs(&self) -> bool {
        self.standard == Standard::Cea
    }

    /// The pixel clock in Hz.
    pub fn clock_hz(&self) -> u64 {
        u64::from(self.horizontal.total) * u64::from(self.vertical.total) * u64::from(self.refresh)
    }
}

/// The mode of a timing mode ID.
pub fn mode(id: u32) -> Option<&'static Mode> {
    MODES.iter().find(|mode| mode.id == id)
}

/// The preferred mode, which the display is in until `A412`: the boot
/// framebuffer's.
pub fn preferred() -> &'static Mode {
    MODES.iter().find(|mode| mode.preferred).unwrap()
}

/// A callback the model makes or has to make.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Outgoing {
    pub tag: String,
    pub input: Vec<u8>,
    pub out_len: u32,
    /// Where its packet is, from the callback region, once it is sent.
    #[serde(default)]
    pub offset: u32,
}

impl Outgoing {
    fn new(table: &Table, callback: Callback, input: Vec<u8>, out_len: u32) -> Self {
        Self {
            tag: table.callback_tag(callback).to_owned(),
            input,
            out_len,
            offset: 0,
        }
    }

    fn len(&self) -> u64 {
        HEADER + self.input.len() as u64 + u64::from(self.out_len)
    }
}

/// A call of the AP that the model has not acked yet.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Frame {
    context: u8,
    offset: u32,
    tag: [u8; 4],
    input: Vec<u8>,
    output: Vec<u8>,
    /// The callbacks to make before the ack.
    pending: VecDeque<Outgoing>,
    /// The callback sent and not yet acked.
    waiting: Option<Outgoing>,
}

impl Frame {
    fn is(&self, table: &Table, call: Call) -> bool {
        table.call(&tag_of(self.tag)) == Some(call)
    }

    fn len(&self) -> u64 {
        HEADER + self.input.len() as u64 + self.output.len() as u64
    }
}

/// A swap that is not on the display yet.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Fenced {
    swap: Swap,
    /// Its own fence is still to come. Without one it waits for a swap
    /// before it.
    waits: bool,
    /// The surfaces that the GPU still draws ([`scanout::undrawn`]), none once
    /// the fence came.
    #[serde(default)]
    undrawn: u32,
    /// The time of the first tick that saw it wait, for
    /// [`scanout::FENCE_TOTAL_NS`].
    #[serde(default)]
    since: Option<u64>,
    /// The same, or that of the last tick that found a job of the GPU ended,
    /// for [`scanout::FENCE_LIMIT_NS`].
    #[serde(default)]
    moved: Option<u64>,
}

/// What a snapshot keeps of IOMFB.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct IomfbState {
    /// The bus address of the shared memory.
    shmem: Option<u64>,
    /// The calls of the AP in progress, the outermost first.
    frames: Vec<Frame>,
    /// The timing mode of the last `A412` (card Z26); the preferred mode
    /// before it.
    #[serde(default)]
    mode: Option<u32>,
    /// The scene of the swaps so far, `None` before the first.
    #[serde(default)]
    scene: Option<Scene>,
    /// The last swap ID that `A407` gave.
    #[serde(default)]
    swap_id: u32,
    /// The swaps accepted and not yet on the display, the oldest first
    /// (card #3178): the first one waits for its fence.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    fenced: VecDeque<Fenced>,
    /// The swaps on the display and not yet completed, the oldest first.
    #[serde(default)]
    owed: VecDeque<u32>,
    /// The ID of the last swap that `D589` completed ([`SHARED`]), 0 before
    /// the first.
    #[serde(default)]
    completed: u32,
    /// The callback sent on the asynchronous context and not yet acked: a
    /// `D589`, or one of `events`.
    #[serde(default)]
    completing: Option<Outgoing>,
    /// The callbacks of an event that wait for the asynchronous context
    /// (card YC2 of macos-m1), the oldest first.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    events: VecDeque<Outgoing>,
    /// The time of the next vertical blank at which a swap completes, in
    /// nanoseconds of the machine's clock.
    #[serde(default)]
    blank: Option<u64>,
    /// The swaps of the last blank that still complete, once the `D589`
    /// before each is acked (G510, card #3046).
    #[serde(default)]
    due: usize,
    /// The driver has called `A500` ([`Iomfb::tick`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    idles: bool,
    /// `A500` is acked and the driver has made no call since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    quiet: bool,
    /// The driver has made a call since the last blank.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    called: bool,
    /// The conversation goes on after a stop with a swap owed, and no call
    /// of the driver is acked yet ([`Iomfb::completes_first`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    resumed: bool,
    /// The display is off: the last `A472` gave 0 (card Z27). A section
    /// from before has it on.
    #[serde(default)]
    off: bool,
    /// The surfaces of m1n1's swap in progress (card Z29), each with its
    /// layer number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged: Option<Vec<(usize, scanout::Layer)>>,
    /// The colour matrix of the last `A422` (card Z30), `None` before the
    /// first and after the identity or one with `matrix_null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    matrix: Option<scanout::Matrix>,
}

/// The DCP's side of IOMFB.
pub struct Iomfb {
    state: IomfbState,
    read: DmaRead,
    write: Dma,
    name: String,
    scanout: Scanout,
    /// The last swap in the scene. Not state: a restore finds it again.
    shown: u32,
    /// The swap whose completion last waited for a read of the display
    /// (card #3178), logged once.
    waited: Option<u32>,
    /// The display's own read of a surface that a swap names (card #3178).
    fetch: Option<DmaRead>,
    /// A read of a surface's bytes, for a picture that stays (card #3573).
    read_surface: Option<DmaRead>,
    /// The count of the jobs that the GPU ended, and what the last tick found
    /// there. Not state: only a change counts.
    jobs: Arc<AtomicU64>,
    jobs_seen: u64,
    /// A display is connected. Not state: the machine says it once.
    connected: bool,
    /// The interface that the AP's driver speaks (card #3267). Not state: the
    /// machine says it once, by its boot set.
    table: &'static Table,
    /// The checksum of the interface, a value of the user's. Not state, and
    /// in no log line.
    checksum: u32,
    /// The tags whose warning is already in the log: a length that is not
    /// the table's, or a call with no answer of ours. One line for each
    /// tag, since a swap comes 60 times a second.
    noted: BTreeSet<String>,
    /// Which callbacks the model makes, and in what order (card YC2). Not
    /// state: the machine says it once.
    lead: Lead,
}

impl Iomfb {
    /// IOMFB reading and writing the shared memory through `read` and
    /// `write`, with `name` in its log.
    pub fn new(name: impl Into<String>, read: DmaRead, write: Dma) -> Self {
        Self {
            state: IomfbState::default(),
            read,
            write,
            name: name.into(),
            scanout: Scanout::default(),
            shown: 0,
            waited: None,
            fetch: None,
            read_surface: None,
            jobs: Arc::default(),
            jobs_seen: 0,
            connected: true,
            table: &V13_5,
            checksum: 0,
            noted: BTreeSet::new(),
            lead: Lead::default(),
        }
    }

    /// The same making the callbacks of `lead` (card YC2 of macos-m1): the
    /// list of the machine description.
    pub fn leading_with(mut self, lead: Lead) -> Self {
        self.set_lead(lead);
        self
    }

    /// The model makes the callbacks of `lead` from now on.
    pub fn set_lead(&mut self, mut lead: Lead) {
        let missing = lead.keep(self.table);
        if !missing.is_empty() {
            log::info!(
                "{}: the interface of {} has none of the callbacks {}",
                self.name,
                self.table.version,
                missing.join(" ")
            );
        }
        if lead.given() {
            log::info!(
                "{}: leads with {} callbacks: {}",
                self.name,
                lead.callbacks().len(),
                lead.tags(self.table).join(" ")
            );
        }
        self.lead = lead;
    }

    /// The model speaks the interface of `table` from now on, and gives the AP
    /// `checksum` where the interface has one (card #3267). The machine says it
    /// before [`Self::set_lead`].
    pub fn set_interface(&mut self, table: &'static Table, checksum: u32) {
        self.table = table;
        self.checksum = checksum;
    }

    /// The surfaces that a swap names are looked up through `fetch` when
    /// it goes on the display (card #3178): what a real display reads by itself, so
    /// an address that is not mapped is a fault for the guest, with a
    /// viewer at the host or without one. `fetch` leaves the bytes alone.
    pub fn set_fetch(&mut self, fetch: DmaRead) {
        self.fetch = Some(fetch);
    }

    /// The pictures that stay in place of unfinished surfaces are read through
    /// `read` (card #3573).
    pub fn set_surface_read(&mut self, read: DmaRead) {
        self.read_surface = Some(read);
    }

    /// `jobs` counts the jobs that the GPU ended: a swap waits for its fence as
    /// long as they go on ([`scanout::FENCE_LIMIT_NS`], card #3573).
    pub fn set_job_count(&mut self, jobs: Arc<AtomicU64>) {
        self.jobs_seen = jobs.load(Ordering::Relaxed);
        self.jobs = jobs;
    }

    /// The callbacks the model makes.
    pub fn lead(&self) -> &Lead {
        &self.lead
    }

    /// What the display is, for the callbacks that say it.
    fn facts(&self) -> lead::Facts {
        lead::Facts {
            on: self.powered(),
            mode: self.mode().id,
            modes: self.modes().len() as u32,
        }
    }

    /// The callbacks of `A401`, in the order of the list (`lead.rs`).
    fn boot_callbacks(&self) -> VecDeque<Outgoing> {
        let mut pending = VecDeque::new();
        for callback in self.lead.callbacks() {
            match callback {
                Callback::Boot1 => {
                    pending.push_back(Outgoing::new(self.table, Callback::Boot1, Vec::new(), 1));
                }
                // The dictionaries are the display's: with none connected
                // the boot has none (card YC3, mark D).
                Callback::PropStart if self.connected => {
                    for (key, value) in elements::dictionaries() {
                        pending.extend(transfer(self.table, key, &dict::serialize(&value)));
                    }
                }
                // The rest of the transfer, and the events.
                Callback::PropStart
                | Callback::PropChunk
                | Callback::PropEnd
                | Callback::SwapComplete
                | Callback::WillPowerOffSignal => {}
                Callback::DidPowerOnSignal if !self.powered() => {}
                callback => pending.extend(self.packet(*callback)),
            }
        }
        if self.lead.given() {
            pending = pending
                .into_iter()
                .map(|outgoing| lead::sized(self.table, outgoing))
                .collect();
        }
        pending
    }

    /// The packet of one of the callbacks of card YC2. With no display
    /// connected nothing says what the display is (groups c and h).
    fn packet(&self, callback: Callback) -> Option<Outgoing> {
        let display = matches!(
            lead::group(callback),
            lead::Group::Published | lead::Group::Hotplug
        );
        if display && !self.connected {
            return None;
        }
        lead::packet(self.table, callback, self.facts())
    }

    /// An event: its callbacks, those of `which` that the list names in
    /// the order of the list, wait for the asynchronous context, where
    /// they follow the ack of the call that is the event (`lead.rs`).
    fn event(&mut self, which: &[Callback]) {
        let callbacks: Vec<Outgoing> = self
            .lead
            .callbacks()
            .iter()
            .filter(|callback| which.contains(callback))
            .filter_map(|callback| self.packet(*callback))
            .collect();
        self.state.events.extend(callbacks);
    }

    /// Whether the only open call is the one before the idle (`A500`, `A550`
    /// of 27.3.1), held for what is still to be said ([`Self::holds`]).
    fn idling(&self) -> bool {
        matches!(&self.state.frames[..], [frame] if frame.is(self.table, Call::BeforeIdle))
    }

    /// The call before the idle is not acked while an event is not said or
    /// not acked: the 13.5 driver acks the event inside `A500`, and takes the
    /// DCP's power away after it ([`IomfbState::quiet`]). 27.3.1 makes `A550`
    /// there.
    fn holds(&self) -> bool {
        let swap = self.table.callback_tag(Callback::SwapComplete);
        let event = self.state.completing.as_ref();
        self.idling()
            && (event.is_some_and(|callback| callback.tag != swap) || !self.state.events.is_empty())
    }

    /// The first call after a stop is not acked while a swap from before the
    /// stop is owed: its completion goes out and is acked first (stop G2351,
    /// card #3588, mark TR).
    ///
    /// The driver takes the DCP's power away when its last call is over. It
    /// may handle the completion only then, some milliseconds after it was
    /// sent, and then it makes the call before the idle inside the
    /// completion and acks the completion after the stop. That ack finds a
    /// stopped or a starting DCP, and the guest panics in the handshake. A
    /// call that is still open keeps the power on.
    ///
    /// The call before the idle itself never waits for a completion
    /// ([`Self::tick`]).
    fn completes_first(&self) -> bool {
        let swap = self.table.callback_tag(Callback::SwapComplete);
        let event = self.state.completing.as_ref();
        let completing = event.is_some_and(|callback| callback.tag == swap);
        self.state.resumed
            && self.state.frames.len() == 1
            && !self.idling()
            && (completing || !self.state.owed.is_empty() && self.state.blank == Some(0))
    }

    /// The next callback of an event goes out on the asynchronous context,
    /// once no call is open but the held one before the idle and the last one
    /// there is acked.
    fn pump(&mut self, rtkit: &mut Rtkit) {
        let open = !self.state.frames.is_empty() && !self.idling();
        if open || self.state.completing.is_some() {
            return;
        }
        let Some(callback) = self.state.events.pop_front() else {
            return;
        };
        self.send_async(rtkit, callback);
    }

    /// `callback` on the asynchronous context, which holds one packet at a
    /// time.
    fn send_async(&mut self, rtkit: &mut Rtkit, callback: Outgoing) {
        let mut packet = wire_tag(&callback.tag).to_vec();
        packet.extend_from_slice(&(callback.input.len() as u32).to_le_bytes());
        packet.extend_from_slice(&callback.out_len.to_le_bytes());
        packet.extend_from_slice(&callback.input);
        packet.resize(callback.len() as usize, 0);
        self.write_at(channel_offset(CONTEXT_ASYNC).unwrap(), &packet);
        log::debug!(
            "{}: callback {} {} on the asynchronous context in {:#x} out {:#x}",
            self.name,
            callback.tag,
            self.table.name(&callback.tag),
            callback.input.len(),
            callback.out_len
        );
        rtkit.send_app(ENDPOINT, msg(CONTEXT_ASYNC, packet.len() as u32, 0, false));
        self.state.completing = Some(callback);
    }

    /// What the AP answered `callback`, whose packet is at `at`: a callback
    /// that an open client answers with true warns of a false
    /// (`lead::answers_true`).
    fn answered(&self, at: u64, callback: &Outgoing) {
        let out = (callback.out_len > 0)
            .then(|| {
                self.read_at(
                    at + HEADER + callback.input.len() as u64,
                    u64::from(callback.out_len),
                )
            })
            .flatten()
            .unwrap_or_default();
        if out.first() == Some(&0)
            && self
                .table
                .callback(&callback.tag)
                .is_some_and(lead::answers_true)
        {
            log::warn!("{}: the AP answers {} with false", self.name, callback.tag);
        }
        log::debug!(
            "{}: {} {} acked: {:x?}",
            self.name,
            callback.tag,
            self.table.name(&callback.tag),
            &out[..out.len().min(8)]
        );
    }

    /// The same with no display connected (card YC3): no mode, no hotplug
    /// and no scene, as the module's text says.
    pub fn without_display(mut self) -> Self {
        self.connected = false;
        self
    }

    /// Whether a display is connected.
    pub fn connected(&self) -> bool {
        self.connected
    }

    /// The modes of the display: none when no display is connected.
    pub fn modes(&self) -> &'static [Mode] {
        if self.connected { &MODES } else { &[] }
    }

    /// The scene on the display, which the swaps change.
    pub fn scanout(&self) -> Scanout {
        self.scanout.clone()
    }

    /// The display's mode. With no display connected it is the preferred
    /// mode, which nothing reads: no swap is owed and nothing is shown.
    pub fn mode(&self) -> &'static Mode {
        self.state.mode.and_then(mode).unwrap_or_else(preferred)
    }

    /// The swaps accepted and not yet completed.
    pub fn owed(&self) -> usize {
        let swap = self.table.callback_tag(Callback::SwapComplete);
        let completing = self
            .state
            .completing
            .as_ref()
            .is_some_and(|callback| callback.tag == swap);
        self.state.fenced.len() + self.state.owed.len() + usize::from(completing)
    }

    /// Whether the display is on: no `A472` yet, or the last gave 1.
    pub fn powered(&self) -> bool {
        !self.state.off
    }

    /// What the display shows: the scene, or black at the mode's size
    /// while it is off. Nothing with no display connected.
    fn publish(&self) {
        let shown = if !self.connected {
            None
        } else if self.state.off {
            let mode = self.mode();
            Some(Scene::new(mode.horizontal.active, mode.vertical.active))
        } else {
            self.state.scene.clone().map(|mut scene| {
                scene.matrix = self.state.matrix;
                scene
            })
        };
        self.scanout.show(shown, self.shown);
    }

    /// RTKit lost its context (card Z27, R5): the conversation ends, and
    /// the display keeps its power, its mode and its scene for the next.
    pub fn forget_conversation(&mut self) {
        if self.state.shmem.is_none() && self.state.frames.is_empty() {
            return;
        }
        log::info!(
            "{}: the conversation ends, the display keeps its mode",
            self.name
        );
        self.state = IomfbState {
            mode: self.state.mode,
            scene: self.state.scene.take(),
            swap_id: self.state.swap_id,
            completed: self.state.completed,
            off: self.state.off,
            matrix: self.state.matrix,
            ..IomfbState::default()
        };
        self.publish();
    }

    /// The display takes `mode`: its size, and its frame time from the
    /// next blank. A scene keeps its surfaces in the new size.
    pub fn set_mode(&mut self, mode: &'static Mode) {
        self.state.mode = Some(mode.id);
        if let Some(scene) = &mut self.state.scene {
            scene.width = mode.horizontal.active;
            scene.height = mode.vertical.active;
            // They were read for the old height.
            scene.kept = Default::default();
        }
        self.publish();
        log::info!(
            "{}: the mode is {}x{} at {} Hz",
            self.name,
            mode.horizontal.active,
            mode.vertical.active,
            mode.refresh
        );
    }

    /// The next swap ID, counting up from 1 (`A407`, and the
    /// `SWAP_BEGIN` of m1n1's interface, card Z29).
    pub fn next_swap_id(&mut self) -> u32 {
        self.state.swap_id = self.state.swap_id.wrapping_add(1).max(1);
        self.state.swap_id
    }

    /// The scene of a swap without the AP's shared memory (card Z29, I12:
    /// m1n1's `disp0-service`): `change` on the scene on the display, a
    /// black one of the mode's size when there is none, which the display
    /// then shows. No `D589` is owed: m1n1 waits for none.
    pub fn show(&mut self, change: impl FnOnce(&mut Scene)) {
        let mode = self.mode();
        let scene = self
            .state
            .scene
            .get_or_insert_with(|| Scene::new(mode.horizontal.active, mode.vertical.active));
        change(scene);
        scene.kept = Default::default();
        self.publish();
    }

    /// The swaps whose fence came go on the display, in their order, up to
    /// the first that still waits (card #3178).
    fn latch(&mut self) {
        while let Some(Fenced { swap, undrawn, .. }) =
            self.state.fenced.pop_front_if(|next| !next.waits)
        {
            let mode = self.mode();
            let scene = self
                .state
                .scene
                .get_or_insert_with(|| Scene::new(mode.horizontal.active, mode.vertical.active));
            match &self.read_surface {
                Some(read) if undrawn != 0 => scene.apply_unfinished(&swap, undrawn, read),
                _ => scene.apply(&swap),
            }
            if let Some(fetch) = self.fetch.as_ref().filter(|_| !self.state.off) {
                let mut named = Scene::new(scene.width, scene.height);
                named.apply(&swap);
                scanout::fetch(&named, fetch);
            }
            self.shown = swap.id;
            self.state.owed.push_back(swap.id);
            self.publish();
        }
    }

    /// A swap is given up when its fence does not come (card #3182): in
    /// [`scanout::FENCE_LIMIT_NS`] with no job of the GPU ended, or in
    /// [`scanout::FENCE_TOTAL_NS`] in any case (card #3573). The guest gets its
    /// `D589`, as for every swap. The display keeps the last finished picture
    /// of each surface that is not drawn, until `A460` names the swap after all
    /// or a later one sets the surface. The unfinished surface has an older
    /// picture in it or the first steps of the new one, which nobody is to see.
    fn end_long_waits(&mut self, now: u64) {
        let mut late = false;
        let jobs = self.jobs.load(Ordering::Relaxed);
        let moved = std::mem::replace(&mut self.jobs_seen, jobs) != jobs;
        for next in self.state.fenced.iter_mut().filter(|next| next.waits) {
            let since = *next.since.get_or_insert(now);
            let last = next.moved.get_or_insert(since);
            if moved {
                *last = now;
            }
            let (total, idle) = (now.saturating_sub(since), now.saturating_sub(*last));
            if idle >= scanout::FENCE_LIMIT_NS || total >= scanout::FENCE_TOTAL_NS {
                log::warn!(
                    "{}: swap {} is given up with no fence after {} ms, {} ms after the last job of the GPU",
                    self.name,
                    next.swap.id,
                    total / 1_000_000,
                    idle / 1_000_000
                );
                next.waits = false;
                late = true;
            }
        }
        if late {
            self.latch();
        }
    }

    /// The surfaces set since m1n1's last `SWAP_BEGIN`, which its
    /// `SWAP_END` shows (card Z29); `None` outside a swap.
    pub fn staged(&mut self) -> &mut Option<Vec<(usize, scanout::Layer)>> {
        &mut self.state.staged
    }

    /// The colour matrix of the last `A422` (card Z30).
    pub fn matrix(&self) -> Option<&scanout::Matrix> {
        self.state.matrix.as_ref()
    }

    /// What the model warned of, one entry for each tag: `<tag> lengths`
    /// for a call whose lengths are not the table's (card YC1), and the
    /// tag alone for a call that got zeros because the model has no answer
    /// for it.
    pub fn noted(&self) -> impl Iterator<Item = &str> {
        self.noted.iter().map(String::as_str)
    }

    /// The bus address of the shared memory, once the AP gave it.
    pub fn shmem(&self) -> Option<u64> {
        self.state.shmem
    }

    /// How deep the calls of the AP nest now.
    pub fn depth(&self) -> usize {
        self.state.frames.len()
    }

    pub fn reset(&mut self) {
        self.state = IomfbState::default();
        self.shown = 0;
        self.noted.clear();
        self.publish();
    }

    pub fn save(&self) -> IomfbState {
        self.state.clone()
    }

    /// The conversation as a stop of the CPU keeps it (card #2838): the
    /// state without the scene, which the display keeps in any case.
    pub fn keep_conversation(&self) -> IomfbState {
        IomfbState {
            scene: None,
            ..self.state.clone()
        }
    }

    /// Take back a conversation that a stop kept, with the display as it
    /// is now: its mode, scene, swap count, power and matrix.
    pub fn resume_conversation(&mut self, kept: IomfbState) {
        self.state = IomfbState {
            mode: self.state.mode,
            scene: self.state.scene.take(),
            swap_id: self.state.swap_id,
            completed: self.state.completed,
            off: self.state.off,
            matrix: self.state.matrix,
            quiet: false,
            called: false,
            // A swap still owed completes before the driver's first call is
            // over. The ack of a callback that was open at the stop may
            // never come, so nothing waits for it.
            resumed: !kept.owed.is_empty() && kept.completing.is_none(),
            blank: Some(0),
            // The stop ended the calls that were open: their acks belong to
            // no call of this conversation.
            frames: Vec::new(),
            ..kept
        };
        self.publish();
        log::info!("{}: the conversation goes on", self.name);
    }

    pub fn restore(&mut self, state: IomfbState) {
        self.shown = state.owed.back().copied().unwrap_or(state.completed);
        self.state = state;
        self.publish();
    }

    fn read_at(&self, offset: u64, len: u64) -> Option<Vec<u8>> {
        let base = self.state.shmem?;
        if offset + len > SHMEM_SIZE {
            log::warn!(
                "{}: {len:#x} bytes at {offset:#x} lie outside the shared memory",
                self.name
            );
            return None;
        }
        let mut bytes = vec![0; len as usize];
        if !(self.read)(base + offset, &mut bytes) {
            log::warn!(
                "{}: the shared memory at {offset:#x} reads nothing",
                self.name
            );
            return None;
        }
        Some(bytes)
    }

    fn write_at(&self, offset: u64, bytes: &[u8]) {
        let Some(base) = self.state.shmem else {
            return;
        };
        if offset + bytes.len() as u64 > SHMEM_SIZE || !(self.write)(base + offset, bytes) {
            log::warn!(
                "{}: {:#x} bytes at {offset:#x} of the shared memory are not written",
                self.name,
                bytes.len()
            );
        }
    }

    /// The two words at [`SHARED`]: 1 while the display is on, and the ID of
    /// the last completed swap. The trace has the 1 from the ack of `A401`
    /// on, and no display that is off: the 0 for it is ours (mark D), after
    /// the driver of a real machine, which answers "no power" then. With no
    /// display connected nothing is written (mark D).
    fn share(&self) {
        if self.connected {
            let words = [u32::from(self.powered()), self.state.completed];
            self.write_at(SHARED, words.map(u32::to_le_bytes).as_flattened());
        }
    }

    /// A message of the AP on [`ENDPOINT`].
    pub fn receive(&mut self, rtkit: &mut Rtkit, message: u64) {
        match message & 0xf {
            TYPE_SET_SHMEM => {
                let iova = message >> 16;
                log::info!("{}: the shared memory at bus address {iova:#x}", self.name);
                // A new conversation: the display keeps its mode and its
                // scene, and nothing is owed on the old one.
                self.state = IomfbState {
                    shmem: Some(iova),
                    mode: self.state.mode,
                    scene: self.state.scene.take(),
                    swap_id: self.state.swap_id,
                    completed: self.state.completed,
                    off: self.state.off,
                    matrix: self.state.matrix,
                    ..IomfbState::default()
                };
                self.noted.clear();
                rtkit.send_app(
                    ENDPOINT,
                    TYPE_INITIALIZED | (u64::from(self.checksum) << CHECKSUM_SHIFT),
                );
            }
            TYPE_MSG if self.state.shmem.is_none() => {
                log::warn!(
                    "{}: a message before the shared memory: {message:#x}",
                    self.name
                );
            }
            TYPE_MSG => {
                let context = ((message >> 8) & 0xf) as u8;
                let offset = ((message >> 16) & 0xffff) as u32;
                let length = (message >> 32) as u32;
                log::debug!(
                    "{}: from the AP: {} on context {context} at {offset:#x}, {length:#x} bytes",
                    self.name,
                    if message & MSG_ACK != 0 {
                        "ack"
                    } else {
                        "call"
                    }
                );
                if message & MSG_ACK != 0 {
                    self.acked(rtkit, context);
                } else {
                    self.call(rtkit, context, offset, length);
                }
            }
            _ => log::warn!("{}: an unknown message {message:#x}", self.name),
        }
    }

    fn call(&mut self, rtkit: &mut Rtkit, context: u8, offset: u32, length: u32) {
        let Some(tx) = tx_offset(context) else {
            log::warn!(
                "{}: a call on context {context} at {offset:#x}, {length:#x} bytes",
                self.name
            );
            return;
        };
        if self.state.frames.len() + self.waiting() >= MAX_DEPTH {
            log::warn!("{}: a call deeper than {MAX_DEPTH}", self.name);
            return;
        }
        let at = tx + u64::from(offset);
        let Some(header) = self.read_at(at, HEADER) else {
            return;
        };
        let tag = [header[0], header[1], header[2], header[3]];
        let in_len = u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap()));
        let out_len = u64::from(u32::from_le_bytes(header[8..12].try_into().unwrap()));
        // The guest writes both lengths: a packet that is not the message's
        // length, or that does not fit in the shared memory where it is
        // written and where its ack goes, is refused before anything is
        // allocated for it.
        let len = HEADER + in_len + out_len;
        let ack_at = channel_offset(context).unwrap() + u64::from(offset);
        if len != u64::from(length) || at + len > SHMEM_SIZE || ack_at + len > SHMEM_SIZE {
            log::warn!(
                "{}: {}: a packet of {len:#x} bytes at {at:#x} for a message of {length:#x} is refused",
                self.name,
                tag_of(tag)
            );
            return;
        }
        let Some(input) = self.read_at(at + HEADER, in_len) else {
            return;
        };
        self.state.quiet = false;
        self.state.called = true;
        let (output, pending) = self.answer(&tag_of(tag), &input, out_len as usize);
        self.state.frames.push(Frame {
            context,
            offset,
            tag,
            input,
            output,
            pending,
            waiting: None,
        });
        self.advance(rtkit);
        self.pump(rtkit);
    }

    /// How many callbacks are outstanding: each adds to the depth.
    fn waiting(&self) -> usize {
        self.state
            .frames
            .iter()
            .filter(|frame| frame.waiting.is_some())
            .count()
    }

    /// The model's answer to a call: its output, and the callbacks it makes
    /// before it acks.
    fn answer(&mut self, tag: &str, input: &[u8], out_len: usize) -> (Vec<u8>, VecDeque<Outgoing>) {
        let mut output = vec![0; out_len];
        let mut pending = VecDeque::new();
        // The whole table of 13.5 (card YC1): every call is logged with
        // its name and its lengths, and lengths that are not T2's are
        // logged once for each tag. The answer does not depend on it.
        let method = self.table.method(tag).filter(|method| method.is_call());
        log::debug!(
            "{}: {tag} {} in {:#x} out {out_len:#x}",
            self.name,
            method.map_or("?", |method| method.name),
            input.len()
        );
        if let Some(method) = method
            && !method.agrees(input.len() as u64, out_len as u64)
            && self.noted.insert(format!("{tag} lengths"))
        {
            log::warn!(
                "{}: {tag} {}: lengths in {:#x} out {out_len:#x}, the table of {} has in {:#x} out {:#x}",
                self.name,
                method.name,
                input.len(),
                self.table.version,
                method.input,
                method.output
            );
        }
        let Some(call) = self.table.call(tag) else {
            if self.noted.insert(tag.to_owned()) {
                match method {
                    Some(method) => log::warn!(
                        "{}: {tag} {} has no answer of ours: zeros",
                        self.name,
                        method.name
                    ),
                    None => log::warn!(
                        "{}: {tag} is not in the table of {}: zeros",
                        self.name,
                        self.table.version
                    ),
                }
            }
            return (output, pending);
        };
        match call {
            Call::StartSignal => {
                pending = self.boot_callbacks();
                // Not zero: the 13.5 driver takes a zero for a start that
                // failed, makes one more call and takes its driver off the
                // display, so that no framebuffer service is left (card
                // #2821, stop D12, mark TR). No text gives the value of a
                // real firmware. Linux's `dcp_started` reads none.
                put(&mut output, 0, &1u32.to_le_bytes());
            }
            // A bool (T2). The 13.5 driver stops its start on a false: its
            // log says that late_init failed, and it leaves the display
            // with no framebuffer service (card #2821, stop D12, mark TR).
            // Linux reads no answer of it.
            Call::LateInitSignal => put(&mut output, 0, &1u32.to_le_bytes()),
            // A bool too (T2), the last call the 13.5 driver makes inside
            // `D120`: with a false it answers `D120` start_hardware_boot
            // false and takes its driver off the display (card #2821, mark
            // TR). Linux reads no answer of it.
            Call::SetDisplayRefreshProperties => put(&mut output, 0, &1u32.to_le_bytes()),
            Call::GetColorRemapMode => {
                // The mode asked for, and a return of success.
                let n = input.len().min(4).min(out_len);
                output[..n].copy_from_slice(&input[..n]);
            }
            Call::SetDigitalOutMode => {
                // The colour mode and the timing mode, and a return of 0;
                // a mode that is not ours keeps the display as it is and
                // returns 1 (mark D: the driver reads no return).
                let timing = input
                    .get(4..8)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()));
                let ret = match timing.filter(|_| self.connected).and_then(mode) {
                    Some(mode) => {
                        self.set_mode(mode);
                        // The firmware publishes the timing mode it took
                        // (card YC2, T2's experiment waits for it).
                        self.event(&[Callback::SetPropertyInt]);
                        0u32
                    }
                    None => {
                        log::warn!("{}: A412 names no mode of ours: {timing:?}", self.name);
                        1
                    }
                };
                let n = out_len.min(4);
                output[..n].copy_from_slice(&ret.to_le_bytes()[..n]);
            }
            Call::SwapStart => {
                // A swap ID of ours, the client as it came, and a return
                // of 0.
                let id = self.next_swap_id().to_le_bytes();
                let n = out_len.min(4);
                output[..n].copy_from_slice(&id[..n]);
                let client = input.len().min(out_len).min(self.table.layout.start_ret);
                if client > 4 {
                    output[4..client].copy_from_slice(&input[4..client]);
                }
            }
            Call::SwapSubmit => {
                // The status follows the two outputs of 13.5: 0 for a swap
                // the model shows, 1 for a request it cannot read.
                let accepted = match Swap::parse(self.table.layout, input) {
                    Some(swap) if !self.connected => {
                        // No display: nothing is shown and no `D589` is
                        // owed (card YC3, mark D).
                        log::warn!(
                            "{}: swap {} with no display connected is refused",
                            self.name,
                            swap.id
                        );
                        false
                    }
                    Some(swap) => {
                        let waits = scanout::waits(self.table.layout, input);
                        let undrawn = if waits {
                            scanout::undrawn(self.table.layout, input)
                        } else {
                            0
                        };
                        log::debug!(
                            "{}: swap {} {:#x}, still drawn {undrawn:#x}",
                            self.name,
                            swap.id,
                            swap.mask
                        );
                        self.state.fenced.push_back(Fenced {
                            swap,
                            waits,
                            undrawn,
                            since: None,
                            moved: None,
                        });
                        self.latch();
                        true
                    }
                    None => {
                        log::warn!(
                            "{}: a swap request of {} bytes is not one of {}",
                            self.name,
                            input.len(),
                            self.table.version
                        );
                        false
                    }
                };
                if let Some(ret) = output.get_mut(5) {
                    *ret = u8::from(!accepted);
                }
            }
            Call::SetMatrix => {
                // `iomfb_set_matrix_req` (card Z30, I7): the driver's CTM,
                // or the identity, at location 9 before the swap of a
                // commit that changes it. The model applies it to the
                // blended frame at every location (mark D: the driver
                // names no other), and answers a return of 0, or 1 for a
                // request it cannot read.
                let ret = match scanout::parse_matrix(input) {
                    Some((location, matrix)) => {
                        let matrix = matrix.filter(|m| *m != scanout::IDENTITY);
                        if matrix != self.state.matrix {
                            log::info!(
                                "{}: the colour matrix at location {location} is {}",
                                self.name,
                                if matrix.is_some() {
                                    "set"
                                } else {
                                    "the identity"
                                }
                            );
                        }
                        self.state.matrix = matrix;
                        self.publish();
                        0u32
                    }
                    None => {
                        log::warn!(
                            "{}: a matrix request of {} bytes is not one of {}",
                            self.name,
                            input.len(),
                            self.table.version
                        );
                        1
                    }
                };
                let n = out_len.min(4);
                output[..n].copy_from_slice(&ret.to_le_bytes()[..n]);
            }
            Call::SetPowerState => {
                // `dcp_set_power_state_req`: `unklong` 1 is on, 0 off. The
                // answer is `unk`, the out value of the call, and a return
                // of 0. No open text says what `unk` is. With 0 the 13.5
                // driver idles the DCP after each call while the display is
                // on (`A500`), and with 1 it keeps the DCP's power (stop
                // G168, card #2988, mark TR), so the model answers the
                // power (mark D for 0 at an off).
                let on = input
                    .get(..8)
                    .is_some_and(|b| u64::from_le_bytes(b.try_into().unwrap()) != 0);
                if self.state.off == on {
                    log::info!(
                        "{}: the display is {}",
                        self.name,
                        if on { "on" } else { "off" }
                    );
                }
                self.state.off = !on;
                put(&mut output, 0, &u32::from(on).to_le_bytes());
                self.publish();
                // The power's callbacks (card YC2), after the call's ack.
                self.event(if on {
                    &[Callback::DidPowerOnSignal, Callback::PowerstateNotify]
                } else {
                    &[Callback::WillPowerOffSignal, Callback::PowerstateNotify]
                });
            }
            Call::IoFenceNotify => {
                // The ID of a swap, a second number that is the ID of an
                // earlier one, 64 bits and a status. The answer stays
                // zeros (mark D), as the driver goes on with them.
                let id = input
                    .get(..4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()));
                if let Some(id) = id {
                    log::debug!("{}: the fence of swap {id} came", self.name);
                }
                for fenced in &mut self.state.fenced {
                    if Some(fenced.swap.id) == id {
                        fenced.waits = false;
                        fenced.undrawn = 0;
                    }
                }
                // The call of a swap that was given up (card #3573).
                if let (Some(id), Some(scene)) = (id, &mut self.state.scene)
                    && scene.finish(id)
                {
                    self.publish();
                }
                self.latch();
            }
            Call::AbortSwapsDcp => {
                // The swaps owed complete with no `D589` (mark D), and the
                // answer is the client as it came and a return of 0.
                // A swap that still waits for its fence never comes on the
                // display.
                let swaps = self.state.owed.len() + self.state.fenced.len();
                if swaps > 0 {
                    log::debug!("{}: {swaps} swaps aborted", self.name);
                }
                self.state.owed.clear();
                self.state.fenced.clear();
                let client = input.len().min(out_len).min(self.table.layout.client);
                output[..client].copy_from_slice(&input[..client]);
            }
            // The second call of a client that closes (card #2828, stop
            // D17): the restore tool of 13.5 ends 12 s after its one swap,
            // and its exit closes the framebuffer with `A467`, `A468` and
            // `A457` within 10 ms. T2 types the call as `A467`: the client
            // in and out, and a return. The model has no gain map, so the
            // answer is the client as it came and a return of 0 (mark D),
            // and the scene stays: the picture of the last swap is on the
            // display after the client is gone.
            Call::RemoveGainMaps => {
                let client = input.len().min(out_len).min(self.table.layout.client);
                output[..client].copy_from_slice(&input[..client]);
            }
            // The getters of the display's size (card YC1, MC16 YD3): the
            // mode's active size, which is the scene's. `A442` and `A443`
            // return it, and `A444` writes the width and the height.
            Call::DisplayWidth => {
                put(&mut output, 0, &self.mode().horizontal.active.to_le_bytes());
            }
            Call::DisplayHeight => {
                put(&mut output, 0, &self.mode().vertical.active.to_le_bytes());
            }
            Call::GetDisplaySize => {
                let mode = self.mode();
                put(&mut output, 0, &mode.horizontal.active.to_le_bytes());
                put(&mut output, 4, &mode.vertical.active.to_le_bytes());
            }
            Call::GetDisplayArea => {
                // Eight bytes that T2 lays out as one number and names
                // `DisplayArea`, then a return of 0. Mark D: the width in
                // the low half and the height in the high half. No text
                // gives the layout, and YU6's trace is to check it.
                let mode = self.mode();
                put(&mut output, 0, &mode.horizontal.active.to_le_bytes());
                put(&mut output, 4, &mode.vertical.active.to_le_bytes());
            }
            Call::GetDigitalOutState => {
                // One number and a return of 0. Mark D: 1 while the
                // display is on, 0 while the last `A472` has it off. No
                // text gives the values. With no display connected the
                // digital out is off whatever the power is (card #2828):
                // the restore tool of 13.5 reads this state of every
                // display and takes the first that says 1.
                let on = self.connected && self.powered();
                put(&mut output, 0, &u32::from(on).to_le_bytes());
            }
            Call::GetGammaTable => {
                // The table as it came, and the return that T2's
                // experiment asserts of a real firmware.
                put(&mut output, 0, &input[..input.len().min(GAMMA_TABLE)]);
                put(&mut output, GAMMA_TABLE, &GAMMA_TABLE_RET.to_le_bytes());
            }
            // Zeros, said on purpose (mark D). `A410` returns 0 for an
            // external display, which the display of ours is (`A411`
            // answers 0 too): T2's experiment asserts 0 there and 2 for a
            // panel. No text gives a value of `A353` get_system_type or
            // the meaning of `A473` isKeepOnScreen, and the model has no
            // default framebuffer surface for `A037` and `A038` to
            // describe (`A445` makes none). The rest are `A441` and `A457`
            // of DPMS among others (card Z27).
            Call::SetDisplayDevice
            | Call::GetSystemType
            | Call::IsKeepOnScreen
            | Call::BeforeIdle
            | Call::GetDfbInfo
            | Call::GetDfbCompressionInfo => {}
            _ => {}
        }
        (output, pending)
    }

    /// The model goes on with the innermost call: its next callback, or its
    /// ack.
    fn advance(&mut self, rtkit: &mut Rtkit) {
        loop {
            let callback_offset = self.callback_end();
            let Some(frame) = self.state.frames.last_mut() else {
                return;
            };
            if frame.waiting.is_some() {
                return;
            }
            if let Some(mut callback) = frame.pending.pop_front() {
                callback.offset = callback_offset as u32;
                let mut packet = wire_tag(&callback.tag).to_vec();
                packet.extend_from_slice(&(callback.input.len() as u32).to_le_bytes());
                packet.extend_from_slice(&callback.out_len.to_le_bytes());
                packet.extend_from_slice(&callback.input);
                packet.resize(callback.len() as usize, 0);
                let message = msg(
                    CONTEXT_CB,
                    packet.len() as u32,
                    callback.offset as u16,
                    false,
                );
                log::debug!(
                    "{}: callback {} {} at {:#x} in {:#x} out {:#x}",
                    self.name,
                    callback.tag,
                    self.table.name(&callback.tag),
                    callback.offset,
                    callback.input.len(),
                    callback.out_len
                );
                frame.waiting = Some(callback);
                let base = channel_offset(CONTEXT_CB).unwrap();
                self.write_at(base + callback_offset, &packet);
                rtkit.send_app(ENDPOINT, message);
                continue;
            }
            if self.holds() || self.completes_first() {
                return;
            }
            // The output goes where the AP wrote the call, after its
            // input, whichever context the call came in: m1n1 reads it
            // there (`DCPCallChannel.call`), and an ack names no place.
            let frame = self.state.frames.pop().unwrap();
            self.state.resumed = false;
            let at = tx_offset(frame.context).unwrap() + u64::from(frame.offset);
            self.write_at(at + HEADER + frame.input.len() as u64, &frame.output);
            let tag = tag_of(frame.tag);
            log::debug!(
                "{}: ack {tag} {} on context {} at {:#x}, {:#x} bytes",
                self.name,
                self.table.name(&tag),
                frame.context,
                frame.offset,
                frame.len()
            );
            if frame.is(self.table, Call::StartSignal) {
                if self.connected {
                    log::info!(
                        "{}: booted, {} modes of a display of ours",
                        self.name,
                        MODES.len()
                    );
                } else {
                    log::info!("{}: booted, no display connected", self.name);
                }
            }
            // The words are there before the ack that lets the driver go on.
            if frame.is(self.table, Call::StartSignal) || frame.is(self.table, Call::SetPowerState)
            {
                self.share();
            }
            rtkit.send_app(ENDPOINT, ack(frame.context));
            if frame.is(self.table, Call::BeforeIdle) {
                self.state.quiet = true;
                self.state.idles = true;
            }
        }
    }

    /// Where the next packet of the callback region starts: after every
    /// callback waiting for its ack, and after the end of every call that
    /// the AP made in the callback context, because Linux counts both in
    /// one channel (`dcp_push`, `dcpep_handle_cb`).
    fn callback_end(&self) -> u64 {
        self.state
            .frames
            .iter()
            .flat_map(|frame| {
                let call = (frame.context == CONTEXT_CB)
                    .then(|| u64::from(frame.offset) + align(frame.len()));
                let callback = frame
                    .waiting
                    .as_ref()
                    .map(|cb| u64::from(cb.offset) + align(cb.len()));
                call.into_iter().chain(callback)
            })
            .max()
            .unwrap_or(0)
    }

    /// The machine's clock at `now` nanoseconds: at each vertical blank of
    /// the mode the swaps that are owed complete with `D589` on the
    /// asynchronous context, each once the last `D589` is acked.
    ///
    /// G510 (card #3046), mark TR: the window server makes more swaps than
    /// there are blanks at times. With one completion a blank the swaps
    /// waited in a queue that never became short again, and each kept boot
    /// that ended in the guest's panic about memory changed after it was
    /// freed had 8 or more of them open. A swap that a later one replaced
    /// before the blank has nothing to wait for.
    ///
    /// The 13.5 driver makes `A500` some milliseconds after each other
    /// call, also while a swap is owed, and then takes the DCP's power away
    /// (stop G163, card #2973, mark TR). A `D589` between the two stops the
    /// guest, and one shortly before or behind `A500` never ends: the
    /// driver's completion of a swap with a surface and `A500` wait for
    /// each other. So with this driver the DCP sends nothing from the ack
    /// of `A500` to the next conversation, whose first message is the
    /// `D589` ([`Self::resume_conversation`]), and while it is awake only
    /// at the blank of a frame in which the driver made no call.
    pub fn tick(&mut self, rtkit: &mut Rtkit, now: u64) {
        self.end_long_waits(now);
        if self.state.shmem.is_none() || self.state.owed.is_empty() {
            self.state.blank = None;
            self.state.due = 0;
            return;
        }
        // A list without `D589` completes no swap (card YC2): the swaps
        // owed end here, unsaid.
        if !self.lead.has(Callback::SwapComplete) {
            log::debug!(
                "{}: {} swaps end with no D589: the list has none",
                self.name,
                self.state.owed.len()
            );
            self.state.owed.clear();
            self.state.blank = None;
            self.advance(rtkit);
            return;
        }
        let frame = self.mode().frame_ns();
        let blank = *self
            .state
            .blank
            .get_or_insert_with(|| (now / frame + 1) * frame);
        if self.state.completing.is_some() || self.state.quiet {
            return;
        }
        // The guest may unmap or reuse what the swap replaced once it is
        // complete, so a read of an older scene ends first (card #3178).
        let id = self.state.owed[0];
        if (now >= blank || self.state.due > 0) && self.scanout.reads_before(id) {
            if self.waited.replace(id) != Some(id) {
                log::debug!("{}: swap {id} waits for a read of the display", self.name);
            }
            return;
        }
        if now < blank {
            if self.state.due > 0 {
                self.state.due -= 1;
                self.complete(rtkit, now);
            }
            return;
        }
        let awaited = self.completes_first();
        self.state.blank = Some((now / frame + 1) * frame);
        self.state.due = 0;
        if std::mem::take(&mut self.state.called) && self.state.idles && !awaited {
            return;
        }
        // A driver that makes `A500` gets one a blank, as G163 has it.
        if !self.state.idles {
            self.state.due = self.state.owed.len() - 1;
        }
        self.complete(rtkit, now);
    }

    /// The oldest swap owed completes with `D589` at `now` nanoseconds.
    fn complete(&mut self, rtkit: &mut Rtkit, now: u64) {
        let id = self.state.owed.pop_front().unwrap();
        let input = scanout::completion(self.table.layout, id, now, self.mode().frame_ns());
        let mut callback = Outgoing::new(self.table, Callback::SwapComplete, input, 0);
        if self.lead.given() {
            callback = lead::sized(self.table, callback);
        }
        log::debug!("{}: swap {id} completes", self.name);
        self.state.completed = id;
        self.share();
        self.send_async(rtkit, callback);
    }

    fn acked(&mut self, rtkit: &mut Rtkit, context: u8) {
        if context == CONTEXT_ASYNC {
            match self.state.completing.take() {
                Some(callback) => {
                    self.answered(channel_offset(CONTEXT_ASYNC).unwrap(), &callback);
                    self.pump(rtkit);
                    // An `A500` that waited for this ack.
                    self.advance(rtkit);
                }
                None => log::warn!("{}: an asynchronous ack with nothing sent", self.name),
            }
            return;
        }
        if context != CONTEXT_CB {
            log::warn!("{}: an ack on context {context}", self.name);
            return;
        }
        let Some(callback) = self
            .state
            .frames
            .last_mut()
            .and_then(|frame| frame.waiting.take())
        else {
            log::warn!("{}: an ack with no callback waiting", self.name);
            return;
        };
        let at = channel_offset(CONTEXT_CB).unwrap() + u64::from(callback.offset);
        self.answered(at, &callback);
        self.advance(rtkit);
        self.pump(rtkit);
    }
}

/// The chunked transfer of one dictionary (I6 step 2): `D126` with its
/// length, a `D127` for every 4 KiB with its offset and length, and `D128`
/// with the key.
pub fn transfer(table: &Table, key: &str, bytes: &[u8]) -> Vec<Outgoing> {
    let mut out = vec![Outgoing::new(
        table,
        Callback::PropStart,
        (bytes.len() as u32).to_le_bytes().to_vec(),
        1,
    )];
    for (n, chunk) in bytes.chunks(CHUNK).enumerate() {
        let mut input = chunk.to_vec();
        input.resize(CHUNK, 0);
        input.extend_from_slice(&((n * CHUNK) as u32).to_le_bytes());
        input.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        out.push(Outgoing::new(table, Callback::PropChunk, input, 1));
    }
    let mut name = key.as_bytes().to_vec();
    name.resize(KEY, 0);
    out.push(Outgoing::new(table, Callback::PropEnd, name, 1));
    out
}

#[cfg(test)]
mod tests;
