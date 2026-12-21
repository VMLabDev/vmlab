//! P3 of the PMP (card #2802, GPU YC3, stop G1): the conversation on
//! endpoint 0x20 through the ASC's registers, as the 13.5 kernel's RTBuddy
//! drives it, with made-up messages. The types are those of T2,
//! `proxyclient/m1n1/fw/pmp.py`; the fields are made up.

use super::{
    CONFIGURE, CONFIGURE_ACK, ENDPOINT, INFO_ADDRESSES, INFO_FLAGS, INFO_NAME_SLOT, INFO_NAMES,
    INFO_NODES, INFO_PAGE, INFO_WORDS, INIT1, INIT1_ACK, INIT2, INIT2_ACK, NOTICES, PAGE, REQUESTS,
    SRAM_SIZE, STARTUP, Sram, TYPE_SHIFT, UNK, UNK_ACK, message,
};
use crate::BusDevice;
use crate::Snapshot;
use crate::apple::asc::{Asc, CPU_CTRL, CPU_CTRL_START, MAILBOX};
use crate::apple::mailbox;
use crate::apple::rtkit::{
    self, BUFFER_REQUEST, EP_CRASHLOG, EP_IOREPORT, EP_MGMT, EP_SYSLOG, EPMAP_LAST, EPMAP_MORE,
    MGMT_EPMAP, MGMT_HELLO_REPLY, MGMT_SET_AP_PWR_STATE, MGMT_STARTEP, PWR_ON, Phase, STARTEP_FLAG,
    with_kind,
};
use std::sync::Arc;

const M: u64 = MAILBOX;

/// A made-up physical address of the information page.
const INFO: u64 = 0x2_0004_0000;

fn pmp() -> Asc {
    Asc::pmp("apple/pmp-test", Arc::new(|_, _: &[u8]| true), INFO)
}

fn send(asc: &mut Asc, ep: u8, msg: u64) {
    asc.write(M + mailbox::A2I_SEND0, &msg.to_le_bytes());
    asc.write(M + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
}

fn read64(asc: &mut Asc, offset: u64) -> u64 {
    let mut bytes = [0; 8];
    asc.read(offset, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn poll(asc: &mut Asc) -> Vec<(u8, u64)> {
    let mut got = Vec::new();
    loop {
        let mut word = [0; 4];
        asc.read(M + mailbox::I2A_CONTROL, &mut word);
        if u32::from_le_bytes(word) & mailbox::CONTROL_EMPTY != 0 {
            return got;
        }
        let msg0 = read64(asc, M + mailbox::I2A_RECV0);
        let msg1 = read64(asc, M + mailbox::I2A_RECV1);
        got.push((msg1 as u8, msg0));
    }
}

/// The start of the CPU and RTKit's boot to `ON`, as the 13.5 kernel ran
/// it in run p5 of the card (the order of the messages, not their
/// values): what the coprocessor sent.
fn boot(asc: &mut Asc) -> Vec<(u8, u64)> {
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    let mut log = poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    log.extend(poll(asc));
    // The map has two groups: the service endpoints and 0x20.
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    log.extend(poll(asc));
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    log.extend(poll(asc));
    for (n, ep) in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT]
        .into_iter()
        .enumerate()
    {
        send(
            asc,
            ep,
            with_kind(
                BUFFER_REQUEST,
                (1 << 44) | (0x8_1000_0000 + n as u64 * 0x4000),
            ),
        );
    }
    log.extend(poll(asc));
    send(
        asc,
        EP_MGMT,
        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
    );
    log.extend(poll(asc));
    log
}

fn start_endpoint(asc: &mut Asc) {
    send(
        asc,
        EP_MGMT,
        with_kind(MGMT_STARTEP, (u64::from(ENDPOINT) << 32) | STARTEP_FLAG),
    );
}

#[test]
fn the_pmp_announces_endpoint_0x20_and_its_cpu_waits_for_the_ap() {
    let mut asc = pmp();
    assert!(!asc.running());
    let log = boot(&mut asc);
    assert_eq!(asc.rtkit().phase(), Phase::Running);
    // The map's second group names endpoint 0x20, the first of 32 to 63.
    let maps: Vec<u64> = log
        .iter()
        .filter(|(ep, msg)| *ep == EP_MGMT && rtkit::kind(*msg) == MGMT_EPMAP)
        .map(|(_, msg)| *msg)
        .collect();
    assert!(
        maps.iter().any(|msg| msg >> 32 & 0x7 == 1 && msg & 1 == 1),
        "the group of 0x20 with its first bit: {maps:x?}"
    );
    // No word on 0x20 before the AP starts it.
    assert!(log.iter().all(|(ep, _)| *ep != ENDPOINT));
}

#[test]
fn the_start_of_endpoint_0x20_gets_startup_once() {
    let mut asc = pmp();
    boot(&mut asc);
    start_endpoint(&mut asc);
    assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(STARTUP, 0))]);
    // A second start of the endpoint in the same context says nothing.
    start_endpoint(&mut asc);
    assert_eq!(poll(&mut asc), vec![]);
}

