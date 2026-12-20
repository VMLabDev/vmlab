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
        [rom(ROM_BOOT_TZ0_DONE, 0), rom(ROM_BOOT_TZ0_DONE_2, 0)]
    );
    assert_eq!(sep.boot().stage, Stage::Tz0);
    assert_eq!(
        exchange(sep, rom(ROM_GET_STATUS, 0)),
        [rom(ROM_STATUS_OK, STATUS_TZ0)]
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
        }
    );
    // The answer to boot IMG4 first, then the discovery.
    assert_eq!(
        replies[0],
        message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4_DONE, 0, 0)
    );
    assert_eq!(replies[1..8], discovery());
    assert_eq!(replies[8], alive());
    assert_eq!(replies[9..], started());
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
        [rom(ROM_BOOT_TZ0_DONE, 0), rom(ROM_BOOT_TZ0_DONE_2, 0)]
    );
    assert_eq!(
        exchange(&mut sep, rom(ROM_GET_STATUS, 0)),
        [rom(ROM_STATUS_OK, 2)]
    );
    assert_eq!(exchange(&mut sep, rom(ROM_BOOT_IMG4, 0x40)), []);
    assert_eq!(SHMEM_SET_13, 0x14);
    let replies = exchange(
        &mut sep,
        message(SHMEM_ENDPOINT, 1, SHMEM_SET_13, 0, 0x6000),
    );
    assert_eq!(replies[0], rom(ROM_BOOT_IMG4_DONE, 0));
    assert_eq!(replies[1..8], discovery());
    assert_eq!(replies[8], alive());
    assert_eq!(replies[9..], started());
    assert_eq!(
        sep.boot(),
        Boot {
            stage: Stage::System,
            firmware: Some(0x40),
            shared_memory: Some(0x6000),
        }
    );
    assert_eq!(sep.counts(), (5, 0));
}

/// Card #2837, stop S24: after the discovery the SEP's system says on the
/// control endpoint that it is up, unasked and once. The type is the one
/// that the sweep against the 13.5 kernel found (0xd, with tag, parameter
/// and data 0), and it is the last message of the boot. A message of the
/// kernel on the control endpoint gets no second one. The two pages are
/// made up.
#[test]
fn after_the_discovery_the_control_endpoint_says_that_the_system_is_up() {
    assert_eq!((CONTROL_ENDPOINT, CONTROL_ALIVE), (0x00, 0xd));
    assert_eq!(alive(), message(0x00, 0, 0xd, 0, 0));
    assert_eq!(alive().encode(), 0xd_0000);
    let mut sep = Sep::new("apple/sep");
    // In the boot ROM and in its second stage nothing says so.
    let before = [
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_GET_STATUS, 0, 0)),
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0)),
        exchange(&mut sep, message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 7)),
    ];
    assert!(before.iter().flatten().all(|m| *m != alive()));
    let replies = exchange(&mut sep, message(SHMEM_ENDPOINT, 1, SHMEM_SET_13, 0, 0x123));
    assert_eq!(sep.boot().stage, Stage::System);
    assert_eq!(replies.iter().filter(|m| **m == alive()).count(), 1);
    // Every endpoint is named before it, and only the messages that the
    // endpoints have started follow it (card #2852, stop S30).
    let at = replies.iter().position(|m| *m == alive()).unwrap();
    assert!(
        replies[..at]
            .iter()
            .all(|m| m.endpoint != DISCOVERY_ENDPOINT || m.kind == DISCOVERY_ADVERTISE)
    );
    assert_eq!(replies[at + 1..], started());
    assert_eq!(
        describe(alive()),
        "the control endpoint: the SEP's system is up"
    );
    // The kernel's own message of that type, or another on the control
    // endpoint that sets up no buffer (card #2852), gets a log line and
    // no reply.
    for kind in [CONTROL_ALIVE, 0x12, 0x6] {
        assert_eq!(
            exchange(&mut sep, message(CONTROL_ENDPOINT, 1, kind, 0, 0)),
            []
        );
    }
}

