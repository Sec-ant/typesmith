//! Reapply a proven whole-symbol rename to the other parent's bound uses.
use super::{
    environment,
    patch::{Edit, Edits, read_source},
    scratch,
};
use crate::{
    checker::{self, Site},
    git::Repository,
    model::Diagnostic,
    rewrite,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

type Sources = BTreeMap<PathBuf, String>;

struct Rename {
    anchor: Site,
    old: String,
    new: String,
    before: Sources,
    after: Sources,
}

// Preserve every separator, quote, comment and whitespace byte. This scan only
// proposes a pair of names; TSRS must reproduce the entire committed change.
fn tokens(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let mut chars = text.get(at..)?.chars();
        let first = chars.next()?;
        let start = at;
        at += first.len_utf8();
        if first == '\r' && text[at..].starts_with('\n') {
            at += 1;
        } else if oxc_syntax::identifier::is_identifier_part(first) {
            for c in chars.take_while(|c| oxc_syntax::identifier::is_identifier_part(*c)) {
                at += c.len_utf8();
            }
        }
        Some((start, &text[start..at]))
    })
}

fn shape(repo: &Repository, base: &str, donor: &str) -> Result<Option<Rename>, String> {
    let paths = repo.changed_paths(base, Some(donor))?;
    if paths.is_empty()
        || paths.iter().any(|p| {
            !matches!(
                p.extension().and_then(|v| v.to_str()),
                Some("ts" | "tsx" | "mts" | "cts")
            )
        })
    {
        return Ok(None);
    }
    let paths: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
    let before = repo.sources(base, &paths)?;
    let after = repo.sources(donor, &paths)?;
    if before.len() != paths.len() || after.len() != paths.len() {
        return Ok(None);
    }
    let mut pattern = None;
    for path in paths {
        let mut a = tokens(&before[path]);
        let mut b = tokens(&after[path]);
        loop {
            match (a.next(), b.next()) {
                (None, None) => break,
                (Some((_, x)), Some((_, y))) if x == y => continue,
                (Some((at, x)), Some((_, y)))
                    if oxc_syntax::identifier::is_identifier_name(x)
                        && oxc_syntax::identifier::is_identifier_name(y) =>
                {
                    if let Some((_, old, new)) = &pattern {
                        if x != old || y != new {
                            return Ok(None);
                        }
                    } else {
                        pattern = Some((
                            Site {
                                path: path.to_owned(),
                                offset: at,
                            },
                            x.to_owned(),
                            y.to_owned(),
                        ));
                    }
                }
                _ => return Ok(None),
            }
        }
    }
    Ok(pattern.map(|(anchor, old, new)| Rename {
        anchor,
        old,
        new,
        before,
        after,
    }))
}

// Git's clean filter may store LF while checkouts expose CRLF. Compare logical
// EOL tokens but always build the candidate from the working file's separators.
fn logical(token: &str) -> &str {
    if token == "\r\n" { "\n" } else { token }
}

fn merged_text(original: &str, renamed: &str, merged: &str) -> Option<String> {
    let (mut original, mut renamed, mut merged) =
        (tokens(original), tokens(renamed), tokens(merged));
    let mut text = String::new();
    loop {
        match (original.next(), renamed.next(), merged.next()) {
            (None, None, None) => return Some(text),
            (Some((_, _)), Some((_, b)), Some((_, c))) if logical(b) == logical(c) => {
                text.push_str(c)
            }
            (Some((_, a)), Some((_, b)), Some((_, c))) if logical(a) == logical(c) => {
                text.push_str(b)
            }
            _ => return None,
        }
    }
}

fn blob_matches(blob: &str, checkout: &str) -> bool {
    blob == checkout || (checkout.contains("\r\n") && blob == checkout.replace("\r\n", "\n"))
}

fn read_inputs(root: &Path, tracked: &Sources) -> Result<Option<Sources>, String> {
    let mut result = BTreeMap::new();
    for (path, blob) in tracked {
        let text = read_source(root, path)?;
        if !blob_matches(blob, &text) {
            return Ok(None);
        }
        result.insert(path.clone(), text);
    }
    Ok(Some(result))
}

