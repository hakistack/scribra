//! Abstract syntax tree.
//!
//! The tree is made of plain enums and structs with byte [`Span`]s. Function
//! declarations and `wrap` bodies are reference counted (`Arc`) because the
//! runtime stores them inside function values without copying the tree.
//!
//! The executable AST is not a lossless concrete syntax tree: whitespace and
//! comments inside code blocks are not stored. Exact source text is always
//! recoverable through spans (see [`crate::printer`]).

use std::sync::Arc;

use num_bigint::BigInt;
use rust_decimal::Decimal;

use crate::span::{SourceFile, Span};

/// A parsed template, script or expression.
#[derive(Clone, Debug)]
pub struct Page {
    /// The source document.
    pub source: SourceFile,
    /// Top-level statements.
    pub body: Block,
}

/// A sequence of statements.
#[derive(Clone, Debug, Default)]
pub struct Block {
    /// Statements in order.
    pub stmts: Vec<Stmt>,
    /// Span covering the block.
    pub span: Span,
}

impl Drop for Block {
    /// Nested blocks must not overflow a small thread stack (ADR 0014).
    fn drop(&mut self) {
        if !self.stmts.is_empty() {
            crate::stack::grow_to_drop(|| self.stmts.clear());
        }
    }
}

/// A statement.
#[derive(Clone, Debug)]
pub struct Stmt {
    /// Statement kind.
    pub kind: StmtKind,
    /// Source span.
    pub span: Span,
}

/// Whitespace handling requested by a `{{`/`}}` marker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WhitespaceMode {
    /// No marker.
    #[default]
    None,
    /// `-`: trims all whitespace including newlines.
    Greedy,
    /// `~`: trims spaces and tabs, and one newline after an exit marker.
    NonGreedy,
}

/// A code or escape block delimiter (`{{`, `}}`, `{%{`, `}%}`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EscapeMarker {
    /// `true` for `{{`/`{%{`, `false` for `}}`/`}%}`.
    pub entering: bool,
    /// Whitespace marker.
    pub whitespace: WhitespaceMode,
    /// Number of `%` characters for escape blocks, `0` for code blocks.
    pub escape_count: u32,
    /// Indentation preceding a code-enter marker, used for auto-indent.
    pub indent: Option<Arc<str>>,
}

/// Statement kinds.
#[derive(Clone, Debug)]
pub enum StmtKind {
    /// Template text (or escaped text when `escape` is set).
    Raw {
        /// Span of the text to output.
        text: Span,
        /// `true` for text inside `{%{ ... }%}`.
        escape: bool,
    },
    /// A delimiter marker; evaluation is a no-op.
    Escape(EscapeMarker),
    /// An expression whose value is written to the output (unless it is an
    /// assignment).
    Expr(Expr),
    /// `if` / `else if`.
    If(Box<IfStmt>),
    /// `else`.
    Else(Box<ElseStmt>),
    /// `case`.
    Case(Box<CaseStmt>),
    /// `when`.
    When(Box<WhenStmt>),
    /// `for` / `tablerow`.
    For(Box<ForStmt>),
    /// `while`.
    While(Box<WhileStmt>),
    /// `capture <target> ... end`.
    Capture(Box<CaptureStmt>),
    /// `with <object> ... end`.
    With(Box<WithStmt>),
    /// `wrap <function call> ... end`.
    Wrap(Box<WrapStmt>),
    /// `import <expression>`.
    Import(Expr),
    /// `readonly <variable>`.
    ReadOnly(Variable),
    /// `ret <expression>?`.
    Return(Option<Expr>),
    /// `break`.
    Break,
    /// `continue`.
    Continue,
    /// `func name ... end` or an inline declaration `name(x) = expr`.
    Function(Arc<FunctionDecl>),
    /// `end` (kept for source fidelity; evaluation is a no-op).
    End,
    /// Empty statement.
    Nop,
}

/// `if` statement (also used for `else if`).
#[derive(Clone, Debug)]
pub struct IfStmt {
    /// Condition.
    pub condition: Option<Expr>,
    /// Then branch.
    pub then: Block,
    /// Else branch: an [`StmtKind::If`] (else if) or [`StmtKind::Else`].
    pub else_branch: Option<Box<Stmt>>,
    /// `true` when this is an `else if`.
    pub is_else_if: bool,
}

