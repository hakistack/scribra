# 0028. Auto-escape for text templates

- Status: Accepted
- Date: 2026-12-21

## Context

HTML mode (ADR 0019) escapes every dynamic value for where it lands, but it
needs templates written as HTML with `sb-*` directives. Text templates
(`{{ for r in rows }}<td>{{ r.name }}</td>{{ end }}`) are the common case for
hosts that move from Scriban or Jinja, and they write values as they are,
as Scriban does. A host that renders HTML from user data must remember
`| html.escape` on every expression, or clean the output afterwards.
MiniJinja escapes by default when it renders HTML. ReportForge moved from
MiniJinja to Scribra for the same report sections and lost that.

## Decision

1. **`Options::auto_escape`** (off by default; `EngineBuilder::auto_escape`).
   When it is on, a `{{ }}` statement whose value is written to the output
   is HTML-encoded, with the same encoder as `html.escape` and HTML mode.
   Template text, `{%{ }%}` raw blocks and assignments are not touched.
   Numbers and booleans are written as before (nothing to encode).
2. **Decided per statement, at the write.** The interpreter checks the
   statement where it writes its value (`eval_block`), so included
   templates and the body of template functions follow the same rule
   without rewriting the AST at compile time.
3. **Markup functions.** A statement that ends in a call to a function
   named in `Options::markup_functions` is written as is. "Ends in" means
   the last stage of a pipe chain or the target of the call:
   `{{ x | html.escape }}` and `{{ section 'id' }}` are written unencoded,
   `{{ section 'id' | string.upcase }}` is encoded. The defaults are
   `html.escape` (already encoded, so not encoded twice) and `html.raw`.
   Hosts add their own with `EngineBuilder::markup_function(name)`.
4. **`html.raw`.** A builtin that returns its argument: the explicit way
   to write markup under `auto_escape`. Like `sb-raw` it needs the
   `raw_html` capability; without it the call fails with
   `ErrorKind::Permission`. It is a Scribra extension, not in Scriban, so
   `EngineBuilder::build` adds it to the `html` namespace only when
   `auto_escape` is on: other engines list exactly Scriban's builtins and
   the compatibility suite keeps passing byte for byte.

## Consequences

Positive:
- Text templates get escaping by default with one builder call, without
  moving to HTML mode.
- No new `Value` variant and no "safe string" flag: markup is decided by
  the shape of the statement, which a reader can see in the template.

Negative:
- The rule is syntactic. A variable that holds markup (`{{ html_part }}`)
  is encoded; the template must write `{{ html_part | html.raw }}`.
- A user variable that shadows a markup function's name is written
  unencoded when it is called last in a statement. Hosts should pick
  markup function names that templates do not use for data.
- Only element text is handled. Values in attributes are encoded as text,
  which is safe inside double-quoted attributes but does not check URL
  schemes; HTML mode does that.

## Alternatives considered

- **A safe-string flag on values (MiniJinja's `Value::from_safe_string`).**
  Needs a new `Value` variant or a flag on every string, seen by every
  builtin. Rejected for the same reason as in ADR 0024.
- **Rewriting statements into `EscapeExpr` nodes at compile time.** Misses
  templates compiled by the include loader and changes what `analyze()`
  and the printer show.

## Amendment (2026-12-27): `string.raw`

Scriban 7.7.0 added `string.raw`, which marks a text as already escaped for
hosts that encode their output. In Scribra it returns its text unchanged and
`auto_escape` still encodes it. If it bypassed the encoder, any template could
write markup without the `raw_html` capability. `html.raw` remains the way to
do that.
