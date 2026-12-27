//! Asynchronous rendering (ADR 0027, superseding the execution model of
//! ADR 0025).
//!
//! An asynchronous render runs the ordinary synchronous interpreter inside
//! its future's `poll`, on the caller's thread. Asynchronous host functions
//! and loaders hand their futures to the render's [`AsyncRun`], which polls
//! each one once, there and then:
//!
//! - a future that is ready costs nothing more than a synchronous call;
//! - a future that is pending stops the render. When it completes, the
//!   render runs again from the start (a *pass*), and every call already
//!   answered gets its recorded answer instead of running again. Impure
//!   host functions (synchronous or not) are recorded in call order, so
//!   each runs exactly once; the clock and the random seed are recorded
//!   too, so every pass takes the same path.
//!
//! After the first pending future, the rest of that pass runs
//! *speculatively*: statements that need a value not known yet are skipped
//! (and the variables they would assign marked unknown), impure functions
//! are not called, and calls to pure functions ([`Effects::Pure`]) and
//! template loads start at once. Their futures run concurrently, so a loop
//! of independent lookups costs about two passes instead of one wait per
//! iteration. Output of a pass that did not finish is discarded: only a pass
//! that needed no pending value produces the result.
//!
//! A render that keeps stopping on impure calls would run many passes, each
//! longer than the last. After [`MAX_REPLAYS`] passes it moves, on targets
//! with threads, to a worker thread that waits for each future instead (the
//! bridge of ADR 0025). Everything else runs without threads, including on
//! `wasm32-unknown-unknown`.

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Waker};

use scribra_syntax::ast::{Expr, ExprKind, FunctionDecl, Page, Stmt, StmtKind};
use scribra_syntax::visit::{Visitor, walk_expr, walk_stmt};

use crate::bridge::{AsyncBridge, BridgeTask, Interrupted};
use crate::error::Result;
use crate::function::Effects;
use crate::limits::{CancellationToken, Deadline};
use crate::time::DateTime;
use crate::value::Value;

/// A boxed, sendable future, as returned by asynchronous host functions
/// and loaders.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Passes an asynchronous render may run before moving to a worker thread
/// (on targets with threads).
pub const MAX_REPLAYS: u32 = 8;

/// Calls an asynchronous render starts ahead of time (speculatively), at
/// most: a bound on the extra work a template can cause.
pub const MAX_PREFETCHES: usize = 1024;

/// Await targets that are not host functions.
const LOAD_TARGET: usize = 1;
const FINGERPRINT_TARGET: usize = 2;
const CLOCK_TARGET: usize = 3;
/// Identifiers of asynchronous host functions start here.
pub(crate) const FIRST_FUNCTION_ID: usize = 16;

/// What a recorded call was: its target (a host function, a loader
/// operation) and its arguments.
#[derive(Clone, Debug)]
pub(crate) struct AwaitKey {
    target: usize,
    args: Vec<Value>,
}

impl AwaitKey {
    pub(crate) fn new(target: usize, args: Vec<Value>) -> Self {
        Self { target, args }
    }

    pub(crate) fn load(path: &str) -> Self {
        Self { target: LOAD_TARGET, args: vec![Value::from(path)] }
    }

    pub(crate) fn fingerprint(path: &str) -> Self {
        Self { target: FINGERPRINT_TARGET, args: vec![Value::from(path)] }
    }

    fn hash(&self) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        self.target.hash(&mut hasher);
        let mut budget = 256usize;
        for arg in &self.args {
            hash_value(arg, &mut hasher, &mut budget);
        }
        hasher.finish()
    }

    fn matches(&self, other: &AwaitKey) -> bool {
        self.target == other.target
            && self.args.len() == other.args.len()
            && self.args.iter().zip(&other.args).all(|(a, b)| same_value(a, b, 0))
    }
}

