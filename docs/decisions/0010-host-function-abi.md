# 0010. Host-function ABI shared with the standard library

- Status: Accepted
- Date: 2026-12-06

## Context

Hosts need to expose Rust functions to templates. Scriban imports .NET
methods by reflection: it binds positional and named arguments, applies
defaults and `params` arrays, converts arguments to parameter types, and
reports errors with .NET wording. Three of these errors appear byte for
byte in conformance tests:

- `null` passed to a non-nullable reference parameter:
  "Argument `x` cannot be null for function `Method`.";
- too many arguments:
  "Argument index must be < N (Parameter 'index')";
- an `ArgumentException` thrown by a builtin, reported at the span of the
  argument named by its `ParamName`.

If builtins used a private calling convention, host functions would behave
differently from builtins.

## Decision

`scribra-runtime::function` defines one ABI for builtins and host functions:

- `Signature { params: Vec<ParamInfo>, required, var_params }`.
  `Signature::new` counts leading parameters without a default as required.
  `Signature::variadic()` accepts anything (`VarParams::Direct`), and
  `with_rest()` collects extra arguments into the last parameter
  (`VarParams::LastParameter`).
- `ParamInfo { name, kind: ParamKind, default: Option<Value>, nullable }`.
  `ParamInfo::new` creates a required parameter, `ParamInfo::optional` one
  with a default, and `.non_null()` rejects `null`. `ParamKind` (`Any`,
  `String`, `OptionalString`, `Int`, `Long`, `Double`, `Bool`, `List`,
  `Enumerable`, `Dictionary`, `Object`, `Function`, `DateTime`, `TimeSpan`)
  selects the conversion applied before the call, mirroring the parameter
  types of the reference builtins.
- `Function::host(name, Signature, Fn(&mut Context, &mut Args) ->
  Result<Value>)`. The closure receives the context and bound `Args`, which
  provide `get`, `take`, `named`, `span`, `arg_span(i)`, `error(i, msg)` and
  `call_error`.
- **Typed closures.** `IntoFunction<Marker>` is implemented by a macro for
  `Fn(A1..A6) -> R` where each `Ai: FromValue` and `R: IntoResult`.
  - `FromValue` is implemented for `Value`, `String`, `Arc<str>`, `i64`,
    `i32`, `f64`, `bool`, `Array`, `Object`, `Function` and `Option<T>`. An
    `Option<T>` parameter becomes optional with a `null` default.
  - `IntoResult` accepts any `Into<Value>` or a `Result<T, E: Display>`.
    An `Err` becomes `ErrorKind::HostFunction`, located at the call.
  - Parameters are named `arg0`, `arg1`, ...
- The facade exposes `EngineBuilder::function(name, closure)` and
  `EngineBuilder::raw_function(name, Signature, closure)`. Both register a
  frozen, read-only global.
- **The stdlib uses the same ABI.** `scribra-stdlib::util::Ns::add` builds
  `Signature`s from `req`, `req_nn` (non-nullable) and `opt` helpers.
- **Reference error reproduction** lives in `scribra-runtime::interp`:
  - `check_non_null` rejects `null` for `!nullable` parameters in parameter
    order, at the call: "Argument `x` cannot be null for function
    `Method`.". `dotnet_method_name` derives the .NET method name.
  - `surplus_argument` produces "Argument index must be < N (Parameter
    'index')".
  - `relocate_argument_error` moves an error ending in `(Parameter 'name')`
    from the call span to the span of that argument, if it was passed.
    Names are matched as given or after camelCase-to-snake_case conversion
    (`startIndex` → `start_index`).

## Consequences

Positive:
- A host function behaves like a builtin: named arguments, defaults, pipes
  (`x | f`) and error wording all work the same way.
- Simple functions need no boilerplate:
  `.function("double", |x: i64| x * 2)`.
- Builtin error messages and locations match the reference engine. This is
  verified by the 12,876 builtin differential cases (12,775 identical; the
  rest are listed divergences, ADR 0007).

Negative:
- Typed closures are limited to 6 arguments and get generic parameter
  names (`arg0`...), so templates cannot call them with meaningful named
  arguments. `raw_function` is needed for that.
- `FromValue` conversion failures are reported through `Args::error`. They
  are not .NET conversion messages unless the `ParamKind` path produces
  them.
- Relocating errors relies on the `(Parameter 'name')` message suffix, a
  .NET convention, kept on purpose.

## Alternatives considered

- **Procedural macro (`#[scribra::function]`).** Nicer named parameters, but
  adds a proc-macro crate and compile time. It can be added later on top of
  `Signature`.
- **Dynamic `Fn(&[Value]) -> Value` only.** Simplest, but every host would
  re-implement binding and conversion, and the null and surplus checks would
  be lost.

## Compatibility impact

No intentional divergence. The nullable model, surplus-argument errors and
span relocation exist to reproduce Scriban's generated invokers and .NET
`ArgumentException` behavior, and the builtin differential cases check
them.
