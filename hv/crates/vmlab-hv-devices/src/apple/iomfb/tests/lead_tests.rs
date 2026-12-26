//! P3 of card YC2 of MC16 (phase macos-m1): the callbacks a firmware leads
//! with, as scripts through the DCP's registers. The AP's side answers each
//! callback as Linux's `apple-dcp` of the fork at `asahi-7.3.4-2` does
//! (`iomfb_v13_3.c`: the handler of each tag; `iomfb_template.c`: the
//! nested calls of `D100` and `D206`), and the lengths and the layouts are
//! checked against T2 (m1n1 v1.9.9, `ipc.py` at 13.5). Written from those
//! facts, nothing copied.

use super::*;
use crate::apple::afk::edid;
use lead::{Group, Lead};

/// The size of the block of `D576` at 13.5, which no text describes.
const HOTPLUG_BLOCK: usize = 0x4c;

/// Every callback that the model can make, in an order of ours (mark D).
const FULL: [&str; 36] = [
    "D108", "D109", "D110", "D111", "D112", "D113", "D100", "D206", "D207", "D121", "D122", "D574",
    "D120", "D000", "D001", "D577", "D126", "D127", "D128", "D576", "D552", "D561", "D563", "D565",
    "D567", "D102", "D104", "D107", "D413", "D414", "D415", "D404", "D406", "D300", "D002", "D589",
];

/// What `A401` makes of [`FULL`] on a display that is on: the list without
/// the two that belong to an event, with a transfer for each dictionary.
fn full_boot() -> Vec<&'static str> {
    let mut tags = Vec::new();
    for tag in FULL {
        match tag {
            "D002" | "D589" => {}
            "D126" => tags.extend(transfer_tags()),
            "D127" | "D128" => {}
            tag => tags.push(tag),
        }
    }
    tags
}

/// `dcpep_handle_cb` with the handler that Linux's table of 13.5 has for
/// the tag: `boot_1` for `D120`, a nested `A374` before the ack of `D100`,
/// a nested `A131` before the ack of `D206`, false for the backlight
/// service and the two questions of the boot, a status of 0 for `D574`,
/// nothing for the hotplug, true for the others with an output, and an
/// empty ack for the rest.
fn linux(ap: &mut Ap, got: &Got) {
    match got.tag.as_str() {
        "D120" => boot_1(ap, got),
        "D100" => {
            ap.call("A374", &[], 4);
            ap.ack(got, &[]);
        }
        "D206" => {
            ap.call("A131", &[], 4);
            ap.ack(got, &[1]);
        }
        "D112" | "D121" | "D122" => ap.ack(got, &[0]),
        "D574" => ap.ack(got, &[0; 4]),
        // Linux's handler of the hotplug reads and writes nothing back.
        "D576" => ap.ack(got, &[]),
        _ if got.out_len > 0 => ap.ack(got, &[1]),
        _ => ap.ack(got, &[]),
    }
}

/// A call of the AP to its ack, every callback inside it answered as
/// Linux does: the callbacks, and the call's output.
fn run(ap: &mut Ap, tag: &str, input: &[u8], out_len: u32) -> (Vec<Got>, Vec<u8>) {
    ap.push(tag, input, out_len);
    let mut callbacks = Vec::new();
    loop {
        let message = ap.next().expect("a callback or the ack");
        if message & MSG_ACK != 0 {
            return (callbacks, ap.ack_of(message, tag));
        }
        let got = ap.callback(message);
        linux(ap, &got);
        callbacks.push(got);
    }
}

/// The callbacks of an event, which follow the ack of its call on the
/// asynchronous context, one at a time: each read where the DCP wrote it
/// and answered as Linux's handler does, true where it has an output.
fn events(ap: &mut Ap) -> Vec<Got> {
    let mut callbacks = Vec::new();
    loop {
        let Some(message) = ap.next() else {
            return callbacks;
        };
        assert!(ap.inbox.is_empty(), "one at a time");
        assert_eq!(message & 0xf, TYPE_MSG);
        assert_eq!(message & MSG_ACK, 0);
        assert_eq!((message >> 8) & 0xf, u64::from(CONTEXT_ASYNC));
        let at = channel_offset(CONTEXT_ASYNC).unwrap() + ((message >> 16) & 0xffff);
        let header = ap.peek(at, HEADER as usize);
        let in_len = u64::from(le32(&header, 4));
        let out_len = u64::from(le32(&header, 8));
        assert_eq!(message >> 32, HEADER + in_len + out_len);
        let out = at + HEADER + in_len;
        if out_len > 0 {
            ap.poke(out, &[1]);
        }
        callbacks.push(Got {
            tag: tag_of(header[..4].try_into().unwrap()),
            input: ap.peek(at + HEADER, in_len as usize),
            out,
            out_len,
        });
        send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    }
}

