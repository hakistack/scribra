//! .NET numeric format strings (`IFormattable.ToString(format, culture)`):
//! standard formats `C D E F G N P R X B` with precision, and custom
//! formats (`0 # . , % ‰ E0 ; \ 'literal'`).
//!
//! Rounding follows .NET Core 3.0+: binary floating point values are
//! formatted from their exact value with round-half-to-even at the cut
//! (IEEE), decimals and integers round half away from zero.

use num_bigint::BigInt;
use rust_decimal::{Decimal, RoundingStrategy};
use scribra_runtime::Value;
use scribra_syntax::numfmt::{format_f32, format_f64};

use crate::culture::Culture;

/// A number to format.
#[derive(Clone, Debug)]
pub(crate) enum Num {
    /// An integer with its .NET width (32, 64, or 0 for `BigInteger`).
    Int(BigInt, u32),
    Double(f64),
    Float(f32),
    Decimal(Decimal),
    /// A finite `f64` times `10^shift` (`shift > 0`), exactly: what a
    /// percent or per-mille scaling gives when the product overflows `f64`
    /// (.NET scales its decimal digits, so `1e308` with `%` stays finite).
    Scaled(f64, i32),
}

impl Num {
    pub(crate) fn from_value(value: &Value) -> Option<Num> {
        Some(match value {
            Value::Int(i) => Num::Int(BigInt::from(*i), if i32::try_from(*i).is_ok() { 32 } else { 64 }),
            Value::BigInt(b) => Num::Int((**b).clone(), 0),
            Value::Double(d) => Num::Double(*d),
            Value::Float(f) => Num::Float(*f),
            Value::Decimal(d) => Num::Decimal(*d),
            _ => return None,
        })
    }

    fn is_float(&self) -> bool {
        matches!(self, Num::Double(_) | Num::Float(_) | Num::Scaled(..))
    }

    fn as_f64(&self) -> f64 {
        match self {
            Num::Double(d) => *d,
            Num::Float(f) => f64::from(*f),
            Num::Int(i, _) => i.to_string().parse().unwrap_or(0.0),
            Num::Decimal(d) => d.to_string().parse().unwrap_or(0.0),
            Num::Scaled(d, shift) => d * 10f64.powi(*shift),
        }
    }

    fn negative(&self) -> bool {
        match self {
            Num::Int(i, _) => i.sign() == num_bigint::Sign::Minus,
            Num::Double(d) => d.is_sign_negative() && !d.is_nan(),
            Num::Float(f) => f.is_sign_negative() && !f.is_nan(),
            Num::Decimal(d) => d.is_sign_negative() && !d.is_zero(),
            Num::Scaled(d, _) => d.is_sign_negative(),
        }
    }