fn checkout(
    repo: &Repository,
    revision: &str,
    root: &Path,
    exe: &Path,
    project: &Path,
) -> Result<bool, String> {
    repo.checkout_revision(revision, root)?;
    let historical = Repository::open(root, revision)?;
    if environment::prepare_history(repo, &historical, project, exe)?.is_some() {
        return Ok(false);
    }
    let report = checker::inspect(exe, root, project)?;
    Ok(!report.external_roots
        && report.diagnostics.is_empty()
        && !checker::external_sources(exe, root, project)?)
}

fn project_edits(
    repo: &Repository,
    consumer: &str,
    originals: &Sources,
    desired: &Sources,
    diagnostics: &[Diagnostic],
) -> Result<Option<Edits>, String> {
    let paths: Vec<_> = desired.keys().map(PathBuf::as_path).collect();
    let merged = repo.sources(&repo.head, &paths)?;
    if merged.len() != paths.len()
        || repo
            .changed_paths(consumer, Some(&repo.head))?
            .iter()
            .any(|p| !desired.contains_key(p))
    {
        return Ok(None);
    }
    let mut edits = Edits::new();
    for (file, next) in desired {
        let current = read_source(&repo.root, file)?;
        if !blob_matches(&merged[file], &current) {
            return Ok(None);
        }
        let Some(candidate) = merged_text(&originals[file], next, &current) else {
            return Ok(None);
        };
        if candidate != current {
            edits.insert(
                file.clone(),
                Edit {
                    original: current,
                    candidate,
                },
            );
        }
    }
    let relevant = diagnostics
        .iter()
        .any(|d| d.file.as_ref().is_some_and(|p| edits.contains_key(p)));
    Ok(relevant.then_some(edits))
}

fn install(root: &Path, originals: &Sources, replacements: &Sources) -> Result<bool, String> {
    for (path, text) in replacements {
        if read_source(root, path)? != originals[path] {
            return Ok(false);
        }
        fs::write(root.join(path), text)
            .map_err(|error| format!("write temporary symbol rename: {error}"))?;
    }
    Ok(true)
}

