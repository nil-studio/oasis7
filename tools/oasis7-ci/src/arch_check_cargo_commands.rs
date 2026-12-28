//! Cargo command builders, host target configuration detection, canonical build dedup keys,
//! and parallel `cargo tree` prefetch helpers for `arch_check.rs` (`R1` domain-neutral).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::arch_check::MetaPackage;
use crate::arch_check_helpers::run_vec_cmd;

pub(crate) fn build_cargo_tree_command(
    pkg_name: &str,
    target: &str,
    def_feats: bool,
    pfeats: &[String],
    kinds: &[String],
    pmode: &str,
) -> Vec<String> {
    let mut cmd = vec![
        "cargo".to_string(),
        "tree".to_string(),
        "--offline".to_string(),
        "--locked".to_string(),
        "--package".to_string(),
        pkg_name.to_string(),
        "--target".to_string(),
        target.to_string(),
    ];
    if !def_feats {
        cmd.push("--no-default-features".to_string());
    }
    if !pfeats.is_empty() {
        cmd.push("--features".to_string());
        cmd.push(pfeats.join(","));
    }
    let mut edge_kinds = kinds.to_vec();
    if pmode == "test" && !edge_kinds.iter().any(|k| k == "dev") {
        edge_kinds.push("dev".to_string());
    }
    cmd.extend([
        "--edges".to_string(),
        edge_kinds.join(","),
        "--prefix".to_string(),
        "depth".to_string(),
        "--format".to_string(),
        "{p}|{f}".to_string(),
        "--charset".to_string(),
        "ascii".to_string(),
    ]);
    cmd
}

