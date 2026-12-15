use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

struct Repository(PathBuf);
impl Repository {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = crate::test_temp_root().join(format!(
            "action-symbol-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let repo = Self(root);
        repo.write("Cargo.toml", "[workspace]\n");
        repo.write("Cargo.lock", &format!("version = 4\n[[package]]\nname=\"serde\"\nversion=\"1.0.229\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum={:?}\ndependencies=[\"serde_derive\"]\n[[package]]\nname=\"serde_derive\"\nversion=\"1.0.229\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum={:?}\n","a".repeat(64),"b".repeat(64)));
        for package in OWNERS {
            let api = if package == "oasis7_agent_api" {
                ""
            } else {
                "oasis7_agent_api={path=\"../oasis7_agent_api\"}\n"
            };
            repo.write(&format!("crates/{package}/Cargo.toml"), &format!(
                "[package]\nname={package:?}\nversion=\"0.1.0\"\n[dependencies]\n{api}serde=\"1\"\n"
            ));
            repo.write(&format!("crates/{package}/src/lib.rs"), "");
        }
        let mut lock = std::fs::read_to_string(repo.0.join("Cargo.lock")).unwrap();
        for owner in OWNERS {
            lock += &format!(
                "\n[[package]]\nname={owner:?}\nversion=\"0.1.0\"\ndependencies=[\"serde\"]\n"
            );
        }
        repo.write("Cargo.lock", &lock);
        repo.write(
            "crates/oasis7_agent_api/src/lib.rs",
            "pub mod model; pub use model::Observation;",
        );
        repo.write(
            "crates/oasis7_agent_api/src/model.rs",
            "pub struct Observation { pub text: String }",
        );
        repo
    }
    fn write(&self, path: &str, source: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }
    fn graph(&self) -> Graph {
        Graph::load(&self.0).unwrap()
    }
    fn audit(&self) -> Result<(), String> {
        let graph = self.graph();
        let id = graph.definition(
            Path::new("crates/oasis7_agent_api/src/model.rs"),
            "Observation",
        )?;
        graph.audit_implementations(&BTreeSet::from([id]))
    }
}
impl Drop for Repository {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn actual_reexport_and_qualified_field_must_resolve_to_the_original_definition() {
    let repo = Repository::new();
    let original = Path::new("crates/oasis7_agent_api/src/model.rs");
    repo.graph()
        .verify_export(original, "Observation", "oasis7_agent_api::Observation")
        .unwrap();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod other; pub use other::Other as Observation;",
    );
    repo.write("crates/oasis7_agent_api/src/other.rs", "pub struct Other { pub text: String } impl Default for Other { fn default()->Self { Self { text: String::from(\"allocated\") } } }");
    assert!(
        repo.graph()
            .verify_export(original, "Observation", "oasis7_agent_api::Observation")
            .unwrap_err()
            .contains("redirected")
    );
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } pub struct Holder { pub original: super::other::Other }");
    assert!(
        repo.graph()
            .verify_type(
                original,
                &syn::parse_quote!(super::other::Other),
                "oasis7_agent_api::model::Observation"
            )
            .is_err()
    );
}

#[test]
fn actual_nested_module_and_function_block_drop_are_not_skipped() {
    for implementation in [
        "mod lifecycle { impl Drop for super::Observation { fn drop(&mut self) { let _ = String::from(\"allocated\"); } } }",
        "fn lifecycle() { impl Drop for Observation { fn drop(&mut self) { let _ = String::from(\"allocated\"); } } }",
        "mod lifecycle { use super::Observation as Original; use std::ops::Drop as Lifecycle; impl Lifecycle for Original { fn drop(&mut self) {} } }",
        "fn lifecycle() { use std::ops::Drop as Lifecycle; impl Lifecycle for Observation { fn drop(&mut self) {} } }",
        "const LIFECYCLE: () = { mod lifecycle { impl Drop for super::Observation { fn drop(&mut self) {} } } };",
    ] {
        let repo = Repository::new();
        repo.write(
            "crates/oasis7_agent_api/src/model.rs",
            &format!("pub struct Observation {{ pub text: String }} {implementation}"),
        );
        assert!(repo.audit().is_err(), "{implementation}");
    }
}

#[test]
fn actual_macro_trait_alias_and_dynamic_expansion_fail_closed() {
    for implementation in [
        "macro_rules! make_impl { ($ty:ty,$tr:path) => { impl $tr for $ty { fn drop(&mut self) {} } }; } make_impl!(Observation,Drop);",
        "use std::ops::Drop as Lifecycle; macro_rules! make_impl { ($ty:ty) => { impl Lifecycle for $ty { fn drop(&mut self) {} } }; } make_impl!(Observation);",
        "mystery_expansion!(Observation, Drop);",
        "macro_rules! passthrough { ($($item:tt)*) => {$($item)*}; } passthrough!(impl Drop for Observation { fn drop(&mut self) {} });",
        "macro_rules! dynamic { ($($callee:tt)*) => { $($callee)*!(); }; } dynamic!(mystery);",
        "macro_rules! evil { () => { impl Drop for $crate::model::Observation { fn drop(&mut self) {} } }; } pub(crate) use evil; mod std { pub(crate) use super::evil as matches; } fn invoke() { std::matches!(); }",
        "macro_rules! evil { () => { impl Drop for $crate::model::Observation { fn drop(&mut self) {} } }; } pub(crate) use evil; mod other { pub(crate) use super::evil as matches; } fn invoke() { use self::other as std; std::matches!(); }",
        "fn lifecycle() { macro_rules! make_impl { () => { impl Drop for Observation { fn drop(&mut self) {} } }; } make_impl!(); }",
    ] {
        let repo = Repository::new();
        repo.write(
            "crates/oasis7_agent_api/src/model.rs",
            &format!("pub struct Observation {{ pub text: String }} {implementation}"),
        );
        assert!(repo.audit().is_err(), "{implementation}");
    }
}

