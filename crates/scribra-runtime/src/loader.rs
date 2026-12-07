//! Template loaders used by `include` and `include_join`.
//!
//! Loading is two-step like the reference engine: [`TemplateLoader::resolve`]
//! turns a template name into a canonical path (the cache key), then
//! [`TemplateLoader::load`] reads its text. Loaders are trusted host code;
//! the filesystem loader in the `scribra` facade confines paths to its root.

use std::collections::HashMap;
use std::fmt;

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
