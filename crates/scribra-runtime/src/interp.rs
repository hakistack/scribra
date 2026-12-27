//! The tree-walking interpreter.
//!
//! Evaluation mirrors the reference engine node by node; operator semantics
//! live in [`crate::ops`] so a future bytecode VM can share them.
//!
//! Two pieces of evaluation state need care:
//!
//! * **Auto-call.** Reading a variable path whose value is a function calls
//!   it, unless the read is "aliased" (`@f`, the target of a call). Inner
//!   segments of a member chain are always called. This is tracked with a
//!   [`Mode`] (`level`, `alias`) threaded through the path evaluation, like
//!   the reference `_getOrSetValueLevel` / `_isFunctionCallDisabled`.
//! * **Pipes.** `x | f a` passes `x` as the first argument of the first
//!   function called while evaluating the pipe target. The pending pipe
//!   sources form a stack (like the reference `CurrentPipeArguments`),
//!   threaded explicitly as `&mut Vec<&Expr>`: `a | f | g` pushes `a` then
//!   `f`, and the pipe source is evaluated lazily by the call consuming it,
//!   with the rest of the stack still pending. Nested expressions,
//!   interpolations and other call arguments start a fresh stack.

use std::sync::Arc;

use scribra_syntax::ast::*;
use scribra_syntax::printer::{expr_to_string, expr_type_name};
use scribra_syntax::{SourceFile, Span};

use crate::context::{Context, Flow, LoopMembers, LoopReads};
use crate::convert;
use crate::error::{Result, RuntimeError};
use crate::function::{Args, Function, FunctionKind, ParamKind, Signature, VarParams, literal_to_value};
use crate::ops;
use crate::time::{DateEnum, DateKind, DateTime, TimeSpan};
use crate::value::{Array, Object, Range, Value};

/// The stack of pending pipe sources (`a | f | g`). Almost never more than
/// a few deep, so it lives inline: an expression evaluation starts one
/// without allocating.
struct Pipe<'e> {
    inline: [Option<&'e Expr>; PIPE_INLINE],
    len: usize,
    spill: Vec<&'e Expr>,
}

const PIPE_INLINE: usize = 4;

impl<'e> Pipe<'e> {
    #[inline]
    fn new() -> Self {
        Pipe { inline: [None; PIPE_INLINE], len: 0, spill: Vec::new() }
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn push(&mut self, expr: &'e Expr) {
        match self.inline.get_mut(self.len) {
            Some(slot) => *slot = Some(expr),
            None => self.spill.push(expr),
        }
        self.len += 1;
    }

    #[inline]
    fn pop(&mut self) -> Option<&'e Expr> {
        self.len = self.len.checked_sub(1)?;
        match self.inline.get_mut(self.len) {
            Some(slot) => slot.take(),
            None => self.spill.pop(),
        }
    }

    #[inline]
    fn last(&self) -> Option<&'e Expr> {
        let top = self.len.checked_sub(1)?;
        match self.inline.get(top) {
            Some(slot) => *slot,
            None => self.spill.last().copied(),
        }
    }

    fn truncate(&mut self, len: usize) {
        while self.len > len {
            self.pop();
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Mode {
    level: u32,
    alias: bool,
}

/// Who is calling a function (for messages and spans).
#[derive(Clone, Copy)]
enum Caller<'e> {
    Expr(&'e Expr),
    Wrap(&'e Expr, Span),
    Host(Span),
}

impl Caller<'_> {
    fn span(&self) -> Span {
        match self {
            Caller::Expr(e) => e.span,
            Caller::Wrap(_, span) | Caller::Host(span) => *span,
        }
    }

    fn display(&self) -> String {
        match self {
            Caller::Expr(e) | Caller::Wrap(e, _) => expr_to_string(e),
            Caller::Host(_) => "<host>".into(),
        }
    }
}

/// .NET type name used in "Unexpected type" messages.
fn clr_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Empty => "Scriban.Runtime.EmptyScriptObject",
        Value::Bool(_) => "System.Boolean",
        Value::Int(i) => {
            if i32::try_from(*i).is_ok() {
                "System.Int32"
            } else {
                "System.Int64"
            }
        }
        Value::Long(_) => "System.Int64",
        Value::BigInt(_) => "System.Numerics.BigInteger",
        Value::Double(_) => "System.Double",
        Value::Float(_) => "System.Single",
        Value::Decimal(_) => "System.Decimal",
        Value::String(_) => "System.String",
        Value::Char(_) => "System.Char",
        Value::Array(_) => "Scriban.Runtime.ScriptArray",
        Value::Object(o) if o.is_pair() => "System.Collections.Generic.KeyValuePair`2[System.String,System.Object]",
        Value::Object(_) => "Scriban.Runtime.ScriptObject",
        Value::Range(_) => "Scriban.Runtime.ScriptRange",
        Value::Function(_) => "Scriban.Syntax.ScriptFunction",
        Value::DateTime(_) => "System.DateTime",
        Value::TimeSpan(_) => "System.TimeSpan",
        Value::DateEnum(e) => e.clr_type_name(),
    }
}

fn short_clr_name(value: &Value) -> &'static str {
    let full = clr_type_name(value);
    full.rsplit('.').next().unwrap_or(full)
}