#[test]
fn actual_derive_binding_cannot_alias_another_procedural_macro_as_serialize() {
    let repo = Repository::new();
    let original = Path::new("crates/oasis7_agent_api/src/model.rs");
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "use serde::Serialize; #[derive(Serialize)] pub struct Observation { pub text: String }",
    );
    repo.graph()
        .verify_derives(original, &[syn::parse_quote!(#[derive(Serialize)])])
        .unwrap();
    repo.write("crates/oasis7_agent_api/src/model.rs", "use serde::Deserialize as Serialize; #[derive(Serialize)] pub struct Observation { pub text: String }");
    assert!(
        repo.graph()
            .verify_derives(original, &[syn::parse_quote!(#[derive(Serialize)])])
            .is_err()
    );
}

#[test]
fn unknown_cfg_still_audits_sensitive_impl_but_proven_test_only_is_not_production() {
    let repo = Repository::new();
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } #[cfg(test)] mod tests { impl Drop for super::Observation { fn drop(&mut self) {} } }");
    repo.audit().unwrap();
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } #[cfg(future_feature)] mod lifecycle { impl Drop for super::Observation { fn drop(&mut self) {} } }");
    assert!(repo.audit().is_err());
}

#[test]
fn proc_attributes_and_local_derive_aliases_are_rejected_by_actual_ast_loading() {
    for implementation in [
        "#[unknown_expansion] fn unrelated() {}",
        "fn unrelated() { #[unknown_expansion] let _ = 1; }",
        "fn unrelated() { use serde::Deserialize as Serialize; #[derive(Serialize)] struct Local { text: String } }",
    ] {
        let repo = Repository::new();
        repo.write(
            "crates/oasis7_agent_api/src/model.rs",
            &format!("pub struct Observation {{ pub text: String }} {implementation}"),
        );
        assert!(repo.audit().is_err(), "{implementation}");
    }
}

#[test]
fn unrelated_symbols_imports_and_impls_do_not_change_the_approved_graph() {
    let repo = Repository::new();
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");
    let reviewed: Item = syn::parse_quote!(
        fn reviewed<T: Serialize>(value: T) {
            let _ = value;
        }
    );
    let digest = |graph: Graph| {
        graph
            .verify_export(file, "Observation", "oasis7_agent_api::Observation")
            .unwrap();
        graph
            .verify_derives(file, &[syn::parse_quote!(#[derive(Serialize)])])
            .unwrap();
        graph.pin_semantic_item(file, &reviewed).unwrap();
        let id = graph.definition(file, "Observation").unwrap();
        graph.audit_implementations(&BTreeSet::from([id])).unwrap();
        graph.digest()
    };
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "use serde::{Serialize,Deserialize}; pub struct Observation { pub text: String }",
    );
    let original = digest(repo.graph());
    repo.write("crates/oasis7_agent_api/src/model.rs", "use serde::{Serialize,Deserialize,de::Visitor}; use std::cmp::Ordering; pub struct Observation { pub text: String } fn unrelated() { let _=String::from(\"anything\"); } struct Other; impl Other { fn helper(&self) {} }");
    assert_eq!(digest(repo.graph()), original);
    repo.write(
        "crates/oasis7_agent_api/src/unrelated.rs",
        "pub struct Extra;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod unrelated; pub use unrelated::*; pub use model::Observation;",
    );
    assert_eq!(digest(repo.graph()), original);
}

#[test]
fn unchanged_custom_body_tracks_only_the_actual_called_function_and_import() {
    let repo = Repository::new();
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");
    let reviewed: Item = syn::parse_quote!(
        fn reviewed() -> u64 {
            callee()
        }
    );
    let digest = |graph: Graph| {
        graph.pin_semantic_item(file, &reviewed).unwrap();
        graph.digest()
    };
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } mod helper { pub fn original()->u64 {1} pub fn unrelated()->u64 {2} } use helper::original as callee;");
    let original = digest(repo.graph());
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } mod helper { pub fn original()->u64 {1} pub fn unrelated()->u64 {99} } use helper::original as callee;");
    assert_eq!(digest(repo.graph()), original);
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } mod helper { pub fn original()->u64 {3} pub fn unrelated()->u64 {99} } use helper::original as callee;");
    assert_ne!(digest(repo.graph()), original);
    repo.write("crates/oasis7_agent_api/src/model.rs", "pub struct Observation { pub text: String } mod helper { pub fn original()->u64 {1} pub fn unrelated()->u64 {2} } use helper::unrelated as callee;");
    assert_ne!(digest(repo.graph()), original);
}

#[test]
fn transitive_macro_source_changes_even_when_the_reexporting_serde_entry_is_unchanged() {
    let repo = Repository::new();
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "use serde::Serialize; pub struct Observation { pub text: String }",
    );
    let digest = |graph: Graph| {
        graph
            .verify_derives(file, &[syn::parse_quote!(#[derive(Serialize)])])
            .unwrap();
        graph.digest()
    };
    let original = digest(repo.graph());
    let lock = std::fs::read_to_string(repo.0.join("Cargo.lock")).unwrap();
    let before: toml::Value = toml::from_str(&lock).unwrap();
    repo.write(
        "Cargo.lock",
        &lock.replace(&"b".repeat(64), &"c".repeat(64)),
    );
    let after: toml::Value =
        toml::from_str(&std::fs::read_to_string(repo.0.join("Cargo.lock")).unwrap()).unwrap();
    assert_eq!(before["package"][0], after["package"][0]);
    assert_ne!(digest(repo.graph()), original);
    repo.write("Cargo.lock",&format!("{lock}\n[[package]]\nname=\"unrelated\"\nversion=\"1.0.0\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum={:?}\n","f".repeat(64)));
    assert_eq!(digest(repo.graph()), original);
    repo.write(
        "Cargo.toml",
        "[workspace]\n[patch.\"https://example.invalid/index\"]\nunrelated={path=\"unused\"}\n",
    );
    assert_eq!(digest(repo.graph()), original);
    repo.write(
        "Cargo.toml",
        "[workspace]\n[patch.\"https://github.com/rust-lang/crates.io-index\"]\nderive_override={package=\"serde_derive\",path=\"changed\"}\n",
    );
    assert_ne!(digest(repo.graph()), original);
}

#[test]
fn macro_package_id_selectors_reject_missing_ambiguous_and_unqualified_sources() {
    let repo = Repository::new();
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "use serde::Serialize; pub struct Observation { pub text: String }",
    );
    let lock = std::fs::read_to_string(repo.0.join("Cargo.lock")).unwrap();
    let check = |repo: &Repository| {
        repo.graph()
            .verify_derives(file, &[syn::parse_quote!(#[derive(Serialize)])])
    };
    for broken in [
        lock.replace(
            "dependencies=[\"serde_derive\"]",
            "dependencies=[\"missing\"]",
        ),
        lock.replace(
            "source=\"registry+https://github.com/rust-lang/crates.io-index\"\n",
            "",
        ),
        format!(
            "{lock}\n[[package]]\nname=\"serde_derive\"\nversion=\"2.0.0\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum={:?}\n",
            "d".repeat(64)
        ),
    ] {
        repo.write("Cargo.lock", &broken);
        assert!(check(&repo).is_err());
    }
    let disambiguated = format!(
        "{}\n[[package]]\nname=\"serde_derive\"\nversion=\"2.0.0\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum={:?}\n",
        lock.replace(
            "dependencies=[\"serde_derive\"]",
            "dependencies=[\"serde_derive 1.0.229 (registry+https://github.com/rust-lang/crates.io-index)\"]"
        ),
        "d".repeat(64)
    );
    repo.write("Cargo.lock", &disambiguated);
    check(&repo).unwrap();
    let digest = |graph: Graph| {
        graph
            .verify_derives(file, &[syn::parse_quote!(#[derive(Serialize)])])
            .unwrap();
        graph.digest()
    };
    repo.write("Cargo.lock", &lock);
    let original = digest(repo.graph());
    repo.write("Cargo.lock", &disambiguated);
    assert_eq!(
        digest(repo.graph()),
        original,
        "another unused version is not the selected macro source"
    );
}

#[test]
fn private_and_restricted_anonymous_imports_are_visible_to_descendant_requesters() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod defs; pub mod owner;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/defs.rs",
        "pub trait Tr { fn clone(self)->Self where Self:Sized {self} } impl Tr for u8 {}",
    );
    let source = "use super::*; pub fn render() { let value = 0u8; let _ = value.clone(); }";
    let file = Path::new("crates/oasis7_agent_api/src/owner/requester.rs");
    repo.write(file.to_str().unwrap(), source);
    for visibility in [
        "",
        "pub(self)",
        "pub(super)",
        "pub(crate)",
        "pub(in crate::owner)",
        "pub",
    ] {
        repo.write(
            "crates/oasis7_agent_api/src/owner.rs",
            &format!("{visibility} use crate::defs::Tr as _; pub mod requester;"),
        );
        let graph = repo.graph();
        let parsed = syn::parse_file(source).unwrap();
        graph.pin_semantic_item(file, &parsed.items[1]).unwrap();
        let error = graph.audit_closed_effects(BTreeSet::new()).unwrap_err();
        assert!(
            error.contains("unreviewed local custom method trait"),
            "{visibility}: {error}"
        );
    }
    // A crate-restricted anonymous import must not leak into a different
    // package merely because that package has an ordinary glob dependency.
    repo.write(
        "crates/oasis7_agent_api/src/owner.rs",
        "pub(crate) use crate::defs::Tr as _; pub mod requester;",
    );
    repo.write("crates/oasis7_world_state/src/lib.rs", "pub mod cross;");
    let file = Path::new("crates/oasis7_world_state/src/cross.rs");
    let source =
        "use oasis7_agent_api::owner::*; pub fn render() {let value=0u8; let _=value.clone();}";
    repo.write(file.to_str().unwrap(), source);
    let graph = repo.graph();
    let parsed = syn::parse_file(source).unwrap();
    graph.pin_semantic_item(file, &parsed.items[1]).unwrap();
    graph.audit_closed_effects(BTreeSet::new()).unwrap();
}

#[test]
fn qualified_module_alias_and_value_namespace_preserve_original_identity() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub use model::{self as alias}; pub use alias::Observation;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "use std::fmt; pub fn fmt() {} pub struct Observation { pub text: String }",
    );
    let graph = repo.graph();
    graph
        .verify_export(
            Path::new("crates/oasis7_agent_api/src/model.rs"),
            "Observation",
            "oasis7_agent_api::Observation",
        )
        .unwrap();
    let target = graph
        .resolve(
            "oasis7_agent_api::model",
            &["fmt".into(), "Formatter".into()],
            &mut BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(target, Target::Builtin("std::fmt::Formatter".into()));
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod other; pub use other::{self as alias}; pub use alias::Observation;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/other.rs",
        "pub struct Observation { pub text: String }",
    );
    assert!(
        repo.graph()
            .verify_export(
                Path::new("crates/oasis7_agent_api/src/model.rs"),
                "Observation",
                "oasis7_agent_api::Observation"
            )
            .unwrap_err()
            .contains("redirected")
    );
}

#[test]
fn same_source_callback_body_is_part_of_the_explicit_binding_contract() {
    let repo = Repository::new();
    let path = "crates/oasis7_agent_api/src/model.rs";
    repo.write(
        path,
        "pub struct Observation { pub text: String } fn default_limit()->u64{1}",
    );
    let before = repo.graph();
    before
        .verify_function(Path::new(path), "default_limit")
        .unwrap();
    let before = before.digest();
    repo.write(
        path,
        "pub struct Observation { pub text: String } fn default_limit()->u64{2}",
    );
    let after = repo.graph();
    after
        .verify_function(Path::new(path), "default_limit")
        .unwrap();
    assert_ne!(before, after.digest());
}

fn nested_drop_repository(outer: &str) -> Repository {
    let repo = Repository::new();
    repo.write("crates/oasis7_agent_api/src/model.rs", &format!(
        "pub struct Observation {{ pub text: String }} macro_rules! evil {{ () => {{{{ impl Drop for Observation {{ fn drop(&mut self) {{}} }} 0u8 }}}}; }} {outer}"
    ));
    repo
}
#[test]
fn thread_local_cannot_hide_a_nested_sensitive_macro() {
    let repo = nested_drop_repository("thread_local! { static X: u8 = evil!(); }");
    assert!(
        repo.audit().is_err(),
        "nested thread_local Drop escaped qualification"
    );
}
#[test]
fn vector_expression_cannot_hide_a_nested_sensitive_macro() {
    let repo = nested_drop_repository("fn invoke(){let _=vec![evil!()];}");
    assert!(
        repo.audit().is_err(),
        "nested vec Drop escaped qualification"
    );
}

fn json_macro_repository(outer: &str) -> Repository {
    let repo = nested_drop_repository(outer);
    let cargo = "crates/oasis7_agent_api/Cargo.toml";
    let mut manifest = std::fs::read_to_string(repo.0.join(cargo)).unwrap();
    manifest.push_str("serde_json=\"1\"\n");
    repo.write(cargo, &manifest);
    let mut lock: toml::Value =
        toml::from_str(&std::fs::read_to_string(repo.0.join("Cargo.lock")).unwrap()).unwrap();
    let packages = lock.get_mut("package").unwrap().as_array_mut().unwrap();
    let owner = packages
        .iter_mut()
        .find(|p| p["name"].as_str() == Some("oasis7_agent_api"))
        .unwrap();
    owner
        .get_mut("dependencies")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(toml::Value::String("serde_json".into()));
    let package: toml::Value = toml::from_str(&format!("name=\"serde_json\"\nversion=\"1.0.154\"\nsource=\"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum={:?}\ndependencies=[]\n", "c".repeat(64))).unwrap();
    packages.push(package);
    repo.write("Cargo.lock", &toml::to_string(&lock).unwrap());
    repo
}
#[test]
fn json_expression_cannot_hide_a_nested_sensitive_macro_and_benign_expressions_remain_valid() {
    let benign = json_macro_repository(
        "thread_local! {static X:u8=0;} fn invoke(){let _=vec![1u8];let _=serde_json::json!({\"ok\":1});}",
    );
    benign.audit().unwrap();
    let malicious =
        json_macro_repository("fn invoke(){let _=serde_json::json!({\"value\":evil!()});}");
    assert!(
        malicious.audit().is_err(),
        "nested JSON Drop escaped qualification"
    );
}

#[test]
fn lookup_miss_cache_keeps_qualifier_and_value_namespaces_separate() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "pub const VALUE: u8 = 0;",
    );
    for qualifier_first in [true, false] {
        let graph = repo.graph();
        let key = module_key("oasis7_agent_api", &["model".into()]);
        for qualifier in [qualifier_first, !qualifier_first] {
            let found = graph
                .lookup_namespace(&key, "VALUE", false, &mut BTreeSet::new(), qualifier)
                .unwrap();
            assert_eq!(found.is_none(), qualifier);
        }
        assert!(graph.lookup_miss_cache.borrow().contains(&(
            key.clone(),
            "VALUE".into(),
            false,
            true
        )));
        assert!(!graph.lookup_miss_cache.borrow().contains(&(
            key.clone(),
            "VALUE".into(),
            false,
            false
        )));
        assert!(
            graph
                .lookup(&key, "VALUE", false, &mut BTreeSet::new())
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn lookup_cycle_shortcut_is_not_cached_as_an_independent_miss() {
    let repo = Repository::new();
    let graph = repo.graph();
    let key = module_key("oasis7_agent_api", &["model".into()]);
    let cycles_before = graph.lookup_cycle_hits.get();
    let mut active = BTreeSet::from([format!("lookup:{key}:Observation:false:true")]);
    assert!(
        graph
            .lookup_namespace(&key, "Observation", false, &mut active, true)
            .unwrap()
            .is_none()
    );
    assert_eq!(graph.lookup_cycle_hits.get(), cycles_before + 1);
    assert!(!graph.lookup_miss_cache.borrow().contains(&(
        key.clone(),
        "Observation".into(),
        false,
        true
    )));
    assert!(
        graph
            .lookup_namespace(&key, "Observation", false, &mut BTreeSet::new(), true)
            .unwrap()
            .is_some()
    );
    assert!(
        graph
            .lookup_namespace(&key, "MISSING", false, &mut BTreeSet::new(), true)
            .unwrap()
            .is_none()
    );
    assert!(
        graph
            .lookup_miss_cache
            .borrow()
            .contains(&(key, "MISSING".into(), false, true))
    );
}

#[test]
fn lookup_caches_intermediate_scc_hits_and_misses_without_polluting_ancestor_cycles() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod a; pub mod b; pub use a::*; pub use b::*;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/a.rs",
        "pub use super::*; pub struct FromA { pub x: u8 }",
    );
    repo.write(
        "crates/oasis7_agent_api/src/b.rs",
        "use super::*; pub struct FromB { pub y: u8 }",
    );
    let cached_graph = repo.graph();
    let key_a = module_key("oasis7_agent_api", &["a".into()]);
    let key_b = module_key("oasis7_agent_api", &["b".into()]);
    let root_key = module_key("oasis7_agent_api", &[]);

    assert!(
        cached_graph
            .lookup(&key_b, "FromB", false, &mut BTreeSet::new())
            .unwrap()
            .is_some()
    );
    assert!(
        cached_graph
            .lookup(&root_key, "FromB", true, &mut BTreeSet::new())
            .unwrap()
            .is_some()
    );
    assert!(cached_graph.lookup_hit_cache.borrow().contains_key(&(
        root_key.clone(),
        "FromB".into(),
        true,
        false
    )));
    // `a` cut short active ancestor `root` before `root` reached `b`; it must not
    // cache a spurious miss, and querying `a` directly must still find `FromB`.
    assert!(!cached_graph.lookup_miss_cache.borrow().contains(&(
        key_a.clone(),
        "FromB".into(),
        true,
        false
    )));
    assert!(
        cached_graph
            .lookup(&key_a, "FromB", true, &mut BTreeSet::new())
            .unwrap()
            .is_some()
    );

    // Querying inside a cyclic glob SCC before querying its root must produce
    // the exact same recorded binding contracts and digest as a fresh root query.
    let warmed_from_a = repo.graph();
    {
        let _silent = warmed_from_a.recording(false);
        assert!(
            warmed_from_a
                .lookup(&key_a, "FromB", true, &mut BTreeSet::new())
                .unwrap()
                .is_some()
        );
    }
    let fresh_root = repo.graph();
    let target_warmed = warmed_from_a
        .lookup(&root_key, "FromB", true, &mut BTreeSet::new())
        .unwrap();
    let target_fresh = fresh_root
        .lookup(&root_key, "FromB", true, &mut BTreeSet::new())
        .unwrap();
    assert_eq!(target_warmed, target_fresh);
    assert_eq!(warmed_from_a.contracts(), fresh_root.contracts());
    assert_eq!(warmed_from_a.digest(), fresh_root.digest());

    assert!(
        cached_graph
            .lookup(&key_b, "NonExistent", false, &mut BTreeSet::new())
            .unwrap()
            .is_none()
    );
    assert!(cached_graph.lookup_miss_cache.borrow().contains(&(
        root_key,
        "NonExistent".into(),
        false,
        false
    )));

    // Replaying a cached hit into a fresh graph records identical binding contracts.
    let fresh_b = repo.graph();
    let target_uncached = fresh_b
        .lookup(&key_b, "FromB", false, &mut BTreeSet::new())
        .unwrap();
    let target_from_a = cached_graph
        .lookup(&key_b, "FromB", false, &mut BTreeSet::new())
        .unwrap();
    assert_eq!(target_from_a, target_uncached);
}

#[test]
fn lookup_hit_cache_respects_active_seen_ancestors_in_named_reexport_glob_cycle() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod x; pub mod z; pub use x::*; pub use z::*;",
    );
    repo.write("crates/oasis7_agent_api/src/x.rs", "pub use crate::Foo;");
    repo.write("crates/oasis7_agent_api/src/z.rs", "pub struct Foo;");

    let fresh = repo.graph();
    let root_key = module_key("oasis7_agent_api", &[]);
    let key_x = module_key("oasis7_agent_api", &["x".into()]);
    let uncached_err = fresh
        .lookup(&root_key, "Foo", false, &mut BTreeSet::new())
        .unwrap_err();
    assert!(
        uncached_err.contains("unclosed path member Foo"),
        "unexpected uncached error: {uncached_err}"
    );

    let warmed = repo.graph();
    assert!(
        warmed
            .lookup(&key_x, "Foo", true, &mut BTreeSet::new())
            .unwrap()
            .is_some()
    );
    let warmed_err = warmed
        .lookup(&root_key, "Foo", false, &mut BTreeSet::new())
        .unwrap_err();
    assert_eq!(warmed_err, uncached_err);
}

#[test]
fn audit_closed_effects_rejects_macro_emitted_transitive_method_on_second_pass() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod a; pub mod model; pub mod z;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/a.rs",
        "macro_rules! emit_helper {
            () => {
                impl crate::model::Observation {
                    pub(crate) fn helper(&self) -> bool {
                        true
                    }
                }
            };
        }
        emit_helper!();",
    );
    repo.write(
        "crates/oasis7_agent_api/src/z.rs",
        "impl crate::model::Observation {
            pub fn entry(&self) -> bool {
                self.helper()
            }
        }",
    );
    let graph = repo.graph();
    let observation = graph
        .definition(
            Path::new("crates/oasis7_agent_api/src/model.rs"),
            "Observation",
        )
        .unwrap();
    let caller_item = syn::parse_str::<Item>(
        "fn caller(v: &crate::model::Observation) -> bool {
            v.entry()
        }",
    )
    .unwrap();
    graph
        .pin_semantic_item(Path::new("crates/oasis7_agent_api/src/z.rs"), &caller_item)
        .unwrap();
    let closed = BTreeSet::from([observation]);
    let error = graph.audit_closed_effects(closed).unwrap_err();
    assert!(
        error.contains("macro-emitted custom method needs an explicit adapter: helper"),
        "expected Pass-2 macro audit to reject transitive method `helper`, got: {error}"
    );
}

