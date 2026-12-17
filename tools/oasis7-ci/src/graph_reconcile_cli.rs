//! CLI argument parsers and deterministic JSON/text formatters for `oasis7-ci check-graph`
//! and `oasis7-ci reconcile`.

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::graph_reconcile::{
    CheckGraphReport, GraphReconcileViolation, ReconcileReport, reconcile_against_baseline,
    verify_workspace_graph,
};
use crate::graph_reconcile_model::{load_baseline_graph_from_path, normalize_workspace_packages};
use crate::sha256::json_escape;

impl CheckGraphReport {
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("{\n");
        let _ = writeln!(out, "  \"passed\": {},", self.passed);
        let _ = writeln!(out, "  \"package_count\": {},", self.package_count);
        let _ = writeln!(out, "  \"migrated_count\": {},", self.migrated_count);
        let _ = writeln!(out, "  \"legacy_count\": {},", self.legacy_count);
        let _ = writeln!(
            out,
            "  \"graph_sha256\": \"{}\",",
            json_escape(&self.graph_sha256)
        );
        write_violations_json(&mut out, &self.violations);
        out.push_str("\n}\n");
        out
    }
}

impl ReconcileReport {
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(640);
        out.push_str("{\n");
        let _ = writeln!(out, "  \"passed\": {},", self.passed);
        let _ = writeln!(out, "  \"package_count\": {},", self.package_count);
        let _ = writeln!(out, "  \"migrated_count\": {},", self.migrated_count);
        let _ = writeln!(out, "  \"legacy_count\": {},", self.legacy_count);
        let split_items = self
            .split_packages
            .iter()
            .map(|s| format!("\"{}\"", json_escape(s)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  \"split_packages\": [{split_items}],");
        write_violations_json(&mut out, &self.violations);
        out.push_str(",\n");
        let _ = writeln!(
            out,
            "  \"graph_sha256\": \"{}\"",
            json_escape(&self.graph_sha256)
        );
        out.push_str("}\n");
        out
    }
}

fn write_violations_json(out: &mut String, violations: &[GraphReconcileViolation]) {
    out.push_str("  \"violations\": [");
    if !violations.is_empty() {
        out.push('\n');
        for (idx, v) in violations.iter().enumerate() {
            let comma = if idx + 1 < violations.len() { "," } else { "" };
            let chain_json = v
                .witness_chain
                .iter()
                .map(|item| format!("\"{}\"", json_escape(item)))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                out,
                "    {{\"kind\": \"{}\", \"package\": \"{}\", \"witness_chain\": [{}], \"detail\": \"{}\"}}{comma}",
                v.kind.as_str(),
                json_escape(&v.package),
                chain_json,
                json_escape(&v.detail)
            );
        }
        out.push_str("  ");
    }
    out.push(']');
}

pub fn cmd_check_graph(args: &[String]) -> i32 {
    if args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--feature-inventory" | "--compare-feature-inventory" | "--check-feature-policy"
        )
    }) {
        return cmd_check_feature_policy_mode(args);
    }
    let mut workspace_manifest: Option<PathBuf> = None;
    let mut legacy_capabilities: Option<PathBuf> = None;
    let mut json_out = false;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--workspace-manifest" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --workspace-manifest requires a path argument");
                    return 2;
                };
                workspace_manifest = Some(PathBuf::from(val));
                i += 2;
            }
            "--legacy-capabilities" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --legacy-capabilities requires a path argument");
                    return 2;
                };
                legacy_capabilities = Some(PathBuf::from(val));
                i += 2;
            }
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci check-graph (--workspace-manifest <path> [--legacy-capabilities <path>] | --feature-inventory | --compare-feature-inventory <baseline.json> | --check-feature-policy --architecture-rules <path> --plan-file <selection.json>) [--repo-root <dir>] [--json]"
                );
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for check-graph");
                return 2;
            }
        }
    }

    let Some(manifest_path) = workspace_manifest else {
        eprintln!("error: check-graph requires --workspace-manifest <path>");
        return 2;
    };

    let graph = match normalize_workspace_packages(&manifest_path, legacy_capabilities.as_deref()) {
        Ok(g) => g,
        Err(err) => {
            emit_cli_failure(&err, json_out);
            return 1;
        }
    };

    let report = verify_workspace_graph(&graph);
    if json_out {
        print!("{}", report.to_json());
    } else if report.passed {
        println!(
            "ok: workspace graph verified ({} packages: {} metadata, {} legacy; graph_sha256={})",
            report.package_count, report.migrated_count, report.legacy_count, report.graph_sha256
        );
    } else {
        eprintln!(
            "error: workspace graph verification failed with {} violation(s):",
            report.violations.len()
        );
        for v in &report.violations {
            eprintln!("  [{}] {}: {}", v.kind.as_str(), v.package, v.detail);
        }
    }
    if report.passed { 0 } else { 1 }
}

