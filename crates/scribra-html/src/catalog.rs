//! The directives, described for tools: editor data (`scribra
//! gen-editor-data`) and documentation (ADR 0019, Addendum A1).

/// One directive, without its prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectiveInfo {
    /// Name after the prefix: `for`, `else-if`, or `attr:` for the
    /// computed-attribute family.
    pub name: &'static str,
    /// Markdown description.
    pub description: &'static str,
    /// Example values (empty for valueless directives).
    pub examples: &'static [&'static str],
    /// Whether the directive takes a value.
    pub takes_value: bool,
    /// Anchor in `docs/html-mode.md`.
    pub anchor: &'static str,
}

impl DirectiveInfo {
    /// `true` for `attr:NAME`, a family of attribute names.
    pub fn is_family(&self) -> bool {
        self.name.ends_with(':')
    }
}

/// Every directive.
pub const DIRECTIVES: &[DirectiveInfo] = &[
    DirectiveInfo {
        name: "for",
        description: "Repeats this element for each item of a collection. Same header as a text-mode `for`: \
                      optional `offset:`, `limit:` and `reversed`; `for.index`, `for.first`, `for.last`, ... are \
                      available inside. A following sibling with `sb-else` renders when the loop does not iterate.",
        examples: &["item in items", "row in rows offset: 1 limit: 10", "i in 1..5 reversed"],
        takes_value: true,
        anchor: "sb-for",
    },
    DirectiveInfo {
        name: "if",
        description: "Renders this element only when the expression is true (anything but `null` and `false`). \
                      Can be followed by `sb-else-if` and `sb-else` siblings.",
        examples: &["user.is_admin", "items.size > 0", "status == 'paid'"],
        takes_value: true,
        anchor: "sb-if-sb-else-if-sb-else",
    },
    DirectiveInfo {
        name: "else-if",
        description: "Renders this element when the previous `sb-if`/`sb-else-if` siblings were false and this \
                      expression is true. Must directly follow such a sibling (only whitespace between).",
        examples: &["status == 'draft'"],
        takes_value: true,
        anchor: "sb-if-sb-else-if-sb-else",
    },
    DirectiveInfo {
        name: "else",
        description: "Renders this element when the previous `sb-if`/`sb-else-if` siblings were false, or when \
                      the previous `sb-for` sibling did not iterate. Takes no value.",
        examples: &[],
        takes_value: false,
        anchor: "sb-if-sb-else-if-sb-else",
    },
    DirectiveInfo {
        name: "with",
        description: "Evaluates this element (attributes and content) with the members of an object in scope, \
                      like a text-mode `with`.",
        examples: &["customer", "order.shipping"],
        takes_value: true,
        anchor: "sb-with",
    },
    DirectiveInfo {
        name: "text",
        description: "Replaces the content of this element with the HTML-escaped value. The content written in \
                      the template is a design-time placeholder and is not emitted.",
        examples: &["user.name", "total | math.format '0.00'"],
        takes_value: true,
        anchor: "sb-text",
    },
    DirectiveInfo {
        name: "html",
        description: "Replaces the content of this element with the value **unescaped**. Requires the \
                      `raw_html` capability; only use it with trusted markup.",
        examples: &["article.body_html"],
        takes_value: true,
        anchor: "sb-html",
    },
    DirectiveInfo {
        name: "raw",
        description: "On `<script>` or `<style>` only: allows `{{ }}` in the content, inserted **unescaped**. \
                      Requires the `raw_html` capability. Takes no value.",
        examples: &[],
        takes_value: false,
        anchor: "sb-raw",
    },
    DirectiveInfo {
        name: "attr:",
        description: "Computes the attribute named after the colon (also written `sb-attr-NAME`): omitted for \
                      `null` and `false`, `NAME=\"\"` for `true`, otherwise the escaped value. URL attributes \
                      are checked against the allowed schemes. Event handlers and `style` are refused.",
        examples: &["item.css_class", "is_disabled", "product.url"],
        takes_value: true,
        anchor: "sb-attrname",
    },
];

/// Attributes listed explicitly as `sb-attr:NAME` for editors without name
/// patterns (VS Code custom data).
pub const COMMON_COMPUTED_ATTRIBUTES: &[&str] = &[
    "alt",
    "aria-checked",
    "aria-current",
    "aria-disabled",
    "aria-expanded",
    "aria-hidden",
    "aria-label",
    "aria-selected",
    "checked",
    "class",
    "colspan",
    "datetime",
    "disabled",
    "for",
    "height",
    "hidden",
    "href",
    "id",
    "lang",
    "max",
    "min",
    "name",
    "open",
    "placeholder",
    "readonly",
    "required",
    "rowspan",
    "selected",
    "src",
    "srcset",
    "tabindex",
    "target",
    "title",
    "type",
    "value",
    "width",
];
