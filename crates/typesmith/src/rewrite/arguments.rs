//! Recognize a removed scalar-to-record normalization in an exported function.
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTarget, BindingIdentifier, BindingPattern, BindingPatternKind, Declaration,
    Expression, FormalParameter, Function, IdentifierReference, Program, PropertyKey, Statement,
    TSSignature, TSType, UpdateExpression, VariableDeclarationKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{ContentEq, GetSpan, SourceType};

use super::{ArgumentWrapper, Primitive};

fn named<'a, 'p>(program: &'p Program<'a>, export: &str) -> Option<&'p Function<'a>> {
    let mut matches = program.body.iter().filter_map(|s| {
        let (f, exported) = match s {
            Statement::ExportNamedDeclaration(d) => {
                let Declaration::FunctionDeclaration(f) = d.declaration.as_ref()? else {
                    return None;
                };
                (f, true)
            }
            Statement::FunctionDeclaration(f) => (f, false),
            _ => return None,
        };
        (f.id.as_ref()?.name == export).then_some((f.as_ref(), exported))
    });
    let (function, exported) = matches.next()?;
    (matches.next().is_none() && exported && !function.declare).then_some(function)
}

fn binding<'a>(pattern: &BindingPattern<'a>) -> Option<&'a str> {
    let BindingPatternKind::BindingIdentifier(id) = &pattern.kind else {
        return None;
    };
    Some(id.name.as_str())
}

fn primitive(t: &TSType<'_>) -> Option<(Primitive, &'static str)> {
    match t {
        TSType::TSStringKeyword(_) => Some((Primitive::String, "string")),
        TSType::TSNumberKeyword(_) => Some((Primitive::Number, "number")),
        TSType::TSBooleanKeyword(_) => Some((Primitive::Boolean, "boolean")),
        TSType::TSBigIntKeyword(_) => Some((Primitive::BigInt, "bigint")),
        TSType::TSSymbolKeyword(_) => Some((Primitive::Symbol, "symbol")),
        TSType::TSUndefinedKeyword(_) => Some((Primitive::Undefined, "undefined")),
        _ => None,
    }
}

struct Normalization<'a> {
    input: &'a str,
    property: &'a str,
    local: &'a str,
    scalar: Primitive,
    tag: &'static str,
}

fn parameters<'a>(
    old: &FormalParameter<'a>,
    new: &FormalParameter<'a>,
) -> Option<Normalization<'a>> {
    if [old, new].iter().any(|p| {
        p.pattern.optional
            || !p.decorators.is_empty()
            || p.accessibility.is_some()
            || p.readonly
            || p.r#override
    }) {
        return None;
    }
    let input = binding(&old.pattern)?;
    let BindingPatternKind::ObjectPattern(object) = &new.pattern.kind else {
        return None;
    };
    let [field] = object.properties.as_slice() else {
        return None;
    };
    let PropertyKey::StaticIdentifier(key) = &field.key else {
        return None;
    };
    let local = binding(&field.value)?;
    let property = key.name.as_str();
    if object.rest.is_some() || field.computed || property == "__proto__" || local == input {
        return None;
    }
    let record = &new.pattern.type_annotation.as_ref()?.type_annotation;
    let TSType::TSTypeLiteral(record_type) = record else {
        return None;
    };
    let [TSSignature::TSPropertySignature(member)] = record_type.members.as_slice() else {
        return None;
    };
    let PropertyKey::StaticIdentifier(name) = &member.key else {
        return None;
    };
    if name.name != property || member.optional || member.computed {
        return None;
    }
    let field_type = &member.type_annotation.as_ref()?.type_annotation;
    let (scalar, tag) = primitive(field_type)?;
    let TSType::TSUnionType(union) = &old.pattern.type_annotation.as_ref()?.type_annotation else {
        return None;
    };
    let [a, b] = union.types.as_slice() else {
        return None;
    };
    if !(a.content_eq(record) && b.content_eq(field_type)
        || b.content_eq(record) && a.content_eq(field_type))
    {
        return None;
    }
    Some(Normalization {
        input,
        property,
        local,
        scalar,
        tag,
    })
}

impl Normalization<'_> {
    fn observed_in(&self, statement: &Statement<'_>) -> bool {
        let Statement::VariableDeclaration(decl) = statement else {
            return false;
        };
        let [var] = decl.declarations.as_slice() else {
            return false;
        };
        let Some(Expression::ConditionalExpression(choice)) = &var.init else {
            return false;
        };
        let Expression::BinaryExpression(test) = &choice.test else {
            return false;
        };
        let Expression::UnaryExpression(kind) = &test.left else {
            return false;
        };
        let Expression::StringLiteral(tag) = &test.right else {
            return false;
        };
        let Expression::StaticMemberExpression(field) = &choice.alternate else {
            return false;
        };
        let input =
            |e: &Expression<'_>| matches!(e, Expression::Identifier(id) if id.name == self.input);
        decl.kind == VariableDeclarationKind::Const
            && !decl.declare
            && binding(&var.id) == Some(self.local)
            && test.operator.as_str() == "==="
            && kind.operator.as_str() == "typeof"
            && tag.value == self.tag
            && input(&kind.argument)
            && input(&choice.consequent)
            && !field.optional
            && input(&field.object)
            && field.property.name == self.property
    }
}

// Moving a body-local binding into a parameter also changes what later
// default initializers can see. Raw argument inspection escapes the proof.
struct References<'a> {
    names: &'a [&'a str],
    immutable: Option<&'a str>,
    writing: bool,
    found: bool,
}

