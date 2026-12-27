//! `include` and `include_join`.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, RwLock};

use scribra_syntax::ast::{Page, Variable, VariableScope};
use scribra_syntax::{Diagnostics, SourceFile, Span, parse};

use crate::context::Context;
use crate::context::Environment;
use crate::error::{ErrorKind, Result, RuntimeError};
use crate::function::Effects;
use crate::function::{Args, Function, ParamInfo, ParamKind, Signature, VarParams};
use crate::loader::IncludeRequest;
use crate::loader::{AsyncTemplateLoader, CachePolicy, TemplateLoader};
use crate::task::{AsyncRun, AwaitKey, BoxFuture, Halt, Replayable};
use crate::value::{Object, Value};

/// Compiled templates shared by every render of one engine (ADR 0021,
/// ADR 0026), keyed by resolved path.
///
/// The first render that includes a path loads and parses it, and later
/// renders, on any thread, reuse the parsed page as long as the loader's
/// [`CachePolicy`] says it is current. The cache holds at most `capacity`
/// pages and drops the oldest entry when it is full. Parsing happens
/// outside the lock: two renders that miss at the same time both parse, and
/// the first insert wins.
pub struct IncludeCache {
    capacity: usize,
    entries: RwLock<Entries>,
}

#[derive(Clone)]
struct Cached {
    page: Arc<Page>,
    fingerprint: Option<u64>,
}

#[derive(Default)]
struct Entries {
    pages: HashMap<String, Cached>,
    order: VecDeque<String>,
}

impl fmt::Debug for IncludeCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IncludeCache").field("capacity", &self.capacity).field("len", &self.len()).finish()
    }
}

impl IncludeCache {
    /// A cache keeping at most `capacity` compiled templates.
    pub fn new(capacity: usize) -> Self {
        Self { capacity, entries: RwLock::new(Entries::default()) }
    }

    /// The maximum number of compiled templates kept.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The number of compiled templates currently kept.
    pub fn len(&self) -> usize {
        self.entries.read().map_or(0, |e| e.pages.len())
    }

    /// Whether the cache holds no template.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops every compiled template.
    pub fn clear(&self) {
        if let Ok(mut entries) = self.entries.write() {
            entries.pages.clear();
            entries.order.clear();
        }
    }

    /// Drops the compiled template of one resolved path, if kept.
    pub fn remove(&self, path: &str) {
        if let Ok(mut entries) = self.entries.write()
            && entries.pages.remove(path).is_some()
        {
            entries.order.retain(|p| p != path);
        }
    }

    fn get(&self, path: &str) -> Option<Cached> {
        // a poisoned lock only means another render panicked: skip the cache
        self.entries.read().ok()?.pages.get(path).cloned()
    }

    /// Keeps `page` for `path` and returns the page renders should use.
    /// With `replace`, a kept page with different text is replaced (the
    /// loader's content changed); otherwise the kept page wins, so renders
    /// racing on a miss all use one page.
    fn insert(&self, path: &str, page: Arc<Page>, fingerprint: Option<u64>, replace: bool) -> Arc<Page> {
        if self.capacity == 0 {
            return page;
        }
        let Ok(mut entries) = self.entries.write() else { return page };
        if let Some(existing) = entries.pages.get_mut(path) {
            if !replace || existing.page.source.text() == page.source.text() {
                if fingerprint.is_some() {
                    existing.fingerprint = fingerprint;
                }
                return existing.page.clone();
            }
            *existing = Cached { page: page.clone(), fingerprint };
            return page;
        }
        while entries.pages.len() >= self.capacity {
            let Some(oldest) = entries.order.pop_front() else { break };
            entries.pages.remove(&oldest);
        }
        entries.pages.insert(path.to_string(), Cached { page: page.clone(), fingerprint });
        entries.order.push_back(path.to_string());
        page
    }
}

/// Waits for the futures of an asynchronous loader.
trait Waiter {
    /// The answer of the load `key` (recorded, or from the future `make`
    /// creates), or `None` when the caller cannot wait (a synchronous
    /// render).
    fn wait<T: Replayable>(&mut self, key: AwaitKey, make: impl FnOnce() -> BoxFuture<T>) -> Option<Result<T>>;
}

