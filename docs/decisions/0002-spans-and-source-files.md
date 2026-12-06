# 0002. Spans and source files

- Status: Accepted
- Date: 2026-12-06

## Context

Every token, AST node, diagnostic and runtime error needs a location.
Scriban reports locations as `name(line,col) : error : message`. Its
columns count UTF-16 code units, and its line breaks are `\n`, `\r\n` and a
lone `\r`. Conformance tests compare these strings byte for byte, so the
location format is part of observable behavior.

Storing line and column in every node would make nodes larger, and most
nodes never need a position.

## Decision

`scribra-syntax::span` defines:

- `Span { start: u32, end: u32 }`: a half-open byte range. `Span::new`
  clamps `end >= start`. Helpers are `cover`, `with_end`, `range` and
  `empty`. Using `u32` keeps nodes compact. `MAX_SOURCE_LEN` is
  `u32::MAX - 1`, and `SourceFile::new` truncates longer text at a char
  boundary, so callers that enforce a configurable limit must check length
  first.
- `SourceFile`: an `Arc`-backed, cheaply clonable document holding a name,
  the text (`Arc<str>`) and a table of line-start offsets. The table is
  built once in `SourceFile::new` (`compute_line_starts`). A new line starts
  after `\n`, or after a `\r` not followed by `\n`.
- `SourceFile::position(offset)`: computes the line on demand by binary
  search over the line starts. The column is the sum of `char::len_utf16`
  over the line prefix. Neither value is stored in the AST.
- `Position { line, column }`: zero-based. `Display` prints it one-based as
  `line,column`. `Position::EOF` (`u32::MAX`) uses wrapping addition so it
  displays as `0,0`, which is how the reference engine marks end of input.
- `SourceFile::location(offset)`: returns `name(line,col)`.

The compatibility format is produced in two places:
`Diagnostic::to_compat_string` (`scribra-syntax::diagnostics`) and
`RuntimeError::to_reference_string` (`scribra-runtime::error`). Both write
`{file}({line},{col}) : error : {message}`. A `RuntimeError` with no source
uses `<input>(0,0) : error : ...`. `Engine::compile` names documents
`<input>`, as Scriban does. Scripts use `<script>` and expressions use
`<expression>`. `Engine::compile_named` sets a custom name, which is also
used as the include origin.

`Diagnostic::render` produces a second, human-oriented format with a source
excerpt and carets. It is independent of the compatibility string.

## Consequences

Positive:
- `Span` is 8 bytes and `Copy`. AST nodes carry only spans.
- Line/column values match the reference engine for CRLF, lone CR and
  non-BMP characters. Unit tests cover this
  (`positions_follow_reference_newline_rules`, `columns_count_utf16_units`
  in `span.rs`).
- A `SourceFile` is shared by `Arc` between the parsed `Page`, runtime
  errors and included templates without copying the text.

Negative:
- Sources over about 4 GiB cannot be represented and are truncated.
- Computing a position is O(log lines) plus a scan of the line prefix. That
  is fine for diagnostics but too slow for hot paths.
- The line-start table is built eagerly, even for sources that never
  produce a diagnostic. This is one pass over the bytes.

## Alternatives considered

- **`usize` offsets.** Would double the size of `Span` with no practical
  benefit for templates.
- **Storing line/column in tokens.** This is what the reference engine does
  with `SourceSpan`. Rejected because it makes every node larger and
  requires care to keep the values consistent.
- **Counting columns in bytes or chars.** Simpler, but diagnostics for
  non-ASCII text would not match Scriban.

## Compatibility impact

No intentional divergence. The location format and column units are chosen
to match Scriban. The upstream fixtures (many of which expect error text)
and the differential suite check them (ADR 0015).
