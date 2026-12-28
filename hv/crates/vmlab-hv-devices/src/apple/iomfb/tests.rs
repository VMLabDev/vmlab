//! P3 of card Z25: the boot of IOMFB as a script, through the DCP's
//! registers. The AP's side below holds the conversation as Linux's
//! `apple-dcp` of the fork at `asahi-7.3.4-2` does (`iomfb.c`: `dcp_push`,
//! `dcpep_handle_cb`, `dcpep_handle_ack`, `dcp_ack`; `iomfb_template.c`:
//! `boot_1` to `boot_done`, `dcp_started` to `res_is_main_display`, the
//! chunked transfer), and its reading of the `0xd3` format follows
//! `parser.c`. Card Z26 adds the mode set, the swaps of `iomfb_flush` and
//! `D589` on the asynchronous context. Card Z27 adds DPMS off and on as
//! `iomfb_poweroff` and `iomfb_poweron` hold them, and the unbind and bind
//! of `apple-drm`: `iomfb_shutdown`, then a new RTKit instance whose wake
//! finds the coprocessor on. Card Z30 adds the colour matrix of `A422`
//! as `iomfb_flush` sends it before the swap of a commit whose CTM
//! changed, with a desktop's two planes. Written again from those facts,
//! nothing copied.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use super::*;
use crate::apple::asc::{Asc, CPU_CTRL, CPU_CTRL_START, DCP_ENDPOINTS, MAILBOX};
use crate::apple::mailbox;
use crate::apple::rtkit::*;
use crate::{BusDevice, Resettable, Snapshot};

mod element_tests;
mod idle_tests;
mod lead_tests;
mod release_tests;
mod screen_tests;

/// The guest memory the DCP's DART shows it: bus addresses from 0.
type Memory = Arc<Mutex<Vec<u8>>>;

/// Where the AP's shared memory is, a bus address.
const SHMEM: u64 = 0x10_0000;

fn dcp(memory: &Memory) -> Asc {
    dcp_with(memory, true)
}

/// The DCP, or the second DCP with no display connected (card YC3).
fn dcp_with(memory: &Memory, display: bool) -> Asc {
    let write = {
        let memory = memory.clone();
        Arc::new(move |iova: u64, bytes: &[u8]| {
            let mut memory = memory.lock().unwrap();
            let Some(slot) = memory.get_mut(iova as usize..iova as usize + bytes.len()) else {
                return false;
            };
            slot.copy_from_slice(bytes);
            true
        })
    };
    let read = {
        let memory = memory.clone();
        Arc::new(move |iova: u64, bytes: &mut [u8]| {
            let memory = memory.lock().unwrap();
            let Some(slot) = memory.get(iova as usize..iova as usize + bytes.len()) else {
                return false;
            };
            bytes.copy_from_slice(slot);
            true
        })
    };
    if display {
        Asc::dcp("apple/dcp", write, read)
    } else {
        Asc::dcp_without_display("apple/dcpext", write, read)
    }
}

