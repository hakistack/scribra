//! Differential testing against the reference engine.
//!
//! Cases come from two sources:
//!
//! * `differential/curated.txt`: hand-written templates, one per
//!   `=== id` section;
//! * [`generated_cases`]: a deterministic enumeration of operator/operand
//!   combinations (and seeded random compound expressions), each wrapped as
//!   `{{ x = EXPR }}{{ x }}|{{ x | object.typeof }}` so both the value and
//!   its formatting are compared.
//!
//! The reference results live in `differential/golden.jsonl`, produced by the
//! .NET oracle (`tools/scriban-oracle`). Offline runs compare against that
//! file; with `SCRIBRA_ORACLE=<oracle executable>` the oracle is run live and
//! `cargo run -p scribra-tests --bin differential-golden` rewrites the file.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use scribra::{Engine, IncludeRequest, TemplateLoader, Value};
use serde::{Deserialize, Serialize};

/// One differential case.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Case {
    /// Stable identifier.
    pub id: String,
    /// Template source.
    pub source: String,
}

/// The reference engine's answer for a case.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Golden {
    /// Case identifier.
    pub id: String,
    /// Template source (kept so a stale golden file is detected).
    pub source: String,
    /// Rendered output, or the error text when rendering failed.
    pub result: String,
}

/// Directory holding the differential material.
pub fn differential_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("differential")
}

/// Reads the curated cases.
pub fn curated_cases() -> Vec<Case> {
    let path = differential_dir().join("curated.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut cases = Vec::new();
    let mut current: Option<(String, String)> = None;
    for line in text.split_inclusive('\n') {
        if let Some(id) = line.strip_prefix("=== ") {
            if let Some((id, source)) = current.take() {
                cases.push(Case { id, source: finish_source(source) });
            }
            current = Some((format!("curated/{}", id.trim()), String::new()));
        } else if let Some((_, source)) = current.as_mut() {
            source.push_str(line);
        }
    }
    if let Some((id, source)) = current.take() {
        cases.push(Case { id, source: finish_source(source) });
    }
    cases
}

/// Drops the single newline that separates a case from the next header.
fn finish_source(mut source: String) -> String {
    if source.ends_with('\n') {
        source.pop();
    }
    source
}

const ATOMS: &[&str] = &[
    "0",
    "1",
    "-1",
    "7",
    "2147483647",
    "-2147483648",
    "9223372036854775807",
    "3.5",
    "-0.25",
    "1e20",
    "\"a\"",
    "\"10\"",
    "\"\"",
    "true",
    "false",
    "null",
    "[1, 2]",
    "{a: 1}",
    "(1..3)",
];

const BINARY: &[&str] =
    &["+", "-", "*", "/", "//", "%", "^", "<<", ">>", "==", "!=", "<", "<=", ">", ">=", "&&", "||", "??", "..", "..<"];

const UNARY: &[&str] = &["-", "+", "!"];

/// Small deterministic generator (xorshift64*), so the generated corpus is
/// identical on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() % items.len() as u64) as usize]
    }
}

fn wrap(expr: &str) -> String {
    format!("{{{{ x = {expr} }}}}{{{{ x }}}}|{{{{ x | object.typeof }}}}")
}

/// The generated operator corpus.
pub fn generated_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (i, left) in ATOMS.iter().enumerate() {
        for (j, right) in ATOMS.iter().enumerate() {
            for (k, op) in BINARY.iter().enumerate() {
                cases.push(Case {
                    id: format!("gen/binary/{i:02}-{k:02}-{j:02}"),
                    source: wrap(&format!("{left} {op} {right}")),
                });
            }
        }
    }
    for (i, atom) in ATOMS.iter().enumerate() {
        for (k, op) in UNARY.iter().enumerate() {
            cases.push(Case { id: format!("gen/unary/{k:02}-{i:02}"), source: wrap(&format!("{op}{atom}")) });
        }
    }
    // Precedence and associativity: three operands, two operators, no parens.
    let numeric: &[&str] = &["1", "2", "3", "7", "-4", "2.5", "10"];
    let ops: &[&str] = &["+", "-", "*", "/", "//", "%", "^", "<<", ">>", "==", "<", "&&", "||", "??"];
    let mut rng = Rng(0x5C21_B4A0_0761_0001);
    for n in 0..600 {
        let expr = format!(
            "{} {} {} {} {}",
            rng.pick(numeric),
            rng.pick(ops),
            rng.pick(numeric),
            rng.pick(ops),
            rng.pick(numeric)
        );
        cases.push(Case { id: format!("gen/prec/{n:03}"), source: wrap(&expr) });
    }
    cases
}

