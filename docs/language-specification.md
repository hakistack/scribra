# Language specification

This document specifies the template and scripting language **as implemented
by Scribra**. The language is Scriban 7.6.1's; where this document and the
code disagree, the code (`crates/scribra-syntax`, `crates/scribra-runtime`)
wins and this document is a bug. Evaluation rules (numeric promotion,
conversions, formatting) are in [runtime-semantics.md](runtime-semantics.md).

Compatibility is measured, not assumed: 149/149 supported upstream fixtures,
117/117 builtin documentation examples and 20722/20916 differential cases
match Scriban 7.6.1, with the 194 remaining cases documented as intentional
divergences (see [compatibility-report.md](compatibility-report.md) and ADR
0007).

**Not implemented:** the Liquid frontend (Scriban's `Template.ParseLiquid`,
Liquid tags and the Liquid-only operators `contains`, `startsWith`,
`endsWith`, `hasKey`, `hasValue`). The 18 upstream Liquid fixtures are not
run.

## 1. Documents and modes

A source document is parsed in one of two modes (`scribra_syntax::ScriptMode`):

- **Template** (`Engine::compile`): text with embedded code blocks.
- **ScriptOnly** (`Engine::compile_script`, `Engine::compile_expression`):
  the whole input is code; `}}` is not allowed.

and one of two flavours (`scribra_syntax::Language`, set with
`EngineBuilder::language`):

- **Default**: the Scriban language.
- **Scientific**: a variant for math expressions (section 9).

## 2. Lexical structure

### 2.1 Blocks

| Block | Syntax | Content |
|---|---|---|
| Text (raw) | anything outside delimiters | copied to the output as is |
| Code | `{{ ... }}` | statements |
| Escape | `{%{ ... }%}` | copied verbatim, `{{ }}` is not interpreted |

An escape block may use more `%` characters to contain a shorter closing
marker: `{%%{ }%} }%%}` outputs ` }%} `. The closing marker must use the same
number of `%` as the opening one.

Inside a code block, `}` closes the block only when it is not balancing an
`{` of an object literal and is not inside an interpolated string.

### 2.2 Whitespace control

A marker character directly after `{{` (or `{%{`) or directly before `}}`
(or `}%}`) trims whitespace in the adjacent text block:

| Marker | Mode | Effect |
|---|---|---|
| `{{-` | greedy | removes all whitespace, including newlines, before the block |
| `-}}` | greedy | removes all whitespace, including newlines, after the block |
| `{{~` | non-greedy | removes the whitespace before the block on the same line (stops at a newline, which is kept) |
| `~}}` | non-greedy | removes the whitespace after the block up to and including the first newline |

Example: `a {{- " b " -}} c` renders `a b c`; `"x\n  {{~ 'y' ~}}\nz"`
renders `x\nyz`.

### 2.3 Auto-indentation

