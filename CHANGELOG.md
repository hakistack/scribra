# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.0] - 2026-12-27

All 21,006 differential cases now give the output of Scriban 7.7.0, byte for
byte. 0.2.0 differed in 194 of its 20,971.

### Added

- `Value::Char`, `Value::Long` and `Value::DateEnum`, the .NET types behind
  those cases. A `match` on `Value` without a `_` arm needs them.
- `Object::is_pair`, `Value::long`, `Context::convert_first_argument` and
  `DateTime::weekday`.

### Changed

- **Characters**: enumerating a string (`for`, `array.*`, `^`) gives
  characters, not one-letter strings. They print without quotes inside a list
  (`[a, b]`), have no `size`, are a `number` for `object.typeof`, and never
  equal a string in `array.contains` and `array.uniq`. Operators (`+`, `==`,
  `case`) still treat them as strings.
- **Object entries**: the `{key, value}` items of an enumerated object are
  read-only, cannot be enumerated, and equal each other by key and value. `^`
  expands an object into them.
- **Dates**: `day_of_week` and `kind` print their names (`Thursday`, `Local`),
  and `kind` is no longer a string. Both still compute and serialize as
  numbers.
- **Integers**: `-2147483648`, `string.to_long` and `ticks` are `long` even
  when small, which shows in type names, in `array.contains`, and in
  hexadecimal formats.
- `object.to_json` writes integers beyond 64 bits as .NET does, as an object
  of properties (`{"IsPowerOfTwo":...}`). Convert them to a string first to
  keep the digits.
- `empty` is no longer accepted where a function or operator needs an integer.

### Fixed

- Functions passed to `array.each`, `array.filter`, `array.any` and
  `array.join` convert their arguments and check how many they get:
  `[1, 2] | array.each @string.size` gave `[0, 0]`.
- Error messages of an index past the end of a string and of a negative
  padding width.

## [0.2.0] - 2026-12-27

The reference engine is now Scriban 7.7.0 (0.1.0 followed 7.6.1).

### Added

- `string.raw`, which returns its text unchanged. `auto_escape` still encodes
  it; `html.raw` is the function that writes markup (ADR 0028).
- `object.format` with a culture formats the numbers and dates inside an
  object in that culture.

### Changed

- **Cultures**: only the names .NET installs are accepted. `iv`, `fr_FR`
  and unknown names such as `xx` now fail; use `""` for the invariant
  culture.
- **Integers**: the largest shift is 65,536 and the largest integer has 65,600
  bits (both were about one million). Integer literals over the limit are
  parse errors.
- **Loops**: `limit: 0` visits nothing. The items that `offset` skips and
  `reversed` buffers count toward the loop limit. Changing an array while a
  loop with `offset` or `limit` reads it fails, as it already did without
  them.
- **Loop limit**: array operators, `^` argument expansion, `array.sort` paths,
  `string.split`, `regex.matches` and `regex.split` count the items they
  visit.
- **String limit**: concatenation, interpolation, `include_join` and
  `string.truncatewords` fail when the result exceeds `limit_to_string`.
- **Errors**: messages quote values as templates print them, cut to 256
  characters. `object.eval` and `object.eval_template` pass limit, timeout and
  cancellation errors through unchanged, located in `<input>`.
- Inside `? :`, the operand of a unary operator no longer takes
  `name: value` as a named argument, so `x ? -y : z` parses.

## [0.1.0] - 2026-12-26

First release on crates.io.

### Added

- Cargo workspace: `scribra-syntax` (lexer, parser, AST, diagnostics,
  visitors), `scribra-runtime` (values, interpreter, limits, loaders,
  output), `scribra-stdlib` (the eight Scriban builtin namespaces) and the
  `scribra` facade (`Engine`, `Template`, `Script`, `Expression`,
  `context!`, serde bridge, `FileSystemLoader` behind the `fs` feature).
- The Scriban 7.6.1 language in template, script-only and expression modes,
  including `wrap`, `capture`, `readonly`, `import`, `with`, `tablerow`,
  `case`/`when`, functions in all forms, pipes and implicit calls.
- The `array`, `date`, `html`, `math`, `object`, `regex`, `string` and
  `timespan` builtins.
