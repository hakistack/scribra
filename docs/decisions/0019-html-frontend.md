# 0019. HTML frontend: attribute directives compiled to the Scribra AST

- Status:
  - Sections 1–8: **Accepted** (2026-12-06, "adelante con las
    recomendaciones"). The six open questions are resolved; see
    [Resolved questions](#resolved-questions). Implementation is in
    progress.
  - [Addendum A](#addendum-a-editor-support-without-extensions): **Accepted**
    (2026-12-06) with the five recommended answers. A1–A4 are
    implemented; A5 ships with components (phase 2).
- Date: 2026-12-06

## Context

Scriban's text mode (`{{ for x in xs }}...{{ end }}`) knows nothing about
HTML. This causes three problems:
- A template that renders a report is not valid HTML before rendering.
- Visual editors cannot open such a template.
- Every expression must be escaped by hand (`{{ x | html.escape }}`). One
  forgotten filter is a stored XSS when the data comes from users.

The requested feature is an optional frontend in which:
- templates are valid HTML;
- control flow lives in attributes (`sb-for`, `sb-if`, ...);
- Scriban expressions are kept inside those attributes and in `{{ }}`;
- output is escaped by context by default.

It must compile to the AST of `scribra-syntax`. That way the interpreter,
limits, capabilities and stdlib apply unchanged. The text mode stays as it
is.

Constraints from the existing design:

- **A `Page` holds one `SourceFile`.** Every `Span` is a byte range in it.
  `StmtKind::Raw` outputs a span of that source, so it cannot hold
  generated text (ADR 0002, 0005).
- **Variables resolve by name** through local, loop, global, model and
  builtin scopes (ADR 0006). A model key or a `with` target can shadow any
  name, including builtins.
- `html.escape` is .NET `WebUtility.HtmlEncode`, already verified against
  Scriban.
- The library survey for this ADR found that neither available HTML
  tokenizer exposes source byte offsets for attribute values:
  - html5ever 0.40: `Tag`/`Attribute` carry no position, and the tree builder
    normalizes the document (implied `html`/`head`/`body`, foster
    parenting).
  - html5gum 0.9: has a `Span` type, but its `Emitter` receives
    entity-decoded byte slices with no position.

## Decision

### 1. Crate, feature and API

- A new crate `crates/scribra-html` (`#![forbid(unsafe_code)]`) depends on
  `scribra-syntax` only. Its entry point turns an HTML source into an
  `ast::Page`, the element list and diagnostics:
  `compile(&SourceFile, &HtmlOptions, ParserOptions, raw_html) -> HtmlResult`.
- The `scribra` facade adds a feature `html` (off by default) with:
  - `Template::parse_html(src)` and `Engine::compile_html(src)`;
  - `Engine::compile_html_with(src, &HtmlOptions)`, where `HtmlOptions`
    holds:
    - `prefix` (default `"sb-"`);
    - `node_ids` (section 7);
    - `url_schemes` (section 5).
- The result is the ordinary `Template`. Rendering, `render_to_writer`,
  limits, cancellation and `analyze()` work as for text templates.

### 2. Parsing: a small span-preserving HTML tokenizer, not html5ever

`scribra-html` has its own tokenizer. It follows the WHATWG tokenization
states that templates need:
- data;
- tags and attributes (double-quoted, single-quoted and unquoted values);
- comments, `<!DOCTYPE>`, processing instructions and CDATA;
- raw-text elements (`script`, `style`, `xmp`, `iframe`, `noembed`,
  `noframes`, `plaintext`);
- escapable raw-text elements (`textarea`, `title`).

Every token, attribute name and attribute value keeps its byte span.
Character references are left as written, so the output reproduces the
source byte for byte wherever no directive applies.

In text, the tokenizer skips `{{ ... }}` and `{%{ ... }%}` (with any number
of `%`) as a unit. It honors string literals, so a `<` inside an expression
(`{{ a < b }}`) does not start a tag.

Tree building is deliberately light. The tree is used only to know the
extent of elements. No HTML5 tree construction is done: there are no
implied `html`/`head`/`body` elements, no foster parenting and no
reordering.

Tree rules:
- Void elements (`br`, `img`, `input`, ...) have no end tag.
- `/>` closes only void elements and elements inside `svg`/`math`. On any
  other element it is an error, because browsers ignore it:
  `<div/>` opens a `div`.
- An end tag closes the nearest matching open element.
- Elements with optional end tags (`li`, `p`, `td`, `tr`, `option`, ...) are
  closed implicitly, either by the start tags the HTML spec lists (`<li>`
  closes an open `li`, a block start tag closes an open `p`, ...) or by an
  ancestor's end tag.

Errors:
- implicit closing of an element that carries a directive, because its
  extent must never be a guess;
- implicit closing of an element whose end tag is not optional;
- a stray end tag inside an element that carries a directive;
- an element that carries a directive and is still open at the end of the
  input.

Tolerated, because layout partials open and close elements in different
files:
- A stray end tag outside directives is kept verbatim.
- An element without directives may still be open at the end of the
  input.

Nesting deeper than 512 elements is an error
(`scribra_html::MAX_ELEMENT_DEPTH`). The compiler recurses through
`scribra_syntax::stack::grow` (ADR 0014).

### 3. Expressions inside HTML

- **Directive values** are parsed by `scribra-syntax`:
  - `sb-for` values are parsed as a `for` header.
  - All other values must be exactly one expression (not an assignment).
  - `scribra-syntax` gained two additive entry points for this:
    `parse_range(&SourceFile, ParserOptions, Span)` and
    `parse_for_header(...)`. Both lex a sub-range of the file in place, so
    every span and every error points at the HTML line and column.
  - Directive values are used verbatim, without decoding character
    references. `sb-if="a && b"` is valid HTML. Strings inside a
    double-quoted attribute use single quotes.
- **`{{ ... }}` in text and in quoted attribute values** is parsed by the
  normal template parser over that range.
  - In HTML mode a `{{ }}` block may only hold expressions. In text,
    assignments are also allowed.
  - Block statements are a compile error (`SBR1104`): `if`, `for`,
    `while`, `func`, `capture`, `wrap`, `case`, `import`, `ret`, ... The
    message names the equivalent directive where one exists. Block
    statements could produce markup that is no longer well nested.
  - `{%{ raw }%}` and the whitespace markers `{{-`/`{{~` work inside one
    text node.
- `{{ }}` is a compile error in these places:
  - in tag names, in attribute names, and between attributes (use
    `sb-attr:NAME`);
  - in unquoted attribute values;
  - in assignments inside attribute values;
  - inside comments. Comments are emitted verbatim and never evaluated, so
    the error avoids silent surprises.

### 4. Directives

The prefix is configurable. With the default `sb-`:

| Directive | Compiles to | Rules |
|---|---|---|
| `sb-for="x in xs offset: 1 limit: 5 reversed"` | `ForStmt` around the element | Same header as text mode; `for.index` etc. are available |
| `sb-if` / `sb-else-if` / `sb-else` | one `IfStmt` chain | `sb-else-if` and `sb-else` must be on the next element sibling, with only whitespace between them |
| `sb-for` followed by an `sb-else` sibling | `ForStmt::else_body` | Rendered when the loop does not iterate. Not allowed when the `sb-for` element also has `sb-if` |
| `sb-with="client"` | `WithStmt` around the element | Its attributes and content see the new scope |
| `sb-attr:NAME="expr"` | the attribute, or nothing when the value is `null` or `false` | `true` gives `NAME=""`. Other values are formatted like output and escaped for the attribute's context (URL check included) |
| `sb-text="expr"` | the content is replaced by the escaped value | The existing content is a design-time placeholder and is not emitted |
| `sb-html="expr"` | the content is replaced by the unescaped value | Requires `raw_html` (section 6) |
| `sb-raw` (no value) on `script`/`style` | `{{ }}` allowed in the content, unescaped | Requires `raw_html` |
| `<template sb-...>` | the children only | A `<template>` without directives is emitted as is |

**Evaluation order on one element:** `sb-for`, then `sb-if`/`sb-else-if`/
`sb-else`, then `sb-with`, then attributes, then content. `sb-if` is
evaluated for each iteration, like Thymeleaf's `th:each` with `th:if`.

**Errors (`SBR1102`):**
- an unknown `sb-*` attribute;
- a duplicate directive;
- a missing value, or a value on `sb-else`/`sb-raw`;
- `sb-else` or `sb-else-if` without a preceding chain member;
- `sb-else` or `sb-else-if` combined with `sb-for` or `sb-if` on the same
  element;
- `sb-else-if` after `sb-for`;
- `sb-text` together with `sb-html`;
- `sb-text`/`sb-html` on a void element;
- `sb-raw` on anything other than `script`/`style`;
- a static attribute and `sb-attr:` of the same name;
- `sb-attr:` on a `<template>` that is unwrapped.

**Output attributes:**
- Every `sb-*` attribute is removed, together with the whitespace before
  it.
- Static attributes keep their original bytes.
- Attributes with `{{ }}` keep their own quotes. The escaping covers both
  `"` and `'`.
- `sb-attr:` attributes are written double-quoted, at the position of the
  directive.

**Whitespace ownership.** An element with `sb-for` or
`sb-if`/`sb-else*` owns the indentation of the line it starts on: the end
of the preceding text, from its last line break, when that part is
whitespace only. A whitespace-only text between two chain members is
owned entirely by the later member. Owned whitespace is repeated with
each iteration and removed with the element. Output therefore stays
indented and has no blank lines left by false conditions.

### 5. Context-aware escaping, on by default

Each dynamic value is escaped for the place it lands:

| Context | Rule |
|---|---|
| Text, and `textarea`/`title` content | `html.escape` (the same function as text mode: `& < > " '` and the .NET numeric references) |
| Attribute value | Same escaping |
| URL attribute | The URL check below runs on the assembled value, then dynamic parts are escaped as attribute values. URL attributes are `href`, `src`, `action`, `formaction`, `cite`, `poster`, `background`, `longdesc`, `usemap`, `ping`, `manifest`, `codebase`, `xlink:href`, `lowsrc`, `dynsrc`, `classid`, `archive`, `profile`, `icon`, `data` (on `object`), and each candidate of `srcset`/`imagesrcset` |
| `script`, `style`, event handler attributes, `style` and `srcdoc` attributes | **Compile error** (`SBR1103`) for any dynamic value, also through `sb-attr:`. `script`/`style` content is the one exception: it is allowed with `sb-raw` |
| `values`, `to`, `from`, `by` and `attributeName` of SVG `<animate>`, `<set>`, `<animateMotion>`, `<animateTransform>`, `<animateColor>` | **Compile error** (`SBR1103`): an animation can set any attribute, such as `href`, to a `javascript:` URL, so these values cannot be checked like a URL attribute |
| Text right after a literal `<` or `</` | **Compile error** (`SBR1103`), see below |
| Comments | Never evaluated |

**A `<` before a value.** In `John <{{ email }}>`, a value such as
`img src=x onerror=...` completes a tag without any character that escaping
changes. Static text that ends in `<` or `</` is therefore refused. The
check runs on the text after whitespace control (`< {{- x }}`) and does not
look at what follows, because a directive can remove the next element from
the output (`<<b sb-if="a">...</b>{{ x }}`). The author writes `&lt;`. For
the same reason, a `{%{ }%}` block must not leave a tag, a comment or a
raw-text element open (`SBR1101`).

**Markup that browsers read differently.** The tokenizer does not track
namespaces or scripting, so some markup could leave a `<script>` or `<style>`
open around a value without the compiler noticing. It is refused
(`SBR1101`), with or without a value nearby:
- a CDATA section that contains `>`: outside `svg`/`math` it is a comment
  that ends there;
- tags inside `<title>`, `<textarea>`, `<style>`, `<script>` and the other
  raw-text elements within `svg`/`math`, where they are parsed as markup.
  CDATA is allowed in `<style>` and `<script>`;
- `<style/>`, `<script/>` and the like within `svg`/`math`: `/>` has no effect
  inside `<foreignObject>`;
- comments that end before their `-->` (`<!-->`, `<!--->`, `--!>`), `</` without
  a tag name, and declarations without `>`;
- `<!--` followed by `<script` in a script, which hides its `</script>`;
- quotes in an end tag;
- markup left open at the first `</noscript>` of a `<noscript>`, which is raw
  text when scripting is on.

**Event handlers.** An attribute is an event handler when its name is
`on` followed by a known event name: the event handler attributes of the
HTML standard, CSS animation/transition, pointer, touch, fullscreen and
device events, SVG 1.1 (`onbegin`, `onend`, ...), legacy engines, and any
`onwebkit*`, `onmoz*` or `onms*` name (`scribra-html/src/unsafe_attrs.rs`).
Other names that start with `on` (`one`, `only`, `on-click`) are ordinary
attributes. The list must follow new events that browsers add.

**URL check.** The check runs only when the attribute contains at least
one dynamic part. Literal URLs written by the template author are trusted.
1. Character references in the template text of the value are decoded
   (`&colon;`, `&#x61;`, ...) as browsers do: numeric references accept any
   number of leading zeros (`&#0000000058;` is `:`), and zero, surrogates
   and values past U+10FFFF become U+FFFD. Dynamic parts are taken raw.
2. Leading and trailing C0 controls and spaces are trimmed, and ASCII tab,
   CR and LF are removed everywhere, as browsers do.
3. A relative URL passes.
4. A URL with a scheme passes only when the scheme is in the allowlist.
   The default allowlist is `http`, `https`, `mailto` and `tel`.
5. Anything else is replaced by `about:invalid#sb-blocked`. This blocks
   `javascript:`, `vbscript:`, `data:` and obfuscated variants such as
   `jav&#x09;ascript:` or ` JaVaScRiPt:`.

There are two exceptions to the escaping above:
- static template text is emitted verbatim;
- `sb-html`/`sb-raw` output is unescaped and gated by the capability.

### 6. How escaping reaches the AST: one additive expression variant

Escaping cannot be a call to a function looked up by name, whether
`html.escape` or a reserved internal name. A model key, or an `sb-with`
target with user-controlled keys, could shadow it, and that would remove
escaping silently. Names that the lexer cannot produce do not help,
because model keys are arbitrary strings.

So `scribra-syntax` gains one additive variant, produced only by the HTML
frontend:

```rust
ExprKind::Escape(Box<EscapeExpr>)
pub struct EscapeExpr { pub context: EscapeContext, pub value: Expr }
pub enum EscapeContext {
    Text,
    Attribute,
    Url(UrlPolicy),        // value: array of template-text literals and dynamic parts
    Raw,                   // sb-html, sb-raw
    OptionalAttribute { name: Arc<str>, url: Option<UrlPolicy> }, // sb-attr:NAME
}
```

The interpreter evaluates the inner expression and formats it exactly
like output, with the same `to_string`, date formatting and limits. It
then applies the context's escaping and returns the text.

- `Url` receives the attribute value as an array. Its string literals are
  template text: they are decoded for the check and emitted verbatim. Its
  other items are dynamic: they are checked raw and emitted escaped. The
  check therefore sees the whole value as the browser will.
- `Raw` fails with a `Permission` error (`SBR4001`) unless
  `Capabilities::raw_html` is set. `raw_html` is a new field, `false` by
  default and in `Capabilities::none()`. Compiling also reports the missing
  capability (`SBR1105`, category `Permission`), for early feedback.

Everything else uses existing nodes:
- source slices are `StmtKind::Raw` spans into the HTML file, with
  adjacent spans merged;
- generated text, such as ` data-sb-n="3"`, is an expression statement
  with a string literal;
- control flow is `ForStmt`, `IfStmt` and `WithStmt`.

The text parser never produces `Escape`. Text mode, the differential suite
and the compatibility report are therefore unaffected. The printer prints
`Escape` as `expr | html.escape` (or `html.url`, `html.raw`) for
debugging.

### 7. Node ids for visual editors

- With `HtmlOptions::node_ids = true`, every element that comes from the
  template is emitted with `data-sb-n="<id>"`, right after the tag name.
  - Every repetition of a repeated element gets it.
  - Markup produced by `sb-html` does not get it, and neither does an
    unwrapped `<template>`.
- The id is the element's pre-order index in the template.
- `Template::html_nodes()` (from `HtmlResult::nodes`) maps each id to its
  tag name, the span of its start tag, and its line and column. An editor
  can use it to go from rendered markup back to the template node.
- This is a **compile option**, not a render flag. A render flag would need
  a runtime check on every element and a new runtime option. Instead, the
  editor compiles a second instance with ids, and production templates pay
  nothing.

### 8. Diagnostics

HTML frontend errors use a new range, `SBR1100`–`SBR1199`:

| Code | Meaning |
|---|---|
| `SBR1101` | Malformed markup (unterminated tag or comment, missing or mismatched end tag, nesting too deep, `{{ }}` in a tag name or comment) |
| `SBR1102` | Invalid directive |
| `SBR1103` | A dynamic value in a context that cannot be escaped |
| `SBR1104` | A block statement inside `{{ }}` |
| `SBR1105` | Unescaped output without `raw_html` (category `Permission`) |

All other HTML codes are in the `Parser` category (ADR 0011). Errors in
directive values and `{{ }}` keep their usual codes (`SBR1001`, ...). All
errors carry spans into the HTML file, so they render with line, column
and a source excerpt like every other diagnostic.

## Consequences

Positive:
- Templates are valid HTML that browsers and visual editors can open, and
  static content is a design-time preview.
- Escaping is on by default and depends on the context. The unsafe
  outputs (`sb-html`, `sb-raw`) are explicit and gated by a capability.
- The interpreter, limits, stdlib and text mode are unchanged, apart from
  one additive expression variant and one capability flag.
- Errors point at the HTML line and column.

Negative:
- There is a second parser to maintain, with its own fuzz target.
- HTML mode is stricter than browsers, which accept malformed markup. Some
  real-world HTML must be fixed before it compiles.
- `{{ }}` in HTML mode accepts only expressions (and assignments in text).
  Functions and `capture`/`wrap` are not available in this version.
- Directive values are not entity-decoded, so `&quot;` inside `sb-if` is
  not a quote.

## Alternatives considered

- **html5ever tree builder.** It normalizes the document and gives no
  offsets, so the output would not mirror the template and errors could
  not point at the HTML.
- **html5gum or lol_html tokenizers.** They give no byte offsets for
  attribute values, and they decode entities, which loses the original
  bytes.
- **Escaping through named functions** (`html.escape` or hidden names).
  Rejected because model data can shadow the name (section 6).
- **Generating text-mode Scriban source and reparsing it.** This loses
  spans and still needs unshadowable escaping.
- **A runtime HTML-aware output sink** that tracks the HTML state of
  everything written. It is more general, but it duplicates the tokenizer
  at runtime and costs every render. Static compile-time contexts give the
  same safety for the directive model.
- **Building URL values in a `CaptureStmt`** and checking the captured
  text. The check could not tell author text, which is decoded and kept,
  from dynamic text, which is taken raw and escaped. Hence the array of
  parts in `Url`.
- **`data-sb-n` as a render flag.** See section 7.

## Compatibility impact

None for Scriban compatibility: HTML mode is a **Scribra extension**, with
a new row in the compatibility matrix. Text templates parse and render
byte for byte as before.

## Testing

- **Equivalence:** pairs `tests/html/*.html` and `*.txt`. The text version
  is written by hand with explicit `| html.escape` and `if` blocks. Each
  pair must render identically over the same models. Templates without
  directives must render identical to their source.
- **Escaping:** XSS payloads in these places:
  - text and quoted attributes;
  - every URL attribute, including case, whitespace, control-character
    and character-reference variants of `javascript:`, plus `data:`;
  - `srcset`;
  - dynamic values in `script`, `style`, `on*` and `style=`, which must be
    compile errors.
- **Capabilities:** `sb-html` and `sb-raw` fail without `raw_html` at
  compile and render time, and work with it.
- **Errors:** each case is asserted with code, line and column:
  - `sb-else` without `sb-if`;
  - a malformed `sb-for`;
  - mismatched end tags;
  - unknown directives;
  - block statements in `{{ }}`.
- **Security:** the `tests/tests/security.rs` cases run in HTML mode too,
  through a shared helper.
- **Fuzzing:** a new `html_compile` fuzz target, plus property tests that
  compiling arbitrary input and tag soup never panics.

## Resolved questions

Accepted with the recommended answers on 2026-12-06:

1. Additive `ExprKind::Escape` variant: **yes** (section 6).
2. Own tokenizer instead of html5ever: **yes** (section 2).
3. `data-sb-n` as a compile option: **yes** (section 7).
4. `{{ }}` limited to expressions in HTML mode: **yes** (section 3).
5. `sb-for` followed by an `sb-else` sibling as the empty case: **yes**
   (section 4).
6. Includes left out of the first version: **yes**. In this version an
   `{{ include }}` result is escaped as text. A later `sb-include` could
   include another HTML-mode template as trusted markup.

Refinements made while implementing, under the standing instruction to
take the recommended option and record it:
- `parse_range`/`parse_for_header` replace the proposed
  `parse_expression_at`. They do the same job with one general entry
  point.
- `Url` takes an array of parts instead of a `CaptureStmt` (see
  Alternatives). Two contexts were added: `Attribute` and
  `OptionalAttribute` (`sb-attr:`).
- `sb-with` wraps the whole element, so attributes see the new scope, in
  line with the stated evaluation order.
- Only whitespace may separate chain members. A comment between them
  would have no branch to belong to, so it ends the chain.
- Assignments are rejected in attribute values and allowed in text.
- `SBR1105` is in the `Permission` category.
- The element depth limit is a fixed 512. Elements with directives also
  follow the parser's `expression_depth_limit` (default 250), because each
  one nests statements in the AST. At most 100 diagnostics are kept per
  template, so pathological input stays linear.
- After review (2026-12-06): numeric character references skip leading
  zeros in the URL check; dynamic values are refused in SVG animation
  attributes; event handlers are `on` plus a known event name instead of
  any `on*` name.
- HTML mode does not apply Scriban's `auto_indent` to multi-line values:
  values are written as they are (escaped), which keeps `<pre>` content
  exact. Text mode is unchanged.

## Addendum A: editor support without extensions

**Status: Accepted** (2026-12-06), with the recommended answer to each
open question (see the end of this addendum). A1–A3 ship with the first
version of the HTML frontend, A4 right after it; A5 is deferred to phase 2.

**Goal.** A Scribra template must work in any editor (VS Code, JetBrains,
...) without installing extensions, because it is HTML. Every decision
below is judged against that goal.

**Phasing:**
- A1–A3 ship with the first version of the HTML frontend.
- A4 comes right after.
- A5 ships with components (phase 2).

### A1. Generated editor data, not plugins

- A command `scribra gen-editor-data [--out DIR]` writes two files:
  - `scribra.html-data.json`, in the VS Code `html.customData` format
    (version 1.1);
  - `web-types.json`, in the JetBrains web-types format (schema 2.0).
- Both files list every directive in its `sb-*` and `data-sb-*` forms
  (A2), each with:
  - a description;
  - example values;
  - a link to the documentation (`docs/html-mode.md` in the repository).
- They also list the `<sb-component>` components found in the project,
  with name, props and types. This part arrives with components
  (phase 2). Until then the files hold the directives only.
- Format limits that shape the output:
  - VS Code custom data has no attribute-name patterns. `sb-attr:NAME` is
    therefore listed as fixed entries for common attributes (`class`,
    `id`, `href`, `src`, `title`, `value`, `disabled`, `checked`,
    `selected`, `hidden`, `alt`, `aria-label`, ...). Other names work but
    get no completion.
  - Web-types supports patterns, so it covers `sb-attr:*` in full.
- The README documents how to point each editor at the files:
  - VS Code: `.vscode/settings.json` with
    `"html.customData": ["./scribra.html-data.json"]`;
  - JetBrains: a `package.json` with `"web-types": "./web-types.json"`.
- The command lives in a new binary crate `crates/scribra-cli` (binary
  `scribra`), together with `check` (A4). This brings a minimal CLI forward
  from the roadmap's CLI phase. Argument parsing uses `clap`; JSON uses
  `serde_json`. Both are CLI-only dependencies and never reach the
  library.

### A2. `data-sb-*` aliases

- Every directive accepts two forms: `sb-for` and `data-sb-for`, including
  `data-sb-attr:class`. Both produce the same AST and the same errors.
  With a custom prefix `p`, the forms are `p*` and `data-p*`.
- Using both forms on the same element is a compile error (`SBR1102`).
  Different elements of one file may use different forms.
- `data-sb-n` is reserved for node ids (section 7). In a template it is a
  compile error ("reserved"). Without that rule it would be read as the
  directive `n`.
- Why: editors and validators already accept `data-*`. JetBrains does not
  flag them as unknown attributes, and the W3C validator accepts them.
  `sb-*` needs the A1 files to get the same treatment.

### A3. Only expressions in text, in HTML mode

This is section 3 above, already implemented this way:
- `{{ expr }}` is allowed in text and in attribute values.
- Control blocks are a compile error (`SBR1104`): `{{ for }}`, `{{ if }}`,
  `{{ while }}`, `{{ func }}`, `{{ capture }}`, ... The message suggests the
  equivalent attribute where one exists. For example: "use `sb-for` on the
  element that repeats", "use `sb-if` / `sb-else-if` / `sb-else` on the
  elements", "use `sb-with` on the element". For blocks without an
  equivalent (`while`, `func`, `capture`, `wrap`, `case`), the message
  says they are not available in HTML mode.
- Scriban text mode (`Template::parse`) does not change.

### A4. `scribra check`

- `scribra check <files|folders>...` compiles without rendering. It
  reports one line per diagnostic:
  `file:line:column: error[SBR1102]: message`.
  - Line and column are one-based. Columns count UTF-16 code units, like
    every Scribra diagnostic.
  - The `file:line:column: ` prefix matches the problem matchers of VS
    Code, JetBrains and most CI systems.
- `--format json` writes one JSON document for CI and for ReportForge:
  ```json
  {"version": 1, "files": 3, "errors": 1, "warnings": 0,
   "diagnostics": [{"file": "...", "line": 2, "column": 5, "end_line": 2, "end_column": 14,
                    "severity": "error", "code": "SBR1102", "category": "parser",
                    "message": "...", "help": null}]}
  ```
  The `version` field changes only on breaking changes to this layout.
- Exit codes:
  - `0`: no errors;
  - `1`: at least one error, or warnings with `--deny-warnings`;
  - `2`: usage or I/O error.
- Folders are walked recursively. The mode follows the extension:
  - `.html`/`.htm` use HTML mode;
  - `.sbn`, `.scriban`, `.sbn-txt` and `.liquid` use text mode;
  - `--mode html|text` forces one mode;
  - other files are skipped.
- `--raw-html` compiles as if the `raw_html` capability were granted.
  Without it, `sb-html` and `sb-raw` are reported (`SBR1105`).
- When a types file applies (A5), `check` also validates field and prop
  accesses.

### A5. Types in a separate file, not in `<script>`

- A template can have its types declared in a TypeScript file:
  - `factura.html` picks up `factura.types.ts` next to it;
  - or the template declares the file with
    `<meta name="sb-types" content="./x.types.ts">`, also as
    `data-sb-types`.
  - The `<meta>` is removed from the output, like any directive.
- The model's type is the declaration named `Model` in that file. The
  `<meta>` can name another one: `content="./x.types.ts#Factura"`.
- Scribra reads a subset of TypeScript. Anything outside it is a clear
  error with its location; Scribra never guesses. The subset:
  - `type` and `interface`, with or without `export`;
  - `string`, `number` and `boolean`;
  - `decimal` and `date` as aliases;
  - arrays (`T[]` and `Array<T>`);
  - optional members (`?`);
  - unions of literals (`'draft' | 'paid'`) and `T | null`;
  - nested object types and references to other declarations in the same
    file;
  - `import type` from another `.types.ts` file.
- `decimal` and `date` must stay valid TypeScript, so that editors validate
  the file without errors. The file declares them as
  `type decimal = number; type date = string;`, or imports them with
  `import type { decimal, date } from "./scribra.types"`.
  `gen-editor-data` writes that `scribra.types.ts`. Scribra recognizes
  these two names by their name and checks them by their meaning:
  `decimal` accepts any number, and `date` accepts a date or an ISO
  string.
- Editors already color and validate the file without extensions.
- Without a types file everything works as today, without checks.
- The API also accepts the types as a value: a `TypeSchema` that is built
  in code or deserialized with serde. ReportForge can derive it from the
  dataset schema without writing files.
- What is checked:
  - member paths from the model;
  - loop variables (element type);
  - `sb-with` targets;
  - `sb-attr:`/`sb-text` values;
  - comparisons with literal unions, which warn when the literal is not a
    member.

  What is not checked: results of function calls and pipes (`unknown`),
  and local variables created by assignments.

  Unknown fields are diagnostics of `check` and of an opt-in compile
  option. Rendering stays as it is (Scriban's relaxed member access), so
  types never change output.
- A parser for this subset goes in a new crate `scribra-types` (no
  TypeScript dependency). The checker walks the existing AST with the
  existing visitor.

### Resolved questions on Addendum A

All five were accepted with the recommended answer:

1. **`data-sb-attr:class` is not a valid custom data attribute.** The HTML
   spec forbids `:` in `data-*` names, so the W3C validator flags it, and
   `sb-attr:class` is flagged too. Recommendation: also accept a hyphen
   form, `sb-attr-class` / `data-sb-attr-class` (everything after
   `attr-` is the name), as the fully valid spelling. Keep the `:` form
   as requested. *Accepted: both separators work for both forms.*
2. **Mixing forms across elements** of one file. Recommendation: allowed,
   with an optional `check --consistent-prefix` warning. *Accepted (the
   warning is not implemented yet).*
3. **Assignments in text** (`{{ total = 0 }}`). Point 3 says "only
   expressions". In Scriban an assignment is an expression, and it
   outputs nothing. Recommendation: keep them allowed in text and
   rejected in attribute values, as implemented. Forbidding them would be
   a one-line change. *Accepted.*
4. **The model type's name.** Recommendation: the declaration named
   `Model`, overridable with `#Name` in `sb-types`. *Accepted (phase 2).*
5. **CLI argument parser.** Recommendation: `clap` (derive). It is
   CLI-only and the de facto standard. *Accepted.*
