//! Project-level repair workflow.
mod snapshot;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use similar::TextDiff;

use crate::{
    checker,
    git::{Repository, safe_relative},
    model::Diagnostic,
    recovery::History,
    rewrite,
};

/// Inputs to a repair run. Relative project and executable paths resolve from `directory`.
pub struct RepairOptions {
    /// Directory inside the Git working tree.
    pub directory: PathBuf,
    /// A leaf TypeScript project file.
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

struct Edit {
    original: String,
    candidate: String,
}

/// Diagnose a checked-out revision, use its parents to recover import migrations,
/// and check the complete candidate in an isolated copy before returning a patch.
///
/// Operational failures (for example a missing compiler or an unreadable Git object)
/// return an error. A project that still needs a developer's decision returns
/// [`RepairOutcome::Unresolved`].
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
    if diagnostics
        .iter()
        .any(|d| !matches!(d.code, 2307 | 2305) || !d.file.as_deref().is_some_and(safe_relative))
    {
        return unresolved("the project has diagnostics outside the named-import migration rule");
    }
    let Ok(parents): Result<[String; 2], _> = repo.parents()?.try_into() else {
        return unresolved("import recovery requires a two-parent merge commit");
    };
    let bases = repo.bases(&parents[0], &parents[1])?;
    let [base] = bases.as_slice() else {
        return unresolved("the parents have no unique merge base");
    };
    let mut history = History::new(&repo, base.clone(), parents);
    let mut by_file: BTreeMap<&Path, Vec<&Diagnostic>> = BTreeMap::new();
    for diagnostic in &diagnostics {
        by_file
            .entry(diagnostic.file.as_deref().expect("located diagnostic"))
            .or_default()
            .push(diagnostic);
    }
    let mut edits = BTreeMap::new();
    for (path, errors) in by_file {
        let Some(original) = repo.source(&repo.head, path)? else {
            return unresolved("diagnostic source is not a tracked UTF-8 file");
        };
        if read_source(&repo.root, path)? != original {
            return unresolved("diagnostic source differs from the checked-out merge");
        }
        let imports = rewrite::imports(path, &original);
        let mut replacements = BTreeMap::new();
        for error in errors {
            let Some(import) = imports.iter().find(|i| i.at(&original, error)) else {
                return unresolved("diagnostic does not identify a supported named import");
            };
            let Some(new) = history.destination(path, import)? else {
                return unresolved(
                    "merge parents do not identify a unique matching import migration",
                );
            };
            replacements.insert((import.literal.start + 1, import.literal.end - 1), new);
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
    let mut patch = String::new();
    for (path, edit) in &edits {
        let header = |prefix| {
            let name = format!(
                "{prefix}/{}",
                path.to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/")
            );
            // Git accepts C-style quoted paths, including escaped tabs and newlines.
            let mut out = String::from("\"");
            for byte in name.bytes() {
                match byte {
                    b'"' | b'\\' => {
                        out.push('\\');
                        out.push(char::from(byte));
                    }
                    32..=126 => out.push(char::from(byte)),
                    other => out.push_str(&format!("\\{other:03o}")),
                }
            }
            if out[1..] == name && !name.contains(' ') {
                name
            } else {
                out.push('"');
                out
            }
        };
        patch.push_str(
            &TextDiff::from_lines(&edit.original, &edit.candidate)
                .unified_diff()
                .header(&header("a"), &header("b"))
                .to_string(),
        );
    }
    if options.write {
        if Repository::open(&repo.root, "HEAD")?.head != repo.head {
            return Err("HEAD changed during verification; rerun repair".into());
        }
        for (path, edit) in &edits {
            if read_source(&repo.root, path)? != edit.original {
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

fn read_source(root: &Path, path: &Path) -> Result<String, String> {
    let absolute = root.join(path);
    if fs::canonicalize(&absolute).map_err(|e| e.to_string())? != absolute {
        return Err(format!("{} traverses a symbolic link", path.display()));
    }
    fs::read_to_string(&absolute).map_err(|e| format!("read {}: {e}", path.display()))
}
