//! Allocation counts, allocated bytes and peak heap per workload, measured
//! with `dhat` as the global allocator.
//!
//! `cargo run -p scribra-benchmarks --release --bin alloc` runs every
//! workload, each in its own child process (the heap high-water mark is
//! per process). Arguments for one measurement:
//!
//! - `<group/name>`: one workload.
//! - `--stream <bytes>`: render a template producing about `<bytes>` of
//!   output, once into an `io::sink()` writer and once into a `String`.
//! - `--threads <n> <group/name>`: peak heap with `n` concurrent renders.

use scribra::Value;
use scribra_benchmarks::{engine, find, workloads};
use std::io::BufWriter;
use std::process::Command;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const RENDERS: u64 = 10;

fn stats() -> dhat::HeapStats {
    dhat::HeapStats::get()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => drive(),
        [flag, bytes] if flag == "--stream" => stream(bytes.parse().expect("byte count")),
        [flag, bytes] if flag == "--stream-string" => stream_string(bytes.parse().expect("byte count")),
        [flag, n, id] if flag == "--threads" => threads(n.parse().expect("thread count"), id),
        [id] => workload(id),
        _ => panic!("usage: alloc [<group/name> | --stream <bytes> | --threads <n> <group/name>]"),
    }
}

fn child(args: &[&str]) -> String {
    let exe = std::env::current_exe().expect("current exe");
    let out = Command::new(exe).args(args).output().expect("child runs");
    assert!(out.status.success(), "child {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("utf-8").trim_end().to_string()
}

fn drive() {
    println!(
        "{:<34} {:>12} {:>14} {:>12} {:>14} {:>12} {:>12}",
        "workload", "compile_allocs", "compile_bytes", "allocs/render", "bytes/render", "first_allocs", "peak_bytes"
    );
    for w in workloads() {
        println!("{}", child(&[&w.id()]));
    }
    println!();
    println!("{:<12} {:>16} {:>16} {:>16}", "stream", "output_bytes", "peak_sink", "peak_string");
    for bytes in [1_000u64, 10_000, 100_000, 1_000_000, 10_000_000, 100_000_000] {
        let sink = child(&["--stream", &bytes.to_string()]);
        let (written, peak_sink) = sink.split_once(' ').expect("two numbers");
        let peak_string = child(&["--stream-string", &bytes.to_string()]);
        println!("{bytes:<12} {written:>16} {peak_sink:>16} {peak_string:>16}");
    }
    println!();
    println!("{:<34} {:>8} {:>14}", "concurrent", "threads", "peak_bytes");
    for n in [1usize, 2, 4, 8] {
        println!("{}", child(&["--threads", &n.to_string(), "real/typical_page_100"]));
    }
}

fn workload(id: &str) {
    let engine = engine();
    let w = find(id).unwrap_or_else(|| panic!("unknown workload {id}"));
    let _profiler = dhat::Profiler::builder().testing().build();
    let s0 = stats();
    let template = w.compile(&engine);
    let s1 = stats();
    std::hint::black_box(template.render_value(&w.model).expect("render"));
    let s2 = stats();
    for _ in 0..RENDERS {
        std::hint::black_box(template.render_value(&w.model).expect("render"));
    }
    let s3 = stats();
    println!(
        "{:<34} {:>12} {:>14} {:>12} {:>14} {:>12} {:>12}",
        id,
        s1.total_blocks - s0.total_blocks,
        s1.total_bytes - s0.total_bytes,
        (s3.total_blocks - s2.total_blocks) / RENDERS,
        (s3.total_bytes - s2.total_bytes) / RENDERS,
        s2.total_blocks - s1.total_blocks,
        s3.max_bytes,
    );
}

/// A template whose output is about `bytes` long: 100-byte lines.
fn stream_template(bytes: u64) -> (String, Value) {
    let lines = (bytes / 100).max(1);
    let source = format!(
        "{{{{ for i in 1..{lines} }}}}{{{{ i | string.pad_left 10 }}}} lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incid\n{{{{ end }}}}"
    );
    (source, Value::Null)
}

fn stream_engine() -> scribra::Engine {
    scribra::Engine::builder()
        .limits(scribra::Limits { loop_limit: 0, limit_to_string: 0, ..scribra::Limits::default() })
        .build()
}

/// Peak heap while streaming into a counting `io::Write` through an 8 KiB
/// `BufWriter`: prints the output length and the peak.
fn stream(bytes: u64) {
    let (source, model) = stream_template(bytes);
    let template = stream_engine().compile(&source).expect("compile");
    let _profiler = dhat::Profiler::builder().testing().build();
    let base = stats().curr_bytes;
    let mut counter = CountingSink(0);
    template.render_to_writer(&model, BufWriter::with_capacity(8192, &mut counter)).expect("render");
    println!("{} {}", counter.0, stats().max_bytes - base);
}

/// Peak heap while rendering into a `String`.
fn stream_string(bytes: u64) {
    let (source, model) = stream_template(bytes);
    let template = stream_engine().compile(&source).expect("compile");
    let _profiler = dhat::Profiler::builder().testing().build();
    let base = stats().curr_bytes;
    std::hint::black_box(template.render_value(&model).expect("render"));
    println!("{}", stats().max_bytes - base);
}

struct CountingSink(u64);

impl std::io::Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn threads(n: usize, id: &str) {
    let engine = engine();
    let w = find(id).unwrap_or_else(|| panic!("unknown workload {id}"));
    let template = w.compile(&engine);
    let _profiler = dhat::Profiler::builder().testing().build();
    let base = stats().curr_bytes;
    std::thread::scope(|scope| {
        for _ in 0..n {
            scope.spawn(|| {
                for _ in 0..20 {
                    std::hint::black_box(template.render_value(&w.model).expect("render"));
                }
            });
        }
    });
    println!("{:<34} {:>8} {:>14}", id, n, stats().max_bytes - base);
}
