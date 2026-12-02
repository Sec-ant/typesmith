//! Exercise the public boundary between a verified merge and unrelated project inputs.
use serde_json::Value;
use std::{
    ffi::OsString,
    fs,
    path::Path,
    process::{Command, Output},
};

fn git(root: &Path, args: &[&str]) {
    let result = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Typesmith test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{args:?}: {result:?}");
}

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
    Command::new(env!("CARGO_BIN_EXE_typesmith"))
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

fn rejection_reason(output: &Output, expected_code: i32, expected_status: &str) -> String {
    assert_eq!(output.status.code(), Some(expected_code), "{output:?}");
    let bytes = if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    };
    let result: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(result["status"], expected_status, "{result}");
    assert!(result["tree"].is_null(), "{result}");
    ["reason", "message"]
        .iter()
        .find_map(|key| {
            result
                .get(key)
                .or_else(|| result["result"].get(key))
                .and_then(Value::as_str)
        })
        .unwrap_or_else(|| panic!("expected a reason for rejection: {result}"))
        .to_lowercase()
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
fn untracked_transitive_import_cannot_certify_a_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = "export const value = 1;\n";
    project(
        root,
        ENTRY_PROJECT,
        &[("entry.ts", "export {};\n"), ("generated.ts", source)],
    );
    git(root, &["rm", "-q", "generated.ts"]);
    commit(root, "remove generated provider", &[]);
    git(root, &["switch", "-q", "topic"]);
    let entry = "export {value} from './bridge';\n";
    let bridge = "export {value} from './generated';\n";
    commit(
        root,
        "add a transitive dependency on the provider",
        &[("entry.ts", entry), ("bridge.ts", bridge)],
    );
    merge_topic(root);
    fs::write(root.join("generated.ts"), source).unwrap();
    passing_compiler(root);
    let out = typesmith(root, &["repair", "--write"]);
    let reason = rejection_reason(&out, 1, "unresolved");
    assert!(reason.contains("untracked"), "{reason}");
    for (file, contents) in [
        ("entry.ts", entry),
        ("bridge.ts", bridge),
        ("generated.ts", source),
    ] {
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), contents);
    }
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn same_directory_donor_outside_the_project_is_not_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let old = "import { value } from './old'; export { value };\n";
    project(
        root,
        ENTRY_PROJECT,
        &[
            ("entry.ts", "export {};\n"),
            ("old.ts", "export const value = 1;\n"),
            ("unrelated.ts", old),
        ],
    );
    git(root, &["mv", "old.ts", "new.ts"]);
    commit(
        root,
        "migrate the other project's import",
        &[(
            "unrelated.ts",
            "import { value } from './new'; export { value };\n",
        )],
    );
    git(root, &["switch", "-q", "topic"]);
    commit(root, "add a checked consumer", &[("entry.ts", old)]);
    merge_topic(root);
    unresolved(root, "entry.ts", 2307);
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn empty_external_include_does_not_certify_a_speculative_merge() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    fs::create_dir(&root).unwrap();
    let cfg = r#"{"compilerOptions":{"types":[],"lib":["es5"]},"files":["entry.ts"],"include":["../type-artifacts/**/*.ts"]}"#;
    project(&root, cfg, &[("entry.ts", "export {};\n")]);
    commit(&root, "add mainline note", &[("ours.txt", "ours\n")]);
    git(&root, &["switch", "-q", "topic"]);
    commit(&root, "add topic note", &[("topic.txt", "topic\n")]);
    git(&root, &["switch", "-q", "ours"]);
    assert!(!temp.path().join("type-artifacts").exists());
    passing_compiler(&root);
    let out = typesmith(&root, &["merge", "topic", "--write-tree"]);
    let reason = rejection_reason(&out, 2, "error");
    assert!(
        reason.contains("outside") || reason.contains("external"),
        "{reason}"
    );
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn an_untracked_dependency_cannot_validate_an_otherwise_repairable_edit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let shim = "export const value = 1;\n";
    let old = "import {value} from './old'; export {value};\n";
    let new = "import {value} from './new'; export {value};\n";
    let config = r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]},"files":["entry.ts","peer.ts"]}"#;
    project(
        root,
        config,
        &[
            ("entry.ts", "export {};\n"),
            ("peer.ts", old),
            ("old.ts", shim),
            ("shim.ts", shim),
        ],
    );
    git(root, &["mv", "old.ts", "new.ts"]);
    commit(
        root,
        "migrate the provider and its consumer",
        &[
            ("peer.ts", new),
            ("new.ts", "export {value} from './shim';\n"),
        ],
    );
    git(root, &["switch", "-q", "topic"]);
    git(root, &["rm", "-q", "shim.ts"]);
    commit(
        root,
        "add a consumer and remove its unused shim",
        &[("entry.ts", old)],
    );
    merge_topic(root);
    fs::write(root.join("shim.ts"), shim).unwrap();
    let output = typesmith(root, &["repair", "--write"]);
    let reason = rejection_reason(&output, 1, "unresolved");
    assert!(reason.contains("untracked"), "{reason}");
    assert_eq!(fs::read_to_string(root.join("entry.ts")).unwrap(), old);
    assert_eq!(fs::read_to_string(root.join("shim.ts")).unwrap(), shim);
}
