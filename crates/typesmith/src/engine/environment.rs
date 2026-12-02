//! Reuse installed dependencies only with matching installation inputs.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use super::snapshot;
use crate::{checker, git::Repository};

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
                    if target.is_dir()
                        && let Ok(member) = target.strip_prefix(checkout)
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
    checkout: &Repository,
    candidate: &Repository,
    manifests: &BTreeSet<PathBuf>,
    changed: &BTreeSet<PathBuf>,
) -> Result<Option<String>, String> {
    // Git stores a symlink as link text. npm reads its target, but resolves
    // relative file: specs at the directory containing the logical manifest.
    let mut targets = Vec::new();
    for manifest in manifests {
        let file = candidate.root.join(manifest);
        match fs::symlink_metadata(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("inspect {}: {e}", manifest.display())),
            Ok(_) => {}
        }
        let target = match file.canonicalize() {
            Ok(target) if target.starts_with(&candidate.root) => target,
            Ok(_) => {
                return Ok(Some(format!(
                    "{} points outside the candidate",
                    manifest.display()
                )));
            }
            Err(e) => {
                return Ok(Some(format!(
                    "cannot verify {} in the candidate: {e}",
                    manifest.display()
                )));
            }
        };
        targets.push((
            manifest,
            target
                .strip_prefix(&candidate.root)
                .expect("in-tree manifest")
                .to_owned(),
        ));
    }
    let contents = candidate.sources(
        &candidate.head,
        &targets
            .iter()
            .map(|(_, target)| target.as_path())
            .collect::<Vec<_>>(),
    )?;
    for (manifest, target) in targets {
        let Some(content) = contents.get(&target) else {
            return Ok(Some(format!(
                "{} does not resolve to a tracked manifest",
                manifest.display()
            )));
        };
        let json: serde_json::Value = serde_json::from_str(content)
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
                let relative = manifest
                    .parent()
                    .expect("manifest has a parent")
                    .join(local);
                let resolve = |root: &Path| match root.join(&relative).canonicalize() {
                    Ok(physical) => Ok(physical.strip_prefix(root).ok().map(Path::to_owned)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(format!(
                        "resolve dependency {}: {error}",
                        relative.display()
                    )),
                };
                if let Some(old) = resolve(&checkout.root)?
                    && resolve(&candidate.root)?.as_ref() == Some(&old)
                    && !checkout.has_untracked_contents(&old)?
                    && !changed
                        .iter()
                        .any(|file| file.starts_with(&old) || relative.starts_with(file))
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
    let mut policies: BTreeSet<_> = changed
        .iter()
        .filter(|p| installation_file(p))
        .cloned()
        .collect();
    let manifests = installed_manifests(&checkout.root, &roots)?;
    // Git diffs omit untracked and ignored installation settings such as .npmrc.
    let directories: BTreeSet<_> = manifests
        .iter()
        .filter_map(|path| path.parent())
        .flat_map(|dir| dir.ancestors())
        .collect();
    for directory in directories {
        for entry in fs::read_dir(checkout.root.join(directory)).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = directory.join(entry.file_name());
            if installation_file(&path) {
                match fs::metadata(entry.path()) {
                    Ok(metadata) if metadata.is_file() => {
                        policies.insert(path);
                    }
                    Ok(_) => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) => {}
                    Err(e) => return Err(format!("inspect {}: {e}", path.display())),
                }
            }
        }
    }
    for path in &policies {
        let read = |root: &Path| match fs::read(root.join(path)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("read {}: {err}", path.display())),
        };
        let target = read(&candidate.root)?;
        let installed = read(&checkout.root)?;
        let same = if installed == target {
            true
        } else if path.file_name().is_some_and(|name| name == "package.json") {
            inputs(installed.as_deref())? == inputs(target.as_deref())?
        } else {
            false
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
    if let Some(reason) = changed_local_package(checkout, candidate, &manifests, &changed)? {
        return Ok(Some(reason));
    }
    for root in roots {
        snapshot::install(&checkout.root, &candidate.root, &root)?;
    }
    Ok(None)
}

/// Verify the config for a historical or speculative checkout before using its
/// compiler results. A package config in the prepared installation remains valid.
pub(super) fn isolated_config(
    executable: &Path,
    root: &Path,
    project: &Path,
    live_checkout: &Path,
) -> Result<Option<String>, String> {
    let Some(inputs) = checker::config_inputs(executable, root, project)? else {
        return Ok(Some("cannot verify isolated configuration: this checker does not expose its config reads for this inheritance chain".into()));
    };
    for input in inputs {
        if input.starts_with(live_checkout)
            || input
                .canonicalize()
                .is_ok_and(|file| file.starts_with(live_checkout))
        {
            return Ok(Some(format!(
                "isolated configuration reads {} from the live checkout",
                input.display()
            )));
        }
    }
    Ok(None)
}

pub(super) fn prepare_history(
    source: &Repository,
    historical: &Repository,
    project: &Path,
    executable: &Path,
) -> Result<Option<String>, String> {
    if let Some(reason) = prepare(source, historical)? {
        return Ok(Some(reason));
    }
    if !historical.root.join(project).is_file() {
        return Ok(Some(
            "the selected project is absent from the historical checkout".into(),
        ));
    }
    isolated_config(executable, &historical.root, project, source.live_root())
}

/// Check both compiled sources and the inputs used by the compiler to expand the
/// project.
pub(super) fn untracked_input(
    executable: &Path,
    root: &Path,
    project: &Path,
    origin: &Path,
    untracked: &BTreeSet<PathBuf>,
) -> Result<Option<String>, String> {
    if untracked.is_empty() {
        return Ok(None);
    }
    let reason = |path: &Path| {
        Some(format!(
            "the selected project uses an untracked input: {}",
            path.display()
        ))
    };
    if let Some(path) = project.ancestors().find(|path| untracked.contains(*path)) {
        return Ok(reason(path));
    }
    let files = checker::source_files(executable, root, project)?;
    for file in &files {
        if let Some(path) = file.ancestors().find(|path| untracked.contains(*path)) {
            return Ok(reason(path));
        }
    }
    if let Some(manifest) = untracked.iter().find(|path| {
        path.file_name().is_some_and(|name| name == "package.json")
            && path
                .parent()
                .is_some_and(|dir| files.iter().any(|file| file.starts_with(dir)))
    }) {
        return Ok(reason(manifest));
    }

    let Some(inputs) = checker::config_inputs(executable, origin, project)? else {
        return Ok(Some("cannot verify untracked configuration inputs: this checker does not expose its config reads for this inheritance chain".into()));
    };
    for file in inputs {
        for path in std::iter::once(file.clone()).chain(file.canonicalize().ok()) {
            if let Ok(relative) = path.strip_prefix(origin)
                && let Some(input) = relative.ancestors().find(|part| untracked.contains(*part))
            {
                return Ok(reason(input));
            }
        }
    }
    Ok(None)
}