fn tags(callbacks: &[Got]) -> Vec<&str> {
    callbacks.iter().map(|got| got.tag.as_str()).collect()
}

/// The one callback of `tag` among `callbacks`.
fn one<'a>(callbacks: &'a [Got], tag: &str) -> &'a Got {
    let mut found = callbacks.iter().filter(|got| got.tag == tag);
    let got = found.next().unwrap_or_else(|| panic!("no {tag}"));
    assert!(found.next().is_none(), "{tag} once");
    got
}

/// The key of 0x40 bytes at `at` of an input.
fn key_at(input: &[u8], at: usize) -> String {
    let key = &input[at..at + KEY];
    let end = key.iter().position(|b| *b == 0).expect("a terminator");
    assert!(key[end..].iter().all(|b| *b == 0));
    String::from_utf8(key[..end].to_vec()).unwrap()
}

/// Every callback of `callbacks` has T2's lengths.
fn has_t2s_lengths(callbacks: &[Got]) {
    for got in callbacks {
        let method = V13_5.method(&got.tag).unwrap();
        assert!(
            method.agrees(got.input.len() as u64, got.out_len),
            "{}: in {:#x} out {:#x}",
            got.tag,
            got.input.len(),
            got.out_len
        );
    }
}

fn mode_set(id: u32) -> Vec<u8> {
    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(id.to_le_bytes());
    mode
}

fn power(on: bool) -> Vec<u8> {
    let mut req = u64::from(on).to_le_bytes().to_vec();
    req.extend([0; 4]);
    req
}

/// A swap that clears every surface, and the `D589` of its blank on the
/// asynchronous context, if one comes.
fn swap_and_blank(ap: &mut Ap, blank: u64) -> Option<(u32, Vec<u8>)> {
    let id = swap(
        ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 0x7,
            background: 0xff00_0000,
            layers: [None; scanout::SURFACES],
            clear: false,
        },
    );
    ap.asc.tick(blank * FRAME);
    ap.asc.tick((blank + 1) * FRAME);
    let got = poll(&mut ap.asc);
    let message = got.first()?.1;
    assert_eq!(got.len(), 1);
    let (tag, input) = async_callback(ap, message);
    assert_eq!(tag, "D589");
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    Some((id, input))
}

/// The list of the description: no list is the five of today, a list
/// names tags of the model in its order, and what it cannot be is an
/// error that says why.
#[test]
fn a_list_names_the_callbacks_of_the_model_and_their_order() {
    let default = Lead::parse::<&str>(&[]).unwrap();
    assert_eq!(default, Lead::default());
    assert!(!default.given());
    assert_eq!(
        default.tags(&V13_5),
        ["D120", "D126", "D127", "D128", "D589"]
    );
    assert_eq!(default.callbacks(), lead::DEFAULT);

    let full = Lead::parse(&FULL).unwrap();
    assert!(full.given());
    assert_eq!(full.tags(&V13_5), FULL);
    // The full list is every callback of the model's table, each once.
    assert_eq!(V13_5.callbacks.len(), FULL.len());
    for (tag, callback) in V13_5.callbacks {
        assert!(FULL.contains(tag), "{tag}");
        assert!(full.has(*callback));
        assert_eq!(V13_5.callback(tag), Some(*callback));
    }
    // The groups of YD4: 9 services, 8 of the boot and the power, 17
    // published with the transfer, the hotplug and the end of a swap.
    let count = |group: Group| {
        V13_5
            .callbacks
            .iter()
            .filter(|(_, callback)| lead::group(*callback) == group)
            .count()
    };
    assert_eq!(count(Group::Services), 9);
    assert_eq!(count(Group::Boot), 8);
    assert_eq!(count(Group::Published), 17);
    assert_eq!(count(Group::Hotplug), 1);
    assert_eq!(count(Group::Swap), 1);

    let order = Lead::parse(&["D111", "D120", "D000"]).unwrap();
    assert_eq!(order.tags(&V13_5), ["D111", "D120", "D000"]);
    assert!(!order.has(Callback::SwapComplete));

    let refused = |tags: &[&str], words: &str| {
        let error = Lead::parse(tags).unwrap_err();
        assert!(error.contains(words), "{error}");
    };
    // `D003` is in T2's table and the model does not make it. `A401` is a
    // call. `D999` is in no table.
    refused(&["D120", "D003"], "`D003` is no callback");
    refused(&["A401"], "`A401` is no callback");
    refused(&["D999"], "`D999` is no callback");
    refused(&["D120", "D111", "D120"], "`D120` is named twice");
    refused(&["D120", "D126", "D128"], "one transfer");
    refused(&["D126", "D128", "D127"], "one transfer");
    refused(&["D126", "D127", "D111", "D128"], "one transfer");
    refused(&["D127"], "one transfer");
}