#[test]
fn the_discovery_names_each_endpoint_that_has_four_characters() {
    let named = discovery();
    // T1's table has 15 endpoints. Seven have a name of four characters
    // in it: sse, xars, xarm, hibe, pnon, skdl and stac.
    assert_eq!(ENDPOINTS.len(), 15);
    assert_eq!(named.len(), 7);
    for (index, e) in ENDPOINTS.iter().enumerate() {
        assert!(index == 0 || ENDPOINTS[index - 1].number < e.number);
        assert_eq!(endpoint_of(e.number), Some(e));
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
    assert_eq!(named[2].param, 0x13);
    assert_eq!(named[2].data, u32::from_be_bytes(*b"xarm"));
    // The boot endpoints and the endpoints T1 only describes are not
    // named.
    for number in [0x00, 0x08, 0x0a, 0x0e, 0x12, 0xfd, 0xfe, 0xff] {
        assert!(named.iter().all(|m| m.param != number), "{number:#x}");
    }
}

/// Card #2852, stop S30: the 13.5 kernel publishes the service of a SEP
/// endpoint only after the discovery says that the endpoint has started,
/// and kernelmanagerd waits for the boot policy's service before it
/// checks in. The message has the type 1, the endpoint as its parameter
/// and the endpoint's OOL buffer sizes as its data: one of T1's four
/// values, 0x2020202 for the two xART endpoints, whose service panics on
/// 0x1010101 and on 0x2020404, and 0x1010101 for the rest (the boots).
#[test]
fn the_discovery_says_that_each_named_endpoint_has_started() {
    assert_eq!(DISCOVERY_STARTED, 1);
    let named = discovery();
    let started = started();
    assert_eq!(started.len(), named.len());
    let t1 = [0x0202_0202, 0x0101_0101, 0, 0x0202_0404];
    for (name, start) in named.iter().zip(&started) {
        assert_eq!(
            (start.endpoint, start.tag, start.kind, start.param),
            (DISCOVERY_ENDPOINT, 0, 1, name.param)
        );
        assert!(t1.contains(&start.data), "{:#x}", start.data);
        let e = endpoint_of(start.param).unwrap();
        assert_eq!(Some(start.data), e.ool);
        let xart = [b"xars", b"xarm"].contains(&&e.fourcc.unwrap());
        assert_eq!(start.data, if xart { OOL_XART } else { OOL_ONE });
    }
    // The boot policy's endpoint, which kernelmanagerd waits for.
    let pnon = started.iter().find(|m| m.param == 0x15).unwrap();
    assert_eq!(pnon.encode(), 0x0101_0101_1501_00fd);
    // An endpoint that the discovery does not name has no sizes.
    for e in ENDPOINTS.iter().filter(|e| e.fourcc.is_none()) {
        assert_eq!(e.ool, None, "{:#x}", e.number);
    }
    assert_eq!(
        describe(started[0]),
        "the discovery: an endpoint has started"
    );
}

/// Card #2852, stop S31: in the SEP's system the 13.5 kernel sets up the
/// buffers of each of three started endpoints with four requests to the
/// control endpoint, the types 4, 2, 5 and 3, each sent after the answer
/// to the one before, with the endpoint as the parameter and a page or a
/// length as the data. The control endpoint answers each with the type 1,
/// the request's tag and data, and 0 as the parameter (T1; the parameter
/// by the boots). The pages and lengths are made up.
#[test]
fn the_control_endpoint_answers_the_set_up_of_an_endpoints_buffers() {
    assert_eq!((CONTROL_ACK, CONTROL_SETUP), (1, [4, 2, 5, 3]));
    let mut sep = Sep::new("apple/sep");
    // Before the SEP's system a request gets no answer.
    let early = message(CONTROL_ENDPOINT, 5, 0x4, 0x17, 0x4_0000);
    assert_eq!(exchange(&mut sep, early), []);
    assert_eq!(sep.counts(), (0, 1));
    boot(&mut sep);
    let mut tag = 5;
    for endpoint in [0x17, 0x18, 0x13] {
        for (kind, data) in CONTROL_SETUP
            .into_iter()
            .zip([0x4_0000, 0x1, 0x8_0000, 0x1])
        {
            let request = message(CONTROL_ENDPOINT, tag, kind, endpoint, data);
            assert_eq!(
                exchange(&mut sep, request),
                [message(CONTROL_ENDPOINT, tag, CONTROL_ACK, 0, data)]
            );
            tag += 1;
        }
    }
    assert_eq!(sep.counts(), (5 + 12, 1));
    // The control endpoint's other requests still get no answer: the
    // kernel's type 0x14 among them, which it sends once.
    for kind in [0x14, 0x6, 0x12] {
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
    // memory, a message to the key store and to the xART manager, and a
    // control message that sets up no buffer (card #2852).
    let others = [
        message(ROM_ENDPOINT, 0, ROM_GET_STATUS, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_BOOT_TZ0, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_BOOT_IMG4, 0, 1),
        message(SHMEM_ENDPOINT, 0, SHMEM_SET, 0, 2),
        message(0x12, 1, 0, 0, 0),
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
    assert_eq!(exchange(&mut sep, tz0).len(), 2);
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
    // TZ0's two, the IMG4's one, the discovery, the message that the
    // system is up, the endpoints that have started, and the pings.
    assert_eq!(all.len(), 3 + discovery().len() + 1 + started().len() + 20);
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
    assert_eq!(
        boot(&mut sep).len(),
        1 + discovery().len() + 1 + started().len()
    );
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
    // Two replies wait: the count is 2, the write pointer 2, and bit 0
    // stays.
    let count = |control: u32| control >> mailbox::CONTROL_COUNT_SHIFT & 0xf;
    let control = read32(&mut sep, M + mailbox::I2A_CONTROL);
    assert_eq!(count(control), 2);
    assert_eq!(control >> mailbox::CONTROL_WPTR_SHIFT & 0xf, 2);
    assert_eq!(control & mailbox::CONTROL_ENABLE, mailbox::CONTROL_ENABLE);
    assert_eq!(control & mailbox::CONTROL_EMPTY, 0);
    // The high word of the second half has the count before the read.
    read64(&mut sep, M + mailbox::I2A_RECV0);
    let second = read64(&mut sep, M + mailbox::I2A_RECV1);
    assert_eq!(second as u32, 0);
    assert_eq!(
        (second >> 32) as u32 >> mailbox::RECV1_OUTCNT_SHIFT & 0xf,
        2
    );
    assert_eq!(count(read32(&mut sep, M + mailbox::I2A_CONTROL)), 1);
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
    // Two replies: the line stays high until the second is read.
    send_words(
        &mut sep,
        message(ROM_ENDPOINT, 2, ROM_BOOT_TZ0, 0, 0).encode(),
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
