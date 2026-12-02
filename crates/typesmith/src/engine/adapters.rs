//! Recover a caller adaptation from the provider's old behavior and a surviving peer call.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::{Path, PathBuf},
};

use crate::{
    checker,
    git::{Repository, safe_relative},
    model::Diagnostic,
    rewrite::{self, ArgumentWrapper, ImportedCall},
};

use super::{
    environment,
    patch::{Edit, Edits, read_source},
    scratch,
};

type Import = (PathBuf, String);
type Splices = BTreeMap<PathBuf, BTreeMap<(usize, usize), String>>;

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
            .filter(|(_, text)| exports.iter().any(|name| text.contains(name)))
            .map(|(path, text)| {
                let file = Source::new(&path, text);
                (path, file)
            })
            .collect();
        let queries = files
            .iter()
            .flat_map(|(path, file)| {
                file.calls
                    .iter()
                    .filter(|call| exports.contains(call.imported.as_str()))
                    .map(|call| (path.clone(), call.module.clone()))
            })
            .collect::<BTreeSet<_>>();
        let targets = if queries.is_empty() {
            BTreeMap::new()
        } else if rev == repo.head {
            checker::resolutions(exe, &repo.root, project, &queries)?
        } else {
            let copy = scratch(&repo.root)?;
            repo.checkout_revision(rev, copy.path())?;
            let historical = Repository::open(copy.path(), rev)?;
            if !historical.root.join(project).is_file()
                || environment::prepare(repo, &historical)?.is_some()
            {
                return Ok(None);
            }
            checker::resolutions(exe, &historical.root, project, &queries)?
        };
        Ok(Some(Self { files, targets }))
    }

    fn contains(&self, path: &Path, call: &ImportedCall, text: &str) -> bool {
        self.files
            .get(path)
            .is_some_and(|file| file.contains(call, text))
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
            from.text[a.span.clone()] == to.text[target.clone()]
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
    fn witnessed(&self, export: &str, wrapper: &ArgumentWrapper) -> bool {
        self.paths.iter().any(|path| {
            let (Some(before), Some(after)) =
                (self.base.files.get(path), self.donor.files.get(path))
            else {
                return false;
            };
            before
                .calls
                .iter()
                .filter(|old| {
                    old.imported == export
                        && self.base.provider(path, old) == Some(self.provider)
                        && !after.contains(old, &before.text[old.span.clone()])
                })
                .any(|old| {
                    after.calls.iter().any(|new| {
                        let text = &after.text[new.span.clone()];
                        self.donor.provider(path, new) == Some(self.provider)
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
    diagnostics: &[Diagnostic],
    roots: &BTreeSet<PathBuf>,
) -> Result<Option<Edits>, String> {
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
    let Ok(parents): Result<[String; 2], _> = repo.parents()?.try_into() else {
        return Ok(None);
    };
    let bases = repo.bases(&parents[0], &parents[1])?;
    let [base] = bases.as_slice() else {
        return Ok(None);
    };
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
        let mut located = src.calls.iter().enumerate().filter_map(|(i, c)| {
            match c.location(&src.text, diagnostic) {
                Some(rewrite::CallLocation::Argument(arg)) => Some((i, arg)),
                _ => None,
            }
        });
        let Some((index, argument)) = located.next() else {
            return Ok(None);
        };
        if located.next().is_some() || src.calls[index].arguments[argument].primitive.is_none() {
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
    let mut edits = Splices::new();
    for failure in failures {
        let path = &failure.file;
        let source = &sources[path];
        let call = &source.calls[failure.index];
        if ancestor.contains_site(path, call, source) {
            return Ok(None);
        }
        let (consumer, donor, ci, di) = match (
            left.contains_site(path, call, source),
            right.contains_site(path, call, source),
        ) {
            (true, false) => (left, right, 0, 1),
            (false, true) => (right, left, 1, 0),
            _ => return Ok(None),
        };
        let Some(provider) = merged.provider(path, call) else {
            return Ok(None);
        };
        if consumer.provider(path, call) != Some(provider) {
            return Ok(None);
        }
        let (Some(old), Some(new), Some(previous), Some(current)) = (
            repo.source(base, provider)?,
            repo.source(&parents[di], provider)?,
            repo.source(&parents[ci], provider)?,
            repo.source(&repo.head, provider)?,
        ) else {
            return Ok(None);
        };
        let Some(wrapper) = rewrite::argument_wrapper(provider, &old, &new, &call.imported) else {
            return Ok(None);
        };
        let arg = &call.arguments[failure.argument];
        if wrapper.position != failure.argument
            || Some(wrapper.primitive) != arg.primitive
            || rewrite::argument_wrapper(provider, &previous, &current, &call.imported)
                != Some(wrapper.clone())
        {
            return Ok(None);
        }
        let migration = Migration {
            base: ancestor,
            donor,
            merged,
            paths: &changed[di],
            provider,
        };
        if !migration.witnessed(&call.imported, &wrapper) {
            return Ok(None);
        }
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
    let mut result = Edits::new();
    for (path, splices) in edits {
        let original = sources.remove(&path).expect("diagnostic source").text;
        let mut candidate = original.clone();
        for ((start, end), replacement) in splices.into_iter().rev() {
            candidate.replace_range(Range { start, end }, &replacement);
        }
        result.insert(
            path,
            Edit {
                original,
                candidate,
            },
        );
    }
    Ok(Some(result))
}