fn send(asc: &mut Asc, ep: u8, msg: u64) {
    asc.write(MAILBOX + mailbox::A2I_SEND0, &msg.to_le_bytes());
    asc.write(MAILBOX + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
}

fn read64(asc: &mut Asc, offset: u64) -> u64 {
    let mut bytes = [0; 8];
    asc.read(offset, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn poll(asc: &mut Asc) -> Vec<(u8, u64)> {
    let mut got = Vec::new();
    loop {
        let mut control = [0; 4];
        asc.read(MAILBOX + mailbox::I2A_CONTROL, &mut control);
        if u32::from_le_bytes(control) & mailbox::CONTROL_EMPTY != 0 {
            return got;
        }
        let msg0 = read64(asc, MAILBOX + mailbox::I2A_RECV0);
        let msg1 = read64(asc, MAILBOX + mailbox::I2A_RECV1);
        got.push((msg1 as u8, msg0));
    }
}

/// RTKit's boot as Linux's `apple-dcp` runs it, up to the start of IOMFB.
fn boot_rtkit(asc: &mut Asc) {
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    assert_eq!(
        poll(asc),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    rtkit_after_hello(asc);
}

/// RTKit's boot from the AP's answer to `HELLO` on, up to the start of
/// IOMFB.
fn rtkit_after_hello(asc: &mut Asc) {
    send(asc, EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in SERVICES {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    poll(asc);
    for (n, ep) in SERVICES.into_iter().enumerate() {
        send(
            asc,
            ep,
            with_kind(BUFFER_REQUEST, (1 << 44) | (0x4000 + n as u64 * 0x4000)),
        );
    }
    poll(asc);
    send(
        asc,
        EP_MGMT,
        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
    );
    poll(asc);
    for ep in DCP_ENDPOINTS {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    assert_eq!(poll(asc), vec![]);
}

/// One of the AP's channels: its depth and where each open packet ends.
#[derive(Clone, Copy, Default)]
struct Channel {
    depth: usize,
    end: [u64; MAX_DEPTH],
}

/// A callback of the DCP as the AP got it.
#[derive(Debug)]
struct Got {
    tag: String,
    input: Vec<u8>,
    /// Where its output is, from the start of the shared memory.
    out: u64,
    /// The length of its output.
    out_len: u64,
}

/// The AP's side of IOMFB, as the driver holds it.
struct Ap {
    asc: Asc,
    memory: Memory,
    channels: BTreeMap<u8, Channel>,
    /// Every packet, call and callback, in the order of the wire.
    script: Vec<String>,
    /// Messages of the DCP that [`Ap::next`] polled and has not given yet.
    inbox: VecDeque<u64>,
    /// The calls that wait for their ack, innermost last: the context, and
    /// where the AP wrote the packet in the shared memory.
    calls: Vec<(u8, u64)>,
}

impl Ap {
    fn new() -> Self {
        Self::with(true)
    }

    /// The AP of the second DCP, which has no display (card YC3).
    fn without_display() -> Self {
        Self::with(false)
    }

    fn with(display: bool) -> Self {
        Self::leading(display, &[])
    }

    /// The AP of a DCP that leads with the callbacks `tags` (card YC2).
    fn leading(display: bool, tags: &[&str]) -> Self {
        let memory: Memory = Arc::new(Mutex::new(vec![0; 0x20_0000]));
        let mut asc = dcp_with(&memory, display).leading_with(lead::Lead::parse(tags).unwrap());
        boot_rtkit(&mut asc);
        Self {
            asc,
            memory,
            channels: BTreeMap::new(),
            script: Vec::new(),
            inbox: VecDeque::new(),
            calls: Vec::new(),
        }
    }

    fn peek(&self, offset: u64, len: usize) -> Vec<u8> {
        let at = (SHMEM + offset) as usize;
        self.memory.lock().unwrap()[at..at + len].to_vec()
    }

    fn poke(&self, offset: u64, bytes: &[u8]) {
        let at = (SHMEM + offset) as usize;
        self.memory.lock().unwrap()[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// The one message the DCP answers with.
    fn answer(&mut self) -> u64 {
        let got = poll(&mut self.asc);
        assert_eq!(got.len(), 1, "one message of the DCP: {got:x?}");
        assert_eq!(got[0].0, ENDPOINT);
        got[0].1
    }

    /// The next message of the DCP where it may send more than one at once
    /// (card YC2: the ack of a call and the callback of its event), `None`
    /// when it has no more.
    fn next(&mut self) -> Option<u64> {
        if self.inbox.is_empty() {
            for (ep, message) in poll(&mut self.asc) {
                assert_eq!(ep, ENDPOINT);
                self.inbox.push_back(message);
            }
        }
        self.inbox.pop_front()
    }

    /// `iomfb_start_rtkit`: `SET_SHMEM`, answered `INITIALIZED`.
    fn set_shmem(&mut self) {
        send(&mut self.asc, ENDPOINT, set_shmem(SHMEM));
        assert_eq!(self.answer(), TYPE_INITIALIZED);
    }

    /// `dcp_push`: a call in the command context, or in the callback
    /// context while a command is open.
    fn push(&mut self, tag: &str, input: &[u8], out_len: u32) {
        let context = if self
            .channels
            .get(&CONTEXT_CMD)
            .is_some_and(|ch| ch.depth > 0)
        {
            CONTEXT_CB
        } else {
            CONTEXT_CMD
        };
        let ch = self.channels.entry(context).or_default();
        let depth = ch.depth;
        ch.depth += 1;
        let offset = if depth > 0 { ch.end[depth - 1] } else { 0 };
        let len = HEADER + input.len() as u64 + u64::from(out_len);
        ch.end[depth] = offset + align(len);
        let mut packet = wire_tag(tag).to_vec();
        packet.extend_from_slice(&(input.len() as u32).to_le_bytes());
        packet.extend_from_slice(&out_len.to_le_bytes());
        packet.extend_from_slice(input);
        self.poke(tx_offset(context).unwrap() + offset, &packet);
        self.calls
            .push((context, tx_offset(context).unwrap() + offset));
        self.script.push(tag.to_owned());
        send(
            &mut self.asc,
            ENDPOINT,
            msg(context, len as u32, offset as u16, false),
        );
    }

    /// The ack of the innermost call, which has to be `tag`: its output,
    /// read where the AP wrote the call (m1n1's `DCPCallChannel.call`).
    /// The ack names the context and nothing else (card #2812, stop D8):
    /// Linux's `dcpep_handle_ack` then reads at offset 0 of the context's
    /// region, which is this place for a call in the command context.
    fn ack_of(&mut self, message: u64, tag: &str) -> Vec<u8> {
        assert_eq!(message & 0xf, TYPE_MSG);
        assert!(message & MSG_ACK != 0, "an ack of {tag}: {message:#x}");
        let context = ((message >> 8) & 0xf) as u8;
        assert_eq!(message >> 16, 0, "an ack with an offset or a length");
        let (called, at) = self.calls.pop().expect("an ack with no call open");
        assert_eq!(context, called, "the ack's context");
        let ch = self.channels.get_mut(&context).unwrap();
        ch.depth -= 1;
        let header = self.peek(at, HEADER as usize);
        assert_eq!(tag_of(header[..4].try_into().unwrap()), tag);
        let in_len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64;
        let out_len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        self.peek(at + HEADER + in_len, out_len)
    }

    /// A call and its ack, with no callback between.
    fn call(&mut self, tag: &str, input: &[u8], out_len: u32) -> Vec<u8> {
        self.push(tag, input, out_len);
        let message = self.answer();
        self.ack_of(message, tag)
    }

    /// `dcpep_handle_cb`: a callback of the DCP.
    fn callback(&mut self, message: u64) -> Got {
        assert_eq!(message & 0xf, TYPE_MSG);
        assert_eq!(message & MSG_ACK, 0, "a callback: {message:#x}");
        let context = ((message >> 8) & 0xf) as u8;
        assert_eq!(context, CONTEXT_CB);
        let offset = (message >> 16) & 0xffff;
        let length = message >> 32;
        let at = channel_offset(context).unwrap() + offset;
        let header = self.peek(at, HEADER as usize);
        let tag = tag_of(header[..4].try_into().unwrap());
        let in_len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64;
        let out_len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as u64;
        assert_eq!(length, HEADER + in_len + out_len, "{tag}'s length");
        let ch = self.channels.entry(context).or_default();
        ch.end[ch.depth] = offset + align(length);
        ch.depth += 1;
        self.script.push(tag.clone());
        Got {
            input: self.peek(at + HEADER, in_len as usize),
            out: at + HEADER + in_len,
            out_len,
            tag,
        }
    }

    /// `dcp_ack`: the AP's answer to a callback, its output written.
    fn ack(&mut self, got: &Got, output: &[u8]) {
        self.poke(got.out, output);
        self.channels.get_mut(&CONTEXT_CB).unwrap().depth -= 1;
        send(&mut self.asc, ENDPOINT, msg(CONTEXT_CB, 0, 0, true));
    }

    fn depth(&self, context: u8) -> usize {
        self.channels.get(&context).map_or(0, |ch| ch.depth)
    }
}

/// `boot_1` and its chain: the AP's six calls inside `D120`, then
/// `boot_done`, which writes `true` and acks.
fn boot_1(ap: &mut Ap, d120: &Got) {
    assert_eq!(d120.tag, "D120");
    let one = 1u32.to_le_bytes();
    for (tag, input, out_len) in [
        ("A373", &[][..], 0),
        ("A445", &[][..], 4),
        ("A029", &[][..], 0),
        ("A466", &one[..], 0),
        ("A000", &one[..], 4),
        ("A463", &[][..], 4),
    ] {
        ap.call(tag, input, out_len);
    }
    ap.ack(d120, &[1]);
}

/// The tags of the transfers of the display's dictionaries: `D126`, a
/// `D127` for each chunk of 4 KiB, and `D128`.
fn transfer_tags() -> Vec<&'static str> {
    let mut tags = Vec::new();
    for (_, value) in elements::dictionaries() {
        tags.push("D126");
        tags.extend(vec!["D127"; dict::serialize(&value).len().div_ceil(CHUNK)]);
        tags.push("D128");
    }
    tags
}

/// The dictionaries the DCP sent through `D126` to `D128`, by key, each
/// checked as the driver's `dcpep_cb_prop_*` check it.
fn properties(ap: &mut Ap, mut message: u64) -> (BTreeMap<String, Vec<u8>>, u64) {
    let mut dicts = BTreeMap::new();
    loop {
        if message & MSG_ACK != 0 {
            return (dicts, message);
        }
        let start = ap.callback(message);
        assert_eq!(start.tag, "D126");
        let length = u32::from_le_bytes(start.input[..4].try_into().unwrap()) as usize;
        let mut data = vec![0; length];
        ap.ack(&start, &[1]);
        let key = loop {
            let message = ap.answer();
            let got = ap.callback(message);
            match got.tag.as_str() {
                "D127" => {
                    assert_eq!(got.input.len(), CHUNK + 8);
                    let offset = u32::from_le_bytes(got.input[CHUNK..CHUNK + 4].try_into().unwrap())
                        as usize;
                    let len =
                        u32::from_le_bytes(got.input[CHUNK + 4..].try_into().unwrap()) as usize;
                    assert!(offset + len <= length, "no overflowing chunk");
                    data[offset..offset + len].copy_from_slice(&got.input[..len]);
                    ap.ack(&got, &[1]);
                }
                "D128" => {
                    assert_eq!(got.input.len(), KEY);
                    let end = got.input.iter().position(|b| *b == 0).unwrap();
                    let key = String::from_utf8(got.input[..end].to_vec()).unwrap();
                    ap.ack(&got, &[1]);
                    break key;
                }
                other => panic!("{other} inside a transfer"),
            }
        };
        dicts.insert(key, data);
        message = ap.answer();
    }
}

/// A value read back as `parser.c` reads it.
#[derive(Debug, PartialEq)]
enum Parsed {
    Dict(Vec<(String, Parsed)>),
    Array(Vec<Parsed>),
    Int(i64),
    Str(String),
    Blob(Vec<u8>),
    Bool(bool),
}

impl Parsed {
    fn get(&self, key: &str) -> &Parsed {
        let Parsed::Dict(pairs) = self else {
            panic!("{self:?} is no dictionary")
        };
        &pairs.iter().find(|(k, _)| k == key).unwrap().1
    }

    fn int(&self, key: &str) -> i64 {
        match self.get(key) {
            Parsed::Int(v) => *v,
            other => panic!("{key}: {other:?}"),
        }
    }
}

fn parse(bytes: &[u8]) -> Parsed {
    assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), 0xd3);
    let mut pos = 4;
    let value = parse_value(bytes, &mut pos);
    assert!(pos <= bytes.len());
    value
}

fn parse_value(bytes: &[u8], pos: &mut usize) -> Parsed {
    *pos = pos.div_ceil(4) * 4;
    let word = u32::from_le_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    let size = (word & 0xff_ffff) as usize;
    assert_eq!((word >> 29) & 3, 0, "the padding bits are zero");
    let take = |pos: &mut usize, n: usize| {
        let out = bytes[*pos..*pos + n].to_vec();
        *pos += n;
        out
    };
    match (word >> 24) & 0x1f {
        1 => Parsed::Dict(
            (0..size)
                .map(|_| {
                    let Parsed::Str(key) = parse_value(bytes, pos) else {
                        panic!("a key is a string")
                    };
                    (key, parse_value(bytes, pos))
                })
                .collect(),
        ),
        2 => Parsed::Array((0..size).map(|_| parse_value(bytes, pos)).collect()),
        4 => {
            // XNU cuts a number to the width of its tag, so a size of a
            // mode needs more than 8 bits (stop G103).
            assert_eq!(size, 64, "a number says its width in bits");
            Parsed::Int(i64::from_le_bytes(take(pos, 8).try_into().unwrap()))
        }
        9 => Parsed::Str(String::from_utf8(take(pos, size)).unwrap()),
        10 => Parsed::Blob(take(pos, size)),
        11 => Parsed::Bool(size != 0),
        other => panic!("type {other}"),
    }
}

/// `calculate_clock`: the pixel clock in kHz from the 16.16 refresh rate.
fn clock(mode: &Parsed) -> u64 {
    let h = mode.get("HorizontalAttributes");
    let v = mode.get("VerticalAttributes");
    let pixels = (h.int("Total") * v.int("Total")) as u64;
    let clock = (pixels * v.int("PreciseSyncRate") as u64) >> 16;
    (clock + 500) / 1000
}

/// The whole boot of I6 steps 1 to 3 in the driver's order, through the
/// registers: `SET_SHMEM` and `INITIALIZED`, `A401` with `D120` and the
/// six calls nested in it, the two dictionaries, the ack of `A401` (where
/// Linux prints "DCP booted"), then `A426`, `A449`, `A456` and `A411`
/// answered 0. The modes read back are the model's, and the driver's
/// rules accept each: a colour mode that is not virtual, RGB SDR of 8
/// bits, and the preferred mode the best score.
#[test]
fn linux_boots_iomfb_and_reads_the_modes_of_our_display() {
    let mut ap = Ap::new();
    ap.set_shmem();
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), Some(SHMEM));

    ap.push("A401", &[], 4);
    let message = ap.answer();
    let d120 = ap.callback(message);
    assert_eq!(d120.out, 0x60000 + HEADER, "D120 opens the callback region");
    assert_eq!(ap.depth(CONTEXT_CMD), 1);
    boot_1(&mut ap, &d120);
    let message = ap.answer();
    let (dicts, message) = properties(&mut ap, message);
    assert_eq!(ap.ack_of(message, "A401"), 1u32.to_le_bytes());
    // "DCP booted": `dcp_started`.
    assert_eq!(ap.depth(CONTEXT_CMD), 0);
    assert_eq!(ap.depth(CONTEXT_CB), 0);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);

    let remap = ap.call("A426", &[6, 0, 0, 0, 0, 0, 0, 0], 8);
    assert_eq!(remap, [6, 0, 0, 0, 0, 0, 0, 0]);
    ap.call("A449", &0u32.to_le_bytes(), 4);
    ap.call("A456", &[], 0);
    let main = ap.call("A411", &[], 4);
    assert_eq!(main, 0u32.to_le_bytes(), "is_main_display: 0");

    let mut expected: Vec<&str> = vec!["A401", "D120"];
    expected.extend(["A373", "A445", "A029", "A466", "A000", "A463"]);
    expected.extend(transfer_tags());
    expected.extend(["A426", "A449", "A456", "A411"]);
    assert_eq!(ap.script, expected);

    let attributes = parse(&dicts["DisplayAttributes"]);
    assert_eq!(attributes.int("MaxHorizontalImageSize"), 53);
    assert_eq!(attributes.int("MaxVerticalImageSize"), 30);
    let Parsed::Array(modes) = parse(&dicts["TimingElements"]) else {
        panic!("TimingElements is an array")
    };
    assert_eq!(modes.len(), MODES.len());
    let mut best = None;
    for (parsed, mode) in modes.iter().zip(MODES) {
        assert_eq!(parsed.get("IsVirtual"), &Parsed::Bool(false));
        assert_eq!(parsed.int("ID"), i64::from(mode.id));
        let h = parsed.get("HorizontalAttributes");
        let v = parsed.get("VerticalAttributes");
        assert_eq!(h.int("Active"), i64::from(mode.horizontal.active));
        assert_eq!(v.int("Active"), i64::from(mode.vertical.active));
        assert_eq!(v.int("PreciseSyncRate") >> 16, 60);
        let Parsed::Array(colors) = parsed.get("ColorModes") else {
            panic!("ColorModes is an array")
        };
        let color = &colors[0];
        assert_eq!(color.get("IsVirtual"), &Parsed::Bool(false));
        assert_eq!(color.int("ID"), i64::from(COLOR_MODE));
        assert_eq!((color.int("EOTF"), color.int("PixelEncoding")), (0, 0));
        assert!((8..=10).contains(&color.int("Depth")));
        assert!(color.int("Colorimetry") < 17 && color.int("DynamicRange") < 2);
        let score = parsed.int("Score")
            | if parsed.get("IsPreferred") == &Parsed::Bool(true) {
                1 << 32
            } else {
                0
            };
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, h.int("Active")));
        }
    }
    assert_eq!(
        best.unwrap().1,
        1024,
        "the boot framebuffer's width is preferred"
    );
    let clocks: Vec<u64> = modes.iter().map(clock).collect();
    assert_eq!(clocks, [64_996, 74_250, 148_500]);
}

/// The serializer's bytes: the header word, each tag aligned to four
/// bytes with its size, type and last bit, an integer's eight bytes, a
/// string without a terminator, a bool in its size; and it reads back.
#[test]
fn the_0xd3_format_has_its_header_tags_and_alignment() {
    let value = dict::Value::dict([
        ("ab", dict::Value::Int(-2)),
        ("c", dict::Value::Bool(true)),
        (
            "d",
            dict::Value::Array(vec![
                dict::Value::Blob(vec![9, 8, 7]),
                dict::Value::String("xyz".into()),
            ]),
        ),
    ]);
    let bytes = dict::serialize(&value);
    let word = |n: usize| u32::from_le_bytes(bytes[n..n + 4].try_into().unwrap());
    assert_eq!(word(0), 0xd3);
    assert_eq!(
        word(4),
        3 | (1 << 24) | dict::LAST,
        "a dictionary of three pairs"
    );
    assert_eq!(word(8), 2 | (9 << 24), "the key ab");
    assert_eq!(&bytes[12..14], b"ab");
    assert_eq!(word(16), 64 | (4 << 24), "aligned to four, 64 bits wide");
    assert_eq!(i64::from_le_bytes(bytes[20..28].try_into().unwrap()), -2);
    assert_eq!(word(28), 1 | (9 << 24), "the key c");
    assert_eq!(word(36), 1 | (11 << 24), "true");
    assert_eq!(
        parse(&bytes),
        Parsed::Dict(vec![
            ("ab".into(), Parsed::Int(-2)),
            ("c".into(), Parsed::Bool(true)),
            (
                "d".into(),
                Parsed::Array(vec![Parsed::Blob(vec![9, 8, 7]), Parsed::Str("xyz".into())])
            ),
        ])
    );
    let long = transfer(&V13_5, "k", &[7; 5000]);
    let tags: Vec<&str> = long.iter().map(|cb| cb.tag.as_str()).collect();
    assert_eq!(tags, ["D126", "D127", "D127", "D128"]);
    assert_eq!(long[0].input, 5000u32.to_le_bytes());
    assert_eq!(long[2].input[CHUNK..], [0x00, 0x10, 0, 0, 0x88, 0x03, 0, 0]);
}

