//! Mirror a worktree for checker replay, including its installed dependency graph.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use tempfile::TempDir;

use super::patch;

pub(super) fn copy_tree(root: &Path) -> Result<TempDir, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("resolve {}: {error}", root.display()))?;
    let scratch = super::scratch(&root)?;
    let destination = scratch
        .path()
        .canonicalize()
        .map_err(|error| format!("resolve preview: {error}"))?;
    mirror(&root, &destination, Path::new(""), false)?;
    Ok(scratch)
}

fn mirror(root: &Path, destination: &Path, start: &Path, dependencies: bool) -> Result<(), String> {
    let mut pending = vec![(start.to_owned(), dependencies)];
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
                copy_link(&source, &copy, root, destination)
            } else if kind.is_dir() {
                pending.push((relative, in_dependencies || name == "node_modules"));
                fs::create_dir(&copy)
            } else if kind.is_file() {
                if in_dependencies {
                    match fs::hard_link(&source, &copy) {
                        Ok(()) => continue,
                        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                            return Err(format!(
                                "{} and the preview use different filesystems; use a checkout and temporary directory on the dependency volume",
                                source.display()
                            ));
                        }
                        Err(_) => {}
                    }
                }
                fs::copy(&source, &copy).map(|_| ())
            } else {
                return Err(format!("cannot mirror special file {}", source.display()));
            };
            result.map_err(|error| at(&source, error))?;
        }
    }
    Ok(())
}

/// Remove Git's untracked paths from a disposable mirror without following links.
pub(super) fn omit_untracked(
    mirror: &TempDir,
    paths: &std::collections::BTreeSet<PathBuf>,
) -> Result<(), String> {
    let root = mirror.path().canonicalize().map_err(|e| e.to_string())?;
    for relative in paths {
        if !crate::git::safe_relative(relative) {
            return Err(format!("invalid untracked path: {}", relative.display()));
        }
        let path = root.join(relative);
        let parent = path.parent().expect("nonempty relative path");
        if parent.canonicalize().map_err(|e| at(parent, e))? != parent {
            return Err(format!(
                "untracked path has a symlink ancestor: {}",
                relative.display()
            ));
        }
        let kind = fs::symlink_metadata(&path)
            .map_err(|e| at(&path, e))?
            .file_type();
        #[cfg(windows)]
        if std::os::windows::fs::FileTypeExt::is_symlink_dir(&kind) {
            fs::remove_dir(&path).map_err(|e| at(&path, e))?;
            continue;
        }
        if kind.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        }
        .map_err(|e| at(&path, e))?;
    }
    Ok(())
}

/// Find installation roots corresponding to directories in the actual Git candidate.
pub(super) fn installations(source: &Path, destination: &Path) -> Result<Vec<PathBuf>, String> {
    let mut dirs = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(path) = pending.pop() {
        let node_modules = path.join("node_modules");
        let source_modules = source.join(&node_modules);
        let installed = match fs::metadata(&source_modules) {
            Ok(metadata) => metadata.is_dir(),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                false
            }
            Err(err) => return Err(at(&source_modules, err)),
        };
        if installed
            && !destination
                .join(&node_modules)
                .try_exists()
                .map_err(|e| at(&node_modules, e))?
        {
            dirs.push(node_modules);
        }
        for entry in fs::read_dir(destination.join(&path)).map_err(|e| at(&path, e))? {
            let entry = entry.map_err(|e| at(&path, e))?;
            if entry.file_name() != ".git"
                && entry.file_name() != "node_modules"
                && entry.file_type().map_err(|e| at(&path, e))?.is_dir()
            {
                pending.push(path.join(entry.file_name()));
            }
        }
    }
    Ok(dirs)
}

pub(super) fn install(source: &Path, destination: &Path, path: &Path) -> Result<(), String> {
    let source_path = source.join(path);
    if source_path
        .canonicalize()
        .map_err(|e| at(&source_path, e))?
        != source_path
    {
        return Err(format!(
            "cannot transplant an installation through a source directory symlink: {}",
            path.display()
        ));
    }
    let copy = destination.join(path);
    fs::create_dir(&copy).map_err(|e| at(&copy, e))?;
    mirror(source, destination, path, true)
}

fn at(path: &Path, error: io::Error) -> String {
    format!("mirror {}: {error}", path.display())
}

