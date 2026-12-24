//! AST traversal and static analysis helpers.
//!
//! [`Visitor`] has one method per node category with default implementations
//! that recurse through the `walk_*` functions, so an implementation only
//! overrides what it needs. [`analyze`] builds on it to report the variables,
//! member paths, functions and included templates referenced by a page.

use std::collections::BTreeSet;

use crate::ast::*;

/// A read-only AST visitor.
pub trait Visitor {
    /// Visits a block.
    fn visit_block(&mut self, block: &Block) {
        walk_block(self, block);
    }

    /// Visits a statement.
    fn visit_stmt(&mut self, stmt: &Stmt) {
        walk_stmt(self, stmt);
    }

    /// Visits an expression.
    fn visit_expr(&mut self, expr: &Expr) {
        walk_expr(self, expr);
    }

    /// Visits a function declaration.
    fn visit_function(&mut self, decl: &FunctionDecl) {
        walk_function(self, decl);
    }
}

/// Visits every statement of a block.
pub fn walk_block<V: Visitor + ?Sized>(visitor: &mut V, block: &Block) {
    crate::stack::grow(|| {
        for stmt in &block.stmts {
            visitor.visit_stmt(stmt);
        }
    });
}

/// Visits the children of a statement.
pub fn walk_stmt<V: Visitor + ?Sized>(visitor: &mut V, stmt: &Stmt) {
    match &stmt.kind {
        StmtKind::Expr(expr) | StmtKind::Import(expr) => visitor.visit_expr(expr),
        StmtKind::If(s) => {
            if let Some(c) = &s.condition {
                visitor.visit_expr(c);
            }
            visitor.visit_block(&s.then);
            if let Some(e) = &s.else_branch {
                visitor.visit_stmt(e);
            }
        }
        StmtKind::Else(s) => visitor.visit_block(&s.body),
        StmtKind::Case(s) => {
            if let Some(v) = &s.value {
                visitor.visit_expr(v);
            }
            visitor.visit_block(&s.body);
        }
        StmtKind::When(s) => {
            for v in &s.values {
                visitor.visit_expr(v);
            }
            visitor.visit_block(&s.body);
            if let Some(n) = &s.next {
                visitor.visit_stmt(n);
            }
        }
        StmtKind::For(s) => {
            if let Some(v) = &s.variable {
                visitor.visit_expr(v);
            }
            if let Some(i) = &s.iterator {
                visitor.visit_expr(i);
            }
            for option in &s.options {
                if let Some(v) = &option.value {
                    visitor.visit_expr(v);
                }
            }
            visitor.visit_block(&s.body);
            if let Some(e) = &s.else_body {
                visitor.visit_block(e);
            }
        }
        StmtKind::While(s) => {
            if let Some(c) = &s.condition {
                visitor.visit_expr(c);
            }
            visitor.visit_block(&s.body);
        }
        StmtKind::Capture(s) => {
            if let Some(t) = &s.target {
                visitor.visit_expr(t);
            }
            visitor.visit_block(&s.body);
        }
        StmtKind::With(s) => {
            if let Some(t) = &s.target {
                visitor.visit_expr(t);
            }
            visitor.visit_block(&s.body);
        }
        StmtKind::Wrap(s) => {
            if let Some(t) = &s.target {
                visitor.visit_expr(t);
            }
            visitor.visit_block(&s.body);
        }
        StmtKind::Return(Some(e)) => visitor.visit_expr(e),
        StmtKind::Function(decl) => visitor.visit_function(decl),
        StmtKind::Raw { .. }
        | StmtKind::Escape(_)
        | StmtKind::ReadOnly(_)
        | StmtKind::Return(None)
        | StmtKind::Break
        | StmtKind::Continue
        | StmtKind::End
        | StmtKind::Nop => {}
    }
}

/// Visits the body of a function.
pub fn walk_function<V: Visitor + ?Sized>(visitor: &mut V, decl: &FunctionDecl) {
    match &decl.body {
        FunctionBody::Block(block) => visitor.visit_block(block),
        FunctionBody::Expr(stmt) => visitor.visit_stmt(stmt),
    }
}

/// Visits the children of an expression.
pub fn walk_expr<V: Visitor + ?Sized>(visitor: &mut V, expr: &Expr) {
    crate::stack::grow(|| walk_expr_inner(visitor, expr));
}

