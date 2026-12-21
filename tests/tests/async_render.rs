//! Asynchronous rendering (ADR 0025): asynchronous host functions and
//! loaders, cancellation, timeouts and panics. No executor crate is used:
//! `block_on` below is a minimal one, and `sleep` a future completed by a
//! timer thread, so host futures really are pending when first polled.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use scribra::{
    AsyncTemplateLoader, BoxFuture, Engine, ErrorKind, Limits, ParamInfo, ParamKind, RenderTask, Signature, Value,
    context,
};
use serde::Deserialize;

fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park_timeout(Duration::from_millis(100));
    }
}

/// Polls every task on one thread until all are done.
fn join_all<T>(tasks: Vec<RenderTask<T>>) -> Vec<T>
where
    T: Send + 'static,
{
    struct JoinAll<T> {
        tasks: Vec<Option<RenderTask<T>>>,
        outputs: Vec<Option<T>>,
    }
    impl<T> Unpin for JoinAll<T> {}
    impl<T: Send + 'static> Future for JoinAll<T> {
        type Output = Vec<T>;
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Vec<T>> {
            let this = &mut *self;
            for (task, output) in this.tasks.iter_mut().zip(this.outputs.iter_mut()) {
                if let Some(t) = task
                    && let Poll::Ready(value) = Pin::new(t).poll(cx)
                {
                    *output = Some(value);
                    *task = None;
                }
            }
            if this.tasks.iter().all(Option::is_none) {
                Poll::Ready(this.outputs.iter_mut().map(|o| o.take().expect("output")).collect())
            } else {
                Poll::Pending
            }
        }
    }
    let n = tasks.len();
    block_on(JoinAll { tasks: tasks.into_iter().map(Some).collect(), outputs: (0..n).map(|_| None).collect() })
}

/// A future completed by a timer thread.
fn sleep(duration: Duration) -> impl Future<Output = ()> + Send {
    struct Sleep(Arc<Mutex<(bool, Option<Waker>)>>);
    impl Future for Sleep {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let mut state = self.0.lock().unwrap();
            if state.0 {
                return Poll::Ready(());
            }
            state.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
    let state = Arc::new(Mutex::new((false, None::<Waker>)));
    let timer = Arc::clone(&state);
    thread::spawn(move || {
        thread::sleep(duration);
        let mut state = timer.lock().unwrap();
        state.0 = true;
        if let Some(waker) = state.1.take() {
            waker.wake();
        }
    });
    Sleep(state)
}

fn slow_engine() -> Engine {
    Engine::builder()
        .async_function("slow_double", |x: i64| async move {
            sleep(Duration::from_millis(2)).await;
            x * 2
        })
        .build()
}

#[test]
fn asynchronous_functions_are_awaited_in_order() {
    let template = slow_engine()
        .compile("{{ for i in 1..3 }}{{ slow_double i }},{{ end }}{{ x = slow_double 21 }}{{ x + 1 }}")
        .unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "2,4,6,43");
}

#[test]
fn builtins_calling_back_into_the_template_can_await() {
    let template = slow_engine()
        .compile("{{ [1, 2, 3] | array.each @slow_double | array.join ',' }}|{{ [3, 1, 2] | array.sort | array.each @slow_double | array.join ',' }}")
        .unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "2,4,6|2,4,6");
}

#[test]
fn template_functions_can_call_asynchronous_functions() {
    let template = slow_engine().compile("{{ func quad; ret (slow_double (slow_double $0)); end; quad 5 }}").unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "20");
}

#[test]
fn synchronous_renders_reject_asynchronous_functions() {
    let template = slow_engine().compile("a{{ slow_double 1 }}").unwrap();
    let error = template.render_value(&Value::Null).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Runtime);
    assert!(error.message().contains("`slow_double` is asynchronous"), "{error}");
    assert!(error.to_string().starts_with("<input>(1,5)"), "{error}");
}

#[test]
fn asynchronous_function_errors_are_host_function_errors() {
    let engine = Engine::builder()
        .async_function("fails", |name: String| async move {
            sleep(Duration::from_millis(1)).await;
            Err::<i64, _>(format!("no user {name}"))
        })
        .build();
    let error = block_on(engine.compile("{{ fails 'ada' }}").unwrap().render_value_async(&Value::Null)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::HostFunction);
    assert_eq!(error.message(), "no user ada");
    assert!(error.to_string().starts_with("<input>(1,4)"), "{error}");
}

