# Rust quality audit

State of the code base after the 2026-12 performance work. Commands are
run from the workspace root.

## Safety

- `unsafe_code = "forbid"` in `[workspace.lints.rust]`. Every crate
  inherits it, and the library crates also declare
  `#![forbid(unsafe_code)]`. None of the changes needed `unsafe`. The
  integer formatter (`context.rs::format_i64`) and the inline indentation
  buffer (`Indent::Inline`) use checked `str::from_utf8` on bytes they
  wrote themselves, instead of the unchecked variant.
- The only `expect` calls left in library code state structural
  invariants that hold by construction:
  - `scribra-html/src/compiler.rs:354,399`: a vector created with one element;
  - `scribra-stdlib/src/numfmt.rs:457`: a vector created with one element.
- Panics reachable from templates that were found and fixed are listed in
  `audit.md` (P0 #3 and #4; #5 panicked in debug builds). Each has a
  regression test in `tests/tests/security.rs`.

## Lints

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps` | clean |

Workspace lints: `missing_debug_implementations` and `rust_2018_idioms`
warn, and clippy's `dbg_macro`, `todo` and `unimplemented` warn. CI turns
warnings into errors. The new types (`IncludeCache`, the benchmark types)
implement `Debug`.

There is one lint exception, written as `#[expect]` with a reason, never
as `#[allow]`: `benchmarks/src/lib.rs` keeps a price step of `3.14159`.
That flags `clippy::approx_constant`, but the value is benchmark data, not
an approximation of π. Changing it would change the workload outputs, and
the recorded baselines would no longer be comparable.

Not adopted: enabling the `clippy::pedantic` or `clippy::perf` groups
workspace-wide. `perf` lints are already part of the default `clippy::all`
set that CI denies. `cargo clippy --workspace --lib --all-features -- -W clippy::pedantic`
reports 751 findings, mostly style:
- 304 suggest `#[must_use]`;
- 74 ask for an `# Errors` doc section;
- about 190 are numeric casts.

The casts were checked in the code touched by this work: they are bounded
(UTF-16 counts, digit counts). Turning them on would be a separate
style pass with no measurable runtime effect, so it is out of scope for
this work.

## Patterns fixed in this work

| Pattern | Where | Replaced by |
| --- | --- | --- |
| Recomputing a length over a growing buffer on each append | stringify, `to_json`, `regex.replace`, `strftime` | running counters (`Utf16Buf`, `JsonWriter::units`) |
| `insert(0, c)` in a loop | number padding | `pad_zeros`, one allocation |
| `chars().nth(n)` in a loop | lexer `peek` | byte scans |
| `format!` on a success path | parser error messages | built only on error |
| `to_string()` of a borrowed value, then compare | string ops, indexing, `html_encode` | `Cow` / borrowed fast paths |
| Comparator returning `Equal` on error | `array.sort` | comparability pre-check |
| Unchecked arithmetic on parsed input | date offsets, array growth | `checked_*`, `try_reserve_exact` |
| Unbounded side tables | cycle registry, regex cache | compaction and bounded eviction |

## Tests

| Suite | Count |
| --- | --- |
| `cargo test --workspace --all-features` | all pass, including compatibility (149/149 fixtures), documentation examples (117/117), the differential suite against Scriban 7.6.1 (20,727/20,921 cases match; the 194 known divergences are unchanged, and the 5 new curated cases match) and proptests |
| `cargo test --workspace --doc` | pass |
| `cargo test -p scribra --no-default-features` | pass |
| `cargo check -p scribra --target wasm32-unknown-unknown` | pass |

New tests:
- **`tests/tests/security.rs`:** a regression test for each P0 finding.
- **`tests/tests/integration.rs` (module `include_cache`):** the engine cache.
- **`context.rs`:** a unit test for `format_i64`.

No existing test was changed to accept new behavior. Two of the new
regression tests were corrected while writing them, because their first
version asserted something that was wrong:
- **Index past `i32::MAX`:** the first test used such an index, but
  indices are `int`, so that is a conversion error, not an allocation.
- **Huge date offset:** the first test expected an empty string. An
  unparseable date gives the same result as any other failed parse, and
  the test now compares the two.

## Fuzzing

The six `cargo fuzz` targets run in CI (the loop now includes
`html_compile`, which was built but never run). Local run on the final
tree: nightly, libFuzzer, `-max_total_time=60 -max_len=4096 -timeout=10
-rss_limit_mb=2048`, no crash, timeout or out-of-memory report.

| Target | Runs in 61 s |
| --- | ---: |
| `expression_eval` | 625,906 |
| `html_compile` | 584,828 |
| `lexer` | 2,555,760 |
| `parser` | 608,658 |
| `script_eval` | 682,143 |
| `template_render` | 385,017 |
