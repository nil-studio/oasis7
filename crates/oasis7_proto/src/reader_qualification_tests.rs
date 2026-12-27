//! Exercise the exact host code, including non-Cargo formatting and negative
//! inputs that Cargo would normally rewrite before it invokes build.rs.
#[path = "../build.rs"]
mod qualification;

use qualification::qualifies;
use toml::{Table, Value};

const RUNTIME: &str = r#"
[package]
name = 'oasis7_runtime'
version = '0.1.0'
[dependencies.serde]
features = [
    'derive', # table form and comments do not change the route
]
version = '1'
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
serde_cbor = { version='0.13', package='serde_cbor_2' }
serde_json.version = '1'
"#;

fn lock_fixture() -> Table {
    r#"
[[package]]
name = "oasis7_proto"
version = "0.1.0"
dependencies = ["serde_json"]

[[package]]
name = "oasis7_runtime"
version = "0.1.0"
dependencies = ["serde", "serde_cbor_2", "serde_json"]

[[package]]
name = "serde"
version = "1.0.230"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "8437a8b4601ee770ce0c773480d21c760ee62f8fd64acfa662c4ab70a984f7a9"
dependencies = ["serde_core"]

[[package]]
name = "serde_cbor_2"
version = "0.13.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "34aec2709de9078e077090abd848e967abab63c9fb3fdb5d4799ad359d8d482c"
dependencies = ["serde"]

[[package]]
name = "serde_core"
version = "1.0.230"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "10d1b8f4d9b0d838d1d99669695e4f1624eee663c864b8082bf19e9ee97d9d28"

[[package]]
name = "serde_json"
version = "1.0.157"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "debc07d7854b58dfc9e9b75c1ed833dbc8fa7e5a1458fc0c7e33d217567eb9cc"
dependencies = ["serde", "serde_core"]

"#
    .parse()
    .unwrap()
}

fn package<'a>(lock: &'a mut Table, name: &str) -> &'a mut Value {
    lock.get_mut("package")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["name"].as_str() == Some(name))
        .unwrap()
}

fn runtime_qualifies(manifest: &str, lock: &Table) -> bool {
    qualifies(
        "oasis7_runtime",
        &manifest.parse().unwrap(),
        &Table::new(),
        lock,
    )
}

#[test]
fn equivalent_toml_qualifies_but_another_alias_source_feature_or_target_does_not() {
    let lock = lock_fixture();
    assert!(runtime_qualifies(RUNTIME, &lock));
    for candidate in [
        RUNTIME.replace("serde_cbor_2", "serde_cbor"),
        RUNTIME.replace("'derive'", "'derive', 'rc'"),
        RUNTIME.replace(
            "version='0.13'",
            "version='0.13', git='https://example.invalid'",
        ),
        RUNTIME.replace("serde_json.version", "other.version"),
        format!("{RUNTIME}\n[dev-dependencies]\nserde_json = '1'"),
        format!("{RUNTIME}\n[target.'cfg(unix)'.build-dependencies]\nserde = '1'"),
        format!("{RUNTIME}\n[features]\ntest = ['serde_json/raw_value']"),
        format!("{RUNTIME}\n[target.'cfg(unix)'.dependencies]\nserde_json = '1'"),
    ] {
        assert!(!runtime_qualifies(&candidate, &lock), "{candidate}");
    }
}

#[test]
fn a_matching_pin_elsewhere_does_not_qualify_another_consumer() {
    let mut lock: Table = lock_fixture();
    let original: Table = "package.name = 'oasis7_proto'\npackage.version = '0.1.0'\ndependencies.serde_json.workspace = true".parse().unwrap();
    let mut root: Table = "workspace.dependencies.serde_json = '1'".parse().unwrap();
    let eligible =
        |workspace: &Table, graph: &Table| qualifies("oasis7_proto", &original, workspace, graph);
    assert!(eligible(&root, &lock));
    package(&mut lock, "oasis7_runtime")["dependencies"]
        .as_array_mut()
        .unwrap()
        .retain(|dep| dep.as_str() != Some("serde_json"));
    assert!(!runtime_qualifies(RUNTIME, &lock));
    assert!(eligible(&root, &lock));
    root.get_mut("workspace").unwrap()["dependencies"]["serde_json"] = Value::String("2".into());
    assert!(!eligible(&root, &lock));
}

#[test]
fn lock_source_checksum_version_and_transitive_edges_are_required() {
    let mut lock: Table = lock_fixture();
    for (name, field) in [
        ("serde_json", "source"),
        ("serde", "checksum"),
        ("serde_core", "version"),
        ("serde_cbor_2", "dependencies"),
    ] {
        let saved = package(&mut lock, name)[field].clone();
        package(&mut lock, name)[field] = Value::String("unknown".into());
        assert!(!runtime_qualifies(RUNTIME, &lock), "{name}.{field}");
        package(&mut lock, name)[field] = saved;
    }
    let duplicate = package(&mut lock, "serde_json").clone();
    lock.get_mut("package")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(!runtime_qualifies(RUNTIME, &lock));
}
