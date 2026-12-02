//! Ask the selected compiler which files it reads while expanding a tsconfig.
use super::protocol::Session;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn installed(executable: &Path) -> Option<PathBuf> {
    if executable.components().count() > 1 {
        return executable.canonicalize().ok();
    }
    env::split_paths(&env::var_os("PATH")?).find_map(|dir| dir.join(executable).canonicalize().ok())
}

// This module is shipped alongside the classic npm CLI. Only use it after
// matching the package's declared tsc entry point to the actual executable.
fn classic_typescript(binary: &Path) -> Option<PathBuf> {
    let package = binary.parent()?.parent()?;
    let meta: Value = serde_json::from_slice(&fs::read(package.join("package.json")).ok()?).ok()?;
    let entry = package.join(meta["bin"]["tsc"].as_str()?);
    if meta["name"] != "typescript" || entry.canonicalize().ok()? != binary {
        return None;
    }
    let lib = package.join("lib/typescript.js");
    lib.is_file().then_some(lib)
}

const CLASSIC_INPUTS: &str = r#"
const ts = require(process.argv[1]);
if (typeof ts.getParsedCommandLineOfConfigFile !== 'function') process.exit(3);
const reads = new Set();
const config = ts.getParsedCommandLineOfConfigFile(process.argv[2], {}, {
  ...ts.sys,
  readFile(file) {
    const text = ts.sys.readFile(file);
    if (text !== undefined) reads.add(file);
    return text;
  },
  onUnRecoverableConfigFileDiagnostic() {}
});
if (!config || config.errors.length) process.exit(3);
process.stdout.write(JSON.stringify([...reads]));
"#;

fn compiler_reads(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Option<BTreeSet<PathBuf>>, String> {
    let project = root.join(project);
    if let Some(binary) = installed(executable)
        && let Some(classic) = classic_typescript(&binary)
    {
        let output = Command::new("node")
            .arg("-e")
            .arg(CLASSIC_INPUTS)
            .arg(classic)
            .arg(&project)
            .current_dir(root)
            .output()
            .map_err(|e| format!("run installed TypeScript config reader: {e}"))?;
        if output.status.success() {
            let paths = serde_json::from_slice::<BTreeSet<PathBuf>>(&output.stdout)
                .map_err(|e| e.to_string())?;
            return Ok(Some(paths));
        }
    }
    // Custom compiler commands used for replay may only implement the CLI.
    // A version query has no project arguments or filesystem side effects.
    let version = Command::new(executable)
        .arg("--version")
        .current_dir(root)
        .output()
        .map_err(|e| e.to_string())?;
    let label = String::from_utf8_lossy(&version.stdout);
    if !version.status.success()
        || !(label.contains("tsrs") || label.trim().starts_with("Version 7."))
    {
        return Ok(None);
    }
    let mut session = Session::start(
        Command::new(executable)
            .args(["--api", "--async", "--callbacks=readFile", "--cwd"])
            .arg(root)
            .current_dir(root),
    )?;
    // The TSRS SDK names the OS fallback; TypeScript 7.0's SDK encodes it as null.
    let use_os = if label.contains("tsrs") {
        json!({"kind":"useOS"})
    } else {
        Value::Null
    };
    let mut reads = BTreeSet::new();
    let result = session.request_with(
        "parseConfigFile",
        json!({"file":project}),
        |request, params| {
            if request != "readFile" {
                return None;
            }
            reads.insert(PathBuf::from(params.as_str()?));
            Some(use_os.clone())
        },
    );
    if result.as_ref().is_ok_and(|v| {
        v["fileNames"].is_array()
            && (v.get("errors").is_none() || v["errors"].as_array().is_some_and(Vec::is_empty))
    }) && reads.contains(&project)
    {
        Ok(Some(reads))
    } else {
        Ok(None)
    }
}

// A regular UTF-8 file with no escape and no extends token has no parent.
// Requiring its exact physical path also defers any linked config to the compiler.
fn plain_config(path: &Path) -> Result<Option<String>, String> {
    if !path.is_file() || path.canonicalize().map_err(|e| e.to_string())? != path {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains(['\\', '\0'])))
}

pub(super) fn config_inputs(
    executable: &Path,
    root: &Path,
    project: &Path,
) -> Result<Option<BTreeSet<PathBuf>>, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let selected = root.join(project);
    let plain = plain_config(&selected)?;
    if plain
        .as_deref()
        .is_some_and(|config| !config.contains("extends"))
    {
        return Ok(Some([selected].into()));
    }
    if let Some(reads) = compiler_reads(executable, &root, project)? {
        return Ok(Some(reads));
    }

    // A CLI-only wrapper can certify one literal, explicitly named .json parent.
    // Leave package lookup, escaping, links, arrays and further inheritance to a compiler API.
    let Some(text) = plain.filter(|config| config.matches("extends").count() == 1) else {
        return Ok(None);
    };
    let Ok(config) = json5::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
    else {
        return Ok(None);
    };
    let Some(relative) = config["extends"]
        .as_str()
        .and_then(|s| s.strip_prefix("./"))
    else {
        return Ok(None);
    };
    if !relative.ends_with(".json")
        || !relative.split('/').all(|p| {
            !matches!(p, "" | "." | "..")
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
    {
        return Ok(None);
    }
    let parent = selected
        .parent()
        .expect("project has a directory")
        .join(relative);
    Ok(plain_config(&parent)?
        .filter(|config| !config.contains("extends"))
        .map(|_| [selected, parent].into()))
}