    fn special(&self) -> Option<&'static str> {
        let f = match self {
            Num::Double(d) => *d,
            Num::Float(f) => f64::from(*f),
            _ => return None,
        };
        if f.is_nan() {
            Some("NaN")
        } else if f.is_infinite() {
            Some(if f > 0.0 { "Infinity" } else { "-Infinity" })
        } else {
            None
        }
    }

    /// Multiplies by `10^shift` (exactly for integers and decimals).
    fn scale10(&self, shift: i32) -> Num {
        if shift == 0 {
            return self.clone();
        }
        // a float product that overflows keeps its exact digits instead
        let float = |base: f64| {
            let product = base * 10f64.powi(shift);
            if shift > 0 && base.is_finite() && !product.is_finite() {
                Num::Scaled(base, shift)
            } else {
                Num::Double(product)
            }
        };
        match self {
            Num::Int(i, w) if shift > 0 => Num::Int(i * BigInt::from(10).pow(shift as u32), *w),
            Num::Decimal(d) => {
                let factor = Decimal::from(10i64.pow(shift.unsigned_abs().min(18)));
                let scaled = if shift > 0 { d.checked_mul(factor) } else { d.checked_div(factor) };
                scaled.map_or_else(|| float(self.as_f64()), Num::Decimal)
            }
            Num::Float(f) => float(f64::from(*f)),
            Num::Scaled(d, s) if shift > 0 => Num::Scaled(*d, s.saturating_add(shift)),
            _ => float(self.as_f64()),
        }
    }

    /// Absolute value rounded to `decimals` fraction digits:
    /// (integer digits, fraction digits).
    fn fixed(&self, decimals: usize) -> (String, String) {
        match self {
            Num::Int(i, _) => (i.magnitude().to_string(), "0".repeat(decimals)),
            Num::Double(d) => split_fixed(&format!("{:.*}", decimals, d.abs())),
            Num::Float(f) => split_fixed(&format!("{:.*}", decimals, f.abs())),
            Num::Scaled(d, shift) => {
                // round at `decimals + shift` digits, then move the point right
                let shift = shift.unsigned_abs() as usize;
                let (int, frac) = split_fixed(&format!("{:.*}", decimals + shift, d.abs()));
                let (moved, rest) = frac.split_at(shift.min(frac.len()));
                let int = format!("{}{moved}", int.trim_start_matches('0'));
                (if int.is_empty() { "0".to_string() } else { int }, rest.to_string())
            }
            Num::Decimal(d) => {
                let rounded =
                    d.abs().round_dp_with_strategy(decimals.min(28) as u32, RoundingStrategy::MidpointAwayFromZero);
                let (int, frac) = split_fixed(&rounded.to_string());
                let mut frac = frac;
                while frac.len() < decimals {
                    frac.push('0');
                }
                (int, frac)
            }
        }
    }

    /// Absolute value rounded to `significant` digits: (digits, exponent)
    /// with value ≈ d.ddd × 10^exponent.
    fn scientific(&self, significant: usize) -> (String, i32) {
        let significant = significant.max(1);
        match self {
            Num::Double(d) => split_sci(&format!("{:.*e}", significant - 1, d.abs())),
            Num::Float(f) => split_sci(&format!("{:.*e}", significant - 1, f.abs())),
            Num::Scaled(d, shift) => {
                let (digits, exponent) = split_sci(&format!("{:.*e}", significant - 1, d.abs()));
                if digits.bytes().all(|b| b == b'0') { (digits, 0) } else { (digits, exponent + shift) }
            }
            Num::Int(i, _) => round_digits(&i.magnitude().to_string(), 0, significant),
            Num::Decimal(d) => {
                let mantissa = d.mantissa().unsigned_abs().to_string();
                round_digits(&mantissa, d.scale() as i32, significant)
            }
        }
    }
}

/// Left-pads an ASCII digit string with zeros to `width` characters, in one
/// allocation (inserting one zero at a time would be quadratic).
fn pad_zeros(digits: &mut String, width: usize) {
    if digits.len() < width {
        let mut padded = String::with_capacity(width);
        padded.extend(std::iter::repeat_n('0', width - digits.len()));
        padded.push_str(digits);
        *digits = padded;
    }
}

fn trim_zeros(digits: &str) -> String {
    let t = digits.trim_end_matches('0');
    if t.is_empty() { "0".to_string() } else { t.to_string() }
}

fn split_fixed(text: &str) -> (String, String) {
    match text.split_once('.') {
        Some((i, f)) => (i.to_string(), f.to_string()),
        None => (text.to_string(), String::new()),
    }
}

fn split_sci(text: &str) -> (String, i32) {
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exponent = exponent.parse().unwrap_or(0);
    if digits.chars().all(|c| c == '0') {
        return (digits, 0);
    }
    (digits, exponent)
}