/// `else` statement.
#[derive(Clone, Debug)]
pub struct ElseStmt {
    /// Body.
    pub body: Block,
}

/// `case` statement.
#[derive(Clone, Debug)]
pub struct CaseStmt {
    /// Value being matched.
    pub value: Option<Expr>,
    /// Body containing the first `when`.
    pub body: Block,
}

/// `when` statement.
#[derive(Clone, Debug)]
pub struct WhenStmt {
    /// Candidate values.
    pub values: Vec<Expr>,
    /// Body.
    pub body: Block,
    /// Next `when` or `else`.
    pub next: Option<Box<Stmt>>,
}

/// Loop flavour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForKind {
    /// `for`.
    For,
    /// `tablerow` (HTML table rows).
    TableRow,
}

/// `for`/`tablerow` statement.
#[derive(Clone, Debug)]
pub struct ForStmt {
    /// Loop flavour.
    pub kind: ForKind,
    /// Loop variable (a variable path).
    pub variable: Option<Expr>,
    /// Iterated expression.
    pub iterator: Option<Expr>,
    /// Loop options (`offset:`, `limit:`, `reversed`, `cols:`).
    pub options: Vec<NamedArgument>,
    /// Body.
    pub body: Block,
    /// `else` body executed when the loop does not iterate.
    pub else_body: Option<Block>,
}

/// `while` statement.
#[derive(Clone, Debug)]
pub struct WhileStmt {
    /// Condition.
    pub condition: Option<Expr>,
    /// Body.
    pub body: Block,
}

/// `capture` statement.
#[derive(Clone, Debug)]
pub struct CaptureStmt {
    /// Target receiving the captured output.
    pub target: Option<Expr>,
    /// Body.
    pub body: Block,
}

/// `with` statement.
#[derive(Clone, Debug)]
pub struct WithStmt {
    /// Object pushed as the global scope.
    pub target: Option<Expr>,
    /// Body.
    pub body: Block,
}

/// `wrap` statement.
#[derive(Clone, Debug)]
pub struct WrapStmt {
    /// Function (call) receiving the block.
    pub target: Option<Expr>,
    /// Block exposed to the function as `$$`.
    pub body: Arc<Block>,
}

/// How a function receives arguments beyond its declared parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VarParamKind {
    /// Fixed parameters only.
    None,
    /// All arguments are exposed through `$` (`func name ... end` without a
    /// parameter list).
    Direct,
    /// The last parameter collects remaining arguments (`x...`).
    LastParameter,
}

/// A function parameter.
#[derive(Clone, Debug)]
pub struct Param {
    /// Parameter name.
    pub name: Variable,
    /// Default value for optional parameters.
    pub default: Option<Literal>,
    /// `true` for a variadic parameter (`x...`).
    pub variadic: bool,
    /// Source span.
    pub span: Span,
}

/// Body of a function.
#[derive(Clone, Debug)]
pub enum FunctionBody {
    /// A statement block (`func ... end`, `do ... end`).
    Block(Block),
    /// A single expression (`name(x) = expr`); its value is returned.
    Expr(Box<Stmt>),
}

/// A function declaration (named or anonymous).
#[derive(Clone, Debug)]
pub struct FunctionDecl {
    /// Name, `None` for anonymous `do` functions.
    pub name: Option<Variable>,
    /// Declared parameters, `None` when declared without parentheses.
    pub params: Option<Vec<Param>>,
    /// Body.
    pub body: FunctionBody,
    /// Number of required parameters.
    pub required_params: usize,
    /// Variadic behaviour.
    pub var_params: VarParamKind,
    /// `true` when the body returns a value (`ret` or expression body).
    pub has_return: bool,
    /// The source document declaring the function.
    pub source: SourceFile,
    /// Source span.
    pub span: Span,
}

impl Drop for FunctionDecl {
    /// An expression body is not a [`Block`], which guards its own drop,
    /// and a function value can outlive the page that declares it.
    fn drop(&mut self) {
        if matches!(self.body, FunctionBody::Expr(_)) {
            crate::stack::grow_to_drop(|| self.body = FunctionBody::Block(Block::default()));
        }
    }
}

impl FunctionDecl {
    /// `true` for `do ... end` functions.
    pub fn is_anonymous(&self) -> bool {
        self.name.is_none()
    }

    /// Number of declared parameters.
    pub fn param_count(&self) -> usize {
        self.params.as_ref().map_or(0, Vec::len)
    }
}