/// Stop D12 of card #2821: `A000` late_init_signal returns a bool (T2,
/// m1n1 `ipc.py`), and the 13.5 driver ends its start when it is false
/// (its log line of `start_hardware_boot`). The model answers true, inside
/// `D120` as the driver calls it, with the argument that Linux sends.
#[test]
fn late_init_signal_answers_true() {
    let mut ap = Ap::new();
    ap.set_shmem();
    ap.push("A401", &[], 4);
    let message = ap.answer();
    let _d120 = ap.callback(message);
    let answer = ap.call("A000", &1u32.to_le_bytes(), 4);
    assert_eq!(answer, 1u32.to_le_bytes(), "late_init_signal: true");
}

/// Card #2821: `A463` setDisplayRefreshProperties returns a bool (T2), and
/// the 13.5 driver answers `D120` start_hardware_boot false when it is
/// false. The model answers true, inside `D120` as the driver calls it.
#[test]
fn set_display_refresh_properties_answers_true() {
    let mut ap = Ap::new();
    ap.set_shmem();
    ap.push("A401", &[], 4);
    let message = ap.answer();
    let _d120 = ap.callback(message);
    let answer = ap.call("A463", &[], 4);
    assert_eq!(
        answer,
        1u32.to_le_bytes(),
        "setDisplayRefreshProperties: true"
    );
}

/// Card #2812, stop D8. The ack of a call names its context and nothing
/// else, also for a call made inside a callback: the 13.5 driver takes
/// the bits above the context for the status of its call and fails on any
/// that is set. The output is where the AP wrote the call
/// (`dcp_tx_offset`), and the callback region keeps the open callback
/// alone. The call here is at an offset that is no multiple of 64, as
/// that driver packs its packets; the offsets and the output are made up.
#[test]
fn the_ack_of_a_call_names_its_context_and_nothing_else() {
    let mut ap = Ap::new();
    ap.set_shmem();
    ap.push("A401", &[], 4);
    let message = ap.answer();
    let d120 = ap.callback(message);
    let region = ap.peek(0x60000, 0x100);
    // `A000` inside `D120`, in the callback context, right after the 16
    // bytes of `A401`.
    let one = 1u32.to_le_bytes();
    let mut packet = wire_tag("A000").to_vec();
    packet.extend_from_slice(&4u32.to_le_bytes());
    packet.extend_from_slice(&4u32.to_le_bytes());
    packet.extend_from_slice(&one);
    packet.extend_from_slice(&[0xee; 4]);
    ap.poke(0x10, &packet);
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_CB, 20, 0x10, false));
    let message = ap.answer();
    assert_eq!(message, ack(CONTEXT_CB));
    assert_eq!(message >> 16, 0, "no offset and no length");
    assert_eq!(ap.peek(0x10, 16), packet[..16], "the call as it was");
    assert_eq!(ap.peek(0x20, 4), one, "the output after the input");
    assert_eq!(ap.peek(0x60000, 0x100), region, "nothing in the region");
    // The same from Linux's side, which aligns its packets.
    ap.push("A000", &one, 4);
    let message = ap.answer();
    assert_eq!(message, ack(CONTEXT_CB));
    assert_eq!(ap.ack_of(message, "A000"), one);
    assert_eq!(ap.peek(0x60000, 0x100), region);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 1, "A401 stays open");
    // An ack with no callback waiting, and an unknown type, are dropped.
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_CMD, 0, 0, true));
    send(&mut ap.asc, ENDPOINT, 0xf);
    assert_eq!(poll(&mut ap.asc), vec![]);
    ap.ack(&d120, &[1]);
    let message = ap.answer();
    assert_eq!(ap.callback(message).tag, "D126", "the model goes on");
}

/// A call outside the table is acked with zeros, and an `A408` whose
/// request is not the size of 13.5's is declined with a status of 1.
#[test]
fn an_unknown_call_gets_zeros_and_a_swap_it_cannot_read_is_declined() {
    let mut ap = Ap::new();
    ap.set_shmem();
    assert_eq!(ap.call("A999", &[1, 2, 3, 4], 8), vec![0; 8]);
    let out = ap.call("A408", &[0; 16], 12);
    assert_eq!(u32::from_le_bytes(out[5..9].try_into().unwrap()), 1);
    assert!(ap.asc.scanout().unwrap().lock().is_none());
}

/// A packet whose lengths, written by the guest, do not agree with the
/// message or do not fit in the shared memory is refused: no answer, no
/// frame, nothing allocated for it.
#[test]
fn a_packet_that_disagrees_with_its_message_or_overflows_is_refused() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let header = |tag: &str, in_len: u32, out_len: u32| {
        let mut packet = wire_tag(tag).to_vec();
        packet.extend_from_slice(&in_len.to_le_bytes());
        packet.extend_from_slice(&out_len.to_le_bytes());
        packet
    };
    // An output of almost 4 GiB, with the message's length its own.
    ap.poke(0, &header("A999", 0, u32::MAX - 12));
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_CB, u32::MAX, 0, false));
    // The same with a message's length that is not the packet's.
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_CMD, 12, 0, false));
    // A packet that fits where it is written but not where its ack goes.
    ap.poke(0xff00, &header("A999", 0, 0xa0000));
    send(
        &mut ap.asc,
        ENDPOINT,
        msg(CONTEXT_CB, 0xa000c, 0xff00, false),
    );
    assert_eq!(poll(&mut ap.asc), vec![]);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);
    // A call that fits is still answered.
    assert_eq!(ap.call("A999", &[1, 2, 3, 4], 8), vec![0; 8]);
}

/// A snapshot in the middle of the boot, inside `D120`, restores into a
/// fresh DCP that finishes it; a section from before card Z25 restores
/// with no IOMFB; a reset forgets the shared memory.
#[test]
fn a_snapshot_inside_the_boot_finishes_it_after_a_restore() {
    let mut ap = Ap::new();
    ap.set_shmem();
    ap.push("A401", &[], 4);
    let message = ap.answer();
    let d120 = ap.callback(message);
    ap.call("A373", &[], 0);
    let saved = ap.asc.save_state().unwrap();

    let mut fresh = dcp(&ap.memory);
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 1);
    let one = 1u32.to_le_bytes();
    for (tag, input, out_len) in [
        ("A445", &[][..], 4),
        ("A029", &[][..], 0),
        ("A466", &one[..], 0),
        ("A000", &one[..], 4),
        ("A463", &[][..], 4),
    ] {
        ap.call(tag, input, out_len);
    }
    ap.ack(&d120, &[1]);
    let message = ap.answer();
    let (dicts, message) = properties(&mut ap, message);
    assert_eq!(dicts.len(), elements::dictionaries().len());
    ap.ack_of(message, "A401");

    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    old.as_object_mut().unwrap().remove("iomfb");
    ap.asc
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), None);
    ap.asc.restore_state(&saved).unwrap();
    crate::Resettable::reset(&mut ap.asc).unwrap();
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), None);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);
}

/// The frame time of the modes of ours, all at 60 Hz.
const FRAME: u64 = 1_000_000_000 / 60;

/// Where the test puts a surface, a bus address of `disp0_dart`.
const SURFACE: u64 = 0x4000;

/// The memory that `disp0_dart` shows the display.
fn surfaces(memory: &Memory) -> DmaRead {
    let memory = memory.clone();
    Arc::new(move |iova: u64, bytes: &mut [u8]| {
        let memory = memory.lock().unwrap();
        let Some(slot) = memory.get(iova as usize..iova as usize + bytes.len()) else {
            return false;
        };
        bytes.copy_from_slice(slot);
        true
    })
}

/// Card #2821, stop D16. The record of a completed swap says that the
/// swap was shown, in the byte after its ID, and in nothing else: with a
/// 0 there the 13.5 kernel unmaps the surfaces that the display reads.
#[test]
fn a_completed_swap_says_that_it_was_shown() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let id = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND,
            background: 0xff00_0000,
            layers: [None; scanout::SURFACES],
            clear: false,
        },
    );
    // The blank after the one that saw the swap.
    ap.asc.tick(FRAME / 2);
    ap.asc.tick(FRAME);
    let got = poll(&mut ap.asc);
    assert_eq!(got.len(), 1);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), id);
    assert_eq!(scanout::COMPLETE_SHOWN, 4, "the byte after the swap ID");
    assert_eq!(input[scanout::COMPLETE_SHOWN], 1);
    assert_eq!(times(&input), [0, FRAME, FRAME].map(ticks));
    no_more_than_the_times(&input);
}

/// `ns` in ticks of the 24 MHz counter of the AP.
fn ticks(ns: u64) -> u64 {
    (u128::from(ns) * 24 / 1000) as u64
}

/// The three times of the input of a `D589`: a frame before it, and twice
/// its own.
fn times(input: &[u8]) -> [u64; 3] {
    let [one, two] = scanout::COMPLETE_TIMES;
    [scanout::COMPLETE_FRAME, one, two]
        .map(|at| u64::from_le_bytes(input[at..at + 8].try_into().unwrap()))
}

/// The input of a `D589` has the swap ID, the flag and the times, whose
/// places are those of the trace of a real DCP (card #2997), and zeros.
fn no_more_than_the_times(input: &[u8]) {
    let mut rest = input.to_vec();
    rest[..=scanout::COMPLETE_SHOWN].fill(0);
    rest[0x27..0x2f].fill(0);
    rest[0x37..0x47].fill(0);
    assert!(rest.iter().all(|b| *b == 0));
}

/// `A407` and `A408` as `dcp_swap_started` makes them: the swap ID that
/// `A407` answers goes into the request, which `A408` acks with 0.
fn swap(ap: &mut Ap, mut swap: scanout::Swap) -> u32 {
    let start = ap.call(
        "A407",
        &[0; scanout::START_SIZE],
        scanout::START_SIZE as u32,
    );
    let id = u32::from_le_bytes(start[..4].try_into().unwrap());
    assert_eq!(
        &start[scanout::L13_5.start_ret..],
        &[0; 4],
        "swap_start returns 0"
    );
    swap.id = id;
    let out = ap.call("A408", &swap.encode(&scanout::L13_5), 12);
    assert_eq!(
        u32::from_le_bytes(out[5..9].try_into().unwrap()),
        0,
        "the swap is taken"
    );
    id
}

/// One surface of `width` by `height` at [`SURFACE`] in `format`, shown
/// at (`x`, `y`) in its own size.
fn layer(format: u32, width: u32, height: u32, x: u32, y: u32) -> scanout::Layer {
    scanout::Layer {
        address_format: scanout::ADDRESS_LINEAR,
        second_plane: 0,
        iova: SURFACE,
        format,
        stride: width * 4,
        width,
        height,
        src: scanout::Rect {
            x: 0,
            y: 0,
            w: width,
            h: height,
        },
        dst: scanout::Rect {
            x,
            y,
            w: width,
            h: height,
        },
        premultiplied: format == scanout::FORMAT_BGRA,
    }
}

