# Scribra

A safe, sandboxed **template and scripting engine for Rust**, compatible
with the [Scriban](https://github.com/scriban/scriban) language (reference
version **7.6.1**).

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

Not yet available:
- the Liquid frontend
- a bytecode VM
- async rendering
- a CLI, LSP and WASM bindings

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
