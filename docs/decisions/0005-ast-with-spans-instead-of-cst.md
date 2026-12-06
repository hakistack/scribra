# 0005. AST with spans instead of a concrete syntax tree

- Status: Accepted
- Date: 2026-12-06

## Context

The interpreter needs a compact tree to execute. Tooling needs exact
source text for code actions, formatting and highlighting. Diagnostics need
the reference engine's printed form of an expression. For example,
``Invalid target function `x.y` `` prints the node without trivia.
Scriban's AST keeps trivia, and its own printer serves both purposes.

## Decision

`scribra-syntax::ast` is a plain abstract syntax tree of enums and structs:

- `Page { source: SourceFile, body: Block }`;
- `Block { stmts, span }`;
- `Stmt { kind: StmtKind, span }`;
- `Expr { kind: ExprKind, span }`.

Template text is kept as `StmtKind::Raw { text: Span, escape }`. Function
declarations and `wrap` bodies are `Arc`-shared, so function values can
reference them without copying the tree (ADR 0006). The AST does **not**
store whitespace or comments inside code blocks. It is not a CST.

Three facilities sit on top of it:

- **Lossless source text.** `printer::source_text(&SourceFile, Span)`
  slices the original text. Every node keeps its span and the `Page` keeps
  its `SourceFile`, so the exact source of any node, or of the whole
  template, is always recoverable.
- **Canonical form for diagnostics.** `printer::expr_to_string` and
  `literal_to_string` print the reference engine's trivia-free form.
  Tokens are written without spaces, except around `-` (where `a-b` would
  be an identifier) and between implicit-call arguments.
  `printer::expr_type_name` gives the syntax type name used in messages
  (`binary expression`, `member expression`, ...). The interpreter uses
  these for runtime error text.
- **Traversal and analysis.** `visit::Visitor` has a default-recursing
  method per node category (`visit_block`, `visit_stmt`, `visit_expr`,
  `visit_function`) backed by `walk_*` functions. `visit::analyze(&Block)`
  returns an `Analysis` with:
  - `variables` and `assigned`;
  - `member_paths`;
  - `functions` called and `declared_functions`;
  - literal `includes`.

  The facade exposes it as `Template::analyze()`, and `Template::page()`
  gives read-only access to the tree.

## Consequences

Positive:
- Nodes are small, and evaluation never skips trivia.
- Source fidelity costs nothing at parse time: no trivia tokens are kept.
- Error messages that quote expressions match Scriban without keeping
  trivia.
- Hosts can inspect what a template uses (variables, includes) before
  rendering it.

Negative:
- There is no editable tree. A formatter or refactoring tool would need to
  re-lex or splice spans. A lossless CST is left for a future tooling crate.
- `source_text` only round-trips text that the spans cover. Rebuilding a
  template from statement spans alone loses the `{{ }}` delimiters between
  statements; they must be recovered from the gaps. The integration test
  `statement_spans_round_trip_the_source` is only a smoke check, not a
  full round-trip property test.
- `expr_to_string` is a second printer that must track every new node kind.

## Alternatives considered

- **Lossless CST (rowan-style green/red trees) as the only tree.** Best for
  an IDE, but slower to evaluate and more complex. An executable AST could
  be lowered from it later if an LSP is built.
- **Keeping trivia in AST nodes like Scriban.** Larger nodes for every user,
  for a benefit only tools need.

## Compatibility impact

No intentional divergence. `expr_to_string` reproduces the reference
printing used in error messages. The error-message fixtures and the
differential cases check it, since they compare error text byte for byte.
Scriban's `600-ast` fixtures test its .NET AST visualizer output, which has
no Scribra counterpart, so those 2 fixtures are not run.
