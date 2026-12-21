//! A template loader reading from a directory, confined to that directory.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::{CachePolicy, IncludeRequest, TemplateLoader};

/// Loads included templates from one or more root directories.
///
/// Security properties:
/// - names must be relative and may not contain `..`, root or prefix
///   components (rejected before touching the filesystem);
/// - the resolved file is canonicalized and must still be inside the
///   canonical root, so symlinks cannot escape it;
/// - files larger than [`Self::max_file_size`] are refused.
///
/// The loader is trusted host configuration: choose roots that only contain
/// templates.
#[derive(Clone)]
pub struct FileSystemLoader {
    roots: Vec<PathBuf>,
    extensions: Vec<String>,
    max_file_size: u64,
    policy: CachePolicy,
}

impl fmt::Debug for FileSystemLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileSystemLoader")
            .field("roots", &self.roots)
            .field("extensions", &self.extensions)
            .field("max_file_size", &self.max_file_size)
            .field("policy", &self.policy)
            .finish()
    }
}

impl FileSystemLoader {
    /// A loader for `root` (canonicalized now; it must exist).
    pub fn new(root: impl AsRef<Path>) -> std::io::Result<Self> {
        Ok(Self {
            roots: vec![root.as_ref().canonicalize()?],
            extensions: Vec::new(),
            max_file_size: 16 * 1024 * 1024,
            policy: CachePolicy::Fingerprint,
        })
    }

    /// Adds another root, searched after the previous ones.
    pub fn with_root(mut self, root: impl AsRef<Path>) -> std::io::Result<Self> {
        self.roots.push(root.as_ref().canonicalize()?);
        Ok(self)
    }

    /// Extensions tried when the name has no match as written
    /// (e.g. `"scriban"` makes `include 'header'` find `header.scriban`).
    pub fn with_extension(mut self, extension: &str) -> Self {
        self.extensions.push(extension.trim_start_matches('.').to_string());
        self
    }

    /// Maximum size in bytes of a template file (default 16 MiB).
    pub fn max_file_size(mut self, bytes: u64) -> Self {
        self.max_file_size = bytes;
        self
    }

    /// Declares that the template files will not change while the engine
    /// runs (default `false`): the engine then reuses each compiled
    /// template without even checking the file
    /// ([`CachePolicy::Immutable`]). Names are still resolved against the
    /// filesystem on every include. After changing a file, call
    /// [`Engine::clear_include_cache`](crate::Engine::clear_include_cache).
    /// `false` restores the default, [`CachePolicy::Fingerprint`].
    pub fn immutable(mut self, immutable: bool) -> Self {
        self.policy = if immutable { CachePolicy::Immutable } else { CachePolicy::Fingerprint };
        self
    }

    /// How the engine's cache stays current with the files (see
    /// [`EngineBuilder::include_cache`](crate::EngineBuilder::include_cache)).
    ///
    /// The default, [`CachePolicy::Fingerprint`], checks each file's
    /// modification time and size (and inode, on Unix) on every include and
    /// reuses the compiled template while they are unchanged: one `stat`
    /// instead of reading and parsing the file. A file rewritten with the
    /// same size within the filesystem's timestamp resolution would be
    /// missed; [`CachePolicy::Content`] reads the file every time and
    /// compares the text instead.
    pub fn cache_policy(mut self, policy: CachePolicy) -> Self {
        self.policy = policy;
        self
    }

    fn check_inside(&self, path: &Path) -> Result<(), String> {
        // Only paths produced by `resolve` (inside a root) are served.
        if self.roots.iter().any(|root| path.starts_with(root)) {
            Ok(())
        } else {
            Err(format!("Template path `{}` is outside the template roots", path.display()))
        }
    }

    fn validate(name: &str) -> Result<&Path, String> {
        if name.contains('\0') {
            return Err(format!("Invalid template name `{name}`"));
        }
        let path = Path::new(name);
        for component in path.components() {
            match component {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!("Template name `{name}` must be a relative path inside the template root"));
                }
            }
        }
        Ok(path)
    }

    fn find(&self, root: &Path, relative: &Path) -> Option<PathBuf> {
        let mut candidates = vec![root.join(relative)];
        for ext in &self.extensions {
            let mut with_ext = root.join(relative).into_os_string();
            with_ext.push(".");
            with_ext.push(ext);
            candidates.push(PathBuf::from(with_ext));
        }
        for candidate in candidates {
            let Ok(canonical) = candidate.canonicalize() else {
                continue;
            };
            if canonical.starts_with(root) && canonical.is_file() {
                return Some(canonical);
            }
        }
        None
    }
}

impl TemplateLoader for FileSystemLoader {
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
        let relative = Self::validate(request.name)?;
        for root in &self.roots {
            if let Some(path) = self.find(root, relative) {
                return path
                    .into_os_string()
                    .into_string()
                    .map(Some)
                    .map_err(|_| format!("Template path for `{}` is not valid UTF-8", request.name));
            }
        }
        Ok(None)
    }

    fn load(&self, path: &str) -> Result<Option<String>, String> {
        let path = Path::new(path);
        self.check_inside(path)?;
        let metadata = std::fs::metadata(path).map_err(|e| format!("Unable to read `{}`: {e}", path.display()))?;
        if metadata.len() > self.max_file_size {
            return Err(format!(
                "Template `{}` exceeds the maximum size of {} bytes",
                path.display(),
                self.max_file_size
            ));
        }
        std::fs::read_to_string(path).map(Some).map_err(|e| format!("Unable to read `{}`: {e}", path.display()))
    }

    fn is_immutable(&self) -> bool {
        self.policy == CachePolicy::Immutable
    }

    fn cache_policy(&self) -> CachePolicy {
        self.policy
    }

    fn fingerprint(&self, path: &str) -> Result<Option<u64>, String> {
        use std::hash::{DefaultHasher, Hash, Hasher};

        let path = Path::new(path);
        self.check_inside(path)?;
        // a missing file has no fingerprint: loading it reports the error
        let Ok(metadata) = std::fs::metadata(path) else { return Ok(None) };
        let Ok(modified) = metadata.modified() else { return Ok(None) };
        let mut hasher = DefaultHasher::new();
        modified.hash(&mut hasher);
        metadata.len().hash(&mut hasher);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            metadata.ino().hash(&mut hasher);
            metadata.dev().hash(&mut hasher);
        }
        Ok(Some(hasher.finish()))
    }
}
