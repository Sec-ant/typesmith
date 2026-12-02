//! Public repair contracts for value bindings when import destinations change.
mod support;
use std::{fs, path::Path};
use support::{command, git};

const CONFIG: &str = r#"{"compilerOptions":{"module":"ESNext","moduleResolution":"bundler","noEmit":true,"strict":true,"types":[],"lib":["esnext"]}}"#;
fn files(root: &Path, changes: &[(&str, &str)]) {
    for (name, text) in changes {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}
fn history(
    base: &[(&str, &str)],
    donor: &[(&str, &str)],
    consumer: &[(&str, &str)],
) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "base"]);
    files(root, &[("tsconfig.json", CONFIG)]);
    for (branch, snapshots) in [("base", base), ("donor", donor), ("consumer", consumer)] {
        if branch != "base" {
            git(root, &["switch", "-qc", branch, "base"]);
        }
        files(root, snapshots);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", branch]);
    }
    git(root, &["merge", "--no-ff", "-qm", "combine", "donor"]);
    dir
}
fn check(root: &Path, expected: i32) -> serde_json::Value {
    let tsrs = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let out = command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .args(["repair", "--write", "--json", "--checker"])
        .arg(tsrs)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(expected), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}
fn node(root: &Path, code: &str) -> String {
    let out = command("node")
        .current_dir(root)
        .args(["--input-type=module", "-e", code])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}
