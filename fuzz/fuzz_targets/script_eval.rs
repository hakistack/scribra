//! Evaluating arbitrary scripts under tight limits must end with a value or
//! a structured error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use scribra::context;

#[path = "common.rs"]
mod common;

fuzz_target!(|text: &str| {
    thread_local!(static ENGINE: scribra::Engine = common::engine());
    ENGINE.with(|engine| {
        if let Ok(script) = engine.compile_script(text) {
            let _ = script.evaluate_value(&context! { n: 3, s: "abc", list: [3, 1, 2] });
        }
    });
});
