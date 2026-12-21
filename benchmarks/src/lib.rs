//! Shared benchmark workloads for Scribra.
//!
//! Every measurement tool in this crate (the criterion suite in
//! `benches/workloads.rs` and the binaries in `src/bin`) runs the same
//! workloads, built here from deterministic data, so results from different
//! tools and different revisions describe the same work. The `verify`
//! binary prints a hash of every workload's output: two revisions are only
//! compared when their hashes match.
//!
//! The engine keeps every safety budget at its default except the loop
//! limit (`loop_limit: 0`), which would otherwise stop the larger loops.

#![forbid(unsafe_code)]

use scribra::{Engine, Limits, MemoryLoader, Object, Template, Value};
use serde::Serialize;
use std::hint::black_box;
use std::time::{Duration, Instant};

/// How a workload's source is compiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `Engine::compile` (text template).
    Text,
    /// `Engine::compile_html` (HTML frontend).
    Html,
}

/// One benchmark workload: a template, its model and a group name.
#[derive(Debug)]
pub struct Workload {
    /// Group (basic, expression, control, data, real, ...).
    pub group: &'static str,
    /// Name, unique within the group.
    pub name: &'static str,
    /// Template source.
    pub source: String,
    /// Model passed to `render_value`.
    pub model: Value,
    /// Compilation mode.
    pub mode: Mode,
}

impl Workload {
    /// `group/name`.
    pub fn id(&self) -> String {
        format!("{}/{}", self.group, self.name)
    }

    /// Compiles the workload with `engine`.
    pub fn compile(&self, engine: &Engine) -> Template {
        match self.mode {
            Mode::Text => engine.compile(&self.source),
            Mode::Html => engine.compile_html(&self.source),
        }
        .unwrap_or_else(|e| panic!("{}: compile failed: {e}", self.id()))
    }

    /// Compiles and renders once, panicking on any error.
    pub fn render_once(&self, engine: &Engine) -> String {
        let template = self.compile(engine);
        template.render_value(&self.model).unwrap_or_else(|e| panic!("{}: render failed: {e}", self.id()))
    }
}

/// The included partials used by [`engine`], as `(name, source)` pairs.
pub fn includes() -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(11);
    out.push(("header".to_string(), "<header>{{ title }}</header>".to_string()));
    for i in 0..10 {
        out.push((
            format!("part{i}"),
            format!("<section id=\"p{i}\">{{{{ title }}}} {i}: {{{{ user.name }}}}</section>\n"),
        ));
    }
    out
}

/// The engine every workload runs on: default limits except `loop_limit`,
/// an in-memory loader with the included partials, and one host function.
pub fn engine() -> Engine {
    let mut loader = MemoryLoader::new();
    for (name, source) in includes() {
        loader = loader.with(name, source);
    }
    Engine::builder()
        .limits(Limits { loop_limit: 0, ..Limits::default() })
        .loader(loader)
        .function("double", |x: i64| x * 2)
        .build()
}

/// A deterministic pseudo-random sequence (64-bit LCG), so data is the same
/// on every run and every revision.
#[derive(Debug)]
pub struct Lcg(u64);

impl Lcg {
    /// A generator with a fixed seed.
    pub fn new(seed: u64) -> Self {
        Lcg(seed)
    }

    /// The next value.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 11
    }

    /// The next value below `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

const WORDS: &[&str] = &[
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda", "mu", "nu", "xi",
    "omicron", "pi", "rho", "sigma", "tau", "upsilon", "phi", "chi", "psi", "omega", "café", "naïve", "über",
];

#[derive(Serialize)]
struct Product {
    name: String,
    price: f64,
    tags: Vec<String>,
    in_stock: bool,
}

#[derive(Serialize)]
struct User {
    name: String,
    is_admin: bool,
}

#[derive(Serialize)]
struct Page {
    title: String,
    user: User,
    products: Vec<Product>,
}

fn products(n: usize) -> Vec<Product> {
    (0..n)
        .map(|i| Product {
            name: format!("product {i}"),
            price: 10.0 + i as f64 * 1.25,
            tags: vec!["new".into(), format!("tag{}", i % 7)],
            in_stock: i % 3 != 0,
        })
        .collect()
}

/// The model of the typical page: a title, a user and `n` products.
pub fn page_model(n: usize) -> Value {
    to_value(&Page {
        title: "Catalog".into(),
        user: User { name: "Ada".into(), is_admin: false },
        products: products(n),
    })
}

fn to_value<T: Serialize>(value: &T) -> Value {
    scribra::to_value(value).expect("model converts")
}

