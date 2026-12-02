//! Mirror a worktree for checker replay, including its installed dependency graph.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::{NamedTempFile, TempDir};

pub(super) fn copy_tree(root: &Path) -> Result<TempDir, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("resolve {}: {error}", root.display()))?;
    let scratch = tempfile::tempdir().map_err(|error| format!("create preview: {error}"))?;
    let destination = scratch
        .path()
        .canonicalize()
        .map_err(|error| format!("resolve preview: {error}"))?;
    if destination.starts_with(&root) {
        return Err("the preview directory is inside the worktree; set the system temporary directory outside it".into());
    }
    let mut pending = vec![(PathBuf::new(), false)];
    while let Some((relative, in_dependencies)) = pending.pop() {
        let directory = root.join(&relative);
        for entry in fs::read_dir(&directory).map_err(|error| at(&directory, error))? {
            let entry = entry.map_err(|error| at(&directory, error))?;
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let relative = relative.join(&name);
            let source = entry.path();
            let copy = destination.join(&relative);
            let kind = entry.file_type().map_err(|error| at(&source, error))?;
            let result = if kind.is_symlink() {
                copy_link(&source, &copy, &root, &destination)
            } else if kind.is_dir() {
                pending.push((relative, in_dependencies || name == "node_modules"));
                fs::create_dir(&copy)
            } else if kind.is_file() {
                if in_dependencies && fs::hard_link(&source, &copy).is_ok() {
                    continue;
                }
                fs::copy(&source, &copy).map(|_| ())
            } else {
                return Err(format!("cannot mirror special file {}", source.display()));
            };
            result.map_err(|error| at(&source, error))?;
        }
    }
    Ok(scratch)
}

fn at(path: &Path, error: io::Error) -> String {
    format!("mirror {}: {error}", path.display())
}

fn copy_link(source: &Path, copy: &Path, root: &Path, destination: &Path) -> io::Result<()> {
    let target = fs::read_link(source)?;
    let original = source.parent().expect("entry has a parent").join(&target);
    // Canonicalization resolves workspace links through aliases (e.g. /var on macOS).
    // Keep dangling and cyclic links as links without traversing their directories.
    let absolute = match original.canonicalize() {
        Ok(resolved) => resolved,
        Err(_) => {
            let mut resolved = PathBuf::new();
            for component in original.components() {
                if component == Component::ParentDir {
                    resolved.pop();
                } else {
                    resolved.push(component);
                }
            }
            resolved
        }
    };
    let target = match absolute.strip_prefix(root) {
        Ok(relative) => destination.join(relative),
        Err(_) => absolute,
    };
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, copy);
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
        if fs::symlink_metadata(source)?.file_type().is_symlink_dir() {
            symlink_dir(target, copy)
        } else {
            symlink_file(target, copy)
        }
    }
}

/// Replace one ordinary file using a fresh inode in its own directory.
pub(super) fn replace(root: &Path, path: &Path, content: &str) -> Result<(), String> {
    let mut file = root.to_owned();
    for component in path.components() {
        let Component::Normal(name) = component else {
            return Err(format!(
                "expected a worktree-relative path: {}",
                path.display()
            ));
        };
        file.push(name);
        if fs::symlink_metadata(&file)
            .map_err(|error| format!("inspect {}: {error}", file.display()))?
            .is_symlink()
        {
            return Err(format!(
                "refusing to edit through symlink {}",
                file.display()
            ));
        }
    }
    let metadata =
        fs::metadata(&file).map_err(|error| format!("inspect {}: {error}", file.display()))?;
    if !metadata.is_file() {
        return Err(format!("expected a regular file: {}", file.display()));
    }
    let write = || -> io::Result<()> {
        let mut temp = NamedTempFile::new_in(file.parent().expect("worktree file has a parent"))?;
        temp.write_all(content.as_bytes())?;
        temp.as_file().set_permissions(metadata.permissions())?;
        temp.persist(&file)?;
        Ok(())
    };
    write().map_err(|error| format!("replace {}: {error}", file.display()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn workspace_links_resolve_to_the_preview_and_replacements_are_private() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let deps = root.join("node_modules");
        fs::create_dir(&deps).unwrap();
        fs::write(deps.join("shared.ts"), b"before").unwrap();
        fs::create_dir(root.join("workspace")).unwrap();
        fs::write(root.join("workspace/src.ts"), b"before").unwrap();
        fs::write(root.join(".git"), b"gitdir: elsewhere").unwrap();
        symlink(root.join("workspace"), deps.join("pkg")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        let preview = copy_tree(root).unwrap();
        let scratch = preview.path();
        assert!(!scratch.join(".git").exists());
        assert!(fs::read_link(scratch.join("loop")).is_ok());
        replace(scratch, Path::new("workspace/src.ts"), "after").unwrap();
        replace(scratch, Path::new("node_modules/shared.ts"), "after").unwrap();
        assert!(replace(scratch, Path::new("node_modules/pkg/src.ts"), "wrong").is_err());
        assert_eq!(
            fs::read(scratch.join("node_modules/pkg/src.ts")).unwrap(),
            b"after"
        );
        assert_eq!(fs::read(root.join("workspace/src.ts")).unwrap(), b"before");
        assert_eq!(fs::read(deps.join("shared.ts")).unwrap(), b"before");
    }

    #[test]
    fn external_relative_links_keep_their_original_target() {
        let enclosing = tempfile::tempdir().unwrap();
        let root = enclosing.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::write(enclosing.path().join("shared.ts"), b"shared").unwrap();
        symlink("../shared.ts", root.join("dep.ts")).unwrap();
        let preview = copy_tree(&root).unwrap();
        assert_eq!(fs::read(preview.path().join("dep.ts")).unwrap(), b"shared");
        assert!(replace(preview.path(), Path::new("dep.ts"), "changed").is_err());
    }
}
