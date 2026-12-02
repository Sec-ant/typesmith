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
            if installation_file(&path)
                && fs::metadata(entry.path())
                    .map_err(|e| format!("inspect {}: {e}", path.display()))?
                    .is_file()
            {
                policies.insert(path);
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
    if local_inheritance(root, project)? {
        return Ok(None);
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let Some(inputs) = checker::config_inputs(executable, &root, project)? else {
        return Ok(Some("cannot verify isolated configuration: this checker does not expose its config reads and the extends chain is not entirely relative to the isolated checkout".into()));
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
/// project. An edits mirror can be consumed after all other checker runs finish.
pub(super) fn untracked_input(
    executable: &Path,
    root: &Path,
    project: &Path,
    origin: &Path,
    untracked: &BTreeSet<PathBuf>,
    mirror: Option<&tempfile::TempDir>,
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

    // A JSON/JSONC key can use a Unicode escape. If its spelling could be
    // escaped (or the config is UTF-16), defer to the compiler as well.
    let bytes =
        fs::read(root.join(project)).map_err(|e| format!("read {}: {e}", project.display()))?;
    if std::str::from_utf8(&bytes)
        .is_ok_and(|text| !text.contains("extends") && !text.contains('\\') && !text.contains('\0'))
    {
        return Ok(None);
    }
    if let Some(inputs) = checker::config_inputs(executable, origin, project)? {
        for file in inputs {
            for path in std::iter::once(file.clone()).chain(file.canonicalize().ok()) {
                if let Ok(relative) = path.strip_prefix(origin)
                    && let Some(input) = relative.ancestors().find(|part| untracked.contains(*part))
                {
                    return Ok(reason(input));
                }
            }
        }
        return Ok(None);
    }
    let owned;
    let mirror = match mirror {
        Some(mirror) => mirror,
        None => {
            owned = snapshot::copy_tree(root)?;
            &owned
        }
    };
    if !local_inheritance(mirror.path(), project)? {
        return Ok(Some("cannot verify untracked configuration inputs: this checker does not expose its config reads and the extends chain is not entirely relative to the mirror".into()));
    }
    let before: serde_json::Value = checker::configuration(executable, mirror.path(), project)?;
    snapshot::omit_untracked(mirror, untracked)?;
    Ok(
        checker::configuration_change(executable, mirror.path(), project, &before)?.map(|error| {
            format!("the selected project's configuration requires an untracked input: {error}")
        }),
    )
}

// The CLI-only fallback can prove a relative config chain within the disposable
// tree. An absolute or package reference could continue to read the live checkout.
fn local_inheritance(root: &Path, project: &Path) -> Result<bool, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut pending = vec![root.join(project)];
    let mut seen = BTreeSet::new();
    while let Some(path) = pending.pop() {
        // TypeScript resolves the next extends from the link's logical name.
        // Let the compiler report its actual reads when any path component is linked.
        for part in path.ancestors().take_while(|part| *part != root) {
            if fs::symlink_metadata(part)
                .map_err(|e| e.to_string())?
                .is_symlink()
            {
                return Ok(false);
            }
        }
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(&root) {
            return Ok(false);
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Ok(false);
        };
        let Ok(config) = json5::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
        else {
            return Ok(false);
        };
        let Some(extends) = config.get("extends") else {
            continue;
        };
        for item in extends
            .as_array()
            .map_or(std::slice::from_ref(extends), Vec::as_slice)
        {
            let Some(relative) = item.as_str() else {
                return Ok(false);
            };
            if !matches!(
                Path::new(relative).components().next(),
                Some(std::path::Component::CurDir | std::path::Component::ParentDir)
            ) {
                return Ok(false);
            }
            let base = path.parent().expect("config file has a directory");
            let exact = base.join(relative);
            let json = base.join(format!("{relative}.json"));
            let matches: Vec<_> = [exact, json]
                .into_iter()
                .filter(|path| path.is_file())
                .collect();
            if matches.len() != 1 {
                return Ok(false);
            }
            pending.extend(matches);
        }
    }
    Ok(true)
}
