use std::{
    ffi::OsStr,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn result(output: Output) -> Result<Vec<u8>, String> {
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
    cmd.current_dir(root)
        .args(["--no-optional-locks", "--literal-pathspecs"]);
    cmd
}

fn run(root: &Path, args: &[&OsStr]) -> Result<Vec<u8>, String> {
    result(
        command(root)
            .args(args)
            .output()
            .map_err(|e| format!("run git: {e}"))?,
    )
}

fn line(root: &Path, args: &[&OsStr]) -> Result<String, String> {
    String::from_utf8(run(root, args)?)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
        .map_err(|e| format!("non-UTF-8 Git output: {e}"))
}

pub(super) struct Repository {
    pub(super) root: PathBuf,
    pub(super) head: String,
}

impl Repository {
    pub(super) fn open(directory: &Path, revision: &str) -> Result<Self, String> {
        let root: PathBuf = line(
            directory,
            &["rev-parse".as_ref(), "--show-toplevel".as_ref()],
        )?
        .into();
        let resolve = |rev: &str| {
            line(
                &root,
                &[
                    "rev-parse".as_ref(),
                    "--verify".as_ref(),
                    "--end-of-options".as_ref(),
                    format!("{rev}^{{commit}}").as_ref(),
                ],
            )
        };
        let head = resolve("HEAD")?;
        if revision != "HEAD" && resolve(revision)? != head {
            return Err(
                "check out the requested revision first so TSRS sees its installed project".into(),
            );
        }
        Ok(Self { root, head })
    }

    pub(super) fn parents(&self) -> Result<Vec<String>, String> {
        let headers = run(
            &self.root,
            &["cat-file".as_ref(), "-p".as_ref(), self.head.as_ref()],
        )?;
        Ok(String::from_utf8_lossy(&headers)
            .lines()
            .take_while(|s| !s.is_empty())
            .filter_map(|s| s.strip_prefix("parent ").map(str::to_owned))
            .collect())
    }

    pub(super) fn bases(&self, left: &str, right: &str) -> Result<Vec<String>, String> {
        Ok(line(
            &self.root,
            &[
                "merge-base".as_ref(),
                "--all".as_ref(),
                left.as_ref(),
                right.as_ref(),
            ],
        )?
        .lines()
        .map(str::to_owned)
        .collect())
    }

    pub(super) fn source(&self, rev: &str, path: &Path) -> Result<Option<String>, String> {
        let entry = run(
            &self.root,
            &[
                "ls-tree".as_ref(),
                "-z".as_ref(),
                rev.as_ref(),
                "--".as_ref(),
                path.as_os_str(),
            ],
        )?;
        if entry.is_empty() {
            return Ok(None);
        }
        let header = entry.split(|&b| b == b'\t').next().unwrap_or_default();
        let header = std::str::from_utf8(header).map_err(|e| e.to_string())?;
        let mut fields = header.split_ascii_whitespace();
        if !matches!(fields.next(), Some("100644" | "100755")) {
            return Ok(None);
        }
        let oid = fields.nth(1).ok_or("missing Git blob ID")?;
        let bytes = run(
            &self.root,
            &["cat-file".as_ref(), "blob".as_ref(), oid.as_ref()],
        )?;
        // A non-text candidate cannot supply a TypeScript import witness.
        Ok(String::from_utf8(bytes).ok())
    }

    pub(super) fn witnesses(
        &self,
        base: &str,
        parent: &str,
        scope: &Path,
        module: &str,
    ) -> Result<Vec<PathBuf>, String> {
        let mut pattern = String::from("['\"]");
        for ch in module.chars() {
            if ".^$*+?()[]{}|\\".contains(ch) {
                pattern.push('\\');
            }
            pattern.push(ch);
        }
        pattern.push_str("['\"]");
        let scope = if scope.as_os_str().is_empty() {
            Path::new(".")
        } else {
            scope
        };
        let paths = run(
            &self.root,
            &[
                "diff".as_ref(),
                "--no-ext-diff".as_ref(),
                "--no-textconv".as_ref(),
                "--no-renames".as_ref(),
                "--diff-filter=M".as_ref(),
                "--name-only".as_ref(),
                "-z".as_ref(),
                "-G".as_ref(),
                pattern.as_ref(),
                base.as_ref(),
                parent.as_ref(),
                "--".as_ref(),
                scope.as_os_str(),
            ],
        )?;
        paths
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| {
                let p = PathBuf::from(
                    std::str::from_utf8(p).map_err(|_| "non-UTF-8 Git witness path")?,
                );
                if !safe_relative(&p) {
                    return Err("invalid Git path".into());
                }
                Ok(p)
            })
            .collect()
    }

    pub(super) fn apply(&self, patch: &str) -> Result<(), String> {
        let mut child = command(&self.root)
            .args(["apply", "-p1", "--whitespace=nowarn", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let write = child
            .stdin
            .take()
            .expect("piped git stdin")
            .write_all(patch.as_bytes());
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        result(output)?;
        write.map_err(|e| e.to_string())
    }
}

pub(super) fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|p| matches!(p, Component::Normal(_)))
}
