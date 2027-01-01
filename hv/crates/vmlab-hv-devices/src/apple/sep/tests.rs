//! The SEP's block on made-up messages (P3): the request of the trace of
//! card #2723 (MC6g F2), the boot conversation and the discovery of the
//! open texts (card #2814; the types and the order are those of T2's
//! `SEP.boot` and T4's `start`, the pages are made up), and messages that
//! no text names.

use super::*;
use std::sync::Mutex;

const M: u64 = MAILBOX;

#[derive(Default)]
struct Line(Mutex<bool>);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        *self.0.lock().unwrap() = high;
    }
}

fn read32(sep: &mut Sep, offset: u64) -> u32 {
    let mut data = [0; 4];
    sep.read(offset, &mut data);
    u32::from_le_bytes(data)
}

/// The flags of a control of the mailbox, without the fill of its queue
/// (MC12c; card #2814, stop S19).
fn flags(sep: &mut Sep, control: u64) -> u32 {
    read32(sep, M + control)
        & (mailbox::CONTROL_ENABLE | mailbox::CONTROL_FULL | mailbox::CONTROL_EMPTY)
}

fn read64(sep: &mut Sep, offset: u64) -> u64 {
    let mut data = [0; 8];
    sep.read(offset, &mut data);
    u64::from_le_bytes(data)
}

fn write32(sep: &mut Sep, offset: u64, value: u32) {
    sep.write(offset, &value.to_le_bytes());
}

/// A message sent as the 13.5 kernel sends it: four words, low first.
fn send_words(sep: &mut Sep, msg0: u64, msg1: u64) {
    write32(sep, M + mailbox::A2I_SEND0, msg0 as u32);
    write32(sep, M + mailbox::A2I_SEND0 + 4, (msg0 >> 32) as u32);
    write32(sep, M + mailbox::A2I_SEND1, msg1 as u32);
    write32(sep, M + mailbox::A2I_SEND1 + 4, (msg1 >> 32) as u32);
}

/// The reply read as the 13.5 kernel reads it: the I2A control, then four
/// words. `None`: the control says empty.
fn receive_words(sep: &mut Sep) -> Option<(u64, u64)> {
    if read32(sep, M + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY != 0 {
        return None;
    }
    let low = u64::from(read32(sep, M + mailbox::I2A_RECV0));
    let high = u64::from(read32(sep, M + mailbox::I2A_RECV0 + 4));
    let low1 = u64::from(read32(sep, M + mailbox::I2A_RECV1));
    // The high word has the fill of the queues, and its read takes the
    // message.
    read32(sep, M + mailbox::I2A_RECV1 + 4);
    Some((low | high << 32, low1))
}

fn message(endpoint: u8, tag: u8, kind: u8, param: u8, data: u32) -> SepMessage {
    SepMessage {
        endpoint,
        tag,
        kind,
        param,
        data,
    }
}

#[test]
fn the_fields_of_a_message_are_those_of_the_open_format() {
    let msg = message(0xff, 0x12, 0x1b, 0x34, 0x89ab_cdef);
    assert_eq!(msg.encode(), 0x89ab_cdef_341b_12ff);
    assert_eq!(SepMessage::decode(0x89ab_cdef_341b_12ff), msg);
}

#[test]
fn at_reset_both_queues_say_empty_and_the_enable_bit_is_clear() {
    let mut sep = Sep::new("apple/sep");
    assert_eq!(
        flags(&mut sep, mailbox::A2I_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    assert_eq!(
        flags(&mut sep, mailbox::I2A_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    assert_eq!(receive_words(&mut sep), None);
    // A read of the empty queue reads 0, as words and as a register.
    assert_eq!(read32(&mut sep, M + mailbox::I2A_RECV0), 0);
    assert_eq!(read64(&mut sep, M + mailbox::I2A_RECV1), 0);
}

#[test]
fn the_kernel_sets_bit_0_of_the_a2i_control_and_reads_it_back() {
    let mut sep = Sep::new("apple/sep");
    // What the trace shows the kernel write: bit 0 with the bits it read.
    write32(
        &mut sep,
        M + mailbox::A2I_CONTROL,
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY,
    );
    assert_eq!(
        flags(&mut sep, mailbox::A2I_CONTROL),
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY
    );
    // The bit sends nothing and answers nothing.
    assert_eq!(receive_words(&mut sep), None);
    assert_eq!(sep.counts(), (0, 0));
    // A write of the other bits changes nothing.
    write32(&mut sep, M + mailbox::A2I_CONTROL, mailbox::CONTROL_FULL);
    assert_eq!(
        flags(&mut sep, mailbox::A2I_CONTROL),
        mailbox::CONTROL_EMPTY
    );
}

#[test]
fn the_hmac_request_as_four_words_gets_the_one_reply_in_the_same_write() {
    let mut sep = Sep::new("apple/sep");
    write32(
        &mut sep,
        M + mailbox::A2I_CONTROL,
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY,
    );
    let request = message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC, 0, 0);
    // Three of the four words queue nothing and answer nothing.
    write32(&mut sep, M + mailbox::A2I_SEND0, request.encode() as u32);
    write32(&mut sep, M + mailbox::A2I_SEND0 + 4, 0);
    write32(&mut sep, M + mailbox::A2I_SEND1, 0);
    assert_eq!(receive_words(&mut sep), None);
    write32(&mut sep, M + mailbox::A2I_SEND1 + 4, 0);
    // The SEP took it: A2I is empty again, and I2A is not.
    assert_eq!(
        flags(&mut sep, mailbox::A2I_CONTROL),
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY
    );
    assert_eq!(flags(&mut sep, mailbox::I2A_CONTROL), 0);
    let (msg0, msg1) = receive_words(&mut sep).unwrap();
    assert_eq!(
        SepMessage::decode(msg0),
        message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC_DONE, 0, 0)
    );
    assert_eq!(msg1, 0);
    // One reply, and no second one.
    assert_eq!(receive_words(&mut sep), None);
    assert_eq!(sep.counts(), (1, 0));
    assert_eq!(sep.last_unanswered(), None);
}

#[test]
fn the_reply_keeps_the_tag_and_drops_the_parameter_and_the_data() {
    let mut sep = Sep::new("apple/sep");
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 0x5a, ROM_INVALIDATE_HMAC, 0x77, 0x1234_5678).encode(),
        0xdead_beef,
    );
    let (msg0, msg1) = receive_words(&mut sep).unwrap();
    assert_eq!(
        SepMessage::decode(msg0),
        message(ROM_ENDPOINT, 0x5a, ROM_INVALIDATE_HMAC_DONE, 0, 0)
    );
    assert_eq!(msg1, 0);
}

#[test]
fn the_request_as_two_registers_of_64_bits_gets_the_same_reply() {
    let mut sep = Sep::new("apple/sep");
    let request = message(ROM_ENDPOINT, 3, ROM_INVALIDATE_HMAC, 0, 0);
    sep.write(M + mailbox::A2I_SEND0, &request.encode().to_le_bytes());
    assert_eq!(
        flags(&mut sep, mailbox::I2A_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    sep.write(M + mailbox::A2I_SEND1, &0u64.to_le_bytes());
    assert_eq!(flags(&mut sep, mailbox::I2A_CONTROL), 0);
    // And read as two registers: the second takes it.
    assert_eq!(
        SepMessage::decode(read64(&mut sep, M + mailbox::I2A_RECV0)),
        message(ROM_ENDPOINT, 3, ROM_INVALIDATE_HMAC_DONE, 0, 0)
    );
    // The low word of the second half is 0. The high word has the fill.
    assert_eq!(read64(&mut sep, M + mailbox::I2A_RECV1) as u32, 0);
    assert_eq!(
        flags(&mut sep, mailbox::I2A_CONTROL),
        mailbox::CONTROL_EMPTY
    );
}

#[test]
fn a_message_that_no_text_explains_is_logged_and_gets_no_reply() {
    // In the boot ROM: boot IMG4 and the shared memory before boot TZ0,
    // get random (m1n1 sends it, and the model has no answer to it: it
    // is in the table for the log), another type, the reply type sent as
    // a request, the discovery endpoint, service endpoints, and an
    // endpoint outside the table.
    let others = [
        message(ROM_ENDPOINT, 2, ROM_BOOT_IMG4, 0, 0x8_0000),
        message(SHMEM_ENDPOINT, 0, SHMEM_SET, 0, 0x9_0000),
        message(ROM_ENDPOINT, 0, 16, 0, 0),
        message(ROM_ENDPOINT, 0, 0x1c, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC_DONE, 0, 0),
        message(SHMEM_ENDPOINT, 0, ROM_INVALIDATE_HMAC, 0, 0),
        message(DISCOVERY_ENDPOINT, 0, DISCOVERY_ADVERTISE, 0x10, 0),
        message(0x10, 9, ROM_INVALIDATE_HMAC, 1, 2),
        message(STAC_ENDPOINT, 0xfc, STAC_PING, 0, 0),
        message(0x12, 1, 0, 0, 0),
        message(0x40, 0, 0, 0, 0),
        message(0, 0, 0, 0, 0),
    ];
    let mut sep = Sep::new("apple/sep");
    for (index, other) in others.into_iter().enumerate() {
        assert_eq!(answer(&mut Boot::default(), other), None, "{other:?}");
        send_words(&mut sep, other.encode(), 0);
        assert_eq!(receive_words(&mut sep), None, "{other:?}");
        assert_eq!(sep.counts(), (0, index as u64 + 1));
        assert_eq!(sep.last_unanswered(), Some(other));
        assert_eq!(sep.boot(), Boot::default());
        // The SEP took it: A2I never fills with what it does not answer.
        assert_eq!(
            flags(&mut sep, mailbox::A2I_CONTROL),
            mailbox::CONTROL_EMPTY
        );
    }
    // The one request is still answered after them.
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 4, ROM_INVALIDATE_HMAC, 0, 0).encode(),
        0,
    );
    assert!(receive_words(&mut sep).is_some());
    assert_eq!(sep.counts(), (1, others.len() as u64));
}

/// Send `request` and read every reply that I2A then holds.
fn exchange(sep: &mut Sep, request: SepMessage) -> Vec<SepMessage> {
    send_words(sep, request.encode(), 0);
    let mut replies = Vec::new();
    while let Some((msg0, msg1)) = receive_words(sep) {
        assert_eq!(msg1, 0);
        replies.push(SepMessage::decode(msg0));
    }
    replies
}

/// The conversation of T2's `SEP.boot` up to the answer to boot IMG4, with
/// made-up pages. Returns what followed the last request.
fn boot(sep: &mut Sep) -> Vec<SepMessage> {
    let rom = |kind, data| message(ROM_ENDPOINT, 0, kind, 0, data);
    // The status has the stage as its data (stop S20).
    assert_eq!(
        exchange(sep, rom(ROM_GET_STATUS, 0)),
        [rom(ROM_STATUS_OK, STATUS_ROM)]
    );
    assert_eq!(
        exchange(sep, rom(ROM_BOOT_TZ0, 0)),
        [rom(ROM_BOOT_TZ0_DONE, 0)]
    );
    assert_eq!(sep.boot().stage, Stage::Tz0);
    assert_eq!(
        exchange(sep, rom(ROM_GET_STATUS, 0)),
        [rom(ROM_BOOT_TZ0_DONE_2, 0), rom(ROM_STATUS_OK, STATUS_TZ0)]
    );
    assert_eq!((STATUS_ROM, STATUS_TZ0), (1, 2));
    // The firmware's page alone: taken, and nothing said yet.
    assert_eq!(exchange(sep, rom(ROM_BOOT_IMG4, 0xd_ead0)), []);
    assert_eq!(sep.boot().stage, Stage::Tz0);
    exchange(sep, message(SHMEM_ENDPOINT, 0, SHMEM_SET, 0, 0xb_eef0))
}

#[test]
fn the_boot_conversation_of_the_open_texts_ends_in_the_seps_system() {
    let mut sep = Sep::new("apple/sep");
    let replies = boot(&mut sep);
    assert_eq!(
        sep.boot(),
        Boot {
            stage: Stage::System,
            firmware: Some(0xd_ead0),
            shared_memory: Some(0xb_eef0),
            ..Boot::default()
        }
    );
    // The answer to boot IMG4 first, then the discovery.
    assert_eq!(
        replies[0],
        message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4_DONE, 0, 0)
    );
    assert_eq!(replies[1..], into_system());
    // Five requests, each with an answer of ours; none without.
    assert_eq!(sep.counts(), (5, 0));
}

