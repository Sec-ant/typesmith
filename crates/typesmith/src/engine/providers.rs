//! Check that each proposed import reaches the same file as its parent-side witnesses.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::{environment, scratch};
use crate::{checker, git::Repository, recovery::Migration};

pub(super) fn verify(
    repo: &Repository,
    preview: &Path,
    executable: &Path,
    project: &Path,
    migrations: &BTreeSet<Migration>,
) -> Result<Option<String>, String> {
    if migrations.is_empty() {
        return Ok(None);
    }
    let mut by_parent = BTreeMap::<&str, Vec<&Migration>>::new();
    let mut queries = BTreeSet::new();
    for migration in migrations {
        by_parent
            .entry(&migration.donor)
            .or_default()
            .push(migration);
        queries.insert((migration.consumer.clone(), migration.module.clone()));
    }
    let targets = checker::resolutions(executable, preview, project, &queries)?;
    for (parent, proposed) in by_parent {
        let checkout = scratch(&repo.root)?;
        repo.checkout_revision(parent, checkout.path())
            .map_err(|error| format!("cannot verify the migration parent: {error}"))?;
        let donor = Repository::open(checkout.path(), parent)?;
        if let Some(reason) = environment::prepare(repo, &donor)? {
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
        for migration in proposed {
            let module = &migration.module;
            let consumer = &migration.consumer;
            let target = targets.get(&(consumer.clone(), module.clone()));
            if target.is_none()
                || !migration
                    .witnesses
                    .iter()
                    .all(|path| origins.get(&(path.clone(), module.clone())) == target)
            {
                return Ok(Some(format!(
                    "cannot confirm that {module} in {} resolves to the same provider as in the migration parent",
                    consumer.display()
                )));
            }
        }
    }
    Ok(None)
}