/// The value `d.ddd × 10^exponent` (from [`Num::scientific`]) rounded half
/// away from zero to `decimals` fraction digits: (integer digits, fraction
/// digits), like [`Num::fixed`].
fn fixed_from_digits(digits: &str, exponent: i32, decimals: usize) -> (String, String) {
    let bytes = digits.as_bytes();
    // digits before the decimal point; zero or negative below 1
    let mut point = i64::from(exponent) + 1;
    let keep = point + decimals as i64;
    // the kept digits are bytes[..kept]; rounding up adds one at index
    // `bump` (trailing nines become zeros), or prepends a 1 when every kept
    // digit is a nine
    let kept = usize::try_from(keep.max(0)).unwrap_or(0).min(bytes.len());
    let round_up = keep >= 0 && kept < bytes.len() && bytes[kept] >= b'5';
    let mut bump = None;
    let mut carry_out = false;
    if round_up {
        bump = bytes[..kept].iter().rposition(|&b| b != b'9');
        if bump.is_none() {
            carry_out = true;
            point += 1;
        }
    }
    let digit = |index: i64| -> char {
        let Ok(i) = usize::try_from(index) else { return '0' };
        if carry_out {
            return if i == 0 { '1' } else { '0' };
        }
        if i >= kept {
            return '0';
        }
        match bump {
            Some(b) if i == b => char::from(bytes[i] + 1),
            Some(b) if i > b => '0',
            _ => char::from(bytes[i]),
        }
    };
    let int: String = if point <= 0 { "0".to_string() } else { (0..point).map(digit).collect() };
    let frac: String = (0..decimals as i64).map(|k| digit(point + k)).collect();
    (int, frac)
}

/// Rounds an integer digit string `digits × 10^-scale` to `significant`
/// digits, half away from zero.
fn round_digits(digits: &str, scale: i32, significant: usize) -> (String, i32) {
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return ("0".repeat(significant), 0);
    }
    let mut exponent = digits.len() as i32 - 1 - scale;
    let mut kept: Vec<u8> = digits.bytes().take(significant).collect();
    let round_up = digits.len() > significant && digits.as_bytes()[significant] >= b'5';
    while kept.len() < significant {
        kept.push(b'0');
    }
    if round_up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                kept.pop();
                exponent += 1;
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    (String::from_utf8(kept).unwrap_or_default(), exponent)
}

fn group(int_digits: &str, sep: &str) -> String {
    let len = int_digits.len();
    let mut out = String::with_capacity(len + len / 3 * sep.len());
    for (i, c) in int_digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(c);
    }
    out
}

fn join_fixed(int: &str, frac: &str, culture: &Culture, grouped: bool) -> String {
    let mut out = if grouped { group(int, culture.group_sep) } else { int.to_string() };
    if !frac.is_empty() {
        out.push_str(culture.decimal_sep);
        out.push_str(frac);
    }
    out
}

fn is_zero(int: &str, frac: &str) -> bool {
    int.chars().chain(frac.chars()).all(|c| c == '0')
}

/// Whether the minus sign is shown for a rounded result.
fn show_minus(num: &Num, zero: bool) -> bool {
    num.negative() && (!zero || num.is_float())
}

fn exponent_text(exponent: i32, min_digits: usize, always_sign: bool, upper: bool) -> String {
    let mut out = String::new();
    out.push(if upper { 'E' } else { 'e' });
    if exponent < 0 {
        out.push('-');
    } else if always_sign {
        out.push('+');
    }
    let abs = exponent.unsigned_abs().to_string();
    for _ in abs.len()..min_digits {
        out.push('0');
    }
    out.push_str(&abs);
    out
}

const INVALID: &str = "Format specifier was invalid.";

