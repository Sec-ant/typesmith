//! Check solution builds across project references and invocation paths.
use super::solution;
use std::{fs, path::Path, process::Command};
use typesmith::{ValidateOptions, ValidateOutcome, validate};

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
