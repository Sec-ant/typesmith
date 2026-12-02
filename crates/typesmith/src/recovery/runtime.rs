//! Confirm a finite set of runtime targets independently of the compiler's paths mapping.
use serde_json::Value;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

fn append(path: &Path, extension: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(extension);
    PathBuf::from(name)
}

// Explicit JS can name its corresponding TS source before emission. With no
// suffix, allow a single source or index only. Competing JS, TS or native
// entries change what the caller's loader could select.
fn file_matches(request: &Path, provider: &Path) -> bool {
    let extension = request.extension().and_then(|value| value.to_str());
    let extensions: &[&str] = match extension {
        Some("js") => &[".js", ".ts", ".tsx"],
        Some("jsx") => &[".jsx", ".tsx"],
        Some("mjs") => &[".mjs", ".mts"],
        Some("cjs") => &[".cjs", ".cts"],
        Some("ts" | "tsx" | "mts" | "cts") => {
            return request.canonicalize().ok().as_deref() == Some(provider);
        }
        Some(_) => return false,
        None => &[
            "", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".json", ".node",
        ],
    };
    let stem = if extension.is_some() {
        request.with_extension("")
    } else {
        request.to_owned()
    };
    let mut candidates: Vec<_> = extensions
        .iter()
        .map(|suffix| append(&stem, suffix))
        .collect();
    if extension.is_none() && request.is_dir() {
        if request.join("package.json").exists() {
            return false;
        }
        let index = request.join("index");
        candidates.extend(extensions.iter().map(|suffix| append(&index, suffix)));
    }
    let mut existing = candidates.into_iter().filter(|path| path.is_file());
    existing
        .next()
        .and_then(|path| path.canonicalize().ok())
        .as_deref()
        == Some(provider)
        && existing.next().is_none()
}

// Package-map targets are URL paths. Inspect segments before filesystem
// normalization, which discards the very "." segments that Node rejects.
fn package_target(relative: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for raw in relative.split('/') {
        let bytes = raw.as_bytes();
        if raw.contains(['?', '#'])
            || raw.trim_ascii_end() != raw
            || bytes.iter().enumerate().any(|(i, b)| {
                b.is_ascii_control()
                    || (*b == b'%'
                        && !bytes
                            .get(i + 1..i + 3)
                            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)))
            })
        {
            return None;
        }
        let segment = percent_encoding::percent_decode_str(raw)
            .decode_utf8()
            .ok()?;
        if matches!(segment.as_ref(), "" | "." | "..")
            || segment.eq_ignore_ascii_case("node_modules")
            || segment.contains(['/', '\\', '\0'])
        {
            return None;
        }
        path.push(segment.as_ref());
    }
    Some(path)
}

fn target_matches(
    entry: &Value,
    package: &Path,
    capture: &str,
    provider: &Path,
    mode: Option<&str>,
) -> bool {
    match entry {
        Value::String(value) => value.strip_prefix("./").is_some_and(|relative| {
            // Unlike ordinary relative imports, package maps name the file exactly.
            package_target(&relative.replace('*', capture))
                .and_then(|path| package.join(path).canonicalize().ok())
                .as_deref()
                == Some(provider)
        }),
        // Require all supported loader modes to agree, and a runtime fallback.
        // A types-only declaration carries no evidence of the executable entry.
        Value::Object(fields) => {
            (fields.contains_key("default")
                || (fields.contains_key("import") && fields.contains_key("require"))
                || mode.is_some_and(|kind| fields.contains_key(kind)))
                && fields
                    .iter()
                    .filter(|(key, _)| {
                        !matches!(
                            (mode, key.as_str()),
                            (Some("import"), "require") | (Some("require"), "import")
                        )
                    })
                    .all(|(key, value)| {
                        key != "types"
                            && !key.starts_with("types@")
                            && target_matches(value, package, capture, provider, mode)
                    })
        }
        _ => false,
    }
}

// Exact keys win. With wildcard patterns we require all matching alternatives
// to agree; this also handles manifests with overlapping entries conservatively.
fn mapping_matches(
    table: &Value,
    request: &str,
    package: &Path,
    provider: &Path,
    mode: Option<&str>,
) -> bool {
    let Some(entries) = table.as_object() else {
        return false;
    };
    if let Some(exact) = entries.get(request) {
        return target_matches(exact, package, "", provider, mode);
    }
    let mut matching = entries
        .iter()
        .filter_map(|(key, target)| {
            let (prefix, suffix) = key.split_once('*')?;
            let capture = request.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((target, capture))
        })
        .peekable();
    matching.peek().is_some()
        && matching.all(|(target, capture)| {
            // Node also validates the wildcard subpath itself, even when
            // text around '*' would turn '..' into an ordinary filename.
            package_target(capture).is_some()
                && target_matches(target, package, capture, provider, mode)
        })
}

