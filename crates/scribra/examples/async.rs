//! Asynchronous rendering: an asynchronous host function and an
//! asynchronous template loader, awaited on the caller's executor.
//!
//! Scribra works with any executor (tokio, async-std, smol, ...). To stay
//! dependency-free this example uses a tiny one, `block_on`, and simulates
//! I/O with a future that a timer thread completes.
//!
//! Run with `cargo run -p scribra --example async --features async`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::Duration;

use scribra::{AsyncTemplateLoader, BoxFuture, Engine, context};

/// Templates kept in a (simulated) remote store.
struct RemoteStore {
    templates: HashMap<String, String>,
}

impl AsyncTemplateLoader for RemoteStore {
    fn load(&self, path: &str) -> BoxFuture<Result<Option<String>, String>> {
        let text = self.templates.get(path).cloned();
        Box::pin(async move {
            sleep(Duration::from_millis(5)).await; // the network round trip
            Ok(text)
        })
    }
}

fn main() -> scribra::Result<()> {
    let store = RemoteStore {
        templates: HashMap::from([("user_card".to_string(), "<b>{{ user.name }}</b> ({{ user.plan }})".to_string())]),
    };
    let engine = Engine::builder()
        .async_loader(store)
        // a (simulated) database query: pure, so the three lookups of the
        // loop run concurrently
        .pure_async_function("find_user", |id: i64| async move {
            sleep(Duration::from_millis(5)).await;
            scribra::to_value(&serde_json::json!({ "name": format!("user {id}"), "plan": "pro" }))
        })
        .build();

    let template =
        engine.compile("{{ for id in ids }}{{ user = find_user id }}{{ include 'user_card' }}\n{{ end }}")?;
    let output = block_on(template.render_async(&context! { ids: [1, 2, 3] }))?;
    print!("{output}");
    assert!(output.starts_with("<b>user 1</b> (pro)\n"));
    Ok(())
}

/// A future completed by a timer thread.
fn sleep(duration: Duration) -> impl Future<Output = ()> + Send {
    struct Sleep {
        state: Arc<Mutex<(bool, Option<Waker>)>>,
    }
    impl Future for Sleep {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let mut state = self.state.lock().unwrap();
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
    Sleep { state }
}

/// Runs a future to completion on the current thread.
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
        thread::park();
    }
}
