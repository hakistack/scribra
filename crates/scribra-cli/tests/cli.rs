//! Runs the `scribra` binary: exit status, output formats, editor data.

use std::path::PathBuf;
use std::process::Command;

fn sandbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scribra-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).expect("create");
    std::fs::create_dir_all(dir.join("node_modules")).expect("create");
    std::fs::write(dir.join("ok.html"), "<p sb-if=\"a\">{{ b }}</p>\n").expect("write");
    std::fs::write(dir.join("sub/raw.html"), "<div sb-html=\"h\"></div>\n").expect("write");
    std::fs::write(dir.join("sub/text.sbn"), "{{ if a }}x{{ end }}").expect("write");
    std::fs::write(dir.join("node_modules/skipped.html"), "<p sb-iff>").expect("write");
    std::fs::write(dir.join("notes.md"), "{{ not checked").expect("write");
    dir
}

fn scribra(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_scribra")).args(args).output().expect("run scribra");
    (
        output.status.code().expect("exit code"),
        String::from_utf8(output.stdout).expect("utf-8"),
        String::from_utf8(output.stderr).expect("utf-8"),
    )
}

#[test]
fn check_reports_file_line_column_and_exit_status() {
    let dir = sandbox("check");
    let path = dir.to_str().expect("path");
    let (code, stdout, stderr) = scribra(&["check", path]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let line = stdout.lines().next().expect("a diagnostic");
    assert!(line.contains("raw.html:1:6: error[SBR1105]: "), "{line}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stderr.contains("3 files checked: 1 error, 0 warnings"), "{stderr}");

    let (code, stdout, _) = scribra(&["check", "--raw-html", path]);
    assert_eq!(code, 0, "{stdout}");

    let (code, stdout, _) = scribra(&["check", "--format", "json", path]);
    assert_eq!(code, 1);
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(json["version"], 1);
    assert_eq!(json["files"], 3);
    assert_eq!(json["errors"], 1);
    let d = &json["diagnostics"][0];
    assert_eq!((d["line"].as_u64(), d["column"].as_u64(), d["code"].as_str()), (Some(1), Some(6), Some("SBR1105")));

    let (code, _, stderr) = scribra(&["check", dir.join("missing.html").to_str().expect("path")]);
    assert_eq!(code, 2, "{stderr}");
}

#[test]
fn gen_editor_data_writes_both_files() {
    let dir = sandbox("editor");
    let out = dir.join("editor");
    let (code, stdout, stderr) = scribra(&["gen-editor-data", "--out", out.to_str().expect("path")]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    for file in ["scribra.html-data.json", "web-types.json"] {
        let text = std::fs::read_to_string(out.join(file)).expect(file);
        let _: serde_json::Value = serde_json::from_str(&text).expect("valid json");
        assert!(text.contains("data-sb-for"), "{file}");
    }
}
