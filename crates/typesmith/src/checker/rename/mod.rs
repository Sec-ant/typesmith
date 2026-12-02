//! Query a bound declaration and its exact identifier edits in a selected project.
mod session;

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use session::Session;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Site {
    pub(crate) path: PathBuf,
    pub(crate) offset: usize,
}

pub(crate) struct SymbolEdit {
    pub(crate) declaration: Site,
    pub(crate) renamed: Site,
    pub(crate) files: BTreeMap<PathBuf, String>,
}

#[derive(Clone, Copy, Deserialize)]
struct Position {
    line: usize,
    character: usize,
}

#[derive(Deserialize)]
struct Range {
    start: Position,
    end: Position,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextEdit {
    range: Range,
    new_text: String,
}

fn uri_path(path: &Path) -> Option<String> {
    let path = path.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
    #[cfg(windows)]
    {
        // canonicalize returns a verbatim Windows disk path. LSP file URIs use
        // an ordinary drive path prefixed by a slash.
        let disk = path.strip_prefix("//?/").unwrap_or(&path);
        if disk.as_bytes().get(1) != Some(&b':') {
            return None;
        }
        Some(format!("/{disk}"))
    }
    #[cfg(not(windows))]
    {
        Some(path)
    }
}

fn uri(path: &Path) -> Option<String> {
    const PATH_ESCAPE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b':')
        .remove(b'-')
        .remove(b'.')
        .remove(b'~')
        .remove(b'_');
    let path = uri_path(path)?;
    Some(format!(
        "file://{}",
        utf8_percent_encode(&path, PATH_ESCAPE)
    ))
}

fn local(root: &Path, value: &str, files: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    let path = percent_decode_str(value.strip_prefix("file://")?)
        .decode_utf8()
        .ok()?;
    let base = uri_path(root)?;
    let relative = Path::new(
        path.strip_prefix(base.trim_end_matches('/'))?
            .strip_prefix('/')?,
    );
    if !files.contains(relative) || !relative.components().all(|c| matches!(c,std::path::Component::Normal(name) if name!=".git" && name!="node_modules")) {
        return None;
    }
    let file = root.join(relative);
    (file.canonicalize().ok()? == file).then(|| relative.to_owned())
}

// The LSP uses CR, LF and CRLF line endings. U+2028 and U+2029 count as
// ordinary UTF-16 units on their LSP line. TSRS strips a disk file's UTF-8 BOM;
// didOpen sends the same logical text so open and unopened files agree.
struct Positions<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> Positions<'a> {
    fn new(source: &'a str) -> Self {
        let first = source.len() - source.strip_prefix('\u{feff}').unwrap_or(source).len();
        let mut starts = vec![first];
        let mut at = first;
        while let Some(skip) = source[at..].find(['\r', '\n']) {
            at += skip;
            at += if source[at..].starts_with("\r\n") {
                2
            } else {
                1
            };
            starts.push(at);
        }
        Self { source, starts }
    }

    fn offset(&self, position: Position) -> Option<usize> {
        let start = *self.starts.get(position.line)?;
        let end = self
            .starts
            .get(position.line + 1)
            .copied()
            .unwrap_or(self.source.len());
        let line = self.source[start..end].trim_end_matches(['\r', '\n']);
        let mut units = 0;
        for (i, c) in line.char_indices() {
            if units == position.character {
                return Some(start + i);
            }
            units += c.len_utf16();
        }
        (units == position.character).then_some(start + line.len())
    }

    fn point(&self, index: usize) -> Option<Value> {
        let line = self
            .starts
            .partition_point(|start| *start <= index)
            .checked_sub(1)?;
        let column = self
            .source
            .get(self.starts[line]..index)?
            .encode_utf16()
            .count();
        Some(json!({"line":line,"character":column}))
    }
}

fn one_location(value: &Value) -> Option<(&str, Position)> {
    let entry = if let Some(items) = value.as_array() {
        let [one] = items.as_slice() else {
            return None;
        };
        one
    } else {
        value
    };
    let (uri, range) = if let Some(uri) = entry["targetUri"].as_str() {
        (uri, &entry["targetSelectionRange"])
    } else {
        (entry["uri"].as_str()?, &entry["range"])
    };
    Some((uri, serde_json::from_value(range["start"].clone()).ok()?))
}

