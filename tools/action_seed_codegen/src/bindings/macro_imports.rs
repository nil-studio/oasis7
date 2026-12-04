//! A narrow adapter for the actual hygienic nominal imports in IWS macros.
use super::*;

impl Graph {
    pub(super) fn audit_macro_import(
        &self,
        module: &str,
        tokens: proc_macro2::TokenStream,
    ) -> Result<(), String> {
        use proc_macro2::TokenTree;
        let mut input = tokens.into_iter().peekable();
        let mut normalized = proc_macro2::TokenStream::new();
        let mut hygienic = false;
        while let Some(token) = input.next() {
            if matches!(&token, TokenTree::Punct(p) if p.as_char() == '$') {
                let Some(TokenTree::Ident(name)) = input.next() else {
                    return Err("dynamic macro import is not closed".into());
                };
                if name != "crate" || hygienic {
                    return Err("macro import must use one literal $crate root".into());
                }
                hygienic = true;
                normalized.extend([TokenTree::Ident(name)]);
            } else {
                normalized.extend([token]);
            }
        }
        if !hygienic {
            return Err("macro import must have a hygienic $crate root".into());
        }
        let import: syn::ItemUse =
            syn::parse2(normalized).map_err(|_| "unclassified macro use tree")?;
        let mut paths = Vec::new();
        macro_use_leaves(&import.tree, Vec::new(), &mut paths)?;
        for path in paths {
            if path.first().map(String::as_str) != Some("crate") || path.len() < 3 {
                return Err("macro import is not a qualified nominal path".into());
            }
            let Target::Module(owner) =
                self.resolve(module, &path[..path.len() - 1], &mut BTreeSet::new())?
            else {
                return Err("macro import parent is not a closed module".into());
            };
            let source = &self.modules[&owner];
            let leaf = path.last().unwrap();
            let Some([Definition::Type(id)]) = source.definitions.get(leaf).map(Vec::as_slice)
            else {
                return Err(
                    "macro import must name one direct nominal declaration, not an alias/re-export"
                        .into(),
                );
            };
            // use imports all namespaces. A nominal type alone is insufficient
            // if this leaf is also explicitly/glob re-exported as a macro or
            // trait; do not reuse the ordinary type-namespace shadowing rule.
            if source.children.contains_key(leaf)
                || source.items.iter().any(|item| match item {
                    Item::Const(item) => item.ident == *leaf,
                    Item::Static(item) => item.ident == *leaf,
                    Item::Union(item) => item.ident == *leaf,
                    _ => false,
                })
                || source
                    .imports
                    .iter()
                    .any(|import| import.name.is_none() || import.name.as_ref() == Some(&id.name))
            {
                return Err("macro import has an unproved additional namespace".into());
            }
            let Some(declaration) = source.items.iter().find(|item| match item {
                Item::Struct(item) => item.ident == id.name,
                Item::Enum(item) => item.ident == id.name,
                _ => false,
            }) else {
                return Err("macro import is not a struct/enum declaration".into());
            };
            self.record(
                format!("binding.macro_type_import.{module}.{}", path.join("::")),
                format!("{id:?} {}", declaration.to_token_stream()),
            );
        }
        Ok(())
    }
}

fn macro_use_leaves(
    tree: &syn::UseTree,
    mut prefix: Vec<String>,
    output: &mut Vec<Vec<String>>,
) -> Result<(), String> {
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            macro_use_leaves(&path.tree, prefix, output)
        }
        syn::UseTree::Name(name) => {
            prefix.push(name.ident.to_string());
            output.push(prefix);
            Ok(())
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                macro_use_leaves(item, prefix.clone(), output)?;
            }
            Ok(())
        }
        syn::UseTree::Rename(_) | syn::UseTree::Glob(_) => {
            Err("macro use aliases/globs require an explicit hygiene adapter".into())
        }
    }
}
