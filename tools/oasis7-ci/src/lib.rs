//! Standalone `oasis7-ci` foundation package library and CLI command dispatcher.

pub mod arch_check;
mod arch_check_cargo_commands;
mod arch_check_feature_rules;
mod arch_check_helpers;
pub mod arch_feature_policy;
mod arch_ordinary_policy;
pub mod cache_archive;
pub mod cache_archive_tar;
pub mod cache_identity;
pub mod cache_maintenance;
pub mod cache_maintenance_recovery;
pub mod cache_maintenance_summary;
pub mod cargo_target_fs;
pub mod cargo_target_stage;
pub mod compile_dedup;
pub mod compile_metrics_gate;
pub mod execute_lane;
pub mod execute_lane_cli;
pub mod execute_lane_contract;
pub mod execute_lane_formal;
mod execute_lane_partitions;
pub mod execute_lane_validate;
pub mod full_result;
pub mod full_result_cli;
pub mod full_result_decision;
pub mod graph_reconcile;
mod graph_reconcile_cli;
pub mod graph_reconcile_model;
mod graph_reconcile_paths;
mod graph_reconcile_workspace;
pub mod json_lite;
pub mod plan_projection;
pub mod plan_projection_model;
mod plan_projection_render;
pub mod plan_schema;
pub mod planner_cache_dedup;
pub mod policy;
pub mod policy_pins;
pub mod r1_audit;
pub mod rust_lexer;
pub mod sha256;
pub mod test_bundle;
pub mod test_bundle_delivery;
pub mod test_bundle_partition;
pub mod test_bundle_planner;
pub mod test_bundle_runner;
pub mod tier2_health;
pub mod tier2_health_validate;
pub mod tier2_partition;
pub mod toml_lite;
pub mod verify_gate;
pub mod workflow_compiler;
pub mod workspace_cache;
mod workspace_cache_policy;
pub mod workspace_cache_units;

use std::fmt::Write as _;
use std::path::PathBuf;

use policy::load_policy_from_path;
use r1_audit::run_r1_audit;
use sha256::json_escape;
use workflow_compiler::{
    compile_workflows_with_root, render_workflows_to_dir, resolve_repo_root_from_policy_path,
    verify_workflows_on_disk,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_POLICY_PATH: &str = "ci/policy.toml";
const DEFAULT_WORKFLOWS_DIR: &str = ".github/workflows";

pub fn run_cli<I, S>(args: I) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let argv: Vec<String> = args.into_iter().map(Into::into).collect();
    let Some(first) = argv.get(1).map(String::as_str) else {
        eprintln!("{}", usage_text());
        return 2;
    };

    match first {
        "--version" | "-V" => {
            println!("oasis7-ci {VERSION}");
            0
        }
        "--help" | "-h" | "help" => {
            println!("{}", usage_text());
            0
        }
        "validate-config" => cmd_validate_config(&argv[2..]),
        "render-workflows" => cmd_render_workflows(&argv[2..]),
        "verify-workflows" => cmd_verify_workflows(&argv[2..]),
        "check-graph" => graph_reconcile::cmd_check_graph(&argv[2..]),
        "reconcile" => graph_reconcile::cmd_reconcile(&argv[2..]),
        "r1-audit" => cmd_r1_audit(&argv[2..]),
        "health" => tier2_health::cmd_health(&argv[2..]),
        "partition-tier2" => tier2_health::cmd_partition_tier2(&argv[2..]),
        "cache-identity" => planner_cache_dedup::cmd_cache_identity(&argv[2..]),
        "plan" => planner_cache_dedup::cmd_plan(&argv[2..]),
        "verify-gate" => verify_gate::cmd_verify_gate(&argv[2..]),
        "full-result" => full_result::cmd_full_result(&argv[2..]),
        "workspace-cache" => workspace_cache::cmd_workspace_cache(&argv[2..]),
        "cache-archive" => cache_archive::cmd_cache_archive(&argv[2..]),
        "execute-lane" => execute_lane::cmd_execute_lane(&argv[2..]),
        "test-bundle" => test_bundle::cmd_test_bundle(&argv[2..]),
        "compile-metrics-gate" => compile_metrics_gate::cmd_compile_metrics_gate(&argv[2..]),
        other => {
            eprintln!("error: unknown subcommand '{other}'\n\n{}", usage_text());
            2
        }
    }
}