/// A typical page: layout include, loop, conditions, filters and member
/// access (the same template as `crates/scribra/benches/render.rs`).
pub const TYPICAL_PAGE: &str = r#"{{ include 'header' }}
<h1>{{ title | string.upcase }}</h1>
<p>Welcome {{ user.name }}{{ if user.is_admin }} (admin){{ end }}</p>
<ul>
{{- for product in products }}
  <li class="{{ for.even ? 'even' : 'odd' }}">
    {{ product.name | string.capitalize }}: {{ product.price | math.format '0.00' }}
    {{- if product.in_stock }} in stock{{ else }} sold out{{ end }}
    [{{ product.tags | array.join ', ' }}]
  </li>
{{- end }}
</ul>
{{ products | array.size }} products"#;

const HTML_PAGE: &str = r#"<!DOCTYPE html>
<html>
<head><title>{{ title }}</title></head>
<body>
<h1 sb-text="title">Placeholder</h1>
<p>Welcome {{ user.name }}<span sb-if="user.is_admin"> (admin)</span></p>
<table>
  <tr sb-for="product in products" sb-attr:class="for.even ? 'even' : 'odd'">
    <td>{{ product.name | string.capitalize }}</td>
    <td>{{ product.price | math.format '0.00' }}</td>
    <td sb-if="product.in_stock">in stock</td>
    <td sb-else>sold out</td>
    <td>{{ product.tags | array.join ', ' }}</td>
  </tr>
</table>
</body>
</html>"#;

const EMAIL: &str = r#"Subject: Your order {{ order.id }} has shipped

Hello {{ customer.first_name | string.capitalize }},

{{ if order.items.size == 1 -}}
Your item is on its way.
{{- else -}}
Your {{ order.items.size }} items are on their way.
{{- end }}

{{ for item in order.items -}}
  * {{ item.quantity }} x {{ item.name }} @ {{ item.price | math.format '0.00' }} = {{ item.quantity * item.price | math.format '0.00' }}
{{ end -}}

Subtotal: {{ order.subtotal | math.format '0.00' }}
{{ if order.discount > 0 }}Discount: -{{ order.discount | math.format '0.00' }}
{{ end -}}
Total: {{ order.subtotal - order.discount | math.format '0.00' }}

Shipping to:
  {{ customer.address.street }}
  {{ customer.address.zip }} {{ customer.address.city }}
  {{ customer.address.country | string.upcase }}

{{ if customer.vip }}Thank you for being a VIP customer!{{ else }}Thanks for shopping with us.{{ end }}
"#;

const JSON_TEMPLATE: &str = r#"{
  "count": {{ items.size }},
  "items": [
{{- for item in items }}
    {"id": {{ item.id }}, "name": "{{ item.name | string.escape }}", "price": {{ item.price }}, "active": {{ item.active }}}{{ if !for.last }},{{ end }}
{{- end }}
  ]
}"#;

const REPORT: &str = r#"Sales report
{{ for row in rows -}}
| {{ row.id | string.pad_left 6 }} | {{ row.region | string.pad_right 8 }} | {{ row.product | string.truncate 16 }} | {{ row.units | string.pad_left 5 }} | {{ row.revenue | math.format '0.00' | string.pad_left 12 }} |
{{ end -}}
Total units: {{ rows | array.map 'units' | array.join '+' | string.size }}"#;

const CODEGEN: &str = r#"// Generated code
{{ for type in types -}}
#[derive(Debug, Clone)]
pub struct {{ type.name | string.capitalize }} {
{{- for field in type.fields }}
    pub {{ field.name }}: {{ field.ty }},
{{- end }}
}

impl {{ type.name | string.capitalize }} {
    pub fn new({{ for field in type.fields }}{{ field.name }}: {{ field.ty }}{{ if !for.last }}, {{ end }}{{ end }}) -> Self {
        Self { {{ type.fields | array.map 'name' | array.join ', ' }} }
    }
}

{{ end -}}"#;

fn include_heavy() -> String {
    let mut s = String::from("<main>\n");
    for i in 0..10 {
        s.push_str(&format!("{{{{ include 'part{i}' }}}}"));
    }
    s.push_str("</main>");
    s
}

/// A large template made of `copies` copies of the typical page body
/// (without the include), about 450 bytes each.
pub fn large_template(copies: usize) -> String {
    let body = TYPICAL_PAGE.replacen("{{ include 'header' }}", "", 1);
    let mut s = String::with_capacity(body.len() * copies);
    for _ in 0..copies {
        s.push_str(&body);
        s.push('\n');
    }
    s
}

