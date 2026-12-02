//! Run the project checker and preserve its complete, location-aware diagnostics.

use crate::model::Diagnostic;
mod inputs;
mod project;
mod rename;
mod solution;
pub(super) use rename::{Site, symbol_edit};
mod trace;

use project::ProjectConfig;
use std::collections::{BTreeMap, BTreeSet};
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

pub(super) fn build(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Vec<Diagnostic>, String> {
    solution::run(executable, root, project)
}

fn command(executable: &Path, root: &Path, project: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.current_dir(root)
        // Use the actual cwd even when TMPDIR or the user's shell uses a symlink.
        .env_remove("PWD")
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

fn checked_config(executable: &Path, root: &Path, project: &Path) -> Result<ProjectConfig, String> {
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
    Ok(config)
}

fn is_json(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| e == "json" || e == "jsonc")
}

fn repeats_error(list: &Output, root: &Path, errors: &[Diagnostic], global: bool) -> bool {
    String::from_utf8_lossy(&list.stdout)
        .lines()
        .filter_map(|line| parse_header(line, root))
        .any(|observed| {
            observed.file.is_none() == global
                && errors.iter().any(|d| {
                    d.code == observed.code
                        && d.file == observed.file
                        && d.message.lines().next() == observed.message.lines().next()
                })
        })
}

// The compiler's source list also reports syntax errors in imported JSON.
// An empty program inheriting the same config distinguishes settings (including
// extends chains) from JSON modules even when the same file serves both roles.
fn inherited_config_error(
    exe: &Path,
    root: &Path,
    project: &Path,
    errors: &[Diagnostic],
) -> Result<bool, String> {
    if !errors
        .iter()
        .any(|d| d.file.as_deref().is_some_and(is_json))
    {
        return Ok(false);
    }
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let config = temp.path().join("project.json");
    let extends = root.join(project);
    let spec = serde_json::json!({"extends": extends.to_str().ok_or("non-UTF-8 project config path")?,
        "compilerOptions":{"types":[]},"files":["empty.ts"],"include":[],"references":[]});
    std::fs::write(&config, spec.to_string()).map_err(|e| e.to_string())?;
    std::fs::write(temp.path().join("empty.ts"), "").map_err(|e| e.to_string())?;
    let list = output(
        command(exe, root, &config).args([
            "--listFilesOnly",
            "--traceResolution",
            "false",
            "--explainFiles",
            "false",
        ]),
        &config,
    )?;
    if !list.stderr.is_empty() || !matches!(list.status.code(), Some(0..=2)) {
        return Err(failure(&list));
    }
    Ok(!list.status.success() && repeats_error(&list, root, errors, false))
}

/// Resolve the requested importer/specifier pairs in a single TSRS trace.
/// Unresolved, ambiguous and externally resolved modules have no entry.
pub(super) fn resolutions(
    executable: &Path,
    root: &Path,
    project: &Path,
    queries: &BTreeSet<(PathBuf, String)>,
) -> Result<BTreeMap<(PathBuf, String), PathBuf>, String> {
    checked_config(executable, root, project)?;
    trace::read(executable, root, project, queries)
}

fn run_check(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<(ProjectConfig, Vec<Diagnostic>), String> {
    let config = checked_config(executable, root, project)?;
    let scratch =
        tempfile::tempdir().map_err(|error| format!("create checker scratch: {error}"))?;
    // --noEmit alone still writes (and reuses) .tsbuildinfo for composite projects.
    let check_command = || {
        let mut cmd = command(executable, root, project);
        cmd.args([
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
        .arg(scratch.path().join("check.tsbuildinfo"));
        cmd
    };
    let result = output(&mut check_command(), project)?;
    if !result.stderr.is_empty() || !matches!(result.status.code(), Some(0..=2)) {
        return Err(failure(&result));
    }
    let stdout = std::str::from_utf8(&result.stdout)
        .map_err(|error| format!("invalid UTF-8 in tsrs output: {error}"))?;
    let diagnostics = parse_diagnostics(stdout, root)?;
    if result.status.success() != diagnostics.is_empty() {
        return Err(failure(&result));
    }
    let config_path = project::config_path(root, project);
    if diagnostics
        .iter()
        .any(|d| d.file.as_ref().is_some_and(|p| root.join(p) == config_path))
    {
        return Err(failure(&result));
    }
    // Inherited options can lose their diagnostic location. Listing the program
    // validates compiler options without reporting type errors such as TS2318.
    if inherited_config_error(executable, root, project, &diagnostics)?
        || (diagnostics.iter().any(|d| d.file.is_none())
            && repeats_error(
                &output(check_command().arg("--listFilesOnly"), project)?,
                root,
                &diagnostics,
                true,
            ))
    {
        return Err(failure(&result));
    }
    Ok((config, diagnostics))
}

/// Detect project inputs outside an already-inspected worktree and its mirrored installation.
pub(super) fn external_sources(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<bool, String> {
    inputs::external(executable, root, project)
}

fn listing(
    executable: &Path,
    root: &Path,
    project: &Path,
    explain: bool,
) -> Result<String, String> {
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
            if explain { "true" } else { "false" },
        ]),
        project,
    )?;
    if !listing.status.success() || !listing.stderr.is_empty() {
        return Err(failure(&listing));
    }
    String::from_utf8(listing.stdout).map_err(|e| format!("invalid TSRS file list: {e}"))
}

/// List an already-inspected project's inputs, preserving logical and physical paths.
pub(super) fn source_files(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<BTreeSet<PathBuf>, String> {
    let text = listing(executable, root, project, false)?;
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
    let parse = |file, line, column, body: &str| {
        let (code, message) = body.split_once(": ")?;
        Some(Diagnostic {
            file,
            line,
            column,
            code: code.parse().ok()?,
            message: message.to_owned(),
        })
    };
    if let Some(body) = line.strip_prefix("error TS") {
        return parse(None, None, None, body);
    }
    line.match_indices("): error TS")
        .find_map(|(offset, delimiter)| {
            let location = &line[..offset];
            let (file, position) = location.rsplit_once('(')?;
            let (row, column) = position.split_once(',')?;
            let row = row.parse::<usize>().ok().filter(|row| *row > 0)?;
            let column = column.parse::<usize>().ok().filter(|column| *column > 0)?;
            let path = Path::new(file);
            parse(
                Some(path.strip_prefix(root).unwrap_or(path).to_owned()),
                Some(row),
                Some(column),
                &line[offset + delimiter.len()..],
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_header_like_text_inside_paths_and_messages() {
        let name = "src/a): error TS b.ts";
        let message = "Cannot find module 'f(1,2): error TS2305: odd'.";
        let text = format!("{name}(1,2): error TS2307: {message}");
        let diag = parse_header(&text, Path::new(".")).unwrap();
        assert_eq!(diag.file.as_deref(), Some(Path::new(name)));
        assert_eq!(diag.code, 2307);
        assert_eq!(diag.message, message);
    }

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
