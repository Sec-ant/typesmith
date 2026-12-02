//! Run TSRS's native incremental solution builder across project references.
use super::{
    command, failure, inherited_config_error, is_json, output, parse_diagnostics, repeats_error,
};
use crate::model::Diagnostic;
use std::{path::Path, process::Command};

fn build(executable: &Path, root: &Path, project: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.current_dir(root)
        .env_remove("PWD")
        .arg("--build")
        .arg(root.join(project))
        .args([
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
        .filter(|d| d.file.as_ref().is_none_or(|p| p == project || is_json(p)))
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
        if inherited_config_error(executable, root, config, errors)? {
            return Ok(true);
        }
        if ambiguous.iter().any(|d| d.file.is_none()) {
            let listing = output(
                command(executable, root, config).args([
                    "--listFilesOnly",
                    "--diagnostics",
                    "false",
                    "--extendedDiagnostics",
                    "false",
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
            if repeats_error(&listing, root, errors, true)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn run(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Vec<Diagnostic>, String> {
    if !project.as_os_str().as_encoded_bytes().ends_with(b".json") {
        return Err(format!(
            "native --build expects a directory or a config filename ending in .json: {}",
            project.display()
        ));
    }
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
