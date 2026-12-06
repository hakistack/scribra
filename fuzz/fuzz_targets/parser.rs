//! The parser must turn any input into a page or diagnostics, never a panic,
//! in every script mode.
#![no_main]

use libfuzzer_sys::fuzz_target;
use scribra_syntax::{ParserOptions, ScriptMode, SourceFile};

fuzz_target!(|text: &str| {
    let file = SourceFile::new("<fuzz>", text);
    for mode in [ScriptMode::Template, ScriptMode::ScriptOnly] {
        let _ = scribra_syntax::parse(&file, ParserOptions { mode, ..ParserOptions::default() });
    }
});
