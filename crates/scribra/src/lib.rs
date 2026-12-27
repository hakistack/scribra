//! # Scribra
//!
//! A safe, sandboxed template and scripting engine written in Rust,
//! compatible with the [Scriban](https://github.com/scriban/scriban)
//! language.
//!
//! ```
//! use scribra::{Template, context};
//!
//! # #[cfg(feature = "stdlib")] {
//! let template = Template::parse("Hello {{ name | string.upcase }}!")?;
//! let output = template.render_value(&context! { name: "world" })?;
//! assert_eq!(output, "Hello WORLD!");
//! # }
//! # Ok::<(), scribra::Error>(())
//! ```
//!
//! For repeated use, create an [`Engine`] once (it holds the builtins,
//! limits, loader and host functions), compile templates with it and render
//! them from any thread:
//!
//! ```
//! use scribra::{Engine, Limits, Value};
//!
//! let engine = Engine::builder()
//!     .limits(Limits { loop_limit: 10_000, ..Limits::default() })
//!     .function("double", |x: i64| x * 2)
//!     .build();
//! let template = engine.compile("{{ double 21 }}")?;
//! assert_eq!(template.render_value(&Value::Null)?, "42");
//! # Ok::<(), scribra::Error>(())
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::fmt;
use std::io;
use std::sync::{Arc, OnceLock};

pub use scribra_runtime::loader::IncludeRequest;
pub use scribra_runtime::{
    Args, Array, CancellationToken, Capabilities, Context, DateEnum, DateKind, DateTime, DayOfWeek, Environment,
    ErrorKind, FromValue, Function, HostData, HostValue, IncludeCache, IntoFunction, IntoResult, Limits, MemoryLoader,
    Object, Options, Output, ParamInfo, ParamKind, Range, RuntimeError, Signature, TemplateLoader, TimeSpan, Value,
    VarParams,
};
pub use scribra_runtime::{
    AsyncRun, AsyncTemplateLoader, BoxFuture, CachePolicy, Effects, IntoAsyncFunction, RenderTask,
};
pub use scribra_syntax::{
    self as syntax, Diagnostic, Diagnostics, Language, ParserOptions, ScriptMode, SourceFile, Span,
};

#[cfg(feature = "html")]
pub use scribra_html::{HtmlNode, HtmlOptions};

#[cfg(feature = "fs")]
mod fs;
#[cfg(feature = "fs")]
pub use fs::FileSystemLoader;
mod macros;
#[cfg(feature = "serde")]
mod serde_bridge;
#[cfg(feature = "serde")]
pub use serde_bridge::{from_value, to_value};

/// The error type of every fallible operation: parse errors (with all
/// diagnostics), runtime errors, resource limits, permissions and I/O.
pub type Error = RuntimeError;

/// Result alias.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Shared engine configuration: builtins, options, limits, capabilities,
/// template loader and host functions. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct Engine {
    env: Arc<Environment>,
    globals: Option<Object>,
    parser: ParserOptions,
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine").field("env", &self.env).finish_non_exhaustive()
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// Configures an [`Engine`].
pub struct EngineBuilder {
    env: Environment,
    globals: Option<Object>,
    parser: ParserOptions,
    include_cache: usize,
}

/// Default number of compiled included templates an engine keeps
/// ([`EngineBuilder::include_cache`]).
pub const DEFAULT_INCLUDE_CACHE: usize = 256;

impl fmt::Debug for EngineBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineBuilder").field("env", &self.env).finish_non_exhaustive()
    }
}

impl EngineBuilder {
    /// Fails on undefined variables (`StrictVariables`).
    pub fn strict_variables(mut self, strict: bool) -> Self {
        self.env.options.strict_variables = strict;
        self
    }

    /// HTML-encodes what `{{ }}` statements of text templates write
    /// (ADR 0028): `{{ name }}` writes `&lt;b&gt;` for `<b>`. A statement
    /// ending in a markup function (`html.raw`, `html.escape`, or one added
    /// with [`Self::markup_function`]) is written as is.
    pub fn auto_escape(mut self, escape: bool) -> Self {
        self.env.options.auto_escape = escape;
        self
    }

    /// Marks the function `name` (`f`, or `ns.f` for a namespace member)
    /// as returning markup: under [`Self::auto_escape`], a statement that
    /// ends in a call to it is not encoded. Register the function itself
    /// with [`Self::function`].
    pub fn markup_function(mut self, name: &str) -> Self {
        let mut names = self.env.options.markup_functions.to_vec();
        if !names.iter().any(|n| **n == *name) {
            names.push(Arc::from(name));
        }
        self.env.options.markup_functions = names.into();
        self
    }

