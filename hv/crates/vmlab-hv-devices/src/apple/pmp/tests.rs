//! P3 of the PMP (card #2802, GPU YC3, stop G1): the conversation on
//! endpoint 0x20 through the ASC's registers, as the 13.5 kernel's RTBuddy
//! drives it, with made-up messages. The types are those of T2,
//! `proxyclient/m1n1/fw/pmp.py`; the fields are made up.

use super::{
    CONFIGURE, CONFIGURE_ACK, DEVICE_INFO, DEVICE_INFO_SIZE, DOMAIN_ENTRY, DOMAIN_NAME,
    DOMAIN_RECORD, ENDPOINT, INFO_ADDRESSES, INFO_FLAGS, INFO_NAME_SLOT, INFO_NAMES, INFO_NODES,
    INFO_PAGE, INFO_WORDS, INIT1, INIT1_ACK, INIT2, INIT2_ACK, NODE_RECORD, NODES, NOTICES, PAGE,
    PERF_DOMAIN_FIELD, PERF_DOMAIN_NAME, PERF_DOMAIN_RECORD, REQUESTS, SRAM_SIZE, STARTUP, Sram,
    TYPE_SHIFT, UNK, UNK_ACK, device_information, message,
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
use std::sync::{Arc, Mutex};

const M: u64 = MAILBOX;

/// A made-up physical address of the information page.
const INFO: u64 = 0x2_0004_0000;

fn pmp() -> Asc {
    Asc::pmp(
        "apple/pmp-test",
        Arc::new(|_, _: &[u8]| true),
        INFO,
        Vec::new(),
    )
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

/// Card #3095, stop G603: after a system sleep the AP starts the CPU again
/// and names in its replies to the map the endpoints that it keeps. The
/// firmware goes on where it was: no `Startup`, and it answers as before.
#[test]
fn a_warm_start_that_keeps_endpoint_0x20_says_no_startup() {
    let mut asc = pmp();
    boot(&mut asc);
    start_endpoint(&mut asc);
    assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(STARTUP, 0))]);
    for _ in 0..2 {
        asc.write(CPU_CTRL, &0u32.to_le_bytes());
        asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
        );
        // Endpoints 1, 2 and 4 of the first group, and 0x20 of the second.
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_EPMAP, 0b1_0110 | EPMAP_MORE),
        );
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST | 1),
        );
        let log = poll(&mut asc);
        assert!(
            log.iter().all(|(ep, _)| *ep != ENDPOINT),
            "no word on 0x20: {log:x?}"
        );
        assert_eq!(asc.rtkit().phase(), Phase::Running);
        send(&mut asc, ENDPOINT, message(INIT1, 7));
        assert_eq!(poll(&mut asc), vec![(ENDPOINT, message(INIT1_ACK, 7))]);
    }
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

/// A made-up `perf-domains` property in the layout of the J274's (MS5i):
/// records of 0x1c bytes, a name at +0xc, a 16-bit field at +0x8. The
/// names and fields are ours.
fn perf_domains(domains: &[(&str, u16)]) -> Vec<u8> {
    let mut property = Vec::new();
    for (name, field) in domains {
        let mut record = vec![0; PERF_DOMAIN_RECORD];
        record[PERF_DOMAIN_FIELD..PERF_DOMAIN_FIELD + 2].copy_from_slice(&field.to_le_bytes());
        record[PERF_DOMAIN_NAME..PERF_DOMAIN_NAME + name.len()].copy_from_slice(name.as_bytes());
        property.extend(record);
    }
    property
}

fn name_at(info: &[u8], at: usize) -> &[u8] {
    let len = info[at..].iter().position(|byte| *byte == 0).unwrap();
    &info[at..at + len]
}

