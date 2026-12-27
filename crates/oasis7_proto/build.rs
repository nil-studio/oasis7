//! Shared host-side qualification for the bounded readers. Keep this in a
//! reviewed build script so the CI inventory pins both entry points and logic.
//! Actual feature-unified type layout remains a target-side check.
use toml::{Table, Value};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const NATIVE: &str = r#"cfg(not(target_arch = "wasm32"))"#;

struct Pin {
    name: &'static str,
    version: &'static str,
    checksum: &'static str,
}

const JSON: Pin = Pin {
    name: "serde_json",
    version: "1.0.157",
    checksum: "debc07d7854b58dfc9e9b75c1ed833dbc8fa7e5a1458fc0c7e33d217567eb9cc",
};
const SERDE: Pin = Pin {
    name: "serde",
    version: "1.0.230",
    checksum: "8437a8b4601ee770ce0c773480d21c760ee62f8fd64acfa662c4ab70a984f7a9",
};
const CORE: Pin = Pin {
    name: "serde_core",
    version: "1.0.230",
    checksum: "10d1b8f4d9b0d838d1d99669695e4f1624eee663c864b8082bf19e9ee97d9d28",
};
const CBOR: Pin = Pin {
    name: "serde_cbor_2",
    version: "0.13.0",
    checksum: "34aec2709de9078e077090abd848e967abab63c9fb3fdb5d4799ad359d8d482c",
};

fn unique<'a>(lock: &'a Table, name: &str) -> Option<&'a Value> {
    let mut matches = lock
        .get("package")?
        .as_array()?
        .iter()
        .filter(|p| p.get("name").and_then(Value::as_str) == Some(name));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

// Require a direct, unambiguous edge. Finding this package elsewhere in
// the lock file does not establish that this consumer actually uses it.
fn pinned(lock: &Table, consumer: &str, pin: &Pin) -> bool {
    let Some(package) = unique(lock, pin.name) else {
        return false;
    };
    let deps = unique(lock, consumer)
        .and_then(|p| p.get("dependencies"))
        .and_then(Value::as_array);
    deps.is_some_and(|edges| edges.iter().any(|edge| edge.as_str() == Some(pin.name)))
        && package.get("version").and_then(Value::as_str) == Some(pin.version)
        && package.get("source").and_then(Value::as_str) == Some(REGISTRY)
        && package.get("checksum").and_then(Value::as_str) == Some(pin.checksum)
}

// Resolve exactly one normal dependency, including workspace inheritance.
// A second target-specific declaration could change the route or features.
fn route<'a>(
    member: &'a Table,
    workspace: &'a Table,
    alias: &str,
    native: bool,
) -> Option<&'a Value> {
    let targets = member
        .get("target")
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
        .map(|(cfg, section)| Some((Some(cfg.as_str()), section.as_table()?)));
    let mut found = None;
    for section in std::iter::once(Some((None, member))).chain(targets) {
        let (cfg, table) = section?;
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(dep) = table.get(kind).and_then(|deps| deps.get(alias)) {
                if kind != "dependencies" || cfg != native.then_some(NATIVE) || found.is_some() {
                    return None;
                }
                found = Some(dep);
            }
        }
    }
    let local = found?;
    if let Some(features) = member.get("features") {
        for feature in features.as_table()?.values() {
            for enabled in feature.as_array()? {
                if let Some((name, _)) = enabled.as_str()?.split_once('/')
                    && name.trim_end_matches('?') == alias
                {
                    return None;
                }
            }
        }
    }
    if local.get("workspace").and_then(Value::as_bool) == Some(true) {
        if local.as_table()?.len() != 1 {
            return None;
        }
        return workspace.get("workspace")?.get("dependencies")?.get(alias);
    }
    Some(local)
}

// Accept equivalent TOML syntax, but not path, git, registry or feature overrides.
fn stock(dep: Option<&Value>, req: &str, rename: Option<&str>, derive: bool) -> bool {
    let Some(dep) = dep else { return false };
    if let Some(version) = dep.as_str() {
        return version == req && rename.is_none() && !derive;
    }
    let Some(spec) = dep.as_table() else {
        return false;
    };
    spec.len() == 1 + usize::from(rename.is_some()) + usize::from(derive)
        && spec.get("version").and_then(Value::as_str) == Some(req)
        && rename.is_none_or(|name| spec.get("package").and_then(Value::as_str) == Some(name))
        && (!derive
            || spec
                .get("features")
                .and_then(Value::as_array)
                .is_some_and(|features| {
                    features.len() == 1 && features[0].as_str() == Some("derive")
                }))
}

