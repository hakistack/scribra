//! Differential tests: Scribra against the reference engine's recorded
//! answers (`tests/differential/golden.jsonl`), or against the live oracle
//! when `SCRIBRA_ORACLE` names its executable.
//!
//! A mismatch not listed in `differential/known-divergences.toml` fails the
//! run, and so does a listed case that now matches (the list cannot go stale).

use std::collections::BTreeMap;

use scribra_tests::describe_diff;
use scribra_tests::differential::{Golden, all_cases, known_divergences, read_golden, render_all, run_oracle};

#[test]
fn differential() {
    let cases = all_cases();
    let golden: Vec<Golden> = match std::env::var("SCRIBRA_ORACLE") {
        Ok(oracle) => run_oracle(&oracle, &cases).unwrap_or_else(|e| panic!("{e}")),
        Err(_) => read_golden(),
    };
    let by_id: BTreeMap<&str, &Golden> = golden.iter().map(|g| (g.id.as_str(), g)).collect();

    let mut stale = Vec::new();
    let mut checked = Vec::new();
    for case in &cases {
        match by_id.get(case.id.as_str()) {
            Some(g) if g.source == case.source => checked.push((case.clone(), g.result.clone())),
            _ => stale.push(case.id.clone()),
        }
    }
    assert!(
        stale.is_empty(),
        "{} cases have no reference result; regenerate with `SCRIBRA_ORACLE=... cargo run -p scribra-tests --bin differential-golden`: {:?}",
        stale.len(),
        &stale[..stale.len().min(10)]
    );

    let inputs: Vec<_> = checked.iter().map(|(c, _)| c.clone()).collect();
    let actual = render_all(&inputs).unwrap_or_else(|e| panic!("{e}"));
    let known = known_divergences();
    let dump = std::env::var("SCRIBRA_DIFF_DUMP").ok();

    let mut unexpected = Vec::new();
    let mut fixed = Vec::new();
    let mut matched = 0usize;
    for ((case, expected), actual) in checked.iter().zip(actual.iter()) {
        let ok = expected == actual;
        if ok {
            matched += 1;
        }
        match (ok, known.contains_key(&case.id)) {
            (false, false) => {
                unexpected.push(format!(
                    "{}\n    source: {:?}\n    {}",
                    case.id,
                    case.source,
                    describe_diff(expected, actual)
                ));
            }
            (true, true) => fixed.push(case.id.clone()),
            _ => {}
        }
        if !ok && let Some(dir) = &dump {
            let line =
                serde_json::json!({"id": case.id, "source": case.source, "expected": expected, "actual": actual});
            let path = std::path::Path::new(dir).join("differential.jsonl");
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            text.push_str(&line.to_string());
            text.push('\n');
            let _ = std::fs::write(path, text);
        }
    }
    println!("differential: {matched}/{} match the reference engine", checked.len());
    assert!(
        unexpected.is_empty(),
        "{} unexpected divergences:\n{}",
        unexpected.len(),
        unexpected.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
    assert!(fixed.is_empty(), "known divergences now match; remove them from known-divergences.toml: {fixed:?}");
}
