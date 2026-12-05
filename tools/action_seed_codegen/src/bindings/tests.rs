use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

struct Repository(PathBuf);
impl Repository {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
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