/// Hashes a value structurally, visiting at most `budget` nodes (beyond
/// that, only lengths count).
fn hash_value(value: &Value, h: &mut impl Hasher, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    std::mem::discriminant(value).hash(h);
    match value {
        Value::Null | Value::Empty => {}
        Value::Bool(b) => b.hash(h),
        Value::Int(i) => i.hash(h),
        Value::Long(i) => i.hash(h),
        Value::BigInt(b) => b.hash(h),
        Value::Double(d) => d.to_bits().hash(h),
        Value::Float(f) => f.to_bits().hash(h),
        Value::Decimal(d) => d.hash(h),
        Value::String(s) => s.hash(h),
        Value::Char(c) => c.hash(h),
        Value::DateEnum(e) => e.hash(h),
        Value::Array(a) => {
            let items = a.to_vec();
            items.len().hash(h);
            for item in &items {
                hash_value(item, h, budget);
            }
        }
        Value::Object(o) => {
            let entries = o.entries();
            entries.len().hash(h);
            for (k, v) in &entries {
                k.hash(h);
                hash_value(v, h, budget);
            }
        }
        Value::Range(r) => format!("{r:?}").hash(h),
        Value::Function(f) => f.name().hash(h),
        Value::DateTime(d) => d.hash(h),
        Value::TimeSpan(t) => t.hash(h),
    }
}

/// Strict structural equality: same variant, same contents (unlike the
/// template's `==`, `1 == 1.0` is not the same call).
fn same_value(a: &Value, b: &Value, depth: u32) -> bool {
    if depth > 64 {
        return false;
    }
    match (a, b) {
        (Value::Null, Value::Null) | (Value::Empty, Value::Empty) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Long(x), Value::Long(y)) => x == y,
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::Double(x), Value::Double(y)) => x.to_bits() == y.to_bits(),
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::Decimal(x), Value::Decimal(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Char(x), Value::Char(y)) => x == y,
        (Value::DateEnum(x), Value::DateEnum(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.ptr_eq(y) || {
                let (x, y) = (x.to_vec(), y.to_vec());
                x.len() == y.len() && x.iter().zip(&y).all(|(a, b)| same_value(a, b, depth + 1))
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            x.ptr_eq(y) || {
                let (x, y) = (x.entries(), y.entries());
                x.len() == y.len()
                    && x.iter().zip(&y).all(|((ka, va), (kb, vb))| ka == kb && same_value(va, vb, depth + 1))
            }
        }
        (Value::Range(x), Value::Range(y)) => x == y,
        (Value::Function(x), Value::Function(y)) => x.ptr_eq(y),
        (Value::DateTime(x), Value::DateTime(y)) => x == y,
        (Value::TimeSpan(x), Value::TimeSpan(y)) => x == y,
        _ => false,
    }
}