- Sandbox: loop, recursion, string, output, collection, instruction and
  include-depth limits, wall-clock timeout, cancellation, capabilities, and
  native stack protection on any thread size.
- Compatibility suite over the vendored Scriban 7.6.1 fixtures and builtin
  documentation examples, a differential suite against a .NET oracle with
  recorded answers, security and integration tests, fuzz targets and CI.
- Documentation: architecture, language specification, runtime semantics,
  security model, performance strategy, compatibility matrix and report,
  roadmap, implementation status and ADRs.
- Criterion benchmarks (`cargo bench -p scribra --bench render`) with a
  recorded baseline and profile in `docs/performance-strategy.md`.
- Property tests for numeric operators and conversions in
  `scribra-runtime` (`ops.rs`).
- HTML mode (ADR 0019, feature `html`, crate `scribra-html`):
  - valid-HTML templates with `sb-for`, `sb-if`/`sb-else-if`/`sb-else`,
    `sb-with`, `sb-attr:NAME`, `sb-text`, `sb-html`, `sb-raw` and
    `<template sb-*>`, each also as `data-sb-*`;
  - context-aware escaping (text, attributes, URL scheme allowlist), with
    compile errors for dynamic values in script, style, event-handler and
    SVG animation contexts;
  - the `raw_html` capability for unescaped output;
  - optional `data-sb-n` node ids and `Template::html_nodes`;
  - diagnostics `SBR1101`–`SBR1105` with HTML lines and columns.
- `scribra` command line (`crates/scribra-cli`):
  - `scribra check` reports `file:line:column` diagnostics or versioned
    JSON, with exit status 0/1/2;
  - `scribra gen-editor-data` writes VS Code `html.customData` and
    JetBrains `web-types` files.
- Performance work (`docs/performance/`):
  - benchmark crate `benchmarks/` (`scribra-benchmarks`, not published)
    with 47 shared workloads, a criterion suite, and `verify`, `latency`,
    `alloc` (dhat) and `profile` binaries;
  - recorded baselines in `benchmarks/results/`;
  - an audit, methodology, results and the remaining opportunities.
- `Template::render_into(&Value, &mut String)` renders into a reused
  buffer.
- Engine-level cache of compiled included templates (ADR 0021):
  - `TemplateLoader::is_immutable` (default `false`; `true` for
    `MemoryLoader`);
  - `FileSystemLoader::immutable`;
  - `EngineBuilder::include_cache` (capacity, `0` turns it off);
  - `Engine::clear_include_cache`, `IncludeCache`, `DEFAULT_INCLUDE_CACHE`
    and `Environment::include_cache`.
- Host data read in place (ADR 0024): `HostData` and `HostValue`
  (re-exported by `scribra`), `Object::host` and `Array::host`. A host that
  keeps its model behind an `Arc` lends it to templates without converting
  it per render: member reads and `for` loops ask the host for the member or
  item alone; any other use converts that node once into a sealed
  collection. Host collections are sealed.
- Asynchronous rendering (ADR 0027, feature `async`, no new dependency):
  - `Template::render_async`/`render_value_async`,
    `Script::evaluate_async`/`evaluate_value_async`/`evaluate_as_async`/
    `run_value_async` and the `evaluate_*_async` methods of `Expression`
    return a `RenderTask`, a `Send` future that works with any executor;
    dropping it cancels the render;
  - the render runs inside the task's `poll`, on the caller's thread, with
    no thread handoff and no threads at all (it works on
    `wasm32-unknown-unknown`); a pending host future stops the pass, and the
    render runs again from the start with every answer recorded, impure
    calls exactly once;
  - concurrency within a render: after a pending future the pass goes on
    speculatively and starts calls to pure functions at once
    (`EngineBuilder::pure_async_function`, `pure_function`, `Effects`,
    `Function::with_effects`); identical pure calls share one answer;
  - asynchronous host functions: `EngineBuilder::async_function` (typed
    closures returning a future, `IntoAsyncFunction`),
    `EngineBuilder::raw_async_function`, `EngineBuilder::function_value` and
    `Function::host_async`;
  - asynchronous loaders: `AsyncTemplateLoader` and
    `EngineBuilder::async_loader`;
  - `scribra_runtime::task` (`RenderTask`, `AsyncRun`, `BoxFuture`) and
    `Context::set_async`, `Context::is_async` and `Context::render_seed`;
  - renders that stop on many impure calls finish on a worker thread after
    8 passes (the bridge of ADR 0025, now internal);
  - the example `async`.
