//! Unit tests of the ASC with the test coprocessor (P3 of phase asahi):
//! the registers of the Asahi page "ASC" (W1), and a boot as Linux's
//! `rtkit.c` and `mailbox.c` drive it, through the registers alone.

use super::*;
use crate::IrqLine;
use crate::apple::rtkit::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Line(Mutex<bool>);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        *self.0.lock().unwrap() = high;
    }
}

fn asc() -> (Asc, [Arc<Line>; 4]) {
    let mut asc = Asc::test_coprocessor("apple/asc-test", Arc::new(|_, _: &[u8]| true));
    let lines: [Arc<Line>; 4] = Default::default();
    asc.mailbox()
        .set_irqs(lines.clone().map(|line| line as Arc<dyn IrqLine>));
    (asc, lines)
}

const M: u64 = MAILBOX;
/// The flags of a control, without the fill of its queue (MC12c).
const FLAGS: u32 = mailbox::CONTROL_ENABLE | mailbox::CONTROL_FULL | mailbox::CONTROL_EMPTY;

fn send(asc: &mut Asc, ep: u8, msg: u64) {
    asc.write(M + mailbox::A2I_SEND0, &msg.to_le_bytes());
    asc.write(M + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
}

fn read64(asc: &mut Asc, offset: u64) -> u64 {
    let mut bytes = [0; 8];
    asc.read(offset, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn read32(asc: &mut Asc, offset: u64) -> u32 {
    let mut bytes = [0; 4];
    asc.read(offset, &mut bytes);
    u32::from_le_bytes(bytes)
}

/// apple_mbox_poll: every message of I2A.
fn poll(asc: &mut Asc) -> Vec<(u8, u64)> {
    let mut got = Vec::new();
    while read32(asc, M + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
        let msg0 = read64(asc, M + mailbox::I2A_RECV0);
        let msg1 = read64(asc, M + mailbox::I2A_RECV1);
        got.push((msg1 as u8, msg0));
    }
    got
}

#[test]
fn the_cpu_is_stopped_until_cpu_start_and_its_status_says_so() {
    let (mut asc, lines) = asc();
    let stopped = CPU_STATUS_STOPPED
        | CPU_STATUS_IRQ_NOT_PENDING
        | CPU_STATUS_FIQ_NOT_PENDING
        | CPU_STATUS_MBOXES_TO_AP_EMPTY;
    assert_eq!(read32(&mut asc, CPU_STATUS), stopped);
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    assert_eq!(read32(&mut asc, CPU_CTRL), CPU_CTRL_START);
    // The coprocessor's HELLO waits in I2A. A running CPU says so in bit
    // 0 (card #2838).
    assert_eq!(
        read32(&mut asc, CPU_STATUS),
        CPU_STATUS_RUNNING | CPU_STATUS_IRQ_NOT_PENDING | CPU_STATUS_FIQ_NOT_PENDING
    );
    assert!(*lines[mailbox::IRQ_RECV_NOT_EMPTY].0.lock().unwrap());
    assert_eq!(
        poll(&mut asc),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    assert!(!*lines[mailbox::IRQ_RECV_NOT_EMPTY].0.lock().unwrap());
    assert!(*lines[mailbox::IRQ_RECV_EMPTY].0.lock().unwrap());
}

#[test]
fn a_stopped_cpu_reads_nothing_and_a2i_fills() {
    let (mut asc, lines) = asc();
    for n in 0..mailbox::DEPTH as u64 {
        send(&mut asc, EP_MGMT, n);
    }
    assert_eq!(
        read32(&mut asc, M + mailbox::A2I_CONTROL) & FLAGS,
        mailbox::CONTROL_FULL
    );
    assert!(!*lines[mailbox::IRQ_SEND_EMPTY].0.lock().unwrap());
    assert!(*lines[mailbox::IRQ_SEND_NOT_EMPTY].0.lock().unwrap());
    // Its start reads them: a stale queue of messages it does not take as
    // answers, then its HELLO.
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    assert_eq!(
        read32(&mut asc, M + mailbox::A2I_CONTROL) & FLAGS,
        mailbox::CONTROL_EMPTY
    );
    assert!(*lines[mailbox::IRQ_SEND_EMPTY].0.lock().unwrap());
    assert_eq!(poll(&mut asc).len(), 1);
}

#[test]
fn linux_boots_the_test_coprocessor_through_the_registers_and_its_endpoint_echoes() {
    let (mut asc, _) = asc();
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    let mut log = poll(&mut asc);
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
    );
    log.extend(poll(&mut asc));
    send(&mut asc, EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    log.extend(poll(&mut asc));
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST),
    );
    for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    let requests = poll(&mut asc);
    assert_eq!(
        requests.len(),
        4,
        "three buffer requests and the log's shape: {requests:x?}"
    );
    for (n, ep) in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT]
        .into_iter()
        .enumerate()
    {
        send(
            &mut asc,
            ep,
            with_kind(
                BUFFER_REQUEST,
                (1 << 44) | (0x8_1000_0000 + n as u64 * 0x4000),
            ),
        );
    }
    assert_eq!(
        poll(&mut asc),
        vec![(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
        )]
    );
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
    );
    assert_eq!(
        poll(&mut asc),
        vec![
            (EP_SYSLOG, with_kind(SYSLOG_LOG, 0)),
            (EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON))),
        ]
    );
    assert_eq!(asc.rtkit().phase(), Phase::Running);
    send(
        &mut asc,
        EP_MGMT,
        with_kind(
            MGMT_STARTEP,
            (u64::from(TEST_ENDPOINT) << 32) | STARTEP_FLAG,
        ),
    );
    send(&mut asc, TEST_ENDPOINT, 0xdead_beef);
    assert_eq!(poll(&mut asc), vec![(TEST_ENDPOINT, 0xdead_beef)]);
    assert_eq!(
        log.len(),
        3,
        "HELLO and the two groups of the map: {log:x?}"
    );
}