/// An expression.
#[derive(Clone, Debug)]
pub struct Expr {
    /// Expression kind.
    pub kind: ExprKind,
    /// Source span.
    pub span: Span,
}

impl Expr {
    /// Creates an expression.
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }

    /// `true` for expressions that can be assigned to (variables, members,
    /// indexers).
    pub fn is_variable_path(&self) -> bool {
        matches!(
            self.kind,
            ExprKind::Variable(_)
                | ExprKind::Member(_)
                | ExprKind::Index(_)
                | ExprKind::This
                | ExprKind::Nested(_)
                | ExprKind::IsEmpty(_)
        )
    }

    /// The first variable name of a path (`a` for `a.b[0]`).
    pub fn first_path(&self) -> Option<&Variable> {
        match &self.kind {
            ExprKind::Variable(v) => Some(v),
            ExprKind::Member(m) => m.target.first_path(),
            ExprKind::Index(i) => i.target.first_path(),
            _ => None,
        }
    }
}

/// Scope of a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VariableScope {
    /// `name`: resolved through the function, global and builtin scopes.
    Global,
    /// `$name`: local to the current function or include.
    Local,
}

/// A variable reference.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Variable {
    /// Name without the `$` prefix.
    pub name: Arc<str>,
    /// Scope.
    pub scope: VariableScope,
    /// Source span.
    pub span: Span,
}

impl Variable {
    /// Creates a variable.
    pub fn new(name: impl Into<Arc<str>>, scope: VariableScope, span: Span) -> Self {
        Self { name: name.into(), scope, span }
    }

    /// `$`: the arguments array of the current function.
    pub fn is_arguments(&self) -> bool {
        self.scope == VariableScope::Local && self.name.is_empty()
    }

    /// `$$`: the block delegate of a `wrap` statement.
    pub fn is_block_delegate(&self) -> bool {
        self.scope == VariableScope::Local && &*self.name == "$"
    }

    /// Name as written in source (`name` or `$name`).
    pub fn display_name(&self) -> String {
        match self.scope {
            VariableScope::Global => self.name.to_string(),
            VariableScope::Local => format!("${}", self.name),
        }
    }
}

/// String literal quoting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuoteKind {
    /// `"..."`.
    Double,
    /// `'...'`.
    Single,
    /// `` `...` ``.
    Verbatim,
}

/// Largest magnitude of an integer literal or result, in bits: a 64-bit
/// integer shifted by the largest supported amount (65 536).
pub const MAX_INTEGER_BITS: u64 = 64 * 1024 + 64;

/// A literal value.
#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    /// `null`.
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// An integer fitting in `i64`.
    Int(i64),
    /// A larger integer.
    BigInt(Arc<BigInt>),
    /// A double-precision float.
    Float(f64),
    /// A single-precision float (`1.5f`).
    Float32(f32),
    /// A decimal (`1.5m`).
    Decimal(Decimal),
    /// A string.
    String(Arc<str>, QuoteKind),
}

/// Binary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    DivideRound,
    Modulus,
    Power,
    ShiftLeft,
    ShiftRight,
    BinaryAnd,
    BinaryOr,
    And,
    Or,
    CompareEqual,
    CompareNotEqual,
    CompareLess,
    CompareLessOrEqual,
    CompareGreater,
    CompareGreaterOrEqual,
    EmptyCoalescing,
    NotEmptyCoalescing,
    RangeInclude,
    RangeExclude,
}

impl BinaryOp {
    /// Source text of the operator.
    pub fn as_str(self) -> &'static str {
        use BinaryOp::*;
        match self {
            Add => "+",
            Subtract => "-",
            Multiply => "*",
            Divide => "/",
            DivideRound => "//",
            Modulus => "%",
            Power => "^",
            ShiftLeft => "<<",
            ShiftRight => ">>",
            BinaryAnd => "&",
            BinaryOr => "|",
            And => "&&",
            Or => "||",
            CompareEqual => "==",
            CompareNotEqual => "!=",
            CompareLess => "<",
            CompareLessOrEqual => "<=",
            CompareGreater => ">",
            CompareGreaterOrEqual => ">=",
            EmptyCoalescing => "??",
            NotEmptyCoalescing => "?!",
            RangeInclude => "..",
            RangeExclude => "..<",
        }
    }

    /// Binding power used by the Pratt parser.
    pub fn precedence(self) -> u32 {
        use BinaryOp::*;
        match self {
            EmptyCoalescing | NotEmptyCoalescing => 20,
            Or => 30,
            And => 40,
            BinaryOr => 50,
            BinaryAnd => 60,
            CompareEqual | CompareNotEqual => 70,
            CompareLess | CompareLessOrEqual | CompareGreater | CompareGreaterOrEqual => 80,
            Add | Subtract => 100,
            Multiply | Divide | DivideRound | Modulus | ShiftLeft | ShiftRight => 110,
            Power => 120,
            RangeInclude | RangeExclude => 130,
        }
    }
}

