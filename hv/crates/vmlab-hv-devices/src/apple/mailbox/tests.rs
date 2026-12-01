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