    /// Replaces the behavior options.
    pub fn options(mut self, options: Options) -> Self {
        self.env.options = options;
        self
    }

    /// Replaces the resource limits.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.env.limits = limits;
        self
    }

    /// Replaces the capabilities.
    pub fn capabilities(mut self, capabilities: Capabilities) -> Self {
        self.env.capabilities = capabilities;
        self
    }

    /// Sets the loader used by `include` and [`Engine::get_template`]
    /// (replacing any asynchronous loader).
    pub fn loader(mut self, loader: impl TemplateLoader + 'static) -> Self {
        self.env.loader = Some(Arc::new(loader));
        self.env.async_loader = None;
        self
    }

    /// Sets an asynchronous loader (replacing any synchronous one). Only
    /// asynchronous renders can include templates through it (ADR 0025).
    #[cfg(feature = "async")]
    pub fn async_loader(mut self, loader: impl AsyncTemplateLoader + 'static) -> Self {
        self.env.async_loader = Some(Arc::new(loader));
        self.env.loader = None;
        self
    }

    /// How many compiled templates the engine keeps across renders, for
    /// `include` and [`Engine::get_template`] (default
    /// [`DEFAULT_INCLUDE_CACHE`]; `0` turns the cache off).
    ///
    /// The loader's [`CachePolicy`] keeps the cache current (ADR 0026): an
    /// immutable loader ([`MemoryLoader`]) is never asked again, a loader
    /// with fingerprints (`FileSystemLoader` by default) is asked for the
    /// fingerprint, and any other loader loads
    /// the text again and the compiled template is reused when the text is
    /// unchanged.
    pub fn include_cache(mut self, capacity: usize) -> Self {
        self.include_cache = capacity;
        self
    }

    /// Sets the clock used by `date.now` (useful for deterministic tests).
    pub fn clock(mut self, clock: impl Fn() -> DateTime + Send + Sync + 'static) -> Self {
        self.env.clock = Some(Arc::new(clock));
        self
    }

    /// Sets the language flavor of templates compiled by the engine.
    pub fn language(mut self, language: Language) -> Self {
        self.parser.lang = language;
        self.env.include_parser_options.lang = language;
        self
    }

    /// Rejects template sources (including included templates) larger than
    /// `bytes` with a parse error (`SBR1003`) before lexing them.
    pub fn max_source_len(mut self, bytes: usize) -> Self {
        self.parser.max_source_len = bytes;
        self.env.include_parser_options.max_source_len = bytes;
        self
    }

    /// Maximum expression/statement nesting accepted by the parser
    /// (default 250; `0` keeps only the hard cap of 1024).
    pub fn expression_depth_limit(mut self, depth: u32) -> Self {
        self.parser.expression_depth_limit = depth;
        self.env.include_parser_options.expression_depth_limit = depth;
        self
    }

    /// Replaces the builtins with an empty object (no standard library).
    pub fn without_stdlib(mut self) -> Self {
        let builtins = Object::new();
        builtins.insert("empty", Value::Empty);
        builtins.insert("blank", Value::Empty);
        self.env.builtins = builtins;
        self.env.date_formatter = None;
        self
    }

    /// Registers a global value visible to every template (frozen).
    pub fn global(mut self, name: &str, value: impl Into<Value>) -> Self {
        let value = value.into();
        value.freeze();
        self.globals.get_or_insert_with(Object::new).insert(name, value);
        self
    }

    /// Registers a host function from a closure whose arguments implement
    /// [`FromValue`] and whose result implements [`IntoResult`].
    pub fn function<M>(self, name: &str, f: impl IntoFunction<M>) -> Self {
        let function = f.into_function(name);
        self.global(name, Value::Function(function))
    }

    /// Registers a pure synchronous host function ([`Effects::Pure`]): an
    /// asynchronous render may call it again in a later pass and while
    /// speculating, instead of recording its result. Synchronous renders
    /// treat it like [`Self::function`].
    pub fn pure_function<M>(self, name: &str, f: impl IntoFunction<M>) -> Self {
        let function = f.into_function(name).with_effects(Effects::Pure);
        self.global(name, Value::Function(function))
    }

    /// Registers a host function with an explicit signature (named and
    /// optional parameters, conversions) and full access to the context.
    pub fn raw_function(
        self,
        name: &str,
        signature: Signature,
        f: impl Fn(&mut Context<'_>, &mut Args) -> Result<Value> + Send + Sync + 'static,
    ) -> Self {
        let function = Function::host(name, signature, f);
        self.global(name, Value::Function(function))
    }

    /// Registers an asynchronous host function from a closure returning a
    /// `Send` future (ADR 0025). Templates call it like any function, but
    /// only asynchronous renders ([`Template::render_value_async`] and the other
    /// `*_async` methods) can: a synchronous render fails with an error.
    ///
    /// ```
    /// # #[cfg(feature = "stdlib")] {
    /// use scribra::{Engine, Value};
    ///
    /// let engine = Engine::builder()
    ///     .async_function("fetch_name", |id: i64| async move { format!("user {id}") })
    ///     .build();
    /// let template = engine.compile("{{ fetch_name 7 }}")?;
    /// let task = template.render_value_async(&Value::Null);
    /// # let output = block_on(task)?;
    /// # assert_eq!(output, "user 7");
    /// # fn block_on<F: std::future::Future>(f: F) -> F::Output {
    /// #     struct W(std::thread::Thread);
    /// #     impl std::task::Wake for W { fn wake(self: std::sync::Arc<Self>) { self.0.unpark() } }
    /// #     let waker = std::sync::Arc::new(W(std::thread::current())).into();
    /// #     let mut cx = std::task::Context::from_waker(&waker);
    /// #     let mut f = std::pin::pin!(f);
    /// #     loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v } std::thread::park() }
    /// # }
    /// # }
    /// # Ok::<(), scribra::Error>(())
    /// ```
    #[cfg(feature = "async")]
    pub fn async_function<M>(self, name: &str, f: impl IntoAsyncFunction<M>) -> Self {
        let function = f.into_async_function(name, Effects::Impure);
        self.global(name, Value::Function(function))
    }

    /// Registers a pure asynchronous host function ([`Effects::Pure`]):
    /// same arguments, same result during a render, and no side effect that
    /// matters (a lookup, a query). An asynchronous render may then start
    /// calls to it ahead of time and run them concurrently, possibly with
    /// arguments it ends up not using, and shares one result between
    /// identical calls (ADR 0027). Use [`Self::async_function`] for
    /// anything with side effects.
    ///
    /// ```
    /// # #[cfg(feature = "stdlib")] {
    /// use scribra::{Engine, context};
    ///
    /// let engine = Engine::builder()
    ///     .pure_async_function("price_of", |sku: String| async move { sku.len() as i64 * 10 })
    ///     .build();
    /// // the three lookups run concurrently
    /// let template = engine.compile("{{ for s in skus }}{{ price_of s }} {{ end }}")?;
    /// let task = template.render_async(&context! { skus: ["a", "bb", "ccc"] });
    /// # let output = block_on(task)?;
    /// # assert_eq!(output, "10 20 30 ");
    /// # fn block_on<F: std::future::Future>(f: F) -> F::Output {
    /// #     struct W(std::thread::Thread);
    /// #     impl std::task::Wake for W { fn wake(self: std::sync::Arc<Self>) { self.0.unpark() } }
    /// #     let waker = std::sync::Arc::new(W(std::thread::current())).into();
    /// #     let mut cx = std::task::Context::from_waker(&waker);
    /// #     let mut f = std::pin::pin!(f);
    /// #     loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v } std::thread::park() }
    /// # }
    /// # }
    /// # Ok::<(), scribra::Error>(())
    /// ```
    #[cfg(feature = "async")]
    pub fn pure_async_function<M>(self, name: &str, f: impl IntoAsyncFunction<M>) -> Self {
        let function = f.into_async_function(name, Effects::Pure);
        self.global(name, Value::Function(function))
    }

    /// Registers an asynchronous host function with an explicit signature:
    /// `f` binds the arguments with full access to the context and returns
    /// the future computing the result.
    #[cfg(feature = "async")]
    pub fn raw_async_function(
        self,
        name: &str,
        signature: Signature,
        f: impl Fn(&mut Context<'_>, &mut Args) -> Result<BoxFuture<Result<Value>>> + Send + Sync + 'static,
    ) -> Self {
        let function = Function::host_async(name, signature, Effects::Impure, f);
        self.global(name, Value::Function(function))
    }

    /// Registers any function value under `name`, for full control (for
    /// example a [`Function::host_async`] declared [`Effects::Pure`], or a
    /// [`Function::host`] with [`Function::with_effects`]).
    pub fn function_value(self, name: &str, function: Function) -> Self {
        self.global(name, Value::Function(function))
    }

    /// Builds the engine.
    pub fn build(self) -> Engine {
        // `html.raw` exists only with auto-escape (ADR 0028)
        #[cfg(feature = "stdlib")]
        if self.env.options.auto_escape {
            scribra_stdlib::install_auto_escape(&self.env.builtins);
        }
        // the builtins' names are fixed: faster lookups (see Object::seal_trusted_names)
        self.env.builtins.seal_trusted_names();
        for value in self.env.builtins.values() {
            if let Value::Object(namespace) = value {
                namespace.seal_trusted_names();
            }
        }
        if let Some(globals) = &self.globals {
            for key in globals.keys() {
                globals.set_member_readonly(&key, true);
            }
            // the globals and their values are fixed from now on: read them
            // without locks (and every render remembers the names it finds
            // there, see the runtime's scope cache)
            Value::Object(globals.clone()).seal();
        }
        // after `seal_trusted_names`, which rehashes the maps
        Value::Object(self.env.builtins.clone()).seal();
        let mut env = self.env;
        if self.include_cache > 0 && (env.loader.is_some() || env.async_loader.is_some()) {
            env.include_cache = Some(Arc::new(IncludeCache::new(self.include_cache)));
        }
        Engine { env: Arc::new(env), globals: self.globals, parser: self.parser }
    }
}

impl Engine {
    /// An engine with the standard library and default options.
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Drops the compiled included templates the engine keeps (see
    /// [`EngineBuilder::include_cache`]), shared by every clone of this
    /// engine. The next renders load and parse their includes again.
    pub fn clear_include_cache(&self) {
        if let Some(cache) = &self.env.include_cache {
            cache.clear();
        }
    }

    /// Drops the compiled template of one resolved path from the engine's
    /// cache (see [`EngineBuilder::include_cache`]).
    pub fn invalidate_template(&self, path: &str) {
        if let Some(cache) = &self.env.include_cache {
            cache.remove(path);
        }
    }

    /// The template `name`, resolved and loaded by the engine's loader and
    /// compiled once: later calls reuse the compiled template while the
    /// loader's [`CachePolicy`] says it is current (ADR 0026). The cache is
    /// the one `include` uses, so a template rendered by name and included
    /// elsewhere is parsed once.
    ///
    /// The returned [`Template`] is a snapshot: it does not change when the
    /// loader's content does. Call `get_template` again (it is cheap on a
    /// hit) to pick up changes.
    ///
    /// Fails with an asynchronous loader: use `get_template_async` (with
    /// the `async` feature).
    ///
    /// ```
    /// use scribra::{Engine, MemoryLoader, Value};
    ///
    /// let engine = Engine::builder().loader(MemoryLoader::new().with("hello", "Hello!")).build();
    /// let template = engine.get_template("hello")?;
    /// assert_eq!(template.render_value(&Value::Null)?, "Hello!");
    /// # Ok::<(), scribra::Error>(())
    /// ```
    pub fn get_template(&self, name: &str) -> Result<Template> {
        let page = scribra_runtime::load_template(&self.env, name, None)?;
        Ok(self.template_from_page(page))
    }

    /// Like [`Self::get_template`], for any loader: an asynchronous
    /// loader's futures run on the caller's executor.
    #[cfg(feature = "async")]
    pub fn get_template_async(&self, name: &str) -> RenderTask<Result<Template>> {
        let engine = self.clone();
        let name = name.to_string();
        RenderTask::new(move |run| {
            let page = scribra_runtime::load_template(&engine.env, &name, Some(run))?;
            Ok(engine.template_from_page(page))
        })
    }

    fn template_from_page(&self, page: Arc<scribra_syntax::ast::Page>) -> Template {
        Template {
            engine: self.clone(),
            size_hint: size_hint(&page),
            page,
            #[cfg(feature = "html")]
            html_nodes: Arc::from([]),
        }
    }

    /// A builder starting from the defaults.
    pub fn builder() -> EngineBuilder {
        #[cfg(feature = "stdlib")]
        let env = scribra_stdlib::environment();
        #[cfg(not(feature = "stdlib"))]
        let env = {
            let env = Environment::default();
            env.builtins.insert("empty", Value::Empty);
            env.builtins.insert("blank", Value::Empty);
            env.builtins.insert("include", Value::Function(scribra_runtime::include_function()));
            env
        };
        EngineBuilder { env, globals: None, parser: ParserOptions::default(), include_cache: DEFAULT_INCLUDE_CACHE }
    }

    /// The environment shared by renders.
    pub fn environment(&self) -> &Arc<Environment> {
        &self.env
    }

    fn parse(&self, name: &str, source: &str, mode: ScriptMode) -> Result<Arc<scribra_syntax::ast::Page>> {
        let file = SourceFile::new(name, source);
        let options = ParserOptions { mode, ..self.parser };
        let parsed = scribra_syntax::parse(&file, options);
        if parsed.has_errors() {
            return Err(RuntimeError::parse(file, parsed.diagnostics));
        }
        Ok(Arc::new(parsed.page))
    }

    /// Compiles a template.
    pub fn compile(&self, source: &str) -> Result<Template> {
        self.compile_named("<input>", source)
    }

    /// Compiles a template with a name used in diagnostics and as the
    /// include origin.
    pub fn compile_named(&self, name: &str, source: &str) -> Result<Template> {
        let page = self.parse(name, source, ScriptMode::Template)?;
        Ok(self.template_from_page(page))
    }

    /// Compiles an HTML-mode template: valid HTML with `sb-*` directives
    /// and `{{ }}` expressions, escaped by context (ADR 0019).
    ///
    /// ```
    /// # #[cfg(feature = "stdlib")] {
    /// use scribra::{Engine, context};
    ///
    /// let template = Engine::new().compile_html(r#"<li sb-for="x in xs">{{ x }}</li>"#)?;
    /// let output = template.render_value(&context! { xs: ["<b>", "&"] })?;
    /// assert_eq!(output, "<li>&lt;b&gt;</li><li>&amp;</li>");
    /// # }
    /// # Ok::<(), scribra::Error>(())
    /// ```
    #[cfg(feature = "html")]
    pub fn compile_html(&self, source: &str) -> Result<Template> {
        self.compile_html_named("<input>", source, &HtmlOptions::default())
    }

    /// Compiles an HTML-mode template with explicit options.
    #[cfg(feature = "html")]
    pub fn compile_html_with(&self, source: &str, options: &HtmlOptions) -> Result<Template> {
        self.compile_html_named("<input>", source, options)
    }

    /// Compiles an HTML-mode template with a name used in diagnostics.
    ///
    /// `sb-html` and `sb-raw` are compile errors unless the engine grants
    /// [`Capabilities::raw_html`].
    #[cfg(feature = "html")]
    pub fn compile_html_named(&self, name: &str, source: &str, options: &HtmlOptions) -> Result<Template> {
        let file = SourceFile::new(name, source);
        let result = scribra_html::compile(&file, options, self.parser, self.env.capabilities.raw_html);
        if result.has_errors() {
            return Err(RuntimeError::parse(file, result.diagnostics));
        }
        let page = Arc::new(result.page);
        Ok(Template { engine: self.clone(), size_hint: size_hint(&page), page, html_nodes: Arc::from(result.nodes) })
    }

    /// Compiles a script (code without `{{ }}` delimiters).
    pub fn compile_script(&self, source: &str) -> Result<Script> {
        Ok(Script { engine: self.clone(), page: self.parse("<script>", source, ScriptMode::ScriptOnly)? })
    }

    /// Compiles a single expression.
    pub fn compile_expression(&self, source: &str) -> Result<Expression> {
        let page = self.parse("<expression>", source, ScriptMode::ScriptOnly)?;
        Ok(Expression { script: Script { engine: self.clone(), page } })
    }

    /// Compiles and renders a template in one call.
    #[cfg(feature = "serde")]
    pub fn render<T: serde::Serialize + ?Sized>(&self, source: &str, model: &T) -> Result<String> {
        self.compile(source)?.render(model)
    }

    /// Creates a context for advanced use: the builtins and engine globals
    /// are pushed, then a fresh global object initialized from `model`.
    ///
    /// The model's values are frozen (read-only) before use: templates can
    /// assign new top-level variables but never mutate host data.
    pub fn new_context<'o>(&self, model: &Value, output: Box<dyn Output + 'o>) -> Result<Context<'o>> {
        let mut ctx = Context::new(self.env.clone(), output);
        if let Some(globals) = &self.globals {
            ctx.push_host_global(globals.clone());
        }
        let root = ctx.new_object();
        match model {
            Value::Object(o) => {
                // Host data is shared, read-only input (ADR 0008): freezing
                // it keeps templates from mutating the caller's values and
                // keeps render-owned collections (which are cleared when
                // the render ends) out of host data.
                // Sealed models are already immutable: copy references directly
                // without allocating an intermediate `Vec`.
                if o.for_each_sealed::<()>(|k, v| {
                    root.insert(Arc::clone(k), v.clone());
                    Ok(())
                })
                .is_none()
                {
                    for (k, v) in o.entries() {
                        v.freeze();
                        root.insert(k, v);
                    }
                }
            }
            Value::Null => {}
            other => {
                return Err(RuntimeError::new(
                    Span::default(),
                    format!("The model must be an object (found `{}`)", other.type_name()),
                ));
            }
        }
        ctx.push_global(root);
        Ok(ctx)
    }
}

