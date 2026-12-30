//! Fixed-capacity UTF-8 formatting for wire frames and display labels.
//!
//! Storage is inline. Formatting never allocates, truncates, or silently drops
//! text: callers receive [`core::fmt::Error`] when the supplied capacity is full.
//! A failed individual `write_str` leaves the previous bytes intact. A larger
//! formatting operation can have written earlier fragments before it fails.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// A bounded fixed-point display value for measurements and labels.
///
/// Honors the `+` sign flag and zero through seven fractional places (zero by
/// default). Rounds ties to even. Returns [`fmt::Error`] if precision exceeds
/// seven places or the rounded magnitude scaled by that precision exceeds `u64`.
pub struct FixedDecimal(pub f64);

impl fmt::Display for FixedDecimal {
    #[inline(never)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let places = f.precision().unwrap_or(0);
        let scale = *[
            1_u64, 10, 100, 1_000, 10_000, 100_000, 1_000_000, 10_000_000,
        ]
        .get(places)
        .ok_or(fmt::Error)?;
        let bits = self.0.to_bits();
        let negative = bits >> 63 != 0;
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        let fraction = bits & ((1_u64 << 52) - 1);
        if exponent == 0x7ff && fraction != 0 {
            return f.write_str("NaN");
        }
        let sign = if negative {
            "-"
        } else if f.sign_plus() {
            "+"
        } else {
            ""
        };
        if exponent == 0x7ff {
            return write!(f, "{sign}inf");
        }
        // Scale the binary significand exactly before rounding. Multiplying a
        // float by the scale could round to an apparent tie before conversion.
        let significand = if exponent == 0 {
            fraction
        } else {
            fraction | (1_u64 << 52)
        };
        let scaled = u128::from(significand) * u128::from(scale);
        let shift = 1075 - exponent.max(1);
        let rounded = match shift {
            128.. => 0,
            1..=127 => {
                let half = 1_u128 << (shift - 1);
                let whole = scaled >> shift;
                let fraction = scaled & ((half << 1) - 1);
                whole + u128::from(fraction > half || (fraction == half && whole & 1 != 0))
            }
            _ => {
                let left = (-shift) as u32;
                if left >= 64 || scaled > u128::from(u64::MAX >> left) {
                    return Err(fmt::Error);
                }
                scaled << left
            }
        };
        let magnitude = u64::try_from(rounded).map_err(|_| fmt::Error)?;
        let whole = magnitude / scale;
        if places == 0 {
            write!(f, "{sign}{whole}")
        } else {
            let fraction = magnitude % scale;
            write!(f, "{sign}{whole}.{fraction:0places$}")
        }
    }
}

/// An inline UTF-8 buffer whose capacity is expressed in bytes.
pub struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    /// Construct an empty buffer without allocating.
    pub const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    /// Return the initialized, formatted bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Write for Text<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        append(&mut self.bytes, &mut self.len, text)
    }

    fn write_char(&mut self, value: char) -> fmt::Result {
        if value.is_ascii() {
            *self.bytes.get_mut(self.len).ok_or(fmt::Error)? = value as u8;
            self.len += 1;
            return Ok(());
        }
        append_char(&mut self.bytes, &mut self.len, value)
    }
}

// Keep direct string writes specialized to the buffer capacity. UTF-8 encoding
// is independent of that capacity and can share one compiled implementation.
#[inline(always)]
fn append(bytes: &mut [u8], len: &mut usize, text: &str) -> fmt::Result {
    let end = len.checked_add(text.len()).ok_or(fmt::Error)?;
    bytes
        .get_mut(*len..end)
        .ok_or(fmt::Error)?
        .copy_from_slice(text.as_bytes());
    *len = end;
    Ok(())
}

#[inline(never)]
fn append_char(bytes: &mut [u8], len: &mut usize, value: char) -> fmt::Result {
    append(bytes, len, value.encode_utf8(&mut [0; 4]))
}

impl<const N: usize> AsRef<[u8]> for Text<N> {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write;

    #[test]
    fn fixed_decimal_matches_float_rounding_in_the_supported_range() {
        for value in [
            -180.12345675,
            -2.5,
            -1.125,
            -0.0,
            f64::MIN_POSITIVE,
            0.05,
            1.125,
            2.5,
            9.99999995,
            180.0,
            f64::INFINITY,
            f64::NAN,
        ] {
            for places in 0..=7 {
                let mut formatted = Text::<40>::new();
                let mut reference = Text::<40>::new();
                write!(formatted, "{:+.places$}", FixedDecimal(value)).unwrap();
                write!(reference, "{value:+.places$}").unwrap();
                assert_eq!(formatted.bytes(), reference.bytes());
            }
        }
        let mut formatted = Text::<40>::new();
        assert!(write!(formatted, "{:.8}", FixedDecimal(0.0)).is_err());
        assert!(write!(formatted, "{:.7}", FixedDecimal(f64::MAX)).is_err());
    }

    #[test]
    fn overflow_preserves_completed_fragments_and_buffer_remains_usable() {
        let mut text = Text::<4>::new();
        text.write_str("ab").unwrap();
        assert!(text.write_str("cde").is_err());
        assert_eq!(text.bytes(), b"ab");
        write!(text, "{}", 12).unwrap();
        assert_eq!(text.as_ref(), b"ab12");
    }

    #[test]
    fn capacity_counts_utf8_bytes_and_never_splits_a_codepoint() {
        let mut text = Text::<3>::new();
        text.write_str("é").unwrap();
        assert!(text.write_str("é").is_err());
        assert_eq!(text.bytes(), "é".as_bytes());
        text.write_char('!').unwrap();
        assert_eq!(text.bytes(), "é!".as_bytes());
        let mut text = Text::<5>::new();
        text.write_char('💡').unwrap();
        assert!(text.write_char('é').is_err());
        text.write_char('!').unwrap();
        assert_eq!(text.bytes(), "💡!".as_bytes());
    }

    #[test]
    fn zero_capacity_accepts_only_empty_writes() {
        let mut text = Text::<0>::default();
        text.write_str("").unwrap();
        assert!(text.write_char('x').is_err());
        assert!(text.bytes().is_empty());
    }
}
