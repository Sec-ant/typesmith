mod properties;

use std::{collections::BTreeSet, ops::Range, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};
use oxc_parser::Parser;
use oxc_span::SourceType;

use crate::model::Diagnostic;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Binding {
    name: String,
    local: String,
    type_only: bool,
}

#[derive(Clone)]
pub(super) struct Import {
    pub(super) module: String,
    bindings: BTreeSet<Binding>,
    pub(super) literal: Range<usize>,
    names: Vec<Range<usize>>,
}

impl Import {
    pub(super) fn matches(&self, other: &Self) -> bool {
        self.module == other.module && self.bindings == other.bindings
    }

    pub(super) fn same_bindings(&self, other: &Self) -> bool {
        self.bindings == other.bindings
    }

    pub(super) fn supplies(&self, other: &Self) -> bool {
        other.bindings.iter().all(|b| {
            self.bindings
                .iter()
                .any(|a| a.name == b.name && a.type_only == b.type_only)
        })
    }

    pub(super) fn at(&self, source: &str, d: &Diagnostic) -> bool {
        let Some(offset) = d
            .line
            .zip(d.column)
            .and_then(|(l, c)| byte_offset(source, l, c))
        else {
            return false;
        };
        match d.code {
            2307 => self.literal.contains(&offset),
            2305 => self.names.iter().any(|span| span.contains(&offset)),
            _ => false,
        }
    }
}

fn byte_offset(source: &str, line: usize, column: usize) -> Option<usize> {
    // The checker strips a leading BOM. Its line map counts each ECMAScript
    // line terminator, combining CRLF into one break; parser spans keep raw bytes.
    let breaks = ['\r', '\n', '\u{2028}', '\u{2029}'];
    let mut rest = source.strip_prefix('\u{feff}').unwrap_or(source);
    for _ in 0..line.checked_sub(1)? {
        let at_break = &rest[rest.find(breaks)?..];
        rest = if let Some(next) = at_break.strip_prefix("\r\n") {
            next
        } else {
            &at_break[at_break.chars().next()?.len_utf8()..]
        };
    }
    let start = source.len() - rest.len();
    let text = rest.split(breaks).next()?;
    let mut units = column.checked_sub(1)?;
    for (pos, ch) in text.char_indices() {
        if units == 0 {
            return Some(start + pos);
        }
        units = units.checked_sub(ch.len_utf16())?;
    }
    None
}

pub(super) fn imports(path: &Path, source: &str) -> Vec<Import> {
    let Ok(kind) = SourceType::from_path(path) else {
        return Vec::new();
    };
    if !kind.is_typescript() {
        return Vec::new();
    }
    let arena = Allocator::default();
    let result = Parser::new(&arena, source, kind).parse();
    if !result.errors.is_empty() {
        return Vec::new();
    }
    result
        .program
        .body
        .iter()
        .filter_map(|statement| {
            let Statement::ImportDeclaration(decl) = statement else {
                return None;
            };
            if decl.with_clause.is_some() || decl.phase.is_some() {
                return None;
            }
            let literal = decl.source.span.start as usize..decl.source.span.end as usize;
            let module = decl.source.value.as_str();
            // Read and replace only plain module literals; preserve the consumer's original quoting.
            if module.is_empty()
                || module.contains(['\'', '"', '\\'])
                || module.chars().any(char::is_control)
                || source.get(literal.start + 1..literal.end - 1)? != module
            {
                return None;
            }
            let mut bindings = BTreeSet::new();
            let mut names = Vec::new();
            for specifier in decl.specifiers.as_ref()? {
                let ImportDeclarationSpecifier::ImportSpecifier(spec) = specifier else {
                    return None;
                };
                let span = spec.span;
                names.push(span.start as usize..span.end as usize);
                bindings.insert(Binding {
                    name: spec.imported.name().to_string(),
                    local: spec.local.name.to_string(),
                    type_only: decl.import_kind.is_type() || spec.import_kind.is_type(),
                });
            }
            (!bindings.is_empty()).then(|| Import {
                module: module.into(),
                bindings,
                literal,
                names,
            })
        })
        .collect()
}

/// Map each TS1117 location to its independently removable syntax range.
pub(super) fn duplicate_edits(
    path: &Path,
    source: &str,
    errors: &[&Diagnostic],
    parents: [&str; 2],
) -> Option<Vec<Range<usize>>> {
    let current = properties::inspect(path, source)?;
    let left = properties::inspect(path, parents[0])?;
    let right = properties::inspect(path, parents[1])?;
    errors
        .iter()
        .filter(|error| error.code == 1117)
        .map(|error| {
            let pos = byte_offset(source, error.line?, error.column?)?;
            let edit = current.edits.iter().find(|p| p.key.contains(&pos))?;
            [&left, &right]
                .iter()
                .all(|p| p.names.contains(&edit.name) && !p.duplicates.contains(&edit.name))
                .then(|| edit.removal.clone())
        })
        .collect()
}