#[test]
fn more_answers_than_i2a_holds_wait_for_room() {
    let (mut asc, _) = asc();
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    poll(&mut asc);
    // Twice the depth of power states, each acknowledged, with no read.
    for _ in 0..2 * mailbox::DEPTH {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
        );
    }
    assert_eq!(
        read32(&mut asc, M + mailbox::I2A_CONTROL) & FLAGS,
        mailbox::CONTROL_FULL
    );
    assert_eq!(
        poll(&mut asc).len(),
        2 * mailbox::DEPTH,
        "each read makes room for the next"
    );
}

#[test]
fn a_reset_stops_the_cpu_and_empties_the_mailbox_and_a_snapshot_restores_both() {
    let (mut asc, _) = asc();
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    let saved = asc.save_state().unwrap();
    asc.reset().unwrap();
    assert_eq!(read32(&mut asc, CPU_CTRL), 0);
    assert!(poll(&mut asc).is_empty());
    asc.restore_state(&saved).unwrap();
    assert_eq!(read32(&mut asc, CPU_CTRL), CPU_CTRL_START);
    assert_eq!(
        poll(&mut asc),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
    );
    assert_eq!(
        poll(&mut asc),
        vec![(EP_MGMT, with_kind(MGMT_EPMAP, 0b1_0110))]
    );
}

