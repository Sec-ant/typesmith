//! Check which tracked, untracked and external inputs can certify a candidate.
use super::{ENTRY_PROJECT, commit, git, merge_topic, passing_compiler, project, typesmith};
#[cfg(unix)]
use super::{checker, support};
use serde_json::Value;
use std::{fs, process::Output};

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

#[cfg(unix)]
#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn a_new_untracked_source_during_verification_blocks_worktree_publication() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let template = "export const settings = {\n  a: 1,\n  b: 2,\n  c: 3,\n  d: 4,\n};\n";
    project(
        &root,
        r#"{"compilerOptions":{"lib":["es5"],"types":[]},"include":["*.ts"]}"#,
        &[("entry.ts", template)],
    );
    commit(
        &root,
        "add the default at the start",
        &[("entry.ts", &template.replace("  a:", "  policy: {},\n  a:"))],
    );
    git(&root, &["switch", "-q", "topic"]);
    commit(
        &root,
        "add the same default at the end",
        &[("entry.ts", &template.replace("};", "  policy: {},\n};"))],
    );
    merge_topic(&root);
    let before = fs::read(root.join("entry.ts")).unwrap();
    let wrapper = root.join(".git/cli-checker");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
if [ ! -d .git ] && [ -f entry.ts ] && [ "$(grep -c 'policy:' entry.ts)" = 1 ]; then
  printf '%s\n' "export const generated: number = 'invalid';" > "$LIVE_ROOT/extra.ts"
fi
exec "$COMPILER_FOR_TEST" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let result = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(&root)
        .env("LIVE_ROOT", &root)
        .env("COMPILER_FOR_TEST", checker())
        .args(["repair", "--write", "--json", "--checker"])
        .arg(wrapper)
        .output()
        .unwrap();
    let reason = rejection_reason(&result, 2, "error");
    assert!(
        reason.contains("untracked") && reason.contains("extra.ts"),
        "{reason}"
    );
    let live = std::process::Command::new(checker())
        .current_dir(&root)
        .args([
            "--project",
            "tsconfig.json",
            "--noEmit",
            "--pretty",
            "false",
        ])
        .output()
        .unwrap();
    assert!(
        !live.status.success()
            && String::from_utf8_lossy(&live.stdout)
                .lines()
                .any(|line| line.starts_with("extra.ts(") && line.contains("TS2322")),
        "{live:?}"
    );
    assert_eq!(fs::read(root.join("entry.ts")).unwrap(), before);
}
