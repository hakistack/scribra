# 0007. Value model

- Status: Accepted (amended 2026-12-06: lazy ranges for any bounds, collection versions; 2026-12-27: budgets of lazy sequences; 2026-12-27: characters, longs, pairs and date enums)
- Date: 2026-12-06

## Context

Scriban values are .NET objects:

- `int`, `long`, `BigInteger`, `float`, `double` and `decimal`;
- `string` and `char`;
- `ScriptArray`, `ScriptObject` and `ScriptRange`;
- lazy `IEnumerable`s;
- `KeyValuePair` when an object is enumerated;
- `DateTime` and `TimeSpan`.

Arrays and objects have reference semantics: after `b = a; b[0] = 5`, the
change is visible through `a`. Type names appear in output
(`object.typeof`) and in error messages, which tests compare byte for byte.
Values must be `Send + Sync` so hosts can share data across threads.

## Decision

`scribra-runtime::value::Value` is a single enum:

| Variant | Purpose |
|---|---|
| `Null`, `Empty` | `null` and the special `empty` object |
| `Bool` | booleans |
| `Int(i64)` | every integer that fits in 64 bits |
| `BigInt(Arc<BigInt>)` | integers outside `i64` (`num-bigint`) |
| `Double`, `Float(f32)`, `Decimal` | floating and decimal numbers (`rust_decimal`) |
| `String(Arc<str>)` | immutable strings |
| `Array(Array)`, `Object(Object)` | `Arc<RwLock<..>>` collections with reference semantics |
| `Range` | lazy integer range `1..10`, with `i64` or big-integer bounds |
| `Function` | script, builtin or host function |
| `DateTime`, `TimeSpan` | .NET-like date and duration (ADR 0013) |

Key choices:

- **One machine-integer variant.** `Value::type_name` reports `int` when the
  value fits in `i32`, otherwise `long`. `Value::from_bigint` demotes to
  `Int` when possible. `ops` fits integer results to the smallest type and
  promotes to `BigInt` instead of overflowing (bounded by `MAX_BIGINT_BITS`).
- **Characters are one-character strings.** Enumerating a string (`for`,
  `array.*`, `interp.rs` and `util::enumerate`) yields `Value::String` with
  one Rust `char` (a Unicode scalar value).
- **Object entries are objects.** Enumerating an object as a list (for
  example `ops::list_items`) yields `{key, value}` objects created with
  `Context::new_object`, instead of .NET `KeyValuePair<string, object>`.
- **Lazy sequences are eager.** Builtins that return `ScriptRange` /
  iterators in Scriban (`array.filter`, `array.limit`, ...) build an `Array`
  with `Array::new_iterator`, setting the `iterator` flag. `type_name`
  reports `range`, and `ops::list_kind` applies `ScriptRange` operator
  rules. Callbacks run in order while the result is built.
- **Reference semantics through `Arc`.** `Array` and `Object` wrap
  `Arc<RwLock<..>>`. No guard is held while user code runs, so a collection
  cannot deadlock. `Value::same_reference` compares identity.
- **Insertion order.** `Object` uses `indexmap::IndexMap`, so members
  enumerate in insertion order like `ScriptObject`.
- **Read-only flags.** Collections and individual members can be read-only
  (`set_readonly`, `set_member_readonly`, `Value::freeze`). See ADR 0008.

## Consequences

Positive:
- Integer arithmetic stays on `i64` with no tag juggling between int and
  long. In the differential suite, merging the two widths changes only type
  names in error messages, never a value.
- `Value` is `Clone + Send + Sync`, and cloning is cheap (`Arc` bumps).
- Eager iterators avoid lifetime and laziness complexity. No differential
  case diverges because of them.

Negative:
- Wherever .NET distinguishes types that Scribra merges, type names differ.
  The cases are listed in the next section.
- Eager iterators materialize the whole result. Their size is bounded by
  `loop_limit`, `max_collection_size` and range checks (ADR 0009).
- One `RwLock` per collection costs some speed on single-threaded renders.

## Alternatives considered

- **Separate `Int(i32)` and `Long(i64)` variants.** This would reproduce
  .NET typing, including literals such as `-2147483648`, but every
  arithmetic path would need to track and fit two widths. Rejected for
  simplicity, given the small, documented effect.
- **A `Char` variant.** Rejected because a char type would leak into the
  host API and stdlib for a difference that is visible only in edge cases.
- **`Rc<RefCell<..>>` collections.** Faster, but not `Send`, so compiled
  templates and model data could not be shared across threads.

## Compatibility impact

Until the amendment on characters, longs, pairs and date enums below, this
model differed from Scriban in 194 differential cases:

