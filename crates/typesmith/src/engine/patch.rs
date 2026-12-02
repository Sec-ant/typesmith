use crate::git::safe_relative;
use similar::TextDiff;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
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
pub(super) type Replacements = BTreeMap<(usize, usize), String>;
pub(super) type Changes = BTreeMap<PathBuf, (String, Replacements)>;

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
        if edit.original == edit.candidate {
            continue;
        }
        // Git counts LF-delimited lines. A lone CR, including at EOF, is data.
        let old: Vec<_> = edit.original.split_inclusive('\n').collect();
        let new: Vec<_> = edit.candidate.split_inclusive('\n').collect();
        let diff = TextDiff::from_slices(&old, &new);
        writeln!(
            patch,
            "--- {}\n+++ {}",
            header("a", path),
            header("b", path)
        )
        .unwrap();
        for hunk in diff.unified_diff().iter_hunks() {
            writeln!(patch, "{}", hunk.header()).unwrap();
            for change in hunk.iter_changes() {
                write!(patch, "{}{}", change.tag(), change.value()).unwrap();
                if !change.value().ends_with('\n') {
                    patch.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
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
