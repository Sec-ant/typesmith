//! Exercise merge outcomes and published Git tree IDs through the CLI.
mod support;
use std::{
    ffi::OsStr,
    fs,
    path::Path,
    process::{Command, Output},
};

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
fn candidate_honors_the_first_parents_union_merge_driver() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(root.join("app.ts"), "export {};\n").unwrap();
    fs::write(root.join("items.txt"), "base\n").unwrap();
    commit(root, "base");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(root.join("items.txt"), "topic\n").unwrap();
    commit(root, "update items");
    git(root, &["switch", "-q", "ours"]);
    fs::write(root.join("items.txt"), "ours\n").unwrap();
    fs::write(root.join(".gitattributes"), "*.txt merge=union\n").unwrap();
    commit(root, "merge both lists when items change");
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let output = merge(root, &["--write-tree"], &checker, 0);
    let tree = std::str::from_utf8(&output.stdout).unwrap().trim();
    assert_eq!(
        git(root, &["show", &format!("{tree}:items.txt")]),
        b"ours\ntopic\n"
    );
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

fn directory_rename_history(root: &Path, collision: bool) {
    git(root, &["init", "-qb", "ours"]);
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[],"lib":["es5"]},"files":["app.ts"]}"#,
    )
    .unwrap();
    fs::write(root.join("app.ts"), "export {};\n").unwrap();
    fs::create_dir(root.join("z")).unwrap();
    fs::write(root.join("z/base.txt"), "entry\n").unwrap();
    commit(root, "publish directory");
    git(root, &["branch", "topic"]);
    git(root, &["mv", "z", "y"]);
    commit(root, "rename directory");
    git(root, &["switch", "-q", "topic"]);
    fs::write(root.join("z/extra.txt"), "added under original directory\n").unwrap();
    if collision {
        fs::create_dir(root.join("y")).unwrap();
        fs::write(root.join("y/extra.txt"), "already at destination\n").unwrap();
    }
    commit(root, "add a file under the original directory");
    git(root, &["switch", "-q", "ours"]);
}

#[test]
fn implicit_directory_collision_has_conflict_details_without_unmerged_index_entries() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, true);
    git(root, &["config", "merge.directoryRenames", "conflict"]);
    // GIT_CONFIG changes "git config" output, but does not change an actual merge.
    let override_file = root.join("alternate.config");
    fs::write(&override_file, "[merge]\n\trenames = false\n").unwrap();
    let output = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .env("GIT_CONFIG", override_file)
        .args([
            "merge",
            "topic",
            "--json",
            "--checker",
            "unavailable-checker",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["status"], "conflicted");
    assert_eq!(
        outcome["paths"],
        serde_json::json!(["y/extra.txt", "z/extra.txt"])
    );
    assert!(
        outcome["messages"].as_array().unwrap().iter().any(|m| m
            .as_str()
            .unwrap()
            .contains("y/extra.txt")
            && m.as_str().unwrap().contains("z/extra.txt"))
    );
}

#[test]
fn content_conflicts_and_directory_collisions_are_both_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, true);
    git(root, &["config", "merge.directoryRenames", "conflict"]);
    for branch in ["topic", "ours"] {
        git(root, &["switch", "-q", branch]);
        fs::write(
            root.join("app.ts"),
            format!("export const branch = '{branch}';"),
        )
        .unwrap();
        commit(root, "edit shared source");
    }
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 1);
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        result["paths"],
        serde_json::json!(["app.ts", "y/extra.txt", "z/extra.txt"])
    );
}

#[test]
fn a_path_created_by_directory_rename_checks_its_source_attributes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, false);
    git(root, &["config", "merge.directoryRenames", "true"]);
    fs::write(root.join(".gitattributes"), "y/extra.txt merge=example\n").unwrap();
    commit(
        root,
        "select driver for a destination absent from the parent trees",
    );
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
    let result: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .contains("y/extra.txt selects merge=example")
    );
}

#[test]
fn an_attribute_state_can_also_name_a_registered_driver() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, false);
    git(root, &["config", "merge.unset.driver", "false"]);
    fs::write(root.join(".gitattributes"), "app.ts merge=unset\n").unwrap();
    commit(root, "select driver named unset");
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
    let result: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .contains("unset also names a registered driver")
    );
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn source_policy_selects_the_destination_of_additions_under_a_renamed_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, false);
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    for (directory, diff_renames, merge_renames, expected) in [
        ("yes", true, None, "y/extra.txt"),
        ("off", true, None, "z/extra.txt"),
        ("yes", false, None, "z/extra.txt"),
        ("yes", false, Some(true), "y/extra.txt"),
        ("yes", true, Some(false), "z/extra.txt"),
    ] {
        git(root, &["config", "merge.directoryRenames", directory]);
        git(root, &["config", "diff.renames", &diff_renames.to_string()]);
        if let Some(setting) = merge_renames {
            git(root, &["config", "merge.renames", &setting.to_string()]);
        }
        let expected_tree = git(root, &["merge-tree", "--write-tree", "ours", "topic"]);
        let output = merge(root, &["--write-tree"], &checker, 0);
        assert_eq!(output.stdout, expected_tree);
        let tree = std::str::from_utf8(&output.stdout).unwrap().trim();
        assert_eq!(
            git(root, &["show", &format!("{tree}:{expected}")]),
            b"added under original directory\n"
        );
    }
}

#[test]
fn source_driver_registered_under_a_builtin_name_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join(".gitattributes"), "*.txt merge=union\n").unwrap();
    fs::write(root.join("items.txt"), "base\n").unwrap();
    commit(root, "use a named merge driver");
    git(root, &["branch", "topic"]);
    fs::write(root.join("items.txt"), "ours\n").unwrap();
    commit(root, "ours");
    git(root, &["switch", "-q", "topic"]);
    fs::write(root.join("items.txt"), "topic\n").unwrap();
    commit(root, "topic");
    git(root, &["switch", "-q", "ours"]);
    git(root, &["config", "merge.union.driver", "false"]);
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
    let outcome: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(outcome["status"], "error");
    let reason = outcome["message"].as_str().unwrap();
    assert!(
        reason.contains("union") && reason.contains("overrides"),
        "{reason}"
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