impl Context<'_> {
    // ------------------------------------------------------------------
    // Entry points
    // ------------------------------------------------------------------

    /// Evaluates a page in the current scopes. Output is written to the
    /// current output; the value of the last expression statement that was
    /// not written (e.g. a `ret` value) is returned.
    pub fn evaluate_page(&mut self, page: &Page) -> Result<Value> {
        let previous = std::mem::replace(&mut self.source, page.source.clone());
        self.flow = Flow::None;
        let result = self.eval_block(&page.body);
        self.flow = Flow::None;
        let source = std::mem::replace(&mut self.source, previous);
        result.map_err(|e| e.in_source(&source))
    }

    /// Evaluates a single expression (expression mode).
    pub fn evaluate_expression(&mut self, expr: &Expr, source: &SourceFile) -> Result<Value> {
        let previous = std::mem::replace(&mut self.source, source.clone());
        let result = self.eval(expr, false);
        self.source = previous;
        result.map_err(|e| e.in_source(source))
    }

    /// Calls a function value with positional arguments (used by builtins
    /// such as `array.each` and by the host).
    pub fn call_function(&mut self, function: &Function, args: Vec<Value>, span: Span) -> Result<Value> {
        self.call_with_arguments(function, args, span)
    }

    /// Calls a function value with a single positional argument, reusing the
    /// render's argument buffers (zero vector allocations).
    pub fn call_function_1(&mut self, function: &Function, arg: Value, span: Span) -> Result<Value> {
        self.call_with_arguments(function, [arg], span)
    }

    /// Converts `value` to the type of the first parameter of `function`, as
    /// calling it does.
    pub fn convert_first_argument(&mut self, function: &Function, value: Value, span: Span) -> Result<Value> {
        self.convert_arg(span, value, function.param_kind(0))
    }

    /// Calls `function` with positional arguments, converted to the types of
    /// its parameters; missing optional ones take their defaults.
    fn call_with_arguments(
        &mut self,
        function: &Function,
        args: impl IntoIterator<Item = Value, IntoIter: ExactSizeIterator>,
        span: Span,
    ) -> Result<Value> {
        let args = args.into_iter();
        let (mut values, mut spans) = self.take_arg_buffers(args.len());
        let (param_count, var_params) = (function.param_count(), function.var_params());
        let mut mask = 0u32;
        for (index, arg) in args.enumerate() {
            if !function.is_script() && var_params == VarParams::None && index >= param_count {
                return Err(surplus_argument(span, param_count));
            }
            let converted = self.convert_arg(span, arg, function.param_kind(index))?;
            self.set_argument(function, &mut values, &mut mask, index, converted, param_count);
        }
        if var_params != VarParams::Direct && param_count > 0 {
            let start = values.len();
            self.fill_optional(function, &mut values, &mut mask, start, param_count - 1);
        }
        check_required(function, mask, span, || self.source.slice(span).to_string())?;
        spans.resize(values.len(), span);
        self.call_with_values(Caller::Host(span), function, values, spans, None, span)
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    pub(crate) fn eval_block(&mut self, block: &Block) -> Result<Value> {
        // Nested blocks and includes restore the indentation they found, so
        // it only changes at the `{{ }}` markers of this block.
        let previous_indent = self.current_indent.clone();
        let mut result = Value::Null;
        let auto_indent = self.options.auto_indent;
        let outcome = (|| -> Result<()> {
            for stmt in &block.stmts {
                self.check_abort(stmt.span)?;
                if let StmtKind::Escape(marker) = &stmt.kind {
                    if auto_indent {
                        if marker.entering {
                            // an empty indent (a `{{` after text) changes
                            // nothing: plain writes, without the line scan
                            match marker.indent.as_ref().filter(|i| !i.is_empty()) {
                                Some(indent) => self.current_indent = Some(crate::context::Indent::new(indent)),
                                None if self.current_indent.is_some() => self.current_indent = None,
                                None => {}
                            }
                        } else if previous_indent.is_some() || self.current_indent.is_some() {
                            self.current_indent = previous_indent.clone();
                        }
                    }
                    continue;
                }
                if matches!(stmt.kind, StmtKind::End) {
                    continue;
                }
                result = if self.is_async() {
                    // a pass of an asynchronous render skips statements
                    // that need an answer not known yet (ADR 0027)
                    let marks = self.spec_marks();
                    match self.eval_stmt(stmt) {
                        Ok(value) => value,
                        Err(error) if error.is_suspend() => {
                            self.skip_statement(marks, stmt);
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                } else {
                    self.eval_stmt(stmt)?
                };
                let can_output = !matches!(&stmt.kind, StmtKind::Expr(e) if matches!(e.kind, ExprKind::Assign(_)));
                if !can_output {
                    result = Value::Null;
                } else if !result.is_null() && self.flow != Flow::Return && self.enable_output {
                    match &stmt.kind {
                        StmtKind::Expr(e) if self.options.auto_escape && !self.writes_markup(e) => {
                            self.write_value_escaped(&result)?;
                        }
                        _ => self.write_value(&result)?,
                    }
                    result = Value::Null;
                }
                if self.flow != Flow::None {
                    break;
                }
            }
            Ok(())
        })();
        self.current_indent = previous_indent;
        outcome.map(|()| result)
    }

    /// Under `auto_escape`: whether the statement `e` ends in a call to a
    /// markup function (`{{ x | html.raw }}`, `{{ section 'id' }}`), whose
    /// result is written as is (ADR 0028).
    fn writes_markup(&self, e: &Expr) -> bool {
        let callee = final_callee(e);
        callee.is_some_and(|c| self.options.markup_functions.iter().any(|name| callee_is(c, name)))
    }

    #[inline(never)]
    fn eval_stmt(&mut self, stmt: &Stmt) -> Result<Value> {
        self.enter_native(stmt.span)?;
        let result = if self.needs_stack_check() {
            scribra_syntax::stack::grow(|| self.eval_stmt_inner(stmt))
        } else {
            self.eval_stmt_inner(stmt)
        };
        self.leave_native();
        result
    }

    #[inline(never)]
    fn eval_stmt_inner(&mut self, stmt: &Stmt) -> Result<Value> {
        match &stmt.kind {
            StmtKind::Raw { text, .. } => {
                // Move the source out (a placeholder takes its place) instead
                // of cloning it: the clone and drop would write the reference
                // count every thread rendering this template shares.
                let (source, swapped) = match self.spare_source.take() {
                    Some(spare) => (std::mem::replace(&mut self.source, spare), true),
                    None => (self.source.clone(), false),
                };
                let slice = source.slice(*text);
                let result = if slice.is_empty() {
                    Ok(Value::Null)
                } else if !self.enable_output {
                    Ok(Value::from(slice))
                } else {
                    self.write(slice).map(|()| Value::Null)
                };
                if swapped {
                    self.spare_source = Some(std::mem::replace(&mut self.source, source));
                }
                result
            }
            StmtKind::Escape(_) | StmtKind::End | StmtKind::Nop => Ok(Value::Null),
            StmtKind::Expr(expr) => {
                let value = self.eval_value(expr)?;
                if let Value::Function(f) = &value
                    && f.is_block()
                {
                    return self.eval_block_delegate(f);
                }
                Ok(value)
            }
            StmtKind::If(s) => self.eval_if(s),
            StmtKind::Else(s) => self.eval_block(&s.body),
            StmtKind::Case(s) => {
                let Some(value) = &s.value else {
                    return Ok(Value::Null);
                };
                let case_value = self.eval(value, false)?;
                self.case_values.push(case_value);
                let result = self.eval_block(&s.body);
                self.case_values.pop();
                result
            }
            StmtKind::When(s) => self.eval_when(s, stmt.span),
            StmtKind::For(s) => self.eval_loop_stmt(stmt.span, |ctx| ctx.eval_for(s, stmt.span)),
            StmtKind::While(s) => self.eval_loop_stmt(stmt.span, |ctx| ctx.eval_while(s)),
            StmtKind::Capture(s) => {
                let Some(target) = &s.target else {
                    return Ok(Value::Null);
                };
                self.push_capture();
                let result = self.eval_block(&s.body);
                let text = self.pop_capture();
                result?;
                self.set_value(target, Value::from(text))?;
                Ok(Value::Null)
            }
            StmtKind::With(s) => {
                let Some(target) = &s.target else {
                    return Ok(Value::Null);
                };
                let value = self.get_path(target, Mode { level: 0, alias: false }, &mut Pipe::new())?;
                let Some(object) = value.as_object().filter(|o| !o.is_pair()).cloned() else {
                    let name = match &value {
                        Value::Null => "null",
                        Value::Array(_) => "ScriptArray",
                        Value::Object(_) => "KeyValuePair`2",
                        other => short_clr_name(other),
                    };
                    if let Value::Array(_) = value {
                        // Arrays are script objects in the reference engine.
                    }
                    return Err(RuntimeError::new(
                        target.span,
                        format!(
                            "Invalid target property `{}` used for [with] statement. Must be a ScriptObject instead of `{name}`",
                            expr_to_string(target)
                        ),
                    ));
                };
                self.push_global(object);
                let result = self.eval_block(&s.body);
                self.pop_global();
                result
            }
            StmtKind::Wrap(s) => self.eval_wrap(s, stmt.span),
            StmtKind::Import(expr) => {
                let value = self.eval(expr, false)?;
                match value {
                    Value::Null => Ok(Value::Null),
                    Value::Object(o) if !o.is_pair() => {
                        self.current_global().import(&o);
                        Ok(Value::Null)
                    }
                    other => Err(RuntimeError::new(
                        expr.span,
                        format!(
                            "Unexpected value `{}` for import. Expecting an plain script object.",
                            other.type_name()
                        ),
                    )),
                }
            }
            StmtKind::ReadOnly(variable) => {
                self.set_variable_readonly(variable)?;
                Ok(Value::Null)
            }
            StmtKind::Return(expr) => {
                let value = match expr {
                    Some(e) => self.eval_value(e)?,
                    None => Value::Null,
                };
                let value = match value {
                    Value::Range(r) => {
                        let items = self.materialize_range(stmt.span, &r)?;
                        Value::Array(self.new_array(items))
                    }
                    other => other,
                };
                self.flow = Flow::Return;
                Ok(value)
            }
            StmtKind::Break | StmtKind::Continue => {
                let is_break = matches!(stmt.kind, StmtKind::Break);
                if self.in_loop() {
                    self.flow = if is_break { Flow::Break } else { Flow::Continue };
                } else if self.options.break_continue_as_return_outside_loop {
                    self.flow = Flow::Return;
                } else {
                    let name = if is_break { "break" } else { "continue" };
                    return Err(RuntimeError::new(
                        stmt.span,
                        format!("The <{name}> statement can only be used inside for/while loops"),
                    ));
                }
                Ok(Value::Null)
            }
            StmtKind::Function(decl) => {
                let function = Value::Function(Function::script(decl.clone()));
                match &decl.name {
                    Some(name) => {
                        self.set_variable(name, function, false)?;
                        Ok(Value::Null)
                    }
                    None => Ok(function),
                }
            }
        }
    }

    fn eval_if(&mut self, s: &IfStmt) -> Result<Value> {
        let condition = match &s.condition {
            Some(c) => {
                let v = self.eval_value(c)?;
                convert::to_bool(&v)
            }
            None => false,
        };
        if condition {
            self.eval_block(&s.then)
        } else if let Some(else_branch) = &s.else_branch {
            self.eval_stmt(else_branch)
        } else {
            Ok(Value::Null)
        }
    }

    fn eval_when(&mut self, s: &WhenStmt, span: Span) -> Result<Value> {
        let case_value = self.case_values.last().cloned().unwrap_or_default();
        for value in &s.values {
            let when_value = self.eval(value, false)?;
            let result = ops::binary(self, span, BinaryOp::CompareEqual, span, case_value.clone(), span, when_value)?;
            if matches!(result, Value::Bool(true)) {
                return self.eval_block(&s.body);
            }
        }
        match &s.next {
            Some(next) => self.eval_stmt(next),
            None => Ok(Value::Null),
        }
    }

    fn eval_loop_stmt(&mut self, span: Span, body: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        self.enter_loop(span);
        let result = body(self);
        self.exit_loop();
        if self.flow != Flow::Return {
            self.flow = Flow::None;
        }
        result
    }

    fn continue_loop(&mut self) -> bool {
        if self.flow == Flow::Return {
            return false;
        }
        let result = self.flow != Flow::Break;
        self.flow = Flow::None;
        result
    }

    fn loop_source(&mut self, value: &Value, span: Span) -> Result<Option<LoopSource>> {
        Ok(Some(match value {
            Value::Null => return Ok(None),
            Value::Array(a) => LoopSource::Array(a.clone()),
            Value::Range(r) => LoopSource::Range(r.clone()),
            Value::String(s) => LoopSource::Chars(s.chars().collect()),
            Value::Object(o) if !o.is_pair() => LoopSource::Object(o.clone()),
            Value::Empty => LoopSource::Chars(Vec::new()),
            other => {
                return Err(RuntimeError::new(
                    span,
                    format!("Unexpected type `{}` for iterator", clr_type_name(other)),
                ));
            }
        }))
    }

    fn eval_for(&mut self, s: &ForStmt, stmt_span: Span) -> Result<Value> {
        let (Some(iterator), Some(variable)) = (&s.iterator, &s.variable) else {
            return Err(RuntimeError::new(stmt_span, "Invalid for statement. Variable and iterator are required."));
        };
        let iterated = self.eval(iterator, false)?;
        let Some(source) = self.loop_source(&iterated, iterator.span)? else {
            return Ok(Value::Null);
        };
        let mut reversed = false;
        let mut offset: i64 = 0;
        let mut limit: i64 = -1;
        let table_row = s.kind == ForKind::TableRow;
        let mut columns: i64 = 1;
        if !s.options.is_empty() {
            for option in &s.options {
                match &*option.name.name {
                    "offset" => {
                        let Some(v) = &option.value else {
                            return Err(RuntimeError::new(
                                option.span,
                                "Invalid `offset` argument. Value is required.",
                            ));
                        };
                        let value = self.eval(v, false)?;
                        offset = i64::from(convert::to_int(v.span, &value)?);
                    }
                    "reversed" => reversed = true,
                    "limit" => {
                        let Some(v) = &option.value else {
                            return Err(RuntimeError::new(option.span, "Invalid `limit` argument. Value is required."));
                        };
                        let value = self.eval(v, false)?;
                        limit = i64::from(convert::to_int(v.span, &value)?);
                    }
                    "cols" if table_row => {
                        let Some(v) = &option.value else {
                            return Err(RuntimeError::new(option.span, "Invalid `cols` argument. Value is required."));
                        };
                        let value = self.eval(v, false)?;
                        columns = i64::from(convert::to_int(v.span, &value)?);
                        if columns <= 0 {
                            columns = 1;
                        }
                    }
                    _ => {
                        let source = self.source.clone();
                        return Err(RuntimeError::new(
                            option.span,
                            format!(
                                "Unsupported argument `{}` for statement: `{}`",
                                option.name.display_name(),
                                source.slice(stmt_span).trim_end()
                            ),
                        ));
                    }
                }
            }
        }
        let skip = usize::try_from(offset).unwrap_or(0);
        let take = usize::try_from(limit).ok();
        let reads = LoopReads {
            source: iterated,
            span: stmt_span,
            total: source.len(),
            skip,
            take,
            reversed,
            version: if reversed { None } else { source.version() },
            next: None,
            length: None,
        };
        let hidden = reads.hidden_steps(reads.total);
        if hidden > 0 {
            ops::step_items(self, stmt_span, hidden as u64)?;
        }
        let items = LoopWindow::new(self, source, skip, take, reversed);
        let count = items.initial_len;

        if table_row {
            self.write("<tr class=\"row1\">")?;
        }
        let length = i64::try_from(count).unwrap_or(i64::MAX);
        let state_name = if table_row { "tablerow" } else { "for" };
        self.set_loop_state(state_name, length, Some(reads));
        let mut loop_result = Value::Null;
        let mut previous: Option<Value> = None;
        let mut entered = false;
        let mut index = 0;
        // the item reading `for.last` moved to: visited as it was then
        let mut fetched: Option<Value> = None;
        while let Some((value, last)) = match fetched.take() {
            Some(value) => Some((value, items.is_last(index))),
            None => items.next(self, index),
        } {
            entered = true;
            self.step_loop()?;
            let i = index as i64;
            let changed = previous.as_ref().is_none_or(|p| !ops::values_equal(p, &value));
            self.set_loop_members(LoopMembers {
                index: i,
                last,
                rindex: length - i - 1,
                changed,
                column: table_row.then(|| (i % columns, (i + 1) % columns == 0)),
            });
            match &variable.kind {
                ExprKind::Variable(v) => self.set_loop_variable(v, value.clone())?,
                _ => self.set_value(variable, value.clone())?,
            }
            if table_row {
                let column = i % columns;
                if column == 0 && i > 0 {
                    self.write("</tr>")?;
                    let nl = self.options.newline.clone();
                    self.write(&nl)?;
                    let row = i / columns + 1;
                    self.write(&format!("<tr class=\"row{row}\">"))?;
                }
                self.write(&format!("<td class=\"col{}\">", column + 1))?;
                loop_result = self.eval_block(&s.body)?;
                self.write("</td>")?;
            } else {
                loop_result = self.eval_block(&s.body)?;
            }
            // Moving to the next item fails when the body changed a
            // collection that is enumerated directly (.NET enumerators).
            let (modified, last) = match self.take_loop_next() {
                Some(next) => {
                    fetched = next;
                    (false, fetched.is_none())
                }
                None => items.after(index),
            };
            if modified {
                return Err(RuntimeError::new(
                    stmt_span,
                    "Collection was modified; enumeration operation may not execute.",
                ));
            }
            if !self.continue_loop() || last {
                break;
            }
            previous = Some(value);
            index += 1;
        }
        if table_row {
            self.write("</tr>")?;
            let nl = self.options.newline.clone();
            self.write(&nl)?;
        }
        if !entered && let Some(else_body) = &s.else_body {
            loop_result = self.eval_block(else_body)?;
        }
        Ok(loop_result)
    }

    fn eval_while(&mut self, s: &WhileStmt) -> Result<Value> {
        self.set_loop_state("while", 0, None);
        let mut result = Value::Null;
        let mut index: i64 = 0;
        loop {
            self.step_loop()?;
            let Some(condition) = &s.condition else {
                break;
            };
            let v = self.eval_value(condition)?;
            if !convert::to_bool(&v) {
                break;
            }
            self.set_loop_members(LoopMembers { index, last: false, rindex: -index - 1, changed: false, column: None });
            index += 1;
            result = self.eval_block(&s.body)?;
            if !self.continue_loop() {
                break;
            }
        }
        Ok(result)
    }

    /// Evaluates an HTML escaping node (ADR 0019). Values are formatted
    /// exactly like output, then escaped for their context.
    fn eval_escape(&mut self, escape: &EscapeExpr, span: Span) -> Result<Value> {
        match &escape.context {
            EscapeContext::Text | EscapeContext::Attribute => {
                let value = self.eval(&escape.value, false)?;
                if value.is_null_or_empty_object() {
                    return Ok(Value::Null);
                }
                // a string with nothing to encode is returned as is (no copy)
                if let Value::String(s) = &value {
                    if let std::borrow::Cow::Owned(encoded) = crate::escape::html_encode(s) {
                        return Ok(Value::from(encoded));
                    }
                    return Ok(value);
                }
                let text = self.value_text(&value)?;
                Ok(match crate::escape::html_encode(&text) {
                    std::borrow::Cow::Owned(encoded) => Value::from(encoded),
                    std::borrow::Cow::Borrowed(_) => Value::from(text),
                })
            }
            EscapeContext::Raw => {
                if !self.environment().capabilities.raw_html {
                    return Err(RuntimeError::with_kind(
                        crate::error::ErrorKind::Permission,
                        span,
                        "Unescaped HTML output (`sb-html`, `sb-raw`) requires the `raw_html` capability.",
                    ));
                }
                Ok(self.output_text(&escape.value)?.map_or(Value::Null, Value::from))
            }
            EscapeContext::Url(policy) => {
                // Template text is trusted and kept verbatim; dynamic parts
                // are HTML-encoded. The scheme check sees the value as the
                // browser will: references in template text decoded,
                // dynamic parts raw.
                let parts: &[Expr] = match &escape.value.kind {
                    ExprKind::Array(parts) => parts,
                    _ => std::slice::from_ref(&escape.value),
                };
                let (mut checked, mut output) = (String::new(), String::new());
                for part in parts {
                    match &part.kind {
                        ExprKind::Literal(Literal::String(text, _)) => {
                            checked.push_str(&crate::escape::decode_for_url_check(text));
                            output.push_str(text);
                        }
                        _ => {
                            let inner = match &part.kind {
                                ExprKind::Escape(e) => &e.value,
                                _ => part,
                            };
                            let text = self.output_text(inner)?.unwrap_or_default();
                            checked.push_str(&text);
                            output.push_str(&crate::escape::html_encode(&text));
                        }
                    }
                }
                if !crate::escape::url_allowed(&checked, policy.srcset, &policy.schemes) {
                    return Ok(Value::from(crate::escape::BLOCKED_URL));
                }
                Ok(Value::from(output))
            }
            EscapeContext::OptionalAttribute { name, url } => {
                let value = self.eval(&escape.value, false)?;
                if value.is_null() || matches!(value, Value::Bool(false)) {
                    return Ok(Value::Null);
                }
                if matches!(value, Value::Bool(true)) {
                    return Ok(Value::from(format!(" {name}=\"\"")));
                }
                let mut text = self.value_text(&value)?;
                if let Some(policy) = url
                    && !crate::escape::url_allowed(&text, policy.srcset, &policy.schemes)
                {
                    text = crate::escape::BLOCKED_URL.to_string();
                }
                Ok(Value::from(format!(" {name}=\"{}\"", crate::escape::html_encode(&text))))
            }
        }
    }

    /// Evaluates `expr` and formats it like output (`None` when nothing
    /// would be written).
    fn output_text(&mut self, expr: &Expr) -> Result<Option<String>> {
        let value = self.eval(expr, false)?;
        if value.is_null_or_empty_object() {
            return Ok(None);
        }
        self.value_text(&value).map(Some)
    }

    fn value_text(&mut self, value: &Value) -> Result<String> {
        Ok(match value {
            Value::String(s) => s.to_string(),
            other => self.to_string(other)?.unwrap_or_default(),
        })
    }

    fn eval_wrap(&mut self, s: &WrapStmt, span: Span) -> Result<Value> {
        let Some(target) = &s.target else {
            return Err(RuntimeError::new(span, "Invalid wrap statement. Target and body are required."));
        };
        let block = Function::block(s.body.clone(), self.source.clone());
        if let ExprKind::Call(_) = &target.kind {
            self.block_delegates.push(block);
            return self.eval(target, false);
        }
        let function = self.eval(target, true)?;
        let Value::Function(f) = &function else {
            return Err(RuntimeError::new(
                target.span,
                format!(
                    "Expecting a direct function instead of the expression `{}/{}`",
                    expr_to_string(target),
                    expr_type_name(target)
                ),
            ));
        };
        let f = f.clone();
        self.block_delegates.push(block);
        self.call(Caller::Wrap(target, span), &f, &[], None, &mut Pipe::new(), span)
    }

    fn eval_block_delegate(&mut self, f: &Function) -> Result<Value> {
        let FunctionKind::Block { block, source } = &*f.0 else {
            return Ok(Value::Null);
        };
        let previous = std::mem::replace(&mut self.source, source.clone());
        let result = self.eval_block(block);
        self.source = previous;
        result.map_err(|e| e.in_source(source))
    }

    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    /// Evaluates a leaf expression (`Literal`, `Variable`, or a borrowed
    /// `Member` path) in the caller's frame; any compound expression goes
    /// through [`Self::eval_mode`] so native stack budgets still apply.
    #[inline]
    fn eval_leaf<'e>(&mut self, expr: &'e Expr, pipe: &mut Pipe<'e>) -> Result<Value> {
        match &expr.kind {
            ExprKind::Literal(literal) => Ok(literal_to_value(literal)),
            ExprKind::Variable(v) => {
                let value = self.get_variable(v)?;
                if let Value::Function(f) = value {
                    if !f.is_block() {
                        let from = pipe.pop();
                        return self.call(Caller::Expr(expr), &f, &[], from, pipe, expr.span);
                    }
                    return Ok(Value::Function(f));
                }
                Ok(value)
            }
            ExprKind::Member(_) => match self.borrowed_member(expr) {
                Some(Value::Function(_)) | None => self.eval_mode(expr, Mode { level: 0, alias: false }, pipe),
                Some(value) => Ok(value),
            },
            _ => self.eval_mode(expr, Mode { level: 0, alias: false }, pipe),
        }
    }

    /// [`Self::eval`] of a statement's expression or a condition, where
    /// most are a member path (`r.Active`, `{{ r.Name }}`), variable,
    /// binary op, assignment, call, or pipe: evaluated in the statement's
    /// frame without an extra `eval_mode` recursion frame.
    fn eval_value(&mut self, expr: &Expr) -> Result<Value> {
        match &expr.kind {
            ExprKind::Literal(literal) => Ok(literal_to_value(literal)),
            ExprKind::Variable(v) => {
                let value = self.get_variable(v)?;
                if let Value::Function(f) = value {
                    if !f.is_block() {
                        return self.call(Caller::Expr(expr), &f, &[], None, &mut Pipe::new(), expr.span);
                    }
                    return Ok(Value::Function(f));
                }
                Ok(value)
            }
            ExprKind::Member(_) => match self.borrowed_member(expr) {
                Some(Value::Function(f)) if !f.is_block() => {
                    self.call(Caller::Expr(expr), &f, &[], None, &mut Pipe::new(), expr.span)
                }
                Some(value) => Ok(value),
                None => self.eval(expr, false),
            },
            ExprKind::Binary(b) => self.eval_binary(b, expr.span, &mut Pipe::new()),
            ExprKind::Assign(a) if a.op.binary().is_none() => {
                let value = match &a.value.kind {
                    ExprKind::Binary(b) => self.eval_binary(b, a.value.span, &mut Pipe::new())?,
                    ExprKind::Call(call) => self.eval_call(&a.value, call, &mut Pipe::new())?,
                    ExprKind::Pipe(p) => self.eval_pipe(p, &mut Pipe::new())?,
                    _ => self.eval_leaf(&a.value, &mut Pipe::new())?,
                };
                self.set_value(&a.target, value)?;
                Ok(Value::Null)
            }
            ExprKind::Pipe(p) => self.eval_pipe(p, &mut Pipe::new()),
            ExprKind::Call(call) => self.eval_call(expr, call, &mut Pipe::new()),
            _ => self.eval(expr, false),
        }
    }

    /// [`Self::eval`] of a call argument. Literals, variables, and member
    /// paths that are not functions (`r.Name`) are read in the call's frame;
    /// anything else, including every expression that can nest, gets its own
    /// frame.
    #[inline]
    fn eval_arg(&mut self, expr: &Expr) -> Result<Value> {
        match &expr.kind {
            ExprKind::Literal(literal) => Ok(literal_to_value(literal)),
            ExprKind::Variable(v) => {
                let value = self.get_variable(v)?;
                if let Value::Function(f) = value {
                    if !f.is_block() {
                        return self.call(Caller::Expr(expr), &f, &[], None, &mut Pipe::new(), expr.span);
                    }
                    return Ok(Value::Function(f));
                }
                Ok(value)
            }
            ExprKind::Member(_) => match self.borrowed_member(expr) {
                Some(Value::Function(_)) | None => self.eval(expr, false),
                Some(value) => Ok(value),
            },
            _ => self.eval(expr, false),
        }
    }

    /// `Evaluate(node, alias)` of the reference engine.
    pub(crate) fn eval(&mut self, expr: &Expr, alias: bool) -> Result<Value> {
        self.eval_mode(expr, Mode { level: 0, alias }, &mut Pipe::new())
    }

    fn eval_mode<'e>(&mut self, expr: &'e Expr, mode: Mode, pipe: &mut Pipe<'e>) -> Result<Value> {
        self.enter_native(expr.span)?;
        let result = if self.needs_stack_check() {
            scribra_syntax::stack::grow(|| self.eval_mode_inner(expr, mode, pipe))
        } else {
            self.eval_mode_inner(expr, mode, pipe)
        };
        self.leave_native();
        result
    }

    #[inline(never)]
    fn eval_mode_inner<'e>(&mut self, expr: &'e Expr, mode: Mode, pipe: &mut Pipe<'e>) -> Result<Value> {
        let mode = Mode { level: 0, alias: mode.alias };
        match &expr.kind {
            ExprKind::Literal(literal) => Ok(literal_to_value(literal)),
            ExprKind::Variable(_)
            | ExprKind::Member(_)
            | ExprKind::Index(_)
            | ExprKind::This
            | ExprKind::IsEmpty(_) => self.get_path(expr, mode, pipe),
            ExprKind::Nested(_) => self.get_path(expr, mode, &mut Pipe::new()),
            ExprKind::Call(call) => self.eval_call(expr, call, pipe),
            ExprKind::NamedArg(arg) => match &arg.value {
                Some(v) => self.eval_mode(v, Mode { level: 0, alias: false }, pipe),
                None => Ok(Value::Bool(true)),
            },
            ExprKind::Pipe(p) => self.eval_pipe(p, pipe),
            ExprKind::Binary(b) => self.eval_binary(b, expr.span, pipe),
            ExprKind::Unary(u) => self.eval_unary(u, pipe),
            ExprKind::IncDec(i) => {
                let current = self.eval_mode(&i.target, Mode { level: 0, alias: false }, pipe)?;
                let value = ops::unary(self, i.target.span, UnaryOp::Plus, current)?;
                let delta = Value::Int(if i.increment { 1 } else { -1 });
                let updated = ops::binary(
                    self,
                    i.target.span,
                    BinaryOp::Add,
                    i.target.span,
                    value.clone(),
                    i.target.span,
                    delta,
                )?;
                self.set_value(&i.target, updated.clone())?;
                Ok(if i.post { value } else { updated })
            }
            ExprKind::Assign(a) => {
                let value = match a.op.binary() {
                    None => self.eval_mode(&a.value, Mode { level: 0, alias: false }, pipe)?,
                    Some(op) => {
                        let right = self.eval(&a.value, false)?;
                        let left = self.eval(&a.target, false)?;
                        ops::binary(self, expr.span, op, expr.span, left, expr.span, right)?
                    }
                };
                self.set_value(&a.target, value)?;
                Ok(Value::Null)
            }
            ExprKind::Conditional(c) => {
                let condition = self.eval_mode(&c.condition, Mode { level: 0, alias: false }, pipe)?;
                let branch = if convert::to_bool(&condition) { &c.then_value } else { &c.else_value };
                self.eval_mode(branch, Mode { level: 0, alias: false }, pipe)
            }
            ExprKind::Array(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval_mode(item, Mode { level: 0, alias: false }, pipe)?);
                }
                self.check_collection_size(expr.span, values.len())?;
                Ok(Value::Array(self.new_array(values)))
            }
            ExprKind::Object(members) => {
                let object = self.new_object();
                self.push_global_only(object.clone());
                let result = (|| {
                    for member in members {
                        let value = self.eval(&member.value, false)?;
                        let variable = Variable::new(member.key.clone(), VariableScope::Global, member.key_span);
                        self.set_variable(&variable, value, false)?;
                    }
                    Ok(())
                })();
                self.pop_global_only();
                result.map(|()| Value::Object(object))
            }
            ExprKind::InterpolatedString(parts) => {
                let mut stack = [0u8; 128];
                let mut slen = 0usize;
                let mut heap: Option<String> = None;
                let max = self.limits.limit_to_string;
                let short_ok = self.tostr_level == 0 && (max == 0 || max > 32);
                let mut units = 0usize;
                let mut append = |chunk: &str| {
                    if max > 0 {
                        units += crate::context::utf16_len(chunk);
                        if units > max {
                            return Err(RuntimeError::limit(
                                expr.span,
                                format!("Interpolated string exceeds LimitToString `{max}`."),
                            ));
                        }
                    }
                    if let Some(out) = &mut heap {
                        out.push_str(chunk);
                    } else if slen + chunk.len() <= stack.len() {
                        stack[slen..slen + chunk.len()].copy_from_slice(chunk.as_bytes());
                        slen += chunk.len();
                    } else {
                        let mut out = String::with_capacity((slen + chunk.len()).max(256));
                        out.push_str(std::str::from_utf8(&stack[..slen]).unwrap_or_default());
                        out.push_str(chunk);
                        heap = Some(out);
                    }
                    Ok(())
                };
                for part in parts {
                    let value = self.eval(part, false)?;
                    match &value {
                        Value::Null => {}
                        Value::String(s) => append(s)?,
                        Value::Bool(b) if short_ok => append(if *b { "true" } else { "false" })?,
                        Value::Int(i) if short_ok => {
                            let mut buf = [0u8; 20];
                            append(crate::context::format_i64(*i, &mut buf))?;
                        }
                        Value::Double(d) if short_ok => {
                            let mut buf = [0u8; 32];
                            append(scribra_syntax::numfmt::write_f64(*d, &mut buf))?;
                        }
                        Value::Float(f) if short_ok => {
                            let mut buf = [0u8; 32];
                            append(scribra_syntax::numfmt::write_f32(*f, &mut buf))?;
                        }
                        other => {
                            let text = self.to_string_or_empty(other)?;
                            append(&text)?;
                        }
                    }
                }
                Ok(match heap {
                    Some(out) => Value::from(out),
                    None => Value::from(std::str::from_utf8(&stack[..slen]).unwrap_or_default()),
                })
            }
            ExprKind::Interpolation(inner) => self.eval(inner, false),
            ExprKind::Function(decl) => Ok(Value::Function(Function::script(decl.clone()))),
            ExprKind::Error => Err(RuntimeError::new(expr.span, "Invalid expression")),
            ExprKind::Escape(escape) => self.eval_escape(escape, expr.span),
        }
    }

    fn eval_binary<'e>(&mut self, b: &'e BinaryExpr, span: Span, pipe: &mut Pipe<'e>) -> Result<Value> {
        let _ = span;
        let left = self.eval_leaf(&b.left, pipe)?;
        match b.op {
            BinaryOp::And => {
                if !convert::to_bool(&left) {
                    return Ok(Value::Bool(false));
                }
                let right = self.eval_leaf(&b.right, pipe)?;
                Ok(Value::Bool(convert::to_bool(&right)))
            }
            BinaryOp::Or => {
                if convert::to_bool(&left) {
                    return Ok(Value::Bool(true));
                }
                let right = self.eval_leaf(&b.right, pipe)?;
                Ok(Value::Bool(convert::to_bool(&right)))
            }
            op => {
                let right = self.eval_leaf(&b.right, pipe)?;
                ops::binary(self, b.op_span, op, b.left.span, left, b.right.span, right)
            }
        }
    }

    fn eval_unary<'e>(&mut self, u: &'e UnaryExpr, pipe: &mut Pipe<'e>) -> Result<Value> {
        match u.op {
            UnaryOp::FunctionAlias => self.eval_mode(&u.operand, Mode { level: 0, alias: true }, pipe),
            op => {
                let value = self.eval_mode(&u.operand, Mode { level: 0, alias: false }, pipe)?;
                // The reference engine reports unary errors at the operand.
                ops::unary(self, u.operand.span, op, value)
            }
        }
    }

    fn eval_pipe<'e>(&mut self, p: &'e PipeExpr, pipe: &mut Pipe<'e>) -> Result<Value> {
        // `x | ns.fn`: a member path naming a function is called with the
        // piped value, what evaluating it with `x` pending below does
        if let ExprKind::Member(_) = &p.to.kind
            && let Some(Value::Function(f)) = self.borrowed_member(&p.to)
            && !f.is_block()
        {
            return self.call(Caller::Expr(&p.to), &f, &[], Some(&p.from), pipe, p.to.span);
        }
        let depth = pipe.len();
        pipe.push(&p.from);
        let evaluated = match &p.to.kind {
            // `x | fn args`: the call as `eval_mode` would make it
            ExprKind::Call(call) => self.eval_call(&p.to, call, pipe),
            _ => self.eval_mode(&p.to, Mode { level: 0, alias: false }, pipe),
        };
        let result = match evaluated {
            Ok(value) => value,
            Err(e) => {
                pipe.truncate(depth);
                return Err(e);
            }
        };
        let pending = pipe.len() > depth && pipe.last().is_some_and(|e| std::ptr::eq(e, &p.from));
        if pending {
            if let Value::Function(f) = result
                && !f.is_block()
            {
                let from = pipe.pop();
                return self.call(Caller::Expr(&p.to), &f, &[], from, pipe, p.to.span);
            }
            pipe.truncate(depth);
            return Err(RuntimeError::new(
                p.to.span,
                format!("Pipe expression destination `{}` is not a valid function ", expr_to_string(&p.to)),
            ));
        }
        Ok(result)
    }

    fn eval_call<'e>(&mut self, expr: &'e Expr, call: &'e CallExpr, pipe: &mut Pipe<'e>) -> Result<Value> {
        // the usual target, a function's name or path, read in this frame;
        // what `eval(target, true)` gives for it (functions are not called)
        let found = match &call.target.kind {
            ExprKind::Variable(v) => self.with_variable(v, |_, value| value.clone())?,
            ExprKind::Member(_) => self.borrowed_member(&call.target),
            _ => None,
        };
        let target = match found {
            Some(value) => value,
            None => self.eval(&call.target, true)?,
        };
        if target.is_null() {
            if self.options.relaxed_function_access {
                return Ok(Value::Null);
            }
            return Err(RuntimeError::new(
                call.target.span,
                format!("The function `{}` was not found", expr_to_string(&call.target)),
            ));
        }
        let from = pipe.pop();
        match target {
            // moved, not cloned: builtins are shared by every render
            Value::Function(f) if !f.is_block() => self.call(Caller::Expr(expr), &f, &call.args, from, pipe, expr.span),
            ref other => {
                let _ = self.block_delegates.pop();
                if from.is_some() {
                    return Err(RuntimeError::new(
                        expr.span,
                        format!(
                            "Pipe expression destination `{}` is not a valid function ",
                            expr_to_string(&call.target)
                        ),
                    ));
                }
                let shown = ops::display_for_error(self, other);
                Err(RuntimeError::new(expr.span, format!("Invalid target function `{shown}` ({})", other.type_name())))
            }
        }
    }

    // ------------------------------------------------------------------
    // Variable paths
    // ------------------------------------------------------------------

    /// `GetValue(target)` of the reference engine: reads a variable path at
    /// `mode.level + 1` and auto-calls functions.
    #[inline(never)]
    fn get_path<'e>(&mut self, expr: &'e Expr, mode: Mode, pipe: &mut Pipe<'e>) -> Result<Value> {
        let level = mode.level + 1;
        let inner = Mode { level, alias: mode.alias };
        // the common case first, returned as it is: a member path that is
        // not a function (functions go on to be called below)
        let borrowed = match &expr.kind {
            ExprKind::Member(_) => self.borrowed_member(expr),
            _ => None,
        };
        let value = match (borrowed, &expr.kind) {
            (Some(value @ Value::Function(_)), _) => value,
            (Some(value), _) => return Ok(value),
            (None, ExprKind::Member(m)) => self.get_member_slow(expr, m, inner)?,
            (None, kind) => self.get_path_value(expr, kind, inner)?,
        };
        let allow_call = !mode.alias || level > 1;
        match value {
            Value::Function(f) if allow_call && !f.is_block() => {
                let from = if level == 1 { pipe.pop() } else { None };
                self.call(Caller::Expr(expr), &f, &[], from, pipe, expr.span)
            }
            value => Ok(value),
        }
    }

    /// The value of a path that is not a member expression (see
    /// [`Self::get_path`]), before functions are called.
    fn get_path_value(&mut self, expr: &Expr, kind: &ExprKind, inner: Mode) -> Result<Value> {
        Ok(match kind {
            ExprKind::Variable(v) => self.get_variable(v)?,
            ExprKind::This => Value::Object(self.current_global()),
            ExprKind::Nested(inner_expr) => self.eval(inner_expr, false)?,
            ExprKind::Member(m) => self.get_member(expr, m, inner)?,
            ExprKind::IsEmpty(e) => {
                let target = self.get_path(&e.target, inner, &mut Pipe::new())?;
                if target.is_null() && !self.options.relaxed_member_access {
                    return Err(RuntimeError::new(
                        e.member.span,
                        format!(
                            "Object `{}` is null. Cannot access member: {}",
                            expr_to_string(&e.target),
                            expr_to_string(expr)
                        ),
                    ));
                }
                convert::is_empty(&target)
            }
            ExprKind::Index(i) => self.get_index(i, inner, None)?,
            _ => self.eval(expr, false)?,
        })
    }

    fn get_member(&mut self, expr: &Expr, m: &MemberExpr, mode: Mode) -> Result<Value> {
        if let Some(value) = self.borrowed_member(expr) {
            return Ok(value);
        }
        self.get_member_slow(expr, m, mode)
    }

    /// [`Self::get_member`] when the path cannot be borrowed.
    fn get_member_slow(&mut self, expr: &Expr, m: &MemberExpr, mode: Mode) -> Result<Value> {
        if let Some(state) = computed_loop_member(m)
            && let Some(value) = self.loop_member(state, &m.member, expr.span)?
        {
            return Ok(value);
        }
        let target = self.get_path(&m.target, mode, &mut Pipe::new())?;
        if target.is_null() {
            if self.options.relaxed_target_access || m.optional {
                return Ok(Value::Null);
            }
            if !self.options.relaxed_member_access {
                return Err(RuntimeError::new(
                    m.member.span,
                    format!(
                        "Object `{}` is null. Cannot access member: {}",
                        expr_to_string(&m.target),
                        expr_to_string(expr)
                    ),
                ));
            }
            return Err(RuntimeError::new(
                m.member.span,
                format!("Cannot get the member {} for a null object.", expr_to_string(expr)),
            ));
        }
        match self.member_value(&target, &m.member.name, m.member.span)? {
            Some(v) => Ok(v),
            None => {
                if !self.options.relaxed_member_access {
                    return Err(RuntimeError::new(
                        m.member.span,
                        format!("Cannot get member with name {}.", m.member.name),
                    ));
                }
                Ok(Value::Null)
            }
        }
    }

    /// `variable.a.b...` read without cloning the intermediate values: the
    /// root is borrowed from its scope, sealed objects are read without a
    /// lock, and only the final value is cloned. Threads rendering over one
    /// shared model then write no shared reference count for the steps of
    /// a path. `None` (use the general path) unless every step is a member
    /// of an object that exists and every value before the last is an
    /// object: functions (which the general path calls), missing members
    /// (which follow the access options), and members of other values
    /// (`size`, dates) all go through [`Self::get_member`]'s general path.
    fn borrowed_member(&self, expr: &Expr) -> Option<Value> {
        // Single-step `var.member` (the vast majority of accesses, e.g.
        // `row.id`, `product.name`, `string.upcase`): skip the array build,
        // reverse, and recursive walk.
        if let ExprKind::Member(m) = &expr.kind
            && let ExprKind::Variable(root) = &m.target.kind
        {
            if computed_loop_member(m).is_some() {
                return None;
            }
            let name = &*m.member.name;
            return self
                .with_variable(root, |scope, value| get_single_member(self, value, name, scope))
                .ok()
                .flatten()
                .flatten();
        }
        const MAX_STEPS: usize = 8;
        let mut names: [&str; MAX_STEPS] = [""; MAX_STEPS];
        let mut count = 0;
        let mut current = expr;
        let root = loop {
            match &current.kind {
                ExprKind::Member(m) => {
                    if count == MAX_STEPS {
                        return None;
                    }
                    names[count] = &m.member.name;
                    count += 1;
                    current = &m.target;
                }
                ExprKind::Variable(v) => break v,
                _ => return None,
            }
        };
        let names = &mut names[..count];
        names.reverse();
        self.with_variable(root, |scope, value| walk_members(self, value, names, scope)).ok().flatten().flatten()
    }

    /// Reads a named member of any value (`None` when it does not exist).
    pub fn member_value(&mut self, target: &Value, name: &str, span: Span) -> Result<Option<Value>> {
        Ok(match target {
            Value::Object(o) => o.get(name),
            Value::Array(a) => {
                if name == "size" {
                    Some(Value::from(a.len()))
                } else {
                    a.get_member(name)
                }
            }
            Value::Range(r) => (name == "size").then(|| r.count()),
            Value::String(s) => (name == "size").then(|| Value::from(crate::context::utf16_len(s))),
            Value::DateTime(d) => datetime_member(*d, name),
            Value::TimeSpan(t) => timespan_member(*t, name),
            Value::Bool(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::BigInt(_)
            | Value::Char(_)
            | Value::Double(_)
            | Value::Float(_)
            | Value::Decimal(_) => {
                if !self.options.relaxed_member_access {
                    let shown = ops::display_for_error(self, target);
                    let name = ops::error_text(name);
                    return Err(RuntimeError::new(
                        span,
                        format!(
                            "Cannot get or set a member on the primitive `{shown}/{}` when accessing member: {name}",
                            target.type_name()
                        ),
                    ));
                }
                Some(Value::Null)
            }
            // the field that holds the number of a .NET enum
            Value::DateEnum(e) => (name == "value__").then(|| Value::from(e.number())),
            Value::Null | Value::Empty | Value::Function(_) => None,
        })
    }

    fn get_index(&mut self, i: &IndexExpr, mode: Mode, set: Option<Value>) -> Result<Value> {
        // Fast path for `$0`, `$1`, ...: read directly from the current
        // script-function frame's pending arguments without materializing `$`.
        if set.is_none()
            && let ExprKind::Variable(v) = &i.target.kind
            && v.is_arguments()
            && let ExprKind::Literal(Literal::Int(idx)) = &i.index.kind
            && let Some(val) = self.fast_local_arg(*idx)
        {
            return Ok(val);
        }
        let setter = set.is_some();
        let target = self.get_path(&i.target, mode, &mut Pipe::new())?;
        let target_text = || expr_to_string(&i.target);
        let this_text = || format!("{}[{}]", expr_to_string(&i.target), expr_to_string(&i.index));
        if target.is_null() {
            if !setter && (self.options.relaxed_target_access || has_null_conditional(&i.target)) {
                return Ok(Value::Null);
            }
            return Err(RuntimeError::new(
                i.target.span,
                format!("Object `{}` is null. Cannot access indexer: {}", target_text(), this_text()),
            ));
        }
        let index = self.eval(&i.index, false)?;
        if index.is_null() {
            if self.options.null_indexer {
                return Ok(Value::Null);
            }
            return Err(RuntimeError::new(
                i.index.span,
                format!("Cannot access target `{}` with a null indexer: {}", target_text(), this_text()),
            ));
        }
        let use_members = match &target {
            Value::Object(_) | Value::Empty => true,
            Value::Array(_) | Value::Range(_) => matches!(index, Value::String(_)),
            Value::String(_) => false,
            Value::Bool(_)
            | Value::Int(_)
            | Value::Long(_)
            | Value::BigInt(_)
            | Value::Char(_)
            | Value::Double(_)
            | Value::Float(_)
            | Value::Decimal(_) => false,
            _ => true,
        };
        if use_members {
            // a string key within the string limit is borrowed, not copied
            let key = match self.plain_str(&index) {
                Some(text) => std::borrow::Cow::Borrowed(text),
                None => std::borrow::Cow::Owned(self.to_string_or_empty(&index)?),
            };
            if let Some(value) = set {
                let ok = match &target {
                    Value::Object(o) => o.set(&*key, value).is_ok(),
                    Value::Array(a) => key != "size" && a.set_member(&key, value).is_ok(),
                    Value::Empty => {
                        return Err(RuntimeError::new(i.index.span, "Cannot set a property on the empty object"));
                    }
                    _ => false,
                };
                if !ok {
                    let key = ops::error_text(&key);
                    return Err(RuntimeError::new(
                        i.index.span,
                        format!(
                            "Cannot set a value for the readonly member `{key}` in the indexer: {}['{key}']",
                            target_text()
                        ),
                    ));
                }
                return Ok(Value::Null);
            }
            return match self.member_value(&target, &key, i.index.span)? {
                Some(v) => Ok(v),
                None if !self.options.relaxed_member_access => Err(RuntimeError::new(
                    i.index.span,
                    format!("Cannot access target `{}` with an indexer: {}", target_text(), expr_to_string(&i.index)),
                )),
                None => Ok(Value::Null),
            };
        }
        let mut idx = i64::from(convert::to_int(i.index.span, &index)?);
        let length = match &target {
            Value::Array(a) => a.len() as i64,
            Value::Range(r) => r.len() as i64,
            Value::String(s) => crate::context::utf16_len(s) as i64,
            primitive => {
                let shown = ops::display_for_error(self, primitive);
                return Err(RuntimeError::new(
                    i.target.span,
                    format!("Cannot use the {} primitive `{shown}` as a list.", primitive.type_name()),
                ));
            }
        };
        if idx < 0 {
            idx += length;
        }
        if !self.options.relaxed_indexer_access && (idx < 0 || idx >= length) {
            return Err(RuntimeError::new(
                i.index.span,
                format!(
                    "The index {idx} is out of bounds [0, {length}] on the `{}` with the indexer: {}",
                    target_text(),
                    expr_to_string(&i.index)
                ),
            ));
        }
        if idx < 0 {
            return Ok(Value::Null);
        }
        let idx = idx as usize;
        match (&target, set) {
            (Value::Array(a), Some(value)) => {
                if idx >= a.len() {
                    // growing by index: the collection budget, then a size any
                    // vector can hold, so a huge index fails instead of aborting
                    self.check_collection_size(i.index.span, idx.saturating_add(1))?;
                    if idx >= isize::MAX as usize / std::mem::size_of::<Value>() {
                        return Err(RuntimeError::limit(
                            i.index.span,
                            format!("The collection size `{}` exceeds the maximum supported length.", idx as u64 + 1),
                        ));
                    }
                }
                let readonly = a.is_readonly();
                a.set(idx, value).map_err(|_| {
                    if readonly {
                        RuntimeError::new(i.index.span, "Collection is read-only.")
                    } else {
                        RuntimeError::limit(
                            i.index.span,
                            format!("The collection size `{}` cannot be allocated.", idx as u64 + 1),
                        )
                    }
                })?;
                Ok(Value::Null)
            }
            (Value::String(_), Some(_)) => {
                Err(RuntimeError::new(i.index.span, "Cannot replace a character in a string"))
            }
            (Value::Range(_), Some(_)) => Err(RuntimeError::new(i.index.span, "Collection is read-only.")),
            (Value::Array(a), None) => Ok(a.get(idx).unwrap_or_default()),
            (Value::Range(r), None) => Ok(r.get(idx).unwrap_or_default()),
            (Value::String(s), None) => {
                // the UTF-16 unit at `idx`, without collecting the string
                let unit =
                    if s.is_ascii() { s.as_bytes().get(idx).map(|&b| u16::from(b)) } else { s.encode_utf16().nth(idx) };
                match unit {
                    Some(unit) => Ok(Value::from(String::from_utf16_lossy(&[unit]))),
                    None => Err(RuntimeError::new(
                        i.target.span,
                        "Unexpected exception while accessing target expression: Index was outside the bounds of the array.",
                    )),
                }
            }
            _ => Ok(Value::Null),
        }
    }

    /// `SetValue(target, value)` of the reference engine.
    pub(crate) fn set_value(&mut self, target: &Expr, value: Value) -> Result<()> {
        let mode = Mode { level: 1, alias: false };
        match &target.kind {
            ExprKind::Variable(v) => self.set_variable(v, value, false),
            ExprKind::Member(m) => {
                let object = self.get_path(&m.target, mode, &mut Pipe::new())?;
                if object.is_null() {
                    return Err(RuntimeError::new(
                        m.member.span,
                        format!(
                            "Object `{}` is null. Cannot access member: {}",
                            expr_to_string(&m.target),
                            expr_to_string(target)
                        ),
                    ));
                }
                let name = &m.member.name;
                let ok = match &object {
                    Value::Object(o) => o.set_shared(name, value, false).is_ok(),
                    Value::Array(a) => &**name != "size" && a.set_member(name, value).is_ok(),
                    Value::Empty => {
                        return Err(RuntimeError::new(m.member.span, "Cannot set a property on the empty object"));
                    }
                    Value::Bool(_)
                    | Value::Int(_)
                    | Value::Long(_)
                    | Value::BigInt(_)
                    | Value::Char(_)
                    | Value::Double(_)
                    | Value::Float(_)
                    | Value::Decimal(_) => {
                        let shown = ops::display_for_error(self, &object);
                        let name = ops::error_text(name);
                        return Err(RuntimeError::new(
                            m.member.span,
                            format!(
                                "Cannot get or set a member on the primitive `{shown}/{}` when accessing member: {name}",
                                object.type_name()
                            ),
                        ));
                    }
                    _ => false,
                };
                if !ok {
                    return Err(RuntimeError::new(
                        m.member.span,
                        format!("Cannot set a value for the readonly member: {}", expr_to_string(target)),
                    ));
                }
                Ok(())
            }
            ExprKind::Index(i) => self.get_index(i, mode, Some(value)).map(|_| ()),
            ExprKind::Nested(inner) => self.set_value(inner, value),
            ExprKind::This => Err(RuntimeError::new(target.span, "Cannot set this variable")),
            ExprKind::IsEmpty(_) => Err(RuntimeError::new(target.span, "The `.empty?` property cannot be set")),
            _ => Err(RuntimeError::new(target.span, "Unsupported target expression for assignment.")),
        }
    }

    // ------------------------------------------------------------------
    // Calls
    // ------------------------------------------------------------------

    fn call<'e>(
        &mut self,
        caller: Caller<'e>,
        function: &Function,
        args: &'e [Expr],
        pipe_from: Option<&'e Expr>,
        pipe_rest: &mut Pipe<'e>,
        call_span: Span,
    ) -> Result<Value> {
        let has_pipe = pipe_from.is_some();
        // the piped value first, then the written arguments (no vector: a call is hot)
        let all = || pipe_from.into_iter().chain(args.iter());
        let all_len = args.len() + usize::from(has_pipe);
        if let FunctionKind::Host(host) = &*function.0
            && host.signature.var_params == VarParams::None
            && all_len >= function.required_count()
            && all_len <= host.signature.params.len()
            && host.signature.params.len() <= 16
            && all().all(is_positional)
        {
            return self.call_host_positional(caller, function, &host.signature, pipe_from, args, pipe_rest, call_span);
        }
        if let FunctionKind::Script { decl } = &*function.0
            && let Some(params) = &decl.params
            && function.var_params() == VarParams::None
            && all_len >= function.required_count()
            && all_len <= params.len()
            && params.len() <= 16
            && all().all(is_positional)
        {
            return self.call_script_positional(caller, function, decl, params, pipe_from, args, pipe_rest, call_span);
        }
        let param_count = function.param_count();
        let var_params = function.var_params();
        let (mut values, mut spans) = self.take_arg_buffers(all_len.max(param_count));
        let mut named: Option<Object> = None;
        let mut mask: u32 = 0;

        // All the `^` expansions of a call share one loop budget.
        let expands = all().any(is_expanded);
        if expands {
            self.enter_loop_scope();
        }
        for (position, argument) in all().enumerate() {
            let mut index = values.len();
            let mut value_expr: &Expr = argument;
            if let ExprKind::NamedArg(named_arg) = &argument.kind {
                let name = &named_arg.name.name;
                let found = function.param_index(name);
                if var_params != VarParams::None && found.is_none() {
                    let value = match &named_arg.value {
                        Some(v) => self.eval(v, false)?,
                        None => Value::Bool(true),
                    };
                    named.get_or_insert_with(Object::new).insert(name.clone(), value);
                    continue;
                }
                index = found.unwrap_or(values.len());
                if let Some(v) = &named_arg.value {
                    value_expr = v;
                }
            }
            // Host (.NET-delegate) functions look up their parameter info
            // before the argument is evaluated; past the last parameter the
            // lookup itself fails.
            if !function.is_script() && var_params == VarParams::None && index >= param_count {
                return Err(surplus_argument(caller.span(), param_count));
            }
            let value = if let ExprKind::NamedArg(named_arg) = &argument.kind {
                if named_arg.value.is_none() { Value::Bool(true) } else { self.eval(value_expr, false)? }
            } else if position == 0 && has_pipe {
                // The pipe source sees the rest of the pending pipe stack.
                self.eval_mode(argument, Mode { level: 0, alias: false }, pipe_rest)?
            } else {
                self.eval_arg(argument)?
            };
            if is_expanded(argument) {
                let items = match &value {
                    Value::Array(a) => Some(a.to_vec()),
                    Value::Range(r) => Some(self.materialize_range(argument.span, r)?),
                    Value::String(s) => Some(s.chars().map(Value::Char).collect()),
                    Value::Object(o) if !o.is_pair() => {
                        Some(o.entries().into_iter().map(|(key, value)| self.new_pair(key, value)).collect())
                    }
                    _ => None,
                };
                if let Some(items) = items {
                    for item in items {
                        self.step_loop_internal(caller.span(), 1)?;
                        if !function.is_script() && var_params == VarParams::None && values.len() >= param_count {
                            return Err(surplus_argument(caller.span(), param_count));
                        }
                        let kind = function.param_kind(values.len());
                        let converted = self.convert_arg(call_span, item, kind)?;
                        self.set_argument(function, &mut values, &mut mask, index, converted, param_count);
                        spans.push(argument.span);
                        index += 1;
                    }
                    continue;
                }
            }
            let kind = function.param_kind(index);
            let converted = self.convert_arg(argument.span, value, kind)?;
            self.set_argument(function, &mut values, &mut mask, index, converted, param_count);
            while spans.len() < values.len() {
                spans.push(argument.span);
            }
            if index < spans.len() {
                spans[index] = argument.span;
            }
        }
        if expands {
            self.exit_loop_scope();
        }

        if var_params != VarParams::Direct && param_count > 0 {
            let start = values.len();
            self.fill_optional(function, &mut values, &mut mask, start, param_count - 1);
        }
        check_required(function, mask, caller.span(), || caller.display())?;
        let after = Span::new(caller.span().end, caller.span().end);
        if var_params == VarParams::None && values.len() > param_count {
            let span = if !values.is_empty() && values.len() <= all_len {
                all().nth(values.len() - 1).map_or(after, |e| e.span)
            } else {
                after
            };
            return Err(RuntimeError::new(
                span,
                format!(
                    "Invalid number of arguments `{}` passed to `{}` while expecting `{param_count}` arguments",
                    values.len(),
                    caller.display()
                ),
            ));
        }
        spans.resize(values.len(), call_span);
        let result = self.call_with_values(caller, function, values, spans, named, call_span);
        self.flow = Flow::None;
        result
    }

    /// [`Self::call`] of a host function given exactly one plain value per
    /// parameter (no named, expanded or variadic arguments): what the general
    /// binding does in that case, without its bookkeeping.
    #[allow(clippy::too_many_arguments)]
    fn call_host_positional<'e>(
        &mut self,
        caller: Caller<'e>,
        function: &Function,
        signature: &Signature,
        pipe_from: Option<&'e Expr>,
        args: &'e [Expr],
        pipe_rest: &mut Pipe<'e>,
        call_span: Span,
    ) -> Result<Value> {
        let count = signature.params.len();
        let (mut values, mut spans) = self.take_arg_buffers(count);
        for (position, argument) in pipe_from.into_iter().chain(args.iter()).enumerate() {
            let value = if position == 0 && pipe_from.is_some() {
                // The pipe source sees the rest of the pending pipe stack.
                self.eval_mode(argument, Mode { level: 0, alias: false }, pipe_rest)?
            } else {
                self.eval_arg(argument)?
            };
            let converted = self.convert_arg(argument.span, value, signature.params[position].kind)?;
            values.push(converted);
            spans.push(argument.span);
        }
        for param in &signature.params[values.len()..] {
            values.push(param.default.clone().unwrap_or(Value::Null));
            spans.push(call_span);
        }
        let result = self.call_with_values(caller, function, values, spans, None, call_span);
        self.flow = Flow::None;
        result
    }

    /// Positional fast path for script functions (`func add(a, b)`): skips
    /// named-argument bookkeeping, bitmasks, `Vec::resize`, and `convert_arg`
    /// (script parameters are always `ParamKind::Any`).
    #[allow(clippy::too_many_arguments)]
    fn call_script_positional<'e>(
        &mut self,
        caller: Caller<'e>,
        function: &Function,
        decl: &Arc<FunctionDecl>,
        params: &[Param],
        pipe_from: Option<&'e Expr>,
        args: &'e [Expr],
        pipe_rest: &mut Pipe<'e>,
        call_span: Span,
    ) -> Result<Value> {
        let count = params.len();
        let (mut values, mut spans) = self.take_arg_buffers(count);
        for (position, argument) in pipe_from.into_iter().chain(args.iter()).enumerate() {
            let value = if position == 0 && pipe_from.is_some() {
                self.eval_mode(argument, Mode { level: 0, alias: false }, pipe_rest)?
            } else {
                self.eval_arg(argument)?
            };
            values.push(value);
            spans.push(argument.span);
        }
        for i in values.len()..count {
            values.push(function.param_default(i).unwrap_or(Value::Null));
            spans.push(call_span);
        }
        let block = self.block_delegates.pop();
        let caller_span = caller.span();
        self.enter_recursive(caller_span, &|| caller.display())?;
        let result = self.invoke_script(function, decl, values, spans, None, block);
        self.exit_recursive();
        self.flow = Flow::None;
        result
    }

    fn set_argument(
        &mut self,
        function: &Function,
        values: &mut Vec<Value>,
        mask: &mut u32,
        index: usize,
        value: Value,
        param_count: usize,
    ) {
        if index > values.len() {
            let start = values.len();
            self.fill_optional(function, values, mask, start, index);
        }
        if index < param_count {
            *mask |= 1u32.wrapping_shl(index as u32);
        }
        if function.var_params() == VarParams::LastParameter && param_count > 0 && index >= param_count - 1 {
            let last = param_count - 1;
            if values.len() <= last {
                values.resize(last + 1, Value::Null);
            }
            let rest = match &values[last] {
                Value::Array(a) => a.clone(),
                _ => {
                    let a = self.new_array(Vec::new());
                    values[last] = Value::Array(a.clone());
                    a
                }
            };
            let _ = rest.push(value);
        } else {
            if values.len() <= index {
                values.resize(index + 1, Value::Null);
            }
            values[index] = value;
        }
    }

    fn fill_optional(
        &mut self,
        function: &Function,
        values: &mut Vec<Value>,
        mask: &mut u32,
        start: usize,
        end: usize,
    ) {
        let count = function.param_count();
        if count == 0 {
            return;
        }
        let max_index = count - 1;
        let end = end.min(max_index);
        let rest_index = (function.var_params() == VarParams::LastParameter).then_some(max_index);
        for i in start..=end {
            if values.len() <= i {
                values.resize(i + 1, Value::Null);
            }
            if let Some(default) = function.param_default(i) {
                values[i] = default;
                *mask |= 1u32.wrapping_shl(i as u32);
            } else {
                values[i] = if Some(i) == rest_index { Value::Array(self.new_array(Vec::new())) } else { Value::Null };
            }
        }
    }

    /// Converts an argument per the parameter kind of a host function.
    fn convert_arg(&mut self, span: Span, value: Value, kind: ParamKind) -> Result<Value> {
        let unable = |value: &Value, to: &str| {
            RuntimeError::new(span, format!("Unable to convert type `{}` to `{to}`", value.type_name()))
        };
        Ok(match kind {
            ParamKind::Any => value,
            ParamKind::String | ParamKind::OptionalString => match value {
                Value::String(_) | Value::Null => value,
                other => match self.to_string(&other)? {
                    Some(s) => Value::from(s),
                    None => Value::Null,
                },
            },
            ParamKind::Int => Value::Int(i64::from(convert::to_int(span, &value)?)),
            ParamKind::Long => match &value {
                Value::Null => Value::Int(0),
                Value::String(_)
                | Value::Array(_)
                | Value::Object(_)
                | Value::Function(_)
                | Value::Range(_)
                | Value::DateTime(_)
                | Value::TimeSpan(_)
                | Value::Empty => return Err(unable(&value, "long")),
                other => Value::Int(convert::to_long(span, other).map_err(|_| unable(other, "long"))?),
            },
            ParamKind::Double => match &value {
                Value::Null => Value::Double(0.0),
                Value::Bool(_)
                | Value::Int(_)
                | Value::Long(_)
                | Value::BigInt(_)
                | Value::Double(_)
                | Value::Float(_)
                | Value::Decimal(_) => Value::Double(convert::to_double_opt(&value).unwrap_or(0.0)),
                other => return Err(unable(other, "double")),
            },
            ParamKind::Bool => Value::Bool(convert::to_bool(&value)),
            // `TemplateContext.ToList`: lists pass through, any other
            // enumerable is copied (strings by character, objects by
            // key/value pair).
            ParamKind::List => match value {
                Value::Null | Value::Array(_) => value,
                Value::Range(r) => {
                    let items = self.materialize_range(span, &r)?;
                    Value::Array(self.new_array(items))
                }
                Value::String(s) => Value::Array(self.new_array(s.chars().map(Value::Char).collect())),
                Value::Object(o) if !o.is_pair() => {
                    let pairs = o.entries().into_iter().map(|(key, value)| self.new_pair(key, value)).collect();
                    Value::Array(self.new_array(pairs))
                }
                Value::Empty => Value::Array(self.new_array(Vec::new())),
                _ => {
                    return Err(RuntimeError::new(
                        span,
                        "Unexpected list value. Expecting an array, list or iterator. Unable to convert to a list.",
                    ));
                }
            },
            // a `{key, value}` pair is neither a sequence nor a dictionary
            ParamKind::Enumerable => match value {
                Value::Null | Value::Array(_) | Value::Range(_) | Value::String(_) => value,
                Value::Object(ref o) if !o.is_pair() => value,
                other => return Err(unable(&other, "IEnumerable")),
            },
            ParamKind::Dictionary => match value {
                Value::Null => value,
                Value::Object(ref o) if !o.is_pair() => value,
                other => return Err(unable(&other, "IDictionary<string, Object>")),
            },
            ParamKind::Object => match value {
                Value::Null | Value::Object(_) | Value::Empty => value,
                other => return Err(unable(&other, "object")),
            },
            ParamKind::Function => match value {
                Value::Null | Value::Function(_) => value,
                other => return Err(unable(&other, "function")),
            },
            ParamKind::DateTime => match value {
                Value::Null | Value::DateTime(_) => value,
                other => return Err(unable(&other, "DateTime")),
            },
            ParamKind::TimeSpan => match value {
                Value::Null | Value::TimeSpan(_) => value,
                other => return Err(unable(&other, "TimeSpan")),
            },
        })
    }

    fn call_with_values(
        &mut self,
        caller: Caller<'_>,
        function: &Function,
        values: Vec<Value>,
        spans: Vec<Span>,
        named: Option<Object>,
        call_span: Span,
    ) -> Result<Value> {
        let block = self.block_delegates.pop();
        let caller_span = caller.span();
        self.enter_recursive(caller_span, &|| caller.display())?;
        let result = match &*function.0 {
            FunctionKind::Host(host) => {
                check_non_null(function, &host.signature, &values, caller_span)?;
                let mut args = Args::new(values, spans, named, call_span);
                let result = host
                    .invoke(self, &mut args)
                    .map_err(|e| relocate_argument_error(function, &args, e).at(call_span).in_source(&self.source));
                let (values, spans) = args.into_buffers();
                self.return_arg_buffers(values, spans);
                result
            }
            FunctionKind::Script { decl } => self.invoke_script(function, decl, values, spans, named, block),
            FunctionKind::Block { .. } => {
                self.return_arg_buffers(values, spans);
                Ok(Value::Null)
            }
        };
        self.exit_recursive();
        result
    }

    // kept out of `call_with_values`, so that host calls do not pay for
    // its frame
    #[inline(never)]
    fn invoke_script(
        &mut self,
        function: &Function,
        decl: &Arc<FunctionDecl>,
        values: Vec<Value>,
        spans: Vec<Span>,
        named: Option<Object>,
        block: Option<Function>,
    ) -> Result<Value> {
        let vars = decl.params.as_ref().map(|params| {
            let obj = self.take_vars_object();
            for (i, param) in params.iter().enumerate() {
                let _ = obj.set_shared(&param.name.name, values.get(i).cloned().unwrap_or_default(), false);
            }
            obj
        });
        self.push_function_with_args(vars, !decl.is_anonymous(), values, spans, named, block);
        // a function called from its own file (the usual case) keeps the
        // current source: no reference count to touch
        let previous_source =
            (!self.source.ptr_eq(&decl.source)).then(|| std::mem::replace(&mut self.source, decl.source.clone()));
        let result = (|| {
            if let Some(name) = &decl.name
                && name.scope == VariableScope::Local
            {
                self.set_variable(name, Value::Function(function.clone()), false)?;
            }
            match &decl.body {
                FunctionBody::Block(body) => self.eval_block(body),
                FunctionBody::Expr(stmt) => self.eval_stmt(stmt),
            }
        })();
        if let Some(previous) = previous_source {
            self.source = previous;
        }
        self.pop_function();
        result.map_err(|e| e.in_source(&decl.source))
    }
}