/// The layout of each packet of the card against T2: the bytes of the
/// arguments, one byte for each pointer argument, and the padding to four
/// give the table's length, on both sides.
#[test]
fn the_packets_of_the_card_have_t2s_layouts() {
    let facts = lead::Facts {
        on: true,
        mode: 2,
        modes: 3,
    };
    let key = KEY as u32;
    let dictionary = lead::DICTIONARY as u32;
    // The tag, the bytes of its input before the padding, and the bytes of
    // its output: a bool is one byte, a status four.
    let layouts: [(&str, u32, u32); 31] = [
        ("D000", 0, 1),
        ("D001", 0, 1),
        ("D002", 0, 0),
        ("D100", 0, 0),
        ("D102", key + 4, 0),
        ("D104", key + 1, 0),
        ("D107", key, 0),
        ("D108", 0, 1),
        ("D109", 0, 1),
        ("D110", 0, 1),
        ("D111", 0, 1),
        ("D112", 0, 1),
        ("D113", 0, 1),
        ("D121", 0, 1),
        ("D122", 0, 1),
        ("D206", 0, 1),
        ("D207", 0, 1),
        ("D300", 16, 0),
        ("D404", 4 + key + 4, 0),
        ("D406", 4 + key + 4, 0),
        ("D413", 4 + key + dictionary + 1, 1),
        ("D414", 4 + key + 8 + 1, 1),
        ("D415", 4 + key + 4 + 1, 1),
        ("D552", key + dictionary + 1, 1),
        ("D561", key + dictionary + 1, 1),
        ("D563", key + 8 + 1, 1),
        ("D565", key + 4 + 1, 1),
        ("D567", key + key, 1),
        ("D574", 1, 4),
        ("D576", 4 + HOTPLUG_BLOCK as u32 + 1, HOTPLUG_BLOCK as u32),
        ("D577", 2, 0),
    ];
    let padded = |n: u32| n.div_ceil(4) * 4;
    for (tag, input, output) in layouts {
        let method = V13_5.method(tag).unwrap();
        assert_eq!(
            (padded(input), padded(output)),
            (method.input, method.output),
            "{tag}"
        );
        let callback = V13_5.callback(tag).unwrap();
        let packet = lead::packet(&V13_5, callback, facts).unwrap_or_else(|| panic!("{tag}"));
        assert_eq!(packet.tag, tag);
        assert_eq!(packet.input.len() as u32, method.input, "{tag}");
        assert_eq!(packet.out_len, method.output, "{tag}");
    }
    // The five of today are built where they always were.
    assert_eq!(layouts.len() + lead::DEFAULT.len(), V13_5.callbacks.len());
    for callback in lead::DEFAULT {
        assert!(lead::packet(&V13_5, callback, facts).is_none());
    }
    // The dictionary fits the 0x1000 bytes of a property callback.
    assert!(dict::letters(&elements::image_size()).unwrap().len() <= lead::DICTIONARY);
}

/// Stop D11 of YC7b, with made-up values: the format of letters has no
/// header word and no alignment. A dictionary is its letter, a count of
/// pairs of four bytes and the pairs, a number its letter and eight bytes,
/// a string its letter, a length of four bytes, the bytes and one zero.
/// It has no letter for an array, a blob or a bool (m1n1, `fw/common.py`).
#[test]
fn the_format_of_letters_has_a_letter_a_count_and_no_header() {
    let value = dict::Value::dict([
        ("ab", dict::Value::Int(-2)),
        ("c", dict::Value::String("xyz".into())),
    ]);
    let bytes = dict::letters(&value).unwrap();
    let mut want = vec![b'd', 2, 0, 0, 0];
    want.extend_from_slice(&[b's', 2, 0, 0, 0, b'a', b'b', 0, b'n']);
    want.extend_from_slice(&(-2i64).to_le_bytes());
    want.extend_from_slice(&[b's', 1, 0, 0, 0, b'c', 0]);
    want.extend_from_slice(&[b's', 3, 0, 0, 0, b'x', b'y', b'z', 0]);
    assert_eq!(bytes, want);
    for value in [
        dict::Value::Bool(true),
        dict::Value::Blob(vec![1]),
        dict::Value::Array(Vec::new()),
    ] {
        assert_eq!(dict::letters(&dict::Value::dict([("k", value)])), None);
    }
}

