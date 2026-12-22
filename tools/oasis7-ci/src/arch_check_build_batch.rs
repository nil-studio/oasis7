//! Same-package, same-feature production target-mode batching for `oasis7-ci check-graph` builds.
//!
//! Combines production `--lib` and `--bins` checks that share the exact same
//! `(package, target, default_features, features)` prefix into one `cargo check`
//! invocation without ever merging across packages, feature sets, or `--tests`
//! (preserving strict Cargo resolver v2 `[dev-dependencies]` and per-package
//! feature-isolation semantics). If a combined invocation fails, falls back
//! to running each individual command so per-profile `pass` vs `inspection_error`
//! attribution stays exact.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use crate::arch_check_helpers::{run_vec_cmd, str_slice_json};
use crate::json_lite::{JsonValue, jput, jput_str};

pub(crate) struct PendingBuildCheck {
    pub(crate) result_idx: usize,
    pub(crate) rule_key: String,
    pub(crate) pkg_id: String,
    pub(crate) pid: String,
    pub(crate) build_cmd: Vec<String>,
    pub(crate) scope: BTreeMap<String, JsonValue>,
    pub(crate) reason: String,
}

/// Only production targets (`--lib`, `--bins`) may be batched together.
/// `--tests` activates `[dev-dependencies]` and unifies their features into normal
/// `[dependencies]` under Cargo resolver v2, so it must never be merged with `--lib`/`--bins`.
fn split_production_target_flag(cmd: &[String]) -> Option<(&[String], &str)> {
    let last = cmd.last()?.as_str();
    if matches!(last, "--lib" | "--bins") {
        Some((&cmd[..cmd.len() - 1], last))
    } else {
        None
    }
}

fn target_flag_order(flag: &str) -> u8 {
    match flag {
        "--lib" => 0,
        "--bins" => 1,
        _ => 2,
    }
}

fn coverage_ref(item: &PendingBuildCheck) -> BTreeMap<String, JsonValue> {
    let mut cov = BTreeMap::new();
    jput(&mut cov, "rule", JsonValue::Str(item.rule_key.clone()));
    jput(&mut cov, "root", JsonValue::Str(item.pkg_id.clone()));
    jput(&mut cov, "profile", JsonValue::Str(item.pid.clone()));
    cov
}

fn run_group_individually<F>(
    items: &[PendingBuildCheck],
    indices: &[usize],
    tracked_changes: bool,
    results: &mut [JsonValue],
    commands: &mut Vec<Vec<String>>,
    completed_checks: &mut BTreeMap<Vec<String>, BTreeMap<String, JsonValue>>,
    run_fn: &mut F,
) -> (u128, i64, i64)
where
    F: FnMut(&[String]) -> Result<(), String>,
{
    let (mut build_ms, mut build_profiles, mut dedup_profiles) = (0u128, 0i64, 0i64);
    for &idx in indices {
        let item = &items[idx];
        if !tracked_changes && let Some(cov) = completed_checks.get(&item.build_cmd) {
            dedup_profiles += 1;
            let mut m = item.scope.clone();
            jput_str(&mut m, "status", "covered_by_same_run");
            jput(&mut m, "view", JsonValue::Str("build".to_string()));
            jput_str(
                &mut m,
                "reason",
                "identical Cargo check already succeeded in this architecture inspection",
            );
            jput_str(&mut m, "build_policy", "architecture-exact-command-dedup");
            jput(&mut m, "deferred_command", str_slice_json(&item.build_cmd));
            jput(&mut m, "covered_by", JsonValue::Object(cov.clone()));
            results[item.result_idx] = JsonValue::Object(m);
            continue;
        }
        commands.push(item.build_cmd.clone());
        let b_start = Instant::now();
        let b_res = run_fn(&item.build_cmd);
        build_ms += b_start.elapsed().as_millis();
        build_profiles += 1;
        match b_res {
            Ok(()) => {
                completed_checks.insert(item.build_cmd.clone(), coverage_ref(item));
                let mut m = item.scope.clone();
                jput_str(&mut m, "status", "pass");
                jput(&mut m, "view", JsonValue::Str("build".to_string()));
                jput(&mut m, "command", str_slice_json(&item.build_cmd));
                jput(&mut m, "reason", JsonValue::Str(item.reason.clone()));
                results[item.result_idx] = JsonValue::Object(m);
            }
            Err(err) => {
                let mut m = item.scope.clone();
                jput_str(&mut m, "status", "inspection_error");
                jput(&mut m, "reason", JsonValue::Str(err));
                jput(&mut m, "command", str_slice_json(&item.build_cmd));
                results[item.result_idx] = JsonValue::Object(m);
            }
        }
    }
    (build_ms, build_profiles, dedup_profiles)
}