/// A copy of a value whose collections are new: a recorded answer handed
/// to a later pass must not carry changes an earlier pass made to it.
/// Sealed collections are immutable and shared.
pub(crate) fn fresh_value(value: &Value) -> Value {
    fn copy(value: &Value, seen: &mut HashMap<usize, Value>) -> Value {
        match value {
            Value::Array(a) if !a.is_sealed() => {
                if let Some(done) = seen.get(&a.id()) {
                    return done.clone();
                }
                let out = a.shallow_clone();
                seen.insert(a.id(), Value::Array(out.clone()));
                for i in 0..out.len() {
                    if let Some(item) = out.get(i)
                        && matches!(item, Value::Array(_) | Value::Object(_))
                    {
                        let _ = out.set(i, copy(&item, seen));
                    }
                }
                if a.is_readonly() {
                    out.set_readonly(true);
                }
                Value::Array(out)
            }
            Value::Object(o) if !o.is_sealed() => {
                if let Some(done) = seen.get(&o.id()) {
                    return done.clone();
                }
                let out = o.shallow_clone();
                seen.insert(o.id(), Value::Object(out.clone()));
                for (key, item) in out.entries() {
                    if matches!(item, Value::Array(_) | Value::Object(_)) {
                        out.replace_keeping_flags(&key, copy(&item, seen));
                    }
                }
                if o.is_readonly() {
                    out.set_readonly(true);
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
    match value {
        Value::Array(_) | Value::Object(_) => copy(value, &mut HashMap::new()),
        other => other.clone(),
    }
}

/// An answer that can be recorded and handed out again.
pub(crate) trait Replayable: Clone + Send + Sync + 'static {
    /// A copy safe to hand to another pass.
    fn fresh(&self) -> Self {
        self.clone()
    }
}

impl Replayable for Value {
    fn fresh(&self) -> Self {
        fresh_value(self)
    }
}

impl Replayable for Result<Value> {
    fn fresh(&self) -> Self {
        match self {
            Ok(v) => Ok(fresh_value(v)),
            Err(e) => Err(e.clone()),
        }
    }
}

impl Replayable for std::result::Result<Option<String>, String> {}
impl Replayable for std::result::Result<Option<u64>, String> {}
impl Replayable for DateTime {}

type Memo = Arc<dyn Any + Send + Sync>;

enum State {
    Ready(Memo),
    InFlight,
}

/// A call recorded in call order (impure functions, the clock).
struct LogEntry {
    target: usize,
    fingerprint: u64,
    state: State,
}

/// A call recorded by its arguments (pure functions, loads).
struct PureEntry {
    key: AwaitKey,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Log(usize),
    Pure(u64, usize),
}

struct InFlight {
    slot: Slot,
    future: BoxFuture<Memo>,
}

/// Where a call that was not answered yet will be recorded.
pub(crate) enum Ticket {
    Log { target: usize, fingerprint: u64 },
    Pure { hash: u64, key: AwaitKey },
}

/// The answer to a lookup.
pub(crate) enum Lookup<T> {
    /// Recorded earlier.
    Ready(T),
    /// Not known yet: the statement is skipped (see the module docs).
    Suspend,
    /// Never asked: start it, then [`AsyncRun::launch`].
    Miss(Ticket),
}

/// Why an asynchronous step did not produce its answer.
#[derive(Debug)]
pub(crate) enum Halt {
    /// The answer is pending; the pass goes on speculatively.
    Suspend,
    /// The render was cancelled or timed out while a worker waited.
    Interrupted(Interrupted),
    /// A pass took another path than the one before.
    Nondeterministic(String),
}

/// The state an asynchronous render keeps across its passes: the recorded
/// answers, the futures in flight, and what a [`Context`](crate::Context)
/// needs to take the same path every time (the deadline, the random seed,
/// the templates loaded so far).
///
/// Created by [`RenderTask::new`] and given to each pass; a pass attaches
/// it to its context with [`Context::set_async`](crate::Context::set_async).
pub struct AsyncRun {
    waker: Option<Waker>,
    bridge: Option<AsyncBridge>,
    log: Vec<LogEntry>,
    cursor: usize,
    pure: HashMap<u64, Vec<PureEntry>>,
    in_flight: Vec<InFlight>,
    blocking: Option<Slot>,
    pub(crate) speculating: bool,
    prefetches: usize,
    pub(crate) seed: Option<u64>,
    pub(crate) deadline: Option<Deadline>,
    pub(crate) template_cache: HashMap<String, Arc<Page>>,
    passes: u32,
}

impl fmt::Debug for AsyncRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncRun")
            .field("passes", &self.passes)
            .field("recorded", &(self.log.len() + self.pure.values().map(Vec::len).sum::<usize>()))
            .field("in_flight", &self.in_flight.len())
            .field("speculating", &self.speculating)
            .field("threaded", &self.bridge.is_some())
            .finish()
    }
}

impl AsyncRun {
    fn new() -> Self {
        AsyncRun {
            waker: None,
            bridge: None,
            log: Vec::new(),
            cursor: 0,
            pure: HashMap::new(),
            in_flight: Vec::new(),
            blocking: None,
            speculating: false,
            prefetches: 0,
            seed: None,
            deadline: None,
            template_cache: HashMap::new(),
            passes: 0,
        }
    }

    /// How many passes have finished without a result so far.
    pub fn passes(&self) -> u32 {
        self.passes
    }

    /// The cancellation token of a render that moved to a worker thread.
    pub(crate) fn cancellation(&self) -> Option<CancellationToken> {
        self.bridge.as_ref().map(|b| b.cancellation().clone())
    }

    fn begin_pass(&mut self) {
        self.cursor = 0;
        self.speculating = false;
        self.blocking = None;
    }

    fn block(&mut self, slot: Slot) {
        if !self.speculating {
            self.blocking = Some(slot);
            self.speculating = true;
        }
    }

    fn entry_state(&self, slot: Slot) -> &State {
        match slot {
            Slot::Log(i) => &self.log[i].state,
            Slot::Pure(h, j) => &self.pure[&h][j].state,
        }
    }

    fn set_state(&mut self, slot: Slot, state: State) {
        match slot {
            Slot::Log(i) => self.log[i].state = state,
            Slot::Pure(h, j) => {
                if let Some(entry) = self.pure.get_mut(&h).and_then(|b| b.get_mut(j)) {
                    entry.state = state;
                }
            }
        }
    }

    fn ready<T: Replayable>(memo: &Memo) -> T {
        memo.downcast_ref::<T>().expect("a recorded answer has the type of its call").fresh()
    }

    /// Looks a call up. `effects` decides how it is recorded: impure calls
    /// in call order, pure ones by their arguments.
    pub(crate) fn lookup<T: Replayable>(
        &mut self,
        key: &AwaitKey,
        effects: Effects,
    ) -> std::result::Result<Lookup<T>, Halt> {
        match effects {
            Effects::Impure => {
                if self.speculating {
                    return Ok(Lookup::Suspend);
                }
                let fingerprint = key.hash();
                if self.cursor < self.log.len() {
                    let entry = &self.log[self.cursor];
                    if entry.target != key.target || entry.fingerprint != fingerprint {
                        return Err(Halt::Nondeterministic(
                            "An asynchronous render took a different path when it ran again: a host function was called with other arguments, or another function was called. Host functions marked impure, host data and the template's inputs must give the same answers during one render.".into(),
                        ));
                    }
                    let slot = Slot::Log(self.cursor);
                    return match &entry.state {
                        State::Ready(memo) => {
                            let value = Self::ready(memo);
                            self.cursor += 1;
                            Ok(Lookup::Ready(value))
                        }
                        State::InFlight => self.wait_or_suspend(slot).map(|v| match v {
                            Some(value) => {
                                self.cursor += 1;
                                Lookup::Ready(value)
                            }
                            None => Lookup::Suspend,
                        }),
                    };
                }
                Ok(Lookup::Miss(Ticket::Log { target: key.target, fingerprint }))
            }
            Effects::Pure => {
                let hash = key.hash();
                let found = self
                    .pure
                    .get(&hash)
                    .and_then(|bucket| bucket.iter().position(|e| e.key.matches(key)))
                    .map(|j| Slot::Pure(hash, j));
                if let Some(slot) = found {
                    return match self.entry_state(slot) {
                        State::Ready(memo) => Ok(Lookup::Ready(Self::ready(memo))),
                        State::InFlight => self.wait_or_suspend(slot).map(|v| v.map_or(Lookup::Suspend, Lookup::Ready)),
                    };
                }
                if self.speculating && self.prefetches >= MAX_PREFETCHES {
                    return Ok(Lookup::Suspend);
                }
                Ok(Lookup::Miss(Ticket::Pure { hash, key: key.clone() }))
            }
        }
    }

    /// A call whose future is in flight: a worker waits for it; a pass
    /// stops there (and goes on speculatively).
    fn wait_or_suspend<T: Replayable>(&mut self, slot: Slot) -> std::result::Result<Option<T>, Halt> {
        let Some(bridge) = self.bridge.clone() else {
            self.block(slot);
            return Ok(None);
        };
        let Some(index) = self.in_flight.iter().position(|f| f.slot == slot) else {
            return Err(Halt::Nondeterministic("A recorded call has no answer and no future.".into()));
        };
        let in_flight = self.in_flight.swap_remove(index);
        let deadline = self.deadline;
        let memo = bridge
            .block_on(in_flight.future, None, || deadline.and_then(|d| d.remaining()))
            .map_err(Halt::Interrupted)?;
        let value = Self::ready(&memo);
        self.set_state(slot, State::Ready(memo));
        Ok(Some(value))
    }

    fn record(&mut self, ticket: Ticket, state: State) -> Slot {
        match ticket {
            Ticket::Log { target, fingerprint } => {
                let ready = matches!(state, State::Ready(_));
                self.log.push(LogEntry { target, fingerprint, state });
                let slot = Slot::Log(self.log.len() - 1);
                if ready {
                    self.cursor += 1;
                }
                slot
            }
            Ticket::Pure { hash, key } => {
                let bucket = self.pure.entry(hash).or_default();
                bucket.push(PureEntry { key, state });
                Slot::Pure(hash, bucket.len() - 1)
            }
        }
    }

    /// Records the answer of a synchronous step (an impure host function,
    /// the clock).
    pub(crate) fn record_ready<T: Replayable>(&mut self, ticket: Ticket, value: &T) {
        self.record(ticket, State::Ready(Arc::new(value.fresh())));
    }

    /// Starts the future of a call [`Self::lookup`] missed and returns its
    /// output if it is ready at once (or, on a worker thread, once it is).
    pub(crate) fn launch<T: Replayable>(
        &mut self,
        ticket: Ticket,
        mut future: BoxFuture<T>,
    ) -> std::result::Result<T, Halt> {
        if let Some(bridge) = self.bridge.clone() {
            let deadline = self.deadline;
            let value =
                bridge.block_on(future, None, || deadline.and_then(|d| d.remaining())).map_err(Halt::Interrupted)?;
            self.record_ready(ticket, &value);
            return Ok(value);
        }
        let waker = self.waker.clone().unwrap_or_else(|| Waker::noop().clone());
        match future.as_mut().poll(&mut TaskContext::from_waker(&waker)) {
            Poll::Ready(value) => {
                self.record_ready(ticket, &value);
                Ok(value)
            }
            Poll::Pending => {
                let speculative = self.speculating;
                let slot = self.record(ticket, State::InFlight);
                let erased: BoxFuture<Memo> = Box::pin(async move { Arc::new(future.await) as Memo });
                self.in_flight.push(InFlight { slot, future: erased });
                if speculative {
                    self.prefetches += 1;
                } else {
                    self.block(slot);
                }
                Err(Halt::Suspend)
            }
        }
    }

    /// Looks up and, if needed, starts a call whose future needs no
    /// context.
    pub(crate) fn await_with<T: Replayable>(
        &mut self,
        key: AwaitKey,
        effects: Effects,
        make: impl FnOnce() -> BoxFuture<T>,
    ) -> std::result::Result<T, Halt> {
        match self.lookup::<T>(&key, effects)? {
            Lookup::Ready(value) => Ok(value),
            Lookup::Suspend => Err(Halt::Suspend),
            Lookup::Miss(ticket) => self.launch(ticket, make()),
        }
    }

    /// The clock reading of this point of the render: recorded in call
    /// order so every pass reads the same time (the context does not read
    /// the clock while speculating).
    pub(crate) fn clock(&mut self, read: impl FnOnce() -> Result<DateTime>) -> Result<DateTime> {
        let key = AwaitKey::new(CLOCK_TARGET, Vec::new());
        match self.lookup::<DateTime>(&key, Effects::Impure) {
            Ok(Lookup::Ready(time)) => Ok(time),
            Ok(Lookup::Miss(ticket)) => {
                let time = read()?;
                self.record_ready(ticket, &time);
                Ok(time)
            }
            // the clock is never in flight, and the path was the same so far
            Ok(Lookup::Suspend) | Err(_) => read(),
        }
    }

    /// Polls the futures in flight, recording the answers of those done.
    fn poll_in_flight(&mut self, cx: &mut TaskContext<'_>) {
        let mut i = 0;
        while i < self.in_flight.len() {
            if let Poll::Ready(memo) = self.in_flight[i].future.as_mut().poll(cx) {
                let done = self.in_flight.swap_remove(i);
                self.set_state(done.slot, State::Ready(memo));
            } else {
                i += 1;
            }
        }
    }

    fn can_continue(&self) -> bool {
        match self.blocking {
            None => true,
            Some(slot) => matches!(self.entry_state(slot), State::Ready(_)),
        }
    }
}

/// The future of an asynchronous render. Await it to get the render's
/// result; drop it to cancel the render.
///
/// It is `Send` when its output is, so it can be spawned on a
/// multi-threaded executor, and it works with any executor.
#[must_use = "a render task does nothing unless awaited"]
pub struct RenderTask<T> {
    state: TaskState<T>,
}

enum TaskState<T> {
    Ready(Option<T>),
    Replay(Box<Driver<T>>),
    Threaded(BridgeTask),
    Done,
}

struct Driver<T> {
    work: Box<dyn FnMut(&mut AsyncRun) -> T + Send>,
    run: AsyncRun,
    started: bool,
    timer_armed: bool,
}

impl<T> fmt::Debug for RenderTask<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match &self.state {
            TaskState::Ready(_) | TaskState::Done => "done",
            TaskState::Replay(_) => "running",
            TaskState::Threaded(_) => "running on a worker thread",
        };
        f.debug_struct("RenderTask").field("state", &state).finish()
    }
}