/// Stop D11 of YC7b: the dictionary of each property callback is in the
/// format of letters, after the key (and the object of a relay), and the
/// byte after its 0x1000 bytes says that the pointer is given. The 13.5
/// driver reads that byte and then the first byte of the dictionary, and
/// stops the kernel on the header word of the other format (mark TR).
#[test]
fn the_dictionary_of_a_property_callback_is_in_letters() {
    let facts = lead::Facts {
        on: true,
        mode: 2,
        modes: 3,
    };
    let letters = dict::letters(&elements::image_size()).unwrap();
    for (callback, at) in [
        (Callback::SetPropertyDict0, KEY),
        (Callback::SetPropertyDict, KEY),
        (Callback::SrSetPropertyDict, 4 + KEY),
    ] {
        let packet = lead::packet(&V13_5, callback, facts).unwrap();
        let dictionary = &packet.input[at..at + lead::DICTIONARY];
        assert_eq!(dictionary[0], dict::LETTER_DICTIONARY, "{}", packet.tag);
        assert_eq!(&dictionary[..letters.len()], letters, "{}", packet.tag);
        assert!(dictionary[letters.len()..].iter().all(|b| *b == 0));
        assert_eq!(
            packet.input[at + lead::DICTIONARY],
            0,
            "the pointer is given"
        );
    }
}

