//! Function values and the host-function ABI.
//!
//! Every callable value is a [`Function`]: a user function declared in a
//! template (`func f; ...; end`, `f(x) = ...`, `do; ...; end`), a builtin
//! from the standard library, or a function registered by the host. Builtins
//! and host functions share one ABI: a [`Signature`] that drives argument
//! binding (positional, named, defaults, variadic) and conversion, and a
//! closure receiving the [`Context`] and the bound [`Args`].

use std::fmt;
use std::sync::Arc;

use scribra_syntax::ast::{Block, FunctionDecl, Literal, VarParamKind};
use scribra_syntax::{SourceFile, Span};

use crate::context::Context;
use crate::error::{Result, RuntimeError};
use crate::value::{Array, Object, Value};

/// How an argument is converted before reaching a host function. Mirrors
/// the parameter types of the reference engine's builtins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParamKind {
    /// No conversion.
    Any,
    /// Converted with the engine's string conversion (`null` stays `null`
    /// only for [`ParamKind::OptionalString`]).
    String,
    /// Like [`ParamKind::String`] but `null` is kept.
    OptionalString,

    /// Converted to a 32-bit integer (`int`).
    Int,
    /// Converted to a 64-bit integer (`long`).
    Long,
    /// Converted to a `double`.
    Double,
    /// Converted to a boolean (truthiness).
    Bool,
    /// Must be a list (array, range) or `null`.
    List,
    /// Any enumerable (.NET `IEnumerable`): arrays, ranges, strings and
    /// objects are passed as-is; other values are an error.
    Enumerable,
    /// A dictionary (.NET `IDictionary<string, object>`): objects.
    Dictionary,
    /// Must be an object or `null`.
    Object,
    /// Must be a function or `null`.
    Function,
    /// Converted to a date (strings are parsed).
    DateTime,
    /// Must be a time span or `null`.
    TimeSpan,
}

/// Description of one parameter.
#[derive(Clone, Debug)]
pub struct ParamInfo {
    /// Name used for named arguments.
    pub name: Arc<str>,
    /// Conversion applied to the argument.
    pub kind: ParamKind,
    /// Default value; a parameter with a default is optional.
    pub default: Option<Value>,
    /// Whether `null` may be passed. The reference engine rejects `null`
    /// for non-nullable parameters when the function is invoked
    /// ("Argument `x` cannot be null for function `F`.").
    pub nullable: bool,
}

impl ParamInfo {
    /// A required parameter.
    pub fn new(name: impl Into<Arc<str>>, kind: ParamKind) -> Self {
        Self { name: name.into(), kind, default: None, nullable: true }
    }

    /// Marks the parameter as rejecting `null`.
    pub fn non_null(mut self) -> Self {
        self.nullable = false;
        self
    }

    /// An optional parameter.
    pub fn optional(name: impl Into<Arc<str>>, kind: ParamKind, default: impl Into<Value>) -> Self {
        Self { name: name.into(), kind, default: Some(default.into()), nullable: true }
    }
}

/// The parameter list of a function.
#[derive(Clone, Debug, Default)]
pub struct Signature {
    /// Parameters in order.
    pub params: Vec<ParamInfo>,
    /// Number of leading parameters without default.
    pub required: usize,
    /// Variadic behavior.
    pub var_params: VarParams,
}

/// Variadic behavior of a function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VarParams {
    /// Fixed parameters.
    #[default]
    None,
    /// Any number of arguments, passed as-is (`$0..$n`, `$`).
    Direct,
    /// Extra arguments are collected into an array in the last parameter.
    LastParameter,
}

impl From<VarParamKind> for VarParams {
    fn from(kind: VarParamKind) -> Self {
        match kind {
            VarParamKind::None => VarParams::None,
            VarParamKind::Direct => VarParams::Direct,
            VarParamKind::LastParameter => VarParams::LastParameter,
        }
    }
}

impl Signature {
    /// Builds a signature from parameters; `required` is computed from the
    /// leading parameters without default.
    pub fn new(params: Vec<ParamInfo>) -> Self {
        let required = params.iter().take_while(|p| p.default.is_none()).count();
        Self { params, required, var_params: VarParams::None }
    }

    /// A signature accepting any arguments.
    pub fn variadic() -> Self {
        Self { params: Vec::new(), required: 0, var_params: VarParams::Direct }
    }

    /// Makes the last parameter collect extra arguments.
    pub fn with_rest(mut self) -> Self {
        self.var_params = VarParams::LastParameter;
        if self.required == self.params.len() && self.required > 0 {
            self.required -= 1;
        }
        self
    }

    pub(crate) fn param(&self, index: usize) -> Option<&ParamInfo> {
        if self.params.is_empty() {
            return None;
        }
        self.params.get(index.min(self.params.len() - 1))
    }