impl<T: Send + 'static> RenderTask<T> {
    /// A task already finished with `value`.
    pub fn ready(value: T) -> Self {
        RenderTask { state: TaskState::Ready(Some(value)) }
    }

    /// A render whose passes run `work`. Each pass builds a fresh context,
    /// attaches the run with
    /// [`Context::set_async`](crate::Context::set_async), and renders; the
    /// output of the first pass that needs no pending answer is the task's
    /// output. Nothing runs until the task is first polled.
    pub fn new(work: impl FnMut(&mut AsyncRun) -> T + Send + 'static) -> Self {
        RenderTask {
            state: TaskState::Replay(Box::new(Driver {
                work: Box::new(work),
                run: AsyncRun::new(),
                started: false,
                timer_armed: false,
            })),
        }
    }
}

// Nothing is pinned in place: the futures polled are boxed.
impl<T> Unpin for RenderTask<T> {}

const HAS_THREADS: bool = !cfg!(all(target_arch = "wasm32", target_os = "unknown"));

impl<T: Send + 'static> Future for RenderTask<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<T> {
        let this = self.get_mut();
        loop {
            match &mut this.state {
                TaskState::Ready(value) => {
                    let value = value.take().expect("RenderTask polled after completion");
                    this.state = TaskState::Done;
                    return Poll::Ready(value);
                }
                TaskState::Done => panic!("RenderTask polled after completion"),
                TaskState::Threaded(task) => {
                    return task.poll(cx).map(|outcome| {
                        this.state = TaskState::Done;
                        *outcome.downcast::<T>().expect("the task's output type")
                    });
                }
                TaskState::Replay(driver) => {
                    let run = &mut driver.run;
                    run.waker = Some(cx.waker().clone());
                    if driver.started {
                        run.poll_in_flight(cx);
                        let expired = run.deadline.is_some_and(|d| d.expired());
                        if !run.can_continue() && !expired {
                            if !driver.timer_armed
                                && let Some(at) = run.deadline.and_then(|d| d.instant())
                            {
                                timer::wake_at(at, cx.waker().clone());
                                driver.timer_armed = true;
                            }
                            return Poll::Pending;
                        }
                    }
                    driver.started = true;
                    run.begin_pass();
                    let output = (driver.work)(run);
                    if run.blocking.is_none() {
                        this.state = TaskState::Done;
                        return Poll::Ready(output);
                    }
                    drop(output);
                    run.passes += 1;
                    if HAS_THREADS && run.passes >= MAX_REPLAYS {
                        let TaskState::Replay(driver) = std::mem::replace(&mut this.state, TaskState::Done) else {
                            unreachable!()
                        };
                        let Driver { mut work, mut run, .. } = *driver;
                        this.state = TaskState::Threaded(BridgeTask::spawn(move |bridge| {
                            run.bridge = Some(bridge);
                            run.waker = None;
                            run.begin_pass();
                            Box::new(work(&mut run)) as Box<dyn Any + Send>
                        }));
                    }
                    // poll the futures again: the one that stopped the pass
                    // may be done already
                }
            }
        }
    }
}

