//! Compiling and rendering arbitrary HTML-mode templates (ADR 0019) under
//! tight limits must end with output or a structured error. The model's
//! markup must never come out unescaped unless the template asks for raw
//! output (the fuzz engine grants `raw_html`).
#![no_main]

use libfuzzer_sys::fuzz_target;
use scribra::{HtmlOptions, Value, context};

#[path = "common.rs"]
mod common;

fuzz_target!(|text: &str| {
    thread_local!(static ENGINE: scribra::Engine = common::engine());
    ENGINE.with(|engine| {
        let options = HtmlOptions { node_ids: text.len() % 2 == 0, ..HtmlOptions::default() };
        if let Ok(template) = engine.compile_html_with(text, &options) {
            let model = context! {
                name: "<script>x</script>", url: "javascript:alert(1)", items: [1, 2.5, "three", { a: true }],
                none: Value::Null, flag: true,
            };
            let lower = text.to_ascii_lowercase();
            let may_be_raw = lower.contains("script") || lower.contains("-html") || lower.contains("-raw");
            if let Ok(output) = template.render_value(&model)
                && !may_be_raw
            {
                assert!(!output.contains("<script>x</script>"), "unescaped model value in {output:?}");
            }
        }
    });
});
