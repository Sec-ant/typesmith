//! Attribute a broken import to one parent and a matching migration to the other.
mod policy;
mod runtime;

use policy::PolicyChanges;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::{
    git::Repository,
    rewrite::{Import, imports},
};

/// Historical import evidence whose module targets still need a compiler resolution check.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Migration {
    pub(super) declaration_type_only: bool,
    pub(super) donor: String,
    pub(super) values: BTreeSet<String>,
    pub(super) consumer: PathBuf,
    pub(super) module: String,
    pub(super) witnesses: BTreeSet<PathBuf>,
}

pub(super) struct History<'a> {
    repo: &'a Repository,
    base: String,
    policies: [Option<PolicyChanges>; 2],
    project: PathBuf,
    roots: &'a BTreeSet<PathBuf>,
    parents: [String; 2],
    parsed: BTreeMap<String, BTreeMap<PathBuf, Vec<Import>>>,
    changes: BTreeMap<(usize, PathBuf), Vec<PathBuf>>,
}

impl<'a> History<'a> {
    pub(super) fn new(
        repo: &'a Repository,
        base: String,
        parents: [String; 2],
        project: &Path,
        roots: &'a BTreeSet<PathBuf>,
    ) -> Self {
        Self {
            repo,
            base,
            parents,
            policies: [None, None],
            project: project.to_owned(),
            roots,
            parsed: BTreeMap::new(),
            changes: BTreeMap::new(),
        }
    }

    fn prefetch(&mut self, revision: &str, paths: &[&Path]) -> Result<(), String> {
        let cache = self.parsed.entry(revision.to_owned()).or_default();
        let missing: Vec<_> = paths
            .iter()
            .copied()
            .filter(|path| !cache.contains_key(*path))
            .collect();
        let mut sources = self.repo.sources(revision, &missing)?;
        for path in missing {
            let parsed = sources
                .remove(path)
                .map(|text| imports(path, &text))
                .unwrap_or_default();
            cache.insert(path.to_owned(), parsed);
        }
        Ok(())
    }

    pub(super) fn destination(
        &mut self,
        path: &Path,
        broken: &Import,
        verbatim: bool,
    ) -> Result<Option<Migration>, String> {
        let base = self.base.clone();
        let parents = self.parents.clone();
        for revision in [&base, &parents[0], &parents[1]] {
            self.prefetch(revision, &[path])?;
        }
        let contains = |rev: &str| {
            self.parsed[rev][path]
                .iter()
                .any(|item| item.matches(broken, verbatim))
        };
        if contains(&base) {
            return Ok(None);
        }
        let introduced = [contains(&parents[0]), contains(&parents[1])];
        let migrating = match introduced {
            [true, false] => 1,
            [false, true] => 0,
            _ => return Ok(None),
        };
        let directory = path.parent().expect("relative source file");
        let context = ResolutionScope::new(&self.repo.root, directory);
        let mode = module_mode(path);
        if self.policies[migrating].is_none() {
            self.policies[migrating] = Some(PolicyChanges::read(
                self.repo,
                &parents[migrating],
                &self.project,
            )?);
        }
        let scope = if relative(&broken.module) {
            directory
        } else {
            context.package.as_path()
        };
        let key = (migrating, scope.to_owned());
        let paths = if let Some(paths) = self.changes.get(&key) {
            paths.clone()
        } else {
            let paths = self
                .repo
                .modified_files(&base, &parents[migrating], scope)?;
            self.changes.insert(key, paths.clone());
            paths
        };
        let eligible: Vec<_> = paths
            .iter()
            .map(PathBuf::as_path)
            .filter(|witness| {
                let Some(dir) = witness.parent() else {
                    return false;
                };
                self.roots.contains(*witness)
                    && module_mode(witness) == mode
                    && matches!(
                        witness.extension().and_then(|e| e.to_str()),
                        Some("ts" | "tsx" | "mts" | "cts")
                    )
                    && if relative(&broken.module) {
                        dir == directory
                    } else {
                        ResolutionScope::new(&self.repo.root, dir) == context
                    }
            })
            .collect();
        self.prefetch(&base, &eligible)?;
        let eligible: Vec<_> = eligible
            .into_iter()
            .filter(|path| {
                self.parsed[&base][*path]
                    .iter()
                    .any(|old| old.module == broken.module && old.supplies(broken, verbatim))
            })
            .collect();
        let head = self.repo.head.clone();
        for revision in [&parents[migrating], &head] {
            self.prefetch(revision, &eligible)?;
        }
        let mut destinations = BTreeMap::<String, BTreeSet<PathBuf>>::new();
        for witness in eligible {
            let dir = witness.parent().expect("eligible witness has a parent");
            let before = &self.parsed[&base][witness];
            let after = &self.parsed[&parents[migrating]][witness];
            let merged = &self.parsed[&head][witness];
            for old in before
                .iter()
                .filter(|i| i.module == broken.module && i.supplies(broken, verbatim))
            {
                if after.iter().chain(merged).any(|i| i.matches(old, verbatim)) {
                    continue;
                }
                for new in after
                    .iter()
                    .filter(|i| i.module != old.module && i.same_bindings(old, verbatim))
                {
                    if relative(&new.module) && dir != directory {
                        continue;
                    }
                    if !self.policies[migrating]
                        .as_ref()
                        .expect("read donor policy")
                        .compatible(dir, &broken.module, &new.module)
                    {
                        // A historical peer moved into another package or module mode.
                        // Its surviving import text no longer establishes the provider.
                        return Ok(None);
                    }
                    if !before.iter().any(|i| i.matches(new, verbatim))
                        && merged.iter().any(|i| i.matches(new, verbatim))
                    {
                        destinations
                            .entry(new.module.clone())
                            .or_default()
                            .insert(witness.to_owned());
                    }
                }
            }
            if destinations.len() > 1 {
                return Ok(None);
            }
        }
        Ok(destinations
            .pop_first()
            .filter(|(destination, _)| {
                self.policies[migrating]
                    .as_ref()
                    .expect("read donor policy")
                    .compatible(directory, &broken.module, destination)
            })
            .map(|(module, witnesses)| Migration {
                declaration_type_only: broken.declaration_type_only,
                donor: parents[migrating].clone(),
                values: broken.value_names(),
                consumer: path.to_owned(),
                module,
                witnesses,
            }))
    }
}