/// Builtin functions exercised by [`builtin_cases`]. Clock- and
/// randomness-dependent functions (`date.now`, `math.random`, ...) are
/// excluded: their results are not reproducible.
const BUILTINS: &[&str] = &[
    "array.add",
    "array.add_range",
    "array.any",
    "array.compact",
    "array.concat",
    "array.contains",
    "array.cycle",
    "array.each",
    "array.filter",
    "array.first",
    "array.insert_at",
    "array.join",
    "array.last",
    "array.limit",
    "array.map",
    "array.offset",
    "array.remove_at",
    "array.reverse",
    "array.size",
    "array.sort",
    "array.uniq",
    "math.abs",
    "math.ceil",
    "math.divided_by",
    "math.floor",
    "math.format",
    "math.is_number",
    "math.minus",
    "math.modulo",
    "math.plus",
    "math.round",
    "math.times",
    "string.append",
    "string.base64_decode",
    "string.base64_encode",
    "string.capitalize",
    "string.capitalizewords",
    "string.contains",
    "string.downcase",
    "string.empty",
    "string.ends_with",
    "string.equals_ignore_case",
    "string.escape",
    "string.handleize",
    "string.hmac_sha1",
    "string.hmac_sha256",
    "string.hmac_sha512",
    "string.index_of",
    "string.literal",
    "string.lstrip",
    "string.md5",
    "string.pad_left",
    "string.pad_right",
    "string.pluralize",
    "string.prepend",
    "string.remove",
    "string.remove_first",
    "string.remove_last",
    "string.replace",
    "string.replace_first",
    "string.rstrip",
    "string.sha1",
    "string.sha256",
    "string.sha512",
    "string.size",
    "string.slice",
    "string.slice1",
    "string.split",
    "string.starts_with",
    "string.strip",
    "string.strip_newlines",
    "string.to_double",
    "string.to_float",
    "string.to_int",
    "string.to_long",
    "string.truncate",
    "string.truncatewords",
    "string.upcase",
    "string.whitespace",
    "date.add_days",
    "date.add_hours",
    "date.add_milliseconds",
    "date.add_minutes",
    "date.add_months",
    "date.add_seconds",
    "date.add_years",
    "date.parse",
    "date.to_string",
    "timespan.from_days",
    "timespan.from_hours",
    "timespan.from_milliseconds",
    "timespan.from_minutes",
    "timespan.from_seconds",
    "timespan.parse",
    "object.default",
    "object.format",
    "object.from_json",
    "object.has_key",
    "object.has_value",
    "object.keys",
    "object.kind",
    "object.size",
    "object.to_json",
    "object.typeof",
    "object.values",
    "regex.escape",
    "regex.match",
    "regex.matches",
    "regex.replace",
    "regex.split",
    "regex.unescape",
    "html.escape",
    "html.newline_to_br",
    "html.strip",
    "html.url_encode",
    "html.url_escape",
];

/// Piped inputs for [`builtin_cases`].
const INPUTS: &[&str] = &[
    "\"Hello World\"",
    "\"\"",
    "\" a-b_c \\n\"",
    "42",
    "-2.5",
    "[3, 1, 2, 1]",
    "{a: 1, b: \"x\"}",
    "null",
    "(date.parse \"2024-02-29 13:45:10\")",
];

/// First-argument values for [`builtin_cases`].
const ARGS1: &[&str] = &["\"o\"", "1", "-2", "\"%Y-%m-%d\"", "null", "[1, 2]"];

/// Second-argument values for [`builtin_cases`].
const ARGS2: &[&str] = &["\"0\"", "2", "true"];

