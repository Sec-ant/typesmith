//! Identify the files selected for individual imports by TSRS module resolution.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use super::{command, failure, output};

type Import = (PathBuf, String);

fn target_path(record: &str, module: &str, root: &Path) -> Option<PathBuf> {
    let target = record
        .strip_prefix("Module name '")?
        .strip_prefix(module)?
        .strip_prefix("' was successfully resolved to '")?
        .strip_suffix('\'')?;
    let separator = "' with Package ID '";
    let target = match target.rsplit_once(separator) {
        Some((path, _)) if !path.contains(separator) && !Path::new(target).exists() => path,
        Some(_) => return None,
        None => target,
    };
    let path = Path::new(target);
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    path.canonicalize()
        .ok()?
        .strip_prefix(root)
        .ok()
        .map(Path::to_owned)
}

pub(super) fn read(
    executable: &Path,
    root: &Path,
    project: &Path,
    queries: &BTreeSet<Import>,
) -> Result<BTreeMap<Import, PathBuf>, String> {
    // Full resolution traces include the dependency graph. Keep it off the heap.
    let mut trace = tempfile::tempfile().map_err(|e| format!("create resolution trace: {e}"))?;
    let writer = trace.try_clone().map_err(|e| e.to_string())?;
    let mut result = output(
        command(executable, root, project)
            .args(["--noEmit", "--listFilesOnly", "--traceResolution"])
            .stdout(writer),
        project,
    )?;
    trace.rewind().map_err(|e| e.to_string())?;
    if !result.status.success() || !result.stderr.is_empty() {
        const EXCERPT: u64 = 2048;
        (&mut trace)
            .take(EXCERPT)
            .read_to_end(&mut result.stdout)
            .map_err(|e| e.to_string())?;
        let size = trace.metadata().map_err(|e| e.to_string())?.len();
        if size > 2 * EXCERPT {
            result.stdout.extend_from_slice(b"\n...\n");
            trace
                .seek(SeekFrom::End(-(EXCERPT as i64)))
                .map_err(|e| e.to_string())?;
        }
        trace
            .take(EXCERPT)
            .read_to_end(&mut result.stdout)
            .map_err(|e| e.to_string())?;
        return Err(failure(&result));
    }
    let physical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut found: BTreeMap<&Import, Option<PathBuf>> = BTreeMap::new();
    let mut current: Option<&Import> = None;
    let mut record = |query, target: Option<PathBuf>| {
        let entry = found.entry(query).or_insert_with(|| target.clone());
        if *entry != target {
            // A single importer can request both "import" and "require" conditions.
            *entry = None;
        }
    };
    for line in BufReader::new(trace).lines() {
        let line = line.map_err(|e| format!("read TSRS resolution trace: {e}"))?;
        let Some(record_text) = line
            .strip_prefix("======== ")
            .and_then(|text| text.strip_suffix(". ========"))
        else {
            continue;
        };
        if let Some(query) = current.take() {
            record(query, target_path(record_text, &query.1, &physical_root));
        }
        if let Some((specifier, importer)) = record_text
            .strip_prefix("Resolving module '")
            .and_then(|s| s.strip_suffix('\''))
            .and_then(|s| s.split_once("' from '"))
        {
            let path = Path::new(importer);
            if let Ok(relative) = path
                .strip_prefix(root)
                .or_else(|_| path.strip_prefix(&physical_root))
                && let Some(query) = queries.get(&(relative.to_owned(), specifier.to_owned()))
            {
                current = Some(query);
            }
        }
    }
    if let Some(query) = current {
        record(query, None);
    }
    Ok(found
        .into_iter()
        .filter_map(|(query, target)| target.map(|p| (query.clone(), p)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::resolutions;
    use std::fs;

    #[test]
    #[ignore = "requires TSRS; just replay supplies the pinned executable"]
    fn distinguishes_module_targets_and_omits_external_or_ambiguous_results() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        let package = root.join("node_modules/example");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir(root.join("new")).unwrap();
        let project = Path::new("tsconfig.json");
        let config = r#"{"compilerOptions":{"module":"nodenext","types":[],"lib":["es5"]}}"#;
        fs::write(root.join(project), config).unwrap();
        fs::write(package.join("package.json"),
            r#"{"name":"example","version":"1.0.0","exports":{"import":"./esm.d.mts","require":"./cjs.d.cts"}}"#).unwrap();
        for name in ["esm.d.mts", "cjs.d.cts"] {
            fs::write(package.join(name), "export type X = number;").unwrap();
        }
        fs::write(
            fixture.path().join("outside.d.mts"),
            "export type Z = string;",
        )
        .unwrap();
        fs::write(root.join("first.mts"), "export type {X} from 'example';").unwrap();
        fs::write(root.join("again.mts"), "export type {X} from 'example';").unwrap();
        fs::write(
            root.join("dual.mts"),
            r#"export type A = import("example").X;
               export type B = import("example", { with: { "resolution-mode": "require" } }).X;"#,
        )
        .unwrap();
        fs::write(
            root.join("other.cts"),
            "export type {X} from 'example'; export {n} from './new';",
        )
        .unwrap();
        fs::write(root.join("new/index.ts"), "export const n = 1;").unwrap();
        fs::write(
            root.join("external.mts"),
            "export type {Z} from '../outside.mjs';",
        )
        .unwrap();
        fs::write(root.join("missing.mts"), "export type {Z} from 'missing';").unwrap();
        let query = |importer: &str, module: &str| (PathBuf::from(importer), module.to_owned());
        let queries = BTreeSet::from([
            query("first.mts", "example"),
            query("again.mts", "example"),
            query("dual.mts", "example"),
            query("other.cts", "example"),
            query("other.cts", "./new"),
            query("external.mts", "../outside.mjs"),
            query("missing.mts", "missing"),
        ]);
        let executable =
            PathBuf::from(std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into()));
        let error = read(
            &executable,
            &root,
            Path::new("absent-project.json"),
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(
            error.contains("absent-project.json") && error.contains("TS"),
            "{error}"
        );
        let targets = resolutions(&executable, &root, project, &queries).unwrap();
        assert_eq!(
            targets,
            BTreeMap::from([
                (
                    query("first.mts", "example"),
                    PathBuf::from("node_modules/example/esm.d.mts")
                ),
                (
                    query("again.mts", "example"),
                    PathBuf::from("node_modules/example/esm.d.mts")
                ),
                (
                    query("other.cts", "example"),
                    PathBuf::from("node_modules/example/cjs.d.cts")
                ),
                (query("other.cts", "./new"), PathBuf::from("new/index.ts"))
            ])
        );

        fs::write(root.join("new.ts"), "export const n = 2;").unwrap();
        let targets = resolutions(&executable, &root, project, &queries).unwrap();
        assert_eq!(targets[&query("other.cts", "./new")], Path::new("new.ts"));
        for (option, path) in [
            ("generateTrace", "trace-output"),
            ("generateCpuProfile", "profile.cpuprofile"),
        ] {
            let config =
                serde_json::json!({"compilerOptions":{option: path},"files":["other.cts"]});
            fs::write(root.join(project), config.to_string()).unwrap();
            assert!(resolutions(&executable, &root, project, &queries).is_err());
            assert!(!root.join(path).exists());
        }
    }
}
