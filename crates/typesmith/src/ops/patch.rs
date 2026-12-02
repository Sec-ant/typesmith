use similar::TextDiff;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Edit {
    pub(super) original: String,
    pub(super) candidate: String,
}

pub(super) type Edits = BTreeMap<PathBuf, Edit>;

fn header(prefix: &str, path: &Path) -> String {
    let name = format!(
        "{prefix}/{}",
        path.to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/")
    );
    // Git accepts C-style quoted paths, including escaped tabs and newlines.
    let mut out = String::from("\"");
    for byte in name.bytes() {
        match byte {
            b'"' | b'\\' => {
                out.push('\\');
                out.push(char::from(byte));
            }
            32..=126 => out.push(char::from(byte)),
            other => out.push_str(&format!("\\{other:03o}")),
        }
    }
    if out[1..] == name && !name.contains(' ') {
        name
    } else {
        out.push('"');
        out
    }
}

pub(super) fn unified(edits: &Edits) -> String {
    let mut patch = String::new();
    for (path, edit) in edits {
        patch.push_str(
            &TextDiff::from_lines(&edit.original, &edit.candidate)
                .unified_diff()
                .header(&header("a", path), &header("b", path))
                .to_string(),
        );
    }
    patch
}

pub(super) fn read_source(root: &Path, path: &Path) -> Result<String, String> {
    let absolute = root.join(path);
    if fs::canonicalize(&absolute).map_err(|e| e.to_string())? != absolute {
        return Err(format!("{} traverses a symbolic link", path.display()));
    }
    fs::read_to_string(&absolute).map_err(|e| format!("read {}: {e}", path.display()))
}
