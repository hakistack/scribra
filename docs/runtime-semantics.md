# Runtime semantics

This document describes how Scribra evaluates templates: operators, numeric
promotion, conversions, formatting, member access, budgets, includes, output
and error locations. It is derived from the code in
`crates/scribra-runtime` (mainly `ops.rs`, `convert.rs`, `context.rs`,
`interp.rs`, `include.rs`) and checked with small experiments; the syntax is
in [language-specification.md](language-specification.md).

The rules follow Scriban 7.7.0 (`ScriptBinaryExpression`,
`ScriptUnaryExpression`, `TemplateContext`). The automated comparison is
summarized in [compatibility-report.md](compatibility-report.md): all 21006
differential cases are identical.

## 1. Binary operators

`ops::binary` dispatches in this order; the first matching rule decides.

1. **`??` / `?!`** look only at `null` on the left: `a ?? b` is `b` when `a`
   is `null`, otherwise `a`; `a ?! b` is `a` (null) when `a` is `null`,
   otherwise `b`. `"" ?? "x"` is `""`.
2. **`&&` / `||`** convert both sides with truthiness and return a boolean.
   The interpreter short-circuits: the right side is not evaluated when the
   left decides.
3. **Strings.** If either side is a string or a character the operation is
   textual (section 3).
4. **`null`.** If either side is `null`: `==` is true only when both are
   null, `!=` is its negation, `<`, `<=`, `>`, `>=` are `false`, and every
   other operator yields `null` (`null + 1` is `null`).
5. **`empty`.** If either side is `empty`: comparisons test the emptiness
   of the other side (`[] == empty` is `true`, `<` and `>` are `false`),
   arithmetic operators yield `empty`.
6. **Lists.** If either side is an array or a range, list operators apply
   (section 4).
7. **Numbers, booleans, dates** (sections 2 and 5).
8. **Anything else:** `==` / `!=` use value equality for primitives and
   reference equality for objects and functions (`{a:1} == {a:1}` is
   `false`, `x == x` is `true`; two `{key, value}` pairs compare their key
   and value); other operators fail with `Unsupported
   types `...` <op> `...` for binary operation`.

## 2. Numbers

### 2.1 Promotion

Numeric operands are promoted to the highest rank of the two:

```
int < long < bigint < float < double < decimal
```

`int` and `long` are both stored as `Value::Int(i64)`; the type name is
`int` when the value fits in 32 bits and `long` otherwise. A `long` that
fits in 32 bits (`-2147483648`, `string.to_long "5"`, `ticks`) is
`Value::Long`; the result of an operator on it is fitted again. The
`day_of_week` and `kind` of a date count as their number next to an `int`. Booleans used with
numbers count as `1`/`0` (`true + 1` is `2`, `true == 1` is `true`).

Integer arithmetic (`+`, `-`, `*`, `//`, `%`, shifts) is exact: it is
computed on big integers and the result is *fitted* back to the smallest
representation (`Value::Int` when it fits in `i64`, `Value::BigInt`
otherwise), so it never overflows: `2147483647 + 1` is `2147483648` and
`9223372036854775807 + 1` is `9223372036854775808`. Results are bounded to
`MAX_BIGINT_BITS` (65 536 + 64 bits); larger results fail with a
`ResourceLimit` error (`The result of the operator `*` exceeds the maximum
supported integer magnitude of `65600` bits.`). Unary minus on a 32-bit
value wraps like .NET `int` (`x = -2147483648; -x` is `-2147483648`).

### 2.2 Division and modulus

| Expression | Integers | `double` | `float` | `decimal` |
|---|---|---|---|---|
| `a / b` | always a `double` (`10 / 4` is `2.5`, `5 / 0` is `Infinity`) | IEEE division | IEEE division | exact; `/ 0` fails |
| `a // b` | truncating integer division (`-7 // 2` is `-3`); `// 0` fails | quotient rounded half to even (`5.0 // 2` is `2`, `7 // 2.0` is `4`) | quotient truncated to `int` | quotient rounded half to even |
| `a % b` | remainder with the sign of `a` (`-7 % 3` is `-1`); `% 0` fails | IEEE remainder (`7.5 % 2` is `1.5`) | IEEE remainder | exact; `% 0` fails |

