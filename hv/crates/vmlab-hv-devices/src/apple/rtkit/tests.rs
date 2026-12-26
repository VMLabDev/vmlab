//! The RTKit conversation as a script (P3 of phase asahi, R5): each step
//! is a message of the AP, in the order Linux's `rtkit.c` sends it, or a
//! message the coprocessor must send next. Boot, the endpoint map, the
//! service endpoints with their buffers, the power states of both sides,
//! and shutdown and restart in each way the driver has: sleep and wake,
//! idle and wake, quiesce and wake, and a stop and start of the CPU.

use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Guest memory as the test sees it: what the coprocessor wrote, by
/// address.
#[derive(Default)]
struct Memory(Mutex<BTreeMap<u64, Vec<u8>>>);

impl Memory {
    fn dma(self: &Arc<Self>) -> Dma {
        let memory = self.clone();
        Arc::new(move |address, bytes: &[u8]| {
            memory.0.lock().unwrap().insert(address, bytes.to_vec());
            true
        })
    }

    fn at(&self, address: u64) -> Vec<u8> {
        self.0
            .lock()
            .unwrap()
            .get(&address)
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Debug)]
enum Step {
    /// The AP sends a message to an endpoint.
    Ap(u8, u64),
    /// The coprocessor sends this message next.
    Iop(u8, u64),
}
use Step::{Ap, Iop};

const CRASHLOG_IOVA: u64 = 0x8_1000_0000;
const SYSLOG_IOVA: u64 = 0x8_1000_4000;
const IOREPORT_IOVA: u64 = 0x8_1000_8000;

fn mgmt(kind: u64, rest: u64) -> Step {
    Ap(EP_MGMT, with_kind(kind, rest))
}
fn mgmt_out(kind: u64, rest: u64) -> Step {
    Iop(EP_MGMT, with_kind(kind, rest))
}
fn buffer_reply(ep: u8, iova: u64) -> Step {
    Ap(ep, with_kind(BUFFER_REQUEST, (BUFFER_PAGES << 44) | iova))
}
fn startep(ep: u8) -> Step {
    mgmt(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG)
}

/// The boot after `HELLO`: Linux's reply with version 12, the two groups
/// of the map, the start of the three service endpoints, their buffers,
/// the IOP's `ON`, the AP's `ON` and the first entry of the system log.
fn boot_after_hello(syslog_index: u64) -> Vec<Step> {
    vec![
        mgmt(MGMT_HELLO_REPLY, 12 | (12 << 16)),
        mgmt_out(MGMT_EPMAP, 0b1_0110),
        mgmt(MGMT_EPMAP, EPMAP_MORE),
        mgmt_out(MGMT_EPMAP, 1 | (1 << 32) | EPMAP_LAST),
        mgmt(MGMT_EPMAP, (1 << 32) | EPMAP_LAST),
        // apple_rtkit_management_rx_epmap starts the system endpoints.
        startep(EP_CRASHLOG),
        Iop(EP_CRASHLOG, with_kind(CRASHLOG_CRASH, BUFFER_PAGES << 44)),
        startep(EP_SYSLOG),
        Iop(EP_SYSLOG, with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44)),
        Iop(
            EP_SYSLOG,
            with_kind(SYSLOG_INIT, SYSLOG_ENTRIES | (SYSLOG_MSG_SIZE << 24)),
        ),
        startep(EP_IOREPORT),
        Iop(EP_IOREPORT, with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44)),
        buffer_reply(EP_CRASHLOG, CRASHLOG_IOVA),
        buffer_reply(EP_SYSLOG, SYSLOG_IOVA),
        buffer_reply(EP_IOREPORT, IOREPORT_IOVA),
        mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON)),
        // apple_rtkit_boot: the AP's ON.
        mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
        Iop(EP_SYSLOG, with_kind(SYSLOG_LOG, syslog_index)),
        mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
        // The AP gives the entry back.
        Ap(EP_SYSLOG, with_kind(SYSLOG_LOG, syslog_index)),
    ]
}

fn hello() -> Step {
    mgmt_out(MGMT_HELLO, 11 | (12 << 16))
}

fn shutdown() -> Vec<Step> {
    vec![
        mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
        mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
        mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_SLEEP)),
        mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_SLEEP)),
    ]
}

