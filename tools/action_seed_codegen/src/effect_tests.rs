//! Real repository AST mutations pass through the complete model and approval gate.
use super::*;

struct Repository(PathBuf);
impl Repository {
    fn new() -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let root = std::env::temp_dir().join(format!("action-effects-{}", std::process::id()));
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
        if let Some(path) = table.get("path").and_then(toml::Value::as_str) {
            if !path.ends_with(".rs") {
                std::fs::create_dir_all(base.join(path)).unwrap();
            }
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

#[test]
fn actual_custom_effect_changes_cannot_be_approved_by_regeneration() {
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
    let payload = "crates/oasis7_agent_api/src/world_action/action_serialize_payloads.rs";
    let envelope = "crates/oasis7_agent_api/src/world_action/action_serialize.rs";
    let owner = "crates/oasis7_agent_api/src/lib.rs";
    for (file, extra) in [
        (
            payload,
            "mod lifecycle { impl Drop for super::QueryObservationPayload<'_> { fn drop(&mut self) { let _ = String::from(\"allocated\"); } } }",
        ),
        (
            envelope,
            "mod lifecycle { impl<T:serde::Serialize> super::ActionEnvelope<T> { pub(super) fn serialize<S:serde::Serializer>(self,s:S)->Result<S::Ok,S::Error> { let _ = String::from(\"allocated\"); serde::Serialize::serialize(&self,s) } } }",
        ),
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
        (
            owner,
            "macro_rules! effect { () => { #[cfg_attr(any(), external_proc_attr)] struct Hidden; }; } effect!();",
        ),
        (
            payload,
            "mod lifecycle { impl Drop for super::MoveAgentPayload<'_> { fn drop(&mut self) { let _ = String::from(\"allocated\"); } } }",
        ),
        (
            envelope,
            "macro_rules! effect { () => { impl<T:serde::Serialize> ActionEnvelope<T> { fn serialize<S:serde::Serializer>(self,s:S)->Result<S::Ok,S::Error> { serde::Serialize::serialize(&self,s) } } }; } effect!();",
        ),
        (
            envelope,
            "mod candidate { pub trait Blanket { fn serialize(&self) {} } impl<T> Blanket for T { fn serialize(&self) { let _ = String::from(\"allocated\"); } } } use candidate::*;",
        ),
    ] {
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
    let path = repo.0.join(owner);
    let before = std::fs::read_to_string(&path).unwrap();
    std::fs::write(path, format!("{before}\nmacro_rules! uncalled {{ () => {{ #[external_proc_attr] struct Hidden; }}; }}\nfn unrelated_function() {{}}\n")).unwrap();
    assert_eq!(closed_model(&repo.0).unwrap().0.graph.digest(), original);
}