Division by zero errors read `Attempted to divide by zero.`; decimal overflow
reads `Value was either too large or too small for a Decimal.`

### 2.3 Shifts and power

- `a << n` / `a >> n` on integers are arithmetic shifts on big integers; a
  negative `n` shifts the other way (`1 << -1` is `0`). `|n|` is limited to
  `MAX_SHIFT` (65 536). On floating values `a << n` is `a * 2^n`.
- `a ^ b` (Scientific mode only) on integers with a non-negative exponent
  is exact (`2 ^ 10` is `1024`, bounded by `MAX_BIGINT_BITS`); a negative
  exponent produces a `double` (`2 ^ -1` is `0.5`); on floating values it is
  `pow`.
- `|` and `&` (Scientific mode only) are bitwise on integers.

### 2.4 Comparisons

Numbers compare after promotion (`1 == 1.0`, `1 < 2.5`). Booleans compare
only with `==` / `!=`; `<` on two booleans fails (`The operator `<` is not
valid for bool<->bool`).

## 3. Strings

When either operand is a string:

| Operator | Behavior |
|---|---|
| `+` | concatenation of both sides converted to strings; `null` converts to `""` (`"a" + 1` is `a1`, `"a" + null` is `a`) |
| `*` | repetition, string × integer in either order (`"ab" * 3`, `3 * "ab"`); a count `<= 0` gives `""`; the result is checked against `Limits::limit_to_string` before it is built (`String multiplication exceeds LimitToString `1048576`.`) |
| `==` `!=` `<` `<=` `>` `>=` | ordinal comparison of UTF-16 code units of both sides converted to strings (`"10" == 10` and `1 < "2"` are `true`; `"B" < "a"` is `true`) |
| anything else | error: `Operator `-` is not supported on string objects` |

Because rule 3 comes before the `null` and `empty` rules, `"a" == null` is
`false` and `empty == ""` is `false` (the textual form of `empty` is
nothing, which sorts before every string).

String length (`.size`), indexing and slicing count UTF-16 code units, like
.NET: `"é😀".size` is `3`.

## 4. Arrays and ranges

List operators are implemented by `ops::list_op`. The **left** operand's
collection kind decides the behavior, as in the reference engine:

- an **array** (`[1, 2]`, the reference `ScriptArray`) accepts any
  enumerable as the other list operand; an object enumerates as
  `{key, value}` objects;
- a **range or lazy sequence** (`1..5`, and the results of list operators
  on ranges, the reference `ScriptRange`) requires a list.

