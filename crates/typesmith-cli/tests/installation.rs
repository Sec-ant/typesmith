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

#[test]
fn an_ignored_local_package_input_prevents_reusing_the_installed_copy() {
    let temp = prepare_repo(r#"{"dependencies":{"api":"file:vendor/api"}}"#);
    let root = temp.path();
    fs::create_dir_all(root.join("vendor/api")).unwrap();
    fs::write(
        root.join("vendor/api/package.json"),
        r#"{"name":"api","version":"1.0.0","files":["generated.d.ts"]}"#,
    )
    .unwrap();
    fs::write(
        root.join(".gitignore"),
        "node_modules/\nvendor/api/generated.d.ts\n",
    )
    .unwrap();
    commit(root, "track the local package manifest");
    git(root, &["branch", "topic"]);
    fs::write(
        root.join("vendor/api/generated.d.ts"),
        "export declare const value: string;",
    )
    .unwrap();
    fs::create_dir(root.join("node_modules/api")).unwrap();
    fs::copy(
        root.join("vendor/api/generated.d.ts"),
        root.join("node_modules/api/generated.d.ts"),
    )
    .unwrap();
    check_input(root, "vendor/api");
}

#[test]
#[ignore = "requires the selected compiler"]
fn a_directory_with_a_patch_suffix_is_not_an_installation_policy() {
    let temp = prepare_repo("{}");
    let root = temp.path();
    fs::create_dir(root.join("notes.patch")).unwrap();
    fs::write(root.join("notes.patch/index.txt"), "notes").unwrap();
    #[cfg(unix)]
    {
        fs::write(
            root.join(".gitignore"),
            "node_modules/\n.npmrc\nmissing.patch\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("absent-patch", root.join("missing.patch")).unwrap();
    }
    fs::write(root.join("app.ts"), "export {};").unwrap();
    commit(root, "track notes beside the installation");
    git(root, &["branch", "topic"]);
    let out = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(["merge", "topic", "--json", "--checker"])
        .arg(std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into()))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[cfg(unix)]
#[test]
fn a_linked_manifest_resolves_file_dependencies_from_its_logical_location() {
    let temp = prepare_repo("{}");
    let root = temp.path();
    fs::create_dir(root.join("meta")).unwrap();
    fs::create_dir(root.join("vendor")).unwrap();
    fs::rename(root.join("package.json"), root.join("meta/manifest.json")).unwrap();
    fs::write(
        root.join("meta/manifest.json"),
        r#"{"dependencies":{"api":"file:vendor/api.tgz"}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink("meta/manifest.json", root.join("package.json")).unwrap();
    fs::write(root.join("vendor/api.tgz"), b"original archive").unwrap();
    commit(root, "use a linked manifest to install a local archive");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(root.join("vendor/api.tgz"), b"replacement archive").unwrap();
    commit(root, "replace the archive without changing the manifest");
    git(root, &["switch", "-q", "ours"]);
    check_input(root, "file:vendor/api.tgz");
}