struct ContextWaiter<'c, 'o> {
    ctx: &'c mut Context<'o>,
    span: Span,
}

impl Waiter for ContextWaiter<'_, '_> {
    fn wait<T: Replayable>(&mut self, key: AwaitKey, make: impl FnOnce() -> BoxFuture<T>) -> Option<Result<T>> {
        self.ctx.await_future(key, Effects::Pure, |_| Ok(make()), self.span)
    }
}

struct RunWaiter<'r>(Option<&'r mut AsyncRun>);

impl Waiter for RunWaiter<'_> {
    fn wait<T: Replayable>(&mut self, key: AwaitKey, make: impl FnOnce() -> BoxFuture<T>) -> Option<Result<T>> {
        let run = self.0.as_deref_mut()?;
        Some(run.await_with(key, Effects::Pure, make).map_err(|halt| match halt {
            Halt::Suspend => RuntimeError::suspend(Span::default()),
            Halt::Interrupted(_) => {
                RuntimeError::with_kind(ErrorKind::Cancelled, Span::default(), "The operation was canceled.")
            }
            Halt::Nondeterministic(message) => RuntimeError::new(Span::default(), message),
        }))
    }
}

/// Why a template could not be loaded. Each caller words it.
enum LoadError {
    NoLoader,
    /// An asynchronous loader, and the caller cannot wait.
    AsyncOnly,
    Null,
    Loader(String),
    Parse(SourceFile, Diagnostics),
    Interrupted(RuntimeError),
}

/// The loaders of an environment, seen through one interface.
enum AnyLoader {
    Sync(Arc<dyn TemplateLoader>),
    Async(Arc<dyn AsyncTemplateLoader>),
}

impl AnyLoader {
    fn of(env: &Environment) -> Option<AnyLoader> {
        match (&env.loader, &env.async_loader) {
            (Some(loader), _) => Some(AnyLoader::Sync(loader.clone())),
            (None, Some(loader)) => Some(AnyLoader::Async(loader.clone())),
            (None, None) => None,
        }
    }

    fn resolve(&self, request: IncludeRequest<'_>) -> std::result::Result<Option<String>, String> {
        match self {
            AnyLoader::Sync(loader) => loader.resolve(request),
            AnyLoader::Async(loader) => loader.resolve(request),
        }
    }

    fn policy(&self) -> CachePolicy {
        match self {
            AnyLoader::Sync(loader) => loader.cache_policy(),
            AnyLoader::Async(loader) => loader.cache_policy(),
        }
    }

    fn fingerprint(&self, path: &str, waiter: &mut impl Waiter) -> std::result::Result<Option<u64>, LoadError> {
        let result = match self {
            AnyLoader::Sync(loader) => loader.fingerprint(path),
            AnyLoader::Async(loader) => match waiter.wait(AwaitKey::fingerprint(path), || loader.fingerprint(path)) {
                Some(result) => result.map_err(LoadError::Interrupted)?,
                None => return Err(LoadError::AsyncOnly),
            },
        };
        result.map_err(LoadError::Loader)
    }

    fn load(&self, path: &str, waiter: &mut impl Waiter) -> std::result::Result<String, LoadError> {
        let result = match self {
            AnyLoader::Sync(loader) => loader.load(path),
            AnyLoader::Async(loader) => match waiter.wait(AwaitKey::load(path), || loader.load(path)) {
                Some(result) => result.map_err(LoadError::Interrupted)?,
                None => return Err(LoadError::AsyncOnly),
            },
        };
        match result {
            Ok(Some(text)) => Ok(text),
            Ok(None) => Err(LoadError::Null),
            Err(message) => Err(LoadError::Loader(message)),
        }
    }
}