#[test]
fn configure_and_the_three_init_messages_are_acknowledged() {
    let mut asc = pmp();
    boot(&mut asc);
    start_endpoint(&mut asc);
    poll(&mut asc);
    // A made-up address of shared memory.
    send(&mut asc, ENDPOINT, message(CONFIGURE, 0xc000_4000));
    // The acknowledgement names the information page by its page number
    // (card #2871, T12).
    assert_eq!(
        poll(&mut asc),
        vec![(ENDPOINT, message(CONFIGURE_ACK, INFO / PAGE))]
    );
    for (ask, ack) in [(INIT1, INIT1_ACK), (INIT2, INIT2_ACK), (UNK, UNK_ACK)] {
        let fields = 0x0abc_0007;
        send(&mut asc, ENDPOINT, message(ask, fields));
        assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(ack, fields))]);
    }
}

/// T12 of MC6-REPORT.md (#2815, the PMP mailbox of a real M1): after
/// `Init2` the AP asks with 0x204, 0x208, 0x20a and 0x20c, each answered
/// with the next type up and the request's own fields, and it sends 0x20e
/// and 0x20f, which nothing answers. The fields here are made up.
#[test]
fn the_later_requests_are_acknowledged_with_their_fields_and_the_notices_are_not() {
    let mut asc = pmp();
    boot(&mut asc);
    start_endpoint(&mut asc);
    poll(&mut asc);
    send(&mut asc, ENDPOINT, message(CONFIGURE, 0x1_0000));
    poll(&mut asc);
    assert_eq!(REQUESTS, [0x204, 0x208, 0x20a, 0x20c]);
    for (n, ask) in REQUESTS.into_iter().enumerate() {
        let fields = 0x0003_0000 | n as u64;
        send(&mut asc, ENDPOINT, message(ask, fields));
        assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(ask + 1, fields))]);
    }
    // A request of 0x204 with no fields, as the real AP sends every other
    // one, is acknowledged with none.
    send(&mut asc, ENDPOINT, message(0x204, 0));
    assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(0x205, 0))]);
    for notice in NOTICES {
        send(&mut asc, ENDPOINT, message(notice, 0x5_0001));
        assert_eq!(poll(&mut asc), vec![], "{notice:#x} has no answer");
    }
}

#[test]
fn a_type_the_model_does_not_know_gets_no_answer() {
    let mut asc = pmp();
    boot(&mut asc);
    start_endpoint(&mut asc);
    poll(&mut asc);
    send(&mut asc, ENDPOINT, message(0x1234, 5));
    send(&mut asc, ENDPOINT, message(0x1234, 6));
    assert_eq!(poll(&mut asc), vec![]);
}

