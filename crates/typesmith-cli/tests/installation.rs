//! Reject a prepared installation when its inputs differ from the candidate.
mod support;

use std::{fs, path::Path};
use support::git;

fn prepare_repo(manifest: &str) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join("package.json"), manifest).unwrap();
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(root.join(".gitignore"), "node_modules/\n.npmrc\n").unwrap();
    fs::create_dir(root.join("node_modules")).unwrap();
    temp
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

fn check_input(root: &Path, expected: &str) {
    let out = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args([
            "merge",
            "topic",
            "--json",
            "--write-tree",
            "--checker",
            "unavailable-checker",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["status"], "incompatible");
    assert!(
        result["reason"].as_str().unwrap().contains(expected),
        "{result}"
    );
}

#[test]
fn ignored_installation_policy_is_compared_at_the_reused_root() {
    let temp = prepare_repo(r#"{"devDependencies":{"api":"1.0.0"}}"#);
    let root = temp.path();
    commit(root, "declare dev dependency");
    git(root, &["branch", "topic"]);
    fs::write(root.join(".npmrc"), "omit=dev\n").unwrap();
    check_input(root, ".npmrc");
}

#[cfg(unix)]
#[test]
fn retargeted_archive_symlink_invalidates_the_installed_dependency() {
    use std::os::unix::fs::symlink;
    let temp = prepare_repo(r#"{"dependencies":{"api":"file:current.tgz"}}"#);
    let root = temp.path();
    for (version, content) in [("v1.tgz", "first"), ("v2.tgz", "second")] {
        fs::write(root.join(version), content).unwrap();
    }
    let link = root.join("current.tgz");
    symlink("v1.tgz", &link).unwrap();
    commit(root, "install the first archive");
    git(root, &["switch", "-qc", "topic"]);
    fs::remove_file(&link).unwrap();
    symlink("v2.tgz", &link).unwrap();
    commit(root, "point the same specifier at the second archive");
    git(root, &["switch", "-q", "ours"]);
    check_input(root, "current.tgz");
}