fn manifest(directory: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(directory.join("package.json")).ok()?).ok()
}

// Bare built-ins take precedence over packages, including self-references.
// The public built-ins and their legacy internal names come from Node's
// module.builtinModules. New prefix-only modules do not occupy bare names.
fn builtin(specifier: &str) -> bool {
    matches!(
        specifier,
        "_http_agent"
            | "_http_client"
            | "_http_common"
            | "_http_incoming"
            | "_http_outgoing"
            | "_http_server"
            | "_stream_duplex"
            | "_stream_passthrough"
            | "_stream_readable"
            | "_stream_transform"
            | "_stream_wrap"
            | "_stream_writable"
            | "_tls_common"
            | "_tls_wrap"
            | "assert"
            | "assert/strict"
            | "async_hooks"
            | "buffer"
            | "child_process"
            | "cluster"
            | "console"
            | "constants"
            | "crypto"
            | "dgram"
            | "diagnostics_channel"
            | "dns"
            | "dns/promises"
            | "domain"
            | "events"
            | "fs"
            | "fs/promises"
            | "http"
            | "http2"
            | "https"
            | "inspector"
            | "inspector/promises"
            | "module"
            | "net"
            | "os"
            | "path"
            | "path/posix"
            | "path/win32"
            | "perf_hooks"
            | "process"
            | "punycode"
            | "querystring"
            | "readline"
            | "readline/promises"
            | "repl"
            | "stream"
            | "stream/consumers"
            | "stream/promises"
            | "stream/web"
            | "string_decoder"
            | "sys"
            | "timers"
            | "timers/promises"
            | "tls"
            | "trace_events"
            | "tty"
            | "url"
            | "util"
            | "util/types"
            | "v8"
            | "vm"
            | "wasi"
            | "worker_threads"
            | "zlib"
    )
}

pub(super) fn matches(root: &Path, importer: &Path, module: &str, provider: &Path) -> bool {
    let mode = match importer.extension().and_then(|s| s.to_str()) {
        Some("mts") => Some("import"),
        Some("cts") => Some("require"),
        _ => None,
    };
    let Some(dir) = importer.parent().map(|path| root.join(path)) else {
        return false;
    };
    let Some(name) = provider.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    if [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        return false;
    }
    let Ok(provider) = root.join(provider).canonicalize() else {
        return false;
    };
    if module.starts_with("./") || module.starts_with("../") {
        return file_matches(&dir.join(module), &provider);
    }
    let ancestors = || dir.ancestors().take_while(|path| path.starts_with(root));
    let scope = ancestors().find(|path| path.join("package.json").is_file());
    if module.starts_with('#') {
        return scope.is_some_and(|scope| {
            manifest(scope)
                .and_then(|json| json.get("imports").cloned())
                .is_some_and(|map| mapping_matches(&map, module, scope, &provider, mode))
        });
    }
    let name = super::policy::package_name(module);
    if name.is_empty()
        || builtin(module)
        || module.contains(':')
        || module.starts_with('.')
        || module.contains('\\')
    {
        return false;
    }
    let package = scope
        .filter(|dir| {
            manifest(dir).is_some_and(|json| json["name"] == name && json.get("exports").is_some())
        })
        .map(Path::to_owned)
        .or_else(|| {
            ancestors()
                .map(|path| path.join("node_modules").join(name))
                .find(|path| path.is_dir())
        });
    let Some(package) = package else { return false };
    let Some(json) = manifest(&package) else {
        return false;
    };
    let subpath = format!(".{}", &module[name.len()..]);
    if let Some(exports) = json.get("exports") {
        if exports
            .as_object()
            .is_some_and(|map| map.keys().any(|key| key.starts_with('.')))
        {
            return mapping_matches(exports, &subpath, &package, &provider, mode);
        }
        return subpath == "." && target_matches(exports, &package, "", &provider, mode);
    }
    // Legacy bundler entry overrides may vary by platform.
    if ["browser", "module", "types", "typings", "typesVersions"]
        .iter()
        .any(|key| json.get(key).is_some())
    {
        return false;
    }
    if let Some(path) = subpath.strip_prefix("./") {
        return file_matches(&package.join(path), &provider);
    }
    file_matches(
        &package.join(json["main"].as_str().unwrap_or("index")),
        &provider,
    )
}

#[cfg(test)]
mod tests {
    use super::builtin;
    use std::process::Command;

    #[test]
    #[ignore = "requires Node; CI runs with the repository's pinned Node version"]
    fn recognizes_every_bare_module_reserved_by_the_running_node() {
        let output = Command::new("node")
            .args([
                "-p",
                "JSON.stringify(require('node:module').builtinModules)",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let modules: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
        for module in modules
            .into_iter()
            .filter(|name| !name.starts_with("node:"))
        {
            assert!(builtin(&module), "Node reserves {module}");
        }
    }
}
