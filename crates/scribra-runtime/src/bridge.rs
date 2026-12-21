//! The worker-thread bridge (ADR 0025), kept as the fallback of
//! asynchronous rendering (ADR 0027) for renders that run too many passes.
//!
//! The synchronous interpreter runs on a worker thread. When it needs a
//! future's output, the worker hands the future to the render's task and
//! waits; the task polls it inside the caller's own `poll`, so it runs on
//! the caller's executor, and sends the output back. Worker threads are kept
//! in a small pool and reused. Dropping the task cancels the render.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::Duration;

use crate::limits::CancellationToken;

use crate::task::BoxFuture;

/// Why [`AsyncBridge::block_on`] returned without a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interrupted {
    /// The render's [`RenderTask`] was dropped, or its cancellation token
    /// was cancelled.
    Cancelled,
    /// The render's timeout expired while waiting.
    Timeout,
}

type Job = BoxFuture<()>;
pub(crate) type Outcome = Box<dyn Any + Send>;

struct State {
    /// A host future submitted by the worker, not yet taken by the task,
    /// with its generation.
    job: Option<(u64, Job)>,
    /// The result of the submitted future, once it is ready.
    reply: Option<Outcome>,
    /// Numbers the submitted futures, so a late reply to an abandoned
    /// future is never taken for the reply to the next one.
    generation: u64,
    /// The future the worker is waiting for (`None`: it waits for none).
    outstanding: Option<u64>,
    /// The waker of the task's last poll.
    waker: Option<Waker>,
    /// The render's result (or panic), once the worker is done.
    done: Option<std::thread::Result<Outcome>>,
    /// The task was dropped: nobody will poll host futures any more.
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    replied: Condvar,
    cancel: CancellationToken,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // nothing panics while holding the lock; recover anyway
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The worker side of a threaded render: lets it wait for a future polled
/// by the render's task.
#[derive(Clone)]
pub(crate) struct AsyncBridge(Arc<Shared>);

impl fmt::Debug for AsyncBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncBridge").finish_non_exhaustive()
    }
}

/// How often a waiting worker re-checks a cancellation token it cannot be
/// notified about, and the timeout.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

impl AsyncBridge {
    /// The token cancelled when the render's task is dropped.
    pub(crate) fn cancellation(&self) -> &CancellationToken {
        &self.0.cancel
    }

    /// Runs `future` on the render's task and waits for its output.
    ///
    /// `cancel` is checked while waiting, and `remaining` returns the time
    /// left before the render's timeout (`None`: no timeout); it is called
    /// again after each wake-up.
    pub(crate) fn block_on<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
        cancel: Option<&CancellationToken>,
        remaining: impl Fn() -> Option<Duration>,
    ) -> Result<T, Interrupted> {
        let shared = Arc::clone(&self.0);
        let mut state = self.0.lock();
        if state.closed {
            return Err(Interrupted::Cancelled);
        }
        state.generation += 1;
        let generation = state.generation;
        state.outstanding = Some(generation);
        state.reply = None;
        let job_shared = Arc::clone(&shared);
        state.job = Some((
            generation,
            Box::pin(async move {
                let output = future.await;
                let mut state = job_shared.lock();
                if state.outstanding == Some(generation) {
                    state.reply = Some(Box::new(output));
                    job_shared.replied.notify_all();
                }
            }),
        ));
        // wake the task outside the lock: a waker may run executor code
        let waker = state.waker.take();
        drop(state);
        if let Some(waker) = waker {
            waker.wake();
        }
        let mut state = self.0.lock();
        loop {
            if let Some(reply) = state.reply.take() {
                state.outstanding = None;
                return Ok(*reply.downcast::<T>().expect("the reply has the type of the submitted future"));
            }
            let interrupted =
                if state.closed || self.0.cancel.is_cancelled() || cancel.is_some_and(|c| c.is_cancelled()) {
                    Some(Interrupted::Cancelled)
                } else if remaining().is_some_and(|left| left.is_zero()) {
                    Some(Interrupted::Timeout)
                } else {
                    None
                };
            if let Some(interrupted) = interrupted {
                // abandon the future: the task drops it on its next poll
                state.outstanding = None;
                let unpolled = state.job.take();
                let waker = state.waker.take();
                drop(state);
                drop(unpolled);
                if let Some(waker) = waker {
                    waker.wake();
                }
                return Err(interrupted);
            }
            let wait = remaining().map_or(POLL_INTERVAL, |left| left.min(POLL_INTERVAL));
            state = self.0.replied.wait_timeout(state, wait).unwrap_or_else(|p| p.into_inner()).0;
        }
    }
}

/// A render running on a worker thread (the fallback of ADR 0027): polled
/// by its [`RenderTask`](crate::RenderTask), it runs the host futures the
/// worker hands over and returns the worker's result.
pub(crate) struct BridgeTask {
    shared: Arc<Shared>,
    current: Option<(u64, Job)>,
}

