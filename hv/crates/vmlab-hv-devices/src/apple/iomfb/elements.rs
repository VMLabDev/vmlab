//! What the DCP says of the display of ours, as the dictionaries that
//! `D126` to `D128` carry.
//!
//! Sources, read for facts, nothing copied. W5 at `asahi-7.3.4-2`:
//! `parser.c` (the keys that Linux reads). The keys, their types and their
//! meaning (stop G104, card #2973): public registry dumps of Apple silicon
//! machines and open programs that read the registry, listed in
//! `hv/docs/plans/phase-macos-m1/reports/card-2973.md`. Every value is of
//! the display of ours, worked out from [`super::MODES`] and its EDID
//! (`afk/edid.rs`), and none is a real machine's.

use super::dict::Value;
use super::{Axis, COLOR_MODE, MODES, Mode, Standard, preferred};
use crate::apple::afk::edid;

/// `ElementType`: a timing, or a colour mode.
pub const TYPE_TIMING: i64 = 0;
pub const TYPE_COLOR: i64 = 1;
/// `StandardType`: none, VESA or CEA (CTA-861).
pub const STANDARD_NONE: i64 = 0;
pub const STANDARD_VESA: i64 = 1;
pub const STANDARD_CEA: i64 = 2;
/// `TimingType`: detailed, as a detailed timing descriptor of an EDID,
/// which each of our modes has.
pub const TIMING_DETAILED: i64 = 3;
/// `ScanInformation`: none, neither overscan nor underscan is said.
pub const SCAN_NONE: i64 = 0;
/// `PixelEncoding`: RGB. `ValidPixelEncodings` has the bit of each number.
pub const ENCODING_RGB: i64 = 0;

/// The size of the display's image, in centimetres (mark D: 24 inches).
pub const IMAGE_SIZE_CM: (i64, i64) = (53, 30);

/// The line rate of `mode` in kHz, a 16.16 number: the lines of a frame
/// times the refresh rate.
fn line_rate(mode: &Mode) -> i64 {
    let hz = u64::from(mode.vertical.total) * u64::from(mode.refresh);
    (((hz << 16) + 500) / 1000) as i64
}

/// The refresh rate of `mode` in Hz, a 16.16 number.
fn refresh_rate(mode: &Mode) -> i64 {
    i64::from(mode.refresh) << 16
}

/// `width` over `height`, a 16.16 number.
fn precise_ratio(width: i64, height: i64) -> i64 {
    (width << 16) / height
}

/// The code of an aspect ratio, `AspectRatio`: the nearest of the ratios
/// that displays of ours have, 4:3 and 16:9. The public list has 17 codes.
fn aspect_ratio(width: i64, height: i64) -> i64 {
    const CODES: [(i64, i64, i64); 2] = [(11, 4, 3), (15, 16, 9)];
    let ratio = precise_ratio(width, height);
    CODES
        .into_iter()
        .min_by_key(|(_, w, h)| (precise_ratio(*w, *h) - ratio).abs())
        .map(|(code, _, _)| code)
        .unwrap()
}

/// The dictionaries that the DCP sends of the display, each with its key,
/// in the order in which the model sends them (mark D: no text records a
/// firmware's order).
pub fn dictionaries() -> Vec<(&'static str, Value)> {
    vec![
        ("Transport", transport()),
        ("DisplayAttributes", display_attributes()),
        ("ColorElements", color_elements()),
        ("TimingElements", timing_elements(&MODES)),
    ]
}

/// Words of 32 bits, as `ElementData` holds them.
fn words(words: &[i64]) -> Value {
    Value::Blob(
        words
            .iter()
            .flat_map(|word| (*word as u32).to_le_bytes())
            .collect(),
    )
}

/// `ElementData` of a mode: 20 words that say its timing again. Each axis
/// is the pixel repetition, the total, the active part, the sync width,
/// the back porch, the front porch, the precise rate and the polarity.
/// After both come a word that is 0 in every public sample, the pixel
/// clock in Hz, the aspect ratio and the scan information.
fn timing_data(mode: &Mode) -> Value {
    let polarity = i64::from(mode.positive_syncs());
    let axis = |axis: &Axis, rate: i64| {
        let [total, active, sync, front] =
            [axis.total, axis.active, axis.sync_width, axis.front_porch].map(i64::from);
        let back = total - active - sync - front;
        [0, total, active, sync, back, front, rate, polarity]
    };
    let (width, height) = (mode.horizontal.active, mode.vertical.active);
    let mut data = Vec::with_capacity(20);
    data.extend(axis(&mode.horizontal, line_rate(mode)));
    data.extend(axis(&mode.vertical, refresh_rate(mode)));
    data.extend([
        0,
        mode.clock_hz() as i64,
        aspect_ratio(width.into(), height.into()),
        SCAN_NONE,
    ]);
    words(&data)
}

