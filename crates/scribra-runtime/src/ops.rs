//! Binary and unary operators.
//!
//! This module is the single source of truth for operator semantics; the
//! interpreter (and any future bytecode VM) only dispatches here. The rules
//! follow the reference engine's `ScriptBinaryExpression` and
//! `ScriptUnaryExpression`:
//!
//! 1. `??` / `?!` look only at `null`.
//! 2. If either side is a string, the operation is textual.
//! 3. `null` on either side yields `null` (arithmetic) or `false`
//!    (comparisons), except `==`/`!=`.
//! 4. `empty` compares against the emptiness of the other side.
//! 5. Arrays and ranges have list operators (`+`, `*`, `/`, `%`, `<<`,
//!    `>>`, `|`, `&`, comparisons).
//! 6. Numbers are promoted along decimal > double > float > bigint > long
//!    > int; integer results are fitted back to the smallest type and
//!    > promoted to big integers instead of overflowing (bounded by
//!    > [`MAX_BIGINT_BITS`]).

use std::borrow::Cow;
use std::cmp::Ordering;
use std::sync::Arc;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, ToPrimitive, Zero};
use rust_decimal::prelude::*;
use scribra_syntax::Span;
use scribra_syntax::ast::{BinaryOp, UnaryOp};

use crate::context::Context;
use crate::convert::{self, round_half_even};
use crate::error::{Result, RuntimeError};
use crate::value::{Object, Range, Value};

/// Maximum magnitude of a shift amount.
pub const MAX_SHIFT: i64 = 64 * 1024;
/// Maximum number of bits of an integer result.
pub const MAX_BIGINT_BITS: u64 = scribra_syntax::ast::MAX_INTEGER_BITS;

const DIVIDE_BY_ZERO: &str = "Attempted to divide by zero.";
const DECIMAL_OVERFLOW: &str = "Value was either too large or too small for a Decimal.";

/// Longest value text quoted in a diagnostic, in UTF-16 units.
const MAX_ERROR_VALUE_LENGTH: usize = 256;
/// Largest integer printed with its digits in a diagnostic, in bits.
const MAX_ERROR_INTEGER_BITS: u64 = 1024;

/// Cuts a text quoted in a diagnostic to 256 UTF-16 units plus `...`.
pub fn error_text(text: &str) -> Cow<'_, str> {
    let end = crate::context::utf16_prefix(text, MAX_ERROR_VALUE_LENGTH);
    if end == text.len() { Cow::Borrowed(text) } else { Cow::Owned(format!("{}...", &text[..end])) }
}

/// Formats a value quoted in a diagnostic (`FormatErrorValue` of the
/// reference engine): its template text cut to 256 UTF-16 units, the size
/// instead of the digits for huge integers, and `<type>` when the value
/// cannot be formatted, so the original error is never masked.
pub fn display_for_error(ctx: &mut Context<'_>, value: &Value) -> String {
    match value {
        Value::Null => return String::new(),
        Value::String(s) => return error_text(s).into_owned(),
        Value::BigInt(b) if bit_length(b) > MAX_ERROR_INTEGER_BITS => {
            return format!("<integer ({} bits)>", bit_length(b));
        }
        _ => {}
    }
    match ctx.truncated_text(value, MAX_ERROR_VALUE_LENGTH) {
        Ok(text) => text.unwrap_or_default(),
        Err(_) => format!("<{}>", value.type_name()),
    }
}

/// Evaluates a binary operator. `span` is the operator span used for
/// errors; `left_span` / `right_span` locate operand-specific errors.
pub fn binary(
    ctx: &mut Context<'_>,
    span: Span,
    op: BinaryOp,
    left_span: Span,
    left: Value,
    right_span: Span,
    right: Value,
) -> Result<Value> {
    match op {
        BinaryOp::EmptyCoalescing => return Ok(if left.is_null() { right } else { left }),
        BinaryOp::NotEmptyCoalescing => return Ok(if left.is_null() { left } else { right }),
        BinaryOp::And => return Ok(Value::Bool(convert::to_bool(&left) && convert::to_bool(&right))),
        BinaryOp::Or => return Ok(Value::Bool(convert::to_bool(&left) || convert::to_bool(&right))),
        _ => {}
    }
    if let (Value::Int(l), Value::Int(r)) = (&left, &right)
        && let Some(result) = int_op(op, *l, *r)
    {
        return Ok(result);
    }
    let (mut left, mut right) = (left, right);
    for operand in [&mut left, &mut right] {
        // a character operand is a one-character string
        if let Value::Char(c) = operand {
            *operand = Value::from(&*c.encode_utf8(&mut [0; 4]));
        }
    }
    if matches!(left, Value::String(_)) || matches!(right, Value::String(_)) {
        return string_op(ctx, span, op, left_span, left, right_span, right);
    }
    if left.is_null() || right.is_null() {
        return Ok(null_op(op, left.is_null() && right.is_null()));
    }
    if matches!(left, Value::Empty) || matches!(right, Value::Empty) {
        return empty_op(ctx, op, &left, &right, span);
    }
    if left.is_list() || right.is_list() {
        return list_op(ctx, span, op, left_span, left, right_span, right);
    }
    others(ctx, span, op, left, right)
}

/// `Int` with `Int` without big integers, for the operators and operands
/// where machine arithmetic gives exactly the result of [`integer_op`]: no
/// overflow (checked), truncating division and remainder (as `BigInt`),
/// two's complement bitwise operators, and true division of integers that
/// convert to `f64` exactly. `None` falls back to the general path, which
/// also reports every error.
#[inline]
fn int_op(op: BinaryOp, l: i64, r: i64) -> Option<Value> {
    use BinaryOp::*;
    /// Integers of magnitude up to 2^53 convert to `f64` exactly.
    const EXACT: i64 = 1 << 53;
    Some(match op {
        Add => Value::Int(l.checked_add(r)?),
        Subtract => Value::Int(l.checked_sub(r)?),
        Multiply => Value::Int(l.checked_mul(r)?),
        DivideRound => Value::Int(l.checked_div(r)?),
        Modulus => Value::Int(l.checked_rem(r)?),
        Divide if (-EXACT..=EXACT).contains(&l) && (-EXACT..=EXACT).contains(&r) => Value::Double(l as f64 / r as f64),
        BinaryOr => Value::Int(l | r),
        BinaryAnd => Value::Int(l & r),
        CompareEqual => Value::Bool(l == r),
        CompareNotEqual => Value::Bool(l != r),
        CompareGreater => Value::Bool(l > r),
        CompareLess => Value::Bool(l < r),
        CompareGreaterOrEqual => Value::Bool(l >= r),
        CompareLessOrEqual => Value::Bool(l <= r),
        _ => return None,
    })
}

fn null_op(op: BinaryOp, both: bool) -> Value {
    use BinaryOp::*;
    match op {
        CompareEqual => Value::Bool(both),
        CompareNotEqual => Value::Bool(!both),
        CompareGreater | CompareLess | CompareGreaterOrEqual | CompareLessOrEqual => Value::Bool(false),
        _ => Value::Null,
    }
}

