use super::*;
fn qualify(repo: &Repository) -> Result<(), String> {
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");
    let source = std::fs::read_to_string(repo.0.join(file)).unwrap();
    let parsed = syn::parse_file(&source).unwrap();
    let attrs = parsed
        .items
        .iter()
        .find_map(|item| match item {
            Item::Struct(st) if st.ident == "Observation" => Some(&st.attrs),
            _ => None,
        })
        .unwrap();
    let graph = repo.graph();
    let id = graph.qualify_bounded_debug(file, "Observation", attrs)?;
    graph.audit_implementations(&BTreeSet::from([id]))
}
#[test]
fn bounded_debug_real_graph_rejects_manual_alias_and_derive_shadow() {
    let repo = Repository::new();
    let path = "crates/oasis7_agent_api/src/model.rs";
    repo.write(
        path,
        "#[derive(Debug)] pub struct Observation {pub text:String}",
    );
    qualify(&repo).unwrap();
    for source in [
        "pub struct Observation {pub text:String} impl std::fmt::Debug for Observation {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {f.write_str(\"manual\")}}",
        "#[derive(Clone)] pub struct Observation {pub text:String}",
        "macro_rules! Debug {($($t:tt)*)=>{}} #[derive(Debug)] pub struct Observation {pub text:String}",
    ] {
        repo.write(path, source);
        assert!(qualify(&repo).is_err());
    }
    for trait_name in ["std::fmt::Debug", "AliasDebug"] {
        let imports = if trait_name == "AliasDebug" {
            "use std::fmt::Debug as AliasDebug;"
        } else {
            ""
        };
        repo.write(path,&format!("{imports} #[derive(Debug)] pub struct Observation {{pub text:String}} impl {trait_name} for Observation {{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {{f.write_str(\"manual\")}}}}"));
        assert!(
            qualify(&repo)
                .unwrap_err()
                .contains("manual implementation")
        );
    }
}