#[test]
fn the_shared_memory_may_come_before_the_firmware() {
    let mut sep = Sep::new("apple/sep");
    exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0));
    assert_eq!(
        exchange(&mut sep, message(SHMEM_ENDPOINT, 3, SHMEM_SET, 0, 7)),
        []
    );
    let replies = exchange(&mut sep, message(ROM_ENDPOINT, 9, ROM_BOOT_IMG4, 0, 8));
    // The answer has the tag of the request that completed the pair.
    assert_eq!(
        replies[0],
        message(ROM_ENDPOINT, 9, ROM_BOOT_IMG4_DONE, 0, 0)
    );
    assert_eq!(sep.boot().stage, Stage::System);
    assert_eq!(sep.boot().firmware, Some(8));
    assert_eq!(sep.boot().shared_memory, Some(7));
}

/// Card #2814, stop S21: the conversation as the 13.5 kernel leads it on
/// the model (a trace: the tags, the types and their order; the pages are
/// those of the trace's form, made up). Get status, boot TZ0, get status,
/// boot IMG4, then the type 0x14 on the shared memory endpoint, and the
/// answer to boot IMG4 that the kernel waits for.
#[test]
fn the_conversation_of_the_13_5_kernel_ends_in_the_seps_system() {
    let mut sep = Sep::new("apple/sep");
    let rom = |kind, data| message(ROM_ENDPOINT, 1, kind, 0, data);
    assert_eq!(
        exchange(&mut sep, rom(ROM_GET_STATUS, 0)),
        [rom(ROM_STATUS_OK, 1)]
    );
    assert_eq!(
        exchange(&mut sep, rom(ROM_BOOT_TZ0, 0)),
        [rom(ROM_BOOT_TZ0_DONE, 0)]
    );
    assert_eq!(
        exchange(&mut sep, rom(ROM_GET_STATUS, 0)),
        [
            message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0_DONE_2, 0, 0),
            rom(ROM_STATUS_OK, 2)
        ]
    );
    assert_eq!(exchange(&mut sep, rom(ROM_BOOT_IMG4, 0x40)), []);
    assert_eq!(SHMEM_SET_13, 0x14);
    let replies = exchange(
        &mut sep,
        message(SHMEM_ENDPOINT, 1, SHMEM_SET_13, 0, 0x6000),
    );
    assert_eq!(replies[0], rom(ROM_BOOT_IMG4_DONE, 0));
    assert_eq!(replies[1..], into_system());
    assert_eq!(
        sep.boot(),
        Boot {
            stage: Stage::System,
            firmware: Some(0x40),
            shared_memory: Some(0x6000),
            ..Boot::default()
        }
    );
    assert_eq!(sep.counts(), (5, 0));
}

/// The messages of the real SEP after its answer to boot IMG4, as the
/// trace of MC12h has them (card #2907; T1 to T3, T6, items 6, 7 and 13):
/// the endpoint, the tag, the type and the parameter of each, in order.
/// Written from the trace's structure: endpoint numbers and types, no
/// data. The data of the discovery is the name and the sizes, checked in
/// their own tests.
const TRACE_INTO_SYSTEM: [(u8, u8, u8, u8); 27] = [
    // The first wave: each endpoint named, then started.
    (0xfd, 0, 0, 0x14),
    (0xfd, 0, 1, 0x14),
    (0xfd, 0, 0, 0x18),
    (0xfd, 0, 1, 0x18),
    (0xfd, 0, 0, 0x00),
    (0xfd, 0, 1, 0x00),
    (0xfd, 0, 0, 0x10),
    (0xfd, 0, 1, 0x10),
    (0xfd, 0, 0, 0x13),
    (0xfd, 0, 1, 0x13),
    (0xfd, 0, 0, 0x15),
    (0xfd, 0, 1, 0x15),
    (0xfd, 0, 0, 0x0e),
    (0xfd, 0, 1, 0x0e),
    // The xART manager's first message, tag 2, then the control
    // endpoint's two.
    (0x13, 2, 0x0e, 0),
    (0x00, 0, 0x0d, 0),
    (0x00, 0, 0x29, 0),
    // The second wave (in the trace among the xART fetch, which the model
    // does not have).
    (0xfd, 0, 0, 0x08),
    (0xfd, 0, 1, 0x08),
    (0xfd, 0, 0, 0x17),
    (0xfd, 0, 1, 0x17),
    (0xfd, 0, 0, 0x0c),
    (0xfd, 0, 1, 0x0c),
    (0xfd, 0, 0, 0x0a),
    (0xfd, 0, 1, 0x0a),
    (0xfd, 0, 0, 0x12),
    (0xfd, 0, 1, 0x12),
];

/// What the model sends after its answer to boot IMG4, checked against
/// [`TRACE_INTO_SYSTEM`].
fn into_system() -> Vec<SepMessage> {
    let mut sep = Sep::new("apple/sep");
    let replies = boot(&mut sep);
    let fields: Vec<_> = replies[1..]
        .iter()
        .map(|m| (m.endpoint, m.tag, m.kind, m.param))
        .collect();
    assert_eq!(fields, TRACE_INTO_SYSTEM);
    replies[1..].to_vec()
}

/// Card #2837, stop S24, and card #2907: after the first wave of the
/// discovery the SEP's system says on the control endpoint that it is up,
/// unasked and once (0xd, found by the sweep against the 13.5 kernel, and
/// the real SEP's type in the trace of MC12h), followed by 0x29, both with
/// tag, parameter and data 0. A message of the kernel of either type gets
/// no reply. The two pages are made up.
#[test]
fn after_the_first_wave_the_control_endpoint_says_that_the_system_is_up() {
    assert_eq!(
        (CONTROL_ENDPOINT, CONTROL_ALIVE, CONTROL_ALIVE_2),
        (0x00, 0xd, 0x29)
    );
    assert_eq!(alive(), message(0x00, 0, 0xd, 0, 0));
    assert_eq!(alive().encode(), 0xd_0000);
    let mut sep = Sep::new("apple/sep");
    // In the boot ROM and in its second stage nothing says so.
    let before = [
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_GET_STATUS, 0, 0)),
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0)),
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 7)),
    ];
    assert!(
        before
            .iter()
            .flatten()
            .all(|m| m.endpoint != CONTROL_ENDPOINT)
    );
    let replies = exchange(&mut sep, message(SHMEM_ENDPOINT, 1, SHMEM_SET_13, 0, 0x123));
    assert_eq!(sep.boot().stage, Stage::System);
    assert_eq!(replies.iter().filter(|m| **m == alive()).count(), 1);
    let at = replies.iter().position(|m| *m == alive()).unwrap();
    assert_eq!(replies[at + 1], message(0x00, 0, 0x29, 0, 0));
    // The first wave is named and started before it, the second after.
    let params = |part: &[SepMessage]| -> Vec<u8> {
        part.iter()
            .filter(|m| m.endpoint == DISCOVERY_ENDPOINT && m.kind == DISCOVERY_ADVERTISE)
            .map(|m| m.param)
            .collect()
    };
    assert_eq!(params(&replies[..at]), FIRST_WAVE);
    assert_eq!(params(&replies[at..]), SECOND_WAVE);
    assert_eq!(
        describe(alive()),
        "the control endpoint: the SEP's system is up"
    );
    for kind in [CONTROL_ALIVE, CONTROL_ALIVE_2, 0x12, 0x6] {
        assert_eq!(
            exchange(&mut sep, message(CONTROL_ENDPOINT, 1, kind, 0, 0)),
            []
        );
    }
}

/// Card #2907: the conversation of the 13.7.8 kernel with the real SEP
/// (MC12h T1, items 1 to 5): the HMAC invalidation first, get status, boot
/// TZ0 answered with 0x69 alone, get status answered with 0xd2 (tag 0) and
/// then 0x66, boot IMG4, then the shared memory with the type 0x1c, and
/// the answer 0x6a. The tags and pages are made up.
#[test]
fn the_conversation_of_the_13_7_8_kernel_follows_the_real_seps_order() {
    // (direction, endpoint, type) of the trace, up to the answer to IMG4.
    const TRACE: [(char, u8, u8); 12] = [
        ('>', 0xff, 0x1b),
        ('<', 0xff, 0x7f),
        ('>', 0xff, 0x02),
        ('<', 0xff, 0x66),
        ('>', 0xff, 0x05),
        ('<', 0xff, 0x69),
        ('>', 0xff, 0x02),
        ('<', 0xff, 0xd2),
        ('<', 0xff, 0x66),
        ('>', 0xff, 0x06),
        ('>', 0xfe, 0x1c),
        ('<', 0xff, 0x6a),
    ];
    assert_eq!(SHMEM_SET_1378, 0x1c);
    let mut sep = Sep::new("apple/sep");
    let mut seen = Vec::new();
    let mut replies = Vec::new();
    for (tag, (direction, endpoint, kind)) in TRACE.into_iter().enumerate() {
        if direction == '>' {
            let data = if kind == 0x06 || kind == 0x1c {
                0x40 + tag as u32
            } else {
                0
            };
            seen.push((direction, endpoint, kind));
            replies = exchange(&mut sep, message(endpoint, tag as u8, kind, 0, data));
            seen.extend(
                replies
                    .iter()
                    .take_while(|m| m.endpoint == ROM_ENDPOINT)
                    .map(|m| ('<', m.endpoint, m.kind)),
            );
        }
    }
    assert_eq!(seen, TRACE);
    assert_eq!(sep.boot().stage, Stage::System);
    // The 0xd2 has tag 0, the 0x66 after it the request's tag.
    assert_eq!(replies[0].tag, 10);
    let mut again = Sep::new("apple/sep");
    exchange(&mut again, message(ROM_ENDPOINT, 3, ROM_BOOT_TZ0, 0, 0));
    let status = exchange(&mut again, message(ROM_ENDPOINT, 4, ROM_GET_STATUS, 0, 0));
    assert_eq!((status[0].tag, status[1].tag), (0, 4));
    // A third get status has no 0xd2.
    let status = exchange(&mut again, message(ROM_ENDPOINT, 5, ROM_GET_STATUS, 0, 0));
    assert_eq!(
        status,
        [message(ROM_ENDPOINT, 5, ROM_STATUS_OK, 0, STATUS_TZ0)]
    );
}