fn default_engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(Engine::new)
}

/// Initial capacity of a rendered `String`: the length of the template's
/// top-level text (output usually contains it), at most 64 KiB so a large
/// template whose text is mostly skipped never reserves much.
fn size_hint(page: &scribra_syntax::ast::Page) -> usize {
    const MAX: usize = 64 * 1024;
    page.body
        .stmts
        .iter()
        .filter_map(|stmt| match &stmt.kind {
            scribra_syntax::ast::StmtKind::Raw { text, .. } => Some(text.len() as usize),
            _ => None,
        })
        .fold(0usize, usize::saturating_add)
        .min(MAX)
}

/// A compiled template. `Send + Sync`; render it concurrently.
#[derive(Clone, Debug)]
pub struct Template {
    engine: Engine,
    size_hint: usize,
    page: Arc<scribra_syntax::ast::Page>,
    #[cfg(feature = "html")]
    html_nodes: Arc<[HtmlNode]>,
}

impl Template {
    /// Parses a template with the default engine.
    pub fn parse(source: &str) -> Result<Template> {
        default_engine().compile(source)
    }

    /// Parses an HTML-mode template with the default engine (see
    /// [`Engine::compile_html`]).
    #[cfg(feature = "html")]
    pub fn parse_html(source: &str) -> Result<Template> {
        default_engine().compile_html(source)
    }