/// Loads and parses the template at a resolved `path`, through the
/// engine's cache when it has one. Returns the page and whether it may be
/// kept for the rest of the render without asking the loader again (always,
/// except that an immutable loader's pages need not be copied into the
/// render's own cache: the engine cache answers just as fast).
fn load_page(
    env: &Environment,
    path: &str,
    waiter: &mut impl Waiter,
) -> std::result::Result<(Arc<Page>, bool), LoadError> {
    let loader = AnyLoader::of(env).ok_or(LoadError::NoLoader)?;
    let cache = env.include_cache.as_deref();
    let policy = loader.policy();
    let mut fingerprint = None;
    if let Some(cache) = cache {
        match policy {
            CachePolicy::Immutable => {
                if let Some(cached) = cache.get(path) {
                    return Ok((cached.page, false));
                }
            }
            CachePolicy::Fingerprint => {
                fingerprint = loader.fingerprint(path, waiter)?;
                if let Some(current) = fingerprint
                    && let Some(cached) = cache.get(path)
                    && cached.fingerprint == Some(current)
                {
                    return Ok((cached.page, true));
                }
            }
            CachePolicy::Content => {}
        }
    }
    let text = loader.load(path, waiter)?;
    if let Some(cache) = cache
        && policy != CachePolicy::Immutable
        && let Some(cached) = cache.get(path)
        && cached.page.source.text() == text
    {
        if fingerprint.is_some() {
            cache.insert(path, cached.page.clone(), fingerprint, true);
        }
        return Ok((cached.page, true));
    }
    let source = SourceFile::new(path.to_string(), text);
    let parsed = parse(&source, env.include_parser_options);
    if parsed.has_errors() {
        return Err(LoadError::Parse(source, parsed.diagnostics));
    }
    let page = Arc::new(parsed.page);
    match cache {
        Some(cache) => {
            let immutable = policy == CachePolicy::Immutable;
            Ok((cache.insert(path, page, fingerprint, !immutable), !immutable))
        }
        None => Ok((page, true)),
    }
}

/// Resolves `name` with the engine's loader and returns its compiled
/// template, through the engine's include cache (ADR 0026). This is the
/// host-side counterpart of `include`, for templates the host renders by
/// name: it is not limited by [`Capabilities::include`](crate::Capabilities).
///
/// An asynchronous loader needs `run`, the [`AsyncRun`] of a
/// [`RenderTask`](crate::RenderTask) pass; without one, it is an error.
/// Errors have no location.
pub fn load_template(env: &Environment, name: &str, run: Option<&mut AsyncRun>) -> Result<Arc<Page>> {
    let loader =
        AnyLoader::of(env).ok_or_else(|| RuntimeError::new(Span::default(), "No template loader is configured"))?;
    let path = match loader.resolve(IncludeRequest { name, from: "" }) {
        Ok(Some(path)) => path,
        Ok(None) => return Err(RuntimeError::new(Span::default(), format!("Template `{name}` was not found"))),
        Err(message) => {
            return Err(RuntimeError::new(Span::default(), format!("Unable to resolve template `{name}`: {message}")));
        }
    };
    match load_page(env, &path, &mut RunWaiter(run)) {
        Ok((page, _)) => Ok(page),
        Err(LoadError::NoLoader) => Err(RuntimeError::new(Span::default(), "No template loader is configured")),
        Err(LoadError::AsyncOnly) => Err(RuntimeError::new(Span::default(), async_loader_message(name))),
        Err(LoadError::Null) => Err(RuntimeError::new(Span::default(), format!("Template `{name}` has no content"))),
        Err(LoadError::Loader(message)) => {
            Err(RuntimeError::new(Span::default(), format!("Unable to load template `{path}`: {message}")))
        }
        Err(LoadError::Parse(source, diagnostics)) => Err(RuntimeError::parse(source, diagnostics)),
        Err(LoadError::Interrupted(error)) => Err(error),
    }
}

/// The hot path of `include` with an immutable loader: the engine cache's
/// page, without touching the loader.
fn cached_immutable(env: &Environment, path: &str) -> Option<Arc<Page>> {
    let cache = env.include_cache.as_deref()?;
    let policy = match (&env.loader, &env.async_loader) {
        (Some(loader), _) => loader.cache_policy(),
        (None, Some(loader)) => loader.cache_policy(),
        (None, None) => return None,
    };
    if policy != CachePolicy::Immutable {
        return None;
    }
    cache.get(path).map(|cached| cached.page)
}