/// Unary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// `!`.
    Not,
    /// `-`.
    Negate,
    /// `+`.
    Plus,
    /// `@`: reference a function without calling it.
    FunctionAlias,
    /// `^`: expand an array into function arguments.
    ParametersExpand,
}

impl UnaryOp {
    /// Source text of the operator.
    pub fn as_str(self) -> &'static str {
        match self {
            UnaryOp::Not => "!",
            UnaryOp::Negate => "-",
            UnaryOp::Plus => "+",
            UnaryOp::FunctionAlias => "@",
            UnaryOp::ParametersExpand => "^",
        }
    }
}

/// Assignment operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum AssignOp {
    Assign,
    Add,
    Subtract,
    Multiply,
    Divide,
    DivideRound,
    Modulus,
}

impl AssignOp {
    /// Source text of the operator.
    pub fn as_str(self) -> &'static str {
        match self {
            AssignOp::Assign => "=",
            AssignOp::Add => "+=",
            AssignOp::Subtract => "-=",
            AssignOp::Multiply => "*=",
            AssignOp::Divide => "/=",
            AssignOp::DivideRound => "//=",
            AssignOp::Modulus => "%=",
        }
    }

    /// The binary operator of a compound assignment.
    pub fn binary(self) -> Option<BinaryOp> {
        Some(match self {
            AssignOp::Assign => return None,
            AssignOp::Add => BinaryOp::Add,
            AssignOp::Subtract => BinaryOp::Subtract,
            AssignOp::Multiply => BinaryOp::Multiply,
            AssignOp::Divide => BinaryOp::Divide,
            AssignOp::DivideRound => BinaryOp::DivideRound,
            AssignOp::Modulus => BinaryOp::Modulus,
        })
    }
}

/// A named argument `name: value`.
#[derive(Clone, Debug)]
pub struct NamedArgument {
    /// Argument name.
    pub name: Variable,
    /// Value (absent for flags such as `reversed`).
    pub value: Option<Expr>,
    /// Source span.
    pub span: Span,
}

/// An object initializer member.
#[derive(Clone, Debug)]
pub struct ObjectMember {
    /// Member name.
    pub key: Arc<str>,
    /// `true` when the key was written as a string literal.
    pub quoted: Option<QuoteKind>,
    /// Span of the key.
    pub key_span: Span,
    /// Member value.
    pub value: Expr,
}

/// Member access `target.member` / `target?.member`.
#[derive(Clone, Debug)]
pub struct MemberExpr {
    /// Target expression.
    pub target: Expr,
    /// Member name.
    pub member: Variable,
    /// `true` for `?.`.
    pub optional: bool,
}

/// `target.empty?` test.
#[derive(Clone, Debug)]
pub struct IsEmptyExpr {
    /// Target expression.
    pub target: Expr,
    /// `empty` or `blank`.
    pub member: Variable,
}

/// Indexer `target[index]`.
#[derive(Clone, Debug)]
pub struct IndexExpr {
    /// Target expression.
    pub target: Expr,
    /// Index expression.
    pub index: Expr,
}

/// Function call.
#[derive(Clone, Debug)]
pub struct CallExpr {
    /// Callee.
    pub target: Expr,
    /// Arguments (may include [`ExprKind::NamedArg`]).
    pub args: Vec<Expr>,
    /// `true` for `f(a, b)` syntax, `false` for `f a b`.
    pub explicit: bool,
}

/// Pipe `from | to`.
#[derive(Clone, Debug)]
pub struct PipeExpr {
    /// Piped value.
    pub from: Expr,
    /// Destination function (call).
    pub to: Expr,
    /// `true` for `|>`.
    pub greater: bool,
}

