mod arguments;
mod calls;
mod properties;
mod symbols;
pub(super) use symbols::{SymbolKind, runtime_modules, symbol_kind};

use std::{collections::BTreeSet, ops::Range, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, Expression, ImportDeclarationSpecifier, Statement};
use oxc_parser::{ParseOptions, Parser};
use oxc_span::{ContentEq, SourceType};

use crate::model::Diagnostic;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Primitive {
    String,
    Number,
    Boolean,
    BigInt,
    Symbol,
    Undefined,
}

impl Primitive {
    /// Only expressions whose scalar value follows directly from the syntax.
    pub(super) fn of_literal(value: &Expression<'_>) -> Option<Self> {
        match value {
            Expression::StringLiteral(_) => Some(Self::String),
            Expression::NumericLiteral(_) => Some(Self::Number),
            Expression::BooleanLiteral(_) => Some(Self::Boolean),
            Expression::BigIntLiteral(_) => Some(Self::BigInt),
            Expression::UnaryExpression(op) => match (op.operator.as_str(), &op.argument) {
                ("+" | "-", Expression::NumericLiteral(_)) => Some(Self::Number),
                ("-", Expression::BigIntLiteral(_)) => Some(Self::BigInt),
                ("void", Expression::NumericLiteral(_)) => Some(Self::Undefined),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ArgumentWrapper {
    pub(super) position: usize,
    pub(super) property: String,
    pub(super) primitive: Primitive,
}

pub(super) fn argument_wrapper(
    path: &Path,
    before: &str,
    after: &str,
    export: &str,
) -> Option<ArgumentWrapper> {
    arguments::infer(path, before, after, export)
}

/// A direct value call bound to one explicit named import.
pub(super) struct ImportedCall {
    pub(super) module: String,
    pub(super) imported: String,
    pub(super) local: String,
    pub(super) span: Range<usize>,
    pub(super) statement: Range<usize>,
    callee: Range<usize>,
    pub(super) arguments: Vec<CallArgument>,
}

pub(super) struct CallArgument {
    pub(super) span: Range<usize>,
    pub(super) primitive: Option<Primitive>,
    pub(super) wrapped: Option<(String, Range<usize>)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CallLocation {
    Callee,
    Argument(usize),
}

impl ImportedCall {
    /// Compare the binding and actual argument expressions, independently of the
    /// surrounding assignment, local import alias, whitespace or quote style.
    pub(super) fn same_invocation(
        &self,
        source: &str,
        other: &Self,
        other_source: &str,
        path: &Path,
    ) -> Option<bool> {
        if self.module != other.module
            || self.imported != other.imported
            || self.arguments.len() != other.arguments.len()
        {
            return Some(false);
        }
        for (a, b) in self.arguments.iter().zip(&other.arguments) {
            let left = &source[a.span.clone()];
            let right = &other_source[b.span.clone()];
            if left == right {
                continue;
            }
            let arena = Allocator::default();
            let kind = SourceType::from_path(path).ok()?;
            let parse = |text| {
                Parser::new(&arena, text, kind)
                    .with_options(ParseOptions {
                        preserve_parens: false,
                        ..Default::default()
                    })
                    .parse_expression()
                    .ok()
            };
            if parse(left)?.content_ne(&parse(right)?) {
                return Some(false);
            }
        }
        Some(true)
    }

    fn location(&self, offset: usize) -> Option<CallLocation> {
        if self.callee.contains(&offset) {
            return Some(CallLocation::Callee);
        }
        self.arguments
            .iter()
            .position(|arg| arg.span.start == offset)
            .map(CallLocation::Argument)
    }
}

/// Find a unique call or argument at the checker's UTF-16 position.
pub(super) fn locate_call(
    calls: &[ImportedCall],
    source: &str,
    diagnostic: &Diagnostic,
) -> Option<(usize, CallLocation)> {
    let offset = byte_offset(source, diagnostic.line?, diagnostic.column?)?;
    let mut matches = calls
        .iter()
        .enumerate()
        .filter_map(|(index, call)| call.location(offset).map(|location| (index, location)));
    let found = matches.next()?;
    matches.next().is_none().then_some(found)
}

pub(super) fn imported_calls(path: &Path, source: &str) -> Vec<ImportedCall> {
    calls::scan(path, source)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Binding {
    name: String,
    local: String,
    type_only: bool,
}

#[derive(Clone)]
pub(super) struct Import {
    pub(super) declaration_type_only: bool,
    pub(super) module: String,
    bindings: BTreeSet<Binding>,
    pub(super) literal: Range<usize>,
    names: Vec<Range<usize>>,
}

impl Import {
    pub(super) fn replacement(&self, source: &str, destination: &str) -> String {
        let quote = source.as_bytes()[self.literal.start] as char;
        destination
            .replace('\\', "\\\\")
            .replace(quote, &format!("\\{quote}"))
    }

    pub(super) fn value_names(&self) -> BTreeSet<String> {
        self.bindings
            .iter()
            .filter(|binding| !binding.type_only)
            .map(|binding| binding.name.clone())
            .collect()
    }

    pub(super) fn matches(&self, other: &Self, verbatim: bool) -> bool {
        self.module == other.module && self.same_bindings(other, verbatim)
    }

    pub(super) fn same_bindings(&self, other: &Self, verbatim: bool) -> bool {
        self.bindings == other.bindings
            && (!verbatim || self.declaration_type_only == other.declaration_type_only)
    }

    pub(super) fn supplies(&self, other: &Self, verbatim: bool) -> bool {
        (!verbatim || other.declaration_type_only || !self.declaration_type_only)
            && other.bindings.iter().all(|b| {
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
            if module.is_empty() || module.chars().any(char::is_control) {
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
                declaration_type_only: decl.import_kind.is_type(),
                module: module.into(),
                bindings,
                literal,
                names,
            })
        })
        .collect()
}

/// Named ESM exports backed by a local declaration that survives type erasure.
pub(super) fn value_exports(path: &Path, source: &str) -> BTreeSet<String> {
    let mut exports = BTreeSet::new();
    let Ok(kind) = SourceType::from_path(path) else {
        return exports;
    };
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, kind).parse();
    if !parsed.errors.is_empty() {
        return exports;
    }
    let mut locals = BTreeSet::new();
    let mut aliases = Vec::new();
    for statement in &parsed.program.body {
        let (declaration, exported) = match statement {
            Statement::ExportNamedDeclaration(item)
                if !item.export_kind.is_type() && item.source.is_none() =>
            {
                aliases.extend(
                    item.specifiers
                        .iter()
                        .filter(|spec| !spec.export_kind.is_type())
                        .map(|spec| (spec.local.name().as_str(), spec.exported.name().as_str())),
                );
                (item.declaration.as_ref(), true)
            }
            _ => (statement.as_declaration(), false),
        };
        let mut add = |name: &str| {
            locals.insert(name.to_owned());
            if exported {
                exports.insert(name.to_owned());
            }
        };
        match declaration {
            Some(Declaration::VariableDeclaration(decl)) if !decl.declare => {
                for var in &decl.declarations {
                    if let Some(id) = var.id.get_binding_identifier() {
                        add(&id.name);
                    }
                }
            }
            Some(Declaration::FunctionDeclaration(decl))
                if !decl.declare && decl.body.is_some() =>
            {
                if let Some(id) = &decl.id {
                    add(&id.name);
                }
            }
            Some(Declaration::ClassDeclaration(decl)) if !decl.declare => {
                if let Some(id) = &decl.id {
                    add(&id.name);
                }
            }
            _ => {}
        }
    }
    exports.extend(
        aliases
            .into_iter()
            .filter(|(local, _)| locals.contains(*local))
            .map(|(_, public)| public.to_owned()),
    );
    exports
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
    let offsets = errors
        .iter()
        .filter(|error| error.code == 1117)
        .map(|error| byte_offset(source, error.line?, error.column?))
        .collect::<Option<Vec<_>>>()?;
    current.proven_removals(&offsets, [&left, &right])
}
