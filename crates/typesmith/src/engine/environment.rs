//! Reuse installed dependencies only with matching installation inputs.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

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

fn inputs(manifest: Option<&[u8]>) -> Result<serde_json::Value, String> {
    let mut selected = serde_json::Map::new();
    if let Some(bytes) = manifest {
        let json: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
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
                | "bunfig.toml"
                | ".npmrc"
                | ".yarnrc.yml"
                | ".pnpmfile.cjs"
                | "pnpmfile.cjs"
                | "pnpmfile.mjs"
        )
    ) || path.extension().is_some_and(|ext| ext == "patch")
}

fn installed_manifests(
    checkout: &Path,
    installations: &[PathBuf],
) -> Result<BTreeSet<PathBuf>, String> {
    let mut manifests = BTreeSet::new();
    for modules in installations {
        manifests.insert(
            modules
                .parent()
                .expect("node_modules directory")
                .join("package.json"),
        );
        let mut groups = vec![checkout.join(modules)];
        while let Some(group) = groups.pop() {
            let entries =
                fs::read_dir(&group).map_err(|e| format!("inspect {}: {e}", group.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let kind = entry.file_type().map_err(|e| e.to_string())?;
                let path = entry.path();
                if group.ends_with("node_modules")
                    && kind.is_dir()
                    && entry.file_name().to_string_lossy().starts_with('@')
                {
                    groups.push(path);
                } else if kind.is_symlink() {
                    let target = match path.canonicalize() {
                        Ok(target) => target,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => {
                            return Err(format!(
                                "resolve installed package {}: {err}",
                                path.display()
                            ));
                        }
                    };
                    if let Ok(member) = target.strip_prefix(checkout)
                        && !member.components().any(|c| c.as_os_str() == "node_modules")
                    {
                        manifests.insert(member.join("package.json"));
                    }
                }
            }
        }
    }
    Ok(manifests)
}

// A file: dependency can be an unpacked directory or an archive. Its manifest
// specifier can stay identical while a merge changes the installed bytes.
fn changed_local_package(
    candidate: &Repository,
    manifests: &BTreeSet<PathBuf>,
    changed: &BTreeSet<PathBuf>,
) -> Result<Option<String>, String> {
    if changed.is_empty() {
        return Ok(None);
    }
    for (manifest, content) in candidate.sources(
        &candidate.head,
        &manifests.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
    )? {
        let json: serde_json::Value = serde_json::from_str(&content)
            .map_err(|e| format!("read {}: {e}", manifest.display()))?;
        for section in [
            "dependencies",
            "devDependencies",
            "optionalDependencies",
            "peerDependencies",
        ] {
            let Some(dependencies) = json[section].as_object() else {
                continue;
            };
            for spec in dependencies.values().filter_map(serde_json::Value::as_str) {
                let Some(local) = spec.strip_prefix("file:").or_else(|| {
                    (spec.starts_with("./")
                        || spec.starts_with("../")
                        || Path::new(spec).is_absolute())
                    .then_some(spec)
                }) else {
                    continue;
                };
                let path = candidate
                    .root
                    .join(&manifest)
                    .parent()
                    .expect("manifest has a parent")
                    .join(local);
                let Ok(physical) = path.canonicalize() else {
                    return Ok(Some(format!(
                        "{} references a local dependency missing from the candidate: {spec}",
                        manifest.display()
                    )));
                };
                if let Ok(path) = physical.strip_prefix(&candidate.root)
                    && !changed.iter().any(|file| file.starts_with(path))
                {
                    continue;
                }
                return Ok(Some(format!(
                    "{} uses local dependency {spec} whose installed contents cannot be reused",
                    manifest.display()
                )));
            }
        }
    }
    Ok(None)
}

pub(super) fn prepare(
    checkout: &Repository,
    candidate: &Repository,
) -> Result<Option<String>, String> {
    let roots = snapshot::installations(&checkout.root, &candidate.root)?;
    let changed: BTreeSet<_> = candidate
        .changed_paths(&checkout.head, Some(&candidate.head))?
        .into_iter()
        .chain(checkout.changed_paths(&checkout.head, None)?)
        .collect();
    for path in changed.iter().filter(|path| installation_file(path)) {
        let read = |root: &Path| match fs::read(root.join(path)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("read {}: {err}", path.display())),
        };
        let target = read(&candidate.root)?;
        let installed = read(&checkout.root)?;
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
    if roots.is_empty() {
        return Ok(None);
    }
    let manifests = installed_manifests(&checkout.root, &roots)?;
    if let Some(reason) = changed_local_package(candidate, &manifests, &changed)? {
        return Ok(Some(reason));
    }
    for root in roots {
        snapshot::install(&checkout.root, &candidate.root, &root)?;
    }
    Ok(None)
}