pub(crate) fn execute_batched_builds_with_runner<F>(
    tracked_changes: bool,
    items: Vec<PendingBuildCheck>,
    results: &mut [JsonValue],
    commands: &mut Vec<Vec<String>>,
    mut run_fn: F,
) -> (u128, i64, i64)
where
    F: FnMut(&[String]) -> Result<(), String>,
{
    let mut group_order: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    let mut group_index: BTreeMap<Vec<String>, usize> = BTreeMap::new();

    for (idx, item) in items.iter().enumerate() {
        let key = split_production_target_flag(&item.build_cmd)
            .map(|(prefix, _)| prefix.to_vec())
            .unwrap_or_else(|| item.build_cmd.clone());
        if let Some(&pos) = group_index.get(&key) {
            group_order[pos].1.push(idx);
        } else {
            let pos = group_order.len();
            group_index.insert(key.clone(), pos);
            group_order.push((key, vec![idx]));
        }
    }

    let (mut build_ms, mut build_profiles, mut dedup_profiles) = (0u128, 0i64, 0i64);
    let mut completed_checks: BTreeMap<Vec<String>, BTreeMap<String, JsonValue>> = BTreeMap::new();

    for (prefix, indices) in group_order {
        let mut distinct_flags: Vec<&str> = Vec::new();
        let mut seen_flags: BTreeSet<&str> = BTreeSet::new();
        let mut all_splittable = true;
        for &idx in &indices {
            if let Some((_, flag)) = split_production_target_flag(&items[idx].build_cmd) {
                if seen_flags.insert(flag) {
                    distinct_flags.push(flag);
                }
            } else {
                all_splittable = false;
                break;
            }
        }
        distinct_flags.sort_by_key(|f| target_flag_order(f));

        if !tracked_changes && all_splittable && distinct_flags.len() > 1 {
            let mut combined_cmd = prefix.clone();
            for flag in &distinct_flags {
                combined_cmd.push((*flag).to_string());
            }
            let b_start = Instant::now();
            let combined_res = run_fn(&combined_cmd);
            let elapsed = b_start.elapsed().as_millis();
            if combined_res.is_ok() {
                commands.push(combined_cmd.clone());
                build_ms += elapsed;
                build_profiles += 1;

                let first = &items[indices[0]];
                let first_cov = coverage_ref(first);
                let mut m = first.scope.clone();
                jput_str(&mut m, "status", "pass");
                jput(&mut m, "view", JsonValue::Str("build".to_string()));
                jput(&mut m, "command", str_slice_json(&combined_cmd));
                jput(&mut m, "reason", JsonValue::Str(first.reason.clone()));
                results[first.result_idx] = JsonValue::Object(m);

                for &idx in &indices {
                    completed_checks.insert(items[idx].build_cmd.clone(), first_cov.clone());
                }
                for &idx in &indices[1..] {
                    let item = &items[idx];
                    dedup_profiles += 1;
                    let exact = item.build_cmd == first.build_cmd;
                    let mut m = item.scope.clone();
                    jput_str(&mut m, "status", "covered_by_same_run");
                    jput(&mut m, "view", JsonValue::Str("build".to_string()));
                    jput_str(
                        &mut m,
                        "reason",
                        if exact {
                            "identical Cargo check already succeeded in this architecture inspection"
                        } else {
                            "same-package, same-feature production Cargo check already verified this target in this architecture inspection"
                        },
                    );
                    jput_str(
                        &mut m,
                        "build_policy",
                        if exact {
                            "architecture-exact-command-dedup"
                        } else {
                            "architecture-same-feature-target-batch"
                        },
                    );
                    jput(&mut m, "deferred_command", str_slice_json(&item.build_cmd));
                    jput(&mut m, "covered_by", JsonValue::Object(first_cov.clone()));
                    results[item.result_idx] = JsonValue::Object(m);
                }
                continue;
            }
            // Combined check failed: fall back to individual commands for exact per-profile errors.
            build_ms += elapsed;
        }

        let (ms, built, dedup) = run_group_individually(
            &items,
            &indices,
            tracked_changes,
            results,
            commands,
            &mut completed_checks,
            &mut run_fn,
        );
        build_ms += ms;
        build_profiles += built;
        dedup_profiles += dedup;
    }

    (build_ms, build_profiles, dedup_profiles)
}

