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
        build: false,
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
        r#"{"compilerOptions":{"noLib":true,"types":[],"diagnostics":true,"extendedDiagnostics":true}}"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        let filename = "a(1,2): error TS1234: text.ts";
        fs::write(root.join(filename), "export {};").unwrap();
        let config = serde_json::json!({"extends":"./base.json","files":["app.ts",filename]});
        fs::write(root.join("config.json"), config.to_string()).unwrap();
    }
    let built = solution(root, "config.json");
    assert_eq!(built.status.code(), Some(1), "{built:?}");
    assert!(built.stderr.is_empty());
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

fn solution(root: &Path, project: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args([
            "validate",
            "--build",
            "--project",
            project,
            "--json",
            "--checker",
        ])
        .arg(std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into()))
        .output()
        .unwrap()
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn solution_build_rechecks_both_dependents_of_a_changed_declaration() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let opts = serde_json::json!({"composite":true,"outDir":"./out","rootDir":".","module":"nodenext","types":[],"lib":["es5"]});
    for name in ["shared", "first", "last"] {
        let p = root.join(name);
        fs::create_dir(&p).unwrap();
        let config = if name == "first" {
            "leaf.json"
        } else {
            "tsconfig.json"
        };
        let mut spec = serde_json::json!({"compilerOptions":opts,"files":["value.ts"]});
        let source = if name == "shared" {
            "export const value = 1;"
        } else {
            spec["references"] = serde_json::json!([{"path":"../shared"}]);
            "import {value} from '../shared/value'; export const result: number = value;"
        };
        fs::write(p.join(config), spec.to_string()).unwrap();
        fs::write(p.join("value.ts"), source).unwrap();
    }
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./first/leaf.json"},{"path":"./last"}]}"#,
    )
    .unwrap();
    let result = solution(root, ".");
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()["status"],
        "valid"
    );
    let declaration = root.join("shared/out/value.d.ts");
    let old_declaration = fs::read(&declaration).unwrap();
    for p in [
        "shared/out/value.js",
        "shared/out/tsconfig.tsbuildinfo",
        "first/out/value.d.ts",
        "last/out/value.d.ts",
    ] {
        assert!(root.join(p).is_file(), "{p}");
    }
    fs::write(
        root.join("shared/value.ts"),
        "export const value = 'changed';",
    )
    .unwrap();
    assert_eq!(fs::read(&declaration).unwrap(), old_declaration);
    let result = solution(root, "tsconfig.json");
    assert_eq!(result.status.code(), Some(1), "{:?}", result);
    assert!(result.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let errors = report["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    for (error, path) in errors.iter().zip(["first/value.ts", "last/value.ts"]) {
        assert_eq!(error["code"], 2322);
        assert_eq!(Path::new(error["file"].as_str().unwrap()), Path::new(path));
    }
    assert_ne!(fs::read(&declaration).unwrap(), old_declaration);
    fs::write(root.join("shared/value.ts"), "export const value = 2;").unwrap();
    assert!(solution(root, ".").status.success());
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn build_honors_no_check_and_rejects_empty_or_invalid_references() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let leaf = root.join("dep");
    fs::create_dir(&leaf).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"dep"}]}"#,
    )
    .unwrap();
    fs::write(
        leaf.join("tsconfig.json"),
        r#"{"extends":"./base.json","files":["entry.ts"]}"#,
    )
    .unwrap();
    fs::write(
        leaf.join("base.json"),
        r#"{"compilerOptions":{"composite":true,"noCheck":true,"types":[],"lib":["es5"]}}"#,
    )
    .unwrap();
    fs::write(leaf.join("entry.ts"), "export const n: number = 'wrong';").unwrap();
    // Leave behind the incremental state of a successful noCheck build.
    let unchecked = Command::new(std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into()))
        .current_dir(root)
        .args(["--build", "."])
        .output()
        .unwrap();
    assert!(unchecked.status.success());
    let configured = solution(root, ".");
    assert_eq!(
        configured.status.code(),
        unchecked.status.code(),
        "{configured:?}"
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&configured.stdout).unwrap()["status"],
        "valid"
    );
    let leaf_check = validate(&ValidateOptions {
        directory: root.to_owned(),
        project: "dep".into(),
        checker: std::env::var_os("TSRS_BIN")
            .unwrap_or_else(|| "tsrs".into())
            .into(),
        build: false,
    })
    .unwrap();
    assert!(
        matches!(leaf_check, ValidateOutcome::Invalid { diagnostics } if diagnostics.iter().any(|d| d.code == 2322))
    );
    fs::write(
        leaf.join("base.json"),
        r#"{"compilerOptions":{"jsx":"react","jsxFactory":"invalid-name"}}"#,
    )
    .unwrap();
    for (config, code) in [
        (r#"{"files":[],"references":[{"path":"dep"}]}"#, "TS5067"),
        (r#"{"files":[]}"#, "TS18002"),
        (
            r#"{"files":[],"references":[{"path":"./missing"}]}"#,
            "TS6053",
        ),
    ] {
        fs::write(root.join("tsconfig.json"), config).unwrap();
        let failed = solution(root, ".");
        assert_eq!(failed.status.code(), Some(2), "{failed:?}");
        assert!(failed.stdout.is_empty());
        assert!(String::from_utf8(failed.stderr).unwrap().contains(code));
    }
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn build_treats_a_config_name_beginning_with_a_dash_as_a_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("--project-options.json"),
        r#"{"compilerOptions":{"noEmit":true,"types":[],"lib":["es5"]},"files":["source.ts"]}"#,
    )
    .unwrap();
    fs::write(root.join("source.ts"), "const n: number = 'wrong';").unwrap();
    let result = solution(root, "./--project-options.json");
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["diagnostics"][0]["code"], 2322);
    fs::rename(
        root.join("--project-options.json"),
        root.join("settings.jsonc"),
    )
    .unwrap();
    let result = solution(root, "settings.jsonc");
    assert_eq!(result.status.code(), Some(2));
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("ending in .json")
    );
    let options = ValidateOptions {
        directory: root.to_owned(),
        project: "settings.jsonc".into(),
        build: false,
        checker: std::env::var_os("TSRS_BIN")
            .unwrap_or_else(|| "tsrs".into())
            .into(),
    };
    assert!(
        matches!(validate(&options).unwrap(), ValidateOutcome::Invalid { diagnostics } if diagnostics[0].code == 2322)
    );
}

