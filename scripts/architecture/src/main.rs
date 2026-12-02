//! Verify the Typesmith product layers and report the edges used by the code.
mod documentation;
mod references;

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

// Equal rank means independent siblings: edges may only point strictly down.
fn rank(layer: &str) -> Option<u8> {
    match layer {
        "model" => Some(0),
        "git" | "checker" | "rewrite" => Some(1),
        "recovery" => Some(2),
        "engine" => Some(3),
        "ops" => Some(4),
        "cli" => Some(5),
        _ => None,
    }
}

#[derive(Default)]
struct Metrics {
    files: usize,
    single_file_dirs: usize,
    oversized: usize,
    names: BTreeMap<String, usize>,
}

fn source_files(
    dir: &Path,
    files: &mut Vec<PathBuf>,
    metrics: &mut Metrics,
) -> std::io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    // A crate with only src/main.rs or src/lib.rs is already in canonical form.
    if entries.len() == 1 && entries[0].file_name() == "mod.rs" {
        metrics.single_file_dirs += 1;
    }
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if !path.join("mod.rs").is_file() {
                return Err(std::io::Error::other(format!(
                    "module directory {} must use mod.rs",
                    path.display()
                )));
            }
            source_files(&path, files, metrics)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

fn redirects_module(meta: &syn::Meta) -> syn::Result<bool> {
    if meta.path().is_ident("path") {
        return Ok(true);
    }
    if let syn::Meta::List(list) = meta
        && list.path.is_ident("cfg_attr")
    {
        let arguments = list.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        )?;
        for attribute in arguments.iter().skip(1) {
            if redirects_module(attribute)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// Ignore unused filesystem aliases, but never certify a module whose contents
// were skipped by the source inventory.
fn declared_links(items: &[syn::Item], directory: &Path) -> Result<(), Box<dyn Error>> {
    for item in items {
        let syn::Item::Mod(module) = item else {
            continue;
        };
        for attribute in &module.attrs {
            if redirects_module(&attribute.meta)? {
                return Err(format!(
                    "module {} uses #[path] outside the conventional source layout",
                    module.ident
                )
                .into());
            }
        }
        let child = directory.join(module.ident.to_string());
        if let Some((_, items)) = &module.content {
            declared_links(items, &child)?;
        } else if let Some(link) = [child.with_extension("rs"), child.join("mod.rs"), child]
            .into_iter()
            .find(|path| path.is_symlink())
        {
            return Err(format!(
                "cannot verify module declared through symlink {}",
                link.display()
            )
            .into());
        }
    }
    Ok(())
}

fn module_path(relative: &Path) -> Vec<String> {
    let mut parts: Vec<_> = relative
        .with_extension("")
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    if parts.last().is_some_and(|part| part == "mod") {
        parts.pop();
    }
    parts
}

fn check() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates");
    let core = root.join("typesmith/src");
    let docs = root.join("../docs");
    let facade = syn::parse_file(&fs::read_to_string(core.join("lib.rs"))?)?;
    let exports = references::facade(&facade)?;
    let mut metrics = Metrics::default();
    let mut edges = BTreeSet::new();
    let mut layers = BTreeSet::new();
    let mut errors = Vec::new();
    for (src, cli) in [(core, false), (root.join("typesmith-cli/src"), true)] {
        let mut files = Vec::new();
        source_files(&src, &mut files, &mut metrics)?;
        // A nested module can refer to aliases in its parent's source file.
        files.sort_by_key(|path| {
            let relative = path
                .strip_prefix(&src)
                .expect("path beneath source directory");
            if matches!(relative.to_str(), Some("lib.rs" | "main.rs")) {
                0
            } else {
                module_path(relative).len()
            }
        });
        let mut scopes = BTreeMap::<Vec<String>, references::Names>::new();
        for path in files {
            let relative = path.strip_prefix(&src)?;
            let is_root = matches!(relative.to_str(), Some("lib.rs" | "main.rs"));
            let module = if is_root {
                Vec::new()
            } else {
                module_path(relative)
            };
            let source = fs::read_to_string(&path)?;
            let name = path.file_name().unwrap().to_string_lossy();
            metrics.files += 1;
            metrics.oversized += usize::from(source.lines().count() > 500);
            if !matches!(name.as_ref(), "mod.rs" | "lib.rs" | "main.rs") {
                *metrics.names.entry(name.into_owned()).or_default() += 1;
            }
            let file = syn::parse_file(&source)?;
            let directory: PathBuf = std::iter::once(src.as_path())
                .chain(module.iter().map(Path::new))
                .collect();
            declared_links(&file.items, &directory)?;
            let parents = (0..module.len())
                .map(|n| {
                    scopes
                        .get(&module[..n])
                        .cloned()
                        .ok_or_else(|| format!("missing parent scope for {}", path.display()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            scopes.insert(
                module.clone(),
                references::module_aliases(&file, cli, &parents),
            );
            if !cli && is_root {
                continue;
            }
            let layer = if cli { "cli" } else { &module[0] };
            layers.insert(layer.to_string());
            let Some(from_rank) = rank(layer) else {
                errors.push(format!(
                    "unregistered layer {layer} in {}",
                    relative.display()
                ));
                continue;
            };
            for target in references::references(&file, module.clone(), &exports, cli, parents) {
                if target == layer {
                    continue;
                }
                if rank(&target).is_none_or(|rank| rank >= from_rank) {
                    errors.push(format!("{}: {layer} -> {target}", relative.display()));
                }
                edges.insert((layer.to_string(), target));
            }
        }
    }
    if let Err(error) = documentation::verify(
        &fs::read_to_string(docs.join("design.md"))?,
        &fs::read_to_string(docs.join("diagrams/typesmith-architecture.svg"))?,
        &layers,
        &edges,
    ) {
        errors.push(error);
    }
    for (from, to) in &edges {
        println!("{from} -> {to}");
    }
    println!(
        "files={} edges={} violations={} single_file_module_dirs={} duplicate_filenames={} files_over_500_lines={}",
        metrics.files,
        edges.len(),
        errors.len(),
        metrics.single_file_dirs,
        metrics.names.values().filter(|&&n| n > 1).count(),
        metrics.oversized,
    );
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n").into())
    }
}

fn main() -> ExitCode {
    match check() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("architecture: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_cannot_move_declared_modules_outside_the_source_inventory() {
        for source in [
            r#"#[path="../foreign.rs"] mod hidden;"#,
            r#"#[cfg_attr(test, cfg_attr(unix, path="foreign.rs"))] mod hidden;"#,
        ] {
            let file = syn::parse_file(source).unwrap();
            assert!(declared_links(&file.items, Path::new("src")).is_err());
        }
    }
}