/// Formats a number with a .NET format string.
pub(crate) fn format(num: &Num, format: &str, culture: &Culture) -> Result<String, String> {
    let format = if format.is_empty() { "G" } else { format };
    let bytes = format.as_bytes();
    let standard = bytes[0].is_ascii_alphabetic() && bytes[1..].iter().all(u8::is_ascii_digit) && bytes.len() <= 10;
    if !standard {
        return Ok(custom(num, format, culture));
    }
    if let Some(special) = num.special() {
        return Ok(special.to_string());
    }
    let letter = bytes[0] as char;
    let precision: Option<usize> = if bytes.len() > 1 { format[1..].parse().ok() } else { None };
    let upper = letter.is_ascii_uppercase();
    let minus = "-";
    Ok(match letter.to_ascii_uppercase() {
        'C' => {
            let (int, frac) = num.fixed(precision.unwrap_or(2));
            let body = join_fixed(&int, &frac, culture, true);
            let negative = show_minus(num, is_zero(&int, &frac));
            currency(&body, negative, culture)
        }
        'D' => {
            let Num::Int(i, _) = num else { return Err(INVALID.to_string()) };
            let mut digits = i.magnitude().to_string();
            pad_zeros(&mut digits, precision.unwrap_or(0));
            if num.negative() { format!("{minus}{digits}") } else { digits }
        }
        'E' => {
            let p = precision.unwrap_or(6);
            let (digits, exponent) = num.scientific(p + 1);
            let mut out = String::new();
            if num.negative() && (num.is_float() || !digits.chars().all(|c| c == '0')) {
                out.push_str(minus);
            }
            out.push_str(&digits[..1]);
            if p > 0 {
                out.push_str(culture.decimal_sep);
                out.push_str(&digits[1..]);
            }
            out.push_str(&exponent_text(exponent, 3, true, upper));
            out
        }
        'F' | 'N' => {
            let (int, frac) = num.fixed(precision.unwrap_or(2));
            let body = join_fixed(&int, &frac, culture, letter.eq_ignore_ascii_case(&'N'));
            if show_minus(num, is_zero(&int, &frac)) { format!("{minus}{body}") } else { body }
        }
        'G' | 'R' => general(num, if letter.eq_ignore_ascii_case(&'R') { None } else { precision }, culture, upper),
        'P' => {
            let decimals = precision.unwrap_or(2);
            let (int, frac) = num.scale10(2).fixed(decimals);
            let body = join_fixed(&int, &frac, culture, true);
            let negative = show_minus(num, is_zero(&int, &frac));
            percent(&body, negative, culture)
        }
        'X' => {
            let Num::Int(i, width) = num else { return Err(INVALID.to_string()) };
            let mut digits = if i.sign() == num_bigint::Sign::Minus {
                let modulus: BigInt = BigInt::from(1) << if *width == 32 { 32 } else { 64 };
                format!("{:x}", modulus + i)
            } else {
                format!("{:x}", i)
            };
            if upper {
                digits = digits.to_uppercase();
            }
            pad_zeros(&mut digits, precision.unwrap_or(0));
            digits
        }
        'B' => {
            let Num::Int(i, width) = num else { return Err(INVALID.to_string()) };
            let mut digits = if i.sign() == num_bigint::Sign::Minus {
                let modulus: BigInt = BigInt::from(1) << if *width == 32 { 32 } else { 64 };
                (modulus + i).to_str_radix(2)
            } else {
                i.to_str_radix(2)
            };
            pad_zeros(&mut digits, precision.unwrap_or(0));
            digits
        }
        _ => return Err(INVALID.to_string()),
    })
}

fn general(num: &Num, precision: Option<usize>, culture: &Culture, upper: bool) -> String {
    let localize = |s: String| if culture.decimal_sep == "." { s } else { s.replace('.', culture.decimal_sep) };
    let precision = precision.filter(|p| *p > 0);
    let Some(p) = precision else {
        return match num {
            Num::Double(d) => localize(format_f64(*d)),
            Num::Float(f) => localize(format_f32(*f)),
            Num::Int(i, _) => i.to_string(),
            Num::Decimal(d) => localize(d.to_string()),
            Num::Scaled(..) => {
                let (digits, exponent) = num.scientific(17);
                localize(format!("{}E+{exponent}", trim_zeros(&digits)))
            }
        };
    };
    let (digits, exponent) = num.scientific(p);
    let digits = trim_zeros(&digits);
    let mut out = String::new();
    if num.negative() && digits != "0" {
        out.push('-');
    }
    if exponent > -5 && exponent < p as i32 {
        if exponent < 0 {
            out.push('0');
            out.push_str(culture.decimal_sep);
            for _ in 0..(-exponent - 1) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let int_len = exponent as usize + 1;
            if digits.len() <= int_len {
                out.push_str(&digits);
                for _ in digits.len()..int_len {
                    out.push('0');
                }
            } else {
                out.push_str(&digits[..int_len]);
                out.push_str(culture.decimal_sep);
                out.push_str(&digits[int_len..]);
            }
        }
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push_str(culture.decimal_sep);
            out.push_str(&digits[1..]);
        }
        out.push_str(&exponent_text(exponent, 2, true, upper));
    }
    out
}

