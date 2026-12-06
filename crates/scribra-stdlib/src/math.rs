//! The `math` builtins.

use scribra_runtime::{Context, Object, ParamKind, Result, Value, ops};
use scribra_syntax::ast::BinaryOp;

use crate::culture;
use crate::numfmt::{self, Num};
use crate::util::{Ns, f64_arg, fail, int_arg, is_number, opt, opt_str, req, str_or_empty};

use ParamKind::{Any, Double, Int, OptionalString as Str};

fn binary(ctx: &mut Context<'_>, span: scribra_runtime::Span, op: BinaryOp, a: Value, b: Value) -> Result<Value> {
    ops::binary(ctx, span, op, span, a, span, b)
}

/// .NET `Math.Round(double, digits)` (banker's rounding).
fn round(value: f64, digits: i64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    if digits == 0 {
        return scribra_runtime::convert::round_half_even(value);
    }
    // Decimal-exact rounding through the shortest representation, like
    // .NET's implementation which scales by a power of ten.
    let power = 10f64.powi(digits as i32);
    let scaled = value * power;
    if !scaled.is_finite() {
        return value;
    }
    scribra_runtime::convert::round_half_even(scaled) / power
}

/// Verifies the precision of a standard format against `LimitToString`.
pub(crate) fn verify_format_precision(ctx: &Context<'_>, args: &scribra_runtime::Args, format: &str) -> Result<()> {
    let limit = ctx.limits.limit_to_string as u64;
    let bytes = format.as_bytes();
    if limit == 0 || bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() {
        return Ok(());
    }
    let mut precision: u64 = 0;
    for &b in &bytes[1..] {
        if !b.is_ascii_digit() {
            return Ok(());
        }
        if precision <= limit {
            precision = precision * 10 + u64::from(b - b'0');
        }
    }
    crate::util::verify_len(ctx, args, precision)
}

