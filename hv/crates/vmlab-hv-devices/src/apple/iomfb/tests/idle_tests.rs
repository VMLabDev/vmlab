//! A swap that is owed over a stop of the DCP completes before the driver's
//! first call after the start is over (stop G2351 of macos-m1, card #3588).
//! The message orders are those of our boots of 27.3.1: a start, the
//! completion, a call and the call before the idle, within 5 ms.

use super::*;

/// The call before the idle of the 13.5 table.
const IDLE: &str = "A500";
const NONE: Vec<(u8, u64)> = vec![];

/// A swap that no blank has completed when the driver idles the DCP.
fn owed() -> (Ap, u32) {
    let mut ap = Ap::new();
    ap.set_shmem();
    let id = black(&mut ap);
    ap.call(IDLE, &[0; 4], 0);
    ap.asc.tick(FRAME);
    assert_eq!(poll(&mut ap.asc), NONE, "the driver idles the DCP");
    (ap, id)
}

const BLACK: scanout::Swap = scanout::Swap {
    id: 0,
    mask: scanout::SET_BACKGROUND | 0x7,
    background: 0xff00_0000,
    layers: [None; scanout::SURFACES],
    clear: false,
};

fn black(ap: &mut Ap) -> u32 {
    swap(ap, BLACK)
}

/// The idle, the stop, and a start that keeps the endpoints.
fn stop_and_start(ap: &mut Ap) {
    let idle = with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_IDLE));
    send(&mut ap.asc, EP_MGMT, idle);
    assert_eq!(poll(&mut ap.asc).len(), 1, "the ack of the idle");
    ap.asc.write(CPU_CTRL, &0u32.to_le_bytes());
    assert_eq!(poll(&mut ap.asc), NONE, "nothing comes after the stop");
    ap.asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    assert_eq!(poll(&mut ap.asc).len(), 1, "the hello");
    let mut reply = with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16));
    for group in 0..2u64 {
        send(&mut ap.asc, EP_MGMT, reply);
        let map = poll(&mut ap.asc);
        assert_eq!(map.len(), 1);
        let end = if group == 1 { EPMAP_LAST } else { EPMAP_MORE };
        reply = with_kind(
            MGMT_EPMAP,
            (map[0].1 & 0xffff_ffff) | (group << EPMAP_BASE_SHIFT) | end,
        );
    }
    send(&mut ap.asc, EP_MGMT, reply);
    let on = with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON));
    assert_eq!(poll(&mut ap.asc), vec![(EP_MGMT, on)]);
}