/// One axis. `PreciseSyncRate` is the rate of its sync pulses, a 16.16
/// number: the lines in kHz of the horizontal axis, the frames in Hz of
/// the vertical one. `SyncRate` is the same rounded to a whole number.
fn axis_value(axis: &Axis, rate: i64, positive: bool) -> Value {
    let back_porch = axis.total - axis.active - axis.front_porch - axis.sync_width;
    Value::dict([
        ("Active", Value::Int(axis.active.into())),
        ("BackPorch", Value::Int(back_porch.into())),
        ("FrontPorch", Value::Int(axis.front_porch.into())),
        ("PixelRepetition", Value::Int(0)),
        ("PreciseSyncRate", Value::Int(rate)),
        ("SyncPolarity", Value::Int(positive.into())),
        ("SyncRate", Value::Int((rate + 0x8000) >> 16 << 16)),
        ("SyncWidth", Value::Int(axis.sync_width.into())),
        ("Total", Value::Int(axis.total.into())),
    ])
}

/// `TimingElements`: an array of the modes, each with its colour modes.
pub fn timing_elements(modes: &[Mode]) -> Value {
    Value::Array(modes.iter().map(timing_element).collect())
}

fn timing_element(mode: &Mode) -> Value {
    let positive = mode.positive_syncs();
    let (width, height) = (
        i64::from(mode.horizontal.active),
        i64::from(mode.vertical.active),
    );
    let standard = match mode.standard {
        Standard::Vesa => STANDARD_VESA,
        Standard::Cea => STANDARD_CEA,
    };
    Value::dict([
        ("ID", Value::Int(mode.id.into())),
        ("ElementType", Value::Int(TYPE_TIMING)),
        ("ElementData", timing_data(mode)),
        ("StandardType", Value::Int(standard)),
        ("TimingType", Value::Int(TIMING_DETAILED)),
        ("ScanInformation", Value::Int(SCAN_NONE)),
        ("AspectRatio", Value::Int(aspect_ratio(width, height))),
        (
            "PreciseAspectRatio",
            Value::Int(precise_ratio(width, height)),
        ),
        ("IsVirtual", Value::Bool(false)),
        ("IsPreferred", Value::Bool(mode.preferred)),
        ("IsInterlaced", Value::Bool(false)),
        ("IsOverscanned", Value::Bool(false)),
        ("IsPromoted", Value::Bool(false)),
        ("IsSplit", Value::Bool(false)),
        ("Score", Value::Int(mode.score)),
        // No mode needs compression and no colour mode is unsafe. An empty
        // array is never the last item (`dict::serialize`).
        ("DSCRequiredColorElementIDs", Value::Array(Vec::new())),
        ("UnsafeColorElementIDs", Value::Array(Vec::new())),
        (
            "HorizontalAttributes",
            axis_value(&mode.horizontal, line_rate(mode), positive),
        ),
        (
            "VerticalAttributes",
            axis_value(&mode.vertical, refresh_rate(mode), positive),
        ),
        ("ColorModes", Value::Array(vec![color_element()])),
        ("ValidPixelEncodings", Value::Int(1 << ENCODING_RGB)),
    ])
}

/// `ColorElements`: an array of the colour modes of the display, the ones
/// that the `ColorModes` of its modes name.
pub fn color_elements() -> Value {
    Value::Array(vec![color_element()])
}

/// The one colour mode of the display: RGB of 8 bits, SDR gamma, "Default
/// RGB", full range, of no standard and with no compression.
fn color_element() -> Value {
    const DEPTH: i64 = 8;
    const FULL_RANGE: i64 = 0;
    const DEFAULT_RGB: i64 = 16;
    const SDR: i64 = 0;
    Value::dict([
        ("ID", Value::Int(COLOR_MODE.into())),
        ("ElementType", Value::Int(TYPE_COLOR)),
        // The same five values again, in 8 words. The last three describe
        // HDR in the public samples, and are 0 without it.
        (
            "ElementData",
            words(&[DEPTH, ENCODING_RGB, FULL_RANGE, DEFAULT_RGB, SDR, 0, 0, 0]),
        ),
        ("StandardType", Value::Int(STANDARD_NONE)),
        ("IsVirtual", Value::Bool(false)),
        ("Score", Value::Int(100)),
        ("Depth", Value::Int(DEPTH)),
        ("PixelEncoding", Value::Int(ENCODING_RGB)),
        ("EOTF", Value::Int(SDR)),
        ("Colorimetry", Value::Int(DEFAULT_RGB)),
        ("DynamicRange", Value::Int(FULL_RANGE)),
        ("SupportsDSC", Value::Int(0)),
    ])
}

