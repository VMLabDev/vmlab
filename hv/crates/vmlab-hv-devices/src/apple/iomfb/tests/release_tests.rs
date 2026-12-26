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

/// Every tag of the table has its lengths, in the order that the search needs.
#[test]
fn every_tag_of_the_table_has_its_lengths() {
    assert!(V27_3_1.methods.is_sorted_by(|a, b| a.tag < b.tag));
    let calls = V27_3_1.calls.iter().map(|(tag, _)| tag);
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
    // A time in the request makes no swap wait: its fence is not known yet.
    let mut timed = request.clone();
    timed[scanout::SWAP_TIME] = 1;
    assert!(!scanout::waits(&scanout::L27_3_1, &timed));
    assert_eq!(ap.call("A457", &timed, 12), [0; 12], "the swap is taken");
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
