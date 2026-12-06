# 0003. Hand-written, mode-based lexer

- Status: Accepted
- Date: 2026-12-06

## Context

Scriban's token rules decide rendered output byte for byte. The rules
include whitespace-trimming markers on delimiters, escape blocks
`{%{ ... }%}` with any number of `%`, interpolated strings `$"a {x} b"`
that re-enter code inside a string, and number forms such as `1..3` (a
range, not a float), `0x1F`, `0b101`, `1.5f` and `2m`. The lexer must
behave the same way between text and code, and it must accept arbitrary,
possibly hostile input without panicking.

## Decision

`scribra-syntax::lexer` is a hand-written, streaming lexer (`Lexer`, plus the
`tokenize` helper). It follows the reference implementation's algorithm.

- **Block types.** The internal `BlockType` is one of the following:
  - `Raw`: template text outside `{{ ... }}`.
  - `Code`: inside a code block, or the whole input when `ScriptMode::ScriptOnly`.
  - `Escape`: inside `{%{ ... }%}`. The lexer counts the `%` characters
    (`escape_raw_char_count`) so the matching exit is found.

  Interpolated strings are not a separate block type. While in `Code`, the
  lexer keeps a stack of open string delimiters (`opening_string_chars`) and
  a brace counter. It emits `BeginInterpolatedString`,
  `OpenInterpolatedBrace`, `CloseInterpolatedBrace`,
  `ContinuationInterpolatedString` and `EndingInterpolatedString` tokens.
- **Trimming markers.** `-` (`STRIP_FULL`) produces `WhitespaceFull` tokens
  and is greedy: it trims all whitespace, newlines included, before `{{-` and
  after `-}}`. `~` (`STRIP_RESTRICTED`) produces `Whitespace` tokens and is
  non-greedy:
  - Before `{{~`, it trims only the spaces on the same line and keeps the
    preceding newline.
  - After `~}}`, it trims spaces up to and including the first newline
    (`consume_whitespace(stop_at_newline, keep_newline)`).

  Trimmed whitespace is emitted as tokens, not dropped, so no source text is
  lost.
- **Tokens borrow nothing.** A `Token` is a `TokenKind` plus a byte `Span`.
  Text is sliced from the source only when needed, so the lexer does not
  allocate a string per token. A `VecDeque` of pending tokens handles places
  where one scan produces several tokens (for example text followed by a
  whitespace token).
- **Never panics.** Malformed input produces `TokenKind::Invalid` tokens and
  `LexError { offset, span, message }`. The messages are compatible with the
  reference engine. After the end of input the lexer keeps returning `Eof`.
  The parser turns lexer errors into `Diagnostic`s with code `SBR0001`
  (`codes::LEXER`), placed after the parser diagnostics.
- `Language::Scientific` and `ScriptMode` are passed in through
  `LexerOptions`.

## Consequences

Positive:
- Whitespace behavior matches Scriban exactly. Unit tests in `lexer.rs`
  cover it (`greedy_trim`, `restricted_trim_keeps_previous_newline`), and so
  do the upstream fixtures.
- No per-token allocation, and one forward pass with small lookahead
  (`peek`).
- Property tests (`crates/scribra-syntax/tests/no_panic.rs`, using
  `proptest` over fragments such as `{{-`, `~}}`, `{%{`, `$"`) and
  `never_panics_on_garbage` check that the lexer terminates without
  panicking.

Negative:
- The lexer is about 1,100 lines of stateful code that mirrors the
  reference engine. Its correctness depends on fixtures, not on a grammar.
- `peek(n)` re-decodes UTF-8 from the current position. That is acceptable
  for small lookaheads but would not suit long ones.

## Alternatives considered

- **Lexer generator (`logos`) or regex-based tokenizer.** These handle
  context-free tokens well, but the trimming rules, nested interpolation and
  counted escape delimiters need hand-managed state anyway, and exact error
  wording and spans would be hard to reproduce.
- **Parser combinators (`nom`, `winnow`) without a separate lexer.** These
  make byte-exact error locations and messages harder to control, and the
  parser needs a token stream with lookahead.

## Compatibility impact

No intentional divergence. Token boundaries, trimming and lexer error
messages follow Scriban 7.6.1. The upstream fixtures in
`tests/compatibility/upstream` and the differential cases verify them
(ADR 0015).