/// The variables a statement may assign, for marking them unknown when a
/// speculative pass skips it: assignment targets (the variable at the root
/// of `a.b[c] = ...`), loop variables, capture targets and declared
/// functions. Function bodies are not entered: declaring a function runs
/// none of it.
pub(crate) fn written_variables(stmt: &Stmt, out: &mut Vec<Arc<str>>) {
    struct Writes<'a>(&'a mut Vec<Arc<str>>);

    fn root(expr: &Expr) -> Option<Arc<str>> {
        match &expr.kind {
            ExprKind::Variable(v) => Some(v.name.clone()),
            ExprKind::Member(m) => root(&m.target),
            ExprKind::Index(i) => root(&i.target),
            _ => None,
        }
    }

    impl Visitor for Writes<'_> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match &stmt.kind {
                StmtKind::For(s) => {
                    if let Some(name) = s.variable.as_ref().and_then(root) {
                        self.0.push(name);
                    }
                }
                StmtKind::Capture(s) => {
                    if let Some(name) = s.target.as_ref().and_then(root) {
                        self.0.push(name);
                    }
                }
                StmtKind::ReadOnly(v) => self.0.push(v.name.clone()),
                _ => {}
            }
            walk_stmt(self, stmt);
        }

        fn visit_expr(&mut self, expr: &Expr) {
            if let ExprKind::Assign(assign) = &expr.kind
                && let Some(name) = root(&assign.target)
            {
                self.0.push(name);
            }
            walk_expr(self, expr);
        }

        fn visit_function(&mut self, decl: &FunctionDecl) {
            if let Some(name) = &decl.name {
                self.0.push(name.name.clone());
            }
        }
    }

    Writes(out).visit_stmt(stmt);
}

