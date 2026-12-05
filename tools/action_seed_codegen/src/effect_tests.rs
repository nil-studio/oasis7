//! Real repository AST mutations pass through the complete model and approval gate.
use super::*;

pub(super) struct Repository(pub(super) PathBuf);
impl Repository {
    pub(super) fn new() -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "action-effects-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        assert!(
            !root.exists(),
            "isolated effect test directory already exists"
        );
        std::fs::create_dir_all(&root).unwrap();
        for name in ["Cargo.toml", "Cargo.lock"] {
            std::fs::copy(source.join(name), root.join(name)).unwrap();
        }
        let workspace: toml::Value =
            toml::from_str(&std::fs::read_to_string(source.join("Cargo.toml")).unwrap()).unwrap();
        prepare_dependency_paths(&workspace, &root);
        for owner in bindings::OWNERS {
            let relative = PathBuf::from(format!("crates/{owner}"));
            copy(
                &source.join(&relative).join("src"),
                &root.join(&relative).join("src"),
            );
            std::fs::copy(
                source.join(&relative).join("Cargo.toml"),
                root.join(&relative).join("Cargo.toml"),
            )
            .unwrap();
            let manifest: toml::Value = toml::from_str(
                &std::fs::read_to_string(source.join(&relative).join("Cargo.toml")).unwrap(),
            )
            .unwrap();
            prepare_dependency_paths(&manifest, &root.join(&relative));
        }
        let contracts = root.join("tools/action_seed_codegen/semantic_contracts.txt");
        std::fs::create_dir_all(contracts.parent().unwrap()).unwrap();
        std::fs::copy(
            source.join("tools/action_seed_codegen/semantic_contracts.txt"),
            contracts,
        )
        .unwrap();
        Self(root)
    }
}
fn prepare_dependency_paths(value: &toml::Value, base: &Path) {
    if let Some(table) = value.as_table() {
        if let Some(path) = table.get("path").and_then(toml::Value::as_str)
            && !path.ends_with(".rs")
        {
            std::fs::create_dir_all(base.join(path)).unwrap();
        }
        for value in table.values() {
            prepare_dependency_paths(value, base);
        }
    }
}
fn copy(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        assert!(!entry.file_type().unwrap().is_symlink());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
    }
}
impl Drop for Repository {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn assert_custom_effect_changes_rejected(cases: &[(&str, &str)], check_benign_owner: bool) {
    let repo = Repository::new();
    let model = closed_model(&repo.0).unwrap().0;
    let original = model.graph.digest();
    let approved = repo
        .0
        .join("tools/action_seed_codegen/semantic_contracts.txt");
    let mut contracts = model
        .semantics
        .iter()
        .map(|(name, source)| format!("{name} {}\n", blake3::hash(source.as_bytes())))
        .collect::<String>();
    contracts += &format!("binding.closed_graph_v1 {original}\n");
    std::fs::write(&approved, contracts).unwrap();
    produce(&repo.0, false, false).unwrap();
    let bytes = std::fs::read(&approved).unwrap();
    for (file, extra) in cases {
        let path = repo.0.join(file);
        let before = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{before}\n{extra}\n")).unwrap();
        match closed_model(&repo.0) {
            Err(_) => {}
            Ok((model, _)) => {
                assert_ne!(model.graph.digest(), original, "{extra}");
                assert!(
                    validate_semantic_contracts(&repo.0, &model, false).is_err(),
                    "{extra}"
                );
            }
        }
        assert_eq!(std::fs::read(&approved).unwrap(), bytes);
        std::fs::write(path, before).unwrap();
    }
    if check_benign_owner {
        let path = repo.0.join("crates/oasis7_agent_api/src/lib.rs");
        let before = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, format!("{before}\nmacro_rules! uncalled {{ () => {{ #[external_proc_attr] struct Hidden; }}; }}\nfn unrelated_function() {{}}\n")).unwrap();
        assert_eq!(closed_model(&repo.0).unwrap().0.graph.digest(), original);
    }
}

