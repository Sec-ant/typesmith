//! Check that each proposed import reaches the same file as its parent-side witnesses.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use super::{environment, patch::read_source, scratch};
use crate::{
    checker,
    git::Repository,
    recovery::{self, Migration},
    rewrite,
};

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) migrations: BTreeSet<Migration>,
    pub(super) bindings: BTreeSet<CallBinding>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CallBinding {
    pub(super) file: PathBuf,
    pub(super) local: String,
    pub(super) imported: String,
    pub(super) provider: PathBuf,
}

fn exports_values(
    root: &Path,
    provider: &Path,
    required: &BTreeSet<String>,
    cache: &mut BTreeMap<PathBuf, BTreeSet<String>>,
) -> Result<bool, String> {
    if required.is_empty() {
        return Ok(true);
    }
    let available = match cache.entry(provider.to_owned()) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => entry.insert(rewrite::value_exports(
            provider,
            &read_source(root, provider)?,
        )),
    };
    Ok(required.is_subset(available))
}

pub(super) fn verify(
    repo: &Repository,
    preview: &Path,
    executable: &Path,
    project: &Path,
    evidence: &Evidence,
    verbatim_module_syntax: bool,
) -> Result<Option<String>, String> {
    if evidence.migrations.is_empty() {
        return Ok(None);
    }
    let mut by_parent = BTreeMap::<&str, Vec<&Migration>>::new();
    let mut queries = BTreeSet::new();
    let mut changed_runtime_imports = BTreeSet::new();
    let executes_import = |migration: &Migration| {
        !migration.values.is_empty() || (verbatim_module_syntax && !migration.declaration_type_only)
    };
    for migration in &evidence.migrations {
        if executes_import(migration) {
            changed_runtime_imports.insert(&migration.consumer);
        }
        by_parent
            .entry(&migration.donor)
            .or_default()
            .push(migration);
        queries.insert((migration.consumer.clone(), migration.module.clone()));
    }
    let mut expected = BTreeSet::new();
    let mut calls = BTreeMap::new();
    for binding in &evidence.bindings {
        // The declaration still has the same body, but a helper it calls can now
        // come from a different implementation after composing the import edit.
        if changed_runtime_imports.contains(&binding.provider) {
            return Ok(Some(format!(
                "the composed edits change a runtime import in the adapted provider {}",
                binding.provider.display()
            )));
        }
        if !evidence
            .migrations
            .iter()
            .any(|m| m.consumer == binding.file)
        {
            continue;
        }
        let parsed = match calls.entry(&binding.file) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                rewrite::imported_calls(&binding.file, &read_source(preview, &binding.file)?),
            ),
        };
        let Some(call) = parsed
            .iter()
            .find(|c| c.local == binding.local && c.imported == binding.imported)
        else {
            return Ok(Some(
                "the repaired call lost its original import binding".into(),
            ));
        };
        let query = (binding.file.clone(), call.module.clone());
        queries.insert(query.clone());
        expected.insert((query, &binding.provider));
    }
    let targets = checker::resolutions(executable, preview, project, &queries)?;
    for ((file, module), expected) in expected {
        if targets.get(&(file.clone(), module.clone())) != Some(expected)
            || !recovery::runtime_provider(preview, &file, &module, expected)
        {
            return Ok(Some(format!(
                "the composed edits redirect the adapted call in {} to a different provider",
                file.display()
            )));
        }
    }
    let mut final_exports = BTreeMap::new();
    for (parent, proposed) in by_parent {
        let checkout = scratch(&repo.root)?;
        repo.checkout_revision(parent, checkout.path())
            .map_err(|error| format!("cannot verify the migration parent: {error}"))?;
        let donor = Repository::open(checkout.path(), parent)?;
        if let Some(reason) = environment::prepare_history(repo, &donor, project, executable)? {
            return Ok(Some(format!(
                "migration parent has incompatible installation inputs: {reason}"
            )));
        }
        let queries = proposed
            .iter()
            .flat_map(|m| {
                m.witnesses
                    .iter()
                    .map(|path| (path.clone(), m.module.clone()))
            })
            .collect();
        let origins = checker::resolutions(executable, &donor.root, project, &queries)?;
        let mut parent_exports = BTreeMap::new();
        for migration in proposed {
            let module = &migration.module;
            let consumer = &migration.consumer;
            let invalid = || {
                Some(format!(
                    "cannot confirm that {module} in {} resolves to the same provider as in the migration parent",
                    consumer.display()
                ))
            };
            let Some(target) = targets.get(&(consumer.clone(), module.clone())) else {
                return Ok(invalid());
            };
            let values = &migration.values;
            let loads_module = executes_import(migration);
            if !migration.witnesses.iter().all(|path| {
                origins.get(&(path.clone(), module.clone())) == Some(target)
                    && (!loads_module
                        || recovery::runtime_provider(&donor.root, path, module, target))
            }) || !recovery::same_provider_scope(preview, &donor.root, target)
                || (loads_module && !recovery::runtime_provider(preview, consumer, module, target))
                || !exports_values(preview, target, values, &mut final_exports)?
                || !exports_values(&donor.root, target, values, &mut parent_exports)?
            {
                return Ok(invalid());
            }
        }
    }
    Ok(None)
}