#[test]
fn the_discovery_names_the_twelve_endpoints_of_the_trace() {
    let named: Vec<SepMessage> = wave(&FIRST_WAVE)
        .into_iter()
        .chain(wave(&SECOND_WAVE))
        .filter(|m| m.kind == DISCOVERY_ADVERTISE)
        .collect();
    // T1's table has 15 endpoints. The real SEP names twelve (MC12h R2):
    // all but the three of the boot.
    assert_eq!(ENDPOINTS.len(), 15);
    assert_eq!(named.len(), 12);
    for (index, e) in ENDPOINTS.iter().enumerate() {
        assert!(index == 0 || ENDPOINTS[index - 1].number < e.number);
        assert_eq!(endpoint_of(e.number), Some(e));
        assert_eq!(
            e.fourcc.is_some(),
            ![0xfd, 0xfe, 0xff].contains(&e.number),
            "{:#x}",
            e.number
        );
    }
    for m in &named {
        assert_eq!((m.endpoint, m.kind, m.tag), (DISCOVERY_ENDPOINT, 0, 0));
        // The name as T2's reader takes it: first character in the high
        // byte of the data.
        let name: String = (0..4)
            .rev()
            .map(|i| char::from((m.data >> (i * 8)) as u8))
            .collect();
        let e = endpoint_of(m.param).unwrap();
        assert_eq!(name.as_bytes(), &e.fourcc.unwrap()[..]);
    }
    let names: Vec<String> = named
        .iter()
        .map(|m| String::from_utf8(m.data.to_be_bytes().to_vec()).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "hibe", "stac", "cntl", "xars", "xarm", "pnon", "hdcp", "sbio", "skdl", "sse ", "scrd",
            "sks "
        ]
    );
}

/// Card #2852, stop S30, and card #2907: the 13.5 kernel publishes the
/// service of a SEP endpoint only after the discovery says that the
/// endpoint has started. The message has the type 1, the endpoint as its
/// parameter and the endpoint's OOL buffer sizes as its data, each the
/// real SEP's in the trace of MC12h: 0 for the control endpoint,
/// 0x2020202 for the two xART endpoints (whose service panics on 0x1010101
/// and on 0x2020404) and the trusted accessory, one size each for the key
/// store and the boot policy, and 0x1010101 for the rest. Sizes in pages:
/// structural numbers.
#[test]
fn the_discovery_says_that_each_named_endpoint_has_started() {
    assert_eq!(DISCOVERY_STARTED, 1);
    let sizes = [
        (0x00, 0),
        (0x08, OOL_ONE),
        (0x0a, OOL_ONE),
        (0x0c, OOL_ONE),
        (0x0e, OOL_ONE),
        (0x10, OOL_XART),
        (0x12, 0x0201_0201),
        (0x13, OOL_XART),
        (0x14, OOL_ONE),
        (0x15, 0x0505_0707),
        (0x17, OOL_ONE),
        (0x18, OOL_XART),
    ];
    assert_eq!((OOL_ONE, OOL_XART), (0x0101_0101, 0x0202_0202));
    for (number, size) in sizes {
        let [name, start] = announce(number);
        assert_eq!(
            (name.endpoint, name.kind, name.param),
            (DISCOVERY_ENDPOINT, 0, number)
        );
        assert_eq!(
            (
                start.endpoint,
                start.tag,
                start.kind,
                start.param,
                start.data
            ),
            (DISCOVERY_ENDPOINT, 0, 1, number, size),
            "{number:#x}"
        );
    }
    // The boot policy's endpoint, which kernelmanagerd waits for.
    assert_eq!(announce(0x15)[1].encode(), 0x0505_0707_1501_00fd);
    // An endpoint that the discovery does not name has no sizes.
    for e in ENDPOINTS.iter().filter(|e| e.fourcc.is_none()) {
        assert_eq!(e.ool, None, "{:#x}", e.number);
    }
    assert_eq!(
        describe(announce(0x15)[1]),
        "the discovery: an endpoint has started"
    );
}

/// Card #2852, stop S31, and card #2907: in the SEP's system the kernel
/// sets up the buffers of each started endpoint with four requests to the
/// control endpoint, the types 4, 2, 5 and 3, each sent after the answer
/// to the one before, with the endpoint as the parameter and a page or a
/// length as the data. The control endpoint answers each with the type 1,
/// the request's tag and data, and 0 as the parameter (T1; the parameter
/// by the boots). Before the first set-up the kernel sends 0x14, answered
/// with the type 1, and the first set-up's last request gets the unasked
/// 0x10 before its answer (MC12h T3, items 8, 9 and 14). The set-ups are
/// those of the trace, in its order of endpoints; the pages and lengths
/// are made up.
#[test]
fn the_control_endpoint_answers_the_set_up_of_an_endpoints_buffers() {
    assert_eq!((CONTROL_ACK, CONTROL_SETUP), (1, [4, 2, 5, 3]));
    let mut sep = Sep::new("apple/sep");
    // Before the SEP's system a request gets no answer.
    let early = message(CONTROL_ENDPOINT, 5, 0x4, 0x17, 0x4_0000);
    assert_eq!(exchange(&mut sep, early), []);
    assert_eq!(sep.counts(), (0, 1));
    boot(&mut sep);
    assert_eq!(
        exchange(&mut sep, message(CONTROL_ENDPOINT, 4, 0x14, 0, 0)),
        [message(CONTROL_ENDPOINT, 4, CONTROL_ACK, 0, 0)]
    );
    // (endpoint, type) of the AP's requests and the SEP's messages on the
    // control endpoint in the trace, from the first set-up on.
    let mut trace: Vec<(char, u8)> = Vec::new();
    let mut seen: Vec<(char, u8)> = Vec::new();
    let mut tag = 5;
    // The trace's order: hdcp, xarm, stac, skdl, sbio, sks, scrd, pnon.
    for (index, endpoint) in [0x0e, 0x13, 0x18, 0x17, 0x08, 0x12, 0x0a, 0x15]
        .into_iter()
        .enumerate()
    {
        for (kind, data) in CONTROL_SETUP
            .into_iter()
            .zip([0x4_0000, 0x1, 0x8_0000, 0x1])
        {
            trace.push(('>', kind));
            if index == 0 && kind == 3 {
                trace.push(('<', 0x10));
            }
            trace.push(('<', 0x01));
            seen.push(('>', kind));
            let replies = exchange(
                &mut sep,
                message(CONTROL_ENDPOINT, tag, kind, endpoint, data),
            );
            assert_eq!(
                replies.last(),
                Some(&message(CONTROL_ENDPOINT, tag, CONTROL_ACK, 0, data))
            );
            seen.extend(replies.iter().map(|m| ('<', m.kind)));
            tag += 1;
        }
    }
    assert_eq!(seen, trace);
    // 32 requests, 33 messages of the SEP (MC12h T3).
    assert_eq!(seen.iter().filter(|m| m.0 == '>').count(), 32);
    assert_eq!(seen.iter().filter(|m| m.0 == '<').count(), 33);
    assert_eq!(sep.counts(), (5 + 1 + 32, 1));
    // The control endpoint's other requests still get no answer.
    for kind in [0x6, 0x12] {
        assert_eq!(
            exchange(&mut sep, message(CONTROL_ENDPOINT, 1, kind, 0, 0)),
            []
        );
    }
    assert_eq!(
        describe(early),
        "the control endpoint: the set up of an endpoint's buffers, first"
    );
}

/// The sleep, with its two words: the request 0x020c0800 and the answer
/// 0x00010800. Then the next message only wakes the
/// SEP, which says 0xd and 0x10, and the services go on.
#[test]
fn the_sep_sleeps_when_asked_and_the_next_message_wakes_it() {
    let mut sep = Sep::new("apple/sep");
    let sleep = SepMessage::decode(0x020c_0800);
    assert_eq!(sleep, message(CONTROL_ENDPOINT, 8, CONTROL_SLEEP, 2, 0));
    // Before the SEP's system there is nobody to ask.
    assert_eq!(exchange(&mut sep, sleep), []);
    boot(&mut sep);
    // A kind of sleep that no text has gets no answer, and no sleep.
    let other = message(CONTROL_ENDPOINT, 8, CONTROL_SLEEP, 1, 0);
    assert_eq!(exchange(&mut sep, other), []);
    assert!(!sep.boot().asleep);
    for kind in SLEEP_KINDS {
        let replies = exchange(&mut sep, message(CONTROL_ENDPOINT, 8, 0xc, kind, 0));
        assert_eq!(replies, [SepMessage::decode(0x0001_0800)]);
        assert!(sep.boot().asleep);
        // The sleep is in a snapshot.
        let mut later = Sep::new("apple/sep");
        later.restore_state(&sep.save_state().unwrap()).unwrap();
        // Any content rings, one that is a request as well.
        let ring = message(STAC_ENDPOINT, 0x93, STAC_PING, 0xa4, u32::MAX);
        for sep in [&mut sep, &mut later] {
            assert_eq!(
                exchange(sep, ring),
                [
                    message(CONTROL_ENDPOINT, 0, 0xd, 0, 0),
                    message(CONTROL_ENDPOINT, 0, 0x10, 0, 0),
                ]
            );
            assert_eq!(exchange(sep, ring), [ring]);
        }
    }
    // Each sleep gates the SEP's power domain once, and each wake opens it.
    let states = Arc::new(Mutex::new(Vec::new()));
    sep.set_power_hook({
        let states = states.clone();
        move |on| states.lock().unwrap().push(on)
    });
    for request in [sleep, sleep, sleep] {
        exchange(&mut sep, request);
    }
    assert_eq!(*states.lock().unwrap(), [false, true, false]);
    // A reset ends a sleep.
    exchange(&mut sep, sleep);
    sep.reset().unwrap();
    assert!(!sep.boot().asleep);
}

/// The two requests of a shutdown on the xART control endpoint, with their
/// words.
#[test]
fn the_xart_control_endpoint_answers_the_two_requests_of_a_shutdown() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    for (request, kind) in [(0x000d_0610, XARS_UNMOUNT), (0x010c_0610, XARS_FLUSH)] {
        let request = SepMessage::decode(request);
        assert_eq!((request.endpoint, request.kind), (XARS_ENDPOINT, kind));
        assert_eq!(exchange(&mut sep, request), [SepMessage::decode(0x0610)]);
    }
    // A type that no text has gets no answer.
    assert_eq!(exchange(&mut sep, message(XARS_ENDPOINT, 6, 0xb, 0, 0)), []);
}

/// Send each of `requests` (type, parameter) on `endpoint` with a rising
/// tag and data 0, and give back what came for each: (type, tag) of each
/// message of the SEP on that endpoint.
fn on_endpoint(sep: &mut Sep, endpoint: u8, requests: &[u8]) -> Vec<Vec<(u8, u8)>> {
    requests
        .iter()
        .enumerate()
        .map(|(tag, &kind)| {
            exchange(sep, message(endpoint, 0x20 + tag as u8, kind, 0, 0))
                .iter()
                .map(|m| {
                    assert_eq!((m.endpoint, m.param, m.data), (endpoint, 0, 0), "{m:?}");
                    (m.kind, m.tag)
                })
                .collect()
        })
        .collect()
}

/// Card #2907: HDCP (MC12h T4, item 10): eight requests of the type 0,
/// the first answered with the type 0 and the seven others with 0x8, each
/// answer with tag 0.
#[test]
fn hdcp_answers_its_eight_requests_as_the_trace_does() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    let got = on_endpoint(&mut sep, HDCP_ENDPOINT, &[0; 8]);
    let mut trace = vec![vec![(0x00, 0)]];
    trace.extend(std::iter::repeat_n(vec![(0x08, 0)], 7));
    assert_eq!(got, trace);
}

