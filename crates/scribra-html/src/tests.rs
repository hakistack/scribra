//! Compile-time tests. Rendering is tested through the `scribra` facade
//! (`tests/tests/html.rs`).

use proptest::prelude::*;
use scribra_syntax::diagnostics::codes;
use scribra_syntax::{Code, ParserOptions, SourceFile};

use crate::{HtmlOptions, HtmlResult, compile};

fn compile_str(text: &str) -> HtmlResult {
    compile(&SourceFile::new("t.html", text), &HtmlOptions::default(), ParserOptions::default(), false)
}

/// The first error: code and one-based line and column.
fn first_error(text: &str) -> (Code, u32, u32, String) {
    let result = compile_str(text);
    let d = result.diagnostics.iter().next().unwrap_or_else(|| panic!("no error for {text:?}"));
    let position = d.location.as_ref().expect("location").position;
    (d.code, position.line + 1, position.column + 1, d.message.clone())
}

#[test]
fn plain_html_compiles_to_one_raw_span() {
    let text = "<!DOCTYPE html>\n<p class=x>Hi &amp; <b>bye</b></p><br/><!-- c -->";
    let result = compile_str(text);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    assert_eq!(result.page.body.stmts.len(), 1);
    assert_eq!(result.nodes.len(), 3);
    assert_eq!(&*result.nodes[1].tag, "b");
}

#[test]
fn errors_carry_code_line_and_column() {
    let cases: &[(&str, Code, u32, u32)] = &[
        ("<p>\n  <b sb-else>x</b></p>", codes::HTML_DIRECTIVE, 2, 6),
        ("<ul>\n<li sb-for=\"x in\">a</li></ul>", codes::SYNTAX, 2, 17),
        ("<div>\n  <span>a</div>", codes::HTML_MARKUP, 2, 3),
        ("<p sb-iff=\"a\">x</p>", codes::HTML_DIRECTIVE, 1, 4),
        ("<p>\n{{ if a }}x{{ end }}</p>", codes::HTML_STATEMENT, 2, 4),
        ("<a onclick=\"{{ x }}\">x</a>", codes::HTML_UNSAFE_CONTEXT, 1, 13),
        ("<script>var a = {{ x }};</script>", codes::HTML_UNSAFE_CONTEXT, 1, 9),
        ("<div sb-html=\"x\"></div>", codes::HTML_RAW_DENIED, 1, 6),
        ("<p sb-if=\"a\">x", codes::HTML_MARKUP, 1, 1),
        ("<p class=\"a", codes::HTML_MARKUP, 1, 10),
        ("<div sb-text=\"a\" sb-html=\"b\"></div>", codes::HTML_DIRECTIVE, 1, 18),
        ("<img sb-text=\"a\">", codes::HTML_DIRECTIVE, 1, 6),
        ("<p title=\"a\" sb-attr:title=\"b\">x</p>", codes::HTML_DIRECTIVE, 1, 14),
        ("<p title={{ x }}>x</p>", codes::HTML_UNSAFE_CONTEXT, 1, 10),
        ("<!-- {{ x }} -->", codes::HTML_MARKUP, 1, 1),
        ("<li sb-for=\"x in xs\" sb-else>a</li>", codes::HTML_DIRECTIVE, 1, 22),
        ("<div sb-if=\"a\"><span>x</div>", codes::HTML_MARKUP, 1, 16),
        ("<div sb-if=\"a\">x</span></div>", codes::HTML_MARKUP, 1, 17),
        ("<p sb-raw>x</p>", codes::HTML_DIRECTIVE, 1, 4),
        ("<p sb-if>x</p>", codes::HTML_DIRECTIVE, 1, 4),
        ("<div/>", codes::HTML_MARKUP, 1, 1),
    ];
    for (text, code, line, column) in cases {
        let (actual, l, c, message) = first_error(text);
        assert_eq!((actual, l, c), (*code, *line, *column), "{text:?}: {message}");
    }
}

