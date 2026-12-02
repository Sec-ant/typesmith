//! Command-line entry point for repairing TypeScript merge regressions.

use std::{path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use typesmith::{RepairOptions, RepairOutcome, repair};

#[derive(Parser)]
#[command(
    name = "typesmith",
    version,
    about = "Repair TypeScript regressions after a Git merge"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Diagnose a committed merge and preview a verified repair.
    Repair(RepairArgs),
}

#[derive(Args)]
struct RepairArgs {
    /// Revision to inspect. It must name the checked-out commit.
    #[arg(value_name = "REF", default_value = "HEAD")]
    revision: String,

    /// TypeScript project configuration, relative to the current directory.
    #[arg(short, long, default_value = "tsconfig.json", value_name = "FILE")]
    project: PathBuf,

    /// TSRS executable on PATH, or an explicit executable path.
    #[arg(long, default_value = "tsrs", value_name = "EXE")]
    checker: PathBuf,

    /// Print a unified diff (the default).
    #[arg(long, group = "mode")]
    diff: bool,

    /// Exit 1 when the merge needs a repair.
    #[arg(long, group = "mode")]
    check: bool,

    /// Apply the verified repair to the working tree.
    #[arg(short, long, group = "mode")]
    write: bool,

    /// Print the structured outcome, including compiler diagnostics.
    #[arg(long)]
    json: bool,
}

fn run(args: &RepairArgs) -> Result<ExitCode, String> {
    let options = RepairOptions {
        directory: std::env::current_dir().map_err(|e| e.to_string())?,
        project: args.project.clone(),
        revision: args.revision.clone(),
        checker: args.checker.clone(),
        write: args.write,
    };
    let outcome = repair(&options)?;
    if args.json {
        println!(
            "{}",
            serde_json::to_string(&outcome).map_err(|e| e.to_string())?
        );
    }
    match outcome {
        RepairOutcome::Clean => Ok(ExitCode::SUCCESS),
        RepairOutcome::Repaired { patch, .. } => {
            if !args.json && !args.write && !args.check {
                print!("{patch}");
            }
            Ok(ExitCode::from(u8::from(args.check)))
        }
        RepairOutcome::Unresolved {
            reason,
            diagnostics,
        } => {
            if !args.json {
                eprintln!("{reason}");
                for diagnostic in diagnostics {
                    if let Some(path) = diagnostic.file {
                        eprint!("{}", path.display());
                        if let (Some(line), Some(column)) = (diagnostic.line, diagnostic.column) {
                            eprint!("({line},{column})");
                        }
                        eprint!(": ");
                    }
                    eprintln!("TS{}: {}", diagnostic.code, diagnostic.message);
                }
            }
            Ok(ExitCode::FAILURE)
        }
    }
}

fn main() -> ExitCode {
    let Command::Repair(args) = Cli::parse().command;
    match run(&args) {
        Ok(code) => code,
        Err(message) => {
            if args.json {
                eprintln!(
                    "{}",
                    serde_json::json!({"status": "error", "message": message})
                );
            } else {
                eprintln!("typesmith: {message}");
            }
            ExitCode::from(2)
        }
    }
}