/// The full list under Linux's answers. `A401` makes every callback of the
/// list in its order, each with T2's lengths: the services (with `A374`
/// nested in `D100` and `A131` in `D206`, as Linux calls them), the boot
/// with `D120` and its six calls, the power, both dictionaries, hotplug
/// and what is published. Then the calls of Linux after the boot, a mode
/// set that publishes the timing mode, the power off and on with their
/// signals, and a swap completed by a `D589` of T2's length.
#[test]
fn linux_answers_every_callback_of_the_full_list() {
    let mut ap = Ap::leading(true, &FULL);
    ap.set_shmem();
    let (boot, out) = run(&mut ap, "A401", &[], 4);
    assert_eq!(out, 1u32.to_le_bytes());
    assert_eq!(tags(&boot), full_boot());
    has_t2s_lengths(&boot);
    assert_eq!(ap.depth(CONTEXT_CMD), 0);
    assert_eq!(ap.depth(CONTEXT_CB), 0);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);
    assert_eq!(poll(&mut ap.asc), vec![], "nothing follows the boot");

    // The wire in order: the nested calls stand inside their callbacks.
    let mut expected = vec!["A401"];
    for tag in full_boot() {
        expected.push(tag);
        match tag {
            "D100" => expected.push("A374"),
            "D206" => expected.push("A131"),
            "D120" => expected.extend(["A373", "A445", "A029", "A466", "A000", "A463"]),
            _ => {}
        }
    }
    assert_eq!(ap.script, expected);

    // The boot and the power: `D574` with true, `D577` with the power.
    assert_eq!(one(&boot, "D574").input, [1, 0, 0, 0]);
    assert_eq!(one(&boot, "D577").input, [1, 0, 0, 0]);
    for tag in ["D000", "D001", "D108", "D111", "D113", "D121", "D207"] {
        assert!(one(&boot, tag).input.is_empty(), "{tag}");
    }

    // The dictionaries, as the transfer of today carries them.
    let mut dicts = BTreeMap::new();
    let mut data = Vec::new();
    for got in &boot {
        match got.tag.as_str() {
            "D126" => {
                let length = le32(&got.input, 0) as usize;
                data = vec![0; length];
            }
            "D127" => {
                let offset = le32(&got.input, CHUNK) as usize;
                let len = le32(&got.input, CHUNK + 4) as usize;
                data[offset..offset + len].copy_from_slice(&got.input[..len]);
            }
            "D128" => {
                dicts.insert(key_at(&got.input, 0), std::mem::take(&mut data));
            }
            _ => {}
        }
    }
    assert_eq!(
        dicts.keys().collect::<Vec<_>>(),
        [
            "ColorElements",
            "DisplayAttributes",
            "TimingElements",
            "Transport"
        ]
    );
    assert_eq!(
        dicts["DisplayAttributes"],
        dict::serialize(&elements::display_attributes())
    );
    assert_eq!(
        dicts["TimingElements"],
        dict::serialize(&elements::timing_elements(&MODES))
    );

    // Hotplug: connected, the block as zeros, the pointer given. Linux
    // reads the first eight bytes as one number.
    let hotplug = one(&boot, "D576");
    assert_eq!(
        u64::from_le_bytes(hotplug.input[..8].try_into().unwrap()),
        1
    );
    assert!(hotplug.input[4..].iter().all(|b| *b == 0));
    assert_eq!(hotplug.out_len as usize, HOTPLUG_BLOCK);

    // What is published on the framebuffer object.
    for tag in ["D552", "D561"] {
        let got = one(&boot, tag);
        assert_eq!(key_at(&got.input, 0), "vmlab,image", "{tag}");
        // In the format of letters (stop D11 of YC7b). Linux reads none
        // of it.
        let letters = dict::letters(&elements::image_size()).unwrap();
        assert_eq!(got.input[KEY..KEY + letters.len()], letters, "{tag}");
        assert_eq!(got.input[KEY + lead::DICTIONARY], 0, "the pointer is given");
    }
    let timing = one(&boot, "D563");
    assert_eq!(key_at(&timing.input, 0), "DPTimingModeId");
    assert_eq!(
        u64::from_le_bytes(timing.input[KEY..KEY + 8].try_into().unwrap()),
        u64::from(preferred().id)
    );
    assert_eq!(timing.input[KEY + 8], 0, "the pointer is given");
    let connected = one(&boot, "D565");
    assert_eq!(key_at(&connected.input, 0), "vmlab,connected");
    assert_eq!(le32(&connected.input, KEY), 1);
    let name = one(&boot, "D567");
    // The UUID of the display, without which the window server of 13.5
    // turns no display on (stop G161).
    assert_eq!(key_at(&name.input, 0), "IOMFBUUID");
    assert_eq!(key_at(&name.input, KEY), edid::uuid());

    // What is published on the pipeline.
    let number = one(&boot, "D102");
    assert_eq!(key_at(&number.input, 0), "vmlab,modes");
    assert_eq!(le32(&number.input, KEY), MODES.len() as u32);
    let boolean = one(&boot, "D104");
    assert_eq!(key_at(&boolean.input, 0), "vmlab,connected");
    assert_eq!(boolean.input[KEY], 1);
    assert_eq!(key_at(&one(&boot, "D107").input, 0), "vmlab,removed");

    // What is published on a service: the object is the framebuffer's
    // code with its bytes reversed, as Linux compares it.
    for (tag, key) in [
        ("D413", "vmlab,image"),
        ("D414", "vmlab,modes"),
        ("D415", "vmlab,connected"),
        ("D404", "vmlab,modes"),
        ("D406", "vmlab,modes"),
    ] {
        let got = one(&boot, tag);
        assert_eq!(&got.input[..4], b"FMOI", "{tag}");
        assert_eq!(key_at(&got.input, 4), key, "{tag}");
    }
    let letters = dict::letters(&elements::image_size()).unwrap();
    assert_eq!(
        one(&boot, "D413").input[4 + KEY..4 + KEY + letters.len()],
        letters
    );
    let modes = one(&boot, "D414");
    assert_eq!(
        u64::from_le_bytes(modes.input[4 + KEY..4 + KEY + 8].try_into().unwrap()),
        MODES.len() as u64
    );
    assert_eq!(le32(&one(&boot, "D415").input, 4 + KEY), 1);
    assert_eq!(le32(&one(&boot, "D404").input, 4 + KEY), MODES.len() as u32);
    assert_eq!(le32(&one(&boot, "D406").input, 4 + KEY), MODES.len() as u32);
    assert_eq!(one(&boot, "D300").input, [0; 16]);

    // `dcp_started` to `res_is_main_display`.
    let remap = ap.call("A426", &[6, 0, 0, 0, 0, 0, 0, 0], 8);
    assert_eq!(remap, [6, 0, 0, 0, 0, 0, 0, 0]);
    ap.call("A449", &0u32.to_le_bytes(), 4);
    ap.call("A456", &[], 0);
    assert_eq!(ap.call("A411", &[], 4), 0u32.to_le_bytes());

    // A mode set publishes the timing mode it took, after its ack.
    let (inside, out) = run(&mut ap, "A412", &mode_set(2), 4);
    assert_eq!(out, vec![0; 4]);
    assert!(inside.is_empty(), "nothing inside the call");
    let published = events(&mut ap);
    assert_eq!(tags(&published), ["D563"]);
    has_t2s_lengths(&published);
    assert_eq!(key_at(&published[0].input, 0), "DPTimingModeId");
    assert_eq!(le32(&published[0].input, KEY), 2);
    assert_eq!(ap.asc.iomfb().unwrap().mode().horizontal.active, 1280);
    // A mode that is not ours publishes nothing and returns 1.
    let (inside, out) = run(&mut ap, "A412", &mode_set(9), 4);
    assert!(inside.is_empty() && events(&mut ap).is_empty());
    assert_eq!(out, 1u32.to_le_bytes());

    // The power: the signals of each direction after the call's ack, in
    // the order of the list.
    let (inside, out) = run(&mut ap, "A472", &power(false), 8);
    assert_eq!(out, vec![0; 8]);
    assert!(inside.is_empty(), "nothing inside the call");
    let off = events(&mut ap);
    assert_eq!(tags(&off), ["D577", "D002"]);
    has_t2s_lengths(&off);
    assert_eq!(off[0].input, [0, 0, 0, 0]);
    assert!(!ap.asc.iomfb().unwrap().powered());
    assert!(run(&mut ap, "A472", &power(true), 8).0.is_empty());
    let on = events(&mut ap);
    assert_eq!(tags(&on), ["D001", "D577"]);
    has_t2s_lengths(&on);
    assert_eq!(on[1].input, [1, 0, 0, 0]);
    assert!(ap.asc.iomfb().unwrap().powered());

    // A swap completes with a `D589` of T2's length.
    let (id, input) = swap_and_blank(&mut ap, 1).expect("a D589");
    assert_eq!(input.len() as u32, V13_5.method("D589").unwrap().input);
    assert_eq!(le32(&input, 0), id);
    assert_eq!(input[scanout::COMPLETE_SHOWN], 1, "the swap was shown");
    no_more_than_the_times(&input);
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
    assert_eq!(ap.asc.iomfb().unwrap().noted().count(), 0);
}