/// Card #2907: the trusted accessory (MC12h T5, item 11) returns 0xf and
/// 0xb as they are. Card #2913: so does the kext deny list its 0x1 and 0x6
/// (T7, item 15), as the real SEP does; another type gets none.
#[test]
fn the_trusted_accessory_and_the_kext_deny_list_return_their_requests() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    assert_eq!(
        on_endpoint(&mut sep, STAC_ENDPOINT, &[0x0f, 0x0b]),
        [vec![(0x0f, 0x20)], vec![(0x0b, 0x21)]]
    );
    let (answered, unanswered) = sep.counts();
    assert_eq!(
        on_endpoint(&mut sep, SKDL_ENDPOINT, &[0x01, 0x06, 0x02]),
        [vec![(0x01, 0x20)], vec![(0x06, 0x21)], vec![]]
    );
    assert_eq!(sep.counts(), (answered + 2, unanswered + 1));
    assert_eq!(on_endpoint(&mut sep, STAC_ENDPOINT, &[0x02]), [vec![]]);
}

/// Card #2907: secure biometrics (MC12h T8, item 19): the trace's 29
/// types, with their counts, each answered with its own type and tag, and
/// one message of the type 0 that nobody asked for before the first
/// answer. 60 requests.
#[test]
fn secure_biometrics_answers_each_request_with_its_own_type() {
    // (type, count) of T8.
    const T8: [(u8, usize); 29] = [
        (0x01, 2),
        (0x15, 2),
        (0x16, 2),
        (0x17, 2),
        (0x18, 2),
        (0x19, 1),
        (0x1f, 2),
        (0x28, 1),
        (0x2b, 2),
        (0x2d, 1),
        (0x31, 3),
        (0x32, 3),
        (0x33, 1),
        (0x36, 1),
        (0x39, 1),
        (0x42, 2),
        (0x48, 1),
        (0x5b, 4),
        (0x5c, 2),
        (0x5d, 2),
        (0x5f, 4),
        (0x63, 5),
        (0x6a, 2),
        (0x6b, 3),
        (0x6e, 1),
        (0x6f, 1),
        (0x73, 1),
        (0x79, 3),
        (0x7c, 3),
    ];
    assert_eq!(T8.iter().map(|t| t.1).sum::<usize>(), 60);
    assert_eq!(T8.map(|t| t.0), SBIO_TYPES);
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    // The trace's first request is 0x73.
    let mut requests = vec![0x73];
    for (kind, count) in T8 {
        requests.extend(std::iter::repeat_n(kind, count - usize::from(kind == 0x73)));
    }
    let got = on_endpoint(&mut sep, SBIO_ENDPOINT, &requests);
    assert_eq!(got[0], [(0x00, 0), (0x73, 0x20)]);
    for (index, (answers, kind)) in got.iter().zip(&requests).enumerate().skip(1) {
        assert_eq!(answers, &[(*kind, 0x20 + index as u8)]);
    }
    assert_eq!(on_endpoint(&mut sep, SBIO_ENDPOINT, &[0x02]), [vec![]]);
}

/// Card #2907: the credential manager (MC12h T10, item 17) and the boot
/// policy (T11, item 18), each request in the trace's order of types,
/// answered with the type that the most of the real SEP's answers to that
/// type had, and the counts of T10 and T11.
#[test]
fn the_credential_manager_and_the_boot_policy_answer_by_type() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    // T10: (request, count, the answer most of its answers had).
    const T10: [(u8, usize, u8); 7] = [
        (0x08, 2, 0x00),
        (0x09, 5, 0x01),
        (0x0c, 8, 0x15),
        (0x17, 1, 0x00),
        (0x18, 5, 0x00),
        (0x42, 2, 0xb0),
        (0x55, 1, 0xb0),
    ];
    assert_eq!(T10.iter().map(|t| t.1).sum::<usize>(), 24);
    for (kind, count, answer) in T10 {
        // Card #2913: in the order of the trace, its count of answers each.
        assert_eq!(credential_answer(kind), Some(answer), "{kind:#x}");
        let order = CREDENTIAL_ORDER.iter().find(|t| t.0 == kind).unwrap().1;
        assert_eq!(order.len(), count, "{kind:#x}");
    }
    // T11.
    const T11: [(u8, usize, u8); 4] = [
        (0x20, 10, 0x50),
        (0x24, 1, 0x20),
        (0x28, 1, 0x24),
        (0x30, 7, 0x50),
    ];
    assert_eq!(T11.iter().map(|t| t.1).sum::<usize>(), 19);
    for (kind, count, answer) in T11 {
        let got = on_endpoint(&mut sep, PNON_ENDPOINT, &vec![kind; count]);
        assert!(
            got.iter().all(|a| a.len() == 1 && a[0].0 == answer),
            "{kind:#x}"
        );
    }
    assert_eq!(on_endpoint(&mut sep, PNON_ENDPOINT, &[0x21]), [vec![]]);
    assert_eq!(on_endpoint(&mut sep, SCRD_ENDPOINT, &[0x01]), [vec![]]);
}

/// Card #2913: the credential manager answers the 24 requests of the trace
/// (MC12h T10), sent in the trace's order, with the types of the real SEP's
/// answers in their order: the first 0x0c with 0x01, the second 0x08 with
/// 0x43. Past the trace's count of a type the answer is the one most of
/// its answers had. The order and the types are those of the trace, read
/// on zeus by card #2913 (types and counts only).
#[test]
fn the_credential_manager_answers_in_the_order_of_the_trace() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    // (request, answer) of T10, in the trace's order.
    const ORDER: [(u8, u8); 24] = [
        (0x08, 0x00),
        (0x09, 0x01),
        (0x0c, 0x01),
        (0x08, 0x43),
        (0x09, 0x01),
        (0x0c, 0x15),
        (0x09, 0x01),
        (0x18, 0x00),
        (0x18, 0x00),
        (0x09, 0x01),
        (0x0c, 0x00),
        (0x0c, 0x00),
        (0x0c, 0x00),
        (0x09, 0x01),
        (0x0c, 0x15),
        (0x0c, 0x15),
        (0x42, 0xb0),
        (0x42, 0xb0),
        (0x18, 0x00),
        (0x18, 0x00),
        (0x0c, 0x15),
        (0x55, 0xb0),
        (0x18, 0x00),
        (0x17, 0x00),
    ];
    let got = on_endpoint(&mut sep, SCRD_ENDPOINT, &ORDER.map(|t| t.0));
    for (index, (answers, (_, answer))) in got.iter().zip(ORDER).enumerate() {
        assert_eq!(answers, &[(answer, 0x20 + index as u8)], "request {index}");
    }
    // A ninth 0x0c and a third 0x08: the answer most of the trace's had.
    assert_eq!(
        on_endpoint(&mut sep, SCRD_ENDPOINT, &[0x0c, 0x08]),
        [vec![(0x15, 0x20)], vec![(0x00, 0x21)]]
    );
    // The counts are in the boot's state, which a snapshot keeps.
    assert_eq!(sep.boot().scrd_counts, [3, 5, 9, 1, 5, 2, 1]);
}

/// Card #3712: macOS 27.3.1 sends the credential manager requests of the
/// types 0x24, 0x28 and 0x25 (counted in boot c3712b1), which no text names.
/// Each gets one answer with its tag, no output and an error word, so that
/// the guest does not wait 5 s for it. The known ones answer as before, and
/// without the setting, for macOS 13.5, the model stays silent.
#[test]
fn an_unknown_request_of_the_credential_manager_fails_at_once_for_macos_27() {
    const UNKNOWN: [u8; 3] = [0x24, 0x28, 0x25];
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    assert_eq!(
        on_endpoint(&mut sep, SCRD_ENDPOINT, &UNKNOWN),
        [vec![], vec![], vec![]]
    );
    assert_eq!(sep.last_unanswered().map(|m| m.kind), Some(0x25));

    let mut sep = Sep::new("apple/sep");
    sep.fail_unknown_credentials();
    boot(&mut sep);
    for kind in UNKNOWN {
        assert_eq!(
            exchange(&mut sep, message(SCRD_ENDPOINT, 0x4, kind, 0, 0)),
            [message(SCRD_ENDPOINT, 0x4, 0, 0, SCRD_FAILED)],
            "{kind:#x}"
        );
    }
    assert_ne!(SCRD_FAILED, 0);
    assert_eq!(sep.last_unanswered(), None);
    assert_eq!(
        on_endpoint(&mut sep, SCRD_ENDPOINT, &[0x08, 0x09]),
        [vec![(0x00, 0x20)], vec![(0x01, 0x21)]]
    );
    // Another endpoint's unknown request has no answer still.
    assert_eq!(on_endpoint(&mut sep, PNON_ENDPOINT, &[0x21]), [vec![]]);
}

/// Card #2907: the key store (MC12h T9, items 16 and 20) in its own
/// layout: the command in the second byte, answered with bit 7 set; the
/// sequence in the third, kept; the status in the fourth. The trace's
/// order of its first 18 requests, then each of its 14 commands with the
/// status of the most of its replies.
#[test]
fn the_key_store_answers_each_command_with_its_sequence_and_status() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    // T9: (command, requests, status).
    const T9: [(u8, usize, u8); 14] = [
        (0x48, 31, 0x00),
        (0x04, 25, 0xfd),
        (0x19, 12, 0xfd),
        (0x41, 7, 0x00),
        (0x32, 6, 0x00),
        (0x47, 5, 0x00),
        (0x10, 5, 0x00),
        (0x45, 4, 0xfe),
        (0x22, 3, 0x00),
        (0x44, 2, 0x00),
        (0x4d, 1, 0x00),
        (0x2a, 1, 0x00),
        (0x0a, 1, 0xff),
        (0x09, 1, 0x00),
    ];
    assert_eq!(T9.iter().map(|t| t.1).sum::<usize>(), 104);
    // The trace's first runs: 0x4d, 0x2a, 0x22 x2, 0x0a, 0x32, 0x48 x3,
    // 0x41, 0x48, 0x47, 0x10 x2.
    let first = [
        0x4d, 0x2a, 0x22, 0x22, 0x0a, 0x32, 0x48, 0x48, 0x48, 0x41, 0x48, 0x47, 0x10, 0x10,
    ];
    let status = |command: u8| T9.iter().find(|t| t.0 == command).unwrap().2;
    let mut sequence = 0u8;
    let mut send = |sep: &mut Sep, command: u8| {
        sequence = sequence.wrapping_add(1);
        exchange(sep, message(SKS_ENDPOINT, command, sequence, 0, 0x1000))
            .into_iter()
            .map(|m| (m.endpoint, m.tag, m.kind, m.param, m.data))
            .collect::<Vec<_>>()
            .pop()
            .map(|reply| (reply, sequence))
    };
    for command in first.into_iter().chain(T9.map(|t| t.0)) {
        let (reply, sequence) = send(&mut sep, command).expect("an answer");
        assert_eq!(
            reply,
            (SKS_ENDPOINT, command | 0x80, sequence, status(command), 0)
        );
        assert_eq!(key_store_status(command), Some(status(command)));
    }
    // The command of a shutdown (card #2962), which the trace does not have.
    let (reply, sequence) = send(&mut sep, SKS_SHUTDOWN).expect("an answer");
    assert_eq!(reply, (SKS_ENDPOINT, 0x9b, sequence, 0, 0));
    // The command of a password (card #3002, G372) fails: no key is kept.
    let (reply, sequence) = send(&mut sep, SKS_PASSWORD).expect("an answer");
    assert_eq!(reply, (SKS_ENDPOINT, 0xc2, sequence, 0xff, 0));
    // So do those of the setup's authorization (card #3002, G369) and
    // those of a login (G380).
    for command in SKS_SETUP.into_iter().chain(SKS_LOGIN) {
        let (reply, sequence) = send(&mut sep, command).expect("an answer");
        assert_eq!(reply, (SKS_ENDPOINT, command | 0x80, sequence, 0xff, 0));
    }
}

