# Compatibility matrix

Feature-level status of Scribra against **Scriban 7.7.0**. For the
automatically generated numbers, see [compatibility-report.md](compatibility-report.md).

## Statuses

| Status | Meaning |
|---|---|
| **Verified compatible** | Implemented, and automated tests compare it with the reference engine: upstream fixtures, builtin documentation examples, or differential cases recorded from the .NET oracle. |
| **Implemented** | Implemented and tested, but no test compares it with the reference engine yet. |
| **Partial** | Some forms are implemented. The gaps are listed. |
| **Intentionally divergent** | Differs on purpose. The reason is in the ADR named, and the cases are listed in `tests/differential/known-divergences.toml`. |
| **Scribra extension** | Has no Scriban counterpart. |
| **Not implemented** | Planned for a later phase (see [implementation-roadmap.md](implementation-roadmap.md)). |

"Verified" names the evidence:
- **F**: upstream fixtures (`tests/compatibility/upstream/TestFiles`);
- **D**: builtin documentation examples;
- **X**: differential cases (`tests/differential`).

Every row marked Verified is backed by tests that run in CI.

## Language: lexical structure

| Feature | Status | Evidence |
|---|---|---|
| Text and `{{ }}` code blocks | Verified compatible | F (000-basic), X |
| Whitespace control `{{-` / `-}}` (greedy) and `{{~` / `~}}` (non-greedy) | Verified compatible | F, X (`text-trim-*`) |
| Raw blocks `{%{ ... }%}` | Verified compatible | F, X |
| Comments `#` and `## ... ##` | Verified compatible | F, X |
| Integer literals: decimal, `0x`, `0b`, suffixes, exponent, big integers | Verified compatible | F (010-literals), X |
| Float and decimal literals, `f`/`d`/`m` suffixes | Verified compatible | F, X |
| Strings `"..."`, `'...'`, escapes, verbatim backtick strings | Verified compatible | F, X |
| Interpolated strings `$"...{expr}..."` | Verified compatible | F (020-interpolation), X |
| Parse error messages and positions | Verified compatible | F (error fixtures), X |

## Language: expressions

| Feature | Status | Evidence |
|---|---|---|
| Arithmetic `+ - * / // % ^`, numeric promotion int → long → BigInteger, float/decimal | Verified compatible | F (100-expressions), X (7,220 generated binary cases) |
| Comparison and equality across types | Verified compatible | F, X |
| Logical `&&`, `\|\|`, `!`, truthiness (`null`, `false`, `empty` are falsy) | Verified compatible | F, X |
| Bitwise `&`, `\|`, shifts `<<`, `>>` | Verified compatible | F, X |
| Ranges `..` and `..<`, including BigInteger bounds (always lazy) | Verified compatible | F, X (`bigint-range-*`) |
| Array and range operators (`+ - * / %` on lists, iterators) | Verified compatible | F (121-array-binary), X |
| Loop steps charged by lazy sequences, and their nesting limit | Intentionally divergent | ADR 0007: Scribra builds a lazy sequence once. Scriban counts its items each time it is read, and refuses more than 100 nested sequences |
| `??` and `?!` | Verified compatible | F, X |
| String concatenation and repetition | Verified compatible | F, X |
| Unary `-`, `+`, `!`, `^` (pointer), `@` function pointer | Verified compatible | F, X (57 unary cases) |
| Operator precedence and associativity | Verified compatible | X (600 seeded precedence cases), F |
| Pipes `x \| f a`, implicit calls `f a b`, named arguments | Verified compatible | F (300-functions), X |
| Member and index access, relaxed member/indexer access | Verified compatible | F, X |
| Assignment and compound assignment, `++`/`--` | Verified compatible | F, X |
| Object and array initializers | Verified compatible | F, X |
| Scientific mode (`Language::Scientific`) | Verified compatible | F (`121-array-binary(scientific)`) |
| Runtime error messages and locations | Verified compatible | F, X. One difference: when named arguments are out of order, an invalid culture is reported at the culture argument; Scriban points at the argument in that position |
| Integer type names in messages (`-2147483648` is `long` in Scriban) | Intentionally divergent | ADR 0007; 92 listed X cases |

## Language: statements

