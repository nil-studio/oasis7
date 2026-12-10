//! Attribute qualification for the concrete closure. Reuse the existing
//! parser and derive binding checks; this is not decoder emission.
use super::*;

impl ConcreteSession {
    pub(super) fn audit_serde(&self, root: &ConcreteType) -> Result<Vec<String>, String> {
        let closure = self.closure(root)?;
        let mut audited = BTreeSet::new();
        let mut failures = Vec::new();
        for ty in closure.keys() {
            let ConcreteType::Definition(id, _) = ty else {
                continue;
            };
            if !audited.insert(id) {
                continue;
            }
            let scope = module_key(&id.package, &id.module);
            let module = self
                .graph
                .modules
                .get(&scope)
                .ok_or("missing concrete module")?;
            let declaration = module
                .items
                .iter()
                .find(|item| {
                    !inactive(item)
                        && (matches!(item, Item::Struct(item) if item.ident == id.name)
                            || matches!(item, Item::Enum(item) if item.ident == id.name))
                })
                .ok_or("missing audited declaration")?;
            let mut check = |site: Site<'_>, path: &str, attributes: &[syn::Attribute]| {
                if let Err(error) = site_attrs(attributes, site) {
                    failures.push(format!("{id:?}{path}: {error}"));
                }
            };
            let attributes = match declaration {
                Item::Struct(item) => {
                    check(Site::Struct, "", &item.attrs);
                    for (index, field) in item.fields.iter().enumerate() {
                        let name = field
                            .ident
                            .as_ref()
                            .map_or_else(|| index.to_string(), ToString::to_string);
                        check(Site::Field, &format!(".{name}"), &field.attrs);
                    }
                    &item.attrs
                }
                Item::Enum(item) => {
                    check(Site::Enum(&id.name), "", &item.attrs);
                    for variant in &item.variants {
                        let path = format!("::{}", variant.ident);
                        check(Site::Variant, &path, &variant.attrs);
                        for (index, field) in variant.fields.iter().enumerate() {
                            let name = field
                                .ident
                                .as_ref()
                                .map_or_else(|| index.to_string(), ToString::to_string);
                            check(Site::Field, &format!("{path}.{name}"), &field.attrs);
                        }
                    }
                    &item.attrs
                }
                _ => return Err("unsupported audited declaration".into()),
            };
            if let Err(error) = self.graph.verify_module_derives(&scope, attributes) {
                failures.push(format!("{id:?}: {error}"));
            }
        }
        failures.sort();
        Ok(failures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_legacy_root_audit_reports_unqualified_owner_predicate() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let graph = Graph::load(root).unwrap();
        let session = graph.concrete_session();
        let ty = session
            .resolve(
                "oasis7_client_api::legacy_world_service",
                &syn::parse_quote!(SubmitIntentRequest<WorldServicePayloadV1>),
            )
            .unwrap();
        let failures = session.audit_serde(&ty).unwrap();
        assert!(
            failures.iter().any(|error| {
                error.contains("SchedulerIntentV1")
                    && error.contains("task_prefix_binding_revision")
                    && error.contains("unreviewed skip predicate is_zero_revision")
            }),
            "{failures:#?}"
        );
    }
}
