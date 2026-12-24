# Remaining opportunities and rejected changes

What the 2026-12 work did not do, why, and what evidence exists for each
item. Ordered by expected value.

## Deferred, with evidence

### 1–3. Done after the first pass

Lock-free reads (sealed collections), borrowed member paths and the
builtins overlay for `date` were implemented later (ADR 0023,
`optimization-results.md`, "Report template"). What remains of them:

- Models built by hand and only frozen (`Value::freeze`, what
  `render_value` does) still take a read lock per member read. Hosts that
  convert per render can build them sealed (`Object::sealed`,
  `Array::sealed`): 1.5% on the report benchmark, more when a model is
  reused across renders.
- The concurrency tables in `concurrency-analysis.md` predate these
  changes and have not been re-measured.

### 4. Variable slots, interning, constant folding, raw-text merging

These remove name hashing, string comparisons, and work on constant
subexpressions. Profiles after the P1 work do not show them as dominant:
`try_get_variable` and `get_variable` take under 3% of the samples
together.

Scriban's scoping is dynamic (`with`, `include`, `import`, functions that
write globals). Slots would need a fallback path, and folding must not
change error spans or the order of side effects. Revisit after items 1–2.

### 4b. Escape markers as statements

Each `{{`/`}}` is a statement: about 2.7 ns per execution on the report
benchmark (a template with 16,700 fewer markers per render: 2,408 → 2,364
µs), so at most about 4% there. Removing them needs a change to the
public AST and would change how the instruction budget counts, or a
per-statement weight. Not done.

### 5. Bytecode VM

Deferred by ADR 0022: dispatch is not where the time goes.

### 6. Comparisons with other engines

Scriban is covered since 2026-12-21: `tools/scriban-bench` runs the shared
workloads and checks identical output
(`benchmarks/results/2026-12-21-phase6`). The planned comparison crate for
other engines (MiniJinja, Tera, Handlebars, Liquid) was not built. One external comparison exists: ReportForge's
`compare_with_minijinja` (same rows, equivalent templates, identical
output checked by that benchmark), reported in `optimization-results.md`.
It covers one report template on one machine and is not a general
claim.

Each engine needs equivalent templates with verified identical output.
Until they exist, no performance claim against those engines is made
(`performance-strategy.md` rule 4.1).

### 7. Floating-point output

`real/typical_page_100` spends about 5% of its samples in the standard
library's `flt2dec` (exact float formatting, through `format_f64` and
`math.format`). A shortest-representation formatter (`ryu`) would be
faster, but it must reproduce .NET's "R" round-trip text exactly. That
requires a differential check over many values before adopting it.

### 8. Process memory cap

With default limits, `a[2000000000] = 1` asks the allocator for about
50 GB. It now fails cleanly when refused, but the operating system may
grant it as virtual memory. A global memory budget (allocated bytes per
render) would need accounting in every allocation path of the runtime.
Today `max_collection_size`, `limit_to_string` and `output_limit` bound
the individual structures (`security-model.md`).

## Rejected after evaluation

| Change | Why rejected |
| --- | --- |
| `array.join` without copying the array | the separator conversion and item callbacks can run template code that changes the array; the copy keeps iteration safe |
| Inserting includes found in the engine cache into the per-render cache | costs a key allocation per include for a gain only when one render includes the same path repeatedly |
| LRU instead of FIFO for the include cache | a hit would need the write lock (ADR 0021) |
| Mutex-protected global regex cache | serialized threads; replaced by the per-thread cache (ADR 0020) |
| `panic = "abort"` or `target-cpu=native` in the workspace profile | changes behavior for embedders (unwinding) or portability of built binaries; left to consumers (`dependency-analysis.md`) |
| Boxing the big-object map (`Storage<ObjectData>` 240 → 112 bytes) | report benchmark with per-render conversion 3.36–3.40 → 3.57–3.59 ms (+5.5%), warm render unchanged; compared against an identical rebuild |
| ASCII `upcase`/`downcase` built in a stack buffer (one allocation instead of two) | warm report render 2.58–2.59 → 2.60–2.61 ms: no gain |
| `to_value` building each object sealed from a member vector | `serde/to_value` +6.2% (10 rows) and +7.8% (100 rows): one more allocation per object than inserting and sealing at the end |
| Output capacity learned from the previous render of a template | report render 2,355–2,373 → 2,412–2,430 µs; criterion `real`/`control` within ±3% |
| Converting literal arguments once instead of per call | nothing to save: a string literal passed to a `String` parameter is not converted by the interpreter; the allocation is the host signature's `String` (take `Arc<str>` to avoid it) |
| `itoa` / `memchr` as new dependencies | an in-house integer formatter (20 lines, unit-tested) and byte scans in the lexer gave the measured gain without a new dependency |
