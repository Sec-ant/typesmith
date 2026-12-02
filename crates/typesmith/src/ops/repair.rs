use crate::{
    checker,
    engine::{self, Target},
    git::Repository,
    model::RepairOutcome,
};
use std::path::PathBuf;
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
    /// Apply the verified patch to the working tree. Give Typesmith exclusive edit
    /// access to the target files for the duration of the write.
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

/// Check the selected revision and use merge history to repair supported import and
/// object-literal errors. Verify the full edit set in an isolated copy before writing.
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
    let project = super::project_path(&repo, &options.directory, &options.project)?;
    let checker = checker::resolve_executable(&options.directory, &options.checker)?;
    let target = if options.write {
        Target::Worktree
    } else {
        Target::Preview
    };
    engine::verify(&repo, &project, &checker, target)
}
