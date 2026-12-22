//! P3 of card #2973 (stop G104): what the DCP says of the display of ours,
//! read back with the parser of the tests.

use super::*;
use crate::apple::iomfb::dict::serialize;
use crate::apple::iomfb::elements::*;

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

/// The fields of each mode: a timing, detailed, of VESA or of CTA-861,
/// 4:3 or 16:9, with no flag but the preferred mode's, and RGB alone.
#[test]
fn a_mode_says_its_standard_its_aspect_ratio_and_its_flags() {
    let elements = read(&timing_elements(&MODES));
    let no = Parsed::Bool(false);
    let got: Vec<_> = array(&elements)
        .iter()
        .map(|mode| {
            for key in ["IsInterlaced", "IsOverscanned", "IsPromoted", "IsSplit"] {
                assert_eq!(mode.get(key), &no, "{key}");
            }
            for key in ["DSCRequiredColorElementIDs", "UnsafeColorElementIDs"] {
                assert_eq!(array(mode.get(key)), [], "{key}");
            }
            assert_eq!((mode.int("ElementType"), mode.int("TimingType")), (0, 3));
            assert_eq!(mode.int("ScanInformation"), 0);
            assert_eq!(mode.int("ValidPixelEncodings"), 1);
            (
                mode.int("StandardType"),
                mode.int("AspectRatio"),
                mode.int("PreciseAspectRatio"),
            )
        })
        .collect();
    let wide = (16 << 16) / 9;
    assert_eq!(got, [(1, 11, (4 << 16) / 3), (2, 15, wide), (2, 15, wide)]);
}

/// `ElementData` says the timing of its mode again, in 20 words: the
/// fields that `HorizontalAttributes`, `VerticalAttributes` and the mode
/// have by name, and the pixel clock.
#[test]
fn the_element_data_of_a_mode_is_its_timing() {
    let elements = read(&timing_elements(&MODES));
    let mut clocks = Vec::new();
    for mode in array(&elements) {
        let Parsed::Blob(data) = mode.get("ElementData") else {
            panic!("ElementData is a blob")
        };
        assert_eq!(data.len(), 80, "the size in the public dumps");
        let word: Vec<i64> = data
            .chunks(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()).into())
            .collect();
        let axis = |key: &str| {
            let a = mode.get(key);
            [
                "PixelRepetition",
                "Total",
                "Active",
                "SyncWidth",
                "BackPorch",
                "FrontPorch",
                "PreciseSyncRate",
                "SyncPolarity",
            ]
            .map(|key| a.int(key))
        };
        assert_eq!(word[..8], axis("HorizontalAttributes"));
        assert_eq!(word[8..16], axis("VerticalAttributes"));
        assert_eq!((word[16], word[19]), (0, mode.int("ScanInformation")));
        assert_eq!(word[18], mode.int("AspectRatio"));
        clocks.push(word[17]);
    }
    assert_eq!(clocks, [64_995_840, 74_250_000, 148_500_000]);
}

/// `ColorElements` is a dictionary of its own, sent before the modes: the
/// colour modes that the modes name, each the same as there. Its
/// `ElementData` says the depth, the encoding, the range, the colorimetry
/// and the transfer function again, in 8 words.
#[test]
fn the_colour_modes_are_a_dictionary_of_their_own() {
    let keys: Vec<&str> = dictionaries().iter().map(|(key, _)| *key).collect();
    let at = |key: &str| keys.iter().position(|k| *k == key).unwrap();
    assert!(at("ColorElements") < at("TimingElements"));

    let colors = read(&color_elements());
    let timings = read(&timing_elements(&MODES));
    for mode in array(&timings) {
        assert_eq!(mode.get("ColorModes"), &colors);
    }
    let [color] = array(&colors) else {
        panic!("one colour mode")
    };
    assert_eq!(color.int("ID"), i64::from(COLOR_MODE));
    assert_eq!(
        (color.int("ElementType"), color.int("StandardType")),
        (1, 0)
    );
    assert_eq!(color.int("SupportsDSC"), 0);
    let Parsed::Blob(data) = color.get("ElementData") else {
        panic!("ElementData is a blob")
    };
    let word: Vec<i64> = data
        .chunks(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()).into())
        .collect();
    let named = [
        "Depth",
        "PixelEncoding",
        "DynamicRange",
        "Colorimetry",
        "EOTF",
    ];
    assert_eq!(word[..5], named.map(|key| color.int(key)));
    assert_eq!(word[5..], [0; 3]);
}

