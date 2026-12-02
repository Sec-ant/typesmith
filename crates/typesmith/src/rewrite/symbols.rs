//! Establish which runtime values an identifier rename can affect.
use std::{collections::BTreeSet, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Expression, ImportDeclarationSpecifier, ObjectExpression, ObjectPropertyKind, PropertyKey,
        PropertyKind, Statement, VariableDeclarationKind,
    },
};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::symbol::SymbolId;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SymbolKind {
    Type,
    Value,
    Property,
}

pub(crate) fn symbol_kind(path: &Path, source: &str, at: usize) -> Option<SymbolKind> {
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::from_path(path).ok()?).parse();
    if !parsed.errors.is_empty() {
        return None;
    }
    let sem = SemanticBuilder::new().build(&parsed.program);
    sem.semantic.nodes().iter().find_map(|node| {
        let (span, kind) = match node.kind() {
            AstKind::TSInterfaceDeclaration(d) => (d.id.span, SymbolKind::Type),
            AstKind::TSTypeAliasDeclaration(d) => (d.id.span, SymbolKind::Type),
            AstKind::TSPropertySignature(d) if !d.computed => (d.key.span(), SymbolKind::Property),
            AstKind::Function(d) if !d.declare && d.body.is_some() => {
                (d.id.as_ref()?.span, SymbolKind::Value)
            }
            AstKind::VariableDeclarator(d) if d.init.is_some() => {
                (d.id.get_binding_identifier()?.span, SymbolKind::Value)
            }
            _ => return None,
        };
        (span.start as usize == at).then_some(kind)
    })
}

// A fresh literal supplies one own data property, and no second key can become
// visible under the new spelling. Spreads, computed keys and accessors are opaque.
fn object_key(object: &ObjectExpression<'_>, old: &str, new: &str) -> Option<usize> {
    if old == "__proto__" || new == "__proto__" {
        return None;
    }
    let mut found = None;
    for member in &object.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = member else {
            return None;
        };
        let PropertyKey::StaticIdentifier(key) = &prop.key else {
            return None;
        };
        if prop.computed
            || prop.shorthand
            || prop.method
            || prop.kind != PropertyKind::Init
            || key.name == new
            || key.name == "__proto__"
        {
            return None;
        }
        if key.name == old && found.replace(key.span.start as usize).is_some() {
            return None;
        }
    }
    found
}

fn visible_to_eval(sem: &Semantic<'_>, binding: SymbolId) -> bool {
    let scope = sem.scoping();
    if !scope
        .scope_flags(scope.symbol_scope_id(binding))
        .contains_direct_eval()
    {
        return false;
    }
    let name = scope.symbol_name(binding);
    sem.nodes().iter().any(|node|
        matches!(node.kind(),AstKind::CallExpression(c) if !c.optional && c.callee.is_specific_id("eval"))
        && scope.find_binding(node.scope_id(),name)==Some(binding))
}

fn bound_object(
    sem: &Semantic<'_>,
    expr: &Expression<'_>,
    edits: &BTreeSet<usize>,
    old: &str,
    new: &str,
) -> bool {
    let Expression::Identifier(id) = expr else {
        return false;
    };
    let Some(sym) = id
        .reference_id
        .get()
        .and_then(|r| sem.scoping().get_reference(r).symbol_id())
    else {
        return false;
    };
    let declaration = sem.symbol_declaration(sym);
    if matches!(
        sem.nodes()
            .ancestors(declaration.id())
            .nth(1)
            .map(|n| n.kind()),
        Some(AstKind::ExportNamedDeclaration(_))
    ) {
        return false;
    }
    let AstKind::VariableDeclarator(d) = declaration.kind() else {
        return false;
    };
    let Some(Expression::ObjectExpression(object)) = &d.init else {
        return false;
    };
    d.kind == VariableDeclarationKind::Const
        && object_key(object, old, new).is_some_and(|key| edits.contains(&key))
        && sem.symbol_references(sym).all(|r| {
            matches!(sem.nodes().parent_kind(r.node_id()),AstKind::StaticMemberExpression(m)
                if m.property.name==old && edits.contains(&(m.property.span.start as usize)))
        })
}