    /// The elements of an HTML-mode template, indexed by the id that
    /// [`HtmlOptions::node_ids`] writes as `data-sb-n`. Empty for text
    /// templates.
    #[cfg(feature = "html")]
    pub fn html_nodes(&self) -> &[HtmlNode] {
        &self.html_nodes
    }

    /// The parsed syntax tree.
    pub fn page(&self) -> &scribra_syntax::ast::Page {
        &self.page
    }

    /// Variables, member paths, functions and includes referenced by the
    /// template.
    pub fn analyze(&self) -> scribra_syntax::visit::Analysis {
        scribra_syntax::visit::analyze(&self.page.body)
    }

    /// Renders with a serializable model (a struct, map, or [`Value`]).
    #[cfg(feature = "serde")]
    pub fn render<T: serde::Serialize + ?Sized>(&self, model: &T) -> Result<String> {
        let model = to_value(model)?;
        self.render_value(&model)
    }

    /// Renders with a model value (an object or `null`).
    pub fn render_value(&self, model: &Value) -> Result<String> {
        let mut out = String::with_capacity(self.size_hint);
        self.render_to_output(model, &mut out, None)?;
        Ok(out)
    }

    /// Renders with a model value, appending to `out`: reusing one buffer
    /// across renders saves its allocation and growth each time. On error,
    /// `out` is restored to its previous content.
    ///
    /// ```
    /// use scribra::{Template, context};
    ///
    /// # #[cfg(feature = "serde")] {
    /// let template = Template::parse("Hello {{ name }}!")?;
    /// let mut out = String::new();
    /// for name in ["Ada", "Grace"] {
    ///     out.clear();
    ///     template.render_into(&context! { name: name }, &mut out)?;
    /// }
    /// assert_eq!(out, "Hello Grace!");
    /// # }
    /// # Ok::<(), scribra::Error>(())
    /// ```
    pub fn render_into(&self, model: &Value, out: &mut String) -> Result<()> {
        let start = out.len();
        out.reserve(self.size_hint);
        let result = self.render_to_output(model, out, None);
        if result.is_err() {
            out.truncate(start);
        }
        result
    }

