//! Read merge history and apply verified patches using Git's public plumbing.

mod candidate;
mod merge_policy;
pub(super) use candidate::GitMerge;

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn checked(output: Output) -> Result<Vec<u8>, String> {
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "git {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn command(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_SHALLOW_FILE",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(root).args([
        "--no-lazy-fetch",
        "--no-optional-locks",
        "--literal-pathspecs",
    ]);
    cmd
}

fn run(cmd: &mut Command) -> Result<Vec<u8>, String> {
    checked(cmd.output().map_err(|e| format!("run git: {e}"))?)
}

fn line(cmd: &mut Command) -> Result<String, String> {
    String::from_utf8(run(cmd)?)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
        .map_err(|e| format!("non-UTF-8 Git output: {e}"))
}

fn commit_id(root: &Path, revision: &str) -> Result<String, String> {
    line(command(root).args([
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{revision}^{{commit}}"),
    ]))
}

fn git_path(bytes: &[u8]) -> Result<&Path, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(Path::new(OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes)
            .map(Path::new)
            .map_err(|e| e.to_string())
    }
}

fn directory_path(root: &Path, option: &str) -> Result<PathBuf, String> {
    let bytes = run(command(root).args(["rev-parse", option]))?;
    let path = git_path(bytes.strip_suffix(b"\n").unwrap_or(&bytes))?;
    path.canonicalize()
        .map_err(|e| format!("resolve {}: {e}", path.display()))
}

fn with_input(cmd: &mut Command, input: &[u8]) -> Result<Vec<u8>, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("run git: {error}"))?;
    // Drain stdout while writing: cat-file may return a large first blob before
    // consuming the remaining IDs.
    let mut stdin = child.stdin.take().expect("piped git stdin");
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let output = child
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        let result = checked(output)?;
        writer
            .join()
            .expect("git stdin writer")
            .map_err(|error| error.to_string())?;
        Ok(result)
    })
}

pub(super) struct Repository {
    pub(super) root: PathBuf,
    pub(super) head: String,
    live_checkout: Option<PathBuf>,
}

impl Repository {
    pub(super) fn open(directory: &Path, revision: &str) -> Result<Self, String> {
        let root = directory_path(directory, "--show-toplevel")?;
        let head = commit_id(&root, "HEAD")?;
        if revision != "HEAD" && commit_id(&root, revision)? != head {
            return Err(
                "check out the requested revision first so TSRS sees its installed project".into(),
            );
        }
        Ok(Self {
            root,
            head,
            live_checkout: None,
        })
    }

    pub(super) fn isolated_checkout(
        &self,
        directory: &Path,
        revision: &str,
    ) -> Result<Self, String> {
        let mut repo = Self::open(directory, revision)?;
        repo.live_checkout = Some(self.live_root().to_owned());
        Ok(repo)
    }

    pub(super) fn live_root(&self) -> &Path {
        self.live_checkout.as_deref().unwrap_or(&self.root)
    }

    pub(super) fn git_dir(&self) -> Result<PathBuf, String> {
        directory_path(&self.root, "--absolute-git-dir")
    }

