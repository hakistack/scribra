//! Conversions between values (truthiness, integer and floating point
//! coercions) following the reference engine and .NET `Convert` rules.

use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive, Zero};
use rust_decimal::prelude::*;
use scribra_syntax::Span;

use crate::error::{Result, RuntimeError};
use crate::value::Value;

/// Truthiness: only `null`, `empty` and `false` are false.
pub fn to_bool(value: &Value) -> bool {
    match value {
        Value::Null | Value::Empty => false,
        Value::Bool(b) => *b,
        _ => true,
    }
}

/// Fits an `i64` result (always [`Value::Int`]).
pub fn fit_i64(value: i64) -> Value {
    Value::Int(value)
}

/// Fits a big integer to `int`/`long` when possible.
pub fn fit_bigint(value: BigInt) -> Value {
    Value::from_bigint(value)
}

/// Rounds half to even, like .NET `Math.Round(double)`.
pub fn round_half_even(value: f64) -> f64 {
    let r = value.round();
    if (value - value.trunc()).abs() == 0.5 { 2.0 * (value / 2.0).round() } else { r }
}

/// .NET `(double)BigInteger`: keeps the 64 most significant bits, then
/// truncates them to the 53-bit mantissa (no rounding), so values above
/// 2^53 can differ by one unit in the last place from a correctly rounded
/// conversion.
pub fn bigint_to_f64(value: &BigInt) -> f64 {
    use num_traits::{Signed, ToPrimitive};
    let bits = value.bits();
    if bits <= 53 {
        return value.to_f64().unwrap_or(0.0);
    }
    let shift = bits - 53;
    let mantissa = (value.abs() >> shift).to_u64().unwrap_or(0) as f64;
    let magnitude = if shift > 1100 { f64::INFINITY } else { mantissa * 2f64.powi(shift as i32) };
    if value.is_negative() { -magnitude } else { magnitude }
}

fn convert_error(span: Span, value: &Value, target: &str) -> RuntimeError {
    RuntimeError::new(span, format!("Unable to convert type `{}` to {target}", value.type_name()))
}

/// Parses an integer like .NET `long.Parse(s, NumberStyles.Integer,
/// InvariantCulture)`: optional surrounding whitespace and leading sign.
pub fn parse_dotnet_i64(text: &str) -> Option<i64> {
    let t = text.trim_matches(|c: char| c.is_whitespace());
    if t.is_empty() {
        return None;
    }
    let (negative, digits) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let magnitude: i128 = digits.parse::<i128>().ok()?;
    let value = if negative { -magnitude } else { magnitude };
    i64::try_from(value).ok()
}

