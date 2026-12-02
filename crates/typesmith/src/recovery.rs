//! Attribute a broken import to one parent and a matching migration to the other.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::{
    git::Repository,
    rewrite::{Import, imports},
};

pub(super) struct History<'a> {
    repo: &'a Repository,
    base: String,
    parents: [String; 2],
    parsed: BTreeMap<(String, PathBuf), Vec<Import>>,
    changes: BTreeMap<(usize, PathBuf, String), Vec<PathBuf>>,
}

impl<'a> History<'a> {
    pub(super) fn new(repo: &'a Repository, base: String, parents: [String; 2]) -> Self {
        Self {
            repo,
            base,
            parents,
            parsed: BTreeMap::new(),
            changes: BTreeMap::new(),
        }
    }

    fn read(&mut self, revision: &str, path: &Path) -> Result<Vec<Import>, String> {
        let entry = self.parsed.entry((revision.into(), path.into()));
        use std::collections::btree_map::Entry;
        Ok(match entry {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(
                self.repo
                    .source(revision, path)?
                    .map(|text| imports(path, &text))
                    .unwrap_or_default(),
            ),
        }
        .clone())
    }

    pub(super) fn destination(
        &mut self,
        path: &Path,
        broken: &Import,
    ) -> Result<Option<String>, String> {
        let base = self.base.clone();
        if self.read(&base, path)?.iter().any(|i| i.matches(broken)) {
            return Ok(None);
        }
        let parents = self.parents.clone();
        let introduced = [
            self.read(&parents[0], path)?
                .iter()
                .any(|i| i.matches(broken)),
            self.read(&parents[1], path)?
                .iter()
                .any(|i| i.matches(broken)),
        ];
        let migrating = match introduced {
            [true, false] => 1,
            [false, true] => 0,
            _ => return Ok(None),
        };
        let directory = path.parent().expect("relative source file");
        let package = package_root(&self.repo.root, directory);
        let scope = if relative(&broken.module) {
            directory
        } else {
            &package
        };
        let key = (migrating, scope.to_owned(), broken.module.clone());
        let paths = if let Some(paths) = self.changes.get(&key) {
            paths.clone()
        } else {
            let paths = self
                .repo
                .witnesses(&base, &parents[migrating], scope, &broken.module)?;
            self.changes.insert(key, paths.clone());
            paths
        };
        let mut destinations = BTreeSet::new();
        for witness in paths {
            let Some(dir) = witness.parent() else {
                continue;
            };
            if (relative(&broken.module) && dir != directory)
                || package_root(&self.repo.root, dir) != package
                || !matches!(
                    witness.extension().and_then(|e| e.to_str()),
                    Some("ts" | "tsx" | "mts" | "cts")
                )
            {
                continue;
            }
            let before = self.read(&base, &witness)?;
            let after = self.read(&parents[migrating], &witness)?;
            let merged = self.read(&self.repo.head, &witness)?;
            for old in before
                .iter()
                .filter(|i| i.module == broken.module && i.supplies(broken))
            {
                if after.iter().chain(&merged).any(|i| i.matches(old)) {
                    continue;
                }
                for new in after
                    .iter()
                    .filter(|i| i.module != old.module && i.same_bindings(old))
                {
                    if relative(&new.module) && dir != directory {
                        continue;
                    }
                    if !before.iter().any(|i| i.matches(new))
                        && merged.iter().any(|i| i.matches(new))
                    {
                        destinations.insert(new.module.clone());
                    }
                }
            }
            if destinations.len() > 1 {
                return Ok(None);
            }
        }
        Ok(destinations.pop_first())
    }
}

fn relative(module: &str) -> bool {
    module.starts_with('.')
}

fn package_root(root: &Path, directory: &Path) -> PathBuf {
    directory
        .ancestors()
        .find(|p| root.join(p).join("package.json").is_file())
        .unwrap_or(Path::new(""))
        .to_owned()
}
