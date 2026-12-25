//! Fail-closed method namespaces for the actual reviewed serialization scopes.
use super::*;

impl Graph {
    pub(super) fn audit_method_scope(
        &self,
        scope: &str,
        requester: &str,
        methods: &BTreeSet<String>,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if !seen.insert(scope.into()) {
            return Ok(());
        }
        let source = &self.modules[scope];
        for item in &source.items {
            if let Item::Trait(trait_) = item
                && self.method_visible(&trait_.vis, scope, requester)?
            {
                self.reject_local_method_trait(
                    &Target::Definition(identity(source, trait_.ident.to_string())),
                    methods,
                )?;
            }
        }
        for import in &source.imports {
            if !self.method_visible(&import.visibility, scope, requester)? {
                continue;
            }
            let target = self.resolve(scope, &import.path, &mut BTreeSet::new())?;
            if import.name.is_none() {
                let Target::Module(owner) = target else {
                    return Err(
                        "opaque glob custom method namespace requires an explicit adapter".into(),
                    );
                };
                self.audit_method_scope(&owner, requester, methods, seen)?;
                continue;
            }
            match &target {
                Target::Definition(_) => self.reject_local_method_trait(&target, methods)?,
                Target::Module(_) => {}
                Target::Builtin(path) if reviewed_std_import(path) => {}
                Target::External(package, path)
                    if path.is_empty() || reviewed_external_import(package, path) => {}
                _ => return Err(format!("unreviewed named custom method import: {target:?}")),
            }
            if import.name.as_deref() == Some("_") {
                let _recording = self.recording(true);
                self.record(
                    format!("binding.anonymous_method_import.{requester}"),
                    format!("{target:?} {}", import.semantic),
                );
            }
        }
        Ok(())
    }

    // Visibility belongs to the final requesting module, not merely the next
    // relay. The path of a Rust restricted visibility must name an ancestor.
    fn method_visible(
        &self,
        visibility: &syn::Visibility,
        owner: &str,
        requester: &str,
    ) -> Result<bool, String> {
        if matches!(visibility, syn::Visibility::Public(_)) {
            return Ok(true);
        }
        let owner = &self.modules[owner];
        let requester = &self.modules[requester];
        if owner.package != requester.package {
            return Ok(false);
        }
        let mut boundary = owner.path.clone();
        if let syn::Visibility::Restricted(restricted) = visibility {
            if restricted.path.leading_colon.is_some() {
                return Err("absolute restricted method visibility".into());
            }
            let parts = restricted
                .path
                .segments
                .iter()
                .map(|part| part.ident.to_string())
                .collect::<Vec<_>>();
            let mut at = 1;
            match parts.first().map(String::as_str) {
                Some("crate") => boundary.clear(),
                Some("self") => {}
                Some("super") => {
                    boundary.pop().ok_or("method visibility escapes crate")?;
                }
                _ => return Err("unknown restricted method visibility".into()),
            }
            while parts.get(at).map(String::as_str) == Some("super") {
                boundary.pop().ok_or("method visibility escapes crate")?;
                at += 1;
            }
            boundary.extend(parts[at..].iter().cloned());
            if !owner.path.starts_with(&boundary) {
                return Err("method visibility is not an ancestor".into());
            }
        }
        Ok(requester.path.starts_with(&boundary))
    }
}

// These are exact, already consumed exports of the pinned Rust/Serde/JSON
// implementations, not a claim that arbitrary external names denote types.
fn reviewed_std_import(path: &str) -> bool {
    [
        "alloc::collections::BTreeMap",
        "alloc::collections::BTreeSet",
        "std::collections::BTreeMap",
        "std::collections::BTreeSet",
        "alloc::string::String",
        "alloc::vec::Vec",
        "alloc::boxed::Box",
        "core::option::Option",
        "core::result::Result",
        "std::collections::VecDeque",
        "std::fmt",
        "std::sync::Arc",
    ]
    .contains(&path)
        || matches!(
            path,
            "u8" | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "i8"
                | "i128"
                | "i16"
                | "i32"
                | "i64"
                | "usize"
                | "isize"
                | "f32"
                | "f64"
                | "bool"
                | "str"
                | "char"
        )
}
fn reviewed_external_import(package: &str, path: &[String]) -> bool {
    let path = path.iter().map(String::as_str).collect::<Vec<_>>();
    matches!(
        (package, path.as_slice()),
        (
            "serde",
            ["Serialize"]
                | ["Deserialize"]
                | ["Serializer"]
                | ["Deserializer"]
                | ["ser"]
                | ["de"]
                | ["ser", "Error"]
                | ["ser", "Serializer"]
                | ["ser", "SerializeStruct"]
                | ["de", "Error"]
                | ["de", "Deserializer"]
        ) | ("serde_json", ["Value"])
    )
}
