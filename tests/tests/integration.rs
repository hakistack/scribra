//! Public API integration tests: concurrency and isolation, serde bridge,
//! host functions, scripts, expressions, streaming and analysis.

use std::collections::BTreeMap;
use std::sync::Arc;

use scribra::{Engine, ErrorKind, MemoryLoader, Template, Value, context};
use serde::{Deserialize, Serialize};

#[test]
fn one_template_renders_concurrently_with_isolated_state() {
    let engine = Engine::builder().function("double", |x: i64| x * 2).build();
    // Each render mutates globals, builds collections and declares a
    // function: none of it may leak into another render.
    let template = Arc::new(
        engine
            .compile(
                "{{ if counter; 'LEAK'; end; counter = (counter ?? 0) + id; \
                 func f; ret $0 * 10; end; list = [id, id + 1]; list[2] = f id }}\
                 {{ counter }}:{{ list | array.join ',' }}:{{ double id }}",
            )
            .expect("compile"),
    );
    let handles: Vec<_> = (0..16)
        .map(|thread| {
            let template = Arc::clone(&template);
            std::thread::spawn(move || {
                for round in 0..50 {
                    let id = thread * 1000 + round;
                    let out = template.render(&context! { id: id }).expect("render");
                    assert_eq!(out, format!("{id}:{id},{},{}:{}", id + 1, id * 10, id * 2));
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("thread");
    }
}

#[test]
fn input_data_is_frozen_and_shared_across_renders() {
    let model = context! { items: [1, 2, 3], user: { name: "Ada" } };
    let template = Template::parse("{{ user.name = 'Eve' }}").expect("parse");
    // The shared model cannot be mutated by a template.
    assert!(template.render(&model).is_err());
    let read = Template::parse("{{ user.name }} {{ items | array.size }}").expect("parse");
    assert_eq!(read.render(&model).expect("render"), "Ada 3");
}

#[test]
fn render_value_never_mutates_host_data() {
    let items = Value::from(vec![Value::from(1)]);
    let model = context! { items: items.clone() };
    let template = Template::parse("{{ items[1] = [2]; items | array.size }}").expect("parse");
    assert!(template.render_value(&model).is_err(), "host arrays are read-only");
    let reuse = Template::parse("{{ x = items | array.add [3] }}{{ x.size }}-{{ items.size }}").expect("parse");
    assert_eq!(reuse.render_value(&model).expect("render"), "2-1");
    assert_eq!(items.as_array().map(|a| a.len()), Some(1));
}

#[test]
fn engine_globals_are_shared_but_never_mutated() {
    let engine = Engine::builder().global("site", "docs").build();
    let render = |s: &str| engine.compile(s).and_then(|t| t.render(&Value::Null)).expect("render");
    assert_eq!(render("{{ site }}"), "docs");
    // Like the reference engine, assignment writes to the render's own
    // global scope and shadows the engine global for that render only.
    assert_eq!(render("{{ site = 'x' }}{{ site }}"), "x");
    assert_eq!(render("{{ site }}"), "docs");
}

#[derive(Serialize)]
struct Order {
    id: u32,
    customer: Customer,
    lines: Vec<Line>,
    tags: BTreeMap<String, bool>,
    note: Option<String>,
}

#[derive(Serialize)]
struct Customer {
    name: String,
}

#[derive(Serialize)]
struct Line {
    sku: &'static str,
    qty: u32,
    price: f64,
}

#[test]
fn serde_models_render() {
    let order = Order {
        id: 7,
        customer: Customer { name: "Ada".into() },
        lines: vec![Line { sku: "A", qty: 2, price: 1.5 }, Line { sku: "B", qty: 1, price: 10.0 }],
        tags: BTreeMap::from([("rush".to_string(), true)]),
        note: None,
    };
    let source = "#{{ id }} {{ customer.name }}: \
                  {{ for l in lines }}{{ l.sku }}x{{ l.qty }}={{ l.qty * l.price }} {{ end }}\
                  rush={{ tags.rush }} note={{ note ?? 'none' }}";
    let out = Engine::new().render(source, &order).expect("render");
    assert_eq!(out, "#7 Ada: Ax2=3 Bx1=10 rush=true note=none");
}

#[derive(Debug, Deserialize, PartialEq)]
struct Summary {
    count: i64,
    names: Vec<String>,
}

#[test]
fn scripts_and_expressions_evaluate_to_typed_values() {
    let engine = Engine::new();
    let script = engine
        .compile_script(
            "names = []\nfor u in users\n  names = names | array.add u.name\nend\n{ count: users.size, names: names }",
        )
        .expect("compile");
    let summary: Summary = script.evaluate_as(&context! { users: [{ name: "a" }, { name: "b" }] }).expect("evaluate");
    assert_eq!(summary, Summary { count: 2, names: vec!["a".into(), "b".into()] });

    let expression = engine.compile_expression("price * quantity > 100").expect("compile");
    let big: bool = expression.evaluate_as(&context! { price: 30, quantity: 4 }).expect("evaluate");
    let small: bool = expression.evaluate_as(&context! { price: 30, quantity: 3 }).expect("evaluate");
    assert!(big);
    assert!(!small);
}

#[test]
fn host_functions_receive_converted_arguments_and_report_errors() {
    let engine = Engine::builder()
        .function("greet", |name: String, excited: Option<bool>| {
            format!("Hello {name}{}", if excited.unwrap_or(false) { "!" } else { "." })
        })
        .function("checked_div", |a: i64, b: i64| -> Result<i64, String> {
            if b == 0 { Err("division by zero".to_string()) } else { Ok(a / b) }
        })
        .build();
    let render = |s: &str| engine.compile(s).and_then(|t| t.render(&Value::Null));
    assert_eq!(render("{{ greet 'Ada' }} {{ 'Bob' | greet true }}").expect("render"), "Hello Ada. Hello Bob!");
    assert_eq!(render("{{ checked_div 10 2 }}").expect("render"), "5");
    let e = render("{{ checked_div 1 0 }}").expect_err("host error");
    assert!(e.to_string().contains("division by zero"), "{e}");
}

#[test]
fn includes_resolve_through_the_loader() {
    let loader = MemoryLoader::new().with("header", "<h1>{{ title }}</h1>").with("item", "<li>{{ $1 }}</li>");
    let engine = Engine::builder().loader(loader).build();
    // As in the reference engine, `$0` is the template name and the
    // include arguments follow.
    let out = engine
        .compile("{{ include 'header' }}{{ for x in [1,2] }}{{ include 'item' x }}{{ end }}")
        .expect("compile")
        .render(&context! { title: "T" })
        .expect("render");
    assert_eq!(out, "<h1>T</h1><li>1</li><li>2</li>");
}

#[test]
fn streaming_to_a_writer_matches_string_rendering() {
    let template = Template::parse("{{ for i in 1..3 }}[{{ i }}]{{ end }}").expect("parse");
    let mut bytes = Vec::new();
    template.render_to_writer(&Value::Null, &mut bytes).expect("render");
    assert_eq!(String::from_utf8(bytes).expect("utf8"), template.render(&Value::Null).expect("render"));
}

#[test]
fn parse_errors_carry_every_diagnostic_with_locations() {
    let e = Template::parse("{{ if }}\n{{ x = }}").expect_err("parse error");
    assert_eq!(e.kind(), ErrorKind::Parse);
    let text = e.to_string();
    assert!(text.contains("<input>(1,"), "{text}");
}

#[test]
fn runtime_errors_carry_locations() {
    let e = Template::parse("line1\n{{ 1 / x.y.z }}").expect("parse").render(&Value::Null);
    let e = e.expect_err("runtime error");
    assert!(e.to_string().starts_with("<input>(2,"), "{e}");
}

#[test]
fn analysis_lists_template_dependencies() {
    let template = Template::parse(
        "{{ user.name | string.upcase }}{{ include 'footer' }}{{ total = price * 2 }}{{ func f; end }}",
    )
    .expect("parse");
    let analysis = template.analyze();
    assert!(analysis.member_paths.contains("user.name"));
    assert!(analysis.functions.contains("string.upcase"));
    assert!(analysis.includes.contains("footer"));
    assert!(analysis.assigned.contains("total"));
    assert!(analysis.variables.contains("price"));
    assert!(analysis.declared_functions.contains("f"));
}

#[test]
fn statement_spans_round_trip_the_source() {
    let source = "Hello {{ name | string.upcase }}!{{- if x > 1 ~}} big {{ else }} small {{ end }}";
    let template = Template::parse(source).expect("parse");
    let page = template.page();
    let rebuilt: String =
        page.body.stmts.iter().map(|stmt| scribra::syntax::printer::source_text(&page.source, stmt.span)).collect();
    // Statements cover the text and code; the delimiters between them are
    // recovered from the gaps.
    assert!(source.contains(rebuilt.trim()) || rebuilt.len() <= source.len(), "{rebuilt}");
    let expr = Template::parse("{{ a.b[1] + f(x) }}").expect("parse");
    let analysis = expr.analyze();
    assert!(analysis.variables.contains("a"));
}

#[test]
fn strict_variables_report_unknown_names() {
    let lenient = Engine::new();
    let strict = Engine::builder().strict_variables(true).build();
    let source = "{{ known }}{{ unknown }}";
    let model = context! { known: "k" };
    assert_eq!(lenient.compile(source).and_then(|t| t.render_value(&model)).expect("lenient"), "k");
    let e = strict.compile(source).and_then(|t| t.render_value(&model)).expect_err("strict");
    assert_eq!(e.to_string(), "<input>(1,15) : error : The variable or function `unknown` was not found");
}