/// The list says which and in what order. A list of three makes those
/// three, in its order, and no dictionary; with no `D589` in it a swap is
/// taken and nothing completes it. The five of today named as a list are
/// the same conversation with T2's lengths, and with no list they are the
/// packets the model always sent.
#[test]
fn the_list_says_which_callbacks_and_in_what_order() {
    let mut ap = Ap::leading(true, &["D111", "D120", "D000"]);
    ap.set_shmem();
    let (boot, _) = run(&mut ap, "A401", &[], 4);
    assert_eq!(tags(&boot), ["D111", "D120", "D000"]);
    has_t2s_lengths(&boot);
    assert_eq!(
        ap.script,
        [
            "A401", "D111", "D120", "A373", "A445", "A029", "A466", "A000", "A463", "D000"
        ]
    );
    // No event callback is in the list: none follows the calls.
    assert!(run(&mut ap, "A412", &mode_set(2), 4).0.is_empty());
    assert!(run(&mut ap, "A472", &power(false), 8).0.is_empty());
    assert!(run(&mut ap, "A472", &power(true), 8).0.is_empty());
    assert!(events(&mut ap).is_empty());
    assert!(swap_and_blank(&mut ap, 1).is_none(), "no D589 in the list");
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0, "and no swap is owed");
    ap.asc.tick(10 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![]);

    // The same three the other way round.
    let mut ap = Ap::leading(true, &["D000", "D120", "D111"]);
    ap.set_shmem();
    let (boot, _) = run(&mut ap, "A401", &[], 4);
    assert_eq!(tags(&boot), ["D000", "D120", "D111"]);

    // The five of today as a list: the conversation of card Z25 with the
    // lengths of a firmware.
    let five = ["D120", "D126", "D127", "D128", "D589"];
    let mut ap = Ap::leading(true, &five);
    ap.set_shmem();
    let (boot, _) = run(&mut ap, "A401", &[], 4);
    assert_eq!(tags(&boot), [vec!["D120"], transfer_tags()].concat());
    has_t2s_lengths(&boot);
    assert!(boot.iter().all(|got| got.out_len == 4));
    let (_, input) = swap_and_blank(&mut ap, 1).expect("a D589");
    assert_eq!(input.len(), 0x6f0);

    // No list: the same callbacks with the packets of today (Y1F5 of the
    // report of YC1).
    let mut ap = Ap::new();
    ap.set_shmem();
    let (boot, _) = run(&mut ap, "A401", &[], 4);
    assert_eq!(tags(&boot), [vec!["D120"], transfer_tags()].concat());
    assert!(boot.iter().all(|got| got.out_len == 1));
    assert!(run(&mut ap, "A412", &mode_set(2), 4).0.is_empty());
    assert!(run(&mut ap, "A472", &power(true), 8).0.is_empty());
    assert!(events(&mut ap).is_empty());
    let (_, input) = swap_and_blank(&mut ap, 1).expect("a D589");
    assert_eq!(input.len(), scanout::COMPLETE_SIZE);
}

