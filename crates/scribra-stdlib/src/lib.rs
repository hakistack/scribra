//! The Scribra standard library: the `array`, `date`, `html`, `math`,
//! `object`, `regex`, `string` and `timespan` builtins, plus `include`,
//! `include_join`, `empty` and `blank`.
//!
//! Each namespace is a frozen object of host functions sharing the runtime's
//! host-function ABI. Function names, parameters, defaults and messages
//! follow the reference engine's builtins (Scriban 7.6.1).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::sync::Arc;

use scribra_runtime::{Environment, Object, Value, include_function, include_join_function};

mod array;
mod culture;
mod date;
mod datefmt;
mod html;
mod json;
mod math;
mod numfmt;
mod object;
mod regex;
mod string;
mod timespan;
pub(crate) mod util;

/// Builds the builtin global object.
pub fn builtins() -> Object {
    let root = Object::new();
    root.insert("array", Value::Object(array::namespace()));
    root.insert("empty", Value::Empty);
    root.insert("blank", Value::Empty);
    root.insert("include", Value::Function(include_function()));
    root.insert("include_join", Value::Function(include_join_function()));
    root.insert("date", Value::Object(date::namespace()));
    root.insert("html", Value::Object(html::namespace()));
    root.insert("math", Value::Object(math::namespace()));
    root.insert("object", Value::Object(object::namespace()));
    root.insert("regex", Value::Object(regex::namespace()));
    root.insert("string", Value::Object(string::namespace()));
    root.insert("timespan", Value::Object(timespan::namespace()));
    for key in root.keys() {
        root.set_member_readonly(&key, true);
    }
    Value::Object(root.clone()).freeze();
    root
}

/// Adds the builtins of `auto_escape` (`html.raw`, ADR 0028) to `builtins`.
pub fn install_auto_escape(builtins: &Object) {
    html::add_raw(builtins);
}

/// Installs the builtins and the date formatter into an environment.
pub fn install(env: &mut Environment) {
    env.builtins = builtins();
    env.date_formatter = Some(Arc::new(date::format_for_output));
    if !env.per_render_namespaces.iter().any(|n| &**n == "date") {
        env.per_render_namespaces.push("date".into());
    }
}

/// An environment with the standard library and default options.
pub fn environment() -> Environment {
    let mut env = Environment::default();
    install(&mut env);
    env
}
