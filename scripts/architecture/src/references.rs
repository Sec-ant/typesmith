use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{TokenStream, TokenTree};
use syn::{
    File, Item, UseTree,
    visit::{self, Visit},
};

type Names = BTreeSet<String>;
pub(super) type Exports = BTreeMap<String, String>;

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
    let mut exports = Exports::new();
    for item in &file.items {
        match item {
            Item::Mod(module) if module.content.is_none() => {}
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
        while let Some(next) = exports.get(origin) {
            if !visited.insert(origin.clone()) {
                return Err(format!("cyclic facade alias at {origin}"));
            }
            origin = next;
        }
        exports.insert(name.clone(), origin.clone());
    }
    Ok(exports)
}

pub(super) fn references(file: &File, module: Vec<String>, exports: &Exports, cli: bool) -> Names {
    let root = if cli { "typesmith" } else { "crate" };
    let mut aliases = RootAliases {
        root,
        names: Names::from([root.into()]),
    };
    aliases.visit_file(file);
    let mut refs = References {
        module,
        exports,
        cli,
        layers: Names::new(),
        crate_aliases: aliases.names,
    };
    refs.visit_file(file);
    refs.layers
}

struct RootAliases<'a> {
    root: &'a str,
    names: Names,
}

impl<'ast> Visit<'ast> for RootAliases<'_> {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut paths = Vec::new();
        bindings(&item.tree, &mut Vec::new(), &mut paths);
        for (path, name) in paths {
            if path.len() == 1 && path[0] == self.root {
                self.names.insert(name);
            }
        }
    }
}

struct References<'a> {
    module: Vec<String>,
    exports: &'a Exports,
    cli: bool,
    layers: Names,
    crate_aliases: Names,
}

impl References<'_> {
    fn record(&mut self, path: &[String]) {
        let Some((first, rest)) = path.split_first() else {
            return;
        };
        let name = if self.crate_aliases.contains(first) {
            rest.first()
        } else if !self.cli && (first == "super" || first == "self") {
            let parents = path.iter().take_while(|s| s.as_str() == "super").count();
            if parents != self.module.len() {
                return;
            }
            path.get(parents)
        } else {
            return;
        };
        if let Some(name) = name {
            self.layers
                .insert(self.exports.get(name).unwrap_or(name).clone());
        }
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
        for path in tokens.windows(4) {
            if let [
                TokenTree::Ident(root),
                TokenTree::Punct(a),
                TokenTree::Punct(b),
                TokenTree::Ident(name),
            ] = path
                && a.as_char() == ':'
                && b.as_char() == ':'
            {
                self.record(&[root.to_string(), name.to_string()]);
            }
        }
    }
}

impl<'ast> Visit<'ast> for References<'_> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        self.module.push(item.ident.to_string());
        visit::visit_item_mod(self, item);
        self.module.pop();
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut paths = Vec::new();
        bindings(&item.tree, &mut Vec::new(), &mut paths);
        for (path, _) in paths {
            self.record(&path);
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.record(
            &path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect::<Vec<_>>(),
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
        ] {
            let refs = references(
                &syn::parse_file(src).unwrap(),
                vec!["model".into()],
                &exports,
                false,
            );
            assert_eq!(refs, Names::from(["ops".into()]), "{src}");
        }
    }
}
