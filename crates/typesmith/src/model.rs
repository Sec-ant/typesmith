use std::path::PathBuf;

use serde::Serialize;

/// A TypeScript compiler diagnostic. Project file locations are relative to the checker’s working directory.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Serialize)]
pub struct Diagnostic {
    /// Project source path, when supplied by the checker.
    pub file: Option<PathBuf>,
    /// One-based source line.
    pub line: Option<usize>,
    /// One-based UTF-16 column.
    pub column: Option<usize>,
    /// Numeric TypeScript diagnostic code, such as 2307.
    pub code: u32,
    /// The compiler's explanation.
    pub message: String,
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
        /// Errors from the edited preview, if it failed verification.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        candidate_diagnostics: Vec<Diagnostic>,
    },
}

/// Encode Git conflict names losslessly. A non-UTF-8 path uses its raw bytes.
pub(super) fn serialize_paths<S: serde::Serializer>(
    paths: &[PathBuf],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut sequence = serializer.serialize_seq(Some(paths.len()))?;
    for path in paths {
        if let Some(name) = path.to_str() {
            sequence.serialize_element(name)?;
        } else {
            sequence.serialize_element(
                &serde_json::json!({"bytes": path.as_os_str().as_encoded_bytes()}),
            )?;
        }
    }
    sequence.end()
}
