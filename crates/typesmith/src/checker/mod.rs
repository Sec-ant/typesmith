//! Run the project checker and preserve its complete, location-aware diagnostics.

use crate::model::Diagnostic;
mod project;

use project::ProjectConfig;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub(super) fn resolve_executable(directory: &Path, executable: &Path) -> Result<PathBuf, String> {
    if executable.components().count() > 1 {
        directory
            .join(executable)
            .canonicalize()
            .map_err(|error| format!("open checker {}: {error}", executable.display()))
    } else {
        Ok(executable.to_owned())
    }
}

pub(super) struct CheckReport {
    pub(super) diagnostics: Vec<Diagnostic>,
    pub(super) roots: BTreeSet<PathBuf>,
    pub(super) external_roots: bool,
}

pub(super) fn inspect(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<CheckReport, String> {
    let (config, diagnostics) = run_check(executable, root, project)?;
    let (roots, external_roots) = config.scope(root, project)?;
    Ok(CheckReport {
        diagnostics,
        roots,
        external_roots,
    })
}

pub(super) fn check(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Vec<Diagnostic>, String> {
    Ok(run_check(executable, root, project)?.1)
}

fn command(executable: &Path, root: &Path, project: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.current_dir(root)
        .arg("--project")
        .arg(project)
        .args(["--pretty", "false", "--locale", "en"]);
    cmd
}

fn output(cmd: &mut Command, project: &Path) -> Result<Output, String> {
    cmd.output().map_err(|error| {
        format!(
            "could not run {} for {}: {error}",
            cmd.get_program().to_string_lossy(),
            project.display()
        )
    })
}

fn run_check(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<(ProjectConfig, Vec<Diagnostic>), String> {
    // Use the compiler's expanded configuration to support JSONC, extends, and globs.
    // A solution config can otherwise return status 0 without checking its references.
    let expanded = output(
        command(executable, root, project).arg("--showConfig"),
        project,
    )?;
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
    let output = output(
        command(executable, root, project)
            .args([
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
                "--tsBuildInfoFile",
            ])
            .arg(scratch.path().join("check.tsbuildinfo")),
        project,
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
    let config_path = project::config_path(root, project);
    if diagnostics.iter().any(|d| {
        // These codes specifically identify an invalid compiler option or option combination.
        matches!(
            d.code,
            5023 | 5024 | 5052 | 5069 | 5095 | 5109 | 5110 | 6046 | 6266
        ) || d
            .file
            .as_ref()
            .is_some_and(|path| root.join(path) == config_path)
    }) {
        return Err(failure(&output));
    }
    Ok((config, diagnostics))
}

/// List an already-inspected project's inputs, including the original spelling
/// of a symlink that participates in module resolution and its physical target.
pub(super) fn source_files(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<BTreeSet<PathBuf>, String> {
    let listing = output(
        command(executable, root, project).args([
            "--listFilesOnly",
            "--noEmit",
            "--traceResolution",
            "false",
            "--diagnostics",
            "false",
            "--extendedDiagnostics",
            "false",
            "--explainFiles",
            "false",
        ]),
        project,
    )?;
    if !listing.status.success() || !listing.stderr.is_empty() {
        return Err(failure(&listing));
    }
    let text =
        std::str::from_utf8(&listing.stdout).map_err(|e| format!("invalid TSRS file list: {e}"))?;
    let physical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut files = BTreeSet::new();
    for line in text.lines() {
        let original = root.join(line);
        let resolved = original
            .canonicalize()
            .map_err(|e| format!("resolve TSRS input {line}: {e}"))?;
        if !resolved.is_file() {
            return Err(format!("expected a file in TSRS program listing: {line}"));
        }
        if let Ok(logical) = original
            .strip_prefix(root)
            .or_else(|_| original.strip_prefix(&physical_root))
        {
            files.insert(logical.to_owned());
        }
        files.insert(
            resolved
                .strip_prefix(&physical_root)
                .unwrap_or(&resolved)
                .to_owned(),
        );
    }
    if files.is_empty() {
        return Err("TSRS returned an empty program listing for a project with roots".into());
    }
    Ok(files)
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
    #[ignore = "requires TSRS; just replay supplies the pinned executable"]
    fn distinguishes_configured_roots_from_transitive_sources_and_unused_files() {
        use std::fs;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        let package = root.join("pkg");
        fs::create_dir_all(&package).unwrap();
        let external = tmp.path().join("outside.d.ts");
        fs::write(&external, "export declare const outside: number;").unwrap();
        fs::write(package.join("config.json"),
            r#"{"compilerOptions":{"types":[],"lib":["es5"],"module":"esnext","moduleResolution":"bundler"},
                "files":["./entry.ts","../../outside.d.ts"]}"#).unwrap();
        fs::write(package.join("entry.ts"), "export {x} from './imported';").unwrap();
        fs::write(package.join("imported.ts"), "export const x = 1;").unwrap();
        fs::write(package.join("unused.ts"), "export const y = 2;").unwrap();
        let executable =
            PathBuf::from(std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into()));
        let project = Path::new("pkg/config.json");
        let report = inspect(&executable, &root, project).unwrap();
        assert!(report.diagnostics.is_empty());
        assert!(report.external_roots);
        assert_eq!(
            report.roots,
            BTreeSet::from([
                PathBuf::from("pkg/entry.ts"),
                external.canonicalize().unwrap()
            ])
        );
        let files = source_files(&executable, &root, project).unwrap();
        assert!(files.contains(Path::new("pkg/imported.ts")));
        assert!(!files.contains(Path::new("pkg/unused.ts")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("imported.ts", package.join("shadow.ts")).unwrap();
            fs::write(package.join("entry.ts"), "export {x} from './shadow';").unwrap();
            let files = source_files(&executable, &root, project).unwrap();
            assert!(files.contains(Path::new("pkg/shadow.ts")));
            assert!(files.contains(Path::new("pkg/imported.ts")));
        }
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