/// `dcpep_handle_cb` on the asynchronous context: the callback's tag and
/// input, read where the DCP wrote them.
fn async_callback(ap: &mut Ap, message: u64) -> (String, Vec<u8>) {
    assert_eq!(message & 0xf, TYPE_MSG);
    assert_eq!(message & MSG_ACK, 0);
    assert_eq!((message >> 8) & 0xf, u64::from(CONTEXT_ASYNC));
    let at = channel_offset(CONTEXT_ASYNC).unwrap() + ((message >> 16) & 0xffff);
    let header = ap.peek(at, HEADER as usize);
    let in_len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    assert_eq!(message >> 32, HEADER + in_len as u64);
    (
        tag_of(header[..4].try_into().unwrap()),
        ap.peek(at + HEADER, in_len),
    )
}

/// I6 steps 4 and 5 (card Z26): `A412` sets 1280x720, the first swap
/// clears the surfaces to black as `iomfb_flush` does and puts the scene
/// on the display, a second one shows a surface of `XRGB8888` read
/// through `disp0_dart` at its place, and each swap completes with
/// `D589` on the asynchronous context at a vertical blank of the mode,
/// one at a time: the second waits for the ack of the first.
#[test]
fn a_mode_set_and_two_swaps_change_the_frame_and_complete_at_the_blanks() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let scanout = ap.asc.scanout().unwrap();
    assert!(
        scanout.lock().is_none(),
        "the boot framebuffer until a swap"
    );
    assert_eq!(ap.asc.iomfb().unwrap().mode().horizontal.active, 1024);

    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(2u32.to_le_bytes());
    assert_eq!(ap.call("A412", &mode, 4), vec![0; 4]);
    assert_eq!(ap.asc.iomfb().unwrap().mode().horizontal.active, 1280);
    assert!(scanout.lock().is_none(), "a mode set alone swaps nothing");

    // The first flush: every surface off, the background black.
    let first = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 0x7,
            background: 0xff00_0000,
            layers: [None; scanout::SURFACES],
            clear: false,
        },
    );
    let scene = scanout.lock().clone().unwrap();
    assert_eq!((scene.width, scene.height), (1280, 720));
    assert!(scene.layers.iter().all(Option::is_none));

    // A surface of 8 by 2 at (100, 50): blue, green, red, X.
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x8000]));
    for (n, pixel) in memory.lock().unwrap()[SURFACE as usize..SURFACE as usize + 64]
        .chunks_mut(4)
        .enumerate()
    {
        pixel.copy_from_slice(&[n as u8, 0x20, 0x30, 0]);
    }
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 100, 50));
    let second = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 1,
            background: 0,
            layers,
            clear: false,
        },
    );
    assert_eq!(second, first + 1, "swap IDs count up");
    let scene = scanout.lock().clone().unwrap();
    let pixels = scanout::compose(&scene, &surfaces(&memory), &mut |w| panic!("{w}"));
    assert_eq!(pixels.len(), 1280 * 720 * 4);
    let at = |x: usize, y: usize| &pixels[(y * 1280 + x) * 4..(y * 1280 + x) * 4 + 3];
    assert_eq!(at(100, 50), [0, 0x20, 0x30]);
    assert_eq!(at(107, 51), [15, 0x20, 0x30]);
    assert_eq!(at(108, 51), [0, 0, 0], "the background beside it");
    assert_eq!(at(99, 50), [0, 0, 0]);

    // The blanks fall on multiples of the frame time.
    ap.asc.tick(FRAME / 2);
    assert_eq!(poll(&mut ap.asc), vec![], "no D589 before the blank");
    ap.asc.tick(FRAME);
    let got = poll(&mut ap.asc);
    assert_eq!(got.len(), 1);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(input.len(), scanout::COMPLETE_SIZE);
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), first);
    assert_eq!(input[scanout::COMPLETE_SHOWN], 1, "the swap was shown");
    ap.asc.tick(2 * FRAME + 1);
    assert_eq!(poll(&mut ap.asc), vec![], "one D589 waits for its ack");
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    ap.asc.tick(2 * FRAME + 2);
    let got = poll(&mut ap.asc);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), second);
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
    ap.asc.tick(10 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![], "nothing owed, nothing sent");
}

/// G510 (card #3046), mark TR: a blank completes every swap that came before
/// it, in their order and each after the ack of the one before, so more swaps
/// than blanks make no queue. A swap that comes after the blank waits for the
/// next one.
#[test]
fn a_blank_completes_every_swap_before_it() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let black = || scanout::Swap {
        id: 0,
        mask: scanout::SET_BACKGROUND | 0x7,
        background: 0xff00_0000,
        layers: [None; scanout::SURFACES],
        clear: false,
    };
    let ids = [0; 3].map(|_| swap(&mut ap, black()));
    ap.asc.tick(FRAME / 2);
    assert_eq!(poll(&mut ap.asc), vec![], "no D589 before the blank");
    let mut late = 0;
    for (n, id) in ids.into_iter().enumerate() {
        let now = FRAME + n as u64;
        ap.asc.tick(now);
        let message = ap.answer();
        let (tag, input) = async_callback(&mut ap, message);
        assert_eq!((tag.as_str(), le32(&input, 0)), ("D589", id));
        ap.asc.tick(now);
        assert_eq!(poll(&mut ap.asc), vec![], "one D589 waits for its ack");
        if n == 0 {
            late = swap(&mut ap, black());
        }
        send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    }
    ap.asc.tick(FRAME + 10);
    assert_eq!(poll(&mut ap.asc), vec![], "a swap after the blank");
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
    ap.asc.tick(2 * FRAME);
    let message = ap.answer();
    let (_, input) = async_callback(&mut ap, message);
    assert_eq!(le32(&input, 0), late);
}

/// Stops G163 and G165 (card #2973): the 13.5 driver calls `A500` before it
/// takes the DCP's power away. Nothing follows its ack, whatever is owed,
/// and while the DCP is awake a swap completes only at the blank of a frame
/// without a call, for `A500` may follow a call. The driver's completion
/// makes its own `A500` on context 1, whose packet is at 0x20000, before it
/// acks the `D589`. (`afk/tests.rs` has the power down between.)
#[test]
fn no_swap_completes_between_a_call_and_the_idle_that_follows_it() {
    let mut ap = Ap::new();
    ap.set_shmem();
    assert!(ap.call("A500", &[0; 4], 0).is_empty(), "nothing is owed");
    let black = scanout::Swap {
        id: 0,
        mask: scanout::SET_BACKGROUND | 0x7,
        background: 0xff00_0000,
        layers: [None; scanout::SURFACES],
        clear: false,
    };
    let id = swap(&mut ap, black);
    ap.call("A500", &[0; 4], 0);
    for blank in 1..4 {
        ap.asc.tick(blank * FRAME);
        assert_eq!(poll(&mut ap.asc), vec![], "at rest");
    }
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);

    ap.call("A411", &[], 4);
    ap.asc.tick(5 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![], "a call in this frame");
    ap.asc.tick(6 * FRAME);
    let message = ap.answer();
    let (tag, input) = async_callback(&mut ap, message);
    assert_eq!((tag.as_str(), le32(&input, 0)), ("D589", id));

    // Inside the completion, on context 1.
    let mut packet = wire_tag("A500").to_vec();
    packet.extend([4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    ap.poke(0x20000, &packet);
    send(&mut ap.asc, ENDPOINT, msg(1, 16, 0, false));
    assert_eq!(ap.answer(), msg(1, 0, 0, true), "the ack of context 1");
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
}

/// A mode set after the first swap changes the size of the frame, and a
/// swap of `clear` takes every surface off.
#[test]
fn a_mode_set_resizes_the_scene_and_clear_empties_it() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let mut layers = [None; scanout::SURFACES];
    layers[1] = Some(layer(scanout::FORMAT_RGBA, 4, 4, 0, 0));
    swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 2,
            background: 0,
            layers,
            clear: false,
        },
    );
    let scanout = ap.asc.scanout().unwrap();
    assert_eq!(scanout.lock().as_ref().unwrap().width, 1024);
    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(3u32.to_le_bytes());
    ap.call("A412", &mode, 4);
    let scene = scanout.lock().clone().unwrap();
    assert_eq!((scene.width, scene.height), (1920, 1080));
    assert!(scene.layers[1].is_some());
    // A mode that is not ours keeps the display as it is.
    let mut other = COLOR_MODE.to_le_bytes().to_vec();
    other.extend(9u32.to_le_bytes());
    assert_eq!(ap.call("A412", &other, 4), 1u32.to_le_bytes());
    assert_eq!(ap.asc.iomfb().unwrap().mode().id, 3);
    swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND,
            background: 0xff00_0000,
            layers: [None; scanout::SURFACES],
            clear: true,
        },
    );
    assert!(
        scanout
            .lock()
            .as_ref()
            .unwrap()
            .layers
            .iter()
            .all(Option::is_none)
    );
}

/// The formats of I7 and the blend: `ABGR8888` with half alpha over the
/// background, not premultiplied; `ARGB2101010` to 8 bits; a surface
/// scaled to twice its size takes the nearest pixel; a surface outside
/// what `disp0_dart` maps shows nothing and warns.
#[test]
fn the_formats_of_a_desktop_blend_scale_and_a_missing_surface_warns() {
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x8000]));
    let read = surfaces(&memory);
    let base = SURFACE as usize;
    // Red, green, blue, alpha 0x80.
    memory.lock().unwrap()[base..base + 4].copy_from_slice(&[0xff, 0x00, 0x40, 0x80]);
    let mut scene = scanout::Scene::new(4, 4);
    scene.background = 0xff00_00ff;
    let mut over = layer(scanout::FORMAT_RGBA, 1, 1, 1, 1);
    over.premultiplied = false;
    scene.layers[0] = Some(over);
    let pixels = scanout::compose(&scene, &read, &mut |w| panic!("{w}"));
    let at =
        |pixels: &[u8], x: usize, y: usize| pixels[(y * 4 + x) * 4..(y * 4 + x) * 4 + 3].to_vec();
    assert_eq!(at(&pixels, 0, 0), [0xff, 0, 0], "the background is blue");
    // Blue 0x40 * 0x80/255 + 0xff * 0x7f/255, green 0, red 0xff * 0x80/255.
    assert_eq!(at(&pixels, 1, 1), [0x20 + 0x7f, 0, 0x80]);

    // A 10-bit word: red 0x3ff, green 0x200, blue 0, alpha 3.
    let word: u32 = (3 << 30) | (0x3ff << 20) | (0x200 << 10);
    memory.lock().unwrap()[base..base + 4].copy_from_slice(&word.to_le_bytes());
    let mut deep = layer(scanout::FORMAT_L10R, 1, 1, 0, 0);
    deep.premultiplied = false;
    scene.layers[0] = Some(deep);
    let pixels = scanout::compose(&scene, &read, &mut |w| panic!("{w}"));
    assert_eq!(at(&pixels, 0, 0), [0, 0x80, 0xff]);

    // 2 by 1 shown as 4 by 2.
    memory.lock().unwrap()[base..base + 8].copy_from_slice(&[1, 1, 1, 0xff, 2, 2, 2, 0xff]);
    let mut wide = layer(scanout::FORMAT_BGRA, 2, 1, 0, 0);
    wide.dst = scanout::Rect {
        x: 0,
        y: 2,
        w: 4,
        h: 2,
    };
    scene.layers[0] = Some(wide);
    let pixels = scanout::compose(&scene, &read, &mut |w| panic!("{w}"));
    assert_eq!(at(&pixels, 1, 3), [1, 1, 1]);
    assert_eq!(at(&pixels, 2, 2), [2, 2, 2]);

    let mut gone = layer(scanout::FORMAT_BGRA, 2, 1, 0, 0);
    gone.iova = 0x10_0000;
    scene.layers[0] = Some(gone);
    let mut warned = Vec::new();
    let pixels = scanout::compose(&scene, &read, &mut |w| warned.push(w));
    assert_eq!(at(&pixels, 0, 0), [0xff, 0, 0]);
    assert_eq!(warned.len(), 1, "{warned:?}");
    let mut odd = layer(fourcc_of(b"v024"), 2, 1, 0, 0);
    odd.iova = SURFACE;
    scene.layers[0] = Some(odd);
    let mut warned = Vec::new();
    scanout::compose(&scene, &read, &mut |w| warned.push(w));
    assert_eq!(warned.len(), 1, "{warned:?}");
}

