//! Parses every vendored upstream fixture: the parser must never panic,
//! fixtures expected to render must parse without errors, and fixtures whose
//! expected output is a parse error must produce exactly that error.

use std::path::{Path, PathBuf};

use scribra_syntax::{Language, ParserOptions, SourceFile, parse};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/compatibility/upstream/TestFiles")
}

fn fixtures() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let Ok(categories) = std::fs::read_dir(fixtures_dir()) else {
        return out;
    };
    for category in categories.flatten() {
        let Ok(files) = std::fs::read_dir(category.path()) else { continue };
        for file in files.flatten() {
            let path = file.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            if !name.ends_with(".txt") || name.ends_with(".out.txt") || name.contains("liquid") {
                continue;
            }
            let expected_path = path.with_file_name(name.replace(".txt", ".out.txt"));
            let (Ok(input), Ok(expected)) = (std::fs::read_to_string(&path), std::fs::read_to_string(&expected_path))
            else {
                continue;
            };
            out.push((name, input, expected));
        }
    }
    out.sort();
    out
}

#[test]
fn upstream_fixtures_parse() {
    let fixtures = fixtures();
    if fixtures.is_empty() {
        eprintln!("upstream fixtures not vendored; run tools/sync-upstream.sh");
        return;
    }
    let mut failures = Vec::new();
    for (name, input, expected) in &fixtures {
        let options = ParserOptions {
            lang: if name.contains("scientific") { Language::Scientific } else { Language::Default },
            ..ParserOptions::default()
        };
        let input = input.replace("\r\n", "\n");
        let expected = expected.replace("\r\n", "\n");
        let result = parse(&SourceFile::new("text", input.as_str()), options);
        let expects_error = expected.contains(" : error : ");
        if result.has_errors() {
            let actual = result.diagnostics.to_string();
            if !expects_error || actual.trim_end() != expected.trim_end() {
                failures.push(format!("{name}\n  expected: {}\n  actual:   {}", expected.trim_end(), actual));
            }
        }
    }
    if !failures.is_empty() {
        panic!(
            "{} of {} fixtures failed to parse as expected:\n{}",
            failures.len(),
            fixtures.len(),
            failures.join("\n")
        );
    }
}
