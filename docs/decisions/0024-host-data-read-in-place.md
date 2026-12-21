# 0024. Host data read in place

- Status: Accepted
- Date: 2026-12-06

## Context

A host renders its own data (rows of a report, an order, a page model)
by converting it into `Value`s first: `scribra::to_value` or `Object`/
`Array` built by hand, sealed (ADR 0023) so reads take no lock. The
conversion runs before every render and touches every field, read or not.
In the ReportForge comparison (5,000 rows) it was about a quarter of the
total: ~0.8 ms of conversion against ~3.2 ms of render.

The template reads few of those fields: a member here, a loop there.
MiniJinja avoids the copy with `Object`, a trait the host implements over
its own data.

## Decision

1. **`HostData`.** A trait the host implements over data it owns behind
   an `Arc` (`Send + Sync + 'static`). It numbers the objects and arrays
   of its data ("nodes", `u32`) and answers four questions: `member(node,
   name)`, `keys(node)`, `len(node)` and `item(node, index)`. A member or
   item is a `HostValue`: a `Value`, or another object or array node.
2. **Host collections.** `Object::host(data, node)` and
   `Array::host(data, node)` wrap a node as an ordinary `Value::Object`
   or `Value::Array`, sealed from the start. A new `Members::Host` variant
   and an `ArrayData::host` field hold the node and a `OnceLock` for its
   converted form.
3. **What reads in place.** A member path (`row.name`, `row.address.city`)
   asks the host for each member (`Object::host_member` in
   `walk_members`). A `for` over a host array asks for its length and each
   item (`Array::len`, `get_with_len`, `len_and_version`). Child nodes
   become new host collections, so nothing below them is converted.
4. **Everything else converts once.** Any other read (printing the
   object, `object.keys`, `size`, indexing, `sort`, JSON, `==`) goes
   through `Members::resolved()` / `ArrayData::list()`, which convert the
   node once into sealed members or items (child nodes stay host
   collections) and keep the result in the `OnceLock`. From then on the
   node behaves exactly as converted data, and member reads use the
   converted form too.
5. **Cold paths.** The host branches are `#[cold]` and out of line, so
   collections that are not host data keep their code paths. A `for` over a
   range or another fixed source skips the array and object code in
   `LoopWindow::next`/`after`.

## Consequences

Positive:
- A host that keeps its model in an `Arc` renders without converting it.
  In the ReportForge-shaped harness (5,000 rows, same template and
  output), conversion and render together took HOST_NUMBERS.
- Output is identical to converted data: `tests/tests/integration.rs::
  host_data` renders 21 templates (members, nested paths, loops with
  `offset`/`limit`/`reversed`, `for` state, printing, indexing,
  `object.keys`, `size`, `array.map`/`sort`, JSON, writes that must fail,
  comparisons) over host data and over the equivalent sealed model, and
  once more with a host node inside a converted root.

Negative:
- The data must be owned behind an `Arc` (`'static`): a host that lends a
  borrowed model per render still has to convert it.
- A host method runs for every member read and item; a slow `member`
  slows every render. The methods must answer the same for the same node
  every time; Scribra does not check.
- Every `Members` and `ArrayData` read has one more branch.
  NON_HOST_NUMBERS.
- A node converted once keeps both forms alive until the value is
  dropped.

## Alternatives considered

- **Trait objects per node (`Arc<dyn HostObject>`).** One allocation and
  one virtual call per node handed out; numbering nodes keeps a host
  collection at one `Arc` clone and a `u32`. Rejected.
- **A third `Value` variant.** Every match over `Value` in the runtime,
  stdlib and host code would need it, and builtins would see a new kind.
  Host collections are ordinary objects and arrays instead.
- **Converting lazily without a host trait (`to_value` on demand).** Needs
  the host's types inside the engine; serde gives no random access.

## Compatibility impact

None in template output. API: new `HostData`, `HostValue`,
`Object::host` and `Array::host`. `Members` and `ArrayData` are private.
