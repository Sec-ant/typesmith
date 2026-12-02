//! Check whether a donor migration was recorded under compatible module resolution rules.
use std::path::{Path, PathBuf};

use crate::git::Repository;
use serde_json::Value;

pub(super) struct PolicyChanges {
    compiler_changed: bool,
    packages: Vec<(PathBuf, Value, Value)>,
}

pub(super) fn package_name(specifier: &str) -> &str {
    let mut boundaries = specifier.match_indices('/');
    if specifier.starts_with('@') {
        boundaries.next();
    }
    &specifier[..boundaries.next().map_or(specifier.len(), |(i, _)| i)]
}

fn has_policy(value: &Value) -> bool {
    ["extends", "compilerOptions", "references"]
        .iter()
        .any(|key| value.get(key).is_some())
}

impl PolicyChanges {
    pub(super) fn read(repo: &Repository, donor: &str, project: &Path) -> Result<Self, String> {
        let tracked_config =
            repo.source(donor, project)?.is_some() && repo.source(&repo.head, project)?.is_some();
        let paths = repo.changed_paths(donor, Some(&repo.head))?;
        let json: Vec<_> = paths
            .iter()
            .filter(|p| {
                p.as_path() == project
                    || matches!(
                        p.extension().and_then(|s| s.to_str()),
                        Some("json" | "jsonc")
                    )
            })
            .map(PathBuf::as_path)
            .collect();
        let before = repo.sources(donor, &json)?;
        let after = repo.sources(&repo.head, &json)?;
        let mut policy = Self {
            compiler_changed: !tracked_config,
            packages: Vec::new(),
        };
        for path in json {
            let parse = |text: Option<&String>| -> Option<Value> {
                match text {
                    None => Some(Value::Null),
                    Some(text) => json5::from_str(text).ok(),
                }
            };
            let (Some(old), Some(new)) = (parse(before.get(path)), parse(after.get(path))) else {
                policy.compiler_changed = true;
                continue;
            };
            if old == new {
                continue;
            }
            if path.file_name().is_some_and(|name| name == "package.json") {
                policy.packages.push((path.to_owned(), old, new));
            } else if path == project || has_policy(&old) || has_policy(&new) {
                policy.compiler_changed = true;
            }
        }
        Ok(policy)
    }

    pub(super) fn compatible(&self, directory: &Path, old_module: &str, new_module: &str) -> bool {
        if self.compiler_changed {
            return false;
        }
        let names = [package_name(old_module), package_name(new_module)];
        !self.packages.iter().any(|(path, old, new)| {
            let consumer = path.parent().is_some_and(|dir| directory.starts_with(dir));
            let provider = [old, new].iter().any(|manifest| {
                manifest
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|s| names.contains(&s))
            });
            let fields = [
                "name",
                "type",
                "exports",
                "imports",
                "main",
                "types",
                "typings",
                "typesVersions",
            ];
            ((consumer || provider) && fields.iter().any(|key| old.get(key) != new.get(key)))
                || (consumer
                    && [
                        "dependencies",
                        "devDependencies",
                        "optionalDependencies",
                        "peerDependencies",
                    ]
                    .iter()
                    .any(|section| {
                        names.iter().any(|name| {
                            old.get(section).and_then(|d| d.get(name))
                                != new.get(section).and_then(|d| d.get(name))
                        })
                    }))
        })
    }
}