- Compiled templates by name and cache policies (ADR 0026):
  `Engine::get_template`, `Engine::get_template_async`,
  `Engine::invalidate_template`, `IncludeCache::remove`, `CachePolicy`,
  `TemplateLoader::cache_policy`, `TemplateLoader::fingerprint` and
  `FileSystemLoader::cache_policy`.
- Auto-escape for text templates (ADR 0028): `EngineBuilder::auto_escape`,
  `EngineBuilder::markup_function`, `Options::auto_escape`,
  `Options::markup_functions` and the `html.raw` builtin (only in engines
  with `auto_escape`; needs the `raw_html` capability).
- `[package.metadata.docs.rs] all-features = true` for `scribra`.
- `.gitattributes` keeps LF line endings on every platform (the
  compatibility fixtures are compared byte for byte).

### Fixed

- HTML mode let a value complete a tag: `John <{{ email }}>` with a model
  value such as `img src=x onerror=...` rendered a live element, although
  the value was escaped. A literal `<` or `</` that could join a value is now
  a compile error (`SBR1103`; write `&lt;`), and so is a `{%{ }%}` block that
  leaves markup open (`SBR1101`).
- HTML mode accepted malformed markup that browsers read differently, which
  could leave a `<script>` or `<style>` open around a value: tags in
  `<title>` or `<style>` within `<svg>`, `<style/>` within `<foreignObject>`,
  CDATA sections with a `>`, comments such as `<!-->`, `<!--<script>` in a
  script, and markup that crosses `</noscript>`. They are now compile errors
  (`SBR1101`).
- HTML mode did not recognize escape blocks with more than one `%`
  (`{%%{ ... }%%}`).
- Stack overflows (which abort the process) when deeply nested data is
  dropped (ADR 0014, amendment):
  - values nested by a template, such as `a = [a]` in a loop: from 900
    levels, within the default limits, on a 128 KiB thread in debug
    builds, and from tens of thousands of levels on a 2 MiB thread in
    release builds with a higher `loop_limit`. Arrays and objects are now
    dropped iteratively;
  - templates with a few hundred nested blocks on small thread stacks.
    `Block` and `FunctionDecl` now move to a new stack segment when needed,
    as do the AST visitor and the expression printer.
- Every published crate includes the license text.
- `.gitignore` no longer ignores `tests/src/bin` and `benchmarks/src/bin`
  (`differential-golden`, `compat-report` and the benchmark tools were
  missing from the repository, which broke the `Compatibility` workflow).
- The README no longer lists a `render` example that does not exist.

- Robustness fixes found by the 2026-12 audit (`docs/performance/audit.md`),
  each with a regression test in `tests/tests/security.rs`:
  - the lexer took quadratic time on long runs of `%` after `{`;
  - `a[i] = x` grew arrays past `max_collection_size`, and a huge index
    aborted the process on allocation failure;
  - `math.format` panicked or printed `inf%` when percent or per-mille
    scaling overflowed a double (`1.7e308` with `"0E0%"` or `"0%"`). It now
    prints the exact value, as Scriban does;
  - `array.sort` over values that do not compare used an inconsistent
    comparator, and now fails with Scriban's error;
  - custom number formats (`math.format '0.00'`, `'#,##0'`, ...) of
    doubles used the exact binary value and rounded half to even:
    - `0.5 | math.format '0'` gave `0`, and `9.995 | math.format '0.00'`
      gave `9.99`;
    - long formats printed digits past the 15th (`0.30000000000000004441`).

    Like .NET, they now round the first 15 significant digits (7 for
    `float`) half away from zero. Thirteen cases checked against Scriban
    7.6.1 are in the differential corpus (`numfmt-custom-*`);
  - UTC offsets with huge digit runs overflowed in `date.parse`, turning an
    invalid input into a date. They now fail to parse, as in Scriban;
  - printing arrays and objects, `object.to_json`, `regex.replace`,
    `date.to_string`, JSON parsing, number padding and date patterns took
    quadratic time on long inputs;
  - converting or comparing deeply nested or cyclic structures with
    `Limits::unlimited()` overflowed the native stack;
  - the cycle registry grew without bound in long renders that create
    many short-lived collections;
  - `regex.split` did not check `max_collection_size`, and long
    `regex.replace` runs did not check cancellation.