/// Single-step member lookup (see `Context::borrowed_member`).
#[inline]
fn get_single_member(ctx: &Context<'_>, value: &Value, name: &str, scope: Option<&Object>) -> Option<Value> {
    let Value::Object(object) = value else { return None };
    if let Some(member) = object.host_member(name) {
        return member;
    }
    let hint = ctx.member_hint(name);
    match object.sealed_get_hinted(name, hint) {
        Some(member) => member.cloned(),
        None if scope.is_some_and(|s| object.ptr_eq(s)) => None,
        None => object.get_hinted(name, hint),
    }
}

/// Follows `names` from `value` through objects (see
/// `Context::borrowed_member`): sealed objects are borrowed; others are
/// read with [`Object::get`], which clones the member and releases the
/// object's lock at once, as the general path does. `scope` is the object
/// whose lock the caller holds, if any: reading it again could wait on a writer
/// queued behind that lock, so it is left to the general path. `None` when
/// a step is not an object member that exists, or reaches a function
/// before the last step.
fn walk_members(ctx: &Context<'_>, value: &Value, names: &[&str], scope: Option<&Object>) -> Option<Value> {
    let Some((name, rest)) = names.split_first() else {
        return Some(value.clone());
    };
    let Value::Object(object) = value else { return None };
    // a host object (ADR 0024): the member alone, from the host
    if let Some(member) = object.host_member(name) {
        let member = member?;
        if rest.is_empty() {
            return Some(member);
        }
        return (!matches!(member, Value::Function(_))).then(|| walk_members(ctx, &member, rest, scope)).flatten();
    }
    let hint = ctx.member_hint(name);
    let next = match object.sealed_get_hinted(name, hint) {
        Some(member) => member?,
        None if scope.is_some_and(|scope| object.ptr_eq(scope)) => return None,
        None => {
            let member = object.get_hinted(name, hint)?;
            if rest.is_empty() {
                // already a clone: return it rather than cloning it again
                return Some(member);
            }
            return (!matches!(member, Value::Function(_))).then(|| walk_members(ctx, &member, rest, scope)).flatten();
        }
    };
    if matches!(next, Value::Function(_)) && !rest.is_empty() {
        return None;
    }
    walk_members(ctx, next, rest, scope)
}

