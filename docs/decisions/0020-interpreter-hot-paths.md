# 0020. Interpreter hot paths: object storage, a fixed hash for engine names, sparse stack checks

- Status: Accepted
- Date: 2026-12-06

## Context

Profiles of report-style templates (a `for` over thousands of small host
objects, with member reads, `if` and a few builtins per row) showed that
time went to bookkeeping rather than to the work the template asked for:

- hashing member names with SipHash, even in objects with three members;
- allocating a key for every `for.*` variable on every iteration;
- allocating two argument vectors for every function call;
- character-by-character Unicode case mapping of ASCII text;
- reading the `stacker` thread-local on every evaluation frame;
- writing reference counts and taking locks shared by all threads that
  render one template (performance-strategy section 2.3).

Each fix below had to keep three properties: identical output to Scriban
7.6.1 (the compatibility and differential suites), resistance to hostile
templates and host data (security model), and no `unsafe` code.

## Decision

1. **Small objects are vectors.** `Members` keeps up to `SMALL_OBJECT` (8)
   members in a `Vec` searched in order, comparing length and first byte
   before the bytes (`same_name`). Bigger objects use an `IndexMap`.
   Insertion order is kept in both, as before.
2. **Batch writes.** `Object::insert_many` writes several members under one
   lock, tries the slot where the member was last time first, and does not
   allocate keys that already exist. `eval_for` and `eval_while` use it
   for the loop object (`for.index`, `for.first`, ...).
3. **Reused argument vectors.** A finished call returns its argument
   vectors to `Context::arg_buffers`, and the next call takes them. The
   buffers belong to one render, so threads never share them.
4. **ASCII case mapping.** `string.upcase`, `downcase`, `capitalize`,
   `capitalizewords` and `handleize` map ASCII characters directly
   (`upper_char`, `lower_char`). Other characters keep the per-character,
   length-preserving mapping. `upcase` and `downcase` return their input
   value (no copy) when the text does not change.
5. **A fixed hash for engine-owned names only.** A big object's map uses
   either seeded SipHash or `FixedHasher`, a fast unseeded hash.
   `EngineBuilder::build` calls `Object::seal_trusted_names` on the
   builtins object and its namespaces, and nothing else does. Inserting a
   new name into a fixed map moves it back to SipHash first. Freezing
   (`Value::freeze`, `set_readonly(true)`) never selects the fixed hash,
   because frozen host models and engine globals have names that can come
   from outside.
6. **Sparse native stack checks.** `eval_mode` and `eval_stmt` call
   `stack::grow` on one evaluation frame in `STACK_CHECK_INTERVAL` (4)
   instead of on every frame (`Context::needs_stack_check`). The logical
   depth accounting (`enter_native`, `max_native_depth`) still runs on
   every frame.
7. **Shared state between threads.** Assignments use `Object::set_shared`,
   which clones a name from the compiled template only when the member is
   new, and the `regex` builtins cache compiled patterns per thread
   instead of behind a process-wide `Mutex` (this amends ADR 0012).

## Consequences

Positive:
- The report harness of performance-strategy section 2.4 went from
  7.40 ms to about 4.3 ms per render, with no change in compatibility
  results (149/149 fixtures, 117/117 documentation examples,
  20,722/20,916 differential cases).
- Every change is internal: the public API only gained
  `Object::set_shared` and the hidden `Object::seal_trusted_names`.

Negative:
- `Members` has two representations, and every member operation handles
  both.
- The fixed hash is safe only while point 5 holds. The rule is enforced in
  code (one call site, automatic return to SipHash on insert) and by tests
  in `crates/scribra-runtime/src/value.rs`
  (`trusted_names_use_the_fixed_hash_until_a_name_is_added` and the
  freezing tests), not by the type system.
- Up to three evaluation frames run between stack checks, so they use part
  of the 256 KiB red zone. Measured frames are at most about 3 KiB per
  level in release builds and 17 KiB in debug builds, so the frames
  between two checks take at most about 68 KiB.
  `tests/tests/security.rs::small_stacks_survive_the_whole_native_depth_budget`
  runs 10,000 frames on a 128 KiB thread, in debug and release builds.
- Each rendering thread keeps its own compiled regex patterns (up to 256
  per thread).

## Alternatives considered

- **`Mutex` instead of `RwLock` in collections:** slower on macOS
  (about 6.45 ms against 6.05 ms in the ReportForge measurement). An
  uncontended `RwLock` read is cheap.
- **`foldhash` or FxHash everywhere:** `foldhash` is Zlib-licensed, which
  `deny.toml` does not allow. Any unseeded hash on maps that templates or
  host data can fill allows hash flooding.
- **Caching the `stacker` stack limit in the `Context`:** after a switch
  to a new segment, the cached limit is wrong.
- **A reusable buffer for `string.upcase` results:** no measurable gain.
  The result still has to be copied into an `Arc<str>`.
- **A per-render cache of failed scope lookups for builtin names:**
  reading a builtin costs about 30 ns more than reading a loop variable
  (2–3 % of a report render), and the cache would have to be invalidated
  from every place that writes to a scope. Not done; shadowing tests were
  added instead (`tests/tests/integration.rs::variables_shadow_builtin_namespaces`).

## Compatibility impact

None. All changes keep the observable behavior, including member order,
read-only errors, `Collection was modified` versions, and the
"near to stack overflow" error.
