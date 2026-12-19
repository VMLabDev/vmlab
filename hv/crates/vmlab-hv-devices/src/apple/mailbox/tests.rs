//! Unit tests of the ASC mailbox (P3 of phase asahi) against the Asahi
//! page "ASC" (W1) and what Linux's `mailbox.c` does with it (W4).

use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Line(Mutex<Vec<bool>>);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.lock().unwrap().push(high);
    }
}

impl Line {
    fn level(&self) -> bool {
        *self.0.lock().unwrap().last().unwrap()
    }
}

fn wired() -> (Mailbox, [Arc<Line>; 4]) {
    let lines: [Arc<Line>; 4] = Default::default();
    let mut mailbox = Mailbox::new();
    mailbox.set_irqs(lines.clone().map(|line| line as Arc<dyn IrqLine>));
    (mailbox, lines)
}

fn levels(lines: &[Arc<Line>; 4]) -> [bool; 4] {
    [0, 1, 2, 3].map(|i| lines[i].level())
}

#[test]
fn an_empty_mailbox_says_empty_on_both_queues_and_raises_the_two_empty_interrupts() {
    let (mut mailbox, lines) = wired();
    assert_eq!(mailbox.read(A2I_CONTROL) as u32, CONTROL_EMPTY);
    assert_eq!(mailbox.read(I2A_CONTROL) as u32, CONTROL_EMPTY);
    assert_eq!(levels(&lines), [true, false, true, false]);
    // A read of an empty queue reads 0 and takes nothing.
    assert_eq!(mailbox.read(I2A_RECV0), 0);
    assert_eq!(mailbox.read(I2A_RECV1), 0);
}

#[test]
fn the_ap_sends_with_two_writes_and_the_iop_receives_with_two_reads() {
    let (mut mailbox, lines) = wired();
    mailbox.write(A2I_SEND0, 0x0010_0000_0000_0abc);
    assert!(
        !mailbox.a2i_pending(),
        "the first half alone queues nothing"
    );
    // Linux writes the second half as its 32 bits.
    mailbox.write(A2I_SEND1, 0x20);
    assert_eq!(mailbox.read(A2I_CONTROL) as u32, 0);
    assert_eq!(levels(&lines), [false, true, true, false]);
    assert_eq!(mailbox.read(A2I_RECV0), 0x0010_0000_0000_0abc);
    assert_eq!(
        mailbox.read(A2I_RECV0),
        0x0010_0000_0000_0abc,
        "the first half does not take it"
    );
    assert_eq!(mailbox.read(A2I_RECV1), 0x20);
    assert_eq!(mailbox.read(A2I_CONTROL) as u32, CONTROL_EMPTY);
    assert_eq!(levels(&lines), [true, false, true, false]);
}

#[test]
fn the_iop_sends_and_the_ap_reads_until_empty_in_order_as_linux_polls() {
    let (mut mailbox, lines) = wired();
    for n in 0..3u64 {
        assert!(mailbox.iop_send(Message {
            msg0: 100 + n,
            msg1: n as u32
        }));
    }
    assert_eq!(
        levels(&lines),
        [true, false, false, true],
        "recv-not-empty is high"
    );
    let mut got = Vec::new();
    // apple_mbox_poll_locked: while the control is not EMPTY, read both
    // halves.
    while mailbox.read(I2A_CONTROL) as u32 & CONTROL_EMPTY == 0 {
        got.push((mailbox.read(I2A_RECV0), mailbox.read(I2A_RECV1)));
    }
    assert_eq!(got, vec![(100, 0), (101, 1), (102, 2)]);
    assert_eq!(levels(&lines), [true, false, true, false]);
}

#[test]
fn the_second_half_keeps_its_32_bits() {
    let (mut mailbox, _) = wired();
    mailbox.write(A2I_SEND0, 1);
    mailbox.write(A2I_SEND1, 0xffff_ffff_0000_0020);
    assert_eq!(
        mailbox.iop_receive(),
        Some(Message {
            msg0: 1,
            msg1: 0x20
        })
    );
}

#[test]
fn a_full_queue_says_full_and_loses_the_next_message() {
    let (mut mailbox, _) = wired();
    for n in 0..DEPTH as u64 {
        mailbox.write(A2I_SEND0, n);
        mailbox.write(A2I_SEND1, 0);
    }
    assert_eq!(mailbox.read(A2I_CONTROL) as u32, CONTROL_FULL);
    mailbox.write(A2I_SEND0, 999);
    mailbox.write(A2I_SEND1, 0);
    let mut last = None;
    while let Some(message) = mailbox.iop_receive() {
        last = Some(message.msg0);
    }
    assert_eq!(last, Some(DEPTH as u64 - 1));
    assert_eq!(mailbox.read(A2I_CONTROL) as u32, CONTROL_EMPTY);
}

