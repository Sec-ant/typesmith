//! Project-level repair workflow.
mod patch;
mod planning;
mod snapshot;

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{checker, git::Repository, model::Diagnostic};
use planning::{Plan, plan};

/// Inputs to a repair run. Relative project and executable paths resolve from `directory`.
pub struct RepairOptions {
    /// Directory inside the Git working tree.
    pub directory: PathBuf,
    /// A TypeScript project file that selects its own root sources.
    pub project: PathBuf,
    /// Commit to inspect. It must be checked out with dependencies available.
    pub revision: String,
    /// TSRS binary on PATH or a path to an installed executable.
    pub checker: PathBuf,
    /// Apply the verified patch to the working tree.
    pub write: bool,
}

impl Default for RepairOptions {
    fn default() -> Self {
        Self {
            directory: ".".into(),
            project: "tsconfig.json".into(),
            revision: "HEAD".into(),
            checker: "tsrs".into(),
            write: false,
        }
    }
}

/// Result of checking the selected TypeScript project.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RepairOutcome {
    /// The checker reported zero errors on the current project.
    Clean,
    /// A unique patch passed a fresh type check in the isolated working tree.
    Repaired {
        /// Complete unified diff relative to the Git root.
        patch: String,
        /// Paths edited by the patch, in deterministic order.
        files: Vec<PathBuf>,
    },
    /// The input needs a developer's decision. No patch was applied.
    Unresolved {
        /// Which part of the repair could not establish a safe edit.
        reason: String,
        /// Diagnostics for the original, unmodified project.
        diagnostics: Vec<Diagnostic>,
    },
}

/// Diagnose a checked-out revision, use its parents to recover import migrations,
/// and check the complete candidate in an isolated copy before returning a patch.
///
/// Operational failures (for example a missing compiler or an unreadable Git object)
/// return an error. A project that still needs a developer's decision returns
/// [`RepairOutcome::Unresolved`].
///
/// ```no_run
/// use typesmith::{RepairOptions, RepairOutcome, repair};
///
/// let options = RepairOptions {
///     project: "packages/editor/tsconfig.json".into(),
///     ..RepairOptions::default()
/// };
/// if let RepairOutcome::Repaired { patch, .. } = repair(&options)? {
///     print!("{patch}");
/// }
/// # Ok::<(), String>(())
/// ```
pub fn repair(options: &RepairOptions) -> Result<RepairOutcome, String> {
    let repo = Repository::open(&options.directory, &options.revision)?;
    let project_path = fs::canonicalize(options.directory.join(&options.project))
        .map_err(|e| format!("open project {}: {e}", options.project.display()))?;
    let project = project_path
        .strip_prefix(&repo.root)
        .map_err(|_| "project must be inside the repository")?;
    let executable = if options.checker.components().count() > 1 {
        fs::canonicalize(options.directory.join(&options.checker))
            .map_err(|e| format!("open checker: {e}"))?
    } else {
        options.checker.clone()
    };
    let check = |root: &Path| checker::check(&executable, root, project);
    let mut diagnostics = check(&repo.root)?;
    if diagnostics.is_empty() {
        return Ok(RepairOutcome::Clean);
    }
    diagnostics.sort();
    let unresolved = |reason: &str| {
        Ok(RepairOutcome::Unresolved {
            reason: reason.into(),
            diagnostics: diagnostics.clone(),
        })
    };
    let edits = match plan(&repo, &diagnostics)? {
        Plan::Manual(reason) => return unresolved(reason),
        Plan::Edits(edits) => edits,
    };
    let scratch = snapshot::copy_tree(&repo.root)?;
    let mut baseline = check(scratch.path())?;
    baseline.sort();
    if baseline != diagnostics {
        return unresolved("the isolated project does not reproduce the original diagnostics");
    }
    for (path, edit) in &edits {
        snapshot::replace(scratch.path(), path, &edit.candidate)?;
    }
    if !check(scratch.path())?.is_empty() {
        return unresolved("the proposed import migration did not clear all project diagnostics");
    }
    let patch = patch::unified(&edits);
    if options.write {
        if Repository::open(&repo.root, "HEAD")?.head != repo.head {
            return Err("HEAD changed during verification; rerun repair".into());
        }
        for (path, edit) in &edits {
            if patch::read_source(&repo.root, path)? != edit.original {
                return Err(format!("{} changed during verification", path.display()));
            }
        }
        repo.apply(&patch)?;
    }
    Ok(RepairOutcome::Repaired {
        patch,
        files: edits.into_keys().collect(),
    })
}