pub(crate) fn cargo_has_configured_build_target(repo_root: &Path) -> bool {
    if std::env::var_os("CARGO_BUILD_TARGET").is_some_and(|val| !val.is_empty()) {
        return true;
    }
    let mut candidates = Vec::new();
    let mut cur = Some(repo_root);
    while let Some(dir) = cur {
        candidates.push(dir.join(".cargo").join("config.toml"));
        candidates.push(dir.join(".cargo").join("config"));
        cur = dir.parent();
    }
    if let Some(cargo_home) = std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        let ch = std::path::PathBuf::from(cargo_home);
        candidates.push(ch.join("config.toml"));
        candidates.push(ch.join("config"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let ch = std::path::PathBuf::from(home).join(".cargo");
        candidates.push(ch.join("config.toml"));
        candidates.push(ch.join("config"));
    }
    for cfg_path in candidates {
        if !cfg_path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&cfg_path) else {
            return true; // fail-closed: unreadable config may set build.target
        };
        let Ok(parsed) = crate::toml_lite::parse_toml(&raw) else {
            return true; // fail-closed: unparseable config may set build.target
        };
        if parsed
            .get("build")
            .and_then(crate::toml_lite::TomlValue::as_table)
            .and_then(|tbl| tbl.get("target"))
            .is_some()
        {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_cargo_check_command(
    pkg_name: &str,
    target: &str,
    host: &str,
    def_feats: bool,
    pfeats: &[String],
    pmode: &str,
    has_lib_target: bool,
    has_bin_target: bool,
    cargo_build_target_set: bool,
) -> Vec<String> {
    let mut cmd = vec![
        "cargo".to_string(),
        "check".to_string(),
        "--offline".to_string(),
        "--locked".to_string(),
        "--package".to_string(),
        pkg_name.to_string(),
    ];
    // Omit redundant `--target <host>` when building for the host triple without an explicit
    // `CARGO_BUILD_TARGET` override so Cargo reuses the warm `target/debug/deps` cache instead
    // of recompiling all workspace and third-party dependencies into `target/<host>/debug/deps`.
    // Cross-target profiles (e.g. `wasm32-unknown-unknown`) always retain explicit `--target`.
    if target != host || cargo_build_target_set {
        cmd.push("--target".to_string());
        cmd.push(target.to_string());
    }
    if !def_feats {
        cmd.push("--no-default-features".to_string());
    }
    if !pfeats.is_empty() {
        cmd.push("--features".to_string());
        cmd.push(pfeats.join(","));
    }
    if pmode == "test" {
        cmd.push("--tests".to_string());
    } else if has_lib_target || !has_bin_target {
        cmd.push("--lib".to_string());
    } else {
        cmd.push("--bins".to_string());
    }
    cmd
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn canonical_build_dedup_key(
    pkg: &MetaPackage,
    target: &str,
    host: &str,
    def_feats: bool,
    pfeats: &[String],
    pmode: &str,
    cargo_build_target_set: bool,
) -> Vec<String> {
    let (eff_def, eff_feats): (bool, &[String]) = if !def_feats && !pkg.features.contains("default")
    {
        (true, pfeats)
    } else if !def_feats
        && !pkg.default_feature_deps.is_empty()
        && pfeats.iter().cloned().collect::<BTreeSet<_>>() == pkg.default_feature_deps
    {
        (true, &[])
    } else {
        (def_feats, pfeats)
    };
    build_cargo_check_command(
        &pkg.name,
        target,
        host,
        eff_def,
        eff_feats,
        pmode,
        pkg.has_lib_target,
        pkg.has_bin_target,
        cargo_build_target_set,
    )
}

pub(crate) fn prefetch_cargo_tree_commands(
    root: &Path,
    unique_cmds: BTreeSet<Vec<String>>,
) -> BTreeMap<Vec<String>, Result<String, String>> {
    let cmds: Vec<Vec<String>> = unique_cmds.into_iter().collect();
    if cmds.is_empty() {
        return BTreeMap::new();
    }
    let worker_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
        .min(cmds.len());
    if worker_count <= 1 {
        return cmds
            .into_iter()
            .map(|cmd| {
                let res = run_vec_cmd(root, &cmd);
                (cmd, res)
            })
            .collect();
    }
    let next_idx = AtomicUsize::new(0);
    let mut outputs: Vec<(Vec<String>, Result<String, String>)> = Vec::with_capacity(cmds.len());
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            handles.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= cmds.len() {
                        break;
                    }
                    let cmd = &cmds[idx];
                    let res = run_vec_cmd(root, cmd);
                    local.push((cmd.clone(), res));
                }
                local
            }));
        }
        for handle in handles {
            if let Ok(local) = handle.join() {
                outputs.extend(local);
            }
        }
    });
    outputs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::{
        MetaPackage, build_cargo_check_command, build_cargo_tree_command, canonical_build_dedup_key,
    };

    #[test]
    fn canonical_dedup_key_matches_default_equivalent_features() {
        let host = "x86_64-unknown-linux-gnu";
        let pkg = MetaPackage {
            id: "path+file:///tmp/pkg_a#0.1.0".into(),
            name: "pkg_a".into(),
            version: "0.1.0".into(),
            source: None,
            manifest_path: "/tmp/pkg_a/Cargo.toml".into(),
            features: ["default", "feat_a", "feat_b"]
                .into_iter()
                .map(Into::into)
                .collect(),
            default_feature_deps: ["feat_a"].into_iter().map(Into::into).collect(),
            has_lib_target: true,
            has_bin_target: false,
            is_proc_macro: false,
            dependencies: Vec::new(),
            resolved_deps: Vec::new(),
        };
        let def = canonical_build_dedup_key(&pkg, host, host, true, &[], "production", false);
        let eq = canonical_build_dedup_key(
            &pkg,
            host,
            host,
            false,
            &["feat_a".into()],
            "production",
            false,
        );
        let lw = canonical_build_dedup_key(&pkg, host, host, false, &[], "production", false);
        let ot = canonical_build_dedup_key(
            &pkg,
            host,
            host,
            false,
            &["feat_b".into()],
            "production",
            false,
        );
        assert_eq!(def, eq);
        assert_ne!(def, lw);
        assert_ne!(def, ot);
    }

    #[test]
    fn cargo_check_omits_redundant_host_target_unless_override_set() {
        let host = "x86_64-unknown-linux-gnu";
        let feats = vec!["feat_a".to_string()];
        let host_cmd = build_cargo_check_command(
            "pkg_a",
            host,
            host,
            false,
            &feats,
            "production",
            true,
            false,
            false,
        );
        assert!(
            !host_cmd.iter().any(|a| a == "--target"),
            "host check should omit --target to reuse warm target/debug/deps: {host_cmd:?}"
        );
        assert_eq!(
            host_cmd,
            vec![
                "cargo",
                "check",
                "--offline",
                "--locked",
                "--package",
                "pkg_a",
                "--no-default-features",
                "--features",
                "feat_a",
                "--lib",
            ]
        );

        let override_cmd =
            build_cargo_check_command("pkg_a", host, host, true, &[], "test", true, false, true);
        assert!(
            override_cmd.windows(2).any(|w| w == ["--target", host]),
            "CARGO_BUILD_TARGET override must keep explicit --target: {override_cmd:?}"
        );
        assert_eq!(override_cmd.last().map(String::as_str), Some("--tests"));

        let wasm_cmd = build_cargo_check_command(
            "pkg_a",
            "wasm32-unknown-unknown",
            host,
            true,
            &[],
            "production",
            false,
            true,
            false,
        );
        assert!(
            wasm_cmd
                .windows(2)
                .any(|w| w == ["--target", "wasm32-unknown-unknown"]),
            "cross-target check must keep explicit --target: {wasm_cmd:?}"
        );
        assert_eq!(wasm_cmd.last().map(String::as_str), Some("--bins"));
    }

    #[test]
    fn cargo_tree_always_retains_explicit_target_and_dev_edges_for_test_mode() {
        let kinds = vec!["normal".to_string(), "build".to_string()];
        let cmd = build_cargo_tree_command(
            "pkg_a",
            "x86_64-unknown-linux-gnu",
            false,
            &[],
            &kinds,
            "test",
        );
        assert!(
            cmd.windows(2)
                .any(|w| w == ["--target", "x86_64-unknown-linux-gnu"])
        );
        assert!(cmd.windows(2).any(|w| w == ["--edges", "normal,build,dev"]));
    }

    #[test]
    fn configured_build_target_detects_workspace_cargo_config() {
        let tmp =
            std::env::temp_dir().join(format!("oasis7-ci-cargo-target-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join(".cargo")).expect("mkdir .cargo");
        std::fs::write(
            tmp.join(".cargo").join("config.toml"),
            "[build]\ntarget = \"aarch64-unknown-linux-gnu\"\n",
        )
        .expect("write config.toml");
        assert!(super::cargo_has_configured_build_target(&tmp));
        std::fs::write(
            tmp.join(".cargo").join("config.toml"),
            "[net]\noffline = true\n",
        )
        .expect("rewrite config.toml without build.target");
        assert!(!super::cargo_has_configured_build_target(&tmp));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