fn copy_link(source: &Path, copy: &Path, root: &Path, destination: &Path) -> io::Result<()> {
    let target = fs::read_link(source)?;
    let original = source.parent().expect("entry has a parent").join(&target);
    // Keep workspace aliases intact unless the path first leaves the checkout.
    let stays_inside = original.strip_prefix(root).is_ok_and(|relative| {
        let mut prefix = root.to_owned();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            prefix.push(part);
            let directory_link = parts.peek().is_some()
                && fs::symlink_metadata(&prefix).is_ok_and(|m| m.is_symlink());
            if (part == Component::ParentDir || directory_link)
                && !prefix.canonicalize().is_ok_and(|dir| dir.starts_with(root))
            {
                return false;
            }
        }
        true
    });
    let target = if stays_inside {
        if target.is_relative() {
            target
        } else {
            destination.join(
                original
                    .strip_prefix(root)
                    .expect("path starts inside checkout"),
            )
        }
    } else {
        // A dangling target may exist only in the candidate. Rebase the suffix
        // from its deepest existing ancestor so it cannot point back to the source.
        let mut ancestor = original.as_path();
        let physical = loop {
            match ancestor.canonicalize() {
                Ok(physical) if ancestor == original => break physical,
                Ok(physical) => {
                    let suffix = original
                        .strip_prefix(ancestor)
                        .expect("ancestor of link target");
                    break physical.join(suffix);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    ancestor = ancestor.parent().ok_or(error)?;
                }
                Err(error) => return Err(error),
            }
        };
        if let Ok(relative) = physical.strip_prefix(root) {
            destination.join(relative)
        } else {
            physical
        }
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
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = patch::checked_path(&root, path)?;
    let write = || -> io::Result<()> {
        let permissions = fs::metadata(&path)?.permissions();
        patch::stage(&path, content, permissions)?.persist(&path)?;
        Ok(())
    };
    write().map_err(|error| format!("replace {}: {error}", path.display()))
}

#[cfg(test)]
#[test]
fn omitting_an_untracked_directory_link_preserves_its_target() {
    let mirror = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(external.path().join("tracked.ts"), "source").unwrap();
    let link = PathBuf::from("untracked");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(external.path(), mirror.path().join(&link)).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(external.path(), mirror.path().join(&link)).unwrap();

    omit_untracked(&mirror, &[link.clone()].into()).unwrap();
    assert_eq!(
        fs::symlink_metadata(mirror.path().join(link))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        fs::read(external.path().join("tracked.ts")).unwrap(),
        b"source"
    );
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
    fn absolute_links_keep_parent_traversal_after_an_intermediate_symlink() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("nested/deep")).unwrap();
        fs::write(root.join("nested/lib.ts"), "selected").unwrap();
        fs::write(root.join("lib.ts"), "other").unwrap();
        symlink("nested/deep", root.join("alias")).unwrap();
        symlink(root.join("alias/../lib.ts"), root.join("entry.ts")).unwrap();
        let preview = copy_tree(&root).unwrap();
        replace(preview.path(), Path::new("nested/lib.ts"), "preview").unwrap();
        assert_eq!(
            fs::read(preview.path().join("entry.ts")).unwrap(),
            b"preview"
        );
        assert_eq!(fs::read(root.join("entry.ts")).unwrap(), b"selected");
    }

    #[test]
    fn a_link_which_leaves_and_reenters_the_checkout_returns_to_the_preview() {
        let enclosing = tempfile::tempdir().unwrap();
        let root = enclosing.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&root).unwrap();
        let shared = enclosing.path().join("shared");
        fs::create_dir(&shared).unwrap();
        symlink("../shared", root.join("hop")).unwrap();
        symlink("../repo", shared.join("back")).unwrap();
        fs::write(root.join("helper.ts"), "source").unwrap();
        symlink(root.join("../repo/helper.ts"), root.join("absolute.ts")).unwrap();
        symlink("../repo/helper.ts", root.join("relative.ts")).unwrap();
        symlink("hop/back/helper.ts", root.join("via-alias.ts")).unwrap();
        symlink("hop/back/new.ts", root.join("dangling.ts")).unwrap();
        let preview = copy_tree(&root).unwrap();
        replace(preview.path(), Path::new("helper.ts"), "preview").unwrap();
        for link in ["absolute.ts", "relative.ts", "via-alias.ts"] {
            assert_eq!(fs::read(preview.path().join(link)).unwrap(), b"preview");
            assert_eq!(fs::read(root.join(link)).unwrap(), b"source");
        }
        fs::write(preview.path().join("new.ts"), "preview only").unwrap();
        assert_eq!(
            fs::read(preview.path().join("dangling.ts")).unwrap(),
            b"preview only"
        );
        assert!(!root.join("dangling.ts").exists());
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

    #[test]
    fn a_dependency_link_follows_the_workspace_alias_in_the_candidate() {
        let source = tempfile::tempdir().unwrap();
        let candidate = tempfile::tempdir().unwrap();
        let root = source.path().canonicalize().unwrap();
        for (dir, provider) in [(root.as_path(), "v1"), (candidate.path(), "v2")] {
            fs::create_dir(dir.join(provider)).unwrap();
            fs::write(dir.join(provider).join("api.d.ts"), provider).unwrap();
            symlink(provider, dir.join("current")).unwrap();
        }
        fs::create_dir(root.join("node_modules")).unwrap();
        symlink("../current", root.join("node_modules/api")).unwrap();
        install(&root, candidate.path(), Path::new("node_modules")).unwrap();
        assert_eq!(
            fs::read(candidate.path().join("node_modules/api/api.d.ts")).unwrap(),
            b"v2"
        );
    }
}