#[test]
#[cfg(unix)]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn build_diagnostic_paths_open_from_a_symlinked_working_directory() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("nested/work/project");
    let shortcut = temp.path().join("shortcut");
    fs::create_dir_all(&directory).unwrap();
    std::os::unix::fs::symlink(&directory, &shortcut).unwrap();
    fs::write(
        directory.join("settings.json"),
        r#"{"compilerOptions":{"lib":["es5"],"types":[],"noEmit":true},"files":["entry.ts"]}"#,
    )
    .unwrap();
    fs::write(
        directory.join("entry.ts"),
        "export const n: number = 'wrong';",
    )
    .unwrap();
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    for build in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_typesmith"));
        cmd.current_dir(&shortcut)
            .env("PWD", &shortcut)
            .arg("validate");
        if build {
            cmd.arg("--build");
        }
        let result = cmd
            .args(["--project", "settings.json", "--json", "--checker"])
            .arg(&checker)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        let file = Path::new(report["diagnostics"][0]["file"].as_str().unwrap());
        assert_eq!(file, Path::new("entry.ts"));
        assert_eq!(
            shortcut.join(file).canonicalize().unwrap(),
            directory.join("entry.ts").canonicalize().unwrap()
        );
    }
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn syntax_errors_in_json_source_and_inherited_config_have_distinct_exit_codes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let leaf = root.join("pkg");
    fs::create_dir(&leaf).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"pkg/config.json"}]}"#,
    )
    .unwrap();
    fs::write(leaf.join("base.json"), r#"{"compilerOptions":{"resolveJsonModule":true,"module":"nodenext","types":[],"lib":["es5"]}}"#).unwrap();
    fs::write(
        leaf.join("config.json"),
        r#"{"extends":"./base","files":["entry.ts","data.json"]}"#,
    )
    .unwrap();
    fs::write(
        leaf.join("entry.ts"),
        "import data from './data.json'; export const n = data.n;",
    )
    .unwrap();
    fs::write(leaf.join("data.json"), r#"{"n": }"#).unwrap();
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    for result in [solution(root, "."), run(&leaf, Path::new(&checker), true)] {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(result.stderr.is_empty());
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert!(
            report["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == 1328
                    && Path::new(d["file"].as_str().unwrap()).ends_with("data.json"))
        );
    }
    fs::write(
        leaf.join("base.json"),
        r#"{"compilerOptions":{ "module": }}"#,
    )
    .unwrap();
    for result in [solution(root, "."), run(&leaf, Path::new(&checker), true)] {
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("base.json")
        );
    }
}

#[cfg(unix)]
#[test]
fn failed_or_malformed_listing_cannot_classify_a_global_compiler_error() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("config.json"), "{}").unwrap();
    fs::write(root.join("entry.ts"), "export {};").unwrap();
    let exe = root.join("checker");
    for (probe, expected) in [
        ("kill -TERM $$", 2),
        ("echo invalid-listing; exit 1", 2),
        ("echo entry.ts; exit 0", 1),
    ] {
        fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
for arg do
    case "$arg" in
        --showConfig) echo '{{"compilerOptions":{{}},"files":["entry.ts"]}}'; exit 0 ;;
        --listFilesOnly) {probe} ;;
    esac
done
echo "error TS2318: Cannot find global type 'Array'."
exit 2
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let result = run(root, &exe, true);
        assert_eq!(result.status.code(), Some(expected), "{result:?}");
    }
}
