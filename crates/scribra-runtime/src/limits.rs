//! Execution options, resource limits, cancellation and capabilities.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Language behavior switches. The defaults match the reference engine.
#[derive(Clone, Debug)]
pub struct Options {
    /// Fail on unknown variables instead of reading `null`.
    pub strict_variables: bool,
    /// Accessing a member or index of `null` returns `null` instead of
    /// failing (default `false`).
    pub relaxed_target_access: bool,
    /// Unknown members read as `null` (default `true`).
    pub relaxed_member_access: bool,
    /// Out-of-range indices read as `null` (default `true`).
    pub relaxed_indexer_access: bool,
    /// Calling `null` returns `null` instead of failing (default `false`).
    pub relaxed_function_access: bool,
    /// A `null` index returns `null` instead of failing (default `false`).
    pub null_indexer: bool,
    /// Re-indent multi-line output after an indented `{{` (default `true`).
    pub auto_indent: bool,
    /// Indent empty lines too (default `true`).
    pub indent_on_empty_lines: bool,
    /// Treat `break`/`continue` outside a loop as `ret` (Liquid behavior).
    pub break_continue_as_return_outside_loop: bool,
    /// Newline written by builtins that emit line breaks.
    pub newline: Arc<str>,
    /// Break reference cycles among collections allocated during a render
    /// when the context is dropped (default `true`). See ADR 0008.
    pub break_cycles: bool,
    /// Text templates HTML-encode what a `{{ }}` statement writes, as HTML
    /// mode does (default `false`, ADR 0028). A statement that ends in a call
    /// to one of [`Self::markup_functions`] is written as is.
    pub auto_escape: bool,
    /// Functions whose result is markup, written unescaped under
    /// [`Self::auto_escape`] when a statement ends in a call to one:
    /// `html.escape` (already encoded) and `html.raw` by default, plus
    /// the host's (a dotted name is a namespace member).
    pub markup_functions: Arc<[Arc<str>]>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strict_variables: false,
            relaxed_target_access: false,
            relaxed_member_access: true,
            relaxed_indexer_access: true,
            relaxed_function_access: false,
            null_indexer: false,
            auto_indent: true,
            indent_on_empty_lines: true,
            break_continue_as_return_outside_loop: false,
            newline: "\n".into(),
            break_cycles: true,
            auto_escape: false,
            markup_functions: Arc::from([Arc::from("html.escape"), Arc::from("html.raw")]),
        }
    }
}

/// Resource budgets for one render. `0`/`None` disables a limit.
///
/// The defaults mirror the reference engine (`LoopLimit` 1000 cumulative
/// iterations, `RecursiveLimit` 100, `LimitToString` 1 MiB characters,
/// `ObjectRecursionLimit` 20) and add budgets the reference engine does not
/// have (instructions, timeout, collection size, include depth).
#[derive(Clone, Debug)]
pub struct Limits {
    /// Maximum cumulative iterations across nested loops (and internal
    /// iterations of builtins that walk collections).
    pub loop_limit: u64,
    /// Maximum function call / include depth.
    pub recursion_limit: u32,
    /// Maximum length (UTF-16 code units, like .NET) of a string produced by
    /// conversion, and default output limit.
    pub limit_to_string: usize,
    /// Maximum output length; defaults to `limit_to_string`.
    pub output_limit: Option<usize>,
    /// Throw instead of truncating with `...` when the output limit is hit.
    pub output_limit_throws: bool,
    /// Throw instead of truncating when `limit_to_string` is hit during a
    /// conversion.
    pub string_limit_throws: bool,
    /// Maximum nesting when formatting or comparing structures.
    pub object_recursion_limit: u32,
    /// Maximum number of evaluated nodes (`None` = unlimited).
    pub max_instructions: Option<u64>,
    /// Wall-clock budget (`None` = unlimited). Not available on
    /// `wasm32-unknown-unknown`, where it is ignored.
    pub timeout: Option<Duration>,
    /// Maximum number of items in a collection built by the template.
    pub max_collection_size: Option<usize>,
    /// Maximum include nesting.
    pub max_include_depth: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            loop_limit: 1000,
            recursion_limit: 100,
            limit_to_string: 1_048_576,
            output_limit: None,
            output_limit_throws: false,
            string_limit_throws: false,
            object_recursion_limit: 20,
            max_instructions: None,
            timeout: None,
            max_collection_size: None,
            max_include_depth: 64,
        }
    }
}

impl Limits {
    /// No limits at all (trusted templates only).
    pub fn unlimited() -> Self {
        Self {
            loop_limit: 0,
            recursion_limit: 0,
            limit_to_string: 0,
            output_limit: None,
            output_limit_throws: false,
            string_limit_throws: false,
            object_recursion_limit: 0,
            max_instructions: None,
            timeout: None,
            max_collection_size: None,
            max_include_depth: 0,
        }
    }

    /// Conservative budgets for untrusted templates.
    pub fn strict() -> Self {
        Self {
            loop_limit: 100_000,
            recursion_limit: 64,
            limit_to_string: 1_048_576,
            output_limit: Some(4 * 1_048_576),
            output_limit_throws: true,
            string_limit_throws: true,
            object_recursion_limit: 20,
            max_instructions: Some(10_000_000),
            timeout: Some(Duration::from_secs(2)),
            max_collection_size: Some(100_000),
            max_include_depth: 16,
        }
    }
}

/// A cancellation flag shared between the host and a render.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// Creates a token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Capabilities granted to templates. Everything that reaches outside the
/// engine is opt-in except the clock, which builtins such as `date.now`
/// need for compatibility.
#[derive(Clone, Debug)]
pub struct Capabilities {
    /// `include` / `include_join` may load templates through the loader.
    pub include: bool,
    /// `date.now` may read the clock.
    pub clock: bool,
    /// HTML templates may write unescaped markup (`sb-html`, `sb-raw`,
    /// ADR 0019). Off by default.
    pub raw_html: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self { include: true, clock: true, raw_html: false }
    }
}

impl Capabilities {
    /// No capabilities.
    pub fn none() -> Self {
        Self { include: false, clock: false, raw_html: false }
    }
}

/// Wall-clock deadline helper; a no-op where `Instant` is unavailable.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deadline {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    at: Option<std::time::Instant>,
}

impl Deadline {
    pub(crate) fn new(timeout: Option<Duration>) -> Self {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            Self { at: timeout.and_then(|t| std::time::Instant::now().checked_add(t)) }
        }
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        {
            let _ = timeout;
            Self {}
        }
    }

    /// When it expires; `None` without a deadline (or a clock).
    pub(crate) fn instant(&self) -> Option<std::time::Instant> {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            self.at
        }
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        {
            None
        }
    }

    /// The time left (zero once expired); `None` without a deadline.
    pub(crate) fn remaining(&self) -> Option<Duration> {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            self.at.map(|at| at.saturating_duration_since(std::time::Instant::now()))
        }
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        {
            None
        }
    }

    pub(crate) fn expired(&self) -> bool {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            self.at.is_some_and(|at| std::time::Instant::now() >= at)
        }
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        {
            false
        }
    }
}