/// Card #3391: the 0x4d (negotiate) and 0x2a (set_env) answers the model
/// builds, on made-up requests. Each gives back the head it shares with the
/// request, 0x4d names version 2 in the first word of its body at +0x50, and
/// the checksum at +0x04 is the plain SHA-256 rule over the rest of the
/// answer. Every other command gets no output.
#[test]
fn the_key_store_builds_the_negotiate_and_set_env_answers() {
    use key_store::ANSWER_HEAD;
    use sha2::{Digest, Sha256};
    let request = |command, len| {
        key_store::Request::parse(command, valid_key_store_request(command, len))
            .expect("a request")
    };
    // 0x4d: a 92-byte answer, body of 12, version 2 at +0x50.
    let req_4d = request(0x4d, 92);
    let a_4d = key_store::answer(0x4d, &req_4d).expect("a 0x4d answer");
    assert_eq!(a_4d.len(), ANSWER_HEAD + 12);
    assert_eq!(&a_4d[ANSWER_HEAD..ANSWER_HEAD + 4], &2u32.to_le_bytes());
    // 0x2a: an 88-byte answer, body of 8, no version.
    let req_2a = request(0x2a, 1136);
    let a_2a = key_store::answer(0x2a, &req_2a).expect("a 0x2a answer");
    assert_eq!(a_2a.len(), ANSWER_HEAD + 8);
    for (answer, request) in [(&a_4d, &req_4d), (&a_2a, &req_2a)] {
        // The head is given back, except the checksum field at +0x04..+0x14.
        assert_eq!(answer[0..0x04], request.head()[0..0x04]);
        assert_eq!(answer[0x14..ANSWER_HEAD], request.head()[0x14..ANSWER_HEAD]);
        // The checksum reproduces under the plain rule over the rest.
        assert_eq!(answer[0x04..0x14], Sha256::digest(&answer[0x14..])[..16]);
    }
    // A command with no output gets none.
    assert!(key_store::answer(0x44, &request(0x44, 100)).is_none());
    // A request whose head checksum our rule does not reproduce (a guest whose
    // rule differs, e.g. 13.5) gets no output: the reply stays status-only.
    let mut bytes = valid_key_store_request(0x4d, 92);
    bytes[0x04] ^= 0xff;
    let foreign = key_store::Request::parse(0x4d, bytes).expect("a request");
    assert!(key_store::answer(0x4d, &foreign).is_none());
}

/// Card #3021: a key store command that the model does not know fails, with
/// its own number and sequence, and each number is noted for the log once.
/// Every byte is a command: none may end the guest's session by a silence.
#[test]
fn a_key_store_command_that_is_not_known_fails_and_is_named_once() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    let (_, unanswered) = sep.counts();
    for sequence in [1, 2] {
        for command in 0..=0xff {
            assert_eq!(
                exchange(&mut sep, message(SKS_ENDPOINT, command, sequence, 0, 0)),
                [message(
                    SKS_ENDPOINT,
                    command | 0x80,
                    sequence,
                    key_store_status(command).unwrap_or(SKS_FAILED),
                    0
                )],
                "{command:#x}"
            );
        }
    }
    assert_eq!(sep.counts().1, unanswered);
    // 0 to 0xff without the 14 commands of the trace (MC12h T9), the one of
    // the shutdown, the one of a password, the 5 of the setup and the 3 of a
    // login.
    assert_eq!(sep.unknown_commands().len(), 256 - 14 - 1 - 1 - 5 - 3);
    assert!(sep.unknown_commands().contains(&0x02));
    assert!(!sep.unknown_commands().contains(&SKS_PASSWORD));
}

#[test]
fn the_log_names_a_message_by_the_table() {
    assert_eq!(
        describe(message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0)),
        "the boot ROM: boot TZ0"
    );
    assert_eq!(
        describe(message(0x13, 1, 0, 0, 0)),
        "the xART manager: a fetch request"
    );
    assert_eq!(
        describe(message(0x12, 1, 0x40, 0, 0)),
        "the key store: a type that no text names"
    );
    assert_eq!(
        describe(message(0x33, 0, 0, 0, 0)),
        "an endpoint that no text names"
    );
}

#[test]
fn in_the_seps_system_the_rom_is_gone_and_a_service_gets_a_log_line() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    let (answered, _) = sep.counts();
    // The requests of the boot ROM, a second firmware, a second shared
    // memory, a message to the xART manager, and a control message that sets
    // up no buffer (card #2852).
    let others = [
        message(ROM_ENDPOINT, 0, ROM_GET_STATUS, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 1),
        message(SHMEM_ENDPOINT, 0, SHMEM_SET, 0, 2),
        message(0x13, 2, 0, 0, 0x100),
        message(0x00, 1, 0x6, 0x13, 0),
    ];
    for (index, other) in others.into_iter().enumerate() {
        assert_eq!(exchange(&mut sep, other), [], "{other:?}");
        assert_eq!(sep.counts(), (answered, index as u64 + 1));
        assert_eq!(sep.last_unanswered(), Some(other));
    }
    assert_eq!(sep.boot().firmware, Some(0xd_ead0));
    // The ping of the trusted accessory endpoint comes back as it is.
    let ping = message(STAC_ENDPOINT, 0xfc, STAC_PING, 0, 0);
    assert_eq!(exchange(&mut sep, ping), [ping]);
}

#[test]
fn boot_tz0_is_answered_once() {
    let mut sep = Sep::new("apple/sep");
    let tz0 = message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0);
    assert_eq!(exchange(&mut sep, tz0).len(), 1);
    assert_eq!(exchange(&mut sep, tz0), []);
    // A second firmware page in the second stage is not taken either.
    exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 1));
    assert_eq!(
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 2)),
        []
    );
    assert_eq!(sep.boot().firmware, Some(1));
    assert_eq!(sep.counts(), (2, 2));
}

#[test]
fn the_rest_of_the_block_reads_0_and_keeps_nothing() {
    let mut sep = Sep::new("apple/sep");
    // The ASC's CPU control and status, the IOP's side of the mailbox, the
    // end of the block.
    for offset in [
        0x44,
        0x48,
        M + mailbox::A2I_RECV0,
        M + mailbox::A2I_RECV1 + 4,
        M + mailbox::I2A_SEND0,
        M + mailbox::I2A_SEND1 + 4,
        M + 0x4000,
        SIZE - 8,
    ] {
        sep.write(offset, &u64::MAX.to_le_bytes());
        assert_eq!(read64(&mut sep, offset), 0, "{offset:#x}");
    }
    // The guest cannot put a message into I2A or take one off A2I.
    assert_eq!(receive_words(&mut sep), None);
    assert_eq!(sep.counts(), (0, 0));
}

#[test]
fn a_write_of_a_part_of_a_word_is_dropped() {
    let mut sep = Sep::new("apple/sep");
    let request = message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC, 0, 0).encode() as u32;
    write32(&mut sep, M + mailbox::A2I_SEND0, request);
    write32(&mut sep, M + mailbox::A2I_SEND0 + 4, 0);
    write32(&mut sep, M + mailbox::A2I_SEND1, 0);
    sep.write(M + mailbox::A2I_SEND1 + 4, &[0, 0]);
    sep.write(M + mailbox::A2I_SEND1 + 6, &[0, 0]);
    assert_eq!(receive_words(&mut sep), None);
    // A read of a part of a word reads its bytes.
    write32(&mut sep, M + mailbox::A2I_SEND1 + 4, 0);
    let mut byte = [0; 1];
    sep.read(M + mailbox::I2A_RECV0 + 2, &mut byte);
    assert_eq!(byte[0], ROM_INVALIDATE_HMAC_DONE);
}

#[test]
fn a_snapshot_keeps_a_reply_that_waits_and_a_half_sent_message() {
    let mut sep = Sep::new("apple/sep");
    write32(&mut sep, M + mailbox::A2I_CONTROL, mailbox::CONTROL_ENABLE);
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 7, ROM_INVALIDATE_HMAC, 0, 0).encode(),
        0,
    );
    // The first three words of a second request.
    let second = message(ROM_ENDPOINT, 8, ROM_INVALIDATE_HMAC, 0, 0).encode();
    write32(&mut sep, M + mailbox::A2I_SEND0, second as u32);
    write32(&mut sep, M + mailbox::A2I_SEND0 + 4, (second >> 32) as u32);
    write32(&mut sep, M + mailbox::A2I_SEND1, 0);
    let saved = sep.save_state().unwrap();

    let mut other = Sep::new("apple/sep");
    assert_eq!(other.state_id(), "apple/sep");
    other.restore_state(&saved).unwrap();
    assert_eq!(
        flags(&mut other, mailbox::A2I_CONTROL),
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY
    );
    let (msg0, _) = receive_words(&mut other).unwrap();
    assert_eq!(SepMessage::decode(msg0).tag, 7);
    write32(&mut other, M + mailbox::A2I_SEND1 + 4, 0);
    let (msg0, _) = receive_words(&mut other).unwrap();
    assert_eq!(SepMessage::decode(msg0).tag, 8);
    assert!(other.restore_state(b"not json").is_err());
}

#[test]
fn a_reset_empties_both_queues_and_clears_the_enable_bit() {
    let mut sep = Sep::new("apple/sep");
    write32(&mut sep, M + mailbox::A2I_CONTROL, mailbox::CONTROL_ENABLE);
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC, 0, 0).encode(),
        0,
    );
    sep.reset().unwrap();
    assert_eq!(
        flags(&mut sep, mailbox::A2I_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    assert_eq!(receive_words(&mut sep), None);
}

#[test]
fn replies_that_find_i2a_full_wait_and_follow_as_the_guest_reads() {
    let mut sep = Sep::new("apple/sep");
    let request = |tag| message(ROM_ENDPOINT, tag, ROM_INVALIDATE_HMAC, 0, 0).encode();
    let sent = mailbox::DEPTH + WAITING + 3;
    for tag in 0..sent {
        send_words(&mut sep, request(tag as u8), 0);
    }
    assert_eq!(flags(&mut sep, mailbox::I2A_CONTROL), mailbox::CONTROL_FULL);
    assert_eq!(sep.counts(), (sent as u64, 0));
    // The guest reads what I2A held and what waited, in order. The three
    // replies past the waiting room are lost.
    let mut tags = Vec::new();
    while let Some((msg0, _)) = receive_words(&mut sep) {
        tags.push(SepMessage::decode(msg0).tag);
    }
    let kept: Vec<u8> = (0..(mailbox::DEPTH + WAITING) as u8).collect();
    assert_eq!(tags, kept);
}

#[test]
fn a_snapshot_keeps_the_stage_and_the_replies_that_wait() {
    let mut sep = Sep::new("apple/sep");
    boot_unread(&mut sep);
    // More replies than I2A holds: the ping, 20 times.
    let ping = message(STAC_ENDPOINT, 0xfc, STAC_PING, 0, 0);
    for _ in 0..20 {
        send_words(&mut sep, ping.encode(), 0);
    }
    let saved = sep.save_state().unwrap();
    let mut other = Sep::new("apple/sep");
    other.restore_state(&saved).unwrap();
    assert_eq!(other.boot(), sep.boot());
    assert_eq!(other.boot().stage, Stage::System);
    let read = |sep: &mut Sep| {
        let mut all = Vec::new();
        while let Some((msg0, _)) = receive_words(sep) {
            all.push(msg0);
        }
        all
    };
    let all = read(&mut other);
    // TZ0's one, the IMG4's one, what follows it into the system, and the
    // pings.
    assert_eq!(all.len(), 2 + TRACE_INTO_SYSTEM.len() + 20);
    assert_eq!(all, read(&mut sep));
    // A snapshot from before card #2814 has the mailbox only: the model
    // is in its boot ROM.
    let old = br#"{"mailbox":{"a2i":{"messages":[],"msg0":0},"i2a":{"messages":[],"msg0":0}}}"#;
    other.restore_state(old).unwrap();
    assert_eq!(other.boot(), Boot::default());
    assert_eq!(receive_words(&mut other), None);
}

/// The boot conversation with no read of I2A.
fn boot_unread(sep: &mut Sep) {
    for request in [
        message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 1),
        message(SHMEM_ENDPOINT, 0, SHMEM_SET, 0, 2),
    ] {
        send_words(sep, request.encode(), 0);
    }
}

