use super::*;

/// A binding of `count` words from UVS index `slot`.
fn words(slot: u32, count: u32, smooth: bool, perspective: bool) -> CfBinding {
    CfBinding {
        cf_base: 0,
        slot,
        offset: 0,
        count,
        smooth,
        perspective,
    }
}

#[test]
fn a_draw_of_one_kind_in_each_location_keeps_its_places() {
    let w = CfBinding {
        offset: 3,
        ..words(SLOT_POS, 1, true, false)
    };
    for bindings in [
        vec![],
        vec![w, words(4, 4, true, true)],
        vec![w, words(4, 3, true, true), words(8, 2, false, false)],
        // The word of the other kind is past the UVS, and reads 0.
        vec![words(4, 3, true, true), words(7, 1, false, false)],
    ] {
        assert_eq!(Places::of(&bindings, 7, None), Ok(None), "{bindings:?}");
    }
}

#[test]
fn the_kinds_of_one_location_get_locations_of_their_own() {
    let bindings = [
        words(4, 2, true, true),
        words(6, 3, false, false),
        words(9, 1, true, false),
    ];
    let places = Places::of(&bindings, 12, Some(11)).unwrap().unwrap();
    let at = |index| places.place(index);
    assert_eq!([4, 5].map(at), [Some((0, 0)), Some((0, 1))]);
    assert_eq!(at(9), Some((1, 0)));
    assert_eq!([6, 7, 8].map(at), [(2, 0), (2, 1), (2, 2)].map(Some));
    // The layer beside the flat words, and a word that nothing reads.
    assert_eq!([at(11), at(10)], [Some((2, 3)), None]);
    assert_eq!(places.end(), 3);
}

#[test]
fn the_places_stay_within_the_locations_of_the_host() {
    // Two and two in each of 31 locations: 16 for each kind.
    let bindings: Vec<CfBinding> = (1..32)
        .flat_map(|l| {
            [
                words(4 * l, 2, true, true),
                words(4 * l + 2, 2, false, false),
            ]
        })
        .collect();
    let places = Places::of(&bindings, UVS_LIMIT, None).unwrap().unwrap();
    assert_eq!(places.end(), 32);
    let mut all: Vec<_> = (4..UVS_LIMIT).map(|u| places.place(u).unwrap()).collect();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 124);
    // 41, 41 and 42 words of three kinds need 11 locations each.
    let bindings = [
        words(4, 41, true, true),
        words(45, 41, true, false),
        words(86, 42, false, false),
    ];
    let why = Places::of(&bindings, UVS_LIMIT, None).unwrap_err();
    assert!(
        why.contains("33 locations") && why.contains("G1240"),
        "{why}"
    );
}

/// Card #3207 (N2 of the review of #3195): a word has one place, so a program
/// that binds it with two kinds is refused, and one that binds it two times
/// with one kind is not.
#[test]
fn a_word_bound_with_two_kinds_is_refused() {
    for [(s, p), (other_s, other_p)] in [
        [(true, true), (false, false)],
        [(true, false), (true, true)],
        [(false, false), (true, false)],
    ] {
        let bindings = [words(4, 4, s, p), words(6, 1, other_s, other_p)];
        let why = Places::of(&bindings, 8, None).unwrap_err();
        assert!(
            why.contains("UVS index 6") && why.contains("G1320"),
            "{why}"
        );
        // Past the UVS both read 0.
        assert_eq!(Places::of(&bindings, 4, None), Ok(None));
    }
    let twice = [words(4, 4, true, true), words(6, 1, true, true)];
    assert_eq!(Places::of(&twice, 8, None), Ok(None));
}

/// G1241 (card #3207): each kind of the 16-bit varyings starts on a new word,
/// as the scenes `varying_mixed_three_half` of `hv/scripts/macos-m1-pictures`
/// show it: one smooth, two flat and one linear value.
#[test]
fn each_kind_of_the_16_bit_varyings_starts_on_a_new_word() {
    let of = |counts| {
        let halves = Halves { first: 9, counts };
        (8..14).map(|at| halves.of_word(at)).collect::<Vec<_>>()
    };
    let none = None;
    assert_eq!(
        of([1, 2, 1]),
        [none, Some((0, 1)), Some((1, 2)), Some((3, 1)), none, none]
    );
    assert_eq!(
        of([3, 0, 2]),
        [none, Some((0, 2)), Some((2, 1)), Some((3, 2)), none, none]
    );
    // No odd count before the last kind: no gap.
    assert_eq!(
        of([2, 4, 1]),
        [
            none,
            Some((0, 2)),
            Some((2, 2)),
            Some((4, 2)),
            Some((6, 1)),
            none
        ]
    );
}