fn words(n: usize, rng: &mut Lcg) -> Vec<String> {
    (0..n).map(|_| WORDS[rng.below(WORDS.len() as u64) as usize].to_string()).collect()
}

fn email_model() -> Value {
    let items: Vec<Value> = (0..5)
        .map(|i| {
            let o = Object::new();
            o.insert("name", format!("Widget {i}"));
            o.insert("quantity", (i % 3 + 1) as i64);
            o.insert("price", 9.99 + i as f64);
            Value::from(o)
        })
        .collect();
    let address = Object::new();
    address.insert("street", "1 Infinite Loop");
    address.insert("zip", "95014");
    address.insert("city", "Cupertino");
    address.insert("country", "usa");
    let customer = Object::new();
    customer.insert("first_name", "ada");
    customer.insert("vip", true);
    customer.insert("address", Value::from(address));
    let order = Object::new();
    order.insert("id", "A-1042");
    order.insert("items", Value::from(items));
    order.insert("subtotal", 87.45);
    order.insert("discount", 5.0);
    let model = Object::new();
    model.insert("customer", Value::from(customer));
    model.insert("order", Value::from(order));
    Value::from(model)
}

fn rows_model(n: usize) -> Value {
    let mut rng = Lcg::new(7);
    let regions = ["north", "south", "east", "west"];
    let rows: Vec<Value> = (0..n)
        .map(|i| {
            let o = Object::new();
            o.insert("id", i as i64);
            o.insert("region", regions[i % 4]);
            o.insert("product", format!("product number {}", rng.below(1000)));
            o.insert("units", rng.below(500) as i64);
            o.insert("revenue", rng.below(1_000_000) as f64 / 100.0);
            Value::from(o)
        })
        .collect();
    let model = Object::new();
    model.insert("rows", Value::from(rows));
    Value::from(model)
}

fn json_model(n: usize) -> Value {
    let items: Vec<Value> = (0..n)
        .map(|i| {
            let o = Object::new();
            o.insert("id", i as i64);
            o.insert("name", format!("item \"{i}\"\t<{}>", WORDS[i % WORDS.len()]));
            o.insert("price", i as f64 * 0.5);
            o.insert("active", i % 2 == 0);
            Value::from(o)
        })
        .collect();
    let model = Object::new();
    model.insert("items", Value::from(items));
    Value::from(model)
}

fn codegen_model() -> Value {
    let types: Vec<Value> = (0..20)
        .map(|t| {
            let fields: Vec<Value> = (0..8)
                .map(|f| {
                    let o = Object::new();
                    o.insert("name", format!("field_{f}"));
                    o.insert("ty", ["u32", "String", "bool", "f64"][f % 4]);
                    Value::from(o)
                })
                .collect();
            let o = Object::new();
            o.insert("name", format!("entity{t}"));
            o.insert("fields", Value::from(fields));
            Value::from(o)
        })
        .collect();
    let model = Object::new();
    model.insert("types", Value::from(types));
    Value::from(model)
}

fn data_model() -> Value {
    let mut rng = Lcg::new(42);
    let numbers: Vec<Value> = (0..1000).map(|_| Value::from(rng.below(1_000_000) as i64)).collect();
    let doubles: Vec<Value> = (0..1000).map(|_| Value::from(rng.below(1_000_000) as f64 / 7.0)).collect();
    let words: Vec<Value> = words(1000, &mut rng).into_iter().map(Value::from).collect();
    let model = Object::new();
    model.insert("numbers", Value::from(numbers));
    model.insert("doubles", Value::from(doubles));
    model.insert("words", Value::from(words));
    model.insert("products", page_model(1000).as_object().and_then(|o| o.get("products")).unwrap_or(Value::Null));
    Value::from(model)
}

fn basic_model() -> Value {
    let address = Object::new();
    address.insert("city", "Lisbon");
    address.insert("street", "Rua Augusta");
    let customer = Object::new();
    customer.insert("address", Value::from(address));
    customer.insert("name", "Ada");
    let model = Object::new();
    model.insert("customer", Value::from(customer));
    model.insert("name", "world");
    for (i, c) in "abcdefghij".chars().enumerate() {
        model.insert(c.to_string(), format!("value-{i}"));
    }
    // the same prices as the first recorded baseline, so results stay comparable
    #[expect(clippy::approx_constant, reason = "a price step that happens to be close to π, not π")]
    let step = 3.14159;
    let prices: Vec<Value> = (0..100).map(|i| Value::from(i as f64 * step)).collect();
    model.insert("prices", Value::from(prices));
    Value::from(model)
}

