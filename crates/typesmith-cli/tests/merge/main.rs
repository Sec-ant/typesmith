//! Exercise merge outcomes and published Git tree IDs through the CLI.
mod git_policy;
#[path = "../support/mod.rs"]
mod support;
mod working_tree_inputs;
use std::{ffi::OsStr, fs, path::Path, process::Output};

use support::git;

fn commit(root: &Path, message: &str) {
    git(root, &["add", "--all"]);
    git(root, &["commit", "-qm", message]);
}

fn merge(root: &Path, args: &[&str], checker: &OsStr, expected: i32) -> Output {
    let result = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(["merge", "topic", "--checker"])
        .arg(checker)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(expected), "{args:?}: {result:?}");
    result
}

#[test]
fn source_conflict_is_reported_before_running_a_checker() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "base"]);
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    let code = root.join("api.ts");
    fs::write(&code, "export const value = 0;\n").unwrap();
    commit(root, "base");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(&code, "export const value = 1;\n").unwrap();
    commit(root, "topic changes the value");
    git(root, &["switch", "-q", "base"]);
    fs::write(&code, "export const value = 2;\n").unwrap();
    commit(root, "ours changes the value");
    let head = git(root, &["rev-parse", "HEAD"]);
    let index = git(root, &["ls-files", "--stage", "-z"]);
    let result = merge(
        root,
        &["--write-tree", "--json"],
        OsStr::new("unavailable-checker"),
        1,
    );
    let outcome: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(outcome["status"], "conflicted");
    assert_eq!(outcome["paths"], serde_json::json!(["api.ts"]));
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["ls-files", "--stage", "-z"]), index);
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn writes_a_repaired_tree_without_changing_the_callers_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = root.join("app");
    fs::create_dir(&project).unwrap();
    git(root, &["init", "-qb", "ours"]);
    fs::write(project.join("tsconfig.json"), r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]}}"#).unwrap();
    fs::write(project.join("old.ts"), "export const ready = true;\n").unwrap();
    let old = "import { ready } from './old'; export const value = ready;\n";
    let new = old.replace("'./old'", "'./new'");
    fs::write(project.join("existing.ts"), old).unwrap();
    commit(root, "publish module");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(project.join("consumer.ts"), old).unwrap();
    commit(root, "add consumer");
    git(root, &["switch", "-q", "ours"]);
    git(root, &["mv", "app/old.ts", "app/new.ts"]);
    fs::write(project.join("existing.ts"), &new).unwrap();
    commit(root, "move the module");
    fs::write(root.join("notes.txt"), "staged notes\n").unwrap();
    git(root, &["add", "notes.txt"]);
    fs::write(root.join("notes.txt"), "worktree notes\n").unwrap();

    let head = git(root, &["rev-parse", "HEAD"]);
    let index = git(root, &["ls-files", "--stage", "-z"]);
    let initial = git(root, &["status", "--porcelain"]);
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let preview = merge(&project, &["--diff"], &checker, 0);
    assert!(
        String::from_utf8(preview.stdout)
            .unwrap()
            .contains("app/consumer.ts")
    );
    let check = merge(&project, &["--check", "--json"], &checker, 1);
    let outcome: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(outcome["status"], "checked");
    assert_eq!(outcome["result"]["status"], "repaired");
    let written = merge(&project, &["--write-tree"], &checker, 0);
    let tree = std::str::from_utf8(&written.stdout).unwrap().trim();
    assert_eq!(git(root, &["cat-file", "-t", tree]), b"tree\n");
    assert_eq!(
        git(root, &["show", &format!("{tree}:app/consumer.ts")]),
        new.as_bytes()
    );
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["ls-files", "--stage", "-z"]), index);
    assert_eq!(git(root, &["status", "--porcelain"]), initial);
    assert_eq!(
        fs::read(root.join("notes.txt")).unwrap(),
        b"worktree notes\n"
    );
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn checks_a_parent_project_after_the_other_branch_removes_the_invoking_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let caller = root.join("old-directory");
    git(root, &["init", "-qb", "ours"]);
    fs::create_dir(&caller).unwrap();
    fs::write(caller.join("notes.txt"), "old notes").unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"module":"esnext","types":[],"lib":["es5"]},"files":["entry.ts"]}"#,
    )
    .unwrap();
    fs::write(root.join("entry.ts"), "export const value = 1;").unwrap();
    commit(root, "base");
    git(root, &["switch", "-qc", "topic"]);
    git(root, &["rm", "-qr", "old-directory"]);
    commit(root, "remove the directory used to launch Typesmith");
    git(root, &["switch", "-q", "ours"]);
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let preview = merge(
        &caller,
        &["-p", "../tsconfig.json", "--check", "--json"],
        &checker,
        0,
    );
    let output: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(output["status"], "checked");
    assert_eq!(output["result"]["status"], "clean");
    assert!(caller.join("notes.txt").is_file());
}