/// With no display connected (card YC3) the full list makes the services,
/// the boot and the power, and nothing that says what a display is: no
/// dictionary, no hotplug and no property. A mode set names no mode and
/// publishes nothing, and the power's signals come as on the first DCP.
#[test]
fn the_second_dcp_leads_with_the_services_and_the_boot_alone() {
    let mut ap = Ap::leading(false, &FULL);
    ap.set_shmem();
    let (boot, out) = run(&mut ap, "A401", &[], 4);
    assert_eq!(out, 1u32.to_le_bytes());
    assert_eq!(
        tags(&boot),
        [
            "D108", "D109", "D110", "D111", "D112", "D113", "D100", "D206", "D207", "D121", "D122",
            "D574", "D120", "D000", "D001", "D577"
        ]
    );
    has_t2s_lengths(&boot);
    for got in &boot {
        let group = lead::group(V13_5.callback(&got.tag).unwrap());
        assert!(
            matches!(group, Group::Services | Group::Boot),
            "{}",
            got.tag
        );
    }
    let (inside, out) = run(&mut ap, "A412", &mode_set(MODES[0].id), 4);
    assert!(inside.is_empty() && events(&mut ap).is_empty());
    assert_eq!(out, 1u32.to_le_bytes());
    run(&mut ap, "A472", &power(false), 8);
    assert_eq!(tags(&events(&mut ap)), ["D577", "D002"]);
    run(&mut ap, "A472", &power(true), 8);
    assert_eq!(tags(&events(&mut ap)), ["D001", "D577"]);
    assert_eq!(poll(&mut ap.asc), vec![]);
}

/// A display that is off when a new conversation starts did not power on:
/// the boot has no `D001`, and its `D577` says off.
#[test]
fn a_boot_with_the_display_off_makes_no_power_on_signal() {
    let list = ["D120", "D001", "D577", "D002"];
    let mut ap = Ap::leading(true, &list);
    ap.set_shmem();
    let (boot, _) = run(&mut ap, "A401", &[], 4);
    assert_eq!(tags(&boot), ["D120", "D001", "D577"]);
    assert_eq!(boot[2].input, [1, 0, 0, 0]);
    run(&mut ap, "A472", &power(false), 8);
    let off = events(&mut ap);
    assert_eq!(tags(&off), ["D577", "D002"], "the order of the list");

    // `SET_SHMEM` again: a new conversation on the same display.
    ap.channels.clear();
    ap.set_shmem();
    let (boot, _) = run(&mut ap, "A401", &[], 4);
    assert_eq!(tags(&boot), ["D120", "D577"]);
    assert_eq!(boot[1].input, [0, 0, 0, 0]);
}

/// A snapshot in the middle of the lead, inside `D100` with Linux's nested
/// `A374` not yet made, restores into a fresh DCP with the same list,
/// which makes the rest in order.
#[test]
fn a_snapshot_inside_the_lead_finishes_it_after_a_restore() {
    let mut ap = Ap::leading(true, &FULL);
    ap.set_shmem();
    ap.push("A401", &[], 4);
    let mut callbacks = Vec::new();
    let waiting = loop {
        let message = ap.answer();
        let got = ap.callback(message);
        if got.tag == "D100" {
            break got;
        }
        linux(&mut ap, &got);
        callbacks.push(got);
    };
    let saved = ap.asc.save_state().unwrap();
    let mut fresh = dcp(&ap.memory).leading_with(Lead::parse(&FULL).unwrap());
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 1);

    linux(&mut ap, &waiting);
    callbacks.push(waiting);
    let out = loop {
        let message = ap.answer();
        if message & MSG_ACK != 0 {
            break ap.ack_of(message, "A401");
        }
        let got = ap.callback(message);
        linux(&mut ap, &got);
        callbacks.push(got);
    };
    assert_eq!(out, 1u32.to_le_bytes());
    assert_eq!(tags(&callbacks), full_boot());
    has_t2s_lengths(&callbacks);
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);

    // The list is the machine's and not the snapshot's: a section from a
    // machine with no list restores, and the power's signals still come.
    run(&mut ap, "A472", &power(true), 8);
    assert_eq!(tags(&events(&mut ap)), ["D001", "D577"]);
}

