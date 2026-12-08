use super::*;
fn fingerprint(repo: &Repository) -> Result<String, String> {
    let graph = repo.graph();
    let file = Path::new("crates/oasis7_agent_api/src/model.rs");
    let ids = ["ModuleRegistry", "ModuleAdmissionFreeze"]
        .into_iter()
        .map(|name| graph.pin_key_constructor(file, name))
        .collect::<Result<BTreeSet<_>, _>>()?;
    graph.audit_closed_effects(ids)?;
    Ok(graph.digest().to_string())
}
#[test]
fn original_key_impl_body_changes_and_format_shadow_are_not_silent() {
    let repo = Repository::new();
    let path = "crates/oasis7_agent_api/src/model.rs";
    let source = "pub struct Observation; pub struct ModuleRegistry; impl ModuleRegistry {pub fn record_key(id:&str,v:&str)->String {format!(\"{id}@{v}\")}} pub struct ModuleAdmissionFreeze; impl ModuleAdmissionFreeze {pub fn key(id:&str)->String {id.to_string()}}";
    repo.write(path, source);
    let original = fingerprint(&repo).unwrap();
    repo.write(path, &source.replace("{id}@{v}", "{id}/{v}"));
    assert_ne!(fingerprint(&repo).unwrap(), original);
    repo.write(
        path,
        &format!("macro_rules! format {{($($t:tt)*)=>{{String::new()}}}} {source}"),
    );
    assert!(fingerprint(&repo).is_err());
}

#[test]
fn key_body_unchanged_but_json_namespace_redirect_changes_binding() {
    let repo = Repository::new();
    let path = "crates/oasis7_agent_api/src/model.rs";
    // Standalone lexical fixture: only the imported producer identity changes.
    let source = r#"pub struct Observation; pub struct ModuleRegistry; impl ModuleRegistry {pub fn record_key(id:&str,v:&str)->String {format!("{id}@{v}")}}
    mod original_json {pub fn to_string<T>(_:&T)->String {String::new()}}
    mod alternate_json {pub fn to_string<T>(_:&T)->String {String::new()}}
    use original_json as serde_json;
    pub struct ModuleAdmissionFreeze; impl ModuleAdmissionFreeze {pub fn key(id:&str)->String {serde_json::to_string(&(id,id,id))}}"#;
    repo.write(path, source);
    let original = fingerprint(&repo).unwrap();
    repo.write(
        path,
        &source.replace(
            "use original_json as serde_json",
            "use alternate_json as serde_json",
        ),
    );
    assert_ne!(fingerprint(&repo).unwrap(), original);
}
