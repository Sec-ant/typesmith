//! Stage every edit, then publish files by same-directory atomic replacement.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use tempfile::TempPath;

use super::patch::{self, Edit, Edits};
use crate::git::Repository;

struct Target<'a> {
    path: &'a Path,
    edit: &'a Edit,
    permissions: fs::Permissions,
    backup: TempPath,
}

impl Target<'_> {
    fn verify(&self, root: &Path, expected: &str) -> Result<(), String> {
        let file = patch::checked_path(root, self.path)?;
        let metadata =
            fs::metadata(&file).map_err(|e| format!("inspect {}: {e}", file.display()))?;
        let bytes = fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
        if bytes != expected.as_bytes() || metadata.permissions() != self.permissions {
            return Err(format!("{} changed during repair", self.path.display()));
        }
        Ok(())
    }
}

struct Staged<'a> {
    source: Target<'a>,
    replacement: TempPath,
}

fn prepare<'a>(root: &Path, edits: &'a Edits) -> Result<Vec<Staged<'a>>, String> {
    let mut staged = Vec::with_capacity(edits.len());
    for (path, edit) in edits {
        let file = patch::checked_path(root, path)?;
        let permissions = fs::metadata(&file)
            .map_err(|e| format!("inspect {}: {e}", file.display()))?
            .permissions();
        let stage = |bytes: &str| {
            patch::stage(&file, bytes, permissions.clone())
                .map_err(|e| format!("stage {}: {e}", path.display()))
        };
        let replacement = stage(&edit.candidate)?;
        let backup = stage(&edit.original)?;
        let source = Target {
            path,
            edit,
            permissions,
            backup,
        };
        source.verify(root, &edit.original)?;
        staged.push(Staged {
            source,
            replacement,
        });
    }
    Ok(staged)
}

fn install<'a>(root: &Path, staged: Staged<'a>) -> Result<Target<'a>, String> {
    let source = staged.source;
    source.verify(root, &source.edit.original)?;
    staged
        .replacement
        .persist(root.join(source.path))
        .map_err(|e| format!("replace {}: {e}", source.path.display()))?;
    Ok(source)
}

fn restore(root: &Path, source: Target<'_>) -> Result<(), String> {
    let retain = |reason: String, backup: TempPath| match backup.keep() {
        Ok(path) => format!("{reason}. Original content retained at {}", path.display()),
        Err(error) => format!("{reason}. Could not retain original backup: {error}"),
    };
    if let Err(reason) = source.verify(root, &source.edit.candidate) {
        return Err(retain(reason, source.backup));
    }
    source.backup.persist(root.join(source.path)).map_err(|e| {
        retain(
            format!("restore {}: {}", source.path.display(), e.error),
            e.path,
        )
    })
}

fn publish(root: &Path, staged: Vec<Staged<'_>>) -> Result<(), String> {
    let mut installed = Vec::new();
    for target in staged {
        match install(root, target) {
            Ok(source) => installed.push(source),
            Err(mut error) => {
                for source in installed.into_iter().rev() {
                    if let Err(failure) = restore(root, source) {
                        error.push_str(&format!(". Rollback incomplete: {failure}"));
                    }
                }
                return Err(error);
            }
        }
    }
    Ok(())
}

pub(super) fn verified(
    repo: &Repository,
    project: &Path,
    edits: &Edits,
    untracked: &BTreeSet<PathBuf>,
) -> Result<(), String> {
    // The kernel releases the advisory lock on close or process exit. Keep the
    // pathname stable so all writers, including a waiting writer, lock the same inode.
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(repo.git_dir()?.join("typesmith.write.lock"))
        .map_err(|e| format!("open worktree write lock: {e}"))?;
    lock.lock().map_err(|e| format!("lock worktree: {e}"))?;
    if Repository::open(&repo.root, "HEAD")?.head != repo.head {
        return Err("HEAD changed during verification. Rerun repair.".into());
    }
    if let Some(path) = repo.dirty_input(project)? {
        return Err(format!(
            "tracked input {} changed during verification. Rerun repair.",
            path.display()
        ));
    }
    if let Some(path) = repo
        .untracked_files()?
        .symmetric_difference(untracked)
        .next()
    {
        return Err(format!(
            "untracked path {} changed during verification. Rerun repair.",
            path.display()
        ));
    }
    publish(&repo.root, prepare(&repo.root, edits)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edits() -> Edits {
        ["first.ts", "second.ts"]
            .into_iter()
            .map(|p| {
                (
                    p.into(),
                    Edit {
                        original: "before".into(),
                        candidate: "after".into(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn restores_earlier_files_if_a_later_target_changes() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let edits = edits();
        for path in edits.keys() {
            fs::write(root.join(path), "before").unwrap();
        }
        let staged = prepare(&root, &edits).unwrap();
        fs::write(root.join("second.ts"), "another edit").unwrap();
        assert!(publish(&root, staged).is_err());
        assert_eq!(fs::read(root.join("first.ts")).unwrap(), b"before");
        assert_eq!(fs::read(root.join("second.ts")).unwrap(), b"another edit");
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }

    #[test]
    fn rollback_preserves_a_new_edit_to_an_installed_file() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let edits = edits();
        for path in edits.keys() {
            fs::write(root.join(path), "before").unwrap();
        }
        let target = prepare(&root, &edits).unwrap().remove(0);
        let applied = install(&root, target).unwrap();
        fs::write(root.join("first.ts"), "another edit").unwrap();
        let error = restore(&root, applied).unwrap_err();
        assert!(error.contains("first.ts"));
        assert_eq!(fs::read(root.join("first.ts")).unwrap(), b"another edit");
        let backup = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| !edits.contains_key(p.strip_prefix(&root).unwrap()))
            .unwrap();
        assert!(error.contains(backup.to_str().unwrap()));
        assert_eq!(fs::read(backup).unwrap(), b"before");
    }
}