fn wake() -> Step {
    mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT))
}

fn run(rtkit: &mut Rtkit, script: &[Step]) {
    steps(rtkit, script);
    assert_eq!(rtkit.take(), None, "nothing more after the script");
}

/// The steps of `script`, with what the coprocessor sends after them left
/// to the caller.
fn steps(rtkit: &mut Rtkit, script: &[Step]) {
    for (at, step) in script.iter().enumerate() {
        match step {
            Ap(ep, msg) => {
                assert!(
                    !rtkit.has_outgoing(),
                    "step {at}: the coprocessor still has {:x?} before {step:x?}",
                    rtkit.take()
                );
                assert_eq!(rtkit.receive(*ep, *msg), None, "step {at}");
            }
            Iop(ep, msg) => {
                assert_eq!(rtkit.take(), Some((*ep, *msg)), "step {at}: {step:x?}");
            }
        }
    }
}

fn coprocessor() -> (Rtkit, Arc<Memory>) {
    let memory = Arc::new(Memory::default());
    (Rtkit::new("test", &[EP_APP], memory.dma()), memory)
}

/// The entry `index` of the system log as Linux reads it.
fn syslog_entry(memory: &Memory, index: u64) -> (String, String) {
    let entry = memory.at(SYSLOG_IOVA + index * (0x20 + SYSLOG_MSG_SIZE));
    assert!(!entry.is_empty(), "no entry {index}");
    let text = |bytes: &[u8]| {
        String::from_utf8(bytes.iter().take_while(|b| **b != 0).copied().collect()).unwrap()
    };
    (text(&entry[8..32]), text(&entry[32..]))
}

fn started_and_echoes(rtkit: &mut Rtkit) {
    assert_eq!(
        rtkit.receive(EP_APP, 0x1234),
        None,
        "not started: no answer"
    );
    run(rtkit, &[startep(EP_APP)]);
    assert_eq!(rtkit.receive(EP_APP, 0x1234), Some((EP_APP, 0x1234)));
}

/// Card #3258, G1457: the shape of the system log goes before the request
/// for its buffer when the boot asks for it, and after it when not. The
/// rest of the conversation is the same.
#[test]
fn the_system_log_says_its_shape_first_when_asked() {
    let (mut rtkit, _memory) = coprocessor();
    rtkit.say_syslog_shape_first(true);
    rtkit.start();
    let mut script = boot_after_hello(0);
    let init = script
        .iter()
        .position(|step| matches!(step, Iop(EP_SYSLOG, msg) if kind(*msg) == SYSLOG_INIT))
        .expect("the script has the shape");
    script.swap(init - 1, init);
    script.insert(0, hello());
    run(&mut rtkit, &script);
    assert_eq!(rtkit.phase(), Phase::Running);
}

#[test]
fn the_coprocessor_boots_as_linux_holds_the_conversation() {
    let (mut rtkit, memory) = coprocessor();
    assert_eq!(rtkit.phase(), Phase::Stopped);
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    run(&mut rtkit, &script);
    assert_eq!(rtkit.phase(), Phase::Running);
    assert_eq!((rtkit.iop_power(), rtkit.ap_power()), (PWR_ON, PWR_ON));
    for (ep, iova) in [
        (EP_CRASHLOG, CRASHLOG_IOVA),
        (EP_SYSLOG, SYSLOG_IOVA),
        (EP_IOREPORT, IOREPORT_IOVA),
    ] {
        assert_eq!(rtkit.buffer(ep), Some(Buffer { iova, size: 0x1000 }));
    }
    assert_eq!(
        syslog_entry(&memory, 0),
        (
            SYSLOG_CONTEXT.to_string(),
            "the test coprocessor is on (1)".to_string()
        )
    );
    started_and_echoes(&mut rtkit);
    assert!(rtkit.send_app(EP_APP, 5));
    assert_eq!(rtkit.take(), Some((EP_APP, 5)));
}

