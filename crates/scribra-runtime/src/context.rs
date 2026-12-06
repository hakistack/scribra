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

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use scribra_syntax::ast::{Page, Variable, VariableScope};
use scribra_syntax::{ParserOptions, SourceFile, Span};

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
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Environment")
            .field("options", &self.options)
            .field("limits", &self.limits)
            .field("capabilities", &self.capabilities)
            .field("has_loader", &self.loader.is_some())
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
            clock: None,
            date_formatter: None,
            include_parser_options: ParserOptions::default(),
            per_render_namespaces: Vec::new(),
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
    loops: Vec<Object>,
    hide_parent: bool,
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

/// Default [`Context::max_native_depth`]: nested evaluation frames allowed
/// before "near to stack overflow" is reported. Far above what the default
/// recursion limit (100 calls) reaches; it bounds the heap-allocated stack
/// segments when limits are disabled.
pub const DEFAULT_MAX_NATIVE_DEPTH: u32 = 10_000;

/// Mutable state of one render.
pub struct Context<'o> {
    env: Arc<Environment>,
    /// Behavior options (copied from the environment, adjustable per render).
    pub options: Options,
    /// Budgets (copied from the environment, adjustable per render).
    pub limits: Limits,
    cancellation: Option<CancellationToken>,
    deadline: Deadline,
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
    functions: Vec<VarCtx>,
    locals: Vec<VarCtx>,

    pub(crate) flow: Flow,
    loops: Vec<LoopFrame>,
    loop_depth: u32,
    loop_step: u64,
    call_depth: u32,
    pub(crate) include_depth: u32,

    sink: Box<dyn Output + 'o>,
    captures: Vec<String>,
    pub(crate) current_indent: Option<Arc<str>>,
    pub(crate) previous_text_was_newline: bool,
    output_len: usize,
    output_ellipsis: bool,

    tostr_level: u32,
    tostr_len: usize,
    compare_level: u32,

    pub(crate) source: SourceFile,
    pub(crate) block_delegates: Vec<Function>,
    pub(crate) case_values: Vec<Value>,
    pub(crate) template_cache: HashMap<String, Arc<Page>>,
    allocated: Vec<WeakCollection>,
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

