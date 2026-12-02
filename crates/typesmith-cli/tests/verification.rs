//! Exercise the public boundary between a verified merge and unrelated project inputs.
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
fn external_includes_and_imports_do_not_certify_a_speculative_merge() {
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
    fs::write(temp.path().join("local.ts"), "export const one = 1;").unwrap();
    commit(
        &root,
        "use external source through an import",
        &[
            ("tsconfig.json", ENTRY_PROJECT),
            ("entry.ts", "export {one} from '../local';"),
        ],
    );
    passing_compiler(&root);
    let output = typesmith(&root, &["merge", "topic", "--write-tree"]);
    assert!(rejection_reason(&output, 2, "error").contains("outside"));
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
            (
                "new.ts",
                "import {value as supplied} from './shim'; export const value = supplied;\n",
            ),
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

enum ProviderChange {
    AddHigherPriority,
    DeleteHigherPriority,
    AddUnrelated,
}

fn execute_consumer(root: &Path, file: &str) -> Vec<u8> {
    let emitted = tempfile::tempdir().unwrap();
    let output = Command::new(checker())
        .current_dir(root)
        .args(["--project", "tsconfig.json", "--outDir"])
        .arg(emitted.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let result = Command::new("node")
        .args([
            "-e",
            "process.stdout.write(require(process.argv[1]).read())",
        ])
        .arg(emitted.path().join(file))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    result.stdout
}

fn verify_provider_change(change: ProviderChange) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let old = "import { read } from './old'; export { read };\n";
    let new = "import { read } from './new'; export { read };\n";
    let intended = "export function read(): string { return 'intended'; }\n";
    let unrelated = "export function read(): string { return 'unrelated'; }\n";
    let config = r#"{"compilerOptions":{"module":"node16","moduleResolution":"node16","types":[],"lib":["es5"]},"files":["entry.ts","peer.ts"]}"#;
    let fallback = matches!(change, ProviderChange::DeleteHigherPriority);
    fs::create_dir(root.join("new")).unwrap();
    let mut base = vec![
        ("entry.ts", "export {};\n"),
        ("peer.ts", old),
        ("old.ts", intended),
    ];
    if matches!(change, ProviderChange::AddUnrelated) {
        // A recorded commit can be read even when merging its lockfile would
        // require a repository-specific driver.
        base.extend([
            (".gitattributes", "lock.txt merge=custom-lock\n"),
            ("lock.txt", "locked\n"),
        ]);
    }
    if fallback {
        // Both candidates exist before migration. Losing the preferred file
        // exposes a fallback with the same type that was already in the donor.
        base.extend([("new.ts", intended), ("new/index.ts", unrelated)]);
    }
    project(root, config, &base);
    git(root, &["rm", "-q", "old.ts"]);
    if !fallback {
        fs::write(root.join("new/index.ts"), intended).unwrap();
    }
    commit(root, "migrate a checked consumer", &[("peer.ts", new)]);
    assert_eq!(execute_consumer(root, "peer.js"), b"intended");

    git(root, &["switch", "-q", "topic"]);
    match change {
        ProviderChange::DeleteHigherPriority => {
            git(root, &["rm", "-q", "new.ts"]);
        }
        ProviderChange::AddHigherPriority => fs::write(root.join("new.ts"), unrelated).unwrap(),
        ProviderChange::AddUnrelated => fs::write(root.join("other.ts"), unrelated).unwrap(),
    }
    commit(
        root,
        "add a consumer alongside a provider change",
        &[("entry.ts", old)],
    );
    assert_eq!(execute_consumer(root, "entry.js"), b"intended");
    merge_topic(root);

    let baseline = Command::new(checker())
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
    let diagnostics = String::from_utf8_lossy(&baseline.stdout);
    assert!(!baseline.status.success(), "{baseline:?}");
    assert_eq!(diagnostics.matches("error TS").count(), 1, "{diagnostics}");
    assert!(
        diagnostics.contains("entry.ts") && diagnostics.contains("TS2307"),
        "{diagnostics}"
    );
    if matches!(change, ProviderChange::AddUnrelated) {
        let repair = typesmith(root, &["repair", "--write"]);
        assert_eq!(repair.status.code(), Some(0), "{repair:?}");
        assert_eq!(fs::read_to_string(root.join("entry.ts")).unwrap(), new);
        assert_eq!(execute_consumer(root, "entry.js"), b"intended");
    } else {
        // The textual fix compiles yet executes the wrong implementation.
        fs::write(root.join("entry.ts"), new).unwrap();
        assert_eq!(execute_consumer(root, "entry.js"), b"unrelated");
        fs::write(root.join("entry.ts"), old).unwrap();
        unresolved(root, "entry.ts", 2307);
    }
}

#[test]
#[ignore = "requires TSRS and Node; just replay supplies the pinned executable"]
fn a_tracked_file_cannot_shadow_the_donors_directory_module() {
    verify_provider_change(ProviderChange::AddHigherPriority);
}

#[test]
#[ignore = "requires TSRS and Node; just replay supplies the pinned executable"]
fn deleting_the_preferred_target_cannot_silently_select_the_donors_fallback() {
    verify_provider_change(ProviderChange::DeleteHigherPriority);
}

#[test]
#[ignore = "requires TSRS and Node; just replay supplies the pinned executable"]
fn an_unrelated_tracked_file_preserves_the_donors_directory_target() {
    verify_provider_change(ProviderChange::AddUnrelated);
}

#[cfg(unix)]
#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn removing_the_witness_package_boundary_cannot_bridge_import_and_require() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for directory in ["a", "b", "packages/api", "node_modules"] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    symlink("../packages/api", root.join("node_modules/api")).unwrap();
    let source = "import {read} from 'api/old'; export const value=read();";
    let original = r#"{"name":"api","exports":{"./old":{"types":"./api.d.ts","import":"./good.mjs","require":"./good.cjs"}}}"#;
    let migrated = r#"{"name":"api","exports":{"./new":{"types":"./api.d.ts","import":"./good.mjs","require":"./different.cjs"}}}"#;
    project(
        root,
        r#"{"compilerOptions":{"module":"nodenext","types":[],"lib":["es5"]},"include":["a/**/*.ts","b/**/*.ts"]}"#,
        &[
            (".gitignore", "node_modules/\n"),
            ("package.json", r#"{"type":"commonjs"}"#),
            ("a/package.json", r#"{"type":"module"}"#),
            ("a/peer.ts", source),
            ("packages/api/package.json", original),
            (
                "packages/api/api.d.ts",
                "export declare function read():string;",
            ),
            ("packages/api/good.mjs", "export const read=()=>'intended';"),
            ("packages/api/good.cjs", "exports.read=()=>'intended';"),
            (
                "packages/api/different.cjs",
                "exports.read=()=>'unrelated';",
            ),
        ],
    );
    let new = source.replace("api/old", "api/new");
    commit(
        root,
        "migrate the ESM caller",
        &[("a/peer.ts", &new), ("packages/api/package.json", migrated)],
    );
    passing_compiler(root);
    git(root, &["switch", "-q", "topic"]);
    git(root, &["rm", "-q", "a/package.json"]);
    commit(
        root,
        "add a CommonJS caller and remove the ESM boundary",
        &[("b/entry.ts", source)],
    );
    passing_compiler(root);
    merge_topic(root);
    unresolved(root, "b/entry.ts", 2307);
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

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn restored_inherited_config_cannot_certify_a_clean_or_repaired_merge() {
    let initial = "export const state = {\n  first: 1,\n  middle: 2,\n  last: 3,\n};\n";
    let donor = initial.replace("  first", "  shared: {},\n  first");
    let consumer = initial.replace("};", "  shared: {},\n};");
    let base = r#"{"compilerOptions":{"types":[],"lib":["es5"]}}"#;
    let project_config = r#"{"extends":["./bridge.jsonc"],"files":["entry.ts"]}"#;
    for repairable in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        project(
            root,
            ENTRY_PROJECT,
            &[
                ("entry.ts", initial),
                ("base.settings", base),
                (
                    "bridge.jsonc",
                    r#"{/* inherited */ "extends":"./base.settings",}"#,
                ),
            ],
        );
        git(root, &["rm", "base.settings"]);
        commit(
            root,
            "add field and remove unused config",
            &[("entry.ts", &donor)],
        );
        passing_compiler(root);
        git(root, &["switch", "-q", "topic"]);
        let source = if repairable { &consumer } else { initial };
        commit(
            root,
            "select the shared configuration",
            &[("tsconfig.json", project_config), ("entry.ts", source)],
        );
        passing_compiler(root);
        merge_topic(root);
        let entry = fs::read_to_string(root.join("entry.ts")).unwrap();
        fs::write(root.join("base.settings"), base).unwrap();
        let result = typesmith(
            root,
            &["repair", if repairable { "--write" } else { "--check" }],
        );
        let reason = rejection_reason(&result, 1, "unresolved");
        assert!(
            reason.contains("untracked") && reason.contains("base.settings"),
            "{reason}"
        );
        assert_eq!(fs::read_to_string(root.join("entry.ts")).unwrap(), entry);
        assert_eq!(
            fs::read_to_string(root.join("base.settings")).unwrap(),
            base
        );
    }
}

#[test]
#[cfg(unix)]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn package_config_inheritance_checks_only_inputs_of_the_selected_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("settings")).unwrap();
    fs::create_dir(root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink("../settings", root.join("node_modules/settings")).unwrap();
    let config = r#"{"extends":"settings","files":["entry.ts"]}"#;
    project(
        root,
        config,
        &[
            (".gitignore", "node_modules/\n"),
            ("entry.ts", "export {};"),
            (
                "settings/package.json",
                r#"{"name":"settings","tsconfig":"main.json"}"#,
            ),
        ],
    );
    fs::write(
        root.join("settings/main.json"),
        r#"{"compilerOptions":{"strict":true}}"#,
    )
    .unwrap();
    passing_compiler(root);
    let result = typesmith(root, &["repair", "--check"]);
    assert!(rejection_reason(&result, 1, "unresolved").contains("untracked"));
    commit(root, "track the selected package config", &[]);
    fs::write(root.join("unused.jsonc"), r#"{"extends":"./missing"}"#).unwrap();
    let accepted = typesmith(root, &["repair", "--check"]);
    assert!(accepted.status.success(), "{accepted:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&accepted.stdout).unwrap()["status"],
        "clean"
    );
    fs::write(root.join("local.settings"), config).unwrap();
    let selected = typesmith(root, &["repair", "--check", "--project", "local.settings"]);
    let reason = rejection_reason(&selected, 1, "unresolved");
    assert!(reason.contains("local.settings"), "{reason}");
}

#[test]
#[cfg(unix)]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn absolute_inheritance_observes_the_selected_package_config_and_its_real_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir(root.join("config-pkg")).unwrap();
    fs::create_dir(root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink("../config-pkg", root.join("node_modules/settings")).unwrap();
    project(
        &root,
        r#"{"extends":"settings","files":["entry.ts"]}"#,
        &[
            (".gitignore", "node_modules/\n"),
            ("entry.ts", "export {};"),
            (
                "config-pkg/package.json",
                r#"{"name":"settings","tsconfig":"selected.json"}"#,
            ),
            (
                "config-pkg/selected.json",
                &serde_json::json!({"extends": root.join("required.settings")}).to_string(),
            ),
            (
                "config-pkg/unused.json",
                &serde_json::json!({"extends": root.join("unused.settings")}).to_string(),
            ),
        ],
    );
    fs::write(root.join("required.settings"), "{}").unwrap();
    fs::write(root.join("unused.settings"), "{}").unwrap();
    passing_compiler(&root);
    let rejected = typesmith(&root, &["repair", "--check"]);
    assert!(rejection_reason(&rejected, 1, "unresolved").contains("required.settings"));
    git(&root, &["add", "required.settings"]);
    git(&root, &["commit", "-qm", "track the selected config"]);
    let clean = typesmith(&root, &["repair", "--check"]);
    assert!(clean.status.success(), "{clean:?}");
}

#[test]
#[cfg(unix)]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn untracked_symlink_component_of_an_inherited_config_is_an_input() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("committed")).unwrap();
    project(
        root,
        r#"{"extends":"./link/base.json","files":["entry.ts"]}"#,
        &[
            ("entry.ts", "export {};"),
            ("committed/base.json", r#"{"files":["own.ts"]}"#),
            ("committed/own.ts", "export {};"),
        ],
    );
    std::os::unix::fs::symlink("committed", root.join("link")).unwrap();
    passing_compiler(root);
    let actual = typesmith(root, &["repair", "--check"]);
    assert!(rejection_reason(&actual, 1, "unresolved").contains("link"));
    let selected = typesmith(root, &["repair", "--check", "-p", "link/base.json"]);
    assert!(rejection_reason(&selected, 1, "unresolved").contains("link"));
    git(root, &["add", "link"]);
    git(root, &["commit", "-qm", "track the configuration path"]);
    std::os::unix::fs::symlink("committed", root.join("unrelated")).unwrap();
    let result = typesmith(root, &["repair", "--check"]);
    assert!(result.status.success(), "{result:?}");
}

#[test]
#[cfg(unix)]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn cli_only_checker_verifies_local_inheritance_and_declines_a_live_absolute_reference() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    let wrapper = tmp.path().join("cli-checker");
    fs::write(&wrapper, "#!/bin/sh\nif [ \"$1\" = --version ]; then echo custom; exit 0; fi\nexec \"$COMPILER_FOR_TEST\" \"$@\"\n").unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    project(
        &root,
        r#"{/*selected*/ "extends":"./base.json","files":["entry.ts"]}"#,
        &[("entry.ts", "export {};"), ("base.json", "{}")],
    );
    fs::write(root.join("unused.jsonc"), "{}").unwrap();
    let run_custom = || {
        support::command(env!("CARGO_BIN_EXE_typesmith"))
            .current_dir(&root)
            .env("COMPILER_FOR_TEST", checker())
            .args(["repair", "--check", "--json", "--checker"])
            .arg(&wrapper)
            .output()
            .unwrap()
    };
    let first = run_custom();
    assert!(first.status.success(), "{first:?}");
    let absolute = serde_json::json!({"extends":root.canonicalize().unwrap().join("required.settings"),"files":["entry.ts"]});
    fs::write(root.join("tsconfig.json"), absolute.to_string()).unwrap();
    git(&root, &["add", "tsconfig.json"]);
    git(&root, &["commit", "-qm", "select the external path"]);
    fs::write(root.join("required.settings"), "{}").unwrap();
    let reason = rejection_reason(&run_custom(), 1, "unresolved");
    assert!(reason.contains("untracked"), "{reason}");
}
