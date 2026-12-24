# Performance strategy

This document records how Scribra is built with respect to performance, what
is measured today, what is planned, and the rules for making performance
claims.

**Status (2026-12-06): the measured work lives in [`docs/performance/`](performance/).**

| Topic | Document |
| --- | --- |
| Audit | [`audit.md`](performance/audit.md) |
| How to measure | [`benchmark-methodology.md`](performance/benchmark-methodology.md) |
| Baseline of HEAD `390cab5` | [`baseline.md`](performance/baseline.md) |
| Results | [`optimization-results.md`](performance/optimization-results.md) |
| Allocation, concurrency, dependencies, Rust quality | [`allocation-analysis.md`](performance/allocation-analysis.md), [`concurrency-analysis.md`](performance/concurrency-analysis.md), [`dependency-analysis.md`](performance/dependency-analysis.md), [`rust-quality-audit.md`](performance/rust-quality-audit.md) |
| What was not done | [`remaining-opportunities.md`](performance/remaining-opportunities.md) |

The shared workloads are in the `benchmarks/` crate. Sections 2.1–2.4 below
are the earlier measurements with `crates/scribra/benches/render.rs`, kept
for history. The comparison with Scriban 7.6.1 is in
[`benchmarks/results/2026-12-21-phase6`](../benchmarks/results/2026-12-21-phase6/comparison.md)
(one machine). The crate descriptions do not claim speed.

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
| Collection access | every read or write takes the collection's `RwLock`; enumerations (`Array::to_vec`, `Object::entries`) copy into a new `Vec`; objects with up to 8 members are a vector searched in order, bigger ones a map (ADR 0020) |
| Loops | nothing is copied up front (ranges are lazy; arrays are read by index, and only `reversed` buffers the visited window); iterating an object allocates one `{key, value}` object per member; the loop state object (`for.index`, `for.first`, ...) is updated with one `Object::insert_many` per iteration, under one lock and without allocating existing keys (ADR 0020) |
| Variable lookup | name lookups walk the loop stores, function scopes and the global-object stack, hashing the name at each level |
| Serde models | `Template::render` serializes and freezes the model on every call; hosts rendering one model many times can call `to_value` once and use `render_value` |
| Includes | with a loader that declares immutable content (`MemoryLoader`, `FileSystemLoader::immutable(true)`), compiled includes are cached by the engine (ADR 0021); otherwise the cache lives in the `Context` and each render loads and parses its includes again |
| Cycle breaking | every collection allocated by a render is registered, and dropping the context walks what is reachable from the engine globals (ADR 0008) |
| Regex | compiled patterns are cached per thread (256 entries per thread, cleared when full), so concurrent renders share no lock |
| Output | text is written chunk by chunk with UTF-16 length accounting for the output limit; `IoOutput` forwards each chunk directly, and `Template::render_to_writer` wraps the writer in an 8 KiB `BufWriter` |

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
  | `rows` | 5,000 host objects: `for.*` variables, a chain of builtins per row, member reads on small (3 members) and large (25 members) objects |
  | `parallel` | one shared template and model rendered on 1, 2, 4 and 8 threads at once: typical page, variable assignment, member assignment, `regex.match` |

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

### 2.3 Concurrent rendering (2026-12-06)

The `parallel` group renders on N threads at once; one iteration is one
render on every thread, so perfect scaling keeps the time flat. Same machine
as section 2.1 (10 cores, 8 of them performance cores; 128-byte cache
lines). Median times in µs:

| Workload | Threads | Before | After |
|---|---:|---:|---:|
| `variables` | 1 / 8 | 146.5 / 343.6 | 64.3 / 113.3 |
| `member_assign` | 1 / 8 | 160.1 / 341.6 | 68.5 / 80.6 |
| `regex` | 1 / 8 | 70.1 / 440.9 | 48.2 / 188.8 |
| `typical_page` | 1 / 8 | 49.2 / 250.0 | 34.9 / 309.3 |

"After" also includes an unrelated single-thread change to `Object` storage
made at the same time, so compare the 8-thread to 1-thread ratio, not the
single-thread times.

What was found and changed:
- **No false sharing.** No structure has fields written by different
  threads: a render's `Context` belongs to one thread, and the compiled
  template and engine are only read. Cache-line padding
  (`#[repr(align(..))]`) therefore does not apply.