#[test]
fn raw_asynchronous_functions_get_named_arguments() {
    let signature = Signature::new(vec![
        ParamInfo::new("name", ParamKind::String),
        ParamInfo::optional("greeting", ParamKind::String, Value::from("Hello")),
    ]);
    let engine = Engine::builder()
        .raw_async_function("greet", signature, |ctx, args| {
            let name = ctx.to_string_or_empty(args.get(0))?;
            let greeting = ctx.to_string_or_empty(args.get(1))?;
            Ok(Box::pin(async move {
                sleep(Duration::from_millis(1)).await;
                Ok(Value::from(format!("{greeting}, {name}")))
            }))
        })
        .build();
    let template = engine.compile("{{ greet 'Ada' }} / {{ greet name: 'Grace' greeting: 'Hi' }}").unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "Hello, Ada / Hi, Grace");
}

#[test]
fn many_renders_progress_concurrently_on_one_thread() {
    let engine = Engine::builder()
        .async_function("slow_double", |x: i64| async move {
            sleep(Duration::from_millis(10)).await;
            x * 2
        })
        .build();
    let template = engine.compile("{{ for i in 1..5 }}{{ slow_double id }}{{ end }}").unwrap();
    let start = Instant::now();
    let tasks: Vec<_> = (0..16).map(|id| template.render_async(&context! { id: id })).collect();
    let outputs = join_all(tasks);
    for (id, output) in outputs.into_iter().enumerate() {
        assert_eq!(output.unwrap(), (id * 2).to_string().repeat(5));
    }
    // 16 renders x 5 waits x 10 ms run concurrently (about 50 ms), not one
    // after the other (800 ms); the bound leaves room for slow CI machines
    assert!(start.elapsed() < Duration::from_millis(600), "{:?}", start.elapsed());
}

#[test]
fn render_tasks_can_move_to_another_thread() {
    let template = slow_engine().compile("{{ slow_double 4 }}").unwrap();
    let task = template.render_value_async(&Value::Null);
    let output = thread::spawn(move || block_on(task)).join().unwrap();
    assert_eq!(output.unwrap(), "8");
}

#[test]
fn scripts_and_expressions_evaluate_asynchronously() {
    #[derive(Deserialize, Debug, PartialEq)]
    struct Quote {
        total: i64,
        free: bool,
    }
    let engine = slow_engine();
    let script = engine.compile_script("t = slow_double price\n{ total: t, free: t > 100 }").unwrap();
    let quote: Quote = block_on(script.evaluate_as_async(&context! { price: 60 })).unwrap();
    assert_eq!(quote, Quote { total: 120, free: true });
    let run = engine.compile_script("for x in [1, 2]; slow_double x; end").unwrap();
    assert_eq!(block_on(run.run_value_async(&Value::Null)).unwrap(), "24");
    let rule = engine.compile_expression("(slow_double order.total) > 100").unwrap();
    let free: bool = block_on(rule.evaluate_as_async(&context! { order: { total: 70 } })).unwrap();
    assert!(free);
}

/// A remote store of templates.
struct Store {
    templates: Arc<Mutex<HashMap<String, String>>>,
    loads: Arc<AtomicUsize>,
}

impl AsyncTemplateLoader for Store {
    fn load(&self, path: &str) -> BoxFuture<Result<Option<String>, String>> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        let text = self.templates.lock().unwrap().get(path).cloned();
        Box::pin(async move {
            sleep(Duration::from_millis(1)).await;
            Ok(text)
        })
    }
}

type Templates = Arc<Mutex<HashMap<String, String>>>;

fn store_engine(templates: &[(&str, &str)]) -> (Engine, Templates, Arc<AtomicUsize>) {
    let map: HashMap<_, _> = templates.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let templates = Arc::new(Mutex::new(map));
    let loads = Arc::new(AtomicUsize::new(0));
    let engine = Engine::builder()
        .async_loader(Store { templates: templates.clone(), loads: loads.clone() })
        .function("upper", |s: String| s.to_uppercase())
        .build();
    (engine, templates, loads)
}

