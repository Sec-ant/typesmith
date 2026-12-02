use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{TokenStream, TokenTree};
use syn::{
    File, Item, UseTree,
    visit::{self, Visit},
};

pub(super) type Names = BTreeSet<String>;

#[derive(Default)]
pub(super) struct Exports {
    symbols: BTreeMap<String, String>,
    modules: Names,
}

// Expand Rust use trees into a path and the local (possibly renamed) binding.
fn bindings(tree: &UseTree, prefix: &mut Vec<String>, output: &mut Vec<(Vec<String>, String)>) {
    match tree {
        UseTree::Group(group) => {
            for item in &group.items {
                bindings(item, prefix, output);
            }
        }
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            bindings(&path.tree, prefix, output);
            prefix.pop();
        }
        leaf => {
            let (name, alias) = match leaf {
                UseTree::Name(item) if item.ident == "self" => {
                    ("self".into(), prefix.last().cloned().unwrap_or_default())
                }
                UseTree::Name(item) => (item.ident.to_string(), item.ident.to_string()),
                UseTree::Rename(item) => (item.ident.to_string(), item.rename.to_string()),
                UseTree::Glob(_) => ("*".into(), "*".into()),
                _ => unreachable!(),
            };
            let mut path = prefix.clone();
            if name != "self" {
                path.push(name);
            }
            output.push((path, alias));
        }
    }
}

pub(super) fn facade(file: &File) -> Result<Exports, String> {
    let mut exports = BTreeMap::new();
    let mut modules = Names::new();
    for item in &file.items {
        match item {
            Item::Mod(module) if module.content.is_none() => {
                modules.insert(module.ident.to_string());
            }
            Item::Use(item) if matches!(item.vis, syn::Visibility::Public(_)) => {
                let mut paths = Vec::new();
                bindings(&item.tree, &mut Vec::new(), &mut paths);
                for (path, name) in paths {
                    if name == "*" {
                        return Err("list facade exports explicitly to verify their layers".into());
                    }
                    let source = path
                        .iter()
                        .find(|s| !matches!(s.as_str(), "self" | "crate"));
                    let source = source.ok_or("missing source module in facade export")?;
                    exports.insert(name, source.clone());
                }
            }
            _ => return Err("lib.rs may contain only module declarations and pub use".into()),
        }
    }
    // A re-export can rename another facade symbol. Follow it back to its module.
    for name in exports.clone().keys() {
        let mut origin = &exports[name];
        let mut visited = Names::new();
        while !modules.contains(origin)
            && let Some(next) = exports.get(origin)
        {
            if !visited.insert(origin.clone()) {
                return Err(format!("cyclic facade alias at {origin}"));
            }
            origin = next;
        }
        exports.insert(name.clone(), origin.clone());
    }
    Ok(Exports {
        symbols: exports,
        modules,
    })
}

// File-backed and inline modules resolve aliases against the same parent stack.
pub(super) fn module_aliases(file: &File, cli: bool, parents: &[Names]) -> Names {
    let root = if cli { "typesmith" } else { "crate" };
    scoped_aliases(&Names::from([root.into()]), parents, None, &file.items)
}

pub(super) fn references(
    file: &File,
    module: Vec<String>,
    exports: &Exports,
    cli: bool,
    parents: Vec<Names>,
) -> Names {
    let module_aliases = module_aliases(file, cli, &parents);
    let mut refs = References {
        module,
        exports,
        cli,
        layers: Names::new(),
        crate_aliases: module_aliases.clone(),
        module_aliases,
        parent_scopes: parents,
    };
    refs.visit_file(file);
    refs.layers
}

// Item bindings are available throughout their lexical scope, including before
// their declaration. Local bindings shadow inherited aliases before resolution.
fn scoped_aliases<'a>(
    inherited: &Names,
    parents: &[Names],
    module: Option<&Names>,
    items: impl IntoIterator<Item = &'a Item>,
) -> Names {
    let mut aliases = inherited.clone();
    let mut imports = Vec::new();
    for item in items {
        let name = match item {
            Item::Use(item) => {
                let mut paths = Vec::new();
                bindings(&item.tree, &mut Vec::new(), &mut paths);
                for (path, name) in paths {
                    aliases.remove(&name);
                    imports.push((path, name));
                }
                continue;
            }
            Item::Mod(item) => &item.ident,
            Item::Type(item) => &item.ident,
            Item::Enum(item) => &item.ident,
            Item::Struct(item) => &item.ident,
            Item::Trait(item) => &item.ident,
            Item::Union(item) => &item.ident,
            _ => continue,
        };
        aliases.remove(&name.to_string());
    }
    // A chain may be declared in reverse dependency order.
    loop {
        let count = aliases.len();
        for (path, name) in &imports {
            if root_alias_end(path, &aliases, module.unwrap_or(&aliases), parents)
                == Some(path.len())
            {
                aliases.insert(name.clone());
            }
        }
        if aliases.len() == count {
            return aliases;
        }
    }
}