#[test]
fn a_new_context_of_rtkit_gets_startup_again_and_a_snapshot_keeps_the_context() {
    let mut asc = pmp();
    boot(&mut asc);
    start_endpoint(&mut asc);
    poll(&mut asc);
    let saved = asc.save_state().unwrap();
    // The CPU stops and starts: RTKit boots again, and the firmware with
    // it.
    asc.write(CPU_CTRL, &0u32.to_le_bytes());
    boot(&mut asc);
    start_endpoint(&mut asc);
    assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(STARTUP, 0))]);
    // The restored section is the context in which Startup was sent.
    let mut other = pmp();
    other.restore_state(&saved).unwrap();
    start_endpoint(&mut other);
    assert_eq!(poll(&mut other), vec![]);
}

#[test]
fn the_type_is_bits_56_to_44() {
    assert_eq!(TYPE_SHIFT, 44);
    assert_eq!(super::kind(1 << 56), 0x1000);
    assert_eq!(super::kind(1 << 57), 0, "bit 57 is above the type");
    assert_eq!(message(CONFIGURE_ACK, 0), 0x20 << 44);
    assert_eq!(super::kind(message(INIT2_ACK, 9)), INIT2_ACK);
    assert_eq!(
        message(UNK, 1 << 44),
        UNK << 44,
        "the fields end below bit 44"
    );
}

/// Card #2871: the information page in the layout that the 13.5 power
/// manager read in run `e2` and that T12 of MC6-REPORT.md gives for a real
/// M1 (the offsets come from there, the values are ours): a first word of
/// 0, the names in 16-byte slots from 0x400 ending at an empty slot, a
/// nonzero word for each node from 0x800, the 64-bit words from 0x20 and
/// the flags from 0xa00 zero. The SRAM around it reads 0 and drops a write.
#[test]
fn the_sram_holds_the_information_page_in_the_layout_of_t12() {
    let mut sram = Sram::new("apple/pmp-sram-test");
    let read = |sram: &mut Sram, offset: u64, len: usize| {
        let mut data = vec![0xff; len];
        sram.read(offset, &mut data);
        data
    };
    let page = INFO_PAGE;
    assert_eq!(read(&mut sram, page, 8), vec![0; 8]);
    for n in 0..INFO_NODES {
        let slot = read(&mut sram, page + INFO_NAMES + n * INFO_NAME_SLOT, 16);
        let len = slot.iter().position(|byte| *byte == 0).unwrap();
        assert!((1..16).contains(&len), "node {n}: a name and its NUL");
        assert!(slot[..len].iter().all(u8::is_ascii_alphanumeric));
        let word = read(&mut sram, page + INFO_WORDS + n * 4, 4);
        let word = u32::from_le_bytes(word.try_into().unwrap());
        assert!(word != 0 && word < 0x100, "node {n}: its word");
        assert_eq!(
            read(&mut sram, page + INFO_ADDRESSES + n * 8, 8),
            vec![0; 8]
        );
        assert_eq!(read(&mut sram, page + INFO_FLAGS + n * 4, 4), vec![0; 4]);
    }
    // The list ends at the first empty slot.
    let end = page + INFO_NAMES + INFO_NODES * INFO_NAME_SLOT;
    assert_eq!(read(&mut sram, end, 16), vec![0; 16]);
    // The rest of the SRAM reads 0, and a write is lost.
    assert_eq!(read(&mut sram, 0, 8), vec![0; 8]);
    assert_eq!(read(&mut sram, SRAM_SIZE - 8, 8), vec![0; 8]);
    sram.write(page + INFO_WORDS, &[0; 4]);
    assert_ne!(read(&mut sram, page + INFO_WORDS, 4), vec![0; 4]);
    // A read that crosses the page's start takes the page's bytes.
    assert_eq!(read(&mut sram, page - 2, 4), vec![0; 4]);
}