fn text(group: &'static str, name: &'static str, source: impl Into<String>, model: Value) -> Workload {
    Workload { group, name, source: source.into(), model, mode: Mode::Text }
}

/// Every workload, in a stable order.
pub fn workloads() -> Vec<Workload> {
    let basic = basic_model();
    let data = data_model();
    let lorem = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore. "
        .repeat(20);
    vec![
        // basic rendering
        text("basic", "static_text", lorem, Value::Null),
        text("basic", "single_variable", "Hello {{ name }}!", basic.clone()),
        text(
            "basic",
            "multiple_variables",
            "{{ a }} {{ b }} {{ c }} {{ d }} {{ e }} {{ f }} {{ g }} {{ h }} {{ i }} {{ j }}",
            basic.clone(),
        ),
        text(
            "basic",
            "nested_member",
            "{{ customer.address.city }}, {{ customer.address.street }} ({{ customer.name }})\n".repeat(10),
            basic.clone(),
        ),
        text("basic", "number_format", "{{ for p in prices }}{{ p | math.format '0.00' }} {{ end }}", basic.clone()),
        text("basic", "number_output", "{{ for p in prices }}{{ p }} {{ for.index }} {{ end }}", basic.clone()),
        // expressions
        text("expression", "int_arith_1k", "{{ s = 0; for i in 1..1000; s = s + i * 2 - 1; end; s }}", Value::Null),
        text("expression", "float_arith_1k", "{{ s = 0.0; for i in 1..1000; s = s + i * 1.5; end; s }}", Value::Null),
        text(
            "expression",
            "bool_logic_1k",
            "{{ c = 0; for i in 1..1000; if i % 3 == 0 && i % 5 != 0 || i == 7; c = c + 1; end; end; c }}",
            Value::Null,
        ),
        text(
            "expression",
            "conditional_1k",
            "{{ for i in 1..1000 }}{{ i > 500 ? 'big' : 'small' }}{{ end }}",
            Value::Null,
        ),
        text(
            "expression",
            "string_compare_1k",
            "{{ c = 0; for w in words; if w == 'gamma'; c = c + 1; end; end; c }}",
            data.clone(),
        ),
        text(
            "expression",
            "string_concat_500",
            "{{ s = ''; for i in 1..500; s = s + 'x'; end; s | string.size }}",
            Value::Null,
        ),
        text(
            "expression",
            "interpolation_1k",
            "{{ for i in 1..1000 }}{{ $\"item {i} of {1000}\" }}{{ end }}",
            Value::Null,
        ),
        text("expression", "constant_1k", "{{ for i in 1..1000 }}{{ 10 * 20 + 5 }}{{ end }}", Value::Null),
        text(
            "expression",
            "nested_calls_1k",
            "{{ for i in 1..1000; x = math.abs(math.round(i / 3.0, 1)); end; x }}",
            Value::Null,
        ),
        // control flow
        text("control", "for_10k_sum", "{{ s = 0; for i in 1..10000; s = s + i; end; s }}", Value::Null),
        text("control", "for_10k_output", "{{ for i in 1..10000 }}{{ i }},{{ end }}", Value::Null),
        text("control", "while_10k", "{{ i = 0; while i < 10000; i = i + 1; end; i }}", Value::Null),
        text(
            "control",
            "nested_loops_100x100",
            "{{ for i in 1..100; for j in 1..100; s = i + j; end; end; s }}",
            Value::Null,
        ),
        text(
            "control",
            "member_access_10k",
            "{{ o = {a: {b: {c: 1}}}; s = 0; for i in 1..10000; s = s + o.a.b.c; end; s }}",
            Value::Null,
        ),
        text(
            "control",
            "script_function_1k",
            "{{ func add(a, b); ret a + b; end; s = 0; for i in 1..1000; s = add(s, i); end; s }}",
            Value::Null,
        ),
        text("control", "host_function_1k", "{{ s = 0; for i in 1..1000; s = s + (double i); end; s }}", Value::Null),
        text("control", "builtin_1k", "{{ s = ''; for i in 1..1000; s = 'ab' | string.upcase; end; s }}", Value::Null),
        text(
            "control",
            "pipe_chain_1k",
            "{{ for i in 1..1000; x = 'Hello' | string.downcase | string.size | math.abs; end; x }}",
            Value::Null,
        ),
        text(
            "control",
            "recursive_fib_15",
            "{{ func fib(n); if n < 2; ret n; end; ret fib(n - 1) + fib(n - 2); end; fib 15 }}",
            Value::Null,
        ),
        // data processing
        text("data", "sort_ints_1k", "{{ numbers | array.sort | array.first }}", data.clone()),
        text("data", "sort_doubles_1k", "{{ doubles | array.sort | array.last }}", data.clone()),
        text("data", "sort_strings_1k", "{{ words | array.sort | array.join ',' | string.size }}", data.clone()),
        text(
            "data",
            "sort_by_member_1k",
            "{{ products | array.sort 'price' | array.map 'name' | array.first }}",
            data.clone(),
        ),
        text(
            "data",
            "filter_1k",
            "{{ numbers | array.filter @(do; ret $0 > 500000; end) | array.size }}",
            data.clone(),
        ),
        text("data", "map_join_1k", "{{ products | array.map 'name' | array.join ';' | string.size }}", data.clone()),
        text("data", "uniq_1k", "{{ words | array.uniq | array.size }}", data.clone()),
        text(
            "data",
            "contains_1k",
            "{{ c = 0; for i in 1..100; if words | array.contains 'omega'; c = c + 1; end; end; c }}",
            data.clone(),
        ),
        text(
            "data",
            "string_ops_1k",
            "{{ for w in words }}{{ w | string.capitalize | string.replace 'a' 'A' | string.pad_left 10 }}{{ end }}",
            data.clone(),
        ),
        text(
            "data",
            "regex_replace_1k",
            "{{ words | array.join ' ' | regex.replace `[aeiou]` '_' | string.size }}",
            data.clone(),
        ),
        text("data", "html_escape_1k", "{{ for w in words }}{{ w | html.escape }}{{ end }}", data.clone()),
        text("data", "print_array_1k", "{{ numbers }}", data.clone()),
        text("data", "to_json_1k", "{{ products | object.to_json | string.size }}", data),
        text(
            "data",
            "date_format_1k",
            "{{ d = date.parse '2026-06-15 14:30:45'; for i in 1..1000 }}{{ d | date.add_days i | date.to_string '%Y-%m-%d %H:%M' }} {{ end }}",
            Value::Null,
        ),
        text(
            "data",
            "date_parse_1k",
            "{{ s = 0; for i in 1..1000; d = date.parse '2026-06-15 14:30:45'; s = s + d.year + d.month + d.day; end; s }}",
            Value::Null,
        ),
        // real-world rendering
        text("real", "typical_page_10", TYPICAL_PAGE, page_model(10)),
        text("real", "typical_page_100", TYPICAL_PAGE, page_model(100)),
        Workload {
            group: "real",
            name: "html_page_100",
            source: HTML_PAGE.into(),
            model: page_model(100),
            mode: Mode::Html,
        },
        text("real", "email", EMAIL, email_model()),
        text("real", "json_output_1k", JSON_TEMPLATE, json_model(1000)),
        text("real", "report_1k", REPORT, rows_model(1000)),
        text("real", "report_10k", REPORT, rows_model(10_000)),
        text("real", "codegen", CODEGEN, codegen_model()),
        text("real", "include_heavy", include_heavy(), page_model(1)),
    ]
}