    /// Renders into an [`io::Write`], through an 8 KiB buffer so the many
    /// small chunks of a render become few writes. On error, text already
    /// written stays written (streaming), and the buffer is flushed; use
    /// [`Self::render_value`] for all-or-nothing.
    pub fn render_to_writer<W: io::Write>(&self, model: &Value, writer: W) -> Result<()> {
        let mut output = scribra_runtime::IoOutput(io::BufWriter::with_capacity(8 * 1024, writer));
        self.render_to_output(model, &mut output, None)
    }

    /// Renders into any [`Output`], with an optional cancellation token.
    pub fn render_to_output(
        &self,
        model: &Value,
        output: &mut dyn Output,
        cancel: Option<CancellationToken>,
    ) -> Result<()> {
        self.render_with(model, output, cancel, None)
    }

    fn render_with<'o>(
        &self,
        model: &Value,
        output: &'o mut dyn Output,
        cancel: Option<CancellationToken>,
        run: Option<&'o mut AsyncRun>,
    ) -> Result<()> {
        let mut ctx = self.engine.new_context(model, Box::new(output))?;
        attach(&mut ctx, cancel, run);
        self.render_in(&mut ctx)?;
        ctx.flush()
    }

    /// Renders asynchronously with a model value (ADR 0027). The template
    /// may call asynchronous host functions and include templates through
    /// an asynchronous loader. The render runs inside the task's `poll`, on
    /// the caller's executor and thread, and so do the host futures; pure
    /// ones ([`EngineBuilder::pure_async_function`]) run concurrently.
    /// Dropping the task cancels the render.
    #[cfg(feature = "async")]
    pub fn render_value_async(&self, model: &Value) -> RenderTask<Result<String>> {
        let template = self.clone();
        let model = model.clone();
        RenderTask::new(move |run| {
            let mut out = String::with_capacity(template.size_hint);
            template.render_with(&model, &mut out, None, Some(run))?;
            Ok(out)
        })
    }

    /// Renders asynchronously with a serializable model (see
    /// [`Self::render_value_async`]). The model is converted before the
    /// task starts.
    #[cfg(all(feature = "async", feature = "serde"))]
    pub fn render_async<T: serde::Serialize + ?Sized>(&self, model: &T) -> RenderTask<Result<String>> {
        match to_value(model) {
            Ok(model) => self.render_value_async(&model),
            Err(error) => RenderTask::ready(Err(error)),
        }
    }

    /// Renders in an existing context (advanced: custom scopes, reuse).
    pub fn render_in(&self, ctx: &mut Context<'_>) -> Result<()> {
        ctx.reset_stack_base();
        let result = ctx.evaluate_page(&self.page)?;
        if ctx.enable_output && !result.is_null() {
            ctx.write_value(&result)?;
        }
        Ok(())
    }
}