When a `{{` is preceded on its line only by whitespace, that whitespace is
recorded as the block's indentation and every line written by the block
(including the output of `include`) after a newline is prefixed with it.
`"A\n  {{ 'x\ny\n' }}B"` renders `A\n  x\n  y\nB`. Controlled by
`Options::auto_indent` and `Options::indent_on_empty_lines` (both default
`true`); see [runtime-semantics.md](runtime-semantics.md#output).

### 2.4 Statements separators and comments

In a code block, statements are separated by a newline or `;`. Whitespace is
otherwise insignificant, except that it distinguishes an indexer `a[0]` from
an array argument `a [0]`, and an explicit call `f(x)` from an implicit call
with a parenthesized argument `f (x)`.

- `# text` is a comment up to the end of the line or the end of the code
  block.
- `## text ##` is a multi-line comment; it also ends at the end of the code
  block.

### 2.5 Identifiers and variables

- A global/property variable starts with a letter or `_`, followed by
  letters, digits or `_` (Unicode letters and digits are accepted).
- A local variable is the same prefixed with `$` (`$name`).
- `$` alone is the argument array of the current function or include.
- `$0`, `$1`, ..., `$n` is shorthand for `$[0]`, `$[1]`, ..., `$[n]`.
- `$$` is the block passed to the current function by `wrap`.
- Keywords recognized at statement start: `if`, `else`, `end`, `case`,
  `when`, `for`, `in`, `tablerow`, `while`, `break`, `continue`, `capture`,
  `readonly`, `import`, `with`, `wrap`, `func`, `ret`. In expressions:
  `null`, `true`, `false`, `do`, `this`.

### 2.6 Literals

**Integers.** Decimal digits with optional `_` separators (`1_000`). An
integer may carry an exponent (`1e3` is the integer `1000`); the exponent is
at most 4096, and a negative exponent must divide the mantissa exactly
(`1e-3` is a parse error: `Unable to parse the integer 1e-3`). Values that fit
in 64 bits are `int`/`long`; larger values are big integers.

**Hexadecimal.** `0x1F`, `0x1f_ff`, with an optional `u`/`U` (unsigned)
suffix. Without `u`, a value of at most 32 bits is read as a two's-complement
32-bit integer (`0x80000000` is `-2147483648`), and a value of at most 64 bits
as a two's-complement 64-bit integer (`0xFFFFFFFFFFFFFFFF` is `-1`); longer
literals are two's-complement big integers. With `u` the value is unsigned
(`0xFFu` is `255`).

**Binary.** `0b101`, with the same signedness rules and `u` suffix. A binary
literal may have a fractional part (`0b1.1` is `1.5`) with an optional `f`
(float) or `d` (double) suffix.

**Floating point.** `1.5`, `1.0e3`, `1.5e-3`, with an optional suffix: `f`/`F`
(32-bit `float`), `d`/`D` (64-bit `double`, the default) or `m`/`M`
(`decimal`, keeping its scale: `1.50m` prints `1.50`). A suffix also turns an
integer into a floating literal (`1f`, `1d`, `2m`). A `.` followed by another
`.` is a range operator, so `1..3` is a range.

**Strings.**

- `"..."` and `'...'` support the escapes `\0 \' \" \\ \b \f \n \r \t \v`,
  `\uXXXX`, `\xXX`, and a backslash followed by a newline (line
  continuation). Any other escape is an error.
- `` `...` `` (verbatim) has no escapes; a doubled backtick ` `` ` stands for
  one backtick.
- `$"..."` and `$'...'` are interpolated: `{expr}` inserts the value of an
  expression, and `\{` is a literal brace. `$"x{1 + 2}y"` is `x3y`.

**Others.** `true`, `false`, `null`; array literals `[1, "a", x]`; object
literals `{a: 1, "b c": 2}` (keys are identifiers or strings).

## 3. Grammar

The grammar below is EBNF-ish: it captures structure, not every error path.
`EOS` is a newline, `;`, or the end of the code block.

```ebnf
page          = { text | escape_block | code_block } ;
code_block    = "{{" ["-"|"~"] { statement } ["-"|"~"] "}}" ;

statement     = if_stmt | case_stmt | for_stmt | tablerow_stmt | while_stmt
              | capture_stmt | with_stmt | wrap_stmt | func_stmt
              | "break" EOS | "continue" EOS | "ret" [ expression ] EOS
              | "readonly" variable EOS | "import" expression EOS
              | expression EOS ;

block         = { statement | text | escape_block | code_block } ;

if_stmt       = "if" expression EOS block
                { "else" "if" expression EOS block }
                [ "else" EOS block ] "end" ;
case_stmt     = "case" expression EOS
                { "when" when_values EOS block }
                [ "else" EOS block ] "end" ;
when_values   = expression { ("," | "||") expression } ;
for_stmt      = "for" target "in" expression { for_option } EOS block
                [ "else" EOS block ] "end" ;
for_option    = "offset" ":" expression | "limit" ":" expression | "reversed" ;
tablerow_stmt = "tablerow" target "in" expression { for_option | "cols" ":" expression }
                EOS block "end" ;
while_stmt    = "while" expression EOS block "end" ;
capture_stmt  = "capture" target EOS block "end" ;
with_stmt     = "with" expression EOS block "end" ;
wrap_stmt     = "wrap" expression EOS block "end" ;
func_stmt     = "func" variable [ "(" params ")" ] EOS block "end" ;
params        = [ param { "," param } ] ;
param         = name [ "=" literal ] | name "..." ;

expression    = assignment | conditional ;
assignment    = target assign_op expression ;          (* top level only *)
assign_op     = "=" | "+=" | "-=" | "*=" | "/=" | "//=" | "%=" ;
inline_func   = name "(" [ name { "," name } ] ")" "=" expression ;   (* top level only *)
conditional   = pipe [ "?" expression ":" expression ] ;
pipe          = binary { ("|" | "|>") call_or_path } ;
binary        = unary { binary_op unary } ;           (* precedence climbing, section 4 *)
unary         = ("!" | "-" | "+" | "@" | "^") unary
              | ("++" | "--") target | postfix ;
postfix       = primary { "." name | "?." name | "[" expression "]" | "(" args ")"
                          | "++" | "--" | ".empty?" }
                [ implicit_args ] ;
implicit_args = argument { argument } ;                (* f a b, f a key: v *)
argument      = unary | name ":" basic_expression | name ;  (* bare name in for options *)
primary       = literal | variable | "this" | "(" expression ")"
              | array_literal | object_literal | interpolated_string
              | "do" [ "(" params ")" ] EOS block "end" ;
target        = variable { "." name | "[" expression "]" } ;
```

Notes on the grammar:

- `if`, `while` and `case` conditions do not allow assignments.
- `else if` is two keywords; there is no `elsif`.
- A `for` loop accepts an `else` block, executed when the iterated
  collection is empty (it is not executed when the expression is `null`,
  which iterates nothing). Options may be written in any order and are
  applied as: `offset`, then `reversed`, then `limit` (`for x in [1,2,3,4,5]
  offset:1 limit:2 reversed` yields `5 4`).
- Assignment and inline function declarations (`f(x) = x * x`) are only
  allowed as a top-level expression statement.
- A default parameter value must be a literal; a variadic parameter
  (`c...`) must be last and cannot be followed by optional parameters.
- `include` and `include_join` are functions, not statements (section 7.6).

## 4. Operators and precedence

Binary operators, from lowest to highest precedence (values from
`BinaryOp::precedence` in `crates/scribra-syntax/src/ast.rs`, identical to
`GetDefaultBinaryOperatorPrecedence` in the reference
`Parser.Expressions.cs`). All binary operators are left-associative.

| Precedence | Operators | Meaning |
|---:|---|---|
| 20 | `??` `?!` | `a ?? b`: `b` if `a` is null, else `a`. `a ?! b`: `b` if `a` is not null, else `a` (null). |
| 30 | `\|\|` | logical or (short-circuit, result is a boolean) |
| 40 | `&&` | logical and (short-circuit, result is a boolean) |
| 50 | `\|` | bitwise or / list union - **Scientific only** (in Default `\|` is the pipe) |
| 60 | `&` | bitwise and / list intersection - **Scientific only** |
| 70 | `==` `!=` | equality |
| 80 | `<` `<=` `>` `>=` | comparison |
| 100 | `+` `-` | addition, concatenation, subtraction |
| 110 | `*` `/` `//` `%` `<<` `>>` | multiplication, division, integer division, modulus, shifts / list append-prepend |
| 120 | `^` | power - **Scientific only** (in Default `^` is the argument-expansion prefix) |
| 130 | `..` `..<` | inclusive and exclusive integer ranges |

Unary operators bind tighter than every binary operator (operand parsed at
precedence 200): `!` (not), `-` (negate), `+` (plus), `@` (function alias:
take the function value without calling it) and `^` (expand an array into
call arguments; `^^` in Scientific mode). Prefix `++`/`--` parse their
operand at precedence 210; postfix `++`/`--`, member access (`.`, `?.`),
indexers and explicit calls bind tightest.

Consequences: `1 + 2 * 3` is `7`; `2 * 1..3` is `2 * (1..3)`; `-1..3` is
`(-1)..3`; `!true == false` is `(!true) == false`; `true || false && false` is
`true`.

The conditional operator `cond ? a : b` is parsed only at the top of an
expression (it is not an operand of a binary operator).

The pipe has the lowest binding of all: `a + b | f` pipes `a + b`.

## 5. Calls, pipes and paths

### 5.1 Implicit calls

A variable path that evaluates to a function is called automatically:

- `f` alone calls `f` with no arguments (prefix `@` prevents the call:
  `g = @string.upcase`).
- `f a b c` calls `f` with three arguments (whitespace-separated).
- `f(a, b)` is an explicit call; the `(` must follow the name with no
  whitespace (`f (a)` is an implicit call whose argument is `(a)`).
- Named arguments: `f a key: value` or `f(a, key: value)`. A named argument
  without a value (only allowed where the parser accepts it, such as `for`
  options) means `true`.
- `^list` expands an array, range or string into separate arguments:
  `v ^[1, 2]` is `v 1 2`.

Calling a value that is not a function is an error (`Invalid target function
`...``); calling `null` is an error unless `Options::relaxed_function_access`.

### 5.2 Pipes

`x | f a b` calls `f x a b`: the piped value is the first argument. `|>` is
an alias of `|`. Pipes chain left to right (`"hello" | string.upcase |
string.size` is `5`) and may continue on the next line after the operator.
In Default mode a bare variable path on the right of a pipe is turned into a
call.

### 5.3 Member and index access

- `a.b` reads member `b`; `a?.b` returns `null` when `a` is null instead of
  failing.
- `a[i]` indexes arrays, ranges and strings by integer (negative indices
  count from the end) and objects by string key (`a["b c"]`). An indexer must
  follow a variable path, a literal or a call with no whitespace before `[`.
- Strings, arrays and ranges have a `size` member; `x.empty?` tests
  emptiness (`[].empty?` is `true`).
- Date values expose `year`, `month`, `day`, `hour`, `minute`, `second`,
  `millisecond`, `day_of_year`, `day_of_week`, `date`, `time_of_day`,
  `ticks`, ...; time spans expose `days`, `hours`, ..., `total_days`,
  `total_hours`, ..., `ticks` (`d.year`, `ts.total_days`).

What happens on a missing member, an out-of-range index or a null target is
governed by the relaxed-access options; see
[runtime-semantics.md](runtime-semantics.md#member-and-index-access).

### 5.4 Ranges

`a..b` is the inclusive integer range from `a` to `b`; `a..<b` excludes `b`.
Ranges count down when `a > b` (`5..1` is `5 4 3 2 1`). Ranges are lazy
values; their size is checked against `Limits::loop_limit` when they are
created.

## 6. Values, truthiness and special variables

- **Truthiness:** `null`, `empty` (and its alias `blank`) and `false` are
  falsy. Everything else is truthy, including `0`, `""` and `[]`.
- **`this`** is the current global object: the render's root object, or the
  object of the innermost `with` block. `this.a = 6` is the same as `a = 6`.
- **`empty`** / **`blank`** is a special object equal to any empty value:
  `[] == empty` is `true`. Note that when the other side is a string the
  comparison is textual (see [runtime-semantics.md](runtime-semantics.md)).
- **`$`, `$0..$n`** are the arguments of the current function or include.
- **`$$`** is the block passed by `wrap`.
- **Loop variables** (section 7.3).

## 7. Statements

### 7.1 Expression statements

The value of an expression statement is written to the output unless it is an
assignment or `null`. In a code block, `x = 5` outputs nothing and `x + 1`
outputs `6`.

### 7.2 Conditionals

```scriban
{{ if user.admin }}admin{{ else if user.name }}{{ user.name }}{{ else }}guest{{ end }}

{{ case code
   when 1, 2; "low"
   when 3 || 4; "mid"
   else; "high"
   end }}
```

`when` compares the `case` value with each listed value using `==`.

### 7.3 Loops

```scriban
{{ for item in items offset:1 limit:10 reversed }}...{{ else }}no items{{ end }}
{{ while cond }}...{{ end }}
{{ tablerow item in items cols:3 }}{{ item }}{{ end }}
```

- `for` iterates arrays, ranges, strings (one-character strings), objects
  (objects `{key, value}` per member) and `empty`; `null` iterates nothing;
  other values are an error (`Unexpected type ... for iterator`).
- `tablerow` emits `<tr class="rowN">` / `<td class="colN">` markup, closing
  each row with the configured newline (`Options::newline`).
- Loop variables, validated at parse time:

| Variable | `for` | `tablerow` | `while` |
|---|:-:|:-:|:-:|
| `index`, `first`, `even`, `odd` | yes | yes | yes |
| `last`, `rindex`, `length`, `changed` | yes | yes | no (`The loop variable <while.last> is invalid`) |
| `col` | no | yes | no |

  `for.changed` is `true` when the current value differs from the previous
  one. Any other name is a parse error (`The loop variable <for.x> is not
  supported`).
- `break` and `continue` are only valid inside loops (otherwise `The <break>
  statement can only be used inside for/while loops`, unless
  `Options::break_continue_as_return_outside_loop`).

### 7.4 `capture`, `readonly`, `import`, `with`

- `capture x ... end` assigns the output of the block to `x` as a string.
- `readonly x` makes `x` read-only; a later `x = 2` fails with `Cannot set
  the readonly variable `x``.
- `import obj` copies the members of an object into the current global
  object (`import {z: 9}; z` is `9`); `null` is ignored; other values fail.
- `with obj ... end` makes `obj` the current global object for the block:
  plain assignments inside it create or update members of `obj`. The target
  must be an object.

### 7.5 Functions

```scriban
{{ func greet; ret "Hello " + $0; end }}                  # positional, via $ / $0..$n
{{ func add(a, b = 1, rest...); ret a + b; end }}        # parametric
{{ square(x) = x * x }}                                  # inline (top level only)
{{ twice = do; ret $0 * 2; end }}                        # anonymous
{{ f = @string.upcase; f "a" }}                          # function pointer
{{ func w; $$; $$; end }}{{ wrap w }}X{{ end }}          # wrap: outputs XX
```

- A function without a parameter list accepts any number of arguments,
  available as `$` and `$0..$n`.
- A parametric function binds arguments by position or name
  (`add(1, b: 7)`); missing required arguments fail with `Invalid number of
  arguments`; a variadic parameter receives the remaining arguments as an
  array; on a variadic function, unknown named arguments become members of
  `$`.
- `ret expr` returns a value from the function (or ends the page). A range
  returned with `ret` is materialized into an array.
- Named functions (`func f`) hide the caller's function-local variables;
  anonymous `do` functions see them.

### 7.6 `include` and `include_join`

`include name arg1 ... argN` renders another template through the engine's
`TemplateLoader` and returns its output as a string. Inside the included
template `$0` is the template name and `$1..$n` are the arguments; named
arguments (`include 'p' x: 5`) become local variables (`$x`). The included
template shares the includer's global variables. `include_join names
separator [prefix] [suffix]` includes several templates; a separator, prefix
or suffix of the form `tpl:name` is itself rendered from a template.
Semantics, caching and limits are in
[runtime-semantics.md](runtime-semantics.md#include).

## 8. Scopes

- **Global/property variables** are looked up in the parameter scopes of the
  enclosing user functions (stopping at the first named function), then in
  the stack of global objects from innermost to outermost: `with` targets,
  the render's root object (initialized from the model), the engine globals,
  and finally the builtins. A plain assignment writes to the innermost
  global object (or to a function parameter scope that already holds the
  name); it never updates an outer object, so assigning a name shadows an
  engine global or builtin for the rest of the render.
- **Local variables** (`$name`) live in a separate scope created for each
  function call, include and `with` block (and one for the page itself), so
  `$x` and `x` can coexist and a `$x` assigned inside a function is not
  visible after the call returns.
- **Loop variables** (`for`, `while`, `tablerow` and the loop target) live
  in a per-loop store that disappears when the loop ends.
- `Options::strict_variables` (or `EngineBuilder::strict_variables(true)`)
  makes reading an unknown variable an error (`The variable or function `y`
  was not found`); otherwise it reads `null`.

## 9. Scientific mode

Enabled with `EngineBuilder::language(Language::Scientific)`; it changes the
parser only:

| Construct | Default | Scientific |
|---|---|---|
| `^` | prefix: expand arguments | binary power (precedence 120) |
| `^^` | - | prefix: expand arguments |
| `\|` | pipe | binary or / list union (precedence 50) |
| `&` | - | binary and / list intersection (precedence 60) |
| `\|>` | pipe | pipe |
| juxtaposition `2x` | implicit call | implicit multiplication (precedence of `*`) |
| `tablerow` | statement | not a keyword |

Example: in Scientific mode `{{ 2 ^ 10 }}` is `1024`, `{{ x = 3; 2x }}` is
`6`, `{{ 6 & 3 }}` is `2` and `{{ 6 | 3 }}` is `7`. In Default mode
`{{ 2 ^ 10 }}` is a runtime error (`Invalid target function `2` (int)`),
because it is an implicit call of `2` with the argument `^10`.

## 10. Errors

Syntax errors are collected (the parser does not stop at the first one,
except for fatal nesting errors) and reported together as an
`ErrorKind::Parse` error whose `diagnostics()` hold every message with its
location, formatted like the reference engine:
`<input>(1,4) : error : Unable to parse the integer 1e-3`. Lines and columns
are one-based; columns count UTF-16 code units.
