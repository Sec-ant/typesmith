//! Public repair behavior with a real checker and a Git-normalized checkout.
use std::{fs, path::Path, process::Command};

use typesmith::{RepairOptions, RepairOutcome, repair};

fn git(root: &Path, args: &[&str]) -> Vec<u8> {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().get(..4).is_some_and(|prefix| {
            prefix == b"GIT_" || cfg!(windows) && prefix.eq_ignore_ascii_case(b"GIT_")
        }) {
            command.env_remove(key);
        }
    }
    let result = command
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Typesmith test",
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

#[cfg(windows)]
#[test]
fn fixture_git_add_uses_its_own_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("input.ts"), "export {};").unwrap();
    git(root, &["add", "input.ts"]);
    assert!(root.join(".git/index").is_file());
    assert_eq!(git(root, &["ls-files", "-z"]), b"input.ts\0");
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
    let peer_path = root.join("second consumer.ts");
    fs::write(&path, text).unwrap();
    fs::write(&peer_path, text).unwrap();
    let line_forms = [
        ("bom.ts", "\u{feff}"),
        ("carriage-return.ts", "export {};\r"),
        ("line-separator.ts", "export {};\u{2028}"),
        ("paragraph-separator.ts", "export {};\u{2029}"),
    ];
    let import = "import { read } from './old'; export { read };";
    for (file, prefix) in line_forms {
        fs::write(root.join(file), format!("{prefix}{import}")).unwrap();
    }
    commit(root, "add consumers at the old path");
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
    fs::write(&peer_path, &with_edit).unwrap();
    assert!(matches!(
        repair(&options).unwrap(),
        RepairOutcome::Unresolved { .. }
    ));
    assert_eq!(fs::read(&peer_path).unwrap(), with_edit.as_bytes());
    assert_eq!(fs::read(&path).unwrap(), checkout.as_bytes());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    fs::write(&peer_path, &checkout).unwrap();
    assert!(matches!(
        repair(&options).unwrap(),
        RepairOutcome::Repaired { .. }
    ));
    assert_eq!(
        fs::read(&path).unwrap(),
        checkout.replace("./old", "./new").as_bytes()
    );
    assert_eq!(
        fs::read(&peer_path).unwrap(),
        checkout.replace("./old", "./new").as_bytes()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o640
        );
    }
    for (file, prefix) in line_forms {
        let expected = format!("{prefix}{}", import.replace("./old", "./new"));
        assert_eq!(
            fs::read(root.join(file)).unwrap(),
            expected.as_bytes(),
            "{file}"
        );
    }
    assert!(matches!(repair(&options).unwrap(), RepairOutcome::Clean));
}
