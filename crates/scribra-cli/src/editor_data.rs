//! `scribra gen-editor-data` (ADR 0019, Addendum A1): editor data files
//! generated from the directive catalog, so that any editor completes and
//! documents the directives without an extension.

use std::process::ExitCode;

use scribra_html::{COMMON_COMPUTED_ATTRIBUTES, DIRECTIVES, DirectiveInfo};
use serde_json::{Value as Json, json};

use crate::EditorDataArgs;

/// Default documentation of HTML mode.
pub(crate) const DOCS_URL: &str = "https://github.com/hakistack/scribra/blob/main/docs/html-mode.md";

/// VS Code custom data file name (the `.html-data.json` suffix selects the
/// schema in VS Code).
pub(crate) const VSCODE_FILE: &str = "scribra.html-data.json";
/// JetBrains web-types file name.
pub(crate) const WEB_TYPES_FILE: &str = "web-types.json";

/// The spellings of a directive: `sb-x` and `data-sb-x`.
fn forms(prefix: &str) -> [String; 2] {
    [prefix.to_string(), format!("data-{prefix}")]
}

fn description(d: &DirectiveInfo, prefix: &str) -> String {
    let mut text = d.description.replace("`sb-", &format!("`{prefix}"));
    if !d.examples.is_empty() {
        let examples: Vec<String> = d.examples.iter().map(|e| format!("`{e}`")).collect();
        text.push_str(&format!("\n\nExamples: {}", examples.join(", ")));
    }
    text.push_str(&format!(
        "\n\nAlso written `data-{prefix}{}`; one element uses one form.",
        if d.is_family() { "attr:NAME" } else { d.name }
    ));
    text
}

fn doc_url(base: &str, d: &DirectiveInfo) -> String {
    format!("{base}#{}", d.anchor)
}

/// `scribra.html-data.json` (VS Code `html.customData`, version 1.1).
pub(crate) fn vscode(prefix: &str, docs: &str) -> Json {
    let mut attributes = Vec::new();
    for d in DIRECTIVES {
        let names: Vec<String> = if d.is_family() {
            forms(prefix)
                .iter()
                .flat_map(|form| {
                    COMMON_COMPUTED_ATTRIBUTES
                        .iter()
                        .flat_map(move |a| [format!("{form}attr:{a}"), format!("{form}attr-{a}")])
                })
                .collect()
        } else {
            forms(prefix).iter().map(|form| format!("{form}{}", d.name)).collect()
        };
        for name in names {
            let mut entry = json!({
                "name": name,
                "description": { "kind": "markdown", "value": description(d, prefix) },
                "references": [{ "name": "Scribra HTML mode", "url": doc_url(docs, d) }],
            });
            if !d.examples.is_empty() && !d.is_family() {
                entry["values"] = d.examples.iter().map(|e| json!({ "name": e })).collect();
            }
            attributes.push(entry);
        }
    }
    json!({ "version": 1.1, "tags": [], "globalAttributes": attributes })
}

/// Escapes a literal for a regular expression.
fn regex_escape(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let special = "\\^$.|?*+()[]{}".contains(c);
            special.then_some('\\').into_iter().chain(std::iter::once(c))
        })
        .collect()
}

/// `web-types.json` (JetBrains web-types). Always active: no `framework`.
pub(crate) fn web_types(prefix: &str, docs: &str) -> Json {
    let mut attributes = Vec::new();
    for d in DIRECTIVES {
        let value = if d.takes_value {
            json!({ "kind": "plain", "type": "string", "required": true })
        } else {
            json!({ "kind": "no-value" })
        };
        if d.is_family() {
            attributes.push(json!({
                "name": format!("{prefix}attr:NAME"),
                "pattern": { "regex": format!("(data-)?{}attr[:-].+", regex_escape(prefix)) },
                "description": description(d, prefix),
                "doc-url": doc_url(docs, d),
                "value": value,
            }));
            continue;
        }
        for form in forms(prefix) {
            attributes.push(json!({
                "name": format!("{form}{}", d.name),
                "description": description(d, prefix),
                "doc-url": doc_url(docs, d),
                "value": value,
            }));
        }
    }
    json!({
        "$schema": "https://json.schemastore.org/web-types",
        "name": "scribra",
        "version": env!("CARGO_PKG_VERSION"),
        "description-markup": "markdown",
        "contributions": { "html": { "attributes": attributes } },
    })
}

pub(crate) fn run(args: &EditorDataArgs) -> Result<ExitCode, String> {
    let prefix = args.prefix.to_ascii_lowercase();
    std::fs::create_dir_all(&args.out).map_err(|e| format!("{}: {e}", args.out.display()))?;
    for (name, data) in
        [(VSCODE_FILE, vscode(&prefix, &args.docs_url)), (WEB_TYPES_FILE, web_types(&prefix, &args.docs_url))]
    {
        let path = args.out.join(name);
        let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())? + "\n";
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    eprintln!(
        "VS Code: add \"html.customData\": [\"<path>/{VSCODE_FILE}\"] to .vscode/settings.json\n\
         JetBrains: add \"web-types\": \"<path>/{WEB_TYPES_FILE}\" to a package.json at the project root\n\
         (it covers the files below that package.json's folder)"
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vscode_data_lists_every_directive_in_both_forms() {
        let data = vscode("sb-", DOCS_URL);
        assert_eq!(data["version"], json!(1.1));
        let names: Vec<&str> =
            data["globalAttributes"].as_array().expect("array").iter().filter_map(|a| a["name"].as_str()).collect();
        for name in ["sb-for", "data-sb-for", "sb-else", "data-sb-else-if", "sb-attr:class", "data-sb-attr-class"] {
            assert!(names.contains(&name), "{name} missing");
        }
        let else_entry = data["globalAttributes"].as_array().expect("array").iter().find(|a| a["name"] == "sb-else");
        assert!(else_entry.expect("sb-else").get("values").is_none());
    }

    #[test]
    fn web_types_use_a_pattern_for_computed_attributes() {
        let data = web_types("x-", DOCS_URL);
        let attributes = data["contributions"]["html"]["attributes"].as_array().expect("array");
        let family = attributes.iter().find(|a| a.get("pattern").is_some()).expect("pattern");
        assert_eq!(family["pattern"]["regex"], json!("(data-)?x-attr[:-].+"));
        let else_entry = attributes.iter().find(|a| a["name"] == "data-x-else").expect("data-x-else");
        assert_eq!(else_entry["value"]["kind"], json!("no-value"));
        assert!(data.get("framework").is_none(), "web-types must stay always active");
    }
}