/// UTF-16 length, the unit of the reference engine's string limits.
pub fn utf16_len(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.chars().map(char::len_utf16).sum() }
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
        let builtins = if env.per_render_namespaces.is_empty() {
            env.builtins.clone()
        } else {
            let root = env.builtins.shallow_clone();
            for name in &env.per_render_namespaces {
                if let Some(Value::Object(ns)) = root.get(name) {
                    root.replace_keeping_flags(name, Value::Object(ns.shallow_clone()));
                }
            }
            root.set_readonly(true);
            root
        };
        let mut ctx = Context {
            env,
            options,
            limits,
            cancellation: None,
            deadline,
            instructions: 0,
            stack_base: stack_marker(),
            native_depth: 0,
            stack_budget: DEFAULT_STACK_BUDGET,
            max_native_depth: DEFAULT_MAX_NATIVE_DEPTH,
            enable_output: true,
            globals: Vec::new(),
            host_global_count: 0,
            functions: Vec::new(),
            locals: Vec::new(),
            flow: Flow::None,
            loops: Vec::new(),
            loop_depth: 0,
            loop_step: 0,
            call_depth: 0,
            include_depth: 0,
            sink,
            captures: Vec::new(),
            current_indent: None,
            previous_text_was_newline: false,
            output_len: 0,
            output_ellipsis: false,
            tostr_level: 0,
            tostr_len: 0,
            compare_level: 0,
            source: SourceFile::new("<input>", ""),
            block_delegates: Vec::new(),
            case_values: Vec::new(),
            template_cache: HashMap::new(),
            allocated: Vec::new(),
            roots: Vec::new(),
            state: HashMap::new(),
        };
        ctx.push_global(builtins);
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

    /// Creates an array owned by this render.
    pub fn new_array(&mut self, items: Vec<Value>) -> Array {
        let array = Array::from_vec(items);
        if self.options.break_cycles {
            self.allocated.push(array.weak());
        }
        array
    }

    /// Creates an array standing for a lazy sequence (a reference-engine
    /// `ScriptRange`), owned by this render.
    pub fn new_iterator(&mut self, items: Vec<Value>) -> Array {
        let array = Array::new_iterator(items);
        if self.options.break_cycles {
            self.allocated.push(array.weak());
        }
        array
    }

    /// Creates an object owned by this render.
    pub fn new_object(&mut self) -> Object {
        let object = Object::new();
        if self.options.break_cycles {
            self.allocated.push(object.weak());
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
    pub fn check_abort(&mut self, span: Span) -> Result<()> {
        self.instructions += 1;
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
    pub fn enter_native(&mut self, span: Span) -> Result<()> {
        if self.max_native_depth != 0 && self.native_depth >= self.max_native_depth {
            return Err(near_stack_overflow(span));
        }
        self.check_stack(span)?;
        self.native_depth += 1;
        Ok(())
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
    pub fn enter_recursive(&mut self, span: Span, node: &dyn Fn() -> String) -> Result<()> {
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
        let global_store = Object::new();
        match owner {
            CtxRef::Global(i) => self.globals[i].loops.push(global_store),
            CtxRef::Function(i) => self.functions[i].loops.push(global_store),
        }
        if let Some(local) = self.locals.last_mut() {
            local.loops.push(Object::new());
        }
        self.enter_loop_scope();
    }

    pub(crate) fn exit_loop(&mut self) {
        if let Some(frame) = self.loops.pop() {
            match frame.owner {
                CtxRef::Global(i) => {
                    if let Some(g) = self.globals.get_mut(i) {
                        g.loops.pop();
                    }
                }
                CtxRef::Function(i) => {
                    if let Some(g) = self.functions.get_mut(i) {
                        g.loops.pop();
                    }
                }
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
        self.loop_step += 1;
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
        self.globals.push(VarCtx { local: Some(object), ..VarCtx::default() });
    }

    pub(crate) fn pop_global_only(&mut self) {
        if self.globals.len() > 1 {
            self.globals.pop();
        }
    }

    /// Pops the last global object.
    pub fn pop_global(&mut self) -> Option<Object> {
        if self.globals.len() <= 1 {
            return None;
        }
        let g = self.globals.pop();
        self.pop_local();
        g.and_then(|g| g.local)
    }

    /// The object receiving top-level assignments (`this`).
    pub fn current_global(&self) -> Object {
        self.globals.last().and_then(|g| g.local.clone()).unwrap_or_default()
    }

    /// The builtin object of this render (with its per-render copies of
    /// writable namespaces such as `date`).
    pub fn builtins(&self) -> Object {
        self.globals.first().and_then(|g| g.local.clone()).unwrap_or_else(|| self.env.builtins.clone())
    }

    pub(crate) fn push_local(&mut self) {
        self.locals.push(VarCtx { local: Some(Object::new()), ..VarCtx::default() });
    }

    pub(crate) fn pop_local(&mut self) {
        self.locals.pop();
    }

    pub(crate) fn push_function(&mut self, vars: Option<Object>, hide_parent: bool) {
        self.functions.push(VarCtx { local: vars, loops: Vec::new(), hide_parent });
        self.push_local();
    }

    pub(crate) fn pop_function(&mut self) {
        if let Some(f) = self.functions.pop()
            && let Some(vars) = f.local
        {
            vars.clear();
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

    fn lookup_in(ctx: &VarCtx, name: &str) -> Option<Value> {
        for store in ctx.loops.iter().rev() {
            if let Some(v) = store.get(name) {
                return Some(v);
            }
        }
        ctx.local.as_ref().and_then(|o| o.get(name))
    }

    /// Reads a variable. `Ok(None)` when it does not exist (non-strict).
    pub(crate) fn try_get_variable(&self, variable: &Variable) -> Result<Option<Value>> {
        match variable.scope {
            VariableScope::Global => {
                for f in self.functions.iter().rev() {
                    if let Some(v) = Self::lookup_in(f, &variable.name) {
                        return Ok(Some(v));
                    }
                    if f.hide_parent {
                        break;
                    }
                }
                for g in self.globals.iter().rev() {
                    if let Some(v) = Self::lookup_in(g, &variable.name) {
                        return Ok(Some(v));
                    }
                }
                Ok(None)
            }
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
                    if let Some(v) = store.get(&variable.name) {
                        return Ok(Some(v));
                    }
                }
                let object = local.local.clone().or_else(|| self.globals.last().and_then(|g| g.local.clone()));
                Ok(object.and_then(|o| o.get(&variable.name)))
            }
        }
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
            VariableScope::Local => {
                let local = self.locals.last().and_then(|l| l.local.clone());
                local.or_else(|| self.globals.last().and_then(|g| g.local.clone())).ok_or_else(|| {
                    RuntimeError::new(
                        variable.span,
                        format!(
                            "Invalid usage of the local variable `{}` in the current context",
                            variable.display_name()
                        ),
                    )
                })
            }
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
        let store = self.store_for_write(variable)?;
        store.set_with(variable.name.clone(), value, readonly).map_err(|_| {
            RuntimeError::new(
                variable.span,
                format!("Cannot set value on the readonly variable `{}`", variable.display_name()),
            )
        })
    }

    /// Assigns a variable, replacing a read-only one.
    pub(crate) fn force_set_variable(&mut self, variable: &Variable, value: Value, readonly: bool) -> Result<()> {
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
        let store = match variable.scope {
            VariableScope::Global => {
                let ctx = match self.current_global_ctx_ref() {
                    CtxRef::Global(i) => self.globals.get(i),
                    CtxRef::Function(i) => self.functions.get(i),
                };
                ctx.and_then(|c| c.loops.last().cloned())
            }
            VariableScope::Local => self.locals.last().and_then(|l| l.loops.last().cloned()),
        };
        let Some(store) = store else {
            return Err(RuntimeError::new(variable.span, "Cannot set a loop variable without a loop variable store."));
        };
        store.set(variable.name.clone(), value).map_err(|_| {
            RuntimeError::new(variable.span, format!("Cannot set value on the variable `{}`", variable.display_name()))
        })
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
        let Some(indent) = self.current_indent.clone() else {
            self.previous_text_was_newline = text.ends_with('\n');
            self.write_chunk(text)?;
            return Ok(());
        };
        let mut index = 0usize;
        let bytes = text.as_bytes();
        while index < text.len() {
            match text[index..].find('\n') {
                None => {
                    if self.previous_text_was_newline {
                        if !self.write_chunk(&indent)? {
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
                        if !self.write_chunk(&indent)? {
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

    /// Writes a value converted with [`Self::to_string`].
    pub fn write_value(&mut self, value: &Value) -> Result<()> {
        if value.is_null_or_empty_object() {
            return Ok(());
        }
        if let Value::String(s) = value {
            return self.write(s);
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

    /// Converts a value to a string, mapping `null` to `""`.
    pub fn to_string_or_empty(&mut self, value: &Value) -> Result<String> {
        Ok(self.to_string(value)?.unwrap_or_default())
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
        let previous = self.tostr_len;
        self.tostr_len += prefix_len;
        let r = self.stringify_core(value, true);
        self.tostr_len = previous;
        r
    }

    /// Appends `text` to `out` within the string limit; `false` when the
    /// limit was reached.
    fn try_append(&self, out: &mut String, text: &str) -> Result<bool> {
        let max = self.limits.limit_to_string;
        if max > 0 {
            let used = self.tostr_len + utf16_len(out);
            let remaining = max.saturating_sub(used);
            let units = utf16_len(text);
            if units >= remaining {
                if self.limits.string_limit_throws {
                    return Err(RuntimeError::limit(
                        Span::default(),
                        format!("String conversion reaches LimitToString `{max}`."),
                    ));
                }
                out.push_str(&text[..utf16_prefix(text, remaining)]);
                return Ok(false);
            }
        }
        out.push_str(text);
        Ok(true)
    }

    fn stringify_impl(&mut self, value: &Value, nested: bool) -> Result<Option<String>> {
        let max = self.limits.limit_to_string;
        if max > 0 && self.tostr_len >= max {
            return Ok(Some(String::new()));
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
            Value::BigInt(b) => b.to_string(),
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
                let mut out = String::new();
                if !self.try_append(&mut out, "[")? {
                    return Ok(Some(out));
                }
                for (i, item) in items.enumerate() {
                    let item = &item;
                    self.check_cancelled(Span::default())?;
                    if i > 0 && !self.try_append(&mut out, ", ")? {
                        return Ok(Some(out));
                    }
                    let prefix = utf16_len(&out);
                    let item_str = self.nested_to_string(item, prefix)?.unwrap_or_default();
                    if !self.try_append(&mut out, &item_str)? {
                        return Ok(Some(out));
                    }
                }
                self.try_append(&mut out, "]")?;
                out
            }
            Value::Object(o) => {
                let entries = o.entries();
                let mut out = String::new();
                if !self.try_append(&mut out, "{")? {
                    return Ok(Some(out));
                }
                for (i, (key, item)) in entries.iter().enumerate() {
                    self.check_cancelled(Span::default())?;
                    if i > 0 && !self.try_append(&mut out, ", ")? {
                        return Ok(Some(out));
                    }
                    let key_text = if is_simple_key(key) {
                        key.to_string()
                    } else {
                        let prefix = utf16_len(&out);
                        self.nested_to_string(&Value::String(key.clone()), prefix)?.unwrap_or_default()
                    };
                    if !self.try_append(&mut out, &key_text)? || !self.try_append(&mut out, ": ")? {
                        return Ok(Some(out));
                    }
                    let prefix = utf16_len(&out);
                    let item_str = self.nested_to_string(item, prefix)?.unwrap_or_default();
                    if !self.try_append(&mut out, &item_str)? {
                        return Ok(Some(out));
                    }
                }
                self.try_append(&mut out, "}")?;
                out
            }
            Value::Function(f) => match &*f.0 {
                crate::function::FunctionKind::Script { decl } => decl.source.slice(decl.span).to_string(),
                _ => "<function>".to_string(),
            },
        }))
    }

    /// The clock for `date.now`.
    pub fn now(&self, span: Span) -> Result<DateTime> {
        if !self.env.capabilities.clock {
            return Err(RuntimeError::with_kind(
                ErrorKind::Permission,
                span,
                "Access to the clock is not allowed by the sandbox.",
            ));
        }
        if let Some(clock) = &self.env.clock {
            return Ok(clock());
        }
        system_now().ok_or_else(|| {
            RuntimeError::with_kind(ErrorKind::Permission, span, "No clock is available on this platform.")
        })
    }
}

impl Drop for Context<'_> {
    fn drop(&mut self) {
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