    pub(crate) fn index_of(&self, name: &str) -> Option<usize> {
        self.params.iter().position(|p| &*p.name == name)
    }
}

/// The arguments bound for a host-function call.
#[derive(Debug)]
pub struct Args {
    values: Vec<Value>,
    spans: Vec<Span>,
    /// Extra named arguments for [`VarParams::Direct`] functions.
    named: Option<Object>,
    span: Span,
}

impl Args {
    pub(crate) fn new(values: Vec<Value>, spans: Vec<Span>, named: Option<Object>, span: Span) -> Self {
        Self { values, spans, named, span }
    }

    /// Creates arguments for a direct call from the host.
    pub fn from_values(values: Vec<Value>) -> Self {
        Self { values, spans: Vec::new(), named: None, span: Span::default() }
    }

    /// Number of arguments written at the call site (the rest are
    /// defaults).
    pub fn passed(&self) -> usize {
        self.spans.len()
    }

    /// Number of bound arguments.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// `true` without arguments.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The argument at `index` (`null` when missing).
    pub fn get(&self, index: usize) -> &Value {
        static NULL: Value = Value::Null;
        self.values.get(index).unwrap_or(&NULL)
    }

    /// Takes the argument at `index`, leaving `null`.
    pub fn take(&mut self, index: usize) -> Value {
        self.values.get_mut(index).map(std::mem::take).unwrap_or_default()
    }

    /// All arguments.
    pub fn values(&self) -> &[Value] {
        &self.values
    }

    /// Consumes the arguments.
    pub fn into_values(self) -> Vec<Value> {
        self.values
    }

    /// The vectors behind the arguments, for reuse by the next call.
    pub(crate) fn into_buffers(self) -> (Vec<Value>, Vec<Span>) {
        (self.values, self.spans)
    }

    /// Extra named arguments (only for [`VarParams::Direct`] functions).
    pub fn named(&self) -> Option<&Object> {
        self.named.as_ref()
    }

    /// The span of the whole call.
    pub fn span(&self) -> Span {
        self.span
    }

    /// The span of argument `index`, or of the call when unknown.
    pub fn arg_span(&self, index: usize) -> Span {
        self.spans.get(index).copied().unwrap_or(self.span)
    }

    /// An error located on argument `index`.
    pub fn error(&self, index: usize, message: impl Into<String>) -> RuntimeError {
        RuntimeError::new(self.arg_span(index), message)
    }

    /// An error located on the call.
    pub fn call_error(&self, message: impl Into<String>) -> RuntimeError {
        RuntimeError::new(self.span, message)
    }
}

/// Signature of a host-function implementation.
pub type HostFn = dyn Fn(&mut Context<'_>, &mut Args) -> Result<Value> + Send + Sync;

/// A native function exposed to templates.
pub struct HostFunction {
    name: Arc<str>,
    pub(crate) signature: Signature,
    returns_value: bool,
    imp: Box<HostFn>,
}

impl fmt::Debug for HostFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostFunction")
            .field("name", &self.name)
            .field("signature", &self.signature)
            .finish_non_exhaustive()
    }
}

pub(crate) enum FunctionKind {
    /// A function declared in a template.
    Script { decl: Arc<FunctionDecl> },
    /// A builtin or host function.
    Host(HostFunction),
    /// The block passed by `wrap` (`$$`).
    Block { block: Arc<Block>, source: SourceFile },
}

/// A callable value.
#[derive(Clone)]
pub struct Function(pub(crate) Arc<FunctionKind>);

impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Function({})", self.name())
    }
}

