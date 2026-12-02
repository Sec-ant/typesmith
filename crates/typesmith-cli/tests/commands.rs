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

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn an_untracked_package_import_map_cannot_hide_a_missing_module() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("app")).unwrap();
    for (path, text) in [
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"module":"nodenext","types":[],"lib":["es5"]},"files":["app/entry.ts"]}"#,
        ),
        (
            "other.json",
            r#"{"compilerOptions":{"module":"nodenext","types":[],"lib":["es5"]},"files":["other.ts"]}"#,
        ),
        (
            "app/entry.ts",
            "import { value } from '#x'; export { value };",
        ),
        ("app/provider.ts", "export const value = 1;"),
        ("other.ts", "export const other = true;"),
    ] {
        std::fs::write(root.join(path), text).unwrap();
    }
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=Typesmith",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "track the input without a package imports map",
        ],
    ] {
        let git = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(git.status.success(), "{git:?}");
    }
    let checker = std::env::var("TSRS_BIN").unwrap_or_else(|_| "tsrs".into());
    let check = |workflow, project, status| {
        let output = run(
            root,
            &[
                workflow,
                "--project",
                project,
                "--checker",
                &checker,
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    assert_eq!(
        check("validate", "tsconfig.json", 1)["diagnostics"][0]["code"],
        2307
    );
    std::fs::write(
        root.join("app/package.json"),
        r##"{"imports":{"#x":"./provider.js"}}"##,
    )
    .unwrap();
    assert_eq!(check("validate", "tsconfig.json", 0)["status"], "valid");
    let result = check("repair", "tsconfig.json", 1);
    assert_eq!(result["status"], "unresolved");
    assert!(
        result["reason"]
            .as_str()
            .unwrap()
            .contains("app/package.json"),
        "{result}"
    );
    assert_eq!(check("repair", "other.json", 0)["status"], "clean");
}