/// Stop G162 (card #2973): a surface of an extended range colour plane and
/// an alpha plane, as the window server of 13.5 shows its frame. The
/// request names the second plane's place, the rows are as wide as the
/// tiles, the colours are clamped to the display's range, and the alpha
/// blends over the background. Another layout of it is not shown.
#[test]
fn a_surface_of_two_planes_shows_its_colours_and_its_alpha() {
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x8000]));
    let word = |r: u32, g: u32, b: u32| (r << 20 | g << 10 | b).to_le_bytes();
    let second = 0x400;
    {
        let mut bytes = memory.lock().unwrap();
        let mut put = |x: usize, y: usize, colour: [u8; 4], alpha: u8| {
            let at = SURFACE as usize + y * 32 + x;
            bytes[SURFACE as usize + (y * 32 + x) * 4..][..4].copy_from_slice(&colour);
            bytes[at + second] = alpha;
        };
        put(0, 0, word(894, 384, 384 + 2 * 0x40), 255);
        put(17, 1, word(1023, 0, 384), 255);
        put(1, 1, word(384, 384, 384), 0);
    }
    assert_eq!(
        scanout::FORMAT_PLANES_LOSSLESS,
        u32::from_be_bytes(*b"&b38")
    );
    let mut planes = layer(scanout::FORMAT_PLANES_LOSSLESS, 18, 2, 0, 0);
    planes.address_format = scanout::ADDRESS_INTERCHANGE;
    planes.second_plane = second as u32;
    let mut request = scanout::Swap {
        id: 1,
        mask: 1,
        background: 0,
        layers: [None; scanout::SURFACES],
        clear: false,
    };
    request.layers[0] = Some(planes);
    let parsed = scanout::Swap::parse(&scanout::L13_5, &request.encode(&scanout::L13_5)).unwrap();
    assert_eq!(parsed, request);
    let mut scene = scanout::Scene::new(18, 2);
    scene.background = 0xff10_2030;
    scene.apply(&parsed);
    let read = surfaces(&memory);
    let pixels = scanout::compose(&scene, &read, &mut |w| panic!("{w}"));
    let at = |x: usize, y: usize| &pixels[(y * 18 + x) * 4..][..3];
    assert_eq!(at(0, 0), [0x40, 0, 0xff]);
    assert_eq!(at(17, 1), [0, 0, 0xff], "clamped");
    assert_eq!(at(1, 1), [0x30, 0x20, 0x10], "the background under alpha 0");

    planes.address_format = scanout::ADDRESS_GPU_TILED;
    scene.layers[0] = Some(planes);
    let mut warned = Vec::new();
    scanout::compose(&scene, &read, &mut |w| warned.push(w));
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("G162"), "{warned:?}");
}

fn fourcc_of(code: &[u8; 4]) -> u32 {
    scanout::fourcc(code)
}

/// The DCP's state in the snapshot (card Z26): a snapshot with a scene, a
/// mode and a swap owed restores into a fresh DCP whose display shows the
/// same scene and which completes the swap at the next blank; a section
/// from before card Z26 restores with no scene; a reset forgets it.
#[test]
fn a_snapshot_keeps_the_scene_the_mode_and_the_swap_owed() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(2u32.to_le_bytes());
    ap.call("A412", &mode, 4);
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 16, 16, 8, 8));
    let id = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 1,
            background: 0xff10_2030,
            layers,
            clear: false,
        },
    );
    ap.asc.tick(FRAME / 3);
    let scene = ap.asc.scanout().unwrap().lock().clone();
    let saved = ap.asc.save_state().unwrap();

    let mut fresh = dcp(&ap.memory);
    assert!(fresh.scanout().unwrap().lock().is_none());
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert_eq!(ap.asc.scanout().unwrap().lock().clone(), scene);
    assert_eq!(ap.asc.iomfb().unwrap().mode().id, 2);
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
    ap.asc.tick(FRAME);
    let got = poll(&mut ap.asc);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), id);

    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let iomfb = old["iomfb"].as_object_mut().unwrap();
    for key in ["mode", "scene", "swap_id", "owed", "completing", "blank"] {
        iomfb.remove(key);
    }
    ap.asc
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(ap.asc.scanout().unwrap().lock().is_none());
    assert_eq!(ap.asc.iomfb().unwrap().mode().id, 1);
    ap.asc.restore_state(&saved).unwrap();
    crate::Resettable::reset(&mut ap.asc).unwrap();
    assert!(ap.asc.scanout().unwrap().lock().is_none());
}

/// `dcp_set_power_state_req` with `unklong`. The answer is the power in
/// its first word, without which the 13.5 driver idles the DCP while the
/// display is on (stop G168, card #2988), and a return of 0.
fn set_power_state(ap: &mut Ap, on: bool) {
    let mut req = u64::from(on).to_le_bytes().to_vec();
    req.extend([0; 4]);
    let answer = [u8::from(on), 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(ap.call("A472", &req, 8), answer, "the power, a return of 0");
}

/// `iomfb_poweroff` (card Z27): the swap that clears every surface to a
/// black background, `A467` with the client's `flag2`, `A457` and `A472`
/// with 0.
fn power_off(ap: &mut Ap) {
    swap(
        ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 0xf,
            background: 0xff00_0000,
            layers: [None; scanout::SURFACES],
            clear: false,
        },
    );
    let mut client = [0u8; 20];
    client[13] = 1;
    let out = ap.call("A467", &client, 20);
    assert_eq!(out[..16], client[..16], "the client as it came");
    assert_eq!(out[16..], [0; 4], "a return of 0");
    ap.call("A457", &[0; 4], 4);
    set_power_state(ap, false);
}

/// `iomfb_poweron` of an external display: `A410` with the handle 2,
/// `A441` of adaptive sync with three values, `A472` with 1.
fn power_on(ap: &mut Ap) {
    ap.call("A410", &2u32.to_le_bytes(), 4);
    let mut param = vec![0u8; 40];
    param[36..].copy_from_slice(&3u32.to_le_bytes());
    ap.call("A441", &param, 4);
    set_power_state(ap, true);
}

/// The two words that the DCP keeps at +0x80000 of the shared memory, as
/// the driver reads them: the display is on, and the last completed swap.
fn shared(ap: &Ap) -> (u32, u32) {
    let words = ap.peek(SHARED, 8);
    (le32(&words, 0), le32(&words, 4))
}

/// Stop G220 (card #2997): the words follow the trace of a real DCP. They
/// are zeros until the ack of `A401`, the first is 1 from there on with no
/// `A472` before it, and the second has the ID of a swap when its `D589`
/// arrives and not when the swap is asked. The 0 of a display that is off
/// is ours. The offset and the two places are those of the trace.
#[test]
fn the_shared_words_say_the_power_and_the_last_completed_swap() {
    let mut ap = Ap::new();
    ap.set_shmem();
    assert_eq!(shared(&ap), (0, 0), "before the start");
    ap.push("A401", &[], 4);
    let d120 = ap.answer();
    let d120 = ap.callback(d120);
    assert_eq!(shared(&ap), (0, 0), "inside the start");
    boot_1(&mut ap, &d120);
    let first = ap.answer();
    let (_, started) = properties(&mut ap, first);
    ap.ack_of(started, "A401");
    assert_eq!(shared(&ap), (1, 0), "on, with no swap yet");

    let black = scanout::Swap {
        id: 0,
        mask: scanout::SET_BACKGROUND | 0x7,
        background: 0xff00_0000,
        layers: [None; scanout::SURFACES],
        clear: false,
    };
    ap.asc.tick(1);
    let one = swap(&mut ap, black.clone());
    let two = swap(&mut ap, black);
    assert_eq!(shared(&ap), (1, 0), "asked, not completed");
    let frame = ap.asc.iomfb().unwrap().mode().frame_ns();
    for (blank, id) in [(1, one), (2, two)] {
        ap.asc.tick(blank * frame - 1);
        ap.asc.tick(blank * frame + 1);
        let message = ap.answer();
        let (tag, input) = async_callback(&mut ap, message);
        assert_eq!((tag.as_str(), le32(&input, 0)), ("D589", id));
        assert_eq!(shared(&ap), (1, id), "there when its D589 arrives");
        send(&mut ap.asc, ENDPOINT, ack(CONTEXT_ASYNC));
    }

    set_power_state(&mut ap, false);
    assert_eq!(shared(&ap), (0, two), "off");
    set_power_state(&mut ap, true);
    assert_eq!(shared(&ap), (1, two), "on again, the swap stays");

    // The driver bound again gives a new memory: the words come with the
    // start of the new conversation.
    ap.poke(SHARED, &[0; 8]);
    ap.set_shmem();
    assert_eq!(shared(&ap), (0, 0));
    set_power_state(&mut ap, true);
    assert_eq!(shared(&ap), (1, two));
}

/// The mode 1280x720, the first flush, and a surface of 8 by 2 at (100,
/// 50) with a swap of it still owed a `D589`: the picture of the tests of
/// card Z27, with the memory of `disp0_dart` that holds the surface.
fn picture(ap: &mut Ap) -> Memory {
    ap.set_shmem();
    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(2u32.to_le_bytes());
    ap.call("A412", &mode, 4);
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x8000]));
    memory.lock().unwrap()[SURFACE as usize..SURFACE as usize + 64].fill(0x80);
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 100, 50));
    swap(
        ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 0x7,
            background: 0xff00_0000,
            layers,
            clear: false,
        },
    );
    memory
}

/// Whether the display shows the surface of [`picture`].
fn shows_the_surface(ap: &Ap, memory: &Memory) -> bool {
    let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
    assert_eq!((scene.width, scene.height), (1280, 720));
    let pixels = scanout::compose(&scene, &surfaces(memory), &mut |w| panic!("{w}"));
    let at = (50 * 1280 + 100) * 4;
    pixels[at..at + 3] == [0x80; 3]
}

/// Stop D17 of card #2828: the close of a client of Apple's driver, as the
/// restore tool of 13.5 makes it when it ends: `A467`, `A468` and `A457`
/// with no swap that clears the surfaces and no `A472`. Each is answered,
/// `A468` with the client as it came and a return of 0 (the lengths are
/// T2's: the 16 bytes of the client and 4 of the return), none is noted as
/// a call without an answer, and the picture of the last swap stays on the
/// display.
#[test]
fn the_picture_stays_when_the_client_closes() {
    let mut ap = Ap::new();
    let memory = picture(&mut ap);
    assert!(shows_the_surface(&ap, &memory));
    let mut client = [0u8; 20];
    client[..8].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
    for tag in ["A467", "A468"] {
        let out = t2_call(&mut ap, tag, &client);
        assert_eq!(out[..16], client[..16], "{tag}: the client as it came");
        assert_eq!(out[16..], [0; 4], "{tag}: a return of 0");
    }
    t2_call(&mut ap, "A457", &[0; 4]);
    assert_eq!(ap.asc.iomfb().unwrap().noted().count(), 0);
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
    assert!(ap.asc.iomfb().unwrap().powered());
    assert!(shows_the_surface(&ap, &memory));

    // YC9: a snapshot taken after the picture, with the client gone,
    // restores the picture, and a reset takes it off the display.
    let saved = ap.asc.save_state().unwrap();
    let mut fresh = dcp(&ap.memory);
    assert!(fresh.scanout().unwrap().lock().is_none());
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert!(shows_the_surface(&ap, &memory));
    crate::Resettable::reset(&mut ap.asc).unwrap();
    assert!(ap.asc.scanout().unwrap().lock().is_none());
}

