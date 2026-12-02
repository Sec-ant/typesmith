//! Run the project checker and preserve its complete, location-aware diagnostics.

use crate::model::Diagnostic;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectConfig {
    #[serde(default)]
    files: Vec<PathBuf>,
    compiler_options: OutputOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutputOptions {
    generate_trace: Option<String>,
    generate_cpu_profile: Option<String>,
}

impl ProjectConfig {
    fn checkable(&self, project: &Path) -> Result<(), String> {
        if self.files.is_empty() {
            return Err(format!(
                "{} selects no root files; use --project to select a tsconfig with source files",
                project.display()
            ));
        }
        if self.compiler_options.generate_trace.is_some()
            || self.compiler_options.generate_cpu_profile.is_some()
        {
            return Err(format!(
                "{} enables compiler trace or CPU profile output; select a project without these file outputs",
                project.display()
            ));
        }
        Ok(())
    }
}

pub(super) fn check(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Vec<Diagnostic>, String> {
    let run = |extra: &[&str], build_info: Option<&Path>| {
        let mut command = Command::new(executable);
        command
            .current_dir(root)
            .arg("--project")
            .arg(project)
            .args(["--pretty", "false", "--locale", "en"])
            .args(extra);
        if let Some(path) = build_info {
            command.arg("--tsBuildInfoFile").arg(path);
        }
        command.output().map_err(|error| {
            format!(
                "could not run {} for {}: {error}",
                executable.display(),
                project.display()
            )
        })
    };
    // Use the compiler's expanded configuration to support JSONC, extends, and globs.
    // A solution config can otherwise return status 0 without checking its references.
    let expanded = run(&["--showConfig"], None)?;
    if !expanded.status.success() || !expanded.stderr.is_empty() {
        return Err(failure(&expanded));
    }
    let config: ProjectConfig = serde_json::from_slice(&expanded.stdout).map_err(|error| {
        format!("expected a JSON project configuration from tsrs --showConfig: {error}")
    })?;
    config.checkable(project)?;
    let scratch =
        tempfile::tempdir().map_err(|error| format!("create checker scratch: {error}"))?;
    // --noEmit alone still writes (and reuses) .tsbuildinfo for composite projects.
    let output = run(
        &[
            "--noEmit",
            "--noCheck",
            "false",
            "--diagnostics",
            "false",
            "--extendedDiagnostics",
            "false",
            "--listFiles",
            "false",
            "--explainFiles",
            "false",
            "--traceResolution",
            "false",
        ],
        Some(&scratch.path().join("check.tsbuildinfo")),
    )?;
    if !output.stderr.is_empty() || !matches!(output.status.code(), Some(0..=2)) {
        return Err(failure(&output));
    }
    let stdout = std::str::from_utf8(&output.stdout)
        .map_err(|error| format!("invalid UTF-8 in tsrs output: {error}"))?;
    let diagnostics = parse_diagnostics(stdout, root)?;
    if output.status.success() != diagnostics.is_empty() {
        return Err(failure(&output));
    }
    Ok(diagnostics)
}

fn failure(output: &Output) -> String {
    format!(
        "tsrs exited with {}: {}{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    )
}

fn parse_diagnostics(text: &str, root: &Path) -> Result<Vec<Diagnostic>, String> {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        if let Some(diagnostic) = parse_header(line, root) {
            diagnostics.push(diagnostic);
        } else if line.starts_with(char::is_whitespace)
            && let Some(previous) = diagnostics.last_mut()
        {
            previous.message.push('\n');
            previous.message.push_str(line);
        } else {
            return Err(format!("unrecognized tsrs diagnostic output: {line}"));
        }
    }
    Ok(diagnostics)
}

fn parse_header(line: &str, root: &Path) -> Option<Diagnostic> {
    let (file, row, column, body) = if let Some(body) = line.strip_prefix("error TS") {
        (None, None, None, body)
    } else {
        let (location, body) = line.split_once("): error TS")?;
        let (file, position) = location.rsplit_once('(')?;
        let (row, column) = position.split_once(',')?;
        let row = row.parse::<usize>().ok().filter(|row| *row > 0)?;
        let column = column.parse::<usize>().ok().filter(|column| *column > 0)?;
        let path = Path::new(file);
        (
            Some(path.strip_prefix(root).unwrap_or(path).to_owned()),
            Some(row),
            Some(column),
            body,
        )
    };
    let (code, message) = body.split_once(": ")?;
    Some(Diagnostic {
        file,
        line: row,
        column,
        code: code.parse().ok()?,
        message: message.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_with_references_must_select_their_own_roots() {
        let path = Path::new("tsconfig.json");
        let project = |files: &[&str]| {
            serde_json::from_value::<ProjectConfig>(serde_json::json!({
                "files": files, "compilerOptions": {}, "references": [{"path":"./lib"}]
            }))
            .unwrap()
            .checkable(path)
        };
        assert!(project(&["app.ts"]).is_ok());
        assert!(project(&[]).is_err());
    }

    #[test]
    fn preserves_global_errors_and_chained_messages() {
        let mut diagnostics = parse_diagnostics(
            "error TS6053: No inputs.\r\nsrc/(a, b).ts(1,21): error TS2322: Type differs.\r\n  Property 'x' is missing.\r\n",
            Path::new("."),
        )
        .unwrap();
        let located = diagnostics.pop().unwrap();
        assert_eq!(located.file.as_deref(), Some(Path::new("src/(a, b).ts")));
        assert_eq!((located.line, located.column), (Some(1), Some(21)));
        assert_eq!(located.message, "Type differs.\n  Property 'x' is missing.");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].file, None);
        assert_eq!(diagnostics[0].code, 6053);
    }

    #[test]
    fn rejects_truncated_or_unrecognized_output() {
        for line in [
            "Found zero errors",
            "src/a.ts(0,10): error TS2322: Cannot locate",
            "error TS2322: Type differs.\nchecker crashed",
        ] {
            assert!(parse_diagnostics(line, Path::new(".")).is_err());
        }
    }
}
