//! Criterion benchmarks for the interpreter.
//!
//! `cargo bench -p scribra --bench render`
//!
//! These measure Scribra alone, on the machine that runs them. They are a
//! baseline for optimization work (see docs/performance-strategy.md), not a
//! comparison with Scriban: no such claim is made until the same workloads
//! run on both engines on the same machine.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use scribra::{Engine, Limits, MemoryLoader, Value, context};
use serde::Serialize;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[derive(Serialize)]
struct Product {
    name: String,
    price: f64,
    tags: Vec<String>,
    in_stock: bool,
}

#[derive(Serialize)]
struct Page {
    title: String,
    user: User,
    products: Vec<Product>,
}

#[derive(Serialize)]
struct User {
    name: String,
    is_admin: bool,
}

fn page_model(products: usize) -> Page {
    Page {
        title: "Catalog".into(),
        user: User { name: "Ada".into(), is_admin: false },
        products: (0..products)
            .map(|i| Product {
                name: format!("product {i}"),
                price: 10.0 + i as f64 * 1.25,
                tags: vec!["new".into(), format!("tag{}", i % 7)],
                in_stock: i % 3 != 0,
            })
            .collect(),
    }
}

/// A typical page: layout include, loop, conditions, filters and member
/// access.
const TYPICAL_PAGE: &str = r#"{{ include 'header' }}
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

fn engine() -> Engine {
    Engine::builder()
        .limits(Limits { loop_limit: 0, ..Limits::default() })
        .loader(MemoryLoader::new().with("header", "<header>{{ title }}</header>"))
        .function("double", |x: i64| x * 2)
        .build()
}

fn parse(c: &mut Criterion) {
    let engine = engine();
    let mut group = c.benchmark_group("parse");
    group.throughput(Throughput::Bytes(TYPICAL_PAGE.len() as u64));
    group.bench_function("typical_page", |b| b.iter(|| engine.compile(black_box(TYPICAL_PAGE)).unwrap()));
    group.finish();
}

fn render(c: &mut Criterion) {
    let engine = engine();
    let template = engine.compile(TYPICAL_PAGE).unwrap();
    let mut group = c.benchmark_group("render");
    for products in [10, 100] {
        let model = scribra::to_value(&page_model(products)).unwrap();
        group.throughput(Throughput::Elements(products as u64));
        group.bench_with_input(BenchmarkId::new("typical_page", products), &model, |b, model| {
            b.iter(|| template.render_value(black_box(model)).unwrap())
        });
    }
    // Includes the serde conversion of the model on every render.
    let page = page_model(10);
    group.bench_function("typical_page_serde_model/10", |b| b.iter(|| template.render(black_box(&page)).unwrap()));
    group.finish();
}

fn loops(c: &mut Criterion) {
    let engine = engine();
    let mut group = c.benchmark_group("loop");
    group.throughput(Throughput::Elements(10_000));
    let cases = [
        ("for_10k_sum", "{{ s = 0; for i in 1..10000; s = s + i; end; s }}"),
        ("for_10k_output", "{{ for i in 1..10000 }}{{ i }},{{ end }}"),
        ("while_10k", "{{ i = 0; while i < 10000; i = i + 1; end; i }}"),
        ("for_10k_member_access", "{{ o = {a: {b: {c: 1}}}; s = 0; for i in 1..10000; s = s + o.a.b.c; end; s }}"),
    ];
    for (name, source) in cases {
        let template = engine.compile(source).unwrap();
        group.bench_function(name, |b| b.iter(|| template.render(&Value::Null).unwrap()));
    }
    group.finish();
}

fn calls(c: &mut Criterion) {
    let engine = engine();
    let mut group = c.benchmark_group("call");
    group.throughput(Throughput::Elements(1_000));
    let cases = [
        ("script_function_1k", "{{ func add(a, b); ret a + b; end; s = 0; for i in 1..1000; s = add(s, i); end; s }}"),
        ("host_function_1k", "{{ s = 0; for i in 1..1000; s = s + (double i); end; s }}"),
        ("builtin_1k", "{{ s = ''; for i in 1..1000; s = 'ab' | string.upcase; end; s }}"),
        ("pipe_chain_1k", "{{ for i in 1..1000; x = 'Hello' | string.downcase | string.size | math.abs; end; x }}"),
    ];
    for (name, source) in cases {
        let template = engine.compile(source).unwrap();
        group.bench_function(name, |b| b.iter(|| template.render(&Value::Null).unwrap()));
    }
    group.finish();
}

