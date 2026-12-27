<div align="center">

<img src="https://raw.githubusercontent.com/hakistack/scribra/main/assets/scribra-logo.png" alt="Scribra logo" width="120" height="120">

# Scribra

**A native Rust template & scripting engine,<br>verified against [Scriban](https://github.com/scriban/scriban).**

[![CI](https://github.com/hakistack/scribra/actions/workflows/ci.yml/badge.svg)](https://github.com/hakistack/scribra/actions/workflows/ci.yml)
[![License: BSD-2-Clause](https://img.shields.io/badge/license-BSD--2--Clause-blue.svg)](https://github.com/hakistack/scribra/blob/main/LICENSE)
[![MSRV 1.88](https://img.shields.io/badge/MSRV-1.88-orange.svg)](https://github.com/hakistack/scribra/blob/main/Cargo.toml)
[![Scriban 7.7.0](https://img.shields.io/badge/Scriban-7.7.0-purple.svg)](https://github.com/hakistack/scribra/blob/main/docs/compatibility-report.md)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/hakistack/scribra/blob/main/docs/security-model.md)

[Quick start](#quick-start) ·
[HTML mode](#html-mode) ·
[Safety](#safe-for-untrusted-templates) ·
[Compatibility](#compatibility) ·
[Docs](#documentation)

</div>

---

Scribra renders templates, runs scripts and evaluates expressions inside
your Rust program. It is written from scratch in Rust and speaks the
[Scriban 7.7.0](https://github.com/scriban/scriban) language, checked
against the real engine on more than 20,000 cases. It is built to run
templates you did not write.

```rust
use scribra::{Template, context};

fn main() -> scribra::Result<()> {
    let template = Template::parse("Hello {{ name | string.upcase }}!")?;
    assert_eq!(template.render(&context! { name: "world" })?, "Hello WORLD!");
    Ok(())
}
```

<table>
<tr>
<td width="33%" valign="top">

### 🧪 Verified
Every supported upstream fixture passes, as does every builtin
documentation example. Byte-for-byte diffs against Scriban run in CI.

</td>
<td width="33%" valign="top">

### 🛡️ Sandboxed
No `unsafe`, no panics on bad input, budgets for every resource,
timeouts, cancellation and capabilities. Untrusted templates are the
normal case.

</td>
<td width="33%" valign="top">

### 🦀 Rust-native
`serde` models, typed host functions, `Send + Sync` compiled templates,
streaming output, and `evaluate_as::<T>()`.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### 🌐 HTML mode
Templates that are valid HTML, with `sb-*` directives and escaping that
knows whether a value lands in text, an attribute or a URL.

</td>
<td width="33%" valign="top">

### 🧰 CLI and editors
`scribra check` for CI, and completion and hover in VS Code and
JetBrains IDEs, without an extension.

</td>
<td width="33%" valign="top">

### 📜 Scripts, not only text
Template, script and expression modes, plus eight builtin namespaces:
`array`, `date`, `html`, `math`, `object`, `regex`, `string` and
`timespan`.

</td>
</tr>
</table>

## Quick start

```toml
[dependencies]
scribra = "0.2"
```

### Configure an engine and add host functions

```rust
use scribra::{Engine, Limits, MemoryLoader, context};

fn main() -> scribra::Result<()> {
    let engine = Engine::builder()
        .limits(Limits { loop_limit: 10_000, ..Limits::default() })
        .function("double", |x: i64| x * 2)
        .loader(MemoryLoader::new().with("header", "<h1>{{ title }}</h1>"))
        .build();

    let template = engine.compile("{{ include 'header' }}{{ double 21 }}")?;
    assert_eq!(template.render(&context! { title: "Hi" })?, "<h1>Hi</h1>42");
    Ok(())
}
```

The default limits are Scriban's. A loop fails after 1,000 iterations,
counting nested loops together, and output longer than 1,048,576 UTF-16
units is cut and ends with `...`, without an error. Raise `loop_limit` and
`output_limit` for larger documents, and set `output_limit_throws` to get an
error instead of a cut.

### Evaluate expressions as business rules

```rust
use scribra::{Engine, context};

fn main() -> scribra::Result<()> {
    let rule = Engine::new().compile_expression("order.total > 100")?;
    let free_shipping: bool = rule.evaluate_as(&context! { order: { total: 150 } })?;
    assert!(free_shipping);
    Ok(())
}
```

There are more examples in [`crates/scribra/examples`](https://github.com/hakistack/scribra/tree/main/crates/scribra/examples):
`basic`, `serde`, `engine`, `expression`, `script`, `host_function` and
`async`. To run one:

```sh
cargo run -p scribra --example basic
```

### Feature flags

| Feature | Default | What it adds |
|---|:---:|---|
| `serde` | ✅ | Render any `Serialize` model, and `evaluate_as::<T>()` |
| `stdlib` | ✅ | The builtin functions |
| `fs` | | `FileSystemLoader` for `include`, limited to explicit roots |
| `html` | | [HTML mode](https://github.com/hakistack/scribra/blob/main/docs/html-mode.md): `Template::parse_html`, `Engine::compile_html` |
| `async` | | Asynchronous rendering: async host functions and loaders, `render_async`, with any executor |

### Render asynchronously

With the `async` feature, host functions and template loaders can be
asynchronous. The render returns a future that works with any executor
(tokio, async-std, smol, ...) and on WASM, and dropping it cancels the
render. It runs on the caller's thread, with no thread handoff; calls to
functions declared pure run concurrently, so a loop of lookups waits about
once instead of once per item:

```rust,ignore
let engine = Engine::builder()
    // a read: may run ahead of time and concurrently
    .pure_async_function("find_user", |id: i64| async move { db.find_user(id).await })
    // a side effect: runs exactly once, in template order
    .async_function("log_view", |id: i64| async move { audit.log(id).await })
    .async_loader(MyObjectStoreLoader::new())
    .build();
let template = engine.get_template_async("profile").await?;
let html = template.render_async(&context! { id: 7 }).await?;
```

Templates rendered by name (`Engine::get_template`) and included templates
share one cache of compiled templates, kept current for every loader
([ADR 0026](https://github.com/hakistack/scribra/blob/main/docs/decisions/0026-loader-cache-policies-and-get-template.md)).
The design of asynchronous rendering is in
[ADR 0027](https://github.com/hakistack/scribra/blob/main/docs/decisions/0027-async-rendering-by-replay.md).

## HTML mode

With the `html` feature, a template is plain HTML. Browsers, visual
editors and any code editor can open it. Control flow lives in
attributes:

```html
<ul>
  <li sb-for="item in items" sb-attr:class="item.kind">
    <a href="{{ item.url }}">{{ item.name }}</a>
  </li>
  <li sb-else>No items</li>
</ul>
```

Every value is escaped for the place where it lands. Here the model is
`Docs` with an `https` link, followed by an item that tries a script
injection:

```html
<ul>
  <li class="link">
    <a href="https://example.com/docs">Docs</a>
  </li>
  <li class="evil">
    <a href="about:invalid#sb-blocked">&lt;script&gt;alert(1)&lt;/script&gt;</a>
  </li>
</ul>
```

- **Text and attributes** are HTML-escaped.
- **URLs** must use an allowed scheme (`http`, `https`, `mailto` and `tel`
  by default). Anything else, such as `javascript:`, is replaced with
  `about:invalid#sb-blocked`.
- **Places that escaping cannot make safe** reject `{{ }}` at compile
  time. These are `<script>`, `<style>`, event handlers, `style=`,
  `srcdoc`, SVG animation values and the position right after a literal
  `<`.
- **The model cannot turn escaping off.** Escaping is compiled into the
  template, not a function a model key could shadow.

The directives are `sb-for`, `sb-if`, `sb-else-if`, `sb-else`, `sb-with`,
`sb-text`, `sb-html`, `sb-raw` and `sb-attr:NAME`. Each one can also be
written `data-sb-*`, which is valid HTML for every validator. The full
guide is in [docs/html-mode.md](https://github.com/hakistack/scribra/blob/main/docs/html-mode.md).

### Check templates in CI

```console
$ scribra check templates/
templates/shop.html:4:18: error[SBR1103]: The attribute `onclick` is an event handler, which holds script, which escaping cannot make safe; `{{ }}` is not allowed in it
1 file checked: 1 error, 0 warnings
```

- `--format json` prints one versioned JSON document.
- The exit status is non-zero when there are errors.
- Install the command with `cargo install scribra-cli`.

### Editor support, without extensions

```sh
scribra gen-editor-data --out .editor
```

| Editor | Setup |
|---|---|
| **VS Code** | In `.vscode/settings.json`: `"html.customData": ["./.editor/scribra.html-data.json"]` |
| **JetBrains IDEs** | In a `package.json` at the project root: `"web-types": "./.editor/web-types.json"` |

The JetBrains setup was verified in RustRover 2026.3. The `data-sb-*`
spelling works in any editor with no setup at all.

## Safe for untrusted templates

Scribra assumes a template may be hostile. It offers:

- **No ambient I/O.** The standard library has no filesystem,
  environment, network or process access. `include` only reaches the
  loader you configure, and `Capabilities::none()` also turns off
  `include` and the clock.
- **Budgets for everything.** You can cap loops, recursion, output size,
  string size, collection size, instructions and includes.
  `Limits::strict()` turns every cap on, with defaults sized for hostile
  input.
- **Control over time.** Renders can have a timeout, can be cancelled, and
  get native stack protection on any thread.
- **Structured errors, not panics.** Errors come back as diagnostics with
  a code (`SBRnnnn`), a category and a source location. The parser,
  renderer and HTML compiler are fuzzed.

Read the [security model](https://github.com/hakistack/scribra/blob/main/docs/security-model.md) before you expose
Scribra to user input. Host functions you register are trusted code.

## Compatibility

Scribra is an independent implementation. It uses Scriban 7.7.0 as its
behavioral reference, and every number below comes from an automated run.

| Verified against Scriban 7.7.0 | Result |
|---|---:|
| Upstream test fixtures (supported categories) | **149 / 149** |
| Builtin documentation examples | **118 / 118** |
| Differential cases with byte-identical output | **21,006 / 21,006** (100%) |

The [compatibility matrix](https://github.com/hakistack/scribra/blob/main/docs/compatibility-matrix.md)
lists the behavior outside these cases that differs on purpose. The Liquid fixtures
(18) and the .NET AST-visualizer fixtures (2) are not run. The details are
in the [compatibility report](https://github.com/hakistack/scribra/blob/main/docs/compatibility-report.md).

## Crates

| Crate | Role |
|---|---|
| [`scribra`](https://github.com/hakistack/scribra/tree/main/crates/scribra) | The public API: `Engine`, `Template`, `Script`, `Expression` and `context!` |
| [`scribra-syntax`](https://github.com/hakistack/scribra/tree/main/crates/scribra-syntax) | Lexer, parser, AST and diagnostics |
| [`scribra-runtime`](https://github.com/hakistack/scribra/tree/main/crates/scribra-runtime) | Value model, interpreter, limits and sandbox |
| [`scribra-stdlib`](https://github.com/hakistack/scribra/tree/main/crates/scribra-stdlib) | The eight builtin namespaces |
| [`scribra-html`](https://github.com/hakistack/scribra/tree/main/crates/scribra-html) | HTML frontend with context-aware escaping |
| [`scribra-cli`](https://github.com/hakistack/scribra/tree/main/crates/scribra-cli) | The `scribra` command: `check` and `gen-editor-data` |

## Status and roadmap

Scribra is **pre-1.0**. The Scriban language is implemented in all three
modes (template, script and expression), with its eight builtin
namespaces.

- [x] Scriban language and standard library
- [x] HTML mode, `scribra check` and editor data
- [ ] HTML components and model types
- [ ] Liquid frontend
- [ ] Bytecode VM
- [x] Async rendering and compiled-template caching
- [ ] LSP and WASM bindings

See the [implementation status](https://github.com/hakistack/scribra/blob/main/docs/implementation-status.md) and the
[roadmap](https://github.com/hakistack/scribra/blob/main/docs/implementation-roadmap.md).

## Documentation

| Topic | Documents |
|---|---|
| Design | [Architecture](https://github.com/hakistack/scribra/blob/main/docs/architecture.md), [decision records](https://github.com/hakistack/scribra/tree/main/docs/decisions) |
| Language | [Language specification](https://github.com/hakistack/scribra/blob/main/docs/language-specification.md), [runtime semantics](https://github.com/hakistack/scribra/blob/main/docs/runtime-semantics.md) |
| HTML | [HTML mode guide](https://github.com/hakistack/scribra/blob/main/docs/html-mode.md) |
| Security | [Security model](https://github.com/hakistack/scribra/blob/main/docs/security-model.md) |
| Compatibility | [Matrix](https://github.com/hakistack/scribra/blob/main/docs/compatibility-matrix.md), [report](https://github.com/hakistack/scribra/blob/main/docs/compatibility-report.md) |
| Performance | [Performance strategy](https://github.com/hakistack/scribra/blob/main/docs/performance-strategy.md) |

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](https://github.com/hakistack/scribra/blob/main/CONTRIBUTING.md). Report
security issues privately, as described in [SECURITY.md](https://github.com/hakistack/scribra/blob/main/SECURITY.md).

## License

Scribra is licensed under the [BSD 2-Clause license](https://github.com/hakistack/scribra/blob/main/LICENSE).

Scriban is Copyright (c) Alexandre Mutel and is also BSD-2-Clause. Scribra
contains no Scriban source code. Its test fixtures and documentation
examples are vendored, with their license and notice, under
[`tests/compatibility/upstream`](https://github.com/hakistack/scribra/tree/main/tests/compatibility/upstream). Scribra is
not affiliated with the Scriban project.
