//! Reuse installed dependencies only with matching installation inputs.
use std::{collections::BTreeSet, fs, path::Path};

use super::snapshot;
use crate::git::Repository;

const INSTALL_KEYS: &[&str] = &[
    "name",
    "version",
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
    "peerDependenciesMeta",
    "overrides",
    "resolutions",
    "pnpm",
    "packageManager",
    "workspaces",
    "engines",
    "os",
    "cpu",
    "libc",
    "scripts",
];

fn inputs(manifest: Option<&str>) -> Result<serde_json::Value, String> {
    let mut selected = serde_json::Map::new();
    if let Some(text) = manifest {
        let json: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        for key in INSTALL_KEYS {
            if let Some(value) = json.get(key) {
                selected.insert((*key).into(), value.clone());
            }
        }
    }
    Ok(selected.into())
}

fn installation_file(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some(
            "package.json"
                | "pnpm-workspace.yaml"
                | "pnpm-lock.yaml"
                | "package-lock.json"
                | "npm-shrinkwrap.json"
                | "yarn.lock"
                | "bun.lock"
                | "bun.lockb"
                | ".npmrc"
                | ".yarnrc.yml"
                | ".pnpmfile.cjs"
                | "pnpmfile.cjs"
                | "pnpmfile.mjs"
        )
    ) || path.extension().is_some_and(|ext| ext == "patch")
}

pub(super) fn prepare(
    checkout: &Repository,
    candidate: &Repository,
) -> Result<Option<String>, String> {
    let roots = snapshot::installations(&checkout.root, &candidate.root)?;
    if roots.is_empty() {
        return Ok(None);
    }
    let changed: BTreeSet<_> = candidate
        .changed_paths(&checkout.head, Some(&candidate.head))?
        .into_iter()
        .chain(checkout.changed_paths(&checkout.head, None)?)
        .filter(|path| installation_file(path))
        .collect();
    for path in changed {
        let target = candidate.source(&candidate.head, &path)?;
        let installed = match fs::read_to_string(checkout.root.join(&path)) {
            Ok(source) => Some(source),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(format!("read {}: {err}", path.display())),
        };
        let same = if path.file_name().is_some_and(|name| name == "package.json") {
            inputs(installed.as_deref())? == inputs(target.as_deref())?
        } else {
            installed == target
        };
        if !same {
            return Ok(Some(format!(
                "{} changes installation inputs; prepare dependencies on the merged checkout and run repair there",
                path.display()
            )));
        }
    }
    for root in roots {
        snapshot::install(&checkout.root, &candidate.root, &root)?;
    }
    Ok(None)
}