pub fn qualifies(owner: &str, member: &Table, workspace: &Table, lock: &Table) -> bool {
    let (native, json_req) = match owner {
        "oasis7_proto" => (false, "1"),
        "oasis7_world_state_control" => (false, "=1.0.157"),
        "oasis7_world_state_effects" => (true, "=1.0.157"),
        "oasis7_runtime" => (true, "1"),
        _ => return false,
    };
    let manifest = member.get("package");
    let Some(name) = manifest.and_then(|p| p.get("name")).and_then(Value::as_str) else {
        return false;
    };
    let Some(package) = unique(lock, owner) else {
        return false;
    };
    let Some(version) = manifest
        .and_then(|p| p.get("version"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    if name != owner
        || version.is_empty()
        || package.get("source").is_some()
        || package.get("version").and_then(Value::as_str) != Some(version)
        || !stock(
            route(member, workspace, "serde_json", native),
            json_req,
            None,
            false,
        )
        || !pinned(lock, owner, &JSON)
    {
        return false;
    }

    owner != "oasis7_runtime"
        || (stock(route(member, workspace, "serde", false), "1", None, true)
            && stock(
                route(member, workspace, "serde_cbor", true),
                "0.13",
                Some(CBOR.name),
                false,
            )
            && pinned(lock, owner, &CBOR)
            && pinned(lock, owner, &SERDE)
            && pinned(lock, CBOR.name, &SERDE)
            && pinned(lock, SERDE.name, &CORE)
            && pinned(lock, JSON.name, &CORE))
}

#[cfg(not(test))]
pub fn main() {
    use std::{env, fs, path::PathBuf, process::Command};
    fn read(path: PathBuf) -> Table {
        println!("cargo:rerun-if-changed={}", path.display());
        fs::read_to_string(path)
            .expect("reader input")
            .parse()
            .expect("reader TOML")
    }
    println!("cargo:rerun-if-changed=build.rs");
    let owner = env::var("CARGO_PKG_NAME").expect("reader package");
    let (lock, member) = match option_env!("OASIS7_BAZEL_BUILD_SCRIPT") {
        None => {
            if owner != "oasis7_proto" {
                println!("cargo:rerun-if-changed=../oasis7_proto/build.rs");
            }
            (
                PathBuf::from("../../Cargo.lock"),
                PathBuf::from("Cargo.toml"),
            )
        }
        Some("1") => (
            PathBuf::from(env::var_os("OASIS7_BAZEL_CARGO_LOCK").expect("declared Cargo.lock")),
            PathBuf::from(
                env::var_os("OASIS7_BAZEL_CARGO_TOML").expect("declared member manifest"),
            ),
        ),
        Some(_) => panic!("unsupported reader build adapter"),
    };
    let root = read(lock.with_file_name("Cargo.toml"));
    let qualified = qualifies(&owner, &read(member), &root, &read(lock));
    let prefix = match owner.as_str() {
        "oasis7_proto" => "O7_PROTO_FRAME",
        "oasis7_world_state_control" | "oasis7_world_state_effects" => "O7_ACTION_READER",
        "oasis7_runtime" => {
            println!("cargo:rustc-env=O7_SCOPE_CBOR_QUALIFIED={qualified}");
            return;
        }
        _ => panic!("unsupported reader package"),
    };
    println!("cargo:rustc-env={prefix}_JSON_QUALIFIED={qualified}");
    println!("cargo:rerun-if-env-changed=RUSTC");
    let output = Command::new(env::var_os("RUSTC").expect("RUSTC"))
        .arg("-vV")
        .output()
        .expect("rustc version");
    assert!(output.status.success());
    let version = String::from_utf8(output.stdout).expect("rustc version UTF-8");
    for (field, key) in [("release: ", "RUSTC"), ("commit-hash: ", "RUSTC_COMMIT")] {
        let value = version
            .lines()
            .find_map(|s| s.strip_prefix(field))
            .expect("missing rustc identity");
        println!("cargo:rustc-env={prefix}_{key}={value}");
    }
}
