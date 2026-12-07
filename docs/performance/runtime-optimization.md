# Runtime: lexer, parser, interpreter and standard library

What changed in each stage of a render, and why. The measured effect of
each group of changes is in `optimization-results.md`. Changes that keep
the existing semantics carry no new tests: they rely on the compatibility
and differential suites and the proptests. Each robustness fix has its own
regression test.

## Lexer and parser (`scribra-syntax`)

| Change | Effect |
| --- | --- |
| `{%` escape runs and `%}` exits scanned as bytes, with the run length cached (`escape_run`) | linear lexing (was O(n²) on long `%` runs; audit P0 #1) |
| Raw text scanned in runs of bytes that cannot end it (no `{`, no non-ASCII, no whitespace) | the per-character whitespace bookkeeping runs only where it matters |
| Error messages of `step_binary` / `step_indexer` built only on error | removes a `format!` per binary operator and indexer from the parse of every template |
| `unescape` returns `Cow` | string literals without escapes are copied once, into their `Arc<str>` |

`compile` throughput for the generated ~100 KB template and the product
page is in the `compile` group of the criterion results.

## Interpreter (`scribra-runtime`)

**Operators (`ops.rs`):**
- `(Int, Int)` arithmetic and comparisons go through a fast path with
  checked `i64` operations. On overflow the general path (BigInt) runs,
  so result types and values are unchanged.
- `/` takes the fast path only when both operands are within ±2^53, where
  the `f64` result is exact.
- String comparisons borrow both sides. Ordinal order compares bytes
  unless either side has a 4-byte UTF-8 sequence. Only there do UTF-8 byte
  order and .NET's UTF-16 code unit order differ, and the UTF-16
  comparison runs instead.
- String concatenation sizes one buffer.

**Calls and scopes (`interp.rs`):**
- Script functions no longer clone their declaration, and reuse cached
  `""`/`"$"` names.
- They move the argument values into the `arguments` array, and replace
  the current source only when the function comes from another one.
- `Function` values are moved into calls instead of cloned (`eval_call`,
  `get_path`, `eval_pipe`).
- Host-call errors borrow the source.
- Object iteration builds `{key, value}` pairs with cached names
  (`Context::new_pair`).
- Indexing an object with a string key borrows the key when its string
  conversion is the identity (`plain_str`).
- `s[i]` reads an ASCII byte directly, or walks UTF-16 code units without
  building a vector.

**Bookkeeping:**
- The cycle registry (`allocated`) is compacted when it doubles (P0 #9).
- Growing an array by index checks `max_collection_size` and reserves
  memory fallibly (P0 #2).
- Stringifying and comparing nested values go through the native depth
  guard (P0 #8).

**Includes:** compiled includes are cached at engine level for immutable
loaders (ADR 0021).

## Standard library (`scribra-stdlib`)

| Area | Change |
| --- | --- |
| `array.sort` | comparability checked before sorting (P0 #4); `sort_compare` fast paths for `Int`/`Int` and finite `Double`/`Double`; `culture_compare` without allocation for ASCII |
| `array.uniq` | hash set over scalar keys (`EqKey`: null, bool, int, normalized double bits, string), linear scan for the rest: O(n) for the common case instead of O(n²) |
| `array.limit`, `offset`, `contains` | read the array in place with a budget instead of copying it |
| `string.strip`, `lstrip`, `rstrip`, `html.escape` | return the input value when nothing changes |
| `math.format` | percent/per-mille overflow kept exact (`Num::Scaled`); custom formats of doubles from the 15-digit buffer, rounding half away from zero (P0 #3, #12); padding in one allocation |
| dates | checked offset arithmetic (P0 #5); memoized pattern run lengths (`Runs`); incremental UTF-16 counting in `strftime` |
| `object.to_json`, `object.from_json` | incremental length accounting in the writer; the reader copies plain runs and requires 4 hex digits after `\u` |
| `regex` | two-level cache with allocation-free hits and one-entry eviction; `replace` counts its output incrementally and checks cancellation every 1024 matches; `split` checks `max_collection_size` |

## Invariants that every change keeps

- **Output:** identical to Scriban 7.6.1, as checked by the differential
  suite. The suite now has 20,921 cases, and its known divergences are
  unchanged.
- **Determinism:** the same input gives the same output. `verify` hashes
  are identical across revisions.
- **Limits:** no limit was raised or removed. Every new fast path checks
  the same limits as the path it bypasses, or cannot reach them (see
  `rendering-optimization.md` for integer output).
- **No `unsafe`.**
