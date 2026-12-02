use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use super::{
    adapters,
    patch::{Edit, Edits, read_source},
    providers::Evidence,
};
use crate::{
    git::{Repository, safe_relative},
    model::Diagnostic,
    recovery::History,
    rewrite,
};

pub(super) enum Plan {
    Edits(Edits, Evidence),
    Manual(&'static str),
}

pub(super) fn plan(
    repo: &Repository,
    diagnostics: &[Diagnostic],
    project: &Path,
    roots: &BTreeSet<PathBuf>,
    executable: &Path,
    verbatim_module_syntax: bool,
) -> Result<Plan, String> {
    if diagnostics.iter().any(|d| {
        !matches!(d.code, 2307 | 2305 | 1117 | 2345)
            || !d.file.as_deref().is_some_and(safe_relative)
    }) {
        return Ok(Plan::Manual(
            "the project has diagnostics outside the supported repair rules",
        ));
    }
    let Ok(parents): Result<[String; 2], _> = repo.parents()?.try_into() else {
        return Ok(Plan::Manual(
            "merge repair requires a two-parent merge commit",
        ));
    };
    let bases = repo.bases(&parents[0], &parents[1])?;
    let [base] = bases.as_slice() else {
        return Ok(Plan::Manual("the parents have no unique merge base"));
    };
    let arguments: Vec<_> = diagnostics.iter().filter(|d| d.code == 2345).collect();
    let (mut call_changes, bindings) = if arguments.is_empty() {
        (BTreeMap::new(), BTreeSet::new())
    } else if let Some(changes) =
        adapters::infer(repo, project, executable, &arguments, roots, base, &parents)?
    {
        changes
    } else {
        return Ok(Plan::Manual(
            "the parents do not establish a unique argument migration",
        ));
    };
    let mut history = History::new(repo, base.clone(), parents.clone(), project, roots);
    let mut by_file: BTreeMap<&Path, Vec<&Diagnostic>> = BTreeMap::new();
    for diagnostic in diagnostics {
        by_file
            .entry(diagnostic.file.as_deref().expect("located diagnostic"))
            .or_default()
            .push(diagnostic);
    }
    let mut edits = BTreeMap::new();
    let mut migrations = BTreeSet::new();
    for (path, errors) in by_file {
        let Some(committed) = repo.source(&repo.head, path)? else {
            return Ok(Plan::Manual(
                "diagnostic source is not a tracked UTF-8 file",
            ));
        };
        let original = read_source(&repo.root, path)?;
        if original != committed && original.replace("\r\n", "\n") != committed {
            return Ok(Plan::Manual(
                "diagnostic source differs from the checked-out merge",
            ));
        }
        let imports = rewrite::imports(path, &original);
        let mut replacements = Vec::new();
        if let Some((source, calls)) = call_changes.remove(path) {
            if source != original {
                return Ok(Plan::Manual(
                    "the diagnostic source changed while planning edits",
                ));
            }
            replacements.extend(calls);
        }
        if errors.iter().any(|e| e.code == 1117) {
            let (Some(left), Some(right)) = (
                repo.source(&parents[0], path)?,
                repo.source(&parents[1], path)?,
            ) else {
                return Ok(Plan::Manual(
                    "the object source is missing from a merge parent",
                ));
            };
            let Some(removals) =
                rewrite::duplicate_edits(path, &original, &errors, [&left, &right])
            else {
                return Ok(Plan::Manual(
                    "duplicate properties require a choice of value or evaluation order",
                ));
            };
            for span in removals {
                replacements.push(((span.start, span.end), String::new()));
            }
        }
        for error in errors
            .iter()
            .filter(|error| matches!(error.code, 2307 | 2305))
        {
            let Some(import) = imports.iter().find(|i| i.at(&original, error)) else {
                return Ok(Plan::Manual(
                    "diagnostic does not identify a supported named import",
                ));
            };
            let Some(migration) = history.destination(path, import, verbatim_module_syntax)? else {
                return Ok(Plan::Manual(
                    "merge parents do not identify a unique matching import migration",
                ));
            };
            replacements.push((
                (import.literal.start + 1, import.literal.end - 1),
                import.replacement(&original, &migration.module),
            ));
            migrations.insert(migration);
        }
        replacements.sort();
        replacements.dedup();
        if replacements.windows(2).any(|pair| {
            let ((_, end), _) = &pair[0];
            let ((start, _), _) = &pair[1];
            end > start
        }) {
            return Ok(Plan::Manual(
                "verified rules propose overlapping source edits",
            ));
        }
        let mut candidate = original.clone();
        for ((start, end), new) in replacements.into_iter().rev() {
            candidate.replace_range(start..end, &new);
        }
        edits.insert(
            path.to_owned(),
            Edit {
                original,
                candidate,
            },
        );
    }
    Ok(Plan::Edits(
        edits,
        Evidence {
            migrations,
            bindings,
        },
    ))
}
