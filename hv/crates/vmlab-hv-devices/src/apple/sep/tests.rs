//! The SEP's block of card #2723 on made-up messages: the request of the
//! trace (MC6g F2), and messages that no trace shows.

use super::*;

const M: u64 = MAILBOX;

fn read32(sep: &mut Sep, offset: u64) -> u32 {
    let mut data = [0; 4];
    sep.read(offset, &mut data);
    u32::from_le_bytes(data)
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
    let high1 = u64::from(read32(sep, M + mailbox::I2A_RECV1 + 4));
    Some((low | high << 32, low1 | high1 << 32))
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
        read32(&mut sep, M + mailbox::A2I_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    assert_eq!(
        read32(&mut sep, M + mailbox::I2A_CONTROL),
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
        read32(&mut sep, M + mailbox::A2I_CONTROL),
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY
    );
    // The bit sends nothing and answers nothing.
    assert_eq!(receive_words(&mut sep), None);
    assert_eq!(sep.counts(), (0, 0));
    // A write of the other bits changes nothing.
    write32(&mut sep, M + mailbox::A2I_CONTROL, mailbox::CONTROL_FULL);
    assert_eq!(
        read32(&mut sep, M + mailbox::A2I_CONTROL),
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
        read32(&mut sep, M + mailbox::A2I_CONTROL),
        mailbox::CONTROL_ENABLE | mailbox::CONTROL_EMPTY
    );
    assert_eq!(read32(&mut sep, M + mailbox::I2A_CONTROL), 0);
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
        read32(&mut sep, M + mailbox::I2A_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    sep.write(M + mailbox::A2I_SEND1, &0u64.to_le_bytes());
    assert_eq!(read32(&mut sep, M + mailbox::I2A_CONTROL), 0);
    // And read as two registers: the second takes it.
    assert_eq!(
        SepMessage::decode(read64(&mut sep, M + mailbox::I2A_RECV0)),
        message(ROM_ENDPOINT, 3, ROM_INVALIDATE_HMAC_DONE, 0, 0)
    );
    assert_eq!(read64(&mut sep, M + mailbox::I2A_RECV1), 0);
    assert_eq!(
        read32(&mut sep, M + mailbox::I2A_CONTROL),
        mailbox::CONTROL_EMPTY
    );
}

#[test]
fn every_other_message_is_logged_and_gets_no_reply() {
    // The ROM's requests of the open texts (get status, boot TZ0, boot
    // IMG4, get random), another type, the shared memory message, the
    // discovery endpoint, a service endpoint, and the reply type sent as a
    // request: none is answered (Q14 = O1).
    let others = [
        message(ROM_ENDPOINT, 0, 2, 0, 0),
        message(ROM_ENDPOINT, 1, 5, 0, 0),
        message(ROM_ENDPOINT, 2, 6, 0, 0x8_0000),
        message(ROM_ENDPOINT, 0, 16, 0, 0),
        message(ROM_ENDPOINT, 0, 0x1c, 0, 0),
        message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC_DONE, 0, 0),
        message(0xfe, 0, 0x18, 0, 0),
        message(0xfe, 0, ROM_INVALIDATE_HMAC, 0, 0),
        message(0xfd, 0, 0, 0x10, 0),
        message(0x10, 9, ROM_INVALIDATE_HMAC, 1, 2),
        message(0, 0, 0, 0, 0),
    ];
    let mut sep = Sep::new("apple/sep");
    for (index, other) in others.into_iter().enumerate() {
        assert_eq!(answer(other), None, "{other:?}");
        send_words(&mut sep, other.encode(), 0);
        assert_eq!(receive_words(&mut sep), None, "{other:?}");
        assert_eq!(sep.counts(), (0, index as u64 + 1));
        assert_eq!(sep.last_unanswered(), Some(other));
        // The SEP took it: A2I never fills with what it does not answer.
        assert_eq!(
            read32(&mut sep, M + mailbox::A2I_CONTROL),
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
        read32(&mut other, M + mailbox::A2I_CONTROL),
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
        read32(&mut sep, M + mailbox::A2I_CONTROL),
        mailbox::CONTROL_EMPTY
    );
    assert_eq!(receive_words(&mut sep), None);
}

#[test]
fn replies_that_the_guest_never_reads_fill_i2a_and_the_next_is_lost() {
    let mut sep = Sep::new("apple/sep");
    let request = message(ROM_ENDPOINT, 0, ROM_INVALIDATE_HMAC, 0, 0).encode();
    for _ in 0..mailbox::DEPTH + 1 {
        send_words(&mut sep, request, 0);
    }
    assert_eq!(
        read32(&mut sep, M + mailbox::I2A_CONTROL),
        mailbox::CONTROL_FULL
    );
    assert_eq!(sep.counts(), (mailbox::DEPTH as u64, 0));
    let mut read = 0;
    while receive_words(&mut sep).is_some() {
        read += 1;
    }
    assert_eq!(read, mailbox::DEPTH);
}