impl Function {
    /// Creates a host function from a signature and an implementation.
    pub fn host(
        name: impl Into<Arc<str>>,
        signature: Signature,
        imp: impl Fn(&mut Context<'_>, &mut Args) -> Result<Value> + Send + Sync + 'static,
    ) -> Function {
        Function(Arc::new(FunctionKind::Host(HostFunction {
            name: name.into(),
            signature,
            returns_value: true,
            imp: Box::new(imp),
        })))
    }

    /// Like [`Function::host`] for functions that only write output and
    /// return nothing (the reference engine's `void` functions).
    pub fn host_void(
        name: impl Into<Arc<str>>,
        signature: Signature,
        imp: impl Fn(&mut Context<'_>, &mut Args) -> Result<Value> + Send + Sync + 'static,
    ) -> Function {
        Function(Arc::new(FunctionKind::Host(HostFunction {
            name: name.into(),
            signature,
            returns_value: false,
            imp: Box::new(imp),
        })))
    }

    /// Wraps a template function declaration.
    pub fn script(decl: Arc<FunctionDecl>) -> Function {
        Function(Arc::new(FunctionKind::Script { decl }))
    }

    pub(crate) fn block(block: Arc<Block>, source: SourceFile) -> Function {
        Function(Arc::new(FunctionKind::Block { block, source }))
    }

    /// The function name (`<anonymous>` for anonymous functions).
    pub fn name(&self) -> String {
        match &*self.0 {
            FunctionKind::Script { decl } => {
                decl.name.as_ref().map_or_else(|| "<anonymous>".to_string(), |n| n.name.to_string())
            }
            FunctionKind::Host(h) => h.name.to_string(),
            FunctionKind::Block { .. } => "$$".to_string(),
        }
    }

    /// Reference identity.
    pub fn ptr_eq(&self, other: &Function) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Whether this is a template-declared function.
    pub fn is_script(&self) -> bool {
        matches!(&*self.0, FunctionKind::Script { .. })
    }

    pub(crate) fn is_block(&self) -> bool {
        matches!(&*self.0, FunctionKind::Block { .. })
    }

    /// Number of declared parameters.
    pub fn param_count(&self) -> usize {
        match &*self.0 {
            FunctionKind::Script { decl } => decl.param_count(),
            FunctionKind::Host(h) => h.signature.params.len(),
            FunctionKind::Block { .. } => 0,
        }
    }

    /// Number of required parameters.
    pub fn required_count(&self) -> usize {
        match &*self.0 {
            FunctionKind::Script { decl } => decl.required_params,
            FunctionKind::Host(h) => h.signature.required,
            FunctionKind::Block { .. } => 0,
        }
    }

    /// Variadic behavior.
    pub fn var_params(&self) -> VarParams {
        match &*self.0 {
            FunctionKind::Script { decl } => decl.var_params.into(),
            FunctionKind::Host(h) => h.signature.var_params,
            FunctionKind::Block { .. } => VarParams::None,
        }
    }

    /// Whether the function produces a value (as opposed to only writing
    /// output).
    pub fn returns_value(&self) -> bool {
        match &*self.0 {
            FunctionKind::Script { decl } => decl.has_return,
            FunctionKind::Host(h) => h.returns_value,
            FunctionKind::Block { .. } => false,
        }
    }

    pub(crate) fn param_index(&self, name: &str) -> Option<usize> {
        match &*self.0 {
            FunctionKind::Script { decl } => decl.params.as_ref()?.iter().position(|p| &*p.name.name == name),
            FunctionKind::Host(h) => h.signature.index_of(name),
            FunctionKind::Block { .. } => None,
        }
    }

    pub(crate) fn param_kind(&self, index: usize) -> ParamKind {
        match &*self.0 {
            FunctionKind::Host(h) => h.signature.param(index).map_or(ParamKind::Any, |p| p.kind),
            _ => ParamKind::Any,
        }
    }

    pub(crate) fn param_default(&self, index: usize) -> Option<Value> {
        match &*self.0 {
            FunctionKind::Script { decl } => {
                let params = decl.params.as_ref()?;
                let p = params.get(index)?;
                p.default.as_ref().map(literal_to_value)
            }
            FunctionKind::Host(h) => h.signature.params.get(index)?.default.clone(),
            FunctionKind::Block { .. } => None,
        }
    }
}

impl HostFunction {
    pub(crate) fn invoke(&self, ctx: &mut Context<'_>, args: &mut Args) -> Result<Value> {
        (self.imp)(ctx, args)
    }
}

/// Converts a literal from the AST into a value.
pub fn literal_to_value(literal: &Literal) -> Value {
    match literal {
        Literal::Null => Value::Null,
        Literal::Bool(b) => Value::Bool(*b),
        Literal::Int(i) => Value::Int(*i),
        Literal::BigInt(b) => Value::BigInt(b.clone()),
        Literal::Float(f) => Value::Double(*f),
        Literal::Float32(f) => Value::Float(*f),
        Literal::Decimal(d) => Value::Decimal(*d),
        Literal::String(s, _) => Value::String(s.clone()),
    }
}

/// Converts a value into the typed argument of a host closure.
pub trait FromValue: Sized {
    /// The conversion applied by the dispatcher before [`Self::from_value`].
    const KIND: ParamKind;
    /// Whether the parameter may be omitted.
    const OPTIONAL: bool = false;
    /// Extracts the value. `value` was already converted per [`Self::KIND`].
    fn from_value(value: Value) -> std::result::Result<Self, String>;
}

impl FromValue for Value {
    const KIND: ParamKind = ParamKind::Any;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        Ok(value)
    }
}

impl FromValue for String {
    const KIND: ParamKind = ParamKind::String;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::String(s) => Ok(s.to_string()),
            Value::Null => Ok(String::new()),
            other => Err(format!("Unable to convert type `{}` to `string`", other.type_name())),
        }
    }
}

