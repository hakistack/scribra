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

/// Formats a `f64` like .NET `double.ToString("R", InvariantCulture)`.
pub fn format_f64(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_string();
    }
    format_shortest(&format!("{value:e}"), 17)
}

/// Formats a `f32` like .NET `float.ToString("R", InvariantCulture)`.
pub fn format_f32(value: f32) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_string();
    }
    format_shortest(&format!("{value:e}"), 9)
}

/// Converts Rust's shortest `LowerExp` output (`-1.2345e17`) to the .NET
/// layout. `sci_threshold` is the exponent from which scientific notation is
/// used.
fn format_shortest(exp_repr: &str, sci_threshold: i32) -> String {
    let (negative, body) = match exp_repr.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, exp_repr),
    };
    let (mantissa, exponent) = body.split_once('e').unwrap_or((body, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };

    let mut out = String::with_capacity(digits.len() + 8);
    if negative {
        out.push('-');
    }
    if exponent >= sci_threshold || exponent < -4 {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('E');
        out.push(if exponent < 0 { '-' } else { '+' });
        let abs = exponent.unsigned_abs();
        if abs < 10 {
            out.push('0');
        }
        out.push_str(&abs.to_string());
    } else if exponent < 0 {
        out.push_str("0.");
        for _ in 0..(-exponent - 1) {
            out.push('0');
        }
        out.push_str(digits);
    } else {
        let int_len = exponent as usize + 1;
        if digits.len() <= int_len {
            out.push_str(digits);
            for _ in digits.len()..int_len {
                out.push('0');
            }
        } else {
            out.push_str(&digits[..int_len]);
            out.push('.');
            out.push_str(&digits[int_len..]);
        }
    }
    out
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
    }

    #[test]
    fn floats_match_reference() {
        assert_eq!(format_f32(1e15), "1E+15");
        assert_eq!(format_f32(100000000.0), "100000000");
        assert_eq!(format_f32(1000000000.0), "1E+09");
        assert_eq!(format_f32(0.0001), "0.0001");
        assert_eq!(format_f32(0.00001), "1E-05");
        assert_eq!(format_f32(123456789.0), "123456790");
    }
}