fn empty_op(ctx: &mut Context<'_>, op: BinaryOp, left: &Value, right: &Value, span: Span) -> Result<Value> {
    use BinaryOp::*;
    let left_empty = matches!(left, Value::Empty);
    let right_empty = matches!(right, Value::Empty);
    if left_empty && right_empty {
        return Ok(match op {
            CompareEqual | CompareGreaterOrEqual | CompareLessOrEqual => Value::Bool(true),
            CompareNotEqual | CompareGreater | CompareLess => Value::Bool(false),
            _ => Value::Empty,
        });
    }
    let against = if left_empty { right } else { left };
    let against_empty = convert::is_empty(against);
    Ok(match op {
        CompareEqual => against_empty,
        CompareNotEqual => match against_empty {
            Value::Bool(b) => Value::Bool(!b),
            other => other,
        },
        CompareGreater | CompareLess => Value::Bool(false),
        CompareGreaterOrEqual | CompareLessOrEqual => against_empty,
        Add | Subtract | Multiply | Power | BinaryOr | BinaryAnd | Divide | DivideRound | Modulus | RangeInclude
        | RangeExclude => Value::Empty,
        _ => {
            let mut shown = |value: &Value, empty: bool| {
                if empty { "empty".to_string() } else { display_for_error(ctx, value) }
            };
            let (l, r) = (shown(left, left_empty), shown(right, right_empty));
            return Err(RuntimeError::new(
                span,
                format!("Operator `{}` is not implemented for `{l}` / `{r}`", op.as_str()),
            ));
        }
    })
}

/// Ordinal comparison over UTF-16 code units, like .NET
/// `StringComparison.Ordinal` (`None` sorts first).
fn ordinal_cmp(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(a), Some(b)) => ordinal_cmp_str(a, b),
    }
}

/// The result of a comparison operator for an ordering.
fn compare_result(op: BinaryOp, ord: Ordering) -> bool {
    use BinaryOp::*;
    match op {
        CompareEqual => ord == Ordering::Equal,
        CompareNotEqual => ord != Ordering::Equal,
        CompareGreater => ord == Ordering::Greater,
        CompareLess => ord == Ordering::Less,
        CompareGreaterOrEqual => ord != Ordering::Less,
        _ => ord != Ordering::Greater,
    }
}

/// Ordinal UTF-16 order of two strings. UTF-8 bytes sort like code points,
/// which is the UTF-16 order unless a supplementary character (4 UTF-8
/// bytes, a surrogate pair in UTF-16) meets one of U+E000..U+FFFF; without
/// 4-byte sequences the bytes are compared directly.
fn ordinal_cmp_str(a: &str, b: &str) -> Ordering {
    let wide = |s: &str| s.bytes().any(|b| b >= 0xF0);
    if !wide(a) && !wide(b) { a.as_bytes().cmp(b.as_bytes()) } else { a.encode_utf16().cmp(b.encode_utf16()) }
}

/// The text of a concatenation operand: a string is used as it is, the
/// string limit applies to the result.
fn concatenation_operand<'v>(ctx: &mut Context<'_>, value: &'v Value) -> Result<Cow<'v, str>> {
    Ok(match value {
        Value::String(text) => Cow::Borrowed(text),
        other => Cow::Owned(ctx.to_string_or_empty(other)?),
    })
}

fn string_op(
    ctx: &mut Context<'_>,
    span: Span,
    op: BinaryOp,
    left_span: Span,
    left: Value,
    right_span: Span,
    right: Value,
) -> Result<Value> {
    use BinaryOp::*;
    match op {
        Add => {
            // borrow strings; one buffer sized once
            let l = concatenation_operand(ctx, &left)?;
            let r = concatenation_operand(ctx, &right)?;
            let limit = ctx.limits.limit_to_string;
            // UTF-16 units never exceed UTF-8 bytes: the length is a quick bound
            if limit > 0
                && l.len() + r.len() > limit
                && crate::context::utf16_len(&l) + crate::context::utf16_len(&r) > limit
            {
                return Err(RuntimeError::limit(
                    span,
                    format!("String concatenation exceeds LimitToString `{limit}`."),
                ));
            }
            let mut joined = String::with_capacity(l.len() + r.len());
            joined.push_str(&l);
            joined.push_str(&r);
            Ok(Value::from(joined))
        }
        Multiply => {
            let (text, count, count_span) =
                if matches!(right, Value::String(_)) { (right, left, left_span) } else { (left, right, right_span) };
            let times = convert::to_int(span, &count).map_err(|_| {
                RuntimeError::new(
                    count_span,
                    "Expecting an integer. The operator `*` is not supported for the expression. Only working on string x int or int x string",
                )
            })?;
            let text = ctx.to_string_or_empty(&text)?;
            if times <= 0 || text.is_empty() {
                return Ok(Value::from(""));
            }
            let limit = ctx.limits.limit_to_string;
            let units = crate::context::utf16_len(&text) as u64;
            if limit > 0 && units.saturating_mul(times as u64) > limit as u64 {
                return Err(RuntimeError::limit(
                    count_span,
                    format!("String multiplication exceeds LimitToString `{limit}`."),
                ));
            }
            Ok(Value::from(text.repeat(times as usize)))
        }
        CompareEqual | CompareNotEqual | CompareGreater | CompareLess | CompareGreaterOrEqual | CompareLessOrEqual => {
            if let (Some(l), Some(r)) = (ctx.plain_str(&left), ctx.plain_str(&right)) {
                // two strings: no conversion, no copy
                let ord = if matches!(op, CompareEqual | CompareNotEqual) {
                    if l == r { Ordering::Equal } else { Ordering::Less }
                } else {
                    ordinal_cmp_str(l, r)
                };
                return Ok(Value::Bool(compare_result(op, ord)));
            }
            let l = ctx.to_string(&left)?;
            let r = ctx.to_string(&right)?;
            let ord = ordinal_cmp(l.as_deref(), r.as_deref());
            Ok(Value::Bool(compare_result(op, ord)))
        }
        _ => Err(RuntimeError::new(span, format!("Operator `{}` is not supported on string objects", op.as_str()))),
    }
}

/// Which reference-engine collection type drives a list operation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    /// `ScriptArray`: operands are any enumerable (objects enumerate their
    /// key/value pairs); most results are new arrays.
    Array,
    /// `ScriptRange` (ranges and lazy results): operands must be
    /// `IEnumerable<object>`; results are lazy iterators.
    Range,
}

fn list_kind(value: &Value) -> Option<ListKind> {
    match value {
        Value::Array(a) if !a.is_iterator() => Some(ListKind::Array),
        Value::Array(_) | Value::Range(_) => Some(ListKind::Range),
        _ => None,
    }
}

/// Materializes an operand as a list under `kind`'s conversion rules. An
/// array operator copies any other sequence first, one step per item.
fn list_items(ctx: &mut Context<'_>, span: Span, kind: ListKind, value: &Value) -> Result<Option<Vec<Value>>> {
    let items: Vec<Value> = match value {
        Value::Array(a) if kind == ListKind::Range || !a.is_iterator() => return Ok(Some(a.to_vec())),
        Value::Array(a) => a.to_vec(),
        Value::Range(r) => ctx.materialize_range(span, r)?,
        Value::Object(o) if kind == ListKind::Array && !o.is_pair() => {
            o.entries().into_iter().map(|(key, value)| ctx.new_pair(key, value)).collect()
        }
        _ => return Ok(None),
    };
    if kind == ListKind::Array {
        step_items(ctx, span, items.len() as u64)?;
    }
    Ok(Some(items))
}

/// Counts `items` visited by a list operation against the loop budget.
pub(crate) fn step_items(ctx: &mut Context<'_>, span: Span, items: u64) -> Result<()> {
    ctx.enter_loop_scope();
    let step = ctx.step_loop_internal(span, items);
    ctx.exit_loop_scope();
    step
}