/// A compiled script: statements without `{{ }}` delimiters, evaluated for
/// their value (output is discarded unless written explicitly).
#[derive(Clone, Debug)]
pub struct Script {
    engine: Engine,
    page: Arc<scribra_syntax::ast::Page>,
}

impl Script {
    /// Evaluates with a model value and returns the value of the last
    /// statement (or of `ret`).
    pub fn evaluate_value(&self, model: &Value) -> Result<Value> {
        self.evaluate_with(model, None)
    }

    fn evaluate_with(&self, model: &Value, run: Option<&mut AsyncRun>) -> Result<Value> {
        let mut sink = String::new();
        let mut ctx = self.engine.new_context(model, Box::new(&mut sink))?;
        attach(&mut ctx, None, run);
        ctx.enable_output = false;
        ctx.reset_stack_base();
        let result = ctx.evaluate_page(&self.page)?;
        ctx.keep_alive(result.clone());
        Ok(result)
    }

    /// Evaluates with a serializable model.
    #[cfg(feature = "serde")]
    pub fn evaluate<T: serde::Serialize + ?Sized>(&self, model: &T) -> Result<Value> {
        self.evaluate_value(&to_value(model)?)
    }

    /// Evaluates and deserializes the result.
    #[cfg(feature = "serde")]
    pub fn evaluate_as<R: serde::de::DeserializeOwned, T: serde::Serialize + ?Sized>(&self, model: &T) -> Result<R> {
        from_value(self.evaluate(model)?)
    }