- **92 cases, int/long naming.** Scriban types the literal `-2147483648` as
  `-(2147483648L)`, a `long` whose value fits in `int`. Scribra names it
  `int`, so error messages say `int` where Scriban says `long`. Values are
  identical.
- **97 cases, chars.** .NET enumerates strings as `char`. Chars format
  without quotes inside arrays, report `object.typeof` as `number`, compare
  ordinally and never equal a string. Scribra's one-character strings
  differ in type names and those behaviors. Scribra also enumerates by
  Unicode scalar value, where .NET enumerates UTF-16 code units; this
  differs only for non-BMP characters.
- **3 cases, `KeyValuePair`.** Type names in errors from `array.cycle`,
  `array.first` and `array.last` over objects differ.
- **1 case, date enum members.** `DateTime.DayOfWeek` and `DateTime.Kind`
  print as a number and a string, not as .NET enum names (ADR 0013).
- **1 case, BigInteger in JSON.** System.Text.Json has no `BigInteger`
  converter, so Scriban's `object.to_json` writes a big integer as an object
  of its public properties (`{"IsPowerOfTwo":true,...}`). Scribra writes the
  number.

## Amendment (2026-12-06): ranges and collection versions

A review found that a range with big-integer bounds was built as an eager
iterator array, with `Vec::with_capacity(size)`. With
`Limits::unlimited()`, `{{ 0..100000000000000000000 }}` overflowed the
capacity computation and aborted the process. Separately, `for` copied the
whole iterated collection before applying `offset`, `limit` and `reversed`.

- `Range` is now opaque and always lazy. It has two representations:
  `i64` bounds, or a big-integer first value, length and direction. Values
  are computed on demand (`Range::get`, `Range::iter`), and materializing
  goes through `Context::materialize_range`, which checks the collection
  budget, reserves at most a small buffer, polls cancellation and refuses
  lengths no vector can hold. The differential suite confirmed that
  big-integer ranges behave as before for every recorded case.
- `Array` and `Object` carry a modification counter, like .NET collection
  versions. `for` and `tablerow` read their source by index and use the
  counter to reproduce .NET enumerator behavior: `Collection was modified`
  when the body changes a directly enumerated collection, live reads under
  `offset`/`limit` on arrays, and a snapshot under `reversed`. The cases are
  verified against the oracle (`tests/differential/curated.txt`, `for-*`).
  The old copy-everything behavior returned results where Scriban fails.

## Amendment (2026-12-27): budgets of lazy sequences

Scriban 7.7.0 counts the items of a lazy sequence (`array.map`, `list + list`,
...) against `LoopLimit` each time the sequence is read, and refuses more than
100 sequences nested in each other (`Exceeding maximum range depth limit`),
because reading them recurses.

Scribra keeps building the sequence once, when the function or operator runs.
Its items are counted then, except for `array + list`, and later reads cost
nothing extra. Nothing is nested, so there is no depth limit. Results are
identical. The difference shows only near the loop limit: a sequence read
several times can fail in Scriban and pass in Scribra, and one that is built
and never read can fail in Scribra and pass in Scriban.

Scriban 7.7.0 also stopped reading arrays by index under `offset` and `limit`:
a change made by the loop body now fails there too, and Scribra does the same.

## Amendment (2026-12-27): characters, longs, pairs and date enums

The four merged types above caused every remaining difference in the
differential suite. They now exist, so all of its cases match:

- **`Char(char)`** is an item of an enumerated string. `ops::binary` turns it
  into a string first, as Scriban does, so operators need no rules for it. It
  holds a Unicode character, not a UTF-16 unit: a Rust string cannot hold half
  of a surrogate pair, so `s = s + c` in a loop would destroy an emoji. The
  cost is that `"a😀" | array.size` is 2, where Scriban says 3.
- **`Long(i32)`** is a `long` whose value fits in an `int`, which only a few
  sources produce: a negated literal, `string.to_long`, `ticks`. `Int(i64)`
  still holds everything else, and every operator result is fitted to it, so
  arithmetic did not change. The payload is an `i32` so that a value has one
  representation per .NET type.
- **`BigInt`** can hold a value that fits in an `i64`, from the literal
  `-9223372036854775808`.
- **Pairs** are objects with a flag (`Object::is_pair`), not a new variant:
  hosts and `p.key` read them as before. They are read-only, are not
  dictionaries or lists, and compare by key and value.
- **`DateEnum`** is the `day_of_week` or `kind` of a date.

`object.to_json` writes a big integer as an object of its .NET properties.
That loses the digits, but it is what Scriban templates get.

This replaces the two rejected alternatives above. The host API did grow by
three variants, and a host `match` on `Value` must handle them. Functions with
typed parameters are not affected: a `String` parameter receives a character
as text, and `i64` receives a `Long`.
