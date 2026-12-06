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
