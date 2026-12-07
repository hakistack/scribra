//! The `array` builtins.
//!
//! Functions returning lazy sequences in the reference engine (`ScriptRange`)
//! return eagerly built arrays flagged as iterators (typed `range` /
//! `iterator`); callbacks run in order while building the result.

use scribra_runtime::{Args, Context, Function, Object, ParamKind, Result, Span, Value};

use crate::util::{
    EqKey, Ns, array, count_items, display, dotnet_equals, enumerate, fail, int_arg, iterator, opt, opt_str, req,
    sort_compare, sortable,
};

use ParamKind::{Any, Enumerable, Int, List, OptionalString as Str};

fn callback(ctx: &mut Context<'_>, args: &Args, index: usize) -> Result<Option<Function>> {
    match args.get(index) {
        Value::Null => Ok(None),
        Value::Function(f) => Ok(Some(f.clone())),
        other => {
            let shown = display(ctx, other)?;
            Err(fail(
                args,
                format!("The parameter `{shown}` is not a function. Maybe prefix it with @? (Parameter 'function')"),
            ))
        }
    }
}

fn items(ctx: &mut Context<'_>, args: &Args, index: usize) -> Result<Vec<Value>> {
    let value = args.get(index).clone();
    enumerate(ctx, args.span(), &value)
}

/// Reads `member` of an item the way the reference member accessors do.
fn member(ctx: &mut Context<'_>, item: &Value, name: &str, span: Span) -> Result<Option<Value>> {
    match item {
        Value::Object(o) => Ok(o.get(name)),
        other if scribra_runtime::builtin_member_names(other).contains(&name) => ctx.member_value(other, name, span),
        _ => Ok(None),
    }
}

fn sort_value(ctx: &mut Context<'_>, item: &Value, name: &str, span: Span) -> Result<Value> {
    if let Some(v) = member(ctx, item, name, span)? {
        return Ok(v);
    }
    if name.contains('.') {
        let mut current = item.clone();
        for part in name.split('.') {
            match member(ctx, &current, part, span)? {
                Some(v) => current = v,
                None => return Ok(Value::Null),
            }
        }
        return Ok(current);
    }
    Ok(Value::Null)
}