fn has_null_conditional(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Member(m) => m.optional || has_null_conditional(&m.target),
        ExprKind::Index(i) => has_null_conditional(&i.target),
        _ => false,
    }
}

/// The members the reference engine's accessors expose on non-object
/// values, in its enumeration order (`object.keys`, `array.map`).
pub fn builtin_member_names(value: &Value) -> &'static [&'static str] {
    match value {
        Value::String(_) | Value::Array(_) | Value::Range(_) => &["size"],
        Value::DateTime(_) => &[
            "date",
            "day",
            "day_of_week",
            "day_of_year",
            "hour",
            "kind",
            "millisecond",
            "microsecond",
            "nanosecond",
            "minute",
            "month",
            "second",
            "ticks",
            "time_of_day",
            "year",
        ],
        Value::TimeSpan(_) => &[
            "ticks",
            "days",
            "hours",
            "milliseconds",
            "microseconds",
            "nanoseconds",
            "minutes",
            "seconds",
            "total_days",
            "total_hours",
            "total_milliseconds",
            "total_microseconds",
            "total_nanoseconds",
            "total_minutes",
            "total_seconds",
        ],
        Value::DateEnum(_) => &["value__"],
        _ => &[],
    }
}

/// Members of a date (.NET `DateTime` properties, snake_case).
pub fn datetime_member(d: DateTime, name: &str) -> Option<Value> {
    Some(match name {
        "year" => Value::from(d.year()),
        "month" => Value::from(d.month()),
        "day" => Value::from(d.day()),
        "hour" => Value::from(d.hour()),
        "minute" => Value::from(d.minute()),
        "second" => Value::from(d.second()),
        "millisecond" => Value::from(d.millisecond()),
        "day_of_year" => Value::from(d.day_of_year()),
        "day_of_week" => Value::DateEnum(DateEnum::DayOfWeek(d.weekday())),
        "kind" => {
            Value::DateEnum(DateEnum::Kind(if d == DateTime::MIN { DateKind::Unspecified } else { DateKind::Local }))
        }
        "microsecond" => Value::from((d.ticks() / 10) % 1000),
        "nanosecond" => Value::from((d.ticks() % 10) * 100),
        "ticks" => Value::long(d.ticks()),
        "date" => Value::DateTime(d.date()),
        "time_of_day" => Value::TimeSpan(d.time_of_day()),
        _ => return None,
    })
}

