//! Locate direct named-import calls by their lexical binding, including local import aliases.
use std::{collections::BTreeMap, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Expression, ImportDeclarationSpecifier, ObjectPropertyKind, PropertyKey, PropertyKind,
        Statement,
    },
};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};

use super::{CallArgument, ImportedCall, Primitive};

fn wrapped_value(expr: &Expression<'_>) -> Option<(String, std::ops::Range<usize>)> {
    let Expression::ObjectExpression(object) = expr else {
        return None;
    };
    let [ObjectPropertyKind::ObjectProperty(prop)] = object.properties.as_slice() else {
        return None;
    };
    let PropertyKey::StaticIdentifier(key) = &prop.key else {
        return None;
    };
    if prop.computed || prop.method || prop.kind != PropertyKind::Init || key.name == "__proto__" {
        return None;
    }
    let span = prop.value.span();
    Some((key.name.to_string(), span.start as usize..span.end as usize))
}

pub(super) fn scan(path: &Path, source: &str) -> Vec<ImportedCall> {
    let Ok(source_type) = SourceType::from_path(path) else {
        return Vec::new();
    };
    if !source_type.is_typescript() {
        return Vec::new();
    }
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, source_type).parse();
    if !parsed.errors.is_empty() {
        return Vec::new();
    }
    let bound = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if !bound.errors.is_empty() {
        return Vec::new();
    }
    let mut imports = BTreeMap::new();
    for statement in &parsed.program.body {
        let Statement::ImportDeclaration(decl) = statement else {
            continue;
        };
        if decl.import_kind.is_type() || decl.phase.is_some() || decl.with_clause.is_some() {
            continue;
        }
        for item in decl.specifiers.iter().flatten() {
            let ImportDeclarationSpecifier::ImportSpecifier(item) = item else {
                continue;
            };
            if !item.import_kind.is_type()
                && let Some(symbol) = item.local.symbol_id.get()
            {
                imports.insert(
                    symbol,
                    (decl.source.value.as_str(), item.imported.name().as_str()),
                );
            }
        }
    }
    let scoping = bound.semantic.scoping();
    bound
        .semantic
        .nodes()
        .iter()
        .filter_map(|node| {
            let AstKind::CallExpression(call) = node.kind() else {
                return None;
            };
            let Expression::Identifier(callee) = &call.callee else {
                return None;
            };
            if call.optional || call.type_arguments.is_some() {
                return None;
            }
            let symbol = scoping
                .get_reference(callee.reference_id.get()?)
                .symbol_id()?;
            let (module, imported) = imports.get(&symbol)?;
            let arguments = call
                .arguments
                .iter()
                .map(|argument| {
                    let expr = argument.as_expression()?;
                    Some(CallArgument {
                        span: expr.span().start as usize..expr.span().end as usize,
                        primitive: Primitive::of_literal(expr),
                        wrapped: wrapped_value(expr),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            let statement = bound
                .semantic
                .nodes()
                .ancestor_kinds(node.id())
                .find(|kind| {
                    kind.is_statement()
                        || matches!(
                            kind,
                            AstKind::VariableDeclaration(_) | AstKind::VariableDeclarator(_)
                        )
                })?
                .span();
            Some(ImportedCall {
                module: (*module).into(),
                imported: (*imported).into(),
                local: callee.name.to_string(),
                span: call.span.start as usize..call.span.end as usize,
                statement: statement.start as usize..statement.end as usize,
                callee: callee.span.start as usize..callee.span.end as usize,
                arguments,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::Diagnostic,
        rewrite::{CallLocation, locate_call},
    };

    #[test]
    fn reports_only_direct_calls_bound_to_the_actual_named_import() {
        let source = r#"import { load as run } from './storage';
import { load as other } from './network';
import * as ns from './storage';
run('a', 1);
other('remote');
function shadow(run: (x: string) => void) { run('local'); }
{ const other = (x: string) => x; other('block'); }
const alias = run; alias('indirect');
ns.load('member'); ns['load']('computed');
run?.('optional'); run(...['spread']);
"#;
        let calls = scan(Path::new("caller.ts"), source);
        assert_eq!(calls.len(), 2);
        assert_eq!(
            (&*calls[0].module, &*calls[0].imported, &*calls[0].local),
            ("./storage", "load", "run")
        );
        assert_eq!(
            (&*calls[1].module, &*calls[1].imported, &*calls[1].local),
            ("./network", "load", "other")
        );
        assert_eq!(&source[calls[0].span.clone()], "run('a', 1)");
        assert_eq!(&source[calls[0].arguments[0].span.clone()], "'a'");
        assert_eq!(&source[calls[0].arguments[1].span.clone()], "1");
    }

    #[test]
    fn diagnostics_locate_only_the_callee_or_the_start_of_its_argument() {
        let source = "import { launch as go } from './actions';\n'🦀'; go((tick(), value));";
        let calls = scan(Path::new("caller.ts"), source);
        let call = &calls[0];
        assert_eq!(&source[call.arguments[0].span.clone()], "(tick(), value)");
        let diag = |column| Diagnostic {
            file: None,
            line: Some(2),
            column: Some(column),
            code: 2345,
            message: String::new(),
        };
        assert_eq!(
            locate_call(&calls, source, &diag(7)),
            Some((0, CallLocation::Callee))
        );
        assert_eq!(
            locate_call(&calls, source, &diag(10)),
            Some((0, CallLocation::Argument(0)))
        );
        assert_eq!(locate_call(&calls, source, &diag(11)), None);
    }
}
