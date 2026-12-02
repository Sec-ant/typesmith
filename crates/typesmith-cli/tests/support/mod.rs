//! Run fixture commands independently of the developer’s repository and Git settings.
use std::{ffi::OsStr, process::Command};

pub(super) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().get(..4).is_some_and(|prefix| {
            prefix == b"GIT_" || cfg!(windows) && prefix.eq_ignore_ascii_case(b"GIT_")
        }) {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1").env(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    );
    cmd
}

pub(super) fn git(root: &std::path::Path, args: &[&str]) -> Vec<u8> {
    let result = command("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Typesmith fixture",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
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
