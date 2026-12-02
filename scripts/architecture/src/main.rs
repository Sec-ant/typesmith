//! Verify the Typesmith product layers and report the edges used by the code.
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
        if entry.file_type()?.is_dir() {
            if !path.join("mod.rs").is_file() {
                return Err(std::io::Error::other(format!(
                    "module directory {} must use mod.rs",
                    path.display()
                )));
            }
            source_files(&path, files, metrics)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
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
    let facade = syn::parse_file(&fs::read_to_string(core.join("lib.rs"))?)?;
    let exports = references::facade(&facade)?;
    let mut metrics = Metrics::default();
    let mut edges = BTreeSet::new();
    let mut errors = Vec::new();
    for (src, cli) in [(core, false), (root.join("typesmith-cli/src"), true)] {
        let mut files = Vec::new();
        source_files(&src, &mut files, &mut metrics)?;
        for path in files {
            let relative = path.strip_prefix(&src)?;
            let module = module_path(relative);
            let source = fs::read_to_string(&path)?;
            let name = path.file_name().unwrap().to_string_lossy();
            metrics.files += 1;
            metrics.oversized += usize::from(source.lines().count() > 500);
            if !matches!(name.as_ref(), "mod.rs" | "lib.rs" | "main.rs") {
                *metrics.names.entry(name.into_owned()).or_default() += 1;
            }
            if !cli && relative == Path::new("lib.rs") {
                continue;
            }
            let layer = if cli { "cli" } else { &module[0] };
            let Some(from_rank) = rank(layer) else {
                errors.push(format!(
                    "unregistered layer {layer} in {}",
                    relative.display()
                ));
                continue;
            };
            let file = syn::parse_file(&source)?;
            for target in references::references(&file, module.clone(), &exports, cli) {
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
