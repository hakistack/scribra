//! Per-render execution state: variable scopes, output stack, limits.
//!
//! A [`Context`] is created for each render or evaluation from a shared,
//! immutable [`Environment`] (builtins, options, loader, hooks). It owns all
//! mutable state, so a compiled template can be rendered concurrently from
//! many threads, each with its own context.
//!
//! Scopes follow the reference engine exactly (see
//! `docs/runtime-semantics.md`):
//!
//! * a stack of **global contexts**; the bottom one holds the builtins, the
//!   next one the render's global object;
//! * a stack of **function contexts** pushed by user-function calls;
//! * a stack of **local contexts** for `$` variables;
//! * each context also has a stack of **loop stores** for loop variables.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

use scribra_syntax::ast::{Page, Variable, VariableScope};
use scribra_syntax::{ParserOptions, SourceFile, Span};

thread_local! {
    /// Empty placeholder source swapped into `Context::source` while a `Raw`
    /// statement borrows the active source. Thread-local so creating a context
    /// allocates nothing and touches no cross-thread reference count.
    static PLACEHOLDER_SOURCE: SourceFile = SourceFile::new("<input>", "");
}

use crate::error::{ErrorKind, Result, RuntimeError};
use crate::function::Function;
use crate::limits::{CancellationToken, Capabilities, Deadline, Limits, Options};
use crate::loader::TemplateLoader;
use crate::output::Output;
use crate::time::DateTime;
use crate::value::{Array, Object, Range, Value, WeakCollection};

/// Formats a date for output (installed by the standard library, which
/// honors `date.format`).
pub type DateFormatter = dyn Fn(&mut Context<'_>, DateTime) -> Result<String> + Send + Sync;

/// Formats the numbers and dates of a value (see [`Context::to_string_with`]);
/// `None` for the values it leaves to the default conversion.
pub type ScalarFormatter = dyn Fn(&mut Context<'_>, &Value) -> Result<Option<String>> + Send + Sync;

/// Returns the current time for `date.now`.
pub type Clock = dyn Fn() -> DateTime + Send + Sync;

/// Shared, immutable configuration used to create contexts.
#[derive(Clone)]
pub struct Environment {
    /// The builtin global object (`string`, `array`, `include`, ...). It is
    /// frozen so renders cannot alter it.
    pub builtins: Object,
    /// Language behavior.
    pub options: Options,
    /// Resource budgets.
    pub limits: Limits,
    /// Granted capabilities.
    pub capabilities: Capabilities,
    /// Loader for `include`.
    pub loader: Option<Arc<dyn TemplateLoader>>,
    /// Asynchronous loader for `include`, used when [`Self::loader`] is
    /// `None` and only by asynchronous renders (ADR 0025).
    pub async_loader: Option<Arc<dyn crate::loader::AsyncTemplateLoader>>,
    /// Clock for `date.now` (defaults to the system clock in UTC).
    pub clock: Option<Arc<Clock>>,
    /// Date formatter used when a date is written to the output.
    pub date_formatter: Option<Arc<DateFormatter>>,
    /// Parser options for included templates.
    pub include_parser_options: ParserOptions,
    /// Builtin namespaces copied for each render so templates can change
    /// their writable members (like `date.format`) without affecting other
    /// renders. Every other builtin object stays shared and frozen.
    pub per_render_namespaces: Vec<Arc<str>>,
    /// Compiled included templates kept across renders, kept up to date as
    /// the loader's [`CachePolicy`](crate::CachePolicy) says (`None`: each
    /// render loads and parses its includes).
    pub include_cache: Option<Arc<crate::include::IncludeCache>>,
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Environment")
            .field("options", &self.options)
            .field("limits", &self.limits)
            .field("capabilities", &self.capabilities)
            .field("has_loader", &self.loader.is_some())
            .field("has_async_loader", &self.async_loader.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            builtins: Object::new(),
            options: Options::default(),
            limits: Limits::default(),
            capabilities: Capabilities::default(),
            loader: None,
            async_loader: None,
            clock: None,
            date_formatter: None,
            include_parser_options: ParserOptions::default(),
            per_render_namespaces: Vec::new(),
            include_cache: None,
        }
    }
}

/// Loop/return state after a statement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flow {
    /// Normal execution.
    #[default]
    None,
    /// `break`.
    Break,
    /// `continue`.
    Continue,
    /// `ret`.
    Return,
}

#[derive(Debug, Default)]
struct VarCtx {
    local: Option<Object>,
    loops: Vec<LoopStore>,
    hide_parent: bool,
}

/// Deferred call arguments (`$`, `$$`) of a script-function frame, kept
/// unboxed until the function actually reads `$` / `$$` or accesses a local
/// variable. Indexing `$0`, `$1`, ... reads `values` directly without
/// allocating an `Array` or `Object`.
#[derive(Debug)]
struct PendingArgs {
    values: Vec<Value>,
    spans: Vec<Span>,
    named: Option<Object>,
    block: Option<Function>,
}

#[derive(Debug, Default)]
struct LocalCtx {
    local: RefCell<Option<Object>>,
    loops: Vec<LoopStore>,
    pending: RefCell<Option<PendingArgs>>,
    /// Kept when `pending` is materialized so `spans` still returns to the pool.
    saved_spans: RefCell<Option<Vec<Span>>>,
    /// Keeps track of lazily created `$` array so `pop_local` can register it
    /// for cycle breaking if it escaped.
    materialized_args: RefCell<Option<Array>>,
}

impl LocalCtx {
    fn materialize_if_pending(&self) {
        let Some(p) = self.pending.borrow_mut().take() else {
            return;
        };
        let mut local = self.local.borrow_mut();
        let obj = local.get_or_insert_with(Object::new);
        let arguments = Array::from_vec(p.values);
        if let Some(named) = &p.named {
            for (k, v) in named.entries() {
                let _ = arguments.set_member(&k, v);
            }
        }
        arguments.set_readonly(true);
        let _ = obj.set_with(Arc::from(""), Value::Array(arguments.clone()), true);
        if let Some(block) = p.block {
            let _ = obj.set_with(Arc::from("$"), Value::Function(block), true);
        }
        *self.saved_spans.borrow_mut() = Some(p.spans);
        *self.materialized_args.borrow_mut() = Some(arguments);
    }

    fn ensure_object(&self) -> Object {
        self.materialize_if_pending();
        self.local.borrow_mut().get_or_insert_with(Object::new).clone()
    }
}

/// The variables of one loop level: the loop variable and the `for`,
/// `tablerow` or `while` state. They belong to the render and are never
/// shared or handed to a template as a collection, so they need no lock:
/// a variable read inside a loop, found here or not, takes none.
#[derive(Debug, Default)]
struct LoopStore {
    /// Most loops bind a single variable (the loop variable itself); storing it
    /// inline avoids allocating a `Vec` on every loop entry.
    first: Option<(Arc<str>, Value)>,
    extra: Vec<(Arc<str>, Value)>,
    /// The loop state object, allocated and written lazily ([`LoopState`]).
    state: RefCell<Option<LoopState>>,
}

/// A loop's state (`for`, `tablerow`, `while`) and the members of the
/// current iteration. Until a template first reads the state variable no
/// `Object` is allocated at all; the first read creates it and writes the
/// current members, and from then on every iteration updates it as it
/// starts (since the object may be held elsewhere, e.g. `x = for`).
#[derive(Debug)]
struct LoopState {
    name: &'static str,
    length: i64,
    object: Option<Object>,
    pending: Option<LoopMembers>,
    /// The object's version once the members are in place, for
    /// [`Object::overwrite_at`].
    shape: Option<u64>,
    read: bool,
    /// The current iteration, for [`Context::loop_member`].
    current: Option<LoopMembers>,
    reads: Option<LoopReads>,
}

/// How a `for` or `tablerow` loop enumerates its collection, for the
/// members the reference engine computes when they are read: `last` moves
/// the enumerator, `length` and `rindex` count the items, once per loop.
#[derive(Debug)]
pub(crate) struct LoopReads {
    pub(crate) source: Value,
    /// The loop statement.
    pub(crate) span: Span,
    /// Items of the source when the loop started.
    pub(crate) total: usize,
    pub(crate) skip: usize,
    pub(crate) take: Option<usize>,
    pub(crate) reversed: bool,
    /// The source's version when the loop started, when a change makes
    /// moving to the next item fail.
    pub(crate) version: Option<u64>,
    /// The item after the current one, once `last` fetched it.
    pub(crate) next: Option<Option<Value>>,
    /// The length, once counted.
    pub(crate) length: Option<i64>,
}

impl LoopReads {
    /// Loop steps for the items `offset` and `reversed` visit before the
    /// first one the loop gets, of a source of `total` items.
    pub(crate) fn hidden_steps(&self, total: usize) -> usize {
        match (self.take, self.reversed) {
            (Some(0), _) => 0,
            (_, true) => total,
            (_, false) => self.skip.min(total),
        }
    }

    /// Counts the items the loop visits on the source as it is now. The
    /// reference engine enumerates it again, one loop step per item, unless
    /// it is a collection that knows its size.
    fn count(&self, ctx: &mut Context<'_>, span: Span) -> Result<usize> {
        let total = match &self.source {
            Value::Array(a) => a.len(),
            Value::Object(o) => o.len(),
            _ => self.total,
        };
        let remaining = total.saturating_sub(self.skip);
        let length = self.take.map_or(remaining, |t| t.min(remaining));
        let direct = self.skip == 0 && !self.reversed && self.take.is_none();
        if !direct || matches!(self.source, Value::Range(_)) {
            crate::ops::step_items(ctx, self.span, self.hidden_steps(total) as u64)?;
            crate::ops::step_items(ctx, span, length as u64)?;
        }
        Ok(length)
    }
}

/// The members a loop iteration sets on its state object, kept as plain
/// numbers until they are written (nothing to drop when an iteration
/// replaces the pending ones).
#[derive(Debug, Clone, Copy)]
pub(crate) struct LoopMembers {
    pub(crate) index: i64,
    pub(crate) last: bool,
    pub(crate) rindex: i64,
    pub(crate) changed: bool,
    /// `tablerow`: the column (`col`, `col0`) and whether it is the last.
    pub(crate) column: Option<(i64, bool)>,
}

impl LoopMembers {
    /// `index`, `first`, `even`, `odd`, `last`, `rindex`, `changed`.
    fn step(&self) -> [Value; 7] {
        let index = self.index;
        [
            Value::Int(index),
            Value::Bool(index == 0),
            Value::Bool(index % 2 == 0),
            Value::Bool(index % 2 == 1),
            Value::Bool(self.last),
            Value::Int(self.rindex),
            Value::Bool(self.changed),
        ]
    }