/// Members of a time span (.NET `TimeSpan` properties, snake_case).
pub fn timespan_member(t: TimeSpan, name: &str) -> Option<Value> {
    Some(match name {
        "days" => Value::from(t.days()),
        "hours" => Value::from(t.hours()),
        "minutes" => Value::from(t.minutes()),
        "seconds" => Value::from(t.seconds()),
        "milliseconds" => Value::from(t.milliseconds()),
        "microseconds" => Value::from((t.ticks / 10) % 1000),
        "nanoseconds" => Value::from((t.ticks % 10) * 100),
        "total_microseconds" => Value::Double(t.ticks as f64 / 10.0),
        "total_nanoseconds" => Value::Double(t.ticks as f64 * 100.0),
        "ticks" => Value::long(t.ticks),
        "total_days" => Value::Double(t.total_days()),
        "total_hours" => Value::Double(t.total_hours()),
        "total_minutes" => Value::Double(t.total_minutes()),
        "total_seconds" => Value::Double(t.total_seconds()),
        "total_milliseconds" => Value::Double(t.total_milliseconds()),
        _ => return None,
    })
}

/// The reference engine's `ArgumentOutOfRangeException` for an argument past
/// the last parameter of a host function.
fn surplus_argument(span: Span, param_count: usize) -> RuntimeError {
    RuntimeError::new(span, format!("Argument index must be < {param_count} (Parameter 'index')"))
}

