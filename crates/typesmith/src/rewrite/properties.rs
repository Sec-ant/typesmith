//! Find redundant definitions in ordinary object literals without changing key order.
use std::{collections::BTreeMap, ops::Range, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, CallExpression, Comment, ExportDefaultDeclaration,
    Expression, Function, ObjectExpression, ObjectProperty, ObjectPropertyKind, PropertyKind,
    VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

struct RedundantProperty {
    key: Range<usize>,
    removals: (Range<usize>, Option<Range<usize>>),
    name: String,
    object: usize,
    value: String,
}

#[derive(Clone, PartialEq, Eq)]
enum Owner<'s> {
    DefaultExport,
    Binding(&'s str),
    Field(&'s str),
    Function(&'s str),
    Call(&'s str, Option<&'s str>),
    Argument(usize),
    Element(usize),
}

struct Object<'s> {
    owner: Vec<Owner<'s>>,
    fields: Vec<(Option<String>, &'s str, Option<&'s str>)>,
}

impl Object<'_> {
    fn same_site(&self, other: &Self, keys: &BTreeMap<&str, &str>) -> bool {
        let remaining = |field: &&(Option<String>, &str, Option<&str>)| {
            field.0.as_deref().is_none_or(|key| !keys.contains_key(key))
        };
        let mut right = other.fields.iter().filter(remaining);
        self.owner.iter().any(|p| {
            matches!(
                p,
                Owner::DefaultExport | Owner::Binding(_) | Owner::Call(_, _)
            ) || matches!(p,Owner::Function(name) if !name.is_empty())
        }) && self.owner == other.owner
            && self.fields.iter().filter(remaining).all(|field| {
                right
                    .next()
                    .is_some_and(|r| field.1.lines().eq(r.1.lines()))
            })
            && right.next().is_none()
    }

    fn supplies(&self, key: &str, value: &str) -> bool {
        let mut values = self.fields.iter().filter(|v| v.0.as_deref() == Some(key));
        values.next().and_then(|f| f.2) == Some(value) && values.next().is_none()
    }
}

#[derive(Default)]
pub(super) struct Properties<'s> {
    edits: Vec<RedundantProperty>,
    objects: Vec<Object<'s>>,
}

impl<'s> Properties<'s> {
    fn corresponding(
        &self,
        object: &Object<'_>,
        keys: &BTreeMap<&str, &str>,
    ) -> Option<&Object<'s>> {
        let mut matches = self
            .objects
            .iter()
            .filter(|other| object.same_site(other, keys));
        let found = matches.next()?;
        matches.next().is_none().then_some(found)
    }

    pub(super) fn proven_removals(
        &self,
        offsets: &[usize],
        parents: [&Properties<'_>; 2],
    ) -> Option<Vec<Range<usize>>> {
        let mut by_object = BTreeMap::<usize, BTreeMap<&str, &str>>::new();
        let mut removals = Vec::new();
        for offset in offsets {
            let edit = self.edits.iter().find(|p| p.key.contains(offset))?;
            by_object
                .entry(edit.object)
                .or_default()
                .insert(&edit.name, &edit.value);
            removals.push(edit.removals.0.clone());
            removals.extend(edit.removals.1.clone());
        }
        for (index, keys) in by_object {
            let object = &self.objects[index];
            self.corresponding(object, &keys)?;
            for parent in parents {
                let matched = parent.corresponding(object, &keys)?;
                if !keys.iter().all(|(key, value)| matched.supplies(key, value)) {
                    return None;
                }
            }
        }
        Some(removals)
    }
}

pub(super) fn inspect<'s>(path: &Path, source: &'s str) -> Option<Properties<'s>> {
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
        owner: Vec::new(),
        comments: &parsed.program.comments,
        found: Properties::default(),
    };
    visitor.visit_program(&parsed.program);
    Some(visitor.found)
}

struct Objects<'s, 'a> {
    owner: Vec<Owner<'s>>,
    source: &'s str,
    comments: &'a [Comment],
    found: Properties<'s>,
}

impl<'a> Visit<'a> for Objects<'_, '_> {
    fn visit_array_expression_elements(
        &mut self,
        items: &oxc_allocator::Vec<'a, ArrayExpressionElement<'a>>,
    ) {
        for (index, item) in items.iter().enumerate() {
            self.owner.push(Owner::Element(index));
            self.visit_array_expression_element(item);
            self.owner.pop();
        }
    }