| Feature | Status | Evidence |
|---|---|---|
| `if` / `else if` / `else` / `end` | Verified compatible | F (200-statements), X |
| `case` / `when` / `else` | Verified compatible | F, X |
| `for` with `offset:`, `limit:`, `reversed`; `for.index`, `for.first`, etc. | Verified compatible | F, X (`for-window-*`) |
| Changing the iterated collection inside `for` (`Collection was modified`, snapshot under `reversed`) | Verified compatible | X (`for-mutation-*`, `for-object-*`, `for-offset-*`, `for-reversed-buffered`, `tablerow-mutation`) |
| `while`, `break`, `continue` | Verified compatible | F |
| `tablerow` | Verified compatible | F, X (`tablerow-window`) |
| `capture` | Verified compatible | F |
| `readonly` | Verified compatible | F |
| `import`, `with` | Verified compatible | F |
| `wrap` and `$$` | Verified compatible | F |
| `func` (named, parametric with defaults and variadic, anonymous `do`), `ret`, `$`, `$0..$n` | Verified compatible | F (300-functions), X |
| `include`, `include_join` with arguments (`$0` = name) | Verified compatible | X (`include-*` curated cases through the oracle's loader), integration tests |
| Loop limit (resets per outermost loop), recursion limit, LimitToString truncation | Verified compatible | F, X (`loop-limit-per-outer-loop`, `big-output-truncated`) |
| `StrictVariables` | Implemented | Unit and integration tests; no fixture or oracle case runs in strict mode yet |

## Builtins

| Namespace | Status | Evidence | Notes |
|---|---|---|---|
| `array` | Verified compatible | F, D (23/23), X | |
| `date` | Verified compatible | F, D (8/8), X | Dates are local times in a UTC zone (ADR 0013). The oracle runs with `TZ=UTC`. Members such as `day_of_week` print as numbers, not .NET enum names: intentionally divergent, 1 listed X case. |
| `html` | Verified compatible | D (5/5), X | |
| `math` | Verified compatible | F, D (11/11), X | `math.random` and `math.uuid` produce different random values by nature, and their examples are excluded. They use xorshift (ADR 0016). |
| `object` | Verified compatible | D (13/13), X | Key/value pairs are objects, not `KeyValuePair`: intentionally divergent, 3 listed X cases (ADR 0007). `object.to_json` writes a BigInteger as a number, where .NET writes its properties: intentionally divergent, 1 listed X case. |
| `regex` | Partial | D (6/6), X | Uses the linear-time `regex` crate. .NET-only constructs (backreferences, lookaround, ...) are rejected with an error: intentionally divergent (ADR 0012). |
| `string` | Verified compatible | D (47/47), X | `string.raw` returns its text; `auto_escape` still encodes it (ADR 0028). Strings enumerate as 1-char strings, not `char`: intentionally divergent, 97 listed X cases (ADR 0007). |
| `timespan` | Verified compatible | D (5/5), X | |
| Cultures (`culture` arguments) | Partial | X | Accepts the culture names .NET 10 installs and rejects the others. Has data for the invariant culture and five more; the rest format with the data of their language, or else invariant data (ADR 0013). |

## Frontends and tooling

| Feature | Status | Notes |
|---|---|---|
| Liquid frontend (`500-liquid`, 18 fixtures) | Not implemented | Phase 7. |
| .NET AST visualizer text (`600-ast`, 2 fixtures) | Not implemented | Scribra has its own AST API, `printer::source_text` and `expr_to_string`, and `analyze()`. |
| `Template.Evaluate` / script-only mode / expressions | Verified compatible | X (every case runs through the oracle's evaluation path) |

## Scribra extensions

| Feature | Status |
|---|---|
| Instruction budget, wall-clock timeout, `CancellationToken`, collection size limit, include depth limit, source size limit | Scribra extension (ADR 0009) |
| `Capabilities` (include, clock, raw_html) | Scribra extension |
| Native stack safety on any thread (stack growth plus a logical depth budget) | Scribra extension (ADR 0014) |
| Frozen, shared input data; cycle breaking at the end of a render | Scribra extension (ADR 0008) |
| Sandboxed `FileSystemLoader` (canonical roots, no traversal or symlink escape) | Scribra extension |
| `serde` bridge (`to_value`, `from_value`, `evaluate_as::<T>`), `context!` macro | Scribra extension |
| Typed host functions (`IntoFunction`), `raw_function` with signatures | Scribra extension (ADR 0010) |
| Structured diagnostics with stable `SBRnnnn` codes | Scribra extension (ADR 0011) |
| Template analysis (`Template::analyze`: variables, member paths, functions, includes) | Scribra extension |
| Streaming output (`render_to_writer`, `render_to_output`) | Scribra extension |
| HTML mode: `sb-*` directives, context-aware escaping, `raw_html` capability, node ids (feature `html`) | Scribra extension (ADR 0019). Not a Scriban feature; text mode is unchanged |
| `scribra check` and `scribra gen-editor-data` command line | Scribra extension (ADR 0019, Addendum A) |

## Not in this pass

- bytecode VM
- async rendering and template caching
- schema validation
- proc-macros
- WASM bindings
- LSP

The core crates compile for `wasm32-unknown-unknown`, which CI checks.
