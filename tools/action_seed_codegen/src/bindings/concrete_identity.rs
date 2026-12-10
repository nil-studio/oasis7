//! Concrete instantiation identity, using the existing namespace graph.
use super::concrete_arguments::bind_type_arguments;
use super::*;

#[path = "concrete_audit.rs"]
mod concrete_audit;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ConcreteType {
    Definition(Identity, Vec<ConcreteType>),
    Builtin(String, Vec<ConcreteType>),
    Array(Box<ConcreteType>, usize),
    JsonValue,
}

impl ConcreteType {
    // A repeated declaration is finite only if the new instance already
    // occurs as a strict concrete argument subterm of the ancestor.
    fn contains_argument(&self, needle: &Self) -> bool {
        match self {
            Self::Definition(_, args) | Self::Builtin(_, args) => args
                .iter()
                .any(|arg| arg == needle || arg.contains_argument(needle)),
            Self::Array(element, _) => {
                element.as_ref() == needle || element.contains_argument(needle)
            }
            Self::JsonValue => false,
        }
    }
}

// Retain a single isolated lookup session for the root and its fields.
pub(super) struct ConcreteSession {
    graph: Graph,
}

#[derive(Debug)]
pub(super) struct ConcreteField {
    pub(super) name: Option<String>,
    pub(super) ty: ConcreteType,
}

#[derive(Debug)]
pub(super) struct ConcreteVariant {
    pub(super) name: String,
    pub(super) fields: Vec<ConcreteField>,
}

#[derive(Debug)]
pub(super) enum ConcreteFields {
    Struct(Vec<ConcreteField>),
    Enum(Vec<ConcreteVariant>),
}

impl ConcreteSession {
    pub(super) fn resolve(&self, scope: &str, ty: &Type) -> Result<ConcreteType, String> {
        self.graph
            .concrete_type(scope, ty, &BTreeMap::new(), &RefCell::new(BTreeSet::new()))
    }

    // Collect a closed set of instantiated declarations for future emission.
    // Keep concrete arguments in the key and fail rather than silently skip
    // a recursive or unsupported field. This is not a codec qualification.
    pub(super) fn closure(
        &self,
        root: &ConcreteType,
    ) -> Result<BTreeMap<ConcreteType, ConcreteFields>, String> {
        let mut output = BTreeMap::new();
        self.visit(root, &mut Vec::new(), &mut output)?;
        Ok(output)
    }

    fn visit(
        &self,
        ty: &ConcreteType,
        active: &mut Vec<ConcreteType>,
        output: &mut BTreeMap<ConcreteType, ConcreteFields>,
    ) -> Result<(), String> {
        match ty {
            ConcreteType::Definition(id, _) => {
                if output.contains_key(ty) {
                    return Ok(());
                }
                if active.iter().any(|ancestor| {
                    matches!(ancestor, ConcreteType::Definition(other, _) if other == id)
                        && !ancestor.contains_argument(ty)
                }) {
                    return Err(format!("recursive concrete closure at {id:?}"));
                }
                active.push(ty.clone());
                let fields = self.fields(ty)?;
                let mut walk = |field: &ConcreteField| {
                    self.visit(&field.ty, active, output).map_err(|error| {
                        format!("{id:?}.{}: {error}", field.name.as_deref().unwrap_or("_"))
                    })
                };
                match &fields {
                    ConcreteFields::Struct(fields) => {
                        for field in fields {
                            walk(field)?;
                        }
                    }
                    ConcreteFields::Enum(variants) => {
                        for variant in variants {
                            for field in &variant.fields {
                                walk(field).map_err(|error| {
                                    format!("variant {}: {error}", variant.name)
                                })?;
                            }
                        }
                    }
                }
                active.pop();
                output.insert(ty.clone(), fields);
            }
            ConcreteType::Builtin(_, arguments) => {
                for argument in arguments {
                    self.visit(argument, active, output)?;
                }
            }
            ConcreteType::Array(element, _) => {
                self.visit(element, active, output)?;
            }
            ConcreteType::JsonValue => {
                // Recursive JSON is a leaf in the AST, not permission to use
                // the legacy unbounded reader. Its emitter is still pending.
            }
        }
        Ok(())
    }