/// `Transport`: how the picture leaves the machine. The display of the
/// T8103's `disp0` in a Mac mini is behind a converter from DisplayPort to
/// HDMI, and our EDID says HDMI.
pub fn transport() -> Value {
    Value::dict([
        ("Upstream", Value::String("DP".into())),
        ("Downstream", Value::String("HDMI".into())),
    ])
}

/// The size of the image, for the callbacks that publish a dictionary of
/// numbers.
pub fn image_size() -> Value {
    Value::dict([
        ("MaxHorizontalImageSize", Value::Int(IMAGE_SIZE_CM.0)),
        ("MaxVerticalImageSize", Value::Int(IMAGE_SIZE_CM.1)),
    ])
}

/// A point of the chromaticity diagram as pairs: each coordinate has the
/// ten bits of the EDID, as a 16.16 number.
fn point([x, y]: [f64; 2]) -> [(&'static str, Value); 2] {
    let coordinate = |v| Value::Int(i64::from(edid::coordinate(v)) << 6);
    [("X", coordinate(x)), ("Y", coordinate(y))]
}

/// `DisplayAttributes`: what the EDID of the display of ours says of it
/// (`afk/edid.rs`): the product, the primaries and the white point, the
/// size of the image and its aspect ratio, the native format, and what the
/// display does not support.
pub fn display_attributes() -> Value {
    let native = preferred();
    let (width, height) = IMAGE_SIZE_CM;
    let gamma = (i64::from(edid::GAMMA) << 16) / 100;
    let white = || {
        Value::dict(
            point(edid::WHITE)
                .into_iter()
                .chain([("Gamma", Value::Int(gamma))]),
        )
    };
    Value::dict([
        (
            "ProductAttributes",
            Value::dict([
                ("ManufacturerID", Value::String(edid::VENDOR.into())),
                ("LegacyManufacturerID", Value::Int(edid::vendor().into())),
                ("ProductID", Value::Int(edid::PRODUCT.into())),
                ("ProductName", Value::String(edid::MONITOR_NAME.into())),
                ("SerialNumber", Value::Int(edid::SERIAL.into())),
                ("WeekOfManufacture", Value::Int(edid::WEEK.into())),
                ("YearOfManufacture", Value::Int(edid::YEAR.into())),
            ]),
        ),
        (
            "Chromaticity",
            Value::dict([
                ("Red", Value::dict(point(edid::RED))),
                ("Green", Value::dict(point(edid::GREEN))),
                ("Blue", Value::dict(point(edid::BLUE))),
            ]),
        ),
        ("DefaultWhitePoint", white()),
        ("WhitePoints", Value::Array(vec![white()])),
        ("DefaultColorSpaceIsSRGB", Value::Bool(true)),
        ("MaxHorizontalImageSize", Value::Int(width)),
        ("MaxVerticalImageSize", Value::Int(height)),
        ("AspectRatio", Value::Int(aspect_ratio(width, height))),
        (
            "PreciseAspectRatio",
            Value::Int(precise_ratio(width, height)),
        ),
        (
            "NativeFormatHorizontalPixels",
            Value::Int(native.horizontal.active.into()),
        ),
        (
            "NativeFormatVerticalPixels",
            Value::Int(native.vertical.active.into()),
        ),
        ("ContinuousFrequencySupport", Value::String("None".into())),
        ("HasHDMILegacyEDID", Value::Bool(false)),
        ("SupportsActiveOff", Value::Bool(false)),
        ("SupportsStandby", Value::Bool(false)),
        ("SupportsSuspend", Value::Bool(false)),
        ("SupportsBT2020RGB", Value::Int(0)),
        ("SupportsBT2020YCC", Value::Int(0)),
        ("SupportsBT2020cYCC", Value::Int(0)),
    ])
}