#[test]
fn a_reset_puts_the_model_back_into_its_boot_rom() {
    let mut sep = Sep::new("apple/sep");
    boot(&mut sep);
    sep.reset().unwrap();
    assert_eq!(sep.boot(), Boot::default());
    assert_eq!(receive_words(&mut sep), None);
    // And it boots again.
    assert_eq!(boot(&mut sep).len(), 1 + TRACE_INTO_SYSTEM.len());
}

/// Card #2814, stop S19 (a trace of the 13.5 kernel on the model): in
/// the boot conversation the kernel sets bit 0 of the I2A control, then
/// polls that control and takes the answer only when the control has the
/// count of the queue. The SEP's mailbox has the fill of its queues, as
/// the mailbox of every ASC has (MC12c, stop S3).
#[test]
fn the_i2a_control_keeps_bit_0_and_has_the_count_of_the_replies() {
    let mut sep = Sep::new("apple/sep");
    let empty = read32(&mut sep, M + mailbox::I2A_CONTROL);
    assert_eq!(empty, mailbox::CONTROL_EMPTY);
    write32(
        &mut sep,
        M + mailbox::I2A_CONTROL,
        empty | mailbox::CONTROL_ENABLE,
    );
    assert_eq!(
        read32(&mut sep, M + mailbox::I2A_CONTROL),
        mailbox::CONTROL_EMPTY | mailbox::CONTROL_ENABLE
    );
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 1, ROM_BOOT_TZ0, 0, 0).encode(),
        0,
    );
    // Boot TZ0's one reply waits; get status adds two (card #2907).
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 2, ROM_GET_STATUS, 0, 0).encode(),
        0,
    );
    // Three replies wait: the count is 3, the write pointer 3, and bit 0
    // stays.
    let count = |control: u32| control >> mailbox::CONTROL_COUNT_SHIFT & 0xf;
    let control = read32(&mut sep, M + mailbox::I2A_CONTROL);
    assert_eq!(count(control), 3);
    assert_eq!(control >> mailbox::CONTROL_WPTR_SHIFT & 0xf, 3);
    assert_eq!(control & mailbox::CONTROL_ENABLE, mailbox::CONTROL_ENABLE);
    assert_eq!(control & mailbox::CONTROL_EMPTY, 0);
    // The high word of the second half has the count before the read.
    read64(&mut sep, M + mailbox::I2A_RECV0);
    let second = read64(&mut sep, M + mailbox::I2A_RECV1);
    assert_eq!(second as u32, 0);
    assert_eq!(
        (second >> 32) as u32 >> mailbox::RECV1_OUTCNT_SHIFT & 0xf,
        3
    );
    assert_eq!(count(read32(&mut sep, M + mailbox::I2A_CONTROL)), 2);
}

/// Card #2814: the node has four interrupts, and the model drives them as
/// the mailbox's four. The line of "I2A not empty" is high while a reply
/// waits for the guest, and the line of "I2A empty" is its opposite.
#[test]
fn a_reply_raises_the_line_of_i2a_not_empty_until_the_guest_reads_it() {
    let mut sep = Sep::new("apple/sep");
    let lines: [Arc<Line>; 4] = Default::default();
    sep.set_irqs(lines.clone().map(|line| line as Arc<dyn IrqLine>));
    let levels = || lines.each_ref().map(|line| *line.0.lock().unwrap());
    // Both queues empty.
    assert_eq!(levels(), [true, false, true, false]);
    // A message with no answer raises nothing.
    send_words(&mut sep, message(0x12, 0, 0, 0, 0).encode(), 0);
    assert_eq!(levels(), [true, false, true, false]);
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 1, ROM_GET_STATUS, 0, 0).encode(),
        0,
    );
    assert_eq!(levels(), [true, false, false, true]);
    assert!(receive_words(&mut sep).is_some());
    assert_eq!(levels(), [true, false, true, false]);
    // Boot TZ0 (one reply), then get status: two replies, and the line
    // stays high until the second is read.
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 2, ROM_BOOT_TZ0, 0, 0).encode(),
        0,
    );
    assert!(receive_words(&mut sep).is_some());
    assert_eq!(levels(), [true, false, true, false]);
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 4, ROM_GET_STATUS, 0, 0).encode(),
        0,
    );
    assert!(receive_words(&mut sep).is_some());
    assert_eq!(levels(), [true, false, false, true]);
    assert!(receive_words(&mut sep).is_some());
    assert_eq!(levels(), [true, false, true, false]);
    // A reset lowers it.
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 3, ROM_GET_STATUS, 0, 0).encode(),
        0,
    );
    sep.reset().unwrap();
    assert_eq!(levels(), [true, false, true, false]);
}

/// The guest's memory behind the SEP's DART, for the tests: 4 pages from
/// the page 3 on. An access outside does not translate.
type Memory = Arc<Mutex<Vec<u8>>>;

const INPUT: u32 = 3;
const OUTPUT: u32 = 5;

fn with_memory(sep: &mut Sep) -> Memory {
    let memory: Memory = Arc::new(Mutex::new(vec![0; 4 * 4096]));
    let (from, to) = (memory.clone(), memory.clone());
    let range = |at: u64, len: usize| {
        let start = at.checked_sub(3 * 4096)? as usize;
        Some(start..start + len)
    };
    sep.set_memory(
        Arc::new(move |at, bytes: &mut [u8]| {
            let memory = from.lock().unwrap();
            range(at, bytes.len())
                .and_then(|range| memory.get(range))
                .map(|source| bytes.copy_from_slice(source))
                .is_some()
        }),
        Arc::new(move |at, bytes: &[u8]| {
            let mut memory = to.lock().unwrap();
            range(at, bytes.len())
                .and_then(|range| memory.get_mut(range))
                .map(|target| target.copy_from_slice(bytes))
                .is_some()
        }),
    );
    memory
}

/// The four set-up requests of the key store's buffers, in the kernel's
/// order.
fn set_up_key_store(sep: &mut Sep, input: (u32, u32), output: (u32, u32)) {
    set_up_buffers(sep, SKS_ENDPOINT, input, output);
}

fn set_up_buffers(sep: &mut Sep, endpoint: u8, input: (u32, u32), output: (u32, u32)) {
    for (kind, data) in CONTROL_SETUP
        .into_iter()
        .zip([input.1, input.0, output.1, output.0])
    {
        let request = message(CONTROL_ENDPOINT, 9, kind, endpoint, data);
        assert_eq!(
            exchange(sep, request).last(),
            Some(&message(CONTROL_ENDPOINT, 9, CONTROL_ACK, 0, data))
        );
    }
}

/// A made-up key store request of `command` with `len` bytes, carrying a head
/// checksum under the plain rule a 27.3.1 guest uses, so the model answers it.
fn valid_key_store_request(command: u8, len: usize) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut bytes: Vec<u8> = (0..len)
        .map(|i| (i as u8).wrapping_mul(7).wrapping_add(1))
        .collect();
    // 0x2a names a part at +0x60: give it a size that fits the message.
    if command == 0x2a {
        let part = (len - 0x64) as u32;
        bytes[0x60..0x64].copy_from_slice(&part.to_le_bytes());
    }
    let checksum = Sha256::digest(&bytes[0x14..]);
    bytes[0x04..0x14].copy_from_slice(&checksum[..16]);
    bytes
}

/// The status and the output size of the key store's answer to `command`
/// with a request of `size` bytes.
fn key_store(sep: &mut Sep, command: u8, size: u32) -> (u8, u32) {
    let replies = exchange(sep, message(SKS_ENDPOINT, command, 7, 0, size << 16));
    let [reply] = replies[..] else {
        panic!("one answer")
    };
    assert_eq!(
        (reply.endpoint, reply.tag, reply.kind, reply.data & 0xffff),
        (SKS_ENDPOINT, command | 0x80, 7, 0)
    );
    (reply.param, reply.data >> 16)
}

/// Card #3044, F2: a request is read from the buffer that the control
/// endpoint set up. What does not fit in it, is not mapped, is smaller than
/// a head or names more than it has fails, and is noted once. The sizes are
/// those of `card-3037.md`, section 4.
#[test]
fn a_key_store_request_is_read_from_the_guests_buffer_and_checked() {
    use key_store::{Bad, Buffer, Buffers};
    let mut sep = Sep::new("apple/sep");
    let memory = with_memory(&mut sep);
    boot(&mut sep);
    // No buffer is set up, as after a snapshot from before the card: the
    // answer has no output and nothing is refused.
    assert_eq!(key_store(&mut sep, 0x48, 476), (0, 0));
    // The buffers of another endpoint are not those of the key store.
    let other = message(CONTROL_ENDPOINT, 1, CONTROL_SETUP[0], SBIO_ENDPOINT, 64);
    exchange(&mut sep, other);
    assert_eq!(sep.boot().key_store, Buffers::default());

    set_up_key_store(&mut sep, (INPUT, 2048), (OUTPUT, 4096));
    let buffer = |page, len| Buffer {
        page: Some(page),
        len: Some(len),
    };
    let buffers = Buffers {
        input: buffer(INPUT, 2048),
        output: buffer(OUTPUT, 4096),
    };
    assert_eq!(sep.boot().key_store, buffers);
    assert_eq!(key_store(&mut sep, 0x48, 476), (0, 0));
    assert_eq!(key_store(&mut sep, 0x48, 2048), (0, 0));
    assert!(sep.refused().is_empty());

    for size in [0, 0x54, 0x61] {
        assert_eq!(key_store(&mut sep, 0x48, size), (SKS_FAILED, 0));
    }
    assert_eq!(key_store(&mut sep, 0x48, 2052), (SKS_FAILED, 0));
    // A part that ends with the request, then one that ends 1 byte past it.
    let size = 0x6c + 32;
    memory.lock().unwrap()[0x68] = 32;
    assert_eq!(key_store(&mut sep, 0x22, size).0, 0);
    memory.lock().unwrap()[0x68] = 33;
    assert_eq!(key_store(&mut sep, 0x22, size), (SKS_FAILED, 0));
    memory.lock().unwrap()[0x68..0x6c].fill(0xff);
    assert_eq!(key_store(&mut sep, 0x22, size), (SKS_FAILED, 0));
    // A page that the DART does not map, the highest one among them.
    for page in [0, 7, u32::MAX] {
        set_up_key_store(&mut sep, (page, 0x1_0000), (OUTPUT, 4096));
        assert_eq!(key_store(&mut sep, 0x19, 104), (SKS_FAILED, 0));
    }
    let refused: Vec<_> = sep.refused().iter().copied().collect();
    assert_eq!(
        refused,
        [
            (0x19, Bad::NotMapped),
            (0x22, Bad::Part),
            (0x48, Bad::PastBuffer),
            (0x48, Bad::Size),
        ]
    );

    // The set-up is state: a snapshot keeps it, and a reset forgets it.
    let state = sep.save_state().unwrap();
    let set_up = sep.boot().key_store;
    sep.reset().unwrap();
    assert_eq!(sep.boot().key_store, Buffers::default());
    sep.restore_state(&state).unwrap();
    assert_eq!(sep.boot().key_store, set_up);

    // An answer is written as far as the output buffer goes, and no more.
    let (_, write) = sep.memory.as_ref().unwrap();
    let answer = [0xa5; 96];
    assert_eq!(key_store::write(buffers.output, &answer, write), Ok(96));
    assert_eq!(memory.lock().unwrap()[0x2000..][..96], answer);
    assert_eq!(
        key_store::write(buffer(OUTPUT, 95), &answer, write),
        Err(Bad::PastBuffer)
    );
    assert_eq!(
        key_store::write(buffer(7, 4096), &answer, write),
        Err(Bad::NotMapped)
    );
}