#[test]
#[ignore = "requires Node and pinned TSRS"]
fn combined_import_and_argument_changes_must_preserve_the_adapted_binding() {
    let old = "export const flag = true;\nexport function save(input: string | {path: string}) {\n const value = typeof input === 'string' ? input : input.path;\n return value.length;\n}";
    let new = "export function save({path: value}: {path: string}) {\n return value.length;\n}";
    let client = "import {save, flag} from './a'; export const v = flag && save('new');";
    let root = history(
        &[
            ("a.ts", old),
            (
                "imports.ts",
                "import {save, flag} from './a'; export {save, flag};",
            ),
            ("peer.ts", "import {save} from './a'; save('seed');"),
        ],
        &[
            ("a.ts", new),
            (
                "b.ts",
                "export const flag=true; export const save = (_: {path: string}) => -1;",
            ),
            (
                "imports.ts",
                "import {save, flag} from './b'; export {save,flag};",
            ),
            ("peer.ts", "import {save} from './a'; save({path: 'seed'});"),
        ],
        &[("client.ts", client)],
    );
    let outcome = check(root.path(), 1);
    assert_eq!(outcome["status"], "unresolved");
    assert!(
        outcome["reason"]
            .as_str()
            .unwrap()
            .contains("redirect the adapted call in client.ts to a different provider"),
        "{outcome}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("client.ts")).unwrap(),
        client
    );
    assert_eq!(
        node(
            root.path(),
            "const a=await import('./a.ts'), b=await import('./b.ts'); console.log(a.save({path:'new'}),b.save({path:'new'}))"
        ),
        "3 -1\n"
    );
}
#[test]
#[ignore = "requires Node and pinned TSRS"]
fn value_migrations_need_the_runtime_entry_and_respect_node_builtin_precedence() {
    let mut destinations = vec!["#entry", "fs", "ordinary-package"];
    // Node 24 reserves this legacy module; newer runtimes can remove it.
    if node(
        Path::new("."),
        "console.log((await import('node:module')).isBuiltin('_stream_wrap'))",
    ) == "true\n"
    {
        destinations.push("_stream_wrap");
    }
    for destination in destinations {
        let from = "import { identity } from './old'; export const observed=identity;";
        let moved = from.replace("./old", destination);
        let (manifest, module) = if destination == "#entry" {
            (r##"{"type":"module","imports":{"#entry":{"types":"./api.ts","default":"./runtime.mjs"}}}"##.to_owned(), "./api.ts")
        } else {
            (
                format!(r#"{{"name":"{destination}","type":"module","exports":"./api.ts"}}"#),
                "./api.ts",
            )
        };
        let config = format!(
            r#"{{"compilerOptions":{{"module":"NodeNext","moduleResolution":"NodeNext","noEmit":true,"strict":true,"types":[],"lib":["esnext"],"paths":{{"{destination}":["{module}"]}}}}}}"#
        );
        let from = from.replace("./old", "./old.js");
        let root = history(
            &[
                ("tsconfig.json", &config),
                ("package.json", &manifest),
                ("old.ts", "export const identity = 1;"),
                ("peer.ts", &from),
                ("runtime.mjs", "export const unrelated = 2;"),
            ],
            &[
                ("api.ts", "export const identity = 1;"),
                ("old.ts", "export {};"),
                ("peer.ts", &moved),
            ],
            &[("client.ts", &from)],
        );
        let pass = destination == "ordinary-package";
        assert_eq!(
            node(
                root.path(),
                &format!("console.log('identity' in await import('{destination}'))")
            ),
            format!("{pass}\n")
        );
        check(root.path(), if pass { 0 } else { 1 });
        assert_eq!(
            fs::read_to_string(root.path().join("client.ts")).unwrap(),
            if pass { &moved } else { &from }.as_str()
        );
    }
}
#[test]
#[ignore = "requires Node and pinned TSRS"]
fn changing_the_relative_provider_package_mode_invalidates_the_migration() {
    let from = "import {identity} from './old.js'; export const observed = identity;";
    let config = r#"{"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","noEmit":true,"allowJs":true,"checkJs":false,"types":[],"lib":["esnext"]}}"#;
    let root = history(
        &[
            ("tsconfig.json", config),
            ("package.json", r#"{"type":"module"}"#),
            ("lib/package.json", r#"{"type":"module"}"#),
            ("src/old.js", "export const identity = 1;"),
            ("src/peer.ts", from),
        ],
        &[
            ("lib/api.js", "export const identity = 1;"),
            ("src/old.js", "export {};"),
            ("src/peer.ts", &from.replace("./old.js", "../lib/api.js")),
        ],
        &[
            ("src/client.ts", from),
            ("lib/package.json", r#"{"type":"commonjs"}"#),
        ],
    );
    check(root.path(), 1);
    assert_eq!(
        fs::read_to_string(root.path().join("src/client.ts")).unwrap(),
        from
    );
    assert_eq!(
        node(
            root.path(),
            "const {spawnSync}=await import('node:child_process'); console.log(spawnSync(process.execPath,['lib/api.js']).status === 0)"
        ),
        "false\n"
    );
}

#[test]
#[ignore = "requires pinned TSRS"]
fn migrated_module_spelling_respects_the_consumers_string_delimiter() {
    let old = "import {identity} from './old'; export const seen=identity;";
    let new = "import {identity} from \"./member's\"; export const seen=identity;";
    let root = history(
        &[("old.ts", "export const identity=1;"), ("peer.ts", old)],
        &[
            ("old.ts", "export {};"),
            ("member's.ts", "export const identity=1;"),
            ("peer.ts", new),
        ],
        &[("client.ts", old)],
    );
    check(root.path(), 0);
    assert_eq!(
        fs::read_to_string(root.path().join("client.ts")).unwrap(),
        old.replace("./old", "./member\\'s")
    );
}

#[test]
#[ignore = "requires Node and pinned TSRS"]
fn a_type_only_use_of_an_ambient_value_cannot_witness_a_runtime_import() {
    let from = "import {read} from './old.ts'; export type F=typeof read;";
    let caller = "import {read} from './old.ts'; export const value=read();";
    let cfg = r#"{"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","allowImportingTsExtensions":true,"strict":true,"noEmit":true,"types":[],"lib":["esnext"]}}"#;
    for target in [
        "export declare function read(): number;",
        "const get = () => 1; export {get as read};",
    ] {
        let root = history(
            &[
                ("package.json", r#"{"type":"module"}"#),
                ("tsconfig.json", cfg),
                ("old.ts", "export const read = () => 1;"),
                ("peer.ts", from),
            ],
            &[
                ("old.ts", "export {};"),
                ("new.ts", target),
                ("peer.ts", &from.replace("./old.ts", "./new.ts")),
            ],
            &[("caller.ts", caller)],
        );
        let implemented = !target.contains("declare");
        assert_eq!(
            node(
                root.path(),
                "console.log('read' in await import('./new.ts'))"
            ),
            format!("{implemented}\n")
        );
        check(root.path(), if implemented { 0 } else { 1 });
        let expected = if implemented {
            caller.replace("./old.ts", "./new.ts")
        } else {
            caller.to_owned()
        };
        assert_eq!(
            fs::read_to_string(root.path().join("caller.ts")).unwrap(),
            expected
        );
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires pinned TSRS"]
fn historical_target_mismatch_retains_diagnostics_when_the_candidate_file_is_new() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "base"]);
    let old = "import {read} from './old'; export const v=read();";
    files(
        root,
        &[
            ("tsconfig.json", CONFIG),
            ("old.ts", "export const read=()=>1;"),
            ("v1.ts", "export const read=()=>2;"),
            ("peer.ts", old),
        ],
    );
    symlink("v1.ts", root.join("new.ts")).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["switch", "-qc", "donor"]);
    files(
        root,
        &[
            ("old.ts", "export {};"),
            ("peer.ts", &old.replace("./old", "./new")),
        ],
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "migrate the import"]);
    git(root, &["switch", "-qc", "consumer", "base"]);
    files(
        root,
        &[("client.ts", old), ("v2.ts", "export const read=()=>3;")],
    );
    fs::remove_file(root.join("new.ts")).unwrap();
    symlink("v2.ts", root.join("new.ts")).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "select another implementation"]);
    git(root, &["merge", "--no-ff", "-qm", "combine", "donor"]);
    let report = check(root, 1);
    assert_eq!(report["status"], "unresolved");
    assert_eq!(report["diagnostics"][0]["code"], 2305);
    assert_eq!(fs::read_to_string(root.join("client.ts")).unwrap(), old);
}

#[test]
#[ignore = "requires pinned TSRS and Node"]
fn runtime_loads_depend_on_the_import_declaration_and_effective_emit_options() {
    for (declaration, inline, verbatim, implemented, accepted) in [
        ("import {type X}", true, true, false, false),
        ("import {type X}", true, true, true, true),
        ("import {type X}", true, false, false, true),
        ("import type {X}", false, true, false, true),
    ] {
        let old = format!("{declaration} from './old.js'; export type Alias=X;");
        let moved = old.replace("./old.js", "./new.js");
        let incoming = format!("{}\nexport const ok=1;", old);
        let settings = serde_json::json!({"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","verbatimModuleSyntax":verbatim,"strict":true,"lib":["esnext"],"types":[],"outDir":"dist"}});
        let new_file = if implemented { "new.ts" } else { "new.d.ts" };
        let root = history(
            &[
                ("base.json", &settings.to_string()),
                (
                    "tsconfig.json",
                    r#"{"extends":"./base.json","include":["*.ts"]}"#,
                ),
                ("package.json", r#"{"type":"module"}"#),
                ("old.ts", "export interface X {}"),
                ("peer.ts", &old),
            ],
            &[
                ("old.ts", "export {};"),
                (new_file, "export interface X {}"),
                ("peer.ts", &moved),
            ],
            &[("consumer.ts", &incoming)],
        );
        check(root.path(), if accepted { 0 } else { 1 });
        let candidate = incoming.replace("./old.js", "./new.js");
        assert_eq!(
            fs::read_to_string(root.path().join("consumer.ts")).unwrap(),
            if accepted { &candidate } else { &incoming }.as_str()
        );
        // For a rejected repair, run the tempting candidate to verify the concrete loader failure.
        fs::write(root.path().join("consumer.ts"), candidate).unwrap();
        let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
        let compiled = command(checker)
            .args(["-p", "tsconfig.json"])
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{compiled:?}");
        let emitted = fs::read_to_string(root.path().join("dist/consumer.js")).unwrap();
        assert_eq!(emitted.contains("from './new.js'"), inline && verbatim);
        let runtime = command("node")
            .arg("dist/consumer.js")
            .current_dir(root.path())
            .output()
            .unwrap();
        assert_eq!(runtime.status.success(), accepted, "{runtime:?}");
    }
}

#[test]
#[ignore = "requires pinned TSRS and Node"]
fn an_erased_peer_cannot_witness_a_side_effect_import() {
    let erased = "import type {X} from './old.js'; export type Peer=X;";
    let live = "import { type X } from './old.js'; export type Client=X;";
    let configs = r#"{"compilerOptions":{"module":"NodeNext","verbatimModuleSyntax":true,"lib":["esnext"],"types":[],"outDir":"dist"},"include":["*.ts"]}"#;
    let root = history(
        &[
            ("tsconfig.json", configs),
            ("package.json", r#"{"type":"module"}"#),
            ("old.ts", "export interface X {}"),
            ("peer.ts", erased),
        ],
        &[
            ("old.ts", "export {};"),
            (
                "new.ts",
                "export interface X {}; throw new Error('unexpected load');",
            ),
            ("peer.ts", &erased.replace("old.js", "new.js")),
        ],
        &[("consumer.ts", live)],
    );
    check(root.path(), 1);
    assert_eq!(
        fs::read_to_string(root.path().join("consumer.ts")).unwrap(),
        live
    );
    fs::write(
        root.path().join("consumer.ts"),
        live.replace("old.js", "new.js"),
    )
    .unwrap();
    let tsrs = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    assert!(
        command(tsrs)
            .current_dir(root.path())
            .args(["-p", "tsconfig.json"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        command("node")
            .current_dir(root.path())
            .arg("dist/peer.js")
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = command("node")
        .current_dir(root.path())
        .arg("dist/consumer.js")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unexpected load"));
}

#[test]
#[ignore = "requires pinned TSRS and Node"]
fn package_maps_name_exact_files_without_probing_typescript_extensions() {
    const INVALID: &str = "ERR_INVALID_PACKAGE_TARGET";
    for (module, target, file, loader_result) in [
        ("example", "./api", "api.ts", "ERR_MODULE_NOT_FOUND"),
        ("#entry", "./api", "api.ts", "ERR_MODULE_NOT_FOUND"),
        ("example", "./api.ts", "api.ts", "loaded"),
        ("#entry", "./api.ts", "api.ts", "loaded"),
        ("example", "././api.ts", "api.ts", INVALID),
        ("#entry", "./dist/./api.ts", "dist/api.ts", INVALID),
        ("example", "./dist/%2e/api.ts", "dist/api.ts", INVALID),
        ("#entry", "./%6EoDe_MoDuLeS/api.ts", "api.ts", INVALID),
        ("example", "./api%2ets", "api.ts", "loaded"),
        (
            "#entry/..",
            "./prefix*suffix.ts",
            "prefix..suffix.ts",
            "ERR_INVALID_MODULE_SPECIFIER",
        ),
    ] {
        let source = "import {read} from './old.js'; export const value=read();";
        let new = source.replace("./old.js", module);
        let config = serde_json::json!({"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","paths":{(module):[format!("./{file}")]},"lib":["esnext"],"types":[],"strict":true,"noEmit":true}});
        let manifest = serde_json::json!({"name":"example","type":"module","exports":{"import":target},"imports":{"#entry":target,"#entry/*":target}});
        let dir = history(
            &[
                ("tsconfig.json", &config.to_string()),
                ("package.json", &manifest.to_string()),
                ("old.ts", "export const read=()=>1;"),
                ("peer.mts", source),
            ],
            &[
                ("peer.mts", &new),
                ("old.ts", "export {};"),
                (file, "export const read=()=>1;"),
            ],
            &[("client.mts", source)],
        );
        let exists = loader_result == "loaded";
        let probe = format!(
            "try {{ await import('{module}'); console.log('loaded') }} catch (e) {{ console.log(e.code) }}"
        );
        assert_eq!(node(dir.path(), &probe).trim(), loader_result, "{target}");
        check(dir.path(), if exists { 0 } else { 1 });
        assert_eq!(
            fs::read_to_string(dir.path().join("client.mts")).unwrap(),
            if exists { &new } else { source }
        );
    }
}