#[test]
fn shutdown_and_wake_start_the_conversation_again_with_new_buffers() {
    let (mut rtkit, memory) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    run(&mut rtkit, &script);
    started_and_echoes(&mut rtkit);
    // apple_rtkit_shutdown, then apple_rtkit_reinit on the AP's side.
    run(&mut rtkit, &shutdown());
    assert_eq!(rtkit.phase(), Phase::Asleep);
    assert_eq!(rtkit.buffer(EP_SYSLOG), None, "the AP freed the buffers");
    assert_eq!(rtkit.receive(EP_APP, 1), None, "the endpoint is forgotten");
    assert!(!rtkit.send_app(EP_APP, 1));
    // apple_rtkit_wake: INIT, and the boot again.
    let mut script = vec![wake(), hello()];
    script.extend(boot_after_hello(1));
    run(&mut rtkit, &script);
    assert_eq!(syslog_entry(&memory, 1).1, "the test coprocessor is on (2)");
    started_and_echoes(&mut rtkit);
}

#[test]
fn idle_keeps_the_context_and_a_wake_from_idle_is_only_acknowledged() {
    let (mut rtkit, memory) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    run(&mut rtkit, &script);
    started_and_echoes(&mut rtkit);
    run(
        &mut rtkit,
        &[
            mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_IDLE)),
            mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_IDLE)),
            mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_IDLE)),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_IDLE)),
            wake(),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON)),
            mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
            Iop(EP_SYSLOG, with_kind(SYSLOG_LOG, 1)),
            mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
            Ap(EP_SYSLOG, with_kind(SYSLOG_LOG, 1)),
        ],
    );
    assert_eq!(rtkit.buffer(EP_SYSLOG).map(|b| b.iova), Some(SYSLOG_IOVA));
    assert_eq!(syslog_entry(&memory, 1).1, "the test coprocessor is on (2)");
    assert_eq!(rtkit.receive(EP_APP, 9), Some((EP_APP, 9)), "still started");
}

/// Card Z27 (R5): a wake that finds the IOP on comes from a new instance
/// of the AP's side, a driver bound again, which waits for the endpoint
/// map. The coprocessor starts the conversation again with `HELLO`, the
/// endpoints forgotten until the AP starts them again, and the epoch
/// counts the loss of the context.
#[test]
fn a_wake_while_on_starts_the_conversation_again() {
    let (mut rtkit, memory) = coprocessor();
    assert_eq!(rtkit.epoch(), 0);
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    run(&mut rtkit, &script);
    started_and_echoes(&mut rtkit);
    let epoch = rtkit.epoch();
    run(&mut rtkit, &[wake(), hello()]);
    assert_eq!(rtkit.epoch(), epoch + 1, "the context is lost");
    assert_eq!(rtkit.phase(), Phase::Hello);
    assert_eq!(rtkit.buffer(EP_SYSLOG), None);
    assert_eq!(rtkit.receive(EP_APP, 1), None, "the endpoint is forgotten");
    run(&mut rtkit, &boot_after_hello(1));
    assert_eq!(syslog_entry(&memory, 1).1, "the test coprocessor is on (2)");
    started_and_echoes(&mut rtkit);
    assert_eq!(rtkit.epoch(), epoch + 1, "a boot loses nothing more");
    // Idle keeps the context, and so the epoch; sleep loses both.
    run(
        &mut rtkit,
        &[
            mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_IDLE)),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_IDLE)),
        ],
    );
    assert_eq!(rtkit.epoch(), epoch + 1);
    run(&mut rtkit, &shutdown());
    assert_eq!(rtkit.epoch(), epoch + 2);
    rtkit.stop();
    assert_eq!(rtkit.epoch(), epoch + 3, "a stop of the CPU loses it");
}

#[test]
fn quiesce_and_wake_start_the_conversation_again() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    script.extend([
        mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
        mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
        mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_QUIESCED)),
        mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_QUIESCED)),
        wake(),
        hello(),
    ]);
    script.extend(boot_after_hello(1));
    run(&mut rtkit, &script);
    assert_eq!(rtkit.phase(), Phase::Running);
}

#[test]
fn a_stop_and_start_of_the_cpu_boots_from_hello_and_loses_what_was_not_sent() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    script.extend(shutdown());
    run(&mut rtkit, &script);
    rtkit.receive(EP_MGMT, with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)));
    assert!(rtkit.has_outgoing());
    rtkit.stop();
    assert!(!rtkit.has_outgoing(), "what was not in the mailbox is lost");
    assert_eq!(
        rtkit.receive(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT))
        ),
        None
    );
    assert!(!rtkit.has_outgoing(), "a stopped CPU answers nothing");
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(1));
    run(&mut rtkit, &script);
    started_and_echoes(&mut rtkit);
}

