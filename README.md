<img src="assets/scribra-logo.png" alt="Scribra logo" width="72" height="72" align="left">

# scribra

**Native Rust Template & Scripting Engine**

<br clear="left">

---

Scribra is a fast, safe, embeddable engine for templates and scripts. It is
written from scratch in Rust and uses [Scriban 7.6.1](https://github.com/scriban/scriban)
as its language compatibility reference.

`Rust Native` · [`Open Source`](LICENSE) · `Embeddable` · [`Sandboxed`](docs/security-model.md)

```rust
use scribra::{Template, context};

let template = Template::parse("Hello {{ name | string.upcase }}!")?;
assert_eq!(template.render(&context! { name: "world" })?, "Hello WORLD!");
# Ok::<(), scribra::Error>(())
```

- **Verified compatibility.** Scribra is an independent implementation, with
  Scriban as its behavioral reference. Compatibility is checked automatically
  against the upstream test fixtures, the builtin documentation examples and
  more than 20,000 differential cases recorded from the real engine. See the
  [compatibility report](docs/compatibility-report.md) for the current numbers.
- **Safe for untrusted templates.** It has no `unsafe` code, never panics on
  bad input, and has loop, recursion, output, string, collection, instruction
  and include budgets. It also supports timeouts, cancellation, capabilities,
  and native stack protection on any thread. See the
  [security model](docs/security-model.md).
- **Rust-native API.** It provides `serde` models, typed host functions,
  `Send + Sync` compiled templates, scripts and expressions, and streaming
  output.

## Status

Pre-1.0. The Scriban language (template, script and expression modes) and the
eight builtin namespaces (`array`, `date`, `html`, `math`, `object`, `regex`,
`string` and `timespan`) are implemented.

An optional [HTML mode](docs/html-mode.md) (feature `html`) compiles valid
HTML with `sb-*` attribute directives and escapes every value for its
context. The `scribra` command line (`crates/scribra-cli`) checks templates
and generates editor data.

Not yet available:
- the Liquid frontend
- a bytecode VM
- async rendering
- an LSP and WASM bindings

See [implementation status](docs/implementation-status.md) and the
[roadmap](docs/implementation-roadmap.md).

| Verified against Scriban 7.6.1 | Result |
|---|---|
| Upstream fixtures (supported categories) | 149 / 149 |
| Builtin documentation examples | 117 / 117 |
| Differential cases, byte-identical | 20,722 / 20,916 (the rest are [documented divergences](docs/compatibility-matrix.md)) |

The Liquid fixtures (18) and the .NET AST-visualizer fixtures (2) are not run.

## Usage

```toml
[dependencies]
scribra = "0.1"
```

Features:
- `serde` (default): render any `Serialize` model and use `evaluate_as::<T>()`.
- `stdlib` (default): the builtin functions.
- `fs`: `FileSystemLoader` for `include`.
- `html`: [HTML mode](docs/html-mode.md): `Template::parse_html`,
  `Engine::compile_html`.

### HTML templates

```html
<ul>
  <li sb-for="item in items" sb-attr:class="item.kind">
    <a href="/items/{{ item.id }}">{{ item.name }}</a>
  </li>
  <li sb-else>No items</li>
</ul>
```

The template is plain HTML, so any editor or browser opens it. Values are
escaped by context: text, attributes, and URLs (`javascript:` and other
schemes outside an allowlist are blocked). Dynamic values in `<script>`,
`<style>`, event handlers and `style=` are compile errors. See
[docs/html-mode.md](docs/html-mode.md).

**Editors, without extensions.** Run
`scribra gen-editor-data --out .editor`, then:
- **VS Code:** in `.vscode/settings.json`, set
  `"html.customData": ["./.editor/scribra.html-data.json"]`.
- **JetBrains:** in a `package.json` at the project root, set
  `"web-types": "./.editor/web-types.json"`. This is verified in RustRover
  2026.3. Without it, `data-sb-*` attributes still work.

**CI.** `scribra check templates/` reports
`file:line:column: error[SBRnnnn]: message`, and `--format json` gives the
same as JSON. The exit status is non-zero when there are errors.

### An engine with configuration and host functions

```rust
use scribra::{Engine, Limits, MemoryLoader, context};

let engine = Engine::builder()
    .limits(Limits { loop_limit: 10_000, ..Limits::default() })
    .function("double", |x: i64| x * 2)
    .loader(MemoryLoader::new().with("header", "<h1>{{ title }}</h1>"))
    .build();

let template = engine.compile("{{ include 'header' }}{{ double 21 }}")?;
assert_eq!(template.render(&context! { title: "Hi" })?, "<h1>Hi</h1>42");
# Ok::<(), scribra::Error>(())
```

### Scripts and expressions

```rust
use scribra::{Engine, context};

let engine = Engine::new();
let rule = engine.compile_expression("order.total > 100")?;
let free_shipping: bool = rule.evaluate_as(&context! { order: { total: 150 } })?;
assert!(free_shipping);
# Ok::<(), scribra::Error>(())
```

More examples are in [`crates/scribra/examples`](crates/scribra/examples):
`basic`, `serde`, `engine`, `expression`, `script` and `host_function`. Run
one with `cargo run -p scribra --example basic`.

## Documentation

- [Architecture](docs/architecture.md) and [decision records](docs/decisions/)
- [Language specification](docs/language-specification.md) and [runtime semantics](docs/runtime-semantics.md)
- [HTML mode](docs/html-mode.md)
- [Security model](docs/security-model.md)
- [Compatibility matrix](docs/compatibility-matrix.md) and [report](docs/compatibility-report.md)
- [Performance strategy](docs/performance-strategy.md)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Security issues go through
[SECURITY.md](SECURITY.md).

## License

Scribra is licensed under the [BSD 2-Clause license](LICENSE).

Scriban is Copyright (c) Alexandre Mutel and is also BSD-2-Clause. Scribra
contains no Scriban source code. Its test fixtures and documentation examples
are vendored, with their license and notice, under
[`tests/compatibility/upstream`](tests/compatibility/upstream). Scribra is
not affiliated with the Scriban project.