- **True sharing on reference counts.** Names in the AST are `Arc<str>`
  shared by every thread that renders the template. Each assignment cloned
  the name, so all threads wrote the same counter. `Object::set_shared`
  clones the key only when the member is new; variable, loop-variable and
  member assignments use it. The 8-thread ratio went from 2.3x to 1.8x
  (`variables`) and from 2.1x to 1.2x (`member_assign`).
- **A global lock in `regex`.** The pattern cache was a process-wide
  `Mutex`; it is now one cache per thread. The 8-thread ratio went from
  6.3x to 3.9x.

Still open: a page that reads a **shared model** does not scale
(`typical_page`, 8.9x at 8 threads). Every read of a frozen collection
takes its `RwLock` and clones values, which writes the lock state and the
reference counts that all threads share. String literals in the AST
(`Arc<str>`) are also cloned on each evaluation. Possible fixes are
lock-free reads of frozen collections and literals that are not
reference-counted on each use; both change the value model (ADR 0007).

### 2.4 Single-thread hot paths (2026-12-06)

Measured with a report harness: a `for` over 5,000 host objects with
`Name`, `Balance` and `Active`, rendering
`{{ if r.Active }}<tr><td>{{ r.Name | string.upcase }}</td><td>{{ r.Balance | format 'N2' }}</td></tr>{{ end }}`
with a host `format` function. Release build, same machine as section 2.1,
model built once, median of 5 runs. A/B comparisons disable one change in
the same target directory.

| Template | Start | Now |
|---|---:|---:|
| The report above | 7.40 ms | 4.33 ms |
| Empty loop body | | 0.67 ms (about 135 ns per row) |
| `{{ r.Name }}` | | 1.19 ms |
| `{{ r.Name \| string.upcase }}` | | 2.59 ms |
| `r.Name \| string.upcase \| string.downcase \| string.size \| math.abs` and `x = math.round 1.5` | | 7.41 ms |

What changed (ADR 0020):
- **Object storage.** Objects with up to 8 members are a vector searched in
  order (`Members`), comparing length and first byte before the bytes.
  `Object::with_capacity` sizes them up front.
- **Loop state.** `Object::insert_many` updates the `for`/`while` object
  under one lock, without allocating keys that already exist, trying the
  expected slot first.
- **Calls.** Argument vectors are reused through `Context::arg_buffers`
  instead of being allocated per call, and the arguments are no longer
  collected into an intermediate vector.
- **Builtin names.** The builtins object and its namespaces use a fixed,
  unseeded hash (`Object::seal_trusted_names`); every other map keeps
  seeded SipHash. See security-model section 2.9.
- **ASCII case mapping.** `string.upcase` and `downcase` map ASCII byte by
  byte and return their input unchanged (no copy) when nothing changes:
  about 40 ns less per call on unchanged text. `capitalize`,
  `capitalizewords` and `handleize` map one character at a time without
  allocating: a template with all three went from 8.9 ms to 6.15 ms.
- **Native stack checks.** `stack::grow` runs on one evaluation frame in 4
  instead of every frame: 4.44 ms to 4.37 ms on the report (1–2 %, stable
  over repeated A/B runs).

Measured and not done:
- **Copying `String` results into `Arc<str>`** costs about 35 ns per
  `string.upcase` call (A/B returning the input instead). A reusable
  buffer that removes the intermediate `String` gave no measurable gain,
  because the copy into the `Arc` remains. Avoiding the copy needs another
  representation of strings in `Value` (ADR 0007), which is a public API
  change.
- **Builtin lookups** walk the loop stores and every global scope before
  the builtins, which costs about 30 ns per access compared with a loop
  variable (2–3 % of the report). A per-render negative cache would have
  to be invalidated by every scope write; not worth it at this size.
- **Call overhead** dominates builtin-heavy rows: a `string.upcase` call
  costs about 280 ns in total, of which the case mapping and the result
  copy are under 50 ns. The rest is resolving `string.upcase`, argument
  conversion and the call protocol. This is the next target.

## 3. Planned work

Status: items 1 and 3 were carried out in the 2026-12 work, except
variable slots, and item 4 is deferred by ADR 0022. Item 2 is open. The
current list is
[`performance/remaining-opportunities.md`](performance/remaining-opportunities.md).
The original plan follows.

1. **Benchmark suite.** Done for parsing, rendering, loops, calls and
   expressions (section 2). Still to add: larger templates, `date` and
   `regex` builtins and include-heavy pages. Concurrent rendering is
   measured (section 2.3).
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