#[test]
fn a_restore_brings_back_the_queues_and_drives_the_lines() {
    let (mut mailbox, _) = wired();
    mailbox.iop_send(Message { msg0: 7, msg1: 2 });
    mailbox.write(A2I_SEND0, 5);
    let saved = serde_json::to_vec(&mailbox.save()).unwrap();
    let (mut other, lines) = wired();
    other.restore(serde_json::from_slice(&saved).unwrap());
    assert_eq!(levels(&lines), [true, false, false, true]);
    other.write(A2I_SEND1, 3);
    assert_eq!(
        other.iop_receive(),
        Some(Message { msg0: 5, msg1: 3 }),
        "the half-sent message too"
    );
    assert_eq!(other.ap_receive(), Some(Message { msg0: 7, msg1: 2 }));
}

// Card #2723 (phase macos-m1, MC6g): the kernel of macOS accesses each
// half of a message as two words of 32 bits.

#[test]
fn a_message_sent_as_four_words_queues_at_the_high_word_of_the_second_half() {
    let (mut mailbox, lines) = wired();
    mailbox.write_word(A2I_SEND0, 0x1122_3344);
    mailbox.write_word(A2I_SEND0 + 4, 0x5566_7788);
    mailbox.write_word(A2I_SEND1, 0x20);
    assert!(
        !mailbox.a2i_pending(),
        "the low word of the second half queues nothing"
    );
    mailbox.write_word(A2I_SEND1 + 4, 0);
    assert_eq!(levels(&lines), [false, true, true, false]);
    assert_eq!(
        mailbox.iop_receive(),
        Some(Message {
            msg0: 0x5566_7788_1122_3344,
            msg1: 0x20
        })
    );
}

#[test]
fn a_message_read_as_four_words_leaves_at_the_high_word_of_the_second_half() {
    let (mut mailbox, _) = wired();
    mailbox.iop_send(Message {
        msg0: 0x0102_0304_0506_0708,
        msg1: 0x99,
    });
    mailbox.iop_send(Message { msg0: 2, msg1: 3 });
    assert_eq!(mailbox.read_word(I2A_RECV0), 0x0506_0708);
    assert_eq!(mailbox.read_word(I2A_RECV0 + 4), 0x0102_0304);
    assert_eq!(mailbox.read_word(I2A_RECV1), 0x99);
    assert_eq!(
        mailbox.read_word(I2A_RECV0),
        0x0506_0708,
        "the low word of the second half does not take it"
    );
    assert_eq!(mailbox.read_word(I2A_RECV1 + 4), 0);
    assert_eq!(mailbox.read_word(I2A_RECV0), 2, "the next message");
    assert_eq!(mailbox.read_word(I2A_RECV1), 3);
    assert_eq!(mailbox.read_word(I2A_RECV1 + 4), 0);
    assert_eq!(mailbox.read_word(I2A_CONTROL), CONTROL_EMPTY);
}

#[test]
fn words_and_whole_registers_mix_on_one_message() {
    let (mut mailbox, _) = wired();
    // The first half as one register, the second as two words.
    mailbox.write(A2I_SEND0, 0xaaaa_bbbb_cccc_dddd);
    mailbox.write_word(A2I_SEND0 + 4, 0x1111_2222);
    mailbox.write_word(A2I_SEND1, 7);
    mailbox.write_word(A2I_SEND1 + 4, 0xffff_ffff);
    assert_eq!(mailbox.read(A2I_RECV0), 0x1111_2222_cccc_dddd);
    assert_eq!(mailbox.read(A2I_RECV1), 7, "the high 32 bits read 0");
    assert!(!mailbox.a2i_pending());
}

#[test]
fn an_offset_between_two_registers_is_no_register_of_64_bits() {
    let (mut mailbox, _) = wired();
    mailbox.write(A2I_SEND1 + 4, 0x1234);
    assert!(!mailbox.a2i_pending());
    mailbox.iop_send(Message { msg0: 1, msg1: 2 });
    assert_eq!(mailbox.read(I2A_RECV1 + 4), 0);
    assert!(!mailbox.i2a_empty());
}

#[test]
fn the_a2i_control_keeps_bit_0_and_nothing_else_of_a_write() {
    let (mut mailbox, _) = wired();
    mailbox.write_word(
        A2I_CONTROL,
        CONTROL_ENABLE | CONTROL_EMPTY | CONTROL_FULL | 0x8000,
    );
    assert_eq!(
        mailbox.read_word(A2I_CONTROL),
        CONTROL_ENABLE | CONTROL_EMPTY
    );
    mailbox.write(A2I_SEND0, 1);
    mailbox.write(A2I_SEND1, 0);
    assert_eq!(mailbox.read_word(A2I_CONTROL), CONTROL_ENABLE);
    // The I2A control keeps nothing.
    mailbox.write_word(I2A_CONTROL, CONTROL_ENABLE);
    assert_eq!(mailbox.read_word(I2A_CONTROL), CONTROL_EMPTY);
    // It is saved, and a reset clears it.
    let saved = serde_json::to_vec(&mailbox.save()).unwrap();
    let (mut other, _) = wired();
    other.restore(serde_json::from_slice(&saved).unwrap());
    assert_eq!(other.read_word(A2I_CONTROL), CONTROL_ENABLE);
    mailbox.clear();
    assert_eq!(mailbox.read_word(A2I_CONTROL), CONTROL_EMPTY);
}