pub fn cmd_reconcile(args: &[String]) -> i32 {
    let mut baseline_graph: Option<PathBuf> = None;
    let mut candidate_workspace: Option<PathBuf> = None;
    let mut candidate_legacy: Option<PathBuf> = None;
    let mut json_out = false;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--baseline-graph" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --baseline-graph requires a path argument");
                    return 2;
                };
                baseline_graph = Some(PathBuf::from(val));
                i += 2;
            }
            "--candidate-workspace" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --candidate-workspace requires a path argument");
                    return 2;
                };
                candidate_workspace = Some(PathBuf::from(val));
                i += 2;
            }
            "--candidate-legacy-capabilities" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --candidate-legacy-capabilities requires a path argument");
                    return 2;
                };
                candidate_legacy = Some(PathBuf::from(val));
                i += 2;
            }
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci reconcile --baseline-graph <policy_sha_toml> --candidate-workspace <manifest_path> [--candidate-legacy-capabilities <path>] [--json]"
                );
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for reconcile");
                return 2;
            }
        }
    }

    let Some(base_path) = baseline_graph else {
        eprintln!("error: reconcile requires --baseline-graph <policy_sha_toml>");
        return 2;
    };
    let Some(cand_manifest) = candidate_workspace else {
        eprintln!("error: reconcile requires --candidate-workspace <manifest_path>");
        return 2;
    };

    let baseline = match load_baseline_graph_from_path(&base_path) {
        Ok(b) => b,
        Err(err) => {
            emit_cli_failure(&err, json_out);
            return 1;
        }
    };
    let candidate = match normalize_workspace_packages(&cand_manifest, candidate_legacy.as_deref())
    {
        Ok(c) => c,
        Err(err) => {
            emit_cli_failure(&err, json_out);
            return 1;
        }
    };

    let report = reconcile_against_baseline(&baseline, &candidate);
    if json_out {
        print!("{}", report.to_json());
    } else if report.passed {
        println!(
            "ok: candidate workspace reconciled against policy_sha baseline ({} packages: {} metadata, {} legacy, {} split; graph_sha256={})",
            report.package_count,
            report.migrated_count,
            report.legacy_count,
            report.split_packages.len(),
            report.graph_sha256
        );
    } else {
        eprintln!(
            "error: candidate workspace failed policy_sha anti-downgrade reconciliation ({} violation(s)):",
            report.violations.len()
        );
        for v in &report.violations {
            eprintln!("  [{}] {}: {}", v.kind.as_str(), v.package, v.detail);
        }
    }
    if report.passed { 0 } else { 1 }
}

fn emit_cli_failure(err: &str, json_out: bool) {
    if json_out {
        let escaped = json_escape(err);
        println!(
            "{{\n  \"passed\": false,\n  \"error\": \"{escaped}\",\n  \"violations\": [\n    {{\"kind\": \"schema_or_source_error\", \"detail\": \"{escaped}\"}}\n  ]\n}}"
        );
    } else {
        eprintln!("error: {err}");
    }
}