fn cmd_validate_config(args: &[String]) -> i32 {
    let mut policy_path = PathBuf::from(DEFAULT_POLICY_PATH);
    let mut json_out = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--policy" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --policy requires a path argument");
                    return 2;
                };
                policy_path = PathBuf::from(val);
                i += 2;
            }
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!("Usage: oasis7-ci validate-config [--policy <path>] [--json]");
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for validate-config");
                return 2;
            }
        }
    }

    match load_policy_from_path(&policy_path) {
        Ok(policy) => {
            let repo_root = resolve_repo_root_from_policy_path(&policy_path);
            let compiled = match compile_workflows_with_root(
                &policy.static_topology_projection,
                &policy.images,
                &policy.ci_version,
                Some(&repo_root),
            ) {
                Ok(c) => c,
                Err(err) => {
                    emit_validation_error(&err, json_out);
                    return 1;
                }
            };
            if json_out {
                let mut out = String::new();
                out.push_str("{\n");
                out.push_str("  \"valid\": true,\n");
                let _ = writeln!(
                    out,
                    "  \"ci_version\": \"{}\",",
                    json_escape(&policy.ci_version)
                );
                let _ = writeln!(
                    out,
                    "  \"carrier_kind\": \"{}\",",
                    policy.carrier_kind.as_str()
                );
                let _ = writeln!(out, "  \"image_count\": {},", policy.images.len());
                let _ = writeln!(
                    out,
                    "  \"active_transition_flags\": {},",
                    policy.transition_flags.len()
                );
                let _ = writeln!(
                    out,
                    "  \"topology_sha256\": \"{}\",",
                    compiled.topology_sha256
                );
                let _ = writeln!(
                    out,
                    "  \"static_policy_projection_sha256\": \"{}\"",
                    compiled.static_projection_sha256
                );
                out.push_str("}\n");
                print!("{out}");
            } else {
                println!(
                    "ok: policy '{}' valid (ci_version={}, carrier_kind={}, transition_flags={}/{})",
                    policy_path.display(),
                    policy.ci_version,
                    policy.carrier_kind.as_str(),
                    policy.transition_flags.len(),
                    policy::MAX_ACTIVE_TRANSITION_FLAGS
                );
            }
            0
        }
        Err(err) => {
            emit_validation_error(&err, json_out);
            1
        }
    }
}

fn emit_validation_error(err: &str, json_out: bool) {
    if json_out {
        println!(
            "{{\n  \"valid\": false,\n  \"error\": \"{}\"\n}}",
            json_escape(err)
        );
    } else {
        eprintln!("error: {err}");
    }
}