/// YC9 of MS6 (card #2833), the acceptance at the model: a snapshot taken
/// after the picture, with its swap still owed a `D589`, restores into a
/// new DCP that shows the picture, completes that swap at the next blank,
/// and takes a later swap as the first DCP would have: the next swap ID,
/// the new surface on the display and its own `D589` after the ack of the
/// first. A reset then takes the scene off the display.
#[test]
fn a_snapshot_after_the_picture_restores_it_and_a_later_swap_still_comes() {
    let mut ap = Ap::new();
    let memory = picture(&mut ap);
    assert!(shows_the_surface(&ap, &memory));
    ap.asc.tick(FRAME / 3);
    let saved = ap.asc.save_state().unwrap();

    let mut fresh = dcp(&ap.memory);
    assert!(fresh.scanout().unwrap().lock().is_none());
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert!(shows_the_surface(&ap, &memory), "the picture is back");
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
    assert!(ap.asc.iomfb().unwrap().powered());
    ap.asc.tick(FRAME);
    let got = poll(&mut ap.asc);
    assert_eq!(got.len(), 1);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    let first = u32::from_le_bytes(input[..4].try_into().unwrap());
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));

    // The later swap: the surface moves to (300, 200).
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 300, 200));
    let later = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 1,
            background: 0,
            layers,
            clear: false,
        },
    );
    assert_eq!(later, first + 1, "swap IDs count on over the restore");
    assert!(!shows_the_surface(&ap, &memory), "no longer at (100, 50)");
    let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
    let pixels = scanout::compose(&scene, &surfaces(&memory), &mut |w| panic!("{w}"));
    let at = (200 * 1280 + 300) * 4;
    assert_eq!(pixels[at..at + 3], [0x80; 3], "the later swap is shown");
    ap.asc.tick(3 * FRAME);
    let got = poll(&mut ap.asc);
    assert_eq!(got.len(), 1);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), later);
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);

    crate::Resettable::reset(&mut ap.asc).unwrap();
    assert!(ap.asc.scanout().unwrap().lock().is_none());
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
}

/// DPMS off and on (card Z27, I7). `A472` with 0 makes the display black
/// at the mode's size and keeps the scene, which `A472` with 1 shows
/// again. Then the driver's `iomfb_poweroff`: its clear swap, `A467`,
/// which answers the client and drops the swaps owed so that no `D589`
/// follows, `A457` and `A472`; and its `iomfb_poweron`, after which the
/// next flush brings the surface back.
#[test]
fn dpms_off_blacks_the_display_and_on_brings_the_picture_back() {
    let mut ap = Ap::new();
    let memory = picture(&mut ap);
    assert!(ap.asc.iomfb().unwrap().powered(), "on before any A472");
    assert!(shows_the_surface(&ap, &memory));

    set_power_state(&mut ap, false);
    assert!(!ap.asc.iomfb().unwrap().powered());
    assert!(!shows_the_surface(&ap, &memory), "black while off");
    let black = ap.asc.scanout().unwrap().lock().clone().unwrap();
    assert!(black.layers.iter().all(Option::is_none));
    set_power_state(&mut ap, true);
    assert!(shows_the_surface(&ap, &memory), "the scene as it was");

    // The driver's power off, with the first swap still owed.
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
    power_off(&mut ap);
    assert!(!ap.asc.iomfb().unwrap().powered());
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0, "A467 drops the swaps");
    ap.asc.tick(10 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![], "no D589 after the abort");
    assert!(!shows_the_surface(&ap, &memory));

    power_on(&mut ap);
    assert!(ap.asc.iomfb().unwrap().powered());
    assert!(
        !shows_the_surface(&ap, &memory),
        "the clear swap emptied it"
    );
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 100, 50));
    let id = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 1,
            background: 0,
            layers,
            clear: false,
        },
    );
    assert!(shows_the_surface(&ap, &memory), "the flush after DPMS on");
    ap.asc.tick(11 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![], "the blank after it");
    ap.asc.tick(12 * FRAME);
    let got = poll(&mut ap.asc);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), id);
}

/// The unbind and bind of `apple-drm` (card Z27, R5). The unbind powers
/// off as DPMS does and `iomfb_shutdown` sends `A472` with 0 again; it
/// shuts nothing of RTKit down. The bind makes a new RTKit instance whose
/// wake finds the coprocessor on: the DCP answers with `HELLO`, its IOMFB
/// conversation ends with the display's power, mode and scene kept, and
/// the shared memory, the calls and the swaps owed of the old one gone,
/// so that nothing is written into memory the AP freed. The new
/// conversation starts at `SET_SHMEM`, and the power on and a flush bring
/// the picture back in the same mode.
#[test]
fn an_unbind_and_a_bind_restart_rtkit_and_keep_the_display() {
    let mut ap = Ap::new();
    let memory = picture(&mut ap);
    power_off(&mut ap);
    set_power_state(&mut ap, false);
    let epoch = ap.asc.rtkit().epoch();

    // A swap owed of the old conversation, as if the clear swap had one.
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 100, 50));
    swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 1,
            background: 0,
            layers,
            clear: false,
        },
    );
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
    let old = ap.peek(0x40000, 0x100);

    // dcp_comp_bind: RUN is set already, and apple_rtkit_wake sends INIT.
    ap.asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    send(
        &mut ap.asc,
        EP_MGMT,
        with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT)),
    );
    assert_eq!(
        poll(&mut ap.asc),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))],
        "a new AP gets HELLO"
    );
    assert_eq!(ap.asc.rtkit().epoch(), epoch + 1);
    let iomfb = ap.asc.iomfb().unwrap();
    assert_eq!(iomfb.shmem(), None, "the conversation is over");
    assert_eq!((iomfb.depth(), iomfb.owed()), (0, 0));
    assert_eq!(iomfb.mode().id, 2, "the display keeps its mode");
    assert!(!iomfb.powered(), "and its power");
    ap.asc.tick(20 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![]);
    assert_eq!(
        ap.peek(0x40000, 0x100),
        old,
        "nothing written to old memory"
    );

    rtkit_after_hello(&mut ap.asc);
    ap.channels.clear();
    ap.set_shmem();
    assert_eq!(ap.asc.iomfb().unwrap().mode().id, 2);
    power_on(&mut ap);
    assert!(
        shows_the_surface(&ap, &memory),
        "the scene the last swap left"
    );
    let id = swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 0x7,
            background: 0xff00_0000,
            layers,
            clear: false,
        },
    );
    assert!(shows_the_surface(&ap, &memory));
    ap.asc.tick(21 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![], "the blank after it");
    ap.asc.tick(22 * FRAME);
    let got = poll(&mut ap.asc);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!(tag, "D589");
    assert_eq!(u32::from_le_bytes(input[..4].try_into().unwrap()), id);
}

/// The power is in the snapshot (card Z27): a DCP saved while off
/// restores off and black, and a section from before restores on.
#[test]
fn a_snapshot_keeps_the_power() {
    let mut ap = Ap::new();
    let memory = picture(&mut ap);
    set_power_state(&mut ap, false);
    let saved = ap.asc.save_state().unwrap();
    let mut fresh = dcp(&ap.memory);
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert!(!ap.asc.iomfb().unwrap().powered());
    assert!(!shows_the_surface(&ap, &memory));

    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    old["iomfb"].as_object_mut().unwrap().remove("off");
    ap.asc
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(ap.asc.iomfb().unwrap().powered());
    assert!(shows_the_surface(&ap, &memory));
}

/// A coefficient of DRM's CTM: S31.32 in sign and magnitude.
fn ctm(value: f64) -> u64 {
    let magnitude = (value.abs() * (1u64 << 32) as f64) as u64;
    if value < 0.0 {
        magnitude | (1 << 63)
    } else {
        magnitude
    }
}

/// The colour matrix of a desktop (card Z30, I7). `iomfb_flush` of a
/// commit whose CTM changed sends `A422` at location 9 with the CTM, and
/// then the swap: here the primary plane (surface 0, `XRGB8888` over the
/// whole mode) and the overlay plane (surface 1, `ARGB8888` with half
/// alpha, premultiplied). The display blends the two and puts the result
/// through the matrix, which swaps red and blue. The matrix stays for the
/// commits that do not change it, a restart of the conversation and a
/// snapshot; the identity takes it off, a section from before the card
/// has none, and a request of another size returns 1.
#[test]
fn the_colour_matrix_of_a_422_applies_to_both_planes_blended() {
    let mut ap = Ap::new();
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x4_0000]));
    // The primary: 64 by 32, blue 0xc0, green 0x40, red 0x20, X 0. The
    // overlay at 0x2_0000: 32 by 32 of green 0x80 at alpha 0x80,
    // premultiplied.
    let overlay_at = 0x2_0000;
    {
        let mut memory = memory.lock().unwrap();
        for pixel in memory[SURFACE as usize..SURFACE as usize + 64 * 32 * 4].chunks_mut(4) {
            pixel.copy_from_slice(&[0xc0, 0x40, 0x20, 0]);
        }
        for pixel in memory[overlay_at..overlay_at + 32 * 32 * 4].chunks_mut(4) {
            pixel.copy_from_slice(&[0, 0x80, 0, 0x80]);
        }
    }
    let read = surfaces(&memory);
    ap.set_shmem();
    let swap_rb = [
        ctm(0.0),
        ctm(0.0),
        ctm(1.0),
        ctm(0.0),
        ctm(1.0),
        ctm(0.0),
        ctm(1.0),
        ctm(0.0),
        ctm(0.0),
    ];
    assert_eq!(
        ap.call("A422", &scanout::encode_matrix(9, Some(&swap_rb)), 4),
        vec![0; 4],
        "set_matrix returns 0"
    );
    assert_eq!(ap.asc.iomfb().unwrap().matrix(), Some(&swap_rb));
    assert!(
        ap.asc.scanout().unwrap().lock().is_none(),
        "a matrix alone swaps nothing: the boot framebuffer stays"
    );
    let mut primary = layer(scanout::FORMAT_BGRA, 64, 32, 0, 0);
    primary.dst.w = 1024;
    primary.dst.h = 768;
    let mut overlay = layer(scanout::FORMAT_BGRA, 32, 32, 100, 200);
    overlay.iova = overlay_at as u64;
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(primary);
    layers[1] = Some(overlay);
    swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 3,
            background: 0,
            layers,
            clear: false,
        },
    );
    let compose = |ap: &Ap| {
        let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
        scanout::compose(&scene, &read, &mut |w| panic!("{w}"))
    };
    let at = |pixels: &[u8], x: usize, y: usize| {
        pixels[(y * 1024 + x) * 4..(y * 1024 + x) * 4 + 3].to_vec()
    };
    let pixels = compose(&ap);
    // Blue, green, red in memory order: the primary's red 0x20 and blue
    // 0xc0 trade places.
    assert_eq!(at(&pixels, 0, 0), [0x20, 0x40, 0xc0]);
    assert_eq!(at(&pixels, 1023, 767), [0x20, 0x40, 0xc0]);
    // Under the overlay: 0x80 + c * 0x7f / 255 on green, c * 0x7f / 255
    // on the others, then red and blue traded.
    let under = |c: u32| (c * 0x7f / 255) as u8;
    let blended = [under(0x20), 0x80 + under(0x40), under(0xc0)];
    assert_eq!(at(&pixels, 100, 200), blended);
    assert_eq!(at(&pixels, 131, 231), blended);
    assert_eq!(at(&pixels, 132, 231), [0x20, 0x40, 0xc0]);

    // A commit that keeps the CTM swaps without `A422`; the matrix stays,
    // and stays over a new conversation.
    swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: 1,
            background: 0,
            layers,
            clear: false,
        },
    );
    ap.set_shmem();
    assert_eq!(at(&compose(&ap), 0, 0), [0x20, 0x40, 0xc0]);

    // The snapshot keeps it, and a section from before the card has none.
    let saved = ap.asc.save_state().unwrap();
    let mut fresh = dcp(&ap.memory);
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert_eq!(ap.asc.iomfb().unwrap().matrix(), Some(&swap_rb));
    assert_eq!(at(&compose(&ap), 0, 0), [0x20, 0x40, 0xc0]);
    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    old["iomfb"].as_object_mut().unwrap().remove("matrix");
    ap.asc
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert_eq!(ap.asc.iomfb().unwrap().matrix(), None);
    assert_eq!(at(&compose(&ap), 0, 0), [0xc0, 0x40, 0x20]);
    ap.asc.restore_state(&saved).unwrap();

    // Halves and a negative coefficient: grey from the three channels,
    // clamped at 0.
    let grey = [
        ctm(0.5),
        ctm(0.5),
        ctm(0.0),
        ctm(-1.0),
        ctm(0.0),
        ctm(0.0),
        ctm(0.0),
        ctm(0.0),
        ctm(2.0),
    ];
    ap.call("A422", &scanout::encode_matrix(9, Some(&grey)), 4);
    // Red 0x20 / 2 + green 0x40 / 2 = 0x30, green -0x20 clamped to 0,
    // blue 2 * 0xc0 clamped to 0xff.
    assert_eq!(at(&compose(&ap), 0, 0), [0xff, 0, 0x30]);

    // The identity, as the driver sends it without a CTM, takes it off.
    ap.call(
        "A422",
        &scanout::encode_matrix(9, Some(&scanout::IDENTITY)),
        4,
    );
    assert_eq!(ap.asc.iomfb().unwrap().matrix(), None);
    assert_eq!(at(&compose(&ap), 0, 0), [0xc0, 0x40, 0x20]);
    // `matrix_null` too.
    ap.call("A422", &scanout::encode_matrix(9, Some(&swap_rb)), 4);
    ap.call("A422", &scanout::encode_matrix(9, None), 4);
    assert_eq!(ap.asc.iomfb().unwrap().matrix(), None);
    // A request of another size.
    assert_eq!(ap.call("A422", &[0; 12], 4), 1u32.to_le_bytes());
}

