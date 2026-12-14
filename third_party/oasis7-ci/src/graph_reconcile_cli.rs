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
                    "Usage: oasis7-ci check-graph --workspace-manifest <path> [--legacy-capabilities <path>] [--json]"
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