fn cmd_render_workflows(args: &[String]) -> i32 {
    let mut policy_path = PathBuf::from(DEFAULT_POLICY_PATH);
    let mut out_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--policy" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --policy requires a path argument");
                    return 2;
                };
                policy_path = PathBuf::from(val);
                i += 2;
            }
            "--out-dir" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --out-dir requires a directory argument");
                    return 2;
                };
                out_dir = Some(PathBuf::from(val));
                i += 2;
            }
            "--help" | "-h" => {
                println!("Usage: oasis7-ci render-workflows [--policy <path>] --out-dir <dir>");
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for render-workflows");
                return 2;
            }
        }
    }

    let Some(target_dir) = out_dir else {
        eprintln!("error: render-workflows requires --out-dir <dir>");
        return 2;
    };

    match render_workflows_to_dir(&policy_path, &target_dir) {
        Ok(compiled) => {
            println!(
                "ok: rendered rust.yml and rust-full.yml to '{}' (static_policy_projection={})",
                target_dir.display(),
                compiled.static_projection_sha256
            );
            0
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

fn cmd_verify_workflows(args: &[String]) -> i32 {
    let mut policy_path = PathBuf::from(DEFAULT_POLICY_PATH);
    let mut workflows_dir = PathBuf::from(DEFAULT_WORKFLOWS_DIR);
    let mut _check_mode = true;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => {
                _check_mode = true;
                i += 1;
            }
            "--policy" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --policy requires a path argument");
                    return 2;
                };
                policy_path = PathBuf::from(val);
                i += 2;
            }
            "--workflows-dir" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --workflows-dir requires a directory argument");
                    return 2;
                };
                workflows_dir = PathBuf::from(val);
                i += 2;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci verify-workflows [--check] [--policy <path>] [--workflows-dir <dir>]"
                );
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for verify-workflows");
                return 2;
            }
        }
    }

    match verify_workflows_on_disk(&policy_path, &workflows_dir) {
        Ok(()) => {
            println!(
                "ok: workflows in '{}' match static topology projection '{}'",
                workflows_dir.display(),
                policy_path.display()
            );
            0
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

fn cmd_r1_audit(args: &[String]) -> i32 {
    let mut repo_root = PathBuf::from(".");
    let mut json_out = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--repo-root" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("error: --repo-root requires a directory argument");
                    return 2;
                };
                repo_root = PathBuf::from(val);
                i += 2;
            }
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!("Usage: oasis7-ci r1-audit [--repo-root <dir>] [--json]");
                return 0;
            }
            flag => {
                eprintln!("error: unknown argument '{flag}' for r1-audit");
                return 2;
            }
        }
    }

    match run_r1_audit(&repo_root) {
        Ok(report) => {
            if json_out {
                print!("{}", report.to_json());
            } else if report.passed {
                println!(
                    "ok: R1 zero-business-coupling audit passed ({} business crates discovered, {} files scanned, 0 violations)",
                    report.discovered_business_crates.len(),
                    report.scanned_files.len()
                );
            } else {
                eprintln!(
                    "error: R1 zero-business-coupling audit failed with {} violation(s):",
                    report.violations.len()
                );
                for v in &report.violations {
                    eprintln!("  {}:{}: {}", v.file, v.line, v.reason);
                }
            }
            if report.passed { 0 } else { 1 }
        }
        Err(err) => {
            if json_out {
                println!(
                    "{{\n  \"valid\": false,\n  \"passed\": false,\n  \"error\": \"{}\"\n}}",
                    json_escape(&err)
                );
            } else {
                eprintln!("error: {err}");
            }
            1
        }
    }
}

fn usage_text() -> &'static str {
    "oasis7-ci: standalone isolated CI foundation CLI

Usage:
  oasis7-ci --version
  oasis7-ci validate-config [--policy <path>] [--json]
  oasis7-ci render-workflows [--policy <path>] --out-dir <dir>
  oasis7-ci verify-workflows [--check] [--policy <path>] [--workflows-dir <dir>]
  oasis7-ci check-graph (--workspace-manifest <path> [--legacy-capabilities <path>] | --architecture-rules <path> [--architecture-supplement <path>] [--plan-file <path>|--plan <json>] [--graphs-only] [--profile <id>] | --feature-inventory | --compare-feature-inventory <baseline.json> | --check-feature-policy --architecture-rules <path> --plan-file <selection.json>) [--repo-root <dir>] [--json]
  oasis7-ci reconcile --baseline-graph <policy_sha_toml> --candidate-workspace <manifest_path> [--candidate-legacy-capabilities <path>] [--json]
  oasis7-ci r1-audit [--repo-root <dir>] [--json]
  oasis7-ci partition-tier2 --input <tier2_suites.toml> [--candidate-preview] [--enforce-budget] [--json]
  oasis7-ci health --input <runs_telemetry.toml> [--json]
  oasis7-ci cache-identity --policy <path> --family <name> --role <writer|reader> --job <job_name> [--abi-env KEY=VAL ...] [--json]
  oasis7-ci plan --input <plan_request.toml> [--output-selection <path>] [--github-output <path>] [--projection-json] [--json]
  oasis7-ci verify-gate (--plan <json>|--plan-file <path>) (--needs <json>|--needs-file <path>) --config <scope.json> --gate-policy <gate_policy.json> [--full ...] [--json]
  oasis7-ci full-result <definition-digest|produce|verify-receipt|periodic-decision|periodic-health|main-fast-rotation> [options]
  oasis7-ci workspace-cache <identity|writer-policy|trusted-writer|dependency-reserve|production-decision|observe-save|bounded-select|plan-maintenance> [options]
  oasis7-ci cache-archive <validate-manifest|validate-zstd-frame|pack|unpack|upload-bound|target-record|target-stage|target-restore|scan-bin-deps|parse-build-stream> [options]
  oasis7-ci execute-lane <formal-plan|shards|required-args> [options]
  oasis7-ci test-bundle <merge|delivery-layout|pack-delivery|unpack-delivery|filter-entries|run-shard> [options]
  oasis7-ci compile-metrics-gate --comparison <path> [options]"
}