/// Card Z24 (I4): the DCP announces the service endpoints and 0x20, 0x28
/// and 0x37 (and 0x23 since card Z29) in the second group of its map,
/// boots as Linux's RTKit drives it, writes "the DCP is on" into its system log through its DMA, and
/// answers nothing on its application endpoints once they are started. A
/// reset stops its CPU.
#[test]
fn the_dcp_announces_its_endpoints_boots_and_answers_nothing_on_them() {
    type Writes = Arc<Mutex<Vec<(u64, Vec<u8>)>>>;
    let writes: Writes = Arc::default();
    let dma = {
        let writes = writes.clone();
        Arc::new(move |address, bytes: &[u8]| {
            writes.lock().unwrap().push((address, bytes.to_vec()));
            true
        })
    };
    let mut asc = Asc::dcp("apple/dcp", dma, Arc::new(|_, _: &mut [u8]| false));
    assert!(!asc.running(), "its CPU waits for the driver's RUN");
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    assert_eq!(
        poll(&mut asc),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
    );
    let services = (1 << EP_CRASHLOG) | (1 << EP_SYSLOG) | (1 << EP_IOREPORT);
    assert_eq!(
        poll(&mut asc),
        vec![(EP_MGMT, with_kind(MGMT_EPMAP, services))]
    );
    send(&mut asc, EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    let apps = (1 << (0x20 - 32)) | (1 << (0x23 - 32)) | (1 << (0x28 - 32)) | (1 << (0x37 - 32));
    assert_eq!(
        poll(&mut asc),
        vec![(
            EP_MGMT,
            with_kind(MGMT_EPMAP, apps | (1 << 32) | EPMAP_LAST)
        )]
    );
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST),
    );
    for ep in SERVICES {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    assert_eq!(poll(&mut asc).len(), 4);
    for (n, ep) in SERVICES.into_iter().enumerate() {
        send(
            &mut asc,
            ep,
            with_kind(BUFFER_REQUEST, (1 << 44) | (0x4000 + n as u64 * 0x4000)),
        );
    }
    assert_eq!(
        poll(&mut asc),
        vec![(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
        )]
    );
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
    );
    assert_eq!(poll(&mut asc).len(), 2);
    let entry = writes.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        entry.0, 0x8000,
        "the system log's buffer, a bus address of its DART"
    );
    assert!(entry.1[0x20..].starts_with(b"the DCP is on (1)"));
    for ep in DCP_ENDPOINTS {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
        assert!(asc.rtkit().is_started(ep));
        // 0x37 is IOMFB (card Z25), which drops a message of no type it
        // knows; the AFK endpoints drop one too.
        send(&mut asc, ep, 0x0123_4567_89ab_cdef);
        assert_eq!(poll(&mut asc), vec![], "endpoint {ep:#x} answers nothing");
    }
    asc.reset().unwrap();
    assert!(!asc.running());
    assert_eq!(asc.rtkit().phase(), Phase::Stopped);
    let saved = asc.save_state().unwrap();
    asc.restore_state(&saved).unwrap();
}

/// Card #2804 (YC7 of MC16): a DCP that runs when the boot hands over has
/// its CPU started and says nothing until the AP's wake, which it answers
/// with `HELLO` and then its endpoint map, as RTBuddy of the 13.5 kernel
/// resumes a coprocessor that iBoot loaded. A reset parks it again, and
/// the second DCP takes the same.
#[test]
fn a_dcp_that_runs_at_the_handover_answers_the_wake_with_hello() {
    let dma = Arc::new(|_, _: &[u8]| true);
    let read = Arc::new(|_, _: &mut [u8]| false);
    for mut asc in [
        Asc::dcp("apple/dcp", dma.clone(), read.clone()).running_at_handover(),
        Asc::dcp_without_display("apple/dcpext", dma.clone(), read.clone()).running_at_handover(),
    ] {
        for round in 0..2 {
            assert!(asc.running(), "round {round}");
            assert_eq!(read32(&mut asc, CPU_CTRL), CPU_CTRL_START);
            assert_eq!(
                read32(&mut asc, CPU_STATUS) & CPU_STATUS_STOPPED,
                0,
                "round {round}"
            );
            assert!(poll(&mut asc).is_empty(), "a parked DCP says nothing");
            send(
                &mut asc,
                EP_MGMT,
                with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT)),
            );
            assert_eq!(
                poll(&mut asc),
                vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
            );
            send(
                &mut asc,
                EP_MGMT,
                with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
            );
            let services = (1 << EP_CRASHLOG) | (1 << EP_SYSLOG) | (1 << EP_IOREPORT);
            assert_eq!(
                poll(&mut asc),
                vec![(EP_MGMT, with_kind(MGMT_EPMAP, services))]
            );
            asc.reset().unwrap();
        }
    }
    // A DCP of the m1n1 path still waits for the driver's start.
    let mut asc = Asc::dcp("apple/dcp", dma, read);
    asc.reset().unwrap();
    assert!(!asc.running());
}
