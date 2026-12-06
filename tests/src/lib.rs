//! Shared support for the Scribra test suites: the upstream fixture harness
//! (a port of the reference engine's `TestParser.TestFile`), its default
//! model, special functions and template loader.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

pub mod differential;

use scribra::{
    Args, Context, Engine, Function, IncludeRequest, Language, Object, ParamInfo, ParamKind, Signature, TemplateLoader,
    Value,
};

/// Root of the vendored upstream compatibility material.
pub fn upstream_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("compatibility").join("upstream")
}

/// The directory holding the fixture categories (`000-basic`, ...).
pub fn fixtures_dir() -> PathBuf {
    upstream_dir().join("TestFiles")
}

/// One fixture: an input file and its expected output.
#[derive(Clone, Debug)]
pub struct Fixture {
    /// `category/file.txt`.
    pub id: String,
    /// Template source.
    pub input: String,
    /// Expected output (or error text).
    pub expected: String,
}

/// Lists the fixtures of a category, sorted by name.
pub fn list_fixtures(category: &str) -> Vec<Fixture> {
    let dir = fixtures_dir().join(category);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".txt") && !n.ends_with(".out.txt"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            // Like .NET `File.ReadAllText`, a leading BOM is not content.
            let read = |n: &str| {
                let text = std::fs::read_to_string(dir.join(n)).unwrap_or_default();
                text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text)
            };
            let input = read(&name);
            let out_name = format!("{}.out.txt", name.trim_end_matches(".txt"));
            let expected = read(&out_name);
            Fixture { id: format!("{category}/{name}"), input, expected }
        })
        .collect()
}

/// Extracts the examples of a builtin documentation page
/// (`builtins/<object>.md`) like the reference test suite does.
pub fn list_builtin_doc_tests(object: &str) -> Vec<Fixture> {
    let path = upstream_dir().join("builtins").join(format!("{object}.md"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let header = format!("### `{object}.");
    let mut tests = Vec::new();
    let mut function: Option<String> = None;
    let mut state = 0;
    let mut input = String::new();
    let mut output = String::new();
    let mut counters: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.lines() {
        let line = line.replace("{{ \"{{\" }}", "{{").replace("{{ \"}}\" }}", "}}");
        match state {
            0 => {
                if let Some(rest) = line.strip_prefix(&header)
                    && let Some(end) = rest.find('`')
                {
                    let name = &rest[..end];
                    if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                        function = Some(format!("{object}.{name}"));
                    }
                }
                if function.is_some() && line.starts_with("```scriban-html") {
                    state = 1;
                    input.clear();
                    output.clear();
                }
            }
            1 => {
                if line == "```" {
                    state = 2;
                } else {
                    input.push_str(&line);
                    input.push('\n');
                }
            }
            2 => {
                if line.starts_with("```html") {
                    state = 3;
                }
            }
            _ => {
                if line == "```" {
                    let name = function.clone().unwrap_or_default();
                    let n = counters.entry(name.clone()).or_default();
                    *n += 1;
                    tests.push(Fixture {
                        id: format!("doc/{name}#{n}"),
                        input: input.clone(),
                        expected: output.clone(),
                    });
                    state = 0;
                } else {
                    output.push_str(&line);
                    output.push('\n');
                }
            }
        }
    }
    tests
}

/// `object.ToString()` of .NET for a value appended to a string.
fn dotnet_concat(ctx: &mut Context<'_>, value: &Value) -> scribra::Result<String> {
    Ok(match value {
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => ctx.to_string_or_empty(other)?,
    })
}

fn special_functions(model: &Object) {
    let concat_strings = Function::host(
        "special_concat_strings",
        Signature::new(vec![
            ParamInfo::optional("a", ParamKind::OptionalString, "default_a"),
            ParamInfo::optional("b", ParamKind::OptionalString, "default_b"),
            ParamInfo::optional("c", ParamKind::OptionalString, "default_c"),
        ]),
        |ctx: &mut Context<'_>, args: &mut Args| {
            let a = ctx.to_string_or_empty(args.get(0))?;
            let b = ctx.to_string_or_empty(args.get(1))?;
            let c = ctx.to_string_or_empty(args.get(2))?;
            Ok(Value::from(format!("a: {a}, b: {b}, c: {c}")))
        },
    );
    let concat_string_and_params = Function::host(
        "special_concat_string_and_params",
        Signature::new(vec![ParamInfo::new("a", ParamKind::OptionalString), ParamInfo::new("args", ParamKind::Any)])
            .with_rest(),
        |ctx: &mut Context<'_>, args: &mut Args| {
            let mut out = format!("a: {}", ctx.to_string_or_empty(args.get(0))?);
            if let Value::Array(rest) = args.get(1).clone() {
                for (i, v) in rest.to_vec().iter().enumerate() {
                    out.push_str(&format!(", v{i}: {}", dotnet_concat(ctx, v)?));
                }
            }
            Ok(Value::from(out))
        },
    );
    let concat_params = Function::host(
        "special_concat_params",
        Signature::new(vec![ParamInfo::new("args", ParamKind::Any)]).with_rest(),
        |ctx: &mut Context<'_>, args: &mut Args| {
            let mut out = String::new();
            if let Value::Array(rest) = args.get(0).clone() {
                for (i, v) in rest.to_vec().iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&format!("v{i}: {}", dotnet_concat(ctx, v)?));
                }
            }
            Ok(Value::from(out))
        },
    );
    model.insert("special_concat_strings", Value::Function(concat_strings));
    model.insert("special_concat_string_and_params", Value::Function(concat_string_and_params));
    model.insert("special_concat_params", Value::Function(concat_params));
}