/// The workload with this `group/name` id.
pub fn find(id: &str) -> Option<Workload> {
    workloads().into_iter().find(|w| w.id() == id)
}

/// 64-bit FNV-1a, to compare outputs across revisions.
pub fn fnv1a(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Runs `work` `iters` times on each of `threads` threads, started together,
/// and returns the wall time.
pub fn run_parallel<R>(threads: usize, iters: u64, work: impl Fn() -> R + Sync) -> Duration {
    let barrier = std::sync::Barrier::new(threads + 1);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                barrier.wait();
                for _ in 0..iters {
                    black_box(work());
                }
            });
        }
        barrier.wait();
        Instant::now()
    })
    .elapsed()
}

/// The value at quantile `q` (0..=1) of sorted samples (nearest rank).
pub fn percentile(sorted: &[Duration], q: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

/// Formats a duration with a unit that keeps 3-4 significant digits.
pub fn fmt_duration(d: Duration) -> String {
    let ns = d.as_nanos() as f64;
    if ns < 1_000.0 {
        format!("{ns:.0} ns")
    } else if ns < 1_000_000.0 {
        format!("{:.2} µs", ns / 1_000.0)
    } else if ns < 1_000_000_000.0 {
        format!("{:.2} ms", ns / 1_000_000.0)
    } else {
        format!("{:.2} s", ns / 1_000_000_000.0)
    }
}