| Operator | Operands | Result |
|---|---|---|
| `+` | list `+` list | concatenation (`[1, 2] + [3]` is `[1, 2, 3]`); always a lazy sequence |
| `*` | exactly one list and one integer `n >= 0` | the list repeated `n` times (`[1, 2] * 2` is `[1, 2, 1, 2]`) |
| `/` | list `/` integer `n` | a prefix: arrays keep `len / n` items (`[1,2,3,4,5] / 2` is `[1, 2]`); ranges keep `n + 1` items (`(1..5) / 2` is `[1, 2, 3]`, the reference engine's behavior) |
| `%` | list `%` integer `n` | items whose index is a multiple of `n` (`[1,2,3,4,5] % 2` is `[1, 3, 5]`) |
| `<<` | list `<<` value | append (`[1, 2] << 3` is `[1, 2, 3]`) |
| `>>` | value `>>` list | prepend (`0 >> [1, 2]` is `[0, 1, 2]`) |
| `\|` `&` | list, list (Scientific mode) | union / intersection without duplicates, by value equality |
| `==` `!=` `<` `<=` `>` `>=` | list, list | lengths first, then element-wise: the result is `true` only if the operator holds for every pair (`[1, 2] == [1, 2.0]` is `true`) |

Errors follow the reference wording, for example `The operator `+` is not
supported between int and array. Expecting an array for the left argument.`;
a negative multiplier gives `Integer -1 cannot be negative when multiplying`,
and `/ 0` or `% 0` gives `Cannot divide by 0`.

Budgets: list operators charge the items they visit to the loop budget as
internal iterations. An array operator also counts the items it copies from
an operand that is not an array. `array + list` is the exception: as in the
reference engine it is lazy, and Scribra does not count the later reads
(ADR 0007). Every result is checked against `Limits::max_collection_size`.
Element-wise comparisons are bounded by `Limits::object_recursion_limit`
nesting.

**Ranges.** `a..b` and `a..<b` require integers. Creating a range whose size
exceeds `Limits::loop_limit` fails immediately (`Range expression exceeds
LoopLimit `1000`.`). A range is always lazy, whatever its bounds: it stores
its first value, its length and its direction, and computes values on
demand, so indexing, `.size`, `array.first` and `for ... limit:` cost the
same for `0..100000000000000000000` as for `0..3`. Bounds that do not fit
in `i64` produce big-integer values (`object.typeof` is `iterator`, as in
the reference engine).

A range is only materialized when an operation needs a list (a function
parameter typed as a list, `ret`, list operators, `^` expansion, most
`array.*` functions). Materializing checks `Limits::max_collection_size`
first and is refused, whatever the limits, when the range is longer than
any vector of values can be (`The collection size `...` exceeds the maximum
supported length.`). Printing a range writes it value by value, so the
string limit or the timeout stops a huge one early.

## 5. Dates and time spans

- `DateTime - DateTime` is a `TimeSpan`; `DateTime ± TimeSpan` is a
  `DateTime` (out-of-range results fail); dates compare with `==`, `!=`,
  `<`, `<=`, `>`, `>=`. Other operators fail.
- `DateTime` has no time zone (ADR 0012). `date.now` needs
  `Capabilities::clock` and uses `EngineBuilder::clock` when set, else the
  system clock in UTC.

## 6. Unary operators

- `!x` is the negated truthiness.
- `-x` negates numbers exactly, except that `-int.MinValue` and
  `-long.MinValue` wrap to themselves like unchecked C# (the literal
  `-2147483648` is a `long`, so negating it gives `2147483648`); `+x` returns a
  number unchanged. Both fail on `null` (`Operator `-` is not supported`) and
  on non-numeric values (`Cannot negate(-)/positive(+) a non-numeric value`).
- `@f` returns the function value without calling it; `^list` expands
  arguments (see the language specification).
- `++` / `--` add or subtract `1` through the `+` operator and assign the
  result; the prefix form returns the new value, the postfix form the old
  one.

## 7. Conversions

`crates/scribra-runtime/src/convert.rs` follows .NET `Convert` with the
invariant culture:

| Function | Rules |
|---|---|
| `to_bool` (truthiness) | `null`, `empty` and `false` are false; every other value is true (`0`, `""`, `[]` included) |
| `to_int` (32-bit) / `to_long` | `null`/`empty` → `0`; booleans → `0`/`1`; floating values rounded half to even (`2.5` → `2`); decimals rounded half to even; strings parsed as `[ws][+-]digits[ws]`; out-of-range or anything else fails with `Unable to convert type `...` to int` |
| `to_double` | numbers widened; strings parsed like `double.Parse` (`NaN`, `Infinity`, `-Infinity`, thousands separators `,`, exponents) |
| `to_decimal`, `to_bigint` | numbers converted (decimals and big integers truncate floating values) |
| `is_empty` (`.empty?`, `== empty`) | empty strings, arrays, ranges, objects are empty; numbers and booleans are not; dates and time spans are; `null` gives `null` |