/// A call without input on context `context`, whose packet is at `at`.
fn makes(ap: &mut Ap, context: u8, at: u64, tag: &str) {
    let mut packet = wire_tag(tag).to_vec();
    packet.extend([4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    ap.poke(at, &packet);
    send(&mut ap.asc, ENDPOINT, msg(context, 16, 0, false));
}

/// A call that no table has, on context 2.
fn first_call(ap: &mut Ap) {
    makes(ap, 2, 0, "A999");
}

fn acked(context: u8) -> Vec<(u8, u64)> {
    vec![(ENDPOINT, msg(context, 0, 0, true))]
}

fn completes(ap: &mut Ap, id: u32) {
    let message = ap.answer();
    let (tag, input) = async_callback(ap, message);
    assert_eq!((tag.as_str(), le32(&input, 0)), ("D589", id));
}

fn acks_the_completion(ap: &mut Ap) {
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
}

#[test]
fn the_first_call_after_a_stop_waits_for_the_completion() {
    let (mut ap, id) = owed();
    stop_and_start(&mut ap);
    ap.asc.tick(2 * FRAME + 1);
    completes(&mut ap, id);
    first_call(&mut ap);
    // The clock alone does not end the call.
    ap.asc.tick(9 * FRAME);
    assert_eq!(poll(&mut ap.asc), NONE, "the completion is not acked");
    acks_the_completion(&mut ap);
    assert_eq!(poll(&mut ap.asc), acked(2));
    // The next calls and the idle are answered at once.
    first_call(&mut ap);
    assert_eq!(poll(&mut ap.asc), acked(2));
    makes(&mut ap, 2, 0, IDLE);
    assert_eq!(poll(&mut ap.asc), acked(2));
}

/// The driver is faster than the model's clock: the completion goes out at
/// the next tick although a call came in this frame.
#[test]
fn a_first_call_before_the_completion_waits_too() {
    let (mut ap, id) = owed();
    stop_and_start(&mut ap);
    first_call(&mut ap);
    assert_eq!(poll(&mut ap.asc), NONE);
    ap.asc.tick(FRAME + 1);
    completes(&mut ap, id);
    assert_eq!(poll(&mut ap.asc), NONE);
    acks_the_completion(&mut ap);
    assert_eq!(poll(&mut ap.asc), acked(2));
}

#[test]
fn a_first_call_with_nothing_owed_is_acked_at_once() {
    let mut ap = Ap::new();
    ap.set_shmem();
    ap.call(IDLE, &[0; 4], 0);
    stop_and_start(&mut ap);
    first_call(&mut ap);
    assert_eq!(poll(&mut ap.asc), acked(2));

    // The first call may be the submit of a swap: it does not wait for its
    // own completion.
    let start = ap.call(
        "A407",
        &[0; scanout::START_SIZE],
        scanout::START_SIZE as u32,
    );
    let swap = scanout::Swap {
        id: le32(&start, 0),
        ..BLACK
    };
    ap.call(IDLE, &[0; 4], 0);
    stop_and_start(&mut ap);
    ap.call("A408", &swap.encode(&scanout::L13_5), 12);
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
}

/// A completion that was open at the stop: its ack may never come, and the
/// driver's calls are answered all the same.
#[test]
fn no_call_waits_for_a_completion_that_was_open_at_the_stop() {
    let (mut ap, id) = owed();
    black(&mut ap);
    stop_and_start(&mut ap);
    ap.asc.tick(2 * FRAME);
    completes(&mut ap, id);
    stop_and_start(&mut ap);
    first_call(&mut ap);
    assert_eq!(poll(&mut ap.asc), acked(2));
}

/// The call before the idle is never held: the driver's completion
/// waits for them.
#[test]
fn the_call_before_the_idle_does_not_wait_for_the_completion() {
    let (mut ap, id) = owed();
    stop_and_start(&mut ap);
    ap.asc.tick(2 * FRAME);
    completes(&mut ap, id);
    makes(&mut ap, 2, 0, IDLE);
    assert_eq!(poll(&mut ap.asc), acked(2));

    // The same inside the completion, on context 1. It lets the first call
    // go too, for the driver takes the power away now.
    let (mut ap, id) = owed();
    stop_and_start(&mut ap);
    ap.asc.tick(2 * FRAME);
    completes(&mut ap, id);
    first_call(&mut ap);
    assert_eq!(poll(&mut ap.asc), NONE);
    makes(&mut ap, 1, 0x20000, IDLE);
    assert_eq!(poll(&mut ap.asc), [acked(1), acked(2)].concat());
}

/// A stop while the first call waits, with its completion sent and not
/// sent: nothing comes late, the call is not open in the next conversation,
/// and the first call of that one gets one ack, at its own time.
#[test]
fn a_stop_forgets_the_call_that_waits() {
    for sent in [true, false] {
        let (mut ap, id) = owed();
        stop_and_start(&mut ap);
        if sent {
            ap.asc.tick(2 * FRAME);
            completes(&mut ap, id);
        }
        first_call(&mut ap);
        assert_eq!(poll(&mut ap.asc), NONE);
        assert_eq!(ap.asc.iomfb().unwrap().depth(), 1, "sent before: {sent}");

        stop_and_start(&mut ap);
        assert_eq!(ap.asc.iomfb().unwrap().depth(), 0, "sent before: {sent}");
        assert_eq!(poll(&mut ap.asc), NONE);
        if !sent {
            // Still owed: the new first call waits for it as the old one did.
            ap.asc.tick(4 * FRAME);
            completes(&mut ap, id);
            first_call(&mut ap);
            assert_eq!(poll(&mut ap.asc), NONE, "the completion is not acked");
            acks_the_completion(&mut ap);
        } else {
            first_call(&mut ap);
        }
        assert_eq!(poll(&mut ap.asc), acked(2), "sent before: {sent}");
        // An ack of the old completion that comes now ends no call.
        if sent {
            acks_the_completion(&mut ap);
            assert_eq!(poll(&mut ap.asc), NONE);
        }
    }
}

/// While the CPU is stopped nothing is said, whatever the AP and the clock
/// do.
#[test]
fn a_stopped_dcp_says_nothing_of_the_call_that_waited() {
    let (mut ap, id) = owed();
    stop_and_start(&mut ap);
    ap.asc.tick(2 * FRAME);
    completes(&mut ap, id);
    first_call(&mut ap);
    ap.asc.write(CPU_CTRL, &0u32.to_le_bytes());
    acks_the_completion(&mut ap);
    ap.asc.tick(5 * FRAME);
    assert_eq!(poll(&mut ap.asc), NONE);
}

#[test]
fn a_reset_forgets_the_call_that_waits() {
    let (mut ap, _) = owed();
    stop_and_start(&mut ap);
    first_call(&mut ap);
    ap.asc.reset().unwrap();
    ap.asc.tick(5 * FRAME);
    assert_eq!(poll(&mut ap.asc), NONE);
    boot_rtkit(&mut ap.asc);
}

/// The two other kinds of calls that can be open at a stop: the call before
/// the idle, held for an event that is not acked, and a call that waits for
/// the answer to its callback. A stop ends them too.
#[test]
fn a_stop_forgets_a_held_idle_and_a_call_inside_its_callback() {
    let list = ["D120", "D577", "D589"];
    let mut held = Ap::leading(true, &list);
    held.set_shmem();
    held.push("A472", &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8);
    assert_eq!(poll(&mut held.asc).len(), 2, "the ack and the event");
    makes(&mut held, 2, 0, IDLE);

    let mut inside = Ap::leading(true, &list);
    inside.set_shmem();
    inside.push("A401", &[], 4);
    assert_eq!(poll(&mut inside.asc).len(), 1, "the callback");

    for mut ap in [held, inside] {
        assert_eq!(poll(&mut ap.asc), NONE);
        assert_eq!(ap.asc.iomfb().unwrap().depth(), 1);
        stop_and_start(&mut ap);
        assert_eq!(ap.asc.iomfb().unwrap().depth(), 0);
        first_call(&mut ap);
        assert_eq!(poll(&mut ap.asc), acked(2), "one ack");
    }
}

#[test]
fn a_snapshot_keeps_the_call_that_waits() {
    // Before the completion goes out, and after it.
    for sent in [false, true] {
        let (mut ap, id) = owed();
        stop_and_start(&mut ap);
        first_call(&mut ap);
        if sent {
            ap.asc.tick(2 * FRAME);
            completes(&mut ap, id);
        }
        let saved = ap.asc.save_state().unwrap();
        let mut fresh = dcp(&ap.memory);
        fresh.restore_state(&saved).unwrap();
        ap.asc = fresh;
        assert_eq!(poll(&mut ap.asc), NONE);
        if !sent {
            ap.asc.tick(2 * FRAME);
            completes(&mut ap, id);
        }
        acks_the_completion(&mut ap);
        assert_eq!(poll(&mut ap.asc), acked(2), "sent before: {sent}");
    }
}

/// The window server of macOS 27.3.1 that starts again stops and starts the
/// DCP up to 26 times in a row, some of them with a swap owed.
#[test]
fn many_stops_and_starts_in_a_row() {
    let mut ap = Ap::new();
    ap.set_shmem();
    for round in 1..=100u64 {
        let id = (round % 3 == 0).then(|| black(&mut ap));
        ap.call(IDLE, &[0; 4], 0);
        stop_and_start(&mut ap);
        assert_eq!(ap.asc.rtkit().resumed(), round);
        first_call(&mut ap);
        ap.asc.tick(round * 10 * FRAME);
        if let Some(id) = id {
            completes(&mut ap, id);
            acks_the_completion(&mut ap);
        }
        assert_eq!(poll(&mut ap.asc), acked(2), "round {round}");
    }
}