fn step(ctx: &mut Context<'_>, span: Span) -> Result<()> {
    ctx.step_loop_internal(span, 1)
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("array");
    ns.add("add", &[req("list", Enumerable), req("value", Any)], |ctx, args| {
        let value = args.get(1).clone();
        if args.get(0).is_null() {
            return Ok(iterator(ctx, vec![value]));
        }
        let mut list = items(ctx, args, 0)?;
        ctx.check_collection_size(args.span(), list.len() + 1)?;
        list.push(value);
        Ok(array(ctx, list))
    });
    let concat = |ctx: &mut Context<'_>, args: &mut Args| -> Result<Value> {
        let (a, b) = (args.get(0).clone(), args.get(1).clone());
        if a.is_null() && b.is_null() {
            return Ok(Value::Null);
        }
        let mut list = if a.is_null() { Vec::new() } else { items(ctx, args, 0)? };
        if !b.is_null() {
            list.extend(items(ctx, args, 1)?);
        }
        ctx.check_collection_size(args.span(), list.len())?;
        Ok(iterator(ctx, list))
    };
    ns.add("add_range", &[req("list1", Enumerable), req("list2", Enumerable)], concat);
    ns.add("concat", &[req("list1", Enumerable), req("list2", Enumerable)], concat);
    ns.add("compact", &[req("list", Enumerable)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Null);
        }
        let list: Vec<Value> = items(ctx, args, 0)?.into_iter().filter(|v| !v.is_null()).collect();
        Ok(iterator(ctx, list))
    });
    ns.add("cycle", &[req("list", List), opt("group", Any, Value::Null)], |ctx, args| {
        let Value::Array(list) = args.get(0).clone() else { return Ok(Value::Null) };
        let group = match args.get(1) {
            Value::Null => {
                let mut joined = String::new();
                for (i, item) in list.to_vec().iter().enumerate() {
                    if i > 0 {
                        joined.push(',');
                    }
                    joined.push_str(&ctx.to_string_or_empty(item)?);
                }
                joined
            }
            other => ctx.to_string_or_empty(&other.clone())?,
        };
        let key = format!("cycle {group}");
        let index = match ctx.state.get(&key) {
            Some(Value::Int(i)) => *i as usize,
            _ => 0,
        };
        let len = list.len();
        let index = if len == 0 { 0 } else { index % len };
        let mut result = Value::Null;
        let mut next = index;
        if len > 0 {
            result = list.get(index).unwrap_or_default();
            next += 1;
        }
        ctx.state.insert(key, Value::Int(next as i64));
        Ok(result)
    });
    ns.add_rest("any", &[req("list", Enumerable), req("function", Any), req("args", Any)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Bool(false));
        }
        let Value::Function(function) = args.get(1).clone() else { return Ok(Value::Bool(false)) };
        let extra = match args.get(2) {
            Value::Array(a) => a.to_vec(),
            _ => Vec::new(),
        };
        let span = args.span();
        let list = items(ctx, args, 0)?;
        for item in list {
            let mut call_args = vec![item];
            call_args.extend(extra.iter().cloned());
            if let Value::Bool(true) = ctx.call_function(&function, call_args, span)? {
                return Ok(Value::Bool(true));
            }
        }
        Ok(Value::Bool(false))
    });
    ns.add("each", &[req("list", Enumerable), req("function", Any)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Null);
        }
        let function = callback(ctx, args, 1)?;
        let list = items(ctx, args, 0)?;
        let Some(function) = function else { return Ok(iterator(ctx, list)) };
        let span = args.span();
        let mut out = Vec::with_capacity(list.len());
        for item in list {
            out.push(ctx.call_function(&function, vec![item], span)?);
        }
        Ok(iterator(ctx, out))
    });
    ns.add("filter", &[req("list", Enumerable), req("function", Any)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Null);
        }
        let function = callback(ctx, args, 1)?;
        let list = items(ctx, args, 0)?;
        let Some(function) = function else { return Ok(iterator(ctx, list)) };
        let span = args.span();
        let mut out = Vec::new();
        for item in list {
            let keep = ctx.call_function(&function, vec![item.clone()], span)?;
            if scribra_runtime::convert::to_bool(&keep) {
                out.push(item);
            }
        }
        Ok(iterator(ctx, out))
    });
    ns.add("first", &[req("list", Enumerable)], |ctx, args| {
        Ok(match args.get(0) {
            Value::Null => Value::Null,
            Value::Array(a) => a.get(0).unwrap_or_default(),
            Value::Range(r) => r.get(0).unwrap_or_default(),
            _ => items(ctx, args, 0)?.into_iter().next().unwrap_or_default(),
        })
    });
    ns.add("insert_at", &[req("list", Enumerable), req("index", Int), req("value", Any)], |ctx, args| {
        let index = int_arg(args.get(1)).max(0) as usize;
        let mut list = if args.get(0).is_null() { Vec::new() } else { items(ctx, args, 0)? };
        let span = args.span();
        ctx.check_collection_size(span, index.max(list.len()) + 1)?;
        while list.len() < index {
            ctx.enter_loop_scope();
            let stepped = step(ctx, span);
            ctx.exit_loop_scope();
            stepped?;
            list.push(Value::Null);
        }
        list.insert(index, args.get(2).clone());
        Ok(array(ctx, list))
    });
    ns.add(
        "join",
        &[req("list", Enumerable), req("delimiter", Str), opt("function", Any, Value::Null)],
        |ctx, args| {
            if args.get(0).is_null() {
                return Ok(Value::from(""));
            }
            let function = callback(ctx, args, 2)?;
            let delimiter = opt_str(args.get(1)).unwrap_or("").to_string();
            let limit = ctx.limits.limit_to_string;
            let span = args.span();
            let list = items(ctx, args, 0)?;
            let mut text = String::new();
            let mut text_len = 0usize;
            let check = |current: usize, extra: usize| -> Result<()> {
                if limit > 0 && extra > 0 && current + extra > limit {
                    return Err(scribra_runtime::RuntimeError::new(
                        span,
                        format!("Joined string exceeds LimitToString `{limit}`."),
                    ));
                }
                Ok(())
            };
            for (i, item) in list.iter().enumerate() {
                if i > 0 {
                    let d = crate::util::utf16_len(&delimiter);
                    check(text_len, d)?;
                    text.push_str(&delimiter);
                    text_len += d;
                }
                let mut part = ctx.to_string(item)?;
                if let Some(f) = &function {
                    let result = ctx.call_function(f, vec![part.map_or(Value::Null, Value::from)], span)?;
                    part = ctx.to_string(&result)?;
                }
                if let Some(part) = part {
                    let n = crate::util::utf16_len(&part);
                    check(text_len, n)?;
                    text.push_str(&part);
                    text_len += n;
                }
            }
            Ok(Value::from(text))
        },
    );
    ns.add("last", &[req("list", Enumerable)], |ctx, args| {
        Ok(match args.get(0) {
            Value::Null => Value::Null,
            Value::Array(a) => a.get(a.len().wrapping_sub(1)).unwrap_or_default(),
            _ => items(ctx, args, 0)?.pop().unwrap_or_default(),
        })
    });
    ns.add("limit", &[req("list", Enumerable), req("count", Int)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Null);
        }
        let count = int_arg(args.get(1)).max(0) as usize;
        let list: Vec<Value> = match args.get(0) {
            // the budget counts every item (like `enumerate`); only the kept
            // ones are copied
            Value::Array(a) => {
                count_items(ctx, args.span(), a.len())?;
                a.to_vec_range(0..count.min(a.len()))
            }
            _ => items(ctx, args, 0)?.into_iter().take(count).collect(),
        };
        Ok(iterator(ctx, list))
    });
    ns.add("map", &[req("list", Any), req("member", Str)], |ctx, args| {
        let list = args.get(0).clone();
        let Some(name) = opt_str(args.get(1)).map(str::to_string) else { return Ok(iterator(ctx, Vec::new())) };
        let span = args.span();
        let mut out = Vec::new();
        match &list {
            Value::Null => {}
            Value::Array(_) | Value::Range(_) | Value::String(_) | Value::Object(_) => {
                for item in enumerate(ctx, span, &list)? {
                    if let Some(v) = member(ctx, &item, &name, span)? {
                        out.push(v);
                    }
                }
            }
            other => {
                if let Some(v) = member(ctx, other, &name, span)? {
                    out.push(v);
                }
            }
        }
        Ok(iterator(ctx, out))
    });
    ns.add("offset", &[req("list", Enumerable), req("index", Int)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Null);
        }
        let index = int_arg(args.get(1)).max(0) as usize;
        let list: Vec<Value> = match args.get(0) {
            Value::Array(a) => {
                count_items(ctx, args.span(), a.len())?;
                let len = a.len();
                a.to_vec_range(index.min(len)..len)
            }
            _ => items(ctx, args, 0)?.into_iter().skip(index).collect(),
        };
        Ok(iterator(ctx, list))
    });
    ns.add("remove_at", &[req("list", List), req("index", Int)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(array(ctx, Vec::new()));
        }
        let mut list = items(ctx, args, 0)?;
        let mut index = int_arg(args.get(1));
        if index < 0 {
            index += list.len() as i64;
        }
        if index >= 0 && (index as usize) < list.len() {
            list.remove(index as usize);
        }
        Ok(array(ctx, list))
    });
    ns.add("reverse", &[req("list", Enumerable)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(array(ctx, Vec::new()));
        }
        let mut list = items(ctx, args, 0)?;
        list.reverse();
        Ok(iterator(ctx, list))
    });
    ns.add("size", &[req("list", Enumerable)], |ctx, args| {
        Ok(Value::from(match args.get(0) {
            Value::Null => 0,
            Value::Array(a) => a.len() as i64,
            Value::Range(r) => {
                ctx.check_abort(args.span())?;
                r.len() as i64
            }
            Value::String(s) => s.chars().count() as i64,
            Value::Object(o) => o.len() as i64,
            _ => 0,
        }))
    });
    ns.add("sort", &[req("list", Any), opt("member", Str, Value::Null)], |ctx, args| {
        let list = args.get(0).clone();
        let span = args.span();
        let mut values = match &list {
            Value::Null => return Ok(iterator(ctx, Vec::new())),
            Value::Array(_) | Value::Range(_) | Value::String(_) | Value::Object(_) => enumerate(ctx, span, &list)?,
            other => return Ok(array(ctx, vec![other.clone()])),
        };
        if values.is_empty() {
            return Ok(array(ctx, Vec::new()));
        }
        let member_name = opt_str(args.get(1)).unwrap_or("").to_string();
        let keys: Vec<Value> = if member_name.is_empty() {
            values.clone()
        } else {
            let mut keys = Vec::with_capacity(values.len());
            for v in &values {
                keys.push(sort_value(ctx, v, &member_name, span)?);
            }
            keys
        };
        // The reference engine reports only the outer message; the
        // comparison failure ("Object must be of type X.") is its inner
        // exception, which users do not see. The keys are checked before
        // sorting: a comparator that fails on some pairs is not a total
        // order, which `sort_by` may answer with a panic.
        if !sortable(&keys) {
            return Err(fail(args, "Failed to compare two elements in the array."));
        }
        let mut order: Vec<usize> = (0..values.len()).collect();
        order.sort_by(|&a, &b| sort_compare(&keys[a], &keys[b]).unwrap_or(std::cmp::Ordering::Equal));
        let sorted: Vec<Value> = order.into_iter().map(|i| std::mem::take(&mut values[i])).collect();
        Ok(array(ctx, sorted))
    });
    ns.add("uniq", &[req("list", Enumerable)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Null);
        }
        // scalars are found by hash; other kinds (compared by reference or
        // structure) by a scan of the other kinds kept so far
        let items = items(ctx, args, 0)?;
        let first: Vec<bool> = {
            let mut seen: std::collections::HashSet<EqKey<'_>> = std::collections::HashSet::new();
            let mut others: Vec<&Value> = Vec::new();
            items
                .iter()
                .map(|item| match EqKey::of(item) {
                    Some(key) => seen.insert(key),
                    None if others.iter().any(|v| dotnet_equals(v, item)) => false,
                    None => {
                        others.push(item);
                        true
                    }
                })
                .collect()
        };
        let out: Vec<Value> = items.into_iter().zip(first).filter_map(|(item, first)| first.then_some(item)).collect();
        Ok(iterator(ctx, out))
    });
    ns.add("contains", &[req("list", Enumerable), req("item", Any)], |ctx, args| {
        if args.get(0).is_null() {
            return Ok(Value::Bool(false));
        }
        let item = args.get(1);
        Ok(Value::Bool(match args.get(0) {
            // read in place: `dotnet_equals` runs no template code
            Value::Array(a) => {
                count_items(ctx, args.span(), a.len())?;
                a.with_items(|values| values.iter().any(|v| dotnet_equals(v, item)))
            }
            _ => items(ctx, args, 0)?.iter().any(|v| dotnet_equals(v, item)),
        }))
    });
    ns.finish()
}