    // Project one actual declaration with its ordered instance arguments.
    // This is an AST projection, not a serde grammar or recursive decoder.
    pub(super) fn fields(&self, ty: &ConcreteType) -> Result<ConcreteFields, String> {
        let ConcreteType::Definition(id, args) = ty else {
            return Err("concrete fields require a declared type".into());
        };
        let scope = module_key(&id.package, &id.module);
        let module = self
            .graph
            .modules
            .get(&scope)
            .ok_or("missing concrete module")?;
        let mut declarations = module.items.iter().filter(|item| {
            !inactive(item)
                && (matches!(item, Item::Struct(item) if item.ident == id.name)
                    || matches!(item, Item::Enum(item) if item.ident == id.name))
        });
        let declaration = declarations.next().ok_or("missing concrete declaration")?;
        if declarations.next().is_some() {
            return Err("ambiguous concrete declaration".into());
        }
        let generics = match declaration {
            Item::Struct(item) => &item.generics,
            Item::Enum(item) => &item.generics,
            _ => return Err("unsupported concrete declaration".into()),
        };
        if generics.params.len() != args.len() {
            return Err("concrete declaration arity mismatch".into());
        }
        let mut parameters = BTreeMap::new();
        for (param, arg) in generics.params.iter().zip(args) {
            let syn::GenericParam::Type(param) = param else {
                return Err("unsupported concrete parameter".into());
            };
            parameters.insert(param.ident.to_string(), arg.clone());
        }
        let project =
            |fields: &Fields| -> Result<Vec<ConcreteField>, String> {
                fields
                    .iter()
                    .map(|field| {
                        if field.attrs.iter().any(|attr| {
                            attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr")
                        }) {
                            return Err("conditional concrete field".into());
                        }
                        Ok(ConcreteField {
                            name: field.ident.as_ref().map(ToString::to_string),
                            ty: self.graph.concrete_type(
                                &scope,
                                &field.ty,
                                &parameters,
                                &RefCell::new(BTreeSet::new()),
                            )?,
                        })
                    })
                    .collect()
            };
        match declaration {
            Item::Struct(item) => Ok(ConcreteFields::Struct(project(&item.fields)?)),
            Item::Enum(item) => {
                let variants = item
                    .variants
                    .iter()
                    .map(|variant| {
                        if variant.attrs.iter().any(|attr| {
                            attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr")
                        }) {
                            return Err("conditional concrete variant".into());
                        }
                        Ok(ConcreteVariant {
                            name: variant.ident.to_string(),
                            fields: project(&variant.fields)?,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(ConcreteFields::Enum(variants))
            }
            _ => Err("unsupported concrete declaration".into()),
        }
    }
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
        self.concrete_session().resolve(scope, ty)
    }

    pub(super) fn concrete_session(&self) -> ConcreteSession {
        let mut graph = self.clone();
        graph.preserve_aliases = true;
        graph.lookup_hit_cache.get_mut().clear();
        graph.lookup_miss_cache.get_mut().clear();
        graph.lookup_miss_deps.get_mut().clear();
        graph.lookup_depths.get_mut().clear();
        graph.lookup_dep_frames.get_mut().clear();
        graph.min_cycle_depth.set(usize::MAX);
        graph.lookup_cycle_hits.set(0);
        ConcreteSession { graph }
    }

    fn concrete_type(
        &self,
        scope: &str,
        ty: &Type,
        parameters: &BTreeMap<String, ConcreteType>,
        active: &RefCell<BTreeSet<Identity>>,
    ) -> Result<ConcreteType, String> {
        if let Type::Array(array) = ty {
            let syn::Expr::Lit(length) = &array.len else {
                return Err("nonliteral concrete array length".into());
            };
            let syn::Lit::Int(length) = &length.lit else {
                return Err("noninteger concrete array length".into());
            };
            let count = length
                .base10_parse::<usize>()
                .map_err(|err| err.to_string())?;
            return Ok(ConcreteType::Array(
                Box::new(self.concrete_type(scope, &array.elem, parameters, active)?),
                count,
            ));
        }
        let Type::Path(path) = ty else {
            return Err(format!(
                "unsupported concrete type expression {}",
                ty.to_token_stream()
            ));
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
                // Explicit arguments are finite caller syntax. Only alias
                // bodies and omitted defaults expand a declaration recursively.
                if active.borrow().contains(&id) {
                    return Err("recursive concrete definition".into());
                }
                let bound = bind_type_arguments(
                    generics,
                    args,
                    |ty| self.concrete_type(scope, ty, parameters, active),
                    |ty, earlier| {
                        active.borrow_mut().insert(id.clone());
                        let result = self.concrete_type(&declaration_scope, ty, earlier, active);
                        active.borrow_mut().remove(&id);
                        result
                    },
                )?;
                if let Some(alias) = alias {
                    active.borrow_mut().insert(id.clone());
                    let result = self.concrete_type(&declaration_scope, alias, &bound, active);
                    active.borrow_mut().remove(&id);
                    return result;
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
            }
            Target::Builtin(name) => {
                // Intermediate module lookup can already have produced a
                // Builtin prefix (e.g. std::collections). Canonicalize the
                // completed path using the existing normalization contract.
                let name = match name.split_once("::") {
                    Some((package, path)) if ["std", "core", "alloc"].contains(&package) => {
                        match normalize_external(
                            package.into(),
                            path.split("::").map(str::to_owned).collect(),
                        ) {
                            Target::Builtin(canonical) => canonical,
                            _ => return Err("invalid concrete builtin identity".into()),
                        }
                    }
                    _ => name,
                };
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