/// Wakes render tasks at their deadline, so a render waiting for a host
/// future still times out. One thread for the process, started on first
/// use; never used on targets without threads.
mod timer {
    use std::collections::BinaryHeap;
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::task::Waker;
    use std::time::Instant;

    struct Entry(Instant, Waker);

    impl PartialEq for Entry {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    impl Eq for Entry {}
    impl PartialOrd for Entry {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Entry {
        // earliest first in a max-heap
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            other.0.cmp(&self.0)
        }
    }

    struct Timer {
        queue: Mutex<BinaryHeap<Entry>>,
        changed: Condvar,
    }

    fn timer() -> &'static Timer {
        static TIMER: OnceLock<Timer> = OnceLock::new();
        TIMER.get_or_init(|| {
            let started = std::thread::Builder::new().name("scribra-timer".into()).spawn(|| {
                let timer = timer();
                let mut queue = timer.queue.lock().unwrap_or_else(|p| p.into_inner());
                loop {
                    let now = Instant::now();
                    while queue.peek().is_some_and(|e| e.0 <= now) {
                        if let Some(Entry(_, waker)) = queue.pop() {
                            waker.wake();
                        }
                    }
                    queue = match queue.peek().map(|e| e.0) {
                        Some(at) => timer.changed.wait_timeout(queue, at - now).unwrap_or_else(|p| p.into_inner()).0,
                        None => timer.changed.wait(queue).unwrap_or_else(|p| p.into_inner()),
                    };
                }
            });
            // without a timer thread a waiting render just waits longer
            drop(started);
            Timer { queue: Mutex::new(BinaryHeap::new()), changed: Condvar::new() }
        })
    }

    pub(super) fn wake_at(at: Instant, waker: Waker) {
        let timer = timer();
        timer.queue.lock().unwrap_or_else(|p| p.into_inner()).push(Entry(at, waker));
        timer.changed.notify_one();
    }
}
