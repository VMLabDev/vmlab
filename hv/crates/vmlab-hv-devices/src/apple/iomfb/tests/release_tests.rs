//! Card #3267: the interface of a later release, by the table of its boot set.
//! What the AP sends and answers here is what the driver of 27.3.1 sent and
//! answered in our boots (mark TR), by numbers and lengths. The checksum is a
//! placeholder of ours, not the real value, which vmlab never ships.

use super::*;
use lead::Lead;

const CHECKSUM: u32 = 0x1234_5678;

fn ap(tags: &[&str]) -> Ap {
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x20_0000]));
    let mut asc = dcp_with(&memory, true)
        .speaking(&V27_3_1, CHECKSUM)
        .leading_with(Lead::parse(tags).unwrap());
    boot_rtkit(&mut asc);
    let mut ap = Ap {
        asc,
        memory,
        channels: BTreeMap::new(),
        script: Vec::new(),
        inbox: VecDeque::new(),
        calls: Vec::new(),
    };
    send(&mut ap.asc, ENDPOINT, set_shmem(SHMEM));
    let shared = TYPE_INITIALIZED | (u64::from(CHECKSUM) << CHECKSUM_SHIFT);
    assert_eq!(ap.answer(), shared, "the answer has the checksum");
    assert_eq!(loggable(ENDPOINT, shared), TYPE_INITIALIZED, "and no log");
    assert_eq!(loggable(ENDPOINT, TYPE_MSG | MSG_ACK), TYPE_MSG | MSG_ACK);
    ap
}

/// A release has one table, and one that the model does not know is refused by
/// its name. 13.5 answers with no checksum, as [`Ap::set_shmem`] asserts.
#[test]
fn a_release_has_its_table_and_an_unknown_one_is_refused_by_name() {
    assert_eq!(table_of("13.5").unwrap().version, "13.5");
    assert_eq!(table_of("27.3.1").unwrap().version, "27.3.1");
    let error = table_of("99.1").err().unwrap();
    assert!(error.contains("macOS 99.1"), "{error}");
    assert!(error.contains("13.5 and 27.3.1"), "{error}");
}

/// Every tag of the table has its lengths, in the order that the search needs,
/// but `A550`, which no open text has.
#[test]
fn every_tag_of_the_table_has_its_lengths() {
    assert!(V27_3_1.methods.is_sorted_by(|a, b| a.tag < b.tag));
    let calls = V27_3_1.calls.iter().map(|(tag, _)| tag);
    let calls = calls.filter(|tag| **tag != "A550");
    for tag in calls.chain(V27_3_1.callbacks.iter().map(|(tag, _)| tag)) {
        assert!(V27_3_1.method(tag).is_some(), "{tag}");
    }
    for method in V27_3_1.methods {
        assert_eq!(
            (method.input % 4, method.output % 4),
            (0, 0),
            "{}",
            method.tag
        );
    }
}

/// The start: the callbacks of a list of 13.5 under the tags and with the
/// lengths of 27.3.1, without those that it does not have.
#[test]
fn the_start_makes_the_callbacks_of_the_release_with_its_lengths() {
    let mut ap = ap(&[
        "D108", "D113", "D100", "D206", "D120", "D000", "D001", "D126", "D127", "D128", "D576",
        "D589",
    ]);
    ap.push("A451", &[], 4);
    let mut tags = Vec::new();
    let out = loop {
        let message = ap.next().expect("a callback or the ack");
        if message & MSG_ACK != 0 {
            break ap.ack_of(message, "A451");
        }
        let got = ap.callback(message);
        let method = V27_3_1.method(&got.tag).unwrap();
        assert!(
            method.agrees(got.input.len() as u64, got.out_len),
            "{}",
            got.tag
        );
        ap.ack(&got, &vec![1; got.out_len.min(1) as usize]);
        if !["D126", "D127", "D128"].contains(&got.tag.as_str()) {
            tags.push(got.tag);
        }
    };
    assert_eq!(out.len(), 4);
    assert_eq!(tags, ["D107", "D112", "D100", "D206", "D120", "D575"]);
}