    fn visit_arguments(&mut self, args: &oxc_allocator::Vec<'a, Argument<'a>>) {
        for (index, arg) in args.iter().enumerate() {
            self.owner.push(Owner::Argument(index));
            self.visit_argument(arg);
            self.owner.pop();
        }
    }

    fn visit_export_default_declaration(&mut self, export: &ExportDefaultDeclaration<'a>) {
        self.owner.push(Owner::DefaultExport);
        walk::walk_export_default_declaration(self, export);
        self.owner.pop();
    }

    fn visit_variable_declarator(&mut self, v: &VariableDeclarator<'a>) {
        let owner = Owner::Binding(v.id.span().source_text(self.source));
        self.owner.push(owner);
        walk::walk_variable_declarator(self, v);
        self.owner.pop();
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        self.owner.push(Owner::Function(
            f.id.as_ref()
                .map_or("", |i| i.span.source_text(self.source)),
        ));
        walk::walk_function(self, f, flags);
        self.owner.pop();
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        let name = c.callee.span().source_text(self.source);
        let label = c.arguments.first().and_then(|arg| match arg {
            Argument::StringLiteral(s) => Some(s.span.source_text(self.source)),
            _ => None,
        });
        self.owner.push(Owner::Call(name, label));
        walk::walk_call_expression(self, c);
        self.owner.pop();
    }

    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        self.owner
            .push(Owner::Field(p.key.span().source_text(self.source)));
        walk::walk_object_property(self, p);
        self.owner.pop();
    }

    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        self.inspect(object);
        walk::walk_object_expression(self, object);
    }
}

impl Objects<'_, '_> {
    fn inspect(&mut self, object: &ObjectExpression<'_>) {
        let mut keys: BTreeMap<_, Vec<&ObjectProperty>> = BTreeMap::new();
        let mut ordinary = true;
        let mut fields = Vec::new();
        for member in &object.properties {
            let field = match member {
                ObjectPropertyKind::ObjectProperty(p)
                    if !p.computed && p.kind == PropertyKind::Init && !p.method =>
                {
                    (
                        p.key.static_name().map(|name| name.to_string()),
                        inert(&p.value).then(|| p.value.span().source_text(self.source)),
                    )
                }
                _ => (None, None),
            };
            fields.push((field.0, member.span().source_text(self.source), field.1));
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
            keys.entry(name).or_default().push(property);
        }
        let id = self.found.objects.len();
        self.found.objects.push(Object {
            owner: self.owner.clone(),
            fields,
        });
        for (name, props) in keys.iter().filter(|(_, props)| props.len() > 1) {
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
                    object: id,
                    value: value.to_owned(),
                    name: name.to_string(),
                    key: key.start as usize..key.end as usize,
                    removals: removals(
                        self.source,
                        self.comments,
                        span.start as usize..span.end as usize,
                    ),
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

fn removals(
    text: &str,
    comments: &[Comment],
    property: Range<usize>,
) -> (Range<usize>, Option<Range<usize>>) {
    let mut next = property.end;
    let mut passed_comment = false;
    let mut comments =
        comments[comments.partition_point(|c| c.span.start < property.end as u32)..].iter();
    loop {
        next = text.len()
            - text[next..]
                .trim_start_matches(|c| {
                    oxc_syntax::identifier::is_white_space(c)
                        || oxc_syntax::line_terminator::is_line_terminator(c)
                })
                .len();
        match comments.next() {
            Some(c) if c.span.start as usize == next => {
                passed_comment = true;
                next = c.span.end as usize;
            }
            _ => break,
        }
    }
    let comma = text[next..].starts_with(',');
    if passed_comment && comma {
        return (property, Some(next..next + 1));
    }
    let end = if comma { next + 1 } else { property.end };
    let start_of_line = text[..property.start].rfind('\n').map_or(0, |pos| pos + 1);
    let rest = &text[end..];
    if text[start_of_line..property.start]
        .trim_matches([' ', '\t'])
        .is_empty()
        && let Some(newline) = rest.find('\n')
        && rest[..newline].trim_matches([' ', '\t', '\r']).is_empty()
    {
        return (start_of_line..end + newline + 1, None);
    }
    (property.start..end, None)
}
