//! Render workflow outcomes for terminal and CI callers.

use std::process::ExitCode;
use typesmith::{Diagnostic, RepairOutcome, ValidateOutcome};

pub(super) fn validation(outcome: &ValidateOutcome, json: bool) -> Result<ExitCode, String> {
    if json {
        println!(
            "{}",
            serde_json::to_string(outcome).map_err(|e| e.to_string())?
        );
    }
    match outcome {
        ValidateOutcome::Valid => Ok(ExitCode::SUCCESS),
        ValidateOutcome::Invalid { diagnostics } => {
            if !json {
                report_diagnostics(diagnostics);
            }
            Ok(ExitCode::FAILURE)
        }
    }
}

pub(super) fn repair(outcome: &RepairOutcome, check: bool, json: bool, write: bool) -> ExitCode {
    match outcome {
        RepairOutcome::Clean => ExitCode::SUCCESS,
        RepairOutcome::Repaired { patch, .. } => {
            if !json && !write && !check {
                print!("{patch}");
            }
            ExitCode::from(u8::from(check))
        }
        RepairOutcome::Unresolved {
            reason,
            diagnostics,
            candidate_diagnostics,
        } => {
            if !json {
                eprintln!("{reason}");
                report_diagnostics(diagnostics);
                if !candidate_diagnostics.is_empty() {
                    eprintln!("Errors in the proposed edit:");
                    report_diagnostics(candidate_diagnostics);
                }
            }
            ExitCode::FAILURE
        }
    }
}

fn report_diagnostics(diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        if let Some(path) = &diagnostic.file {
            eprint!("{}", path.display());
            if let (Some(line), Some(column)) = (diagnostic.line, diagnostic.column) {
                eprint!("({line},{column})");
            }
            eprint!(": ");
        }
        eprintln!("TS{}: {}", diagnostic.code, diagnostic.message);
    }
}
