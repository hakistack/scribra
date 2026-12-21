//! Renders one workload in a loop for a fixed time, for a sampling
//! profiler to attach to (macOS: `sample <pid> <seconds>`).
//!
//! `cargo run -p scribra-benchmarks --release --bin profile <group/name> [seconds]`
//!
//! Build with `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only` for source
//! lines in the profile.

use scribra_benchmarks::{engine, find};
use std::hint::black_box;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let id = args.next().expect("usage: profile <group/name> [seconds]");
    let seconds: u64 = args.next().map_or(10, |s| s.parse().expect("seconds"));
    let w = find(&id).unwrap_or_else(|| panic!("unknown workload {id}"));
    let engine = engine();
    let template = w.compile(&engine);
    let start = Instant::now();
    let mut renders = 0u64;
    while start.elapsed() < Duration::from_secs(seconds) {
        black_box(template.render_value(&w.model).expect("render"));
        renders += 1;
    }
    eprintln!("{renders} renders in {:?}", start.elapsed());
}