fn list_op(
    ctx: &mut Context<'_>,
    span: Span,
    op: BinaryOp,
    left_span: Span,
    left: Value,
    right_span: Span,
    right: Value,
) -> Result<Value> {
    use BinaryOp::*;
    // The left operand's own operator implementation wins, as in the
    // reference engine's `IScriptCustomBinaryOperation` dispatch.
    let Some(kind) = list_kind(&left).or_else(|| list_kind(&right)) else {
        return others(ctx, span, op, left, right);
    };
    // an operand that is an item, not a list, is left alone
    let left_items = if op == ShiftRight { None } else { list_items(ctx, left_span, kind, &left)? };
    let right_items = if matches!(op, ShiftLeft | Divide | DivideRound | Modulus) {
        None
    } else {
        list_items(ctx, right_span, kind, &right)?
    };
    let mut modifier: i64 = 0;
    let mut int_span = left_span;
    let mut error_span = span;
    let mut reason: Option<String> = None;
    match op {
        BinaryOr
        | BinaryAnd
        | CompareEqual
        | CompareNotEqual
        | CompareLessOrEqual
        | CompareGreaterOrEqual
        | CompareLess
        | CompareGreater
        | Add => {
            if left_items.is_none() {
                error_span = left_span;
                reason = Some(" Expecting an array for the left argument.".into());
            }
            if right_items.is_none() {
                error_span = right_span;
                reason = Some(" Expecting an array for the right argument.".into());
            }
        }
        Multiply => {
            if left_items.is_some() == right_items.is_some() {
                reason = Some(" Expecting only one array for the left or right argument.".into());
            } else {
                let other = if left_items.is_none() { &left } else { &right };
                modifier = i64::from(convert::to_int(span, other)?);
                if right_items.is_none() {
                    int_span = right_span;
                }
            }
        }
        Divide | DivideRound | Modulus => {
            if left_items.is_none() {
                error_span = left_span;
                reason = Some(" Expecting an array for the left argument.".into());
            } else {
                modifier = i64::from(convert::to_int(span, &right)?);
                int_span = right_span;
            }
        }
        ShiftLeft => {
            if left_items.is_none() {
                error_span = left_span;
                reason = Some(" Expecting an array for the left argument.".into());
            }
        }
        ShiftRight => {
            if right_items.is_none() {
                error_span = right_span;
                reason = Some(" Expecting an array for the right argument.".into());
            }
        }
        _ => reason = Some(String::new()),
    }
    if modifier < 0 {
        error_span = int_span;
        reason = Some(format!(" Integer {modifier} cannot be negative when multiplying"));
    }
    if let Some(reason) = reason {
        return Err(RuntimeError::new(
            error_span,
            format!(
                "The operator `{}` is not supported between {} and {}.{reason}",
                op.as_str(),
                left.type_name(),
                right.type_name()
            ),
        ));
    }
    let lazy = kind == ListKind::Range;
    let result = |ctx: &mut Context<'_>, items: Vec<Value>, iterator: bool| -> Result<Value> {
        ctx.check_collection_size(span, items.len())?;
        Ok(Value::Array(if iterator { ctx.new_iterator(items) } else { ctx.new_array(items) }))
    };
    match op {
        BinaryOr | BinaryAnd => {
            let (Some(l), Some(r)) = (left_items, right_items) else {
                return Err(RuntimeError::new(
                    span,
                    format!("The operator `{}` requires array operands.", op.as_str()),
                ));
            };
            step_items(ctx, span, (l.len() + r.len()) as u64)?;
            let mut out: Vec<Value> = Vec::new();
            if op == BinaryOr {
                for v in l.into_iter().chain(r) {
                    if !contains_equal(&out, &v) {
                        out.push(v);
                    }
                }
            } else {
                for v in l {
                    if contains_equal(&r, &v) && !contains_equal(&out, &v) {
                        out.push(v);
                    }
                }
            }
            result(ctx, out, lazy)
        }
        Add => {
            let (Some(mut l), Some(r)) = (left_items, right_items) else {
                return Err(RuntimeError::new(span, "The operator `+` requires array operands."));
            };
            // The reference engine counts the items of `array + list` when they
            // are read, so a result that is never read costs nothing.
            if lazy {
                step_items(ctx, span, (l.len() + r.len()) as u64)?;
            }
            l.extend(r);
            // Both `ScriptArray` and `ScriptRange` concatenate lazily.
            result(ctx, l, true)
        }
        CompareEqual | CompareNotEqual | CompareLessOrEqual | CompareGreaterOrEqual | CompareLess | CompareGreater => {
            let (Some(l), Some(r)) = (left_items, right_items) else {
                return Err(RuntimeError::new(
                    span,
                    format!("The operator `{}` requires array operands.", op.as_str()),
                ));
            };
            // copying lazy operands and comparing them share one budget
            ctx.enter_loop_scope();
            let copied = if lazy { ctx.step_loop_internal(span, (l.len() + r.len()) as u64) } else { Ok(()) };
            let result = copied.and_then(|()| compare_arrays(ctx, span, op, &l, &r));
            ctx.exit_loop_scope();
            result.map(Value::Bool)
        }
        Multiply => {
            let Some(items) = left_items.or(right_items) else {
                return Err(RuntimeError::new(span, "The operator `*` requires an array operand."));
            };
            if modifier == 0 || (!lazy && items.is_empty()) {
                return result(ctx, Vec::new(), lazy);
            }
            let total = modifier as u64 * items.len() as u64;
            if !lazy && total > i32::MAX as u64 {
                return Err(RuntimeError::new(
                    span,
                    "Array multiplication result length exceeds the maximum supported array length.",
                ));
            }
            step_items(ctx, span, total + modifier as u64)?;
            ctx.check_collection_size(span, usize::try_from(total).unwrap_or(usize::MAX))?;
            // Grow as items are produced (never a single up-front reservation
            // sized by the template), polling cancellation and the timeout.
            let mut out = Vec::with_capacity(usize::try_from(total).unwrap_or(usize::MAX).min(1024));
            for _ in 0..modifier {
                ctx.check_cancelled(span)?;
                out.extend(items.iter().cloned());
            }
            result(ctx, out, lazy)
        }
        Divide | DivideRound => {
            let Some(items) = left_items else {
                return Err(RuntimeError::new(
                    span,
                    format!("The operator `{}` requires an array operand.", op.as_str()),
                ));
            };
            if modifier == 0 {
                return Err(RuntimeError::new(int_span, "Cannot divide by 0"));
            }
            // `ScriptArray` keeps `count / n` items; the lazy `ScriptRange`
            // version yields items while its counter is not negative, so it
            // keeps `n + 1` of them.
            let keep = if lazy {
                usize::try_from(modifier).unwrap_or(usize::MAX).saturating_add(1)
            } else {
                items.len() / modifier as usize
            };
            let visited = if lazy { items.len().min(keep.saturating_add(1)) } else { keep };
            step_items(ctx, span, visited as u64)?;
            result(ctx, items.into_iter().take(keep).collect(), lazy)
        }
        Modulus => {
            let Some(items) = left_items else {
                return Err(RuntimeError::new(span, "The operator `%` requires an array operand."));
            };
            if modifier == 0 {
                return Err(RuntimeError::new(int_span, "Cannot divide by 0"));
            }
            step_items(ctx, span, items.len() as u64)?;
            let out: Vec<Value> =
                items.into_iter().enumerate().filter(|(i, _)| (*i as i64) % modifier == 0).map(|(_, v)| v).collect();
            result(ctx, out, lazy)
        }
        ShiftLeft => {
            let Some(mut items) = left_items else {
                return Err(RuntimeError::new(left_span, "Expecting an array for the left argument."));
            };
            step_items(ctx, span, items.len() as u64 + u64::from(!lazy))?;
            items.push(right);
            result(ctx, items, lazy)
        }
        ShiftRight => {
            let Some(items) = right_items else {
                return Err(RuntimeError::new(right_span, "Expecting an array for the right argument."));
            };
            step_items(ctx, span, items.len() as u64 + u64::from(!lazy))?;
            let mut out = vec![left];
            out.extend(items);
            result(ctx, out, lazy)
        }
        _ => Err(RuntimeError::new(
            span,
            format!(
                "The operator `{}` is not supported between `{}` and `{}`",
                op.as_str(),
                left.type_name(),
                right.type_name()
            ),
        )),
    }
}

