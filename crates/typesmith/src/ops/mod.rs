//! Public project workflows.
mod merge;
mod repair;
mod validate;

use crate::git::Repository;
pub use merge::{MergeOptions, MergeOutcome, merge};
pub use repair::{RepairOptions, repair};
use std::path::{Path, PathBuf};
pub use validate::{ValidateOptions, ValidateOutcome, validate};

fn project_path(repo: &Repository, directory: &Path, project: &Path) -> Result<PathBuf, String> {
    let path = directory.join(project);
    let path = if path.is_dir() {
        path.join("tsconfig.json")
    } else {
        path
    };
    let path = std::fs::canonicalize(path)
        .map_err(|e| format!("open project {}: {e}", project.display()))?;
    path.strip_prefix(&repo.root)
        .map(Path::to_owned)
        .map_err(|_| "project must be inside the repository".into())
}