fn item(title: &str, kind: &str) -> Value {
    let o = Object::new();
    o.insert("title", Value::from(title));
    o.insert("type", Value::from(kind));
    Value::Object(o)
}

/// The default model of the reference test suite.
pub fn default_model() -> Value {
    let model = fixture_objects();
    special_functions(&model);
    Value::Object(model)
}

/// The reference suite's data model without its special functions (what the
/// oracle imports for `"fixture": true`).
pub fn fixture_data_model() -> Value {
    Value::Object(fixture_objects())
}

fn fixture_objects() -> Object {
    let model = Object::new();
    let page = Object::new();
    page.insert("title", Value::from("This is a title"));
    model.insert("page", Value::Object(page));
    let user = Object::new();
    user.insert("name", Value::from("John"));
    model.insert("user", Value::Object(user));
    model.insert("product", item("Orange", "fruit"));
    model.insert(
        "products",
        Value::from(vec![
            item("Orange", "fruit"),
            item("Banana", "fruit"),
            item("Apple", "fruit"),
            item("Computer", "electronics"),
            item("Mobile Phone", "electronics"),
            item("Table", "furniture"),
            item("Sofa", "furniture"),
        ]),
    );
    model
}

/// Port of the reference suite's `CustomTemplateLoader`.
#[derive(Debug, Default)]
pub struct CustomTemplateLoader;

impl TemplateLoader for CustomTemplateLoader {
    fn resolve(&self, request: IncludeRequest<'_>) -> Result<Option<String>, String> {
        Ok((request.name != "null").then(|| request.name.to_string()))
    }

    fn load(&self, path: &str) -> Result<Option<String>, String> {
        let text = match path {
            "invalid" => "Invalid script with syntax error: {{ 1 + }}",
            "invalid2" => return Ok(None),
            "arguments" => "{{ $1 }} + {{ $2 }}",
            "product" => "product: {{ product.title }}",
            "nested_templates" => "{{ include 'header' }} {{ include 'body' }} {{ include 'footer' }}",
            "body" => "body {{ include 'body_detail' }}",
            "header" => "This is a header",
            "body_detail" => "This is a body_detail",
            "footer" => "This is a footer",
            "recursive_nested_templates" => {
                "{{$1}}{{ x = x ?? 0; x = x + 1; if x < 5; include 'recursive_nested_templates' ($1 + 1); end }}"
            }
            "multilines" => "Line 1\nLine 2\nLine 3",
            "nested_templates_with_indent" => "  {{ include 'multilines'}}",
            "named_arguments" => "{{ $.this_arg }}",
            "named_arguments_promoted" => "{{ $this_arg }}",
            "named_arguments_promoted_2" => "A{{x}}B{{$x}}C{{$.x}}D{{$y}}",
            "named_arguments_promoted_array_types" => concat!(
                "{{ $1 | object.typeof }}::{{ $1 }}\n",
                "{{ $.x | object.typeof }}::{{ $.x }}=={{ $x | object.typeof }}::{{ $x }}\n",
                "{{ $.y | object.typeof }}::{{ $.y }}=={{ $y | object.typeof }}::{{ $y }}"
            ),
            "named_arguments_promoted_persist_1" => concat!(
                "{{- x = $_ -}}\n",
                "ORG({{ $_ | object.keys }})\n",
                "X({{ x | object.keys }})\n",
                "{{ for c in $_.header.components2 -}}\n",
                "{{ include 'named_arguments_promoted_persist_2' _:c }}\n",
                "{{- end }}\n",
                "ORG({{ $_ | object.keys }})\n",
                "X({{ x | object.keys }})"
            ),
            "named_arguments_promoted_persist_2" => "OUT({{- $_ -}})",
            "named_arguments_caller_ctx_table" => concat!(
                "{{ for r in table.rows ~}}\n",
                "ROW \"{{r.label}}\" {{ include 'named_arguments_caller_ctx_row' _:r }}\n",
                "{{ end }}"
            ),
            "named_arguments_caller_ctx_row" => concat!(
                "{{ for c in $_.cells }}\n",
                "CELL {{ include 'named_arguments_caller_ctx_cell' _:c ~}}\n",
                "{{ end }}"
            ),
            "named_arguments_caller_ctx_cell" => "CONTENT {{ include 'named_arguments_caller_ctx_content' _:$_ }}",
            "named_arguments_caller_ctx_content" => "{{ $_.value }}",
            other => other,
        };
        Ok(Some(text.to_string()))
    }
}