fn contains_equal(items: &[Value], value: &Value) -> bool {
    items.iter().any(|v| values_equal(v, value))
}

/// Structural equality used by set operations and `array.uniq`-like
/// builtins (.NET `object.Equals`: value equality for primitives,
/// reference equality for collections).
pub fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) | (Value::Empty, Value::Empty) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => {
            // `int` and `long` are different .NET types.
            x == y && (i32::try_from(*x).is_ok() == i32::try_from(*y).is_ok())
        }
        (Value::Long(x), Value::Long(y)) => x == y,
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::Double(x), Value::Double(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::Float(x), Value::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::Decimal(x), Value::Decimal(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::DateTime(x), Value::DateTime(y)) => x == y,
        (Value::TimeSpan(x), Value::TimeSpan(y)) => x == y,
        (Value::Range(x), Value::Range(y)) => x == y,
        (Value::Char(x), Value::Char(y)) => x == y,
        (Value::DateEnum(x), Value::DateEnum(y)) => x == y,
        (Value::Object(x), Value::Object(y)) if !x.ptr_eq(y) && x.is_pair() && y.is_pair() => {
            pairs_equal(x.clone(), y.clone())
        }
        _ => a.same_reference(b),
    }
}

/// Whether two pairs have equal keys and values. The value of a pair can be
/// another pair, as deep as a template nests them: a loop, not recursion.
fn pairs_equal(mut x: Object, mut y: Object) -> bool {
    loop {
        let member = |o: &Object, name: &str| o.get(name).unwrap_or_default();
        if !values_equal(&member(&x, "key"), &member(&y, "key")) {
            return false;
        }
        match (member(&x, "value"), member(&y, "value")) {
            (Value::Object(a), Value::Object(b)) if !a.ptr_eq(&b) && a.is_pair() && b.is_pair() => (x, y) = (a, b),
            (a, b) => return values_equal(&a, &b),
        }
    }
}

fn compare_arrays(ctx: &mut Context<'_>, span: Span, op: BinaryOp, left: &[Value], right: &[Value]) -> Result<bool> {
    use BinaryOp::*;
    let compare = left.len().cmp(&right.len());
    match op {
        CompareEqual => {
            if compare != Ordering::Equal {
                return Ok(false);
            }
        }
        CompareNotEqual => {
            if compare != Ordering::Equal {
                return Ok(true);
            }
            if left.is_empty() {
                return Ok(false);
            }
        }
        CompareLessOrEqual | CompareLess => {
            if compare == Ordering::Less {
                return Ok(true);
            }
            if compare == Ordering::Greater {
                return Ok(false);
            }
            if left.is_empty() && op == CompareLess {
                return Ok(false);
            }
        }
        CompareGreaterOrEqual | CompareGreater => {
            if compare == Ordering::Less {
                return Ok(false);
            }
            if compare == Ordering::Greater {
                return Ok(true);
            }
            if left.is_empty() && op == CompareGreater {
                return Ok(false);
            }
        }
        _ => {
            return Err(RuntimeError::new(
                span,
                format!("The operator `{}` is not supported between array and array.", op.as_str()),
            ));
        }
    }
    // Nested arrays compare recursively: a native frame per level, so deep
    // or cyclic structures stop at the native depth limit (and the stack
    // grows on demand) even when the object recursion limit is disabled.
    ctx.enter_native(span)?;
    let compare_items = |ctx: &mut Context<'_>| {
        ctx.enter_loop_scope();
        let result = (|| {
            ctx.enter_compare(span)?;
            let r = (|| {
                for (l, r) in left.iter().zip(right) {
                    ctx.step_loop_internal(span, 1)?;
                    let v = binary(ctx, span, op, span, l.clone(), span, r.clone())?;
                    if !matches!(v, Value::Bool(true)) {
                        return Ok(false);
                    }
                }
                Ok(true)
            })();
            ctx.exit_compare();
            r
        })();
        ctx.exit_loop_scope();
        result
    };
    let result =
        if ctx.needs_stack_check() { scribra_syntax::stack::grow(|| compare_items(ctx)) } else { compare_items(ctx) };
    ctx.leave_native();
    result
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Int,
    Long,
    BigInt,
    Float,
    Double,
    Decimal,
}

fn rank(value: &Value) -> Option<Rank> {
    Some(match value {
        Value::Int(i) => {
            if i32::try_from(*i).is_ok() {
                Rank::Int
            } else {
                Rank::Long
            }
        }
        Value::DateEnum(_) => Rank::Int,
        Value::Long(_) => Rank::Long,
        Value::BigInt(_) => Rank::BigInt,
        Value::Float(_) => Rank::Float,
        Value::Double(_) => Rank::Double,
        Value::Decimal(_) => Rank::Decimal,
        _ => return None,
    })
}

fn convert_error(span: Span, value: &Value, target: &str) -> RuntimeError {
    // `ToInt` has its own message, without quotes around the target.
    let target = if target == "int" { "int".to_string() } else { format!("`{target}`") };
    RuntimeError::new(span, format!("Unable to convert type `{}` to {target}", value.type_name()))
}

fn others(ctx: &mut Context<'_>, span: Span, op: BinaryOp, left: Value, right: Value) -> Result<Value> {
    let lr = rank(&left);
    let rr = rank(&right);
    let top = lr.max(rr);
    if let Some(top) = top {
        match top {
            Rank::Decimal => {
                let l = to_decimal(span, &left)?;
                let r = to_decimal(span, &right)?;
                return decimal_op(span, op, l, r);
            }
            Rank::Double => {
                let l = convert::to_double_opt(&left)
                    .filter(|_| primitive(&left))
                    .ok_or_else(|| convert_error(span, &left, "double"))?;
                let r = convert::to_double_opt(&right)
                    .filter(|_| primitive(&right))
                    .ok_or_else(|| convert_error(span, &right, "double"))?;
                return double_op(span, op, l, r);
            }
            Rank::Float => {
                let l = convert::to_double_opt(&left)
                    .filter(|_| primitive(&left))
                    .ok_or_else(|| convert_error(span, &left, "float"))? as f32;
                let r = convert::to_double_opt(&right)
                    .filter(|_| primitive(&right))
                    .ok_or_else(|| convert_error(span, &right, "float"))? as f32;
                return float_op(span, op, l, r);
            }
            Rank::BigInt | Rank::Long | Rank::Int => {
                let target = match top {
                    Rank::BigInt => "bigint",
                    Rank::Long => "long",
                    _ => "int",
                };
                let l = to_integer(span, &left, target)?;
                let r = to_integer(span, &right, target)?;
                return integer_op(ctx, span, op, l, r);
            }
        }
    }
    match (&left, &right) {
        (Value::Bool(l), _) | (_, Value::Bool(l)) => {
            // `ToBool` of any other non-null value is `true`.
            let (l, r) = match (&left, &right) {
                (Value::Bool(a), Value::Bool(b)) => (*a, *b),
                (Value::Bool(a), other) => (*a, convert::to_bool(other)),
                (other, Value::Bool(b)) => (convert::to_bool(other), *b),
                _ => (*l, *l),
            };
            match op {
                BinaryOp::CompareEqual => Ok(Value::Bool(l == r)),
                BinaryOp::CompareNotEqual => Ok(Value::Bool(l != r)),
                _ => {
                    Err(RuntimeError::new(span, format!("The operator `{}` is not valid for bool<->bool", op.as_str())))
                }
            }
        }
        (Value::DateTime(l), Value::DateTime(r)) => {
            use BinaryOp::*;
            Ok(match op {
                Subtract => Value::TimeSpan(l.difference(*r)),
                CompareEqual => Value::Bool(l == r),
                CompareNotEqual => Value::Bool(l != r),
                CompareLess => Value::Bool(l < r),
                CompareLessOrEqual => Value::Bool(l <= r),
                CompareGreater => Value::Bool(l > r),
                CompareGreaterOrEqual => Value::Bool(l >= r),
                _ => {
                    return Err(RuntimeError::new(
                        span,
                        format!("The operator `{}` is not supported for DateTime", binary_op_name(op)),
                    ));
                }
            })
        }
        (Value::DateTime(l), Value::TimeSpan(r)) => {
            let result = match op {
                BinaryOp::Add => l.checked_add(*r),
                BinaryOp::Subtract => l.checked_sub(*r),
                _ => {
                    return Err(RuntimeError::new(
                        span,
                        format!(
                            "The operator `{}` is not supported for between <DateTime> and <TimeSpan>",
                            binary_op_name(op)
                        ),
                    ));
                }
            };
            result.map(Value::DateTime).ok_or_else(|| {
                RuntimeError::new(
                    span,
                    "The added or subtracted value results in an un-representable DateTime. (Parameter 'value')",
                )
            })
        }
        _ => match op {
            BinaryOp::CompareEqual => Ok(Value::Bool(values_equal(&left, &right))),
            BinaryOp::CompareNotEqual => Ok(Value::Bool(!values_equal(&left, &right))),
            _ => {
                let l = display_for_error(ctx, &left);
                let r = display_for_error(ctx, &right);
                Err(RuntimeError::new(
                    span,
                    format!(
                        "Unsupported types `{l}/{}` {} `{r}/{}` for binary operation",
                        left.type_name(),
                        op.as_str(),
                        right.type_name()
                    ),
                ))
            }
        },
    }
}