/// Card YC1 of macos-m1 (MC16): the whole table of 13.5 as T2 has it. 53
/// calls and 74 callbacks, each tag once and in order, each side of a
/// packet a multiple of four bytes as T2 pads it, and the sums of T2's
/// sizes, which a row changed by hand would break.
#[test]
fn the_whole_table_is_t2s_53_calls_and_74_callbacks() {
    use table::{CALLBACKS, CALLS, METHODS, Object};
    let calls: Vec<_> = METHODS.iter().filter(|m| m.is_call()).collect();
    let callbacks: Vec<_> = METHODS.iter().filter(|m| !m.is_call()).collect();
    assert_eq!((calls.len(), callbacks.len()), (CALLS, CALLBACKS));
    assert!(METHODS.windows(2).all(|w| w[0].tag < w[1].tag));
    for method in &METHODS {
        assert_eq!(method.tag.len(), 4, "{}", method.tag);
        assert!(method.tag.starts_with(['A', 'D']), "{}", method.tag);
        assert!(method.tag[1..].bytes().all(|b| b.is_ascii_digit()));
        assert!(!method.name.is_empty());
        assert_eq!(
            (method.input % 4, method.output % 4),
            (0, 0),
            "{}",
            method.tag
        );
        assert_eq!(V13_5.method(method.tag), Some(method));
        assert_eq!(V13_5.name(method.tag), method.name);
    }
    let sum = |methods: &[&table::Method]| {
        methods
            .iter()
            .fold((0, 0), |(i, o), m| (i + m.input, o + m.output))
    };
    assert_eq!(sum(&calls), (14848, 7616));
    assert_eq!(sum(&callbacks), (19936, 1032));
    // The seven objects of the firmware, and how many methods each owns.
    let owned = |object: Object| METHODS.iter().filter(|m| m.object == object).count();
    assert_eq!(
        [
            owned(Object::UpPipeAp),
            owned(Object::UnifiedPipeline2),
            owned(Object::UpPipe2),
            owned(Object::Framebuffer),
            owned(Object::ServiceRelay),
            owned(Object::PropRelay),
            owned(Object::MemDescRelay),
        ]
        .iter()
        .sum::<usize>(),
        CALLS + CALLBACKS
    );
    assert_eq!(V13_5.method("A999"), None);
    assert_eq!(V13_5.name("A999"), "?");
}

/// The model's own table lies inside the whole one: every call it answers
/// (but `A500`, which no open text has, stop G163) and every callback it makes is there under the same tag, and where the
/// model's layouts have a size, it is T2's. The five places where the
/// model's callbacks are Linux's size and not T2's are named here, so that
/// a change of either shows (`MS6-REPORT.md`, YC1).
#[test]
fn the_models_table_lies_inside_the_whole_one_with_t2s_sizes() {
    for (tag, call) in V13_5.calls.iter().filter(|(tag, _)| *tag != "A500") {
        let method = V13_5
            .method(tag)
            .unwrap_or_else(|| panic!("{tag} {call:?}"));
        assert!(method.is_call());
    }
    for (tag, callback) in V13_5.callbacks {
        let method = V13_5
            .method(tag)
            .unwrap_or_else(|| panic!("{tag} {callback:?}"));
        assert!(!method.is_call());
    }
    let size = |tag: &str| {
        let method = V13_5.method(tag).unwrap();
        (method.input as usize, method.output as usize)
    };
    assert_eq!(size("A408").0, scanout::L13_5.submit);
    assert_eq!(
        size("A407"),
        (scanout::START_SIZE, scanout::L13_5.start_ret + 4)
    );
    assert_eq!(size("A422").0, scanout::SET_MATRIX_SIZE);
    assert_eq!(
        size("A467"),
        (scanout::L13_5.client + 4, scanout::L13_5.client + 4)
    );
    assert_eq!(size("A419"), (GAMMA_TABLE + 4, GAMMA_TABLE + 4));
    assert_eq!(size("D126").0, 4);
    assert_eq!(size("D127").0, CHUNK + 8);
    assert_eq!(size("D128").0, KEY);
    // The model's callbacks have an output of one byte, as Linux reads
    // it, where T2 pads to four, and its `D589` is Linux's record.
    for tag in ["D120", "D126", "D127", "D128"] {
        assert_eq!(size(tag).1, 4, "{tag}");
    }
    assert_eq!(size("D589"), (0x6f0, 0));
    assert_eq!(scanout::COMPLETE_SIZE, 0x6d7);
}

/// A call with T2's lengths: its input, and an output of the table's
/// length.
fn t2_call(ap: &mut Ap, tag: &str, input: &[u8]) -> Vec<u8> {
    let method = V13_5.method(tag).unwrap();
    assert_eq!(input.len(), method.input as usize, "{tag}'s input");
    ap.call(tag, input, method.output)
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// The getters of the display's size answer from the mode: the preferred
/// mode before a mode set, then the mode of `A412`. `A442` and `A443`
/// return the width and the height, `A444` writes both, and `A414` both
/// and a return of 0. None of them warns.
#[test]
fn the_getters_of_the_size_answer_from_the_mode() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let sizes = |ap: &mut Ap| {
        let width = le32(&t2_call(ap, "A442", &[]), 0);
        let height = le32(&t2_call(ap, "A443", &[]), 0);
        let size = t2_call(ap, "A444", &[0; 4]);
        assert_eq!((le32(&size, 0), le32(&size, 4)), (width, height));
        let area = t2_call(ap, "A414", &[0; 12]);
        assert_eq!((le32(&area, 0), le32(&area, 4)), (width, height));
        assert_eq!(le32(&area, 8), 0, "A414's return");
        (width, height)
    };
    assert_eq!(sizes(&mut ap), (1024, 768));
    let mut request = COLOR_MODE.to_le_bytes().to_vec();
    request.extend_from_slice(&3u32.to_le_bytes());
    assert_eq!(le32(&t2_call(&mut ap, "A412", &request), 0), 0);
    assert_eq!(sizes(&mut ap), (1920, 1080));
    assert_eq!(ap.asc.iomfb().unwrap().noted().count(), 0);
}

/// `A413` says whether the display is on: 1 before any `A472` and after
/// one with 1, 0 after one with 0, each with a return of 0.
#[test]
fn the_digital_out_state_follows_the_power() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let state = |ap: &mut Ap| {
        let out = t2_call(ap, "A413", &[0; 8]);
        assert_eq!(le32(&out, 4), 0, "A413's return");
        le32(&out, 0)
    };
    assert_eq!(state(&mut ap), 1);
    set_power_state(&mut ap, false);
    assert_eq!(state(&mut ap), 0);
    set_power_state(&mut ap, true);
    assert_eq!(state(&mut ap), 1);
}

/// Card #2828 (macos-m1 YC8): with no display connected the digital out is
/// off, before any `A472` and after one with 1. The restore tool of 13.5
/// reads `A413` of both displays and takes the first that says 1: with 1
/// from the second DCP it took that one in about half of the boots (the
/// one whose answer came first), and then sent no swap.
#[test]
fn the_digital_out_of_a_dcp_with_no_display_is_off() {
    let mut ap = Ap::without_display();
    ap.set_shmem();
    let state = |ap: &mut Ap| {
        let out = t2_call(ap, "A413", &[0; 8]);
        assert_eq!(le32(&out, 4), 0, "A413's return");
        le32(&out, 0)
    };
    assert_eq!(state(&mut ap), 0);
    set_power_state(&mut ap, true);
    assert_eq!(state(&mut ap), 0);
}

/// The return codes of T2's experiment for an external display: `A410`
/// returns 0 for the device it names, and `A419` returns 2 after the gamma
/// table, which comes back as it went.
#[test]
fn a410_returns_0_and_a419_returns_2_for_an_external_display() {
    let mut ap = Ap::new();
    ap.set_shmem();
    assert_eq!(le32(&t2_call(&mut ap, "A411", &[]), 0), 0, "external");
    assert_eq!(le32(&t2_call(&mut ap, "A410", &2u32.to_le_bytes()), 0), 0);
    let mut table: Vec<u8> = (0..GAMMA_TABLE).map(|n| n as u8).collect();
    let sent = table.clone();
    table.extend_from_slice(&[0; 4]);
    let out = t2_call(&mut ap, "A419", &table);
    assert_eq!(out[..GAMMA_TABLE], sent[..]);
    assert_eq!(le32(&out, GAMMA_TABLE), GAMMA_TABLE_RET);
    assert_eq!(GAMMA_TABLE_RET, 2);
    // An output shorter than the table's has no room for the return, and
    // the call is answered all the same.
    assert_eq!(ap.call("A419", &[], 4), vec![0; 4]);
}

