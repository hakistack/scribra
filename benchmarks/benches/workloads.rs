//! Criterion suite over every shared workload (see `src/lib.rs`).
//!
//! `cargo bench -p scribra-benchmarks --bench workloads [-- <filter>]`
//!
//! Groups: one per workload group (warm render of a compiled template with
//! a converted model), `compile` (parse and compile), `cold` (compile and
//! render), `reuse` (render into a reused `String`), `serde` (convert a
//! serde model on every render) and `expression`.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use scribra::{Value, context};
use scribra_benchmarks::{TYPICAL_PAGE, engine, large_template, workloads};
use std::hint::black_box;

fn warm(c: &mut Criterion) {
    let engine = engine();
    let all = workloads();
    let mut groups: Vec<&str> = all.iter().map(|w| w.group).collect();
    groups.dedup();
    for group_name in groups {
        let mut group = c.benchmark_group(group_name);
        for w in all.iter().filter(|w| w.group == group_name) {
            let template = w.compile(&engine);
            let len = template.render_value(&w.model).unwrap().len();
            group.throughput(Throughput::Bytes(len as u64));
            group.bench_function(w.name, |b| b.iter(|| template.render_value(black_box(&w.model)).unwrap()));
        }
        group.finish();
    }
}

fn compile(c: &mut Criterion) {
    let engine = engine();
    let mut group = c.benchmark_group("compile");
    let large = large_template(220);
    let cases = [("typical_page", TYPICAL_PAGE.to_string()), ("large_100kb", large)];
    for (name, source) in &cases {
        group.throughput(Throughput::Bytes(source.len() as u64));
        group.bench_with_input(BenchmarkId::from_parameter(name), source, |b, s| {
            b.iter(|| engine.compile(black_box(s)).unwrap())
        });
    }
    for w in workloads().iter().filter(|w| w.group == "real") {
        group.throughput(Throughput::Bytes(w.source.len() as u64));
        group.bench_function(w.name, |b| b.iter(|| w.compile(&engine)));
    }
    group.finish();
}

fn cold(c: &mut Criterion) {
    let engine = engine();
    let mut group = c.benchmark_group("cold");
    for w in workloads().iter().filter(|w| w.group == "real" || w.group == "basic") {
        group.bench_function(w.id().replace('/', "_"), |b| {
            b.iter(|| w.compile(&engine).render_value(black_box(&w.model)).unwrap())
        });
    }
    group.finish();
}

fn reuse(c: &mut Criterion) {
    let engine = engine();
    let mut group = c.benchmark_group("reuse");
    for w in workloads().iter().filter(|w| w.group == "real") {
        let template = w.compile(&engine);
        let mut buffer = String::new();
        group.bench_function(w.name, |b| {
            b.iter(|| {
                buffer.clear();
                template.render_to_output(black_box(&w.model), &mut buffer, None).unwrap();
                buffer.len()
            })
        });
    }
    group.finish();
}

#[derive(serde::Serialize)]
struct Product {
    name: String,
    price: f64,
    tags: Vec<String>,
    in_stock: bool,
}

#[derive(serde::Serialize)]
struct User {
    name: String,
    is_admin: bool,
}

#[derive(serde::Serialize)]
struct Page {
    title: String,
    user: User,
    products: Vec<Product>,
}

fn serde_model(c: &mut Criterion) {
    let engine = engine();
    let template = engine.compile(TYPICAL_PAGE).unwrap();
    let mut group = c.benchmark_group("serde");
    for n in [10usize, 100] {
        let page = Page {
            title: "Catalog".into(),
            user: User { name: "Ada".into(), is_admin: false },
            products: (0..n)
                .map(|i| Product {
                    name: format!("product {i}"),
                    price: 10.0 + i as f64 * 1.25,
                    tags: vec!["new".into(), format!("tag{}", i % 7)],
                    in_stock: i % 3 != 0,
                })
                .collect(),
        };
        group.bench_with_input(BenchmarkId::new("to_value", n), &page, |b, p| {
            b.iter(|| scribra::to_value(black_box(p)).unwrap())
        });
        group.bench_with_input(BenchmarkId::new("typical_page_render", n), &page, |b, p| {
            b.iter(|| template.render(black_box(p)).unwrap())
        });
    }
    group.finish();
}

fn expression(c: &mut Criterion) {
    let engine = engine();
    let rule = engine.compile_expression("order.total > 100 && order.items.size >= 2").unwrap();
    let model = scribra::to_value(&context! { order: { total: 150, items: [1, 2, 3] } }).unwrap();
    let mut group = c.benchmark_group("expression");
    group.bench_function("evaluate_rule", |b| b.iter(|| rule.evaluate_value(black_box(&model)).unwrap()));
    let script = engine.compile_script("x = 1; y = x + 2; y * 3").unwrap();
    group.bench_function("evaluate_script", |b| b.iter(|| script.evaluate_value(black_box(&Value::Null)).unwrap()));
    group.finish();
}

criterion_group!(benches, warm, compile, cold, reuse, serde_model, expression);
criterion_main!(benches);
