//! The lexer must accept any UTF-8 input without panicking, in every mode.
#![no_main]

use libfuzzer_sys::fuzz_target;
use scribra_syntax::lexer::{LexerOptions, tokenize};

fuzz_target!(|text: &str| {
    let _ = tokenize(text, LexerOptions::default());
});
