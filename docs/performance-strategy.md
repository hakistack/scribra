# Performance strategy

This document records how Scribra is built with respect to performance, what
is measured today, what is planned, and the rules for making performance
claims.

**Status: a criterion benchmark suite exists (`crates/scribra/benches/render.rs`)
and section 2 records one baseline run with a profile.** No comparison with
Scriban has been measured, so no relative claim ("faster than ...") is
made. The crate descriptions do not claim speed.

## 1. Current design

The implementation favors correctness and compatibility first (the
compatibility suites are the current acceptance criteria), with a structure
chosen so that later optimization does not require a rewrite.

### 1.1 Compilation

- The lexer is handwritten and allocation-free per token: a token is a kind
  plus a byte `Span` into the source (`crates/scribra-syntax/src/lexer.rs`).
- The parser is recursive descent with precedence climbing and produces an
  immutable `ast::Page`. Source text is held once in an `Arc`-backed
  `SourceFile`; text blocks are stored as spans, not copies.
- Compiling is explicit and separate from rendering: `Engine::compile`
  returns a `Template` holding `Arc<ast::Page>`, so a template is parsed once
  and rendered any number of times, concurrently, without copying the tree.

### 1.2 Execution

- A **tree-walking interpreter** (`crates/scribra-runtime/src/interp.rs`)
  evaluates the AST directly. Operator semantics live in one module
  (`ops.rs`) that the interpreter only dispatches to, so a future bytecode
  VM can reuse it unchanged.
- **Values** (`value.rs`) are a compact enum. Strings are `Arc<str>`, so
  copying a string value is a reference-count increment. Integers stay in an
  `i64` and only become `BigInt` when they do not fit. Arrays and objects are
  `Arc<RwLock<..>>` with reference semantics; objects are insertion-ordered
  `IndexMap<Arc<str>, Slot>`.
- **Per-render context.** All mutable state lives in a `Context` created for
  each render from a shared `Arc<Environment>`. Creating one costs a shallow
  copy of the builtin root object plus the per-render namespaces (`date`), a
  fresh root object, and a shallow copy of the model's top-level members.
- **Budgets** are checked inline: a counter increment and comparison per
  statement (`check_abort`), the deadline and cancellation flag every 1024
  statements, a depth counter per evaluation frame, and `stacker`'s
  remaining-stack check around each recursive step on native targets.

### 1.3 Known costs

These are visible from the code. Section 2 says which ones the first
profile confirmed.

| Area | Current behavior |
|---|---|
| Collection access | every read or write takes the collection's `RwLock`; enumerations (`Array::to_vec`, `Object::entries`) copy into a new `Vec` |
| Loops | nothing is copied up front (ranges are lazy; arrays are read by index, and only `reversed` buffers the visited window); iterating an object allocates one `{key, value}` object per member; the loop state object (`for.index`, `for.first`, ...) is updated with eight map inserts per iteration, each allocating its key |
| Variable lookup | name lookups walk the loop stores, function scopes and the global-object stack, hashing the name at each level |
| Serde models | `Template::render` serializes and freezes the model on every call; hosts rendering one model many times can call `to_value` once and use `render_value` |
| Includes | the include page cache lives in the `Context`, so an included template is loaded and parsed again in every render |
| Cycle breaking | every collection allocated by a render is registered, and dropping the context walks what is reachable from the engine globals (ADR 0008) |
| Regex | compiled patterns are cached process-wide (256 entries behind a `Mutex`, cleared when full) |
| Output | text is written chunk by chunk with UTF-16 length accounting for the output limit; `IoOutput` forwards each chunk directly (wrap writers in `BufWriter`) |

The release profile keeps line-level debug info (`[profile.release] debug =
1`) so profiles of release builds are readable.

## 2. What is measured today

- **Correctness**, automatically: upstream fixtures (149/149 supported pass),
  builtin documentation examples (117/117), and differential testing
  against Scriban 7.6.1 (see [compatibility-report.md](compatibility-report.md)).
- **Robustness bounds**: `tests/tests/security.rs` asserts that hostile
  templates end within limits, with coarse wall-clock guards (for example a
  `for` over `1..5000000000` with `limit: 5` must finish in under a second).
  These are safety assertions, not benchmarks.
- **Performance**: `cargo bench -p scribra --bench render` runs these groups:

  | Group | Workloads |
  |---|---|
  | `parse` | compile the typical page template |
  | `render` | typical page (include, loop, conditions, filters, member access) over 10 and 100 products; the same with the serde model converted on every render |
  | `loop` | 10,000 iterations: sum, output, `while`, nested member access |
  | `call` | 1,000 calls: script function, host function, builtin, pipe chain |
  | `expression` | one precompiled rule over a small model |

### 2.1 Baseline (2026-12-06)

One run, to compare later changes against. It is not a comparison with any
other engine.

- Machine: Apple M1 Max, 64 GB, macOS 15.8.3. Toolchain: rustc 1.100.0,
  release profile.
