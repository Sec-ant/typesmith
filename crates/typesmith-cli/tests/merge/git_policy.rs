//! Check Git's conflict reports, rename policy and merge-driver selection.
use super::{commit, git, merge, support};
use std::{ffi::OsStr, fs, path::Path};

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn candidate_honors_the_first_parents_union_merge_driver() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(root.join("app.ts"), "export {};\n").unwrap();
    fs::write(root.join("items.txt"), "base\n").unwrap();
    commit(root, "base");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(root.join("items.txt"), "topic\n").unwrap();
    commit(root, "update items");
    git(root, &["switch", "-q", "ours"]);
    fs::write(root.join("items.txt"), "ours\n").unwrap();
    fs::write(root.join(".gitattributes"), "*.txt merge=union\n").unwrap();
    commit(root, "merge both lists when items change");
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let output = merge(root, &["--write-tree"], &checker, 0);
    let tree = std::str::from_utf8(&output.stdout).unwrap().trim();
    assert_eq!(
        git(root, &["show", &format!("{tree}:items.txt")]),
        b"ours\ntopic\n"
    );
}

fn directory_rename_history(root: &Path, collision: bool) {
    git(root, &["init", "-qb", "ours"]);
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"types":[],"lib":["es5"]},"files":["app.ts"]}"#,
    )
    .unwrap();
    fs::write(root.join("app.ts"), "export {};\n").unwrap();
    fs::create_dir(root.join("z")).unwrap();
    fs::write(root.join("z/base.txt"), "entry\n").unwrap();
    commit(root, "publish directory");
    git(root, &["branch", "topic"]);
    git(root, &["mv", "z", "y"]);
    commit(root, "rename directory");
    git(root, &["switch", "-q", "topic"]);
    fs::write(root.join("z/extra.txt"), "added under original directory\n").unwrap();
    if collision {
        fs::create_dir(root.join("y")).unwrap();
        fs::write(root.join("y/extra.txt"), "already at destination\n").unwrap();
    }
    commit(root, "add a file under the original directory");
    git(root, &["switch", "-q", "ours"]);
}

#[test]
fn implicit_directory_collision_has_conflict_details_without_unmerged_index_entries() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, true);
    git(root, &["config", "merge.directoryRenames", "conflict"]);
    // GIT_CONFIG changes "git config" output, but does not change an actual merge.
    let override_file = root.join("alternate.config");
    fs::write(&override_file, "[merge]\n\trenames = false\n").unwrap();
    let output = support::command(env!("CARGO_BIN_EXE_typesmith"))
        .current_dir(root)
        .env("GIT_CONFIG", override_file)
        .args([
            "merge",
            "topic",
            "--json",
            "--checker",
            "unavailable-checker",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(outcome["status"], "conflicted");
    assert_eq!(
        outcome["paths"],
        serde_json::json!(["y/extra.txt", "z/extra.txt"])
    );
    assert!(
        outcome["messages"].as_array().unwrap().iter().any(|m| m
            .as_str()
            .unwrap()
            .contains("y/extra.txt")
            && m.as_str().unwrap().contains("z/extra.txt"))
    );
}

#[test]
fn content_conflicts_and_directory_collisions_are_both_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, true);
    git(root, &["config", "merge.directoryRenames", "conflict"]);
    for branch in ["topic", "ours"] {
        git(root, &["switch", "-q", branch]);
        fs::write(
            root.join("app.ts"),
            format!("export const branch = '{branch}';"),
        )
        .unwrap();
        commit(root, "edit shared source");
    }
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 1);
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        result["paths"],
        serde_json::json!(["app.ts", "y/extra.txt", "z/extra.txt"])
    );
}

#[test]
fn a_path_created_by_directory_rename_checks_its_source_attributes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, false);
    git(root, &["config", "merge.directoryRenames", "true"]);
    fs::write(root.join(".gitattributes"), "y/extra.txt merge=example\n").unwrap();
    commit(
        root,
        "select driver for a destination absent from the parent trees",
    );
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
    let result: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .contains("y/extra.txt selects merge=example")
    );
}

