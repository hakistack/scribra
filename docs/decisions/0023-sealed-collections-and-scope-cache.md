# 0023. Sealed collections, render-owned loop variables and a scope cache

- Status: Accepted (amends 0007)
- Date: 2026-12-06

## Context

ADR 0007 stores every array and object as `Arc<RwLock<..>>` and makes host
data read-only with `Value::freeze`. A frozen collection is still behind
its lock, so every read takes it: an atomic update of a lock word that all
threads rendering over the same model write. `concurrency-analysis.md`
lists it as the first remaining limit on scaling, and `get_path` and
`Object::get` led the profile of `typical_page_100`.

Profiles of a report template (5,000 rows: a `for`, an `if`, two members
and two pipes per row, the ReportForge `compare_with_minijinja` benchmark)
showed three more costs on every row:

- a variable read inside a loop locked the loop's scope object, though no
  one else can see it;
- the `for` state (`index`, `first`, `last`, `even`, `odd`, `rindex`,
  `changed`) was written to its object on each step, read or not;
- a builtin or host function name (`string`, `format`) was looked for in
  every scope above the builtins, each lookup a hash and a lock, on every
  row;
- every render copied the builtins object to give `date` its own
  `format`.

## Decision

1. **Sealed collections.** `Storage<T>` holds a `OnceLock<Box<T>>` beside
   the `RwLock<T>`. `Value::seal` moves the data of a collection and of every
   collection below it into the `OnceLock`. From then on:
   - reads borrow the sealed data without a lock (`DataRef::Sealed`,
     `Object::sealed_get`, `Array::sealed_items`);
   - changes that respect read-only flags fail, as on a frozen collection;
   - the host-setup methods that ignore those flags (`insert`,
     `insert_many`, `clear`, `replace_keeping_flags`, `set_member_readonly`,
     `set_readonly`, `import` into it) do nothing. `set_readonly(false)`
     does not unseal.
   Sealing is final. `scribra::to_value` seals what it builds; the engine
   seals its builtins and its globals object in `EngineBuilder::build`.
   `Object::sealed` and `Array::sealed` build a collection sealed from the
   start (its data never goes through the lock), for hosts that convert
   their own data. Sealing or freezing an already sealed collection
   returns without taking its lock.
   `Value::freeze` and `set_readonly(true)` do not seal: a model built by
   hand can still be made writable again, as before. The fixed hash of
   ADR 0020 stays limited to engine and builtin names; sealing does not
   enable it, since host data names may come from outside.
2. **Render-owned loop variables.** Each loop level keeps its variable and
   its state variable in a `LoopStore` owned by the render, a small vector
   with no lock. A read inside a loop looks in the innermost store first.
3. **Lazy loop state.** The state members are kept as numbers
   (`LoopMembers`) until a template first reads the state variable. That
   read writes them to the object; from then on every step writes them,
   because the object may be held elsewhere (`x = for`). Nothing reaches
   the object without reading the variable first.
4. **Builtins overlay.** The writable namespace (`date`) gets a per-render
   copy in a small sealed object pushed above the shared builtins, instead
   of a copy of all the builtins. `Context::builtin` reads through it.
5. **Name filter.** Objects past 8 members keep a 64-bit filter of their
   names (one bit from the length and first and last bytes). A lookup whose
   bit is clear returns without hashing. Removing a name leaves its bit; a
   later miss then hashes.
6. **Scope cache.** A render remembers, per name (by the address of the
   name's `Arc<str>` in the compiled page, 32 slots), the sealed scope
   object that held it and the value. An entry is used only while:
   - the chain of scopes is the same: `scope_epoch`, bumped when a scope is
     pushed or popped and when a loop store gains a name;
   - each writable scope object passed on the way (at most 3) still has the
     members it had: `Object::stamp`, an atomic counter bumped (Release)
     with `version` by every change that adds or removes a member, read
     (Acquire) without the lock.
   The value cannot change, since its holder is sealed. Lookups that pass
   more than 3 writable objects, or find the name in a writable one, are
   not cached.

7. **Interned names and member hints.** The parser gives each of the
   first 64 distinct variable and member names of a page one shared
   `Arc<str>` (a short list searched in order: bounded work, no hashing).
   Name comparisons check the address before the bytes. A render keeps,
   per member name (64 slots by address), the position where it found
   that member last in a small object, and tries it first; a wrong hint
   costs one comparison.

## Consequences

Positive:
- Reads of a sealed model, of the builtins and of engine globals take no
  lock and write no shared memory. With the hot-path changes listed in
  `optimization-results.md`, the ReportForge comparison went from about
  6.3 ms (conversion and render) to about 3.5 ms, against 4.45–4.55 ms for
  MiniJinja in the same runs.
- Loops whose body never names `for` write nothing to the state object.

Negative:
- `Storage` grows by a `OnceLock` and a stamp. The sealed data is boxed,
  so a collection that is never sealed does not reserve room for a second
  copy: `Storage<ObjectData>` is 144 bytes and `Storage<ArrayData>` 152
  (240 and 256 with the copy inline). Sealing costs one more allocation
  per collection. In the ReportForge comparison, converting the model with
  `Object::sealed` went from about 905 µs to about 800 µs with the box,
  and the render from about 3.29 ms to 3.21 ms.
- A sealed collection cannot be changed by the host either. Hosts that
  mutate a model between renders keep using `freeze` (or nothing).
- The scope cache is a second source of truth for name resolution. Its
  invalidation is tested by
  `tests/tests/integration.rs::shadows_that_appear_after_a_cached_read_are_seen`;
  disabling the stamp check or the epoch bumps makes that test fail.
  Removing only the bump for new loop-store names is not caught by any
  template we could write (a loop name is set before its body runs, and
  other paths push or pop scopes); it is kept as a guard.

## Alternatives considered

- **`Arc<Data>` with copy-on-write instead of `OnceLock`.** Every
  `Object`/`Array` handle would change type, and reference semantics
  (`a = b; a.x = 1` visible through `b`) need one shared cell. Rejected.
- **Sealing on `freeze`.** Makes `set_readonly(false)` silently stop
  working for hosts that rely on it. Rejected; sealing is explicit.
- **Resolving names to slots at compile time.** Scriban's scoping is
  dynamic (`with`, `this`, imports, host objects), so slots would need the
  same invalidation as the cache, for every name. Deferred (ADR 0022).
- **Boxing the large-object map to shrink `Storage`.** Tried and reverted:
  it adds an allocation per big object for no measured gain.

## Compatibility impact

None in template output: the 149 compatibility tests, the differential
suite and a 45-template probe run against the build before these changes
(loop state, shadows, pipes, errors) give identical results. API: `to_value`
results are now sealed, `set_readonly` cannot unseal, and new
`Value::seal`, `is_sealed`, `sealed_get`, `sealed_items` and
`Context::builtin` are public.
