//! Exercise the public boundary between a verified merge and unrelated project inputs.
mod import_targets;
mod project_inputs;
#[path = "../support/mod.rs"]
mod support;
use serde_json::Value;
use std::{
    ffi::OsString,
    fs,
    path::Path,
    process::{Command, Output},
};

use support::git;

fn commit(root: &Path, message: &str, files: &[(&str, &str)]) {
    for (file, contents) in files {
        fs::write(root.join(file), contents).unwrap();
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

fn project(root: &Path, config: &str, files: &[(&str, &str)]) {
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join("tsconfig.json"), config).unwrap();
    commit(root, "base", files);
    git(root, &["branch", "topic"]);
}

fn merge_topic(root: &Path) {
    git(root, &["switch", "-q", "ours"]);
    git(root, &["merge", "--no-ff", "-qm", "merge topic", "topic"]);
}

fn checker() -> OsString {
    std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into())
}

fn typesmith(root: &Path, args: &[&str]) -> Output {
    support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(args)
        .args(["--json", "--checker"])
        .arg(checker())
        .output()
        .unwrap()
}

fn unresolved(root: &Path, file: &str, code: u64) {
    let original = fs::read(root.join(file)).unwrap();
    let output = typesmith(root, &["repair", "--write"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "unresolved", "{report}");
    assert_eq!(report["diagnostics"][0]["file"], file);
    assert_eq!(report["diagnostics"][0]["code"], code);
    assert_eq!(fs::read(root.join(file)).unwrap(), original);
}

fn passing_compiler(root: &Path) {
    let out = Command::new(checker())
        .current_dir(root)
        .args([
            "--project",
            "tsconfig.json",
            "--noEmit",
            "--pretty",
            "false",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

const ENTRY_PROJECT: &str = r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]},"files":["entry.ts"]}"#;

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn inherited_duplicate_property_remains_unresolved() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    project(
        root,
        ENTRY_PROJECT,
        &[("entry.ts", "export const data = { age: 4 };\n")],
    );
    commit(
        root,
        "duplicate the same value in one parent",
        &[("entry.ts", "export const data = { age: 4, age: 4 };\n")],
    );
    git(root, &["switch", "-q", "topic"]);
    commit(root, "document the fixture", &[("notes.txt", "topic\n")]);
    merge_topic(root);
    unresolved(root, "entry.ts", 1117);
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn printed_patch_applies_with_lone_cr_and_no_final_lf() {
    use std::io::Write;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let imports = "import { value } from './old'; export { value };";
    project(
        root,
        r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]}}"#,
        &[
            ("old.ts", "export const value = 1;\n"),
            ("peer.ts", imports),
        ],
    );
    git(root, &["config", "core.autocrlf", "false"]);
    git(root, &["mv", "old.ts", "new.ts"]);
    commit(
        root,
        "move the provider",
        &[("peer.ts", &imports.replace("./old", "./new"))],
    );
    git(root, &["switch", "-q", "topic"]);
    let source = format!("// preceding TypeScript line\r{imports}");
    let with_final_cr = format!("{source}\r");
    commit(
        root,
        "add callers on CR-delimited TypeScript lines",
        &[("caller.ts", &source), ("final-cr.ts", &with_final_cr)],
    );
    merge_topic(root);
    let preview = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(["repair", "--diff", "--checker"])
        .arg(checker())
        .output()
        .unwrap();
    assert!(preview.status.success(), "{preview:?}");
    let mut patch = tempfile::NamedTempFile::new().unwrap();
    patch.write_all(&preview.stdout).unwrap();
    let file = patch.path().to_str().unwrap();
    git(root, &["apply", "--check", file]);
    git(root, &["apply", file]);
    for (path, before) in [("caller.ts", source), ("final-cr.ts", with_final_cr)] {
        assert_eq!(
            fs::read(root.join(path)).unwrap(),
            before.replace("./old", "./new").as_bytes()
        );
    }
}
