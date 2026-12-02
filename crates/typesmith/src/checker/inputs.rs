//! Distinguish project sources from the compiler's own library declarations.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use super::{listing, source_files};

// Ask the selected executable for its actual library location. npm launchers
// and standalone binaries can install these declarations in different places.
fn library_directory(executable: &Path) -> Result<PathBuf, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let project = Path::new("tsconfig.json");
    fs::write(dir.path().join("probe.ts"), "").map_err(|e| e.to_string())?;
    fs::write(dir.path().join(project),
        r#"{"compilerOptions":{"lib":["es5"],"libReplacement":false,"types":[]},"files":["probe.ts"]}"#,
    ).map_err(|e| e.to_string())?;
    source_files(executable, dir.path(), project)?
        .into_iter()
        .find(|file| {
            file.is_absolute() && file.file_name().is_some_and(|name| name == "lib.es5.d.ts")
        })
        .and_then(|file| file.parent().map(Path::to_owned))
        .ok_or_else(|| "TSRS did not identify its built-in ES5 library".into())
}

pub(super) fn external(executable: &Path, root: &Path, project: &Path) -> Result<bool, String> {
    let trace = listing(executable, root, project, true)?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut directories = BTreeSet::new();
    let mut external = false;
    let mut program = None;
    let mut saw_input = false;
    let mut saw_reason = false;
    for line in trace.lines() {
        let entry = root.join(line);
        // Classic tsc uses two spaces, TSRS three. File names can start with either.
        let indented = line.strip_prefix("  ");
        let padded_input = if indented.is_some() && entry.is_file() {
            // A real but unused file can have exactly the spelling of a reason.
            if program.is_none() {
                program = Some(source_files(executable, &root, project)?);
            }
            program
                .as_ref()
                .is_some_and(|files| files.contains(Path::new(line)))
        } else {
            false
        };
        if let Some(indented) = indented
            && !padded_input
        {
            let reason = indented.strip_prefix(' ').unwrap_or(indented);
            if reason.starts_with("File is CommonJS module because ")
                || reason.starts_with("File is ECMAScript module because ")
            {
                continue;
            }
            if external
                && !(reason.starts_with("Library referenced via '")
                    || (reason.starts_with("Library '")
                        && reason.ends_with("specified in compilerOptions"))
                    || reason.starts_with("Default library for target '"))
            {
                return Ok(true);
            }
            saw_reason = true;
        } else {
            if external && !saw_reason {
                return Ok(true);
            }
            let path = entry
                .canonicalize()
                .map_err(|e| format!("resolve TSRS input {line}: {e}"))?;
            if !path.is_file() {
                return Err(format!("expected a file in the TSRS explanation: {line}"));
            }
            saw_input = true;
            saw_reason = false;
            external = !path.starts_with(&root);
            if external {
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    return Ok(true);
                };
                if !name.starts_with("lib.") || !name.ends_with(".d.ts") {
                    return Ok(true);
                }
                directories.insert(
                    path.parent()
                        .expect("physical file has a parent")
                        .to_owned(),
                );
            }
        }
    }
    if !saw_input {
        return Err("TSRS returned an empty program explanation".into());
    }
    if external && !saw_reason || directories.len() > 1 {
        return Ok(true);
    }
    match directories.first() {
        Some(dir) => Ok(*dir != library_directory(executable)?),
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires TSRS; just replay supplies the pinned executable"]
    fn distinguishes_external_imports_from_builtin_libs_and_installed_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        let dependency = root.join("node_modules/prepared");
        fs::create_dir_all(&dependency).unwrap();
        fs::write(dependency.join("index.d.ts"), "export type T = number;").unwrap();
        let config = Path::new("tsconfig.json");
        fs::write(
            root.join(config),
            r#"{"compilerOptions":{"module":"nodenext","types":[],"lib":["es5"]},"files":["entry.ts"]}"#,
        )
        .unwrap();
        let executable =
            PathBuf::from(std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into()));
        let entry = root.join("entry.ts");
        let padded = root.join("   padded.ts");
        fs::write(&padded, "export type P = string;").unwrap();
        fs::write(
            &entry,
            "/// <reference lib=\"dom\" />\nexport type {T} from 'prepared'; export type {P} from './   padded';",
        )
        .unwrap();
        let trace = listing(&executable, &root, config, true).unwrap();
        let library_reason = trace
            .lines()
            .find(|line| line.ends_with("specified in compilerOptions"))
            .unwrap();
        fs::write(root.join(library_reason), "unused").unwrap();
        assert!(!external(&executable, &root, config).unwrap());
        for (name, specifier) in [("local.ts", "../local"), ("lib.es5.d.ts", "../lib.es5")] {
            fs::write(tmp.path().join(name), "export type T = string;").unwrap();
            fs::write(&entry, format!("export type {{T}} from '{specifier}';")).unwrap();
            assert!(external(&executable, &root, config).unwrap());
        }
        #[cfg(unix)]
        {
            fs::write(tmp.path().join("external.d.ts"), "export type T = string;").unwrap();
            fs::remove_file(&padded).unwrap();
            std::os::unix::fs::symlink(tmp.path().join("external.d.ts"), padded).unwrap();
            fs::write(&entry, "export type {T} from './   padded';").unwrap();
            assert!(external(&executable, &root, config).unwrap());
            fs::remove_file(dependency.join("index.d.ts")).unwrap();
            std::os::unix::fs::symlink(
                tmp.path().join("external.d.ts"),
                dependency.join("index.d.ts"),
            )
            .unwrap();
            fs::write(&entry, "export type {T} from 'prepared';").unwrap();
            assert!(external(&executable, &root, config).unwrap());
        }
    }
}
