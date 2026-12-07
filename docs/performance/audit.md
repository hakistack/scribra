# Performance and robustness audit

Repository-wide audit made on 2026-12-06 against HEAD `390cab5` plus the
uncommitted work in the tree at that time. Every finding below was
reproduced or read in the code before it was listed; the file and line
refer to the code as it was found. Status and measured effect are in
`optimization-results.md`; what was left out, and why, is in
`remaining-opportunities.md`.

Priorities:

- **P0:** reachable from a template, gives wrong behavior, a panic, an unbounded resource or super-linear work.
- **P1:** hot-path cost visible in the benchmarks.
- **P2:** structural changes that need an ADR.
- **P3:** advanced or speculative work.

## Architecture as found

- `scribra-syntax`: hand-written lexer and recursive-descent parser that build an AST with spans (`Arc<str>` names, `Arc<[..]>` lists). No intermediate token vector: the parser pulls tokens from the lexer.
- `scribra-runtime`: tree-walking interpreter over the AST. Contents:
  - `Value` is a 24-byte enum. Strings are `Arc<str>`. Arrays and objects are `Arc<RwLock<..>>`, so script code sees reference semantics, as in Scriban.
  - `Context` holds the scope stack, the output stack, limits and budgets, and the include cache, all per render.
  - Recursion is guarded by `enter_native`/`leave_native` and `stack::grow` (`stacker`).
- `scribra-stdlib`: the Scriban builtins, including .NET-compatible number and date formatting and a `regex` namespace over the `regex` crate (linear time, ADR 0012).
- `scribra`: public API (`Engine`, `Template`, `Limits`, loaders) and a serde bridge that converts a model straight to `Value`, with no `serde_json::Value` in between.
- No async, no bytecode, no engine-level compile cache, no wasm bindings and no LSP. A wasm `cargo check` runs in CI.
- `#![forbid(unsafe_code)]` in every crate. No reachable `unwrap`/`expect`/`panic!` were found in library code outside the defects below.

## P0: correctness, robustness, security