#[test]
fn a_section_from_before_the_words_restores() {
    let old =
        r#"{"a2i":{"messages":[],"msg0":5},"i2a":{"messages":[{"msg0":7,"msg1":2}],"msg0":0}}"#;
    let (mut mailbox, _) = wired();
    mailbox.restore(serde_json::from_str(old).unwrap());
    mailbox.write(A2I_SEND1, 3);
    assert_eq!(mailbox.iop_receive(), Some(Message { msg0: 5, msg1: 3 }));
    assert_eq!(mailbox.ap_receive(), Some(Message { msg0: 7, msg1: 2 }));
}

/// Phase macos-m1 MC12c, stop S3: the mailbox of an ASC has the fill of its
/// queues in its registers (m1n1's `R_MBOX_CTRL` and `R_OUTBOX1`). The
/// kernel of macOS reads the I2A control in its interrupt and then takes
/// messages for as long as the second half's count of I2A says.
#[test]
fn with_the_fill_the_controls_and_a_received_second_half_count_the_messages() {
    let mut mailbox = Mailbox::new().with_fill();
    let field = |value: u32, shift: u32| value >> shift & 0xf;
    assert_eq!(mailbox.read_word(I2A_CONTROL), CONTROL_EMPTY);
    // Bit 0 of the I2A control is kept, and nothing else of a write.
    mailbox.write_word(I2A_CONTROL, CONTROL_ENABLE | CONTROL_EMPTY | 0x8000);
    assert_eq!(
        mailbox.read_word(I2A_CONTROL),
        CONTROL_ENABLE | CONTROL_EMPTY
    );
    for n in 0..3u64 {
        assert!(mailbox.iop_send(Message {
            msg0: n,
            msg1: 0x20
        }));
    }
    mailbox.write(A2I_SEND0, 7);
    mailbox.write(A2I_SEND1, 0);
    let i2a = mailbox.read_word(I2A_CONTROL);
    assert_eq!(
        i2a & (CONTROL_ENABLE | CONTROL_EMPTY | CONTROL_FULL),
        CONTROL_ENABLE
    );
    assert_eq!(field(i2a, CONTROL_COUNT_SHIFT), 3);
    assert_eq!(field(i2a, CONTROL_WPTR_SHIFT), 3);
    assert_eq!(field(i2a, CONTROL_RPTR_SHIFT), 0);
    let a2i = mailbox.read_word(A2I_CONTROL);
    assert_eq!(field(a2i, CONTROL_COUNT_SHIFT), 1);
    // Each second half counts I2A before its message leaves: 3, 2, 1.
    for left in [3, 2, 1] {
        let second = mailbox.read(I2A_RECV1);
        assert_eq!(second as u32, 0x20);
        let high = (second >> 32) as u32;
        assert_eq!(field(high, RECV1_OUTCNT_SHIFT), left);
        assert_eq!(field(high, RECV1_INCNT_SHIFT), 1);
        assert_eq!(field(high, RECV1_OUTPTR_SHIFT), 3 - left);
        assert_eq!(field(high, RECV1_INPTR_SHIFT), 1);
    }
    let i2a = mailbox.read_word(I2A_CONTROL);
    assert_eq!(field(i2a, CONTROL_COUNT_SHIFT), 0);
    assert_eq!(field(i2a, CONTROL_RPTR_SHIFT), 3);
    assert_ne!(i2a & CONTROL_EMPTY, 0);
    // An empty queue reads no endpoint and a count of 0.
    let second = mailbox.read(I2A_RECV1);
    assert_eq!(second as u32, 0);
    assert_eq!(field((second >> 32) as u32, RECV1_OUTCNT_SHIFT), 0);
    // The count stops at 15 where the queue holds DEPTH, and the pointers
    // wrap at 16.
    for n in 0..DEPTH as u64 {
        assert!(mailbox.iop_send(Message { msg0: n, msg1: 0 }));
    }
    let i2a = mailbox.read_word(I2A_CONTROL);
    assert_eq!(field(i2a, CONTROL_COUNT_SHIFT), 15);
    assert_eq!(field(i2a, CONTROL_WPTR_SHIFT), (3 + DEPTH as u32) & 0xf);
    assert_ne!(i2a & CONTROL_FULL, 0);
}

/// Without the fill, the SEP's mailbox, the registers are as before MC12c.
#[test]
fn without_the_fill_the_registers_have_no_count() {
    let mut mailbox = Mailbox::new();
    mailbox.iop_send(Message { msg0: 1, msg1: 2 });
    mailbox.write_word(I2A_CONTROL, CONTROL_ENABLE);
    assert_eq!(mailbox.read_word(I2A_CONTROL), 0);
    assert_eq!(mailbox.read(I2A_RECV1), 2);
}
