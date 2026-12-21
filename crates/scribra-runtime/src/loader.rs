//! Template loaders used by `include` and `include_join`.
//!
//! Loading is two-step like the reference engine: [`TemplateLoader::resolve`]
//! turns a template name into a canonical path (the cache key), then
//! [`TemplateLoader::load`] reads its text. Loaders are trusted host code;
//! the filesystem loader in the `scribra` facade confines paths to its root.

use std::collections::HashMap;
use std::fmt;

use crate::task::BoxFuture;

/// How the engine's include cache ([`IncludeCache`](crate::IncludeCache))
/// keeps the compiled templates of a loader up to date (ADR 0026).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum CachePolicy {
    /// The loader loads the text on every render, and the compiled template
    /// is reused when the text is the same as last time. Always correct; it
    /// saves the parse, not the load.
    #[default]
    Content,
    /// The loader returns a fingerprint of each path that changes whenever
    /// its text changes (for files: modification time and size). When the
    /// fingerprint is unchanged, the compiled template is reused without
    /// loading the text. Paths without a fingerprint fall back to
    /// [`CachePolicy::Content`].
    Fingerprint,
    /// The text of a path never changes while the loader exists: the
    /// compiled template is reused without asking the loader.
    Immutable,
}

/// Information about the include request.
#[derive(Clone, Copy, Debug)]
pub struct IncludeRequest<'a> {
    /// The name passed to `include`.
    pub name: &'a str,
    /// The name (path) of the template issuing the include.
    pub from: &'a str,
}

/// Resolves and loads included templates.
pub trait TemplateLoader: Send + Sync {
    /// Resolves a template name to a path (the cache key). `Ok(None)` means
    /// "not found"; an error aborts the render with that message at the
    /// include call.
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String>;

    /// Loads the text of a resolved path. `Ok(None)` means "no content".
    fn load(&self, path: &str) -> Result<Option<String>, String>;

    /// Whether the text [`Self::load`] returns for a path never changes
    /// while the loader exists. When it does not, the engine keeps the
    /// compiled form of each included template and reuses it in later
    /// renders ([`IncludeCache`](crate::IncludeCache)) instead of
    /// loading and parsing it again. The default is `false`: every render
    /// loads its includes afresh.
    fn is_immutable(&self) -> bool {
        false
    }

    /// How the engine's include cache stays up to date with this loader.
    /// The default is [`CachePolicy::Immutable`] when
    /// [`Self::is_immutable`] is `true`, and [`CachePolicy::Content`]
    /// otherwise.
    fn cache_policy(&self) -> CachePolicy {
        if self.is_immutable() { CachePolicy::Immutable } else { CachePolicy::Content }
    }

    /// A value that changes whenever the text of `path` changes, for
    /// [`CachePolicy::Fingerprint`]. `Ok(None)` means "unknown": the text
    /// is loaded and compared. The default returns `Ok(None)`.
    fn fingerprint(&self, path: &str) -> Result<Option<u64>, String> {
        let _ = path;
        Ok(None)
    }
}

/// A loader whose loads are asynchronous (a database, an object store, an
/// HTTP service). Usable only by asynchronous renders
/// ([`RenderTask`](crate::RenderTask), ADR 0025); a synchronous render that
/// includes a template through it fails with an error.
///
/// Name resolution stays synchronous: it maps a name to the key the loader
/// and the cache use, and is where a loader confines names to what it may
/// serve.
pub trait AsyncTemplateLoader: Send + Sync {
    /// Resolves a template name to a path (the cache key). `Ok(None)` means
    /// "not found". The default uses the name as the path.
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
        Ok(Some(request.name.to_string()))
    }

    /// Loads the text of a resolved path. `Ok(None)` means "no content".
    fn load(&self, path: &str) -> BoxFuture<Result<Option<String>, String>>;

    /// How the engine's include cache stays up to date with this loader
    /// (default [`CachePolicy::Content`]).
    fn cache_policy(&self) -> CachePolicy {
        CachePolicy::Content
    }

    /// A value that changes whenever the text of `path` changes, for
    /// [`CachePolicy::Fingerprint`] (see
    /// [`TemplateLoader::fingerprint`]). The default returns `Ok(None)`.
    fn fingerprint(&self, path: &str) -> BoxFuture<Result<Option<u64>, String>> {
        let _ = path;
        Box::pin(std::future::ready(Ok(None)))
    }
}

/// A loader serving templates from memory.
#[derive(Clone, Default)]
pub struct MemoryLoader {
    templates: HashMap<String, String>,
}

impl fmt::Debug for MemoryLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<_> = self.templates.keys().collect();
        names.sort();
        f.debug_struct("MemoryLoader").field("templates", &names).finish()
    }
}

impl MemoryLoader {
    /// Creates an empty loader.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a template.
    pub fn insert(&mut self, name: impl Into<String>, text: impl Into<String>) -> &mut Self {
        self.templates.insert(name.into(), text.into());
        self
    }

    /// Builder-style [`Self::insert`].
    pub fn with(mut self, name: impl Into<String>, text: impl Into<String>) -> Self {
        self.insert(name, text);
        self
    }
}

impl TemplateLoader for MemoryLoader {
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
        Ok(self.templates.contains_key(request.name).then(|| request.name.to_string()))
    }

    fn load(&self, path: &str) -> Result<Option<String>, String> {
        Ok(self.templates.get(path).cloned())
    }

    /// Templates are added before the loader is given to an engine, which
    /// then has no way to change them.
    fn is_immutable(&self) -> bool {
        true
    }
}
