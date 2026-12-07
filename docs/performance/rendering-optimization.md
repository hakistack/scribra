# Rendering and output

How rendered text reaches the caller, and what changed in the 2026-12
work. Measured effects are in `optimization-results.md`.

## Output path

Each `{{ }}` result and each raw text block goes through the same steps:

1. `Context::write` (`scribra-runtime/src/context.rs`), which applies
   auto-indentation when the current statement is indented;
2. `write_chunk`, which enforces `output_limit` or `limit_to_string` in
   UTF-16 units (Scriban's unit) and truncates with `...` or fails;
3. `emit`, to the innermost `capture` buffer or to the sink (`Output`):
   a `String`, an `io::Write`, or a host implementation.

## Changes

| Change | Where | Why |
| --- | --- | --- |
| Output preallocated from the template's static text | `Template::render_value`, `render`, `render_into` (`crates/scribra/src/lib.rs`, `size_hint`) | the output `String` started empty and grew by doubling. The hint is the total length of top-level raw text, computed once at compile time and capped at 64 KiB, so a huge template cannot make every render reserve a large buffer. |
| `Template::render_into(&Value, &mut String)` | `crates/scribra/src/lib.rs` | lets a caller keep one buffer across renders. On error the buffer is truncated back to its length before the call. |
| 8 KiB `BufWriter` in `render_to_writer` | same | a render emits many small chunks, and each was one `write` call on the caller's writer (one syscall for a file or socket). Text already written stays written on error, as before (documented). |
| Integers and booleans written without allocation | `Context::write_value`, `format_i64` | they were converted to a `String` first. Both are at most 20 characters, below any string limit that could cut them, so the fast path is exact. |
| Indentation not cloned per statement | `interp.rs` `eval_block`, `context.rs` `Indent` | the indent `Arc<str>` was cloned for every statement, a refcount write on memory shared by every thread rendering the template. Short indents are copied inline (22 bytes), and the clone happens only at escape markers. |
| Raw blocks do not clone the source | `interp.rs` (Raw) | the `SourceFile` `Arc` was cloned for each raw block. The interpreter now swaps a spare source instead. |
| `html_encode` returns borrowed text | `scribra-runtime/src/escape.rs` | the HTML frontend escapes every interpolation, and the escaper copied the text even when it had nothing to escape (the common case). It now scans first and returns `Cow::Borrowed`. `html.escape` returns its input value unchanged. |
| Linear-time stringification | `context.rs` `Utf16Buf`, `try_append` | printing an array or object recomputed the UTF-16 length of the whole partial result on every append (O(n²)). |

## Streaming memory

`alloc --stream` renders a template that produces 1 KB to 100 MB of output
(results in `allocation-analysis.md`):
- into an `io::sink()` writer, peak heap stays flat (about 13 KB at
  HEAD), whatever the output size;
- into a `String`, peak heap is the output plus the growth slack.

Streaming to a writer is therefore the way to render large outputs, and
the new `BufWriter` does not change its flat profile: it adds 8 KiB.

## Not changed

- **The UTF-16 accounting of `write_chunk`:** Scriban counts limits in UTF-16
  units, so a limit is checked per chunk. `utf16_len` takes a fast path
  for ASCII (`is_ascii`, vectorized by the standard library).
- **Output capture (`capture`) nesting:** each capture is its own
  `String`. No profile showed it.
