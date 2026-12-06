//! `scribra check` (ADR 0019, Addendum A4).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use scribra::syntax::{Position, Severity};
use scribra::{Capabilities, Diagnostic, Engine, HtmlOptions, SourceFile};
use serde_json::{Value as Json, json};

use crate::{CheckArgs, Format, Mode};

/// Layout version of the JSON output; changes only on breaking changes.
const JSON_VERSION: u32 = 1;

/// Folders never searched.
const SKIPPED_DIRS: &[&str] = &["node_modules", "target", "bin", "obj"];

/// The template mode for a path under `--mode auto`, or `None` to skip it.
fn mode_for(path: &Path) -> Option<Mode> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".html") || name.ends_with(".htm") {
        Some(Mode::Html)
    } else if [".sbn", ".scriban", ".sbn-txt", ".liquid"].iter().any(|e| name.ends_with(e)) {
        Some(Mode::Text)
    } else {
        None
    }
}

/// Files to check, in a stable order.
fn collect(paths: &[PathBuf], forced: Mode) -> Result<Vec<(PathBuf, Mode)>, String> {
    let mut files = Vec::new();
    for path in paths {
        let metadata = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if metadata.is_dir() {
            walk(path, forced, &mut files)?;
        } else {
            // A file named explicitly is always checked.
            let mode = match forced {
                Mode::Auto => mode_for(path).unwrap_or(Mode::Text),
                mode => mode,
            };
            files.push((path.clone(), mode));
        }
    }
    Ok(files)
}

fn walk(dir: &Path, forced: Mode, files: &mut Vec<(PathBuf, Mode)>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Ok(file_type) = std::fs::symlink_metadata(&path).map(|m| m.file_type()) else { continue };
        if file_type.is_dir() {
            if !name.starts_with('.') && !SKIPPED_DIRS.contains(&name) {
                walk(&path, forced, files)?;
            }
        } else if file_type.is_file()
            && let Some(mode) = mode_for(&path)
        {
            files.push((path, if forced == Mode::Auto { mode } else { forced }));
        }
    }
    Ok(())
}

/// A diagnostic resolved for output.
struct Report {
    file: String,
    start: Option<Position>,
    end: Option<Position>,
    diagnostic: Diagnostic,
}

impl Report {
    fn new(file: &str, source: &SourceFile, diagnostic: Diagnostic) -> Self {
        let (start, end) = match &diagnostic.location {
            Some(location) => {
                let start = if location.position == Position::EOF {
                    source.position(source.text().len() as u32)
                } else {
                    location.position
                };
                let end_offset = location.span.end.max(location.span.start);
                let end = if location.position == Position::EOF { start } else { source.position(end_offset) };
                (Some(start), Some(end))
            }
            None => (None, None),
        };
        Report { file: file.to_string(), start, end, diagnostic }
    }

    fn is_error(&self) -> bool {
        self.diagnostic.severity == Severity::Error
    }

    fn text(&self) -> String {
        let d = &self.diagnostic;
        let location = match self.start {
            Some(p) => format!("{}:{}:{}", self.file, p.line + 1, p.column + 1),
            None => self.file.clone(),
        };
        let mut line = format!("{location}: {}[{}]: {}", d.severity, d.code, d.message);
        if let Some(help) = &d.help {
            line.push_str(&format!("\n  help: {help}"));
        }
        for note in &d.notes {
            line.push_str(&format!("\n  note: {note}"));
        }
        line
    }

    fn json(&self) -> Json {
        let d = &self.diagnostic;
        let one_based = |p: Option<Position>, f: fn(Position) -> u32| p.map(|p| f(p) + 1);
        json!({
            "file": self.file,
            "line": one_based(self.start, |p| p.line),
            "column": one_based(self.start, |p| p.column),
            "end_line": one_based(self.end, |p| p.line),
            "end_column": one_based(self.end, |p| p.column),
            "severity": d.severity.to_string(),
            "code": d.code.to_string(),
            "category": format!("{:?}", d.category).to_ascii_lowercase(),
            "message": d.message,
            "help": d.help,
        })
    }
}

pub(crate) fn run(args: &CheckArgs) -> Result<ExitCode, String> {
    let files = collect(&args.paths, args.mode)?;
    let engine =
        Engine::builder().capabilities(Capabilities { raw_html: args.raw_html, ..Capabilities::default() }).build();
    let options = HtmlOptions { prefix: args.prefix.clone(), ..HtmlOptions::default() };
    let mut reports = Vec::new();
    for (path, mode) in &files {
        let display = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{display}: {e}"))?;
        let result = match mode {
            Mode::Html => engine.compile_html_named(&display, &text, &options).map(drop),
            _ => engine.compile_named(&display, &text).map(drop),
        };
        if let Err(error) = result {
            let source = SourceFile::new(display.as_str(), text.as_str());
            match error.diagnostics() {
                Some(diagnostics) => {
                    reports.extend(diagnostics.iter().map(|d| Report::new(&display, &source, d.clone())));
                }
                None => return Err(format!("{display}: {error}")),
            }
        }
    }
    let errors = reports.iter().filter(|r| r.is_error()).count();
    let warnings = reports.len() - errors;
    match args.format {
        Format::Text => {
            for report in &reports {
                println!("{}", report.text());
            }
            eprintln!(
                "{} file{} checked: {errors} error{}, {warnings} warning{}",
                files.len(),
                plural(files.len()),
                plural(errors),
                plural(warnings)
            );
        }
        Format::Json => {
            let document = json!({
                "version": JSON_VERSION,
                "files": files.len(),
                "errors": errors,
                "warnings": warnings,
                "diagnostics": reports.iter().map(Report::json).collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?);
        }
    }
    let failed = errors > 0 || (args.deny_warnings && warnings > 0);
    Ok(if failed { ExitCode::from(1) } else { ExitCode::SUCCESS })
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
