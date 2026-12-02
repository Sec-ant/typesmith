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
    /// Build this project and its references, emitting the configured compiler outputs.
    /// The default checks a single project's roots without emitting files.
    pub build: bool,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            directory: ".".into(),
            project: "tsconfig.json".into(),
            checker: "tsrs".into(),
            build: false,
        }
    }
}

/// Result of checking a TypeScript project or building its reference graph.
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
/// In build mode, TSRS traverses project references and writes configured compiler outputs.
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
    let project = project.strip_prefix(&root).unwrap_or(&project);
    let mut diagnostics = if options.build {
        checker::build(&executable, &root, project)?
    } else {
        checker::check(&executable, &root, project)?
    };
    if diagnostics.is_empty() {
        Ok(ValidateOutcome::Valid)
    } else {
        diagnostics.sort();
        Ok(ValidateOutcome::Invalid { diagnostics })
    }
}