// For an explicitly qualified alias, lookup starts in that module's scope.
fn root_alias_end(
    path: &[String],
    aliases: &Names,
    module: &Names,
    parents: &[Names],
) -> Option<usize> {
    let first = path.first()?;
    let (scope, offset) = match first.as_str() {
        "super" => {
            let up = path.iter().take_while(|s| s.as_str() == "super").count();
            (parents.get(parents.len().checked_sub(up)?)?, up)
        }
        "self" => (module, 1),
        _ => (aliases, 0),
    };
    scope.contains(path.get(offset)?).then_some(offset + 1)
}

struct References<'a> {
    module: Vec<String>,
    exports: &'a Exports,
    cli: bool,
    layers: Names,
    crate_aliases: Names,
    module_aliases: Names,
    parent_scopes: Vec<Names>,
}

impl References<'_> {
    fn record(&mut self, path: &[String], import: bool) {
        let Some(first) = path.first() else {
            return;
        };
        let offset = if let Some(end) = root_alias_end(
            path,
            &self.crate_aliases,
            &self.module_aliases,
            &self.parent_scopes,
        ) {
            end
        } else if !self.cli && first == "super" {
            let parents = path.iter().take_while(|s| s.as_str() == "super").count();
            if parents != self.module.len() {
                return;
            }
            parents
        } else {
            return;
        };
        let Some(name) = path.get(offset) else { return };
        // A function and a module can have the same name in different namespaces.
        // Intermediate path components resolve in Rust's type/module namespace.
        if self.exports.modules.contains(name) && (offset + 1 < path.len() || import) {
            self.layers.insert(name.clone());
            if offset + 1 < path.len() {
                return;
            }
        }
        self.layers
            .insert(self.exports.symbols.get(name).unwrap_or(name).clone());
    }

    // syn treats macro arguments as opaque. Inspect token paths inside them without
    // counting strings, raw strings, comments or the contents of doc attributes.
    fn macro_paths(&mut self, stream: TokenStream) {
        let tokens: Vec<_> = stream.into_iter().collect();
        for token in &tokens {
            if let TokenTree::Group(group) = token {
                self.macro_paths(group.stream());
            }
        }
        let mut position = 0;
        while position < tokens.len() {
            let TokenTree::Ident(first) = &tokens[position] else {
                position += 1;
                continue;
            };
            let mut path = vec![first.to_string()];
            position += 1;
            while let [
                TokenTree::Punct(a),
                TokenTree::Punct(b),
                TokenTree::Ident(next),
                ..,
            ] = &tokens[position..]
                && a.as_char() == ':'
                && b.as_char() == ':'
            {
                path.push(next.to_string());
                position += 3;
            }
            if path.len() > 1 {
                self.record(&path, false);
            }
        }
    }
}

