//! Evidence-based repair of TypeScript imports after a Git merge.
#![warn(missing_docs)]

mod checker;
mod git;
mod model;
mod ops;
mod recovery;
mod rewrite;

pub use model::Diagnostic;
pub use ops::{RepairOptions, RepairOutcome, repair};