#[test]
fn raw_directives_need_the_capability() {
    let source = SourceFile::new("t.html", "<div sb-html=\"x\"></div><script sb-raw>{{ y }}</script>");
    let denied = compile(&source, &HtmlOptions::default(), ParserOptions::default(), false);
    assert_eq!(denied.diagnostics.iter().filter(|d| d.code == codes::HTML_RAW_DENIED).count(), 2);
    let allowed = compile(&source, &HtmlOptions::default(), ParserOptions::default(), true);
    assert!(!allowed.has_errors(), "{:?}", allowed.diagnostics);
}

#[test]
fn optional_end_tags_may_be_omitted_without_directives() {
    for text in
        ["<ul><li>a<li>b</ul>", "<table><tr><td>1<td>2<tr><td>3</table>", "<p>a<div>b</div>", "<html><body><p>x"]
    {
        let result = compile_str(text);
        assert!(!result.has_errors(), "{text}: {:?}", result.diagnostics);
    }
    assert!(compile_str("<ul><li sb-if=\"a\">a<li>b</ul>").has_errors());
}

#[test]
fn custom_prefix() {
    let source = SourceFile::new("t.html", "<p x-if=\"a\" sb-if=\"b\">x</p>");
    let options = HtmlOptions { prefix: "x-".into(), ..HtmlOptions::default() };
    let result = compile(&source, &options, ParserOptions::default(), false);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    let text = "<div>".repeat(crate::MAX_ELEMENT_DEPTH + 10);
    let result = compile_str(&text);
    assert!(result.diagnostics.iter().any(|d| d.code == codes::HTML_MARKUP));
    let text = "<span sb-if=\"a\">".repeat(200) + &"</span>".repeat(200);
    let result = compile_str(&text);
    assert!(!result.has_errors(), "{:?}", result.diagnostics.iter().next());
    // Directive nesting follows the parser's depth limit (default 250).
    let text = "<span sb-if=\"a\">".repeat(300) + &"</span>".repeat(300);
    assert!(compile_str(&text).has_errors());
    // Errors are capped, so pathological input stays linear.
    let result = compile_str(&"<p sb-iff=\"\">x</p>".repeat(10_000));
    assert_eq!(result.diagnostics.len(), 100);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn never_panics_on_arbitrary_input(text in "\\PC{0,200}") {
        let _ = compile_str(&text);
    }

    #[test]
    fn never_panics_on_html_soup(parts in proptest::collection::vec(prop_oneof![
        Just("<div>"), Just("</div>"), Just("<p sb-if=\"a\">"), Just("</p>"), Just("<li sb-for=\"x in xs\">"),
        Just("</li>"), Just("<b sb-else>"), Just("<i sb-else-if=\"b\">"), Just("{{ x }}"), Just("{{"), Just("}}"),
        Just("<a href=\"{{ u }}\">"), Just("<!--"), Just("-->"), Just("<script>"), Just("</script>"), Just(" "),
        Just("\n"), Just("<"), Just(">"), Just("\""), Just("<img sb-attr:src=\"s\">"), Just("<template sb-if=\"t\">"),
        Just("</template>"), Just("text"), Just("<svg><path/></svg>"), Just("&amp;"),
    ], 0..40)) {
        let _ = compile_str(&parts.concat());
    }
}

#[test]
fn every_catalog_directive_is_recognized() {
    for directive in crate::DIRECTIVES {
        for prefix in ["sb-", "data-sb-"] {
            let name = if directive.is_family() {
                format!("{prefix}{}title", directive.name)
            } else {
                format!("{prefix}{}", directive.name)
            };
            let value =
                directive.examples.first().map_or(String::new(), |e| format!("=\"{}\"", e.replace('\'', "&#39;")));
            let text = format!("<script {name}{value}></script>");
            let result = compile_str(&text);
            assert!(
                !result.diagnostics.iter().any(|d| d.message.contains("Unknown directive")),
                "{text}: {:?}",
                result.diagnostics
            );
        }
    }
}

#[test]
fn each_error_is_reported_once() {
    let result = compile_str(
        "<ul><li sb-for=\"x in xs\">a</li><li sb-elsee>b</li><li sb-if=\"a\">c</li> <li sb-else sb-iff>d</li></ul>",
    );
    let messages: Vec<&str> = result.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(messages.len(), 2, "{messages:#?}");
}