    /// Writes the members: one lock, and, after the first time, no key
    /// compared or allocated while the members sit after `length`, in this
    /// order, as the first write put them.
    fn write(self, object: &Object, shape: &mut Option<u64>) {
        let step = match *shape {
            Some(version) => object.overwrite_at(version, 1, self.step()).err(),
            None => Some(self.step()),
        };
        if let Some([index, first, even, odd, last, rindex, changed]) = step {
            object.insert_many([
                ("index", index),
                ("first", first),
                ("even", even),
                ("odd", odd),
                ("last", last),
                ("rindex", rindex),
                ("changed", changed),
            ]);
            *shape = Some(object.version());
        }
        if let Some((column, column_last)) = self.column {
            object.insert_many([
                ("col", Value::Int(column)),
                ("col0", Value::Int(column)),
                ("col_first", Value::Bool(column == 0)),
                ("col_last", Value::Bool(column_last)),
            ]);
            *shape = Some(object.version());
        }
    }
}

impl LoopStore {
    #[inline]
    fn with_get<R>(&self, name: &str, f: impl FnOnce(&Value) -> R) -> Option<R> {
        if let Some((k, v)) = &self.first
            && crate::value::same_name(k, name)
        {
            return Some(f(v));
        }
        for (k, v) in &self.extra {
            if crate::value::same_name(k, name) {
                return Some(f(v));
            }
        }
        // Check lazy loop state (`for`, `tablerow`, `while`).
        let state_obj = {
            let mut state_ref = self.state.borrow_mut();
            let state = state_ref.as_mut()?;
            if state.name != name {
                return None;
            }
            let obj = state.object.get_or_insert_with(|| {
                let o = Object::new();
                o.insert("length", Value::Int(state.length));
                o
            });
            state.read = true;
            if let Some(members) = state.pending.take() {
                members.write(obj, &mut state.shape);
            }
            obj.clone()
        };
        let value = Value::Object(state_obj);
        Some(f(&value))
    }

    /// Sets a variable; `true` when the name is new to this store.
    #[inline]
    fn set(&mut self, name: &Arc<str>, value: Value) -> bool {
        if let Some((k, slot)) = &mut self.first {
            if crate::value::same_name(k, name) {
                *slot = value;
                return false;
            }
        } else {
            self.first = Some((Arc::clone(name), value));
            return true;
        }
        for (k, slot) in &mut self.extra {
            if crate::value::same_name(k, name) {
                *slot = value;
                return false;
            }
        }
        self.extra.push((Arc::clone(name), value));
        true
    }
}

/// Global variables found in a sealed scope object (the builtins, the host
/// globals), remembered per render so that the next read of `string` or of
/// a host function skips the scopes above.
///
/// An entry stays valid while the scopes above the one holding the name
/// still lack it:
/// - the chain of scopes and the names of the loop stores are those of
///   the lookup: [`Context`]'s `scope_epoch`, bumped when a scope is pushed
///   or popped and when a loop store gains a name;
/// - the writable scope objects passed on the way still have the members
///   they had: their [`Object::stamp`], which every added or removed member
///   changes.
///
/// The value itself never changes: it is a member of a sealed object.
#[derive(Default)]
struct ScopeCache {
    slots: Vec<Option<CachedVariable>>,
}

/// Entries of the [`ScopeCache`], indexed by the address of the name (each
/// name in a compiled template is one `Arc<str>`; an entry keeps its name
/// alive, so the address cannot be reused while it is cached).
const SCOPE_CACHE_SLOTS: usize = 32;

/// Slots of [`Context::member_hint`].
const MEMBER_HINTS: usize = 64;

/// Writable scope objects a cached lookup may pass (more: not cached).
const SCOPE_CACHE_ABOVE: usize = 3;

struct CachedVariable {
    name: Arc<str>,
    epoch: u64,
    /// The writable scope objects above the holder, each with its stamp
    /// when the name was looked for there and was missing.
    above: [Option<(Object, u64)>; SCOPE_CACHE_ABOVE],
    /// The sealed scope object holding the name, and the value.
    scope: Object,
    value: Value,
}

impl ScopeCache {
    fn slot(name: &Arc<str>) -> usize {
        (Arc::as_ptr(name).cast::<u8>() as usize >> 3) % SCOPE_CACHE_SLOTS
    }

    /// The cached scope and value of `name`, when still valid.
    #[inline]
    fn get(&self, name: &Arc<str>, epoch: u64) -> Option<(&Object, &Value)> {
        let entry = self.slots.get(Self::slot(name))?.as_ref()?;
        if !Arc::ptr_eq(&entry.name, name) || entry.epoch != epoch {
            return None;
        }
        let unchanged = entry.above.iter().flatten().all(|(object, stamp)| object.stamp() == *stamp);
        unchanged.then_some((&entry.scope, &entry.value))
    }

    fn insert(&mut self, entry: CachedVariable) {
        if self.slots.is_empty() {
            self.slots.resize_with(SCOPE_CACHE_SLOTS, || None);
        }
        let slot = Self::slot(&entry.name);
        self.slots[slot] = Some(entry);
    }

    fn clear(&mut self) {
        self.slots.clear();
    }
}

/// The writable scope objects a global lookup passed (see [`ScopeCache`]).
#[derive(Default)]
struct Passed<'a> {
    objects: [Option<(&'a Object, u64)>; SCOPE_CACHE_ABOVE],
    count: usize,
    /// More than [`SCOPE_CACHE_ABOVE`]: the lookup is not cached.
    overflow: bool,
}

impl<'a> Passed<'a> {
    /// Records `object` before it is searched (its stamp first, so a
    /// member added after the search changes it).
    fn record(&mut self, object: &'a Object) {
        if self.count == SCOPE_CACHE_ABOVE {
            self.overflow = true;
            return;
        }
        self.objects[self.count] = Some((object, object.stamp()));
        self.count += 1;
    }

    fn owned(&self) -> [Option<(Object, u64)>; SCOPE_CACHE_ABOVE] {
        self.objects.map(|o| o.map(|(object, stamp)| (object.clone(), stamp)))
    }
}

#[derive(Clone, Copy, Debug)]
enum CtxRef {
    Global(usize),
    Function(usize),
}

struct LoopFrame {
    span: Span,
    owner: CtxRef,
}

/// Default [`Context::stack_budget`], used only where the stack cannot grow
/// (wasm): 512 KiB in optimized builds, 2 MiB in debug builds whose frames
/// are several times larger.
pub const DEFAULT_STACK_BUDGET: usize = if cfg!(debug_assertions) { 2 << 20 } else { 512 << 10 };

/// Smallest registry length at which dead collections are dropped.
const ALLOCATED_COMPACT_MIN: usize = 1024;

/// Default [`Context::max_native_depth`]: nested evaluation frames allowed
/// before "near to stack overflow" is reported. Far above what the default
/// recursion limit (100 calls) reaches; it bounds the heap-allocated stack
/// segments when limits are disabled.
pub const DEFAULT_MAX_NATIVE_DEPTH: u32 = 10_000;

/// Evaluation frames per native stack check (see
/// [`Context::needs_stack_check`]).
const STACK_CHECK_INTERVAL: u32 = 4;

/// See [`Context::spec_marks`].
pub(crate) struct SpecMarks {
    loops: usize,
    captures: usize,
    functions: usize,
    globals: usize,
    locals: usize,
    call_depth: u32,
    include_depth: u32,
    loop_depth: u32,
    native_depth: u32,
    block_delegates: usize,
    case_values: usize,
    source: SourceFile,
}

/// Mutable state of one render.
pub struct Context<'o> {
    env: Arc<Environment>,
    /// Behavior options (copied from the environment, adjustable per render).
    pub options: Options,
    /// Budgets (copied from the environment, adjustable per render).
    pub limits: Limits,
    cancellation: Option<CancellationToken>,
    deadline: Deadline,
    /// The asynchronous render this context is a pass of (ADR 0027).
    async_run: Option<&'o mut crate::task::AsyncRun>,
    /// Mirrors `async_run.speculating`: the pass goes on after a pending
    /// answer, skipping what needs unknown values.
    speculating: bool,
    /// Variables a skipped statement may have assigned: unknown while
    /// speculating.
    tainted: std::collections::HashSet<Arc<str>>,
    instructions: u64,
    stack_base: usize,
    native_depth: u32,
    /// Maximum native stack used by evaluation, in bytes, on targets where
    /// the stack cannot grow (wasm). `0` disables the check.
    pub stack_budget: usize,
    /// Maximum nesting of evaluation frames (expressions, statements, calls)
    /// on targets where the stack grows on demand. `0` disables the check.
    pub max_native_depth: u32,
    /// When `false` (evaluation mode), statement values are returned instead
    /// of written, like the reference `EnableOutput`.
    pub enable_output: bool,

    globals: Vec<VarCtx>,
    host_global_count: usize,
    /// Lazily-created per-render copies of writable builtin namespaces (`date`).
    /// Not allocated at all when a template never reads a writable namespace.
    per_render: OnceLock<Object>,
    functions: Vec<VarCtx>,
    locals: Vec<LocalCtx>,
    /// Reusable empty `Object`s from finished script-function frames.
    vars_pool: Vec<Object>,
    /// Bumped when the chain of global scopes changes (see [`ScopeCache`]).
    scope_epoch: u64,
    scope_cache: RefCell<ScopeCache>,
    /// Member positions last found for each member name of the page (see
    /// [`Self::member_hint`]).
    member_hints: [std::cell::Cell<u8>; MEMBER_HINTS],

    pub(crate) flow: Flow,
    loops: Vec<LoopFrame>,
    loop_depth: u32,
    loop_step: u64,
    call_depth: u32,
    pub(crate) include_depth: u32,
    /// Argument vectors of finished calls, reused by the next ones: a call
    /// is hot, and allocating two vectors per call showed in profiles.
    arg_buffers: Vec<(Vec<Value>, Vec<Span>)>,

    sink: Box<dyn Output + 'o>,
    captures: Vec<String>,
    pub(crate) current_indent: Option<Indent>,
    pub(crate) previous_text_was_newline: bool,
    output_len: usize,
    output_ellipsis: bool,

    pub(crate) tostr_level: u32,
    tostr_len: usize,
    /// Set while [`Context::to_string_with`] converts a value.
    scalar_formatter: Option<Arc<ScalarFormatter>>,
    compare_level: u32,

    pub(crate) source: SourceFile,
    /// A placeholder swapped into `source` while a text statement borrows the
    /// current source, so writing template text does not touch the shared
    /// source's reference count (see `eval_stmt_inner`).
    pub(crate) spare_source: Option<SourceFile>,
    /// Names the interpreter creates over and over (`""` for the arguments
    /// array, `"$"` for a call's block, `"key"` and `"value"` for the pairs
    /// of an object loop), allocated once per render.
    special_names: [Option<Arc<str>>; 4],
    pub(crate) block_delegates: Vec<Function>,
    pub(crate) case_values: Vec<Value>,
    pub(crate) template_cache: HashMap<String, Arc<Page>>,
    allocated: Vec<WeakCollection>,
    /// Length of `allocated` at which dead entries are dropped next.
    allocated_compact_at: usize,
    roots: Vec<Value>,
    /// Per-render storage for builtins that keep state (`array.cycle`).
    pub state: HashMap<String, Value>,
}

impl fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("source", &self.source.name())
            .field("call_depth", &self.call_depth)
            .field("loop_depth", &self.loop_depth)
            .finish_non_exhaustive()
    }
}

use scribra_syntax::stack::marker as stack_marker;

fn near_stack_overflow(span: Span) -> RuntimeError {
    RuntimeError::limit(span, "Exceeding recursive depth limit, near to stack overflow")
}

