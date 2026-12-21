//! Number formatting compatible with the reference engine (.NET invariant
//! culture, round-trip `R` format).
//!
//! The thresholds were measured against Scriban 7.6.1 running on .NET 10
//! (see `tools/scriban-oracle`):
//!
//! * `double`: shortest round-trip digits; plain notation when the decimal
//!   exponent is in `-5 < e < 17`, otherwise `d.dddE+XX` (at least two
//!   exponent digits, explicit sign).
//! * `float`: same with a plain range of `-5 < e < 9`.
//! * `NaN`, `Infinity`, `-Infinity`, and `-0` for negative zero.

use core::fmt::{self, Write as _};

/// Fixed-capacity UTF-8 writer over a stack byte buffer (zero allocations).
struct StackBuf<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> StackBuf<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    fn push_byte(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        let take = bytes.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or_default()
    }

    fn into_str(self) -> &'a str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or_default()
    }
}

impl fmt::Write for StackBuf<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_bytes(s.as_bytes());
        Ok(())
    }
}

/// Formats a `f64` like .NET `double.ToString("R", InvariantCulture)` into
/// a caller-supplied stack buffer (zero heap allocations).
pub fn write_f64(value: f64, buf: &mut [u8; 32]) -> &str {
    if value.is_nan() {
        return "NaN";
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" };
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" };
    }
    let mut raw = [0u8; 32];
    let mut w = StackBuf::new(&mut raw);
    let _ = write!(w, "{value:e}");
    format_shortest(w.as_str(), 17, buf)
}

/// Formats a `f32` like .NET `float.ToString("R", InvariantCulture)` into
/// a caller-supplied stack buffer (zero heap allocations).
pub fn write_f32(value: f32, buf: &mut [u8; 32]) -> &str {
    if value.is_nan() {
        return "NaN";
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" };
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" };
    }
    let mut raw = [0u8; 32];
    let mut w = StackBuf::new(&mut raw);
    let _ = write!(w, "{value:e}");
    format_shortest(w.as_str(), 9, buf)
}

/// Formats a `f64` like .NET `double.ToString("R", InvariantCulture)`.
pub fn format_f64(value: f64) -> String {
    let mut buf = [0u8; 32];
    write_f64(value, &mut buf).to_string()
}

/// Formats a `f32` like .NET `float.ToString("R", InvariantCulture)`.
pub fn format_f32(value: f32) -> String {
    let mut buf = [0u8; 32];
    write_f32(value, &mut buf).to_string()
}

/// Converts Rust's shortest `LowerExp` output (`-1.2345e17`) to the .NET
/// layout in `out`. `sci_threshold` is the exponent from which scientific
/// notation is used.
fn format_shortest<'a>(exp_repr: &str, sci_threshold: i32, out_buf: &'a mut [u8; 32]) -> &'a str {
    let (negative, body) = match exp_repr.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, exp_repr),
    };
    let (mantissa, exponent) = body.split_once('e').unwrap_or((body, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let mut digit_buf = [0u8; 24];
    let mut digit_len = 0usize;
    for &b in mantissa.as_bytes() {
        if b.is_ascii_digit() && digit_len < digit_buf.len() {
            digit_buf[digit_len] = b;
            digit_len += 1;
        }
    }
    while digit_len > 0 && digit_buf[digit_len - 1] == b'0' {
        digit_len -= 1;
    }
    let digits: &[u8] = if digit_len == 0 { b"0" } else { &digit_buf[..digit_len] };

    let mut out = StackBuf::new(out_buf);
    if negative {
        out.push_byte(b'-');
    }
    if exponent >= sci_threshold || exponent < -4 {
        out.push_byte(digits[0]);
        if digits.len() > 1 {
            out.push_byte(b'.');
            out.push_bytes(&digits[1..]);
        }
        out.push_byte(b'E');
        out.push_byte(if exponent < 0 { b'-' } else { b'+' });
        let abs = exponent.unsigned_abs();
        if abs < 10 {
            out.push_byte(b'0');
        }
        let _ = write!(out, "{abs}");
    } else if exponent < 0 {
        out.push_bytes(b"0.");
        for _ in 0..(-exponent - 1) {
            out.push_byte(b'0');
        }
        out.push_bytes(digits);
    } else {
        let int_len = exponent as usize + 1;
        if digits.len() <= int_len {
            out.push_bytes(digits);
            for _ in digits.len()..int_len {
                out.push_byte(b'0');
            }
        } else {
            out.push_bytes(&digits[..int_len]);
            out.push_byte(b'.');
            out.push_bytes(&digits[int_len..]);
        }
    }
    out.into_str()
}

/// Appends `.0` to a formatted float that has neither a decimal point nor an
/// exponent (used when printing literals back as source).
pub fn append_decimal_point(text: String) -> String {
    if text.contains(['e', 'E', '.']) || text == "NaN" || text.contains("Infinity") { text } else { text + ".0" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_match_reference() {
        assert_eq!(format_f64(1.5e16), "15000000000000000");
        assert_eq!(format_f64(123456789012345678.0), "1.2345678901234568E+17");
        assert_eq!(format_f64(9.999e16), "99990000000000000");
        assert_eq!(format_f64(0.0001), "0.0001");
        assert_eq!(format_f64(0.00012345), "0.00012345");
        assert_eq!(format_f64(0.00001), "1E-05");
        assert_eq!(format_f64(1.0 / 3.0), "0.3333333333333333");
        assert_eq!(format_f64(9.999999999999999e300), "9.999999999999999E+300");
        assert_eq!(format_f64(-0.0), "-0");
        assert_eq!(format_f64(2.5e-10), "2.5E-10");
        assert_eq!(format_f64(1.5), "1.5");
        assert_eq!(format_f64(100.0), "100");
        assert_eq!(format_f64(f64::NAN), "NaN");
        assert_eq!(format_f64(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(format_f64(f64::MIN_POSITIVE), "2.2250738585072014E-308");
        assert_eq!(format_f64(f64::MAX), "1.7976931348623157E+308");
    }

    #[test]
    fn floats_match_reference() {
        assert_eq!(format_f32(1.5f32), "1.5");
        assert_eq!(format_f32(1e9f32), "1E+09");
        assert_eq!(format_f32(1e8f32), "100000000");
        assert_eq!(format_f32(0.0001f32), "0.0001");
        assert_eq!(format_f32(0.00001f32), "1E-05");
        assert_eq!(format_f32(-0.0f32), "-0");
    }
}
