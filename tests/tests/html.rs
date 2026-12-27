//! HTML frontend (ADR 0019): equivalence with hand-written text templates,
//! context-aware escaping, capabilities, diagnostics and node ids.

use std::path::{Path, PathBuf};

use scribra::syntax::diagnostics::codes;
use scribra::{Capabilities, Engine, ErrorKind, HtmlOptions, Template, Value, context};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("html")
}

fn raw_engine() -> Engine {
    Engine::builder().capabilities(Capabilities { raw_html: true, ..Capabilities::default() }).build()
}

fn render_html(source: &str, model: &Value) -> String {
    let template = Template::parse_html(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    template.render_value(model).unwrap_or_else(|e| panic!("{source}: {e}"))
}

/// Code and one-based line/column of the first diagnostic.
fn compile_error(engine: &Engine, source: &str) -> (u16, u32, u32, String) {
    let e = engine.compile_html(source).expect_err(source);
    assert_eq!(e.kind(), ErrorKind::Parse, "{source}: {e}");
    let d = e.diagnostics().and_then(|d| d.iter().next()).expect("a diagnostic");
    let position = d.location.as_ref().expect("a location").position;
    (d.code.0, position.line + 1, position.column + 1, d.message.clone())
}

// ----- equivalence -----------------------------------------------------------

#[test]
fn html_templates_render_like_their_text_equivalents() {
    let mut pairs = 0;
    let mut entries: Vec<_> = std::fs::read_dir(fixtures()).expect("tests/html").flatten().map(|e| e.path()).collect();
    entries.sort();
    for html_path in entries.iter().filter(|p| p.extension().is_some_and(|e| e == "html")) {
        let text_path = html_path.with_extension("txt");
        if !text_path.exists() {
            continue;
        }
        let html = Template::parse_html(&std::fs::read_to_string(html_path).expect("read"))
            .unwrap_or_else(|e| panic!("{}: {e}", html_path.display()));
        let text = Template::parse(&std::fs::read_to_string(&text_path).expect("read"))
            .unwrap_or_else(|e| panic!("{}: {e}", text_path.display()));
        let models: Vec<serde_json::Value> =
            serde_json::from_str(&std::fs::read_to_string(html_path.with_extension("json")).expect("models"))
                .expect("models json");
        for (index, model) in models.iter().enumerate() {
            let expected = text.render(model).expect("text render");
            let actual = html.render(model).expect("html render");
            assert_eq!(actual, expected, "{} model #{index}", html_path.display());
        }
        pairs += 1;
    }
    assert!(pairs >= 5, "only {pairs} fixture pairs found");
}

#[test]
fn templates_without_directives_render_as_their_source() {
    let source = std::fs::read_to_string(fixtures().join("static.html")).expect("static.html");
    assert_eq!(render_html(&source, &Value::Null), source);
    for source in ["", "plain text", "<p>a</p>\r\n<p>b</p>", "</div> stray end tags in a partial", "<div><p>unclosed"] {
        assert_eq!(render_html(source, &Value::Null), source);
    }
}

#[test]
fn whitespace_follows_the_owning_element() {
    let source = "<ul>\n  <li sb-for=\"x in xs\">{{ x }}</li>\n</ul>";
    assert_eq!(render_html(source, &context! { xs: [1, 2] }), "<ul>\n  <li>1</li>\n  <li>2</li>\n</ul>");
    assert_eq!(render_html(source, &context! { xs: [] }), "<ul>\n</ul>");
    let source = "<p>\n  <b sb-if=\"a\">A</b>\n  <i sb-else>B</i>\n</p>";
    assert_eq!(render_html(source, &context! { a: true }), "<p>\n  <b>A</b>\n</p>");
    assert_eq!(render_html(source, &context! { a: false }), "<p>\n  <i>B</i>\n</p>");
    // Inline elements keep the space before them.
    assert_eq!(render_html("a <b sb-if=\"x\">b</b>", &context! { x: false }), "a ");
}

#[test]
fn loop_options_and_variables() {
    // Same semantics as text mode (verified against Scriban there).
    let source =
        r#"<i sb-for="x in (1..10) offset: 2 limit: 3 reversed">{{ for.index }}:{{ x }}{{ for.last ? '.' : ',' }}</i>"#;
    let text = "{{ for x in (1..10) offset: 2 limit: 3 reversed }}<i>{{ for.index }}:{{ x }}{{ for.last ? '.' : ',' }}</i>{{ end }}";
    let expected = Template::parse(text).expect("text").render_value(&Value::Null).expect("text render");
    assert_eq!(render_html(source, &Value::Null), expected);
    assert_eq!(expected, "<i>0:10,</i><i>1:9,</i><i>2:8.</i>");
    let source = r#"<b sb-for="x in xs" sb-if="x % 2 == 0">{{ x }}</b>"#;
    assert_eq!(render_html(source, &context! { xs: [1, 2, 3, 4] }), "<b>2</b><b>4</b>");
}

#[test]
fn directives_accept_the_data_form() {
    let model = context! { xs: ["a"], ok: true, c: "x", t: "<t>" };
    let plain = r#"<p sb-for="x in xs" sb-attr:class="c">{{ x }}</p><b sb-if="ok" sb-text="t"></b><i sb-else>no</i>"#;
    let data = r#"<p data-sb-for="x in xs" data-sb-attr:class="c">{{ x }}</p><b data-sb-if="ok" data-sb-text="t"></b><i data-sb-else>no</i>"#;
    let hyphen =
        r#"<p data-sb-for="x in xs" data-sb-attr-class="c">{{ x }}</p><b sb-if="ok" sb-text="t"></b><i sb-else>no</i>"#;
    let expected = r#"<p class="x">a</p><b>&lt;t&gt;</b>"#;
    for source in [plain, data, hyphen] {
        assert_eq!(render_html(source, &model), expected, "{source}");
    }
    let engine = Engine::new();
    let (code, line, column, message) = compile_error(&engine, r#"<p sb-if="a" data-sb-text="b">x</p>"#);
    assert_eq!((code, line, column), (codes::HTML_DIRECTIVE.0, 1, 14), "{message}");
    let (code, _, _, message) = compile_error(&engine, r#"<p data-sb-n="1">x</p>"#);
    assert_eq!(code, codes::HTML_DIRECTIVE.0);
    assert!(message.contains("reserved"), "{message}");
}

#[test]
fn custom_prefix() {
    let options = HtmlOptions { prefix: "x-".into(), ..HtmlOptions::default() };
    let template = Engine::new()
        .compile_html_with(r#"<p x-if="a" sb-if="b">x</p><b data-x-text="t"></b>"#, &options)
        .expect("compile");
    assert_eq!(template.render_value(&context! { a: true, t: "T" }).expect("render"), r#"<p sb-if="b">x</p><b>T</b>"#);
}

#[test]
fn computed_attributes() {
    let source = r#"<input sb-attr:value="v" sb-attr:disabled="d" sb-attr:data-n="n">"#;
    assert_eq!(
        render_html(source, &context! { v: "a\"b", d: true, n: 3 }),
        r#"<input value="a&quot;b" disabled="" data-n="3">"#
    );
    assert_eq!(render_html(source, &context! { v: (Value::Null), d: false }), "<input>");
}

#[test]
fn assignments_and_whitespace_markers_in_text() {
    let source = "<p>{{ n = 2 }}{{ n * 3 }}   {{- 'x' -}}   !</p>";
    assert_eq!(render_html(source, &Value::Null), "<p>6x!</p>");
    assert_eq!(render_html("<p>{%{ {{ not code }} }%}</p>", &Value::Null), "<p> {{ not code }} </p>");
    assert_eq!(render_html("<p>{%%{<b>}%}</b>}%%}</p>", &Value::Null), "<p><b>}%}</b></p>");
}

// ----- escaping --------------------------------------------------------------

const PAYLOAD: &str = "<script>alert('x')</script>\"&";

#[test]
fn text_and_attributes_are_escaped() {
    let model = context! { x: PAYLOAD };
    let escaped = "&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;&quot;&amp;";
    assert_eq!(render_html("<p>{{ x }}</p>", &model), format!("<p>{escaped}</p>"));
    assert_eq!(render_html(r#"<p title="a {{ x }}">"#, &model), format!(r#"<p title="a {escaped}">"#));
    assert_eq!(render_html("<p title='{{ x }}'>", &model), format!("<p title='{escaped}'>"));
    assert_eq!(render_html(r#"<p sb-text="x">placeholder</p>"#, &model), format!("<p>{escaped}</p>"));
    assert_eq!(render_html("<textarea>{{ x }}</textarea>", &model), format!("<textarea>{escaped}</textarea>"));
    assert_eq!(render_html("<title>{{ x }}</title>", &model), format!("<title>{escaped}</title>"));
    // character by character
    let model = context! { x: "<\"" };
    let characters = r#"<b sb-for="c in x" title="{{ c }}">{{ c }}</b>"#;
    assert_eq!(render_html(characters, &model), r#"<b title="&lt;">&lt;</b><b title="&quot;">&quot;</b>"#);
}

#[test]
fn escaping_cannot_be_shadowed_by_the_model() {
    let model = context! { html: { escape: "hijacked" }, x: "<b>" };
    assert_eq!(render_html("<p>{{ x }}</p>", &model), "<p>&lt;b&gt;</p>");
    let model = context! { o: { html: 1, x: "<i>" } };
    assert_eq!(render_html(r#"<p sb-with="o">{{ x }}</p>"#, &model), "<p>&lt;i&gt;</p>");
}

#[test]
fn dangerous_urls_are_blocked() {
    let blocked = "about:invalid#sb-blocked";
    let payloads = [
        "javascript:alert(1)",
        " JaVaScRiPt:alert(1)",
        "java\tscript:alert(1)",
        "java\nscript:alert(1)",
        "\u{1}javascript:alert(1)",
        "\u{0}javascript:alert(1)",
        "vbscript:msgbox(1)",
        "data:text/html,<script>alert(1)</script>",
        "file:///etc/passwd",
    ];
    let attributes = [
        r#"<a href="{{ u }}">"#,
        r#"<img src="{{ u }}">"#,
        r#"<form action="{{ u }}">"#,
        r#"<button formaction="{{ u }}">"#,
        r#"<iframe src="{{ u }}">"#,
        r#"<object data="{{ u }}">"#,
        r#"<svg><a xlink:href="{{ u }}">"#,
        r#"<a sb-attr:href="u"></a>"#,
        r#"<a href='{{ u }}'>"#,
    ];
    for template in attributes {
        for payload in payloads {
            let out = render_html(template, &context! { u: payload });
            assert!(out.contains(blocked), "{template} with {payload:?}: {out}");
            assert!(!out.to_ascii_lowercase().contains("script:"), "{template} with {payload:?}: {out}");
        }
    }
    // Template text and dynamic parts are checked together, with the
    // template's character references decoded.
    let cases = [
        (r#"<a href="java{{ s }}">"#, context! { s: "script:alert(1)" }),
        (r#"<a href="{{ s }}:alert(1)">"#, context! { s: "javascript" }),
        (r#"<a href="jav&#x61;script&colon;{{ s }}">"#, context! { s: "alert(1)" }),
        (r#"<a href="&#106avascript:{{ s }}">"#, context! { s: "x" }),
        (r#"<a href="javascript&#0000000058;{{ s }}">"#, context! { s: "alert(1)" }),
        (r#"<a href="javascript&#x00000003A{{ s }}">"#, context! { s: "alert(1)" }),
        (r#"<img srcset="{{ a }} 1x, {{ b }} 2x">"#, context! { a: "/a.png", b: "javascript:x" }),
    ];
    for (template, model) in cases {
        let out = render_html(template, &model);
        assert!(out.contains(blocked), "{template}: {out}");
    }
}

#[test]
fn safe_urls_pass_escaped() {
    let cases = [
        (r#"<a href="{{ u }}">"#, "https://x.test/?a=1&b=<2>", r#"<a href="https://x.test/?a=1&amp;b=&lt;2&gt;">"#),
        (r#"<a href="/users/{{ u }}">"#, "a\"b", r#"<a href="/users/a&quot;b">"#),
        (r#"<a href="{{ u }}">"#, "mailto:a@b.test", r#"<a href="mailto:a@b.test">"#),
        (r#"<a href="{{ u }}">"#, "page?x=javascript:1", r#"<a href="page?x=javascript:1">"#),
        (r#"<img srcset="{{ u }} 1x, /b.png 2x">"#, "/a.png", r#"<img srcset="/a.png 1x, /b.png 2x">"#),
        // Literal URLs are trusted (no dynamic part).
        (r#"<a href="javascript:void(0)">"#, "", r#"<a href="javascript:void(0)">"#),
    ];
    for (template, url, expected) in cases {
        assert_eq!(render_html(template, &context! { u: url }), expected, "{template}");
    }
    let options = HtmlOptions { url_schemes: vec!["ftp".into()], ..HtmlOptions::default() };
    let template = Engine::new().compile_html_with(r#"<a href="{{ u }}">"#, &options).expect("compile");
    assert_eq!(template.render_value(&context! { u: "ftp://x" }).expect("ftp"), r#"<a href="ftp://x">"#);
    assert!(template.render_value(&context! { u: "https://x" }).expect("https").contains("sb-blocked"));
}

#[test]
fn unescapable_contexts_are_compile_errors() {
    let engine = Engine::new();
    let cases = [
        r#"<div onclick="{{ x }}">"#,
        r#"<div OnMouseOver="a{{ x }}">"#,
        r#"<div style="color: {{ c }}">"#,
        r#"<iframe srcdoc="{{ x }}"></iframe>"#,
        "<script>var a = {{ x }};</script>",
        "<style>p { color: {{ c }} }</style>",
        r#"<div sb-attr:onclick="x"></div>"#,
        r#"<div sb-attr:style="x"></div>"#,
        "<p title={{ x }}>",
        r#"<svg><a><animate attributeName="href" values="{{ u }}"/></a></svg>"#,
        r#"<svg><a><set attributeName="href" to="{{ u }}"/></a></svg>"#,
        r#"<svg><animate attributeName="{{ a }}" from="0" to="1"/></svg>"#,
        r#"<svg><animate sb-attr:by="u"></animate></svg>"#,
        r#"<div onwebkitanimationend="{{ x }}">"#,
    ];
    for source in cases {
        let (code, ..) = compile_error(&engine, source);
        assert_eq!(code, codes::HTML_UNSAFE_CONTEXT.0, "{source}");
    }
    // `on` + a name that is not an event is an ordinary attribute.
    let model = context! { x: "<x>" };
    let out = render_html(r#"<div one="{{ x }}" on-click="{{ x }}" only="{{ x }}"></div>"#, &model);
    assert_eq!(out, r#"<div one="&lt;x&gt;" on-click="&lt;x&gt;" only="&lt;x&gt;"></div>"#);
    assert_eq!(render_html(r#"<input values="{{ x }}">"#, &model), r#"<input values="&lt;x&gt;">"#);
    // Static script, style and handlers are fine.
    assert!(engine.compile_html(r#"<script>if (a<b) {}</script><div onclick="go()" style="x:y">"#).is_ok());
}

/// A `<` in text can join the value after it into a tag, whatever the escaping.
#[test]
fn values_cannot_complete_a_tag() {
    let engine = Engine::new();
    let bare_lt = [
        "<p>John <{{ x }}></p>",
        "<p></{{ x }}></p>",
        // whitespace control removes the gap
        "<p>< {{- x }}></p>",
        "<p>< {{~ x }}></p>",
        // escape blocks
        "<p><{%{}%}{{ x }}></p>",
        "<p>{%{<}%}{{ x }}></p>",
        // tags that a directive removes from the output
        r#"<p><<template sb-if="x">{{ x }}</template>></p>"#,
        r#"<p><<template sb-text="x"></template>></p>"#,
        "<p><<b sb-if=\"no\">b</b>{{ x }}></p>",
        "<p><\n  <b sb-if=\"no\">b</b>{{ x }}></p>",
        r#"<p><template sb-if="x"><</template>{{ x }}></p>"#,
        "<textarea><{{ x }}></textarea>",
    ];
    for source in bare_lt {
        let (code, ..) = compile_error(&engine, source);
        assert_eq!(code, codes::HTML_UNSAFE_CONTEXT.0, "{source}");
    }
    assert_eq!(compile_error(&engine, "<p>\nJohn <{{ x }}></p>").1, 2);
    // Markup that an escape block leaves open would hold the value after it.
    for source in [
        "<p>{%{<img }%}{{ x }}></p>",
        "<p>{%{<a title=\"}%}{{ x }}{%{\">}%}</p>",
        "<p>{%{<script>}%}{{ x }}{%{</script>}%}</p>",
    ] {
        let (code, ..) = compile_error(&engine, source);
        assert_eq!(code, codes::HTML_MARKUP.0, "{source}");
    }

    let model = context! { x: "img src=x" };
    let allowed = [
        ("<p>John &lt;{{ x }}></p>", "<p>John &lt;img src=x></p>"),
        ("<p>a < {{ x }}</p>", "<p>a < img src=x</p>"),
        ("<p>{%{< }%}{{- x }}</p>", "<p>< img src=x</p>"),
        ("<p>1 <2 {{ x }}</p>", "<p>1 <2 img src=x</p>"),
        ("<p>{%{<b>{{ y }}</b> a < b }%}{{ x }}</p>", "<p><b>{{ y }}</b> a < b img src=x</p>"),
        ("<p>{%{<script>f({{ y }})</script>}%}{{ x }}</p>", "<p><script>f({{ y }})</script>img src=x</p>"),
        ("<title>a <</title><textarea><</textarea>", "<title>a <</title><textarea><</textarea>"),
    ];
    for (source, expected) in allowed {
        assert_eq!(render_html(source, &model), expected, "{source}");
    }
}

/// Markup that a browser reads differently from its apparent structure can
/// leave a `<script>` or `<style>` open around a value.
#[test]
fn markup_that_browsers_read_differently_is_refused() {
    let engine = Engine::new();
    let refused = [
        // outside SVG and MathML, CDATA is a comment that ends at the first `>`
        "<![CDATA[a><style>]]>{{ x }}",
        "<svg><foreignObject><p><![CDATA[a><style>]]>{{ x }}</p></foreignObject></svg>",
        // inside them, `<title>`, `<script>`, ... hold markup
        "<svg><title><style>{{ x }}</title></svg>",
        "<svg><textarea><script>{{ x }}</textarea></svg>",
        "<svg><script><!</script>{{ x }}",
        "<math></svg><title><style>{{ x }}</title></math>",
        "{%{<svg>}%}<title><style>{{ x }}</title>",
        // `/>` does not close an HTML element inside `<foreignObject>`
        "<svg><foreignObject><style/>{{ x }}</foreignObject></svg>",
        "{%{<style/>}%}{{ x }}",
        "{%{<style/></b>}%}{{ x }}",
        // escape blocks with more than one `%`
        "{%%{ }%} <script>}%%}{{ x }}",
        // comments that end early
        "<!--><script>-->{{ x }}",
        "<!---><script>-->{{ x }}",
        "<!-- a --!><script>-->{{ x }}",
        "<svg></ </svg><title><style>{{ x }}</title>",
        "{%{<!}%}{{ x }}",
        // `<!--<script>` hides the first `</script>`
        "<script><!--<script></script>{{ x }}",
        r#"</b a="><title>"><script>{{ x }}</title>"#,
        // with scripting on, `<noscript>` ends at the first `</noscript>`
        "<noscript><title></noscript><script>{{ x }}</title>",
        r#"<noscript><i title="</noscript><script>{{ x }}">a</i>"#,
        "<noscript><!--</noscript><script>-->{{ x }}",
        "{%{<noscript><title></noscript><script></title>}%}{{ x }}",
    ];
    for source in refused {
        let (code, ..) = compile_error(&engine, source);
        assert_eq!(code, codes::HTML_MARKUP.0, "{source}");
    }

    let allowed = [
        "<svg><title>V</title><style><![CDATA[a > b {}]]></style><script>if (a < b) {}</script></svg>",
        "<svg><path/></svg><title>a <b>V</b></title><textarea><style>V</textarea>",
        "<svg><path/></svg><script>e.innerHTML = '<style></style>'</script>V",
        "<svg><![CDATA[a & b]]>V</svg>",
        "<!--[if !IE]><!-->V<!--<![endif]--><!-- <script> --><!---->V",
        "<script><!-- a --></script>V",
        "<noscript><img src=\"a.png\">V</noscript><noscript>V</noscript>",
        "<!DOCTYPE html><?xml version=\"1.0\"?>V</b >",
    ];
    for expected in allowed {
        assert_eq!(render_html(&expected.replace('V', "{{ x }}"), &context! { x: "V" }), expected);
    }
}

// ----- capabilities ----------------------------------------------------------

#[test]
fn raw_html_needs_the_capability() {
    let sources = [r#"<div sb-html="h"></div>"#, "<script sb-raw>var c = {{ h }};</script>"];
    for source in sources {
        let (code, ..) = compile_error(&Engine::new(), source);
        assert_eq!(code, codes::HTML_RAW_DENIED.0, "{source}");
    }
    let engine = raw_engine();
    let model = context! { h: "<b>1</b>" };
    assert_eq!(
        engine.compile_html(sources[0]).expect("raw").render_value(&model).expect("render"),
        "<div><b>1</b></div>"
    );
    assert_eq!(
        engine.compile_html(sources[1]).expect("raw").render_value(&model).expect("render"),
        "<script sb-raw>var c = <b>1</b>;</script>".replace(" sb-raw", "")
    );

    // Rendering in a context without the capability is refused too.
    let template = engine.compile_html(sources[0]).expect("raw");
    let mut out = String::new();
    let mut ctx = Engine::new().new_context(&model, Box::new(&mut out)).expect("context");
    let e = template.render_in(&mut ctx).expect_err("denied at render time");
    assert_eq!(e.kind(), ErrorKind::Permission, "{e}");
}

// ----- diagnostics -----------------------------------------------------------

#[test]
fn errors_report_code_line_and_column() {
    let engine = Engine::new();
    let cases: &[(&str, u16, u32, u32, &str)] = &[
        ("<ul>\n  <li sb-else>x</li>\n</ul>", codes::HTML_DIRECTIVE.0, 2, 7, "must be on the element sibling"),
        ("<ul>\n  <li sb-for=\"x in xs +\">x</li>\n</ul>", codes::SYNTAX.0, 2, 24, ""),
        ("<div>\n  <span>x</div>", codes::HTML_MARKUP.0, 2, 3, "Missing end tag `</span>`"),
        ("<div sb-iff=\"a\"></div>", codes::HTML_DIRECTIVE.0, 1, 6, "Unknown directive `sb-iff`"),
        (
            "<p>\n  {{ for x in xs }}{{ x }}{{ end }}</p>",
            codes::HTML_STATEMENT.0,
            2,
            6,
            "use `sb-for` on the element that repeats",
        ),
        ("<p>{{ if a }}x{{ end }}</p>", codes::HTML_STATEMENT.0, 1, 7, "`sb-if`"),
        ("<p>{{ capture x }}y{{ end }}</p>", codes::HTML_STATEMENT.0, 1, 7, "not available in HTML mode"),
        ("<p sb-if=\"a\">x", codes::HTML_MARKUP.0, 1, 1, "no end tag"),
    ];
    for (source, code, line, column, needle) in cases {
        let (actual, l, c, message) = compile_error(&engine, source);
        assert_eq!((actual, l, c), (*code, *line, *column), "{source:?}: {message}");
        assert!(message.contains(needle), "{source:?}: {message}");
    }
    // The rendered report carries the HTML location and an excerpt.
    let e = engine.compile_html("<p>\n  <b sb-else>x</b></p>").expect_err("error");
    let report = e.to_string();
    assert!(report.contains("(2,6)") || report.contains("2:6") || report.contains("2,6"), "{report}");
}

#[test]
fn runtime_errors_point_at_the_element() {
    let template = Template::parse_html("<p>\n  <b sb-for=\"x in 1..5000\">{{ x }}</b>\n</p>").expect("compile");
    let e = template.render_value(&Value::Null).expect_err("loop limit");
    assert_eq!(e.kind(), ErrorKind::ResourceLimit, "{e}");
}

// ----- node ids and analysis -------------------------------------------------

#[test]
fn node_ids_map_rendered_elements_to_the_template() {
    let options = HtmlOptions { node_ids: true, ..HtmlOptions::default() };
    let source = "<ul>\n  <li sb-for=\"x in xs\"><b>{{ x }}</b></li>\n</ul><template sb-if=\"1\"><i></i></template>";
    let template = Engine::new().compile_html_with(source, &options).expect("compile");
    let out = template.render_value(&context! { xs: [1, 2] }).expect("render");
    assert_eq!(
        out,
        "<ul data-sb-n=\"0\">\n  <li data-sb-n=\"1\"><b data-sb-n=\"2\">1</b></li>\n  <li data-sb-n=\"1\"><b data-sb-n=\"2\">2</b></li>\n</ul><i data-sb-n=\"4\"></i>"
    );
    let nodes = template.html_nodes();
    assert_eq!(nodes.len(), 5);
    assert_eq!((&*nodes[1].tag, nodes[1].position.line, nodes[1].position.column), ("li", 1, 2));
    assert_eq!(&*nodes[3].tag, "template");
    assert!(
        Template::parse_html(source)
            .expect("compile")
            .render_value(&context! { xs: [1] })
            .expect("render")
            .find("data-sb-n")
            .is_none()
    );
}

#[test]
fn analysis_sees_html_expressions() {
    let template =
        Template::parse_html(r#"<p sb-for="x in items" title="{{ user.name }}">{{ x.price }}</p>"#).expect("compile");
    let analysis = format!("{:?}", template.analyze());
    for name in ["items", "user"] {
        assert!(analysis.contains(name), "{name} missing from {analysis}");
    }
}
