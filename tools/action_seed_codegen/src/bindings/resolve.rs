use super::*;

impl Graph {
    fn touch_module(&self, key: &str) -> Result<(), String> {
        let module = self
            .modules
            .get(key)
            .ok_or_else(|| format!("unknown module {key}"))?;
        self.record(
            format!("binding.module.{key}"),
            format!("{} {}", module.file.display(), module.boundary),
        );
        Ok(())
    }

    pub(super) fn lookup_inner(
        &self,
        key: &str,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
        qualifier: bool,
    ) -> Result<Option<Target>, String> {
        let visit = format!("lookup:{key}:{name}:{export}:{qualifier}");
        if !seen.insert(visit.clone()) {
            self.lookup_cycle_hits.set(self.lookup_cycle_hits.get() + 1);
            return Ok(None);
        }
        self.touch_module(key)?;
        let module = self.modules.get(key).ok_or("missing lookup module")?;
        let mut direct = Vec::new();
        if !export || module.public_names.contains(name) {
            if let Some(definitions) = module.definitions.get(name) {
                for definition in definitions {
                    let target = self.definition_target(key, definition, seen)?;
                    if !qualifier || self.qualifier_target(&target) {
                        direct.push(target);
                    }
                }
            }
            if let Some(children) = module.children.get(name) {
                direct.extend(children.iter().cloned().map(Target::Module));
            }
        }
        for import in module
            .imports
            .iter()
            .filter(|i| i.name.as_deref() == Some(name) && (!export || i.public))
        {
            let target = self.resolve(key, &import.path, seen)?;
            self.record(
                format!("binding.import.{key}.{name}"),
                format!("{} {}", import.path.join("::"), import.semantic),
            );
            if !qualifier || self.qualifier_target(&target) {
                direct.push(target);
            }
        }
        let mut targets = direct;
        if targets.is_empty() {
            for import in module
                .imports
                .iter()
                .filter(|i| i.name.is_none() && (!export || i.public))
            {
                if let Some(target) = self.candidate(|| {
                    let target = self.resolve(key, &import.path, seen)?;
                    self.member_namespace(target, name, import.public, seen, qualifier)
                })? {
                    self.record(
                        format!("binding.glob.{key}.{name}.{}", import.path.join("::")),
                        format!("{} {}", import.path.join("::"), import.semantic),
                    );
                    targets.push(target);
                }
            }
        }
        targets.sort_by_key(|v| format!("{v:?}"));
        targets.dedup();
        seen.remove(&visit);
        match targets.len() {
            0 => Ok(None),
            1 => Ok(targets.pop()),
            _ => Err(format!("ambiguous binding {key}::{name}")),
        }
    }

    fn dependency(&self, package: &str, alias: &str) -> Result<Option<Target>, String> {
        if ["std", "core", "alloc"].contains(&alias) {
            return Ok(Some(Target::External(alias.into(), Vec::new())));
        }
        let Some(dep) = self.dependencies.get(&(package.into(), alias.into())) else {
            return Ok(None);
        };
        self.record(
            format!("binding.dependency.{package}.{alias}"),
            dep.semantic.clone(),
        );
        self.pin_macro_sources(package, &dep.package)?;
        if OWNERS.contains(&dep.package.as_str()) {
            if !dep.local {
                return Err(format!(
                    "dependency no longer names its reviewed source {}",
                    dep.package
                ));
            }
            Ok(Some(Target::Module(
                self.roots
                    .get(&dep.package)
                    .ok_or("dependency root not loaded")?
                    .clone(),
            )))
        } else {
            Ok(Some(Target::External(dep.package.clone(), Vec::new())))
        }
    }

    pub(super) fn member(
        &self,
        target: Target,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
    ) -> Result<Option<Target>, String> {
        self.member_namespace(target, name, export, seen, false)
    }

    fn member_namespace(
        &self,
        target: Target,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
        qualifier: bool,
    ) -> Result<Option<Target>, String> {
        match target {
            Target::Module(key) => self.lookup_namespace(&key, name, export, seen, qualifier),
            Target::External(package, mut path) => {
                path.push(name.into());
                Ok(Some(normalize_external(package, path)))
            }
            Target::Builtin(path) => Ok(Some(Target::Builtin(format!("{path}::{name}")))),
            Target::Definition(id) => {
                let key = module_key(&id.package, &id.module);
                if self.modules[&key]
                    .items
                    .iter()
                    .any(|item| matches!(item,Item::Enum(definition) if definition.ident==id.name))
                {
                    // Enum glob imports contribute value constructors, never
                    // a type or macro binding in the namespaces queried here.
                    return Ok(None);
                }
                Err(format!(
                    "associated wire type requires an explicit contract: {id:?}::{name}"
                ))
            }
        }
    }