/// Formats an integer in `buf` (decimal, a leading `-` when negative), the
/// same text as `i64::to_string`.
pub(crate) fn format_i64(value: i64, buf: &mut [u8; 20]) -> &str {
    let mut n = value.unsigned_abs();
    let mut start = buf.len();
    loop {
        start -= 1;
        buf[start] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if value < 0 {
        start -= 1;
        buf[start] = b'-';
    }
    // only ASCII digits and '-' were written
    std::str::from_utf8(&buf[start..]).unwrap_or_default()
}

/// UTF-16 length, the unit of the reference engine's string limits.
pub fn utf16_len(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.chars().map(char::len_utf16).sum() }
}

/// The indentation written after each newline of an indented `{{ }}`
/// (auto-indent). Short indents (the usual few spaces or tabs) are copied
/// inline, so tracking the indentation statement by statement does not
/// touch the reference count of the syntax tree's string, which every
/// thread rendering the template shares.
#[derive(Clone, Debug)]
pub(crate) enum Indent {
    Inline { len: u8, bytes: [u8; INLINE_INDENT] },
    Shared(Arc<str>),
}

const INLINE_INDENT: usize = 22;

impl Indent {
    pub(crate) fn new(text: &Arc<str>) -> Self {
        if text.len() <= INLINE_INDENT {
            let mut bytes = [0u8; INLINE_INDENT];
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            Indent::Inline { len: text.len() as u8, bytes }
        } else {
            Indent::Shared(text.clone())
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        match self {
            // a copy of a whole `str`: always valid UTF-8
            Indent::Inline { len, bytes } => std::str::from_utf8(&bytes[..usize::from(*len)]).unwrap_or(""),
            Indent::Shared(text) => text,
        }
    }
}

/// A string with its running length in UTF-16 code units, so appending to
/// it and asking its length never rescan the text.
#[derive(Default)]
struct Utf16Buf {
    text: String,
    units: usize,
}

impl Utf16Buf {
    fn push(&mut self, text: &str, units: usize) {
        self.text.push_str(text);
        self.units += units;
    }
}

/// Byte index of the prefix of `text` holding at most `units` UTF-16 code
/// units.
pub fn utf16_prefix(text: &str, units: usize) -> usize {
    if text.is_ascii() {
        return units.min(text.len());
    }
    let mut count = 0usize;
    for (i, c) in text.char_indices() {
        let n = c.len_utf16();
        if count + n > units {
            return i;
        }
        count += n;
    }
    text.len()
}

impl<'o> Context<'o> {
    /// Creates a context writing to `sink`. The builtins are pushed as the
    /// bottom global scope; push the render's globals with
    /// [`Self::push_global`].
    pub fn new(env: Arc<Environment>, sink: Box<dyn Output + 'o>) -> Self {
        let options = env.options.clone();
        let limits = env.limits.clone();
        let deadline = Deadline::new(limits.timeout);
        let placeholder = PLACEHOLDER_SOURCE.with(Clone::clone);
        let mut ctx = Context {
            env,
            options,
            limits,
            cancellation: None,
            deadline,
            async_run: None,
            speculating: false,
            tainted: std::collections::HashSet::new(),
            instructions: 0,
            stack_base: stack_marker(),
            native_depth: 0,
            stack_budget: DEFAULT_STACK_BUDGET,
            max_native_depth: DEFAULT_MAX_NATIVE_DEPTH,
            enable_output: true,
            globals: Vec::with_capacity(3),
            host_global_count: 0,
            per_render: OnceLock::new(),
            functions: Vec::new(),
            locals: Vec::with_capacity(3),
            vars_pool: Vec::new(),
            scope_epoch: 0,
            scope_cache: RefCell::new(ScopeCache::default()),
            member_hints: std::array::from_fn(|_| std::cell::Cell::new(0)),
            flow: Flow::None,
            loops: Vec::new(),
            loop_depth: 0,
            loop_step: 0,
            call_depth: 0,
            include_depth: 0,
            arg_buffers: Vec::new(),
            sink,
            captures: Vec::new(),
            current_indent: None,
            previous_text_was_newline: false,
            output_len: 0,
            output_ellipsis: false,
            tostr_level: 0,
            tostr_len: 0,
            scalar_formatter: None,
            compare_level: 0,
            source: placeholder.clone(),
            spare_source: Some(placeholder),
            special_names: [None, None, None, None],
            block_delegates: Vec::new(),
            case_values: Vec::new(),
            template_cache: HashMap::new(),
            allocated: Vec::new(),
            allocated_compact_at: ALLOCATED_COMPACT_MIN,
            roots: Vec::new(),
            state: HashMap::new(),
        };
        ctx.push_global(ctx.env.builtins.clone());
        ctx
    }

    /// The shared environment.
    pub fn environment(&self) -> &Arc<Environment> {
        &self.env
    }

    /// Sets the cancellation token checked during evaluation.
    pub fn set_cancellation(&mut self, token: CancellationToken) {
        self.cancellation = Some(token);
    }

    /// Makes this context a pass of an asynchronous render (ADR 0027).
    /// Asynchronous host functions and loaders go through `run`, impure
    /// host functions and the clock are recorded so the next pass takes the
    /// same path, and the deadline is the render's, not the pass's.
    pub fn set_async(&mut self, run: &'o mut crate::task::AsyncRun) {
        match run.deadline {
            Some(deadline) => self.deadline = deadline,
            None => run.deadline = Some(self.deadline),
        }
        std::mem::swap(&mut self.template_cache, &mut run.template_cache);
        if let Some(token) = run.cancellation()
            && self.cancellation.is_none()
        {
            self.cancellation = Some(token);
        }
        self.async_run = Some(run);
    }

    /// Whether this is a pass of an asynchronous render.
    #[inline]
    pub fn is_async(&self) -> bool {
        self.async_run.is_some()
    }

    fn sync_speculating(&mut self) {
        self.speculating = self.async_run.as_ref().is_some_and(|run| run.speculating);
    }

    fn halt_error(&self, halt: crate::task::Halt, span: Span) -> RuntimeError {
        match halt {
            crate::task::Halt::Suspend => RuntimeError::suspend(span),
            crate::task::Halt::Interrupted(crate::bridge::Interrupted::Cancelled) => {
                RuntimeError::with_kind(ErrorKind::Cancelled, span, "The operation was canceled.")
            }
            crate::task::Halt::Interrupted(crate::bridge::Interrupted::Timeout) => {
                let ms = self.limits.timeout.map_or(0, |t| t.as_millis());
                RuntimeError::with_kind(
                    ErrorKind::Timeout,
                    span,
                    format!("The render exceeded its timeout of {ms} ms."),
                )
            }
            crate::task::Halt::Nondeterministic(message) => RuntimeError::new(span, message),
        }
    }

    /// The answer of an asynchronous call: recorded, or from the future
    /// `make` creates (polled once at once). `None` when this is not an
    /// asynchronous render.
    pub(crate) fn await_future<T: crate::task::Replayable>(
        &mut self,
        key: crate::task::AwaitKey,
        effects: crate::function::Effects,
        make: impl FnOnce(&mut Self) -> Result<crate::task::BoxFuture<T>>,
        span: Span,
    ) -> Option<Result<T>> {
        let run = self.async_run.as_deref_mut()?;
        let lookup = run.lookup::<T>(&key, effects);
        self.sync_speculating();
        let result = match lookup {
            Ok(crate::task::Lookup::Ready(value)) => Ok(value),
            Ok(crate::task::Lookup::Suspend) => Err(RuntimeError::suspend(span)),
            Ok(crate::task::Lookup::Miss(ticket)) => match make(self) {
                Ok(future) => {
                    let run = self.async_run.as_deref_mut().expect("still an asynchronous render");
                    let launched = run.launch(ticket, future);
                    self.sync_speculating();
                    launched.map_err(|halt| self.halt_error(halt, span))
                }
                Err(error) => Err(error),
            },
            Err(halt) => Err(self.halt_error(halt, span)),
        };
        Some(result)
    }

    /// Calls an impure synchronous host function in an asynchronous render:
    /// once, recorded in call order. While speculating it is not called.
    pub(crate) fn replay_call(
        &mut self,
        id: usize,
        args: &mut crate::function::Args,
        call: impl FnOnce(&mut Self, &mut crate::function::Args) -> Result<Value>,
    ) -> Result<Value> {
        let span = args.span();
        let key = crate::task::AwaitKey::new(id, args.values().to_vec());
        let Some(run) = self.async_run.as_deref_mut() else { return call(self, args) };
        match run.lookup::<Value>(&key, crate::function::Effects::Impure) {
            Ok(crate::task::Lookup::Ready(value)) => Ok(value),
            Ok(crate::task::Lookup::Suspend) => Err(RuntimeError::suspend(span)),
            Ok(crate::task::Lookup::Miss(ticket)) => {
                let value = call(self, args)?;
                if let Some(run) = self.async_run.as_deref_mut() {
                    run.record_ready(ticket, &value);
                }
                Ok(value)
            }
            Err(halt) => Err(self.halt_error(halt, span)),
        }
    }

    /// Lengths of the stacks a statement may push, so a speculative pass
    /// can drop what a skipped statement left behind.
    pub(crate) fn spec_marks(&self) -> SpecMarks {
        SpecMarks {
            loops: self.loops.len(),
            captures: self.captures.len(),
            functions: self.functions.len(),
            globals: self.globals.len(),
            locals: self.locals.len(),
            call_depth: self.call_depth,
            include_depth: self.include_depth,
            loop_depth: self.loop_depth,
            native_depth: self.native_depth,
            block_delegates: self.block_delegates.len(),
            case_values: self.case_values.len(),
            source: self.source.clone(),
        }
    }

    /// Restores [`Self::spec_marks`] after a skipped statement, and marks
    /// the variables it may have assigned unknown.
    pub(crate) fn skip_statement(&mut self, marks: SpecMarks, stmt: &scribra_syntax::ast::Stmt) {
        while self.loops.len() > marks.loops {
            self.exit_loop();
        }
        while self.captures.len() > marks.captures {
            self.pop_capture();
        }
        while self.functions.len() > marks.functions {
            self.pop_function();
        }
        if self.globals.len() > marks.globals {
            self.globals.truncate(marks.globals);
            self.scope_changed();
        }
        self.locals.truncate(marks.locals);
        self.call_depth = marks.call_depth;
        self.include_depth = marks.include_depth;
        self.loop_depth = marks.loop_depth;
        self.native_depth = marks.native_depth;
        self.block_delegates.truncate(marks.block_delegates);
        self.case_values.truncate(marks.case_values);
        self.source = marks.source;
        self.flow = Flow::None;
        let mut written = Vec::new();
        crate::task::written_variables(stmt, &mut written);
        self.tainted.extend(written);
    }

    #[inline]
    fn check_tainted(&self, variable: &Variable) -> Result<()> {
        if self.speculating && self.tainted.contains(&*variable.name) {
            return Err(RuntimeError::suspend(variable.span));
        }
        Ok(())
    }

    #[inline]
    fn untaint(&mut self, variable: &Variable) {
        if self.speculating {
            self.tainted.remove(&*variable.name);
        }
    }

