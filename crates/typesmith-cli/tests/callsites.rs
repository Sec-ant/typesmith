//! Public CLI contracts for migrating callers to a provider's proven argument wrapper.
use std::{fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) {
    let run = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Typesmith",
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
    assert!(run.status.success(), "{args:?}: {run:?}");
}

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
    peer: "import {rate} from './metrics'; export const previous = rate('existing', 2);",
    migrated: "import {rate} from './metrics'; export const previous = rate('existing', { score: 2 });",
    consumer: "import {rate as measure} from './metrics'; export const next = measure('next', 0x16);",
    expected: "import {rate as measure} from './metrics'; export const next = measure('next', { score: 0x16 });",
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
    let out = Command::new(env!("CARGO_BIN_EXE_typesmith"))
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