#[test]
fn asynchronous_loaders_serve_includes() {
    let (engine, templates, loads) =
        store_engine(&[("row", "<{{ $1 }}>"), ("page", "{{ for x in xs }}{{ include 'row' x }}{{ end }}")]);
    let template = engine.compile("{{ include 'page' }}").unwrap();
    assert_eq!(block_on(template.render_async(&context! { xs: [1, 2, 3] })).unwrap(), "<1><2><3>");
    // once per render and path, even inside a loop
    assert_eq!(loads.load(Ordering::SeqCst), 2);
    // the next render loads again (content policy), but reuses the parsed pages
    let page = block_on(engine.get_template_async("page")).unwrap();
    assert_eq!(loads.load(Ordering::SeqCst), 3);
    let again = block_on(engine.get_template_async("page")).unwrap();
    assert!(std::ptr::eq(page.page(), again.page()));
    // a change is picked up
    templates.lock().unwrap().insert("row".into(), "[{{ $1 | upper }}]".into());
    assert_eq!(block_on(template.render_async(&context! { xs: ["a"] })).unwrap(), "[A]");
}

#[test]
fn synchronous_renders_reject_asynchronous_loaders() {
    let (engine, _, _) = store_engine(&[("row", "x")]);
    let error = engine.compile("{{ include 'row' }}").unwrap().render_value(&Value::Null).unwrap_err();
    assert!(error.message().contains("The template loader is asynchronous"), "{error}");
    let error = engine.get_template("row").unwrap_err();
    assert!(error.message().contains("The template loader is asynchronous"), "{error}");
}

#[test]
fn missing_templates_of_asynchronous_loaders_are_errors() {
    let (engine, _, _) = store_engine(&[]);
    let error = block_on(engine.compile("{{ include 'nope' }}").unwrap().render_value_async(&Value::Null)).unwrap_err();
    assert_eq!(error.message(), "The result of including `nope` cannot be null");
}

/// A future that never completes, counting how often it is dropped.
struct Never(Arc<AtomicUsize>);

impl Future for Never {
    type Output = i64;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<i64> {
        Poll::Pending
    }
}

impl Drop for Never {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn the_timeout_interrupts_a_pending_host_future() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let counter = dropped.clone();
    let engine = Engine::builder()
        .limits(Limits { timeout: Some(Duration::from_millis(50)), ..Limits::default() })
        .async_function("never", move || Never(counter.clone()))
        .build();
    let start = Instant::now();
    let error = block_on(engine.compile("{{ never }}").unwrap().render_value_async(&Value::Null)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    assert_eq!(dropped.load(Ordering::SeqCst), 1, "the abandoned future is dropped");
}

#[test]
fn a_runaway_render_stops_at_its_timeout() {
    // the render runs inside `poll`: limits, not dropping the task, stop a
    // pass that never ends
    let engine = Engine::builder()
        .limits(Limits { loop_limit: 0, timeout: Some(Duration::from_millis(50)), ..Limits::default() })
        .build();
    let template = engine.compile("{{ while true; end }}").unwrap();
    let error = block_on(template.render_value_async(&Value::Null)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
}

#[test]
fn dropping_the_task_drops_pending_host_futures() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let counter = dropped.clone();
    let engine = Engine::builder().async_function("never", move || Never(counter.clone())).build();
    let mut task = engine.compile("{{ never }}").unwrap().render_value_async(&Value::Null);
    let waker = Waker::noop();
    let start = Instant::now();
    while dropped.load(Ordering::SeqCst) == 0 {
        assert!(Pin::new(&mut task).poll(&mut Context::from_waker(waker)).is_pending());
        if start.elapsed() > Duration::from_millis(20) {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
    drop(task);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn a_panicking_host_future_panics_in_the_awaiting_task() {
    let engine = Engine::builder()
        .async_function("boom", || async {
            sleep(Duration::from_millis(1)).await;
            if true {
                panic!("host future failed");
            }
            0i64
        })
        .build();
    let template = engine.compile("{{ boom }}").unwrap();
    let panic =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| block_on(template.render_value_async(&Value::Null))))
            .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"host future failed"));
    // the engine keeps working
    let engine = slow_engine();
    let output = block_on(engine.compile("{{ slow_double 2 }}").unwrap().render_value_async(&Value::Null));
    assert_eq!(output.unwrap(), "4");
}