fn async_loader_message(name: &str) -> String {
    format!(
        "Unable to include <{name}>. The template loader is asynchronous: it can only be used by an asynchronous render (`render_async`)."
    )
}

/// The `include` builtin: renders another template and returns its output.
pub fn include_function() -> Function {
    let signature = Signature {
        params: vec![ParamInfo::new("template_name", ParamKind::String), ParamInfo::new("value", ParamKind::Any)],
        required: 1,
        var_params: VarParams::Direct,
    };
    let function = Function::host("include", signature, |ctx, args| {
        if args.is_empty() {
            return Err(
                args.call_error("Expecting at least the name of the template to include for the <include> function")
            );
        }
        let name = ctx.to_string(args.get(0))?;
        let span = args.span();
        let path = resolve(ctx, name.as_deref(), span)?;
        let page = load(ctx, &path, span)?;
        let values = args.values().to_vec();
        let named = args.named().cloned();
        render(ctx, &page, values, named, span).map(Value::from)
    });
    function.with_effects(Effects::Pure)
}

/// The `include_join` builtin: renders several templates joined by a
/// separator, with optional prefix and suffix (`tpl:name` renders a
/// template for those).
pub fn include_join_function() -> Function {
    let signature = Signature {
        params: vec![
            ParamInfo::new("template_names", ParamKind::Any),
            ParamInfo::new("separator", ParamKind::String),
            ParamInfo::new("prefix", ParamKind::String),
            ParamInfo::new("suffix", ParamKind::String),
        ],
        required: 2,
        var_params: VarParams::Direct,
    };
    let function = Function::host("include_join", signature, |ctx, args| {
        let span = args.span();
        if args.len() < 2 {
            return Err(args.call_error(
                "Expecting at least the separator and components to include for the <include_join> function.",
            ));
        }
        let names: Vec<String> = match args.get(0) {
            Value::Array(a) => {
                let mut names = Vec::new();
                for v in a.to_vec() {
                    if let Some(s) = ctx.to_string(&v)?
                        && !s.is_empty()
                    {
                        names.push(s);
                    }
                }
                names
            }
            _ => return Ok(Value::from("")),
        };
        let separator = ctx.to_string_or_empty(args.get(1))?;
        let prefix = if args.len() > 2 { ctx.to_string_or_empty(args.get(2))? } else { String::new() };
        let suffix = if args.len() > 3 { ctx.to_string_or_empty(args.get(3))? } else { String::new() };
        let separator = component(ctx, args, &separator)?;
        let prefix = component(ctx, args, &prefix)?;
        let suffix = component(ctx, args, &suffix)?;
        let mut out = String::new();
        // components and separators can grow the text before it is written
        let mut units = 0;
        let mut append = |ctx: &Context<'_>, text: &str| {
            units += crate::context::utf16_len(text);
            let limit = ctx.limits.limit_to_string;
            if limit > 0 && units > limit {
                return Err(RuntimeError::limit(
                    span,
                    format!("The resulting string length exceeds the configured LimitToString `{limit}`."),
                ));
            }
            out.push_str(text);
            Ok(())
        };
        append(ctx, &prefix)?;
        for (i, name) in names.iter().enumerate() {
            let path = resolve(ctx, Some(name), span)?;
            let page = load(ctx, &path, span)?;
            let text = render(ctx, &page, args.values().to_vec(), args.named().cloned(), span)?;
            append(ctx, &text)?;
            if i + 1 < names.len() {
                append(ctx, &separator)?;
            }
        }
        append(ctx, &suffix)?;
        Ok(Value::from(out))
    });
    function.with_effects(Effects::Pure)
}

fn component(ctx: &mut Context<'_>, args: &Args, text: &str) -> Result<String> {
    let Some(name) = text.strip_prefix("tpl:") else {
        return Ok(text.to_string());
    };
    let span = args.span();
    let path = resolve(ctx, Some(name), span)?;
    let page = load(ctx, &path, span)?;
    render(ctx, &page, args.values().to_vec(), args.named().cloned(), span)
}

