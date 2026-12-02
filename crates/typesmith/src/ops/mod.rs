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
    let directory = directory
        .canonicalize()
        .map_err(|e| format!("open {}: {e}", directory.display()))?;
    let path = directory.join(project);
    let path = if path.is_dir() {
        path.join("tsconfig.json")
    } else {
        path
    };
    let physical = std::fs::canonicalize(&path)
        .map_err(|e| format!("open project {}: {e}", project.display()))?;
    let relative = physical
        .strip_prefix(&repo.root)
        .map_err(|_| "project must be inside the repository")?;
    // Preserve an in-tree symlink in the requested name. A clean checkout
    // needs that directory entry as well as its physical config file.
    Ok(path
        .strip_prefix(&repo.root)
        .ok()
        .filter(|logical| crate::git::safe_relative(logical))
        .unwrap_or(relative)
        .to_owned())
}
