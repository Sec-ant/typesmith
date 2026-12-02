use std::path::PathBuf;

use serde::Serialize;

/// A TypeScript compiler diagnostic. Project file locations are relative to the Git root.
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