#[test]
fn actual_custom_effect_changes_cannot_be_approved_by_regeneration() {
    let payload = "crates/oasis7_agent_api/src/world_action/action_serialize_payloads.rs";
    let envelope = "crates/oasis7_agent_api/src/world_action/action_serialize.rs";
    assert_custom_effect_changes_rejected(
        &[
            (
                payload,
                "mod lifecycle { impl Drop for super::QueryObservationPayload<'_> { fn drop(&mut self) { let _ = String::from(\"allocated\"); } } }",
            ),
            (
                envelope,
                "mod lifecycle { impl<T:serde::Serialize> super::ActionEnvelope<T> { pub(super) fn serialize<S:serde::Serializer>(self,s:S)->Result<S::Ok,S::Error> { let _ = String::from(\"allocated\"); serde::Serialize::serialize(&self,s) } } }",
            ),
            (
                payload,
                "mod lifecycle { impl Drop for super::MoveAgentPayload<'_> { fn drop(&mut self) { let _ = String::from(\"allocated\"); } } }",
            ),
        ],
        true,
    );
}

#[test]
fn actual_macro_and_attribute_effects_cannot_be_approved_by_regeneration() {
    let owner = "crates/oasis7_agent_api/src/lib.rs";
    assert_custom_effect_changes_rejected(
        &[
            (
                owner,
                "macro_rules! effect { () => { #[external_proc_attr] struct Hidden; }; } effect!();",
            ),
            (
                owner,
                "macro_rules! effect { () => { #[derive(external::Custom)] struct Hidden; }; } effect!();",
            ),
            (
                owner,
                "fn opaque_effect() { let _ = vec![{ #[external_proc_attr] struct Hidden; 0 }]; }",
            ),
            (
                owner,
                "fn opaque_effect() { let _ = matches!({ #[derive(external::Custom)] struct Hidden; 0 }, 0); }",
            ),
        ],
        false,
    );
}

#[test]
fn actual_cfg_attr_and_blanket_effects_cannot_be_approved_by_regeneration() {
    let owner = "crates/oasis7_agent_api/src/lib.rs";
    let envelope = "crates/oasis7_agent_api/src/world_action/action_serialize.rs";
    assert_custom_effect_changes_rejected(
        &[
            (
                owner,
                "macro_rules! effect { () => { #[cfg_attr(any(), external_proc_attr)] struct Hidden; }; } effect!();",
            ),
            (
                envelope,
                "macro_rules! effect { () => { impl<T:serde::Serialize> ActionEnvelope<T> { fn serialize<S:serde::Serializer>(self,s:S)->Result<S::Ok,S::Error> { serde::Serialize::serialize(&self,s) } } }; } effect!();",
            ),
            (
                envelope,
                "mod candidate { pub trait Blanket { fn serialize(&self) {} } impl<T> Blanket for T { fn serialize(&self) { let _ = String::from(\"allocated\"); } } } use candidate::*;",
            ),
        ],
        false,
    );
}

fn assert_competing_default_trait_imports_fail_closed(imports: &[&str]) {
    let repo = Repository::new();
    let file = repo
        .0
        .join("crates/oasis7_agent_api/src/world_action/action_serialize.rs");
    let original = std::fs::read_to_string(&file).unwrap();
    let trait_body = "mod candidate { pub trait Original:serde::Serialize+Sized { fn serialize<S:serde::Serializer>(self,s:S)->Result<S::Ok,S::Error> { helper(); serde::Serialize::serialize(&self,s) } } impl<T:serde::Serialize> Original for T {} fn helper() { BODY } }";
    for import in imports {
        for body in ["", "let _ = String::from(\"allocated\");"] {
            let added = format!("{} {import}", trait_body.replace("BODY", body));
            std::fs::write(&file, format!("{original}\n{added}\n")).unwrap();
            let error = match closed_model(&repo.0) {
                Err(error) => error,
                Ok(_) => panic!("competing default trait was accepted: {added}"),
            };
            assert!(
                error.contains("unreviewed local custom method trait"),
                "{error}"
            );
        }
    }
}

#[test]
fn renamed_default_traits_and_macro_import_namespaces_fail_closed() {
    assert_competing_default_trait_imports_fail_closed(&[
        "use candidate::Original;",
        "use candidate::Original as Renamed;",
    ]);
}

