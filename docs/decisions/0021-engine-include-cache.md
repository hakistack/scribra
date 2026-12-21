# 0021. Engine-level cache of compiled included templates

- Status: Accepted (amended by 0026: every loader is cached, by policy)
- Date: 2026-12-06

## Context

`include` resolves a name through the engine's `TemplateLoader`, loads the
text and parses it. The parsed page was cached in the `Context`, so a
render that includes the same template twice parses it once. The next
render starts with an empty cache and loads and parses every include
again. In the `real/include_heavy` benchmark (a page with 10 small
partials) that work was most of the render: 25.0 µs p50 at HEAD
(`docs/performance/baseline.md`).

Scriban caches parsed includes per `TemplateContext` as well, and leaves
cross-render caching to the host. A host using Scribra can keep compiled
`Template`s, but has no way to keep the templates that `include` loads.

The cache has to stay correct when template files change. It must not
weaken the sandbox: names are still resolved by the loader on every
include, which is where the filesystem loader confines paths to its roots.
It also must not become an unbounded store.

## Decision

1. `TemplateLoader` gains `fn is_immutable(&self) -> bool`, `false` by
   default. A loader returns `true` when the text it loads for a path
   never changes while the loader exists.
   - `MemoryLoader` returns `true`. Its templates are added before it is
     moved into the engine, and the engine has no way to change them.
   - `FileSystemLoader` returns what `FileSystemLoader::immutable(bool)`
     set, `false` by default.
2. `Environment::include_cache: Option<Arc<IncludeCache>>` holds the
   compiled pages, keyed by resolved path.
   - `EngineBuilder::build` creates it only when the loader is immutable and
     `EngineBuilder::include_cache(capacity)` is not `0`. The default
     capacity is `DEFAULT_INCLUDE_CACHE` (256).
   - Clones of an `Engine` share it. `Engine::clear_include_cache` empties it.
3. Lookups take a read lock. On a miss the template is loaded and parsed
   with no lock held, and then inserted under the write lock. If another
   render inserted the same path in the meantime, its page is kept and
   used, so all renders see one page per path.
4. When the cache is full, the oldest inserted entry is dropped (FIFO).
   Pages are immutable `Arc<Page>`, so a render still using an evicted
   page keeps it alive.
5. Without an engine cache, the per-render cache works as before.

## Consequences

Positive:
- `real/include_heavy` and every template that includes partials stop
  re-parsing them on each render (see `optimization-results.md`).
- Hosts with a fixed set of templates on disk get the same benefit by
  calling `.immutable(true)`.

Negative:
- A loader that claims immutability and then serves changed content
  renders stale templates until `clear_include_cache` is called. The
  default is `false` for that reason, and the flag's documentation says
  so.
- The cache bounds the number of pages, not their size. Each page is
  bounded by `max_source_len` and the parser limits, and the loader
  decides which paths exist, so a template cannot fill the cache with
  arbitrary content. A host that serves untrusted, unbounded sets of
  include paths through an immutable loader should lower the capacity.
- Concurrent renders read one lock word for each include. This is cheap
  next to parsing, but it is shared state (see `concurrency-analysis.md`).

## Alternatives considered

- **Caching for every loader, with timestamps:** this needs a `stat` per
  include, it does not fit loaders that are not files, and it is
  wrong for files rewritten within the timestamp resolution.
- **LRU instead of FIFO:** a hit would then need the write lock (or an
  atomic per entry) to update recency. With the default capacity, real
  template sets fit whole, and eviction is the uncommon case.
- **A `Mutex`:** every hit would serialize renders that include partials.
- **Leaving it to the host (a caching loader):** a loader returns text,
  not parsed pages, so a host-side cache could not avoid the parse.

## Compatibility impact

None in template output. The public API gains `TemplateLoader::is_immutable`
(with a default, so existing loaders compile unchanged), `IncludeCache`,
`EngineBuilder::include_cache`, `Engine::clear_include_cache`,
`DEFAULT_INCLUDE_CACHE`, `FileSystemLoader::immutable` and the
`Environment::include_cache` field. Code that builds `Environment` with a
struct literal must add that field; `Environment::default()` callers are
unaffected.
