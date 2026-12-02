//! Build Git merge trees in a temporary repository and export verified objects.

use std::{
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::{Repository, checked, command, git_path, line, run, with_input};

pub(crate) enum GitMerge {
    Conflict(Vec<PathBuf>),
    Submodule(PathBuf),
    Ready { tree: String },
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
fn check_drivers(mut cmd: Command, revision: &str, paths: &[u8]) -> Result<Vec<u8>, String> {
    let attrs = with_input(
        cmd.args([
            "check-attr",
            "--source",
            revision,
            "--stdin",
            "-z",
            "merge",
            "filter",
        ]),
        paths,
    )?;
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

impl Repository {
    pub(crate) fn candidate(
        &self,
        ours: &str,
        theirs: &str,
        dest: &Path,
    ) -> Result<GitMerge, String> {
        let resolve = |name: &str| {
            line(command(&self.root).args([
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{name}^{{commit}}"),
            ]))
        };
        let left = resolve(ours)?;
        let right = resolve(theirs)?;
        let mut paths =
            run(command(&self.root).args(["ls-tree", "-r", "--name-only", "-z", &left]))?;
        paths.extend(run(command(&self.root).args([
            "ls-tree",
            "-r",
            "--name-only",
            "-z",
            &right,
        ]))?);
        let default_driver = line(command(&self.root).args([
            "config",
            "--default",
            "text",
            "--get",
            "merge.default",
        ]))?;
        if !matches!(default_driver.as_str(), "text" | "binary" | "union") {
            return Err(format!(
                "external default Git merge driver is unsupported: {default_driver}"
            ));
        }
        run(isolated(&self.root)
            .args([
                "clone",
                "--template=",
                "--quiet",
                "--local",
                "--shared",
                "--no-checkout",
                "--no-tags",
                "--single-branch",
                "--",
            ])
            .arg(&self.root)
            .arg(dest))?;
        for revision in [&left, &right] {
            let effective = check_drivers(command(&self.root), revision, &paths)?;
            if check_drivers(isolated(dest), revision, &paths)? != effective {
                return Err(
                    "local Git attributes differ from the versioned merge or filter attributes"
                        .into(),
                );
            }
        }
        // A --no-checkout clone has no index or working-tree .gitattributes.
        // A normal merge reads the first parent's merge drivers.
        let output = isolated(dest)
            .env("GIT_ATTR_SOURCE", &left)
            .arg("-c")
            .arg(format!("merge.default={default_driver}"))
            .args([
                "merge-tree",
                "--write-tree",
                "-z",
                "--name-only",
                "--no-messages",
                &left,
                &right,
            ])
            .output()
            .map_err(|error| format!("run git merge-tree: {error}"))?;
        if output.status.code() == Some(1) {
            let paths = output
                .stdout
                .split(|b| *b == 0)
                .skip(1)
                .take_while(|p| !p.is_empty())
                .map(|p| git_path(p).map(Path::to_path_buf))
                .collect::<Result<Vec<_>, _>>()?;
            if !paths.is_empty() {
                return Ok(GitMerge::Conflict(paths));
            }
        }
        let bytes = checked(output)?;
        let oid = bytes.strip_suffix(b"\0").unwrap_or(&bytes);
        let tree = std::str::from_utf8(oid)
            .map_err(|error| error.to_string())?
            .to_owned();
        let entries = run(isolated(dest).args(["ls-tree", "-r", "-z", &tree]))?;
        let mut merged_paths = Vec::new();
        for entry in entries.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
            let separator = entry
                .iter()
                .position(|b| *b == b'\t')
                .ok_or("invalid Git tree entry")?;
            let path = &entry[separator + 1..];
            if entry.starts_with(b"160000 commit ") {
                return Ok(GitMerge::Submodule(git_path(path)?.to_owned()));
            }
            merged_paths.extend_from_slice(path);
            merged_paths.push(0);
        }
        check_drivers(isolated(dest), &tree, &merged_paths)?;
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
        run(isolated(dest).args(["checkout", "--quiet", "--detach", &commit, "--"]))?;
        Ok(GitMerge::Ready { tree })
    }

    pub(crate) fn export_tree(
        &self,
        candidate: &Path,
        files: &[PathBuf],
    ) -> Result<String, String> {
        if !files.is_empty() {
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
