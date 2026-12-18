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
            "--architecture-rules"
                | "--feature-inventory"
                | "--compare-feature-inventory"
                | "--check-feature-policy"
        )
    }) {
        return cmd_check_architecture_mode(args);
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
                    "Usage: oasis7-ci check-graph (--workspace-manifest <path> [--legacy-capabilities <path>] | --architecture-rules <path> [--architecture-supplement <path>] [--repo-root <path>] [--plan-file <path>|--plan <json>] [--graphs-only] [--profile <id>] | --feature-inventory | --compare-feature-inventory <baseline.json> | --check-feature-policy --plan-file <selection.json>) [--json]"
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
        eprintln!(
            "error: check-graph requires --workspace-manifest <path> or --architecture-rules <path>"
        );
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

fn cmd_check_architecture_mode(args: &[String]) -> i32 {
    use crate::arch_check::inspect_architecture;
    use crate::arch_feature_policy::{
        check_feature_policy_gate, compare_feature_inventories, inspect_feature_inventory,
    };
    use crate::json_lite::{JsonValue, parse_json_strict};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;

    let mut repo_root = PathBuf::from(".");
    let mut arch_rules: Option<PathBuf> = None;
    let mut arch_supplement: Option<PathBuf> = None;
    let mut plan_inline: Option<String> = None;
    let mut plan_file: Option<PathBuf> = None;
    let mut graphs_only = false;
    let mut profiles: BTreeSet<String> = BTreeSet::new();
    let mut feature_inv = false;
    let mut compare_inv: Option<PathBuf> = None;
    let mut check_fp = false;
    let mut i = 0;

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
            "--architecture-supplement" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --architecture-supplement requires a path");
                    return 2;
                };
                arch_supplement = Some(PathBuf::from(v));
                i += 2;
            }
            "--plan" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --plan requires a JSON argument");
                    return 2;
                };
                plan_inline = Some(v.clone());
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
            "--graphs-only" => {
                graphs_only = true;
                i += 1;
            }
            "--profile" => {
                let Some(v) = args.get(i + 1) else {
                    eprintln!("error: --profile requires an id");
                    return 2;
                };
                profiles.insert(v.clone());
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
                eprintln!("error: unknown argument '{flag}' for check-graph");
                return 2;
            }
        }
    }

    let emit_err = |reason: String| -> i32 {
        let mut r = BTreeMap::new();
        r.insert(
            "status".to_string(),
            JsonValue::Str("inspection_error".to_string()),
        );
        r.insert("reason".to_string(), JsonValue::Str(reason));
        let mut top = BTreeMap::new();
        top.insert(
            "results".to_string(),
            JsonValue::Array(vec![JsonValue::Object(r)]),
        );
        println!("{}", JsonValue::Object(top).to_pretty_json());
        1
    };

    if plan_inline.is_some() && plan_file.is_some() {
        return emit_err("--plan and --plan-file are mutually exclusive".to_string());
    }

    let fp_mode_count =
        usize::from(feature_inv) + usize::from(compare_inv.is_some()) + usize::from(check_fp);
    if fp_mode_count > 1 {
        return emit_err(
            "only one of --feature-inventory, --compare-feature-inventory, or --check-feature-policy may be specified"
                .to_string(),
        );
    }

    if check_fp {
        if plan_file.is_none()
            || plan_inline.is_some()
            || arch_supplement.is_some()
            || !profiles.is_empty()
            || graphs_only
        {
            return emit_err("feature policy gate requires the trusted selection file".to_string());
        }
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
            let pf = plan_file.as_ref().unwrap();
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

    if feature_inv || compare_inv.is_some() {
        if arch_rules.is_some()
            || arch_supplement.is_some()
            || plan_inline.is_some()
            || plan_file.is_some()
            || !profiles.is_empty()
            || graphs_only
        {
            return emit_err(
                "feature inventory mode cannot inspect architecture profiles".to_string(),
            );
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
        return match res {
            Ok((delta, has_added)) => {
                println!("{}", delta.to_pretty_json());
                if has_added { 1 } else { 0 }
            }
            Err(err) => emit_err(err),
        };
    }

    let Some(rules_path) = arch_rules else {
        return emit_err("missing --architecture-rules <path>".to_string());
    };
    let run_res = (|| -> Result<(JsonValue, bool), String> {
        let cfg_raw = fs::read_to_string(&rules_path).map_err(|e| e.to_string())?;
        let cfg_val = parse_json_strict(&cfg_raw)?;
        let sup_val = match &arch_supplement {
            Some(sp) => {
                let sraw = fs::read_to_string(sp).map_err(|e| e.to_string())?;
                Some(parse_json_strict(&sraw)?)
            }
            None => None,
        };
        let plan_val = if let Some(pf) = &plan_file {
            let praw = fs::read_to_string(pf).map_err(|e| e.to_string())?;
            let p = parse_json_strict(&praw)?;
            if p.as_object().is_none() {
                return Err("trusted selection plan must be an object".to_string());
            }
            Some(p)
        } else if let Some(pi) = &plan_inline {
            let p = parse_json_strict(pi)?;
            if p.as_object().is_none() {
                return Err("trusted selection plan must be an object".to_string());
            }
            Some(p)
        } else {
            None
        };
        let sel_profs = if profiles.is_empty() {
            None
        } else {
            Some(&profiles)
        };
        inspect_architecture(
            &repo_root,
            &cfg_val,
            sup_val.as_ref(),
            !graphs_only,
            sel_profs,
            plan_val.as_ref(),
        )
    })();

    match run_res {
        Ok((report, passed)) => {
            println!("{}", report.to_pretty_json());
            if passed { 0 } else { 1 }
        }
        Err(err) => emit_err(err),
    }
}