/// Binary expression.
#[derive(Clone, Debug)]
pub struct BinaryExpr {
    /// Operator.
    pub op: BinaryOp,
    /// Left operand.
    pub left: Expr,
    /// Right operand.
    pub right: Expr,
    /// Span of the operator token.
    pub op_span: Span,
}

/// Unary expression.
#[derive(Clone, Debug)]
pub struct UnaryExpr {
    /// Operator.
    pub op: UnaryOp,
    /// Operand.
    pub operand: Expr,
}

/// `++x`, `x++`, `--x`, `x--`.
#[derive(Clone, Debug)]
pub struct IncDecExpr {
    /// `true` for `++`.
    pub increment: bool,
    /// `true` for postfix.
    pub post: bool,
    /// Target variable path.
    pub target: Expr,
}

/// Assignment.
#[derive(Clone, Debug)]
pub struct AssignExpr {
    /// Operator.
    pub op: AssignOp,
    /// Target variable path.
    pub target: Expr,
    /// Assigned value.
    pub value: Expr,
}

/// `cond ? a : b`.
#[derive(Clone, Debug)]
pub struct ConditionalExpr {
    /// Condition.
    pub condition: Expr,
    /// Value when true.
    pub then_value: Expr,
    /// Value when false.
    pub else_value: Expr,
}

/// Expression kinds.
#[derive(Clone, Debug)]
pub enum ExprKind {
    /// A literal.
    Literal(Literal),
    /// A variable.
    Variable(Variable),
    /// `this`.
    This,
    /// Member access.
    Member(Box<MemberExpr>),
    /// `.empty?` test.
    IsEmpty(Box<IsEmptyExpr>),
    /// Indexer.
    Index(Box<IndexExpr>),
    /// Function call.
    Call(Box<CallExpr>),
    /// Named argument inside a call.
    NamedArg(Box<NamedArgument>),
    /// Pipe.
    Pipe(Box<PipeExpr>),
    /// Binary operation.
    Binary(Box<BinaryExpr>),
    /// Unary operation.
    Unary(Box<UnaryExpr>),
    /// Increment / decrement.
    IncDec(Box<IncDecExpr>),
    /// Assignment.
    Assign(Box<AssignExpr>),
    /// Conditional.
    Conditional(Box<ConditionalExpr>),
    /// Parenthesized expression.
    Nested(Box<Expr>),
    /// Array initializer.
    Array(Vec<Expr>),
    /// Object initializer.
    Object(Vec<ObjectMember>),
    /// Interpolated string: alternating literal and interpolation parts.
    InterpolatedString(Vec<Expr>),
    /// `{expr}` inside an interpolated string.
    Interpolation(Box<Expr>),
    /// Anonymous function `do ... end`.
    Function(Arc<FunctionDecl>),
    /// Placeholder produced after a syntax error.
    Error,
    /// A value escaped for an HTML context. Only the HTML frontend
    /// (`scribra-html`) produces it; the text parser never does (ADR 0019).
    Escape(Box<EscapeExpr>),
}

/// An HTML escaping node (ADR 0019).
#[derive(Clone, Debug)]
pub struct EscapeExpr {
    /// Where the value lands in the HTML output.
    pub context: EscapeContext,
    /// The escaped value. For [`EscapeContext::Url`] it is an array whose
    /// string literals are template text (kept verbatim) and whose other
    /// items are dynamic values.
    pub value: Expr,
}

/// The HTML context of an escaped value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EscapeContext {
    /// Element text: HTML-encoded like `html.escape`.
    Text,
    /// Part of a double-quoted attribute value: HTML-encoded.
    Attribute,
    /// A whole URL attribute value made of template text and dynamic parts:
    /// the scheme is checked, then dynamic parts are HTML-encoded.
    Url(UrlPolicy),
    /// Unescaped markup (`sb-html`, `sb-raw`); requires the `raw_html`
    /// capability.
    Raw,
    /// A computed attribute (`sb-attr:name`): omitted for `null` and
    /// `false`, ` name=""` for `true`, otherwise ` name="<escaped>"`.
    OptionalAttribute {
        /// Attribute name as written in the output.
        name: Arc<str>,
        /// URL check, for URL attributes.
        url: Option<UrlPolicy>,
    },
}

/// How a URL attribute value is checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlPolicy {
    /// `srcset`: every comma-separated candidate URL is checked.
    pub srcset: bool,
    /// Allowed schemes, lowercase. Relative URLs are always allowed.
    pub schemes: Arc<[Arc<str>]>,
}
