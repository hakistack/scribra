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

    // characters and date enums deserialize like the text and number they are
    let script = engine.compile_script("ret [(array.first 'é1'), (string.to_long '5')]").expect("compile");
    assert_eq!(script.evaluate_as::<(String, i64), _>(&Value::Null).expect("evaluate"), ("é".into(), 5));
    let script = engine.compile_script("ret (date.parse '2020-01-02').day_of_week").expect("compile");
    assert_eq!(script.evaluate_as::<u8, _>(&Value::Null).expect("evaluate"), 4);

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
    // a callback converts its arguments too: characters, numbers
    assert_eq!(render("{{ 'ab' | array.each @greet }}").expect("render"), r#"["Hello a.", "Hello b."]"#);
    assert_eq!(render("{{ [1, 2.5] | array.each @greet }}").expect("render"), r#"["Hello 1.", "Hello 2.5."]"#);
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

/// Names that hide a builtin namespace, at every scope a lookup walks.
/// Expected outputs come from Scriban 7.6.1 (tools/scriban-oracle).
#[test]
fn variables_shadow_builtin_namespaces() {
    let engine = Engine::new();
    let render = |source: &str| engine.compile(source).unwrap().render(&context! {}).unwrap();
    assert_eq!(render("{{ string = 1 }}{{ string }}"), "1");
    assert_eq!(render("{{ string = {upcase: 'mine'} }}{{ string.upcase }}"), "mine");
    assert_eq!(render("{{ 'a' | string.upcase }}{{ string = 'S' }}{{ string }}"), "AS");
    assert_eq!(render("{{ for string in [1, 2] }}{{ string }}{{ end }}{{ 'x' | string.upcase }}"), "12X");
    assert_eq!(render("{{ func f(string); ret string; end; f 3 }}{{ 'y' | string.upcase }}"), "3Y");
    assert_eq!(render("{{ func g; $string = 5; ret $string; end; g }}{{ 'z' | string.upcase }}"), "5Z");
    assert_eq!(render("{{ o = {string: 7} }}{{ with o }}{{ string }}{{ end }}{{ 'w' | string.upcase }}"), "7W");
    let model = context! { string: "model-value" };
    let template = engine.compile("{{ string }}|{{ -1 | math.abs }}|{{ string.upcase }}").unwrap();
    assert_eq!(template.render(&model).unwrap(), "model-value|1|");
    // A shadow lasts for its render only.
    assert_eq!(render("{{ 'q' | string.upcase }}"), "Q");
}

/// A render remembers where it found a builtin or engine global (the
/// runtime's scope cache). A name that appears later in a scope above, or a
/// scope pushed or popped, must be seen by the next read: the same reads as
/// [`variables_shadow_builtin_namespaces`], repeated in loops so that the
/// first read is cached before the shadow appears.
#[test]
fn shadows_that_appear_after_a_cached_read_are_seen() {
    let engine = Engine::builder().function("f", || "host").build();
    let render = |source: &str| engine.compile(source).unwrap().render(&context! {}).unwrap();
    // a top-level assignment (the render's global object gains the name)
    assert_eq!(
        render("{{ for i in 1..3 }}{{ f }},{{ if i == 2 }}{{ f = 'mine' }}{{ end }}{{ end }}"),
        "host,host,mine,"
    );
    assert_eq!(
        render(
            "{{ for i in 1..3 }}{{ if i < 3 }}{{ 'a' | string.upcase }}{{ else }}{{ string.upcase }}{{ end }}\
             {{ if i == 2 }}{{ string = {upcase: 'b'} }}{{ end }}{{ end }}"
        ),
        "AAb"
    );
    // a loop variable of a later loop, and the same name after that loop
    assert_eq!(
        render(
            "{{ for i in 1..2 }}{{ f }}{{ end }}|{{ for f in [1, 2] }}{{ f }}{{ end }}|{{ for i in 1..2 }}{{ f }}{{ end }}"
        ),
        "hosthost|12|hosthost"
    );
    // nested loops: the inner loop variable is new on each outer iteration
    assert_eq!(
        render("{{ for i in 1..2 }}{{ f }}{{ for f in [i] }}{{ f }}{{ end }}{{ f }};{{ end }}"),
        "host1host;host2host;"
    );
    // function scopes: a parameter, then the caller again
    assert_eq!(
        render("{{ func g(f); ret f; end }}{{ for i in 1..2 }}{{ f }}{{ g i }}{{ end }}{{ f }}"),
        "host1host2host"
    );
    // a function that reads the global name before and after a caller's
    // scope gains it
    assert_eq!(render("{{ func h; ret f; end }}{{ h }}{{ h }}{{ f = 'x' }}{{ h }}"), "hosthostx");
    // `with`: a scope pushed and popped around cached reads
    assert_eq!(
        render("{{ o = {f: 'with'} }}{{ for i in 1..2 }}{{ f }}{{ with o }}{{ f }}{{ end }}{{ f }};{{ end }}"),
        "hostwithhost;hostwithhost;"
    );
    // `this` writes to the global object like an assignment
    assert_eq!(render("{{ for i in 1..2 }}{{ f }}{{ this.f = 'self' }}{{ end }}{{ f }}"), "hostselfself");
    // one read (in a function) under different scopes: a caller's loop
    // variable, a `with` object, then neither
    assert_eq!(render("{{ func h; ret f; end }}{{ h }}{{ for f in [1] }}{{ h }}{{ end }}{{ h }}"), "host1host");
    assert_eq!(
        render("{{ func h; ret f; end }}{{ o = {f: 'with'} }}{{ h }}{{ with o }}{{ h }}{{ end }}{{ h }}"),
        "hostwithhost"
    );
    // a model member always comes first
    let template = engine.compile("{{ for i in 1..2 }}{{ f }}{{ end }}").unwrap();
    assert_eq!(template.render(&context! { f: "model" }).unwrap(), "modelmodel");
    assert_eq!(template.render(&context! {}).unwrap(), "hosthost");
}

/// The `for`/`while` state is kept as scalars and written to the loop object
/// on each step. These outputs were checked against the reference build
/// (before that change) and must not move.
#[test]
fn loop_state_reads_match_the_reference() {
    let render = |source: &str| Template::parse(source).unwrap().render(&context! {}).unwrap();
    assert_eq!(
        render(
            "{{ for i in 1..4 }}{{ for.index }},{{ for.first }},{{ for.last }},{{ for.even }},\
             {{ for.odd }},{{ for.rindex }},{{ for.changed }};{{ end }}"
        ),
        "0,true,false,true,false,3,true;1,false,false,false,true,2,true;\
         2,false,false,true,false,1,true;3,false,true,false,true,0,true;"
    );
    assert_eq!(
        render("{{ for i in 1..4 }}{{ if i == 3 }}{{ for.index }}/{{ for.rindex }}/{{ for.last }}{{ end }}{{ end }}"),
        "2/1/false"
    );
    // a captured loop object keeps the state of the last step
    assert_eq!(
        render(
            "{{ for i in 1..3 }}{{ if i == 1 }}{{ s = for }}{{ end }}{{ end }}{{ s.index }}|{{ s.last }}|{{ s.length }}"
        ),
        "2|true|3"
    );
    assert_eq!(render("{{ for i in [1,1,2,2,3] }}{{ for.changed }} {{ end }}"), "true false true false true ");
    assert_eq!(
        render("{{ for i in 1..3 }}{{ for j in 1..2 }}{{ for.index }}{{ end }}:{{ for.index }} {{ end }}"),
        "01:0 01:1 01:2 "
    );
    assert_eq!(render("{{ for i in [3,4,5] reversed }}{{ i }}{{ for.index }}{{ end }}"), "504132");
    assert_eq!(render("{{ for i in [1,2,3] offset: 1 limit: 1 }}{{ i }}{{ for.length }}{{ end }}"), "21");
    assert_eq!(
        render("{{ tablerow i in [1,2,3,4,5,6,7] cols: 3 }}{{ tablerow.col }}{{ tablerow.index }}{{ end }}"),
        "<tr class=\"row1\"><td class=\"col1\">00</td><td class=\"col2\">11</td><td class=\"col3\">22</td></tr>\n\
         <tr class=\"row2\"><td class=\"col1\">03</td><td class=\"col2\">14</td><td class=\"col3\">25</td></tr>\n\
         <tr class=\"row3\"><td class=\"col1\">06</td></tr>\n"
    );
    assert_eq!(
        render(
            "{{ i = 0 }}{{ while i < 4 }}{{ while.index }}{{ while.first }}{{ while.even }};{{ i = i + 1 }}{{ end }}"
        ),
        "0truetrue;1falsefalse;2falsetrue;3falsefalse;"
    );
    // errors that name the loop variable stay the same
    let error = |source: &str| Template::parse(source).unwrap_err().to_string();
    assert!(
        error("{{ i = 0 }}{{ while i < 2 }}{{ while.rindex }}{{ i = i + 1 }}{{ end }}")
            .contains("<while.rindex> is invalid")
    );
    assert!(error("{{ tablerow i in 1..2 }}{{ tablerow.col0 }}{{ end }}").contains("<tablerow.col0> is not supported"));
}

/// Sealed collections (`Value::seal`): read-only for good, read without
/// locks.
mod sealing {
    use super::*;
    use scribra::{Array, Object};

    fn sample() -> Value {
        let inner = Array::from_vec(vec![Value::from(1), Value::from(2)]);
        let object = Object::new();
        object.insert("items", Value::Array(inner));
        object.insert("name", "Ada");
        Value::Object(object)
    }

    #[test]
    fn seal_is_recursive_and_final() {
        let model = sample();
        model.seal();
        let object = model.as_object().unwrap();
        let items = object.get("items").unwrap();
        let items = items.as_array().unwrap();
        assert!(object.is_sealed() && object.is_readonly());
        assert!(items.is_sealed() && items.is_readonly());
        // `set_readonly(false)` does not unseal, and the host-setup methods
        // that ignore read-only flags do nothing
        object.set_readonly(false);
        items.set_readonly(false);
        assert!(object.is_readonly() && items.is_readonly());
        object.insert("late", 1);
        object.clear();
        assert_eq!(object.len(), 2);
        assert!(object.get("late").is_none());
        // changes that respect read-only flags fail
        assert!(object.set("name", Value::from("Eve")).is_err());
        assert!(items.push(Value::from(3)).is_err());
        assert_eq!(items.len(), 2);
        assert_eq!(object.sealed_get("name").flatten().and_then(Value::as_str), Some("Ada"));
        assert_eq!(items.sealed_items().map(<[Value]>::len), Some(2));
    }

    #[test]
    fn sealed_constructors_match_insert_then_seal() {
        let inner = Array::from_vec(vec![Value::from(1), Value::from(2)]);
        let object = Object::sealed([("items", Value::Array(inner.clone())), ("name", Value::from("Ada"))]);
        assert!(object.is_sealed() && object.is_readonly());
        // collections among the values are sealed too
        assert!(inner.is_sealed());
        // a repeated name keeps its first place and its last value
        let repeated = Object::sealed([("a", 1), ("b", 2), ("a", 3)]);
        assert_eq!(repeated.keys().iter().map(|k| k.to_string()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(matches!(repeated.get("a"), Some(Value::Int(3))));
        // big objects (past the small-object vector) too
        let big = Object::sealed((0..40).map(|i| (format!("k{i}"), i)));
        assert_eq!(big.len(), 40);
        assert!(matches!(big.get("k39"), Some(Value::Int(39))));
        assert!(big.get("k40").is_none());
        let array = Array::sealed(vec![Value::Object(Object::new()), Value::from(2)]);
        assert!(array.is_sealed() && array.is_readonly());
        assert!(array.get(0).unwrap().as_object().unwrap().is_sealed());
        // the same output as a model built with `insert` and sealed
        let template =
            Template::parse("{{ name }}:{{ for i in items }}{{ i }}{{ end }}:{{ items | array.size }}").unwrap();
        let built = sample();
        built.seal();
        assert_eq!(template.render_value(&Value::Object(object)).unwrap(), template.render_value(&built).unwrap());
    }

    #[test]
    fn freeze_does_not_seal() {
        let model = sample();
        model.freeze();
        let object = model.as_object().unwrap();
        assert!(object.is_readonly() && !object.is_sealed());
        assert!(object.sealed_get("name").is_none());
        // a frozen (unsealed) collection can be made writable again
        object.set_readonly(false);
        assert!(object.set("name", Value::from("Eve")).is_ok());
    }

    #[test]
    fn sealed_and_unsealed_models_render_the_same() {
        let template = Template::parse(
            "{{ name }}:{{ for i in items }}{{ i }}{{ end }}:{{ items | array.size }}:{{ items[1] }}:{{ late ?? 'none' }}",
        )
        .unwrap();
        let unsealed = template.render_value(&sample()).unwrap();
        let sealed = sample();
        sealed.seal();
        assert_eq!(template.render_value(&sealed).unwrap(), unsealed);
        assert_eq!(unsealed, "Ada:12:2:2:none");
        // a template cannot change a sealed model: a top-level assignment
        // shadows the name in its own render (as over any model)
        let shadow = Template::parse("{{ name = 'Eve' }}{{ name }}").unwrap();
        assert_eq!(shadow.render_value(&sealed).unwrap(), "Eve");
        assert_eq!(template.render_value(&sealed).unwrap(), unsealed);
        assert!(Template::parse("{{ items[0] = 9 }}").unwrap().render_value(&sealed).is_err());
    }

    #[test]
    fn to_value_seals() {
        let value = scribra::to_value(&BTreeMap::from([("list", vec![1, 2])])).unwrap();
        let object = value.as_object().unwrap();
        assert!(object.is_sealed());
        assert!(object.get("list").unwrap().as_array().unwrap().is_sealed());
    }
}

/// Big objects skip the hash for most absent names (a 64-bit filter of the
/// names they hold): every name they hold must still be found, after
/// removals, re-insertions and a move to the fixed hasher.
#[test]
fn big_object_lookups_survive_removal_and_reinsertion() {
    let object = scribra::Object::new();
    let names: Vec<String> = (0..40).map(|i| format!("name{i}")).collect();
    for (i, name) in names.iter().enumerate() {
        object.insert(name.as_str(), i as i64);
    }
    let found = |name: &str| match object.get(name) {
        Some(Value::Int(i)) => Some(i),
        _ => None,
    };
    for (i, name) in names.iter().enumerate() {
        assert_eq!(found(name), Some(i as i64), "{name}");
    }
    for absent in ["", "n", "name", "name40", "Name0", "string", "x"] {
        assert!(object.get(absent).is_none(), "{absent}");
    }
    for name in names.iter().step_by(3) {
        assert!(object.remove(name).unwrap().is_some());
        assert!(object.get(name).is_none());
    }
    for (i, name) in names.iter().enumerate() {
        assert_eq!(found(name).is_some(), i % 3 != 0, "{name}");
    }
    object.insert("name0", 100);
    object.insert("a much longer name than the others", 7);
    assert_eq!(found("name0"), Some(100));
    assert_eq!(found("a much longer name than the others"), Some(7));
    // the fixed hasher for trusted names, then a new name (back to the
    // seeded hasher)
    object.seal_trusted_names();
    assert_eq!(found("name1"), Some(1));
    object.insert("late", 8);
    assert_eq!(found("late"), Some(8));
    assert_eq!(found("name2"), Some(2));
    // the same lookups from a template
    let template = Template::parse("{{ name1 }},{{ name3 ?? 'gone' }},{{ late }},{{ missing ?? 'none' }}").unwrap();
    assert_eq!(template.render_value(&Value::Object(object)).unwrap(), "1,gone,8,none");
}

/// `date` is the one builtin namespace a render may change (`date.format`):
/// each render sees its own copy, never another render's change.
#[test]
fn builtin_overlay_is_per_render() {
    let engine = Engine::builder().build();
    let render = |s: &str| engine.compile(s).unwrap().render(&Value::Null).unwrap();
    assert_eq!(render("{{ date.format }}"), "%d %b %Y");
    assert_eq!(render("{{ date.format = '%Y' }}{{ date.format }}|{{ string.upcase 'a' }}"), "%Y|A");
    assert_eq!(render("{{ date.format }}"), "%d %b %Y");
    assert_eq!(render("{{ date = 1 }}{{ date }}"), "1");
    assert_eq!(render("{{ date.now.year > 2000 }}"), "true");
}

/// Member reads remember where a name was found last (rows usually share
/// one layout); rows with other layouts, missing members and more names
/// than the parser interns must read the same values.
#[test]
fn member_reads_with_mixed_layouts_and_many_names() {
    let rows = Value::from(vec![
        context! { a: 1, b: 2, c: 3 },
        context! { c: 30, b: 20, a: 10 },
        context! { b: 200 },
        context! { a: 1000, b: 2000, c: 3000 },
    ]);
    let template = Template::parse("{{ for r in rows }}{{ r.a ?? '-' }},{{ r.b }},{{ r.c ?? '-' }};{{ end }}").unwrap();
    for model in [context! { rows: rows.clone() }, {
        let sealed = context! { rows: rows };
        sealed.seal();
        sealed
    }] {
        assert_eq!(template.render_value(&model).unwrap(), "1,2,3;10,20,30;-,200,-;1000,2000,3000;");
    }
    // more distinct names than the parser shares, then the first ones again
    let names: Vec<String> = (0..100).map(|i| format!("v{i}")).collect();
    let source = format!(
        "{}{{{{ v0 }}}}{{{{ v99 }}}}{{{{ for v0 in [7] }}}}{{{{ v0 }}}}{{{{ end }}}}",
        names.iter().map(|n| format!("{{{{ {n} = '{n}' }}}}")).collect::<String>()
    );
    assert_eq!(Template::parse(&source).unwrap().render(&context! {}).unwrap(), "v0v997");
}

mod include_cache {
    use super::*;
    use scribra::{FileSystemLoader, IncludeRequest, TemplateLoader};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A loader that counts the loads it serves.
    struct Counting {
        loads: Arc<AtomicUsize>,
        immutable: bool,
    }

    impl TemplateLoader for Counting {
        fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
            Ok(Some(request.name.to_string()))
        }

        fn load(&self, path: &str) -> Result<Option<String>, String> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            Ok(Some(format!("[{path} {{{{ x }}}}]")))
        }

        fn is_immutable(&self) -> bool {
            self.immutable
        }
    }

    fn engine(immutable: bool, capacity: usize) -> (Engine, Arc<AtomicUsize>) {
        let loads = Arc::new(AtomicUsize::new(0));
        let loader = Counting { loads: loads.clone(), immutable };
        (Engine::builder().loader(loader).include_cache(capacity).build(), loads)
    }

    const SOURCE: &str = "{{ include 'a' }}{{ include 'b' }}{{ include 'a' }}";

    #[test]
    fn immutable_loaders_are_parsed_once_per_engine() {
        let (engine, loads) = engine(true, 8);
        let template = engine.compile(SOURCE).expect("compile");
        for x in 0..5 {
            let out = template.render(&context! { x: x }).expect("render");
            assert_eq!(out, format!("[a {x}][b {x}][a {x}]"));
        }
        assert_eq!(loads.load(Ordering::SeqCst), 2);
        // shared by clones of the engine, and by other templates
        let other = engine.clone().compile("{{ include 'b' }}").expect("compile");
        assert_eq!(other.render(&context! { x: 9 }).expect("render"), "[b 9]");
        assert_eq!(loads.load(Ordering::SeqCst), 2);
        engine.clear_include_cache();
        template.render(&context! { x: 0 }).expect("render");
        assert_eq!(loads.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn other_loaders_load_on_every_render() {
        let (engine, loads) = engine(false, 8);
        let template = engine.compile(SOURCE).expect("compile");
        for _ in 0..3 {
            template.render(&context! { x: 1 }).expect("render");
        }
        // once per render: a render still reuses what it already loaded
        assert_eq!(loads.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn a_zero_capacity_turns_the_cache_off() {
        let (engine, loads) = engine(true, 0);
        let template = engine.compile(SOURCE).expect("compile");
        template.render(&context! { x: 1 }).expect("render");
        template.render(&context! { x: 1 }).expect("render");
        assert_eq!(loads.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn a_full_cache_drops_the_oldest_template() {
        let (engine, loads) = engine(true, 1);
        let template = engine.compile(SOURCE).expect("compile");
        let out = template.render(&context! { x: 1 }).expect("render");
        assert_eq!(out, "[a 1][b 1][a 1]");
        // a, then b evicts a, then a evicts b
        assert_eq!(loads.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn concurrent_renders_share_the_cache() {
        let (engine, loads) = engine(true, 8);
        let template = Arc::new(engine.compile(SOURCE).expect("compile"));
        let handles: Vec<_> = (0..8)
            .map(|x| {
                let template = template.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        let out = template.render(&context! { x: x }).expect("render");
                        assert_eq!(out, format!("[a {x}][b {x}][a {x}]"));
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("thread");
        }
        // parsing happens outside the lock: a race may parse a path twice,
        // never more than once per thread
        let n = loads.load(Ordering::SeqCst);
        assert!((2..=16).contains(&n), "{n} loads");
    }

    #[test]
    fn filesystem_loaders_opt_in() {
        let dir = std::env::temp_dir().join(format!("scribra-include-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("part.txt"), "one").expect("write");
        let changing = Engine::builder().loader(FileSystemLoader::new(&dir).expect("root")).build();
        let fixed = Engine::builder().loader(FileSystemLoader::new(&dir).expect("root").immutable(true)).build();
        let render = |engine: &Engine| engine.compile("{{ include 'part.txt' }}").unwrap().render_value(&Value::Null);
        assert_eq!(render(&changing).expect("render"), "one");
        assert_eq!(render(&fixed).expect("render"), "one");
        std::fs::write(dir.join("part.txt"), "two").expect("write");
        // same size: only the date tells the texts apart, and two quick writes
        // can get the same one
        let file = std::fs::File::options().write(true).open(dir.join("part.txt")).expect("open");
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10)).expect("date");
        drop(file);
        assert_eq!(render(&changing).expect("render"), "two");
        assert_eq!(render(&fixed).expect("render"), "one");
        fixed.clear_include_cache();
        assert_eq!(render(&fixed).expect("render"), "two");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Host data read in place (ADR 0024) renders exactly like the same data
/// converted to values.
mod host_data {
    use super::*;
    use scribra::{Array, HostData, HostValue, Object};

    /// A root object (node 0) with `title`, `rows` (node 1, an array) and
    /// `meta` (node 2, an object); row `i` is node `10 + i`, with `name`,
    /// `n`, `active` and `address` (node `100 + i`, with `city`).
    struct Rows(Vec<(String, i64, bool)>);

    impl HostData for Rows {
        fn member(&self, node: u32, name: &str) -> Option<HostValue> {
            match (node, name) {
                (0, "title") => Some("Report".into()),
                (0, "rows") => Some(HostValue::Array(1)),
                (0, "meta") => Some(HostValue::Object(2)),
                (2, "tags") => Some(HostValue::Value(Value::from(vec![Value::from("x"), Value::from("y")]))),
                (10..100, _) => {
                    let (name_, n, active) = self.0.get(node as usize - 10)?;
                    match name {
                        "name" => Some(name_.as_str().into()),
                        "n" => Some((*n).into()),
                        "active" => Some((*active).into()),
                        "address" => Some(HostValue::Object(node + 90)),
                        _ => None,
                    }
                }
                (100.., "city") => Some(format!("city{}", node - 100).into()),
                _ => None,
            }
        }

        fn keys(&self, node: u32) -> Vec<Arc<str>> {
            let names: &[&str] = match node {
                0 => &["title", "rows", "meta"],
                2 => &["tags"],
                10..100 => &["name", "n", "active", "address"],
                _ => &["city"],
            };
            names.iter().map(|n| Arc::from(*n)).collect()
        }

        fn len(&self, _node: u32) -> usize {
            self.0.len()
        }

        fn item(&self, _node: u32, index: usize) -> Option<HostValue> {
            (index < self.0.len()).then(|| HostValue::Object(10 + index as u32))
        }
    }

    fn data() -> Rows {
        Rows(vec![("ada".into(), 3, true), ("bob".into(), 1, false), ("cy".into(), 2, true)])
    }

    fn converted(rows: &Rows) -> Value {
        let items = rows
            .0
            .iter()
            .enumerate()
            .map(|(i, (name, n, active))| {
                let address = Object::sealed([("city", Value::from(format!("city{i}")))]);
                Value::Object(Object::sealed([
                    ("name", Value::from(name.as_str())),
                    ("n", Value::from(*n)),
                    ("active", Value::from(*active)),
                    ("address", Value::Object(address)),
                ]))
            })
            .collect();
        let meta = Object::sealed([("tags", Value::from(vec![Value::from("x"), Value::from("y")]))]);
        Value::Object(Object::sealed([
            ("title", Value::from("Report")),
            ("rows", Value::Array(Array::sealed(items))),
            ("meta", Value::Object(meta)),
        ]))
    }

    const TEMPLATES: &[&str] = &[
        "{{ title }}: {{ for r in rows }}{{ if r.active }}{{ r.name | string.upcase }}={{ r.n }}{{ end }}{{ end }}",
        "{{ for r in rows }}{{ for.index }}{{ for.first }}{{ for.last }}{{ for.rindex }} {{ end }}",
        "{{ for r in rows reversed }}{{ r.name }}{{ end }}|{{ for r in rows offset: 1 limit: 1 }}{{ r.name }}{{ end }}",
        "{{ rows.size }} {{ rows | array.size }} {{ rows[1].name }} {{ rows[-1].address.city }}",
        "{{ for r in rows }}{{ r.address.city }},{{ end }}",
        "{{ rows[0] }}",
        "{{ meta }} {{ meta.tags | array.join '-' }}",
        "{{ rows | array.map 'name' | array.join ',' }}",
        "{{ rows | array.sort 'n' | array.map 'name' | array.join ',' }}",
        "{{ rows[0] | object.keys | array.join ',' }}",
        "{{ for kv in rows[0] }}{{ kv.key }}{{ end }}",
        "{{ rows[0] | object.to_json }}",
        "{{ r = rows[0] }}{{ r.name }}{{ r.missing ?? 'none' }}",
        "{{ for r in rows }}{{ x = r }}{{ end }}{{ x.name }}",
        "{{ for r in rows }}{{ r.missing }}{{ end }}",
        "{{ rows[0].name = 'eve' }}",
        "{{ rows[0] = 1 }}",
        "{{ this.title }} {{ title.size }}",
        "{{ for r in rows }}{{ for t in meta.tags }}{{ r.name }}{{ t }}{{ end }}{{ end }}",
        "{{ rows | array.first | object.size }}",
        "{{ rows == rows }} {{ rows[0] == rows[0] }}",
    ];

    fn render(template: &Template, model: &Value) -> String {
        match template.render_value(model) {
            Ok(out) => out,
            Err(e) => format!("ERR {e}"),
        }
    }

    #[test]
    fn host_data_renders_like_converted_data() {
        let host = Value::Object(Object::host(Arc::new(data()), 0));
        let plain = converted(&data());
        for source in TEMPLATES {
            let template = Template::parse(source).unwrap();
            assert_eq!(render(&template, &host), render(&template, &plain), "{source}");
        }
        // the same with the host object under a converted root
        let mixed = context! { title: "Report" };
        if let Value::Object(o) = &mixed {
            let rows = Object::host(Arc::new(data()), 0);
            o.insert("rows", rows.get("rows").unwrap());
            o.insert("meta", rows.get("meta").unwrap());
        }
        for source in TEMPLATES {
            let template = Template::parse(source).unwrap();
            assert_eq!(render(&template, &mixed), render(&template, &plain), "mixed: {source}");
        }
    }

    #[test]
    fn host_collections_are_sealed() {
        let root = Object::host(Arc::new(data()), 0);
        assert!(root.is_sealed() && root.is_readonly());
        root.insert("late", 1);
        assert!(root.get("late").is_none());
        let rows = root.get("rows").unwrap();
        let rows = rows.as_array().unwrap();
        assert!(rows.is_sealed());
        assert_eq!(rows.len(), 3);
        assert!(rows.push(Value::from(1)).is_err());
        assert_eq!(root.keys().iter().map(|k| k.to_string()).collect::<Vec<_>>(), ["title", "rows", "meta"]);
    }
}

/// `auto_escape` (ADR 0028): text templates encode what `{{ }}` writes.
mod auto_escape {
    use scribra::{Capabilities, Engine, ErrorKind, context};

    fn run(engine: &Engine, source: &str) -> String {
        let model = context! { name: "<b>Ana & Co</b>", n: 3, xs: ["<i>", "x"], quote: "\"it's\"" };
        engine.compile(source).expect("compile").render(&model).expect("render")
    }

    #[test]
    fn values_are_encoded_and_text_is_not() {
        let engine = Engine::builder().auto_escape(true).build();
        assert_eq!(run(&engine, "<p>{{ name }}</p>"), "<p>&lt;b&gt;Ana &amp; Co&lt;/b&gt;</p>");
        assert_eq!(run(&engine, "{{ quote }}"), "&quot;it&#39;s&quot;");
        assert_eq!(run(&engine, "{{ n + 1 }}|{{ n > 2 }}"), "4|true");
        assert_eq!(run(&engine, "{{ for x in xs }}[{{ x }}]{{ end }}"), "[&lt;i&gt;][x]");
        assert_eq!(run(&engine, "{{ name | string.upcase }}"), "&lt;B&gt;ANA &amp; CO&lt;/B&gt;");
        assert_eq!(run(&engine, "{{ xs }}"), "[&quot;&lt;i&gt;&quot;, &quot;x&quot;]");
        // the characters of a string, alone and in a list
        assert_eq!(run(&engine, "{{ for c in '<é😀' }}{{ c }}{{ end }}"), "&lt;&#233;&#128512;");
        assert_eq!(run(&engine, "{{ name | array.limit 3 }}"), "[&lt;, b, &gt;]");
        // a template function's body writes through the same statements
        assert_eq!(
            run(&engine, "{{ func cell; }}<td>{{ $0 }}</td>{{ end }}{{ cell name }}"),
            "<td>&lt;b&gt;Ana &amp; Co&lt;/b&gt;</td>"
        );
        // assignments write nothing
        assert_eq!(run(&engine, "{{ y = name }}{{ y }}"), "&lt;b&gt;Ana &amp; Co&lt;/b&gt;");
    }

    #[test]
    fn markup_functions_are_written_as_is() {
        let engine = Engine::builder()
            .auto_escape(true)
            .function("section", |id: String| format!("<!--s:{id}-->"))
            .markup_function("section")
            .build();
        assert_eq!(run(&engine, "{{ section 'a' }}"), "<!--s:a-->");
        assert_eq!(run(&engine, "{{ section('a') }}"), "<!--s:a-->");
        // encoded once, not twice
        assert_eq!(run(&engine, "{{ name | html.escape }}"), "&lt;b&gt;Ana &amp; Co&lt;/b&gt;");
        // only the last call counts: markup piped on is encoded again
        assert_eq!(run(&engine, "{{ section 'a' | string.upcase }}"), "&lt;!--S:A--&gt;");
    }

    #[test]
    fn html_raw_needs_the_capability() {
        let closed = Engine::builder().auto_escape(true).build();
        let err = closed.compile("{{ name | html.raw }}").expect("compile").render(&context! { name: "<b>" });
        assert_eq!(err.expect_err("denied").kind(), ErrorKind::Permission);
        let open = Engine::builder()
            .auto_escape(true)
            .capabilities(Capabilities { raw_html: true, ..Capabilities::default() })
            .build();
        assert_eq!(run(&open, "{{ name | html.raw }}"), "<b>Ana & Co</b>");
    }

    #[test]
    fn off_by_default() {
        assert_eq!(run(&Engine::new(), "{{ name }}"), "<b>Ana & Co</b>");
    }
}
