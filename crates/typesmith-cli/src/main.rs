//! Command-line entry point for TypeScript merge and repair workflows.

mod output;

use std::{path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use typesmith::{
    MergeOptions, MergeOutcome, RepairOptions, ValidateOptions, merge, repair, validate,
};

#[derive(Parser)]
#[command(
    name = "typesmith",
    version,
    about = "Check and repair TypeScript Git merges"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a project and report its compiler diagnostics.
    Validate {
        /// Build project references with their noCheck settings. Writes configured declarations, JavaScript and build info.
        #[arg(long)]
        build: bool,
        #[command(flatten)]
        options: ProjectArgs,
    },
    /// Diagnose a committed merge and preview a verified repair.
    Repair {
        /// Revision to inspect. It must name the checked-out commit.
        #[arg(value_name = "REF", default_value = "HEAD")]
        revision: String,
        /// Apply the verified repair to the working tree.
        #[arg(short, long, group = "mode")]
        write: bool,
        #[command(flatten)]
        options: RepairArgs,
    },
    /// Merge two revisions in isolation and type-check the resulting project.
    Merge {
        /// Revision to merge into ours.
        #[arg(value_name = "THEIRS")]
        theirs: String,
        /// Our side of the merge.
        #[arg(long, value_name = "REF", default_value = "HEAD")]
        ours: String,
        /// Store the verified tree in Git and print its object ID.
        #[arg(long, group = "mode")]
        write_tree: bool,
        #[command(flatten)]
        options: RepairArgs,
    },
}

#[derive(Args)]
struct ProjectArgs {
    /// TypeScript project configuration, relative to the current directory.
    #[arg(short, long, default_value = "tsconfig.json", value_name = "FILE")]
    project: PathBuf,
    /// TSRS executable on PATH, or an explicit executable path.
    #[arg(long, default_value = "tsrs", value_name = "EXE")]
    checker: PathBuf,
    /// Print the structured outcome, including compiler diagnostics.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct RepairArgs {
    #[command(flatten)]
    input: ProjectArgs,
    /// Print a unified diff for the proposed repair (the default).
    #[arg(long, group = "mode")]
    diff: bool,
    /// Exit 1 when a repair or conflict resolution is needed.
    #[arg(long, group = "mode")]
    check: bool,
}

impl Command {
    fn json(&self) -> bool {
        match self {
            Self::Repair { options, .. } | Self::Merge { options, .. } => options.input.json,
            Self::Validate { options, .. } => options.json,
        }
    }

    fn run(&self) -> Result<ExitCode, String> {
        let directory = std::env::current_dir().map_err(|e| e.to_string())?;
        match self {
            Self::Validate { options, build } => {
                let outcome = validate(&ValidateOptions {
                    directory,
                    project: options.project.clone(),
                    checker: options.checker.clone(),
                    build: *build,
                })?;
                output::validation(&outcome, options.json)
            }
            Self::Repair {
                revision,
                write,
                options,
            } => {
                let outcome = repair(&RepairOptions {
                    directory,
                    project: options.input.project.clone(),
                    revision: revision.clone(),
                    checker: options.input.checker.clone(),
                    write: *write,
                })?;
                if options.input.json {
                    println!(
                        "{}",
                        serde_json::to_string(&outcome).map_err(|e| e.to_string())?
                    );
                }
                Ok(output::repair(
                    &outcome,
                    options.check,
                    options.input.json,
                    *write,
                ))
            }
            Self::Merge {
                ours,
                theirs,
                write_tree,
                options,
            } => {
                let outcome = merge(&MergeOptions {
                    directory,
                    project: options.input.project.clone(),
                    checker: options.input.checker.clone(),
                    ours: ours.clone(),
                    theirs: theirs.clone(),
                    write_tree: *write_tree,
                })?;
                if options.input.json {
                    println!(
                        "{}",
                        serde_json::to_string(&outcome).map_err(|e| e.to_string())?
                    );
                }
                match &outcome {
                    MergeOutcome::Checked { result, tree } => {
                        if !options.input.json
                            && let Some(tree) = tree
                        {
                            println!("{tree}");
                        }
                        Ok(output::repair(
                            result,
                            options.check,
                            options.input.json,
                            *write_tree,
                        ))
                    }
                    MergeOutcome::Conflicted { paths, messages } => {
                        if !options.input.json {
                            eprintln!("Git merge conflicts:");
                            for path in paths {
                                eprintln!("{}", path.display());
                            }
                            for message in messages {
                                eprintln!("{message}");
                            }
                        }
                        Ok(ExitCode::FAILURE)
                    }
                    MergeOutcome::Incompatible { reason } => {
                        if !options.input.json {
                            eprintln!("{reason}");
                        }
                        Ok(ExitCode::FAILURE)
                    }
                }
            }
        }
    }
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    match command.run() {
        Ok(code) => code,
        Err(message) => {
            if command.json() {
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