/// Card #2871 (MS5i of MS5-REPORT.md): the device information in the
/// layout of a real M1's shared memory at `Configure_Ack` (#2815's
/// reading, offsets and sizes only), from the tree's perf domains: the
/// domains with the field at +0x8 make the first list (records of 0x2c
/// bytes: a name in 8 bytes, three entries of 12 bytes of a tag, a zero
/// word and a number), the others the second (records of 0x18 bytes from
/// 0xb0), each list ending at an empty record. Names longer than their
/// fields are cut.
#[test]
fn the_device_information_puts_the_perf_domains_into_the_two_lists_of_a_real_m1() {
    let property = perf_domains(&[
        ("dom-a", 1),
        ("node-b", 0),
        ("dom-c-is-longer", 0x30),
        ("node-d", 0),
        ("", 0),
    ]);
    let info = device_information(&property, None);
    assert_eq!(info.len(), DEVICE_INFO_SIZE);
    assert_eq!((DOMAIN_RECORD, DOMAIN_NAME, DOMAIN_ENTRY), (0x2c, 8, 12));
    assert_eq!((NODES, NODE_RECORD), (0xb0, 0x18));
    assert_eq!(name_at(&info, 0), b"dom-a");
    assert_eq!(
        name_at(&info, DOMAIN_RECORD),
        b"dom-c-i",
        "cut to 7 and its NUL"
    );
    assert_eq!(info[2 * DOMAIN_RECORD], 0, "the first list ends");
    for (n, record) in [0, DOMAIN_RECORD].into_iter().enumerate() {
        for e in 0..3 {
            let entry = record + DOMAIN_NAME + e * DOMAIN_ENTRY;
            assert!(info[entry..entry + 4].iter().all(u8::is_ascii_alphanumeric));
            assert_eq!(info[entry + 4..entry + 8], [0; 4]);
            let number = u16::from_le_bytes([info[entry + 8], info[entry + 9]]);
            assert_eq!(number, 0x100 + 0x10 * n as u16 + e as u16);
        }
    }
    assert_eq!(name_at(&info, NODES), b"node-b");
    assert_eq!(name_at(&info, NODES + NODE_RECORD), b"node-d");
    assert_eq!(info[NODES + 2 * NODE_RECORD], 0, "the second list ends");
    // A tree with no perf domain gives nothing to write.
    assert!(device_information(&[], None).is_empty());
    assert!(device_information(&perf_domains(&[("", 1)]), None).is_empty());
}

/// Card #2915 (MS5j): the user's PMP device name for the CLPC is one more
/// record of the second list, after the tree's, and changes nothing else.
/// "ZZZ" is a placeholder of ours, not the real name, which vmlab never
/// ships. Without perf domains there is still nothing to write.
#[test]
fn the_clpc_name_is_one_more_record_of_the_second_list() {
    let property = perf_domains(&[("dom-a", 1), ("node-b", 0), ("node-d", 0)]);
    let without = device_information(&property, None);
    let info = device_information(&property, Some(*b"ZZZ"));
    assert_eq!(info.len(), DEVICE_INFO_SIZE);
    assert_eq!(name_at(&info, NODES), b"node-b");
    assert_eq!(name_at(&info, NODES + NODE_RECORD), b"node-d");
    assert_eq!(name_at(&info, NODES + 2 * NODE_RECORD), b"ZZZ");
    assert_eq!(info[NODES + 3 * NODE_RECORD], 0, "the second list ends");
    let at = NODES + 2 * NODE_RECORD;
    let mut back = info.clone();
    back[at..at + 3].fill(0);
    assert_eq!(back, without, "nothing else changes");
    assert!(device_information(&[], Some(*b"ZZZ")).is_empty());
}

/// The DMA writes of a test: the address and the bytes of each.
type Writes = Arc<Mutex<Vec<(u64, Vec<u8>)>>>;

/// Card #2871 (MS5h F2, MS5i): `ApplePMP` reads the device information
/// when `Configure_Ack` comes, so the model writes it through the DMA at
/// +0x4000 of the shared memory that `Configure` names, before it
/// acknowledges. Without device information it writes nothing there.
#[test]
fn configure_writes_the_device_information_into_the_shared_memory_first() {
    let writes: Writes = Arc::default();
    let info = device_information(&perf_domains(&[("dom-a", 1), ("node-b", 0)]), None);
    for device_info in [info.clone(), Vec::new()] {
        writes.lock().unwrap().clear();
        let mut asc = Asc::pmp(
            "apple/pmp-test",
            Arc::new({
                let writes = writes.clone();
                move |at, bytes: &[u8]| {
                    writes.lock().unwrap().push((at, bytes.to_vec()));
                    true
                }
            }),
            INFO,
            device_info.clone(),
        );
        boot(&mut asc);
        start_endpoint(&mut asc);
        poll(&mut asc);
        let shared = 0xc000_4000;
        send(&mut asc, ENDPOINT, message(CONFIGURE, shared));
        assert_eq!(
            poll(&mut asc),
            vec![(ENDPOINT, message(CONFIGURE_ACK, INFO / PAGE))]
        );
        let into_shared: Vec<_> = writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(at, _)| (shared..shared + 0x1_0000).contains(at))
            .cloned()
            .collect();
        if device_info.is_empty() {
            assert_eq!(into_shared, vec![]);
        } else {
            assert_eq!(into_shared, vec![(shared + DEVICE_INFO, info.clone())]);
        }
    }
}