/// .NET enum name of an operator (used in some reference messages).
fn binary_op_name(op: BinaryOp) -> &'static str {
    use BinaryOp::*;
    match op {
        Add => "Add",
        Subtract => "Subtract",
        Multiply => "Multiply",
        Divide => "Divide",
        DivideRound => "DivideRound",
        Modulus => "Modulus",
        Power => "Power",
        ShiftLeft => "ShiftLeft",
        ShiftRight => "ShiftRight",
        BinaryAnd => "BinaryAnd",
        BinaryOr => "BinaryOr",
        And => "And",
        Or => "Or",
        CompareEqual => "CompareEqual",
        CompareNotEqual => "CompareNotEqual",
        CompareLess => "CompareLess",
        CompareLessOrEqual => "CompareLessOrEqual",
        CompareGreater => "CompareGreater",
        CompareGreaterOrEqual => "CompareGreaterOrEqual",
        EmptyCoalescing => "EmptyCoalescing",
        NotEmptyCoalescing => "NotEmptyCoalescing",
        RangeInclude => "RangeInclude",
        RangeExclude => "RangeExclude",
    }
}

fn primitive(value: &Value) -> bool {
    value.is_number() || matches!(value, Value::Bool(_))
}

fn to_decimal(span: Span, value: &Value) -> Result<Decimal> {
    if !primitive(value) {
        return Err(convert_error(span, value, "decimal"));
    }
    convert::to_decimal_opt(value).ok_or_else(|| convert_error(span, value, "decimal"))
}

fn to_integer(span: Span, value: &Value, target: &str) -> Result<BigInt> {
    match value {
        Value::Int(i) => Ok(BigInt::from(*i)),
        Value::BigInt(b) => Ok((**b).clone()),
        Value::Bool(b) => Ok(BigInt::from(u8::from(*b))),
        Value::Long(i) => Ok(BigInt::from(*i)),
        Value::DateEnum(e) if target == "int" => Ok(BigInt::from(e.number())),
        _ => Err(convert_error(span, value, target)),
    }
}

fn bit_length(value: &BigInt) -> u64 {
    value.bits()
}

fn too_large(span: Span, op: BinaryOp) -> RuntimeError {
    RuntimeError::limit(
        span,
        format!(
            "The result of the operator `{}` exceeds the maximum supported integer magnitude of `{MAX_BIGINT_BITS}` bits.",
            op.as_str()
        ),
    )
}

fn check_bits(span: Span, op: BinaryOp, value: BigInt) -> Result<BigInt> {
    if bit_length(&value) > MAX_BIGINT_BITS {
        return Err(too_large(span, op));
    }
    Ok(value)
}

fn shift_amount(ctx: &mut Context<'_>, span: Span, shift: &BigInt) -> Result<i64> {
    match shift.to_i64() {
        Some(s) if s.abs() <= MAX_SHIFT => Ok(s),
        _ => {
            let shown = display_for_error(ctx, &Value::from_bigint(shift.clone()));
            Err(RuntimeError::limit(
                span,
                format!("Shift amount `{shown}` exceeds maximum supported magnitude `{MAX_SHIFT}`."),
            ))
        }
    }
}

fn shift(value: &BigInt, amount: i64, left: bool) -> BigInt {
    let left = if amount < 0 { !left } else { left };
    let n = amount.unsigned_abs() as usize;
    if left {
        value << n
    } else {
        // Arithmetic shift (floor), like .NET BigInteger.
        value >> n
    }
}

fn integer_op(ctx: &mut Context<'_>, span: Span, op: BinaryOp, l: BigInt, r: BigInt) -> Result<Value> {
    use BinaryOp::*;
    let fit = convert::fit_bigint;
    Ok(match op {
        Add => fit(check_bits(span, op, &l + &r)?),
        Subtract => fit(check_bits(span, op, &l - &r)?),
        Multiply => {
            if bit_length(&l) + bit_length(&r) > MAX_BIGINT_BITS + 1 {
                return Err(too_large(span, op));
            }
            fit(check_bits(span, op, &l * &r)?)
        }
        Divide => Value::Double(convert::bigint_to_f64(&l) / convert::bigint_to_f64(&r)),
        DivideRound => {
            if r.is_zero() {
                return Err(RuntimeError::new(span, DIVIDE_BY_ZERO));
            }
            fit(&l / &r)
        }
        Modulus => {
            if r.is_zero() {
                return Err(RuntimeError::new(span, DIVIDE_BY_ZERO));
            }
            fit(&l % &r)
        }
        ShiftLeft => {
            let s = shift_amount(ctx, span, &r)?;
            if s > 0 && !l.is_zero() && bit_length(&l) + s as u64 > MAX_BIGINT_BITS {
                return Err(too_large(span, op));
            }
            fit(shift(&l, s, true))
        }
        ShiftRight => {
            let s = shift_amount(ctx, span, &r)?;
            if s < 0 && !l.is_zero() && bit_length(&l) + s.unsigned_abs() > MAX_BIGINT_BITS {
                return Err(too_large(span, op));
            }
            fit(shift(&l, s, false))
        }
        Power => {
            if r.is_negative() {
                Value::Double(convert::bigint_to_f64(&l).powf(convert::bigint_to_f64(&r)))
            } else {
                fit(power(ctx, span, &l, &r)?)
            }
        }
        BinaryOr => fit(&l | &r),
        BinaryAnd => fit(&l & &r),
        CompareEqual => Value::Bool(l == r),
        CompareNotEqual => Value::Bool(l != r),
        CompareGreater => Value::Bool(l > r),
        CompareLess => Value::Bool(l < r),
        CompareGreaterOrEqual => Value::Bool(l >= r),
        CompareLessOrEqual => Value::Bool(l <= r),
        RangeInclude | RangeExclude => {
            let inclusive = op == RangeInclude;
            let limit = ctx.limits.loop_limit;
            if limit > 0 {
                let mut size = (&r - &l).abs();
                if inclusive {
                    size += 1;
                }
                if size > BigInt::from(limit) {
                    return Err(RuntimeError::limit(span, format!("Range expression exceeds LoopLimit `{limit}`.")));
                }
            }
            // Lazy whatever the bounds: no value is computed or stored here,
            // so even `0..100000000000000000000` with every limit disabled
            // costs nothing until it is enumerated.
            Value::Range(Range::from_bigint(l, r, inclusive))
        }
        _ => {
            return Err(RuntimeError::new(
                span,
                format!("The operator `{}` is not implemented for long<->long", op.as_str()),
            ));
        }
    })
}