/// The body of the fuzz target `apple_sep` over a seeded mutator: whole
/// requests, then every kind of a wrong size.
#[test]
fn the_fuzz_body_of_the_key_store_holds_on_seeded_requests() {
    let mut mutator = crate::apple::agx::fuzzing::Mutator::new(0x3044);
    let (mut read, mut refused) = (0, 0);
    for _ in 0..20_000 {
        let step = mutator.step();
        let (command, offset) = key_store::PARTS[step as usize % key_store::PARTS.len()];
        let size = 0x60 + 4 * ((step >> 8) % 0x100) as usize;
        let mut input = vec![command];
        // The size of the message and the length of the buffer.
        input.extend((size as u16).to_le_bytes());
        input.extend(((step >> 32) as u16 % 0x800).to_le_bytes());
        input.resize(fuzzing::HEAD + size, (step >> 40) as u8);
        let word = fuzzing::HEAD + offset;
        if let Some(word) = input.get_mut(word..word + 4) {
            word.copy_from_slice(&((step >> 48) as u32 % 0x400).to_le_bytes());
        }
        if fuzzing::one(&input) {
            read += 1;
        } else {
            refused += 1;
        }
        fuzzing::one(&input[..(mutator.step() as usize) % input.len()]);
    }
    assert!(read > 500 && refused > 500, "{read} read, {refused} not");
}

/// Card #3044 and card #3391: 0x4d (negotiate) and 0x2a (set_env) carry an
/// output the kernel accepts, written into the output buffer. The other
/// commands with an output on a real SEP (`card-3037.md`, P2) still say
/// "done" without one, and write nothing.
#[test]
fn the_key_store_writes_the_negotiate_and_set_env_answers_and_no_other() {
    let mut sep = Sep::new("apple/sep");
    let memory = with_memory(&mut sep);
    boot(&mut sep);
    set_up_key_store(&mut sep, (INPUT, 4096), (OUTPUT, 4096));
    memory.lock().unwrap()[0x2000..].fill(0xee);
    // Each with the size of its request in the boots of card #3021. These
    // write nothing: the output buffer keeps its fill.
    for (command, size) in [(0x1b, 96), (0x44, 128), (0x47, 148), (0x22, 140)] {
        assert_eq!(key_store(&mut sep, command, size), (0, 0), "{command:#x}");
    }
    assert!(memory.lock().unwrap()[0x2000..].iter().all(|b| *b == 0xee));
    // 0x4d and 0x2a write their answer, built from the request in the input
    // buffer. Each request carries a head checksum under the 27.3.1 rule.
    for (command, size, len) in [(0x4d, 92u32, 0x5cusize), (0x2a, 1136, 0x58)] {
        let bytes = valid_key_store_request(command, size as usize);
        memory.lock().unwrap()[..size as usize].copy_from_slice(&bytes);
        let request = key_store::Request::parse(command, bytes).unwrap();
        let expect = key_store::answer(command, &request).unwrap();
        assert_eq!(expect.len(), len);
        assert_eq!(
            key_store(&mut sep, command, size),
            (0, len as u32),
            "{command:#x}"
        );
        assert_eq!(memory.lock().unwrap()[0x2000..][..len], expect[..]);
    }
    assert!(sep.refused().is_empty());
}

/// A made-up request of 0x47 in the form of the 27.3.1 guest (card #3593): a
/// part of `part` bytes at +0x60, the operation behind it, and 20 bytes.
fn volume_request(part: usize, operation: u32) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut bytes = vec![0u8; key_store::VOLUME_PART];
    bytes.extend((part as u32).to_le_bytes());
    bytes.extend(vec![0x5a; part]);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes.extend(operation.to_le_bytes());
    bytes.extend([0; 20]);
    let checksum = Sha256::digest(&bytes[0x14..]);
    bytes[0x04..0x14].copy_from_slice(&checksum[..16]);
    bytes
}

/// Card #3593: the model says that it does not support the protection whose
/// state the setup of 27.3.1 asks for. An operation it does not know, every other
/// command and a guest with another checksum, a 13.5 one, keep the status of
/// the command, and nothing is written into the output buffer.
#[test]
fn the_key_store_does_not_support_the_state_of_the_data_protection() {
    use key_store::{PROTECTION_STATE, UNSUPPORTED, VOLUME};
    let mut sep = Sep::new("apple/sep");
    let memory = with_memory(&mut sep);
    boot(&mut sep);
    set_up_key_store(&mut sep, (INPUT, 4096), (OUTPUT, 4096));
    memory.lock().unwrap()[0x2000..].fill(0xee);
    let mut ask = |command, bytes: &[u8]| {
        memory.lock().unwrap()[..bytes.len()].copy_from_slice(bytes);
        key_store(&mut sep, command, bytes.len() as u32)
    };
    // The guest's request has a part of 35 bytes, which is 160 bytes in all.
    assert_eq!(volume_request(35, PROTECTION_STATE).len(), 160);
    // The operation is behind the padded part. A part of 24 bytes is that of
    // the 148 bytes of `card-3037.md`.
    for part in [24, 33, 35, 36] {
        let request = volume_request(part, PROTECTION_STATE);
        assert_eq!(ask(VOLUME, &request), (UNSUPPORTED, 0), "a part of {part}");
    }
    for operation in [0, 0x10, 0x12, 0x19, 0x1b, u32::MAX] {
        assert_eq!(ask(VOLUME, &volume_request(35, operation)), (0, 0));
    }
    let request = volume_request(35, PROTECTION_STATE);
    assert_eq!(ask(0x44, &request), (0, 0));
    let mut foreign = request.clone();
    foreign[0x04] ^= 0xff;
    assert_eq!(ask(VOLUME, &foreign), (0, 0));
    assert!(memory.lock().unwrap()[0x2000..].iter().all(|b| *b == 0xee));
    assert!(sep.refused().is_empty());
}

/// Card #3593, stop G2451: the model keeps no identity of an owner, so it says
/// that there is none, and writes no output. A 13.5 guest, whose checksum is
/// another, keeps the status of the command.
#[test]
fn the_key_store_has_no_owner() {
    use key_store::{NOT_THERE, OWNER, VOLUME};
    let mut sep = Sep::new("apple/sep");
    let memory = with_memory(&mut sep);
    boot(&mut sep);
    set_up_key_store(&mut sep, (INPUT, 4096), (OUTPUT, 4096));
    memory.lock().unwrap()[0x2000..].fill(0xee);
    let mut ask = |command, bytes: &[u8]| {
        memory.lock().unwrap()[..bytes.len()].copy_from_slice(bytes);
        key_store(&mut sep, command, bytes.len() as u32)
    };
    let request = volume_request(35, OWNER);
    assert_eq!(ask(VOLUME, &request), (NOT_THERE, 0));
    assert_eq!(ask(0x44, &request), (0, 0));
    let mut foreign = request.clone();
    foreign[0x04] ^= 0xff;
    assert_eq!(ask(VOLUME, &foreign), (0, 0));
    assert!(memory.lock().unwrap()[0x2000..].iter().all(|b| *b == 0xee));
    assert!(sep.refused().is_empty());
}

/// Card #3593: a part that ends at the end of the request, or past it, has no
/// operation behind it, and the request keeps the status of its command.
#[test]
fn a_volume_request_without_an_operation_keeps_its_status() {
    use sha2::{Digest, Sha256};
    let whole = volume_request(35, key_store::PROTECTION_STATE);
    for (len, size) in [
        (160, 60u32),
        (160, 61),
        (160, u32::MAX),
        (0x60, 0),
        (0x64, 0),
    ] {
        let mut bytes = whole[..len].to_vec();
        if let Some(word) = bytes.get_mut(0x60..0x64) {
            word.copy_from_slice(&size.to_le_bytes());
        }
        let checksum = Sha256::digest(&bytes[0x14..]);
        bytes[0x04..0x14].copy_from_slice(&checksum[..16]);
        // 0x44 has no part of its own that the reader checks first.
        let request = key_store::Request::parse(0x44, bytes).expect("a request");
        assert_eq!(key_store::status(key_store::VOLUME, &request), None);
    }
}

/// Card #3260, stop G1513: each request for random bits gets the ack with
/// its tag and a word of its own. The tag is that of a trace of our model.
#[test]
fn the_control_endpoint_gives_random_bits() {
    let mut sep = Sep::new("sep");
    boot(&mut sep);
    let words: Vec<u32> = (0..8)
        .map(|_| {
            let request = message(CONTROL_ENDPOINT, 8, CONTROL_RANDOM, 0, 0);
            let answers = exchange(&mut sep, request);
            assert_eq!(answers.len(), 1, "{answers:x?}");
            let data = answers[0].data;
            assert_eq!(
                answers[0],
                message(CONTROL_ENDPOINT, 8, CONTROL_ACK, 0, data)
            );
            data
        })
        .collect();
    let different: std::collections::BTreeSet<u32> = words.iter().copied().collect();
    assert!(different.len() > 1, "eight words are not all the same");
}

/// The answer in the output buffer to a request that the key bags take: its
/// body. The head gives back the request's, with a checksum of its own.
fn key_bag(sep: &mut Sep, memory: &Memory, command: u8, body: &[u8]) -> (u8, Vec<u8>) {
    let request = fuzzing::request(key_bags::version(command).unwrap_or(0), body);
    let bytes = request.bytes();
    memory.lock().unwrap()[..bytes.len()].copy_from_slice(bytes);
    let (status, size) = key_store(sep, command, bytes.len() as u32);
    if size == 0 {
        return (status, Vec::new());
    }
    let answer = memory.lock().unwrap()[0x2000..][..size as usize].to_vec();
    assert_eq!(answer[..4], bytes[..4]);
    assert_eq!(answer[0x14..key_store::ANSWER_HEAD], bytes[0x14..0x50]);
    assert_eq!(answer[0x04..0x14], key_store::digest16(&answer[0x14..]));
    (status, answer[key_store::BODY..].to_vec())
}