impl<'ast> Visit<'ast> for References<'_> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let Some((_, items)) = &item.content else {
            return;
        };
        self.module.push(item.ident.to_string());
        self.parent_scopes
            .push(std::mem::take(&mut self.module_aliases));
        let root = if self.cli { "typesmith" } else { "crate" };
        self.module_aliases = scoped_aliases(
            &Names::from([root.into()]),
            &self.parent_scopes,
            None,
            items,
        );
        let outer = std::mem::replace(&mut self.crate_aliases, self.module_aliases.clone());
        visit::visit_item_mod(self, item);
        self.crate_aliases = outer;
        self.module_aliases = self.parent_scopes.pop().expect("entered module");
        self.module.pop();
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        let items = block.stmts.iter().filter_map(|stmt| match stmt {
            syn::Stmt::Item(item) => Some(item),
            _ => None,
        });
        let aliases = scoped_aliases(
            &self.crate_aliases,
            &self.parent_scopes,
            Some(&self.module_aliases),
            items,
        );
        let outer = std::mem::replace(&mut self.crate_aliases, aliases);
        visit::visit_block(self, block);
        self.crate_aliases = outer;
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut paths = Vec::new();
        bindings(&item.tree, &mut Vec::new(), &mut paths);
        for (path, _) in paths {
            self.record(&path, true);
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.record(
            &path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect::<Vec<_>>(),
            false,
        );
        visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        self.macro_paths(node.tokens.clone());
        visit::visit_macro(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equivalent_paths_resolve_to_the_defining_layer() {
        let exports = facade(&syn::parse_quote! {
            mod ops;
            pub use ops::Repair as First;
            pub use crate::First as Second;
        })
        .unwrap();
        for src in [
            "fn f(_: crate::ops::Repair) {}",
            "use crate::{\n ops::{Repair as Local},\n};",
            "use crate::Second as Local;",
            "fn f() { example!(crate::First); }",
            "fn f(_: root::First) {} use crate as root;",
            "mod inner { use super::super::Second; }",
            "fn f(_: last::First) {} use middle as last; use root as middle; use crate as root;",
            "mod inner { fn f() { example!((super::super::Second::run())); } }",
        ] {
            let refs = references(
                &syn::parse_file(src).unwrap(),
                vec!["model".into()],
                &exports,
                false,
                Vec::new(),
            );
            assert_eq!(refs, Names::from(["ops".into()]), "{src}");
        }
    }

    #[test]
    fn grouped_self_reexports_bind_the_module_name() {
        let exports = facade(&syn::parse_quote! {
            mod ops;
            pub use ops::planning::{self, Plan};
        })
        .unwrap();
        assert_eq!(
            exports.symbols,
            BTreeMap::from([
                ("planning".into(), "ops".into()),
                ("Plan".into(), "ops".into())
            ])
        );
    }

    #[test]
    fn aliases_respect_module_and_block_scope() {
        let file = syn::parse_quote! {
            use crate as outer;
            mod nested {
                mod outer { pub struct Unrelated; }
                fn local(_: outer::Unrelated) {}
                use super::outer as inherited;
                fn explicit(_: inherited::FromOuter) {}
                use crate as nested_only;
                fn inside(_: nested_only::FromNested) {}
            }
            fn local() {
                use crate as local_only;
                let _: local_only::FromLocal;
                {
                    use somewhere::module as local_only;
                    let _: local_only::Unrelated;
                }
                let _: local_only::AfterBlock;
            }
            fn sibling() {
                use somewhere::module as local_only;
                use somewhere::other as nested_only;
                let _: (local_only::Unrelated, nested_only::Unrelated, outer::FromSibling);
            }
        };
        let refs = references(
            &file,
            vec!["model".into()],
            &Exports::default(),
            false,
            Vec::new(),
        );
        assert_eq!(
            refs,
            [
                "FromOuter",
                "FromNested",
                "FromLocal",
                "AfterBlock",
                "FromSibling"
            ]
            .map(String::from)
            .into()
        );
    }
    #[test]
    fn a_value_export_cannot_redirect_a_module_path() {
        let exports = facade(&syn::parse_quote! {
            mod checker; mod ops;
            pub use checker::run as ops;
            pub use ops::Repair;
            pub use crate::Repair as Action;
        })
        .unwrap();
        assert_eq!(
            references(
                &syn::parse_quote! {use crate::ops as both; fn f(_: both::Repair) { both(); }},
                vec!["recovery".into()],
                &exports,
                false,
                Vec::new(),
            ),
            Names::from(["checker".into(), "ops".into()])
        );
        for (src, origin) in [
            ("fn f() { crate::ops(); }", "checker"),
            ("fn f(_: crate::ops::Repair) {}", "ops"),
            ("fn f(_: crate::Action) {}", "ops"),
        ] {
            assert_eq!(
                references(
                    &syn::parse_file(src).unwrap(),
                    vec!["recovery".into()],
                    &exports,
                    false,
                    Vec::new()
                ),
                Names::from([origin.into()])
            );
        }
    }

    #[test]
    fn file_backed_children_and_self_paths_use_the_enclosing_module_aliases() {
        let parent = syn::parse_quote! { use crate as root; mod child; };
        let child = syn::parse_quote! {
            use super::root as from_parent;
            fn f() {
                use std as from_parent;
                use self::from_parent as module_root;
                let _: (self::from_parent::ops::Repair, module_root::checker::Report, from_parent::io::Error);
            }
        };
        let parents = vec![Names::new(), module_aliases(&parent, false, &[])];
        assert_eq!(
            references(
                &child,
                vec!["model".into(), "child".into()],
                &Exports::default(),
                false,
                parents
            ),
            Names::from(["ops".into(), "checker".into()])
        );
    }
}
