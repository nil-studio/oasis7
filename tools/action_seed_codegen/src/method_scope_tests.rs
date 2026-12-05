//! Actual model-loading tests for method import visibility and external roles.
use super::effect_tests::Repository;
use super::*;

const ENVELOPE: &str = "crates/oasis7_agent_api/src/world_action/action_serialize.rs";
const TRAIT: &str = "mod candidate { pub trait Original:serde::Serialize+Sized { fn serialize<S:serde::Serializer>(self,s:S)->Result<S::Ok,S::Error> { serde::Serialize::serialize(&self,s) } } impl<T:serde::Serialize> Original for T {} }";

fn rejects(repo: &Repository, label: &str) {
    let error = match closed_model(&repo.0) {
        Err(error) => error,
        Ok(_) => panic!("accepted competing import: {label}"),
    };
    assert!(
        error.contains("unreviewed local custom method trait"),
        "{label}: {error}"
    );
}

#[test]
fn restricted_and_same_scope_anonymous_trait_imports_reach_the_real_requester() {
    let repo = Repository::new();
    let file = repo.0.join(ENVELOPE);
    let original = std::fs::read_to_string(&file).unwrap();
    for visibility in [
        "pub(crate)",
        "pub(super)",
        "pub(in crate::world_action::action)",
    ] {
        let added = format!(
            "{TRAIT} mod relay {{ {visibility} use super::candidate::Original as _; }} use relay::*;"
        );
        std::fs::write(&file, format!("{original}\n{added}\n")).unwrap();
        rejects(&repo, visibility);
    }
}

#[test]
fn same_scope_anonymous_trait_imports_reach_the_real_requester() {
    let repo = Repository::new();
    let file = repo.0.join(ENVELOPE);
    let original = std::fs::read_to_string(&file).unwrap();
    for visibility in ["", "pub(self)", "pub(in crate::world_action::action)"] {
        let added = format!("{TRAIT} {visibility} use candidate::Original as _;");
        std::fs::write(&file, format!("{original}\n{added}\n")).unwrap();
        rejects(&repo, visibility);
    }
}

#[test]
fn inaccessible_imports_are_ignored_but_unproved_external_names_are_rejected() {
    let repo = Repository::new();
    let baseline = closed_model(&repo.0).unwrap().0.graph.digest();
    let file = repo.0.join(ENVELOPE);
    let original = std::fs::read_to_string(&file).unwrap();
    for visibility in [
        "",
        "pub(self)",
        "pub(in crate::world_action::action::action_serialize::relay)",
    ] {
        let added = format!(
            "{TRAIT} mod relay {{ {visibility} use super::candidate::Original as _; }} use relay::*;"
        );
        std::fs::write(&file, format!("{original}\n{added}\n")).unwrap();
        assert_eq!(
            closed_model(&repo.0).unwrap().0.graph.digest(),
            baseline,
            "{visibility}"
        );
    }
}

#[test]
fn unproved_external_names_are_rejected_and_crate_root_module_is_ignored() {
    let repo = Repository::new();
    let baseline = closed_model(&repo.0).unwrap().0.graph.digest();
    let file = repo.0.join(ENVELOPE);
    let original = std::fs::read_to_string(&file).unwrap();
    for import in [
        "use blake3::Hasher;",
        "use unicode_normalization::UnicodeNormalization;",
        "use std::io::Write;",
    ] {
        std::fs::write(&file, format!("{original}\n{import}\n")).unwrap();
        let error = match closed_model(&repo.0) {
            Err(error) => error,
            Ok(_) => panic!("unproved external role accepted: {import}"),
        };
        assert!(
            error.contains("unreviewed named custom method import"),
            "{error}"
        );
    }
    std::fs::write(&file, format!("{original}\nuse blake3;\n")).unwrap();
    assert_eq!(
        closed_model(&repo.0).unwrap().0.graph.digest(),
        baseline,
        "crate root is a module, not a trait import"
    );
}