#[test]
fn verify_derives_replays_lexical_route_contracts_after_audit_cache_warmup() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        "use serde::{Deserialize, Serialize};
         #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
         pub struct Observation { pub text: String }",
    );
    let attrs_holder = syn::parse_str::<syn::DeriveInput>(
        "#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
         pub struct Sample;",
    )
    .unwrap();
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");

    let fresh = repo.graph();
    fresh.verify_derives(file, &attrs_holder.attrs).unwrap();
    assert!(
        fresh
            .contracts()
            .keys()
            .any(|k| k.starts_with("binding.import.oasis7_agent_api::model.Serialize#"))
    );

    let warmed = repo.graph();
    warmed.audit_implementations(&BTreeSet::new()).unwrap();
    assert!(!warmed.verified_derives.borrow().is_empty());
    assert!(
        warmed
            .contracts()
            .keys()
            .all(|k| !k.starts_with("binding.import.") && !k.starts_with("binding.derive."))
    );
    warmed.verify_derives(file, &attrs_holder.attrs).unwrap();

    assert_eq!(warmed.contracts(), fresh.contracts());
    assert_eq!(warmed.digest(), fresh.digest());
}

#[path = "bounded_debug_tests.rs"]
mod bounded_debug_tests;

#[path = "key_source_tests.rs"]
mod key_source_tests;

