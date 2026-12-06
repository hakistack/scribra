//! Compiling and rendering arbitrary templates under tight limits must end
//! with output or a structured error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use scribra::{Value, context};

#[path = "common.rs"]
mod common;

fuzz_target!(|text: &str| {
    thread_local!(static ENGINE: scribra::Engine = common::engine());
    ENGINE.with(|engine| {
        if let Ok(template) = engine.compile(text) {
            let model = context! { name: "fuzz", items: [1, 2.5, "three", { a: true }], none: Value::Null };
            let _ = template.render_value(&model);
        }
    });
});
