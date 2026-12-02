//! A rate per second as vmlab reads it: the `ByteRate` of the host
//! config's `oci_upload_limit` and the `--limit` of `vmlab template push`,
//! counted in bytes per second once read.

/// The units a limit is written in, as on the `oci_upload_limit` field: bits
/// per second in SI steps, bytes per second in binary and SI steps. A bare
/// number is bits per second.
const UNITS: &[(&str, f64)] = &[
    ("bit", 1.0),
    ("kbit", 1e3),
    ("Mbit", 1e6),
    ("Gbit", 1e9),
    ("B", 8.0),
    ("KiB", 8.0 * 1024.0),
    ("MiB", 8.0 * 1024.0 * 1024.0),
    ("GiB", 8.0 * 1024.0 * 1024.0 * 1024.0),
    ("kB", 8e3),
    ("MB", 8e6),
    ("GB", 8e9),
];

/// Bits per second to the bytes per second the bucket counts, refusing a
/// rate under one byte per second.
pub fn bytes_per_second(bits: u64) -> Result<u64, String> {
    let bytes = bits / 8;
    if bytes == 0 {
        return Err("an upload limit must be at least 8bit (one byte per second)".into());
    }
    Ok(bytes)
}

/// `--limit`: `50Mbit`, `6MiB`, `50Mbit/s`, or a bare number of bits per
/// second; the answer is bytes per second.
pub fn parse(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let t = t.strip_suffix("/s").unwrap_or(t);
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(t.len());
    let (number, unit) = t.split_at(split);
    let magnitude: f64 = number.replace('_', "").parse().map_err(|_| {
        format!("`{text}` is not a rate: write a number and a unit, such as `50Mbit` or `6MiB`")
    })?;
    let factor = if unit.is_empty() {
        1.0
    } else {
        UNITS
            .iter()
            .find(|(name, _)| *name == unit)
            .map(|(_, f)| *f)
            .ok_or_else(|| {
                let names: Vec<_> = UNITS.iter().map(|(n, _)| *n).collect();
                format!(
                    "`{text}`: unknown unit `{unit}`; use one of {}",
                    names.join(", ")
                )
            })?
    };
    let bits = magnitude * factor;
    if !bits.is_finite() || bits >= u64::MAX as f64 {
        return Err(format!("`{text}` is too large a rate"));
    }
    bytes_per_second(bits as u64)
}

/// A rate for a person: `50 Mbit/s`.
pub fn describe(bytes_per_second: u64) -> String {
    let bits = bytes_per_second as f64 * 8.0;
    let (value, unit) = if bits >= 1e9 {
        (bits / 1e9, "Gbit/s")
    } else if bits >= 1e6 {
        (bits / 1e6, "Mbit/s")
    } else if bits >= 1e3 {
        (bits / 1e3, "kbit/s")
    } else {
        (bits, "bit/s")
    };
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_units_of_the_field_parse_to_bytes_per_second() {
        assert_eq!(parse("50Mbit"), Ok(6_250_000));
        assert_eq!(parse("50Mbit/s"), Ok(6_250_000));
        assert_eq!(parse("20Mbit"), Ok(2_500_000));
        assert_eq!(parse("2MiB"), Ok(2 * 1024 * 1024));
        assert_eq!(parse("2MiB/s"), Ok(2 * 1024 * 1024));
        assert_eq!(parse("1.5MB"), Ok(1_500_000));
        assert_eq!(parse("800kbit"), Ok(100_000));
        assert_eq!(parse("8000"), Ok(1000));
        assert!(parse("4bit").is_err(), "under a byte per second");
        assert!(parse("0").is_err());
        assert!(parse("50km").unwrap_err().contains("unknown unit"));
        assert!(parse("fast").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn a_rate_is_described_in_bits() {
        assert_eq!(describe(6_250_000), "50 Mbit/s");
        assert_eq!(describe(2_500_000), "20 Mbit/s");
        assert_eq!(describe(125), "1 kbit/s");
        assert_eq!(describe(2 * 1024 * 1024), "16.78 Mbit/s");
    }
}