#[test]
fn off_is_not_woken() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    script.extend([
        mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_OFF)),
        mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_OFF)),
        wake(),
    ]);
    run(&mut rtkit, &script);
    assert_eq!(rtkit.iop_power(), PWR_OFF);
}

#[test]
fn a_version_outside_11_to_12_and_messages_out_of_turn_are_not_answered() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    run(
        &mut rtkit,
        &[
            hello(),
            mgmt(MGMT_HELLO_REPLY, 10 | (10 << 16)),
            mgmt(MGMT_EPMAP, EPMAP_LAST),
            startep(0x30),
        ],
    );
    assert_eq!(rtkit.phase(), Phase::Hello);
    // The boot still goes on with a version it offers.
    let mut script = vec![mgmt(MGMT_HELLO_REPLY, 11 | (11 << 16))];
    script.extend(boot_after_hello(0).into_iter().skip(1));
    run(&mut rtkit, &script);
    assert_eq!(rtkit.phase(), Phase::Running);
}

#[test]
fn the_iop_is_not_on_until_every_service_endpoint_has_its_buffer() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let script: Vec<Step> = std::iter::once(hello())
        .chain(boot_after_hello(0).into_iter().take(14))
        .collect();
    run(&mut rtkit, &script);
    assert_eq!(
        rtkit.phase(),
        Phase::Starting,
        "the I/O report has no buffer yet"
    );
    // A request answered with no buffer leaves it waiting.
    run(
        &mut rtkit,
        &[Ap(
            EP_IOREPORT,
            with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44),
        )],
    );
    assert_eq!(rtkit.phase(), Phase::Starting);
    run(
        &mut rtkit,
        &[
            buffer_reply(EP_IOREPORT, IOREPORT_IOVA),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON)),
        ],
    );
    assert_eq!(rtkit.phase(), Phase::Running);
}

#[test]
fn a_snapshot_keeps_the_conversation() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let script: Vec<Step> = std::iter::once(hello())
        .chain(boot_after_hello(0).into_iter().take(11))
        .collect();
    steps(&mut rtkit, &script);
    assert!(rtkit.has_outgoing(), "the I/O report's request waits");
    let saved = serde_json::to_vec(&rtkit.save()).unwrap();
    let (mut other, memory) = coprocessor();
    other.restore(serde_json::from_slice(&saved).unwrap());
    // The rest of the boot, on the restored coprocessor: the I/O report's
    // request was not yet taken.
    run(&mut other, &boot_after_hello(0)[11..]);
    assert_eq!(syslog_entry(&memory, 0).1, "the test coprocessor is on (1)");
}

