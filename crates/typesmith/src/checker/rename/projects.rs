//! Establish whether another project in the enclosing reference graph compiles an edit target.
use super::super::{command, output, project::config_path, source_files};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    references: Vec<Reference>,
}

#[derive(Deserialize)]
struct Reference {
    path: PathBuf,
}

pub(super) fn exclusive(
    executable: &Path,
    root: &Path,
    selected: &Path,
    targets: &BTreeSet<PathBuf>,
) -> Result<bool, String> {
    let mut pending = vec![selected.to_owned()];
    for target in targets {
        for directory in root.join(target).ancestors().skip(1) {
            for name in ["tsconfig.json", "jsconfig.json"] {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    pending.push(candidate);
                }
            }
            if directory == root {
                break;
            }
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(candidate) = pending.pop() {
        let Ok(candidate) = candidate.canonicalize() else {
            return Ok(false);
        };
        if !candidate.starts_with(root) {
            return Ok(false);
        }
        if !seen.insert(candidate.clone()) {
            continue;
        }
        let expanded = output(
            command(executable, root, &candidate).arg("--showConfig"),
            &candidate,
        )?;
        if !expanded.status.success() || !expanded.stderr.is_empty() {
            return Ok(false);
        }
        let config: Config = serde_json::from_slice(&expanded.stdout)
            .map_err(|e| format!("invalid TSRS configuration: {e}"))?;
        for reference in config.references {
            let directory = candidate.parent().ok_or("configuration has no directory")?;
            pending.push(config_path(directory, &reference.path));
        }
        if candidate != selected
            && !config.files.is_empty()
            && !targets.is_disjoint(&source_files(executable, root, &candidate)?)
        {
            return Ok(false);
        }
    }
    Ok(true)
}