    /// Runs the script writing its output (like rendering a template).
    pub fn run_value(&self, model: &Value) -> Result<String> {
        self.run_with(model, None)
    }

    fn run_with(&self, model: &Value, run: Option<&mut AsyncRun>) -> Result<String> {
        let mut out = String::new();
        {
            let mut ctx = self.engine.new_context(model, Box::new(&mut out))?;
            attach(&mut ctx, None, run);
            ctx.reset_stack_base();
            let result = ctx.evaluate_page(&self.page)?;
            if !result.is_null() {
                ctx.write_value(&result)?;
            }
        }
        Ok(out)
    }
}

#[cfg(feature = "async")]
impl Script {
    /// Evaluates asynchronously with a model value (see
    /// [`Template::render_value_async`]).
    pub fn evaluate_value_async(&self, model: &Value) -> RenderTask<Result<Value>> {
        let script = self.clone();
        let model = model.clone();
        RenderTask::new(move |run| script.evaluate_with(&model, Some(run)))
    }

    /// Evaluates asynchronously with a serializable model.
    #[cfg(feature = "serde")]
    pub fn evaluate_async<T: serde::Serialize + ?Sized>(&self, model: &T) -> RenderTask<Result<Value>> {
        match to_value(model) {
            Ok(model) => self.evaluate_value_async(&model),
            Err(error) => RenderTask::ready(Err(error)),
        }
    }