Host and builtin parameters are converted according to their `ParamKind`
before the function body runs (see [architecture.md](architecture.md#host-functions-and-the-standard-library)).

## 8. Formatting values for output

`Context::to_string` produces the text written for a value. At the top level:

| Value | Text |
|---|---|
| `null`, `empty` | nothing |
| string | the string itself |
| boolean | `true` / `false` |
| integer, big integer | decimal digits |
| `double` | .NET round-trip format (`numfmt::format_f64`): shortest digits that round-trip; plain notation when the decimal exponent is between -5 and 16, else `d.dddE+XX` (`0.1 + 0.2` is `0.30000000000000004`, `1e17 * 1.0` is `1E+17`, `0.00001` is `1E-05`); `NaN`, `Infinity`, `-Infinity`, `-0` |
| `float` | same with 9-digit precision and a plain range up to exponent 8 (`1.0f / 3` is `0.33333334`, `1.0f * 1000000000` is `1E+09`) |
| `decimal` | keeps its scale (`1.50m` is `1.50`) |
| `DateTime` | the stdlib formatter with the `date.format` pattern, default `%d %b %Y` (`02 Jan 2020`); without the stdlib, `%Y-%m-%dT%H:%M:%S` |
| `TimeSpan` | .NET constant format `[-][d.]hh:mm:ss[.fffffff]` (`1.01:00:00`) |
| array, range | `[a, b, c]` with nested elements formatted as below |
| object | `{key: value, "non simple key": value}` |
| script function | its source text (`do; ret 1; end`) |
| host function | `<function>` |

Nested inside an array or object, strings are quoted and escaped like
`string.escape` (`[1, "s", null]`) and `null` prints `null`. Object keys are
printed bare when they are identifiers (letter or `_` followed by letters,
digits or `_`), quoted otherwise.

Limits apply during conversion:

- the text of one conversion is capped at `Limits::limit_to_string`
  (1 048 576 UTF-16 code units by default): it is truncated and `...` is
  appended, or, with `Limits::string_limit_throws`, the render fails with
  `String conversion reaches LimitToString `1048576`.`;
- nesting deeper than `Limits::object_recursion_limit` (20) fails with
  `Structure is too deeply nested or contains reference loops.`; this is
  also how a self-referencing collection (`a = [1]; a[1] = a; a`) is
  reported.

Values quoted in **error messages** (`ops::display_for_error`) use the same
text as the output, cut to 256 UTF-16 code units plus `...`. An integer of
more than 1024 bits shows its size (`<integer (2001 bits)>`), and a value
that cannot be formatted shows its type (`<array>`).

Assigning `date.format` inside a template changes how dates are written for
the rest of that render only. Each render gets its own copy of the `date`
namespace, and `Context::builtins` returns that copy. This is verified by the
differential case `curated/date-format-assignment`.

## 9. Member and index access

Behavior on missing data is governed by `Options` (defaults match the
reference engine):

| Option | Default | Effect |
|---|---|---|
| `strict_variables` | `false` | unknown variables fail (`The variable or function `y` was not found`) instead of reading `null` |
| `relaxed_member_access` | `true` | unknown members (and members of numbers/booleans) read `null`; when `false`: `Cannot get member with name x.` |
| `relaxed_target_access` | `false` | when `true`, `a.b` and `a[i]` on a `null` target read `null`; when `false` they fail (`Cannot get the member a.b for a null object.`), except through `?.` |
| `relaxed_indexer_access` | `true` | out-of-range indices read `null`; when `false`: `The index 5 is out of bounds [0, 2] ...` |
| `relaxed_function_access` | `false` | calling `null` returns `null` instead of `The function `f` was not found` |
| `null_indexer` | `false` | `a[null]` reads `null` instead of failing |

Further rules:

- Negative indices count from the end (`x[-1]`). Indexing a string returns
  a one-character string (one UTF-16 code unit), while enumerating it gives
  characters (`Value::Char`), which are not strings outside operators; assigning into a string
  fails (`Cannot replace a character in a string`).
- `size` is a member of strings, arrays and ranges; arrays may also carry
  named members (`a["name"] = 1`).
- Assigning a read-only member or into a frozen collection fails
  (`Collection is read-only.`, `Cannot set a value for the readonly member:
  string.upcase`).

## 10. Functions and recursion

- A call binds arguments against the callee's parameters (positional,
  named, defaults, variadic), converts host arguments by `ParamKind` (also
  when a builtin such as `array.each` makes the call), then
  either invokes the host closure or pushes a function scope with `$` (a
  read-only array of the arguments), the declared parameters, and `$$` when
  called through `wrap`.
- Each function call and each include increments the call depth;
  exceeding `Limits::recursion_limit` (100) fails with `Exceeding number of
  recursive depth limit `100` for node: `f``.
- Independently, every nested statement and expression evaluation counts
  against `Context::max_native_depth` (10 000 frames,
  `DEFAULT_MAX_NATIVE_DEPTH`), which fails with `Exceeding recursive depth
  limit, near to stack overflow` even when `recursion_limit` is `0`. See
  [security-model.md](security-model.md#native-stack-safety).

## 11. Loops and budgets

**What `for` and `tablerow` enumerate.** The reference engine skips `offset`
items, then reverses, then takes `limit` items. A negative `offset` skips
nothing and a negative `limit` takes everything; `limit: 0` visits nothing.
Scribra applies the same steps to indices, without copying the collection:

- **Ranges and strings** are read by index; nothing is materialized, so
  `for i in (1..5000000000) limit: 5` does five iterations of work.
- **Arrays and objects** are enumerated live, with or without options, like a
  .NET enumerator: if the loop body changes the collection (any array item
  write, even of the same value; adding an object member), moving to the
  next item fails with `Collection was modified; enumeration operation may
  not execute.` at the `for` statement. The check also runs after the last
  item and after `break`. Replacing an existing object member's value is not
  a change, as with a .NET `Dictionary`.
- **`limit`** stops without moving on once its items were visited, so a
  change made during the last one is not an error.
- **`reversed`** buffers the selected items when the loop starts, so later
  changes are not visible.

`for.last`, `for.length` and `for.rindex` are computed when they are read.
Reading `for.last` moves on to the next item, so a change made afterwards no
longer affects that step. The first read of `for.length` or `for.rindex`
counts the items, one loop step each when the collection has to be walked.

- Each iteration of `for`, `while` and `tablerow` increments a loop
  counter. The counter is reset when an outermost loop starts and is shared
  by every loop nested inside it, including loops in functions called from
  it, by the items that `offset` skips and `reversed` buffers, and by
  internal iterations of builtins and list operators. Exceeding
  `Limits::loop_limit` (1000) fails with `Exceeding number of iteration limit
  `1000` for loop statement.` (or `for internal iteration.`).
  - `for i in 1..10; for j in 1..100; end; end` fails (1000+ nested
    iterations);
  - two consecutive top-level loops of 600 iterations each succeed, because
    each outermost loop starts a fresh count. The loop limit therefore bounds
    one loop nest, not the whole render; use `max_instructions` or `timeout`
    to bound total work.
- `Limits::max_instructions` counts executed statements (checked before
  each statement of every block) plus some builtin steps.
- `Limits::timeout` and the `CancellationToken` are polled every 1024
  counted instructions, and immediately inside builtins that charge internal
  iterations, while formatting arrays and objects, and before big-integer
  power.
- All limits use `0` / `None` to mean "disabled" (`Limits::unlimited()`);
  `Limits::strict()` provides conservative budgets (see
  [security-model.md](security-model.md)).

## 12. Include

`include name args...` (`crates/scribra-runtime/src/include.rs`):

1. The name is converted to a string; an empty name fails (`Include template
   name cannot be null or empty`).
2. If `Capabilities::include` is `false` the call fails with an
   `ErrorKind::Permission` error (`Unable to include <x>. Including templates
   is not allowed by the sandbox.`). If no loader is configured it fails with
   `Unable to include <x>. No TemplateLoader registered in
   TemplateContext.TemplateLoader`.
3. `TemplateLoader::resolve(IncludeRequest { name, from })` maps the name to
   a path (the cache key); `from` is the name of the including template.
   `Ok(None)` fails with `Include template path is null for ...`.
4. The page is taken from the render's include cache or loaded with
   `TemplateLoader::load` and parsed with the engine's language; parse
   errors fail the call (`Error while parsing template ...`). The cache lives
   in the `Context`, so it is per render.
5. The include depth is checked against `Limits::max_include_depth` (64)
   and the call depth against `Limits::recursion_limit`.
6. The page is evaluated in a capture buffer with a new local scope: `$` is
   a read-only array of **all** the arguments, so `$0` is the template name
   and `$1..$n` are the extra arguments; named arguments become local
   variables (`include 'p' 10 x: 5` gives `$0 = "p"`, `$1 = 10`, `$x = 5`).
   Global variables are shared with the includer.
7. The captured text is returned as a string and written by the includer,
   so it is re-indented with the includer's indentation (`"  {{ include
   'ind' }}z"` with `ind = "a\nb\n"` renders `"  a\n  b\nz"`).