pub(crate) fn execute_batched_builds(
    root: &Path,
    tracked_changes: bool,
    items: Vec<PendingBuildCheck>,
    results: &mut [JsonValue],
    commands: &mut Vec<Vec<String>>,
) -> (u128, i64, i64) {
    execute_batched_builds_with_runner(tracked_changes, items, results, commands, |cmd| {
        run_vec_cmd(root, cmd).map(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(result_idx: usize, pkg: &str, pid: &str, extra: &[&str]) -> PendingBuildCheck {
        let mut cmd = vec![
            "cargo".to_string(),
            "check".to_string(),
            "--offline".to_string(),
            "--locked".to_string(),
            "--package".to_string(),
            pkg.to_string(),
        ];
        cmd.extend(extra.iter().map(|s| (*s).to_string()));
        PendingBuildCheck {
            result_idx,
            rule_key: "r1".to_string(),
            pkg_id: format!("{pkg}#0.1.0"),
            pid: pid.to_string(),
            build_cmd: cmd,
            scope: BTreeMap::new(),
            reason: "full matrix".to_string(),
        }
    }

    #[test]
    fn batches_production_lib_and_bins_without_merging_tests_or_other_packages() {
        let items = vec![
            pending(0, "pkg_a", "default_lib", &["--lib"]),
            pending(1, "pkg_a", "default_bins", &["--bins"]),
            pending(2, "pkg_a", "tests", &["--tests"]),
            pending(3, "pkg_a", "ndf", &["--no-default-features", "--lib"]),
            pending(4, "pkg_b", "default", &["--lib"]),
        ];
        let mut results = vec![JsonValue::Null; 5];
        let mut commands = Vec::new();
        let mut executed = Vec::new();
        let (_, built, dedup) = execute_batched_builds_with_runner(
            false,
            items,
            &mut results,
            &mut commands,
            |cmd| {
                executed.push(cmd.to_vec());
                Ok(())
            },
        );
        assert_eq!(built, 4);
        assert_eq!(dedup, 1);
        assert_eq!(executed.len(), 4);
        assert_eq!(
            executed[0],
            vec!["cargo", "check", "--offline", "--locked", "--package", "pkg_a", "--lib", "--bins"]
        );
        // `--tests` must stay strictly isolated so [dev-dependencies] never leak into `--lib`/`--bins`.
        assert_eq!(
            executed[1],
            vec!["cargo", "check", "--offline", "--locked", "--package", "pkg_a", "--tests"]
        );
        assert_eq!(
            results[1].as_object().unwrap().get("status").and_then(JsonValue::as_str),
            Some("covered_by_same_run")
        );
        assert_eq!(
            results[1].as_object().unwrap().get("build_policy").and_then(JsonValue::as_str),
            Some("architecture-same-feature-target-batch")
        );
        assert_eq!(
            results[2].as_object().unwrap().get("status").and_then(JsonValue::as_str),
            Some("pass")
        );
    }

    #[test]
    fn falls_back_to_individual_checks_when_combined_batch_fails() {
        let items = vec![
            pending(0, "pkg_a", "default_lib", &["--lib"]),
            pending(1, "pkg_a", "default_bins", &["--bins"]),
        ];
        let mut results = vec![JsonValue::Null; 2];
        let mut commands = Vec::new();
        let (_, built, dedup) = execute_batched_builds_with_runner(
            false,
            items,
            &mut results,
            &mut commands,
            |cmd| {
                if cmd.iter().any(|a| a == "--bins") {
                    Err("bin compile error".to_string())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(built, 2);
        assert_eq!(dedup, 0);
        assert_eq!(
            results[0].as_object().unwrap().get("status").and_then(JsonValue::as_str),
            Some("pass")
        );
        assert_eq!(
            results[1].as_object().unwrap().get("status").and_then(JsonValue::as_str),
            Some("inspection_error")
        );
    }
}
