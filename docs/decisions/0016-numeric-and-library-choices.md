# 0016. Numeric types and supporting library choices

- Status: Accepted
- Date: 2026-12-06

## Context

Scriban's numeric behavior comes from .NET:

- `BigInteger` promotion when integers overflow;
- `decimal` with 28-29 significant digits;
- `(double)BigInteger` conversion, which truncates instead of rounding;
- System.Text.Json reading numbers as `decimal`.

Its builtins also need hashing, base64, random numbers and a way to load
included templates. Each needs a Rust dependency, or code of our own, that
reproduces .NET results without adding `unsafe` code or heavy dependencies
to our crates.

## Decision

- **Big integers: `num-bigint`.** `Value::BigInt(Arc<BigInt>)` (ADR 0007).
  `scribra-runtime::ops` promotes `int` and `long` operations through
  `BigInt` (`integer_op`) and fits results back
  (`convert::fit_bigint`), like Scriban's `CalculateLong` →
  `CalculateBigInteger`. Results above `MAX_BIGINT_BITS` (`MAX_SHIFT` of
  1 MiB plus 64 bits) are rejected with "The result of the operator ...
  exceeds the maximum supported integer magnitude".
- **Integer `/` to double.** Integer `/`, and `^` with a negative
  exponent, go through `convert::bigint_to_f64`. It keeps the 64 most significant bits and then
  truncates to the 53-bit mantissa without rounding, like .NET
  `(double)BigInteger`. Above 2^53 it can therefore differ by one ULP from a
  correctly rounded conversion, which is exactly the behavior to reproduce.
- **Decimals: `rust_decimal`** (`default-features = false`, `std`). It has a
  96-bit mantissa and scale up to 28, matching .NET `decimal`. It is used
  for `1.5m` literals, `ParserOptions::parse_float_as_decimal`, decimal
  arithmetic (`ops::decimal_op`, with .NET's overflow message) and JSON.
- **JSON numbers are decimals.** `scribra-stdlib/src/json.rs` (used by
  `object.from_json`) parses every JSON number with
  `Decimal::from_str_exact` / `from_scientific`, as System.Text.Json does
  for Scriban. Values outside the decimal range fail with System.Text.Json's
  message. The reader enforces System.Text.Json's default maximum depth of
  64.
- **Random: per-render xorshift.** `math.random` and `math.uuid`
  (`scribra-stdlib/src/math.rs::random_bytes`) use a xorshift64 generator
  stored in `Context::state`. It is seeded once per render from
  `Context::now` (0 if the clock is denied) mixed with a heap address.
  Scriban uses `System.Random` per context for `math.random`, which is not
  cryptographic either. Scriban's `math.uuid` uses `Guid.NewGuid()`, while
  Scribra's UUIDs come from the same xorshift stream, with version-4 and
  variant bits set.
- **Hashing: RustCrypto crates.** `md-5`, `sha1` and `sha2` (all
  `default-features = false`) and `hmac` implement `string.md5`, `sha1`,
  `sha256`, `sha512` and `hmac_sha1` / `hmac_sha256` / `hmac_sha512`.
- **Base64: the `base64` crate.** `string.base64_encode` / `base64_decode`
  use the standard alphabet. Decoding skips whitespace and reports .NET's
  `FormatException` message on invalid input.
- **Template loading.** `scribra-runtime::loader::TemplateLoader` has two
  steps, like Scriban's `ITemplateLoader`:
  - `resolve(IncludeRequest { name, from }) -> Result<Option<String>,
    String>` returns the canonical path, which is also the cache key;
  - `load(path) -> Result<Option<String>, String>` returns the text.

  `Ok(None)` means "not found / no content". It produces the reference
  engine's null-path or null-result message ("Include template path is null
  for ...", "The result of including `path` cannot be null"). `Err(message)`
  aborts the render at the include call. The host's message is wrapped in
  Scriban's "Unexpected exception while ... Reason: {message}" text
  (`scribra-runtime/src/include.rs`). Included pages are parsed once per
  render and cached in `Context::template_cache`. `MemoryLoader` is built in. `FileSystemLoader` (facade,
  `fs` feature) confines names to its roots, rejects `..` and absolute
  paths, canonicalizes paths to block symlink escapes, and limits file size.

## Consequences

Positive:
- Integer, decimal and double results match .NET in the generated operator
  suites. 7,128/7,220 binary and 57/57 unary operator cases are identical,
  and the rest are the int/long naming divergence of ADR 0007.
- Every dependency is pure Rust and maintained. `md-5`, `sha1`, `sha2` and
  `regex` are built without default features.
- The two-step loader separates "missing" from "broken", so hosts can
  return precise errors.

Negative:
- `num-bigint` is slower than a native-int fast path. The common `i64` path
  still allocates a `BigInt` for each integer operation in `integer_op`.
  Optimization is deferred.
- `math.uuid` is not cryptographically random. Templates must not use it for
  secrets. The same is true of Scriban's `math.random`, but not of its
  `math.uuid`.
- Hashing crates add compile time to the stdlib. The stdlib is an optional
  facade feature (ADR 0001).

## Alternatives considered

- **`ibig` / `malachite` for big integers.** Faster, but `num-bigint`
  integrates with `num-traits`, which the parser and runtime already use.
- **`f64` for JSON numbers.** Simpler, but loses precision and changes the
  typing seen by `object.typeof` compared with Scriban.
- **`rand` / `getrandom` for randomness.** Better quality, but adds
  dependencies, and `getrandom` needs a platform backend on wasm.
- **`ring` for hashing.** It contains C and assembly. The RustCrypto crates
  are sufficient for non-security hashing builtins.

## Compatibility impact

- `bigint_to_f64` truncation and decimal JSON numbers reproduce .NET on
  purpose. The differential operator and builtin groups verify them.
- `math.uuid` output differs in randomness source only, not in format.
  Random builtins are excluded from documentation-example comparison
  because their output is non-deterministic in both engines.

## Amendment (2026-12-27): integer size

Scriban 7.7.0 lowered the largest shift from 1,048,576 to 65,536, and the
largest integer to 65,536 + 64 bits. It also applies the limit to integer
literals, which fail to parse instead of being converted first. `MAX_SHIFT`,
`MAX_BIGINT_BITS` and the parser follow it.