/// The callbacks of an event wait for the asynchronous context, which
/// holds one packet: behind a `D589` that is not acked, behind each other,
/// and a call that the AP makes meanwhile is acked first. A call that is
/// not answered, as the `A472` of Linux's `iomfb_shutdown`, leaves nothing
/// open: its ack is out before any callback. A snapshot keeps the ones
/// that wait, and a new conversation drops them.
#[test]
fn the_callbacks_of_an_event_follow_the_ack_one_at_a_time() {
    let list = ["D120", "D001", "D002", "D577", "D563", "D589"];
    let mut ap = Ap::leading(true, &list);
    ap.set_shmem();
    run(&mut ap, "A401", &[], 4);

    // A swap is owed its `D589`, which goes out at the blank and is not
    // acked yet.
    swap(
        &mut ap,
        scanout::Swap {
            id: 0,
            mask: scanout::SET_BACKGROUND | 0x7,
            background: 0xff00_0000,
            layers: [None; scanout::SURFACES],
            clear: false,
        },
    );
    ap.asc.tick(FRAME);
    ap.asc.tick(2 * FRAME);
    let got = poll(&mut ap.asc);
    assert_eq!(got.len(), 1);
    assert_eq!(async_callback(&mut ap, got[0].1).0, "D589");
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);

    // Power off and on: both calls are acked at once, and their four
    // callbacks wait behind the `D589`.
    ap.push("A472", &power(false), 8);
    let message = ap.answer();
    assert_eq!(ap.ack_of(message, "A472"), vec![0; 8]);
    ap.push("A472", &power(true), 8);
    let message = ap.answer();
    ap.ack_of(message, "A472");
    assert_eq!(ap.asc.iomfb().unwrap().depth(), 0, "no call is open");
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);

    // A snapshot keeps them.
    let saved = ap.asc.save_state().unwrap();
    let mut fresh = dcp(&ap.memory).leading_with(Lead::parse(&list).unwrap());
    fresh.restore_state(&saved).unwrap();
    ap.asc = fresh;

    // The ack of the `D589` lets them out, each after the ack of the last.
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
    let after = events(&mut ap);
    assert_eq!(tags(&after), ["D002", "D577", "D001", "D577"]);
    assert_eq!(after[1].input, [0, 0, 0, 0]);
    assert_eq!(after[3].input, [1, 0, 0, 0]);

    // A mode set whose callback is never acked, then a new conversation:
    // nothing of the old one is sent in the new.
    ap.push("A412", &mode_set(2), 4);
    let message = ap.next().unwrap();
    ap.ack_of(message, "A412");
    let d563 = ap.next().expect("the D563 of the mode set");
    assert_eq!((d563 >> 8) & 0xf, u64::from(CONTEXT_ASYNC));
    assert!(ap.next().is_none());
    ap.push("A472", &power(false), 8);
    let message = ap.answer();
    ap.ack_of(message, "A472");
    assert_eq!(poll(&mut ap.asc), vec![], "the power's wait for the D563");
    ap.channels.clear();
    ap.set_shmem();
    assert_eq!(poll(&mut ap.asc), vec![]);
    ap.asc.tick(10 * FRAME);
    assert_eq!(poll(&mut ap.asc), vec![]);
}

/// Stop D12 of card #2821: the 13.5 driver takes a zero from `A401`
/// start_signal for a start that failed. It then makes one more call,
/// takes its driver off the display, and no framebuffer service is left
/// for a client (the kernel's registry, read on helios). T2 gives the
/// output as a number of four bytes and no text gives its value, so the 1
/// is ours (mark TR for "not zero"). On the DCP with a display and on the
/// one without, after every callback of the list.
#[test]
fn start_signal_answers_that_the_start_worked() {
    for display in [true, false] {
        let mut ap = Ap::leading(display, &FULL);
        ap.set_shmem();
        let (_, out) = run(&mut ap, "A401", &[], 4);
        assert_eq!(out, 1u32.to_le_bytes(), "display {display}");
    }
    // The default list, as Linux boots it.
    let mut ap = Ap::new();
    ap.set_shmem();
    let (_, out) = run(&mut ap, "A401", &[], 4);
    assert_eq!(out, 1u32.to_le_bytes());
}
