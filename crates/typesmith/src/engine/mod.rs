//! Shared semantic repair engine for existing and speculative merge candidates.
mod adapters;
mod apply;
mod environment;
mod patch;
mod planning;
mod providers;
mod renames;
mod snapshot;

use crate::{checker, git::Repository, model::RepairOutcome};
use planning::{Plan, plan};
use std::path::Path;

/// Prefer the checkout's filesystem so dependency files can be hard-linked.
pub(super) fn scratch(root: &Path) -> Result<tempfile::TempDir, String> {
    let builder = tempfile::Builder::new();
    let dir = match root.parent() {
        Some(parent) => builder.tempdir_in(parent).or_else(|_| builder.tempdir()),
        None => builder.tempdir(),
    }
    .map_err(|e| format!("create isolated checkout: {e}"))?;
    if dir
        .path()
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(root)
    {
        return Err("the temporary checkout must be outside the repository".into());
    }
    Ok(dir)
}

pub(super) fn prepare_candidate(
    source: &Repository,
    candidate: &Repository,
) -> Result<Option<String>, String> {
    environment::prepare(source, candidate)
}

#[derive(PartialEq, Eq)]
pub(super) enum Target {
    Preview,
    Worktree,
    Candidate,
}

pub(super) fn verify(
    repo: &Repository,
    project: &Path,
    executable: &Path,
    target: Target,
) -> Result<RepairOutcome, String> {
    let inspect = |root: &Path| checker::inspect(executable, root, project);
    let report = inspect(&repo.root)?;
    if target == Target::Candidate && report.external_roots {
        return Err("the selected project includes roots outside the isolated Git tree".into());
    }
    let mut diagnostics = report.diagnostics;
    diagnostics.sort();
    let unresolved = |reason: &str| {
        Ok(RepairOutcome::Unresolved {
            reason: reason.into(),
            diagnostics: diagnostics.clone(),
            candidate_diagnostics: Vec::new(),
        })
    };
    let untracked = if target == Target::Candidate {
        Default::default()
    } else {
        repo.untracked_sources()?
    };
    let untracked_input = |root: &Path| -> Result<Option<String>, String> {
        if untracked.is_empty() {
            return Ok(None);
        }
        let files = checker::source_files(executable, root, project)?;
        let input = untracked.iter().find(|path| {
            files.contains(*path)
                || path.as_path() == project
                || (path.file_name().is_some_and(|name| name == "package.json")
                    && path.parent().is_some_and(|directory| {
                        files.iter().any(|file| file.starts_with(directory))
                    }))
        });
        Ok(input.map(|path| {
            format!(
                "the selected project uses an untracked input: {}",
                path.display()
            )
        }))
    };
    if diagnostics.is_empty() {
        if target == Target::Candidate
            && checker::external_sources(executable, &repo.root, project)?
        {
            return Err(
                "the selected project imports sources outside the isolated Git tree".into(),
            );
        }
        if let Some(reason) = untracked_input(&repo.root)? {
            return unresolved(&reason);
        }
        return Ok(RepairOutcome::Clean);
    }
    if report.external_roots {
        return unresolved("cannot verify changes to a project with roots outside the checkout");
    }
    let (edits, migrations) = match plan(repo, &diagnostics, project, &report.roots)? {
        Plan::Manual(reason) => {
            let inferred =
                if let Some(edits) = renames::infer(repo, project, executable, &diagnostics)? {
                    Some(edits)
                } else {
                    adapters::infer(repo, project, executable, &diagnostics, &report.roots)?
                };
            match inferred {
                Some(edits) => (edits, Default::default()),
                None => return unresolved(reason),
            }
        }
        Plan::Edits(edits, migrations) => (edits, migrations),
    };
    if checker::external_sources(executable, &repo.root, project)? {
        return unresolved("the selected project imports sources outside the checkout");
    }
    if let Some(path) = repo.dirty_input(project)? {
        return unresolved(&format!(
            "tracked compilation input {} differs from the selected merge",
            path.display()
        ));
    }
    let scratch = if target == Target::Candidate {
        None
    } else {
        let copy = snapshot::copy_tree(&repo.root)?;
        let mut baseline = inspect(copy.path())?;
        baseline.diagnostics.sort();
        if baseline.external_roots
            || baseline.roots != report.roots
            || baseline.diagnostics != diagnostics
        {
            return unresolved(
                "the isolated project does not reproduce the original roots and diagnostics",
            );
        }
        Some(copy)
    };
    let preview = scratch
        .as_ref()
        .map_or(repo.root.as_path(), |copy| copy.path());
    for (path, edit) in &edits {
        snapshot::replace(preview, path, &edit.candidate)?;
    }
    let candidate = inspect(preview)?;
    if candidate.external_roots || candidate.roots != report.roots {
        return unresolved("the candidate selects different project roots");
    }
    let candidate_diagnostics = candidate.diagnostics;
    if !candidate_diagnostics.is_empty() {
        return Ok(RepairOutcome::Unresolved {
            reason: "the candidate did not clear all project diagnostics".into(),
            diagnostics,
            candidate_diagnostics,
        });
    }
    if let Some(reason) = untracked_input(preview)? {
        return unresolved(&reason);
    }
    if checker::external_sources(executable, preview, project)? {
        return unresolved("the candidate imports sources outside the checkout");
    }
    if let Some(reason) = providers::verify(repo, preview, executable, project, &migrations)? {
        return unresolved(&reason);
    }
    let patch = patch::unified(&edits);
    if target == Target::Worktree {
        apply::verified(repo, project, &edits)?;
    }
    Ok(RepairOutcome::Repaired {
        patch,
        files: edits.into_keys().collect(),
    })
}