/// The reference engine reports an `ArgumentException` raised by a host
/// function at the argument its `ParamName` designates, when that argument
/// was passed (`... (Parameter 'name')`).
fn relocate_argument_error(function: &Function, args: &Args, error: RuntimeError) -> RuntimeError {
    if error.span() != args.span() {
        return error;
    }
    let designated = |text: &str| {
        text.strip_suffix("')").and_then(|m| m.rsplit_once("(Parameter '")).map(|(_, name)| name.to_string())
    };
    // .NET appends the invalid value of some exceptions on another line, and
    // a quoted value may span lines
    let Some(name) = error.message().lines().find_map(designated) else {
        return error;
    };
    // .NET parameter names are camelCase (`startIndex`); builtins declare
    // them in snake_case.
    let index = function.param_index(&name).or_else(|| function.param_index(&camel_to_snake(&name)));
    match index {
        Some(index) if index < args.passed() => error.relocate(args.arg_span(index)),
        _ => error,
    }
}

/// Rejects `null` for non-nullable reference parameters, as the reference
/// engine's generated invokers do (in parameter order, at the call).
/// A call argument bound by position: neither named (`name: value`) nor
/// expanded (`args...`).
fn is_positional(argument: &Expr) -> bool {
    !matches!(&argument.kind, ExprKind::NamedArg(_)) && !is_expanded(argument)
}