/// `DisplayAttributes` says what the EDID of the display of ours says: its
/// fields are read back here from the bytes of that EDID.
#[test]
fn the_display_attributes_are_the_facts_of_the_edid() {
    let e = crate::apple::afk::edid::edid();
    let got = read(&display_attributes());
    let string = |v: &Parsed| match v {
        Parsed::Str(s) => s.clone(),
        other => panic!("{other:?} is no string"),
    };

    let product = got.get("ProductAttributes");
    let vendor = u16::from_be_bytes([e[8], e[9]]);
    let letters: String = [10, 5, 0]
        .map(|shift| char::from(b'@' + ((vendor >> shift) & 0x1f) as u8))
        .iter()
        .collect();
    assert_eq!(string(product.get("ManufacturerID")), letters);
    assert_eq!(product.int("LegacyManufacturerID"), i64::from(vendor));
    let id = u16::from_le_bytes([e[10], e[11]]);
    assert_eq!(product.int("ProductID"), i64::from(id));
    let serial = u32::from_le_bytes(e[12..16].try_into().unwrap());
    assert_eq!(product.int("SerialNumber"), i64::from(serial));
    assert_eq!(product.int("WeekOfManufacture"), i64::from(e[16]));
    assert_eq!(product.int("YearOfManufacture"), 1990 + i64::from(e[17]));
    let name = e[54..126].chunks(18).find(|d| d[..4] == [0, 0, 0, 0xfc]);
    assert!(name.unwrap()[5..].starts_with(string(product.get("ProductName")).as_bytes()));

    // Eight coordinates of ten bits, here 16.16 numbers.
    let low = u16::from_be_bytes([e[25], e[26]]);
    let mut n = 0;
    let mut coordinate = || {
        let bits = (i64::from(e[27 + n]) << 2) | i64::from((low >> (14 - 2 * n)) & 3);
        n += 1;
        bits << 6
    };
    let colors = got.get("Chromaticity");
    let white = got.get("DefaultWhitePoint");
    for at in [
        colors.get("Red"),
        colors.get("Green"),
        colors.get("Blue"),
        white,
    ] {
        assert_eq!((at.int("X"), at.int("Y")), (coordinate(), coordinate()));
    }
    assert_eq!(white.int("Gamma"), ((i64::from(e[23]) + 100) << 16) / 100);
    assert_eq!(array(got.get("WhitePoints")), std::slice::from_ref(white));

    let (width, height) = (i64::from(e[21]), i64::from(e[22]));
    assert_eq!(got.int("MaxHorizontalImageSize"), width);
    assert_eq!(got.int("MaxVerticalImageSize"), height);
    assert_eq!(got.int("PreciseAspectRatio"), (width << 16) / height);
    assert_eq!(got.int("AspectRatio"), 15, "nearest to 16:9");
    // The first detailed timing is the native format.
    let active =
        |low: usize, high: usize| i64::from(e[54 + low]) | (i64::from(e[54 + high] >> 4) << 8);
    assert_eq!(got.int("NativeFormatHorizontalPixels"), active(2, 4));
    assert_eq!(got.int("NativeFormatVerticalPixels"), active(5, 7));

    // The feature byte: standby, suspend, active off, sRGB, continuous
    // frequency.
    for (key, bit) in [
        ("SupportsStandby", 7),
        ("SupportsSuspend", 6),
        ("SupportsActiveOff", 5),
        ("DefaultColorSpaceIsSRGB", 2),
    ] {
        assert_eq!(got.get(key), &Parsed::Bool(e[24] >> bit & 1 != 0), "{key}");
    }
    assert_eq!(e[24] & 1, 0);
    assert_eq!(string(got.get("ContinuousFrequencySupport")), "None");
}

/// The DCP sends the four dictionaries that Linux keeps of a connector
/// (`connector.c`), and the transport is the one the EDID says: HDMI, in
/// the low bits of its input byte.
#[test]
fn the_transport_is_a_dictionary_of_its_own_and_ends_in_hdmi() {
    let mut keys: Vec<&str> = dictionaries().iter().map(|(key, _)| *key).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "ColorElements",
            "DisplayAttributes",
            "TimingElements",
            "Transport"
        ]
    );
    assert_eq!(crate::apple::afk::edid::edid()[20] & 0xf, 2, "HDMI-a");
    assert_eq!(
        read(&transport()),
        Parsed::Dict(vec![
            ("Upstream".into(), Parsed::Str("DP".into())),
            ("Downstream".into(), Parsed::Str("HDMI".into())),
        ])
    );
}

/// The 13.5 driver refuses a dictionary in which a container ends in an
/// empty one: measured with made-up values in one short start of the guest.
/// None of ours does, and `TimingElements`, which has empty arrays, may
/// take more than one chunk.
#[test]
fn no_dictionary_of_the_display_ends_in_an_empty_array() {
    let empty = || dict::Value::Array(Vec::new());
    let one = || dict::Value::Int(1);
    let last = dict::Value::dict([("b", one()), ("a", empty())]);
    assert!(dict::ends_in_an_empty_one(&last));
    let nested = dict::Value::Array(vec![last, one()]);
    assert!(dict::ends_in_an_empty_one(&nested));
    let first = dict::Value::dict([("a", empty()), ("b", one())]);
    assert!(!dict::ends_in_an_empty_one(&first));
    for (key, value) in dictionaries() {
        assert!(!dict::ends_in_an_empty_one(&value), "{key}");
    }
}