fn documents(value: Value) -> Option<Vec<(String, Vec<TextEdit>)>> {
    let mut list = Vec::new();
    if let Some(changes) = value.get("documentChanges") {
        for change in changes.as_array()? {
            list.push((
                change["textDocument"]["uri"].as_str()?.to_owned(),
                serde_json::from_value(change.get("edits")?.clone()).ok()?,
            ));
        }
    } else {
        for (uri, edits) in value.get("changes")?.as_object()? {
            list.push((uri.clone(), serde_json::from_value(edits.clone()).ok()?));
        }
    }
    Some(list)
}

pub(crate) fn symbol_edit(
    executable: &Path,
    root: &Path,
    project: &Path,
    anchor: &Site,
    old: &str,
    new: &str,
) -> Result<Option<SymbolEdit>, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    // TSRS opens the nearest tsconfig.json for an LSP document. Custom configurations
    // and sources owned by a different nested project need explicit project selection.
    let config = root.join(project);
    let src = root.join(&anchor.path);
    if src
        .ancestors()
        .skip(1)
        .map(|p| p.join("tsconfig.json"))
        .find(|p| p.is_file())
        .as_deref()
        != Some(&config)
    {
        return Ok(None);
    }
    let allowed = super::source_files(executable, &root, project)?;
    if !allowed.contains(&anchor.path) {
        return Ok(None);
    }
    let source = fs::read_to_string(&src).map_err(|e| e.to_string())?;
    let (Some(root_uri), Some(uri), Some(position)) = (
        uri(&root),
        uri(&src),
        Positions::new(&source).point(anchor.offset),
    ) else {
        return Ok(None);
    };
    let mut session = Session::open(executable, &root, &root_uri)?;
    let language = if src.extension().is_some_and(|v| v == "tsx") {
        "typescriptreact"
    } else {
        "typescript"
    };
    session.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"languageId":language,"version":1,"text":source.strip_prefix('\u{feff}').unwrap_or(&source)}}),
    )?;
    let location = session.request(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":position}),
    )?;
    let Some((decl_uri, at)) = one_location(&location) else {
        return Ok(None);
    };
    let Some(decl) = local(&root, decl_uri, &allowed) else {
        return Ok(None);
    };
    let original = fs::read_to_string(root.join(&decl)).map_err(|e| e.to_string())?;
    let Some(decl_offset) = Positions::new(&original).offset(at) else {
        return Ok(None);
    };
    if !original[decl_offset..].starts_with(old) {
        return Ok(None);
    }
    let result=session.request("textDocument/rename", json!({"textDocument":{"uri":decl_uri},"position":{"line":at.line,"character":at.character},"newName":new}))?;
    let Some(docs) = documents(result) else {
        return Ok(None);
    };
    let mut files = BTreeMap::new();
    let mut renamed = None;
    for (uri, changes) in docs {
        let Some(file) = local(&root, &uri, &allowed) else {
            return Ok(None);
        };
        let original = fs::read_to_string(root.join(&file)).map_err(|e| e.to_string())?;
        let positions = Positions::new(&original);
        let mut ranges = Vec::new();
        for edit in changes {
            let (Some(start), Some(end)) = (
                positions.offset(edit.range.start),
                positions.offset(edit.range.end),
            ) else {
                return Ok(None);
            };
            if edit.new_text != new || original.get(start..end) != Some(old) {
                return Ok(None);
            }
            ranges.push(start..end);
        }
        ranges.sort_by_key(|s| s.start);
        let mut next = String::new();
        let mut last = 0;
        for range in ranges {
            if range.start < last {
                return Ok(None);
            }
            next.push_str(&original[last..range.start]);
            if file == decl && range.start == decl_offset {
                renamed = Some(Site {
                    path: file.clone(),
                    offset: next.len(),
                });
            }
            next.push_str(new);
            last = range.end;
        }
        next.push_str(&original[last..]);
        if files.insert(file, next).is_some() {
            return Ok(None);
        }
    }
    Ok(renamed.map(|renamed| SymbolEdit {
        declaration: Site {
            path: decl,
            offset: decl_offset,
        },
        renamed,
        files,
    }))
}
