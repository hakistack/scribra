//! `include` and `include_join`.

use std::sync::Arc;

use scribra_syntax::ast::{Variable, VariableScope};
use scribra_syntax::{SourceFile, Span, parse};

use crate::context::Context;
use crate::error::{ErrorKind, Result, RuntimeError};
use crate::function::{Args, Function, ParamInfo, ParamKind, Signature, VarParams};
use crate::loader::IncludeRequest;
use crate::value::{Object, Value};

/// The `include` builtin: renders another template and returns its output.
pub fn include_function() -> Function {
    let signature = Signature {
        params: vec![ParamInfo::new("template_name", ParamKind::String), ParamInfo::new("value", ParamKind::Any)],
        required: 1,
        var_params: VarParams::Direct,
    };
    Function::host("include", signature, |ctx, args| {
        if args.is_empty() {
            return Err(
                args.call_error("Expecting at least the name of the template to include for the <include> function")
            );
        }
        let name = ctx.to_string(args.get(0))?;
        let span = args.span();
        let path = resolve(ctx, name.as_deref(), span)?;
        let page = load(ctx, &path, span)?;
        let values = args.values().to_vec();
        let named = args.named().cloned();
        render(ctx, &page, values, named, span).map(Value::from)
    })
}

/// The `include_join` builtin: renders several templates joined by a
/// separator, with optional prefix and suffix (`tpl:name` renders a
/// template for those).
pub fn include_join_function() -> Function {
    let signature = Signature {
        params: vec![
            ParamInfo::new("template_names", ParamKind::Any),
            ParamInfo::new("separator", ParamKind::String),
            ParamInfo::new("prefix", ParamKind::String),
            ParamInfo::new("suffix", ParamKind::String),
        ],
        required: 2,
        var_params: VarParams::Direct,
    };
    Function::host("include_join", signature, |ctx, args| {
        let span = args.span();
        if args.len() < 2 {
            return Err(args.call_error(
                "Expecting at least the separator and components to include for the <include_join> function.",
            ));
        }
        let names: Vec<String> = match args.get(0) {
            Value::Array(a) => {
                let mut names = Vec::new();
                for v in a.to_vec() {
                    if let Some(s) = ctx.to_string(&v)?
                        && !s.is_empty()
                    {
                        names.push(s);
                    }
                }
                names
            }
            _ => return Ok(Value::from("")),
        };
        let separator = ctx.to_string_or_empty(args.get(1))?;
        let prefix = if args.len() > 2 { ctx.to_string_or_empty(args.get(2))? } else { String::new() };
        let suffix = if args.len() > 3 { ctx.to_string_or_empty(args.get(3))? } else { String::new() };
        let separator = component(ctx, args, &separator)?;
        let prefix = component(ctx, args, &prefix)?;
        let suffix = component(ctx, args, &suffix)?;
        let mut out = String::new();
        out.push_str(&prefix);
        for (i, name) in names.iter().enumerate() {
            let path = resolve(ctx, Some(name), span)?;
            let page = load(ctx, &path, span)?;
            out.push_str(&render(ctx, &page, args.values().to_vec(), args.named().cloned(), span)?);
            if !separator.is_empty() && i + 1 < names.len() {
                out.push_str(&separator);
            }
        }
        out.push_str(&suffix);
        Ok(Value::from(out))
    })
}

fn component(ctx: &mut Context<'_>, args: &Args, text: &str) -> Result<String> {
    let Some(name) = text.strip_prefix("tpl:") else {
        return Ok(text.to_string());
    };
    let span = args.span();
    let path = resolve(ctx, Some(name), span)?;
    let page = load(ctx, &path, span)?;
    render(ctx, &page, args.values().to_vec(), args.named().cloned(), span)
}

fn resolve(ctx: &mut Context<'_>, name: Option<&str>, span: Span) -> Result<String> {
    let name = match name {
        Some(n) if !n.is_empty() => n,
        _ => return Err(RuntimeError::new(span, "Include template name cannot be null or empty")),
    };
    if !ctx.environment().capabilities.include {
        return Err(RuntimeError::with_kind(
            ErrorKind::Permission,
            span,
            format!("Unable to include <{name}>. Including templates is not allowed by the sandbox."),
        ));
    }
    let Some(loader) = ctx.environment().loader.clone() else {
        return Err(RuntimeError::new(
            span,
            format!("Unable to include <{name}>. No TemplateLoader registered in TemplateContext.TemplateLoader"),
        ));
    };
    let from = ctx.current_source().name().to_string();
    match loader.resolve(IncludeRequest { name, from: &from }) {
        Ok(Some(path)) => Ok(path),
        Ok(None) => Err(RuntimeError::new(span, format!("Include template path is null for `{name}"))),
        Err(message) => Err(RuntimeError::new(
            span,
            format!("Unexpected exception while getting the path for the include name `{name}`. Reason: {message}"),
        )),
    }
}

fn load(ctx: &mut Context<'_>, path: &str, span: Span) -> Result<Arc<scribra_syntax::ast::Page>> {
    if let Some(page) = ctx.template_cache.get(path) {
        return Ok(page.clone());
    }
    let Some(loader) = ctx.environment().loader.clone() else {
        return Err(RuntimeError::new(span, "No TemplateLoader registered in TemplateContext.TemplateLoader"));
    };
    let text = match loader.load(path) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return Err(RuntimeError::new(span, format!("The result of including `{path}` cannot be null")));
        }
        Err(message) => {
            return Err(RuntimeError::new(
                span,
                format!("Unexpected exception while creating template from path `{path}`. Reason: {message}"),
            ));
        }
    };
    let source = SourceFile::new(path.to_string(), text);
    let options = ctx.environment().include_parser_options;
    let parsed = parse(&source, options);
    if parsed.has_errors() {
        return Err(RuntimeError::new(
            span,
            format!("Error while parsing template `{path}` Parser messages:\n {}", parsed.diagnostics),
        ));
    }
    let page = Arc::new(parsed.page);
    ctx.template_cache.insert(path.to_string(), page.clone());
    Ok(page)
}

fn render(
    ctx: &mut Context<'_>,
    page: &scribra_syntax::ast::Page,
    values: Vec<Value>,
    named: Option<Object>,
    span: Span,
) -> Result<String> {
    let max_depth = ctx.limits.max_include_depth;
    if max_depth != 0 && ctx.include_depth >= max_depth {
        return Err(RuntimeError::limit(span, format!("Exceeding the maximum include depth `{max_depth}`.")));
    }
    let name = page.source.name().to_string();
    ctx.enter_recursive(span, &|| format!("include {name}"))?;
    ctx.include_depth += 1;
    let previous_indent = ctx.current_indent.take();
    let previous_newline = ctx.previous_text_was_newline;
    ctx.push_capture();
    ctx.push_local();
    let result = (|| {
        let arguments = ctx.new_array(values);
        arguments.set_readonly(true);
        let args_var = Variable::new("", VariableScope::Local, span);
        ctx.force_set_variable(&args_var, Value::Array(arguments), true)?;
        if let Some(named) = named {
            for (k, v) in named.entries() {
                let var = Variable::new(k, VariableScope::Local, span);
                ctx.force_set_variable(&var, v, false)?;
            }
        }
        if previous_indent.is_some() {
            ctx.previous_text_was_newline = false;
        }
        ctx.evaluate_page(page)
    })();
    ctx.pop_local();
    let text = ctx.pop_capture();
    ctx.current_indent = previous_indent;
    ctx.previous_text_was_newline = previous_newline;
    ctx.include_depth -= 1;
    ctx.exit_recursive();
    result.map(|_| text)
}