/// The first frame: a mode, a swap of one surface and its completion, and the
/// calls of the client that closes, which get the client's name back.
#[test]
fn a_mode_a_swap_and_the_end_of_a_client_have_the_layout_of_the_release() {
    let mut ap = ap(&[]);
    let mut mode = COLOR_MODE.to_le_bytes().to_vec();
    mode.extend(2u32.to_le_bytes());
    assert_eq!(ap.call("A463", &mode, 4), [0; 4]);
    assert_eq!(ap.asc.iomfb().unwrap().mode().horizontal.active, 1280);

    let start = ap.call("A456", &[7; 16], 8);
    let id = u32::from_le_bytes(start[..4].try_into().unwrap());
    assert_eq!(start[4..], [0; 4], "swap_start returns 0");
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 100, 50));
    let shown = scanout::Swap {
        id,
        mask: 1,
        background: 0,
        layers,
        clear: false,
    };
    let request = shown.encode(&scanout::L27_3_1);
    assert_eq!(request.len(), 0x1e80);
    assert_eq!(
        scanout::Swap::parse(&scanout::L27_3_1, &request),
        Some(shown)
    );
    assert_eq!(scanout::Swap::parse(&scanout::L13_5, &request), None);
    assert_eq!(ap.call("A457", &request, 12), [0; 12], "the swap is taken");
    let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
    assert_eq!((scene.width, scene.height), (1280, 720));
    assert_eq!(scene.layers[0], layers[0]);

    ap.asc.tick(FRAME / 2);
    ap.asc.tick(FRAME);
    let got = poll(&mut ap.asc);
    let (tag, input) = async_callback(&mut ap, got[0].1);
    assert_eq!((tag.as_str(), input.len()), ("D594", 0x730));
    assert_eq!(input[..4], id.to_le_bytes());
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);

    for tag in ["A531", "A532"] {
        let out = ap.call(tag, &[9; 12], 12);
        assert_eq!((&out[..8], &out[8..]), (&[9; 8][..], &[0; 4][..]), "{tag}");
    }
}

/// Card #3546: a swap with a surface that the GPU still draws, by the mask of
/// the drawn ones in its request, is not on the display and does not complete
/// until `A520` names it. Shown before that, the first step of a frame is on
/// the display. The pointer beside the surface is drawn: the swap waits all the
/// same.
#[test]
fn a_swap_of_the_release_waits_until_its_surfaces_are_drawn() {
    let mut ap = ap(&[]);
    let show = |ap: &mut Ap, x: u32, mask: u32, drawn: u32| {
        let start = ap.call("A456", &[0; 16], 8);
        let mut layers = [None; scanout::SURFACES];
        for (n, layer_n) in layers.iter_mut().enumerate() {
            *layer_n = (mask >> n & 1 != 0).then(|| layer(scanout::FORMAT_BGRA, 8, 2, x, 0));
        }
        let swap = scanout::Swap {
            id: le32(&start, 0),
            mask,
            background: 0,
            layers,
            clear: false,
        };
        let mut request = swap.encode(&scanout::L27_3_1);
        // The request has the times of 13.5 too, and here both are set.
        request[scanout::SWAP_TIME] = 1;
        request[scanout::SWAP_FENCE_TIME] = 1;
        request[scanout::SWAP_DRAWN..][..4].copy_from_slice(&drawn.to_le_bytes());
        assert_eq!(ap.call("A457", &request, 12), [0; 12], "the swap is taken");
        swap.id
    };
    let shown = |ap: &Ap| {
        let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
        scene.layers[0].unwrap().dst.x
    };
    let completed = |ap: &mut Ap, blank: u64| {
        let mut ids = Vec::new();
        for step in 0..4 {
            ap.asc.tick(blank * FRAME + step);
            for (_, message) in poll(&mut ap.asc) {
                let (tag, input) = async_callback(ap, message);
                assert_eq!(tag, "D594");
                ids.push(le32(&input, 0));
                send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
            }
        }
        ids
    };
    let notify = |ap: &mut Ap, id: u32| {
        let mut input = [0; 0x14];
        input[..4].copy_from_slice(&id.to_le_bytes());
        ap.call("A520", &input, 4);
    };

    // Both surfaces and the background are drawn.
    let first = show(&mut ap, 10, 0x8000_0003, 0x8000_0003);
    assert_eq!(shown(&ap), 10);
    ap.asc.tick(FRAME - 1);
    assert_eq!(completed(&mut ap, 1), [first]);

    // Of the second only the pointer is drawn, and the third is.
    let second = show(&mut ap, 20, 3, 2);
    let third = show(&mut ap, 30, 1, 1);
    notify(&mut ap, first);
    ap.asc.tick(3 * FRAME - 1);
    assert_eq!(completed(&mut ap, 3), [0; 0], "the GPU still draws");
    assert_eq!(shown(&ap), 10, "the picture before it");

    notify(&mut ap, second);
    assert_eq!(shown(&ap), 30, "both, in their order");
    ap.asc.tick(5 * FRAME - 1);
    assert_eq!(completed(&mut ap, 5), [second, third]);
}