/// An argument whose items are passed one by one (`^args`).
fn is_expanded(argument: &Expr) -> bool {
    matches!(&argument.kind, ExprKind::Unary(u) if u.op == UnaryOp::ParametersExpand)
}

/// Checks that every required parameter got an argument (`mask`: one bit per
/// parameter). `call` is the text of the call, at `span`.
fn check_required(function: &Function, mask: u32, span: Span, call: impl Fn() -> String) -> Result<()> {
    let required = function.required_count();
    let required_mask = 1u32.wrapping_shl(required as u32).wrapping_sub(1);
    let masked = mask & required_mask;
    if masked == required_mask {
        return Ok(());
    }
    Err(RuntimeError::new(
        Span::new(span.end, span.end),
        format!(
            "Invalid number of arguments `{}` passed to `{}` while expecting `{required}` arguments",
            masked.count_ones(),
            call()
        ),
    ))
}

fn check_non_null(function: &Function, signature: &Signature, values: &[Value], span: Span) -> Result<()> {
    for (param, value) in signature.params.iter().zip(values) {
        if !param.nullable && value.is_null() {
            let name = function.name();
            let short = name.rsplit('.').next().unwrap_or(&name);
            return Err(RuntimeError::new(
                span,
                format!("Argument `{}` cannot be null for function `{}`.", param.name, dotnet_method_name(short)),
            ));
        }
    }
    Ok(())
}