    pub(super) fn resolve(
        &self,
        key: &str,
        path: &[String],
        seen: &mut BTreeSet<String>,
    ) -> Result<Target, String> {
        if path.is_empty() {
            return Err("empty binding path".into());
        }
        let module = self.modules.get(key).ok_or("missing reference module")?;
        let mut offset = 1;
        let mut target = match path[0].as_str() {
            "crate" => Target::Module(self.roots[&module.package].clone()),
            "self" => Target::Module(key.into()),
            "super" => {
                if module.path.is_empty() {
                    return Err("super escapes crate".into());
                }
                Target::Module(module_key(
                    &module.package,
                    &module.path[..module.path.len() - 1],
                ))
            }
            "::" => {
                offset = 2;
                self.dependency(&module.package, path.get(1).ok_or("empty absolute path")?)?
                    .ok_or("unknown absolute crate")?
            }
            name => {
                if let Some(target) =
                    self.lookup_namespace(key, name, false, seen, path.len() > 1)?
                {
                    target
                } else if let Some(target) = self.dependency(&module.package, name)? {
                    target
                } else if let Some(target) = prelude(name) {
                    target
                } else {
                    return Err(format!("unclosed reference {key}::{}", path.join("::")));
                }
            }
        };
        for (index, segment) in path[offset..].iter().enumerate() {
            if segment == "super" {
                let Target::Module(parent) = target else {
                    return Err("nonmodule super".into());
                };
                let node = &self.modules[&parent];
                if node.path.is_empty() {
                    return Err("super escapes crate".into());
                }
                target =
                    Target::Module(module_key(&node.package, &node.path[..node.path.len() - 1]));
            } else {
                let external = matches!(&target,Target::Module(key) if self.modules[key].package!=module.package);
                target = self
                    .member_namespace(
                        target,
                        segment,
                        external,
                        seen,
                        offset + index + 1 < path.len(),
                    )?
                    .ok_or_else(|| format!("unclosed path member {segment}"))?;
            }
        }
        Ok(target)
    }

    pub(super) fn type_head(
        &self,
        key: &str,
        ty: &Type,
        seen: &mut BTreeSet<String>,
    ) -> Result<Target, String> {
        let Type::Path(path) = ty else {
            return Err("unsupported type identity expression".into());
        };
        if path.qself.is_some() {
            return Err("associated type identity is not closed".into());
        }
        let mut names = path
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>();
        if path.path.leading_colon.is_some() {
            names.insert(0, "::".into())
        }
        self.resolve(key, &names, seen)
    }
}

pub(super) fn prelude(name: &str) -> Option<Target> {
    let path = match name {
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "isize" | "f32" | "f64" | "bool" | "str" | "char" => name.to_owned(),
        "String" => "alloc::string::String".into(),
        "Vec" => "alloc::vec::Vec".into(),
        "Box" => "alloc::boxed::Box".into(),
        "Option" => "core::option::Option".into(),
        "Some" | "None" => format!("core::option::Option::{name}"),
        "Result" => "core::result::Result".into(),
        "Ok" | "Err" => format!("core::result::Result::{name}"),
        "Default" => "core::default::Default".into(),
        "Drop" => "core::ops::Drop".into(),
        "Sized" | "Send" | "Sync" | "Unpin" => format!("core::marker::{name}"),
        "From" | "TryFrom" | "Into" | "TryInto" => format!("core::convert::{name}"),
        "Ord" | "Eq" | "PartialOrd" | "PartialEq" => format!("core::cmp::{name}"),
        _ => return None,
    };
    Some(Target::Builtin(path))
}

pub(super) fn normalize_external(package: String, path: Vec<String>) -> Target {
    let joined = path.join("::");
    if ["std", "core", "alloc"].contains(&package.as_str()) {
        for (suffix, canonical) in [
            ("string::String", "alloc::string::String"),
            ("vec::Vec", "alloc::vec::Vec"),
            ("boxed::Box", "alloc::boxed::Box"),
            ("option::Option", "core::option::Option"),
            ("collections::BTreeMap", "alloc::collections::BTreeMap"),
            ("collections::BTreeSet", "alloc::collections::BTreeSet"),
            ("default::Default", "core::default::Default"),
            ("ops::Drop", "core::ops::Drop"),
            ("marker::Sized", "core::marker::Sized"),
            ("marker::Send", "core::marker::Send"),
            ("marker::Sync", "core::marker::Sync"),
            ("marker::Unpin", "core::marker::Unpin"),
            ("cmp::Ord", "core::cmp::Ord"),
            ("cmp::Eq", "core::cmp::Eq"),
            ("cmp::PartialOrd", "core::cmp::PartialOrd"),
            ("cmp::PartialEq", "core::cmp::PartialEq"),
        ] {
            if joined == suffix {
                return Target::Builtin(canonical.into());
            }
        }
        if let Some(name) = joined.strip_prefix("primitive::").and_then(prelude) {
            return name;
        }
        return Target::Builtin(format!("{package}::{joined}"));
    }
    Target::External(package, path)
}
