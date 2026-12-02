//! Check a project against its installed TypeScript declarations and compiler options.

use std::path::PathBuf;

use serde::Serialize;

use crate::{checker, model::Diagnostic};

/// Inputs for a standalone TypeScript project check.
pub struct ValidateOptions {
    /// Working directory for the checker and the base for relative paths.
    pub directory: PathBuf,
    /// Project config file or a directory containing tsconfig.json.
    pub project: PathBuf,
    /// TSRS executable name on PATH, or a path relative to the working directory.
    pub checker: PathBuf,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            directory: ".".into(),
            project: "tsconfig.json".into(),
            checker: "tsrs".into(),
        }
    }
}

/// Result of checking the root files selected by one TypeScript project.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ValidateOutcome {
    /// The compiler reported zero errors.
    Valid,
    /// The checker found errors in the selected project.
    Invalid {
        /// Diagnostics with paths relative to the checker's working directory.
        diagnostics: Vec<Diagnostic>,
    },
}

/// Type-check the selected project. The directory may be outside a Git repository.
///
/// Configuration and checker failures return an error. A completed check with type
/// errors returns an invalid outcome containing the compiler's diagnostics.
///
/// ```no_run
/// use typesmith::{ValidateOptions, ValidateOutcome, validate};
///
/// if let ValidateOutcome::Invalid { diagnostics } = validate(&ValidateOptions::default())? {
///     for error in diagnostics {
///         eprintln!("TS{}: {}", error.code, error.message);
///     }
/// }
/// # Ok::<(), String>(())
/// ```
pub fn validate(options: &ValidateOptions) -> Result<ValidateOutcome, String> {
    let root = options
        .directory
        .canonicalize()
        .map_err(|error| format!("open {}: {error}", options.directory.display()))?;
    let executable = checker::resolve_executable(&root, &options.checker)?;
    let project = root
        .join(&options.project)
        .canonicalize()
        .map_err(|error| format!("open project {}: {error}", options.project.display()))?;
    let project = if project.is_dir() {
        project.join("tsconfig.json")
    } else {
        project
    };
    let mut diagnostics = checker::check(
        &executable,
        &root,
        project.strip_prefix(&root).unwrap_or(&project),
    )?;
    if diagnostics.is_empty() {
        Ok(ValidateOutcome::Valid)
    } else {
        diagnostics.sort();
        Ok(ValidateOutcome::Invalid { diagnostics })
    }
}