impl<'a> Visit<'a> for References<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.found |= self.names.contains(&id.name.as_str())
            || (self.writing && self.immutable == Some(id.name.as_str()));
    }

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.found |= self.immutable == Some(id.name.as_str());
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        let prior = std::mem::replace(&mut self.writing, true);
        walk::walk_assignment_target(self, target);
        self.writing = prior;
    }

    fn visit_update_expression(&mut self, update: &UpdateExpression<'a>) {
        let prior = std::mem::replace(&mut self.writing, true);
        walk::walk_update_expression(self, update);
        self.writing = prior;
    }
}

pub(super) fn infer(
    path: &Path,
    before: &str,
    after: &str,
    export: &str,
) -> Option<ArgumentWrapper> {
    let kind = SourceType::from_path(path).ok()?;
    if !kind.is_typescript() {
        return None;
    }
    let arena = Allocator::default();
    let left = Parser::new(&arena, before, kind).parse();
    let right = Parser::new(&arena, after, kind).parse();
    if !left.errors.is_empty() || !right.errors.is_empty() {
        return None;
    }
    let old = named(&left.program, export)?;
    let new = named(&right.program, export)?;
    let params = &old.params.items;
    if params.len() != new.params.items.len() {
        return None;
    }
    let position = params
        .iter()
        .zip(&new.params.items)
        .position(|(a, b)| a.content_ne(b))?;
    let a = &params[position];
    let b = &new.params.items[position];
    let n = parameters(a, b)?;
    let old_body = old.body.as_ref()?;
    let new_body = new.body.as_ref()?;
    let first = old_body.statements.first()?;
    if old_body.directives.content_ne(&new_body.directives) || !n.observed_in(first) {
        return None;
    }
    // Require the declaration and executable body to be byte-identical apart
    // from the changed parameter, removed normalization and adjacent spacing.
    let pos = |i: u32| i as usize;
    let new_prologue_end = new_body
        .directives
        .last()
        .map_or(new_body.span.start + 1, |d| d.span.end);
    if before[pos(old.span.start)..pos(a.span.start)]
        != after[pos(new.span.start)..pos(b.span.start)]
        || before[pos(a.span.end)..pos(first.span().start)].trim_end()
            != after[pos(b.span.end)..pos(new_prologue_end)].trim_end()
        || before[pos(first.span().end)..pos(old.span.end)].trim_start()
            != after[pos(new_prologue_end)..pos(new.span.end)].trim_start()
    {
        return None;
    }
    let mut defaults = References {
        names: &[n.input, n.local, "arguments", "eval"],
        immutable: None,
        writing: false,
        found: false,
    };
    defaults.visit_formal_parameters(&old.params);
    let mut body = References {
        names: &[n.input, "arguments", "eval"],
        immutable: Some(n.local),
        writing: false,
        found: false,
    };
    body.visit_function_body(new_body);
    (!body.found && !defaults.found).then(|| ArgumentWrapper {
        position,
        property: n.property.to_owned(),
        primitive: n.scalar,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = r#"export function select(label: string, input: number | { score: number }, offset = 0) {
        const n = typeof input === "number" ? input : input.score;
        return label + (n + offset);
    }"#;
    const AFTER: &str = r#"export function select(label: string, { score: n }: { score: number }, offset = 0) {
        return label + (n + offset);
    }"#;

    #[test]
    fn derives_property_and_position_from_the_removed_normalization() {
        assert_eq!(
            infer(Path::new("api.ts"), BEFORE, AFTER, "select"),
            Some(ArgumentWrapper {
                position: 1,
                property: "score".into(),
                primitive: Primitive::Number
            })
        );
    }

    #[test]
    fn preserves_the_function_directive_prologue() {
        let directive = "'use server'; ";
        let before = BEFORE.replace("return label", &format!("{directive}return label"));
        let after = AFTER.replace("return label", &format!("{directive}return label"));
        assert!(infer(Path::new("api.ts"), &before, &after, "select").is_none());

        let before = BEFORE.replace("const n =", &format!("{directive}const n ="));
        assert!(infer(Path::new("api.ts"), &before, &after, "select").is_some());
    }

    #[test]
    fn rejects_changes_with_identical_types_but_different_behavior() {
        let path = Path::new("api.ts");
        for after in [
            AFTER.replace("n + offset", "n - offset"),
            AFTER.replace("offset = 0", "offset = 1"),
            AFTER.replace("score: n", "score: other"),
            AFTER.replace("score: number", "score?: number"),
            format!("export function select(x: string): string;\n{AFTER}"),
        ] {
            assert!(infer(path, BEFORE, &after, "select").is_none());
        }
        for before in [
            BEFORE.replace("? input :", "? input * 10 :"),
            BEFORE.replace("input.score", "input.other"),
            BEFORE.replace("\"number\"", "\"string\""),
        ] {
            assert!(infer(path, &before, AFTER, "select").is_none());
        }
        for read in [
            "arguments[1]",
            "eval('input')",
            "input",
            "n++",
            "(n = 42)",
            "({n} = source)",
        ] {
            let before = BEFORE.replace("return label", &format!("observe({read}); return label"));
            let after = AFTER.replace("return label", &format!("observe({read}); return label"));
            assert!(infer(path, &before, &after, "select").is_none());
        }
        for param in ["n", "input", "arguments[1]"] {
            let before = BEFORE.replace("offset = 0", &format!("offset = {param}"));
            let after = AFTER.replace("offset = 0", &format!("offset = {param}"));
            assert!(infer(path, &before, &after, "select").is_none());
        }
        let rest = "...[offset = n]: number[]";
        assert!(
            infer(
                path,
                &BEFORE.replace("offset = 0", rest),
                &AFTER.replace("offset = 0", rest),
                "select"
            )
            .is_none()
        );
    }
}