#[test]
fn a_panicking_synchronous_function_panics_in_the_awaiting_task() {
    let engine = Engine::builder()
        .function("boom", || -> i64 {
            panic!("sync host function failed");
        })
        .build();
    let template = engine.compile("{{ boom }}").unwrap();
    let panic =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| block_on(template.render_value_async(&Value::Null))))
            .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"sync host function failed"));
}

#[test]
fn model_errors_are_reported_at_once() {
    let template = slow_engine().compile("x").unwrap();
    let error = block_on(template.render_async(&42)).unwrap_err();
    assert!(error.message().contains("The model must be an object"), "{error}");
}

#[test]
fn synchronous_features_work_in_asynchronous_renders() {
    let engine =
        Engine::builder().loader(scribra::MemoryLoader::new().with("p", "[{{ $1 }}]").with("q", "<{{ x }}>")).build();
    let template = engine.compile("{{ include 'p' 1 }}{{ 'a,b' | string.split ',' | array.size }}").unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "[1]2");
    let template = block_on(engine.get_template_async("q")).unwrap();
    assert_eq!(template.render(&context! { x: 5 }).unwrap(), "<5>");
}

/// A host function counting its calls.
fn counter() -> (Arc<AtomicUsize>, impl Fn() -> usize) {
    let calls = Arc::new(AtomicUsize::new(0));
    let read = calls.clone();
    (calls, move || read.load(Ordering::SeqCst))
}

#[test]
fn impure_functions_run_once_however_many_passes() {
    let (sync_calls, sync_count) = counter();
    let (async_calls, async_count) = counter();
    let engine = Engine::builder()
        .function("tick", move |x: i64| {
            sync_calls.fetch_add(1, Ordering::SeqCst);
            x
        })
        .async_function("slow_tick", move |x: i64| {
            async_calls.fetch_add(1, Ordering::SeqCst);
            async move {
                sleep(Duration::from_millis(2)).await;
                x * 10
            }
        })
        .build();
    let template = engine
        .compile("{{ tick 1 }}{{ slow_tick 1 }}{{ tick 2 }}{{ slow_tick 2 }}{{ tick 3 }}{{ slow_tick 3 }}")
        .unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "110220330");
    assert_eq!(sync_count(), 3);
    assert_eq!(async_count(), 3);
}

#[test]
fn ready_futures_need_no_extra_pass() {
    let (calls, count) = counter();
    let engine = Engine::builder()
        .function("tick", move || calls.fetch_add(1, Ordering::SeqCst) as i64)
        .async_function("ready", |x: i64| async move { x + 1 })
        .build();
    let template = engine.compile("{{ for i in 1..50 }}{{ ready i }}{{ tick }}{{ end }}").unwrap();
    let output = block_on(template.render_value_async(&Value::Null)).unwrap();
    assert!(output.starts_with("2031"), "{output}");
    assert_eq!(count(), 50);
}

#[test]
fn pure_functions_run_concurrently_and_are_shared() {
    let (calls, count) = counter();
    let engine = Engine::builder()
        .pure_async_function("find", move |id: i64| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                sleep(Duration::from_millis(20)).await;
                format!("<{id}>")
            }
        })
        .build();
    let template =
        engine.compile("{{ for id in ids }}{{ u = find id }}{{ u }}{{ end }}|{{ find 3 }}{{ find 3 }}").unwrap();
    let ids: Vec<i64> = (1..=20).collect();
    let start = Instant::now();
    let output = block_on(template.render_async(&context! { ids: ids })).unwrap();
    let expected: String = (1..=20).map(|i| format!("<{i}>")).collect::<String>() + "|<3><3>";
    assert_eq!(output, expected);
    // one call per distinct id, all started together: about one wait, not 20
    assert_eq!(count(), 20);
    assert!(start.elapsed() < Duration::from_millis(20 * 10), "{:?}", start.elapsed());
}