/// Compare two users of the same module spelling under the project's resolution rules.
pub(super) fn same_import_scope(root: &Path, consumer: &Path, peer: &Path, module: &str) -> bool {
    let (Some(a), Some(b)) = (consumer.parent(), peer.parent()) else {
        return false;
    };
    module_mode(consumer) == module_mode(peer)
        && (a == b
            || (!relative(module)
                && ResolutionScope::new(root, a) == ResolutionScope::new(root, b)))
}

/// Compare the package boundary and module mode of a physical provider across two trees.
pub(super) fn same_provider_scope(first: &Path, second: &Path, provider: &Path) -> bool {
    let scope = |root: &Path| {
        for dir in provider.parent()?.ancestors() {
            let manifest = root.join(dir).join("package.json");
            match std::fs::read(&manifest) {
                Ok(bytes) => {
                    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
                    let mode = value
                        .get("type")
                        .map(|value| value.as_str())
                        .unwrap_or(Some(""))?;
                    return Some((Some(dir), mode.to_owned()));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        Some((None, String::new()))
    };
    scope(first).is_some_and(|before| Some(before) == scope(second))
}

/// Check that the caller selects the same executable source as the type checker.
pub(super) fn runtime_provider(
    root: &Path,
    importer: &Path,
    module: &str,
    provider: &Path,
) -> bool {
    runtime::matches(root, importer, module, provider)
}

/// Retain history queries whose package and compiler resolution policies survived the merge.
pub(super) fn stable_imports(
    repo: &Repository,
    revision: &str,
    project: &Path,
    imports: &mut BTreeSet<(PathBuf, String)>,
) -> Result<(), String> {
    let policy = PolicyChanges::read(repo, revision, project)?;
    imports.retain(|(path, module)| {
        path.parent()
            .is_some_and(|dir| policy.compatible(dir, module, module))
    });
    Ok(())
}

// An explicit ESM or CommonJS extension fixes the resolution mode. Ordinary
// .ts and .tsx imports share the surrounding package context checked below.
fn module_mode(path: &Path) -> Option<&str> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| matches!(*ext, "mts" | "cts"))
}

fn relative(module: &str) -> bool {
    module.starts_with('.')
}

#[derive(PartialEq, Eq)]
struct ResolutionScope {
    package: PathBuf,
    config: Option<PathBuf>,
    dependency_dirs: Vec<PathBuf>,
}

impl ResolutionScope {
    fn new(root: &Path, directory: &Path) -> Self {
        let nearest_file = |name: &str| {
            directory
                .ancestors()
                .find(|p| root.join(p).join(name).is_file())
                .map(Path::to_owned)
        };
        Self {
            package: nearest_file("package.json").unwrap_or_default(),
            config: nearest_file("tsconfig.json"),
            dependency_dirs: directory
                .ancestors()
                .filter(|p| root.join(p).join("node_modules").is_dir())
                .map(Path::to_owned)
                .collect(),
        }
    }
}