/// `IFormattable.ToString(format, culture)` for numbers.
pub(crate) fn format_number(
    args: &scribra_runtime::Args,
    num: &Num,
    format: &str,
    culture_name: Option<&str>,
) -> Result<String> {
    let culture = match culture_name {
        Some(name) => culture::find(name).map_err(|m| fail(args, m))?,
        None => &culture::INVARIANT,
    };
    numfmt::format(num, format, culture).map_err(|m| fail(args, m))
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("math");
    ns.add("abs", &[req("value", Any)], |ctx, args| {
        Ok(match args.get(0) {
            Value::Null => Value::Null,
            Value::Int(i) => match i.checked_abs() {
                Some(v) => Value::Int(v),
                None => return Err(fail(args, "Negating the minimum value of a twos complement number is invalid.")),
            },
            Value::BigInt(b) => Value::from_bigint(num_traits::Signed::abs(&**b)),
            Value::Double(d) => Value::Double(d.abs()),
            Value::Float(f) => Value::Float(f.abs()),
            Value::Decimal(d) => Value::Decimal(d.abs()),
            Value::Bool(_) => args.get(0).clone(),
            other => {
                let shown = crate::util::display(ctx, &other.clone())?;
                return Err(scribra_runtime::RuntimeError::new(
                    args.span(),
                    format!("The value `{shown}` is not a number"),
                ));
            }
        })
    });
    ns.add("ceil", &[req("value", Double)], |_, args| Ok(Value::Double(f64_arg(args.get(0)).ceil())));
    ns.add("divided_by", &[req("value", Double), req("divisor", Any)], |ctx, args| {
        let divisor = args.get(1).clone();
        let result = binary(ctx, args.span(), BinaryOp::Divide, args.get(0).clone(), divisor.clone())?;
        if let Value::Int(d) = divisor
            && i32::try_from(d).is_ok()
        {
            return Ok(match result {
                Value::Double(r) => Value::Int(r.floor() as i32 as i64),
                Value::Float(r) => Value::Int(r.floor() as i32 as i64),
                other => other,
            });
        }
        Ok(result)
    });
    ns.add("floor", &[req("value", Double)], |_, args| Ok(Value::Double(f64_arg(args.get(0)).floor())));
    ns.add("format", &[req("value", Any), req("format", Str), opt("culture", Str, Value::Null)], |ctx, args| {
        let value = args.get(0).clone();
        if value.is_null() {
            return Ok(Value::from(""));
        }
        let format = str_or_empty(args.get(1)).to_string();
        let Some(num) = Num::from_value(&value) else {
            let shown = crate::util::display(ctx, &value)?;
            return Err(scribra_runtime::RuntimeError::new(
                args.span(),
                format!("Unexpected `{shown}`. Must be a formattable number"),
            ));
        };
        verify_format_precision(ctx, args, &format)?;
        Ok(Value::from(format_number(args, &num, &format, opt_str(args.get(2)))?))
    });
    ns.add("is_number", &[req("value", Any)], |_, args| Ok(Value::Bool(is_number(args.get(0)))));
    ns.add("minus", &[req("value", Any), req("with", Any)], |ctx, args| {
        binary(ctx, args.span(), BinaryOp::Subtract, args.get(0).clone(), args.get(1).clone())
    });
    ns.add("modulo", &[req("value", Any), req("with", Any)], |ctx, args| {
        binary(ctx, args.span(), BinaryOp::Modulus, args.get(0).clone(), args.get(1).clone())
    });
    ns.add("plus", &[req("value", Any), req("with", Any)], |ctx, args| {
        binary(ctx, args.span(), BinaryOp::Add, args.get(0).clone(), args.get(1).clone())
    });
    ns.add("round", &[req("value", Double), opt("precision", Int, 0)], |_, args| {
        let digits = int_arg(args.get(1));
        if !(0..=15).contains(&digits) {
            return Err(fail(args, "Rounding digits must be between 0 and 15, inclusive. (Parameter 'digits')"));
        }
        Ok(Value::Double(round(f64_arg(args.get(0)), digits)))
    });
    ns.add("times", &[req("value", Any), req("with", Any)], |ctx, args| {
        binary(ctx, args.span(), BinaryOp::Multiply, args.get(0).clone(), args.get(1).clone())
    });
    ns.add("uuid", &[], |ctx, args| {
        let bytes = random_bytes(ctx, args.span())?;
        let mut b = bytes;
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
        Ok(Value::from(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])))
    });
    ns.add("random", &[req("min_value", Int), req("max_value", Int)], |ctx, args| {
        let (min, max) = (int_arg(args.get(0)), int_arg(args.get(1)));
        if min > max {
            return Err(scribra_runtime::RuntimeError::new(args.span(), "minValue must be greater than maxValue"));
        }
        if min == max {
            return Ok(Value::Int(min));
        }
        let bytes = random_bytes(ctx, args.span())?;
        let r = u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]));
        let range = (max - min) as u64;
        Ok(Value::Int(min + (r % range) as i64))
    });
    ns.finish()
}

/// 16 pseudo-random bytes from a per-render xorshift generator, seeded with
/// the process-random keys of `std`'s `RandomState`, a global counter and
/// the clock. Not cryptographic (neither is the reference engine's
/// `Random`); the seed contains no addresses, so output reveals nothing
/// about the process memory layout.
fn random_bytes(ctx: &mut Context<'_>, span: scribra_runtime::Span) -> Result<[u8; 16]> {
    let key = "math.random.state".to_string();
    let mut state = match ctx.state.get(&key) {
        Some(Value::Int(s)) => *s as u64,
        _ => {
            use std::hash::{BuildHasher, Hash, Hasher};
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let now = ctx.now(span).map(|d| i64::try_from(d.unix_nanos()).unwrap_or(0) as u64).unwrap_or(0);
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed).hash(&mut hasher);
            now.hash(&mut hasher);
            // xorshift must not start from zero.
            hasher.finish() | 1
        }
    };
    let mut out = [0u8; 16];
    for chunk in out.chunks_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        chunk.copy_from_slice(&state.to_le_bytes());
    }
    ctx.state.insert(key, Value::Int(state as i64));
    Ok(out)
}