/// Every builtin applied to a matrix of inputs and arguments.
pub fn builtin_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for function in BUILTINS {
        for (i, input) in INPUTS.iter().enumerate() {
            cases.push(Case { id: format!("builtin/{function}/{i}"), source: wrap(&format!("{input} | {function}")) });
            for (j, a) in ARGS1.iter().enumerate() {
                cases.push(Case {
                    id: format!("builtin/{function}/{i}-{j}"),
                    source: wrap(&format!("{input} | {function} {a}")),
                });
            }
            // Two arguments on a reduced input set keeps the corpus small.
            if i < 4 {
                for (j, a) in ARGS1.iter().enumerate().take(4) {
                    for (k, b) in ARGS2.iter().enumerate() {
                        cases.push(Case {
                            id: format!("builtin/{function}/{i}-{j}-{k}"),
                            source: wrap(&format!("{input} | {function} {a} {b}")),
                        });
                    }
                }
            }
        }
    }
    cases
}

/// Every differential case: curated first, then generated.
pub fn all_cases() -> Vec<Case> {
    let mut cases = curated_cases();
    cases.extend(generated_cases());
    cases.extend(builtin_cases());
    cases
}

/// Loader matching the oracle's: the name `null` resolves to nothing, any
/// other path loads as its own content.
#[derive(Debug, Default)]
pub struct OracleLoader;

impl TemplateLoader for OracleLoader {
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
        Ok((request.name != "null").then(|| request.name.to_string()))
    }

    fn load(&self, path: &str) -> Result<Option<String>, String> {
        Ok(Some(path.to_string()))
    }
}

/// The model the oracle uses (`"fixture": true`).
pub fn oracle_model() -> Value {
    crate::fixture_data_model()
}

/// Renders a case with Scribra the way the oracle reports it.
pub fn render_case(engine: &Engine, model: &Value, case: &Case) -> String {
    crate::render_like_reference(engine, &case.source, model)
}

/// Renders every case on a large-stack thread with a global time limit.
pub fn render_all(cases: &[Case]) -> Result<Vec<String>, String> {
    let cases = cases.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let engine = Engine::builder().loader(OracleLoader).build();
            let model = oracle_model();
            let results: Vec<String> = cases.iter().map(|c| render_case(&engine, &model, c)).collect();
            let _ = tx.send(results);
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(600)).map_err(|e| format!("differential run failed: {e}"))
}

/// Runs the oracle executable over `cases`.
pub fn run_oracle(oracle: &str, cases: &[Case]) -> Result<Vec<Golden>, String> {
    // Local dates print their offset: pin the zone so results are
    // reproducible (Scribra models dates as local times in UTC).
    let mut child = Command::new(oracle)
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("cannot start oracle `{oracle}`: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no oracle stdin")?;
    let requests: Vec<String> = cases
        .iter()
        .map(|c| serde_json::json!({"id": c.id, "mode": "template", "source": c.source, "fixture": true}).to_string())
        .collect();
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        for request in requests {
            writeln!(stdin, "{request}")?;
        }
        Ok(())
    });
    let stdout = child.stdout.take().ok_or("no oracle stdout")?;
    let mut by_id: BTreeMap<String, String> = BTreeMap::new();
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|e| e.to_string())?;
        let response: serde_json::Value = serde_json::from_str(&line).map_err(|e| format!("bad oracle line: {e}"))?;
        let id = response["id"].as_str().unwrap_or_default().to_string();
        let result = if response["ok"].as_bool() == Some(true) {
            response["output"].as_str().unwrap_or_default().to_string()
        } else {
            response["error"].as_str().unwrap_or_default().to_string()
        };
        by_id.insert(id, result);
    }
    writer.join().map_err(|_| "oracle writer panicked")?.map_err(|e| e.to_string())?;
    child.wait().map_err(|e| e.to_string())?;
    cases
        .iter()
        .map(|c| {
            by_id
                .remove(&c.id)
                .map(|result| Golden { id: c.id.clone(), source: c.source.clone(), result })
                .ok_or_else(|| format!("oracle produced no answer for {}", c.id))
        })
        .collect()
}

/// Reads the golden file.
pub fn read_golden() -> Vec<Golden> {
    let path = differential_dir().join("golden.jsonl");
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Writes the golden file.
pub fn write_golden(golden: &[Golden]) -> std::io::Result<()> {
    let mut text = String::new();
    for g in golden {
        text.push_str(&serde_json::to_string(g).map_err(std::io::Error::other)?);
        text.push('\n');
    }
    std::fs::write(differential_dir().join("golden.jsonl"), text)
}

/// Reads `differential/known-divergences.toml` (`"id" = "reason"`).
pub fn known_divergences() -> BTreeMap<String, String> {
    crate::read_flat_toml(&differential_dir().join("known-divergences.toml"))
}