- CI runs the `html_compile` fuzz target, which it built but never ran.

- `for ... reversed` over a range with more than `usize::MAX` values
  started from the wrong value (`u64::MAX`). It now counts exactly from
  the end.

- A range with big-integer bounds reserved its whole size up front:
  `{{ 0..100000000000000000000 }}` with `Limits::unlimited()` aborted the
  process. Ranges are now lazy for any bounds, and materializing one is
  bounded and cancellable.
- `for` and `tablerow` copied the whole collection before applying
  `offset`, `limit` and `reversed` (`for i in 1..5000000000` tried to
  allocate about 150 GB with the loop limit disabled). They now read their
  source by index, and changing a directly enumerated array or object in
  the loop body fails with `Collection was modified`, as in Scriban.
- Printing a range, serializing it and passing it to serde no longer
  materialize it first.
- The compatibility tests report `passed X/Y, skipped Z (reasons)` and pin
  the number of skipped fixtures, so skips are no longer silent.

### Changed

- `scribra_syntax::ast::Block` and `FunctionDecl` implement `Drop`, so their
  fields cannot be moved out; use `std::mem::take(&mut block.stmts)`.
- Every loader now gets the engine's compiled-template cache, kept current
  by its `CachePolicy` (ADR 0026): `Content` (the default: reload, reuse the
  parse when the text is unchanged), `Fingerprint` or `Immutable`.
  `FileSystemLoader` validates by modification time and size by default.
  Output is unchanged.
- `Environment` has a new `async_loader` field.

- `scribra_runtime::escape::html_encode` returns `Cow<'_, str>`,
  borrowing the input when there is nothing to escape. Callers that need
  a `String` use `.into_owned()`.
- `Template::render_value` and `render` preallocate the output from the
  template's static text, and `render_to_writer` buffers writes (8 KiB). On
  error, part of the output may already have been written to the writer,
  as before.
- Faster rendering without changes in output (`docs/performance/optimization-results.md`):
  integer fast paths in operators, borrowed string comparison and
  concatenation, allocation-free output of integers and booleans, fewer
  reference-count updates and clones per statement and call, and faster
  `array.sort`, `array.uniq`, `array.contains`, `html.escape`,
  `string.strip` and regex caching.
- Removed unused dependencies: `indexmap` from `scribra-stdlib`, and
  `scribra-syntax`/`scribra-runtime` from the test crate.
- Sealed collections (ADR 0023): `Value::seal` makes a value and every
  collection in it read-only for good, read without locks.
  - `scribra::to_value` returns a sealed value; the engine seals its
    builtins and its globals object.
  - `set_readonly(false)` does not unseal, and the host-setup methods
    that ignore read-only flags (`Object::insert`, `insert_many`, `clear`,
    `replace_keeping_flags`, `set_member_readonly`, `import`) do nothing
    on a sealed collection. `Value::freeze` does not seal.
  - New: `Value::seal`, `Array::is_sealed`, `Array::sealed_items`,
    `Object::is_sealed`, `Object::sealed_get`.
  - `Object::sealed(members)` and `Array::sealed(items)` build sealed
    collections directly, without the lock or a sealing pass; models
    converted per render are cheaper to build this way.
- `Context::builtin(name)` reads a builtin as the render sees it.
  `Environment::builtins` is shared and sealed; `date` gets a per-render
  copy in a small overlay instead of a copy of all the builtins, so
  `Context::builtins()` now builds a copy when it has to merge that
  overlay (prefer `builtin(name)`).
- Faster loops and calls without changes in output: loop variables and
  the `for`/`while`/`tablerow` state live in render-owned storage, the
  state is written only once a template reads it, a per-render cache
  remembers builtin and global names, and positional host calls, pipes
  into member functions and escape markers take shorter paths. The parser
  shares one string per variable or member name of a page, and member
  reads try the position where the member was found last.

- `Range` is opaque: build it with `Range::new` or `Range::from_bigint`;
  `get` and `iter` yield `Value`s; `count` gives the exact length.
- Removed the `liquid` crate keyword until the Liquid frontend exists.