#[test]
fn speculation_never_calls_impure_functions_on_guesses() {
    let audits = Arc::new(Mutex::new(Vec::new()));
    let log = audits.clone();
    let engine = Engine::builder()
        .pure_async_function("role_of", |id: i64| async move {
            sleep(Duration::from_millis(2)).await;
            if id == 1 { "admin" } else { "user" }
        })
        .function("audit", move |what: String| {
            log.lock().unwrap().push(what);
            ""
        })
        .build();
    let template = engine
        .compile("{{ for id in [1, 2] }}{{ r = role_of id }}{{ if r == 'admin' }}{{ audit 'admin ' + id }}{{ else }}{{ audit 'user ' + id }}{{ end }}{{ end }}")
        .unwrap();
    block_on(template.render_value_async(&Value::Null)).unwrap();
    assert_eq!(*audits.lock().unwrap(), vec!["admin 1".to_string(), "user 2".to_string()]);
}

#[test]
fn clock_and_random_numbers_are_stable_across_passes() {
    let records = Arc::new(Mutex::new(Vec::new()));
    let log = records.clone();
    let ticks = Arc::new(AtomicUsize::new(0));
    let engine = Engine::builder()
        .clock(move || {
            let n = ticks.fetch_add(1, Ordering::SeqCst) as i64;
            scribra::DateTime::from_unix(n, 0).unwrap()
        })
        .function("record", move |v: Value| {
            log.lock().unwrap().push(format!("{v:?}"));
            ""
        })
        .async_function("slow_double", |x: i64| async move {
            sleep(Duration::from_millis(2)).await;
            x * 2
        })
        .build();
    let template = engine
        .compile("{{ record (math.random 0 1000000000) }}{{ record date.now.second }}{{ slow_double 1 }}{{ record (math.random 0 1000000000) }}{{ record date.now.second }}{{ slow_double 2 }}")
        .unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "24");
    let records = records.lock().unwrap();
    assert_eq!(records.len(), 4, "{records:?}");
    // each reading happened once: consecutive ticks of the test clock
    let second = |r: &str| r.trim_start_matches("Int(").trim_end_matches(')').parse::<i64>().unwrap();
    assert_eq!(second(&records[3]), second(&records[1]) + 1, "{records:?}");
}

#[test]
fn host_results_are_fresh_in_every_pass() {
    let engine = Engine::builder()
        .async_function("get_list", || async {
            sleep(Duration::from_millis(1)).await;
            vec![Value::from(1), Value::from(2)]
        })
        .async_function("slow_double", |x: i64| async move {
            sleep(Duration::from_millis(1)).await;
            x * 2
        })
        .build();
    let template =
        engine.compile("{{ a = get_list; a[0] = a[0] + 10 }}{{ x = slow_double 1 }}{{ a | array.join ',' }}").unwrap();
    assert_eq!(block_on(template.render_value_async(&Value::Null)).unwrap(), "11,2");
}

#[test]
fn nondeterministic_hosts_are_reported() {
    let (calls, _) = counter();
    let engine = Engine::builder()
        // wrongly declared pure: it answers differently in every pass
        .pure_function("next", move || calls.fetch_add(1, Ordering::SeqCst) as i64)
        .function("log_it", |_: i64| "")
        .async_function("slow_double", |x: i64| async move {
            sleep(Duration::from_millis(1)).await;
            x * 2
        })
        .build();
    let template = engine.compile("{{ log_it (next) }}{{ slow_double 1 }}").unwrap();
    let error = block_on(template.render_value_async(&Value::Null)).unwrap_err();
    assert!(error.message().contains("took a different path"), "{error}");
}

#[test]
fn many_impure_waits_move_to_a_worker_and_stay_exact() {
    let (calls, count) = counter();
    let engine = Engine::builder()
        .async_function("slow_tick", move |x: i64| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                sleep(Duration::from_millis(1)).await;
                x
            }
        })
        .function("thread_name", || std::thread::current().name().unwrap_or("").to_string())
        .build();
    let template = engine.compile("{{ for i in 1..30 }}{{ slow_tick i }},{{ end }}{{ thread_name }}").unwrap();
    let output = block_on(template.render_value_async(&Value::Null)).unwrap();
    let expected: String = (1..=30).map(|i| format!("{i},")).collect::<String>() + "scribra-render";
    // after `MAX_REPLAYS` passes the render finished on a worker thread
    assert_eq!(output, expected);
    assert_eq!(count(), 30);
}