fn currency(body: &str, negative: bool, culture: &Culture) -> String {
    let s = culture.currency_symbol;
    let sp = culture.symbol_space;
    if negative {
        match culture.currency_negative {
            0 => format!("({s}{body})"),
            1 => format!("-{s}{body}"),
            5 => format!("-{body}{s}"),
            8 => format!("-{body}{sp}{s}"),
            _ => format!("-{s}{body}"),
        }
    } else {
        match culture.currency_positive {
            0 => format!("{s}{body}"),
            1 => format!("{body}{s}"),
            2 => format!("{s}{sp}{body}"),
            _ => format!("{body}{sp}{s}"),
        }
    }
}

fn percent(body: &str, negative: bool, culture: &Culture) -> String {
    let sp = culture.symbol_space;
    match (negative, if negative { culture.percent_negative } else { culture.percent_positive }) {
        (false, 0) => format!("{body}{sp}%"),
        (false, _) => format!("{body}%"),
        (true, 0) => format!("-{body}{sp}%"),
        (true, _) => format!("-{body}%"),
    }
}

// ----------------------------------------------------------------------
// Custom formats
// ----------------------------------------------------------------------

#[derive(Debug)]
enum Part {
    Literal(String),
    Digit(bool), // true for '0'
    Point,
    Exponent { upper: bool, always_sign: bool, min_digits: usize },
}

fn split_sections(format: &str) -> Vec<String> {
    let mut sections = vec![String::new()];
    let mut chars = format.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        let current = sections.last_mut().expect("at least one section");
        match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                current.push(c);
            }
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                current.push(c);
            }
            (None, '\\') => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            (None, ';') => sections.push(String::new()),
            (None, c) => current.push(c),
        }
    }
    sections
}

fn custom(num: &Num, format: &str, culture: &Culture) -> String {
    if let Some(special) = num.special() {
        return special.to_string();
    }
    let sections = split_sections(format);
    let negative = num.negative();
    let zero_value = match num {
        Num::Int(i, _) => i.sign() == num_bigint::Sign::NoSign,
        Num::Double(d) => *d == 0.0,
        Num::Float(f) => *f == 0.0,
        Num::Decimal(d) => d.is_zero(),
        Num::Scaled(d, _) => *d == 0.0,
    };
    let (section, explicit_negative) = if zero_value && sections.len() >= 3 && !sections[2].is_empty() {
        (sections[2].as_str(), true)
    } else if negative && sections.len() >= 2 && !sections[1].is_empty() {
        (sections[1].as_str(), true)
    } else {
        (sections[0].as_str(), false)
    };
    let (text, is_zero_result) = custom_section(num, section, culture);
    if negative && !explicit_negative && !(is_zero_result && !num.is_float()) { format!("-{text}") } else { text }
}