fn power(ctx: &mut Context<'_>, span: Span, l: &BigInt, r: &BigInt) -> Result<BigInt> {
    if l.abs() <= BigInt::one() {
        return Ok(if l.is_zero() {
            if r.is_zero() { BigInt::one() } else { BigInt::zero() }
        } else if l.is_one() || r.is_even() {
            BigInt::one()
        } else {
            -BigInt::one()
        });
    }
    let exponent = r.to_u64().filter(|e| *e <= MAX_BIGINT_BITS);
    let Some(exponent) = exponent else {
        return Err(too_large(span, BinaryOp::Power));
    };
    if (bit_length(l) - 1).saturating_mul(exponent) + 1 > MAX_BIGINT_BITS {
        return Err(too_large(span, BinaryOp::Power));
    }
    ctx.check_cancelled(span)?;
    let result = num_traits::pow::Pow::pow(l, exponent);
    check_bits(span, BinaryOp::Power, result)
}

fn double_op(span: Span, op: BinaryOp, l: f64, r: f64) -> Result<Value> {
    use BinaryOp::*;
    Ok(match op {
        Add => Value::Double(l + r),
        Subtract => Value::Double(l - r),
        Multiply => Value::Double(l * r),
        Divide => Value::Double(l / r),
        DivideRound => Value::Double(round_half_even(l / r)),
        ShiftLeft => Value::Double(l * 2f64.powf(r)),
        ShiftRight => Value::Double(l / 2f64.powf(r)),
        Power => Value::Double(dotnet_pow(l, r)),
        Modulus => Value::Double(l % r),
        CompareEqual => Value::Bool(l == r),
        CompareNotEqual => Value::Bool(l != r),
        CompareGreater => Value::Bool(l > r),
        CompareLess => Value::Bool(l < r),
        CompareGreaterOrEqual => Value::Bool(l >= r),
        CompareLessOrEqual => Value::Bool(l <= r),
        _ => {
            return Err(RuntimeError::new(
                span,
                format!("The operator `{}` is not implemented for double<->double", op.as_str()),
            ));
        }
    })
}

/// `Math.Pow` (IEEE `pow`, identical to Rust's `powf` except `1^NaN`).
fn dotnet_pow(l: f64, r: f64) -> f64 {
    l.powf(r)
}

fn float_op(span: Span, op: BinaryOp, l: f32, r: f32) -> Result<Value> {
    use BinaryOp::*;
    Ok(match op {
        Add => Value::Float(l + r),
        Subtract => Value::Float(l - r),
        Multiply => Value::Float(l * r),
        Divide => Value::Float(l / r),
        DivideRound => Value::Float((l / r) as i32 as f32),
        Power => Value::Float(f64::from(l).powf(f64::from(r)) as f32),
        ShiftLeft => Value::Float(l * 2f64.powf(f64::from(r)) as f32),
        ShiftRight => Value::Float(l / 2f64.powf(f64::from(r)) as f32),
        Modulus => Value::Float(l % r),
        CompareEqual => Value::Bool(l == r),
        CompareNotEqual => Value::Bool(l != r),
        CompareGreater => Value::Bool(l > r),
        CompareLess => Value::Bool(l < r),
        CompareGreaterOrEqual => Value::Bool(l >= r),
        CompareLessOrEqual => Value::Bool(l <= r),
        _ => {
            return Err(RuntimeError::new(
                span,
                format!("The operator `{}` is not implemented for float<->float", op.as_str()),
            ));
        }
    })
}

fn decimal_op(span: Span, op: BinaryOp, l: Decimal, r: Decimal) -> Result<Value> {
    use BinaryOp::*;
    let overflow = || RuntimeError::new(span, DECIMAL_OVERFLOW);
    let from_f64 = |v: f64| Decimal::from_f64(v).ok_or_else(overflow);
    Ok(match op {
        Add => Value::Decimal(l.checked_add(r).ok_or_else(overflow)?),
        Subtract => Value::Decimal(l.checked_sub(r).ok_or_else(overflow)?),
        Multiply => Value::Decimal(l.checked_mul(r).ok_or_else(overflow)?),
        Divide => {
            if r.is_zero() {
                return Err(RuntimeError::new(span, DIVIDE_BY_ZERO));
            }
            Value::Decimal(l.checked_div(r).ok_or_else(overflow)?)
        }
        DivideRound => {
            if r.is_zero() {
                return Err(RuntimeError::new(span, DIVIDE_BY_ZERO));
            }
            let q = l.checked_div(r).ok_or_else(overflow)?;
            Value::Decimal(q.round_dp_with_strategy(0, RoundingStrategy::MidpointNearestEven))
        }
        ShiftLeft => {
            let factor = from_f64(2f64.powf(r.to_f64().unwrap_or(0.0)))?;
            Value::Decimal(l.checked_mul(factor).ok_or_else(overflow)?)
        }
        ShiftRight => {
            let factor = from_f64(2f64.powf(r.to_f64().unwrap_or(0.0)))?;
            if factor.is_zero() {
                return Err(RuntimeError::new(span, DIVIDE_BY_ZERO));
            }
            Value::Decimal(l.checked_div(factor).ok_or_else(overflow)?)
        }
        Power => {
            let v = l.to_f64().unwrap_or(0.0).powf(r.to_f64().unwrap_or(0.0));
            Value::Decimal(from_f64(v)?)
        }
        Modulus => {
            if r.is_zero() {
                return Err(RuntimeError::new(span, DIVIDE_BY_ZERO));
            }
            Value::Decimal(l.checked_rem(r).ok_or_else(overflow)?)
        }
        CompareEqual => Value::Bool(l == r),
        CompareNotEqual => Value::Bool(l != r),
        CompareGreater => Value::Bool(l > r),
        CompareLess => Value::Bool(l < r),
        CompareGreaterOrEqual => Value::Bool(l >= r),
        CompareLessOrEqual => Value::Bool(l <= r),
        _ => {
            return Err(RuntimeError::new(
                span,
                format!("The operator `{}` is not implemented for decimal<->decimal", op.as_str()),
            ));
        }
    })
}

/// Evaluates a unary operator (`!`, `-`, `+`, `^`; `@` is handled by the
/// interpreter).
pub fn unary(ctx: &mut Context<'_>, span: Span, op: UnaryOp, value: Value) -> Result<Value> {
    match op {
        UnaryOp::Not => Ok(Value::Bool(!convert::to_bool(&value))),
        UnaryOp::Negate | UnaryOp::Plus => {
            let negate = op == UnaryOp::Negate;
            if value.is_null() {
                return Err(RuntimeError::new(span, format!("Operator `{}` is not supported", op.as_str())));
            }
            if !negate && value.is_number() {
                return Ok(value);
            }
            Ok(match value {
                Value::Int(i) => match i32::try_from(i) {
                    Ok(small) => Value::Int(i64::from(small.wrapping_neg())),
                    // the literal `-2147483648` is a `long` negated
                    Err(_) => Value::long(i.wrapping_neg()),
                },
                Value::Long(i) => Value::long(-i64::from(i)),
                Value::Double(d) => Value::Double(-d),
                Value::Float(f) => Value::Float(-f),
                Value::Decimal(d) => Value::Decimal(-d),
                Value::BigInt(b) => Value::BigInt(Arc::new(-&*b)),
                other => {
                    let shown = display_for_error(ctx, &other);
                    return Err(RuntimeError::new(
                        span,
                        format!(
                            "Unexpected value `{shown} / Type: {}`. Cannot negate(-)/positive(+) a non-numeric value",
                            other.type_name()
                        ),
                    ));
                }
            })
        }
        UnaryOp::ParametersExpand | UnaryOp::FunctionAlias => Ok(value),
    }
}

