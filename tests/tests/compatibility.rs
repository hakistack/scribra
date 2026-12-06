//! Runs the upstream (Scriban 7.6.1) fixtures and builtin documentation
//! examples. A fixture listed in `compatibility/known-failures.toml` may
//! fail; a listed fixture that passes fails the run (the list must shrink).
//!
//! Nothing is skipped silently: every test prints
//! `passed X/Y, skipped Z (reasons)` (shown with `cargo test -- --show-output`),
//! and the number of skipped fixtures is pinned per test, so a fixture that
//! starts being skipped fails the run.
//!
//! `SCRIBRA_COMPAT_DUMP=<dir>` writes the actual output of failures there.

use std::collections::BTreeMap;

use scribra_tests::{
    Fixture, Outcome, describe_diff, known_failures, list_builtin_doc_tests, list_fixtures, run_fixture,
};

/// Runs `fixtures`, of which exactly `expected_skipped` are not supported.
fn check(name: &str, fixtures: Vec<Fixture>, expected_skipped: usize) {
    let known = known_failures();
    let dump = std::env::var_os("SCRIBRA_COMPAT_DUMP").map(std::path::PathBuf::from);
    let mut unexpected = Vec::new();
    let mut fixed = Vec::new();
    let (mut pass, mut total) = (0, 0);
    let mut skipped: BTreeMap<&'static str, usize> = BTreeMap::new();
    for fixture in &fixtures {
        let outcome = run_fixture(fixture);
        if let Outcome::Unsupported(why) = outcome {
            *skipped.entry(why).or_default() += 1;
            continue;
        }
        total += 1;
        let listed = known.contains_key(&fixture.id);
        match outcome {
            Outcome::Pass => {
                pass += 1;
                if listed {
                    fixed.push(fixture.id.clone());
                }
            }
            Outcome::Fail { actual } => {
                if let Some(dir) = &dump {
                    let file = dir.join(fixture.id.replace(['/', '#'], "__"));
                    let _ = std::fs::create_dir_all(dir);
                    let _ = std::fs::write(file, &actual);
                }
                if !listed {
                    unexpected.push(format!("{}: {}", fixture.id, describe_diff(&fixture.expected, &actual)));
                }
            }
            Outcome::Crash(why) => {
                if !listed {
                    unexpected.push(format!("{}: CRASH {why}", fixture.id));
                }
            }
            Outcome::Unsupported(_) => {}
        }
    }
    let skipped_count: usize = skipped.values().sum();
    let reasons = skipped.iter().map(|(why, n)| format!("{n}: {why}")).collect::<Vec<_>>().join("; ");
    println!(
        "{name}: passed {pass}/{total}, skipped {skipped_count}{}",
        if reasons.is_empty() { String::new() } else { format!(" ({reasons})") }
    );
    let mut message = String::new();
    if skipped_count != expected_skipped {
        message.push_str(&format!(
            "{skipped_count} fixtures skipped, {expected_skipped} expected ({reasons}); update the pinned count only \
             together with the compatibility matrix\n"
        ));
    }
    if !unexpected.is_empty() {
        message.push_str(&format!("{} unexpected failures:\n{}\n", unexpected.len(), unexpected.join("\n")));
    }
    if !fixed.is_empty() {
        message.push_str(&format!(
            "{} fixtures now pass; remove them from known-failures.toml:\n{}\n",
            fixed.len(),
            fixed.join("\n")
        ));
    }
    assert!(message.is_empty(), "{message}");
}

macro_rules! category {
    ($name:ident, $dir:literal, skipped: $skipped:literal) => {
        #[test]
        fn $name() {
            check($dir, list_fixtures($dir), $skipped);
        }
    };
}

category!(basic_000, "000-basic", skipped: 0);
category!(literals_010, "010-literals", skipped: 0);
category!(interpolation_020, "020-interpolation", skipped: 0);
category!(expressions_100, "100-expressions", skipped: 0);
category!(statements_200, "200-statements", skipped: 0);
category!(functions_300, "300-functions", skipped: 0);
category!(builtins_400, "400-builtins", skipped: 0);
// Not implemented yet (compatibility matrix): the Liquid frontend (Phase 7)
// and the .NET AST-visualizer text.
category!(liquid_500, "500-liquid", skipped: 18);
category!(ast_600, "600-ast", skipped: 2);

macro_rules! doc {
    ($name:ident, $object:literal) => {
        #[test]
        fn $name() {
            // Examples with random output cannot be compared.
            let (random, tests): (Vec<Fixture>, Vec<Fixture>) = list_builtin_doc_tests($object)
                .into_iter()
                .partition(|t| t.input.contains("math.uuid") || t.input.contains("math.random"));
            if !random.is_empty() {
                println!("doc {}: {} examples not compared (random output)", $object, random.len());
            }
            check(concat!("doc ", $object), tests, 0);
        }
    };
}

doc!(doc_array, "array");
doc!(doc_date, "date");
doc!(doc_html, "html");
doc!(doc_math, "math");
doc!(doc_object, "object");
doc!(doc_regex, "regex");
doc!(doc_string, "string");
doc!(doc_timespan, "timespan");
