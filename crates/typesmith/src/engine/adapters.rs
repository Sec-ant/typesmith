//! Recover a caller adaptation from the provider's old behavior and a surviving peer call.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::{
    checker,
    git::{Repository, safe_relative},
    model::Diagnostic,
    recovery,
    rewrite::{self, ArgumentWrapper, ImportedCall},
};

use super::{
    environment,
    patch::{Changes, Replacements, read_source},
    providers::CallBinding,
    scratch,
};

type Import = (PathBuf, String);

struct Source {
    text: String,
    calls: Vec<ImportedCall>,
}

impl Source {
    fn new(path: &Path, text: String) -> Self {
        Self {
            calls: rewrite::imported_calls(path, &text),
            text,
        }
    }

    fn contains(&self, observed: &ImportedCall, text: &str) -> bool {
        self.calls.iter().any(|call| {
            call.module == observed.module
                && call.imported == observed.imported
                && call.local == observed.local
                && self.text[call.span.clone()].replace("\r\n", "\n") == text.replace("\r\n", "\n")
        })
    }
}

struct Revision {
    files: BTreeMap<PathBuf, Source>,
    targets: BTreeMap<Import, PathBuf>,
    extra_providers: BTreeMap<PathBuf, String>,
}

impl Revision {
    fn load(
        repo: &Repository,
        rev: &str,
        paths: &[&Path],
        exports: &BTreeSet<&str>,
        project: &Path,
        exe: &Path,
    ) -> Result<Option<Self>, String> {
        let files: BTreeMap<_, _> = repo
            .sources(rev, paths)?
            .into_iter()
            .filter(|(_, text)| {
                text.contains(r"\u") || exports.iter().any(|name| text.contains(name))
            })
            .map(|(path, text)| {
                let file = Source::new(&path, text);
                (path, file)
            })
            .collect();
        let mut queries = files
            .iter()
            .flat_map(|(path, file)| {
                file.calls
                    .iter()
                    .filter(|call| exports.contains(call.imported.as_str()))
                    .map(|call| (path.clone(), call.module.clone()))
            })
            .collect::<BTreeSet<_>>();
        if rev != repo.head && !queries.is_empty() {
            recovery::stable_imports(repo, rev, project, &mut queries)?;
        }
        let resolve = |root: &Path| -> Result<BTreeMap<Import, PathBuf>, String> {
            let mut targets = checker::resolutions(exe, root, project, &queries)?;
            targets.retain(|(importer, module), target| {
                recovery::runtime_provider(root, importer, module, target)
                    && (root == repo.root
                        || recovery::same_provider_scope(root, &repo.root, target))
            });
            Ok(targets)
        };
        let targets = if queries.is_empty() {
            BTreeMap::new()
        } else if rev == repo.head {
            resolve(&repo.root)?
        } else {
            let copy = scratch(&repo.root)?;
            repo.checkout_revision(rev, copy.path())?;
            let historical = Repository::open(copy.path(), rev)?;
            if !historical.root.join(project).is_file()
                || environment::prepare(repo, &historical)?.is_some()
            {
                return Ok(None);
            }
            resolve(&historical.root)?
        };
        let missing: BTreeSet<_> = targets
            .values()
            .filter(|path| !files.contains_key(*path))
            .map(PathBuf::as_path)
            .collect();
        let extra_providers = repo.sources(rev, &missing.into_iter().collect::<Vec<_>>())?;
        Ok(Some(Self {
            files,
            targets,
            extra_providers,
        }))
    }

    fn source(&self, path: &Path) -> Option<&str> {
        self.files
            .get(path)
            .map(|file| file.text.as_str())
            .or_else(|| self.extra_providers.get(path).map(String::as_str))
    }

    fn contains(&self, path: &Path, call: &ImportedCall, text: &str) -> bool {
        self.files
            .get(path)
            .is_some_and(|file| file.contains(call, text))
    }

    fn matching_sites(
        &self,
        path: &Path,
        observed: &ImportedCall,
        source: &Source,
    ) -> Option<BTreeMap<String, usize>> {
        let mut sites = BTreeMap::new();
        if let Some(file) = self.files.get(path) {
            for call in &file.calls {
                if call.same_invocation(&file.text, observed, &source.text, path)? {
                    let statement = file.text[call.statement.clone()].replace("\r\n", "\n");
                    *sites.entry(statement).or_default() += 1;
                }
            }
        }
        Some(sites)
    }