/// The engine used for fixtures of the given language.
pub fn fixture_engine(language: Language) -> Engine {
    Engine::builder().loader(CustomTemplateLoader).language(language).build()
}

/// Renders a template the way the reference suite does: parse errors are
/// joined with newlines, runtime errors replace the output.
pub fn render_like_reference(engine: &Engine, input: &str, model: &Value) -> String {
    match engine.compile_named("text", input) {
        Err(e) => e.to_reference_string(),
        Ok(template) => match template.render_value(model) {
            Ok(out) => out,
            Err(e) => e.to_reference_string(),
        },
    }
}

/// The language a fixture is parsed with (from its name).
pub fn fixture_language(id: &str) -> Option<Language> {
    if id.contains("liquid") {
        None
    } else if id.contains("scientific") {
        Some(Language::Scientific)
    } else {
        Some(Language::Default)
    }
}

/// Outcome of a fixture run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Output matched.
    Pass,
    /// Output differed.
    Fail {
        /// What Scribra produced.
        actual: String,
    },
    /// The fixture uses an unsupported frontend.
    Unsupported(&'static str),
    /// The run panicked (a bug) or did not finish in time.
    Crash(String),
}

/// Runs a fixture on a thread with a large stack and a time limit.
pub fn run_fixture(fixture: &Fixture) -> Outcome {
    let Some(language) = fixture_language(&fixture.id) else {
        return Outcome::Unsupported("Liquid frontend (Phase 7)");
    };
    if fixture.id.starts_with("600-ast/") {
        return Outcome::Unsupported(".NET AST visualizer output");
    }
    let input = fixture.input.clone();
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().stack_size(256 * 1024 * 1024).spawn(move || {
        let engine = fixture_engine(language);
        let model = default_model();
        let out = render_like_reference(&engine, &input, &model);
        let _ = tx.send(out);
    });
    if let Err(e) = spawned {
        return Outcome::Crash(format!("cannot spawn: {e}"));
    }
    match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(actual) if actual == fixture.expected => Outcome::Pass,
        Ok(actual) => Outcome::Fail { actual },
        Err(mpsc::RecvTimeoutError::Timeout) => Outcome::Crash("timeout".into()),
        Err(mpsc::RecvTimeoutError::Disconnected) => Outcome::Crash("panic".into()),
    }
}

/// Reads `known-failures.toml`: `"id" = "reason"` lines (a flat TOML table).
pub fn known_failures() -> BTreeMap<String, String> {
    read_flat_toml(&Path::new(env!("CARGO_MANIFEST_DIR")).join("compatibility").join("known-failures.toml"))
}

/// Reads a flat TOML table of `"key" = "value"` lines.
pub fn read_flat_toml(path: &Path) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        if let Some((key, value)) = line.split_once(" = ") {
            let key = key.trim().trim_matches('"').to_string();
            let value = value.trim().trim_matches('"').to_string();
            map.insert(key, value);
        }
    }
    map
}

/// Writes a short diff description.
pub fn describe_diff(expected: &str, actual: &str) -> String {
    let e: Vec<char> = expected.chars().collect();
    let a: Vec<char> = actual.chars().collect();
    let first = e.iter().zip(a.iter()).position(|(x, y)| x != y).unwrap_or(e.len().min(a.len()));
    let start = first.saturating_sub(30);
    let snip = |v: &[char]| -> String { v[start.min(v.len())..(first + 50).min(v.len())].iter().collect() };
    format!("at char {first}: expected {:?} | actual {:?}", snip(&e), snip(&a))
}
