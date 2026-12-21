# 0026. Loader cache policies and compiled templates by name

- Status: Accepted (amends 0021)
- Date: 2026-12-21

## Context

ADR 0021 added an engine-level cache of compiled included templates, used
only for loaders that declare immutable content. Every other loader loaded
and parsed its includes on every render, which includes the default
`FileSystemLoader`, the loader most hosts use. Phase 5 also asks for
compiled-template caching for the templates a host renders by name: a host
had to keep its own map of `Template`s, and could not share the compiled
pages with `include`.

The cache must stay correct when templates change, must not weaken the
sandbox (names are still resolved by the loader on every include) and must
stay bounded.

## Decision

1. **Cache policies.** `CachePolicy` is chosen by the loader through
   `TemplateLoader::cache_policy` (and `AsyncTemplateLoader::cache_policy`):
   - `Content` (the default): the loader loads the text on every render; the
     cached page is reused when the text is identical (compared with the
     text kept in the page's `SourceFile`, so no hash collision is
     possible). Always correct; it saves the parse, not the load.
   - `Fingerprint`: the loader's `fingerprint(path)` returns a `u64` that
     changes whenever the text changes. When it equals the cached one, the
     page is reused without loading. A path without a fingerprint
     (`Ok(None)`) falls back to `Content`.
   - `Immutable`: the cached page is reused without asking the loader
     (ADR 0021's behavior).
   The default `cache_policy` returns `Immutable` when `is_immutable()` is
   `true`, so existing loaders keep their behavior.
2. **The engine cache exists for every loader** (synchronous or
   asynchronous) unless `include_cache(0)`. A cached page whose text
   changed is replaced in place; a racing insert of the same text keeps the
   first page.
3. **Within one render** a path is loaded at most once, as before: pages
   that the engine cache had to validate are also kept in the render's own
   cache, so an `include` inside a loop does not load or fingerprint again.
   Pages of immutable loaders are not copied there; the engine cache answers
   just as fast.
4. **`FileSystemLoader` defaults to `Fingerprint`:** a hash of the file's
   modification time, size and (on Unix) inode and device. `immutable(true)`
   selects `Immutable`, and `cache_policy(CachePolicy::Content)` reads and
   compares the file every time.
5. **Compiled templates by name.** `Engine::get_template(name)` resolves the
   name (with an empty `from`), loads and parses through the same cache, and
   returns a `Template`. A template rendered by name and included elsewhere
   is parsed once. `get_template` is host code: it is not limited by
   `Capabilities::include`. The returned `Template` is a snapshot; calling
   `get_template` again picks up changes. `get_template_async` does the
   same on a worker (ADR 0025), for asynchronous loaders or blocking ones.
6. `IncludeCache::remove` and `Engine::invalidate_template(path)` drop one
   path; `Engine::clear_include_cache` still drops everything.

## Consequences

Positive:
- Every loader gets cross-render caching without opting in, and the
  filesystem loader replaces a read and a parse with one `stat` per include
  and render.
- Hosts no longer need their own map of compiled templates.
- No staleness for loaders that do nothing: `Content` is exact.

Negative:
- `Fingerprint` trusts the loader. For files, a rewrite with the same size
  within the filesystem's timestamp resolution, keeping the inode, is
  missed. That is unusual on filesystems with nanosecond timestamps (APFS,
  ext4, NTFS) but possible on coarse ones; `CachePolicy::Content` is the
  exact alternative, and the documentation says so.
- `Content` keeps the last text of each path alive (inside its page), as
  ADR 0021 already did for immutable loaders. The cache stays bounded by
  its capacity and by `max_source_len`.
- `include` of a mutable loader now takes the engine cache's read lock in
  addition to loading. The parse it saves costs far more.

## Alternatives considered

- **Time-to-live entries:** stale for up to the TTL, and still a reload
  after it. Fingerprints are exact for files and cost less.
- **Hashing the text instead of comparing it:** comparing is already linear
  and needs no extra storage, since the page keeps its source.
- **A separate cache for `get_template`:** would parse templates that are
  also included twice and need its own capacity setting.

## Compatibility impact

None in template output. The public API gains `CachePolicy`,
`TemplateLoader::cache_policy` and `TemplateLoader::fingerprint` (both with
defaults), `IncludeCache::remove`, `Engine::get_template`,
`Engine::invalidate_template` and `FileSystemLoader::cache_policy`.
Behavior changes: loaders that are not immutable now get an engine cache
(the output is the same; the parse is saved), and `FileSystemLoader`
validates by fingerprint by default.
