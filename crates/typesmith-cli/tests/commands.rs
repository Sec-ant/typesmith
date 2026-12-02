//! Exercise the command-line contracts used by shell and CI callers.

use std::{
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn rejects_conflicting_output_modes_before_opening_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    for pair in [
        ["--check", "--write"],
        ["--diff", "--write"],
        ["--diff", "--check"],
    ] {
        let output = run(dir.path(), &["repair", pair[0], pair[1]]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let usage = String::from_utf8(output.stderr).unwrap();
        assert!(usage.contains(pair[0]) && usage.contains(pair[1]));
    }
}

#[test]
fn reports_repository_errors_as_machine_readable_errors_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(dir.path(), &["repair", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["status"], "error");
    assert!(error["message"].as_str().is_some_and(|s| !s.is_empty()));
}