    /// The seed of this render's random numbers (`math.random`,
    /// `math.uuid`): from the process's random keys, a counter and the
    /// clock; the same in every pass of an asynchronous render.
    pub fn render_seed(&mut self, span: Span) -> u64 {
        if let Some(seed) = self.async_run.as_ref().and_then(|run| run.seed) {
            return seed;
        }
        use std::hash::{BuildHasher, Hash, Hasher};
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // read directly: the seed itself is what every pass reuses
        let now = self.read_clock(span).map(|d| i64::try_from(d.unix_nanos()).unwrap_or(0) as u64).unwrap_or(0);
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed).hash(&mut hasher);
        now.hash(&mut hasher);
        // xorshift must not start from zero
        let seed = hasher.finish() | 1;
        if let Some(run) = self.async_run.as_deref_mut() {
            run.seed = Some(seed);
        }
        seed
    }

    /// Restarts the timeout from now (the deadline is armed when the
    /// context is created).
    pub fn reset_deadline(&mut self) {
        self.deadline = Deadline::new(self.limits.timeout);
    }

    /// Re-measures the stack base (call before evaluating if the context was
    /// created on a different stack depth than evaluation happens).
    pub fn reset_stack_base(&mut self) {
        self.stack_base = stack_marker();
    }

    /// The source currently executing.
    pub fn current_source(&self) -> &SourceFile {
        &self.source
    }

    /// Sets the source currently executing.
    pub fn set_current_source(&mut self, source: SourceFile) {
        self.source = source;
    }

    // ------------------------------------------------------------------
    // Allocation registry (cycle breaking, ADR 0008)
    // ------------------------------------------------------------------

    fn special_name(&mut self, slot: usize, text: &'static str) -> Arc<str> {
        self.special_names[slot].get_or_insert_with(|| Arc::from(text)).clone()
    }

    /// A `{key, value}` object, the item of a loop over an object.
    pub fn new_pair(&mut self, key: Arc<str>, value: Value) -> Value {
        let pair = self.new_object();
        let (key_name, value_name) = (self.special_name(2, "key"), self.special_name(3, "value"));
        pair.insert(key_name, Value::String(key));
        pair.insert(value_name, value);
        pair.mark_pair();
        Value::Object(pair)
    }

    /// Registers a collection created by this render. Dead entries are
    /// dropped whenever the registry doubles, so a render that creates many
    /// short-lived collections (calls, loops over objects) keeps neither the
    /// handles nor the memory of collections already freed: a `Weak` keeps
    /// its allocation until it is dropped.
    fn register(&mut self, weak: WeakCollection) {
        if self.allocated.len() >= self.allocated_compact_at {
            self.allocated.retain(WeakCollection::is_alive);
            self.allocated_compact_at = (self.allocated.len() * 2).max(ALLOCATED_COMPACT_MIN);
        }
        self.allocated.push(weak);
    }

    /// Creates an array owned by this render.
    pub fn new_array(&mut self, items: Vec<Value>) -> Array {
        let array = Array::from_vec(items);
        if self.options.break_cycles {
            self.register(array.weak());
        }
        array
    }

    /// Creates an array standing for a lazy sequence (a reference-engine
    /// `ScriptRange`), owned by this render.
    pub fn new_iterator(&mut self, items: Vec<Value>) -> Array {
        let array = Array::new_iterator(items);
        if self.options.break_cycles {
            self.register(array.weak());
        }
        array
    }

    /// Creates an object owned by this render.
    pub fn new_object(&mut self) -> Object {
        let object = Object::new();
        if self.options.break_cycles {
            self.register(object.weak());
        }
        object
    }

    /// Keeps `value` (and everything reachable from it) intact when the
    /// context is dropped, e.g. the result of an evaluation.
    pub fn keep_alive(&mut self, value: Value) {
        self.roots.push(value);
    }

