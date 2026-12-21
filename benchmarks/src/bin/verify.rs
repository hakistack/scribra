//! Prints the length and FNV-1a hash of every workload's output, so two
//! revisions (or two engines) can be checked to produce the same output
//! before their timings are compared.
//!
//! `cargo run -p scribra-benchmarks --release --bin verify [--export | <id>]`

use scribra_benchmarks::{Mode, engine, fnv1a, includes, workloads};
use serde::Serialize;

#[derive(Serialize)]
struct ExportSuite {
    includes: Vec<(String, String)>,
    workloads: Vec<ExportWorkload>,
}

#[derive(Serialize)]
struct ExportWorkload {
    id: String,
    source: String,
    model: scribra::Value,
    expected_len: usize,
    expected_fnv1a: String,
}

fn main() {
    let engine = engine();
    match std::env::args().nth(1).as_deref() {
        Some("--export") => {
            let mut exported = Vec::new();
            for w in workloads() {
                if w.mode != Mode::Text {
                    continue;
                }
                let template = w.compile(&engine);
                let out = template.render_value(&w.model).unwrap_or_else(|e| panic!("{}: {e}", w.id()));
                exported.push(ExportWorkload {
                    id: w.id(),
                    source: w.source,
                    model: w.model,
                    expected_len: out.len(),
                    expected_fnv1a: format!("{:016x}", fnv1a(&out)),
                });
            }
            let suite = ExportSuite { includes: includes(), workloads: exported };
            serde_json::to_writer(std::io::stdout().lock(), &suite).expect("write json");
        }
        Some(id) => {
            let w = scribra_benchmarks::find(id).unwrap_or_else(|| panic!("unknown workload {id}"));
            print!("{}", w.render_once(&engine));
        }
        None => {
            for w in workloads() {
                let template = w.compile(&engine);
                let first = template.render_value(&w.model).unwrap_or_else(|e| panic!("{}: {e}", w.id()));
                let second = template.render_value(&w.model).unwrap_or_else(|e| panic!("{}: {e}", w.id()));
                assert_eq!(first, second, "{}: two renders differ", w.id());
                println!("{:<34} {:>10} {:016x}", w.id(), first.len(), fnv1a(&first));
            }
        }
    }
}