/// Shorthand to build a string value.
pub fn string_value(text: impl Into<Arc<str>>) -> Value {
    Value::String(text.into())
}

#[cfg(test)]
mod tests {
    //! Property tests for the numeric operators and conversions. The exact
    //! expectations come from Scriban 7.6.1 behavior confirmed with the
    //! oracle: integer `+ - *` are exact (int → long → BigInteger), `//` and
    //! `%` truncate toward zero, division by zero is an error, and decimal
    //! overflow is an error.

    use std::sync::Arc;

    use num_bigint::BigInt;
    use proptest::prelude::*;
    use rust_decimal::Decimal;
    use scribra_syntax::Span;
    use scribra_syntax::ast::{BinaryOp, UnaryOp};

    use super::{binary, unary, values_equal};
    use crate::context::{Context, Environment};
    use crate::convert;
    use crate::value::{Range, Value};

    fn ctx() -> Context<'static> {
        Context::new(Arc::new(Environment::default()), Box::new(String::new()))
    }

    fn eval(op: BinaryOp, l: Value, r: Value) -> crate::Result<Value> {
        binary(&mut ctx(), Span::default(), op, Span::default(), l, Span::default(), r)
    }

    /// Same variant and same value (`Value` has no `PartialEq`).
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Long(x), Value::Long(y)) => x == y,
            (Value::BigInt(x), Value::BigInt(y)) => x == y,
            (Value::Double(x), Value::Double(y)) => x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()),
            (Value::Decimal(x), Value::Decimal(y)) => x == y,
            (Value::Bool(x), Value::Bool(y)) => x == y,
            _ => false,
        }
    }

    fn exact(value: BigInt) -> Value {
        Value::from_bigint(value)
    }

    /// Integers biased toward the interesting boundaries.
    fn int() -> impl Strategy<Value = i64> {
        prop_oneof![
            any::<i64>(),
            any::<i32>().prop_map(i64::from),
            -1000i64..1000,
            prop::sample::select(vec![
                0,
                1,
                -1,
                i64::from(i32::MAX),
                i64::from(i32::MIN),
                i64::from(i32::MAX) + 1,
                i64::from(i32::MIN) - 1,
                i64::MAX,
                i64::MIN,
                i64::MAX - 1,
                i64::MIN + 1,
            ]),
        ]
    }

    /// Integers outside the `i64` range.
    fn big() -> impl Strategy<Value = BigInt> {
        (any::<i64>(), any::<u32>(), any::<bool>()).prop_map(|(low, high, negative)| {
            let magnitude: BigInt =
                (BigInt::from(high) + 1) * (BigInt::from(i64::MAX) + 1) + BigInt::from(low.unsigned_abs());
            if negative { -magnitude } else { magnitude }
        })
    }

    fn decimal() -> impl Strategy<Value = Decimal> {
        prop_oneof![
            (any::<i64>(), 0u32..=28).prop_map(|(m, scale)| Decimal::new(m, scale)),
            Just(Decimal::MAX),
            Just(Decimal::MIN),
            Just(Decimal::ZERO),
        ]
    }

    /// Any numeric value.
    fn number() -> impl Strategy<Value = Value> {
        prop_oneof![
            int().prop_map(Value::Int),
            big().prop_map(Value::from_bigint),
            any::<f64>().prop_map(Value::Double),
            decimal().prop_map(Value::Decimal),
        ]
    }

    proptest! {
        #[test]
        fn integer_add_sub_mul_are_exact(a in int(), b in int()) {
            let (x, y) = (BigInt::from(a), BigInt::from(b));
            for (op, expected) in [
                (BinaryOp::Add, &x + &y),
                (BinaryOp::Subtract, &x - &y),
                (BinaryOp::Multiply, &x * &y),
            ] {
                let result = eval(op, Value::Int(a), Value::Int(b)).expect("integer arithmetic never fails");
                prop_assert!(same(&result, &exact(expected.clone())), "{a} {op:?} {b} = {result:?}, expected {expected}");
            }
        }

        #[test]
        fn big_integer_arithmetic_is_exact(a in big(), b in int()) {
            let y = BigInt::from(b);
            let left = Value::from_bigint(a.clone());
            for (op, expected) in [
                (BinaryOp::Add, &a + &y),
                (BinaryOp::Subtract, &a - &y),
                (BinaryOp::Multiply, &a * &y),
            ] {
                let result = eval(op, left.clone(), Value::Int(b)).expect("big integer arithmetic");
                prop_assert!(same(&result, &exact(expected.clone())), "{a} {op:?} {b} = {result:?}");
            }
        }

        #[test]
        fn integer_division_and_remainder_truncate(a in int(), b in int()) {
            prop_assume!(b != 0 && !(a == i64::MIN && b == -1));
            let quotient = eval(BinaryOp::DivideRound, Value::Int(a), Value::Int(b)).expect("division");
            prop_assert!(same(&quotient, &Value::Int(a / b)), "{a} // {b} = {quotient:?}");
            let remainder = eval(BinaryOp::Modulus, Value::Int(a), Value::Int(b)).expect("remainder");
            prop_assert!(same(&remainder, &Value::Int(a % b)), "{a} % {b} = {remainder:?}");
            // a == q * b + r, with the remainder taking the dividend's sign.
            prop_assert_eq!(BigInt::from(a / b) * b + a % b, BigInt::from(a));
        }

        #[test]
        fn integer_true_division_is_a_double(a in -(1i64 << 53)..(1i64 << 53), b in -(1i64 << 53)..(1i64 << 53)) {
            // Operands exactly representable as doubles (larger `long`s go
            // through .NET's truncating conversion; see the example test).
            prop_assume!(b != 0);
            let result = eval(BinaryOp::Divide, Value::Int(a), Value::Int(b)).expect("division");
            prop_assert!(same(&result, &Value::Double(a as f64 / b as f64)), "{a} / {b} = {result:?}");
        }

        #[test]
        fn dividing_by_integer_zero_is_an_error(a in int()) {
            prop_assert!(eval(BinaryOp::DivideRound, Value::Int(a), Value::Int(0)).is_err());
            prop_assert!(eval(BinaryOp::Modulus, Value::Int(a), Value::Int(0)).is_err());
        }

        #[test]
        fn extreme_quotients_never_panic(a in prop::sample::select(vec![i64::MIN, i64::MAX]), b in prop::sample::select(vec![-1i64, 1])) {
            for op in [BinaryOp::Divide, BinaryOp::DivideRound, BinaryOp::Modulus, BinaryOp::Power] {
                let _ = eval(op, Value::Int(a), Value::Int(b));
            }
        }

        #[test]
        fn negation_is_exact_except_dotnet_minimum_wraparound(a in int()) {
            let result = unary(&mut ctx(), Span::default(), UnaryOp::Negate, Value::Int(a)).expect("negation");
            // C# negation is unchecked: `-int.MinValue` and `-long.MinValue`
            // wrap to themselves. A `long` stays one, even when the result
            // fits in an `int` (the literal `-2147483648`).
            let expected = match i32::try_from(a) {
                Ok(small) => Value::from(small.wrapping_neg()),
                Err(_) => Value::long(a.wrapping_neg()),
            };
            prop_assert!(same(&result, &expected), "-({a}) = {result:?}");
        }

        #[test]
        fn integer_comparisons_follow_the_integer_order(a in int(), b in int()) {
            for (op, expected) in [
                (BinaryOp::CompareEqual, a == b),
                (BinaryOp::CompareNotEqual, a != b),
                (BinaryOp::CompareLess, a < b),
                (BinaryOp::CompareLessOrEqual, a <= b),
                (BinaryOp::CompareGreater, a > b),
                (BinaryOp::CompareGreaterOrEqual, a >= b),
            ] {
                let result = eval(op, Value::Int(a), Value::Int(b)).expect("comparison");
                prop_assert!(same(&result, &Value::Bool(expected)), "{a} {op:?} {b}");
            }
        }

        #[test]
        fn comparisons_across_int_and_bigint_follow_the_integer_order(a in int(), b in big()) {
            let x = BigInt::from(a);
            let right = Value::from_bigint(b.clone());
            let less = eval(BinaryOp::CompareLess, Value::Int(a), right.clone()).expect("comparison");
            prop_assert!(same(&less, &Value::Bool(x < b)));
            let greater = eval(BinaryOp::CompareGreater, Value::Int(a), right.clone()).expect("comparison");
            prop_assert!(same(&greater, &Value::Bool(x > b)));
            let equal = eval(BinaryOp::CompareEqual, Value::Int(a), right).expect("comparison");
            prop_assert!(same(&equal, &Value::Bool(false)));
        }

        #[test]
        fn integers_compare_equal_to_their_exact_double_and_decimal(a in -(1i64 << 53)..(1i64 << 53)) {
            for other in [Value::Double(a as f64), Value::Decimal(Decimal::from(a))] {
                let equal = eval(BinaryOp::CompareEqual, Value::Int(a), other.clone()).expect("comparison");
                prop_assert!(same(&equal, &Value::Bool(true)), "{a} == {other:?}");
                // `values_equal` is .NET `object.Equals`, which compares the
                // type too (`[0, 0.0] | array.uniq` keeps both).
                prop_assert!(!values_equal(&Value::Int(a), &other));
            }
        }

        #[test]
        fn equality_is_symmetric(a in number(), b in number()) {
            prop_assert_eq!(values_equal(&a, &b), values_equal(&b, &a), "{:?} vs {:?}", a, b);
        }

        #[test]
        fn equality_is_reflexive_except_nan(a in number()) {
            let nan = matches!(a, Value::Double(d) if d.is_nan());
            prop_assert_eq!(values_equal(&a, &a), !nan, "{:?}", a);
        }

        #[test]
        fn numeric_operators_never_panic(a in number(), b in number()) {
            for op in [
                BinaryOp::Add,
                BinaryOp::Subtract,
                BinaryOp::Multiply,
                BinaryOp::Divide,
                BinaryOp::DivideRound,
                BinaryOp::Modulus,
                BinaryOp::CompareLess,
                BinaryOp::CompareEqual,
                BinaryOp::BinaryAnd,
                BinaryOp::BinaryOr,
            ] {
                let _ = eval(op, a.clone(), b.clone());
            }
        }

        #[test]
        fn decimal_arithmetic_is_checked(a in decimal(), b in decimal()) {
            for (op, expected) in [
                (BinaryOp::Add, a.checked_add(b)),
                (BinaryOp::Subtract, a.checked_sub(b)),
                (BinaryOp::Multiply, a.checked_mul(b)),
            ] {
                let result = eval(op, Value::Decimal(a), Value::Decimal(b));
                match expected {
                    Some(r) => {
                        let value = result.expect("in-range decimal arithmetic");
                        prop_assert!(same(&value, &Value::Decimal(r)), "{a} {op:?} {b} = {value:?}, expected {r}");
                    }
                    None => prop_assert!(result.is_err(), "{a} {op:?} {b} should overflow"),
                }
            }
        }

        #[test]
        fn int_and_decimal_promote_to_decimal(a in any::<i32>(), b in decimal()) {
            let result = eval(BinaryOp::Add, Value::Int(i64::from(a)), Value::Decimal(b));
            match Decimal::from(a).checked_add(b) {
                Some(r) => prop_assert!(same(&result.expect("decimal sum"), &Value::Decimal(r))),
                None => prop_assert!(result.is_err()),
            }
        }

        #[test]
        fn integer_conversions_round_trip(a in int()) {
            let v = Value::Int(a);
            prop_assert_eq!(convert::to_long(Span::default(), &v).ok(), Some(a));
            prop_assert_eq!(convert::to_int(Span::default(), &v).ok(), i32::try_from(a).ok());
            prop_assert_eq!(convert::to_bigint_opt(&v), Some(BigInt::from(a)));
            prop_assert_eq!(convert::to_decimal_opt(&v), Some(Decimal::from(a)));
            prop_assert_eq!(convert::to_double_opt(&v), Some(a as f64));
            prop_assert!(same(&convert::fit_bigint(BigInt::from(a)), &v));
        }

        #[test]
        fn big_integers_never_fit_in_an_int(b in big()) {
            let v = convert::fit_bigint(b.clone());
            prop_assert!(matches!(&v, Value::BigInt(x) if **x == b));
            prop_assert!(convert::to_long(Span::default(), &v).is_err());
            prop_assert_eq!(convert::to_bigint_opt(&v), Some(b));
        }

        #[test]
        fn ranges_compute_their_values(start in int(), len in 0u32..50, descending in any::<bool>(), offset in big()) {
            // Small ranges, over `i64` bounds and shifted beyond them.
            for base in [BigInt::from(start), BigInt::from(start) + offset] {
                let end = if descending { &base - len } else { &base + len };
                let range = Range::from_bigint(base.clone(), end, true);
                prop_assert_eq!(range.len(), len as usize + 1);
                let values: Vec<Value> = range.iter().collect();
                prop_assert_eq!(values.len(), range.len());
                for (i, value) in values.iter().enumerate() {
                    let expected = if descending { &base - i } else { &base + i };
                    prop_assert!(same(value, &exact(expected)));
                }
                prop_assert!(range.get(range.len()).is_none());
            }
        }
    }

    /// Results confirmed with the Scriban 7.6.1 oracle.
    #[test]
    fn dotnet_edge_cases() {
        let long_max = Value::Int(i64::MAX);
        let quotient = eval(BinaryOp::Divide, Value::Int(1), long_max).expect("division");
        assert!(same(&quotient, &Value::Double(1.0842021724855047e-19)), "{quotient:?}");
        let quotient = eval(BinaryOp::Divide, Value::Int(9007199254740993), Value::Int(1)).expect("division");
        assert!(same(&quotient, &Value::Double(9007199254740992.0)), "{quotient:?}");
        let negated =
            unary(&mut ctx(), Span::default(), UnaryOp::Negate, Value::Int(i64::from(i32::MIN))).expect("negation");
        assert!(same(&negated, &Value::Int(i64::from(i32::MIN))));
        assert!(eval(BinaryOp::Add, Value::Decimal(Decimal::MAX), Value::Decimal(Decimal::ONE)).is_err());
    }

    #[test]
    fn huge_ranges_are_lazy() {
        let start = BigInt::from(0);
        let end: BigInt = "100000000000000000000".parse().expect("number");
        let range = Range::from_bigint(start, end.clone(), true);
        assert_eq!(range.len(), usize::MAX);
        assert!(same(&range.count(), &exact(end + 1)));
        assert!(same(&range.get(5).expect("value"), &Value::Int(5)));
        // Counting from the end stays exact past `usize::MAX`.
        let last: BigInt = "99999999999999999999".parse().expect("number");
        assert!(same(&range.get_from_end(1).expect("value"), &exact(last)));
        let down = Range::new(10, 1, true);
        assert!(same(&down.get_from_end(0).expect("value"), &Value::Int(1)));
        assert!(same(&Range::new(i64::MIN, i64::MAX, true).get_from_end(0).expect("value"), &Value::Int(i64::MAX)));
        assert!(Range::new(1, 1, false).get_from_end(0).is_none());
    }
}