fn expressions(c: &mut Criterion) {
    let engine = engine();
    let rule = engine.compile_expression("order.total > 100 && order.items.size >= 2").unwrap();
    let model = scribra::to_value(&context! { order: { total: 150, items: [1, 2, 3] } }).unwrap();
    c.bench_function("expression/evaluate_rule", |b| b.iter(|| rule.evaluate_value(black_box(&model)).unwrap()));
}

/// Renders run on 1, 2, 4 and 8 threads that share one compiled template
/// and one model. Each Criterion iteration is one render on every thread, so
/// with perfect scaling the time per iteration stays flat as threads are
/// added; growth shows contention on shared state (reference counts, locks).
/// Results above the machine's core count say nothing about contention.
fn parallel(c: &mut Criterion) {
    let engine = engine();
    let model = scribra::to_value(&page_model(10)).unwrap();
    let cases = [
        ("typical_page", TYPICAL_PAGE),
        ("variables", "{{ for i in 1..200; x = i; y = x + 1; end; y }}"),
        ("member_assign", "{{ o = {}; for i in 1..200; o.a = i; o.b = o.a; end; o.b }}"),
        ("regex", "{{ for i in 1..50; x = 'item-' + i | regex.match `(\\w+)-(\\d+)`; end; x[2] }}"),
    ];
    let mut group = c.benchmark_group("parallel");
    for (name, source) in cases {
        let template = engine.compile(source).unwrap();
        for threads in [1usize, 2, 4, 8] {
            group.throughput(Throughput::Elements(threads as u64));
            group.bench_with_input(BenchmarkId::new(name, threads), &threads, |b, &threads| {
                b.iter_custom(|iters| {
                    run_parallel(threads, iters, || template.render_value(black_box(&model)).unwrap())
                })
            });
        }
    }
    group.finish();
}

/// Runs `work` `iters` times on each of `threads` threads, which start
/// together, and returns the wall time.
fn run_parallel<R>(threads: usize, iters: u64, work: impl Fn() -> R + Sync) -> Duration {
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
        let start = Instant::now();
        // Leaving the scope joins every thread.
        start
    })
    .elapsed()
}

/// Per-row work over 5,000 host objects, the shape of a report table: the
/// loop machinery (`for.*`), a chain of builtins, and member reads on small
/// and large objects.
fn rows(c: &mut Criterion) {
    const ROWS: usize = 5_000;
    let engine = engine();
    let small: Vec<Value> = (0..ROWS)
        .map(|i| scribra::to_value(&context! { name: format!("Customer {i}"), active: i % 3 != 0, id: i }).unwrap())
        .collect();
    let large: Vec<Value> = (0..ROWS)
        .map(|i| {
            let object = scribra::Object::new();
            for f in 0..24 {
                object.insert(format!("field{f}"), i as i64 + f);
            }
            object.insert("name", format!("Customer {i}"));
            Value::from(object)
        })
        .collect();
    let small = scribra::to_value(&context! { rows: small }).unwrap();
    let large = scribra::to_value(&context! { rows: large }).unwrap();
    let cases = [
        ("for_variables", "{{ for r in rows }}{{ if for.last }}{{ for.index }}{{ end }}{{ end }}", &small),
        (
            "builtin_chain",
            "{{ for r in rows }}{{ r.name | string.upcase | string.downcase | string.size | math.abs }}{{ end }}",
            &small,
        ),
        ("members_small_object", "{{ for r in rows }}{{ r.name }}{{ r.id }}{{ r.active }}{{ end }}", &small),
        ("members_large_object", "{{ for r in rows }}{{ r.name }}{{ r.field20 }}{{ r.field3 }}{{ end }}", &large),
    ];
    let mut group = c.benchmark_group("rows");
    group.throughput(Throughput::Elements(ROWS as u64));
    for (name, source, model) in cases {
        let template = engine.compile(source).unwrap();
        group.bench_function(name, |b| b.iter(|| template.render_value(black_box(model)).unwrap()));
    }
    group.finish();
}

criterion_group!(benches, parse, render, loops, calls, expressions, rows, parallel);
criterion_main!(benches);
