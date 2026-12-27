# Security model

Scribra is designed to render templates written by people the host does not
trust. This document states what that means, which properties the engine
provides, how they are enforced, what evidence exists for them, and what is
explicitly **not** protected.

## 1. Threat model

**Untrusted:** template source text (including included templates when the
loader serves user content), and template behavior at run time. An attacker
may submit any byte sequence as a template and may try to:

- read or write files, environment variables, the network or other
  processes;
- exhaust CPU (infinite loops, exponential work), memory (huge strings,
  collections or integers), the native stack (deep nesting or recursion), or
  the output channel;
- crash the host process (panics, stack overflow);
- escape the include root (path traversal, absolute paths, symlinks);
- tamper with data shared between renders (builtins, engine globals, other
  tenants' renders);
- trigger catastrophic regular-expression backtracking.

**Trusted:** the host application and everything it configures: the
`Engine` (options, limits, capabilities), registered host functions
(`EngineBuilder::function`, `raw_function`), engine globals, the
`TemplateLoader` and its roots, the clock, the model data passed to a render,
and the Rust process itself.

## 2. Sandbox properties

### 2.1 No ambient I/O

Templates can only reach outside the engine through functions the host
exposes. The standard library (`crates/scribra-stdlib`) contains no
filesystem, environment, network or process access; the only `std::fs` use
in the library crates is `FileSystemLoader` (`crates/scribra/src/fs.rs`),
which the host must opt into. The two capabilities that touch the outside
world are explicit (`Capabilities`, `crates/scribra-runtime/src/limits.rs`):

| Capability | Default | Guards | Denied error |
|---|---|---|---|
| `include` | `true` | `include`, `include_join` (and still requires a loader) | `ErrorKind::Permission`: `Unable to include <x>. Including templates is not allowed by the sandbox.` |
| `clock` | `true` | `date.now` (and the clock-based seed of `math.random` / `math.uuid`) | `ErrorKind::Permission`: `Access to the clock is not allowed by the sandbox.` |

`Capabilities::none()` disables both and is recommended for hostile input.
The clock is enabled by default only because builtins such as `date.now` need
it for compatibility.

### 2.2 Includes only through an explicit loader

There is no default loader: `include` without one fails (`Unable to include
<x>. No TemplateLoader registered in TemplateContext.TemplateLoader`).
Loaders are trusted host code implementing `TemplateLoader::resolve` (name →
path, the cache key) and `TemplateLoader::load` (path → text). Two are
provided:

- `MemoryLoader` serves a fixed map of names to texts.
- `FileSystemLoader` (feature `fs`) confines reads to its roots:
  - names containing NUL, `..`, a root (`/`) or a Windows prefix component
    are rejected **before** touching the filesystem (`Template name `...`
    must be a relative path inside the template root`);
  - roots are canonicalized when the loader is built; every candidate file
    is canonicalized and must still start with its canonical root, so a
    symlink pointing outside the root is not served;
  - `load` refuses any path outside the roots, even if called directly;
  - files larger than `max_file_size` (default 16 MiB) are refused;
  - optional extensions (`with_extension("scriban")`) are tried after the
    exact name.

  Choose roots that contain only templates: everything readable under a root
  is includable.

Loaders can also be asynchronous (`AsyncTemplateLoader`, ADR 0025). They
are trusted host code too, and the same rules apply: names are resolved
synchronously by the loader on every include, so a loader confines names
there.

The engine keeps compiled templates across renders (ADR 0026). It never
skips name resolution, so a cached page is only served for a name the
loader resolves now; the loader's `CachePolicy` decides whether its text is
re-checked. The cache is bounded by `EngineBuilder::include_cache` (number of
pages) and by `max_source_len` (size of each).

Include recursion is bounded twice: by `Limits::max_include_depth` (default
64) and by `Limits::recursion_limit`, because each include also counts as a
call.

### 2.3 Resource limits

All budgets live in `Limits` (`crates/scribra-runtime/src/limits.rs`); `0`
or `None` disables a budget. Exceeding one produces a structured error
(`ErrorKind::ResourceLimit`, `Timeout` or `Cancelled`), never a panic.

| Field | Default | `Limits::strict()` | What it bounds |
|---|---:|---:|---|
| `loop_limit` | 1000 | 100 000 | iterations of one outermost loop nest, cumulative across nested loops, loops in called functions, items skipped by `offset` or buffered by `reversed`, builtin internal iterations, list operators and `^` expansion; also the size of a range expression |
| `recursion_limit` | 100 | 64 | depth of function calls and includes |
| `limit_to_string` | 1 048 576 | 1 048 576 | UTF-16 length of one value-to-string conversion and of the result of string multiplication, concatenation, interpolation and the builtins that build strings; default output cap |
| `output_limit` | `None` (falls back to `limit_to_string`) | `Some(4 MiB)` | total rendered output, including capture buffers |
| `output_limit_throws` | `false` (truncate with `...`) | `true` | fail instead of truncating the output |
| `string_limit_throws` | `false` (truncate with `...`) | `true` | fail instead of truncating a conversion |
| `object_recursion_limit` | 20 | 20 | nesting when formatting or comparing structures (also catches cycles) |
| `max_instructions` | `None` | `Some(10 000 000)` | executed statements (plus some builtin steps) |
| `timeout` | `None` | `Some(2 s)` | wall-clock time of a render |
| `max_collection_size` | `None` | `Some(100 000)` | items in a collection built by the template |
| `max_include_depth` | 64 | 16 | include nesting |

Other bounds that are always on:

- **Integers**: literals and results are limited to `MAX_INTEGER_BITS`
  (65 536 + 64 bits) and shift amounts to `MAX_SHIFT` (65 536), checked
  before the work is done (`2 ^ 100000000` in Scientific mode, `1 << 100000000`).
- **Ranges** larger than `loop_limit` are rejected when created. Ranges are
  lazy whatever their bounds, and `for`/`tablerow` read their source by
  index, so with every limit disabled (`Limits::unlimited()`) a loop over
  `1..5000000000` with `limit: 5` does five iterations of work and
  `0..100000000000000000000` costs nothing until it is enumerated.
  Materializing a range reserves no more than a small buffer up front,
  polls cancellation and the timeout, and is refused whatever the limits
  when the range is longer than any vector can hold, so no capacity
  computation can overflow.
- **String multiplication and concatenation** are checked against
  `limit_to_string` before allocation.
- **Growing an array by index** (`a[i] = x` past the end, with the relaxed
  indexer) is checked against `max_collection_size`. The memory is
  reserved fallibly first, so a request the allocator refuses fails with a
  runtime error instead of aborting the process. With the default limits
  (`max_collection_size: None`), a template can still ask for an array of
  up to `i32::MAX` elements (about 50 GB). The operating system may grant
  that much virtual memory, so set `max_collection_size`
  (`Limits::strict()` does) for untrusted templates.
- **Linear-time paths**: these run in time linear in their input:
  - lexing;
  - converting values to strings;
  - `object.to_json`, `regex.replace`, `date.to_string`;
  - JSON parsing, number padding and date patterns.

  `tests/tests/security.rs` has a timing-bounded test for each (see
  `docs/performance/audit.md`).
- **Parser nesting**: `ParserOptions::expression_depth_limit` (250) with an
  absolute cap of `HARD_DEPTH_LIMIT` (1024).
- **Cancellation**: `CancellationToken` (shared `AtomicBool`) passed to
  `Template::render_to_output`; `cancel()` from any thread stops the render
  with `ErrorKind::Cancelled`.

Important nuance: the loop counter is reset when an outermost loop starts,
so `loop_limit` bounds each loop nest, not the total work of a render (a
template with many sequential top-level loops runs each up to the limit).
Set `max_instructions` and `timeout` to bound total work.

### 2.4 Native stack safety

The parser and the interpreter are recursive. A template must not be able to
overflow the host thread's stack, whatever its size
(`crates/scribra-syntax/src/stack.rs`, ADR 0014):

- **Native targets:** every recursive parse and evaluation step runs through
  `stack::grow`, which uses `stacker::maybe_grow` to switch to a new 4 MiB
  heap-allocated segment (`SEGMENT_SIZE`) when less than 256 KiB
  (`RED_ZONE`) of stack remains. Total growth is bounded by logical depth
  counters: the parser's nesting limit, `recursion_limit`, and
  `Context::max_native_depth` (`DEFAULT_MAX_NATIVE_DEPTH` = 10 000 nested
  evaluation frames), which reports `Exceeding recursive depth limit, near to
  stack overflow` even when `recursion_limit` is `0`.
- **Check interval:** the interpreter checks the remaining stack on one
  evaluation frame in 4 (ADR 0020). The frames in between fit in the
  red zone: measured frames are at most about 3 KiB per level in release
  builds and 17 KiB in debug builds. The depth counters still run on every
  frame.
- **Dropping:** nested arrays and objects are dropped iteratively, whatever
  their depth, and nested template blocks move to a new segment when the
  stack runs low (ADR 0014, amendment).
- **wasm targets:** the stack cannot grow, so the parser and interpreter use
  an address-based budget measured from the entry point:
  `parser::STACK_BUDGET` (1 MiB) for parsing and `Context::stack_budget`
  (`DEFAULT_STACK_BUDGET`: 512 KiB in optimized builds, 2 MiB in debug
  builds) for evaluation.

### 2.5 Isolation between renders

- Builtins are frozen objects shared by all renders; the only per-render
  copies are the namespaces listed in `Environment::per_render_namespaces`
  (`date`, so `date.format` can be assigned). Assigning a builtin member
  fails (`Cannot set a value for the readonly member: string.upcase`).
- Engine globals (`EngineBuilder::global`, `function`) are frozen and their
  members read-only. A template assignment to the same name creates a
  shadowing variable in the render's own root object and is invisible to
  other renders.
- Each render has its own `Context`; nothing a template creates (variables,
  functions, collections, include cache, builtin state) outlives it or is
  visible to concurrent renders of the same `Template`.
- Models converted by `Template::render` / `to_value` are frozen, so a
  template cannot modify them (`Collection is read-only.`).

### 2.6 Regular expressions

The `regex` builtins run on the Rust `regex` crate, which guarantees
linear-time matching: there is no backtracking, so patterns such as
`(a+)+$` cannot cause catastrophic run times. Patterns are compiled with a
10 MiB size limit (`size_limit` and `dfa_size_limit`) and a nesting limit of
250. Constructs the crate does not support (backreferences, lookaround,
atomic groups) fail with an `Invalid pattern` error; this is a documented
divergence from .NET regular expressions. Compiled patterns are cached per
thread (at most 256 per thread), so the cache's memory grows with the
number of rendering threads.

### 2.7 Cycles

Arrays and objects have reference semantics, so templates can build cycles
(`a = {}; a.self = a`). Formatting or comparing a cyclic structure stops at
`object_recursion_limit` with `Structure is too deeply nested or contains
reference loops.` When the render ends, collections allocated by the render
that are not reachable from the engine globals or kept values are cleared,
which breaks the cycles so their memory is freed (`Options::break_cycles`,
default `true`, ADR 0008).

### 2.8 Memory safety and panics

- `unsafe` code is forbidden: each library crate declares
  `#![forbid(unsafe_code)]` and the workspace lint table sets `unsafe_code =
  "forbid"` for every member.
- The lexer and parser never panic on any input (property tests in
  `crates/scribra-syntax/tests/no_panic.rs`); malformed input produces
  diagnostics. Runtime failures are `RuntimeError` values.
- Fuzz targets for the lexer, parser and evaluation entry points live in
  `fuzz/` (outside the workspace; they need nightly Rust and `cargo-fuzz`).

### 2.9 Hash flooding

An attacker who controls many keys of a hash map can pick keys that
collide, so that every insert or lookup walks a long chain. Templates add
names to objects (`o[key] = v`, `object.from_json`), and host models can
carry names from outside. So every map of member names uses the standard
library's seeded SipHash, with one exception (ADR 0020):

- The builtins object and its namespaces use `FixedHasher`, a fast hash
  without a seed. Only `EngineBuilder::build` selects it, through
  `Object::seal_trusted_names`, and only on those objects. Their names are
  fixed by Scribra, and builtins only come from the standard library.
- Flooding needs colliding names in the map. A template can only look up
  names in these maps, and a lookup of any name costs at most the longest
  chain that the fixed names already form.
- If a name is ever added to a fixed map (for example, assigning a new
  member to a per-render copy of the `date` namespace), the map moves back
  to SipHash before the insert.
- Freezing never selects the fixed hash: frozen host models and engine
  globals keep SipHash. Tests in `crates/scribra-runtime/src/value.rs`
  check both rules (`trusted_names_use_the_fixed_hash_until_a_name_is_added`
  and `freezing_host_data_keeps_the_seeded_hash`).

## 3. Evidence

The hostile-template suite `tests/tests/security.rs` runs on the default
test-thread stack on purpose. Each property above maps to at least one test:

| Property | Tests |
|---|---|
| Loop budget | `infinite_while_hits_the_loop_limit`, `nested_loops_share_the_cumulative_budget` |
| Recursion and native depth | `unbounded_recursion_hits_the_recursion_limit`, `unlimited_recursion_is_still_bounded_by_the_native_depth_budget`, `renders_are_safe_on_small_thread_stacks` (128 KiB thread), `deeply_nested_values_are_dropped_iteratively`, `deeply_nested_templates_are_dropped_on_small_stacks` |
| Parser nesting | `deeply_nested_parentheses_are_a_parse_error`, `deeply_nested_arrays_and_statements_are_bounded` |
| String growth | `exponential_string_growth_is_bounded`, `string_multiplication_respects_limit_to_string` |
| Ranges and integers | `huge_ranges_are_not_materialized`, `big_integer_ranges_are_lazy_with_every_limit_disabled`, `printing_a_huge_range_stops_on_the_timeout`, `for_loops_over_huge_ranges_visit_only_their_window`, `huge_integers_are_rejected` |
| Cycles | `self_referencing_objects_are_rejected_and_dropped`, `self_referencing_arrays_compare_safely` |
| Regex | `catastrophic_regex_runs_in_linear_time` |
| Time, instructions, cancellation | `timeout_interrupts_long_renders`, `instruction_budget_interrupts_long_renders`, `cancellation_stops_a_render` |
| Output and collections | `output_limit_is_enforced`, `collection_size_limit_is_enforced` |
| Includes | `include_recursion_is_bounded`, `include_without_loader_is_refused` |
| Filesystem loader | `filesystem::loads_files_inside_the_root`, `filesystem::rejects_traversal_and_absolute_paths`, `filesystem::rejects_symlink_escape` (Unix) |
| No panics | `arbitrary_inputs_never_panic` |

Isolation is covered by `tests/tests/integration.rs`:
`one_template_renders_concurrently_with_isolated_state`,
`input_data_is_frozen_and_shared_across_renders`,
`engine_globals_are_shared_but_never_mutated`.

## 4. What is not protected

- **Process memory is not hard-capped.** Limits bound the size of individual
  strings, collections, integers and the output, but not their sum: many
  values each under the limits can still use a lot of memory. Run untrusted
  renders in a process or container with an OS-level memory limit if that
  matters.
- **Source size is capped only at 4 GiB by default.** Sources over
  `ParserOptions::max_source_len` are rejected with `SBR1003` before they
  are lexed. This applies to included templates too. The default is the
  32-bit span limit; set `EngineBuilder::max_source_len` to a lower value
  for untrusted input.
- **Host functions, loaders and globals are trusted.** They run with the
  host's privileges, are not subject to the sandbox, and a long-running host
  function is not interrupted by `timeout` or cancellation (only checked
  between counted steps). A host function can call back into templates and
  should charge its own iterations (`Context::step_loop_internal`) and check
  `Context::check_cancelled`.
- **Asynchronous host functions are trusted too** (ADR 0027). Their
  futures run on the host's executor. An asynchronous render runs inside
  its task's `poll`, so a long pass occupies the executor thread like any
  synchronous work; the limits stop runaway templates. While a render waits
  for host futures, its timeout still applies (a timer wakes it and the
  render fails with `SBR3007`), and dropping the task cancels it and drops
  the futures. A pending future makes the render run again from the start:
  each pass is bounded by the limits, impure functions run once, and after
  8 passes the render finishes on a worker thread (at most 16 idle). At
  most 1024 pure calls start speculatively per render, possibly with
  arguments the template does not end up using: declare a function pure
  only if such calls are harmless.
- **Timeout and cancellation are polled**, every 1024 counted instructions
  (statements plus some builtin steps) and inside long builtins. A single
  expensive operation between two polls (for example one regex or string
  builtin on a 1 MiB input) runs to completion first.
- **The loop budget is per loop nest**, not per render (section 2.3).
- **No wall clock on `wasm32-unknown-unknown`.** There `timeout` is ignored
  (`Deadline` is a no-op) and the system clock is unavailable (`date.now`
  fails unless the host sets `EngineBuilder::clock`). Use
  `max_instructions` and cancellation instead.
- **Default limits truncate rather than fail.** With `Limits::default()`,
  output longer than 1 048 576 UTF-16 code units is silently truncated and
  ends with `...`. This matches the reference engine and is verified by the
  differential case `curated/big-output-truncated`. Use `output_limit_throws` / `string_limit_throws` (both on
  in `Limits::strict()`) when truncation is unacceptable.
- **Host models are frozen.** Every render entry point (`render`,
  `render_value`, `Engine::new_context`) freezes the model's values before
  use. Templates can add top-level variables but never mutate host data,
  and render-owned collections never end up inside host data (tested by
  `render_value_never_mutates_host_data`). The freeze is visible to the
  host: a `Value` passed to `render_value` stays read-only afterwards.
- **`math.random` and `math.uuid` are not cryptographically secure.** They
  use a per-render xorshift generator. It is seeded from `std`'s
  process-random `RandomState` keys, a global counter and the clock (the
  seed contains no memory addresses). Do not use them for secrets.
- **Side channels** (timing, memory usage) are out of scope.

## 5. Recommended configuration for untrusted templates

```rust
use std::time::Duration;

use scribra::{Capabilities, CancellationToken, Engine, Limits, Value};

fn render_untrusted(source: &str, model: &impl serde::Serialize) -> scribra::Result<String> {
    let engine = Engine::builder()
        // Reject oversized sources (and included templates) before parsing.
        .max_source_len(256 * 1024)
        // No include, no clock.
        .capabilities(Capabilities::none())
        // Conservative budgets that fail instead of truncating:
        // loop 100 000, recursion 64, output 4 MiB, 10 M instructions,
        // 2 s timeout, 100 000 items per collection, include depth 16.
        .limits(Limits { timeout: Some(Duration::from_secs(1)), ..Limits::strict() })
        .build();

    let template = engine.compile(source)?;

    // `to_value` freezes the model so the template cannot modify it.
    let model: Value = scribra::to_value(model)?;
    let mut out = String::new();
    let token = CancellationToken::new(); // keep a clone to cancel from another thread
    template.render_to_output(&model, &mut out, Some(token))?;
    Ok(out)
}
```

Notes:

- Build the `Engine` once and reuse it; it is cheap to clone and
  `Send + Sync`.
- If includes are needed, grant only that capability and use a
  `MemoryLoader` or a `FileSystemLoader` rooted at a directory that contains
  only templates:
  `.capabilities(Capabilities { include: true, clock: false })
  .loader(loader)` where `loader` is a `MemoryLoader` or the result of
  `FileSystemLoader::new("templates")` (an `io::Result`, since the root is
  canonicalized immediately).
- If `date.now` is needed, prefer a deterministic `EngineBuilder::clock`
  over the system clock.
- Keep host functions small, bounded and side-effect free; they are outside
  the sandbox.
- Enforce an OS-level memory limit for multi-tenant deployments.
