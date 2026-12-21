//! Latency distribution (p50, p95, p99, max) of single renders, and
//! throughput and tail latency of concurrent renders of one shared template.
//!
//! `cargo run -p scribra-benchmarks --release --bin latency [filter | --concurrent]`
//!
//! Each sample is one `render_value` call timed with `Instant`. Times
//! include the per-render context setup, which is part of every real render.

use scribra_benchmarks::{engine, fmt_duration, percentile, workloads};
use std::hint::black_box;
use std::time::{Duration, Instant};

/// Samples per workload, adjusted down for slow workloads.
const TARGET: Duration = Duration::from_millis(1500);

fn main() {
    let filter = std::env::args().nth(1);
    let engine = engine();
    // `latency --concurrent`: only the concurrent section
    if filter.as_deref() == Some("--concurrent") {
        concurrent(&engine);
        return;
    }
    println!(
        "{:<34} {:>8} {:>11} {:>11} {:>11} {:>11} {:>11}",
        "workload", "samples", "mean", "p50", "p95", "p99", "max"
    );
    for w in workloads() {
        if filter.as_deref().is_some_and(|f| !w.id().contains(f)) {
            continue;
        }
        let template = w.compile(&engine);
        // warm up and estimate the cost of one render
        let start = Instant::now();
        let mut warm = 0u32;
        while start.elapsed() < Duration::from_millis(200) || warm < 3 {
            black_box(template.render_value(&w.model).unwrap());
            warm += 1;
        }
        let each = start.elapsed() / warm;
        let n = (TARGET.as_nanos() / each.as_nanos().max(1)).clamp(50, 100_000) as usize;
        let mut samples = Vec::with_capacity(n);
        let mut total_ns: u128 = 0;
        for _ in 0..n {
            let t = Instant::now();
            black_box(template.render_value(&w.model).unwrap());
            let dt = t.elapsed();
            total_ns += dt.as_nanos();
            samples.push(dt);
        }
        samples.sort_unstable();
        let mean = Duration::from_nanos((total_ns / n as u128) as u64);
        println!(
            "{:<34} {:>8} {:>11} {:>11} {:>11} {:>11} {:>11}",
            w.id(),
            n,
            fmt_duration(mean),
            fmt_duration(percentile(&samples, 0.50)),
            fmt_duration(percentile(&samples, 0.95)),
            fmt_duration(percentile(&samples, 0.99)),
            fmt_duration(*samples.last().unwrap()),
        );
    }
    if filter.is_none() {
        concurrent(&engine);
    }
}

/// Every thread renders the same compiled template and model for a fixed
/// wall time; reports renders per second and the latency distribution over
/// all threads.
fn concurrent(engine: &scribra::Engine) {
    println!();
    println!(
        "{:<26} {:>7} {:>13} {:>9} {:>11} {:>11} {:>11}",
        "concurrent", "threads", "renders/s", "scaling", "p50", "p95", "p99"
    );
    let ids = ["real/typical_page_10", "real/typical_page_100", "real/email", "control/for_10k_output"];
    let all = workloads();
    for id in ids {
        let w = all.iter().find(|w| w.id() == id).expect("workload");
        let template = w.compile(engine);
        let mut single = 0.0;
        for threads in [1usize, 2, 4, 8] {
            let barrier = std::sync::Barrier::new(threads);
            let run = Duration::from_millis(1500);
            let per_thread: Vec<Vec<Duration>> = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..threads)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            let start = Instant::now();
                            let mut samples = Vec::new();
                            while start.elapsed() < run {
                                let t = Instant::now();
                                black_box(template.render_value(&w.model).unwrap());
                                samples.push(t.elapsed());
                            }
                            samples
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let mut samples: Vec<Duration> = per_thread.into_iter().flatten().collect();
            let rate = samples.len() as f64 / run.as_secs_f64();
            if threads == 1 {
                single = rate;
            }
            samples.sort_unstable();
            println!(
                "{:<26} {:>7} {:>13.0} {:>8.2}x {:>11} {:>11} {:>11}",
                id.trim_start_matches("real/").trim_start_matches("control/"),
                threads,
                rate,
                rate / single,
                fmt_duration(percentile(&samples, 0.50)),
                fmt_duration(percentile(&samples, 0.95)),
                fmt_duration(percentile(&samples, 0.99)),
            );
        }
    }
}