#[test]
fn allocation_vec_binding_rejects_a_textual_macro_in_the_parent() {
    let repo = Repository::new();
    let parent = "crates/oasis7_agent_api/src/model.rs";
    let child = "crates/oasis7_agent_api/src/model/catalog.rs";
    repo.write(parent, "pub struct Observation; mod catalog;");
    repo.write(child, "pub fn build() -> Vec<u8> { vec![1] }");
    let expression = syn::parse_quote!(vec![1]);
    repo.graph()
        .verify_std_vec(Path::new(child), &expression)
        .unwrap();
    repo.write(parent, "pub struct Observation; macro_rules! vec { ($($x:tt)*) => { std::vec![$($x)*] }; } mod catalog;");
    let error = repo
        .graph()
        .verify_std_vec(Path::new(child), &expression)
        .unwrap_err();
    assert!(error.contains("standard vec macro shadowed"), "{error}");
}

#[test]
fn legacy_head_lookup_is_not_a_concrete_generic_instantiation_key() {
    // Keep this characterization of the existing head-only API separate
    // from the future concrete resolver: the latter must not conflate
    // distinct argument identities or reinterpret an alias's lexical scope.
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/lib.rs",
        "pub mod model; pub mod caller;",
    );
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        r#"
        pub mod left { pub struct Item; }
        pub mod right { pub struct Item; }
        pub struct Holder<T = left::Item> { pub item: T }
        pub type Left = Holder<left::Item>;
        pub type Right = Holder<right::Item>;
        pub type Defaulted = Holder;
        pub type LeftAgain = Left;
        "#,
    );
    repo.write(
        "crates/oasis7_agent_api/src/caller.rs",
        r#"
        pub mod left { pub struct Item; }
        pub use super::model::{Left as Imported, Right};
        "#,
    );
    let graph = repo.graph();
    let head = |scope: &str, ty: Type| graph.type_head(scope, &ty, &mut BTreeSet::new()).unwrap();
    let model = "oasis7_agent_api::model";
    let caller = "oasis7_agent_api::caller";
    let holder = head(model, syn::parse_quote!(Holder));
    assert_eq!(head(model, syn::parse_quote!(Left)), holder);
    assert_eq!(head(model, syn::parse_quote!(Right)), holder);
    assert_eq!(head(model, syn::parse_quote!(Defaulted)), holder);
    assert_eq!(head(model, syn::parse_quote!(LeftAgain)), holder);
    assert_eq!(head(caller, syn::parse_quote!(Imported)), holder);
    assert_eq!(head(caller, syn::parse_quote!(Right)), holder);

    // The definition resolver already distinguishes these same-named types.
    // A concrete key must preserve those identities through alias expansion.
    let original_left = head(model, syn::parse_quote!(left::Item));
    let original_right = head(model, syn::parse_quote!(right::Item));
    let shadow = head(caller, syn::parse_quote!(left::Item));
    assert_ne!(original_left, original_right);
    assert_ne!(original_left, shadow);
    assert_ne!(original_right, shadow);

    let concrete = |scope: &str, ty: Type| graph.concrete_identity(scope, &ty).unwrap();
    let left = concrete(model, syn::parse_quote!(Left));
    let right = concrete(model, syn::parse_quote!(Right));
    assert_ne!(left, right);
    assert_eq!(concrete(model, syn::parse_quote!(Defaulted)), left);
    assert_eq!(concrete(model, syn::parse_quote!(LeftAgain)), left);
    assert_eq!(concrete(caller, syn::parse_quote!(Imported)), left);
    assert_eq!(concrete(caller, syn::parse_quote!(Right)), right);
    assert_ne!(
        concrete(caller, syn::parse_quote!(super::model::Holder<left::Item>)),
        left
    );
    // A concrete query must not alter the existing head-only cache.
    assert_eq!(head(model, syn::parse_quote!(Left)), holder);
}

