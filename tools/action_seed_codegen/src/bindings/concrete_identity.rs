//! Concrete instantiation identity, using the existing namespace graph.
use super::concrete_arguments::bind_type_arguments;
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ConcreteType {
    Definition(Identity, Vec<ConcreteType>),
    Builtin(String, Vec<ConcreteType>),
    JsonValue,
}

impl Graph {
    pub(super) fn definition_target(
        &self,
        key: &str,
        definition: &Definition,
        seen: &mut BTreeSet<String>,
    ) -> Result<Target, String> {
        match definition {
            Definition::Alias(id, alias) => {
                if self.preserve_aliases {
                    return Ok(Target::Definition(id.clone()));
                }
                let visit = format!("alias:{}::{}", key, id.name);
                self.note_lookup_visit(&visit);
                if !seen.insert(visit.clone()) {
                    return Err(format!("cyclic alias {visit}"));
                }
                self.record(
                    format!("binding.{visit}"),
                    alias.to_token_stream().to_string(),
                );
                let result = self.type_head(key, &alias.ty, seen);
                seen.remove(&visit);
                result
            }
            Definition::Const(id, value) => {
                self.record(
                    format!("binding.const.{key}.{}", id.name),
                    value.to_token_stream().to_string(),
                );
                Ok(Target::Definition(id.clone()))
            }
            Definition::Type(id)
            | Definition::Trait(id)
            | Definition::Function(id)
            | Definition::Macro(id, _) => Ok(Target::Definition(id.clone())),
        }
    }

    // Keep the existing head-only cache and binding digest untouched.
    // This candidate owns its lookup/cache state for the entire resolution.
    pub(super) fn concrete_identity(&self, scope: &str, ty: &Type) -> Result<ConcreteType, String> {
        let mut graph = self.clone();
        graph.preserve_aliases = true;
        graph.lookup_hit_cache.get_mut().clear();
        graph.lookup_miss_cache.get_mut().clear();
        graph.lookup_miss_deps.get_mut().clear();
        graph.lookup_depths.get_mut().clear();
        graph.lookup_dep_frames.get_mut().clear();
        graph.min_cycle_depth.set(usize::MAX);
        graph.lookup_cycle_hits.set(0);
        graph.concrete_type(scope, ty, &BTreeMap::new(), &RefCell::new(BTreeSet::new()))
    }

    fn concrete_type(
        &self,
        scope: &str,
        ty: &Type,
        parameters: &BTreeMap<String, ConcreteType>,
        active: &RefCell<BTreeSet<Identity>>,
    ) -> Result<ConcreteType, String> {
        let Type::Path(path) = ty else {
            return Err("unsupported concrete type expression".into());
        };
        if path.qself.is_some() {
            return Err("unsupported associated concrete type".into());
        }
        let segment = path.path.segments.last().ok_or("empty concrete path")?;
        if path.path.leading_colon.is_none()
            && path.path.segments.len() == 1
            && let Some(value) = parameters.get(&segment.ident.to_string())
        {
            if !matches!(segment.arguments, PathArguments::None) {
                return Err("generic parameter cannot have arguments".into());
            }
            return Ok(value.clone());
        }
        if path
            .path
            .segments
            .iter()
            .take(path.path.segments.len() - 1)
            .any(|s| !matches!(s.arguments, PathArguments::None))
        {
            return Err("unsupported generic path qualifier".into());
        }
        let target = self.type_head(scope, ty, &mut BTreeSet::new())?;
        let args = &segment.arguments;
        match target {
            Target::Definition(id) => {
                let declaration_scope = module_key(&id.package, &id.module);
                let module = self
                    .modules
                    .get(&declaration_scope)
                    .ok_or("missing declaration module")?;
                let mut declarations = module
                    .items
                    .iter()
                    .filter(|item| !inactive(item))
                    .filter_map(|item| match item {
                        Item::Struct(item) if item.ident == id.name => Some((&item.generics, None)),
                        Item::Enum(item) if item.ident == id.name => Some((&item.generics, None)),
                        Item::Type(item) if item.ident == id.name => {
                            Some((&item.generics, Some(item.ty.as_ref())))
                        }
                        _ => None,
                    });
                let (generics, alias) = declarations
                    .next()
                    .ok_or("unsupported concrete definition")?;
                if declarations.next().is_some() {
                    return Err("ambiguous concrete declaration".into());
                }
                // Conservative definition-level recursion guard; nested uses
                // of the same generic alias are not yet qualified.
                if !active.borrow_mut().insert(id.clone()) {
                    return Err("recursive concrete definition".into());
                }
                let result = (|| {
                    let bound = bind_type_arguments(
                        generics,
                        args,
                        |ty| self.concrete_type(scope, ty, parameters, active),
                        |ty, earlier| self.concrete_type(&declaration_scope, ty, earlier, active),
                    )?;
                    if let Some(alias) = alias {
                        return self.concrete_type(&declaration_scope, alias, &bound, active);
                    }
                    let ordered = generics
                        .params
                        .iter()
                        .map(|param| {
                            let syn::GenericParam::Type(param) = param else {
                                return Err("unsupported concrete parameter".into());
                            };
                            bound
                                .get(&param.ident.to_string())
                                .cloned()
                                .ok_or_else(|| "missing concrete parameter".into())
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    Ok(ConcreteType::Definition(id.clone(), ordered))
                })();
                active.borrow_mut().remove(&id);
                result
            }
            Target::Builtin(name) => {
                let count = match name.as_str() {
                    "alloc::vec::Vec"
                    | "alloc::boxed::Box"
                    | "core::option::Option"
                    | "alloc::collections::BTreeSet" => 1,
                    "alloc::collections::BTreeMap" => 2,
                    "alloc::string::String"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "u128"
                    | "usize"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "i128"
                    | "isize"
                    | "f32"
                    | "f64"
                    | "bool"
                    | "char" => 0,
                    _ => return Err(format!("unsupported concrete builtin {name}")),
                };
                let arguments = match args {
                    PathArguments::None if count == 0 => Vec::new(),
                    PathArguments::AngleBracketed(args) if args.args.len() == count => args
                        .args
                        .iter()
                        .map(|arg| {
                            let GenericArgument::Type(ty) = arg else {
                                return Err("unsupported concrete builtin argument".into());
                            };
                            self.concrete_type(scope, ty, parameters, active)
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                    _ => return Err("invalid concrete builtin arity".into()),
                };
                Ok(ConcreteType::Builtin(name, arguments))
            }
            Target::External(package, path)
                if package == "serde_json"
                    && path == ["Value"]
                    && matches!(args, PathArguments::None) =>
            {
                Ok(ConcreteType::JsonValue)
            }
            _ => Err("unsupported concrete binding target".into()),
        }
    }
}
