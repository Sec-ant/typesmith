//! Check historical symbol renames through the CLI, including type-correct captures.
mod support;
use serde_json::Value;
use std::{fs, path::Path, process::Command};

use support::git;

fn commit(root: &Path, message: &str, files: &[(&str, &str)]) {
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

struct History<'a> {
    api: &'a str,
    donor_api: &'a str,
    peer: &'a str,
    donor_peer: &'a str,
    fresh: &'a str,
    expected: Option<&'a str>,
}

fn check(case: History<'_>) {
    let config = r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]}}"#;
    check_project(
        case,
        "tsconfig.json",
        "new consumer.ts",
        &[("tsconfig.json", config)],
    );
}

fn check_project(case: History<'_>, project: &str, file: &str, project_files: &[(&str, &str)]) {
    check_history(case, project, file, project_files, &[]);
}

fn check_history(
    case: History<'_>,
    project: &str,
    file: &str,
    project_files: &[(&str, &str)],
    introduced: &[(&str, &str)],
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo é");
    fs::create_dir(&root).unwrap();
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    git(&root, &["init", "-qb", "main"]);
    let mut files = project_files.to_vec();
    files.extend([("api.ts", case.api), ("peer.ts", case.peer)]);
    commit(&root, "base", &files);
    git(&root, &["branch", "consumer"]);
    commit(
        &root,
        "migrate a symbol",
        &[("api.ts", case.donor_api), ("peer.ts", case.donor_peer)],
    );
    git(&root, &["switch", "-q", "consumer"]);
    let mut changes = introduced.to_vec();
    changes.push((file, case.fresh));
    commit(
        &root,
        "add a consumer of the original declaration",
        &changes,
    );
    git(&root, &["switch", "-q", "main"]);
    git(
        &root,
        &["merge", "--no-ff", "-qm", "merge new consumer", "consumer"],
    );
    let invoke = |mode: &str| {
        support::command(env!("CARGO_BIN_EXE_typesmith"))
            .current_dir(&root)
            .args(["repair", mode, "--json", "--project", project, "--checker"])
            .arg(&checker)
            .output()
            .unwrap()
    };
    let preview = invoke("--check");
    assert_eq!(preview.status.code(), Some(1), "{preview:?}");
    let report: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(
        report["status"],
        if case.expected.is_some() {
            "repaired"
        } else {
            "unresolved"
        },
        "{report}"
    );
    assert_eq!(fs::read_to_string(root.join(file)).unwrap(), case.fresh);
    let write = invoke("--write");
    assert_eq!(
        write.status.code(),
        Some(if case.expected.is_some() { 0 } else { 1 }),
        "{write:?}"
    );
    assert_eq!(
        fs::read_to_string(root.join(file)).unwrap(),
        case.expected.unwrap_or(case.fresh)
    );
    assert_eq!(
        fs::read_to_string(root.join("api.ts")).unwrap(),
        case.donor_api
    );
    assert_eq!(
        fs::read_to_string(root.join("peer.ts")).unwrap(),
        case.donor_peer
    );
    if case.expected.is_some() {
        let output = Command::new(checker)
            .current_dir(&root)
            .args(["--project", project, "--noEmit"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

const FUNCTION: &str = "export function read() { return 7; }\n";
const RENAMED: &str = "export function load() { return 7; }\n";
const PEER: &str = "export {read as getValue} from './api';\n";
const MOVED_PEER: &str = "export {load as getValue} from './api';\n";

fn renamed_function<'a>(fresh: &'a str, expected: Option<&'a str>) -> History<'a> {
    History {
        api: FUNCTION,
        donor_api: RENAMED,
        peer: PEER,
        donor_peer: MOVED_PEER,
        fresh,
        expected,
    }
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn migrates_only_bound_identifiers_including_aliased_imports() {
    check(renamed_function(
        "/* 🦀 */ import {read as local} from './api';\nexport const result=local();\nexport const read='unrelated';\n",
        Some(
            "/* 🦀 */ import {load as local} from './api';\nexport const result=local();\nexport const read='unrelated';\n",
        ),
    ));
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn migrates_type_only_references_without_renaming_an_alias() {
    check(History {
        api: "export interface Job { id: string }\n",
        donor_api: "export interface Task { id: string }\n",
        peer: "export type {Job as Contract} from './api';\n",
        donor_peer: "export type {Task as Contract} from './api';\n",
        fresh: "import type {Job} from './api';\nexport type Work = Job[];\n",
        expected: Some("import type {Task} from './api';\nexport type Work = Task[];\n"),
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn migrates_member_access_and_contextual_object_keys_only_for_the_declaring_type() {
    check(History {
        api: "export interface Job { run: string }\n",
        donor_api: "export interface Job { execute: string }\n",
        peer: "import type {Job} from './api';\nexport const existing:Job={run:'yes'};\n",
        donor_peer: "import type {Job} from './api';\nexport const existing:Job={execute:'yes'};\n",
        fresh: "import type {Job} from './api';\nconst item:Job={run:'new'};\nexport const result=item.run;\nexport const other={run:'keep'};\n",
        expected: Some(
            "import type {Job} from './api';\nconst item:Job={execute:'new'};\nexport const result=item.execute;\nexport const other={run:'keep'};\n",
        ),
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn a_local_binding_with_the_new_spelling_cannot_capture_a_call() {
    check(renamed_function(
        "import {read} from './api';\nexport function choose(load:()=>number) { return read(); }\n",
        None,
    ));
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn a_semantic_change_alongside_a_rename_is_not_pure_rename_evidence() {
    check(History {
        api: FUNCTION,
        donor_api: "export function load() { return 9; }\n",
        peer: PEER,
        donor_peer: MOVED_PEER,
        fresh: "import {read} from './api';\nexport const result=read();\n",
        expected: None,
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_byte_order_mark_unicode_names_and_lsp_line_endings() {
    check(History {
        api: "export function 读() { return 7; }\n",
        donor_api: "export function 读取() { return 7; }\n",
        peer: "export {读 as value} from './api';\n",
        donor_peer: "export {读取 as value} from './api';\n",
        fresh: "\u{feff}import {读} from './api';\rexport const a=读();\r\n/* 🦀 */\u{2028}export const b=读();\u{2029}export const c=读();\n",
        expected: Some(
            "\u{feff}import {读取} from './api';\rexport const a=读取();\r\n/* 🦀 */\u{2028}export const b=读取();\u{2029}export const c=读取();\n",
        ),
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn applies_only_the_missing_calls_in_a_partially_migrated_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    git(root, &["init", "-qb", "main"]);
    let base =
        "export function read() {return 7;}\n// stable 1\n// stable 2\n// stable 3\n// stable 4\n";
    let donor = base.replace("read", "load");
    let added = "export const result=read();\n";
    commit(
        root,
        "publish an API",
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"types":[],"lib":["es5"]}}"#,
            ),
            ("api.ts", base),
        ],
    );
    git(root, &["branch", "consumer"]);
    commit(root, "rename declaration", &[("api.ts", &donor)]);
    git(root, &["switch", "-q", "consumer"]);
    commit(
        root,
        "call the existing declaration",
        &[("api.ts", &format!("{base}{added}"))],
    );
    git(root, &["switch", "-q", "main"]);
    git(
        root,
        &["merge", "--no-ff", "-qm", "merge consumer", "consumer"],
    );
    assert_eq!(
        fs::read_to_string(root.join("api.ts")).unwrap(),
        format!("{donor}{added}")
    );
    let output = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(["repair", "--write", "--json", "--checker"])
        .arg(checker)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(root.join("api.ts")).unwrap(),
        format!("{donor}export const result=load();\n")
    );
}

const ROOT_PATHS: &str = r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","paths":{"@api":["./api.ts"]},"types":[],"lib":["es5"]},"include":["**/*.ts"]}"#;
const ALTERNATE_PATHS: &str = r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","paths":{"@api":["./decoy.ts"]},"types":[],"lib":["es5"]},"include":["**/*.ts"]}"#;
const DECOY: &str = "export function read() {return 2;}\nexport function load() {return 3;}\n";

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn uses_the_selected_custom_config_when_a_solution_owns_its_files() {
    check_project(
        renamed_function(
            "import {read} from './api';\nexport const value=read();\n",
            Some("import {load} from './api';\nexport const value=load();\n"),
        ),
        "tsconfig.app.json",
        "new consumer.ts",
        &[
            (
                "tsconfig.json",
                r#"{"files":[],"references":[{"path":"./tsconfig.app.json"},{"path":"./tsconfig.other.json"}]}"#,
            ),
            ("tsconfig.app.json", ROOT_PATHS),
            ("tsconfig.other.json", r#"{"files":["other.ts"]}"#),
            ("other.ts", "export {};"),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn skips_an_alternate_project_when_the_language_server_selects_another_config() {
    check_project(
        renamed_function(
            "import {read as primary} from './api';\nimport {read as fallback} from '@api';\nexport const value=primary()+fallback();\n",
            None,
        ),
        "tsconfig.custom.json",
        "new consumer.ts",
        &[
            ("tsconfig.json", ROOT_PATHS),
            ("tsconfig.custom.json", ALTERNATE_PATHS),
            ("decoy.ts", DECOY),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_an_edited_document_owned_by_a_nested_config_with_different_bindings() {
    check_project(
        renamed_function(
            "import {read} from '@api';\nexport const value=read();\n",
            None,
        ),
        "tsconfig.json",
        "nested/new consumer.ts",
        &[
            ("tsconfig.json", ROOT_PATHS),
            (
                "nested/tsconfig.json",
                r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","paths":{"@api":["../decoy.ts"]},"types":[],"lib":["es5"]},"include":["*.ts"]}"#,
            ),
            ("decoy.ts", DECOY),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn skips_sources_shared_by_two_leaves_of_one_solution() {
    check_project(
        renamed_function(
            "import {read} from '@api';\nexport const value=read();\n",
            None,
        ),
        "tsconfig.app.json",
        "new consumer.ts",
        &[
            (
                "tsconfig.json",
                r#"{"files":[],"references":[{"path":"./tsconfig.app.json"},{"path":"./tsconfig.other.json"}]}"#,
            ),
            ("tsconfig.app.json", ROOT_PATHS),
            ("tsconfig.other.json", ALTERNATE_PATHS),
            ("decoy.ts", DECOY),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_keys_when_a_local_object_escapes_to_a_computed_reader() {
    check(History {
        api: "export interface Settings { old: number }",
        donor_api: "export interface Settings { updated: number }",
        peer: "export {};",
        donor_peer: "export {};",
        fresh: "import type {Settings} from './api'; const opts:Settings={old:1}; export const result=read(opts); function read(x:object){return (x as Record<string,number>)['old'];}",
        expected: None,
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_a_structural_object_with_a_different_value_at_the_new_key() {
    check(History {
        api: "export interface Job {run:string}\n",
        donor_api: "export interface Job {execute:string}\n",
        peer: "export {};\n",
        donor_peer: "export {};\n",
        fresh: "import type {Job} from './api';\nconst actual={run:'expected',execute:'unrelated'};\nconst job:Job=actual;\nexport const value=job.run;\n",
        expected: None,
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_value_imports_when_only_the_types_entry_has_the_new_name() {
    check_project(
        renamed_function(
            "import {read} from '#api';\nexport const value=read();\n",
            None,
        ),
        "tsconfig.json",
        "new consumer.ts",
        &[
            ("tsconfig.json", ROOT_PATHS),
            (
                "package.json",
                r##"{"type":"module","imports":{"#api":{"types":"./api.ts","default":"./legacy.mjs"}}}"##,
            ),
            ("legacy.mjs", "export function read() {return 7;}\n"),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn retains_the_merge_diagnostic_when_the_common_ancestor_has_no_selected_project() {
    check_history(
        renamed_function(
            "import {read} from './api';\nexport const value=read();\n",
            None,
        ),
        "tsconfig.json",
        "new consumer.ts",
        &[],
        &[("tsconfig.json", ROOT_PATHS)],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn replays_a_rename_on_crlf_checkouts_with_lf_git_blobs() {
    check_project(
        History {
            api: "// line 1\r\n// line 2\r\nexport function read() {return 7;}\r\n",
            donor_api: "// line 1\r\n// line 2\r\nexport function load() {return 7;}\r\n",
            peer: "export {read as value} from './api';\r\n",
            donor_peer: "export {load as value} from './api';\r\n",
            fresh: "// caller\r\nimport {read} from './api';\r\nexport const value=read();\r\n",
            expected: Some(
                "// caller\r\nimport {load} from './api';\r\nexport const value=load();\r\n",
            ),
        },
        "tsconfig.json",
        "new consumer.ts",
        &[
            ("tsconfig.json", ROOT_PATHS),
            (".gitattributes", "*.ts text eol=crlf\n"),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn follows_a_solution_beside_the_selected_project_to_its_other_leaf() {
    check_project(
        renamed_function(
            "import {read} from './api';\nexport const value=read();\n",
            None,
        ),
        "tsconfig.json",
        "new consumer.ts",
        &[
            ("tsconfig.json", ROOT_PATHS),
            (
                "build/ci.json",
                r#"{"files":null,"references":[{"path":"../tsconfig.json"},{"path":"../alt/app.json"}]}"#,
            ),
            (
                "alt/app.json",
                r#"{"compilerOptions":{"moduleSuffixes":[".alternate",""],"types":[]},"include":["../*.ts"]}"#,
            ),
            ("api.alternate.ts", DECOY),
        ],
    );
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_objects_visible_to_direct_eval_and_migrates_objects_in_other_scopes() {
    let eval = "import type {Job} from './api';\nconst item:Job={run:'yes'};\nexport const value=[item.run,eval('item.run')];\n";
    let hoisted = "import type {Job} from './api';if (true) {var item:Job={run:'yes'};} export const value=eval('item.run');";
    let separate = "import type {Job} from './api';\nfunction other() {eval('0');}\nexport function value(){const item:Job={run:'yes'};return item.run;}\n";
    let shadow = "import type {Job} from './api';\nconst item:Job={run:'yes'};function other(item:string){eval('item');} export const value=item.run;\n";
    let safe = separate.replace("run", "execute");
    let shadowed = shadow.replace("run", "execute");
    for (fresh, expected) in [
        (eval, None),
        (hoisted, None),
        (separate, Some(safe.as_str())),
        (shadow, Some(shadowed.as_str())),
    ] {
        check(History {
            api: "export interface Job {run:string}\n",
            donor_api: "export interface Job {execute:string}\n",
            peer: "export {};\n",
            donor_peer: "export {};\n",
            fresh,
            expected,
        });
    }
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn preserves_a_named_value_import_used_by_direct_eval() {
    check(renamed_function(
        "import {read} from './api';export const pair=[read(),eval('read()')];",
        None,
    ));
}