/// The .NET method name behind a builtin (`index_of` -> `IndexOf`).
fn dotnet_method_name(name: &str) -> String {
    name.split('_')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map(|c| c.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
        })
        .collect()
}

/// `startIndex` -> `start_index`.
fn camel_to_snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// What a `for` or `tablerow` loop enumerates.
enum LoopSource {
    Array(Array),
    Range(Range),
    Chars(Vec<char>),
    Object(Object),
}

impl LoopSource {
    fn len(&self) -> usize {
        match self {
            LoopSource::Array(a) => a.len(),
            LoopSource::Range(r) => r.len(),
            LoopSource::Chars(c) => c.len(),
            LoopSource::Object(o) => o.len(),
        }
    }

    /// Item `index`, read from the collection as it is now.
    fn get(&self, ctx: &mut Context<'_>, index: usize) -> Option<Value> {
        match self {
            LoopSource::Array(a) => a.get(index),
            LoopSource::Range(r) => r.get(index),
            LoopSource::Chars(c) => c.get(index).copied().map(Value::Char),
            LoopSource::Object(o) => o.entry_at(index).map(|(key, value)| pair_value(ctx, key, value)),
        }
    }

    fn version(&self) -> Option<u64> {
        match self {
            LoopSource::Array(a) => Some(a.version()),
            LoopSource::Object(o) => Some(o.version()),
            LoopSource::Range(_) | LoopSource::Chars(_) => None,
        }
    }
}

/// A `{key, value}` object for one member of an enumerated object.
fn pair_value(ctx: &mut Context<'_>, key: Arc<str>, value: Value) -> Value {
    ctx.new_pair(key, value)
}

/// A loop source with `offset`, `reversed` and `limit` applied the way the
/// reference engine applies them, by wrapping the collection in iterators
/// that skip, reverse and take:
///
/// - arrays and objects are enumerated live, so changing them in the loop
///   body makes the next step fail;
/// - `reversed` buffers the selected items when the loop starts.
///
/// Nothing is copied up front beyond what `reversed` buffers: ranges
/// compute their values on demand, so `for i in 1..5000000000 limit: 5` does
/// five steps of work.
struct LoopWindow {
    items: LoopItems,
    /// Number of items when the loop starts.
    initial_len: usize,
}

enum LoopItems {
    /// Items buffered by `reversed`, in visiting order.
    Buffer(Vec<Value>),
    /// An immutable source (range, string) read by index.
    Fixed { source: LoopSource, start: usize, len: usize, reversed: bool },
    /// A collection read live: item `k` is `source[skip + k]`.
    Live { source: LoopSource, skip: usize, take: Option<usize>, version: Option<u64> },
}

impl LoopWindow {
    fn new(ctx: &mut Context<'_>, source: LoopSource, skip: usize, take: Option<usize>, reversed: bool) -> Self {
        let total = source.len();
        let remaining = total.saturating_sub(skip);
        let initial_len = take.map_or(remaining, |t| t.min(remaining));
        // `Reverse` visits `items[skip..]` backwards, and `Take` keeps the
        // first `limit` of those: the window `total - len..total`.
        let window_start = total - initial_len;
        let items = match source {
            LoopSource::Range(_) | LoopSource::Chars(_) => {
                let start = if reversed { window_start } else { skip.min(total) };
                LoopItems::Fixed { source, start, len: initial_len, reversed }
            }
            LoopSource::Array(a) if reversed => {
                let mut items = a.to_vec_range(window_start..total);
                items.reverse();
                LoopItems::Buffer(items)
            }
            LoopSource::Object(o) if reversed => {
                let entries = o.entries();
                let mut items = Vec::with_capacity(initial_len);
                for (key, value) in entries.into_iter().skip(window_start).rev() {
                    items.push(pair_value(ctx, key, value));
                }
                LoopItems::Buffer(items)
            }
            source => {
                let version = source.version();
                LoopItems::Live { source, skip, take, version }
            }
        };
        LoopWindow { items, initial_len }
    }

    /// The `k`-th item the loop visits, or `None` past the end.
    fn get(&self, ctx: &mut Context<'_>, k: usize) -> Option<Value> {
        match &self.items {
            LoopItems::Buffer(items) => items.get(k).cloned(),
            LoopItems::Fixed { source, start, len, reversed } => {
                if k >= *len {
                    return None;
                }
                match (source, *reversed) {
                    // Counted from the end: exact for ranges longer than
                    // `usize::MAX`, whose `len` saturates.
                    (LoopSource::Range(r), true) => r.get_from_end(k),
                    (source, reversed) => source.get(ctx, if reversed { start + len - 1 - k } else { start + k }),
                }
            }
            LoopItems::Live { source, skip, take, .. } => {
                if take.is_some_and(|t| k >= t) {
                    return None;
                }
                source.get(ctx, skip.checked_add(k)?)
            }
        }
    }

    /// The `k`-th item the loop visits and whether it is the last one, or
    /// `None` past the end. An array is read under one lock.
    fn next(&self, ctx: &mut Context<'_>, k: usize) -> Option<(Value, bool)> {
        if let LoopItems::Fixed { source: LoopSource::Range(r), start, len, reversed: false } = &self.items {
            // a range in order (`for i in 1..n`): no collection to read
            if k >= *len {
                return None;
            }
            return r.get(start + k).map(|item| (item, k + 1 >= *len));
        }
        if let LoopItems::Live { source: LoopSource::Array(a), skip, take, .. } = &self.items {
            if take.is_some_and(|t| k >= t) {
                return None;
            }
            let (item, len) = a.get_with_len(skip.checked_add(k)?);
            let remaining = len.saturating_sub(*skip);
            return item.map(|item| (item, k + 1 >= take.map_or(remaining, |t| t.min(remaining))));
        }
        let item = self.get(ctx, k)?;
        Some((item, self.is_last(k)))
    }

    /// After the body ran for item `k`: whether moving on fails (see
    /// [`Self::modified`]) and whether `k` is now the last item. An array
    /// is read under one lock.
    fn after(&self, k: usize) -> (bool, bool) {
        if let LoopItems::Fixed { len, .. } = &self.items {
            // an immutable source: nothing to move
            return (false, k + 1 >= *len);
        }
        if let LoopItems::Live { source: LoopSource::Array(a), skip, take, version } = &self.items {
            let (len, now) = a.len_and_version();
            let modified = version.is_some_and(|v| !take.is_some_and(|t| k + 1 >= t) && now != v);
            let remaining = len.saturating_sub(*skip);
            return (modified, k + 1 >= take.map_or(remaining, |t| t.min(remaining)));
        }
        (self.modified(k), self.is_last(k))
    }

    /// Whether item `k` is the last one, given the collection as it is now.
    fn is_last(&self, k: usize) -> bool {
        let len = match &self.items {
            LoopItems::Buffer(items) => items.len(),
            LoopItems::Fixed { len, .. } => *len,
            LoopItems::Live { source, skip, take, .. } => {
                let remaining = source.len().saturating_sub(*skip);
                take.map_or(remaining, |t| t.min(remaining))
            }
        };
        k + 1 >= len
    }

    /// Whether moving on after item `k` fails because the body changed a
    /// directly enumerated collection. `Take` stops without moving the
    /// source once `limit` items were visited.
    fn modified(&self, k: usize) -> bool {
        match &self.items {
            LoopItems::Live { source, take, version: Some(version), .. } => {
                !take.is_some_and(|t| k + 1 >= t) && source.version() != Some(*version)
            }
            _ => false,
        }
    }
}

/// The function a statement calls last: the end of a pipe chain or the
/// target of a call. A bare name or member counts (`{{ f }}` calls `f`).
fn final_callee(e: &Expr) -> Option<&Expr> {
    match &e.kind {
        ExprKind::Pipe(p) => final_callee(&p.to),
        ExprKind::Call(c) => Some(&c.target),
        ExprKind::Nested(inner) => final_callee(inner),
        ExprKind::Variable(_) | ExprKind::Member(_) => Some(e),
        _ => None,
    }
}

/// The loop state (`for`, `tablerow`) `m` reads directly when the member is
/// one that is computed when read ([`Context::loop_member`]).
fn computed_loop_member(m: &MemberExpr) -> Option<&str> {
    match (&*m.member.name, &m.target.kind) {
        ("last" | "length" | "rindex", ExprKind::Variable(v)) if matches!(&*v.name, "for" | "tablerow") => {
            Some(&v.name)
        }
        _ => None,
    }
}

/// Whether `callee` names `name`: `f` or `ns.f`.
fn callee_is(callee: &Expr, name: &str) -> bool {
    match (&callee.kind, name.rsplit_once('.')) {
        (ExprKind::Variable(v), None) => *v.name == *name,
        (ExprKind::Member(m), Some((ns, member))) => {
            *m.member.name == *member && matches!(&m.target.kind, ExprKind::Variable(v) if *v.name == *ns)
        }
        _ => false,
    }
}
