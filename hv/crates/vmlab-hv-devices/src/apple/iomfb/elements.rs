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
use super::{Axis, COLOR_MODE, Mode};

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
    Value::dict([
        ("ID", Value::Int(mode.id.into())),
        ("IsVirtual", Value::Bool(false)),
        ("IsPreferred", Value::Bool(mode.preferred)),
        ("Score", Value::Int(mode.score)),
        (
            "HorizontalAttributes",
            axis_value(&mode.horizontal, line_rate(mode), positive),
        ),
        (
            "VerticalAttributes",
            axis_value(&mode.vertical, refresh_rate(mode), positive),
        ),
        ("ColorModes", Value::Array(vec![color_element()])),
    ])
}

/// The one colour mode of the display: RGB of 8 bits, SDR gamma, "Default
/// RGB", full range.
fn color_element() -> Value {
    Value::dict([
        ("ID", Value::Int(COLOR_MODE.into())),
        ("IsVirtual", Value::Bool(false)),
        ("Score", Value::Int(100)),
        ("Depth", Value::Int(8)),
        ("PixelEncoding", Value::Int(0)),
        ("EOTF", Value::Int(0)),
        ("Colorimetry", Value::Int(16)),
        ("DynamicRange", Value::Int(0)),
    ])
}

/// `DisplayAttributes`: the size of the image.
pub fn display_attributes() -> Value {
    Value::dict([
        ("MaxHorizontalImageSize", Value::Int(IMAGE_SIZE_CM.0)),
        ("MaxVerticalImageSize", Value::Int(IMAGE_SIZE_CM.1)),
    ])
}