fn cmd_check_feature_policy_mode(args: &[String]) -> i32 {
    use crate::arch_feature_policy::{
        check_feature_policy_gate, compare_feature_inventories, inspect_feature_inventory,
    };
    use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
    use std::collections::BTreeMap;
    use std::fs;

    let mut repo_root = PathBuf::from(".");
    let mut arch_rules: Option<PathBuf> = None;
    let mut plan_file: Option<PathBuf> = None;
    let mut feature_inv = false;
    let mut compare_inv: Option<PathBuf> = None;
    let mut check_fp = false;
    let mut i = 0;

    let emit_err = |reason: String| -> i32 {
        let mut r = BTreeMap::new();
        jput_str(&mut r, "status", "inspection_error");
        jput_str(&mut r, "reason", reason);
        let mut top = BTreeMap::new();
        jput(
            &mut top,
            "results",
            JsonValue::Array(vec![JsonValue::Object(r)]),
        );
        println!("{}", JsonValue::Object(top).to_pretty_json());
        1
    };

    while i < args.len() {
        match args[i].as_str() {
            "--repo-root" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --repo-root requires a path");
                    return 2;
                };
                repo_root = PathBuf::from(v);
                i += 2;
            }
            "--architecture-rules" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --architecture-rules requires a path");
                    return 2;
                };
                arch_rules = Some(PathBuf::from(v));
                i += 2;
            }
            "--plan-file" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --plan-file requires a path");
                    return 2;
                };
                plan_file = Some(PathBuf::from(v));
                i += 2;
            }
            "--feature-inventory" => {
                feature_inv = true;
                i += 1;
            }
            "--compare-feature-inventory" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --compare-feature-inventory requires a path");
                    return 2;
                };
                compare_inv = Some(PathBuf::from(v));
                i += 2;
            }
            "--check-feature-policy" => {
                check_fp = true;
                i += 1;
            }
            "--json" => {
                i += 1;
            }
            flag => {
                return emit_err(format!("unsupported flag '{flag}' in feature-policy mode"));
            }
        }
    }

    let mode_count =
        usize::from(feature_inv) + usize::from(compare_inv.is_some()) + usize::from(check_fp);
    if mode_count != 1 {
        return emit_err("exactly one of --feature-inventory, --compare-feature-inventory, or --check-feature-policy must be specified".to_string());
    }

    if check_fp {
        let Some(pf) = &plan_file else {
            return emit_err("feature policy gate requires the trusted selection file".to_string());
        };
        let Some(rules_p) = &arch_rules else {
            return emit_err(
                "--check-feature-policy requires --architecture-rules <rel_path>".to_string(),
            );
        };
        let norm_rel = (|| -> Result<String, String> {
            if rules_p.is_absolute() {
                let canon_root = repo_root.canonicalize().map_err(|e| e.to_string())?;
                let stripped = rules_p
                    .strip_prefix(&repo_root)
                    .or_else(|_| rules_p.strip_prefix(&canon_root))
                    .map_err(|_| "feature policy is not a regular committed file".to_string())?;
                Ok(stripped.to_string_lossy().replace('\\', "/"))
            } else {
                Ok(rules_p.to_string_lossy().replace('\\', "/"))
            }
        })();
        let res = norm_rel.and_then(|rel| {
            let raw_plan = fs::read_to_string(pf).map_err(|e| e.to_string())?;
            let plan_val = parse_json_strict(&raw_plan)?;
            let pol_sha = std::env::var("POLICY_SHA").unwrap_or_default();
            let tst_sha = std::env::var("TESTED_SHA").unwrap_or_default();
            check_feature_policy_gate(&repo_root, &rel, &plan_val, &pol_sha, &tst_sha)
        });
        return match res {
            Ok((doc, accepted)) => {
                println!("{}", doc.to_compact_json());
                if accepted { 0 } else { 1 }
            }
            Err(err) => emit_err(err),
        };
    }

    if plan_file.is_some() || arch_rules.is_some() {
        return emit_err("feature inventory mode cannot inspect architecture profiles".to_string());
    }
    let cand = match inspect_feature_inventory(&repo_root) {
        Ok(c) => c,
        Err(err) => return emit_err(err),
    };
    if feature_inv {
        println!("{}", cand.to_pretty_json());
        return 0;
    }
    let cmp_path = compare_inv.unwrap();
    let res = fs::read_to_string(&cmp_path)
        .map_err(|e| e.to_string())
        .and_then(|s| parse_json_strict(&s))
        .and_then(|base| compare_feature_inventories(&base, &cand));
    match res {
        Ok((delta, has_added)) => {
            println!("{}", delta.to_pretty_json());
            if has_added { 1 } else { 0 }
        }
        Err(err) => emit_err(err),
    }
}
