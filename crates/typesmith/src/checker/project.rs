//! Identify the root sources and include directories selected by a compiler configuration.

use serde::Deserialize;
use std::{
    collections::BTreeSet,
    io,
    path::{Component, Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectConfig {
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    include: Vec<PathBuf>,
    compiler_options: OutputOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutputOptions {
    generate_trace: Option<String>,
    generate_cpu_profile: Option<String>,
}

impl ProjectConfig {
    pub(super) fn checkable(&self, project: &Path) -> Result<(), String> {
        if self.files.is_empty() {
            return Err(format!(
                "{} selects no root files; use --project to select a tsconfig with source files",
                project.display()
            ));
        }
        if self.compiler_options.generate_trace.is_some()
            || self.compiler_options.generate_cpu_profile.is_some()
        {
            return Err(format!(
                "{} enables compiler trace or CPU profile output; select a project without these file outputs",
                project.display()
            ));
        }
        Ok(())
    }
}

pub(super) fn config_path(root: &Path, project: &Path) -> PathBuf {
    let path = root.join(project);
    if path.is_dir() {
        path.join("tsconfig.json")
    } else {
        path
    }
}

// An include prefix can legitimately have no files yet. Resolve its existing
// ancestors, including symlinks, before appending the missing components.
fn resolve(path: &Path) -> Result<PathBuf, String> {
    match path.canonicalize() {
        Ok(physical) => Ok(physical),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            let parent = path.parent().ok_or_else(|| error.to_string())?;
            if path.is_symlink() {
                let target = std::fs::read_link(path).map_err(|e| e.to_string())?;
                return resolve(&parent.join(target));
            }
            let mut physical = resolve(parent)?;
            match path.components().next_back() {
                Some(Component::Normal(part)) => physical.push(part),
                Some(Component::ParentDir) => {
                    physical.pop();
                }
                _ => return Err(error.to_string()),
            }
            Ok(physical)
        }
        Err(error) => Err(format!(
            "resolve compiler input {}: {error}",
            path.display()
        )),
    }
}

impl ProjectConfig {
    pub(super) fn scope(
        &self,
        root: &Path,
        project: &Path,
    ) -> Result<(BTreeSet<PathBuf>, bool), String> {
        let root = root
            .canonicalize()
            .map_err(|error| format!("resolve checker directory: {error}"))?;
        let config = config_path(&root, project);
        let base = config.parent().ok_or("project has no parent directory")?;
        let mut roots = BTreeSet::new();
        let mut external = false;
        for file in &self.files {
            let file = resolve(&base.join(file))?;
            external |= !file.starts_with(&root);
            roots.insert(file.strip_prefix(&root).unwrap_or(&file).to_owned());
        }
        for pattern in &self.include {
            let mut literal = PathBuf::new();
            for component in pattern.components() {
                if component.as_os_str().to_string_lossy().contains(['*', '?']) {
                    break;
                }
                literal.push(component);
            }
            external |= !resolve(&base.join(literal))?.starts_with(&root);
        }
        Ok((roots, external))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn includes_follow_dangling_links_to_their_future_target_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        let config: ProjectConfig = serde_json::from_str(
            r#"{"compilerOptions":{},"files":["./a.ts"],"include":["generated/**/*.ts"]}"#,
        )
        .unwrap();
        let link = root.join("pkg/generated");
        std::os::unix::fs::symlink("../../future-output", &link).unwrap();
        assert!(
            config
                .scope(&root, Path::new("pkg/tsconfig.json"))
                .unwrap()
                .1
        );
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("../future-output", link).unwrap();
        assert!(
            !config
                .scope(&root, Path::new("pkg/tsconfig.json"))
                .unwrap()
                .1
        );
    }

    #[test]
    fn an_external_include_remains_external_even_when_it_matches_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        let config: ProjectConfig = serde_json::from_str(
            r#"{"compilerOptions":{},"files":["./a.ts"],"include":["./*.ts","../../generated/**/*.ts"]}"#,
        ).unwrap();
        let (files, external) = config.scope(&root, Path::new("pkg/tsconfig.json")).unwrap();
        assert_eq!(files, BTreeSet::from([PathBuf::from("pkg/a.ts")]));
        assert!(external);
    }
}