    /// Evaluates asynchronously and deserializes the result.
    #[cfg(feature = "serde")]
    pub fn evaluate_as_async<R, T>(&self, model: &T) -> RenderTask<Result<R>>
    where
        R: serde::de::DeserializeOwned + Send + 'static,
        T: serde::Serialize + ?Sized,
    {
        let model = match to_value(model) {
            Ok(model) => model,
            Err(error) => return RenderTask::ready(Err(error)),
        };
        let script = self.clone();
        RenderTask::new(move |run| from_value(script.evaluate_with(&model, Some(run))?))
    }

    /// Runs the script asynchronously, writing its output (see
    /// [`Self::run_value`]).
    pub fn run_value_async(&self, model: &Value) -> RenderTask<Result<String>> {
        let script = self.clone();
        let model = model.clone();
        RenderTask::new(move |run| script.run_with(&model, Some(run)))
    }
}

/// A compiled expression (`price * quantity > 100`).
#[derive(Clone, Debug)]
pub struct Expression {
    script: Script,
}

impl Expression {
    /// Evaluates with a model value.
    pub fn evaluate_value(&self, model: &Value) -> Result<Value> {
        self.script.evaluate_value(model)
    }

    /// Evaluates with a serializable model.
    #[cfg(feature = "serde")]
    pub fn evaluate<T: serde::Serialize + ?Sized>(&self, model: &T) -> Result<Value> {
        self.script.evaluate(model)
    }

    /// Evaluates and deserializes the result.
    #[cfg(feature = "serde")]
    pub fn evaluate_as<R: serde::de::DeserializeOwned, T: serde::Serialize + ?Sized>(&self, model: &T) -> Result<R> {
        self.script.evaluate_as(model)
    }
}

#[cfg(feature = "async")]
impl Expression {
    /// Evaluates asynchronously with a model value.
    pub fn evaluate_value_async(&self, model: &Value) -> RenderTask<Result<Value>> {
        self.script.evaluate_value_async(model)
    }

    /// Evaluates asynchronously with a serializable model.
    #[cfg(feature = "serde")]
    pub fn evaluate_async<T: serde::Serialize + ?Sized>(&self, model: &T) -> RenderTask<Result<Value>> {
        self.script.evaluate_async(model)
    }

    /// Evaluates asynchronously and deserializes the result.
    #[cfg(feature = "serde")]
    pub fn evaluate_as_async<R, T>(&self, model: &T) -> RenderTask<Result<R>>
    where
        R: serde::de::DeserializeOwned + Send + 'static,
        T: serde::Serialize + ?Sized,
    {
        self.script.evaluate_as_async(model)
    }
}

/// Sets a render's cancellation token and, for a pass of an asynchronous
/// render, attaches its run.
fn attach<'o>(ctx: &mut Context<'o>, cancel: Option<CancellationToken>, run: Option<&'o mut AsyncRun>) {
    if let Some(token) = cancel {
        ctx.set_cancellation(token);
    }
    if let Some(run) = run {
        ctx.set_async(run);
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Engine>();
    assert_send_sync::<Template>();
    assert_send_sync::<Script>();
    assert_send_sync::<Expression>();
    assert_send_sync::<Value>();
    const fn assert_send<T: Send>() {}
    assert_send::<RenderTask<Result<String>>>();
    assert_send::<Error>();
};

/// The README's examples are compiled and run as doctests.
#[cfg(all(doctest, feature = "serde", feature = "stdlib"))]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
