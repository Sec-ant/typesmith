//! Distinguish invalid project settings from source diagnostics through the CLI.
use super::{run, solution};
use std::{fs, path::Path};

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