`include_join names separator [prefix] [suffix]` includes each non-empty name
of the `names` array, joins the results with `separator`, and surrounds them
with `prefix` and `suffix`; each of the three is itself rendered from a
template when written as `tpl:name`. Every included template receives the
full argument list of the `include_join` call as `$`.

## 13. Output

- Text blocks and the values of expression statements are written through
  `Context::write`. `null` writes nothing; assignments write nothing.
- **Auto-indentation** (`Options::auto_indent`, default `true`): a code
  block preceded on its line only by whitespace records that whitespace as
  its indentation; after every newline written by the block the indentation
  is written before the next non-empty text. With
  `Options::indent_on_empty_lines` (default `true`) empty lines are indented
  too.
- **Output limit:** the total output is capped at `Limits::output_limit`,
  which defaults to `limit_to_string` (1 048 576 UTF-16 code units) when it
  is `None`. When the cap is reached the output is truncated and `...` is
  appended once, or the render fails with `Rendered output exceeds
  OutputLimit `...`.` when `Limits::output_limit_throws` is set. Text written
  into capture buffers (`capture`, `include`) counts as well.
- `tablerow` and builtins that emit line breaks use `Options::newline`
  (default `"\n"`).
- Sinks: `String`, `FmtOutput` (any `fmt::Write`), `IoOutput` (any
  `io::Write`, forwarded immediately; wrap it in a `BufWriter` for many small
  writes). A sink error aborts the render with `ErrorKind::Io`; with
  streaming sinks, text written before an error stays written.

