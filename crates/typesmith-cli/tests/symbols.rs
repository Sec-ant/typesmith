//! Check historical symbol renames through the CLI, including type-correct captures.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Typesmith test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

fn commit(root: &Path, message: &str, files: &[(&str, &str)]) {
    for (path, text) in files {
        fs::write(root.join(path), text).unwrap();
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
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo é");
    fs::create_dir(&root).unwrap();
    let file = "new consumer.ts";
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    git(&root, &["init", "-qb", "main"]);
    commit(
        &root,
        "base",
        &[
            ("api.ts", case.api),
            ("peer.ts", case.peer),
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]}}"#,
            ),
        ],
    );
    git(&root, &["branch", "consumer"]);
    commit(
        &root,
        "migrate a symbol",
        &[("api.ts", case.donor_api), ("peer.ts", case.donor_peer)],
    );
    git(&root, &["switch", "-q", "consumer"]);
    commit(
        &root,
        "add a consumer of the original declaration",
        &[(file, case.fresh)],
    );
    git(&root, &["switch", "-q", "main"]);
    git(
        &root,
        &["merge", "--no-ff", "-qm", "merge new consumer", "consumer"],
    );
    let invoke = |mode: &str| {
        Command::new(env!("CARGO_BIN_EXE_typesmith"))
            .current_dir(&root)
            .args(["repair", mode, "--json", "--checker"])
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
            .args(["--project", "tsconfig.json", "--noEmit"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

const FUNCTION: &str = "export function read() { return 7; }\n";
const RENAMED: &str = "export function load() { return 7; }\n";
const PEER: &str = "export {read as getValue} from './api';\n";
const MOVED_PEER: &str = "export {load as getValue} from './api';\n";

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn migrates_only_bound_identifiers_including_aliased_imports() {
    check(History {
        api: FUNCTION,
        donor_api: RENAMED,
        peer: PEER,
        donor_peer: MOVED_PEER,
        fresh: "/* 🦀 */ import {read as local} from './api';\nexport const result=local();\nexport const read='unrelated';\n",
        expected: Some(
            "/* 🦀 */ import {load as local} from './api';\nexport const result=local();\nexport const read='unrelated';\n",
        ),
    });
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
        fresh: "import type {Job} from './api';\nexport const item:Job={run:'new'};\nexport const result=item.run;\nexport const other={run:'keep'};\n",
        expected: Some(
            "import type {Job} from './api';\nexport const item:Job={execute:'new'};\nexport const result=item.execute;\nexport const other={run:'keep'};\n",
        ),
    });
}

#[test]
#[ignore = "uses pinned TSRS LSP; run just replay"]
fn a_local_binding_with_the_new_spelling_cannot_capture_a_call() {
    check(History {
        api: FUNCTION,
        donor_api: RENAMED,
        peer: PEER,
        donor_peer: MOVED_PEER,
        fresh: "import {read} from './api';\nexport function choose(load:()=>number) { return read(); }\n",
        expected: None,
    });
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
    let output = Command::new(env!("CARGO_BIN_EXE_typesmith"))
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