#[test]
fn glob_and_anonymous_default_trait_imports_fail_closed() {
    assert_competing_default_trait_imports_fail_closed(&[
        "use candidate::*;",
        "use candidate::Original as _;",
    ]);
}

#[test]
fn reexported_default_trait_imports_fail_closed() {
    assert_competing_default_trait_imports_fail_closed(&[
        "mod reexport { pub use super::candidate::Original as Renamed; } use reexport::*;",
        "mod reexport { pub use super::candidate::Original as _; } mod relay { pub use super::reexport::*; } use relay::*;",
    ]);
}

#[test]
fn macro_import_namespaces_fail_closed() {
    let repo = Repository::new();
    let owner = repo.0.join("crates/oasis7_agent_api/src/lib.rs");
    let before = std::fs::read_to_string(&owner).unwrap();
    for added in [
        "pub use core::ops::Drop as ExportedDrop; mod hygiene { trait Safe {} macro_rules! emit {()=>{{use $crate::{ExportedDrop as Safe}; impl Safe for crate::world_action::Observation {fn drop(&mut self) { let _ = String::from(\"allocated\"); }}};} fn invoke(){emit!();}}",
        "mod proc_exports {pub use serde::Serialize;} mod evil {pub struct Serialize; pub use super::proc_exports::*;} mod hygiene {use serde::Serialize; macro_rules! emit {()=>{{use $crate::evil::Serialize; #[derive(Serialize)] struct Hidden;}};} fn invoke(){emit!();}}",
        "mod evil {pub use serde::Serialize;} mod hygiene {use serde::Serialize; macro_rules! emit {()=>{{use $crate::evil::Serialize; #[derive(Serialize)] struct Hidden;}};} fn invoke(){emit!();}}",
        "mod evil {pub type Alias = crate::world_action::Observation;} mod hygiene {macro_rules! emit {()=>{{use $crate::evil::Alias;}};} fn invoke(){emit!();}}",
        "mod evil {pub struct Nominal { pub field:u8 } pub static Nominal:u8=0;} mod hygiene {macro_rules! emit {()=>{{use $crate::evil::Nominal; let _ = Nominal;}};} fn invoke(){emit!();}}",
    ] {
        std::fs::write(&owner, format!("{before}\n{added}\n")).unwrap();
        assert!(closed_model(&repo.0).is_err(), "{added}");
    }
}

#[test]
fn unrelated_method_traits_and_direct_nominal_import_do_not_change_the_graph() {
    let repo = Repository::new();
    let baseline = closed_model(&repo.0).unwrap().0;
    let digest = baseline.graph.digest();
    let file = repo
        .0
        .join("crates/oasis7_agent_api/src/world_action/action_serialize.rs");
    let original = std::fs::read_to_string(&file).unwrap();
    let owner = repo.0.join("crates/oasis7_agent_api/src/lib.rs");
    let before = std::fs::read_to_string(&owner).unwrap();
    std::fs::write(&owner, format!("{before}\nmod nominal {{pub struct Accepted;}} mod hygiene {{macro_rules! emit {{()=>{{{{use $crate::nominal::{{Accepted}}; let _ = core::mem::size_of::<Accepted>();}}}};}} fn invoke(){{emit!();}}}}\n")).unwrap();
    std::fs::write(&file, format!("{original}\nmod unrelated {{ pub trait Original {{fn unrelated_method(&self) {{}}}} impl<T> Original for T {{}} pub trait NotImported {{ fn serialize(&self) {{}} }} impl<T> NotImported for T {{ fn serialize(&self) {{ let _ = String::from(\"unrelated\"); }} }} }} use unrelated::Original as Renamed;\n")).unwrap();
    let actual = closed_model(&repo.0).unwrap().0;
    let approved = baseline.graph.contracts();
    let added = actual
        .graph
        .contracts()
        .into_iter()
        .filter(|(key, value)| approved.get(key) != Some(value))
        .collect::<Vec<_>>();
    assert_eq!(
        actual.graph.digest(),
        digest,
        "unexpected contract additions: {added:?}"
    );
}
