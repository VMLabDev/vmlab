//! The callbacks a display firmware leads with (phase macos-m1, card YC2 of
//! MC16, YD4 groups a, b, c and h): which of them the model makes, in what
//! order, and the packet of each.
//!
//! Sources: T2, m1n1 v1.9.9 (MIT), `proxyclient/m1n1/fw/dcp/ipc.py` at its
//! version 13.5 (the argument layout of each callback: a key is 0x40 bytes
//! with a terminator, a dictionary is 0x1000 bytes of the `0xd3` format, an
//! object is a four-character code with its bytes reversed, and a pointer
//! argument adds one byte after all the arguments that says whether it is
//! null), `manager.py` (what an open client answers) and
//! `proxyclient/experiments/dcp.py` (the one property a text names: the
//! timing mode ID that the firmware publishes after a mode set). T4, W5 at
//! `asahi-7.3.4-2`, `iomfb_v13_3.c` and `iomfb_template.c` (the handler
//! Linux has for each, and what it answers). Read for facts, nothing
//! copied.
//!
//! The list. The machine names the callbacks by tag, in the order in which
//! the model makes them inside `A401`. The tags of a list are those of 13.5 on
//! every machine: a table of another release has the same callbacks under its
//! own tags, and what it does not have is left out (card #3267). With no list the model makes the
//! five of card Z25 and Z26, with the packets it always had ([`DEFAULT`]).
//! A list is a firmware's side of the conversation, so with one every
//! callback has T2's lengths, the five too (`MS6-REPORT.md`, Y2F2).
//!
//! When each is made. Most are made once, inside `A401`, at their place in
//! the list, as `D120` always was. Five belong to an event and not to the
//! boot. The callbacks of an event are made after the ack of the call that
//! is the event, one at a time on the asynchronous context, where `D589`
//! goes (mark D: no text records when a firmware makes them or on which
//! context, YU4; T4 says of the hotplug that it comes "after" the calls
//! that set the power, and T2's experiment polls between its mode set and
//! its look at the property). They are not made inside the call: Linux's
//! `iomfb_shutdown` sends `A472` and does not wait, so a callback inside
//! would leave its command channel open for good (`MS6-REPORT.md`, Y2F4).
//!
//! - `D001` did_power_on_signal: inside `A401` when the display is on, and
//!   after every `A472` that turns it on.
//! - `D002` will_power_off_signal: after every `A472` that turns it off.
//! - `D577` powerstate_notify: inside `A401` and after every `A472`, with
//!   the power.
//! - `D563` setProperty_int: inside `A401` and after every `A412` that
//!   names a mode, with the timing mode ID.
//! - `D589` swap_complete_ap_gated: at a vertical blank, for a swap. A list
//!   without it completes no swap.
//!
//! `D126`, `D127` and `D128` are one transfer: a list names all three,
//! side by side, and both dictionaries go where they stand.
//!
//! What is published (group c) is ours (mark D), except the timing mode ID
//! and the display's UUID: no text names another key of a real firmware. A key of ours starts with
//! `vmlab,`, so that nothing reads it as a fact of a firmware. The record
//! of YC5 and the trace of YC7 are to replace them.
//!
//! With no display connected (card YC3) groups c and h are not made: they
//! say what the display is.

use crate::apple::afk::edid;

use super::{CHUNK, Callback, KEY, Outgoing, Table, V13_5, dict, elements, wire_tag};

/// The callbacks of today: `D120`, the transfer of the dictionaries and
/// `D589`.
pub const DEFAULT: [Callback; 5] = [
    Callback::Boot1,
    Callback::PropStart,
    Callback::PropChunk,
    Callback::PropEnd,
    Callback::SwapComplete,
];

/// The group of YD4 that a callback is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// a: the services.
    Services,
    /// b: the boot and the power.
    Boot,
    /// c: what the firmware publishes.
    Published,
    /// f: the end of a swap.
    Swap,
    /// h: hotplug.
    Hotplug,
}

/// The group of `callback`.
pub fn group(callback: Callback) -> Group {
    use Callback::*;
    match callback {
        MatchPmuService
        | CreateProviderService
        | CreateProductService
        | CreatePmuService
        | CreateIomfbService
        | CreateBacklightService
        | CreateNvramService
        | MatchPmuService2
        | MatchBacklightService => Group::Services,
        DidBootSignal
        | DidPowerOnSignal
        | WillPowerOffSignal
        | Boot1
        | IsDarkBoot
        | IsWakingFromHibernate
        | PowerUpDart
        | PowerstateNotify => Group::Boot,
        PropStart | PropChunk | PropEnd | SetNumberProperty | SetBooleanProperty
        | RemoveProperty | PrPublish | SrSetUintProp | SetFxProp | SrSetPropertyDict
        | SrSetPropertyInt | SrSetPropertyBool | SetPropertyDict0 | SetPropertyDict
        | SetPropertyInt | SetPropertyBool | SetPropertyStr => Group::Published,
        SwapComplete => Group::Swap,
        HotPlug => Group::Hotplug,
    }
}