| # | Component | Location | Problem | Evidence | Fix |
| --- | --- | --- | --- | --- | --- |
| 1 | lexer | `scribra-syntax/src/lexer.rs:173,244,295` | `peek(n)` is `chars().nth(n)`, called in loops over runs of `%` (escape blocks): `"{" + "%"*N` costs O(N²) and parsing has no time budget | `scribra check` at HEAD, by run length: 100k `%` 0.24 s, 200k 0.86 s, 400k 3.1 s, 800k 12.5 s (after: 0.02 s for each) | byte scan with a cached run length; test `long_runs_of_escape_markers_lex_in_linear_time` |
| 2 | runtime | `scribra-runtime/src/value.rs:449` | `a[i] = x` (relaxed indexer) resizes the array to `i + 1` without checking `max_collection_size` | `a[2000000000] = 1` aborts on OOM | `check_collection_size(i + 1)` and `try_reserve_exact` before the resize; test `growing_an_array_by_index_respects_the_collection_limit` |
| 3 | stdlib | `scribra-stdlib/src/numfmt.rs:584-590` | percent or per-mille scaling of a value near `f64::MAX` overflows to infinity, then a slice panics | at HEAD, `1.7e308 \| math.format '0E0%'` panics at `numfmt.rs:590`, and `'0%'` prints `inf%` (Scriban: `2E310%` and the 311 digits) | exact decimal scaling (`Num::Scaled`), matching Scriban 7.6.1 (checked with the oracle); test `percent_scaling_that_overflows_a_double_does_not_panic` |
| 4 | stdlib | `scribra-stdlib/src/array.rs:353` | `array.sort` maps comparison errors to `Equal`, so the comparator is not a total order; `sort_by` may panic on such comparators since Rust 1.81 | code reading: the comparator maps errors to `Equal`. HEAD already reports the error for the mixed lists tried, because the error is recorded during the sort. The order of the remaining elements and the absence of a panic depend on the standard library's sort, which may panic on such comparators | check that every pair is comparable before sorting, keeping Scriban's message "Failed to compare two elements in the array."; test `sorting_values_that_do_not_compare_is_an_error_not_a_panic` |
| 5 | stdlib | `scribra-stdlib/src/datefmt.rs:351,356` | UTC-offset parsing multiplies unchecked integers | at HEAD (release) the overflow wraps and the input parses as a date (`06 Dec 2026`); in debug builds it panics. Scriban: `01 Jan 0001`, a failed parse | checked arithmetic, so the input fails like any other unparseable date; test `date_offsets_with_huge_digit_runs_do_not_overflow` |
| 6 | runtime, stdlib | `context.rs:1137,1203,1226,1232`; `object.rs:186`; `regex.rs:320`; `date.rs:161` | `utf16_len(out)` is recomputed over the whole output on every append, to enforce `limit_to_string`: printing arrays and objects, `object.to_json`, `regex.replace` and `date.to_string` are O(n²) | `object.to_json` of 1k products: 395 ms | incremental UTF-16 counters; tests `printing_large_arrays_and_objects_is_linear`, `json_strings_parse_in_linear_time` |
| 7 | stdlib | `json.rs:293`; `numfmt.rs:257,301,314,599`; `datefmt.rs:70,485`; `object.rs:110` | further quadratic paths:<br>• the JSON reader runs `from_utf8` on the rest of the input for every character<br>• padding is an `insert(0, '0')` loop<br>• date and time-span patterns recompute the run length at every character | long inputs and patterns | the JSON reader copies plain runs, `pad_zeros` pads in one allocation, `Runs` memoizes run lengths; test `long_format_patterns_are_linear` |
| 8 | runtime | `context.rs:1124-1233`; `ops.rs:563-627` | converting and comparing nested arrays do not go through `enter_native`/`stack::grow`: with `Limits::unlimited()`, a cyclic or very deep structure overflows the native stack | `a = []; a[0] = a; a` with unlimited limits crashes the process | both recursions now go through the native depth guard; test `cyclic_structures_stop_without_limits` |
| 9 | runtime | `context.rs:332-357` | the cycle-tracking registry `allocated` keeps a `Weak` for every collection created during a render and is never compacted | a loop that creates short-lived arrays grows the registry with no bound | compact (retain live entries) when the registry doubles; test `many_short_lived_collections_do_not_accumulate` |
| 10 | stdlib | `regex.rs` | `regex.split` and `regex.replace` charge no budget and do not check `max_collection_size` | split of a long input into many parts | `check_collection_size` for split; `check_cancelled` every 1024 matches |
| 11 | CI | `.github/workflows/ci.yml` | fuzz target `html_compile` is built but never run | CI config | CI loops over `cargo fuzz list` |
| 12 | stdlib | `scribra-stdlib/src/numfmt.rs` custom formats | custom formats of doubles used the exact binary expansion and Rust's round-half-to-even, while .NET formats the first 15 significant digits (7 for `float`) and rounds half away from zero | found while checking #3 against the oracle: 13 of 27 probed custom formats differed at HEAD, for example `0.5 \| math.format '0'` gave `0` (Scriban: `1`) and `9.995 \| math.format '0.00'` gave `9.99` (Scriban: `10.00`) | `fixed_from_digits` over the 15-digit buffer; five curated differential cases (`numfmt-custom-*`, `numfmt-percent-overflow`, `date-parse-offset-overflow`) recorded from the oracle |

Known limitation (not a defect, documented in `security-model.md`): under
the default limits `max_collection_size` is unset. A template can still ask
for a large array by index, up to the memory the allocator grants. The
request now fails with an error instead of aborting the process, and
`Limits::strict()` bounds it to 100 000 elements.

## P1: hot paths

