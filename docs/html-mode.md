# HTML mode

HTML mode compiles a valid HTML file into a Scribra template. Control flow
lives in `sb-*` attributes, expressions go in `{{ }}`, and every dynamic
value is escaped for the place where it lands. A template is plain HTML,
so browsers, visual editors and any code editor can open it without an
extension. The design is in [ADR 0019](decisions/0019-html-frontend.md).

```html
<ul class="orders">
  <li sb-for="order in orders" sb-attr:class="order.status">
    <a href="/orders/{{ order.id }}">{{ order.customer }}</a>
    <span sb-if="order.paid">paid</span>
    <span sb-else>due {{ order.due | date.to_string '%F' }}</span>
  </li>
  <li sb-else>No orders yet.</li>
</ul>
```

```rust
use scribra::{Engine, context};

let template = Engine::new().compile_html(r#"<p sb-for="x in xs">{{ x }}</p>"#)?;
assert_eq!(template.render_value(&context! { xs: ["<b>"] })?, "<p>&lt;b&gt;</p>");
```

Enable the `html` feature of the `scribra` crate. The API:
- `Template::parse_html(src)` and `Engine::compile_html(src)`;
- `Engine::compile_html_with(src, &HtmlOptions)` and `compile_html_named`;
- `Template::html_nodes()`.

The result is an ordinary `Template`, so limits, capabilities, cancellation
and `analyze()` all apply.

## Directives

Every directive can be written in two forms: `sb-x` or `data-sb-x`. The
`data-` form is valid HTML for every validator. One element must use a
single form. The prefix is configurable (`HtmlOptions::prefix`).

### sb-for

```html
<tr sb-for="row in rows offset: 1 limit: 20 reversed">...</tr>
<tr sb-else><td>Nothing to show</td></tr>
```

- Repeats the element for each item.
- Takes the same header as a text-mode `for`.
- `for.index`, `for.first`, `for.last`, `for.even`, `for.length`, ... are
  available inside the element.
- A following sibling with `sb-else` renders when the loop does not
  iterate.

### sb-if, sb-else-if, sb-else

```html
<p sb-if="status == 'paid'">Paid</p>
<p sb-else-if="status == 'draft'">Draft</p>
<p sb-else>Unknown</p>
```

- The members of a chain are consecutive element siblings, with only
  whitespace between them.
- `sb-if` together with `sb-for` on one element is evaluated for each
  item.

### sb-with

```html
<section sb-with="customer"><h2>{{ name }}</h2></section>
```

Evaluates the element, its attributes and its content with the members of
an object in scope.

### sb-text

```html
<h1 sb-text="title">Placeholder title</h1>
```

Replaces the content with the escaped value. The content in the template
is a design-time placeholder.

### sb-html

```html
<article sb-html="post.body_html"></article>
```

- Replaces the content with the value, **unescaped**.
- Requires the `raw_html` capability. Without it, compiling fails with
  `SBR1105`, and rendering fails too.

### sb-raw

```html
<script sb-raw>window.config = {{ config | object.to_json }};</script>
```

- Allowed on `<script>` and `<style>` only.
- Allows `{{ }}` in their content, inserted **unescaped**.
- Requires `raw_html`.

### sb-attr:NAME

```html
<input sb-attr:checked="user.vip" sb-attr:value="user.name">
<a data-sb-attr-href="link.url">...</a>
```

Computes an attribute:
- `null` and `false` omit it;
- `true` writes `NAME=""`;
- any other value is escaped.

Notes:
- `sb-attr-NAME` (with a hyphen) is the same directive. `data-sb-attr-NAME`
  is the spelling that is valid HTML everywhere.
- A static attribute of the same name is an error.

### `<template>`

`<template sb-for="...">` and `<template sb-if="...">` render only their
children. A `<template>` without directives is emitted as is.

## Expressions in `{{ }}`

- `{{ expr }}` works in text and in quoted attribute values.
- Assignments are allowed in text (`{{ total = 0 }}`).
- Block statements (`{{ for }}`, `{{ if }}`, `{{ while }}`, `{{ func }}`,
  `{{ capture }}`, ...) are compile errors (`SBR1104`). The message names
  the attribute to use instead.
- Comments are never evaluated, and `{{ }}` inside one is an error.

## Escaping