fn walk_expr_inner<V: Visitor + ?Sized>(visitor: &mut V, expr: &Expr) {
    match &expr.kind {
        ExprKind::Literal(_) | ExprKind::Variable(_) | ExprKind::This | ExprKind::Error => {}
        ExprKind::Member(m) => visitor.visit_expr(&m.target),
        ExprKind::IsEmpty(m) => visitor.visit_expr(&m.target),
        ExprKind::Index(i) => {
            visitor.visit_expr(&i.target);
            visitor.visit_expr(&i.index);
        }
        ExprKind::Call(c) => {
            visitor.visit_expr(&c.target);
            for a in &c.args {
                visitor.visit_expr(a);
            }
        }
        ExprKind::NamedArg(a) => {
            if let Some(v) = &a.value {
                visitor.visit_expr(v);
            }
        }
        ExprKind::Pipe(p) => {
            visitor.visit_expr(&p.from);
            visitor.visit_expr(&p.to);
        }
        ExprKind::Binary(b) => {
            visitor.visit_expr(&b.left);
            visitor.visit_expr(&b.right);
        }
        ExprKind::Unary(u) => visitor.visit_expr(&u.operand),
        ExprKind::IncDec(i) => visitor.visit_expr(&i.target),
        ExprKind::Assign(a) => {
            visitor.visit_expr(&a.target);
            visitor.visit_expr(&a.value);
        }
        ExprKind::Conditional(c) => {
            visitor.visit_expr(&c.condition);
            visitor.visit_expr(&c.then_value);
            visitor.visit_expr(&c.else_value);
        }
        ExprKind::Nested(e) | ExprKind::Interpolation(e) => visitor.visit_expr(e),
        ExprKind::Array(items) | ExprKind::InterpolatedString(items) => {
            for i in items {
                visitor.visit_expr(i);
            }
        }
        ExprKind::Object(members) => {
            for m in members {
                visitor.visit_expr(&m.value);
            }
        }
        ExprKind::Function(decl) => visitor.visit_function(decl),
        ExprKind::Escape(e) => visitor.visit_expr(&e.value),
    }
}

/// Names referenced by a page, as reported by [`analyze`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Analysis {
    /// Global variables read or written (`name`).
    pub variables: BTreeSet<String>,
    /// Global variables assigned (`name = ...`).
    pub assigned: BTreeSet<String>,
    /// Dotted member paths starting at a global variable (`user.name`).
    pub member_paths: BTreeSet<String>,
    /// Functions called by name (`f x`, `f(x)`, `x | f`), including
    /// namespaced builtins (`string.upcase`).
    pub functions: BTreeSet<String>,
    /// Functions declared in the page.
    pub declared_functions: BTreeSet<String>,
    /// Literal template names passed to `include` / `include_join`.
    pub includes: BTreeSet<String>,
}

/// Collects the variables, member paths, functions and includes referenced
/// by a block.
pub fn analyze(block: &Block) -> Analysis {
    let mut collector = Collector::default();
    collector.visit_block(block);
    collector.analysis
}

#[derive(Default)]
struct Collector {
    analysis: Analysis,
}

/// Returns `a.b.c` for a member chain rooted at a global variable.
fn dotted_path(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Variable(v) if v.scope == VariableScope::Global => Some(v.name.to_string()),
        ExprKind::Member(m) => dotted_path(&m.target).map(|p| format!("{p}.{}", m.member.name)),
        _ => None,
    }
}

impl Collector {
    fn record_call_target(&mut self, target: &Expr, args: &[Expr]) {
        if let Some(path) = dotted_path(target) {
            if (path == "include" || path == "include_join")
                && !args.is_empty()
                && let ExprKind::Literal(Literal::String(name, _)) = &args[0].kind
            {
                self.analysis.includes.insert(name.to_string());
            }
            self.analysis.functions.insert(path);
        }
    }
}

impl Visitor for Collector {
    fn visit_function(&mut self, decl: &FunctionDecl) {
        if let Some(name) = &decl.name {
            self.analysis.declared_functions.insert(name.name.to_string());
        }
        walk_function(self, decl);
    }

    fn visit_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Variable(v) if v.scope == VariableScope::Global => {
                self.analysis.variables.insert(v.name.to_string());
            }
            ExprKind::Member(_) => {
                if let Some(path) = dotted_path(expr) {
                    self.analysis.member_paths.insert(path);
                }
            }
            ExprKind::Call(call) => self.record_call_target(&call.target, &call.args),
            ExprKind::Pipe(pipe) => {
                if dotted_path(&pipe.to).is_some() {
                    self.record_call_target(&pipe.to, &[]);
                }
            }
            ExprKind::Assign(assign) => {
                if let ExprKind::Variable(v) = &assign.target.kind
                    && v.scope == VariableScope::Global
                {
                    self.analysis.assigned.insert(v.name.to_string());
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParserOptions, SourceFile, parse};

    #[test]
    fn collects_references() {
        let source =
            SourceFile::new("t", "{{ x = user.name | string.upcase }}{{ include 'header' }}{{ func f; ret 1; end }}");
        let result = parse(&source, ParserOptions::default());
        assert!(!result.has_errors(), "{}", result.diagnostics);
        let analysis = analyze(&result.page.body);
        assert!(analysis.assigned.contains("x"));
        assert!(analysis.member_paths.contains("user.name"));
        assert!(analysis.functions.contains("string.upcase"));
        assert!(analysis.includes.contains("header"));
        assert!(analysis.declared_functions.contains("f"));
    }
}
