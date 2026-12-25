use std::process::Command;
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let lock =
        std::fs::read_to_string("../../Cargo.lock").expect("workspace allocation contract lock");
    let entries: Vec<_> = lock
        .split("[[package]]")
        .filter(|s| s.lines().any(|l| l == "name = \"serde_json\""))
        .collect();
    let json = entries.len() == 1
        && entries[0].lines().any(|l| l == "version = \"1.0.157\"")
        && entries[0].lines().any(|l| {
            l == "checksum = \"debc07d7854b58dfc9e9b75c1ed833dbc8fa7e5a1458fc0c7e33d217567eb9cc\""
        });
    println!("cargo:rustc-env=O7_ACTION_READER_JSON_QUALIFIED={json}");
    let rustc = std::env::var_os("RUSTC").expect("Cargo supplies RUSTC");
    let output = Command::new(rustc)
        .arg("-vV")
        .output()
        .expect("rustc version");
    assert!(output.status.success());
    let version = String::from_utf8(output.stdout).expect("rustc version UTF-8");
    let release = version
        .lines()
        .find_map(|s| s.strip_prefix("release: "))
        .expect("rustc release");
    println!("cargo:rustc-env=O7_ACTION_READER_RUSTC={release}");
    let commit = version
        .lines()
        .find_map(|s| s.strip_prefix("commit-hash: "))
        .expect("rustc source commit");
    println!("cargo:rustc-env=O7_ACTION_READER_RUSTC_COMMIT={commit}");
}