    /// Breaks reference cycles among collections allocated during this
    /// render that are not reachable from host-provided globals or kept
    /// values. Called automatically on drop.
    pub fn break_cycles(&mut self) {
        if self.allocated.is_empty() {
            return;
        }
        // Drop the render's own scopes first so only external references
        // and cycles keep collections alive.
        let host_globals: Vec<Object> =
            self.globals.iter().take(self.host_global_count.max(1)).filter_map(|g| g.local.clone()).collect();
        self.globals.clear();
        self.functions.clear();
        self.locals.clear();
        self.vars_pool.clear();
        let _ = self.per_render.take();
        self.scope_changed();
        self.scope_cache.get_mut().clear();
        self.block_delegates.clear();
        let alive: Vec<Value> = self.allocated.drain(..).filter_map(|w| w.upgrade()).collect();
        if alive.is_empty() {
            return;
        }
        let mut reachable = HashSet::new();
        let mut stack: Vec<Value> = host_globals.into_iter().map(Value::Object).collect();
        stack.extend(self.roots.iter().cloned());
        while let Some(value) = stack.pop() {
            match value {
                Value::Array(a) => {
                    if reachable.insert(a.id()) {
                        stack.extend(a.to_vec());
                    }
                }
                Value::Object(o) if reachable.insert(o.id()) => {
                    stack.extend(o.values());
                }
                _ => {}
            }
        }
        for value in alive {
            match value {
                Value::Array(a) if !reachable.contains(&a.id()) => a.force_clear(),
                Value::Object(o) if !reachable.contains(&o.id()) => o.force_clear(),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------
    // Abort, limits
    // ------------------------------------------------------------------

    /// Checks cancellation, timeout, instruction budget and stack usage.
    #[inline]
    pub fn check_abort(&mut self, span: Span) -> Result<()> {
        self.instructions += 1;
        // the usual case in a few instructions; anything to check (the
        // budget reached, a poll every 1024 instructions, a stack that
        // cannot grow) takes the full path
        let over = matches!(self.limits.max_instructions, Some(max) if self.instructions > max);
        if over || self.instructions & 0x3ff == 0 || !scribra_syntax::stack::CAN_GROW {
            return self.check_abort_counted(span);
        }
        Ok(())
    }

    /// [`Self::check_abort`] once the instruction is counted.
    #[cold]
    #[inline(never)]
    fn check_abort_counted(&mut self, span: Span) -> Result<()> {
        if let Some(max) = self.limits.max_instructions
            && self.instructions > max
        {
            return Err(RuntimeError::limit(span, format!("Exceeding the instruction budget `{max}`.")));
        }
        if self.instructions & 0x3ff == 0 {
            if self.deadline.expired() {
                let ms = self.limits.timeout.map_or(0, |t| t.as_millis());
                return Err(RuntimeError::with_kind(
                    ErrorKind::Timeout,
                    span,
                    format!("The render exceeded its timeout of {ms} ms."),
                ));
            }
            if self.cancellation.as_ref().is_some_and(CancellationToken::is_cancelled) {
                return Err(RuntimeError::with_kind(ErrorKind::Cancelled, span, "The operation was canceled."));
            }
        }
        self.check_stack(span)
    }

    /// Fails when evaluation is about to exhaust the native stack (only
    /// where the stack cannot grow; see [`Context::enter_native`]).
    pub fn check_stack(&self, span: Span) -> Result<()> {
        if scribra_syntax::stack::CAN_GROW {
            return Ok(());
        }
        let used = self.stack_base.abs_diff(stack_marker());
        if self.stack_budget != 0 && used > self.stack_budget {
            return Err(near_stack_overflow(span));
        }
        Ok(())
    }

    /// Enters one nested evaluation frame; pair with
    /// [`Context::leave_native`]. Fails past [`Context::max_native_depth`]
    /// or the address-based [`Context::stack_budget`].
    #[inline]
    pub fn enter_native(&mut self, span: Span) -> Result<()> {
        let at_limit = self.max_native_depth != 0 && self.native_depth >= self.max_native_depth;
        if at_limit || !scribra_syntax::stack::CAN_GROW {
            return self.enter_native_checked(span);
        }
        self.native_depth += 1;
        Ok(())
    }

    /// [`Self::enter_native`] at the depth limit, or where the stack cannot
    /// grow (its address is checked on every frame).
    #[cold]
    #[inline(never)]
    fn enter_native_checked(&mut self, span: Span) -> Result<()> {
        if self.max_native_depth != 0 && self.native_depth >= self.max_native_depth {
            return Err(near_stack_overflow(span));
        }
        self.check_stack(span)?;
        self.native_depth += 1;
        Ok(())
    }

    /// Whether the frame just entered must check the remaining native stack
    /// (and move to a new segment when it runs low).
    ///
    /// Checking reads a thread-local, which showed in profiles, so only one
    /// frame in [`STACK_CHECK_INTERVAL`] checks. The frames in between are
    /// covered by the red zone: measured frames are at most about 3 KiB per
    /// level in release builds and 17 KiB in debug builds, so the levels
    /// between two checks use well under the 256 KiB
    /// [`RED_ZONE`](scribra_syntax::stack::RED_ZONE).
    #[inline(always)]
    pub(crate) fn needs_stack_check(&self) -> bool {
        self.native_depth % STACK_CHECK_INTERVAL == 1
    }

    /// Leaves a frame entered with [`Context::enter_native`].
    pub fn leave_native(&mut self) {
        self.native_depth = self.native_depth.saturating_sub(1);
    }

    /// Checks cancellation immediately (used by long builtins).
    pub fn check_cancelled(&self, span: Span) -> Result<()> {
        if self.cancellation.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return Err(RuntimeError::with_kind(ErrorKind::Cancelled, span, "The operation was canceled."));
        }
        if self.deadline.expired() {
            let ms = self.limits.timeout.map_or(0, |t| t.as_millis());
            return Err(RuntimeError::with_kind(
                ErrorKind::Timeout,
                span,
                format!("The render exceeded its timeout of {ms} ms."),
            ));
        }
        Ok(())
    }

    /// Checks that a collection of `len` items is within budget.
    pub fn check_collection_size(&self, span: Span, len: usize) -> Result<()> {
        if let Some(max) = self.limits.max_collection_size
            && len > max
        {
            return Err(RuntimeError::limit(span, format!("The collection size `{len}` exceeds the limit `{max}`.")));
        }
        Ok(())
    }

    /// Materializes `range` into a list of values.
    ///
    /// The collection budget is checked first. Nothing is reserved up front
    /// beyond a small buffer, and cancellation and the timeout are polled
    /// while the values are produced, so a huge range under
    /// [`Limits::unlimited`](crate::Limits::unlimited) stops on a timeout or
    /// cancellation instead of failing an allocation. A range longer than
    /// any vector can hold is rejected whatever the limits.
    pub fn materialize_range(&mut self, span: Span, range: &Range) -> Result<Vec<Value>> {
        let len = range.len();
        self.check_collection_size(span, len)?;
        self.check_materializable(span, range)?;
        let mut items = Vec::with_capacity(len.min(1024));
        for (i, value) in range.iter().enumerate() {
            if i & 0xfff == 0xfff {
                self.check_cancelled(span)?;
            }
            items.push(value);
        }
        Ok(items)
    }

    /// Fails when `range` is longer than any vector of values can be, so
    /// materializing it can never overflow a capacity computation, whatever
    /// the limits.
    pub fn check_materializable(&self, span: Span, range: &Range) -> Result<()> {
        let max_len = isize::MAX as usize / std::mem::size_of::<Value>();
        if range.len() > max_len {
            return Err(RuntimeError::limit(
                span,
                format!("The collection size `{}` exceeds the maximum supported length.", value_count(range)),
            ));
        }
        Ok(())
    }

    /// Enters a function call or include (recursion budget).
    #[inline]
    pub fn enter_recursive(&mut self, span: Span, node: &dyn Fn() -> String) -> Result<()> {
        let limit = self.limits.recursion_limit;
        if (limit != 0 && self.call_depth >= limit) || !scribra_syntax::stack::CAN_GROW {
            return self.enter_recursive_checked(span, node);
        }
        self.call_depth += 1;
        Ok(())
    }

    /// [`Self::enter_recursive`] at the recursion limit, or where the stack
    /// cannot grow.
    #[cold]
    #[inline(never)]
    fn enter_recursive_checked(&mut self, span: Span, node: &dyn Fn() -> String) -> Result<()> {
        self.check_stack(span)?;
        self.call_depth += 1;
        let limit = self.limits.recursion_limit;
        if limit != 0 && self.call_depth > limit {
            self.call_depth -= 1;
            return Err(RuntimeError::limit(
                span,
                format!("Exceeding number of recursive depth limit `{limit}` for node: `{}`", node()),
            ));
        }
        Ok(())
    }

    /// Empty argument vectors for a call, reused when a finished call gave
    /// some back.
    pub(crate) fn take_arg_buffers(&mut self, capacity: usize) -> (Vec<Value>, Vec<Span>) {
        let (mut values, mut spans) = self.arg_buffers.pop().unwrap_or_default();
        values.reserve(capacity);
        spans.reserve(capacity);
        (values, spans)
    }

    /// Keeps a finished call's argument vectors for the next call (a few,
    /// and not big ones).
    pub(crate) fn return_arg_buffers(&mut self, mut values: Vec<Value>, mut spans: Vec<Span>) {
        const KEEP: usize = 16;
        const MAX_CAPACITY: usize = 64;
        if self.arg_buffers.len() < KEEP && values.capacity() <= MAX_CAPACITY && spans.capacity() <= MAX_CAPACITY {
            values.clear();
            spans.clear();
            self.arg_buffers.push((values, spans));
        }
    }

    /// Leaves a function call or include.
    pub fn exit_recursive(&mut self) {
        self.call_depth = self.call_depth.saturating_sub(1);
    }

    /// Starts an internal iteration scope (builtins walking collections
    /// share the loop budget with template loops).
    pub fn enter_loop_scope(&mut self) {
        if self.loop_depth == 0 {
            self.loop_step = 0;
        }
        self.loop_depth += 1;
    }

    /// Ends an internal iteration scope.
    pub fn exit_loop_scope(&mut self) {
        self.loop_depth = self.loop_depth.saturating_sub(1);
    }

    /// Counts `steps` internal iterations against the loop budget.
    pub fn step_loop_internal(&mut self, span: Span, steps: u64) -> Result<()> {
        self.check_cancelled(span)?;
        self.loop_step = self.loop_step.saturating_add(steps);
        let limit = self.limits.loop_limit;
        if limit != 0 && self.loop_step > limit {
            return Err(RuntimeError::limit(
                span,
                format!("Exceeding number of iteration limit `{limit}` for internal iteration."),
            ));
        }
        Ok(())
    }

    pub(crate) fn enter_loop(&mut self, span: Span) {
        let owner = self.current_global_ctx_ref();
        self.loops.push(LoopFrame { span, owner });
        match owner {
            CtxRef::Global(i) => self.globals[i].loops.push(LoopStore::default()),
            CtxRef::Function(i) => self.functions[i].loops.push(LoopStore::default()),
        }
        if let Some(local) = self.locals.last_mut() {
            local.loops.push(LoopStore::default());
        }
        self.enter_loop_scope();
    }

    pub(crate) fn exit_loop(&mut self) {
        if let Some(frame) = self.loops.pop() {
            let popped = match frame.owner {
                CtxRef::Global(i) => self.globals.get_mut(i).and_then(|g| g.loops.pop()),
                CtxRef::Function(i) => self.functions.get_mut(i).and_then(|g| g.loops.pop()),
            };
            if let Some(store) = popped
                && let Some(state) = store.state.into_inner()
                && let Some(obj) = state.object
                && self.options.break_cycles
                && !obj.is_unique()
            {
                self.register(obj.weak());
            }
            if let Some(local) = self.locals.last_mut() {
                local.loops.pop();
            }
        }
        self.exit_loop_scope();
    }

    pub(crate) fn in_loop(&self) -> bool {
        !self.loops.is_empty()
    }

    /// One iteration of a template loop.
    pub(crate) fn step_loop(&mut self) -> Result<()> {
        self.loop_step = self.loop_step.saturating_add(1);
        let limit = self.limits.loop_limit;
        if limit != 0 && self.loop_step > limit {
            let span = self.loops.last().map_or(Span::default(), |l| l.span);
            return Err(RuntimeError::limit(
                span,
                format!("Exceeding number of iteration limit `{limit}` for loop statement."),
            ));
        }
        Ok(())
    }

    pub(crate) fn enter_compare(&mut self, span: Span) -> Result<()> {
        self.compare_level += 1;
        let limit = self.limits.object_recursion_limit;
        if limit != 0 && self.compare_level > limit {
            self.compare_level -= 1;
            return Err(RuntimeError::limit(span, "Structure is too deeply nested or contains reference loops."));
        }
        Ok(())
    }

    pub(crate) fn exit_compare(&mut self) {
        self.compare_level = self.compare_level.saturating_sub(1);
    }

    // ------------------------------------------------------------------
    // Scopes
    // ------------------------------------------------------------------

    /// Pushes a global object (and a local scope).
    pub fn push_global(&mut self, object: Object) {
        self.scope_changed();
        self.globals.push(VarCtx { local: Some(object), ..VarCtx::default() });
        self.push_local();
    }

    /// Pushes a host-provided global object. Host globals are roots for
    /// cycle breaking.
    pub fn push_host_global(&mut self, object: Object) {
        self.push_global(object);
        self.host_global_count = self.globals.len();
    }

    pub(crate) fn push_global_only(&mut self, object: Object) {
        self.scope_changed();
        self.globals.push(VarCtx { local: Some(object), ..VarCtx::default() });
    }

    pub(crate) fn pop_global_only(&mut self) {
        if self.globals.len() > 1 {
            self.scope_changed();
            self.globals.pop();
        }
    }

    /// Pops the last global object.
    pub fn pop_global(&mut self) -> Option<Object> {
        if self.globals.len() <= 1 {
            return None;
        }
        self.scope_changed();
        let g = self.globals.pop();
        self.pop_local();
        g.and_then(|g| g.local)
    }

    /// The object receiving top-level assignments (`this`).
    pub fn current_global(&self) -> Object {
        self.globals.last().and_then(|g| g.local.clone()).unwrap_or_default()
    }

    /// Lazily builds the per-render overlay for writable builtin namespaces
    /// (such as `date`) on first access, so renders that never touch `date`
    /// pay zero allocations and zero shared atomic refcount writes.
    #[inline]
    fn is_per_render_namespace(&self, name: &str) -> bool {
        self.env.per_render_namespaces.iter().any(|n| &**n == name)
    }

    fn ensure_per_render(&self) -> Option<&Object> {
        if self.env.per_render_namespaces.is_empty() {
            return None;
        }
        Some(self.per_render.get_or_init(|| {
            let overlay = Object::new();
            for name in &self.env.per_render_namespaces {
                if let Some(Value::Object(ns)) = self.env.builtins.get(name) {
                    overlay.insert(Arc::clone(name), Value::Object(ns.shallow_clone()));
                }
            }
            overlay.seal_shallow();
            overlay
        }))
    }

    /// The builtin object of this render (with its per-render copies of
    /// writable namespaces such as `date`). With such namespaces this builds
    /// a copy: use [`Self::builtin`] to read one member.
    pub fn builtins(&self) -> Object {
        let Some(per_render) = self.ensure_per_render() else {
            return self.env.builtins.clone();
        };
        let root = self.env.builtins.shallow_clone();
        for (name, value) in per_render.entries() {
            root.replace_keeping_flags(&name, value);
        }
        root.set_readonly(true);
        root
    }

    /// A member of this render's builtins: its own copy for a writable
    /// namespace (`date`), the shared one otherwise.
    pub fn builtin(&self, name: &str) -> Option<Value> {
        if self.is_per_render_namespace(name) {
            self.ensure_per_render().and_then(|o| o.get(name))
        } else {
            self.env.builtins.get(name)
        }
    }

    /// Where to look first for member `name` in a small object: the position
    /// it was found at last time, shared by names whose addresses fall in
    /// the same slot (a hint only: a wrong one costs one comparison). Names
    /// of a page are interned, so each member name of the template has one
    /// slot.
    #[inline]
    pub(crate) fn member_hint(&self, name: &str) -> &std::cell::Cell<u8> {
        &self.member_hints[(name.as_ptr() as usize >> 3) % MEMBER_HINTS]
    }

    /// Invalidates the [`ScopeCache`]: a global scope was pushed or popped,
    /// or a loop store gained a name.
    #[inline]
    fn scope_changed(&mut self) {
        self.scope_epoch += 1;
    }

    pub(crate) fn push_local(&mut self) {
        self.locals.push(LocalCtx::default());
    }

    pub(crate) fn pop_local(&mut self) {
        let Some(local) = self.locals.pop() else {
            return;
        };
        if let Some(p) = local.pending.into_inner() {
            self.return_arg_buffers(p.values, p.spans);
        } else if let Some(spans) = local.saved_spans.into_inner() {
            self.return_arg_buffers(Vec::new(), spans);
        }
        if let Some(arr) = local.materialized_args.into_inner()
            && self.options.break_cycles
        {
            self.register(arr.weak());
        }
        if let Some(obj) = local.local.into_inner()
            && obj.is_unique()
            && self.vars_pool.len() < 16
        {
            obj.clear_for_reuse();
            self.vars_pool.push(obj);
        }
    }

    /// Takes an empty `Object` from the per-render pool, or allocates one.
    pub(crate) fn take_vars_object(&mut self) -> Object {
        self.vars_pool.pop().unwrap_or_default()
    }

    pub(crate) fn push_function_with_args(
        &mut self,
        vars: Option<Object>,
        hide_parent: bool,
        values: Vec<Value>,
        spans: Vec<Span>,
        named: Option<Object>,
        block: Option<Function>,
    ) {
        self.scope_changed();
        self.functions.push(VarCtx { local: vars, loops: Vec::new(), hide_parent });
        self.locals.push(LocalCtx {
            local: RefCell::new(None),
            loops: Vec::new(),
            pending: RefCell::new(Some(PendingArgs { values, spans, named, block })),
            saved_spans: RefCell::new(None),
            materialized_args: RefCell::new(None),
        });
    }

    /// Fast path for `$0`, `$1`, ... when the current call's `$` arguments
    /// have not been materialized yet. Returns `None` if the general path
    /// should handle the access (out of bounds in strict mode, materialized,
    /// shadowed by a loop variable, etc.).
    #[inline]
    pub(crate) fn fast_local_arg(&self, mut index: i64) -> Option<Value> {
        let local = self.locals.last()?;
        if !local.loops.is_empty() {
            return None;
        }
        let pending_ref = local.pending.borrow();
        let pending = pending_ref.as_ref()?;
        let len = pending.values.len() as i64;
        if index < 0 {
            index += len;
        }
        if !self.options.relaxed_indexer_access && (index < 0 || index >= len) {
            return None;
        }
        if index < 0 {
            return Some(Value::Null);
        }
        Some(pending.values.get(index as usize).cloned().unwrap_or_default())
    }

    pub(crate) fn pop_function(&mut self) {
        self.scope_changed();
        if let Some(f) = self.functions.pop()
            && let Some(vars) = f.local
        {
            if vars.is_unique() && self.vars_pool.len() < 16 {
                vars.clear_for_reuse();
                self.vars_pool.push(vars);
            } else {
                vars.clear();
            }
        }
        self.pop_local();
    }

    fn current_global_ctx_ref(&self) -> CtxRef {
        for i in (0..self.functions.len()).rev() {
            let f = &self.functions[i];
            if f.local.is_some() {
                return CtxRef::Function(i);
            }
            if f.hide_parent {
                break;
            }
        }
        CtxRef::Global(self.globals.len().saturating_sub(1))
    }

    /// Reads a variable. `Ok(None)` when it does not exist (non-strict).
    pub(crate) fn try_get_variable(&self, variable: &Variable) -> Result<Option<Value>> {
        self.check_tainted(variable)?;
        match variable.scope {
            VariableScope::Global => self.with_global(&variable.name, |_, value| value.clone()),
            VariableScope::Local => {
                let Some(local) = self.locals.last() else {
                    return Err(RuntimeError::new(
                        variable.span,
                        format!(
                            "Invalid usage of the local variable `{}` in the current context",
                            variable.display_name()
                        ),
                    ));
                };
                for store in local.loops.iter().rev() {
                    if let Some(v) = store.with_get(&variable.name, Value::clone) {
                        return Ok(Some(v));
                    }
                }
                local.materialize_if_pending();
                if let Some(obj) = local.local.borrow().as_ref() {
                    return Ok(obj.get(&variable.name));
                }
                Ok(None)
            }
        }
    }

    /// Runs `f` with the variable's value borrowed from its scope, without
    /// cloning it (`Ok(None)` without calling `f` when it does not exist).
    /// When the variable is a member of a scope object, that object's lock
    /// is held while `f` runs: `f` must not call back into the script
    /// engine or change collections, and it gets the object (`Some`), which
    /// it must not read again. Loop variables take no lock (`None`).
    pub(crate) fn with_variable<R>(
        &self,
        variable: &Variable,
        f: impl FnOnce(Option<&Object>, &Value) -> R,
    ) -> Result<Option<R>> {
        self.check_tainted(variable)?;
        match variable.scope {
            VariableScope::Global => self.with_global(&variable.name, f),
            // rare: the general path handles locals
            VariableScope::Local => Ok(None),
        }
    }

    /// [`Self::with_variable`] of a global-scope name: the function scopes
    /// (up to one that hides its parents), then the global scopes, each
    /// with its loop stores first. A name found in a sealed scope object is
    /// remembered ([`ScopeCache`]).
    fn with_global<R>(&self, name: &Arc<str>, f: impl FnOnce(Option<&Object>, &Value) -> R) -> Result<Option<R>> {
        // The innermost loop variable first (`r` of `r.Name`): outside
        // functions, the walk below starts with that loop store. The cache
        // has no entry for a name in a loop store (it would have been found
        // there before the sealed scope), so the order changes nothing.
        let mut f = Some(f);
        if self.functions.is_empty()
            && let Some(store) = self.globals.last().and_then(|ctx| ctx.loops.last())
            && let Some(r) = store.with_get(name, |v| f.take().map(|f| f(None, v)))
        {
            return Ok(r);
        }
        if let Ok(cache) = self.scope_cache.try_borrow()
            && let Some((scope, value)) = cache.get(name, self.scope_epoch)
        {
            return Ok(f.take().map(|f| f(Some(scope), value)));
        }
        let mut passed = Passed::default();
        let mut hidden = false;
        let functions = self.functions.iter().rev().take_while(|ctx| {
            let searched = !hidden;
            hidden |= ctx.hide_parent;
            searched
        });
        for ctx in functions.chain(self.globals.iter().rev()) {
            for store in ctx.loops.iter().rev() {
                if let Some(r) = store.with_get(name, |v| f.take().map(|f| f(None, v))) {
                    return Ok(r);
                }
            }
            let Some(mut store) = ctx.local.as_ref() else { continue };
            // Writable builtin namespaces (`date`) sit logically above
            // `env.builtins`, initialized lazily on first access.
            if store.ptr_eq(&self.env.builtins)
                && self.is_per_render_namespace(name)
                && let Some(overlay) = self.ensure_per_render()
            {
                store = overlay;
            }
            match store.sealed_get(name) {
                Some(Some(value)) => {
                    if !passed.overflow
                        && let Ok(mut cache) = self.scope_cache.try_borrow_mut()
                    {
                        cache.insert(CachedVariable {
                            name: Arc::clone(name),
                            epoch: self.scope_epoch,
                            above: passed.owned(),
                            scope: store.clone(),
                            value: value.clone(),
                        });
                    }
                    return Ok(f.take().map(|f| f(Some(store), value)));
                }
                Some(None) => {}
                None => {
                    passed.record(store);
                    if let Some(r) = store.with_member(name, |v| v.and_then(|v| f.take().map(|f| f(Some(store), v)))) {
                        return Ok(Some(r));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Reads a variable, applying strict-variable rules.
    pub fn get_variable(&self, variable: &Variable) -> Result<Value> {
        match self.try_get_variable(variable)? {
            Some(v) => Ok(v),
            None if self.options.strict_variables => Err(RuntimeError::new(
                variable.span,
                format!("The variable or function `{}` was not found", variable.display_name()),
            )),
            None => Ok(Value::Null),
        }
    }

    /// Reads a global variable by name (non-strict).
    pub fn get_global(&self, name: &str) -> Value {
        let v = Variable::new(name, VariableScope::Global, Span::default());
        self.try_get_variable(&v).ok().flatten().unwrap_or_default()
    }

    fn store_for_write(&self, variable: &Variable) -> Result<Object> {
        match variable.scope {
            VariableScope::Global => {
                let current_global = self.current_global();
                let mut current_function_store: Option<Object> = None;
                for f in self.functions.iter().rev() {
                    if let Some(store) = &f.local {
                        if current_function_store.is_none() {
                            current_function_store = Some(store.clone());
                        }
                        if store.contains_key(&variable.name) {
                            self.check_store_can_write(variable, store)?;
                            return Ok(store.clone());
                        }
                    }
                    if f.hide_parent {
                        break;
                    }
                }
                let Some(function_store) = current_function_store else {
                    self.check_store_can_write(variable, &current_global)?;
                    return Ok(current_global);
                };
                let in_globals =
                    self.globals.iter().rev().any(|g| g.local.as_ref().is_some_and(|o| o.contains_key(&variable.name)));
                if in_globals {
                    self.check_store_can_write(variable, &current_global)?;
                    return Ok(current_global);
                }
                self.check_store_can_write(variable, &function_store)?;
                Ok(function_store)
            }
            VariableScope::Local => self.locals.last().map(LocalCtx::ensure_object).ok_or_else(|| {
                RuntimeError::new(
                    variable.span,
                    format!("Invalid usage of the local variable `{}` in the current context", variable.display_name()),
                )
            }),
        }
    }

    fn check_store_can_write(&self, variable: &Variable, store: &Object) -> Result<()> {
        if !store.can_write(&variable.name) {
            let builtin = if store.ptr_eq(&self.env.builtins) { "builtin " } else { "" };
            return Err(RuntimeError::new(
                variable.span,
                format!("Cannot set the {builtin}readonly variable `{}`", variable.display_name()),
            ));
        }
        Ok(())
    }

    /// Assigns a variable.
    pub fn set_variable(&mut self, variable: &Variable, value: Value, readonly: bool) -> Result<()> {
        self.untaint(variable);
        // Fast path: global assignment outside functions writes to the current
        // global object in a single lock acquisition (no separate `can_write`).
        if variable.scope == VariableScope::Global
            && self.functions.is_empty()
            && let Some(store) = self.globals.last().and_then(|g| g.local.as_ref())
        {
            return store.set_shared(&variable.name, value, readonly).map_err(|_| {
                let builtin = if store.ptr_eq(&self.env.builtins) { "builtin " } else { "" };
                RuntimeError::new(
                    variable.span,
                    format!("Cannot set the {builtin}readonly variable `{}`", variable.display_name()),
                )
            });
        }
        let store = self.store_for_write(variable)?;
        store.set_shared(&variable.name, value, readonly).map_err(|_| {
            RuntimeError::new(
                variable.span,
                format!("Cannot set value on the readonly variable `{}`", variable.display_name()),
            )
        })
    }

    /// Assigns a variable, replacing a read-only one.
    pub(crate) fn force_set_variable(&mut self, variable: &Variable, value: Value, readonly: bool) -> Result<()> {
        self.untaint(variable);
        let store = self.store_for_write(variable)?;
        let _ = store.remove(&variable.name);
        let _ = store.set_with(variable.name.clone(), value, readonly);
        Ok(())
    }

    /// Marks a variable read-only (`readonly x`).
    pub fn set_variable_readonly(&mut self, variable: &Variable) -> Result<()> {
        let store = self.store_for_write(variable)?;
        store.set_member_readonly(&variable.name, true);
        Ok(())
    }

    /// Sets a loop variable in the innermost loop store.
    pub(crate) fn set_loop_variable(&mut self, variable: &Variable, value: Value) -> Result<()> {
        self.untaint(variable);
        let store = match variable.scope {
            VariableScope::Global => {
                let ctx = match self.current_global_ctx_ref() {
                    CtxRef::Global(i) => self.globals.get_mut(i),
                    CtxRef::Function(i) => self.functions.get_mut(i),
                };
                ctx.and_then(|c| c.loops.last_mut())
            }
            VariableScope::Local => self.locals.last_mut().and_then(|l| l.loops.last_mut()),
        };
        let Some(store) = store else {
            return Err(RuntimeError::new(variable.span, "Cannot set a loop variable without a loop variable store."));
        };
        if store.set(&variable.name, value) {
            self.scope_changed();
        }
        Ok(())
    }

    /// The innermost global loop store (where `set_loop_variable` puts
    /// global loop variables).
    fn current_loop_store(&mut self) -> Option<&mut LoopStore> {
        let ctx = match self.current_global_ctx_ref() {
            CtxRef::Global(i) => self.globals.get_mut(i),
            CtxRef::Function(i) => self.functions.get_mut(i),
        };
        ctx.and_then(|c| c.loops.last_mut())
    }

    /// Sets the loop state (`for`, `tablerow`, `while`) on the innermost loop
    /// store lazily: no `Object` is allocated until the template reads it.
    pub(crate) fn set_loop_state(&mut self, name: &'static str, length: i64, reads: Option<LoopReads>) {
        if let Some(store) = self.current_loop_store() {
            *store.state.get_mut() = Some(LoopState {
                name,
                length,
                object: None,
                pending: None,
                shape: None,
                read: false,
                current: None,
                reads,
            });
            self.scope_changed();
        }
    }

    /// Sets the members of the current iteration on the loop state object
    /// (see [`LoopState`]): deferred until the state variable is read.
    pub(crate) fn set_loop_members(&mut self, members: LoopMembers) {
        let Some(state) = self.current_loop_store().and_then(|s| s.state.get_mut().as_mut()) else {
            return;
        };
        state.current = Some(members);
        if state.read
            && let Some(object) = &state.object
        {
            members.write(object, &mut state.shape);
        } else {
            state.pending = Some(members);
        }
    }

    /// The item after the current one, when reading `last` already moved the
    /// innermost loop to it.
    pub(crate) fn take_loop_next(&mut self) -> Option<Option<Value>> {
        self.current_loop_store()?.state.get_mut().as_mut()?.reads.as_mut()?.next.take()
    }

    fn loop_state(&mut self, name: &str) -> Option<&mut LoopState> {
        let mut hidden = false;
        let functions = self.functions.iter_mut().rev().take_while(|ctx| {
            let searched = !hidden;
            hidden |= ctx.hide_parent;
            searched
        });
        functions
            .chain(self.globals.iter_mut().rev())
            .flat_map(|ctx| ctx.loops.iter_mut().rev())
            .find_map(|store| store.state.get_mut().as_mut().filter(|state| state.name == name))
    }

    /// `last`, `length` or `rindex` read from the loop state `name` (`for`,
    /// `tablerow`), `None` outside such a loop. See [`LoopReads`].
    pub(crate) fn loop_member(&mut self, name: &str, member: &Variable, span: Span) -> Result<Option<Value>> {
        let Some(LoopState { current: Some(current), reads: Some(reads), .. }) = self.loop_state(name) else {
            return Ok(None);
        };
        let current = *current;
        let following = usize::try_from(current.index).unwrap_or(0) + 1;
        if &*member.name == "last" {
            let Some(version) = reads.version else { return Ok(Some(Value::Bool(current.last))) };
            if reads.next.is_some() || reads.take.is_some_and(|t| following >= t) {
                return Ok(Some(Value::Bool(current.last)));
            }
            let (now, next) = match &reads.source {
                Value::Array(a) => (a.version(), a.get(reads.skip + following)),
                Value::Object(o) => {
                    let (o, index) = (o.clone(), reads.skip + following);
                    let next = o.entry_at(index).map(|(key, value)| self.new_pair(key, value));
                    (o.version(), next)
                }
                _ => return Ok(Some(Value::Bool(current.last))),
            };
            if now != version {
                return Err(RuntimeError::new(
                    span,
                    "Unexpected exception while accessing target expression: Collection was modified; enumeration operation may not execute.",
                ));
            }
            let last = next.is_none();
            if let Some(reads) = self.loop_state(name).and_then(|state| state.reads.as_mut()) {
                reads.next = Some(next);
            }
            return Ok(Some(Value::Bool(last)));
        }
        let length = match reads.length {
            Some(length) => length,
            None => {
                // taken out while counting: it borrows the context
                let Some(mut reads) = self.loop_state(name).and_then(|state| state.reads.take()) else {
                    return Ok(None);
                };
                let length = i64::try_from(reads.count(self, member.span)?).unwrap_or(i64::MAX);
                reads.length = Some(length);
                if let Some(state) = self.loop_state(name) {
                    state.reads = Some(reads);
                }
                length
            }
        };
        Ok(Some(Value::Int(if &*member.name == "length" { length } else { length - current.index - 1 })))
    }

    // ------------------------------------------------------------------
    // Output
    // ------------------------------------------------------------------

    /// Starts capturing output into a buffer.
    pub fn push_capture(&mut self) {
        self.captures.push(String::new());
    }

    /// Stops capturing and returns the captured text.
    pub fn pop_capture(&mut self) -> String {
        self.captures.pop().unwrap_or_default()
    }

    /// Whether output is currently captured.
    pub fn is_capturing(&self) -> bool {
        !self.captures.is_empty()
    }

    /// Finishes the render: flushes the sink.
    pub fn flush(&mut self) -> Result<()> {
        self.sink.flush().map_err(|e| RuntimeError::with_kind(ErrorKind::Io, Span::default(), e))
    }

    fn write_chunk(&mut self, text: &str) -> Result<bool> {
        if text.is_empty() {
            return Ok(true);
        }
        let limit = self.limits.output_limit.unwrap_or(self.limits.limit_to_string);
        let (part, complete) = if limit == 0 {
            (text, true)
        } else {
            let units = utf16_len(text);
            let remaining = limit.saturating_sub(self.output_len);
            if units > remaining && self.limits.output_limit_throws {
                return Err(RuntimeError::limit(
                    self.loops.last().map_or(Span::default(), |l| l.span),
                    format!("Rendered output exceeds OutputLimit `{limit}`."),
                ));
            }
            if units <= remaining {
                self.output_len += units;
                (text, true)
            } else {
                self.output_len += remaining;
                (&text[..utf16_prefix(text, remaining)], false)
            }
        };
        self.emit(part)?;
        if !complete {
            if !self.output_ellipsis {
                self.output_ellipsis = true;
                self.emit("...")?;
            }
            return Ok(false);
        }
        Ok(true)
    }

    fn emit(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        match self.captures.last_mut() {
            Some(buffer) => {
                buffer.push_str(text);
                Ok(())
            }
            None => self.sink.write_str(text).map_err(|e| RuntimeError::with_kind(ErrorKind::Io, Span::default(), e)),
        }
    }

    /// Writes text, applying the current indentation.
    pub fn write(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let Some(indent) = self.current_indent.take() else {
            self.previous_text_was_newline = text.ends_with('\n');
            self.write_chunk(text)?;
            return Ok(());
        };
        let result = self.write_indented(text, indent.as_str());
        self.current_indent = Some(indent);
        result
    }

    fn write_indented(&mut self, text: &str, indent: &str) -> Result<()> {
        let mut index = 0usize;
        let bytes = text.as_bytes();
        while index < text.len() {
            match text[index..].find('\n') {
                None => {
                    if self.previous_text_was_newline {
                        if !self.write_chunk(indent)? {
                            return Ok(());
                        }
                        self.previous_text_was_newline = false;
                    }
                    self.write_chunk(&text[index..])?;
                    break;
                }
                Some(rel) => {
                    let nl = index + rel;
                    let length = nl - index;
                    if self.previous_text_was_newline
                        && (self.options.indent_on_empty_lines
                            || (length != 0 && (length != 1 || bytes[index] != b'\r')))
                    {
                        if !self.write_chunk(indent)? {
                            return Ok(());
                        }
                        self.previous_text_was_newline = false;
                    }
                    if !self.write_chunk(&text[index..=nl])? {
                        return Ok(());
                    }
                    index = nl + 1;
                    self.previous_text_was_newline = true;
                }
            }
        }
        Ok(())
    }

    /// Writes `value` HTML-encoded, as [`Self::write_value`] would format
    /// it (`auto_escape`, ADR 0028). Numbers and booleans have nothing to
    /// encode.
    pub fn write_value_escaped(&mut self, value: &Value) -> Result<()> {
        match value {
            Value::String(s) => {
                let encoded = crate::escape::html_encode(s);
                self.write(&encoded)
            }
            Value::Null
            | Value::Empty
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::BigInt(_)
            | Value::Double(_)
            | Value::Float(_)
            | Value::Decimal(_) => self.write_value(value),
            _ => {
                if value.is_null_or_empty_object() {
                    return Ok(());
                }
                match self.to_string(value)? {
                    Some(text) => {
                        let encoded = crate::escape::html_encode(&text);
                        self.write(&encoded)
                    }
                    None => Ok(()),
                }
            }
        }
    }

    /// Writes a value converted with [`Self::to_string`].
    pub fn write_value(&mut self, value: &Value) -> Result<()> {
        if value.is_null_or_empty_object() {
            return Ok(());
        }
        // At most 32 characters, below any string limit that could cut them,
        // so they convert exactly as `to_string` would, without allocating.
        let max = self.limits.limit_to_string;
        let short = self.tostr_level == 0 && (max == 0 || max > 32);
        match value {
            Value::String(s) => return self.write(s),
            Value::Char(c) => return self.write(c.encode_utf8(&mut [0; 4])),
            Value::Bool(b) if short => return self.write(if *b { "true" } else { "false" }),
            Value::Int(i) if short => {
                let mut buf = [0u8; 20];
                return self.write(format_i64(*i, &mut buf));
            }
            Value::Double(d) if short => {
                let mut buf = [0u8; 32];
                return self.write(scribra_syntax::numfmt::write_f64(*d, &mut buf));
            }
            Value::Float(f) if short => {
                let mut buf = [0u8; 32];
                return self.write(scribra_syntax::numfmt::write_f32(*f, &mut buf));
            }
            _ => {}
        }
        let text = self.to_string(value)?;
        if let Some(text) = text {
            self.write(&text)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // String conversion
    // ------------------------------------------------------------------

    /// Converts a value to its output form (`null` for `null`/`empty`).
    pub fn to_string(&mut self, value: &Value) -> Result<Option<String>> {
        self.stringify_core(value, false)
    }

    /// The text of a string value when converting it with
    /// [`Context::to_string`] would return it unchanged (it is within the
    /// string limit), so it can be borrowed instead of copied.
    #[inline]
    pub(crate) fn plain_str<'v>(&self, value: &'v Value) -> Option<&'v str> {
        let Value::String(s) = value else { return None };
        let max = self.limits.limit_to_string;
        // UTF-16 units never exceed UTF-8 bytes: the length is a quick bound
        (self.tostr_level == 0 && (max == 0 || s.len() < max || utf16_len(s) < max)).then_some(&**s)
    }

    /// Converts a value to a string, mapping `null` to `""`.
    pub fn to_string_or_empty(&mut self, value: &Value) -> Result<String> {
        Ok(self.to_string(value)?.unwrap_or_default())
    }

    /// [`Self::to_string_or_empty`] with `formatter` applied to the numbers
    /// and dates of `value`, at any depth (`object.format` with a culture).
    pub fn to_string_with(&mut self, value: &Value, formatter: Arc<ScalarFormatter>) -> Result<String> {
        let previous = self.scalar_formatter.replace(formatter);
        let result = self.to_string_or_empty(value);
        self.scalar_formatter = previous;
        result
    }

    /// Converts a value to a string cut to `limit` UTF-16 units (plus `...`),
    /// whatever the string limit of the context is.
    pub(crate) fn truncated_text(&mut self, value: &Value, limit: usize) -> Result<Option<String>> {
        let limits = (self.limits.limit_to_string, self.limits.string_limit_throws);
        let state = (self.tostr_level, self.tostr_len);
        (self.limits.limit_to_string, self.limits.string_limit_throws) = (limit, false);
        (self.tostr_level, self.tostr_len) = (0, 0);
        let result = self.stringify_core(value, false);
        (self.limits.limit_to_string, self.limits.string_limit_throws) = limits;
        (self.tostr_level, self.tostr_len) = state;
        result
    }

    fn stringify_core(&mut self, value: &Value, nested: bool) -> Result<Option<String>> {
        if self.tostr_level == 0 {
            self.tostr_len = 0;
        }
        let previous_len = self.tostr_len;
        self.tostr_level += 1;
        let result = self.stringify_level(value, nested, previous_len);
        self.tostr_level -= 1;
        self.tostr_len = previous_len;
        result
    }

    fn stringify_level(&mut self, value: &Value, nested: bool, previous_len: usize) -> Result<Option<String>> {
        let limit = self.limits.object_recursion_limit;
        if limit != 0 && self.tostr_level > limit {
            return Err(RuntimeError::limit(
                Span::default(),
                "Structure is too deeply nested or contains reference loops.",
            ));
        }
        let result = if let Value::Object(_) = value {
            // Objects format through an extra level, like the reference
            // engine's IFormattable path.
            self.tostr_level += 1;
            let r = if limit != 0 && self.tostr_level > limit {
                Err(RuntimeError::limit(Span::default(), "Structure is too deeply nested or contains reference loops."))
            } else {
                self.stringify_impl(value, nested)
            };
            self.tostr_level -= 1;
            r?
        } else {
            self.stringify_impl(value, nested)?
        };
        let max = self.limits.limit_to_string;
        if max > 0
            && let Some(text) = &result
        {
            let remaining = max.saturating_sub(previous_len);
            let units = utf16_len(text);
            if units >= remaining && !(units == 0 && remaining == 0 && text.is_empty()) {
                if self.limits.string_limit_throws {
                    return Err(RuntimeError::limit(
                        Span::default(),
                        format!("String conversion reaches LimitToString `{max}`."),
                    ));
                }
                let mut cut = text[..utf16_prefix(text, remaining)].to_string();
                if self.tostr_level == 1 {
                    cut.push_str("...");
                }
                return Ok(Some(cut));
            }
        }
        Ok(result)
    }

    fn nested_to_string(&mut self, value: &Value, prefix_len: usize) -> Result<Option<String>> {
        // One native frame per nesting level: deep or cyclic structures stop
        // at the native depth limit (and the stack grows on demand) even when
        // the object recursion limit is disabled.
        self.enter_native(Span::default())?;
        let previous = self.tostr_len;
        self.tostr_len += prefix_len;
        let r = if self.needs_stack_check() {
            scribra_syntax::stack::grow(|| self.stringify_core(value, true))
        } else {
            self.stringify_core(value, true)
        };
        self.tostr_len = previous;
        self.leave_native();
        r
    }

    /// Appends `text` to `out` within the string limit; `false` when the
    /// limit was reached.
    fn try_append(&self, out: &mut Utf16Buf, text: &str) -> Result<bool> {
        let max = self.limits.limit_to_string;
        let units = utf16_len(text);
        if max > 0 {
            let used = self.tostr_len + out.units;
            let remaining = max.saturating_sub(used);
            if units >= remaining {
                if self.limits.string_limit_throws {
                    return Err(RuntimeError::limit(
                        Span::default(),
                        format!("String conversion reaches LimitToString `{max}`."),
                    ));
                }
                out.push(&text[..utf16_prefix(text, remaining)], remaining.min(units));
                return Ok(false);
            }
        }
        out.push(text, units);
        Ok(true)
    }

    fn stringify_impl(&mut self, value: &Value, nested: bool) -> Result<Option<String>> {
        let max = self.limits.limit_to_string;
        if max > 0 && self.tostr_len >= max {
            return Ok(Some(String::new()));
        }
        if let Some(formatter) = self.scalar_formatter.clone()
            && let Some(text) = formatter(self, value)?
        {
            return Ok(Some(text));
        }
        Ok(Some(match value {
            Value::String(s) => {
                if max > 0 && self.tostr_len + utf16_len(s) >= max {
                    let index = max.saturating_sub(self.tostr_len);
                    if index == 0 {
                        return Ok(Some(String::new()));
                    }
                    let cut = &s[..utf16_prefix(s, index)];
                    return Ok(Some(if nested { format!("\"{}", escape_string(cut)) } else { cut.to_string() }));
                }
                if nested { format!("\"{}\"", escape_string(s)) } else { s.to_string() }
            }
            Value::Null | Value::Empty => {
                return Ok(if nested { Some("null".into()) } else { None });
            }
            Value::Bool(b) => if *b { "true" } else { "false" }.into(),
            Value::Int(i) => i.to_string(),
            Value::Long(i) => i.to_string(),
            Value::BigInt(b) => b.to_string(),
            Value::Char(c) => c.to_string(),
            Value::DateEnum(e) => e.name().to_string(),
            Value::Double(d) => scribra_syntax::numfmt::format_f64(*d),
            Value::Float(f) => scribra_syntax::numfmt::format_f32(*f),
            Value::Decimal(d) => d.to_string(),
            Value::DateTime(dt) => {
                let formatter = self.env.date_formatter.clone();
                match formatter {
                    Some(fmt) => fmt(self, *dt)?,
                    None => dt.to_iso_string().chars().take(19).collect(),
                }
            }
            Value::TimeSpan(ts) => ts.to_string(),
            Value::Array(_) | Value::Range(_) => {
                // Lazy: a range is printed value by value, so the string
                // limit stops a huge range early.
                let items = crate::iter::list_values(value);
                let mut out = Utf16Buf::default();
                if !self.try_append(&mut out, "[")? {
                    return Ok(Some(out.text));
                }
                let rec_limit = self.limits.object_recursion_limit;
                let scalar_ok = (rec_limit == 0 || self.tostr_level < rec_limit) && self.scalar_formatter.is_none();
                for (i, item) in items.enumerate() {
                    let item = &item;
                    if i & 0x3ff == 0 {
                        self.check_cancelled(Span::default())?;
                    }
                    if i > 0 && !self.try_append(&mut out, ", ")? {
                        return Ok(Some(out.text));
                    }
                    let appended = if scalar_ok {
                        match item {
                            Value::Null | Value::Empty => Some(self.try_append(&mut out, "null")?),
                            Value::Bool(b) => Some(self.try_append(&mut out, if *b { "true" } else { "false" })?),
                            Value::Int(v) => {
                                let mut buf = [0u8; 20];
                                Some(self.try_append(&mut out, format_i64(*v, &mut buf))?)
                            }
                            Value::Double(d) => {
                                let mut buf = [0u8; 32];
                                Some(self.try_append(&mut out, scribra_syntax::numfmt::write_f64(*d, &mut buf))?)
                            }
                            Value::Float(f) => {
                                let mut buf = [0u8; 32];
                                Some(self.try_append(&mut out, scribra_syntax::numfmt::write_f32(*f, &mut buf))?)
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(ok) = appended {
                        if !ok {
                            return Ok(Some(out.text));
                        }
                        continue;
                    }
                    let prefix = out.units;
                    let item_str = self.nested_to_string(item, prefix)?.unwrap_or_default();
                    if !self.try_append(&mut out, &item_str)? {
                        return Ok(Some(out.text));
                    }
                }
                self.try_append(&mut out, "]")?;
                out.text
            }
            Value::Object(o) => {
                let entries = o.entries();
                let mut out = Utf16Buf::default();
                if !self.try_append(&mut out, "{")? {
                    return Ok(Some(out.text));
                }
                for (i, (key, item)) in entries.iter().enumerate() {
                    self.check_cancelled(Span::default())?;
                    if i > 0 && !self.try_append(&mut out, ", ")? {
                        return Ok(Some(out.text));
                    }
                    let key_text = if is_simple_key(key) {
                        key.to_string()
                    } else {
                        let prefix = out.units;
                        self.nested_to_string(&Value::String(key.clone()), prefix)?.unwrap_or_default()
                    };
                    if !self.try_append(&mut out, &key_text)? || !self.try_append(&mut out, ": ")? {
                        return Ok(Some(out.text));
                    }
                    let prefix = out.units;
                    let item_str = self.nested_to_string(item, prefix)?.unwrap_or_default();
                    if !self.try_append(&mut out, &item_str)? {
                        return Ok(Some(out.text));
                    }
                }
                self.try_append(&mut out, "}")?;
                out.text
            }
            Value::Function(f) => match &*f.0 {
                crate::function::FunctionKind::Script { decl } => decl.source.slice(decl.span).to_string(),
                _ => "<function>".to_string(),
            },
        }))
    }

    /// The clock for `date.now`.
    pub fn now(&mut self, span: Span) -> Result<DateTime> {
        if !self.env.capabilities.clock {
            return Err(RuntimeError::with_kind(
                ErrorKind::Permission,
                span,
                "Access to the clock is not allowed by the sandbox.",
            ));
        }
        if self.speculating {
            // the clock is impure: unknown until the pass is exact again
            return Err(RuntimeError::suspend(span));
        }
        let env = Arc::clone(&self.env);
        let read = move || read_clock(&env, span);
        match self.async_run.as_deref_mut() {
            Some(run) => run.clock(read),
            None => read(),
        }
    }

    /// The clock, read without recording it in an asynchronous render.
    fn read_clock(&self, span: Span) -> Result<DateTime> {
        if !self.env.capabilities.clock {
            return Err(RuntimeError::with_kind(
                ErrorKind::Permission,
                span,
                "Access to the clock is not allowed by the sandbox.",
            ));
        }
        read_clock(&self.env, span)
    }
}

fn read_clock(env: &Environment, span: Span) -> Result<DateTime> {
    if let Some(clock) = &env.clock {
        return Ok(clock());
    }
    system_now()
        .ok_or_else(|| RuntimeError::with_kind(ErrorKind::Permission, span, "No clock is available on this platform."))
}

impl Drop for Context<'_> {
    fn drop(&mut self) {
        if let Some(run) = self.async_run.as_deref_mut() {
            std::mem::swap(&mut self.template_cache, &mut run.template_cache);
        }
        if self.options.break_cycles {
            self.break_cycles();
        }
    }
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn system_now() -> Option<DateTime> {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
    let secs = i64::try_from(since.as_secs()).ok()?;
    DateTime::from_unix(secs, since.subsec_nanos())
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn system_now() -> Option<DateTime> {
    None
}

/// Whether `key` can be printed without quotes in an object literal.
pub fn is_simple_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// Escapes a string like the reference `string.escape`.
pub fn escape_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 32 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// The exact length of `range`, for messages.
fn value_count(range: &Range) -> String {
    match range.count() {
        Value::BigInt(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        _ => range.len().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::format_i64;

    #[test]
    fn integers_format_like_to_string() {
        let mut buf = [0u8; 20];
        for value in [0, 1, -1, 9, 10, -10, 12345, i64::MAX, i64::MIN, i64::MIN + 1, 1_000_000_000_000] {
            assert_eq!(format_i64(value, &mut buf), value.to_string());
        }
    }
}
