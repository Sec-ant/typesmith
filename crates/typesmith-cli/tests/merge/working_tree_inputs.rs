//! Check whether installed dependencies, sources and submodules can be used for a merge.
use super::{commit, git, merge};
use std::{ffi::OsStr, fs, process::Command};

#[test]
fn merge_reports_a_dependency_change_before_reusing_the_callers_install() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"api":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("app.ts"),
        "import {value} from 'api'; export {value};",
    )
    .unwrap();
    commit(root, "declare original dependency");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"api":"2.0.0"}}"#,
    )
    .unwrap();
    commit(root, "upgrade dependency");
    git(root, &["switch", "-q", "ours"]);
    fs::write(root.join("readme.txt"), "ours").unwrap();
    commit(root, "add note");
    let absent_install = merge(root, &["--json"], OsStr::new("unavailable-checker"), 1);
    let absent: serde_json::Value = serde_json::from_slice(&absent_install.stdout).unwrap();
    assert_eq!(absent["status"], "incompatible");
    let dep = root.join("node_modules/api");
    fs::create_dir_all(&dep).unwrap();
    fs::write(
        dep.join("package.json"),
        r#"{"name":"api","version":"1.0.0","types":"index.d.ts"}"#,
    )
    .unwrap();
    fs::write(
        dep.join("index.d.ts"),
        "export declare const value: number;",
    )
    .unwrap();

    let head = git(root, &["rev-parse", "HEAD"]);
    let index = git(root, &["ls-files", "-s", "-z"]);
    let output = merge(
        root,
        &["--json", "--write-tree"],
        OsStr::new("unavailable-checker"),
        1,
    );
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["status"], "incompatible");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["ls-files", "-s", "-z"]), index);
    assert_eq!(
        fs::read(dep.join("package.json")).unwrap(),
        br#"{"name":"api","version":"1.0.0","types":"index.d.ts"}"#
    );
}

#[test]
fn changed_file_dependency_contents_require_a_prepared_installation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"api":"file:./api.tgz"}}"#,
    )
    .unwrap();
    fs::write(root.join("api.tgz"), [0x1f, 0x8b, 0xff, 1]).unwrap();
    commit(root, "pin local archive");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(root.join("api.tgz"), [0x1f, 0x8b, 0xff, 2]).unwrap();
    commit(root, "replace contents of the archive");
    git(root, &["switch", "-q", "ours"]);
    fs::create_dir_all(root.join("node_modules/api")).unwrap();
    let output = merge(
        root,
        &["--write-tree", "--json"],
        OsStr::new("unavailable-checker"),
        1,
    );
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["status"], "incompatible");
    assert!(outcome["reason"].as_str().unwrap().contains("api.tgz"));
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn untracked_source_cannot_satisfy_an_import_in_the_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join("tsconfig.json"), r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]}}"#).unwrap();
    fs::write(root.join("app.ts"), "export {};").unwrap();
    commit(root, "declare project");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(
        root.join("client.ts"),
        "import {read} from './local'; export {read};",
    )
    .unwrap();
    commit(root, "add dependency on missing source");
    git(root, &["switch", "-q", "ours"]);
    fs::write(root.join("notes.txt"), "ours").unwrap();
    commit(root, "add note");
    let local = root.join("local.ts");
    fs::write(&local, "export const read = 1;").unwrap();
    let head = git(root, &["rev-parse", "HEAD"]);
    let index = git(root, &["ls-files", "-s", "-z"]);

    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let output = merge(root, &["--write-tree", "--json"], &checker, 1);
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["result"]["status"], "unresolved");
    assert_eq!(outcome["result"]["diagnostics"][0]["code"], 2307);
    assert!(outcome["tree"].is_null());
    assert_eq!(fs::read(&local).unwrap(), b"export const read = 1;");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["ls-files", "-s", "-z"]), index);
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn merge_requires_an_initialized_checkout_to_check_submodule_sources() {
    let temp = tempfile::tempdir().unwrap();
    let submodule = temp.path().join("module-source");
    fs::create_dir(&submodule).unwrap();
    git(&submodule, &["init", "-qb", "main"]);
    fs::write(
        submodule.join("bad.ts"),
        "export const bad: number = 'not a number';\n",
    )
    .unwrap();
    commit(&submodule, "publish TypeScript source");
    let root = temp.path().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-qb", "ours"]);
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[],"lib":["es5"]},"include":["*.ts","sub/**/*.ts"]}"#,
    )
    .unwrap();
    fs::write(root.join("app.ts"), "export {};\n").unwrap();
    git(
        &root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            "--",
            submodule.to_str().unwrap(),
            "sub",
        ],
    );
    commit(&root, "track submodule sources");
    git(&root, &["switch", "-qc", "topic"]);
    fs::write(root.join("topic.txt"), "topic\n").unwrap();
    commit(&root, "add topic note");
    git(&root, &["switch", "-q", "ours"]);
    fs::write(root.join("ours.txt"), "ours\n").unwrap();
    commit(&root, "add mainline note");
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let actual = Command::new(&checker)
        .current_dir(&root)
        .args([
            "--noEmit",
            "--pretty",
            "false",
            "--project",
            "tsconfig.json",
        ])
        .output()
        .unwrap();
    let diagnostics = String::from_utf8_lossy(&actual.stdout);
    assert!(
        !actual.status.success()
            && diagnostics.contains("sub/bad.ts")
            && diagnostics.contains("TS2322"),
        "{actual:?}"
    );
    let output = merge(&root, &["--write-tree", "--json"], &checker, 1);
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["status"], "incompatible");
    assert!(outcome["reason"].as_str().unwrap().contains("submodule"));
    assert!(outcome["tree"].is_null());
}