/// Parses a floating point number like .NET `double.Parse(s,
/// NumberStyles.Float | AllowThousands, InvariantCulture)`.
pub fn parse_dotnet_f64(text: &str) -> Option<f64> {
    let t = text.trim_matches(|c: char| c.is_whitespace());
    match t {
        "NaN" => return Some(f64::NAN),
        "Infinity" | "+Infinity" | "∞" => return Some(f64::INFINITY),
        "-Infinity" | "-∞" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    if t.is_empty() {
        return None;
    }
    let cleaned: String = t.chars().filter(|c| *c != ',').collect();
    let valid = cleaned.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if !valid || !cleaned.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

/// Converts to a 32-bit integer (`ToInt` of the reference engine).
pub fn to_int(span: Span, value: &Value) -> Result<i32> {
    let wide = to_long_inner(value).ok_or_else(|| convert_error(span, value, "int"))?;
    i32::try_from(wide).map_err(|_| convert_error(span, value, "int"))
}

/// Converts to a 64-bit integer (`Convert.ToInt64`).
pub fn to_long(span: Span, value: &Value) -> Result<i64> {
    to_long_inner(value).ok_or_else(|| convert_error(span, value, "long"))
}

fn to_long_inner(value: &Value) -> Option<i64> {
    match value {
        Value::Null => Some(0),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Int(i) => Some(*i),
        Value::Long(i) => Some(i64::from(*i)),
        Value::Char(c) => Some(i64::from(u32::from(*c))),
        Value::DateEnum(e) => Some(i64::from(e.number())),
        Value::BigInt(b) => b.to_i64(),
        Value::Double(d) => f64_to_i64(*d),
        Value::Float(f) => f64_to_i64(f64::from(*f)),
        Value::Decimal(d) => d.round_dp_with_strategy(0, RoundingStrategy::MidpointNearestEven).to_i64(),
        Value::String(s) => parse_dotnet_i64(s),
        _ => None,
    }
}

fn f64_to_i64(d: f64) -> Option<i64> {
    let r = round_half_even(d);
    if r.is_finite() && r >= i64::MIN as f64 && r < i64::MAX as f64 { Some(r as i64) } else { None }
}

/// Converts to a double (`Convert.ToDouble`).
pub fn to_double(span: Span, value: &Value) -> Result<f64> {
    to_double_opt(value).ok_or_else(|| convert_error(span, value, "double"))
}

/// Converts to a double, `None` when not convertible.
pub fn to_double_opt(value: &Value) -> Option<f64> {
    match value {
        Value::Null | Value::Empty => Some(0.0),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Int(i) => Some(*i as f64),
        Value::Long(i) => Some(f64::from(*i)),
        Value::BigInt(b) => Some(bigint_to_f64(b)),
        Value::Double(d) => Some(*d),
        Value::Float(f) => Some(f64::from(*f)),
        Value::Decimal(d) => d.to_f64(),
        Value::String(s) => parse_dotnet_f64(s),
        _ => None,
    }
}

/// Converts to a decimal, `None` when not convertible.
pub fn to_decimal_opt(value: &Value) -> Option<Decimal> {
    match value {
        Value::Null | Value::Empty => Some(Decimal::ZERO),
        Value::Bool(b) => Some(if *b { Decimal::ONE } else { Decimal::ZERO }),
        Value::Int(i) => Some(Decimal::from(*i)),
        Value::Long(i) => Some(Decimal::from(*i)),
        Value::BigInt(b) => b.to_i128().and_then(Decimal::from_i128),
        Value::Double(d) => Decimal::from_f64(*d),
        Value::Float(f) => Decimal::from_f32(*f),
        Value::Decimal(d) => Some(*d),
        Value::String(s) => Decimal::from_str(s.trim()).ok(),
        _ => None,
    }
}

/// Converts to a big integer, `None` when not convertible.
pub fn to_bigint_opt(value: &Value) -> Option<BigInt> {
    match value {
        Value::Null | Value::Empty => Some(BigInt::zero()),
        Value::Bool(b) => Some(BigInt::from(u8::from(*b))),
        Value::Int(i) => Some(BigInt::from(*i)),
        Value::Long(i) => Some(BigInt::from(*i)),
        Value::BigInt(b) => Some((**b).clone()),
        Value::Double(d) => BigInt::from_f64(d.trunc()),
        Value::Float(f) => BigInt::from_f32(f.trunc()),
        Value::Decimal(d) => d.trunc().to_i128().map(BigInt::from),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The `.empty?` / `== empty` test. Returns `null` for `null`.
pub fn is_empty(value: &Value) -> Value {
    match value {
        Value::Null => Value::Null,
        Value::Empty => Value::Bool(true),
        Value::Array(a) => Value::Bool(a.is_empty()),
        Value::Range(r) => Value::Bool(r.is_empty()),
        Value::String(s) => Value::Bool(s.is_empty()),
        Value::Bool(_)
        | Value::Int(_)
        | Value::Long(_)
        | Value::BigInt(_)
        | Value::Double(_)
        | Value::Float(_)
        | Value::Decimal(_)
        | Value::Char(_) => Value::Bool(false),
        Value::Object(o) => Value::Bool(o.is_pair() || o.is_empty()),
        Value::DateTime(_) | Value::TimeSpan(_) | Value::DateEnum(_) => Value::Bool(true),
        Value::Function(_) => Value::Bool(false),
    }
}
