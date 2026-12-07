# Dependencies, build and profiles

State on 2026-12-06, after the performance work.

## Runtime dependencies

`cargo tree -e normal --depth 1`. The `scribra` facade with every feature
has 54 crates in its normal dependency graph.

| Crate | Direct dependencies | Why |
| --- | --- | --- |
| `scribra-syntax` | `num-bigint`, `num-traits`, `rust_decimal`, `serde`, `stacker` | number literals, decimal literals, AST serialization, native stack growth (ADR 0014) |
| `scribra-runtime` | `indexmap`, `num-bigint`, `num-integer`, `num-traits`, `rust_decimal`, `serde` | ordered objects (ADR 0007), integer semantics |
| `scribra-stdlib` | `base64`, `hmac`, `md-5`, `sha1`, `sha2`, `regex`, numeric crates | the Scriban builtins (`string.md5`, `string.hmac_sha256`, `regex.*`, ...) |
| `scribra-html` | `scribra-syntax` | HTML frontend |
| `scribra` | the above, `serde` | facade, serde bridge |
| `scribra-cli` | `clap`, `serde_json` | command line only |

The performance work added no runtime dependency. `memchr` and `itoa`
were candidates:
- **`memchr`:** byte scans in the lexer gave the gain without it.
- **`itoa`:** a 20-line integer formatter, `context.rs::format_i64` with
  a unit test, gave the gain without it.

## Development-only dependencies

- **`dhat` 0.3.3:** in `benchmarks/`, the allocation tool. It brings a
  second version of `object` (0.40, through `backtrace`), next to the
  0.37 that `stacker`'s build script uses. `cargo deny check` reports it
  as a duplicate warning (not an error). It only affects building the
  benchmark crate, which is not published and not a default member.
- **`criterion`:** in `benchmarks/` (dev-dependency), as in
  `crates/scribra`.

## Removed

`cargo machete` found three unused dependencies, now removed:
- `indexmap` in `scribra-stdlib`;
- `scribra-syntax` and `scribra-runtime` in the `tests` crate, which
  uses them only through the `scribra` facade.

`md-5` was a false positive (imported as `md5`) and is listed in
`[package.metadata.cargo-machete] ignored`.

## Supply chain

| Check | Result |
| --- | --- |
| `cargo deny check` | advisories ok, bans ok, licenses ok, sources ok; one duplicate warning (`object`, see above) |
| `cargo audit` | no vulnerabilities (167 crates scanned) |
| `cargo machete` | no unused dependencies |

## Build profiles

Measured on the final tree (`optimization-results.md`, raw data in
`benchmarks/results/2026-12-06-390cab5/profiles/`):

| Profile | Build (clean) | CLI binary | Render time vs default |
| --- | ---: | ---: | --- |
| default release (`opt-level = 3`, no LTO) | 14 s | 4.75 MB | — |
| `lto = "thin"` | 26 s | 4.75 MB | about 1–3% faster |
| `lto = "fat"`, `codegen-units = 1` | 28 s | 3.54 MB | no faster (−1% to +7% time) |
| `opt-level = "z"`, fat LTO, `strip = true` | 21 s | 2.03 MB | about 2× slower |

The workspace keeps `[profile.release] debug = 1`, for readable profiles,
and no other setting.

Recommendations for applications embedding Scribra. Their profile is the
one that applies, because a dependency's profile is ignored:
- **Servers:** `lto = "thin"` is the safe default when build time allows
  it. The measured gain is small.
- **Size-constrained targets (wasm, embedded CLIs):**
  `opt-level = "s"` or `"z"` with LTO and `strip`. Expect about half the
  render speed at `"z"`.
- **`panic = "abort"`:** smaller binaries, but a panic in host code then
  kills the process instead of unwinding. Scribra itself does not rely on
  unwinding.
- **`target-cpu=native`:** not measured. It only suits binaries built
  for the machine they run on.

## wasm

`cargo check -p scribra --target wasm32-unknown-unknown` passes. A wasm
size measurement needs a wasm-bindgen or WASI harness, which the
repository does not have yet (no bindings, `implementation-status.md`). It
was not done.
