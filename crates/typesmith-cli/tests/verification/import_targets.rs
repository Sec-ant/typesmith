//! Require the donor and consumer to resolve the same module in their projects.
use super::passing_compiler;
use super::{ENTRY_PROJECT, checker, commit, git, merge_topic, project, typesmith, unresolved};
use std::{fs, path::Path, process::Command};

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

enum ProviderChange {
    AddHigherPriority,
    DeleteHigherPriority,
    AddUnrelated,
}

const COMMONJS: &str = r#"{"type":"commonjs"}"#;

fn execute_consumer(root: &Path, file: &str) -> Vec<u8> {
    let emitted = tempfile::tempdir().unwrap();
    fs::write(emitted.path().join("package.json"), COMMONJS).unwrap();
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
        ("package.json", COMMONJS),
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

#[test]
#[ignore = "requires pinned TSRS and Node"]
fn an_argument_adapter_cannot_retarget_its_implementations_imports() {
    verify_implementation_import(false);
}

#[test]
#[ignore = "requires pinned TSRS and Node"]
fn an_argument_adapter_cannot_retarget_a_transitive_helpers_imports() {
    verify_implementation_import(true);
}

#[test]
#[ignore = "requires pinned TSRS"]
fn an_erased_type_import_and_argument_adapter_can_be_repaired_together() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let config = r#"{"compilerOptions":{"strict":true,"module":"ESNext","moduleResolution":"bundler","verbatimModuleSyntax":true,"noEmit":true,"types":[],"lib":["esnext"]}}"#;
    let old = "export function save(input:string|{path:string}) {const value=typeof input==='string'?input:input.path; return value.length;}";
    let new = "export function save({path:value}:{path:string}) {return value.length;}";
    let contract = "export interface Job {name:string;}";
    let type_import = "import type {Job} from './old'; export type Task=Job;";
    let peer = "import {save} from './api'; save('seed');";
    let client =
        format!("{type_import}\nimport {{save}} from './api'; export const result=save('new');");
    project(
        root,
        config,
        &[
            ("api.ts", old),
            ("old.ts", contract),
            ("peer.ts", peer),
            ("type-peer.ts", type_import),
        ],
    );
    git(root, &["mv", "old.ts", "new.ts"]);
    commit(
        root,
        "migrate the type and wrap existing calls",
        &[
            ("api.ts", new),
            ("peer.ts", &peer.replace("'seed'", "{path:'seed'}")),
            ("type-peer.ts", &type_import.replace("./old", "./new")),
        ],
    );
    passing_compiler(root);
    git(root, &["switch", "-q", "topic"]);
    commit(
        root,
        "introduce a type import and new call",
        &[("client.ts", &client)],
    );
    passing_compiler(root);
    merge_topic(root);
    let out = typesmith(root, &["repair", "--write"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        fs::read_to_string(root.join("client.ts")).unwrap(),
        client
            .replace("./old", "./new")
            .replace("'new'", "{ path: 'new' }")
    );
    passing_compiler(root);
}

fn verify_implementation_import(transitive: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let config = r#"{"compilerOptions":{"strict":true,"module":"NodeNext","allowImportingTsExtensions":true,"noEmit":true,"types":[],"lib":["esnext"]}}"#;
    let a = "export function run(s:string){return s.length;}";
    let old = "import {run} from './a.ts';\n\n\n\n\nexport function save(input:string|{path:string}) {\n const value=typeof input==='string'?input:input.path;\n return run(value);\n}";
    let new = "import {run} from './a.ts';\n\n\n\n\nexport function save({path:value}:{path:string}) {\n return run(value);\n}";
    let imports = "import {run,flag} from './a.ts'; export {run,flag};";
    let peer = "import {save} from './facade.ts'; save('seed');";
    let client = "import {save} from './facade.ts'; export const result=save('new');";
    let helper = "import {run} from './a.ts'; export {run};";
    let endpoint = if transitive { "./layer.ts" } else { "./a.ts" };
    let old = old.replace("./a.ts", endpoint);
    let new = new.replace("./a.ts", endpoint);
    let (changed_file, original, merged) = if transitive {
        ("helper.ts", helper, helper)
    } else {
        ("facade.ts", old.as_str(), new.as_str())
    };
    project(
        root,
        config,
        &[
            ("package.json", r#"{"type":"module"}"#),
            ("a.ts", &format!("{a} export const flag=true;")),
            ("facade.ts", &old),
            ("layer.ts", "export {run} from './helper.ts';"),
            ("helper.ts", helper),
            ("imports.ts", imports),
            ("peer.ts", peer),
        ],
    );
    commit(
        root,
        "migrate the function and a separate import",
        &[
            ("a.ts", a),
            (
                "b.ts",
                "export function run(s:string){return -1;} export const flag=true;",
            ),
            ("facade.ts", &new),
            ("imports.ts", &imports.replace("./a.ts", "./b.ts")),
            ("peer.ts", &peer.replace("'seed'", "{path:'seed'}")),
        ],
    );
    passing_compiler(root);
    git(root, &["switch", "-q", "topic"]);
    commit(
        root,
        "introduce both consumers",
        &[
            ("client.ts", client),
            (changed_file, &original.replacen("{run}", "{run,flag}", 1)),
        ],
    );
    passing_compiler(root);
    merge_topic(root);
    let output = typesmith(root, &["repair", "--write"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        report["reason"]
            .as_str()
            .unwrap()
            .contains("runtime import"),
        "{report}"
    );
    let mut codes: Vec<_> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_u64().unwrap())
        .collect();
    codes.sort();
    assert_eq!(codes, [2305, 2345]);
    assert_eq!(fs::read_to_string(root.join("client.ts")).unwrap(), client);
    // Both versions type-check. The imported dependency determines which
    // value the wrapped call returns for the exact same argument.
    let stale = merged.replacen("{run}", "{run,flag}", 1);
    assert_eq!(fs::read_to_string(root.join(changed_file)).unwrap(), stale);
    fs::write(
        root.join("client.ts"),
        client.replace("'new'", "{path:'new'}"),
    )
    .unwrap();
    let observe = |provider: &str| {
        let resolved = if provider == "./a.ts" {
            stale.replace("{run,flag}", "{run}")
        } else {
            stale.replace("./a.ts", provider)
        };
        fs::write(root.join(changed_file), resolved).unwrap();
        passing_compiler(root);
        let out = Command::new("node")
            .current_dir(root)
            .args([
                "--input-type=module",
                "-e",
                "console.log((await import('./client.ts')).result)",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(observe("./a.ts"), "3\n");
    assert_eq!(observe("./b.ts"), "-1\n");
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