## 14. Errors and locations

Every failure is a `RuntimeError` (`scribra::Error`) with an `ErrorKind`:
`Parse`, `Runtime`, `ResourceLimit`, `Timeout`, `Cancelled`, `Permission`,
`HostFunction` or `Io`.

- `Display` uses the reference format `name(line,column) : error :
  message`, one-based, with columns counted in UTF-16 code units:
  `<input>(1,16) : error : Cannot get the member a.b for a null object.`
- The name is the one given to `Engine::compile_named` (`<input>` for
  `compile`, `<script>` and `<expression>` for scripts and expressions);
  errors raised inside an included template or a function declared in one
  carry that template's source and position.
- `RuntimeError::span`, `source_file` and `message` expose the parts;
  `to_diagnostic` returns a structured `Diagnostic` with a stable code by
  kind: `SBR2001` runtime; for resource limits, `SBR3002` loop, `SBR3003`
  recursion/include depth/native stack, `SBR3004` output, `SBR3005`
  string, `SBR3006` collection, `SBR3009` object recursion and `SBR3001`
  for the instruction budget (ADR 0011, amendment); `SBR3007` timeout, `SBR3008`
  cancellation, `SBR4001` permission, `SBR5001` host function, `SBR6001`
  I/O. Parse errors keep every diagnostic in `diagnostics()`.
- Host function errors are located at the call site; argument conversion
  errors at the offending argument.

## 15. Teardown and cycles

Collections created during a render are registered in the context. When the
context is dropped (`Options::break_cycles`, default `true`), every
registered collection that is not reachable from the engine globals or a
value kept with `Context::keep_alive` (the result of `Script::evaluate_value`
is kept) is cleared, which breaks reference cycles such as `a = {}; a.self =
a` so their memory is released (ADR 0008).

Host models are frozen when a render starts (`Engine::new_context`). A
template therefore cannot store a render-owned collection inside host data,
so clearing those collections never affects the host. See
[security-model.md](security-model.md).