    fn introduces(
        &self,
        base: &Self,
        path: &Path,
        call: &ImportedCall,
        source: &Source,
    ) -> Option<bool> {
        let before = base.matching_sites(path, call, source)?;
        if before.is_empty() {
            return Some(true);
        }
        // An equivalent old invocation can coexist elsewhere (as in Tovu).
        // Account for each old occurrence in a surviving statement before
        // attributing the diagnostic's distinct statement to this parent.
        let enclosing = source.text[call.statement.clone()].replace("\r\n", "\n");
        let after = self.matching_sites(path, call, source)?;
        Some(
            !before.contains_key(&enclosing)
                && after.contains_key(&enclosing)
                && before
                    .iter()
                    .all(|(site, count)| after.get(site).is_some_and(|n| n >= count)),
        )
    }

    fn contains_site(&self, path: &Path, site: &ImportedCall, source: &Source) -> bool {
        let statement = source.text[site.statement.clone()].replace("\r\n", "\n");
        let call_text = source.text[site.span.clone()].replace("\r\n", "\n");
        self.files.get(path).is_some_and(|file| {
            file.calls.iter().any(|call| {
                call.module == site.module
                    && call.imported == site.imported
                    && call.local == site.local
                    && file.text[call.statement.clone()].replace("\r\n", "\n") == statement
                    && file.text[call.span.clone()].replace("\r\n", "\n") == call_text
            })
        })
    }

    fn provider(&self, path: &Path, call: &ImportedCall) -> Option<&PathBuf> {
        self.targets.get(&(path.to_owned(), call.module.clone()))
    }
}

struct Failure {
    file: PathBuf,
    index: usize,
    argument: usize,
}

fn equivalent_argument(
    from: &Source,
    before: &ImportedCall,
    to: &Source,
    after: &ImportedCall,
    wrapper: &ArgumentWrapper,
) -> bool {
    if before.imported != after.imported
        || before.arguments.len() != after.arguments.len()
        || wrapper.position >= after.arguments.len()
    {
        return false;
    }
    before
        .arguments
        .iter()
        .zip(&after.arguments)
        .enumerate()
        .all(|(index, (a, b))| {
            let target = if index == wrapper.position {
                let Some((key, inner)) = &b.wrapped else {
                    return false;
                };
                if key != &wrapper.property {
                    return false;
                }
                inner
            } else {
                &b.span
            };
            from.text[a.span.clone()].replace("\r\n", "\n")
                == to.text[target.clone()].replace("\r\n", "\n")
        })
}

struct Migration<'a> {
    base: &'a Revision,
    donor: &'a Revision,
    merged: &'a Revision,
    paths: &'a BTreeSet<PathBuf>,
    provider: &'a PathBuf,
}

impl Migration<'_> {
    fn witnessed(
        &self,
        root: &Path,
        caller: &Path,
        call: &ImportedCall,
        wrapper: &ArgumentWrapper,
    ) -> bool {
        self.paths.iter().any(|path| {
            if !recovery::same_import_scope(root, caller, path, &call.module) {
                return false;
            }

            let (Some(before), Some(after)) =
                (self.base.files.get(path), self.donor.files.get(path))
            else {
                return false;
            };
            before
                .calls
                .iter()
                .filter(|old| {
                    old.imported == call.imported
                        && old.module == call.module
                        && self.base.provider(path, old) == Some(self.provider)
                        && !after.contains(old, &before.text[old.span.clone()])
                })
                .any(|old| {
                    after.calls.iter().any(|new| {
                        let text = &after.text[new.span.clone()];
                        new.module == call.module
                            && self.donor.provider(path, new) == Some(self.provider)
                            && self.merged.provider(path, new) == Some(self.provider)
                            && equivalent_argument(before, old, after, new, wrapper)
                            && !before.contains(new, text)
                            && self.merged.contains(path, new, text)
                    })
                })
        })
    }
}

