//! P3 of card #2973 (stop G104): what the DCP says of the display of ours,
//! read back with the parser of the tests.

use super::*;
use crate::apple::iomfb::dict::serialize;

fn read(value: &dict::Value) -> Parsed {
    parse(&serialize(value))
}

fn array(value: &Parsed) -> &[Parsed] {
    let Parsed::Array(items) = value else {
        panic!("{value:?} is no array")
    };
    items
}

/// The axis values of each mode follow from its own timings: the porches,
/// the sync and the active part add up to the total, the horizontal rate
/// is the line rate in kHz (750 lines at 60 Hz are 45 kHz), and the
/// polarity is the standard's: negative for DMT's 1024x768, positive for
/// the modes of CTA-861.
#[test]
fn an_axis_has_the_values_of_the_modes_own_timings() {
    let elements = read(&timing_elements(&MODES));
    let axis = |v: &Parsed| {
        (
            v.int("BackPorch"),
            v.int("SyncRate"),
            v.int("SyncPolarity"),
            v.int("PixelRepetition"),
        )
    };
    let rate = 60 << 16;
    let got: Vec<_> = array(&elements)
        .iter()
        .map(|mode| {
            let h = mode.get("HorizontalAttributes");
            let v = mode.get("VerticalAttributes");
            for a in [h, v] {
                let sum: i64 = ["Active", "FrontPorch", "SyncWidth", "BackPorch"]
                    .map(|key| a.int(key))
                    .iter()
                    .sum();
                assert_eq!(sum, a.int("Total"));
            }
            assert_eq!(v.int("PreciseSyncRate"), rate);
            let lines = v.int("Total") * 60;
            let want = ((lines << 16) + 500) / 1000;
            assert_eq!(h.int("PreciseSyncRate"), want, "{lines} lines a second");
            (axis(h), axis(v))
        })
        .collect();
    assert_eq!(
        got,
        [
            ((160, 48 << 16, 0, 0), (29, rate, 0, 0)),
            ((220, 45 << 16, 1, 0), (20, rate, 1, 0)),
            ((148, 68 << 16, 1, 0), (36, rate, 1, 0)),
        ]
    );
}