impl FromValue for Arc<str> {
    const KIND: ParamKind = ParamKind::String;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::String(s) => Ok(s),
            Value::Null => Ok("".into()),
            other => Err(format!("Unable to convert type `{}` to `string`", other.type_name())),
        }
    }
}

impl FromValue for i64 {
    const KIND: ParamKind = ParamKind::Long;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Int(i) => Ok(i),
            other => Err(format!("Unable to convert type `{}` to `long`", other.type_name())),
        }
    }
}

impl FromValue for i32 {
    const KIND: ParamKind = ParamKind::Int;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Int(i) => {
                i32::try_from(i).map_err(|_| "Value was either too large or too small for an Int32.".into())
            }
            other => Err(format!("Unable to convert type `{}` to `int`", other.type_name())),
        }
    }
}

impl FromValue for f64 {
    const KIND: ParamKind = ParamKind::Double;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Double(d) => Ok(d),
            other => Err(format!("Unable to convert type `{}` to `double`", other.type_name())),
        }
    }
}

impl FromValue for bool {
    const KIND: ParamKind = ParamKind::Bool;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Bool(b) => Ok(b),
            other => Err(format!("Unable to convert type `{}` to `bool`", other.type_name())),
        }
    }
}

impl FromValue for Array {
    const KIND: ParamKind = ParamKind::List;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Array(a) => Ok(a),
            Value::Null => Ok(Array::new()),
            other => Err(format!("Unable to convert type `{}` to `array`", other.type_name())),
        }
    }
}

impl FromValue for Object {
    const KIND: ParamKind = ParamKind::Object;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Object(o) => Ok(o),
            other => Err(format!("Unable to convert type `{}` to `object`", other.type_name())),
        }
    }
}

impl FromValue for Function {
    const KIND: ParamKind = ParamKind::Function;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        match value {
            Value::Function(f) => Ok(f),
            other => Err(format!("Unable to convert type `{}` to `function`", other.type_name())),
        }
    }
}

impl<T: FromValue> FromValue for Option<T> {
    const KIND: ParamKind = T::KIND;
    const OPTIONAL: bool = true;
    fn from_value(value: Value) -> std::result::Result<Self, String> {
        if value.is_null() { Ok(None) } else { T::from_value(value).map(Some) }
    }
}

/// Converts the return value of a host closure.
pub trait IntoResult {
    /// Performs the conversion.
    fn into_result(self) -> Result<Value>;
}

impl<T: Into<Value>> IntoResult for T {
    fn into_result(self) -> Result<Value> {
        Ok(self.into())
    }
}

impl<T: Into<Value>, E: fmt::Display> IntoResult for std::result::Result<T, E> {
    fn into_result(self) -> Result<Value> {
        self.map(Into::into).map_err(|e| RuntimeError::host(e.to_string()))
    }
}

/// Closures that can be registered as host functions: `Fn(A1, ..., An) -> R`
/// where every `Ai: FromValue` and `R: IntoResult` (any `Into<Value>`, or a
/// `Result` of one).
pub trait IntoFunction<Marker> {
    /// Builds the function value.
    fn into_function(self, name: &str) -> Function;
}

macro_rules! impl_into_function {
    ($($arg:ident),*) => {
        impl<F, R, $($arg),*> IntoFunction<($($arg,)* R,)> for F
        where
            F: Fn($($arg),*) -> R + Send + Sync + 'static,
            R: IntoResult,
            $($arg: FromValue,)*
        {
            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_function(self, name: &str) -> Function {
                let mut params = Vec::new();
                let mut index = 0usize;
                $(
                    params.push(if $arg::OPTIONAL {
                        ParamInfo::optional(format!("arg{index}"), $arg::KIND, Value::Null)
                    } else {
                        ParamInfo::new(format!("arg{index}"), $arg::KIND)
                    });
                    index += 1;
                )*
                let signature = Signature::new(params);
                Function::host(name, signature, move |_ctx, args| {
                    let mut i = 0usize;
                    $(
                        let $arg = $arg::from_value(args.take(i)).map_err(|m| args.error(i, m))?;
                        i += 1;
                    )*
                    (self)($($arg),*).into_result().map_err(|e| e.at(args.span()))
                })
            }
        }
    };
}

impl_into_function!();
impl_into_function!(A1);
impl_into_function!(A1, A2);
impl_into_function!(A1, A2, A3);
impl_into_function!(A1, A2, A3, A4);
impl_into_function!(A1, A2, A3, A4, A5);
impl_into_function!(A1, A2, A3, A4, A5, A6);
