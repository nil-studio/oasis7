//! Private scope parsing consumes these exact stock source contracts.
fn pinned(lock: &str, name: &str, version: &str, checksum: &str) -> bool {
    let name = format!("name = {name:?}");
    let version = format!("version = {version:?}");
    let checksum = format!("checksum = {checksum:?}");
    let mut entries = lock
        .split("[[package]]")
        .filter(|s| s.lines().any(|l| l == name));
    let Some(entry) = entries.next() else {
        return false;
    };
    entries.next().is_none()
        && entry.lines().any(|l| l == version)
        && entry
            .lines()
            .any(|l| l == "source = \"registry+https://github.com/rust-lang/crates.io-index\"")
        && entry.lines().any(|l| l == checksum)
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let lock = std::fs::read_to_string("../../Cargo.lock").expect("scope parser lock");
    let manifest = std::fs::read_to_string("Cargo.toml").expect("scope parser dependencies");
    let routes = [
        (
            "serde",
            "serde = { version = \"1\", features = [\"derive\"] }",
        ),
        ("serde_json", "serde_json = \"1\""),
        (
            "serde_cbor",
            "serde_cbor = { package = \"serde_cbor_2\", version = \"0.13\" }",
        ),
    ];
    let route = routes.iter().all(|(name, expected)| {
        let mut lines = manifest.lines().filter(|l| {
            l.trim_start().starts_with(name)
                && l.trim_start()[name.len()..].starts_with([' ', '.', '='])
        });
        lines.next() == Some(*expected) && lines.next().is_none()
    });
    let qualified = route
        && pinned(
            &lock,
            "serde_cbor_2",
            "0.13.0",
            "34aec2709de9078e077090abd848e967abab63c9fb3fdb5d4799ad359d8d482c",
        )
        && pinned(
            &lock,
            "serde",
            "1.0.230",
            "8437a8b4601ee770ce0c773480d21c760ee62f8fd64acfa662c4ab70a984f7a9",
        )
        && pinned(
            &lock,
            "serde_core",
            "1.0.230",
            "10d1b8f4d9b0d838d1d99669695e4f1624eee663c864b8082bf19e9ee97d9d28",
        )
        && pinned(
            &lock,
            "serde_json",
            "1.0.157",
            "debc07d7854b58dfc9e9b75c1ed833dbc8fa7e5a1458fc0c7e33d217567eb9cc",
        );
    println!("cargo:rustc-env=O7_SCOPE_CBOR_QUALIFIED={qualified}");
}
