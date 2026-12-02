//! Check TypeScript projects, repair a checked-out merge, or validate a prospective merge tree.

mod checker;
mod engine;
mod git;
mod model;
mod ops;
mod recovery;
mod rewrite;

pub use model::{Diagnostic, RepairOutcome};
pub use ops::{
    MergeOptions, MergeOutcome, RepairOptions, ValidateOptions, ValidateOutcome, merge, repair,
    validate,
};