/// Card #3678: the key bags answer through the guest's buffers, for a request
/// of the 27.3.1 form alone, and only when the machine keeps their state. A
/// command that is not built fails and is named once, and a reset or a
/// restored snapshot leaves no bag loaded.
#[test]
fn the_key_bags_answer_a_27_3_1_guest_through_its_buffers() {
    use key_bags::{KeyBags, MAKE, SAVE};
    let make = [&[0; 16][..], &4u32.to_le_bytes(), b"made", &[0; 8]].concat();
    let save = |handle: u32| [&[0; 8][..], &handle.to_le_bytes()].concat();
    let set_up = |sep: &mut Sep| {
        let memory = with_memory(sep);
        boot(sep);
        set_up_key_store(sep, (INPUT, 4096), (OUTPUT, 4096));
        memory
    };
    // Without a state the model has no bag to make.
    let mut sep = Sep::new("apple/sep");
    let memory = set_up(&mut sep);
    assert_eq!(
        key_bag(&mut sep, &memory, MAKE, &make),
        (SKS_FAILED, vec![])
    );

    sep.set_key_bags(KeyBags::in_memory());
    let handle = [1, 0, 0, 0, 0, 0, 0, 0].to_vec();
    assert_eq!(key_bag(&mut sep, &memory, MAKE, &make), (0, handle));
    let (status, block) = key_bag(&mut sep, &memory, SAVE, &save(1));
    assert_eq!((status, block.len() > 128), (0, true));
    assert!(sep.refused().is_empty());
    for _ in 0..2 {
        let refused = key_bag(&mut sep, &memory, 0x23, &[0; 32]);
        assert_eq!(refused, (SKS_FAILED, vec![]));
    }
    let not_built = [(0x23, key_store::Bad::NotBuilt)];
    assert!(sep.refused().iter().eq(&not_built));
    // Card #3694: no data for the state of a session that is there, and then
    // the data of a made-up file: a set of one field, whose bag is locked.
    let ask = [&[0; 8][..], &1u32.to_le_bytes(), &[0; 4]].concat();
    let refused = key_bag(&mut sep, &memory, key_bags::EXTENDED_STATE, &ask);
    assert_eq!(refused, (SKS_FAILED, vec![]));
    let no_data = (key_bags::EXTENDED_STATE, key_store::Bad::NoSessionData);
    assert!(sep.refused().contains(&no_data));
    let data = vmlab_hv_proto::sep_session::SepSession::parse(b"shut locked").unwrap();
    sep.key_bags.as_mut().unwrap().give_session_data(data);
    let set = b"\x0d\0\0\0\x31\x0b\x30\x09\x0c\x04shut\x02\x01\x01\0\0\0".to_vec();
    let answer = key_bag(&mut sep, &memory, key_bags::EXTENDED_STATE, &ask);
    assert_eq!(answer, (0, set));

    // A 13.5 guest: the checksum of its head is not the one of the rule.
    memory.lock().unwrap()[0x04] ^= 1;
    for (command, status) in [(0x01, 0xff), (0x04, 0xfd), (0x18, 0xff), (0x21, 0xff)] {
        assert_eq!(key_store(&mut sep, command, 124), (status, 0));
    }
    assert_eq!(sep.refused().len(), 2);

    let state = sep.save_state().unwrap();
    sep.restore_state(&state).unwrap();
    let no_session = (key_bags::NO_SESSION, vec![]);
    assert_eq!(key_bag(&mut sep, &memory, SAVE, &save(1)), no_session);
    assert_eq!(key_bag(&mut sep, &memory, MAKE, &make).0, 0);
    sep.reset().unwrap();
    let memory = set_up(&mut sep);
    assert_eq!(key_bag(&mut sep, &memory, SAVE, &save(1)), no_session);
}

/// Card #3859: without the fields of a block the guest gets the statuses that
/// it had before the key store made blocks: a refused verifier and token, and
/// a size command that is done and has no size. With them it gets both.
#[test]
fn a_guest_without_the_fields_of_a_block_gets_no_verifier() {
    use key_bags::{KeyBags, verifiers};
    let part = |bytes: &[u8]| [&(bytes.len() as u32).to_le_bytes(), bytes].concat();
    let body = |rest: &[&[u8]]| [&[0; 8][..], &part(&[0; 36]), &rest.concat()].concat();
    let new = body(&[&[0; 4], &part(b"made"), &part(&[1; 16])]);
    let size = body(&[&2u32.to_le_bytes()]);
    let old = "shut locked\n";
    let whole = old.to_owned()
        + "k block-kind\nn block-name\nu block-user\nz block-zero\ne block-zero-bytes\n";
    for (file, made) in [(None, false), (Some(old), false), (Some(&whole[..]), true)] {
        let mut sep = Sep::new("apple/sep");
        let mut bags = KeyBags::in_memory();
        if let Some(text) = file {
            let data = vmlab_hv_proto::sep_session::SepSession::parse(text.as_bytes());
            bags.give_session_data(data.unwrap());
        }
        sep.set_key_bags(bags);
        let memory = with_memory(&mut sep);
        boot(&mut sep);
        set_up_key_store(&mut sep, (INPUT, 4096), (OUTPUT, 4096));
        let (status, room) = key_bag(&mut sep, &memory, verifiers::SIZE, &size);
        assert_eq!((status, room.len()), (0, if made { 8 } else { 0 }));
        let (status, block) = key_bag(&mut sep, &memory, verifiers::NEW, &new);
        let want = if made { 0 } else { SKS_FAILED };
        assert_eq!((status, block.is_empty()), (want, !made));
        let no_data = (verifiers::NEW, key_store::Bad::NoBlockData);
        assert_eq!(sep.refused().contains(&no_data), !made);
    }
}

/// Card #3759: the credential manager reads the request of macOS 27.3.1 from
/// the buffer that the guest set up, and answers into the other one: the size
/// in the two bytes of the message's type and parameter, and 0 as the error.
/// A refusal has the error word and no output. A restart, a restored snapshot
/// and a sleep's first message make no context. A machine without the setting,
/// a 13.5 one, keeps the answers and the silence that it had, with the same
/// buffers and the same requests.
#[test]
fn the_credential_manager_answers_a_27_3_1_guest_through_its_buffers() {
    use credentials::{REQUEST, Refusal, tests as contexts};
    let send = |sep: &mut Sep, memory: &Memory, command: u8, body: &[u8]| {
        let bytes = contexts::request(command, body);
        let mut held = memory.lock().unwrap();
        held[..bytes.len()].copy_from_slice(&bytes);
        held[0x2000..].fill(0);
        drop(held);
        let sent = message(SCRD_ENDPOINT, REQUEST, bytes.len() as u8, 0, 0);
        let replies = exchange(sep, sent);
        let written = memory.lock().unwrap()[0x2000..].to_vec();
        (replies, written)
    };
    let set_up = |sep: &mut Sep| {
        let memory = with_memory(sep);
        boot(sep);
        set_up_buffers(sep, SCRD_ENDPOINT, (INPUT, 4096), (OUTPUT, 4096));
        assert_eq!(sep.boot().key_store, key_store::Buffers::default());
        memory
    };
    let make = contexts::USER.to_le_bytes();
    let no = [message(SCRD_ENDPOINT, REQUEST, 0, 0, SCRD_FAILED)];

    let mut sep = Sep::new("apple/sep");
    sep.fail_unknown_credentials();
    let memory = set_up(&mut sep);
    for again in [0, 1, 2] {
        let (replies, written) = send(&mut sep, &memory, credentials::CREATE, &make);
        assert_eq!(replies, [message(SCRD_ENDPOINT, REQUEST, 0x21, 0, 0)]);
        let handle = written[credentials::ANSWER_HEAD..][..credentials::HANDLE].to_vec();
        assert!(written[0x21..].iter().all(|byte| *byte == 0));
        let (replies, _) = send(&mut sep, &memory, credentials::SHARE, &handle);
        assert_eq!(replies, [message(SCRD_ENDPOINT, REQUEST, 12, 0, 0)]);
        match again {
            0 => {
                let state = sep.save_state().unwrap();
                sep.restore_state(&state).unwrap();
            }
            1 => {
                sep.reset().unwrap();
                boot(&mut sep);
                set_up_buffers(&mut sep, SCRD_ENDPOINT, (INPUT, 4096), (OUTPUT, 4096));
            }
            _ => break,
        }
        // The context of before is gone, and nothing is written.
        let (replies, written) = send(&mut sep, &memory, credentials::SHARE, &handle);
        assert_eq!(replies, no);
        assert!(written.iter().all(|byte| *byte == 0));
    }
    // A password in a context (card #3848): the guest gets it through its
    // buffers, no snapshot has it, and a restore and a reset end it.
    for restore in [true, false] {
        let handle = contexts::entered(&mut sep.credentials, contexts::USER);
        let ask = contexts::question_for_the_password(&handle);
        let (replies, written) = send(&mut sep, &memory, credentials::DATA, &ask);
        // The packing adds 33 bytes to the 7 of the password.
        assert_eq!(replies, [message(SCRD_ENDPOINT, REQUEST, 12 + 40, 0, 0)]);
        let packed = &written[credentials::ANSWER_HEAD..][..40];
        let password = contexts::open(&mut sep.credentials, &handle, packed);
        assert_eq!(password, Ok(b"made up".to_vec()));
        let state = sep.save_state().unwrap();
        let text = String::from_utf8(state.clone()).unwrap();
        // As text, and as a list of its bytes.
        assert!(!text.contains("made up") && !text.contains("109,97,100"));
        if restore {
            sep.restore_state(&state).unwrap();
        } else {
            sep.reset().unwrap();
            boot(&mut sep);
            set_up_buffers(&mut sep, SCRD_ENDPOINT, (INPUT, 4096), (OUTPUT, 4096));
        }
        let (replies, written) = send(&mut sep, &memory, credentials::DATA, &ask);
        assert_eq!(replies, no);
        assert!(written.iter().all(|byte| *byte == 0));
    }
    // A command that is not built, and a buffer that is too small.
    assert_eq!(send(&mut sep, &memory, 0x33, &[]).0, no);
    set_up_buffers(&mut sep, SCRD_ENDPOINT, (INPUT, 16), (OUTPUT, 4096));
    assert_eq!(send(&mut sep, &memory, credentials::VERSION, &[0]).0, no);
    set_up_buffers(&mut sep, SCRD_ENDPOINT, (INPUT, 4096), (OUTPUT, 8));
    assert_eq!(send(&mut sep, &memory, credentials::VERSION, &[0]).0, no);
    assert!(!sep.credentials.refuse(0x33, Refusal::NotBuilt));
    // 13.5 sends another number in the place of the tag: its answers are those
    // of the list.
    assert_eq!(
        exchange(&mut sep, message(SCRD_ENDPOINT, 1, 0x08, 0, 0)),
        [message(SCRD_ENDPOINT, 1, 0x00, 0, 0)]
    );

    // 13.5: no request is read, and no context is made.
    let mut old = Sep::new("apple/sep");
    let memory = set_up(&mut old);
    for command in [credentials::CREATE, credentials::VERSION] {
        let (replies, written) = send(&mut old, &memory, command, &make);
        assert_eq!(replies, []);
        assert!(written.iter().all(|byte| *byte == 0));
    }
    let mut plain = Sep::new("apple/sep");
    boot(&mut plain);
    for tag in [1, REQUEST] {
        for kind in 0..=u8::MAX {
            let sent = message(SCRD_ENDPOINT, tag, kind, 0, 0);
            assert_eq!(exchange(&mut old, sent), exchange(&mut plain, sent));
        }
    }
}