fn replay(
    repo: &Repository,
    base: &str,
    consumer: &str,
    rename: &Rename,
    project: &Path,
    exe: &Path,
    diagnostics: &[Diagnostic],
) -> Result<Option<Edits>, String> {
    let baseline = scratch(&repo.root)?;
    if !checkout(repo, base, baseline.path(), exe, project)? {
        return Ok(None);
    }
    let Some(before) = read_inputs(baseline.path(), &rename.before)? else {
        return Ok(None);
    };
    let blob = &rename.before[&rename.anchor.path];
    let checked = &before[&rename.anchor.path];
    let Some(offset) = tokens(blob)
        .zip(tokens(checked))
        .find_map(|((a, _), (b, _))| (a == rename.anchor.offset).then_some(b))
    else {
        return Ok(None);
    };
    let anchor = Site {
        path: rename.anchor.path.clone(),
        offset,
    };
    let Some(origin) = checker::symbol_edit(
        exe,
        baseline.path(),
        project,
        &anchor,
        &rename.old,
        &rename.new,
    )?
    else {
        return Ok(None);
    };
    if origin.files.len() != rename.after.len()
        || !origin.files.iter().all(|(p, text)| {
            rename
                .after
                .get(p)
                .is_some_and(|blob| blob_matches(blob, text))
        })
        || !install(baseline.path(), &before, &origin.files)?
        || !checker::check(exe, baseline.path(), project)?.is_empty()
    {
        return Ok(None);
    }
    let Some(decl) = rename.before.get(&origin.declaration.path) else {
        return Ok(None);
    };
    // Keep the declaration's identity across parents. If its containing source
    // changed there too, an equal old spelling alone cannot identify it.
    let Some(source) = repo.source(consumer, &origin.declaration.path)? else {
        return Ok(None);
    };
    if !source.starts_with(decl) {
        return Ok(None);
    }
    drop(baseline);
    let temp = scratch(&repo.root)?;
    let root = temp.path();
    if !checkout(repo, consumer, root, exe, project)? {
        return Ok(None);
    }
    let actual_decl = read_source(root, &origin.declaration.path)?;
    if !actual_decl.starts_with(&before[&origin.declaration.path]) {
        return Ok(None);
    }
    let Some(forward) = checker::symbol_edit(
        exe,
        root,
        project,
        &origin.declaration,
        &rename.old,
        &rename.new,
    )?
    else {
        return Ok(None);
    };
    if forward.declaration != origin.declaration {
        return Ok(None);
    }
    let paths: Vec<_> = forward.files.keys().map(PathBuf::as_path).collect();
    let originals = repo.sources(consumer, &paths)?;
    if originals.len() != paths.len() {
        return Ok(None);
    }
    let Some(originals) = read_inputs(root, &originals)? else {
        return Ok(None);
    };
    let site = &forward.declaration;
    let Some(kind) = rewrite::symbol_kind(&site.path, &originals[&site.path], site.offset) else {
        return Ok(None);
    };
    let Some(edits) = project_edits(repo, consumer, &originals, &forward.files, diagnostics)?
    else {
        return Ok(None);
    };
    let mut modules = BTreeSet::new();
    for (path, sites) in &forward.sites {
        // Keys already renamed by the donor keep their merged runtime spelling.
        if kind == rewrite::SymbolKind::Property && !edits.contains_key(path) {
            continue;
        }
        let Some(dependencies) = rewrite::runtime_modules(
            path,
            &originals[path],
            sites,
            (path == &site.path).then_some(site.offset),
            kind,
            (&rename.old, &rename.new),
        ) else {
            return Ok(None);
        };
        modules.extend(
            dependencies
                .into_iter()
                .map(|module| (path.clone(), module)),
        );
    }
    if !modules.is_empty() {
        let targets = checker::resolutions(exe, root, project, &modules)?;
        for (file, module) in &modules {
            if targets.get(&(file.clone(), module.clone())) != Some(&site.path)
                || !crate::recovery::runtime_provider(root, file, module, &site.path)
            {
                return Ok(None);
            }
        }
    }
    if !install(root, &originals, &forward.files)? {
        return Ok(None);
    }
    // A local binding with the new spelling can capture a use while preserving
    // its type. Then renaming the declaration back will miss the captured use.
    let Some(reverse) = checker::symbol_edit(
        exe,
        root,
        project,
        &forward.renamed,
        &rename.new,
        &rename.old,
    )?
    else {
        return Ok(None);
    };
    if reverse.declaration != forward.renamed || reverse.files != originals {
        return Ok(None);
    }
    Ok(Some(edits))
}

pub(super) fn infer(
    repo: &Repository,
    project: &Path,
    exe: &Path,
    diagnostics: &[Diagnostic],
) -> Result<Option<Edits>, String> {
    let Ok(parents): Result<[String; 2], _> = repo.parents()?.try_into() else {
        return Ok(None);
    };
    let bases = repo.bases(&parents[0], &parents[1])?;
    let [base] = bases.as_slice() else {
        return Ok(None);
    };
    let mut accepted = None;
    for i in 0..2 {
        let Some(rename) = shape(repo, base, &parents[i])? else {
            continue;
        };
        // Each donor change must be an exact TSRS edit. A patch must touch at
        // least one diagnostic in a changed consumer file to justify verification.
        let changed: BTreeSet<_> = repo
            .changed_paths(base, Some(&parents[1 - i]))?
            .into_iter()
            .collect();
        if !diagnostics
            .iter()
            .any(|d| d.file.as_ref().is_some_and(|p| changed.contains(p)))
        {
            continue;
        }
        if let Some(edits) = replay(
            repo,
            base,
            &parents[1 - i],
            &rename,
            project,
            exe,
            diagnostics,
        )? {
            if accepted.is_some() {
                return Ok(None);
            }
            accepted = Some(edits);
        }
    }
    Ok(accepted)
}