impl BridgeTask {
    /// Starts `work` on a worker thread. It receives the bridge to wait for
    /// host futures with. A panic in `work` is resumed in [`Self::poll`].
    pub(crate) fn spawn(work: impl FnOnce(AsyncBridge) -> Outcome + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                job: None,
                reply: None,
                generation: 0,
                outstanding: None,
                waker: None,
                done: None,
                closed: false,
            }),
            replied: Condvar::new(),
            cancel: CancellationToken::new(),
        });
        let worker_shared = Arc::clone(&shared);
        pool::run(Box::new(move || {
            let bridge = AsyncBridge(Arc::clone(&worker_shared));
            let result = catch_unwind(AssertUnwindSafe(|| work(bridge)));
            let mut state = worker_shared.lock();
            state.done = Some(result);
            let unpolled = state.job.take();
            let waker = state.waker.take();
            drop(state);
            drop(unpolled);
            if let Some(waker) = waker {
                waker.wake();
            }
        }));
        BridgeTask { shared, current: None }
    }

    pub(crate) fn poll(&mut self, cx: &mut TaskContext<'_>) -> Poll<Outcome> {
        let shared = &self.shared;
        let current = &mut self.current;
        loop {
            let mut state = shared.lock();
            // host futures are dropped outside the lock
            let mut stale = None;
            if let Some(done) = state.done.take() {
                drop(state);
                *current = None;
                return match done {
                    Ok(value) => Poll::Ready(value),
                    Err(panic) => resume_unwind(panic),
                };
            }
            if let Some(job) = state.job.take() {
                // a new future replaces any the worker abandoned
                stale = current.replace(job);
            } else if current.as_ref().is_some_and(|(generation, _)| state.outstanding != Some(*generation)) {
                // the worker stopped waiting for it (timeout, cancellation)
                stale = current.take();
            }
            match state.waker.as_ref() {
                Some(waker) if waker.will_wake(cx.waker()) => {}
                _ => state.waker = Some(cx.waker().clone()),
            }
            drop(state);
            drop(stale);
            let Some((_, job)) = current.as_mut() else { return Poll::Pending };
            match catch_unwind(AssertUnwindSafe(|| job.as_mut().poll(cx))) {
                Ok(Poll::Ready(())) => *current = None,
                Ok(Poll::Pending) => return Poll::Pending,
                Err(panic) => {
                    // the host future panicked: stop the worker, re-raise here
                    *current = None;
                    let mut state = shared.lock();
                    state.closed = true;
                    shared.cancel.cancel();
                    shared.replied.notify_all();
                    drop(state);
                    resume_unwind(panic);
                }
            }
        }
    }
}

impl Drop for BridgeTask {
    fn drop(&mut self) {
        self.current = None;
        let mut state = self.shared.lock();
        state.closed = true;
        let unpolled = state.job.take();
        self.shared.cancel.cancel();
        self.shared.replied.notify_all();
        drop(state);
        drop(unpolled);
    }
}

/// Reused worker threads.
mod pool {
    use super::*;

    type Work = Box<dyn FnOnce() + Send>;

    /// Idle workers kept at most.
    const MAX_IDLE: usize = 16;
    /// An idle worker exits after this long without work.
    const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

    struct Idle {
        next_id: u64,
        workers: Vec<(u64, Sender<Work>)>,
    }

    static IDLE: Mutex<Idle> = Mutex::new(Idle { next_id: 0, workers: Vec::new() });

    fn idle() -> MutexGuard<'static, Idle> {
        IDLE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn run(mut work: Work) {
        loop {
            let worker = idle().workers.pop();
            let Some((_, sender)) = worker else { break };
            match sender.send(work) {
                Ok(()) => return,
                // that worker timed out meanwhile: try the next one
                Err(mpsc::SendError(returned)) => work = returned,
            }
        }
        let (sender, receiver) = mpsc::channel::<Work>();
        let id = {
            let mut idle = idle();
            idle.next_id += 1;
            idle.next_id
        };
        std::thread::Builder::new()
            .name("scribra-render".into())
            .spawn(move || {
                let mut work = Some(work);
                while let Some(job) = work.take() {
                    job();
                    {
                        let mut idle = idle();
                        if idle.workers.len() >= MAX_IDLE {
                            return;
                        }
                        idle.workers.push((id, sender.clone()));
                    }
                    match receiver.recv_timeout(IDLE_TIMEOUT) {
                        Ok(next) => work = Some(next),
                        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                            idle().workers.retain(|(other, _)| *other != id);
                            // work may have been sent between the timeout
                            // and the removal
                            work = receiver.try_recv().ok();
                        }
                    }
                }
            })
            .expect("failed to start a render thread");
    }
}
