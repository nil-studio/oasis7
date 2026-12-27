//! Preserve build inputs in the executable rather than consulting a new checkout at recovery.
use std::{collections::BTreeMap, env, fmt::Write, fs, path::PathBuf, process::Command};

// The pinned rules_rust launcher prepends this exact pair. Preserve the
// sysroot within the toolchain and every caller flag, including their order.
// A different launcher convention needs explicit review, not a path scrub.
fn bazel_flags(flags: &str) -> String {
    let mut parts = flags.splitn(3, '\x1f');
    let sysroot = parts
        .next()
        .and_then(|s| s.strip_prefix("--sysroot="))
        .expect("Bazel sysroot");
    let root = parts
        .next()
        .and_then(|s| s.strip_prefix("--remap-path-prefix="))
        .and_then(|s| s.strip_suffix("=."))
        .expect("Bazel execroot remap");
    let relative = sysroot
        .strip_prefix(root)
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| !s.is_empty() && !s.starts_with('/'))
        .expect("Bazel sysroot under execroot");
    assert!(root.starts_with('/'), "expected absolute Bazel execroot");
    let mut result =
        format!("--sysroot=${{execroot}}/{relative}\x1f--remap-path-prefix=${{execroot}}=.");
    if let Some(tail) = parts.next() {
        result.push('\x1f');
        result.push_str(tail);
    }
    result
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let mut values = BTreeMap::new();
    for key in [
        "TARGET",
        "CARGO_CFG_TARGET_OS",
        "CARGO_CFG_TARGET_ARCH",
        "CARGO_CFG_TARGET_FAMILY",
        "CARGO_CFG_TARGET_FEATURE",
        "PROFILE",
        "DEBUG",
        "OPT_LEVEL",
    ] {
        let value = env::var(key).expect(key);
        assert!(!value.contains(['\r', '\n']), "multiline {key}");
        assert!(
            !value.is_empty() || key == "CARGO_CFG_TARGET_FEATURE",
            "missing {key}"
        );
        values.insert(key.to_string(), value);
    }
    for key in [
        "RUSTC",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTC_WRAPPER",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    for (key, value) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"CARGO_FEATURE_")
            || key == "RUSTC_WORKSPACE_WRAPPER"
            || key == "RUSTC_WRAPPER"
        {
            values.insert(
                key.into_string().expect("build key UTF-8"),
                value.into_string().expect("build value UTF-8"),
            );
        }
    }

    // Bazel selects its adapter when compiling this script. Cargo never
    // accepts an ambient runtime variable as an alternative lockfile.
    let flags = env::var("CARGO_ENCODED_RUSTFLAGS").expect("effective Rust flags");
    let (builder, lock, flags) = match option_env!("OASIS7_BAZEL_BUILD_SCRIPT") {
        None => {
            let lock =
                PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"))
                    .join("../../Cargo.lock");
            ("cargo", lock, flags)
        }
        Some("1") => {
            let lock =
                PathBuf::from(env::var_os("OASIS7_BAZEL_CARGO_LOCK").expect("declared Cargo.lock"));
            let extra = env::var("OASIS7_BAZEL_TARGET_FLAGS").expect("declared target flags");
            assert!(!extra.trim().is_empty(), "missing Bazel target flags");
            values.insert("OASIS7_BAZEL_TARGET_FLAGS".into(), extra);
            ("bazel", lock, bazel_flags(&flags))
        }
        Some(_) => panic!("unsupported native build adapter"),
    };
    values.insert("BUILDER".into(), builder.into());
    values.insert("CARGO_ENCODED_RUSTFLAGS".into(), flags);

    // Lengths count UTF-8 bytes. Newlines and '=' inside values cannot
    // forge additional entries. Older descriptors keep their original bytes.
    let mut metadata = String::from("oasis7.native-build.v2\n");
    for (key, value) in &values {
        writeln!(metadata, "{}:{key}{}:{value}", key.len(), value.len()).unwrap();
    }
    fs::write(out.join("native-build-metadata.txt"), metadata).expect("write build metadata");
    let compiler = Command::new(env::var_os("RUSTC").expect("RUSTC"))
        .args(["--version", "--verbose"])
        .output()
        .expect("compiler version");
    assert!(
        compiler.status.success() && !compiler.stdout.is_empty(),
        "compiler version failed"
    );
    fs::write(out.join("native-toolchain.txt"), compiler.stdout).expect("write compiler metadata");
    println!("cargo:rerun-if-changed={}", lock.display());
    let copied = fs::copy(lock, out.join("native-Cargo.lock")).expect("preserve Cargo.lock");
    assert!(copied > 0, "empty Cargo.lock");
    for key in ["TARGET", "CARGO_CFG_TARGET_OS", "CARGO_CFG_TARGET_ARCH"] {
        println!("cargo:rustc-env=NATIVE_BUILD_{key}={}", values[key]);
    }
}
