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
            "1.0.229",
            "4148590afebada386688f18773da617792bf2ef03ffc1e4cbd2b1d45b023e0ba",
        )
        && pinned(
            &lock,
            "serde_core",
            "1.0.229",
            "67dca2c9c51e58a4791a4b1ed58308b39c64224d349a935ab5039aa360942a48",
        )
        && pinned(
            &lock,
            "serde_json",
            "1.0.154",
            "e7e9cc8b1b85264074fbcc02a88680c4096b1e47df8f739dceb03bf482f04bd6",
        );
    println!("cargo:rustc-env=O7_SCOPE_CBOR_QUALIFIED={qualified}");
}
