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
    Args, Array, CancellationToken, Capabilities, Context, DateTime, Environment, ErrorKind, FromValue, Function,
    HostData, HostValue, IncludeCache, IntoFunction, IntoResult, Limits, MemoryLoader, Object, Options, Output,
    ParamInfo, ParamKind, Range, RuntimeError, Signature, TemplateLoader, TimeSpan, Value, VarParams,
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

    /// Sets the loader used by `include`.
    pub fn loader(mut self, loader: impl TemplateLoader + 'static) -> Self {
        self.env.loader = Some(Arc::new(loader));
        self
    }

    /// How many compiled included templates the engine keeps across renders
    /// (default [`DEFAULT_INCLUDE_CACHE`]; `0` turns the cache off).
    ///
    /// The cache is used only when the loader declares that its content
    /// never changes ([`TemplateLoader::is_immutable`]), as
    /// [`MemoryLoader`] does. Otherwise every render loads and parses the
    /// templates it includes, as before.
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

    /// Builds the engine.
    pub fn build(self) -> Engine {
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
        if self.include_cache > 0 && env.loader.as_ref().is_some_and(|loader| loader.is_immutable()) {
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
        Ok(Template {
            engine: self.clone(),
            size_hint: size_hint(&page),
            page,
            #[cfg(feature = "html")]
            html_nodes: Arc::from([]),
        })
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
                for (k, v) in o.entries() {
                    v.freeze();
                    root.insert(k, v);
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
        let mut ctx = self.engine.new_context(model, Box::new(output))?;
        if let Some(token) = cancel {
            ctx.set_cancellation(token);
        }
        self.render_in(&mut ctx)?;
        ctx.flush()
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
        let mut sink = String::new();
        let mut ctx = self.engine.new_context(model, Box::new(&mut sink))?;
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
        let mut out = String::new();
        {
            let mut ctx = self.engine.new_context(model, Box::new(&mut out))?;
            ctx.reset_stack_base();
            let result = ctx.evaluate_page(&self.page)?;
            if !result.is_null() {
                ctx.write_value(&result)?;
            }
        }
        Ok(out)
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

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Engine>();
    assert_send_sync::<Template>();
    assert_send_sync::<Script>();
    assert_send_sync::<Expression>();
    assert_send_sync::<Value>();
};

/// The README's examples are compiled and run as doctests.
#[cfg(all(doctest, feature = "serde", feature = "stdlib"))]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