/// The SMC's side (card Z12): its CPU runs and RTKit waits parked, so the
/// AP's first message is the wake `INIT` (Linux's `apple_rtkit_wake`),
/// answered with `HELLO`. Its buffers are in its own memory: each request
/// carries the address, the AP maps it and sends no answer, and the IOP is
/// on once the last service endpoint has asked. A quiesce and a wake start
/// again with `HELLO` and the same addresses.
#[test]
fn a_parked_coprocessor_with_its_own_buffers_boots_on_the_wake_without_buffer_answers() {
    const OWN: u64 = 0x2_3fe0_1000;
    let memory = Arc::new(Memory::default());
    let mut rtkit = Rtkit::new("smc", &[EP_APP], memory.dma()).with("the SMC", Buffers::Own(OWN));
    rtkit.park();
    assert_eq!(rtkit.phase(), Phase::Asleep);
    assert_eq!(rtkit.take(), None, "a parked coprocessor says nothing");
    let boot = |rtkit: &mut Rtkit, syslog_index: u64| {
        run(
            rtkit,
            &[
                wake(),
                hello(),
                mgmt(MGMT_HELLO_REPLY, 12 | (12 << 16)),
                mgmt_out(MGMT_EPMAP, 0b1_0110),
                mgmt(MGMT_EPMAP, EPMAP_MORE),
                mgmt_out(MGMT_EPMAP, 1 | (1 << 32) | EPMAP_LAST),
                mgmt(MGMT_EPMAP, (1 << 32) | EPMAP_LAST),
                startep(EP_CRASHLOG),
                Iop(
                    EP_CRASHLOG,
                    with_kind(CRASHLOG_CRASH, (BUFFER_PAGES << 44) | OWN),
                ),
                startep(EP_SYSLOG),
                Iop(
                    EP_SYSLOG,
                    with_kind(BUFFER_REQUEST, (BUFFER_PAGES << 44) | (OWN + 0x1000)),
                ),
                Iop(
                    EP_SYSLOG,
                    with_kind(SYSLOG_INIT, SYSLOG_ENTRIES | (SYSLOG_MSG_SIZE << 24)),
                ),
                startep(EP_IOREPORT),
                Iop(
                    EP_IOREPORT,
                    with_kind(BUFFER_REQUEST, (BUFFER_PAGES << 44) | (OWN + 0x2000)),
                ),
                mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON)),
                mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
                Iop(EP_SYSLOG, with_kind(SYSLOG_LOG, syslog_index)),
                mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
                Ap(EP_SYSLOG, with_kind(SYSLOG_LOG, syslog_index)),
            ],
        );
    };
    boot(&mut rtkit, 0);
    assert_eq!(rtkit.phase(), Phase::Running);
    assert_eq!(
        rtkit.buffer(EP_SYSLOG),
        Some(Buffer {
            iova: OWN + 0x1000,
            size: 0x1000
        })
    );
    let entry = memory.at(OWN + 0x1000);
    assert_eq!(&entry[0x20..0x20 + 17], b"the SMC is on (1)");
    started_and_echoes(&mut rtkit);
    // apple_rtkit_quiesce, as the SMC's driver does at shutdown.
    run(
        &mut rtkit,
        &[
            mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
            mgmt_out(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
            mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_QUIESCED)),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_QUIESCED)),
        ],
    );
    boot(&mut rtkit, 1);
    // A reset of the machine parks it again.
    rtkit.park();
    assert_eq!(rtkit.phase(), Phase::Asleep);
    boot(&mut rtkit, 2);
}

/// U-Boot's boot (card Z11, W6 `arch/arm/mach-apple/rtkit.c`): the IOP's
/// `ON` before the hello, which the acknowledgement at the end of the boot
/// answers, and no system log: the crash log and the I/O report are
/// enough.
#[test]
fn the_coprocessor_boots_as_u_boot_holds_the_conversation() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    run(
        &mut rtkit,
        &[
            hello(),
            mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_ON)),
            mgmt(MGMT_HELLO_REPLY, 12 | (12 << 16)),
            mgmt_out(MGMT_EPMAP, 0b1_0110),
            mgmt(MGMT_EPMAP, EPMAP_MORE),
            mgmt_out(MGMT_EPMAP, 1 | (1 << 32) | EPMAP_LAST),
            mgmt(MGMT_EPMAP, (1 << 32) | EPMAP_LAST),
            startep(EP_CRASHLOG),
            Iop(EP_CRASHLOG, with_kind(CRASHLOG_CRASH, BUFFER_PAGES << 44)),
            startep(EP_IOREPORT),
            Iop(EP_IOREPORT, with_kind(BUFFER_REQUEST, BUFFER_PAGES << 44)),
            startep(EP_APP),
            buffer_reply(EP_CRASHLOG, CRASHLOG_IOVA),
            buffer_reply(EP_IOREPORT, IOREPORT_IOVA),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON)),
        ],
    );
    assert_eq!(rtkit.phase(), Phase::Running);
    assert!(!rtkit.is_started(EP_SYSLOG));
    // apple_rtkit_shutdown: the AP is quiesced in U-Boot's view, so only
    // the IOP's SLEEP.
    run(
        &mut rtkit,
        &[
            mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_SLEEP)),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_SLEEP)),
        ],
    );
}

