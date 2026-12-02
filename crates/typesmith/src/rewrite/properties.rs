//! Find redundant definitions in ordinary object literals without changing key order.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Comment, Expression, ObjectExpression, ObjectProperty, ObjectPropertyKind, PropertyKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

pub(super) struct RedundantProperty {
    pub(super) key: Range<usize>,
    pub(super) name: String,
    pub(super) removal: Range<usize>,
}

#[derive(Default)]
pub(super) struct Properties {
    pub(super) edits: Vec<RedundantProperty>,
    pub(super) names: BTreeSet<String>,
    pub(super) duplicates: BTreeSet<String>,
}

pub(super) fn inspect(path: &Path, source: &str) -> Option<Properties> {
    let Ok(kind) = SourceType::from_path(path) else {
        return None;
    };
    if !kind.is_typescript() {
        return None;
    }
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, kind).parse();
    if !parsed.errors.is_empty() {
        return None;
    }
    let mut visitor = Objects {
        source,
        comments: &parsed.program.comments,
        found: Properties::default(),
    };
    visitor.visit_program(&parsed.program);
    Some(visitor.found)
}

struct Objects<'s> {
    source: &'s str,
    comments: &'s [Comment],
    found: Properties,
}

impl<'a> Visit<'a> for Objects<'_> {
    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        self.inspect(object);
        walk::walk_object_expression(self, object);
    }
}

impl Objects<'_> {
    fn inspect(&mut self, object: &ObjectExpression<'_>) {
        let mut keys: BTreeMap<_, Vec<&ObjectProperty>> = BTreeMap::new();
        let mut ordinary = true;
        for member in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = member else {
                ordinary = false;
                continue;
            };
            let Some(name) = property.key.static_name() else {
                ordinary = false;
                continue;
            };
            ordinary &= !property.computed
                && property.kind == PropertyKind::Init
                && !property.method
                && name != "__proto__"
                && matches!(
                    property.key,
                    oxc_ast::ast::PropertyKey::StaticIdentifier(_)
                        | oxc_ast::ast::PropertyKey::StringLiteral(_)
                );
            self.found.names.insert(name.to_string());
            keys.entry(name).or_default().push(property);
        }
        for (name, props) in keys.iter().filter(|(_, props)| props.len() > 1) {
            self.found.duplicates.insert(name.to_string());
            if !ordinary {
                continue;
            }
            let first = props[0];
            if !inert(&first.value) {
                continue;
            }
            let value = first.value.span().source_text(self.source);
            // Compare every occurrence, including middle definitions in a three-way duplicate.
            if !props
                .iter()
                .all(|p| inert(&p.value) && p.value.span().source_text(self.source) == value)
            {
                continue;
            }
            for property in &props[1..] {
                let span = property.span;
                if self
                    .comments
                    .iter()
                    .any(|c| c.span.start >= span.start && c.span.start < span.end)
                {
                    continue;
                }
                let key = property.key.span();
                self.found.edits.push(RedundantProperty {
                    name: name.to_string(),
                    key: key.start as usize..key.end as usize,
                    removal: removal(self.source, span.start as usize..span.end as usize),
                });
            }
        }
    }
}

fn inert(expr: &Expression<'_>) -> bool {
    matches!(
        expr,
        Expression::BooleanLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::StringLiteral(_)
    ) || matches!(expr, Expression::ObjectExpression(object) if object.properties.is_empty())
}

fn removal(text: &str, property: Range<usize>) -> Range<usize> {
    let after = &text[property.end..];
    let trimmed = after.trim_start_matches([' ', '\t']);
    let end = if trimmed.starts_with(',') {
        property.end + after.len() - trimmed.len() + 1
    } else {
        property.end
    };
    let start_of_line = text[..property.start].rfind('\n').map_or(0, |pos| pos + 1);
    let rest = &text[end..];
    if text[start_of_line..property.start]
        .trim_matches([' ', '\t'])
        .is_empty()
        && let Some(newline) = rest.find('\n')
        && rest[..newline].trim_matches([' ', '\t', '\r']).is_empty()
    {
        return start_of_line..end + newline + 1;
    }
    property.start..end
}
