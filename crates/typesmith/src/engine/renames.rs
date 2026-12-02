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
        if oxc_syntax::identifier::is_identifier_part(first) {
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

fn compatible_text(original: &str, renamed: &str, merged: &str) -> bool {
    let (mut original, mut renamed, mut merged) =
        (tokens(original), tokens(renamed), tokens(merged));
    loop {
        match (original.next(), renamed.next(), merged.next()) {
            (None, None, None) => return true,
            (Some((_, a)), Some((_, b)), Some((_, c))) if c == a || c == b => (),
            _ => return false,
        }
    }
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
    if environment::prepare(repo, &historical)?.is_some() {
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
        let current = &merged[file];
        if current == next {
            continue;
        }
        if !compatible_text(&originals[file], next, current)
            || read_source(&repo.root, file)? != *current
        {
            return Ok(None);
        }
        edits.insert(
            file.clone(),
            Edit {
                original: current.clone(),
                candidate: next.clone(),
            },
        );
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
    let Some(origin) = checker::symbol_edit(
        exe,
        baseline.path(),
        project,
        &rename.anchor,
        &rename.old,
        &rename.new,
    )?
    else {
        return Ok(None);
    };
    if origin.files != rename.after
        || !install(baseline.path(), &rename.before, &origin.files)?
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
    let Some(edits) = project_edits(repo, consumer, &originals, &forward.files, diagnostics)?
    else {
        return Ok(None);
    };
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