/// Card #3573: a swap that is given up changes what is drawn of it. The window
/// that the GPU still draws stays as it was, and the pointer beside it moves.
#[test]
fn a_swap_of_the_release_that_is_given_up_keeps_only_the_undrawn_surface() {
    let read: DmaRead = Arc::new(|_, bytes: &mut [u8]| {
        bytes.fill(0x55);
        true
    });
    let mut ap = ap(&[]);
    ap.asc = ap.asc.keeping_with(read);
    let show = |ap: &mut Ap, x: u32, drawn: u32| {
        let start = ap.call("A456", &[0; 16], 8);
        let mut layers = [None; scanout::SURFACES];
        layers[..2].fill(Some(layer(scanout::FORMAT_BGRA, 8, 2, x, 0)));
        let swap = scanout::Swap {
            id: le32(&start, 0),
            mask: 3,
            background: 0,
            layers,
            clear: false,
        };
        let mut request = swap.encode(&scanout::L27_3_1);
        request[scanout::SWAP_DRAWN..][..4].copy_from_slice(&drawn.to_le_bytes());
        ap.call("A457", &request, 12);
        swap.id
    };
    show(&mut ap, 10, 3);
    let second = show(&mut ap, 20, 2);
    ap.asc.tick(FRAME);
    ap.asc.tick(FRAME + scanout::FENCE_LIMIT_NS);
    let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
    assert_eq!(scene.layers[1].unwrap().dst.x, 20, "the pointer");
    let kept = scene.kept.each_ref().map(|k| k.as_ref().map(|k| k.swap));
    assert_eq!(kept, [Some(second), None, None, None]);
}

/// Card #3578: the driver turns the display off and then puts the DCP to idle.
/// The display is black, and the call before the idle is acked once the power's
/// callback is, so that nothing is left to say to a DCP that is off. The power
/// brings the picture back.
#[test]
fn a_display_that_goes_off_is_black_and_idles_after_its_last_callback() {
    let mut ap = ap(&["D577"]);
    let start = ap.call("A456", &[0; 16], 8);
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(layer(scanout::FORMAT_BGRA, 8, 2, 0, 0));
    let swap = scanout::Swap {
        id: le32(&start, 0),
        mask: 1,
        background: 0,
        layers,
        clear: false,
    };
    ap.call("A457", &swap.encode(&scanout::L27_3_1), 12);
    ap.asc.tick(FRAME);
    let shown = |ap: &mut Ap| {
        let scene = ap.asc.scanout().unwrap().lock().clone().unwrap();
        scene.layers.iter().flatten().count()
    };
    assert_eq!(shown(&mut ap), 1);

    let mut power = [0; 16];
    ap.push("A535", &power, 8);
    let ack = ap.next().expect("the ack");
    assert_eq!(ap.ack_of(ack, "A535"), [0; 8]);
    assert_eq!(shown(&mut ap), 0, "black");
    let notify = ap.next().expect("the callback of the power");
    assert_eq!(async_callback(&mut ap, notify), ("D576".into(), vec![0; 4]));
    ap.push("A550", &[0; 4], 0);
    assert_eq!(ap.next(), None, "the callback is not acked");
    send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
    let ack = ap.answer();
    assert!(ap.ack_of(ack, "A550").is_empty());

    power[0] = 1;
    ap.push("A535", &power, 8);
    let ack = ap.next().expect("the ack");
    assert_eq!(ap.ack_of(ack, "A535")[..4], [1, 0, 0, 0]);
    assert_eq!(shown(&mut ap), 1);
}
