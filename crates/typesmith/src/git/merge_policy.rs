//! Apply source repository merge settings without running installation-specific drivers.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

use super::{checked, command};

pub(super) struct MergePolicy {
    pub(super) merging: bool,
    default: String,
    filters: BTreeSet<String>,
    options: BTreeMap<String, Option<String>>,
    overrides: BTreeSet<String>,
}

impl MergePolicy {
    pub(super) fn read(root: &Path, merging: bool) -> Result<Self, String> {
        // Only these scalar settings affect rename detection or normalization.
        // Git's own parser handles boolean aliases, numeric limits, and precedence
        // between the diff.* and merge.* settings.
        let keys = r"^(merge\.(default|renames|renamelimit|directoryrenames|renormalize|(text|binary|union|set|unset|unspecified)\.(driver|name|recursive))|diff\.(renames|renamelimit)|core\.(autocrlf|eol)|filter\.(unset|unspecified)\.(clean|smudge|process|required))$";
        let output = command(root)
            // GIT_CONFIG overrides only the config subcommand, not a normal merge.
            .env_remove("GIT_CONFIG")
            .args(["config", "--null", "--get-regexp", keys])
            .output()
            .map_err(|e| format!("read Git merge configuration: {e}"))?;
        let mut options = BTreeMap::new();
        let mut overrides = BTreeSet::new();
        let mut filters = BTreeSet::new();
        if output.status.code() != Some(1) {
            let data = checked(output)?;
            for field in data.split(|b| *b == 0).filter(|f| !f.is_empty()) {
                let mut parts = field.splitn(2, |b| *b == b'\n');
                let key = std::str::from_utf8(parts.next().expect("nonempty config entry"))
                    .map_err(|e| e.to_string())?;
                let mut components = key.split('.');
                if let (Some(section), Some(name), Some(_)) =
                    (components.next(), components.next(), components.next())
                {
                    // An override's shell command is never copied or executed.
                    if section == "filter" {
                        filters.insert(name.to_owned());
                    } else {
                        overrides.insert(name.to_owned());
                    }
                } else {
                    let value = parts
                        .next()
                        .map(std::str::from_utf8)
                        .transpose()
                        .map_err(|e| e.to_string())?;
                    options.insert(key.to_owned(), value.map(str::to_owned));
                }
            }
        }
        let default = options
            .get("merge.default")
            .and_then(Option::as_deref)
            .unwrap_or("")
            .to_owned();
        if merging && !matches!(default.as_str(), "" | "text" | "binary" | "union") {
            return Err(format!(
                "external default Git merge driver is unsupported: {default}"
            ));
        }
        Ok(Self {
            merging,
            default,
            filters,
            options,
            overrides,
        })
    }

    pub(super) fn configure(&self, cmd: &mut Command) {
        for (key, value) in &self.options {
            cmd.arg("-c").arg(match value {
                Some(value) => format!("{key}={value}"),
                None => key.to_owned(),
            });
        }
    }

    /// Store checkout conversions locally so subsequent add and checkout-index agree.
    pub(super) fn configure_clone(&self, clone: &mut Command) {
        for key in ["core.autocrlf", "core.eol"] {
            if let Some(value) = self.options.get(key) {
                clone
                    .arg("--config")
                    .arg(format!("{key}={}", value.as_deref().unwrap_or("true")));
            }
        }
    }

    pub(super) fn check_filter(&self, value: &[u8]) -> Result<(), String> {
        if matches!(value, b"unset" | b"unspecified") {
            let name = std::str::from_utf8(value).expect("ASCII attribute state");
            if self.filters.contains(name) {
                return Err(format!(
                    "ambiguous Git filter attribute: {name} also names a registered filter"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn check_driver(&self, attribute: &[u8]) -> Result<(), String> {
        // check-attr renders a literal driver called "unset" exactly like -merge.
        // A registered driver with such a name makes the result ambiguous.
        if matches!(attribute, b"set" | b"unset" | b"unspecified") {
            let name = std::str::from_utf8(attribute).expect("ASCII attribute state");
            if self.overrides.contains(name) {
                return Err(format!(
                    "ambiguous Git merge attribute: {name} also names a registered driver"
                ));
            }
        }
        let name = match attribute {
            b"unset" | b"set" => return Ok(()),
            b"unspecified" => &self.default,
            b"text" => "text",
            b"binary" => "binary",
            b"union" => "union",
            _ => return Ok(()),
        };
        if self.overrides.contains(name) {
            return Err(format!(
                "external Git configuration overrides the built-in {name} merge driver"
            ));
        }
        Ok(())
    }
}
