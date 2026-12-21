//! Asynchronous renders produce exactly what synchronous ones do (ADR
//! 0027), over every differential case:
//!
//! - as is: one pass, with the asynchronous bookkeeping active;
//! - behind a pending asynchronous call at the very start: the first pass
//!   then runs the whole template speculatively (skipping statements,
//!   restoring stacks, marking variables unknown) and the second one
//!   exactly. A sync engine with a synchronous function of the same name
//!   gives the expected output.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use scribra::{DateTime, Engine, Value};
use scribra_tests::differential::{OracleLoader, all_cases, oracle_model};
use scribra_tests::{describe_diff, render_like_reference};

fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        std::thread::park_timeout(Duration::from_millis(10));
    }
}

/// Pending once, then ready.
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

fn fixed_clock() -> DateTime {
    DateTime::from_unix(1_700_000_000, 0).expect("date")
}

fn render_async(engine: &Engine, input: &str, model: &Value) -> String {
    match engine.compile_named("text", input) {
        Err(e) => e.to_reference_string(),
        Ok(template) => match block_on(template.render_value_async(model)) {
            Ok(out) => out,
            Err(e) => e.to_reference_string(),
        },
    }
}

#[test]
fn asynchronous_renders_match_synchronous_ones() {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let sync_engine =
                Engine::builder().loader(OracleLoader).clock(fixed_clock).function("pause", || "").build();
            let async_engine = Engine::builder()
                .loader(OracleLoader)
                .clock(fixed_clock)
                .async_function("pause", || async {
                    YieldOnce(false).await;
                    ""
                })
                .build();
            let model = oracle_model();
            let mut checked = 0usize;
            let mut mismatches = Vec::new();
            for case in all_cases() {
                // random output differs from render to render
                if case.source.contains("random") || case.source.contains("uuid") {
                    continue;
                }
                let expected = render_like_reference(&sync_engine, &case.source, &model);
                let actual = render_async(&async_engine, &case.source, &model);
                if expected != actual {
                    mismatches.push(format!("{} (one pass): {}", case.id, describe_diff(&expected, &actual)));
                }
                let paused = format!("{{{{ pause }}}}{}", case.source);
                let expected = render_like_reference(&sync_engine, &paused, &model);
                let actual = render_async(&async_engine, &paused, &model);
                if expected != actual {
                    mismatches.push(format!("{} (two passes): {}", case.id, describe_diff(&expected, &actual)));
                }
                checked += 1;
            }
            let _ = tx.send((checked, mismatches));
        })
        .expect("thread");
    let (checked, mismatches) = rx.recv_timeout(Duration::from_secs(900)).expect("the run finished");
    assert!(checked > 20_000, "{checked} cases");
    assert!(
        mismatches.is_empty(),
        "{} of {checked} cases differ:\n{}",
        mismatches.len(),
        mismatches.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
}
