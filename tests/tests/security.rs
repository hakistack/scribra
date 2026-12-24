//! Hostile-template tests: every case must end with a structured error (or
//! a bounded result) instead of a panic, a hang or unbounded memory use.
//!
//! The tests run on the default test-thread stack on purpose: the parser's
//! depth guard and the interpreter's stack budget must protect it.

use std::time::{Duration, Instant};

use scribra::{CancellationToken, Engine, ErrorKind, Limits, MemoryLoader, Template, Value};

fn render(engine: &Engine, source: &str) -> scribra::Result<String> {
    engine.compile(source)?.render(&Value::Null)
}

fn expect_kind(result: scribra::Result<String>, kind: ErrorKind) -> scribra::Error {
    match result {
        Ok(out) => panic!("expected a {kind:?} error, got output of {} chars", out.len()),
        Err(e) => {
            assert_eq!(e.kind(), kind, "unexpected error: {e}");
            e
        }
    }
}

#[test]
fn infinite_while_hits_the_loop_limit() {
    let engine = Engine::new();
    let e = expect_kind(render(&engine, "{{ while true; end }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("Exceeding number of iteration limit `1000`"), "{e}");
}

#[test]
fn nested_loops_share_the_cumulative_budget() {
    let engine = Engine::new();
    let e = expect_kind(render(&engine, "{{ for i in 1..100; for j in 1..100; end; end }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("iteration limit"), "{e}");
}

#[test]
fn unbounded_recursion_hits_the_recursion_limit() {
    let engine = Engine::new();
    let e = expect_kind(render(&engine, "{{ func f; f; end; f }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("recursive depth limit"), "{e}");
}

#[test]
fn unlimited_recursion_is_still_bounded_by_the_native_depth_budget() {
    let engine = Engine::builder().limits(Limits { recursion_limit: 0, ..Limits::default() }).build();
    let e = expect_kind(render(&engine, "{{ func f; f; end; f }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("near to stack overflow"), "{e}");
}

#[test]
fn renders_are_safe_on_small_thread_stacks() {
    // The stack grows on demand, so even a 128 KiB thread survives deep
    // recursion and deep parsing (native targets only).
    if !scribra::syntax::stack::CAN_GROW {
        return;
    }
    let handle = std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let engine = Engine::new();
            let e = render(&engine, "{{ func f; f; end; f }}").expect_err("recursion");
            assert_eq!(e.kind(), ErrorKind::ResourceLimit);
            let nested = format!("{{{{ {}1{} }}}}", "(".repeat(200), ")".repeat(200));
            assert_eq!(render(&engine, &nested).expect("nested"), "1");
        })
        .expect("spawn");
    handle.join().expect("no stack overflow");
}

#[test]
fn small_stacks_survive_the_whole_native_depth_budget() {
    // The interpreter checks the remaining stack every few frames, not on
    // every one (Context::needs_stack_check). With the recursion limit off,
    // these renders go down to the native depth budget (10,000 frames) on a
    // 128 KiB thread, through script calls, pipes into builtins and nested blocks.
    if !scribra::syntax::stack::CAN_GROW {
        return;
    }
    let handle = std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let limits = Limits { recursion_limit: 0, loop_limit: 0, ..Limits::default() };
            let engine = Engine::builder().limits(limits).build();
            for source in [
                "{{ func f; ret f; end; f }}",
                "{{ func f(x); ret (x | string.upcase | f) + 'a'; end; f 'a' }}",
                "{{ func f; if true; while true; ret f; end; end; end; f }}",
            ] {
                let e = render(&engine, source).expect_err(source);
                assert!(e.to_string().contains("near to stack overflow"), "{source}: {e}");
            }
        })
        .expect("spawn");
    handle.join().expect("no stack overflow");
}

/// Runs `f` on a thread with a 128 KiB stack. An overflow aborts the process.
fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(128 * 1024).spawn(f).expect("spawn").join().expect("no panic");
}

#[test]
fn deeply_nested_values_are_dropped_iteratively() {
    // Dropping `[[[...]]]` recursively took a few native frames per level
    // and overflowed the stack: at 900 levels (within the default limits)
    // on a small thread, and at tens of thousands on a 2 MiB one.
    if !scribra::syntax::stack::CAN_GROW {
        return;
    }
    on_small_stack(|| {
        for (levels, limits) in [(900, Limits::default()), (100_000, Limits { loop_limit: 0, ..Limits::default() })] {
            let engine = Engine::builder().limits(limits).build();
            for nest in [
                "a = [a]",
                "a = {b: a}",
                "a = [a, a]",
                "a = [{b: a}, 1]",
                "b = [1]; b.name = a; a = b",
                "a = {b: a, c1: 1, c2: 2, c3: 3, c4: 4, c5: 5, c6: 6, c7: 7, c8: 8, c9: 9, c10: 10, c11: 11, c12: 12}",
            ] {
                let source = format!("{{{{ a = []; for i in 1..{levels}; {nest}; end; 'done' }}}}");
                assert_eq!(render(&engine, &source).expect(nest), "done", "{nest}");
            }
        }
    });
}

#[test]
fn deeply_nested_host_values_are_dropped_iteratively() {
    on_small_stack(|| {
        for seal in [false, true] {
            let mut value = Value::Null;
            for i in 0..100_000 {
                value = if i % 2 == 0 {
                    Value::from(vec![value])
                } else {
                    Value::Object([("child", value)].into_iter().collect())
                };
            }
            if seal {
                value.seal();
            }
            let kept = value.clone();
            drop(value);
            drop(kept);
        }
    });
}

#[test]
fn shared_values_survive_the_drop_of_their_containers() {
    let shared = Value::from(vec![Value::from(vec![Value::from(1)])]);
    let outer = Value::from(vec![shared.clone(), shared.clone()]);
    drop(outer);
    let engine = Engine::new();
    let model = Value::Object([("s", shared)].into_iter().collect());
    assert_eq!(engine.compile("{{ s }}").expect("compile").render(&model).expect("render"), "[[1]]");
}

#[test]
fn deeply_nested_templates_are_dropped_on_small_stacks() {
    // 240 levels: just under the default limit of 250.
    if !scribra::syntax::stack::CAN_GROW {
        return;
    }
    let nested = |open: &str, middle: &str, close: &str| open.repeat(240) + middle + &close.repeat(240);
    let sources = [
        nested("{{ if true }}", "x", "{{ end }}"),
        nested("{{ for i in 1..1 }}", "x", "{{ end }}"),
        format!("{{{{ if false }}}}{}{{{{ end }}}}", "{{ else if false }}x".repeat(200)),
        format!("{{{{ {} }}}}", nested("func f; ", "1", "; end")),
        format!("{{{{ x = {} }}}}", nested("(", "1", ")")),
        format!("{{{{ x = {} }}}}", "{a:".repeat(110) + "1" + &"}".repeat(110)),
        format!("{{{{ f(x) = {}; f 1 }}}}", nested("(", "x", ")")),
    ];
    on_small_stack(move || {
        let engine = Engine::new();
        for source in sources {
            let template = engine.compile(&source).unwrap_or_else(|e| panic!("{e}: {source}"));
            let _ = template.render(&Value::Null);
            drop(template);
        }
    });
}

#[test]
fn deeply_nested_parentheses_are_a_parse_error() {
    let source = format!("{{{{ {}1{} }}}}", "(".repeat(10_000), ")".repeat(10_000));
    let e = Template::parse(&source).expect_err("depth limit");
    assert_eq!(e.kind(), ErrorKind::Parse);
}

#[test]
fn deeply_nested_arrays_and_statements_are_bounded() {
    let arrays = format!("{{{{ {}1{} }}}}", "[".repeat(5_000), "]".repeat(5_000));
    assert!(Template::parse(&arrays).is_err());
    let ifs = format!("{}x{}", "{{ if true }}".repeat(5_000), "{{ end }}".repeat(5_000));
    assert!(Template::parse(&ifs).is_err());
}

#[test]
fn oversized_sources_are_rejected_before_parsing() {
    let engine =
        Engine::builder().max_source_len(1024).loader(MemoryLoader::new().with("big", "x".repeat(2048))).build();
    let e = engine.compile(&"y".repeat(2048)).expect_err("too large");
    assert_eq!(e.kind(), ErrorKind::Parse);
    assert!(e.to_string().contains("over the limit of 1024 bytes"), "{e}");
    assert!(render(&engine, "{{ include 'big' }}").is_err(), "included sources are limited too");
}

#[test]
fn exponential_string_growth_is_bounded() {
    let engine = Engine::new();
    let result = render(&engine, "{{ x = 'ab'; for i in 1..100; x = x + x; end; x.size }}");
    // Each doubling is bounded by LimitToString: either an error or a
    // truncated (bounded) result.
    match result {
        Err(e) => assert!(matches!(e.kind(), ErrorKind::ResourceLimit | ErrorKind::Runtime), "{e}"),
        Ok(out) => assert!(out.len() < 64, "unexpected output {out}"),
    }
}

#[test]
fn string_multiplication_respects_limit_to_string() {
    let engine = Engine::new();
    let e = render(&engine, "{{ 'abc' * 2000000000 }}").expect_err("string limit");
    assert!(e.to_string().contains("LimitToString"), "{e}");
}

#[test]
fn huge_ranges_are_not_materialized() {
    let engine = Engine::new();
    // Range sizes are rejected up front against the loop budget.
    let e = render(&engine, "{{ (1..1000000000) | array.size }}").expect_err("range limit");
    assert!(e.to_string().contains("LoopLimit") || e.to_string().contains("iteration"), "{e}");
}

#[test]
fn big_integer_ranges_are_lazy_with_every_limit_disabled() {
    // Used to reserve `size` items up front and abort the process.
    let engine = Engine::builder().limits(Limits::unlimited()).build();
    let started = Instant::now();
    let out = render(
        &engine,
        "{{ x = 0..100000000000000000000 }}{{ x.size }}|{{ x[5] }}|{{ x | array.first }}|{{ x | object.typeof }}",
    )
    .expect("lazy range");
    assert_eq!(out, "100000000000000000001|5|0|iterator");
    let out =
        render(&engine, "{{ for i in (100000000000000000000..0) limit: 3 }}{{ i }},{{ end }}").expect("lazy loop");
    assert_eq!(out, "100000000000000000000,99999999999999999999,99999999999999999998,");
    // `reversed` counts from the end exactly, past `usize::MAX` values.
    let out = render(&engine, "{{ for i in (1..100000000000000000000) offset: 5 reversed limit: 2 }}{{ i }},{{ end }}")
        .expect("lazy reversed loop");
    assert_eq!(out, "100000000000000000000,99999999999999999999,");
    assert!(started.elapsed() < Duration::from_secs(1));

    // Materializing it is refused whatever the limits: no vector can hold it.
    let e = expect_kind(render(&engine, "{{ (0..100000000000000000000) | array.sort }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("maximum supported length"), "{e}");
    let e = expect_kind(
        render(&engine, "{{ func f(l); ret l; end; f(0..100000000000000000000) }}"),
        ErrorKind::ResourceLimit,
    );
    assert!(e.to_string().contains("maximum supported length"), "{e}");
}

#[test]
fn printing_a_huge_range_stops_on_the_timeout() {
    // Printing enumerates the range lazily, so the timeout stops it instead
    // of an attempt to allocate every value first.
    let limits = Limits { timeout: Some(Duration::from_millis(100)), ..Limits::unlimited() };
    let engine = Engine::builder().limits(limits).build();
    let started = Instant::now();
    expect_kind(render(&engine, "{{ 0..100000000000000000000 }}"), ErrorKind::Timeout);
    expect_kind(render(&engine, "{{ 1..5000000000 }}"), ErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn for_loops_over_huge_ranges_visit_only_their_window() {
    // `for` used to copy the whole collection (about 150 GB here) before
    // applying `offset`, `limit` and `reversed`.
    let engine = Engine::builder().limits(Limits::unlimited()).build();
    let started = Instant::now();
    let cases = [
        ("{{ for i in (1..5000000000) limit: 5 }}{{ i }}{{ end }}", "12345"),
        (
            "{{ for i in (1..5000000000) offset: 2147483645 limit: 3 }}{{ i }},{{ end }}",
            "2147483646,2147483647,2147483648,",
        ),
        ("{{ for i in (1..5000000000) reversed limit: 2 }}{{ i }},{{ end }}", "5000000000,4999999999,"),
        ("{{ for i in (1..5000000000) }}{{ if for.index == 2; break; end }}{{ i }}{{ end }}", "12"),
        ("{{ for i in (1..5000000000) limit: 1 }}{{ for.length }} {{ for.last }}{{ end }}", "1 true"),
        (
            "{{ tablerow i in (1..5000000000) cols: 2 limit: 2 }}{{ i }}{{ end }}",
            "<tr class=\"row1\"><td class=\"col1\">1</td><td class=\"col2\">2</td></tr>\n",
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(render(&engine, source).expect(source), expected, "{source}");
    }
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
}

#[test]
fn huge_integers_are_rejected() {
    let engine = Engine::new();
    let e = render(&engine, "{{ 2 ^ 100000000 }}").expect_err("bigint limit");
    assert_eq!(e.kind(), ErrorKind::Runtime, "{e}");
    let e = render(&engine, "{{ 1 << 100000000 }}").expect_err("shift limit");
    assert!(e.to_string().contains("exceeds"), "{e}");
}

#[test]
fn self_referencing_objects_are_rejected_and_dropped() {
    let engine = Engine::new();
    for _ in 0..100 {
        // Like the reference engine, printing a cycle is a structured error
        // ("reference loops"); the render's allocations are still released
        // because cycles are broken when the render ends.
        for source in ["{{ a = {}; a.self = a; a }}", "{{ a = [1]; a[1] = a; a }}"] {
            let e = expect_kind(render(&engine, source), ErrorKind::ResourceLimit);
            assert!(e.to_string().contains("reference loops"), "{e}");
        }
    }
}

#[test]
fn self_referencing_arrays_compare_safely() {
    let engine = Engine::new();
    let result = render(&engine, "{{ a = [1]; a[1] = a; b = [1]; b[1] = b; a == b }}");
    // A structural comparison of cyclic arrays must terminate.
    match result {
        Ok(_) => {}
        Err(e) => assert!(matches!(e.kind(), ErrorKind::ResourceLimit | ErrorKind::Runtime), "{e}"),
    }
}

#[test]
fn catastrophic_regex_runs_in_linear_time() {
    let engine = Engine::new();
    let input = "a".repeat(5_000) + "!";
    let source = format!("{{{{ '{input}' | regex.match '(a+)+$' }}}}");
    let started = Instant::now();
    let _ = render(&engine, &source);
    assert!(started.elapsed() < Duration::from_secs(5), "regex took {:?}", started.elapsed());
}

#[test]
fn timeout_interrupts_long_renders() {
    let engine = Engine::builder()
        .limits(Limits { loop_limit: 0, timeout: Some(Duration::from_millis(50)), ..Limits::default() })
        .build();
    let started = Instant::now();
    expect_kind(render(&engine, "{{ while true; end }}"), ErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn instruction_budget_interrupts_long_renders() {
    let engine =
        Engine::builder().limits(Limits { loop_limit: 0, max_instructions: Some(10_000), ..Limits::default() }).build();
    expect_kind(render(&engine, "{{ while true; x = 1; end }}"), ErrorKind::ResourceLimit);
}

#[test]
fn cancellation_stops_a_render() {
    let engine = Engine::builder().limits(Limits { loop_limit: 0, ..Limits::default() }).build();
    let template = engine.compile("{{ while true; end }}").expect("parse");
    let token = CancellationToken::new();
    let canceller = token.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        canceller.cancel();
    });
    let mut out = String::new();
    let e = template.render_to_output(&Value::Null, &mut out, Some(token)).expect_err("cancelled");
    assert_eq!(e.kind(), ErrorKind::Cancelled, "{e}");
    handle.join().expect("canceller");
}

#[test]
fn output_limit_is_enforced() {
    let engine = Engine::builder()
        .limits(Limits { output_limit: Some(100), output_limit_throws: true, ..Limits::default() })
        .build();
    expect_kind(render(&engine, "{{ for i in 1..500 }}xxxxxxxxxx{{ end }}"), ErrorKind::ResourceLimit);
}

#[test]
fn collection_size_limit_is_enforced() {
    let engine = Engine::builder()
        .limits(Limits { loop_limit: 0, max_collection_size: Some(1_000), ..Limits::default() })
        .build();
    let result = render(&engine, "{{ a = [1] * 5000; a.size }}");
    expect_kind(result, ErrorKind::ResourceLimit);
}

#[test]
fn include_recursion_is_bounded() {
    let engine = Engine::builder().loader(MemoryLoader::new().with("loop", "{{ include 'loop' }}")).build();
    let e = render(&engine, "{{ include 'loop' }}").expect_err("include depth");
    assert_eq!(e.kind(), ErrorKind::ResourceLimit, "{e}");
}

#[test]
fn include_without_loader_is_refused() {
    let engine = Engine::new();
    let e = render(&engine, "{{ include 'anything' }}").expect_err("no loader");
    assert!(matches!(e.kind(), ErrorKind::Permission | ErrorKind::Runtime), "{e}");
}

mod filesystem {
    use super::*;
    use scribra::FileSystemLoader;

    const SECRET: &str = "TOP-SECRET-CONTENT";

    fn sandbox(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("scribra-security-{}-{test}", std::process::id()));
        let root = dir.join("root");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::write(root.join("ok.txt"), "inside {{ 1 + 1 }}").expect("write");
        std::fs::write(dir.join("secret.txt"), SECRET).expect("write");
        #[cfg(unix)]
        {
            let link = root.join("escape.txt");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(dir.join("secret.txt"), &link).expect("symlink");
        }
        dir
    }

    fn engine(dir: &std::path::Path) -> Engine {
        Engine::builder().loader(FileSystemLoader::new(dir.join("root")).expect("root")).build()
    }

    #[test]
    fn loads_files_inside_the_root() {
        let dir = sandbox("inside");
        assert_eq!(render(&engine(&dir), "{{ include 'ok.txt' }}").expect("include"), "inside 2");
    }

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        let dir = sandbox("traversal");
        let engine = engine(&dir);
        for name in ["../secret.txt", "../../etc/passwd", "/etc/passwd", "sub/../../secret.txt"] {
            let e = render(&engine, &format!("{{{{ include '{name}' }}}}")).expect_err(name);
            assert!(!e.to_string().contains(SECRET), "{name}: leaked content: {e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape() {
        let dir = sandbox("symlink");
        let e = render(&engine(&dir), "{{ include 'escape.txt' }}").expect_err("symlink escape");
        assert!(!e.to_string().contains(SECRET), "{e}");
    }
}

#[test]
fn arbitrary_inputs_never_panic() {
    let engine = Engine::new();
    let samples = [
        "{{",
        "}}",
        "{{ end }}",
        "{{ for }}",
        "{{ x = }}",
        "{{ 1 +* 2 }}",
        "{{ a.b.c.d[1][2](3) }}",
        "{{ func }}",
        "{{ ret ret }}",
        "{{ $\"{ }}",
        "{{ '\\u{zz' }}",
        "{%{ unterminated",
        "{{ # }}",
        "{{ 0x }}",
        "{{ 1e }}",
        "{{ [1,2,,] }}",
        "{{ {a:} }}",
        "{{ wrap }}",
        "{{ case }}{{ when }}",
        "{{ @ }}",
        "{{ ^ }}",
        "{{ x ?? }}",
        "{{ 1..}}",
        "{{ date.parse '9999-99-99' }}",
        "{{ '%' | date.to_string }}",
        "{{ string.slice 'a' -100000 100000 }}",
        "{{ [] | array.cycle }}",
    ];
    for sample in samples {
        let _ = render(&engine, sample);
    }
}

/// The same hostile cases in HTML mode (ADR 0019). Statements cannot be
/// written inside `{{ }}` there, so loops come from `sb-for` and
/// recursion from includes; everything else is shared with text mode.
mod html_mode {
    use super::*;

    fn render_html(engine: &Engine, source: &str) -> scribra::Result<String> {
        engine.compile_html(source)?.render(&Value::Null)
    }

    #[test]
    fn nested_loops_share_the_cumulative_budget() {
        let source = r#"<p sb-for="i in 1..100"><b sb-for="j in 1..100">x</b></p>"#;
        let e = expect_kind(render_html(&Engine::new(), source), ErrorKind::ResourceLimit);
        assert!(e.to_string().contains("iteration limit"), "{e}");
    }

    #[test]
    fn expression_limits_apply() {
        let engine = Engine::new();
        let e = render_html(&engine, "<p>{{ 'abc' * 2000000000 }}</p>").expect_err("string limit");
        assert!(e.to_string().contains("LimitToString"), "{e}");
        expect_kind(
            render_html(&engine, "<p title=\"{{ (1..1000000000) | array.size }}\"></p>"),
            ErrorKind::ResourceLimit,
        );
        let e = render_html(&engine, "<p sb-text=\"2 ^ 100000000\"></p>").expect_err("bigint");
        assert_eq!(e.kind(), ErrorKind::Runtime, "{e}");
    }

    #[test]
    fn loops_over_huge_ranges_visit_only_their_window() {
        let engine = Engine::builder().limits(Limits::unlimited()).build();
        let started = Instant::now();
        let out = render_html(&engine, r#"<i sb-for="i in (1..100000000000000000000) reversed limit: 2">{{ i }}</i>"#)
            .expect("lazy loop");
        assert_eq!(out, "<i>100000000000000000000</i><i>99999999999999999999</i>");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn timeouts_cancellation_and_output_limits_stop_renders() {
        let limits = Limits { timeout: Some(Duration::from_millis(100)), ..Limits::unlimited() };
        let engine = Engine::builder().limits(limits).build();
        let started = Instant::now();
        expect_kind(render_html(&engine, "<p>{{ 0..100000000000000000000 }}</p>"), ErrorKind::Timeout);
        expect_kind(render_html(&engine, r#"<b sb-for="i in 1..100000000000">x</b>"#), ErrorKind::Timeout);
        assert!(started.elapsed() < Duration::from_secs(5));

        let engine = Engine::builder().limits(Limits { loop_limit: 0, ..Limits::default() }).build();
        let template = engine.compile_html(r#"<b sb-for="i in 1..100000000000">x</b>"#).expect("compile");
        let token = CancellationToken::new();
        let canceller = token.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            canceller.cancel();
        });
        let mut out = String::new();
        let e = template.render_to_output(&Value::Null, &mut out, Some(token)).expect_err("cancelled");
        assert_eq!(e.kind(), ErrorKind::Cancelled, "{e}");
        handle.join().expect("canceller");

        let engine = Engine::builder()
            .limits(Limits { output_limit: Some(100), output_limit_throws: true, ..Limits::default() })
            .build();
        expect_kind(render_html(&engine, r#"<b sb-for="i in 1..500">xxxxxxxxxx</b>"#), ErrorKind::ResourceLimit);
    }

    #[test]
    fn include_recursion_is_bounded_and_needs_a_loader() {
        let engine = Engine::builder().loader(MemoryLoader::new().with("loop", "{{ include 'loop' }}")).build();
        let e = render_html(&engine, "<p>{{ include 'loop' }}</p>").expect_err("include depth");
        assert_eq!(e.kind(), ErrorKind::ResourceLimit, "{e}");
        let e = render_html(&Engine::new(), "<p>{{ include 'x' }}</p>").expect_err("no loader");
        assert!(matches!(e.kind(), ErrorKind::Permission | ErrorKind::Runtime), "{e}");
        // An included template's output is escaped like any value.
        let engine = Engine::builder().loader(MemoryLoader::new().with("x", "<b>{{ 1 }}</b>")).build();
        assert_eq!(render_html(&engine, "<p>{{ include 'x' }}</p>").expect("include"), "<p>&lt;b&gt;1&lt;/b&gt;</p>");
    }

    #[test]
    fn deep_markup_is_an_error_and_small_stacks_survive() {
        let started = Instant::now();
        let e = Engine::new().compile_html(&"<div>".repeat(100_000)).expect_err("depth");
        assert_eq!(e.kind(), ErrorKind::Parse);
        let e = Engine::new().compile_html(&"<p sb-iff=\"\">x</p>".repeat(100_000)).expect_err("errors");
        assert_eq!(e.diagnostics().map(|d| d.len()), Some(100));
        assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());
        if !scribra::syntax::stack::CAN_GROW {
            return;
        }
        let handle = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let source = r#"<b sb-if="true">"#.repeat(200) + &"</b>".repeat(200);
                let out = Engine::new().compile_html(&source).expect("nested").render(&Value::Null).expect("render");
                assert_eq!(out.len(), "<b>".len() * 200 + "</b>".len() * 200);
                let e = Engine::new().compile_html(&"<div>".repeat(100_000)).expect_err("depth");
                assert_eq!(e.kind(), ErrorKind::Parse);
            })
            .expect("spawn");
        handle.join().expect("no stack overflow");
    }

    #[test]
    fn arbitrary_inputs_never_panic() {
        let engine = Engine::new();
        let samples = [
            "<",
            "<<",
            "</",
            "<!",
            "<!--",
            "<?",
            "<![CDATA[",
            "<a",
            "<a b",
            "<a b=",
            "<a b=\"",
            "<a b='x' c",
            "<p sb-if",
            "<p sb-if=\"\">",
            "<p sb-for=\"\"></p>",
            "<p sb-for=\"x\"></p>",
            "<p sb-for=\"in xs\"></p>",
            "<p sb-with></p>",
            "<p sb-attr:=\"x\"></p>",
            "<p sb-attr:a=\"\"></p>",
            "{{",
            "}}",
            "<p>{{</p>",
            "<p title=\"{{\"></p>",
            "<script>{{",
            "<script sb-raw>{{ x",
            "<template sb-else></template>",
            "<p sb-else-if=\"x\"></p>",
            "<svg><path sb-for=\"x in xs\"/></svg>",
            "<br sb-text=\"x\">",
            "</p></p></p>",
            "<p data-sb-n=\"1\"></p>",
            "<p sb-if=\"a\" data-sb-if=\"b\"></p>",
            "<a href=\"{{ x }}{{ y }}\"></a>",
            "<img srcset=\"{{ ,,, }}\">",
        ];
        for sample in samples {
            let _ = render_html(&engine, sample);
        }
    }
}

// ----------------------------------------------------------------------
// Regressions from the performance audit (docs/performance/audit.md, P0)
// ----------------------------------------------------------------------

/// Runs `f` and fails when it takes longer than `limit` (a quadratic path
/// on these inputs takes minutes).
fn within<T>(limit: Duration, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let value = f();
    let elapsed = start.elapsed();
    assert!(elapsed < limit, "took {elapsed:?}, limit {limit:?}");
    value
}

#[test]
fn long_runs_of_escape_markers_lex_in_linear_time() {
    let engine = Engine::new();
    let n = 200_000;
    // `{` followed by a long run of `%` and no second `{`: plain text
    let text = format!("{{{}", "%".repeat(n));
    let out = within(Duration::from_secs(2), || render(&engine, &text)).unwrap();
    assert_eq!(out, text);
    // an escape block whose content is full of `}` followed by `%` runs
    let body = "}%%%%%%%%".repeat(n / 8);
    let text = format!("{{%%%%%%%%{{{body}}}%%%%%%%%}}");
    within(Duration::from_secs(2), || render(&engine, &text)).unwrap();
}

#[test]
fn growing_an_array_by_index_respects_the_collection_limit() {
    let engine = Engine::builder().limits(Limits::strict()).build();
    let e = expect_kind(render(&engine, "{{ a = []; a[2000000000] = 1; a.size }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("exceeds the limit"), "{e}");
    // within the limit, the array still grows with nulls
    assert_eq!(render(&engine, "{{ a = []; a[3] = 1; a.size }}").unwrap(), "4");
}

#[test]
fn percent_scaling_that_overflows_a_double_does_not_panic() {
    let engine = Engine::new();
    // outputs checked against Scriban 7.6.1: `1.7e308 * 100` overflows a
    // double (this panicked, and `0%` printed `inf%`), .NET scales the digits
    assert_eq!(render(&engine, "{{ 1.7e308 | math.format '0E0%' }}").unwrap(), "2E310%");
    assert_eq!(render(&engine, "{{ 1.7e308 | math.format '0%' }}").unwrap(), format!("17{}%", "0".repeat(309)));
    assert_eq!(render(&engine, "{{ 1e308 | math.format '0E0%' }}").unwrap(), "1E310%");
    let fixed = render(&engine, "{{ 1e308 | math.format '0%' }}").unwrap();
    assert!(fixed.starts_with("1000") && fixed.ends_with("0%") && fixed.len() == 312, "{fixed}");
    // many percent signs scale a decimal or an int far beyond a double
    render(&engine, "{{ 1.5 | math.format '0E0%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%%' }}").unwrap();
    render(&engine, "{{ 1e300 | math.format 'P2' }}").unwrap();
}

#[test]
fn sorting_values_that_do_not_compare_is_an_error_not_a_panic() {
    let engine = Engine::new();
    for list in ["[2, 'a', 1]", "[1, 'b', 2, 'a', 3, true, 'c', 0]", "[[1], [2]]", "[{}, {}]", "[null, 1, 'x']"] {
        let source = format!("{{{{ {list} | array.sort }}}}");
        let e = render(&engine, &source).expect_err(&source);
        assert!(e.to_string().contains("Failed to compare two elements in the array."), "{source}: {e}");
    }
    // a big mixed list (where a non-total comparator is most likely to be
    // detected by the standard library's sort)
    let items: Vec<String> = (0..2000).map(|i| if i % 3 == 0 { format!("'{i}'") } else { i.to_string() }).collect();
    let source = format!("{{{{ [{}] | array.sort }}}}", items.join(","));
    assert!(render(&engine, &source).is_err());
    // comparable lists still sort; nulls go first; one non-null never compares
    assert_eq!(render(&engine, "{{ [3, null, 1.5, 2] | array.sort }}").unwrap(), "[null, 1.5, 2, 3]");
    assert_eq!(render(&engine, "{{ [null, [1], null] | array.sort | array.size }}").unwrap(), "3");
}

#[test]
fn date_offsets_with_huge_digit_runs_do_not_overflow() {
    let engine = Engine::new();
    // not a date (the offset does not fit): the result of a failed parse,
    // `01 Jan 0001` in Scriban 7.6.1 (the overflow used to wrap into a date)
    let failed = render(&engine, "{{ date.parse 'not a date' }}").unwrap();
    assert_eq!(failed, "01 Jan 0001");
    assert_eq!(render(&engine, "{{ date.parse '10:00 +99999999999999999999' }}").unwrap(), failed);
    assert_eq!(render(&engine, "{{ date.parse '10:00 +9223372036854775807' }}").unwrap(), failed);
}

#[test]
fn printing_large_arrays_and_objects_is_linear() {
    let engine = Engine::builder().limits(Limits { loop_limit: 0, ..Limits::default() }).build();
    // about 1 MiB of output, close to the default string limit
    let out =
        within(Duration::from_secs(3), || render(&engine, "{{ a = 1..150000 | array.limit 150000; a }}")).unwrap();
    assert!(out.len() > 1_000_000, "{}", out.len());
    within(Duration::from_secs(3), || {
        render(&engine, "{{ (1..150000 | array.limit 150000) | object.to_json | string.size }}")
    })
    .unwrap();
}

#[test]
fn long_format_patterns_are_linear() {
    let engine = Engine::new();
    let colons = ":".repeat(200_000);
    let slashes = "/".repeat(200_000);
    within(Duration::from_secs(3), || {
        render(&engine, &format!("{{{{ date.now | date.to_string '{colons}' | string.size }}}}"))
    })
    .unwrap();
    within(Duration::from_secs(3), || {
        render(&engine, &format!("{{{{ (date.parse_exact '' '{slashes}') ?? 'x' }}}}")).ok()
    });
    within(Duration::from_secs(3), || {
        render(&engine, &format!("{{{{ 1 | math.format 'D{}' | string.size }}}}", 900_000))
    })
    .unwrap();
    let long = "a".repeat(400_000);
    within(Duration::from_secs(3), || {
        render(&engine, &format!("{{{{ '{long}' | regex.replace 'a' 'bb' | string.size }}}}"))
    })
    .unwrap();
}

#[test]
fn json_strings_parse_in_linear_time() {
    let engine = Engine::new();
    let text = "é".repeat(300_000);
    let out = within(Duration::from_secs(3), || {
        render(&engine, &format!("{{{{ (object.from_json '\"{text}\"') | string.size }}}}"))
    })
    .unwrap();
    assert_eq!(out, "300000");
    // `\u` takes four hex digits, never a sign
    assert!(render(&engine, r#"{{ object.from_json '"\u+041"' }}"#).is_err());
}

#[test]
fn cyclic_structures_stop_without_limits() {
    let engine = Engine::builder().limits(Limits::unlimited()).build();
    let e = expect_kind(render(&engine, "{{ a = [1]; a[0] = a; a }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("stack overflow"), "{e}");
    let e =
        expect_kind(render(&engine, "{{ a = [1]; a[0] = a; b = [1]; b[0] = b; a == b }}"), ErrorKind::ResourceLimit);
    assert!(e.to_string().contains("stack overflow"), "{e}");
}

#[test]
fn many_short_lived_collections_do_not_accumulate() {
    // every call allocates an `arguments` array; the registry of render
    // collections is compacted as it grows
    let engine = Engine::builder().limits(Limits { loop_limit: 0, ..Limits::default() }).build();
    let out = render(&engine, "{{ func f(x); ret x; end; s = 0; for i in 1..200000; s = s + f(1); end; s }}").unwrap();
    assert_eq!(out, "200000");
}