pub(crate) fn runtime_modules(
    path: &Path,
    text: &str,
    edits: &BTreeSet<usize>,
    declaration: Option<usize>,
    kind: SymbolKind,
    names: (&str, &str),
) -> Option<BTreeSet<String>> {
    let mut modules = BTreeSet::new();
    if kind == SymbolKind::Type {
        return Some(modules);
    }
    let (old, new) = names;
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, text, SourceType::from_path(path).ok()?).parse();
    if !parsed.errors.is_empty() {
        return None;
    }
    let bound = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if !bound.errors.is_empty() {
        return None;
    }
    let sem = &bound.semantic;
    let mut proven: BTreeSet<usize> = declaration.into_iter().collect();
    if kind == SymbolKind::Property {
        for node in sem.nodes().iter() {
            match node.kind() {
                AstKind::ObjectExpression(object) => {
                    let Some(key) = object_key(object, old, new) else {
                        continue;
                    };
                    if !edits.contains(&key) {
                        continue;
                    }
                    match sem.nodes().parent_kind(node.id()) {
                        AstKind::VariableDeclarator(d) => {
                            let binding = d.id.get_binding_identifier()?.symbol_id.get()?;
                            if visible_to_eval(sem, binding) {
                                return None;
                            }
                        }
                        _ if sem
                            .scoping()
                            .scope_flags(sem.scoping().root_scope_id())
                            .contains_direct_eval() =>
                        {
                            return None;
                        }
                        _ => (),
                    }
                    proven.insert(key);
                }
                AstKind::StaticMemberExpression(member)
                    if member.property.name == old
                        && edits.contains(&(member.property.span.start as usize))
                        && bound_object(sem, &member.object, edits, old, new) =>
                {
                    proven.insert(member.property.span.start as usize);
                }
                _ => (),
            }
        }
    } else {
        let mut bindings = BTreeSet::new();
        for stmt in &parsed.program.body {
            match stmt {
                Statement::ImportDeclaration(d)
                    if !d.import_kind.is_type() && d.with_clause.is_none() && d.phase.is_none() =>
                {
                    for item in d.specifiers.iter().flatten() {
                        let ImportDeclarationSpecifier::ImportSpecifier(s) = item else {
                            continue;
                        };
                        let pos = s.imported.span().start as usize;
                        if edits.contains(&pos)
                            && s.imported.name() == old
                            && !s.import_kind.is_type()
                        {
                            proven.insert(pos);
                            let binding = s.local.symbol_id.get()?;
                            if edits.contains(&(s.local.span.start as usize))
                                && visible_to_eval(sem, binding)
                            {
                                return None;
                            }
                            bindings.insert(binding);
                            modules.insert(d.source.value.to_string());
                        }
                    }
                }
                Statement::ExportNamedDeclaration(d)
                    if !d.export_kind.is_type()
                        && d.with_clause.is_none()
                        && d.source.is_some() =>
                {
                    for spec in &d.specifiers {
                        let pos = spec.local.span().start as usize;
                        if edits.contains(&pos)
                            && spec.local.name() == old
                            && !spec.export_kind.is_type()
                        {
                            proven.insert(pos);
                            modules.insert(d.source.as_ref()?.value.to_string());
                        }
                    }
                }
                _ => (),
            }
        }
        for node in sem.nodes().iter() {
            match node.kind() {
                AstKind::BindingIdentifier(id) if declaration == Some(id.span.start as usize) => {
                    let binding = id.symbol_id.get()?;
                    if visible_to_eval(sem, binding) {
                        return None;
                    }
                    bindings.insert(binding);
                }
                AstKind::IdentifierReference(id)
                    if edits.contains(&(id.span.start as usize))
                        && id
                            .reference_id
                            .get()
                            .and_then(|r| sem.scoping().get_reference(r).symbol_id())
                            .is_some_and(|s| bindings.contains(&s)) =>
                {
                    proven.insert(id.span.start as usize);
                }
                _ => (),
            }
        }
    }
    edits.is_subset(&proven).then_some(modules)
}
