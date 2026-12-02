//! Public CLI contracts for migrating callers to a provider's proven argument wrapper.
mod support;
use std::{fs, path::Path, process::Command};

use support::git;

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

const CONFIG: &str = r#"{"compilerOptions":{"module":"ESNext","moduleResolution":"bundler","lib":["esnext"],"types":[],"strict":true,"noEmit":true}}"#;

struct Case {
    module: &'static str,
    old: &'static str,
    new: &'static str,
    peer: &'static str,
    migrated: &'static str,
    consumer: &'static str,
    expected: &'static str,
}

const STORAGE: Case = Case {
    module: "storage",
    old: "export function save(input: string | { path: string }) {\n  const name = typeof input === 'string' ? input : input.path;\n  return name.length;\n}\n",
    new: "export function save({ path: name }: { path: string }) {\n  return name.length;\n}\n",
    peer: "import {save as write} from './storage'; export const previous = write('seed');",
    migrated: "import {save as write} from './storage'; export const previous = write({ path: 'seed' });",
    consumer: "import {save as store} from './storage'; export const next = store('new');",
    expected: "import {save as store} from './storage'; export const next = store({ path: 'new' });",
};
const METRICS: Case = Case {
    module: "metrics",
    old: "export function rate(label: string, arg: { score: number } | number) {\n const n = typeof arg === 'number' ? arg : arg.score;\n return label + n;\n}\n",
    new: "export function rate(label: string, { score: n }: { score: number }) {\n return label + n;\n}\n",
    peer: "import {\\u0072ate as score} from './metrics'; export const previous = score(('existing' +\r\n  ''), 2);",
    migrated: "import {\\u0072ate as score} from './metrics'; export const previous = score(('existing' +\n  ''), { score: 2 });",
    consumer: "import {\\u0072ate as measure} from './metrics'; export const next = measure('next', 0x16);",
    expected: "import {\\u0072ate as measure} from './metrics'; export const next = measure('next', { score: 0x16 });",
};

fn history(root: &Path, cases: &[&Case], incoming: &str, negative: Option<&str>) {
    git(root, &["init", "-qb", "base"]);
    fs::write(root.join("tsconfig.json"), CONFIG).unwrap();
    for case in cases {
        fs::write(root.join(format!("{}.ts", case.module)), case.old).unwrap();
        fs::write(root.join(format!("{}-peer.ts", case.module)), case.peer).unwrap();
    }
    if negative == Some("different module") {
        fs::write(root.join("other.ts"), STORAGE.old).unwrap();
    }
    commit(root, "publish scalar and object entry points");
    git(root, &["switch", "-qc", "migration"]);
    for case in cases {
        fs::write(root.join(format!("{}.ts", case.module)), case.new).unwrap();
        fs::write(root.join(format!("{}-peer.ts", case.module)), case.migrated).unwrap();
    }
    if negative == Some("different module") {
        fs::write(root.join("other.ts"), STORAGE.new).unwrap();
    }
    commit(
        root,
        "remove scalar normalization and migrate existing callers",
    );
    git(root, &["switch", "-qc", "consumer", "base"]);
    for case in cases {
        let text = match negative {
            Some("different module") => case.consumer.replace("'./storage'","'./other'"),
            Some("shadow") => "import {save} from './storage'; type F = typeof save; export function use(save: F) { return save('new'); }".into(),
            Some("union") => "import {save} from './storage'; declare const chosen: string | { path: string }; export const next = save(chosen);".into(),
            _ => case.consumer.into(),
        };
        fs::write(root.join(format!("{}-consumer.ts", case.module)), text).unwrap();
    }
    commit(root, "introduce new callers");
    let (branch, other) = if incoming == "migration" {
        ("consumer", "migration")
    } else {
        ("migration", "consumer")
    };
    git(root, &["switch", "-q", branch]);
    git(root, &["merge", "--no-ff", "-qm", "assemble", other]);
}