- Command: `cargo bench -p scribra --bench render -- --warm-up-time 1 --measurement-time 3`.
- Median times. Criterion's confidence intervals were within ±1%.

| Benchmark | Time | Per item |
|---|---:|---:|
| `parse/typical_page` (~450 bytes) | 8.3 µs | |
| `render/typical_page/10` | 41.3 µs | 4.1 µs per product |
| `render/typical_page/100` | 364 µs | 3.6 µs per product |
| `render/typical_page_serde_model/10` | 48.0 µs | |
| `loop/for_10k_sum` | 5.54 ms | 554 ns per iteration |
| `loop/for_10k_output` | 4.95 ms | 495 ns |
| `loop/while_10k` | 5.46 ms | 546 ns |
| `loop/for_10k_member_access` | 7.69 ms | 769 ns |
| `call/script_function_1k` | 1.28 ms | 1.28 µs per call |
| `call/host_function_1k` | 739 µs | 739 ns |
| `call/builtin_1k` | 766 µs | 766 ns |
| `call/pipe_chain_1k` | 1.33 ms | 1.33 µs |
| `expression/evaluate_rule` | 1.45 µs | |

### 2.2 First profile

Taken with `sample` (macOS) on `{{ s = 0; for i in 1..10000; s = s + i; end; s }}`
in a loop, release build with debug info. Share of samples:

1. **Hashing, about 25%.** SipHash of `Arc<str>` keys
   (`RandomState::hash_one`, `Sip13Rounds::write`) for the variable lookups
   and the loop-state inserts. Every name is hashed again at each scope
   level.
2. **Allocation, about 15%.** `malloc` and `free`, mostly from the eight
   `for.*` inserts per iteration (each creates an `Arc<str>` key) and from
   `Value` drops.
3. **Integer arithmetic through `BigInt`.** `s + i` on two `i64` values goes
   through the big-integer path (`num_bigint` addition and `from_bigint`)
   instead of a checked `i64` fast path.
4. **Not significant:** `stacker::remaining_stack` was about 1% of samples,
   and the collection `RwLock` did not appear among the top frames.

So the most profitable next steps are, in order: a checked `i64` fast path
in `ops`, interning or reusing the loop-state keys, and resolving variables
to slots at compile time, which removes most of the hashing. Each change is
checked against the differential suite and this baseline.

## 3. Planned work

In order:

1. **Benchmark suite.** Done for parsing, rendering, loops, calls and
   expressions (section 2). Still to add: larger templates, `date` and
   `regex` builtins, include-heavy pages, and concurrent rendering of one
   template.
2. **Comparison with Scriban.** Run the same workloads against Scriban
   7.6.1 on the machine that hosts the oracle (`tools/scriban-oracle`,
   extended with a timing mode or paired with a BenchmarkDotNet harness),
   so both engines are measured on identical inputs, hardware and output
   checks. Results are only comparable when both outputs are verified
   identical.
3. **Profiling-driven fixes** to the costs listed in section 1.3, each
   justified by a benchmark delta:
   - caching compiled templates across renders (an engine-level include
     cache keyed by the loader's resolved path, with an invalidation story
     for loaders whose content changes);
   - allocation reduction: iterate collections without copying, reuse loop
     state, avoid per-member key/value objects where they are not observed,
     pre-size output buffers;
   - cheaper scope lookups: resolve variables to slots at compile time where
     the semantics allow it (the profile in section 2.2 puts hashing first);
   - a checked `i64` fast path for arithmetic.
4. **Bytecode VM** (later phase): compile the AST to a compact instruction
   stream executed by a loop instead of recursion, reusing `ops` and
   `convert` for all value semantics and the same `Context` budgets, so
   compatibility results stay identical. It is only worth doing if the
   benchmarks show interpretation overhead dominating; the tree-walker
   remains the reference until the VM passes every compatibility suite.

## 4. Rules

1. **No performance claim without a reproducible benchmark.** Documentation,
   READMEs, release notes, crate descriptions and commit messages must not
   state or imply speed or memory figures (absolute or relative to Scriban
   or other engines) unless they cite a benchmark that anyone can rerun.
2. **Reproducible means recorded:** the commit, the exact command, the
   toolchain versions (Rust, and .NET/Scriban for comparisons), the machine
   (CPU, memory, OS), the build profile, and the raw results with variance,
   not just a single number.
3. **Same work, same output.** Cross-engine comparisons use identical
   templates and models and verify that both engines produce the same output
   before timing it.
4. **Optimizations never change semantics.** Every optimization must keep
   the compatibility report and the differential suite unchanged; a faster
   but divergent result is a bug.
5. **Safety budgets stay on in benchmarks** unless a benchmark is
   explicitly about their cost, so measured numbers reflect the default
   sandboxed configuration.
6. Track regressions in CI (not yet wired: shared CI runners are too noisy
   for absolute thresholds) and record significant design decisions (VM,
   caches) as ADRs.
