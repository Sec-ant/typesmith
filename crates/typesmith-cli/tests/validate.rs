//! Public validation contracts for a directory with no Git repository.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use typesmith::{ValidateOptions, ValidateOutcome, validate};

fn run(root: &Path, checker: &Path, json: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_typesmith"));
    cmd.current_dir(root)
        .args(["validate", "--project", "config.json", "--checker"])
        .arg(checker);
    if json {
        cmd.arg("--json");
    }
    cmd.output().unwrap()
}

#[test]
fn unavailable_checker_has_its_own_exit_status() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.json"), "{}").unwrap();
    let result = run(temp.path(), &temp.path().join("missing-checker"), true);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    let message: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(message["status"], "error");
    assert!(
        message["message"]
            .as_str()
            .unwrap()
            .contains("missing-checker")
    );
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn validates_transitive_changes_without_git_or_generated_outputs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("config.json"),
        r#"{
        "compilerOptions": {"strict":true,"incremental":true,"tsBuildInfoFile":"app.tsbuildinfo",
            "module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]},
        "files":["app.ts"]
    }"#,
    )
    .unwrap();
    fs::write(root.join("tsconfig.json"), r#"{"extends":"./config.json"}"#).unwrap();
    fs::write(root.join("types.ts"), "export type Mode = number;").unwrap();
    fs::write(
        root.join("contract.ts"),
        "export type { Mode } from './types';",
    )
    .unwrap();
    fs::write(
        root.join("app.ts"),
        "import type {Mode} from './contract';\nexport const mode: Mode = 1;",
    )
    .unwrap();
    fs::write(root.join("app.tsbuildinfo"), b"existing cache").unwrap();

    let options = ValidateOptions {
        directory: root.to_owned(),
        project: ".".into(),
        checker: std::env::var_os("TSRS_BIN")
            .unwrap_or_else(|| "tsrs".into())
            .into(),
    };
    assert!(matches!(
        validate(&options).unwrap(),
        ValidateOutcome::Valid
    ));
    let clean = run(root, &options.checker, true);
    assert!(clean.status.success() && clean.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&clean.stdout).unwrap();
    assert_eq!(report["status"], "valid");

    fs::write(root.join("types.ts"), "export type Mode = string;").unwrap();
    let ValidateOutcome::Invalid { diagnostics } = validate(&options).unwrap() else {
        panic!("changed imported type must invalidate the assignment")
    };
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, 2322);
    assert_eq!(diagnostics[0].file.as_deref(), Some(Path::new("app.ts")));
    assert_eq!(diagnostics[0].line, Some(2));

    let invalid = run(root, &options.checker, true);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(report["status"], "invalid");
    assert_eq!(
        report["diagnostics"],
        serde_json::to_value(diagnostics).unwrap()
    );
    let text = run(root, &options.checker, false);
    assert_eq!(text.status.code(), Some(1));
    assert!(text.stdout.is_empty());
    assert!(String::from_utf8(text.stderr).unwrap().contains("TS2322"));
    assert_eq!(
        fs::read(root.join("app.tsbuildinfo")).unwrap(),
        b"existing cache"
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 6);
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn inconsistent_compiler_options_are_an_operational_failure() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("app.ts"), "export const ok = 1;").unwrap();
    fs::write(
        root.join("config.json"),
        r#"{"compilerOptions":{"moduleResolution":"NodeNext","module":"ESNext"},"files":["app.ts"]}"#,
    ).unwrap();
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let result = run(root, Path::new(&checker), true);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(report["status"], "error");
    assert!(report["message"].as_str().unwrap().contains("TS5110"));
    fs::write(
        root.join("config.json"),
        r#"{"extends":"./base.json","files":["app.ts"]}"#,
    )
    .unwrap();
    fs::write(
        root.join("base.json"),
        r#"{"compilerOptions":{"jsx":"react","jsxFactory":"invalid-name"}}"#,
    )
    .unwrap();
    let result = run(root, Path::new(&checker), true);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8(result.stderr).unwrap().contains("TS5067"));

    fs::write(
        root.join("base.json"),
        r#"{"compilerOptions":{"noLib":true,"types":[]}}"#,
    )
    .unwrap();
    let result = run(root, Path::new(&checker), true);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == 2318)
    );
}