    pub(super) fn changed_paths(
        &self,
        from: &str,
        to: Option<&str>,
    ) -> Result<Vec<PathBuf>, String> {
        let mut cmd = command(&self.root);
        cmd.args([
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            from,
        ]);
        if let Some(to) = to {
            cmd.arg(to);
        }
        let bytes = run(cmd.arg("--"))?;
        bytes
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| git_path(p).map(Path::to_owned))
            .collect()
    }

    /// An npm file dependency can pack files ignored by the enclosing repository.
    pub(super) fn has_untracked_contents(&self, directory: &Path) -> Result<bool, String> {
        let others = run(command(&self.root)
            .args([
                "ls-files",
                "--others",
                "--directory",
                "--no-empty-directory",
                "-z",
                "--",
            ])
            .arg(directory))?;
        Ok(!others.is_empty())
    }

    pub(super) fn untracked_files(&self) -> Result<std::collections::BTreeSet<PathBuf>, String> {
        let bytes =
            run(command(&self.root).args(["ls-files", "--others", "--exclude-standard", "-z"]))?;
        let mut paths = std::collections::BTreeSet::new();
        for entry in bytes.split(|&b| b == 0).filter(|p| !p.is_empty()) {
            let path = git_path(entry)?;
            if !path
                .components()
                .any(|part| part.as_os_str() == "node_modules")
            {
                paths.insert(path.to_owned());
            }
        }
        Ok(paths)
    }

    pub(super) fn dirty_input(&self, project: &Path) -> Result<Option<PathBuf>, String> {
        for path in self.changed_paths(&self.head, None)? {
            if path == project
                || matches!(
                    path.extension().and_then(OsStr::to_str),
                    Some(
                        "ts" | "mts"
                            | "cts"
                            | "tsx"
                            | "js"
                            | "mjs"
                            | "cjs"
                            | "jsx"
                            | "json"
                            | "jsonc"
                    )
                )
                || matches!(
                    path.file_name().and_then(OsStr::to_str),
                    Some(
                        "pnpm-lock.yaml"
                            | "pnpm-workspace.yaml"
                            | "yarn.lock"
                            | "bun.lock"
                            | "bun.lockb"
                    )
                )
            {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    pub(super) fn parents(&self) -> Result<Vec<String>, String> {
        let headers = run(command(&self.root).args(["cat-file", "-p", &self.head]))?;
        Ok(String::from_utf8_lossy(&headers)
            .lines()
            .take_while(|s| !s.is_empty())
            .filter_map(|s| s.strip_prefix("parent ").map(str::to_owned))
            .collect())
    }

    pub(super) fn bases(&self, left: &str, right: &str) -> Result<Vec<String>, String> {
        let out = command(&self.root)
            .args(["merge-base", "--all", left, right])
            .output()
            .map_err(|error| format!("run git merge-base: {error}"))?;
        if out.status.code() == Some(1) {
            return Ok(Vec::new());
        }
        Ok(std::str::from_utf8(&checked(out)?)
            .map_err(|error| error.to_string())?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    pub(super) fn source(&self, rev: &str, path: &Path) -> Result<Option<String>, String> {
        Ok(self.sources(rev, &[path])?.remove(path))
    }

    /// Read tracked, regular UTF-8 files. Missing, non-text and symlink entries
    /// cannot provide an import witness and are omitted.
    pub(super) fn sources(
        &self,
        rev: &str,
        paths: &[&Path],
    ) -> Result<BTreeMap<PathBuf, String>, String> {
        let mut contents = BTreeMap::new();
        // Limit argument bytes as well as count: a long repository path can
        // consume much of the command-line limit on its own, especially on Windows.
        let mut pending = paths;
        while !pending.is_empty() {
            let mut bytes = 0;
            let mut n = 0;
            while n < pending.len() && n < 128 {
                let len = pending[n].as_os_str().len() + 3;
                if n != 0 && bytes + len > 24_000 {
                    break;
                }
                bytes += len;
                n += 1;
            }
            let (batch, rest) = pending.split_at(n);
            pending = rest;
            let tree = run(command(&self.root)
                .args(["ls-tree", "-z", rev, "--"])
                .args(batch))?;
            let mut blobs = Vec::new();
            let mut input = String::new();
            for entry in tree.split(|&b| b == 0).filter(|entry| !entry.is_empty()) {
                let tab = entry
                    .iter()
                    .position(|&byte| byte == b'\t')
                    .ok_or("invalid Git tree entry")?;
                let header = std::str::from_utf8(&entry[..tab]).map_err(|e| e.to_string())?;
                let path = git_path(&entry[tab + 1..])?;
                let mut fields = header.split_ascii_whitespace();
                if !matches!(fields.next(), Some("100644" | "100755")) {
                    continue;
                }
                let oid = fields.nth(1).ok_or("missing Git blob ID")?;
                blobs.push((oid, path));
                input.push_str(oid);
                input.push('\n');
            }
            if blobs.is_empty() {
                continue;
            }
            let data = with_input(
                command(&self.root).args(["cat-file", "--batch"]),
                input.as_bytes(),
            )?;
            let mut raw = data.as_slice();
            for (oid, path) in blobs {
                let end = raw
                    .iter()
                    .position(|&b| b == b'\n')
                    .ok_or("missing Git blob header")?;
                let header = std::str::from_utf8(&raw[..end]).map_err(|e| e.to_string())?;
                let mut fields = header.split_ascii_whitespace();
                if fields.next() != Some(oid) || fields.next() != Some("blob") {
                    return Err(format!("unexpected Git object: {header}"));
                }
                let size: usize = fields
                    .next()
                    .ok_or("missing Git blob length")?
                    .parse()
                    .map_err(|_| "invalid Git blob length")?;
                let (blob, rest) = raw[end + 1..]
                    .split_at_checked(size)
                    .ok_or("truncated Git blob")?;
                raw = rest
                    .strip_prefix(b"\n")
                    .ok_or("invalid Git blob separator")?;
                if let Ok(text) = std::str::from_utf8(blob) {
                    contents.insert(PathBuf::from(path), text.to_owned());
                }
            }
        }
        Ok(contents)
    }

    pub(super) fn modified_files(
        &self,
        base: &str,
        parent: &str,
        scope: &Path,
    ) -> Result<Vec<PathBuf>, String> {
        let scope: &OsStr = if scope.as_os_str().is_empty() {
            OsStr::new(".")
        } else {
            scope.as_os_str()
        };
        let paths = run(command(&self.root)
            .args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--diff-filter=M",
                "--name-only",
                "-z",
                base,
                parent,
                "--",
            ])
            .arg(scope))?;
        paths
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| {
                let path = git_path(p)?.to_owned();
                if !safe_relative(&path) {
                    return Err("invalid Git path".into());
                }
                Ok(path)
            })
            .collect()
    }
}

pub(super) fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|p| matches!(p, Component::Normal(_)))
}