#[test]
fn a_label_names_the_coprocessor_in_its_system_log() {
    let memory = Arc::new(Memory::default());
    let mut rtkit = Rtkit::new("ans", &[], memory.dma()).labelled("the NVMe coprocessor");
    rtkit.start();
    let mut script = vec![hello()];
    let mut boot = boot_after_hello(0);
    // No application endpoint: one group in the map.
    boot.splice(
        1..5,
        [
            mgmt_out(MGMT_EPMAP, 0b1_0110 | EPMAP_LAST),
            mgmt(MGMT_EPMAP, EPMAP_LAST),
        ],
    );
    script.extend(boot);
    run(&mut rtkit, &script);
    assert_eq!(syslog_entry(&memory, 0).1, "the NVMe coprocessor is on (1)");
}

/// Card #2812, stop D9. A ping of the AP on the management endpoint is
/// answered with a pong that carries what the ping carried, and changes
/// nothing else: the coprocessor stays on and its endpoint goes on. The
/// value below the type is made up; m1n1's ping carries none.
#[test]
fn a_ping_is_answered_with_a_pong_of_the_same_value() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    run(&mut rtkit, &script);
    for value in [0, 0x5a_1234_5678] {
        run(
            &mut rtkit,
            &[mgmt(MGMT_PING, value), mgmt_out(MGMT_PONG, value)],
        );
    }
    assert_eq!(rtkit.phase(), Phase::Running);
    assert_eq!((rtkit.iop_power(), rtkit.ap_power()), (PWR_ON, PWR_ON));
    started_and_echoes(&mut rtkit);
}

/// Y9-2 of card #2838: the 13.5 kernel stops the CPU of a coprocessor
/// that it put to idle, and at the next start its replies to the endpoint
/// map name the endpoints that it still counts as started (a trace of that
/// kernel, mark TR). The coprocessor takes them back with the buffers that
/// it kept and is on with no `STARTEP`.
#[test]
fn a_start_after_an_idle_stop_takes_back_the_endpoints_that_the_replies_name() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    script.push(startep(EP_APP));
    run(&mut rtkit, &script);
    rtkit.stop_keeping();
    assert_eq!(rtkit.phase(), Phase::Stopped);
    assert_eq!(
        rtkit.receive(EP_APP, 0x1234),
        None,
        "a stopped CPU answers nothing"
    );
    rtkit.start();
    run(
        &mut rtkit,
        &[
            hello(),
            mgmt(MGMT_HELLO_REPLY, 12 | (12 << 16)),
            mgmt_out(MGMT_EPMAP, 0b1_0110),
            mgmt(MGMT_EPMAP, 0b1_0110 | EPMAP_MORE),
            mgmt_out(MGMT_EPMAP, 1 | (1 << 32) | EPMAP_LAST),
            mgmt(MGMT_EPMAP, 1 | (1 << 32) | EPMAP_LAST),
            mgmt_out(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON)),
        ],
    );
    assert_eq!(rtkit.phase(), Phase::Running);
    assert_eq!(rtkit.resumed(), 1);
    let buffers = rtkit.save().buffers;
    assert_eq!(buffers[&EP_CRASHLOG].iova, CRASHLOG_IOVA);
    assert_eq!(buffers[&EP_SYSLOG].iova, SYSLOG_IOVA);
    assert_eq!(buffers[&EP_IOREPORT].iova, IOREPORT_IOVA);
    assert_eq!(rtkit.receive(EP_APP, 0x1234), Some((EP_APP, 0x1234)));
}

/// The same stop, then a start whose replies name no endpoint, as Linux's
/// and m1n1's: the coprocessor forgets what it kept and boots as from a
/// stop that kept nothing. A machine reset forgets it too.
#[test]
fn a_start_whose_replies_name_no_endpoint_forgets_what_the_stop_kept() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(0));
    script.push(startep(EP_APP));
    run(&mut rtkit, &script);
    rtkit.stop_keeping();
    rtkit.start();
    let mut script = vec![hello()];
    script.extend(boot_after_hello(1));
    run(&mut rtkit, &script);
    assert_eq!(rtkit.resumed(), 0);
    started_and_echoes(&mut rtkit);

    rtkit.stop_keeping();
    rtkit.stop();
    assert_eq!(rtkit.save().kept, None, "a plain stop forgets it");
}

