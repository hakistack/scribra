//! Evaluating arbitrary expressions under tight limits must end with a value
//! or a structured error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use scribra::context;

#[path = "common.rs"]
mod common;

fuzz_target!(|text: &str| {
    thread_local!(static ENGINE: scribra::Engine = common::engine());
    ENGINE.with(|engine| {
        if let Ok(expression) = engine.compile_expression(text) {
            let _ = expression.evaluate_value(&context! { a: 1, b: 2.5, c: "x", d: [1, 2] });
        }
    });
});