/// The getters with no fact behind them answer zeros on purpose and with
/// no warning: the system type, keep-on-screen, and the default
/// framebuffer that the model does not have.
#[test]
fn the_getters_with_no_fact_answer_zeros_without_a_warning() {
    let mut ap = Ap::new();
    ap.set_shmem();
    for tag in ["A353", "A473", "A037", "A038"] {
        let method = V13_5.method(tag).unwrap();
        let out = t2_call(&mut ap, tag, &vec![0xff; method.input as usize]);
        assert_eq!(out, vec![0; method.output as usize], "{tag}");
    }
    assert_eq!(ap.asc.iomfb().unwrap().noted().count(), 0);
}

/// What the log is told, one line for each tag. A call with T2's lengths
/// says nothing. A call whose lengths are not the table's is noted and
/// answered as before. A call that the table names and the model has no
/// answer for gets zeros and its note, and so does a tag outside the
/// table. A callback's tag is no call. A new conversation starts the notes
/// again.
#[test]
fn a_length_that_disagrees_and_a_call_with_no_answer_are_noted_once() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let noted = |ap: &Ap| -> Vec<String> {
        let iomfb = ap.asc.iomfb().unwrap();
        iomfb.noted().map(str::to_owned).collect()
    };
    assert_eq!(le32(&t2_call(&mut ap, "A442", &[]), 0), 1024);
    assert!(noted(&ap).is_empty());
    // One byte of output where the table has four: the width's low byte.
    assert_eq!(ap.call("A442", &[], 1), vec![0]);
    assert_eq!(ap.call("A442", &[0; 4], 4), 1024u32.to_le_bytes());
    assert_eq!(noted(&ap), ["A442 lengths"]);
    // Named by T2, no answer of ours: twice, one note.
    for _ in 0..2 {
        assert_eq!(t2_call(&mut ap, "A446", &[]), Vec::<u8>::new());
        assert_eq!(t2_call(&mut ap, "A035", &[]), vec![0; 4]);
    }
    assert_eq!(ap.call("A999", &[], 4), vec![0; 4]);
    assert_eq!(ap.call("D111", &[], 4), vec![0; 4]);
    assert_eq!(noted(&ap), ["A035", "A442 lengths", "A446", "A999", "D111"]);
    // Every call that the table names is answered with an output of the
    // length it was given.
    for method in table::METHODS.iter().filter(|m| m.is_call()) {
        if matches!(method.tag, "A401" | "A407" | "A408") {
            continue;
        }
        let out = t2_call(&mut ap, method.tag, &vec![0; method.input as usize]);
        assert_eq!(out.len(), method.output as usize, "{}", method.tag);
    }
    assert!(
        !noted(&ap)
            .iter()
            .any(|note| note.ends_with("lengths") && note != "A442 lengths")
    );
    ap.set_shmem();
    assert!(noted(&ap).is_empty());
}

/// P3 of card YC3 (phase macos-m1, MC16, YD7): the second DCP, `dcpext`,
/// is the same coprocessor with no display. Its RTKit boots by the same
/// script, with the same endpoints, and names itself in its system log.
#[test]
fn the_second_dcp_boots_its_rtkit_by_the_script_of_the_first() {
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x20_0000]));
    let mut asc = dcp_with(&memory, false);
    assert!(!asc.running());
    boot_rtkit(&mut asc);
    assert!(asc.running());
    assert_eq!(asc.rtkit().ap_power(), PWR_ON);
    for ep in DCP_ENDPOINTS {
        assert!(asc.rtkit().is_started(ep), "endpoint {ep:#x}");
    }
    // The line of the coprocessor in the AP's system log buffer names the
    // second DCP, so a kernel log tells the two apart.
    let log = memory.lock().unwrap()[0x4000..0x10000].to_vec();
    let line = b"the second DCP is on";
    assert!(
        log.windows(line.len()).any(|w| w == line),
        "the system log names the second DCP"
    );
    let iomfb = asc.iomfb().unwrap();
    assert!(!iomfb.connected());
    assert!(iomfb.modes().is_empty());
    assert!(asc.scanout().unwrap().lock().is_none());
}

/// P3 of card YC3: the IOMFB boot of the second DCP as a script. `A401`
/// is `D120` with its six nested calls and then the ack: no dictionary of
/// modes (`D126` to `D128`) and no hotplug. The calls after the boot are
/// answered as on the first DCP. A mode set names no mode, a swap is
/// refused and owes no `D589`, and the display shows nothing, on or off.
/// A snapshot keeps the conversation.
#[test]
fn the_second_dcp_boots_iomfb_with_no_mode_and_no_hotplug() {
    let mut ap = Ap::without_display();
    ap.set_shmem();
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), Some(SHMEM));

    ap.push("A401", &[], 4);
    let message = ap.answer();
    let d120 = ap.callback(message);
    assert_eq!(d120.out, 0x60000 + HEADER, "D120 opens the callback region");
    boot_1(&mut ap, &d120);
    // The next message is the ack of `A401`: no transfer comes first.
    let message = ap.answer();
    assert_eq!(ap.ack_of(message, "A401"), 1u32.to_le_bytes());
    assert_eq!(ap.depth(CONTEXT_CMD), 0);
    assert_eq!(ap.depth(CONTEXT_CB), 0);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);
    assert_eq!(poll(&mut ap.asc), vec![], "nothing follows the boot");

    let remap = ap.call("A426", &[6, 0, 0, 0, 0, 0, 0, 0], 8);
    assert_eq!(remap, [6, 0, 0, 0, 0, 0, 0, 0]);
    ap.call("A449", &0u32.to_le_bytes(), 4);
    ap.call("A456", &[], 0);
    let main = ap.call("A411", &[], 4);
    assert_eq!(main, 0u32.to_le_bytes(), "is_main_display: 0");
    assert_eq!(
        ap.script,
        [
            "A401", "D120", "A373", "A445", "A029", "A466", "A000", "A463", "A426", "A449", "A456",
            "A411"
        ],
        "D120 is the one callback of the boot"
    );

    // `A412` with a mode of the first DCP's display: no mode here.
    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(MODES[0].id.to_le_bytes());
    assert_eq!(ap.call("A412", &mode, 4), 1u32.to_le_bytes());

    // A swap: `A407` gives its ID, `A408` refuses the request.
    let start = ap.call(
        "A407",
        &[0; scanout::START_SIZE],
        scanout::START_SIZE as u32,
    );
    let request = scanout::Swap {
        id: u32::from_le_bytes(start[..4].try_into().unwrap()),
        mask: scanout::SET_BACKGROUND | 0x7,
        background: 0xff00_0000,
        layers: [None; scanout::SURFACES],
        clear: false,
    };
    let out = ap.call("A408", &request.encode(&scanout::L13_5), 12);
    assert_eq!(
        u32::from_le_bytes(out[5..9].try_into().unwrap()),
        1,
        "the swap is refused"
    );
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
    let scanout = ap.asc.scanout().unwrap();
    assert!(scanout.lock().is_none());
    // No vertical blank brings a `D589` or a hotplug.
    for blank in 1..=4 {
        ap.asc.tick(blank * 20_000_000);
        assert_eq!(poll(&mut ap.asc), vec![]);
    }

    // The power calls are answered, and off shows no black frame either.
    set_power_state(&mut ap, false);
    assert!(scanout.lock().is_none());
    set_power_state(&mut ap, true);
    assert!(scanout.lock().is_none());

    // A snapshot goes into a second DCP of the same kind and the
    // conversation goes on.
    let state = ap.asc.save_state().unwrap();
    let mut restored = dcp_with(&ap.memory, false);
    restored.restore_state(&state).unwrap();
    ap.asc = restored;
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), Some(SHMEM));
    assert_eq!(ap.call("A411", &[], 4), 0u32.to_le_bytes());
    assert!(ap.asc.scanout().unwrap().lock().is_none());
}

/// Card #2892 (GPU YC6, stop G22, Q3 = O1, mark TR): a surface whose
/// first plane names the interchange address format (5) or the GPU's
/// tiled one (3) is read in the layout the GPU model stores a render target
/// of layout 3 or of layout 2 in, with the swizzle of a BGRA target, and
/// the twiddled format (2) shows nothing with a warning. The request
/// carries the address format there and back. A surface of our own: 96 by
/// 70 pixels, each a different colour. At that height the page tiles reach
/// past the surface's texels, so its layout 3 is rows (card #2989, G240).
#[test]
fn a_tiled_surface_is_scanned_out_in_the_gpu_models_layout() {
    use crate::apple::agx::cmdbuf::set_bits;
    use crate::apple::agx::target::{self, Format, Layout, Target};
    let t = Target::plain(0, Format::Bgra8Unorm, Layout::GpuTiled, 96, 70, SURFACE);
    let packed: Vec<u8> = (0..96 * 70u32)
        .flat_map(|n| [n as u8, (n >> 8) as u8, (n * 7) as u8, 0xff])
        .collect();
    let mut three = target::encode_target_pbe(&t);
    set_bits(&mut three, 4, 2, 3);
    let interchange = target::decode_pbe(0, &three).unwrap();
    assert_ne!(interchange, t);
    let memory: Memory = Arc::new(Mutex::new(vec![0; SURFACE as usize + t.span()]));
    let read = surfaces(&memory);

    for (format, target) in [
        (scanout::ADDRESS_INTERCHANGE, interchange),
        (scanout::ADDRESS_GPU_TILED, t),
    ] {
        target.store(&packed, &mut memory.lock().unwrap()[SURFACE as usize..]);
        let mut surface = layer(scanout::FORMAT_BGRA, 96, 70, 0, 0);
        surface.address_format = format;
        let swap = scanout::Swap {
            id: 1,
            mask: 1,
            background: 0,
            layers: [Some(surface), None, None, None],
            clear: false,
        };
        let parsed = scanout::Swap::parse(&scanout::L13_5, &swap.encode(&scanout::L13_5)).unwrap();
        assert_eq!(parsed, swap, "address format {format} there and back");
        let mut scene = scanout::Scene::new(96, 70);
        scene.apply(&parsed);
        let pixels = scanout::compose(&scene, &read, &mut |w| panic!("{w}"));
        for (x, y) in [
            (0, 0),
            (1, 0),
            (0, 1),
            (63, 63),
            (64, 0),
            (95, 69),
            (40, 66),
        ] {
            let at = (y * 96 + x) * 4;
            assert_eq!(
                pixels[at..at + 3],
                packed[at..at + 3],
                "address format {format}: ({x}, {y}) blue, green, red"
            );
        }
        if format == scanout::ADDRESS_INTERCHANGE {
            continue;
        }
        // Read as linear rows, the same bytes are another picture.
        let mut linear = surface;
        linear.address_format = scanout::ADDRESS_LINEAR;
        scene.layers[0] = Some(linear);
        let rows = scanout::compose(&scene, &read, &mut |w| panic!("{w}"));
        assert!(rows != pixels);
    }

    let mut twiddled = layer(scanout::FORMAT_BGRA, 96, 70, 0, 0);
    twiddled.address_format = scanout::ADDRESS_GPU_TWIDDLED;
    let mut scene = scanout::Scene::new(96, 70);
    scene.layers[0] = Some(twiddled);
    let mut warned = Vec::new();
    scanout::compose(&scene, &read, &mut |w| warned.push(w));
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("address format 2"), "{warned:?}");
    // A tiled surface past what `disp0_dart` maps warns too.
    let mut gone = layer(scanout::FORMAT_BGRA, 96, 70, 0, 0);
    gone.address_format = scanout::ADDRESS_INTERCHANGE;
    gone.iova = SURFACE + t.span() as u64;
    scene.layers[0] = Some(gone);
    let mut warned = Vec::new();
    scanout::compose(&scene, &read, &mut |w| warned.push(w));
    assert_eq!(warned.len(), 1, "{warned:?}");
}