/// Whether an open client answers `callback` with true: T4's handler and
/// T2's manager. The others answer false, a status of 0, or nothing.
pub fn answers_true(callback: Callback) -> bool {
    use Callback::*;
    !matches!(
        callback,
        WillPowerOffSignal
            | MatchPmuService
            | SetNumberProperty
            | SetBooleanProperty
            | RemoveProperty
            | CreateBacklightService
            | IsDarkBoot
            | IsWakingFromHibernate
            | PrPublish
            | SrSetUintProp
            | SetFxProp
            | PowerUpDart
            | HotPlug
            | PowerstateNotify
            | SwapComplete
    )
}

/// The key of the timing mode ID, which T2's experiment waits for after a
/// mode set.
pub const KEY_TIMING_MODE: &str = "DPTimingModeId";
/// The key of the display's UUID ([`edid::uuid`]). Without it the window
/// server of 13.5 reads the modes of the display and never turns it on: no
/// `A472`, `A412` or swap (stop G161, card #2973, mark TR). The name is that
/// of a public registry dump of a T8103 machine.
pub const KEY_UUID: &str = "IOMFBUUID";
/// Keys of ours (mark D). The dictionary of a property callback is the
/// size of the image under a key of ours, not `DisplayAttributes`: the
/// letters of these callbacks have none for a bool or an array, so a second
/// `DisplayAttributes` would be a poorer one in the place of the first.
pub const KEY_IMAGE: &str = "vmlab,image";
pub const KEY_CONNECTED: &str = "vmlab,connected";
pub const KEY_MODES: &str = "vmlab,modes";
pub const KEY_REMOVED: &str = "vmlab,removed";
/// The object of the service properties: the framebuffer service, the one
/// object that T4 compares a code with.
pub const OBJECT: &str = "IOMF";
/// The size of the dictionary of a property callback.
pub const DICTIONARY: usize = CHUNK;

/// Which callbacks the model makes, and in what order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lead {
    callbacks: Vec<Callback>,
    /// The machine gave the list: every callback has T2's lengths.
    given: bool,
}

impl Default for Lead {
    fn default() -> Self {
        Self {
            callbacks: DEFAULT.to_vec(),
            given: false,
        }
    }
}

impl Lead {
    /// The list of the machine description: tags in order. An empty list
    /// is the default. A tag the model cannot make, a tag named twice and a
    /// transfer that is not `D126`, `D127`, `D128` side by side are errors.
    pub fn parse<S: AsRef<str>>(tags: &[S]) -> Result<Self, String> {
        if tags.is_empty() {
            return Ok(Self::default());
        }
        let mut callbacks = Vec::with_capacity(tags.len());
        for tag in tags {
            let tag = tag.as_ref();
            let Some(callback) = V13_5.callback(tag) else {
                let known: Vec<&str> = V13_5.callbacks.iter().map(|(tag, _)| *tag).collect();
                return Err(format!(
                    "`{tag}` is no callback that the DCP's model makes: {}",
                    known.join(", ")
                ));
            };
            if callbacks.contains(&callback) {
                return Err(format!("the callback `{tag}` is named twice"));
            }
            callbacks.push(callback);
        }
        let transfer = [Callback::PropStart, Callback::PropChunk, Callback::PropEnd];
        let named = transfer
            .iter()
            .filter(|part| callbacks.contains(part))
            .count();
        let together = callbacks
            .windows(transfer.len())
            .any(|window| window == transfer);
        if named != 0 && !together {
            return Err(
                "`D126`, `D127` and `D128` are one transfer: name all three, in this order, side by side"
                    .into(),
            );
        }
        Ok(Self {
            callbacks,
            given: true,
        })
    }

    /// The callbacks, in order.
    pub fn callbacks(&self) -> &[Callback] {
        &self.callbacks
    }

    /// Whether the model makes `callback`.
    pub fn has(&self, callback: Callback) -> bool {
        self.callbacks.contains(&callback)
    }

    /// Leave out what the interface of `table` does not have, and say which
    /// callbacks went, by their tags of 13.5.
    pub fn keep(&mut self, table: &Table) -> Vec<&'static str> {
        let gone = |callback: &Callback| !table.has(*callback);
        let missing = self.callbacks.iter().filter(|callback| gone(callback));
        let missing = missing.map(|c| V13_5.callback_tag(*c)).collect();
        self.callbacks.retain(|callback| !gone(callback));
        missing
    }

    /// Whether the machine gave the list.
    pub fn given(&self) -> bool {
        self.given
    }

    /// The tags, in order.
    pub fn tags(&self, table: &Table) -> Vec<&'static str> {
        self.callbacks
            .iter()
            .map(|callback| table.callback_tag(*callback))
            .collect()
    }
}