/// Formats the absolute value with one section; returns the text and
/// whether the rounded value is zero.
fn custom_section(num: &Num, section: &str, culture: &Culture) -> (String, bool) {
    let mut parts = Vec::new();
    let mut chars = section.chars().peekable();
    let mut scale_shift: i32 = 0;
    let mut grouping = false;
    let mut seen_point = false;
    let mut seen_digit = false;
    let mut pending_commas = 0;
    let mut literal = String::new();
    let flush = |literal: &mut String, parts: &mut Vec<Part>| {
        if !literal.is_empty() {
            parts.push(Part::Literal(std::mem::take(literal)));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '0' | '#' => {
                if pending_commas > 0 {
                    if !seen_point && seen_digit {
                        grouping = true;
                    }
                    pending_commas = 0;
                }
                flush(&mut literal, &mut parts);
                parts.push(Part::Digit(c == '0'));
                seen_digit = true;
            }
            '.' => {
                if pending_commas > 0 {
                    scale_shift -= 3 * pending_commas;
                    pending_commas = 0;
                }
                if !seen_point {
                    flush(&mut literal, &mut parts);
                    parts.push(Part::Point);
                    seen_point = true;
                }
            }
            ',' => {
                if seen_digit && !seen_point {
                    pending_commas += 1;
                }
            }
            '%' => {
                scale_shift += 2;
                literal.push('%');
            }
            '\u{2030}' => {
                scale_shift += 3;
                literal.push('\u{2030}');
            }
            'E' | 'e' => {
                let mut lookahead = chars.clone();
                let always_sign = match lookahead.peek() {
                    Some('+') => {
                        lookahead.next();
                        true
                    }
                    Some('-') => {
                        lookahead.next();
                        false
                    }
                    _ => false,
                };
                let mut min_digits = 0;
                while lookahead.peek() == Some(&'0') {
                    lookahead.next();
                    min_digits += 1;
                }
                if min_digits > 0 {
                    chars = lookahead;
                    flush(&mut literal, &mut parts);
                    parts.push(Part::Exponent { upper: c == 'E', always_sign, min_digits });
                } else {
                    literal.push(c);
                }
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    literal.push(next);
                }
            }
            '\'' | '"' => {
                for next in chars.by_ref() {
                    if next == c {
                        break;
                    }
                    literal.push(next);
                }
            }
            other => literal.push(other),
        }
    }
    if pending_commas > 0 {
        scale_shift -= 3 * pending_commas;
    }
    flush(&mut literal, &mut parts);

    let point_index = parts.iter().position(|p| matches!(p, Part::Point));
    let exponent_index = parts.iter().position(|p| matches!(p, Part::Exponent { .. }));
    let int_end = point_index.or(exponent_index).unwrap_or(parts.len());
    let int_placeholders: Vec<bool> =
        parts[..int_end].iter().filter_map(|p| if let Part::Digit(z) = p { Some(*z) } else { None }).collect();
    let frac_end = exponent_index.unwrap_or(parts.len());
    let frac_placeholders: Vec<bool> = match point_index {
        Some(pi) if pi < frac_end => parts[pi + 1..frac_end]
            .iter()
            .filter_map(|p| if let Part::Digit(z) = p { Some(*z) } else { None })
            .collect(),
        _ => Vec::new(),
    };
    let max_frac = frac_placeholders.len();
    let min_frac = frac_placeholders.iter().rposition(|z| *z).map_or(0, |i| i + 1);
    let min_int = int_placeholders.iter().position(|z| *z).map_or(0, |i| int_placeholders.len() - i);

    let scaled = num.scale10(scale_shift);
    // .NET formats binary floats with custom formats from their first 15
    // significant digits (7 for `float`), then rounds again to the format
    let buffer = match &scaled {
        Num::Double(_) | Num::Scaled(..) => Some((scaled.scientific(15), 15)),
        Num::Float(_) => Some((scaled.scientific(7), 7)),
        Num::Int(..) | Num::Decimal(_) => None,
    };
    let (mut int_digits, mut frac_digits, exponent) = if exponent_index.is_some() {
        let int_count = int_placeholders.len().max(1);
        let significant = int_count + max_frac;
        let (mut digits, e) = match &buffer {
            Some(((digits, e), precision)) => round_digits(digits, *precision - 1 - e, significant),
            None => scaled.scientific(significant),
        };
        let exp = if digits.chars().all(|c| c == '0') { 0 } else { e - (int_count as i32 - 1) };
        while digits.len() < significant {
            digits.push('0');
        }
        (digits[..int_count].to_string(), digits[int_count..].to_string(), Some(exp))
    } else {
        let (i, f) = match &buffer {
            Some(((digits, e), _)) => fixed_from_digits(digits, *e, max_frac),
            None => scaled.fixed(max_frac),
        };
        (i, f, None)
    };
    let zero = is_zero(&int_digits, &frac_digits);
    // Integer digits: strip leading zeros, then pad to the minimum count.
    let trimmed = int_digits.trim_start_matches('0').to_string();
    int_digits = trimmed;
    pad_zeros(&mut int_digits, min_int);
    while frac_digits.len() > min_frac && frac_digits.ends_with('0') {
        frac_digits.pop();
    }

    let mut out = String::new();
    let total_int = int_placeholders.len();
    let mut int_seen = 0usize;
    let int_len = int_digits.len();
    let mut frac_iter = frac_digits.chars();
    let mut after_point = false;
    let digit_text = |index_from_left: usize| -> String {
        // index_from_left is the position among the int digits to emit.
        int_digits[index_from_left..index_from_left + 1].to_string()
    };
    let mut emitted_int = 0usize;
    for part in &parts {
        match part {
            Part::Literal(text) => out.push_str(text),
            Part::Digit(_) if !after_point => {
                // Placeholder `int_seen` (from the left) of `total_int`.
                let position_from_right = total_int - int_seen; // 1-based
                int_seen += 1;
                let start = if int_seen == 1 { 0 } else { int_len.saturating_sub(position_from_right) };
                let end = int_len.saturating_sub(position_from_right - 1);
                let start = start.max(emitted_int);
                for i in start..end {
                    out.push_str(&digit_text(i));
                    emitted_int = i + 1;
                    let remaining = int_len - emitted_int;
                    if grouping && remaining > 0 && remaining.is_multiple_of(3) {
                        out.push_str(culture.group_sep);
                    }
                }
            }
            Part::Digit(_) => {
                if let Some(d) = frac_iter.next() {
                    out.push(d);
                }
            }
            Part::Point => {
                after_point = true;
                if !frac_digits.is_empty() {
                    out.push_str(culture.decimal_sep);
                }
            }
            Part::Exponent { upper, always_sign, min_digits } => {
                out.push_str(&exponent_text(exponent.unwrap_or(0), *min_digits, *always_sign, *upper));
            }
        }
    }
    (out, zero)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::culture::INVARIANT;

    fn f(value: Value, fmt: &str) -> String {
        format(&Num::from_value(&value).unwrap(), fmt, &INVARIANT).unwrap()
    }

    #[test]
    fn standard_formats() {
        assert_eq!(f(Value::Int(255), "X4"), "00FF");
        assert_eq!(f(Value::Int(-1), "x"), "ffffffff");
        assert_eq!(f(Value::Int(1523), "N2"), "1,523.00");
        assert_eq!(f(Value::Double(0.125), "F2"), "0.12");
        assert_eq!(f(Value::Double(1234.5678), "E2"), "1.23E+003");
        assert_eq!(f(Value::Double(0.5), "P0"), "50 %");
        assert_eq!(f(Value::Int(42), "D5"), "00042");
        assert_eq!(f(Value::Double(12345.678), "G3"), "1.23E+04");
        assert_eq!(f(Value::Double(1.5), "C"), "\u{a4}1.50");
    }

    #[test]
    fn fixed_digits_round_half_away_from_zero() {
        let f = |digits: &str, exponent: i32, decimals: usize| fixed_from_digits(digits, exponent, decimals);
        assert_eq!(f("170000000000000", 308, 0).0.len(), 309);
        assert_eq!(f("500000000000000", -1, 0), ("1".into(), String::new()));
        assert_eq!(f("999500000000000", 0, 2), ("10".into(), "00".into()));
        assert_eq!(f("400000000000000", -5, 4), ("0".into(), "0000".into()));
        assert_eq!(f("600000000000000", -5, 4), ("0".into(), "0001".into()));
        assert_eq!(f("123456789012346", 2, 3), ("123".into(), "457".into()));
        assert_eq!(f("000000000000000", 0, 2), ("0".into(), "00".into()));
        assert_eq!(f("100000000000000", -400, 2), ("0".into(), "00".into()));
    }

    #[test]
    fn custom_formats() {
        assert_eq!(f(Value::Double(1234.5678), "0.00"), "1234.57");
        assert_eq!(f(Value::Double(1234.5678), "#,##0.0"), "1,234.6");
        assert_eq!(f(Value::Int(5), "000"), "005");
        assert_eq!(f(Value::Double(0.25), "0%"), "25%");
        assert_eq!(f(Value::Int(-5), "0;(0)"), "(5)");
        assert_eq!(f(Value::Int(0), "#"), "");
        assert_eq!(f(Value::Double(1234.5), "0.##E+00"), "1.23E+03");
        assert_eq!(f(Value::Int(1234567), "#,#"), "1,234,567");
    }
}