| # | Location | Problem | Fix |
| --- | --- | --- | --- |
| 1 | `ops.rs:691-699, 874-924` | every integer `+ - * / %` and comparison converts both sides to `BigInt` and runs the general big-integer path (no heap allocation for small values, but much more work than one machine operation) | `(Int, Int)` fast path with checked arithmetic; falls back to the general path on overflow, so result types are unchanged |
| 2 | `ops.rs:205,233` | comparing or concatenating strings allocates 2–3 `String`s | borrowed fast path; ordinal comparison by bytes unless a 4-byte UTF-8 sequence is present (only then do UTF-8 and UTF-16 order differ); one sized buffer for concatenation |
| 3 | `interp.rs:136-154, 188, 1509` | the indent is cloned for every statement, and the `SourceFile` for every raw block and host call (an `Arc` shared across threads, so refcount traffic contends) | indent cloned only on escape markers; `Raw` swaps a spare source; the source is borrowed for errors |
| 4 | `interp.rs:1535-1556` | each script call clones the function declaration, allocates the `""`/`"$"` names and the `arguments` array, and replaces the source even when it is the same | cached special names, parameters moved in, source replaced only when different |
| 5 | `interp.rs:889,946`, `eval_call`, `eval_pipe` | the `Function` value is cloned before every call | moved |
| 6 | `interp.rs:1062,1134` | indexing with a string key copies the key; `s[i]` builds a `Vec<u16>` on every access | borrowed key when the conversion is the identity; ASCII byte, or `encode_utf16().nth` |
| 7 | `interp.rs:1776`; `ops.rs` list ops | iterating an object allocates the `"key"`/`"value"` names for every pair | `Context::new_pair` with cached names |
| 8 | `escape.rs:12` | `html_encode` always allocates, and it is the per-interpolation escaper of the HTML frontend | scan first and return `Cow::Borrowed` when there is nothing to escape (public signature change, see `CHANGELOG.md`) |
| 9 | `parser.rs:1724,1833` | error messages are built with `format!` on the success path of every binary and indexer step | lazily built message |
| 10 | `parser.rs` `unescape` | copies every string literal twice | `Cow`, borrowed when the literal has no escapes |
| 11 | `lexer.rs` raw text | raw text is scanned one `char` at a time with whitespace bookkeeping on each | byte scan of runs that cannot end the text |
| 12 | `util.rs:246,338` | `culture_compare` builds `Vec<char>`s; `sort_compare` builds four `BigInt`s per comparison | ASCII fast path; `Int`/`Int` and finite `Double`/`Double` fast paths |
| 13 | `array.rs` | `uniq` is O(n²); `limit`/`offset`/`contains` copy the whole array first | hash set over scalar keys; read in place |
| 14 | `string.rs`, `html.rs` | `strip`/`lstrip`/`rstrip` and `html.escape` always allocate a new string | return the input value when unchanged |
| 15 | `regex.rs` | the cache key allocates even on a hit; the whole cache is cleared when full | two-level map with borrowed lookups; one entry evicted at a time |
| 16 | `scribra/src/lib.rs` | `render_value` starts from an empty `String`; `render_to_writer` writes unbuffered | capacity from the template's static text (capped at 64 KiB); 8 KiB `BufWriter`; new `Template::render_into` reuses a buffer |
| 17 | `context.rs:239-250` | `Context::new` shallow-copies the whole builtins map to install the per-render `date` namespace | done later: a small per-render overlay for `date` over the shared, sealed builtins (ADR 0023) |
| 18 | `context.rs:186` | the include cache lives for one render: every render reloads and reparses its includes | engine-level cache of compiled includes for immutable loaders (ADR 0021) |

## P2 / P3: structural

| Item | Observation | Decision |
| --- | --- | --- |
| Lock-free reads of frozen collections | model arrays and objects sit behind `RwLock`, and every read takes it; with the shared `Arc` refcounts this limits scaling past 2–4 threads (`concurrency-analysis.md`) | done later: sealed collections read without locks (ADR 0023, amends 0007) |
| Variable slots | name lookup walks the scope stack with hashing | deferred: Scriban's dynamic scoping (`with`, `include`, `capture`, global assignment from functions) makes static slots semantically risky |
| Interning, constant folding, raw-text merging | per-page name interning and folding of literal-only expressions | deferred: no profile shows them as dominant after P1 |
| Bytecode VM | the interpreter's cost is spread over value handling, not dispatch | ADR 0022: deferred |
| Release profiles | no `lto`, `codegen-units` at default | measured in `dependency-analysis.md` |

## Dependencies and build

See `dependency-analysis.md`. Summary: `cargo machete` reports `insta` as an
unused dev-dependency of `tests`. `cargo deny` and `cargo audit` are clean.

## Code quality

See `rust-quality-audit.md`.