| Where | What happens |
|---|---|
| Text, `<textarea>`, `<title>` | `html.escape` |
| Attribute values | `html.escape` |
| URL attributes (`href`, `src`, `action`, `formaction`, `srcset`, ...) | Scheme allowlist (`http`, `https`, `mailto`, `tel` by default, `HtmlOptions::url_schemes`), then escaping. A blocked URL becomes `about:invalid#sb-blocked` |
| Event handlers (`onclick`, ...), `style`, `srcdoc`, `<script>`, `<style>`, SVG animation values | Compile error (`SBR1103`) |
| Right after a literal `<` or `</`, as in `John <{{ email }}>` | Compile error (`SBR1103`), because the value could complete a tag. Write `&lt;` |

Notes:
- Static template text is never changed.
- The URL check runs only when a value has a dynamic part. It decodes the
  template's character references, as a browser would, before it reads
  the scheme.
- Markup that browsers read differently from how it looks is a compile error
  (`SBR1101`), because it could leave a `<script>` open around a value. The
  usual cases are a tag inside `<title>` or `<style>` within an `<svg>`, a
  self-closed `<style/>` within an `<svg>`, and a CDATA section with a `>`.
- The model cannot turn escaping off: escaping is part of the compiled
  template, not a function call that a model key could shadow.

## Whitespace

An element with `sb-for` or `sb-if`/`sb-else*` owns the indentation of its
line. The indentation is repeated for each item and removed with the
element, so the output keeps its layout and has no blank lines.

## Node ids for visual editors

With `HtmlOptions { node_ids: true, .. }`, every element is rendered with
`data-sb-n="<id>"`. `Template::html_nodes()` maps each id to the tag name,
span, line and column of the element in the template.

## Editor support without extensions

`scribra gen-editor-data` writes completion and hover data for every
directive, in both forms:

```sh
cargo install scribra-cli   # installs `scribra`
scribra gen-editor-data --out .editor
```

- **VS Code:** add the file to `.vscode/settings.json`, then reload the
  window:

  ```json
  { "html.customData": ["./.editor/scribra.html-data.json"] }
  ```

  VS Code custom data has no attribute-name patterns, so `sb-attr:NAME` is
  listed for common attributes only. Other names still work, without
  completion.
- **JetBrains IDEs** (WebStorm, IntelliJ IDEA, Rider, ...): reference the
  web-types file from the project's `package.json`:

  ```json
  { "web-types": "./.editor/web-types.json" }
  ```

  web-types supports patterns, so every `sb-attr:NAME` is covered.

  Verified in RustRover 2026.3 on 2026-12-06:
  - With the file, the IDE stops reporting the directives as unknown
    attributes. Misspelled ones, such as `sb-bogus`, are still reported.
  - The `web-types` field applies to the folder that holds that
    `package.json` and everything below it. Put the `package.json` at the
    project root, or in a folder above the templates.
  - The field also accepts an array of paths.
  - Since 2023.1, IntelliJ-based IDEs need no JavaScript plugin for this.

  Without the file, JetBrains IDEs:
  - report `sb-*` attributes as "not allowed here" (warnings);
  - report `sb-attr:NAME` as an **error** ("Namespace 'sb-attr' is not
    bound"), because the colon reads as an XML namespace prefix;
  - accept every `data-sb-*` form, including `data-sb-attr-NAME`, with no
    setup.

## Checking templates

```sh
scribra check templates/                 # file:line:column: error[SBRnnnn]: message
scribra check --format json templates/   # one versioned JSON document for CI
```

Mode selection:
- `.html` and `.htm` files are checked in HTML mode.
- `.sbn`, `.scriban`, `.sbn-txt` and `.liquid` files are checked in text
  mode.
- `--mode html|text` forces one mode.

Exit status:
- `0` when there are no errors;
- `1` with errors (or with warnings under `--deny-warnings`);
- `2` on usage or I/O errors.

`--raw-html` checks as if the `raw_html` capability were granted.

## Differences from text mode

- HTML mode is stricter than browsers:
  - unclosed elements that carry directives are errors;
  - `<div/>` is an error, because HTML does not self-close non-void
    elements;
  - unquoted attribute values cannot hold `{{ }}`.
- HTML mode does not apply Scriban's `auto_indent` to multi-line values.
- Directive values are not entity-decoded. Inside a double-quoted
  attribute, write strings with single quotes.
