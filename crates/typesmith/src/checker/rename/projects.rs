//! Establish whether another project in the enclosing reference graph compiles an edit target.
use super::super::{command, output, source_files};
use serde::Deserialize;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    references: Vec<Reference>,
}

#[derive(Deserialize)]
struct Reference {
    path: PathBuf,
}

fn reference_file(directory: &Path, reference: &Path) -> PathBuf {
    let path = directory.join(reference);
    if path.as_os_str().as_encoded_bytes().ends_with(b".json") {
        path
    } else {
        path.join("tsconfig.json")
    }
}

fn config_text(bytes: &[u8]) -> Cow<'_, str> {
    let (big, body) = match bytes {
        [0xfe, 0xff, body @ ..] => (true, body),
        [0xff, 0xfe, body @ ..] => (false, body),
        _ => {
            return String::from_utf8_lossy(
                bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes),
            );
        }
    };
    let units = body.as_chunks::<2>().0.iter().map(|&u| {
        if big {
            u16::from_be_bytes(u)
        } else {
            u16::from_le_bytes(u)
        }
    });
    Cow::Owned(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

// References are local to the declaring tsconfig: TypeScript does not inherit
// them through extends. A native build solution may be any lowercase .json file beside
// its leaves. Discover reverse edges in the historical checkout before asking
// TSRS to expand only the projects connected to the edit.
fn referring_projects(root: &Path) -> Result<BTreeMap<PathBuf, Vec<PathBuf>>, String> {
    let mut reverse = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(directory) = dirs.pop() {
        for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let ty = entry.file_type().map_err(|e| e.to_string())?;
            let path = entry.path();
            if ty.is_dir() {
                if entry.file_name() != ".git" && entry.file_name() != "node_modules" {
                    dirs.push(path);
                }
                continue;
            }
            if !path.as_os_str().as_encoded_bytes().ends_with(b".json") {
                continue;
            }
            let local_file = ty.is_file()
                || (ty.is_symlink()
                    && path
                        .canonicalize()
                        .is_ok_and(|p| p.starts_with(root) && p.is_file()));
            if !local_file {
                continue;
            }
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            let text = config_text(&bytes);
            if !text.contains("references") && !text.contains(r"\u") {
                continue;
            }
            // Only edges matter here. TSRS expands and validates the connected
            // configs below; their raw optional fields can legitimately be null.
            let Ok(raw) = serde_json::from_str::<serde_json::Value>(&text)
                .or_else(|_| json5::from_str(&text))
            else {
                continue;
            };
            let Some(edges) = raw.get("references").and_then(|v| v.as_array()) else {
                continue;
            };
            for path_value in edges.iter().filter_map(|edge| edge.get("path")?.as_str()) {
                if let Ok(leaf) = reference_file(&directory, Path::new(path_value)).canonicalize() {
                    reverse.entry(leaf).or_default().push(path.clone());
                }
            }
        }
    }
    Ok(reverse)
}

pub(super) fn exclusive(
    executable: &Path,
    root: &Path,
    selected: &Path,
    targets: &BTreeSet<PathBuf>,
) -> Result<bool, String> {
    let mut pending = vec![selected.to_owned()];
    for target in targets {
        for directory in root.join(target).ancestors().skip(1) {
            for name in ["tsconfig.json", "jsconfig.json"] {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    pending.push(candidate);
                }
            }
            if directory == root {
                break;
            }
        }
    }
    let mut reverse = referring_projects(root)?;
    let mut seen = BTreeSet::new();
    while let Some(candidate) = pending.pop() {
        if candidate.is_symlink() {
            return Ok(false);
        }
        let Ok(candidate) = candidate.canonicalize() else {
            return Ok(false);
        };
        if !candidate.starts_with(root) {
            return Ok(false);
        }
        if !seen.insert(candidate.clone()) {
            continue;
        }
        pending.extend(reverse.remove(&candidate).into_iter().flatten());
        let expanded = output(
            command(executable, root, &candidate).arg("--showConfig"),
            &candidate,
        )?;
        if !expanded.status.success() || !expanded.stderr.is_empty() {
            return Ok(false);
        }
        let config: Config = serde_json::from_slice(&expanded.stdout)
            .map_err(|e| format!("invalid TSRS configuration: {e}"))?;
        for reference in config.references {
            let directory = candidate.parent().ok_or("configuration has no directory")?;
            pending.push(reference_file(directory, &reference.path));
        }
        if candidate != selected
            && !config.files.is_empty()
            && !targets.is_disjoint(&source_files(executable, root, &candidate)?)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_utf16_solutions_even_when_their_names_and_directories_differ() {
        let root = tempfile::tempdir().unwrap();
        let leaf = root.path().join("project.json");
        fs::write(&leaf, "{}").unwrap();
        let raw = "\u{feff}{/* 配置 */ \"references\":[{\"path\":\"../project.json\"}]}";
        let mut expected = Vec::new();
        for (name, big) in [("left", false), ("right", true)] {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            let path = dir.join("build.json");
            let bytes: Vec<_> = raw
                .encode_utf16()
                .flat_map(|u| {
                    if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    }
                })
                .collect();
            fs::write(&path, bytes).unwrap();
            expected.push(path);
        }
        let mut observers = referring_projects(root.path())
            .unwrap()
            .remove(&leaf.canonicalize().unwrap())
            .unwrap();
        observers.sort();
        assert_eq!(observers, expected);
    }
}
