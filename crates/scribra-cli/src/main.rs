//! `scribra`: command-line tools for Scribra templates (ADR 0019,
//! Addendum A).
//!
//! - `scribra check <paths>...` compiles templates without rendering and
//!   reports diagnostics as `file:line:column: ...` or JSON.
//! - `scribra gen-editor-data [--out DIR]` writes editor data (VS Code
//!   custom data, JetBrains web-types) for the HTML-mode directives.

#![forbid(unsafe_code)]

mod check;
mod editor_data;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "scribra", version, about = "Tools for Scribra templates")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Compile templates without rendering them and report errors.
    ///
    /// Exit status: 0 without errors, 1 with errors (or warnings with
    /// `--deny-warnings`), 2 on usage or I/O errors.
    Check(CheckArgs),
    /// Write editor data for the HTML-mode directives: `scribra.html-data.json`
    /// (VS Code `html.customData`) and `web-types.json` (JetBrains).
    GenEditorData(EditorDataArgs),
}

#[derive(Debug, clap::Args)]
struct CheckArgs {
    /// Template files or folders (folders are searched recursively).
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Template mode. `auto` picks HTML mode for `.html`/`.htm` and text
    /// mode for `.sbn`, `.scriban`, `.sbn-txt` and `.liquid`.
    #[arg(long, value_enum, default_value_t = Mode::Auto)]
    mode: Mode,
    /// Compile as if the `raw_html` capability were granted (`sb-html`,
    /// `sb-raw`).
    #[arg(long)]
    raw_html: bool,
    /// Directive prefix of HTML templates.
    #[arg(long, default_value = "sb-")]
    prefix: String,
    /// Fail (exit status 1) on warnings too.
    #[arg(long)]
    deny_warnings: bool,
}

#[derive(Debug, clap::Args)]
struct EditorDataArgs {
    /// Output folder.
    #[arg(long, default_value = ".")]
    out: PathBuf,
    /// Directive prefix.
    #[arg(long, default_value = "sb-")]
    prefix: String,
    /// Base URL of the HTML-mode documentation.
    #[arg(long, default_value = editor_data::DOCS_URL)]
    docs_url: String,
}

/// Output format of `check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Format {
    /// `file:line:column: severity[code]: message`.
    Text,
    /// One JSON document (versioned).
    Json,
}

/// Template mode of `check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// By file extension.
    Auto,
    /// HTML mode (ADR 0019).
    Html,
    /// Scriban text mode.
    Text,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Check(args) => check::run(&args),
        Command::GenEditorData(args) => editor_data::run(&args),
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("scribra: {message}");
            ExitCode::from(2)
        }
    }
}