/// `outgoing` with T2's lengths: its input padded to the table's, and the
/// table's output.
pub fn sized(table: &Table, mut outgoing: Outgoing) -> Outgoing {
    if let Some(method) = table.method(&outgoing.tag) {
        debug_assert!(outgoing.input.len() <= method.input as usize);
        outgoing.input.resize(method.input as usize, 0);
        outgoing.out_len = method.output;
    }
    outgoing
}

/// A key of 0x40 bytes, with a terminator.
fn key(name: &str) -> Vec<u8> {
    let mut bytes = name.as_bytes()[..name.len().min(KEY - 1)].to_vec();
    bytes.resize(KEY, 0);
    bytes
}

/// A dictionary of 0x1000 bytes in the format of letters
/// ([`dict::letters`]), which the 13.5 driver reads in a property callback
/// (stop D11 of YC7b).
fn dictionary(value: &dict::Value) -> Vec<u8> {
    let mut bytes =
        dict::letters(value).expect("a dictionary of the model has only types with a letter");
    debug_assert!(bytes.len() <= DICTIONARY);
    bytes.resize(DICTIONARY, 0);
    bytes
}

/// What the display is, for the callbacks that say it.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    /// The display is on.
    pub on: bool,
    /// The timing mode ID.
    pub mode: u32,
    /// How many modes the display has.
    pub modes: u32,
}

/// The packet of `callback` with T2's lengths. `None` for the five of
/// [`DEFAULT`], which the model builds where it always did.
pub fn packet(table: &Table, callback: Callback, facts: Facts) -> Option<Outgoing> {
    use Callback::*;
    let object = wire_tag(OBJECT).to_vec();
    let image = || dictionary(&elements::image_size());
    // A pointer argument that is given: its null byte, after all the
    // arguments, is 0, which the padding of `sized` writes.
    let input = match callback {
        Boot1 | PropStart | PropChunk | PropEnd | SwapComplete => return None,
        // No argument.
        DidBootSignal
        | DidPowerOnSignal
        | WillPowerOffSignal
        | MatchPmuService
        | CreateProviderService
        | CreateProductService
        | CreatePmuService
        | CreateIomfbService
        | CreateBacklightService
        | CreateNvramService
        | IsDarkBoot
        | IsWakingFromHibernate
        | MatchPmuService2
        | MatchBacklightService => Vec::new(),
        // One bool (mark D: on).
        PowerUpDart => vec![1],
        // Two bools (mark D: the power, and false).
        PowerstateNotify => vec![u8::from(facts.on), 0],
        // The key and a number.
        SetNumberProperty => [key(KEY_MODES), facts.modes.to_le_bytes().to_vec()].concat(),
        // The key and a bool.
        SetBooleanProperty => [key(KEY_CONNECTED), vec![1]].concat(),
        RemoveProperty => key(KEY_REMOVED),
        // The property's ID and its value (mark D: property 0 with 0).
        PrPublish => vec![0; 8],
        SrSetUintProp | SetFxProp => {
            [object, key(KEY_MODES), facts.modes.to_le_bytes().to_vec()].concat()
        }
        SrSetPropertyDict => [object, key(KEY_IMAGE), image()].concat(),
        SrSetPropertyInt => [
            object,
            key(KEY_MODES),
            u64::from(facts.modes).to_le_bytes().to_vec(),
        ]
        .concat(),
        SrSetPropertyBool => [object, key(KEY_CONNECTED), 1u32.to_le_bytes().to_vec()].concat(),
        SetPropertyDict0 | SetPropertyDict => [key(KEY_IMAGE), image()].concat(),
        SetPropertyInt => [
            key(KEY_TIMING_MODE),
            u64::from(facts.mode).to_le_bytes().to_vec(),
        ]
        .concat(),
        SetPropertyBool => [key(KEY_CONNECTED), 1u32.to_le_bytes().to_vec()].concat(),
        SetPropertyStr => [key(KEY_UUID), key(&edid::uuid())].concat(),
        // Connected, and the block behind it as zeros (mark D): T4 reads the
        // first eight bytes as one number, connected or not.
        HotPlug => 1u32.to_le_bytes().to_vec(),
    };
    let outgoing = Outgoing {
        tag: table.callback_tag(callback).to_owned(),
        input,
        out_len: 0,
        offset: 0,
    };
    Some(sized(table, outgoing))
}