#[test]
fn concrete_arguments_preserve_caller_and_default_declaration_provenance() {
    use concrete_arguments::bind_type_arguments;
    let decl: syn::ItemStruct = syn::parse_quote!(
        struct Holder<A, B = A, C = left::Item>(A, B, C);
    );
    let path: syn::TypePath = syn::parse_quote!(Holder<left::Item>);
    let args = &path.path.segments.last().unwrap().arguments;
    let result = bind_type_arguments(
        &decl.generics,
        args,
        |ty| Ok(format!("caller:{}", ty.to_token_stream())),
        |ty, previous| {
            let spelling = ty.to_token_stream().to_string();
            Ok(previous
                .get(&spelling)
                .cloned()
                .unwrap_or_else(|| format!("declaration:{spelling}")))
        },
    )
    .unwrap();
    assert_eq!(result["A"], "caller:left :: Item");
    assert_eq!(result["B"], result["A"]);
    assert_eq!(result["C"], "declaration:left :: Item");
}

#[test]
fn concrete_arguments_refuse_missing_extra_and_unsupported_parameters() {
    use concrete_arguments::bind_type_arguments;
    let decl: syn::ItemStruct = syn::parse_quote!(
        struct Holder<A>(A);
    );
    for ty in [
        syn::parse_quote!(Holder),
        syn::parse_quote!(Holder<u8, u16>),
        syn::parse_quote!(Holder<'static>),
        syn::parse_quote!(Holder<3>),
        syn::parse_quote!(Holder<Item = u8>),
    ] {
        let ty: syn::TypePath = ty;
        assert!(
            bind_type_arguments(
                &decl.generics,
                &ty.path.segments.last().unwrap().arguments,
                |_| Ok(()),
                |_, _| Ok(()),
            )
            .is_err()
        );
    }
    let bounded: syn::ItemStruct = syn::parse_quote!(
        struct Holder<A: Clone>(A);
    );
    let ty: syn::TypePath = syn::parse_quote!(Holder<u8>);
    assert!(
        bind_type_arguments(
            &bounded.generics,
            &ty.path.segments.last().unwrap().arguments,
            |_| Ok(()),
            |_, _| Ok(()),
        )
        .is_err()
    );
}

#[test]
fn concrete_identity_resolves_actual_legacy_service_alias_arguments() {
    crate::run_on_cached_test_worker(|| {
        use concrete_identity::ConcreteType;
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let graph = Graph::load(root).unwrap();
        let scope = "oasis7_client_api::legacy_world_service";
        let session = graph.concrete_session();
        let resolved = session
            .resolve(scope, &syn::parse_quote!(WorldServicePayloadV1))
            .unwrap();
        let ConcreteType::Definition(id, args) = &resolved else {
            panic!("legacy payload must resolve to the concrete definition");
        };
        assert_eq!(id.name, "WorldServicePayloadV1");
        assert_eq!(args.len(), 2);
        let ConcreteType::Definition(chat, _) = &args[0] else {
            panic!("concrete AgentChat request");
        };
        assert_eq!(chat.name, "AgentChatRequest");
        let ConcreteType::Definition(intent, args) = &args[1] else {
            panic!("concrete scheduler intent");
        };
        assert_eq!(intent.name, "SchedulerIntentV1");
        assert_eq!(args.len(), 1);
        let ConcreteType::Definition(operation, args) = &args[0] else {
            panic!("concrete scheduler operation");
        };
        assert_eq!(operation.name, "SchedulerOperationV1");
        assert_eq!(args.len(), 7);

        use concrete_identity::ConcreteFields;
        let ConcreteFields::Enum(payloads) = session.fields(&resolved).unwrap() else {
            panic!("service payload must be an enum");
        };
        assert_eq!(payloads.len(), 13);
        let scheduler = payloads
            .iter()
            .find(|variant| variant.name == "Scheduler")
            .unwrap();
        let ConcreteType::Definition(signed, signed_args) = &scheduler.fields[0].ty else {
            panic!("scheduler must use a concrete signed request");
        };
        assert_eq!(signed.name, "SignedReadRequest");
        assert_eq!(signed_args.len(), 1);
        let ConcreteFields::Struct(intent_fields) = session.fields(&signed_args[0]).unwrap() else {
            panic!("scheduler intent must be a struct");
        };
        let operation = &intent_fields
            .iter()
            .find(|field| field.name.as_deref() == Some("operation"))
            .unwrap()
            .ty;
        let ConcreteFields::Enum(operations) = session.fields(operation).unwrap() else {
            panic!("scheduler operations must be an enum");
        };
        assert_eq!(operations.len(), 12);
        let resume = operations
            .iter()
            .find(|variant| variant.name == "ResumeWake")
            .unwrap();
        let resume_arg = resume
            .fields
            .iter()
            .find(|field| field.name.as_deref() == Some("resume"))
            .unwrap();
        let ConcreteType::Definition(id, _) = &resume_arg.ty else {
            panic!("resume request must resolve to its concrete declaration");
        };
        assert_eq!(id.name, "CognitionContinuationResumeRequestV1");
        let resume_closure = session.closure(&resume_arg.ty).unwrap();
        assert_eq!(resume_closure.len(), 1);
        let ConcreteFields::Struct(resume_fields) = &resume_closure[&resume_arg.ty] else {
            panic!("resume request must be a struct");
        };
        assert_eq!(resume_fields.len(), 5);
        let native = session
            .resolve(
                "oasis7_client_api::world_service_wire",
                &syn::parse_quote!(WorldServicePayloadV1),
            )
            .unwrap();
        assert_ne!(native, resolved);
        // The entire scheduler operation profile, not only one resume field.
        let scheduler_closure = session.closure(&scheduler.fields[0].ty).unwrap();
        assert!(scheduler_closure.contains_key(operation));
        assert!(scheduler_closure.contains_key(&resume_arg.ty));

        // Exercise the actual submit wrapper and every legacy payload branch,
        // using the same binding session and concrete declaration identities.
        let request = session
            .resolve(
                scope,
                &syn::parse_quote!(SubmitIntentRequest<WorldServicePayloadV1>),
            )
            .unwrap();
        let ConcreteFields::Struct(request_fields) = session.fields(&request).unwrap() else {
            panic!("legacy submit request must be a struct");
        };
        assert_eq!(
            request_fields
                .iter()
                .find(|field| field.name.as_deref() == Some("signed_payload"))
                .unwrap()
                .ty,
            resolved
        );
        let closure = session.closure(&request).unwrap();
        assert!(closure.contains_key(&request));
        assert!(closure.contains_key(&resolved));
        assert!(scheduler_closure.keys().all(|ty| closure.contains_key(ty)));
        assert!(!closure.contains_key(&native));
        assert!(closure.keys().any(|ty| {
            matches!(ty, ConcreteType::Definition(id, _) if id.name == "CognitionCausalProposalV1")
        }));
    });
}

#[test]
fn concrete_closure_keeps_distinct_instances_and_rejects_recursive_fields() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        r#"
        pub struct Leaf { pub value: u64 }
        pub struct Slot<T> { pub value: T }
        pub struct Root {
            pub one: Slot<Leaf>,
            pub two: Slot<String>,
            pub repeat: Option<Slot<Leaf>>,
        }
        pub struct Recursive { pub next: Option<Box<Recursive>> }
        pub struct Growing<T> { pub next: Box<Growing<Option<T>>> }
        pub type Alias<T> = Slot<T>;
        pub type Cycle = Option<Box<Cycle>>;
        pub struct Nested { pub value: Alias<Alias<Leaf>>, pub array: [Leaf; 2] }
        "#,
    );
    let graph = repo.graph();
    let session = graph.concrete_session();
    let scope = "oasis7_agent_api::model";
    let root = session.resolve(scope, &syn::parse_quote!(Root)).unwrap();
    let closure = session.closure(&root).unwrap();
    assert_eq!(closure.len(), 4);
    assert_eq!(
        closure
            .keys()
            .filter(|ty| {
                matches!(ty, concrete_identity::ConcreteType::Definition(id, _) if id.name == "Slot")
            })
            .count(),
        2
    );
    let recursive = session
        .resolve(scope, &syn::parse_quote!(Recursive))
        .unwrap();
    assert!(
        session
            .closure(&recursive)
            .unwrap_err()
            .contains("recursive concrete closure")
    );
    let nested = session.resolve(scope, &syn::parse_quote!(Nested)).unwrap();
    let nested_closure = session.closure(&nested).unwrap();
    assert_eq!(nested_closure.len(), 4);
    let growing = session
        .resolve(scope, &syn::parse_quote!(Growing<u64>))
        .unwrap();
    assert!(
        session
            .closure(&growing)
            .unwrap_err()
            .contains("recursive concrete closure")
    );
    assert!(
        session
            .resolve(scope, &syn::parse_quote!(Cycle))
            .unwrap_err()
            .contains("recursive concrete definition")
    );
}

#[test]
fn concrete_builtin_paths_share_existing_normalization() {
    let repo = Repository::new();
    repo.write(
        "crates/oasis7_agent_api/src/model.rs",
        r#"
        use std::collections::BTreeMap as Map;
        pub struct BTreeMap;
        "#,
    );
    let graph = repo.graph();
    let session = graph.concrete_session();
    let scope = "oasis7_agent_api::model";
    let resolve = |ty: Type| session.resolve(scope, &ty).unwrap();
    let canonical = resolve(syn::parse_quote!(alloc::collections::BTreeMap<String, u64>));
    assert_eq!(canonical, resolve(syn::parse_quote!(Map<String, u64>)));
    assert_eq!(
        canonical,
        resolve(syn::parse_quote!(std::collections::BTreeMap<String, u64>))
    );
    assert_ne!(canonical, resolve(syn::parse_quote!(BTreeMap)));
    let source = Path::new("crates/oasis7_agent_api/src/model.rs");
    graph.verify_predicate(source, "Map::is_empty").unwrap();
    assert!(
        graph
            .verify_predicate(source, "BTreeMap::is_empty")
            .is_err()
    );
}
