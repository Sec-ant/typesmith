use crate::git::safe_relative;
use similar::TextDiff;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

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

/// Resolve an existing regular file without following links inside the worktree.
pub(super) fn checked_path(root: &Path, path: &Path) -> Result<PathBuf, String> {
    if !safe_relative(path) {
        return Err(format!(
            "expected a worktree-relative path: {}",
            path.display()
        ));
    }
    let absolute = root.join(path);
    if fs::canonicalize(&absolute).map_err(|e| format!("resolve {}: {e}", path.display()))?
        != absolute
    {
        return Err(format!("{} traverses a symbolic link", path.display()));
    }
    if !fs::metadata(&absolute)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err(format!("expected a regular file: {}", path.display()));
    }
    Ok(absolute)
}

pub(super) fn read_source(root: &Path, path: &Path) -> Result<String, String> {
    fs::read_to_string(checked_path(root, path)?)
        .map_err(|e| format!("read {}: {e}", path.display()))
}

/// Stage bytes on the target filesystem with the target file's original mode.
pub(super) fn stage(
    path: &Path,
    content: &str,
    permissions: fs::Permissions,
) -> io::Result<TempPath> {
    let mut file = NamedTempFile::new_in(path.parent().expect("worktree file has a parent"))?;
    file.write_all(content.as_bytes())?;
    file.as_file().set_permissions(permissions)?;
    Ok(file.into_temp_path())
}
