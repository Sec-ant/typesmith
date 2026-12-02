//! Run TSRS's native incremental solution builder across project references.
use super::{command, failure, output, parse_diagnostics, parse_header};
use crate::model::Diagnostic;
use std::{path::Path, process::Command};

fn build(executable: &Path, root: &Path, project: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.current_dir(root).arg("--build").arg(project).args([
        "--locale",
        "en",
        "--pretty",
        "false",
        "--traceResolution",
        "false",
        "--diagnostics",
        "false",
        "--extendedDiagnostics",
        "false",
        "--explainFiles",
        "false",
        "--listFiles",
        "false",
        "--listEmittedFiles",
        "false",
    ]);
    cmd
}

// Most diagnostics identify a source file. Only ambiguous global or JSON
// diagnostics require enumerating the build graph and checking compiler options.
fn configuration_failed(
    executable: &Path,
    root: &Path,
    project: &Path,
    errors: &[Diagnostic],
) -> Result<bool, String> {
    if errors
        .iter()
        .any(|d| matches!(d.code, 5012 | 5033 | 5055 | 5056 | 5083 | 6377))
    {
        return Ok(true);
    }
    let ambiguous: Vec<_> = errors
        .iter()
        .filter(|d| {
            d.file.as_ref().is_none_or(|p| {
                p == project || p.extension().is_some_and(|e| e == "json" || e == "jsonc")
            })
        })
        .collect();
    if ambiguous.is_empty() {
        return Ok(false);
    }

    let graph = output(
        build(executable, root, project).args(["--dry", "--verbose"]),
        project,
    )?;
    if !graph.status.success() || !graph.stderr.is_empty() {
        return Ok(true);
    }
    let text = std::str::from_utf8(&graph.stdout).map_err(|e| e.to_string())?;
    let mut configs = text
        .lines()
        .skip_while(|line| !line.trim_end().ends_with(" - Projects in this build:"))
        .skip(1)
        .map_while(|line| line.strip_prefix("    * "))
        .peekable();
    if configs.peek().is_none() {
        return Err("TSRS did not list the projects in its build graph".into());
    }
    for path in configs {
        let config = Path::new(path);
        if ambiguous.iter().any(|d| d.file.as_deref() == Some(config)) {
            return Ok(true);
        }
        let listing = output(
            command(executable, root, config).args([
                "--listFilesOnly",
                "--traceResolution",
                "false",
                "--explainFiles",
                "false",
            ]),
            config,
        )?;
        if !listing.stderr.is_empty() || !matches!(listing.status.code(), Some(0..=2)) {
            return Err(failure(&listing));
        }
        if !listing.status.success()
            && String::from_utf8_lossy(&listing.stdout)
                .lines()
                .filter_map(|line| parse_header(line, root))
                .any(|error| {
                    ambiguous.iter().any(|d| {
                        d.code == error.code
                            && d.message.lines().next() == error.message.lines().next()
                    })
                })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn run(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Vec<Diagnostic>, String> {
    let result = output(&mut build(executable, root, project), project)?;
    if !result.stderr.is_empty() || !matches!(result.status.code(), Some(0..=2)) {
        return Err(failure(&result));
    }
    let text = std::str::from_utf8(&result.stdout)
        .map_err(|e| format!("invalid TSRS build output: {e}"))?;
    let errors = parse_diagnostics(text, root)?;
    if result.status.success() != errors.is_empty()
        || (!errors.is_empty() && configuration_failed(executable, root, project, &errors)?)
    {
        return Err(failure(&result));
    }
    Ok(errors)
}
