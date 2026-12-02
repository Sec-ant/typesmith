use crate::{
    checker,
    engine::{self, Target},
    git::{GitMerge, Repository},
    model::RepairOutcome,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

// Resolve leading parent steps from the actual invocation directory. Remaining
// components (including project symlinks) belong to the candidate tree.
fn project_location(mut directory: PathBuf, project: &Path) -> PathBuf {
    let mut parts = project.components().peekable();
    while let Some(component) = parts.peek() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                directory.pop();
            }
            _ => break,
        }
        parts.next();
    }
    directory.join(parts.collect::<PathBuf>())
}

/// Inputs for checking a prospective merge of two Git commits.
pub struct MergeOptions {
    /// Starting directory in the source repository.
    pub directory: PathBuf,
    /// First parent, normally HEAD.
    pub ours: String,
    /// Second parent as a Git commit or branch name.
    pub theirs: String,
    /// Compiler project path, relative to the starting directory.
    pub project: PathBuf,
    /// TSRS executable on PATH or an explicit path.
    pub checker: PathBuf,
    /// Store the verified Git tree in the source repository's object database.
    pub write_tree: bool,
}

/// Outcome of building and checking a prospective Git merge.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MergeOutcome {
    /// Git produced a candidate and Typesmith checked its selected project.
    Checked {
        /// Type-check and semantic repair result, relative to the Git candidate.
        result: RepairOutcome,
        /// Exported full tree ID when requested and verification succeeded.
        tree: Option<String>,
    },
    /// Git could not merge these paths without a textual or structural conflict.
    Conflicted {
        /// Repository-relative paths requiring Git conflict resolution.
        #[serde(serialize_with = "crate::model::serialize_paths")]
        paths: Vec<PathBuf>,
        /// Git's explanations for content and structural conflicts, including directory collisions.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        messages: Vec<String>,
    },
    /// The caller's installed project inputs cannot validate this candidate.
    Incompatible {
        /// The input that requires a prepared merge checkout.
        reason: String,
    },
}

/// Build a two-parent Git merge in isolation, then check and repair the selected project.
/// An explicitly requested tree can be consumed by Git without moving a branch or staging files.
pub fn merge(options: &MergeOptions) -> Result<MergeOutcome, String> {
    let source = Repository::open(&options.directory, "HEAD")?;
    let scratch = engine::scratch(&source.root)?;
    let base_tree = match source.candidate(&options.ours, &options.theirs, scratch.path())? {
        GitMerge::Conflict { paths, messages } => {
            return Ok(MergeOutcome::Conflicted { paths, messages });
        }
        GitMerge::Submodule(path) => {
            return Ok(MergeOutcome::Incompatible {
                reason: format!(
                    "{} is a Git submodule; initialize submodules on the merged checkout and run repair there",
                    path.display()
                ),
            });
        }
        GitMerge::Ready { tree } => tree,
    };
    let candidate = source.isolated_checkout(scratch.path(), "HEAD")?;
    let here = options
        .directory
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let project = project_location(here, &options.project);
    let relative = project
        .strip_prefix(&source.root)
        .map_err(|_| "project must be inside the source repository")?;
    let project = super::project_path(&candidate, &candidate.root, relative)?;
    if let Some(reason) = engine::prepare_candidate(&source, &candidate)? {
        return Ok(MergeOutcome::Incompatible { reason });
    }
    let checker = checker::resolve_executable(&options.directory, &options.checker)?;
    let result = engine::verify(&candidate, &project, &checker, Target::Candidate)?;
    let tree = if options.write_tree {
        match &result {
            RepairOutcome::Clean => Some(source.export_tree(&candidate.root, &[])?),
            RepairOutcome::Repaired { files, .. } => {
                Some(source.export_tree(&candidate.root, files)?)
            }
            RepairOutcome::Unresolved { .. } => None,
        }
    } else {
        None
    };
    if matches!(result, RepairOutcome::Clean)
        && tree.as_ref().is_some_and(|tree| tree != &base_tree)
    {
        return Err("exported tree differs from the clean Git candidate".into());
    }
    Ok(MergeOutcome::Checked { result, tree })
}
