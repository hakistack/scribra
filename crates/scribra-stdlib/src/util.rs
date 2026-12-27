//! Helpers shared by the builtin namespaces.

use std::cmp::Ordering;

use num_bigint::BigInt;
use scribra_runtime::{
    Args, Array, Context, Effects, Function, Object, ParamInfo, ParamKind, Result, RuntimeError, Signature, Span,
    Value, VarParams,
};

/// A parameter declaration: name, kind, optional default and whether
/// `null` is accepted.
pub(crate) type P = (&'static str, ParamKind, Option<Value>, bool);

/// Required parameter.
pub(crate) fn req(name: &'static str, kind: ParamKind) -> P {
    (name, kind, None, true)
}

/// Required parameter rejecting `null` (a non-nullable .NET parameter).
pub(crate) fn req_nn(name: &'static str, kind: ParamKind) -> P {
    (name, kind, None, false)
}

/// Optional parameter.
pub(crate) fn opt(name: &'static str, kind: ParamKind, default: impl Into<Value>) -> P {
    (name, kind, Some(default.into()), true)
}

/// A namespace under construction. Functions are read-only members, like
/// the reference engine's imported methods.
pub(crate) struct Ns {
    object: Object,
    prefix: &'static str,
}

impl Ns {
    pub(crate) fn new(prefix: &'static str) -> Self {
        Self { object: Object::new(), prefix }
    }

    fn signature(params: &[P], var: VarParams) -> Signature {
        let params: Vec<ParamInfo> = params
            .iter()
            .map(|(name, kind, default, nullable)| ParamInfo {
                name: (*name).into(),
                kind: *kind,
                default: default.clone(),
                nullable: *nullable,
            })
            .collect();
        let mut sig = Signature::new(params);
        sig.var_params = var;
        if var == VarParams::LastParameter && sig.required == sig.params.len() && sig.required > 0 {
            sig.required -= 1;
        }
        sig
    }

    fn insert(&self, name: &'static str, function: Function) {
        self.object.insert(name, Value::Function(function));
        self.object.set_member_readonly(name, true);
    }

    /// Adds a function returning a value.
    pub(crate) fn add(
        &self,
        name: &'static str,
        params: &[P],
        f: impl Fn(&mut Context<'_>, &mut Args) -> Result<Value> + Send + Sync + 'static,
    ) {
        let full = format!("{}.{name}", self.prefix);
        self.insert(
            name,
            Function::host(full, Self::signature(params, VarParams::None), f).with_effects(Effects::Pure),
        );
    }

    /// Adds a function whose last parameter collects extra arguments.
    pub(crate) fn add_rest(
        &self,
        name: &'static str,
        params: &[P],
        f: impl Fn(&mut Context<'_>, &mut Args) -> Result<Value> + Send + Sync + 'static,
    ) {
        let full = format!("{}.{name}", self.prefix);
        self.insert(
            name,
            Function::host(full, Self::signature(params, VarParams::LastParameter), f).with_effects(Effects::Pure),
        );
    }

    /// Adds a constant member (read-only when `readonly`).
    pub(crate) fn constant(&self, name: &'static str, value: Value, readonly: bool) {
        self.object.insert(name, value);
        if readonly {
            self.object.set_member_readonly(name, true);
        }
    }

    pub(crate) fn finish(self) -> Object {
        self.object
    }
}

/// The string of a converted `string` argument (`None` for `null`).
pub(crate) fn opt_str(value: &Value) -> Option<&str> {
    match value {
        Value::String(s) => Some(s),
        _ => None,
    }
}

/// The string of a converted `string` argument (`""` for `null`).
pub(crate) fn str_or_empty(value: &Value) -> &str {
    opt_str(value).unwrap_or("")
}

/// An `int` argument (already converted).
pub(crate) fn int_arg(value: &Value) -> i64 {
    match value {
        Value::Int(i) => *i,
        _ => 0,
    }
}

/// A `double` argument (already converted).
pub(crate) fn f64_arg(value: &Value) -> f64 {
    match value {
        Value::Double(d) => *d,
        Value::Int(i) => *i as f64,
        _ => 0.0,
    }
}

/// An error raised by a builtin at the call site (a .NET exception
/// escaping a builtin in the reference engine).
pub(crate) fn fail(args: &Args, message: impl Into<String>) -> RuntimeError {
    args.call_error(message)
}

/// `VerifyResultStringLength` of the reference engine.
pub(crate) fn verify_len(ctx: &Context<'_>, args: &Args, length: u64) -> Result<()> {
    let limit = ctx.limits.limit_to_string;
    if limit > 0 && length > limit as u64 {
        return Err(RuntimeError::limit(
            args.span(),
            format!("The resulting string length exceeds the configured LimitToString `{limit}`."),
        ));
    }
    Ok(())
}

/// Length in UTF-16 code units (.NET `string.Length`).
pub(crate) fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// UTF-16 code units of a string.
pub(crate) fn to_utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A string from UTF-16 code units (lone surrogates become U+FFFD).
pub(crate) fn from_utf16(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Iterates an enumerable argument (array, range, string characters,
/// object members as `{key, value}`), counting each item against the loop
/// budget like the reference builtins.
/// Counts `len` items against the loop budget, as [`enumerate`] does, for
/// builtins that read an array in place instead of copying it.
pub(crate) fn count_items(ctx: &mut Context<'_>, span: Span, len: usize) -> Result<()> {
    ctx.enter_loop_scope();
    let result = ctx.step_loop_internal(span, len as u64);
    ctx.exit_loop_scope();
    result
}

pub(crate) fn enumerate(ctx: &mut Context<'_>, span: Span, value: &Value) -> Result<Vec<Value>> {
    let items: Vec<Value> = match value {
        Value::Array(a) => a.to_vec(),
        Value::Range(r) => {
            ctx.check_materializable(span, r)?;
            let mut items = Vec::new();
            ctx.enter_loop_scope();
            for value in r.iter() {
                if let Err(e) = ctx.step_loop_internal(span, 1) {
                    ctx.exit_loop_scope();
                    return Err(e);
                }
                items.push(value);
            }
            ctx.exit_loop_scope();
            return Ok(items);
        }
        Value::String(s) => s.chars().map(|c| Value::from(c.to_string())).collect(),
        Value::Object(o) => o
            .entries()
            .into_iter()
            .map(|(k, v)| {
                let pair = Object::new();
                pair.insert("key", Value::String(k));
                pair.insert("value", v);
                Value::Object(pair)
            })
            .collect(),
        _ => Vec::new(),
    };
    ctx.enter_loop_scope();
    let result = ctx.step_loop_internal(span, items.len() as u64);
    ctx.exit_loop_scope();
    result.map(|()| items)
}

/// A new array registered with the render (for cycle collection).
pub(crate) fn array(ctx: &mut Context<'_>, items: Vec<Value>) -> Value {
    Value::Array(ctx.new_array(items))
}

/// A new lazy-sequence array (`ScriptRange` in the reference engine).
pub(crate) fn iterator(ctx: &mut Context<'_>, items: Vec<Value>) -> Value {
    let array = Array::new_iterator(items);
    ctx.keep_alive(Value::Array(array.clone()));
    Value::Array(array)
}

/// .NET `object.Equals` between two boxed values: same runtime type and
/// equal value; reference equality for collections.
pub(crate) fn dotnet_equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y && is_i32(*x) == is_i32(*y),
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::Double(x), Value::Double(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::Float(x), Value::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::Decimal(x), Value::Decimal(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::DateTime(x), Value::DateTime(y)) => x == y,
        (Value::TimeSpan(x), Value::TimeSpan(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => x.ptr_eq(y),
        (Value::Object(x), Value::Object(y)) => x.ptr_eq(y),
        (Value::Function(x), Value::Function(y)) => x.ptr_eq(y),
        (Value::Range(x), Value::Range(y)) => x == y,
        (Value::Empty, Value::Empty) => true,
        _ => false,
    }
}

fn is_i32(v: i64) -> bool {
    i32::try_from(v).is_ok()
}

/// A key under which [`dotnet_equals`] values hash: values equal under
/// it have equal keys, values with different keys are never equal. `None`
/// for kinds compared by reference or by structure.
#[derive(PartialEq, Eq, Hash)]
pub(crate) enum EqKey<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Double(u64),
    String(&'a str),
}

impl<'a> EqKey<'a> {
    pub(crate) fn of(value: &'a Value) -> Option<Self> {
        Some(match value {
            Value::Null => EqKey::Null,
            Value::Bool(b) => EqKey::Bool(*b),
            // an i64 decides its own width (`is_i32`), so equal ints share it
            Value::Int(i) => EqKey::Int(*i),
            // `0.0 == -0.0`, and every NaN equals every NaN here
            Value::Double(d) if d.is_nan() => EqKey::Double(f64::NAN.to_bits()),
            Value::Double(d) => EqKey::Double(if *d == 0.0 { 0 } else { d.to_bits() }),
            Value::String(s) => EqKey::String(s),
            _ => return None,
        })
    }
}

/// Whether a value is a number (`MathFunctions.IsNumber`).
pub(crate) fn is_number(value: &Value) -> bool {
    matches!(value, Value::Int(_) | Value::BigInt(_) | Value::Double(_) | Value::Float(_) | Value::Decimal(_))
}

/// Culture-aware string comparison of the invariant culture, approximated:
/// case-insensitive first, then lowercase before uppercase, then ordinal.
pub(crate) fn culture_compare(a: &str, b: &str) -> Ordering {
    // folded lexicographic order, compared lazily (no folded copies)
    let ordering = if a.is_ascii() && b.is_ascii() {
        a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
    } else {
        a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
    };
    if ordering != Ordering::Equal {
        return ordering;
    }
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            let (xl, yl) = (x.is_lowercase(), y.is_lowercase());
            if xl != yl {
                return if xl { Ordering::Less } else { Ordering::Greater };
            }
            return x.cmp(&y);
        }
    }
    a.len().cmp(&b.len())
}

/// Exact rational value of a number (numerator, denominator).
fn exact(value: &Value) -> Option<(BigInt, BigInt)> {
    use num_traits::One;
    match value {
        Value::Int(i) => Some((BigInt::from(*i), BigInt::one())),
        Value::BigInt(b) => Some(((**b).clone(), BigInt::one())),
        Value::Decimal(d) => {
            let mantissa = BigInt::from(d.mantissa());
            let scale = d.scale();
            Some((mantissa, BigInt::from(10).pow(scale)))
        }
        Value::Double(f) => exact_f64(*f),
        Value::Float(f) => exact_f64(f64::from(*f)),
        _ => None,
    }
}

fn exact_f64(value: f64) -> Option<(BigInt, BigInt)> {
    use num_traits::One;
    if !value.is_finite() {
        return None;
    }
    let bits = value.to_bits() as i64;
    let mut exponent = ((bits >> 52) & 0x7FF) as i32;
    let mut mantissa = bits & 0xF_FFFF_FFFF_FFFF;
    if exponent == 0 {
        exponent = 1;
    } else {
        mantissa |= 1 << 52;
    }
    exponent -= 1075;
    let numerator = if bits < 0 { -BigInt::from(mantissa) } else { BigInt::from(mantissa) };
    if exponent >= 0 {
        Some((numerator << exponent as usize, BigInt::one()))
    } else {
        Some((numerator, BigInt::one() << (-exponent) as usize))
    }
}

fn float_order(value: &Value) -> i32 {
    let f = match value {
        Value::Double(d) => *d,
        Value::Float(f) => f64::from(*f),
        _ => return 0,
    };
    if f.is_nan() {
        -2
    } else if f == f64::NEG_INFINITY {
        -1
    } else if f == f64::INFINITY {
        1
    } else {
        0
    }
}

fn same_kind(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && !matches!((a, b), (Value::Int(x), Value::Int(y)) if is_i32(*x) != is_i32(*y))
}

/// `Comparer<object>.Default` with the numeric extension of `array.sort`.
/// Fails like .NET when the values are not comparable.
pub(crate) fn sort_compare(a: &Value, b: &Value) -> std::result::Result<Ordering, String> {
    match (a, b) {
        (Value::Null, Value::Null) => return Ok(Ordering::Equal),
        (Value::Null, _) => return Ok(Ordering::Less),
        (_, Value::Null) => return Ok(Ordering::Greater),
        _ => {}
    }
    // same-type numbers compare directly: exact for integers, and for two
    // finite doubles the order of the values is the order of their exact
    // rational expansions
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => return Ok(x.cmp(y)),
        (Value::Double(x), Value::Double(y)) if x.is_finite() && y.is_finite() => {
            return Ok(x.partial_cmp(y).unwrap_or(Ordering::Equal));
        }
        _ => {}
    }
    if is_number(a) && is_number(b) {
        let (oa, ob) = (float_order(a), float_order(b));
        if oa != 0 || ob != 0 {
            return Ok(oa.cmp(&ob));
        }
        if let (Some((an, ad)), Some((bn, bd))) = (exact(a), exact(b)) {
            return Ok((an * &bd).cmp(&(bn * &ad)));
        }
    }
    if !same_kind(a, b) {
        return Err(format!("Object must be of type {}.", dotnet_type_name(a)));
    }
    Ok(match (a, b) {
        (Value::String(x), Value::String(y)) => culture_compare(x, y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::DateTime(x), Value::DateTime(y)) => x.cmp(y),
        (Value::TimeSpan(x), Value::TimeSpan(y)) => x.ticks.cmp(&y.ticks),
        _ => return Err("Failed to compare two elements in the array.".to_string()),
    })
}

/// Whether [`sort_compare`] succeeds on every pair of `keys`, so sorting
/// them never meets a failing comparison.
///
/// Comparisons succeed between `null` and anything, between any two
/// numbers, and between two values of the same comparable kind (strings,
/// booleans, dates, time spans). A sort compares every pair of neighbors of
/// its result, and the non-null keys are neighbors of each other (`null`
/// sorts first), so the reference engine's sort fails exactly when two
/// non-null keys are of different kinds or of a kind that does not compare.
pub(crate) fn sortable(keys: &[Value]) -> bool {
    let class = |v: &Value| match v {
        v if is_number(v) => 1u8,
        Value::String(_) => 2,
        Value::Bool(_) => 3,
        Value::DateTime(_) => 4,
        Value::TimeSpan(_) => 5,
        _ => 0,
    };
    let mut non_null = keys.iter().filter(|v| !v.is_null());
    let Some(first) = non_null.next() else { return true };
    let first_class = class(first);
    let mut rest = non_null.peekable();
    if rest.peek().is_none() {
        return true;
    }
    first_class != 0 && rest.all(|v| class(v) == first_class)
}

/// The .NET type name of a value (for messages).
pub(crate) fn dotnet_type_name(value: &Value) -> &'static str {
    match value {
        Value::Int(i) if is_i32(*i) => "Int32",
        Value::Int(_) => "Int64",
        Value::BigInt(_) => "BigInteger",
        Value::Double(_) => "Double",
        Value::Float(_) => "Single",
        Value::Decimal(_) => "Decimal",
        Value::String(_) => "String",
        Value::Bool(_) => "Boolean",
        Value::DateTime(_) => "DateTime",
        Value::TimeSpan(_) => "TimeSpan",
        _ => "Object",
    }
}

/// `ToString()` of a .NET value when used as a parameter display
/// (`The parameter `x` is not a function`).
pub(crate) fn display(ctx: &mut Context<'_>, value: &Value) -> Result<String> {
    Ok(scribra_runtime::ops::display_for_error(ctx, value))
}

/// Lengths of runs of one repeated character in a format pattern. A run's
/// end is remembered, so asking at every position of a long run (patterns
/// that consume one character at a time) stays linear.
#[derive(Debug, Default)]
pub(crate) struct Runs {
    start: usize,
    end: usize,
}

impl Runs {
    /// The number of characters equal to `chars[i]` from `i` on.
    pub(crate) fn len_at(&mut self, chars: &[char], i: usize) -> usize {
        if !(self.start <= i && i < self.end && chars[self.start] == chars[i]) {
            let c = chars[i];
            self.start = i;
            self.end = i + chars[i..].iter().take_while(|&&x| x == c).count();
        }
        self.end - i
    }
}
