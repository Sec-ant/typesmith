//! Public repair behavior with a real checker and a Git-normalized checkout.
use std::{fs, path::Path, process::Command};

use typesmith::{RepairOptions, RepairOutcome, repair};

fn git(root: &Path, args: &[&str]) -> Vec<u8> {
    let result = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=TypeSmith test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "--all"]);
    git(root, &["commit", "-qm", message]);
}

#[test]
#[ignore = "requires TSRS; just replay supplies the pinned executable"]
fn repairs_a_crlf_checkout_without_losing_local_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "base"]);
    fs::write(root.join(".gitattributes"), "*.ts text eol=crlf\n").unwrap();
    fs::write(root.join("tsconfig.json"), r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","types":[],"lib":["es5"]}}"#).unwrap();
    fs::write(root.join("old.ts"), "export const read = 1;\n").unwrap();
    let peer = "import { read } from './old';\nexport { read };\n";
    fs::write(root.join("peer.ts"), peer).unwrap();
    commit(root, "publish a module");
    git(root, &["switch", "-qc", "migration"]);
    git(root, &["mv", "old.ts", "new.ts"]);
    fs::write(root.join("peer.ts"), peer.replace("./old", "./new")).unwrap();
    commit(root, "move the module and migrate a peer");
    git(root, &["switch", "-qc", "consumer", "base"]);
    let path = root.join("new consumer.ts");
    let text =
        "const emoji = '🦀'; import { read } from './old';\nexport const result = emoji + read;";
    fs::write(&path, text).unwrap();
    commit(root, "add a consumer at the old path");
    git(root, &["switch", "-q", "migration"]);
    git(
        root,
        &["merge", "--no-ff", "-qm", "merge consumer", "consumer"],
    );

    assert_eq!(
        git(root, &["show", "HEAD:new consumer.ts"]),
        text.as_bytes()
    );
    let checkout = text.replace('\n', "\r\n");
    assert_eq!(fs::read(&path).unwrap(), checkout.as_bytes());
    let mut options = RepairOptions {
        directory: root.to_owned(),
        checker: std::env::var_os("TSRS_BIN")
            .unwrap_or_else(|| "tsrs".into())
            .into(),
        ..RepairOptions::default()
    };
    assert!(matches!(
        repair(&options).unwrap(),
        RepairOutcome::Repaired { .. }
    ));
    assert_eq!(fs::read(&path).unwrap(), checkout.as_bytes());

    options.write = true;
    let with_edit = format!("{checkout}\r\n// local edit");
    fs::write(&path, &with_edit).unwrap();
    assert!(matches!(
        repair(&options).unwrap(),
        RepairOutcome::Unresolved { .. }
    ));
    assert_eq!(fs::read(&path).unwrap(), with_edit.as_bytes());

    fs::write(&path, &checkout).unwrap();
    assert!(matches!(
        repair(&options).unwrap(),
        RepairOutcome::Repaired { .. }
    ));
    assert_eq!(
        fs::read(&path).unwrap(),
        checkout.replace("./old", "./new").as_bytes()
    );
    assert!(matches!(repair(&options).unwrap(), RepairOutcome::Clean));
}
