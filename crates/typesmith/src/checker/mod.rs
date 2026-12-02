//! Run the project checker and preserve its complete, location-aware diagnostics.

use crate::model::Diagnostic;
mod diagnostics;
use diagnostics::{parse_diagnostics, parse_header, repeats_error};
mod inputs;
mod project;
mod protocol;
mod provenance;
mod rename;
mod solution;
pub(super) use rename::{Site, symbol_edit};
mod trace;

use project::ProjectConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub(super) fn config_inputs(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Option<BTreeSet<PathBuf>>, String> {
    provenance::config_inputs(executable, root, project)
}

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
    pub(super) verbatim_module_syntax: bool,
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
        verbatim_module_syntax: config.verbatim_module_syntax(),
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

fn expand(executable: &Path, root: &Path, project: &Path) -> Result<Output, String> {
    output(
        command(executable, root, project).arg("--showConfig"),
        project,
    )
}

pub(super) fn configuration<T: serde::de::DeserializeOwned>(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<T, String> {
    let expanded = expand(executable, root, project)?;
    if !expanded.status.success() || !expanded.stderr.is_empty() {
        return Err(failure(&expanded));
    }
    serde_json::from_slice(&expanded.stdout).map_err(|error| {
        format!("expected a JSON project configuration from tsrs --showConfig: {error}")
    })
}

/// Return the change reported by the compiler when potential config inputs have
/// been removed. A failed process or an unrecognized response remains an error.
pub(super) fn configuration_change(
    executable: &Path,
    root: &Path,
    project: &Path,
    previous: &serde_json::Value,
) -> Result<Option<String>, String> {
    let reported = |process: &Output| -> Result<Option<String>, String> {
        if !process.stderr.is_empty() || !matches!(process.status.code(), Some(0..=2)) {
            return Err(failure(process));
        }
        if process.status.success() {
            return Ok(None);
        }
        String::from_utf8_lossy(&process.stdout)
            .lines()
            .find(|line| parse_header(line, root).is_some())
            .map(|line| Some(line.to_owned()))
            .ok_or_else(|| failure(process))
    };
    let expanded = expand(executable, root, project)?;
    if let Some(error) = reported(&expanded)? {
        return Ok(Some(error));
    }
    let parsed: ProjectConfig =
        serde_json::from_slice(&expanded.stdout).map_err(|e| e.to_string())?;
    if let Err(error) = parsed.checkable(project) {
        return Ok(Some(error));
    }
    // --showConfig can succeed despite an unreadable nested extends target,
    // including when every option it supplied has already been overridden.
    let list = list_output(executable, root, project, false)?;
    if let Some(error) = reported(&list)? {
        return Ok(Some(error));
    }
    let text = std::str::from_utf8(&list.stdout).map_err(|e| e.to_string())?;
    program_files(root, text)?;
    let updated: serde_json::Value =
        serde_json::from_slice(&expanded.stdout).map_err(|e| e.to_string())?;
    Ok((previous != &updated).then(|| "the expanded configuration changed".into()))
}

fn checked_config(executable: &Path, root: &Path, project: &Path) -> Result<ProjectConfig, String> {
    // A solution config can return status 0 without checking its references.
    let config: ProjectConfig = configuration(executable, root, project)?;
    config.checkable(project)?;
    Ok(config)
}

fn is_json(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| e == "json" || e == "jsonc")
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
            "--diagnostics",
            "false",
            "--extendedDiagnostics",
            "false",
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
    repeats_error(&list, root, errors, false)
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
            )?)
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

fn list_output(
    executable: &Path,
    root: &Path,
    project: &Path,
    explain: bool,
) -> Result<Output, String> {
    output(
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
    )
}

fn listing(
    executable: &Path,
    root: &Path,
    project: &Path,
    explain: bool,
) -> Result<String, String> {
    let listing = list_output(executable, root, project, explain)?;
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
    program_files(root, &text)
}

fn program_files(root: &Path, text: &str) -> Result<BTreeSet<PathBuf>, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unchanged_options_require_a_valid_successful_program_listing() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let checker = root.join("checker");
        let project = Path::new("tsconfig.json");
        let expanded = serde_json::json!({"files":["entry.ts"],"compilerOptions":{}});
        fs::write(root.join(project), expanded.to_string()).unwrap();
        fs::write(root.join("entry.ts"), "").unwrap();
        fs::write(&checker, "#!/bin/sh\nfor arg do case \"$arg\" in --showConfig) cat tsconfig.json; exit 0;; --listFilesOnly) cat listing; exit 0;; esac; done\nexit 1\n").unwrap();
        fs::set_permissions(&checker, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(root.join("listing"), "file listing unavailable\n").unwrap();
        assert!(configuration_change(&checker, root, project, &expanded).is_err());
        fs::write(root.join("listing"), "entry.ts\n").unwrap();
        assert_eq!(
            configuration_change(&checker, root, project, &expanded).unwrap(),
            None
        );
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
}