fn resolve(ctx: &mut Context<'_>, name: Option<&str>, span: Span) -> Result<String> {
    let name = match name {
        Some(n) if !n.is_empty() => n,
        _ => return Err(RuntimeError::new(span, "Include template name cannot be null or empty")),
    };
    let shown = crate::ops::error_text(name);
    if !ctx.environment().capabilities.include {
        return Err(RuntimeError::with_kind(
            ErrorKind::Permission,
            span,
            format!("Unable to include <{shown}>. Including templates is not allowed by the sandbox."),
        ));
    }
    let Some(loader) = AnyLoader::of(ctx.environment()) else {
        return Err(RuntimeError::new(
            span,
            format!("Unable to include <{shown}>. No TemplateLoader registered in TemplateContext.TemplateLoader"),
        ));
    };
    let from = ctx.current_source().name().to_string();
    match loader.resolve(IncludeRequest { name, from: &from }) {
        Ok(Some(path)) => Ok(path),
        Ok(None) => Err(RuntimeError::new(span, format!("Include template path is null for `{shown}"))),
        Err(message) => Err(RuntimeError::new(
            span,
            format!("Unexpected exception while getting the path for the include name `{shown}`. Reason: {message}"),
        )),
    }
}

fn load(ctx: &mut Context<'_>, path: &str, span: Span) -> Result<Arc<Page>> {
    if let Some(page) = ctx.template_cache.get(path) {
        return Ok(page.clone());
    }
    if let Some(page) = cached_immutable(ctx.environment(), path) {
        return Ok(page);
    }
    let env = ctx.environment().clone();
    let shown = crate::ops::error_text(path);
    match load_page(&env, path, &mut ContextWaiter { ctx, span }) {
        Ok((page, keep)) => {
            if keep {
                ctx.template_cache.insert(path.to_string(), page.clone());
            }
            Ok(page)
        }
        Err(LoadError::NoLoader) => {
            Err(RuntimeError::new(span, "No TemplateLoader registered in TemplateContext.TemplateLoader"))
        }
        Err(LoadError::AsyncOnly) => Err(RuntimeError::new(span, async_loader_message(path))),
        Err(LoadError::Null) => {
            Err(RuntimeError::new(span, format!("The result of including `{shown}` cannot be null")))
        }
        Err(LoadError::Loader(message)) => Err(RuntimeError::new(
            span,
            format!("Unexpected exception while creating template from path `{shown}`. Reason: {message}"),
        )),
        Err(LoadError::Parse(_, diagnostics)) => Err(RuntimeError::new(
            span,
            format!("Error while parsing template `{path}` Parser messages:\n {diagnostics}"),
        )),
        Err(LoadError::Interrupted(error)) => Err(error),
    }
}

fn render(ctx: &mut Context<'_>, page: &Page, values: Vec<Value>, named: Option<Object>, span: Span) -> Result<String> {
    let max_depth = ctx.limits.max_include_depth;
    if max_depth != 0 && ctx.include_depth >= max_depth {
        return Err(RuntimeError::limit(span, format!("Exceeding the maximum include depth `{max_depth}`.")));
    }
    let name = page.source.name().to_string();
    ctx.enter_recursive(span, &|| format!("include {name}"))?;
    ctx.include_depth += 1;
    let previous_indent = ctx.current_indent.take();
    let previous_newline = ctx.previous_text_was_newline;
    ctx.push_capture();
    ctx.push_local();
    let result = (|| {
        let arguments = ctx.new_array(values);
        arguments.set_readonly(true);
        let args_var = Variable::new("", VariableScope::Local, span);
        ctx.force_set_variable(&args_var, Value::Array(arguments), true)?;
        if let Some(named) = named {
            for (k, v) in named.entries() {
                let var = Variable::new(k, VariableScope::Local, span);
                ctx.force_set_variable(&var, v, false)?;
            }
        }
        if previous_indent.is_some() {
            ctx.previous_text_was_newline = false;
        }
        ctx.evaluate_page(page)
    })();
    ctx.pop_local();
    let text = ctx.pop_capture();
    ctx.current_indent = previous_indent;
    ctx.previous_text_was_newline = previous_newline;
    ctx.include_depth -= 1;
    ctx.exit_recursive();
    result.map(|_| text)
}