pub(super) fn infer(
    repo: &Repository,
    project: &Path,
    exe: &Path,
    diagnostics: &[&Diagnostic],
    roots: &BTreeSet<PathBuf>,
    base: &str,
    parents: &[String; 2],
) -> Result<Option<(Changes, BTreeSet<CallBinding>)>, String> {
    if diagnostics.is_empty()
        || diagnostics.iter().any(|d| {
            d.code != 2345
                || !d
                    .file
                    .as_deref()
                    .is_some_and(|p| safe_relative(p) && roots.contains(p))
        })
    {
        return Ok(None);
    }
    let mut sources = BTreeMap::new();
    let mut failures = Vec::new();
    for diagnostic in diagnostics {
        let path = diagnostic.file.as_ref().expect("located diagnostic");
        if !sources.contains_key(path) {
            let text = read_source(&repo.root, path)?;
            let Some(committed) = repo.source(&repo.head, path)? else {
                return Ok(None);
            };
            if text != committed && text.replace("\r\n", "\n") != committed {
                return Ok(None);
            }
            sources.insert(path.clone(), Source::new(path, text));
        }
        let src = &sources[path];
        let Some((index, rewrite::CallLocation::Argument(argument))) =
            rewrite::locate_call(&src.calls, &src.text, diagnostic)
        else {
            return Ok(None);
        };
        if src.calls[index].arguments[argument].primitive.is_none() {
            return Ok(None);
        }
        failures.push(Failure {
            file: path.clone(),
            index,
            argument,
        });
    }
    let changed = |parent: &str| -> Result<BTreeSet<PathBuf>, String> {
        Ok(repo
            .modified_files(base, parent, Path::new(""))?
            .into_iter()
            .filter(|p| roots.contains(p))
            .collect())
    };
    let changed = [changed(&parents[0])?, changed(&parents[1])?];
    let paths: BTreeSet<_> = sources
        .keys()
        .chain(&changed[0])
        .chain(&changed[1])
        .map(PathBuf::as_path)
        .collect();
    let paths: Vec<_> = paths.into_iter().collect();
    let names = failures
        .iter()
        .map(|f| sources[&f.file].calls[f.index].imported.as_str())
        .collect();
    let mut history = Vec::new();
    for revision in [base, &parents[0], &parents[1], &repo.head] {
        let Some(snapshot) = Revision::load(repo, revision, &paths, &names, project, exe)? else {
            return Ok(None);
        };
        history.push(snapshot);
    }
    let [ancestor, left, right, merged] = history.as_slice() else {
        unreachable!()
    };
    let mut edits = BTreeMap::<PathBuf, Replacements>::new();
    let mut wrappers = BTreeMap::new();
    let mut bindings = BTreeSet::new();
    for failure in failures {
        let path = &failure.file;
        let source = &sources[path];
        let call = &source.calls[failure.index];
        if ancestor.contains_site(path, call, source) {
            return Ok(None);
        }
        let (consumer, donor, di) = match (
            left.contains_site(path, call, source),
            right.contains_site(path, call, source),
        ) {
            (true, false) => (left, right, 1),
            (false, true) => (right, left, 0),
            _ => return Ok(None),
        };
        let Some(provider) = merged.provider(path, call) else {
            return Ok(None);
        };
        if consumer.provider(path, call) != Some(provider)
            || consumer.introduces(ancestor, path, call, source) != Some(true)
        {
            return Ok(None);
        }
        let wrapper = match wrappers.entry((di, provider, &call.imported)) {
            std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                let infer = |old: &Revision, new: &Revision| {
                    rewrite::argument_wrapper(
                        provider,
                        old.source(provider)?,
                        new.source(provider)?,
                        &call.imported,
                    )
                };
                let Some(wrapper) = infer(ancestor, donor) else {
                    return Ok(None);
                };
                if infer(consumer, merged).as_ref() != Some(&wrapper) {
                    return Ok(None);
                }
                slot.insert(wrapper)
            }
        };
        let arg = &call.arguments[failure.argument];
        if wrapper.position != failure.argument || Some(wrapper.primitive) != arg.primitive {
            return Ok(None);
        }
        let migration = Migration {
            base: ancestor,
            donor,
            merged,
            paths: &changed[di],
            provider,
        };
        if !migration.witnessed(&repo.root, path, call, wrapper) {
            return Ok(None);
        }
        bindings.insert(CallBinding {
            file: path.clone(),
            local: call.local.clone(),
            imported: call.imported.clone(),
            provider: provider.clone(),
        });
        let replacement = format!(
            "{{ {}: {} }}",
            wrapper.property,
            &source.text[arg.span.clone()]
        );
        edits
            .entry(path.clone())
            .or_default()
            .insert((arg.span.start, arg.span.end), replacement);
    }
    Ok(Some((
        edits
            .into_iter()
            .map(|(path, replacements)| {
                let original = sources.remove(&path).expect("diagnostic source").text;
                (path, (original, replacements))
            })
            .collect(),
        bindings,
    )))
}
