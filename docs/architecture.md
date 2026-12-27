# Architecture

Scribra is a Rust (edition 2024, MSRV 1.88; ADR 0018) reimplementation of the
[Scriban](https://github.com/scriban/scriban) 7.7.0 template and scripting
language. This document describes how the code is organized, how a template
travels from source text to rendered output, and where the sandbox and
resource limits are enforced.

Related documents: [language-specification.md](language-specification.md),
[runtime-semantics.md](runtime-semantics.md),
[security-model.md](security-model.md),
[performance-strategy.md](performance-strategy.md) and the generated
[compatibility-report.md](compatibility-report.md). Architecture decisions are
recorded under `docs/decisions/` (the crate boundaries are ADR 0001).

## Compatibility status

The numbers below come from the automated report
(`cargo run -p scribra-tests --bin compat-report`, see
[compatibility-report.md](compatibility-report.md)):

- 149/149 supported upstream fixtures (`src/Scriban.Tests/TestFiles`) pass.
  The 20 fixtures that are not run are the 18 Liquid fixtures and 2 .NET AST
  visualizer fixtures.
- 118/118 builtin documentation examples (`site/docs/builtins/*.md`) pass
  (examples using `math.uuid` and `math.random` are excluded).
- 21006/21006 differential cases produce output identical to Scriban 7.7.0.
- The Liquid frontend is **not implemented**.

No other compatibility claim is made.

## Workspace layout

```
Cargo.toml                    workspace (resolver 3), shared lints and dependencies
crates/
  scribra-syntax/             lexer, parser, AST, diagnostics, printer, visitor
  scribra-runtime/            value model, operators, interpreter, limits, host ABI
  scribra-stdlib/             builtin namespaces (array, date, html, math, ...)
  scribra/                    public facade: Engine, Template, Script, Expression
tests/                        scribra-tests crate (publish = false)
tools/
  scriban-oracle/             .NET 10 console app running Scriban 7.7.0 (dev only)
  sync-upstream.sh            vendors the pinned upstream fixtures
```

The workspace denies `unsafe` code through `[workspace.lints.rust]
unsafe_code = "forbid"` (inherited by every member with `[lints] workspace =
true`), and each library crate root also declares `#![forbid(unsafe_code)]`.

### `scribra-syntax`

The frontend. It turns source text into an immutable `ast::Page` plus
structured `Diagnostics`, and it never panics on any input.

| Module | Responsibility |
|---|---|
| `lexer` | Mode-based handwritten lexer (raw text, code, escape blocks). Tokens are a kind plus a byte `Span`; no `String` is allocated per token. `ScriptMode` (`Template`, `ScriptOnly`) and `Language` (`Default`, `Scientific`) live here. |
| `parser` | Recursive-descent statement parser with a precedence-climbing expression parser. `ParserOptions { mode, lang, expression_depth_limit (default 250), parse_float_as_decimal }`; nesting is also capped by `HARD_DEPTH_LIMIT` (1024). |
| `ast` | `Page { source, body }`, `Block`, `Stmt`/`StmtKind`, `Expr`/`ExprKind`, `BinaryOp` (with `precedence()`), `UnaryOp`, `AssignOp`, `FunctionDecl`. |
| `span` | `SourceFile` (cheap to clone, `Arc`-backed), `Span` (byte range), `Position` (zero-based; columns in UTF-16 code units, displayed one-based). |
| `diagnostics` | `Diagnostic` with stable codes (`SBR0001` lexer, `SBR1xxx` parser, `SBR2xxx` runtime, `SBR3xxx` limits, `SBR4xxx` permissions, `SBR5xxx` host functions, `SBR6xxx` I/O), severity, category and location. |
| `numfmt` | .NET-compatible `double`/`float` formatting (round-trip `R` format). |
| `printer` | Turns expressions back into source text (used in error messages). |
| `visit` | `Visitor` trait and `analyze`, which lists the variables, member paths, functions and includes a page references (`Template::analyze`). |
| `stack` | Native stack protection shared with the runtime (`grow`, `marker`, `CAN_GROW`; see ADR 0014). |

### `scribra-runtime`

Everything needed to execute a parsed page, independent of the standard
library.

| Module | Responsibility |
|---|---|
| `value` | `Value`, `Array`, `Object`, `Range` (see [Value model](#value-model)). |
| `ops` | Binary and unary operator semantics. It is the single source of truth for operators: the interpreter (and any future bytecode VM) only dispatches here. |
| `convert` | Truthiness and numeric/string conversions following .NET `Convert` rules. |
| `interp` | The tree-walking interpreter: statements, expressions, variable paths, calls, argument binding, `wrap`, loops. Implemented as methods on `Context`. |
| `context` | `Environment` (shared, immutable configuration) and `Context` (all mutable state of one render: scopes, output stack, budgets, cycle registry). |
| `limits` | `Options`, `Limits`, `Capabilities`, `CancellationToken`, and the wall-clock deadline. |
| `function` | `Function` values and the host-function ABI: `Signature`, `ParamInfo`, `ParamKind`, `Args`, `FromValue`, `IntoResult`, `IntoFunction`. |
| `include` | The `include` and `include_join` builtins. |
| `loader` | `TemplateLoader` trait, `IncludeRequest`, `MemoryLoader`. |
| `output` | `Output` trait and the `String`, `FmtOutput` and `IoOutput` sinks. |
| `error` | `RuntimeError` and `ErrorKind`. |
| `time` | `DateTime` and `TimeSpan` (.NET-like, 100 ns ticks). |
| `serde_impl` | `Serialize`/`Deserialize` for values (feature `serde`). |

### `scribra-stdlib`

The builtin namespaces `array`, `date`, `html`, `math`, `object`, `regex`,
`string` and `timespan`, plus `include`, `include_join`, `empty` and
`blank`. Each namespace is a frozen `Object` of host functions built on the
same ABI that host applications use. `scribra_stdlib::environment()` returns
an `Environment` with the builtins installed, the date formatter used when a
date is written to the output, and `date` registered as a per-render
namespace (so `date.format` can be assigned without affecting other
renders).

### `scribra` (facade)

The crate applications depend on. Features: `serde` and `stdlib` (default),
`fs` (opt-in, enables `FileSystemLoader`).

- `Engine` / `EngineBuilder`: configuration (`options`, `limits`,
  `capabilities`, `loader`, `clock`, `language`, `without_stdlib`, `global`,
  `function`, `raw_function`, `strict_variables`).
- `Template` (`compile`, `compile_named`), `Script` (`compile_script`,
  `ScriptMode::ScriptOnly`) and `Expression` (`compile_expression`).
- `context!` macro, `to_value` / `from_value` (serde bridge; `to_value`
  freezes its result).
- `FileSystemLoader` (feature `fs`, `crates/scribra/src/fs.rs`).
- Re-exports of the runtime and syntax types (`Value`, `Limits`, `Options`,
  `Capabilities`, `Context`, `Diagnostic`, ...). `Error` is an alias of
  `RuntimeError`.

### `tests` (`scribra-tests`)

Not published. It holds the suites that need the whole engine:

- `tests/compatibility.rs`: the upstream fixture harness (a port of the
  reference `TestParser.TestFile`) over `tests/compatibility/upstream`
  (vendored by `tools/sync-upstream.sh`, pinned to tag 7.7.0).
- `tests/differential.rs`: compares against `tests/differential/golden.jsonl`
  (curated cases in `curated.txt` plus generated operator/precedence cases);
  with `SCRIBRA_ORACLE` set it runs the oracle live.
- `tests/security.rs`: hostile-template tests (see
  [security-model.md](security-model.md)).
- `tests/integration.rs`: public API tests (concurrency, serde, host
  functions, includes, streaming, analysis).
- Binaries `compat-report` (writes `docs/compatibility-report.md`) and
  `differential-golden` (regenerates the golden file from the oracle).

### `tools/scriban-oracle`

A development-only .NET 10 console application referencing the `Scriban`
7.7.0 NuGet package. It reads JSON-lines requests (`id`, `mode`, `source`,
optional `model`, `templates`, `fixture`, `strict`) on stdin and answers one
JSON line per request (`ok`, `output`, `value`, `type`, `error`) under the
invariant culture. The Scribra library never depends on .NET.

## Crate dependencies

```mermaid
graph TD
    syntax["scribra-syntax<br/>lexer · parser · AST · diagnostics"]
    runtime["scribra-runtime<br/>values · ops · interpreter · limits · host ABI"]
    stdlib["scribra-stdlib<br/>array · date · html · math · object · regex · string · timespan"]
    facade["scribra<br/>Engine · Template · Script · Expression"]
    tests["scribra-tests<br/>fixtures · differential · security · integration"]
    oracle["tools/scriban-oracle<br/>(.NET, dev only)"]

    runtime --> syntax
    stdlib --> runtime
    stdlib --> syntax
    facade --> runtime
    facade --> syntax
    facade -. "feature stdlib" .-> stdlib
    tests --> facade
    tests -. "JSON lines over stdin/stdout" .-> oracle
```

## Data flow

```mermaid
flowchart LR
    src["source text"] --> lexer["Lexer<br/>(tokens = kind + Span)"]
    lexer --> parser["Parser<br/>(statements + Pratt expressions)"]
    parser -->|"errors"| diag["Diagnostics → Error (ErrorKind::Parse)"]
    parser --> page["Arc&lt;ast::Page&gt;<br/>(immutable, shared)"]
    page --> tpl["Template { engine, page }"]
    model["model (serde or Value)"] --> ctx
    env["Arc&lt;Environment&gt;<br/>builtins · options · limits · capabilities · loader · clock"] --> ctx
    tpl --> ctx["Context (one per render)<br/>scopes · budgets · output stack"]
    ctx --> interp["interpreter<br/>(eval_block / eval_mode)"]
    interp <--> ops["ops (operators)<br/>convert"]
    interp <--> host["host functions / stdlib<br/>(Function::host)"]
    interp --> out["Output<br/>String · FmtOutput · IoOutput"]
```

1. **Compile.** `Engine::compile_named(name, source)` builds a `SourceFile`,
   calls `scribra_syntax::parse` with the engine's `ParserOptions`, and fails
   with `ErrorKind::Parse` carrying every diagnostic if there is any error.
   Otherwise the page is wrapped in an `Arc` and stored with a clone of the
   engine in a `Template`.
2. **Context creation.** `Engine::new_context` creates a `Context` from the
   shared `Arc<Environment>`. The context pushes, from bottom to top: the
   builtin object (shallow-copied only for per-render namespaces such as
   `date`), the engine globals (frozen, read-only members), and a fresh root
   object initialized with the model's members. The model must be an object
   or `null`.
3. **Evaluation.** `Context::evaluate_page` walks the page's `Block`.
   Statements are evaluated by `eval_stmt`, expressions by `eval_mode`;
   operators go through `ops::binary` / `ops::unary`; calls bind arguments
   against the callee's `Signature` and either invoke a host closure or push
   a function scope and evaluate the script body.
4. **Output.** Text and expression results are written through
   `Context::write`, which applies auto-indentation and the output limit, and
   either appends to the innermost capture buffer (`capture`, `include`) or
   forwards to the `Output` sink. `Template::render_to_output` finally calls
   `flush`.
5. **Teardown.** When the context is dropped it breaks reference cycles among
   the collections allocated during the render (ADR 0008).

`Template::render` (feature `serde`) converts the model with `to_value`,
which freezes it, then calls `render_value`. `render_to_writer` streams into
any `io::Write`; text already written stays written on error.
`render_to_output` accepts any `Output` and an optional
`CancellationToken`. `Script::evaluate_value` runs with output disabled and
returns the value of the last statement (or of `ret`).

## Value model

`Value` (in `crates/scribra-runtime/src/value.rs`) is an enum whose heap
variants are reference counted:

| Variant | Meaning |
|---|---|
| `Null`, `Empty` | `null` and the special `empty`/`blank` object. |
| `Bool(bool)` | Booleans. |
| `Int(i64)` | Integers. Reports `int` when the value fits in 32 bits, `long` otherwise, mirroring the reference engine's two .NET types. |
| `Long(i32)` | A `long` whose value fits in an `int` (`-2147483648`, `string.to_long`, `ticks`). Operator results go back to `Int`. |
| `BigInt(Arc<BigInt>)` | Integers that do not fit in `i64`. Results are demoted back to `Int` when they fit. |
| `Double(f64)`, `Float(f32)`, `Decimal(rust_decimal::Decimal)` | Floating point (`1.5`, `1.5f`) and decimal (`1.5m`) numbers. |
| `String(Arc<str>)` | Immutable strings; cloning a string value is an `Arc` clone. |
| `Char(char)` | A character of an enumerated string. Operators treat it as a string. |
| `Array(Array)` | `Arc<RwLock<..>>` list with reference semantics (`b = a; b[0] = 5` mutates `a`). An array can carry extra named members and can be flagged as a lazy "iterator" (the reference `ScriptRange`). |
| `Object(Object)` | `Arc<RwLock<..>>` insertion-ordered `IndexMap<Arc<str>, Slot>` with per-member read-only flags (the reference `ScriptObject`). A flag marks the read-only `{key, value}` pair of an enumerated object. |
| `Range(Range)` | Lazy integer range `{ start, end, inclusive }` produced by `..` / `..<`; counts down when `start > end`. |
| `Function(Function)` | Script function, builtin/host function, or the `wrap` block (`$$`). |
| `DateTime`, `TimeSpan` | .NET-like date (no time zone, ADR 0012) and duration. |
| `DateEnum(DateEnum)` | The `day_of_week` or `kind` of a date: a named number. |

Collections use one `RwLock` each so every `Value` is `Send + Sync`; the lock
is never held while user code runs, so evaluation cannot deadlock on a
collection. `Value::freeze` makes a value and everything reachable from it
read-only; engine globals and serde models are frozen.

## Host functions and the standard library

Builtins and host functions share one ABI (`crates/scribra-runtime/src/function.rs`):

```text
Function::host(name, Signature, Fn(&mut Context<'_>, &mut Args) -> Result<Value>)
```

- `Signature { params: Vec<ParamInfo>, required, var_params }` drives
  argument binding: positional and named arguments, defaults
  (`ParamInfo::optional`), variadic tails (`VarParams::Direct`,
  `VarParams::LastParameter`), and conversion of each argument according to
  its `ParamKind` (`Any`, `String`, `OptionalString`, `Int`, `Long`,
  `Double`, `Bool`, `List`, `Enumerable`, `Dictionary`, `Object`,
  `Function`, `DateTime`, `TimeSpan`).
- `Args` gives the converted values, the named-argument object (for
  variadic functions), and spans for located errors (`args.error(i, msg)`,
  `args.call_error(msg)`).
- The closure receives the `Context`, so it can call back into template
  functions (`Context::call_function`), charge internal iterations to the
  loop budget (`step_loop_internal`), check cancellation, and allocate
  collections owned by the render (`new_array`, `new_object`).
- `EngineBuilder::function` wraps ordinary closures through `IntoFunction`
  (up to six arguments implementing `FromValue`; `Option<T>` makes an
  argument optional; the result implements `IntoResult`, and an `Err(E:
  Display)` becomes an `ErrorKind::HostFunction` error at the call site).
  `EngineBuilder::raw_function` registers an explicit `Signature`.

The standard library is just a set of such functions grouped in frozen
namespace objects; `Engine::builder` installs it when the `stdlib` feature is
on, and `EngineBuilder::without_stdlib` replaces it with an object holding
only `empty` and `blank`.

## Sharing and concurrency

- `Engine` holds `Arc<Environment>`, the frozen engine globals and the parser
  options. It is `Clone` (cheap) and `Send + Sync`.
- `Template`, `Script` and `Expression` hold an `Engine` clone and an
  `Arc<ast::Page>`. They are `Clone`, `Send + Sync`, and can be rendered
  concurrently from many threads; the facade asserts `Send + Sync` for
  `Engine`, `Template`, `Script`, `Expression` and `Value` at compile time.
- All mutable state lives in the per-render `Context`: scopes, loop and
  recursion counters, output and capture buffers, the include page cache,
  and per-builtin state (`Context::state`, e.g. `array.cycle`). Template
  assignments write into the render's own root object and never reach the
  engine globals or builtins (`tests/integration.rs`:
  `one_template_renders_concurrently_with_isolated_state`,
  `engine_globals_are_shared_but_never_mutated`).

## Where limits are enforced

| Budget | Enforced in |
|---|---|
| Parser nesting (`expression_depth_limit`, `HARD_DEPTH_LIMIT`) | `Parser::enter_expression` (`scribra-syntax/src/parser.rs`) |
| Native stack | `stack::grow` around every recursive parse/eval step; `Context::enter_native` (logical depth `DEFAULT_MAX_NATIVE_DEPTH` = 10 000) and, on wasm, the address-based `check_stack` |
| `max_instructions`, `timeout`, cancellation | `Context::check_abort`, called before each statement in `eval_block` and by some builtins; `check_cancelled` in long builtins and conversions |
| `loop_limit` | `Context::step_loop` (template loops) and `step_loop_internal` (builtins and lazy list operators); range construction in `ops` |
| `recursion_limit` | `Context::enter_recursive` (function calls and includes) |
| `max_include_depth` | `include::render` |
| `limit_to_string`, `string_limit_throws` | `Context::to_string*`, string multiplication in `ops` |
| `output_limit`, `output_limit_throws` | `Context::write_chunk` |
| `object_recursion_limit` | `Context::to_string_level`, `Context::enter_compare` |
| `max_collection_size` | `Context::check_collection_size` (array literals, list operators, builtins) |
| Integer magnitude (`MAX_BIGINT_BITS`, `MAX_SHIFT`) | `ops::integer_op`, `ops::power` |
| `Capabilities.include` / `Capabilities.clock` | `include::resolve`, `Context::now` |

See [security-model.md](security-model.md) for the threat model and the
recommended configuration for untrusted templates.
