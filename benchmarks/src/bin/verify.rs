//! Prints the length and FNV-1a hash of every workload's output, so two
//! revisions can be checked to produce the same output before their
//! timings are compared.
//!
//! `cargo run -p scribra-benchmarks --release --bin verify`

use scribra_benchmarks::{engine, fnv1a, workloads};

fn main() {
    let engine = engine();
    // `verify <id>` prints that workload's output instead
    if let Some(id) = std::env::args().nth(1) {
        let w = scribra_benchmarks::find(&id).unwrap_or_else(|| panic!("unknown workload {id}"));
        print!("{}", w.render_once(&engine));
        return;
    }
    for w in workloads() {
        let template = w.compile(&engine);
        let first = template.render_value(&w.model).unwrap_or_else(|e| panic!("{}: {e}", w.id()));
        let second = template.render_value(&w.model).unwrap_or_else(|e| panic!("{}: {e}", w.id()));
        assert_eq!(first, second, "{}: two renders differ", w.id());
        println!("{:<34} {:>10} {:016x}", w.id(), first.len(), fnv1a(&first));
    }
}