/// Card #2860 (GPU YC4c): the 13.5 kernel sends the GPU's coprocessor the
/// message 0x22 with no type on the crash log endpoint at each panic,
/// which m1n1's `fw/asc/crash.py` sends for a hard crash (0x40 for a soft
/// one). The coprocessor writes a crash log that Linux's parser walks
/// (the header, a `Cstr` section, the end) into the crash log's buffer,
/// sends the crash message with the buffer's size and address, and then
/// answers nothing, a ping or a message of a type no text names included,
/// until its CPU starts again, which boots it from `HELLO`. The messages
/// are made up from those texts (P3).
#[test]
fn a_crash_request_is_answered_with_the_crash_log_and_nothing_after_it() {
    for request in [CRASHLOG_REQUEST_HARD, CRASHLOG_REQUEST_SOFT] {
        let (mut rtkit, memory) = coprocessor();
        rtkit.start();
        let mut script = vec![hello()];
        script.extend(boot_after_hello(0));
        run(&mut rtkit, &script);
        run(&mut rtkit, &[startep(EP_APP)]);
        let epoch = rtkit.epoch();
        run(
            &mut rtkit,
            &[
                Ap(EP_CRASHLOG, request),
                Iop(
                    EP_CRASHLOG,
                    with_kind(CRASHLOG_CRASH, (BUFFER_PAGES << 44) | CRASHLOG_IOVA),
                ),
            ],
        );
        assert_eq!(rtkit.phase(), Phase::Crashed);
        assert!(rtkit.epoch() > epoch, "the function's conversation ends");

        // The log as Linux's apple_rtkit_crashlog_dump walks it.
        let log = memory.at(CRASHLOG_IOVA);
        let word = |at: usize| u32::from_le_bytes(log[at..at + 4].try_into().unwrap());
        assert_eq!(word(0), crashlog::HEADER);
        let size = word(8) as usize;
        assert_eq!(size, log.len());
        assert!(size <= (BUFFER_PAGES << 12) as usize);
        let mut at = crashlog::HEADER_SIZE;
        let mut texts = Vec::new();
        loop {
            let (fourcc, len) = (word(at), word(at + 12) as usize);
            if fourcc == crashlog::HEADER {
                break;
            }
            assert_eq!(fourcc, crashlog::STR);
            let text = &log[at + crashlog::SECTION_HEAD + 4..at + len];
            texts.push(
                String::from_utf8_lossy(text)
                    .trim_end_matches('\0')
                    .to_string(),
            );
            at += len;
            assert!(at < size);
        }
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains(&format!("({request:#x})")), "{texts:?}");

        // Nothing is answered after the crash.
        for (ep, msg) in [
            (EP_MGMT, with_kind(MGMT_PING, 0)),
            (EP_MGMT, with_kind(0xf, 0)),
            (EP_CRASHLOG, request),
            (EP_APP, 0x1234),
        ] {
            assert_eq!(rtkit.receive(ep, msg), None);
            assert_eq!(rtkit.take(), None, "no answer to {msg:#x} on {ep:#x}");
        }
        assert!(!rtkit.send_app(EP_APP, 0x1234));

        // A stop and a start of the CPU boot it again.
        rtkit.stop();
        rtkit.start();
        let mut script = vec![hello()];
        script.extend(boot_after_hello(1));
        run(&mut rtkit, &script);
        assert_eq!(rtkit.phase(), Phase::Running);
    }
}

/// A request for a crash before the crash log has its buffer is not
/// answered, and the coprocessor goes on.
#[test]
fn a_crash_request_before_the_crash_logs_buffer_is_not_answered() {
    let (mut rtkit, _) = coprocessor();
    rtkit.start();
    run(&mut rtkit, &[hello()]);
    run(&mut rtkit, &[Ap(EP_CRASHLOG, CRASHLOG_REQUEST_HARD)]);
    assert_eq!(rtkit.phase(), Phase::Hello);
}

/// The crash log fits the buffer it is written into: a long line is cut.
#[test]
fn the_crash_log_is_cut_to_its_buffer() {
    let line = "x".repeat(10_000);
    let log = crash_log(&line, 0x1000);
    assert!(log.len() <= 0x1000);
    assert_eq!(
        u32::from_le_bytes(log[8..12].try_into().unwrap()) as usize,
        log.len()
    );
}