fn repair(root: &Path) -> (i32, serde_json::Value) {
    let exe = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let out = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(["repair", "--write", "--json", "--checker"])
        .arg(exe)
        .output()
        .unwrap();
    let result = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
    (out.status.code().unwrap(), result)
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn reuses_real_provider_and_peer_migrations_in_either_parent_order() {
    for incoming in ["consumer", "migration"] {
        let dir = tempfile::tempdir().unwrap();
        history(dir.path(), &[&STORAGE, &METRICS], incoming, None);
        let (code, result) = repair(dir.path());
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["status"], "repaired");
        for case in [&STORAGE, &METRICS] {
            assert_eq!(
                fs::read_to_string(dir.path().join(format!("{}-consumer.ts", case.module)))
                    .unwrap(),
                case.expected
            );
        }
    }
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn a_different_provider_shadowed_binding_or_nonliteral_union_is_left_intact() {
    for reason in ["different module", "shadow", "union"] {
        let dir = tempfile::tempdir().unwrap();
        history(dir.path(), &[&STORAGE], "migration", Some(reason));
        let path = dir.path().join("storage-consumer.ts");
        let before = fs::read(&path).unwrap();
        let (code, result) = repair(dir.path());
        assert_eq!(code, 1, "{reason}: {result}");
        assert_eq!(result["diagnostics"][0]["code"], 2345);
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
#[ignore = "requires TSRS and Node; just replay supplies the pinned executable"]
fn separately_mapped_runtime_code_cannot_prove_a_javascript_implementation_adapted() {
    for (caller, peer, path_override) in [
        ("#caller", "#caller", false),
        ("#caller", "#peer", false),
        ("#caller", "#caller", true),
        ("example", "example", true),
        ("./api.js", "./api.js", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-qb", "base"]);
        let mut config: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
        config["compilerOptions"]["module"] = "NodeNext".into();
        config["compilerOptions"]["moduleResolution"] = "nodenext".into();
        let (provider, javascript, package) = match caller {
            "./api.js" => {
                config["compilerOptions"]["moduleSuffixes"] = serde_json::json!([".native", ""]);
                ("api.native.ts", "api.js", r#"{"type":"module"}"#)
            }
            "example" => {
                fs::create_dir(root.join("contract")).unwrap();
                fs::write(
                    root.join("contract/package.json"),
                    r#"{"type":"module","name":"another-package"}"#,
                )
                .unwrap();
                (
                    "contract/api.ts",
                    "legacy.mjs",
                    r#"{"type":"module","name":"example","exports":"./legacy.mjs"}"#,
                )
            }
            _ if path_override => (
                "storage.ts",
                "legacy.mjs",
                r##"{"type":"module","imports":{"#caller":"./legacy.mjs"}}"##,
            ),
            _ => (
                "storage.ts",
                "legacy.mjs",
                r##"{"type":"module","imports":{"#caller":{"types":"./storage.ts","default":"./legacy.mjs"},"#peer":{"types":"./storage.ts","default":"./intended.mjs"}}}"##,
            ),
        };
        if path_override {
            config["compilerOptions"]["paths"] =
                serde_json::json!({(caller): [format!("./{provider}")]});
        }
        fs::write(root.join("tsconfig.json"), config.to_string()).unwrap();
        fs::write(root.join("package.json"), package).unwrap();
        fs::write(
            root.join(javascript),
            "export const save = x => typeof x === 'string' ? x.length : -1;",
        )
        .unwrap();
        fs::write(
            root.join("intended.mjs"),
            "export const save = x => typeof x === 'string' ? x.length : x.path.length;",
        )
        .unwrap();
        fs::write(root.join(provider), STORAGE.old).unwrap();
        fs::write(
            root.join("peer.ts"),
            STORAGE.peer.replace("./storage", peer),
        )
        .unwrap();
        commit(root, "declare related types for different runtime modules");
        git(root, &["switch", "-qc", "migration"]);
        fs::write(root.join(provider), STORAGE.new).unwrap();
        fs::write(
            root.join("peer.ts"),
            STORAGE.migrated.replace("./storage", peer),
        )
        .unwrap();
        commit(root, "change the type-side implementation and its peer");
        git(root, &["switch", "-qc", "consumer", "base"]);
        // JS-compatible text is executed in the probe below without requiring a TS loader.
        let before = STORAGE.consumer.replace("./storage", caller);
        fs::write(root.join("consumer.ts"), &before).unwrap();
        commit(root, "call the real scalar-only runtime entry");
        git(root, &["merge", "--no-ff", "-qm", "combine", "migration"]);
        let run = |source: &str| {
            let result = Command::new("node")
                .current_dir(root)
                .args([
                    "--input-type=module",
                    "-e",
                    &format!("{source}; console.log(next)"),
                ])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            String::from_utf8(result.stdout).unwrap()
        };
        assert_eq!(run(&before), "3\n");
        assert_eq!(run(&STORAGE.expected.replace("./storage", caller)), "-1\n");
        let (code, result) = repair(root);
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["diagnostics"][0]["code"], 2345);
        assert_eq!(
            fs::read_to_string(root.join("consumer.ts")).unwrap(),
            before
        );
    }
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn composes_proven_argument_and_duplicate_repairs_in_one_file() {
    // Each parent adds the same default at a different location. The consumer
    // also starts calling the provider whose old scalar entry point is removed.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "base"]);
    fs::write(root.join("tsconfig.json"), CONFIG).unwrap();
    fs::write(root.join("storage.ts"), STORAGE.old).unwrap();
    fs::write(root.join("peer.ts"), STORAGE.peer).unwrap();
    let client = root.join("client.ts");
    let base = "import {save} from './storage';\nexport const settings = {\n  a: 1,\n  b: 2,\n  c: 3,\n  d: 4,\n};\n";
    fs::write(&client, base).unwrap();
    commit(root, "publish defaults and scalar storage API");

    git(root, &["switch", "-qc", "migration"]);
    fs::write(root.join("storage.ts"), STORAGE.new).unwrap();
    fs::write(root.join("peer.ts"), STORAGE.migrated).unwrap();
    let donor = base.replace("  a:", "  policy: {},\n  a:");
    fs::write(&client, &donor).unwrap();
    commit(root, "migrate callers and add a default");

    git(root, &["switch", "-qc", "consumer", "base"]);
    let caller = base.replace("};", "  policy: {},\n};");
    fs::write(&client, caller + "export const next = save('new');\n").unwrap();
    commit(root, "add a scalar call and a default");
    git(root, &["merge", "--no-ff", "-qm", "assemble", "migration"]);

    let (code, result) = repair(root);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "repaired");
    assert_eq!(
        fs::read_to_string(client).unwrap(),
        donor + "export const next = save({ path: 'new' });\n"
    );
}

#[test]
#[ignore = "requires pinned TSRS"]
fn attributes_the_diagnosed_invocation_independently_of_other_bound_calls() {
    for (old_input, consumer_call, expected) in [
        // Replacing an old, compatible object call creates a new scalar call without changing the total.
        (
            "{path: 'old'}",
            "save('new');",
            Some("save({ path: 'new' });"),
        ),
        // The old scalar call merely changes its enclosing statement, quote style and local spelling.
        // A second object call must not count as a second occurrence of this invocation.
        (
            "'new'",
            "invoke(\"new\"); export const other = invoke({path: 'other'});",
            None,
        ),
        // A second identical scalar call also cannot establish which one survived a changed statement.
        (
            "'new'",
            "invoke('new'); export const other = invoke('new');",
            None,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-qb", "base"]);
        fs::write(root.join("tsconfig.json"), CONFIG).unwrap();
        fs::write(root.join("storage.ts"), STORAGE.old).unwrap();
        fs::write(root.join("peer.ts"), STORAGE.peer).unwrap();
        fs::write(root.join("client.ts"),format!("import {{save}} from './storage';\n// @ts-ignore\nexport const old=save({old_input});")).unwrap();
        commit(root, "record the old invocation");
        git(root, &["switch", "-qc", "migration"]);
        fs::write(root.join("storage.ts"), STORAGE.new).unwrap();
        fs::write(root.join("peer.ts"), STORAGE.migrated).unwrap();
        commit(root, "migrate a different call site");
        git(root, &["switch", "-qc", "consumer", "base"]);
        let name = if expected.is_some() {
            "save"
        } else {
            "save as invoke"
        };
        let prefix = format!("import {{{name}}} from './storage';\nexport const next=");
        let next = format!("{prefix}{consumer_call}");
        fs::write(root.join("client.ts"), &next).unwrap();
        commit(root, "update the consumer");
        git(root, &["merge", "--no-ff", "-qm", "combine", "migration"]);
        let (code, report) = repair(root);
        if let Some(fixed) = expected {
            assert_eq!(code, 0, "{report}");
            assert_eq!(
                fs::read_to_string(root.join("client.ts")).unwrap(),
                format!("{prefix}{fixed}")
            );
        } else {
            assert_eq!(code, 1, "{report}");
            assert_eq!(report["diagnostics"][0]["code"], 2345);
            assert_eq!(fs::read_to_string(root.join("client.ts")).unwrap(), next);
        }
    }
}
