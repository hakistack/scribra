//! Property tests: the lexer and parser never panic and always terminate,
//! whatever the input.

use proptest::prelude::*;
use scribra_syntax::lexer::tokenize;
use scribra_syntax::{Language, LexerOptions, ParserOptions, ScriptMode, SourceFile, parse};

const FRAGMENTS: &[&str] = &[
    "{{",
    "}}",
    "{{-",
    "-}}",
    "{{~",
    "~}}",
    "{%{",
    "}%}",
    "if",
    "else",
    "end",
    "for",
    "in",
    "while",
    "case",
    "when",
    "func",
    "do",
    "ret",
    "wrap",
    "capture",
    "with",
    "import",
    "readonly",
    "break",
    "continue",
    "$",
    "$$",
    "$0",
    "x",
    "y.z",
    "[",
    "]",
    "(",
    ")",
    "{",
    "}",
    ",",
    ":",
    ";",
    "\n",
    " ",
    "|",
    "|>",
    "+",
    "-",
    "*",
    "/",
    "//",
    "%",
    "==",
    "!=",
    "<",
    ">",
    "..",
    "..<",
    "?",
    "??",
    "?!",
    "?.",
    "!",
    "@",
    "^",
    "++",
    "--",
    "=",
    "+=",
    "1",
    "1.5",
    "1e3",
    "0x1F",
    "0b101",
    "1.5f",
    "2m",
    "\"s\"",
    "'s'",
    "`v`",
    "$\"a{x}b\"",
    "\"unterminated",
    "# comment",
    "## multi ##",
    "\\",
    "é",
    "😀",
    "\r",
];

fn token_soup() -> impl Strategy<Value = String> {
    proptest::collection::vec(proptest::sample::select(FRAGMENTS), 0..64).prop_map(|parts| parts.join(""))
}

fn check(text: &str) {
    for mode in [ScriptMode::Template, ScriptMode::ScriptOnly] {
        for lang in [Language::Default, Language::Scientific] {
            let _ = tokenize(text, LexerOptions { mode, lang });
            let source = SourceFile::new("fuzz", text);
            let result = parse(&source, ParserOptions { mode, lang, ..ParserOptions::default() });
            for diagnostic in result.diagnostics.iter() {
                let _ = diagnostic.render(Some(&source));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_strings_never_panic(text in "\\PC{0,200}") {
        check(&text);
    }

    #[test]
    fn token_soup_never_panics(text in token_soup()) {
        check(&text);
    }
}

#[test]
fn deep_nesting_is_reported() {
    for open in ["(", "[", "{a:", "-", "!", "f(", "x | f ", "if true\n", "do\n"] {
        let text = format!("{{{{ {} }}}}", open.repeat(5000));
        let result = parse(&SourceFile::new("t", text), ParserOptions::default());
        assert!(result.has_errors(), "nesting `{open}` must fail");
    }
}