#[test]
fn an_attribute_state_can_also_name_a_registered_driver() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, false);
    git(root, &["config", "merge.unset.driver", "false"]);
    fs::write(root.join(".gitattributes"), "app.ts merge=unset\n").unwrap();
    commit(root, "select driver named unset");
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
    let result: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .contains("unset also names a registered driver")
    );
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn source_policy_selects_the_destination_of_additions_under_a_renamed_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    directory_rename_history(root, false);
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    for (directory, diff_renames, merge_renames, expected) in [
        ("yes", true, None, "y/extra.txt"),
        ("off", true, None, "z/extra.txt"),
        ("yes", false, None, "z/extra.txt"),
        ("yes", false, Some(true), "y/extra.txt"),
        ("yes", true, Some(false), "z/extra.txt"),
    ] {
        git(root, &["config", "merge.directoryRenames", directory]);
        git(root, &["config", "diff.renames", &diff_renames.to_string()]);
        if let Some(setting) = merge_renames {
            git(root, &["config", "merge.renames", &setting.to_string()]);
        }
        let expected_tree = git(root, &["merge-tree", "--write-tree", "ours", "topic"]);
        let output = merge(root, &["--write-tree"], &checker, 0);
        assert_eq!(output.stdout, expected_tree);
        let tree = std::str::from_utf8(&output.stdout).unwrap().trim();
        assert_eq!(
            git(root, &["show", &format!("{tree}:{expected}")]),
            b"added under original directory\n"
        );
    }
}

#[test]
fn source_driver_registered_under_a_builtin_name_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    fs::write(root.join(".gitattributes"), "*.txt merge=union\n").unwrap();
    fs::write(root.join("items.txt"), "base\n").unwrap();
    commit(root, "use a named merge driver");
    git(root, &["branch", "topic"]);
    fs::write(root.join("items.txt"), "ours\n").unwrap();
    commit(root, "ours");
    git(root, &["switch", "-q", "topic"]);
    fs::write(root.join("items.txt"), "topic\n").unwrap();
    commit(root, "topic");
    git(root, &["switch", "-q", "ours"]);
    git(root, &["config", "merge.union.driver", "false"]);
    let output = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
    let outcome: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(outcome["status"], "error");
    let reason = outcome["message"].as_str().unwrap();
    assert!(
        reason.contains("union") && reason.contains("overrides"),
        "{reason}"
    );
}

#[test]
fn configured_filters_with_names_resembling_attribute_states_are_reported() {
    for state in ["unset", "unspecified"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        directory_rename_history(root, false);
        git(root, &["config", "merge.directoryRenames", "true"]);
        fs::write(
            root.join(".gitattributes"),
            format!("y/extra.txt filter={state}\n"),
        )
        .unwrap();
        commit(root, "set a filter on the generated destination");
        git(
            root,
            &["config", &format!("filter.{state}.smudge"), "false"],
        );
        let out = merge(root, &["--json"], OsStr::new("unavailable-checker"), 2);
        let json: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert!(
            json["message"]
                .as_str()
                .unwrap()
                .contains(&format!("{state} also names a registered filter"))
        );
    }
}

#[test]
#[ignore = "requires the selected compiler"]
fn merge_renormalization_honors_the_sources_autocrlf() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "ours"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(root.join("app.ts"), "export {};").unwrap();
    let path = root.join("lines.txt");
    fs::write(&path, b"one\r\ntwo\r\nthree\r\n").unwrap();
    commit(root, "publish CRLF lines");
    git(root, &["switch", "-qc", "topic"]);
    fs::write(&path, b"one\r\ntwo\r\nTHREE\r\n").unwrap();
    commit(root, "edit the final line with CRLF");
    git(root, &["switch", "-q", "ours"]);
    fs::write(&path, b"ONE\ntwo\nthree\n").unwrap();
    commit(root, "normalize and edit the first line");
    git(root, &["config", "core.autocrlf", "input"]);
    git(root, &["config", "merge.renormalize", "true"]);
    let expected = git(root, &["merge-tree", "--write-tree", "ours", "topic"]);
    let checker = std::env::var_os("TSRS_BIN").unwrap_or_else(|| "tsrs".into());
    let result = merge(root, &["--write-tree"], &checker, 0);
    assert_eq!(result.stdout, expected);
    let tree = std::str::from_utf8(&expected).unwrap().trim();
    assert_eq!(
        git(root, &["show", &format!("{tree}:lines.txt")]),
        b"ONE\ntwo\nTHREE\n"
    );
}
