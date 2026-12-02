//! Build Git merge trees in a temporary repository and export verified objects.

use std::{
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::merge_policy::MergePolicy;
use super::{Repository, checked, command, commit_id, git_path, line, run, with_input};

pub(crate) enum GitMerge {
    Conflict {
        paths: Vec<PathBuf>,
        messages: Vec<String>,
    },
    Submodule(PathBuf),
    Ready {
        tree: String,
    },
}

// The temporary checkout must not inherit the invoking Git hook's index, object
// store, or installation-specific smudge filters. It uses ordinary Git merging.
fn isolated(directory: &Path) -> Command {
    let mut cmd = command(directory);
    for name in [
        "GIT_ATTR_SOURCE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG",
    ] {
        cmd.env_remove(name);
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .arg("-c")
        .arg(format!("core.hooksPath={null}"))
        .arg("-c")
        .arg(format!("core.attributesFile={null}"))
        .args(["-c", "gc.auto=0"]);
    cmd
}

// A local/global driver belongs to the caller's installation. Running it in the
// clone would execute external code; ignoring it could produce a different tree.
fn check_drivers(
    mut cmd: Command,
    revision: &str,
    paths: &[u8],
    policy: &MergePolicy,
) -> Result<Vec<u8>, String> {
    cmd.args([
        "check-attr",
        "--source",
        revision,
        "--stdin",
        "-z",
        "filter",
        "text",
        "crlf",
        "eol",
        "ident",
        "working-tree-encoding",
    ]);
    // Reading an existing commit never invokes a merge driver. Its checkout
    // filters still have to reproduce the tracked file contents.
    if policy.merging {
        cmd.arg("merge");
    }
    let attrs = with_input(&mut cmd, paths)?;
    if attrs.is_empty() {
        return Ok(attrs);
    }
    let raw = attrs
        .strip_suffix(b"\0")
        .ok_or("invalid Git attribute terminator")?;
    let mut fields = raw.split(|b| *b == 0);
    while let Some(path) = fields.next() {
        let name = fields.next().ok_or("invalid Git attribute output")?;
        let value = fields.next().ok_or("missing Git attribute value")?;
        if name == b"merge" {
            policy.check_driver(value)?;
        } else if name == b"filter" {
            policy.check_filter(value)?;
        } else {
            // Built-in checkout conversions are safe only if the clone and the
            // caller select the same attributes for this path.
            continue;
        }
        if matches!(value, b"unspecified" | b"unset")
            || (name == b"merge" && matches!(value, b"set" | b"text" | b"union" | b"binary"))
        {
            continue;
        }
        return Err(format!(
            "{} selects {}={}; external Git drivers are unsupported for merge candidates",
            git_path(path)?.display(),
            String::from_utf8_lossy(name),
            String::from_utf8_lossy(value),
        ));
    }
    Ok(attrs)
}

// Git appends paths such as "/.git/HEAD" to clone arguments. Windows only
// accepts those separators in ordinary DOS/UNC paths, not the verbatim format
// returned by canonicalize(). Keep Unix path bytes and Windows names intact.
fn clone_directory(path: &Path) -> std::borrow::Cow<'_, std::ffi::OsStr> {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(component)) = path.components().next() {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::Prefix;
        let (marker, replacement) = match component.kind() {
            Prefix::VerbatimDisk(_) => (r"\\?\", ""),
            Prefix::VerbatimUNC(_, _) => (r"\\?\UNC\", r"\\"),
            _ => return path.as_os_str().into(),
        };
        let name: Vec<_> = replacement
            .encode_utf16()
            .chain(path.as_os_str().encode_wide().skip(marker.len()))
            .collect();
        return OsString::from_wide(&name).into();
    }
    path.as_os_str().into()
}

fn clone_into(source: &Path, dest: &Path, policy: &MergePolicy) -> Result<(), String> {
    let mut clone = isolated(source);
    clone.args([
        "clone",
        "--template=",
        "--quiet",
        "--local",
        "--shared",
        "--no-checkout",
        "--no-tags",
        "--single-branch",
    ]);
    policy.configure_clone(&mut clone);
    run(clone
        .arg("--")
        .arg(clone_directory(source))
        .arg(clone_directory(dest)))?;
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn formats_git_clone_arguments_for_drive_and_unc_directories() {
    for (input, expected) in [
        (r"\\?\C:\répo\space here", r"C:\répo\space here"),
        (r"\\?\UNC\serveur\partage\répo", r"\\serveur\partage\répo"),
        (r"C:\repo", r"C:\repo"),
        (r"\\server\share\repo", r"\\server\share\repo"),
        (r"\\?\Volume{abc}\repo", r"\\?\Volume{abc}\repo"),
    ] {
        assert_eq!(
            clone_directory(Path::new(input)),
            std::ffi::OsStr::new(expected)
        );
    }
}

fn checkout(dest: &Path, commit: &str) -> Result<(), String> {
    run(isolated(dest).args(["checkout", "--quiet", "--detach", commit, "--"]))?;
    Ok(())
}

fn check_driver_config(
    source: &Path,
    dest: &Path,
    revision: &str,
    paths: &[u8],
    policy: &MergePolicy,
) -> Result<(), String> {
    let effective = check_drivers(command(source), revision, paths, policy)?;
    if check_drivers(isolated(dest), revision, paths, policy)? != effective {
        return Err(
            "local Git attributes differ from the versioned merge or checkout attributes".into(),
        );
    }
    Ok(())
}

fn conflict(output: &[u8]) -> Result<GitMerge, String> {
    let mut fields = output.split(|b| *b == 0).skip(1);
    let mut paths = fields
        .by_ref()
        .take_while(|p| !p.is_empty())
        .map(|p| git_path(p).map(Path::to_owned))
        .collect::<Result<Vec<_>, _>>()?;
    let mut messages = Vec::new();
    // Some directory collisions leave all index entries merged. Git's
    // structured messages still identify the paths and explain the conflict.
    while let Some(count) = fields.next().filter(|f| !f.is_empty()) {
        let count = std::str::from_utf8(count)
            .map_err(|e| e.to_string())?
            .parse::<usize>()
            .map_err(|e| format!("invalid Git conflict path count: {e}"))?;
        let related = fields
            .by_ref()
            .take(count)
            .map(|p| git_path(p).map(Path::to_owned))
            .collect::<Result<Vec<_>, _>>()?;
        let kind = fields.next().ok_or("missing Git conflict kind")?;
        let message = fields.next().ok_or("missing Git conflict message")?;
        if kind.starts_with(b"CONFLICT") {
            paths.extend(related);
            messages.push(String::from_utf8_lossy(message).trim_end().to_owned());
        }
    }
    paths.sort();
    paths.dedup();
    Ok(GitMerge::Conflict { paths, messages })
}

enum TreePaths {
    Files(Vec<u8>),
    Submodule(PathBuf),
}

fn tree_paths(dest: &Path, tree: &str) -> Result<TreePaths, String> {
    let entries = run(isolated(dest).args(["ls-tree", "-r", "-z", tree]))?;
    let mut paths = Vec::new();
    for entry in entries.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let separator = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or("invalid Git tree entry")?;
        let path = &entry[separator + 1..];
        if entry.starts_with(b"160000 commit ") {
            return Ok(TreePaths::Submodule(git_path(path)?.to_owned()));
        }
        paths.extend_from_slice(path);
        paths.push(0);
    }
    Ok(TreePaths::Files(paths))
}

fn stage_checked_files(candidate: &Path, files: &[PathBuf]) -> Result<(), String> {
    let mut paths = Vec::new();
    for path in files {
        if !super::safe_relative(path) {
            return Err(format!("invalid candidate edit path: {}", path.display()));
        }
        paths.extend_from_slice(path.as_os_str().as_encoded_bytes());
        paths.push(0);
    }
    with_input(
        isolated(candidate).args([
            "add",
            "--update",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]),
        &paths,
    )?;
    // Exercise Git's actual smudge/encoding conversion on the staged blobs:
    // e.g. ident can change a module specifier when the tree is checked out.
    let fresh = tempfile::tempdir_in(candidate).map_err(|e| e.to_string())?;
    let mut prefix = std::ffi::OsString::from("--prefix=");
    prefix.push(
        fresh
            .path()
            .file_name()
            .expect("temporary directory has a name"),
    );
    prefix.push("/");
    with_input(
        isolated(candidate)
            .args(["checkout-index", "-z", "--stdin"])
            .arg(prefix),
        &paths,
    )?;
    for path in files {
        let read = |root: &Path| {
            std::fs::read(root.join(path)).map_err(|e| format!("read {}: {e}", path.display()))
        };
        if read(fresh.path())? != read(candidate)? {
            return Err(format!(
                "Git checkout changes the verified contents of {}",
                path.display()
            ));
        }
    }
    Ok(())
}

impl Repository {
    pub(crate) fn checkout_revision(&self, revision: &str, dest: &Path) -> Result<(), String> {
        let commit = commit_id(&self.root, revision)?;
        let policy = MergePolicy::read(&self.root, false)?;
        clone_into(&self.root, dest, &policy)?;
        match tree_paths(dest, &commit)? {
            TreePaths::Files(paths) => {
                check_driver_config(&self.root, dest, &commit, &paths, &policy)?
            }
            TreePaths::Submodule(path) => {
                return Err(format!(
                    "the donor revision needs an initialized Git submodule at {}",
                    path.display()
                ));
            }
        }
        checkout(dest, &commit)
    }

    pub(crate) fn candidate(
        &self,
        ours: &str,
        theirs: &str,
        dest: &Path,
    ) -> Result<GitMerge, String> {
        let left = commit_id(&self.root, ours)?;
        let right = commit_id(&self.root, theirs)?;
        let mut paths =
            run(command(&self.root).args(["ls-tree", "-r", "--name-only", "-z", &left]))?;
        paths.extend(run(command(&self.root).args([
            "ls-tree",
            "-r",
            "--name-only",
            "-z",
            &right,
        ]))?);
        let policy = MergePolicy::read(&self.root, true)?;
        clone_into(&self.root, dest, &policy)?;
        for revision in [&left, &right] {
            check_driver_config(&self.root, dest, revision, &paths, &policy)?;
        }
        // A --no-checkout clone has no index or working-tree .gitattributes.
        // A normal merge reads the first parent's merge drivers.
        let mut merge = isolated(dest);
        policy.configure(&mut merge);
        let output = merge
            .env("GIT_ATTR_SOURCE", &left)
            .args([
                "merge-tree",
                "--write-tree",
                "-z",
                "--name-only",
                "--messages",
                &left,
                &right,
            ])
            .output()
            .map_err(|error| format!("run git merge-tree: {error}"))?;
        if output.status.code() == Some(1) {
            return conflict(&output.stdout);
        }
        let bytes = checked(output)?;
        let oid = bytes
            .split(|b| *b == 0)
            .next()
            .ok_or("missing merge tree ID")?;
        let tree = std::str::from_utf8(oid)
            .map_err(|error| error.to_string())?
            .to_owned();
        let merged_paths = match tree_paths(dest, &tree)? {
            TreePaths::Files(paths) => paths,
            TreePaths::Submodule(path) => return Ok(GitMerge::Submodule(path)),
        };
        // Directory renames can create paths that existed in neither parent.
        let parent_paths: std::collections::HashSet<_> = paths.split(|&b| b == 0).collect();
        let mut new_paths = Vec::new();
        for path in merged_paths.split(|&b| b == 0) {
            if !path.is_empty() && !parent_paths.contains(path) {
                new_paths.extend_from_slice(path);
                new_paths.push(0);
            }
        }
        if !new_paths.is_empty() {
            check_driver_config(&self.root, dest, &left, &new_paths, &policy)?;
        }
        check_drivers(isolated(dest), &tree, &merged_paths, &policy)?;
        let commit = line(isolated(dest).args([
            "-c",
            "user.name=Typesmith",
            "-c",
            "user.email=typesmith@example.invalid",
            "commit-tree",
            &tree,
            "-p",
            &left,
            "-p",
            &right,
            "-m",
            "TypeScript merge candidate",
        ]))?;
        checkout(dest, &commit)?;
        Ok(GitMerge::Ready { tree })
    }

    pub(crate) fn export_tree(
        &self,
        candidate: &Path,
        files: &[PathBuf],
    ) -> Result<String, String> {
        if !files.is_empty() {
            stage_checked_files(candidate, files)?;
        }
        let tree = line(isolated(candidate).arg("write-tree"))?;
        // --local omits objects already borrowed from the caller through the
        // shared clone. Stream the pack to a file so blob size does not bound RAM.
        let mut pack = tempfile::tempfile().map_err(|e| e.to_string())?;
        let mut child = isolated(candidate)
            .args(["pack-objects", "--quiet", "--stdout", "--local", "--revs"])
            .stdin(Stdio::piped())
            .stdout(pack.try_clone().map_err(|e| e.to_string())?)
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("run git pack-objects: {e}"))?;
        let write = writeln!(
            child.stdin.take().expect("piped pack object list"),
            "{tree}"
        );
        checked(child.wait_with_output().map_err(|e| e.to_string())?)?;
        write.map_err(|e| e.to_string())?;
        pack.rewind().map_err(|e| e.to_string())?;
        run(command(&self.root)
            .args(["index-pack", "--stdin"])
            .stdin(pack))?;
        Ok(tree)
    }
}
