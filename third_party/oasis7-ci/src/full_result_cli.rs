//! CLI dispatcher and subcommand argument parsing for `oasis7-ci full-result`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use crate::full_result::{
    FullResultDefinitionPolicy, VerifyReceiptRequest, classify_main_fast_rotation_files,
    compute_definition_digest, is_hex64, make_full_receipt, read_non_symlink_string,
    verify_full_receipt,
};
use crate::full_result_decision::{
    PeriodicDecisionParams, PeriodicHealthParams, SAME_SHA_FRESHNESS_SECONDS,
    evaluate_periodic_decision, evaluate_periodic_health,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::verify_gate::GatePolicy;

fn load_context_from_env() -> Result<JsonValue, String> {
    let mut ctx = BTreeMap::new();
    for (field, env_key) in [
        ("repository", "GITHUB_REPOSITORY"),
        ("event_name", "GITHUB_EVENT_NAME"),
        ("ref", "GITHUB_REF"),
        ("workflow_sha", "GITHUB_WORKFLOW_SHA"),
        ("workflow_ref", "GITHUB_WORKFLOW_REF"),
    ] {
        let val = std::env::var(env_key)
            .map_err(|_| format!("missing required environment variable {env_key}"))?;
        jput_str(&mut ctx, field, val);
    }
    let run_id: i64 = std::env::var("GITHUB_RUN_ID")
        .map_err(|_| "missing GITHUB_RUN_ID".to_string())?
        .parse()
        .map_err(|_| "invalid integer GITHUB_RUN_ID".to_string())?;
    let run_attempt: i64 = std::env::var("GITHUB_RUN_ATTEMPT")
        .map_err(|_| "missing GITHUB_RUN_ATTEMPT".to_string())?
        .parse()
        .map_err(|_| "invalid integer GITHUB_RUN_ATTEMPT".to_string())?;
    jput(&mut ctx, "run_id", JsonValue::Int(run_id));
    jput(&mut ctx, "run_attempt", JsonValue::Int(run_attempt));
    Ok(JsonValue::Object(ctx))
}

pub fn cmd_full_result(args: &[String]) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        eprintln!(
            "Usage: oasis7-ci full-result <definition-digest|produce|verify-receipt|periodic-decision|periodic-health|main-fast-rotation> [options]"
        );
        return 2;
    };
    if matches!(sub, "--help" | "-h") {
        println!(
            "Usage: oasis7-ci full-result <definition-digest|produce|verify-receipt|periodic-decision|periodic-health|main-fast-rotation> [options]"
        );
        return 0;
    }

    let res = run_subcommand(sub, &args[1..]);
    match res {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("ci-full-result: {err}");
            1
        }
    }
}

fn run_subcommand(sub: &str, args: &[String]) -> Result<(), String> {
    let mut repo_root = PathBuf::from(".");
    let mut revision: Option<String> = None;
    let mut def_policy_path: Option<PathBuf> = None;
    let mut gate_policy_path: Option<PathBuf> = None;
    let mut config_path: Option<PathBuf> = None;
    let mut plan_inline: Option<String> = None;
    let mut plan_file: Option<PathBuf> = None;
    let mut needs_inline: Option<String> = None;
    let mut needs_file: Option<PathBuf> = None;
    let mut context_file: Option<PathBuf> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut github_output_path: Option<PathBuf> = None;
    let mut receipt_file: Option<PathBuf> = None;
    let mut run_file: Option<PathBuf> = None;
    let mut jobs_file: Option<PathBuf> = None;
    let mut workflows_file: Option<PathBuf> = None;
    let mut history_file: Option<PathBuf> = None;
    let mut runs_file: Option<PathBuf> = None;
    let mut observations_file: Option<PathBuf> = None;
    let mut control_failures_file: Option<PathBuf> = None;
    let mut same_sha_obs_file: Option<PathBuf> = None;
    let mut source_sha: Option<String> = None;
    let mut repository: Option<String> = None;
    let mut digest_arg: Option<String> = None;
    let mut now_iso: Option<String> = None;
    let mut workflow_id: Option<i64> = None;
    let mut freshness_secs: i64 = SAME_SHA_FRESHNESS_SECONDS;
    let mut start_gap_secs: i64 = 5 * 3600;
    let mut run_budget_secs: i64 = 4 * 3600;
    let mut base_sha: Option<String> = None;
    let mut head_sha: Option<String> = None;
    let mut json_out = false;

    let mut i = 0;
    while i < args.len() {
        let take = |idx: &mut usize, flag: &str| -> Result<String, String> {
            let v = args
                .get(*idx + 1)
                .ok_or_else(|| format!("{flag} requires an argument"))?;
            *idx += 2;
            Ok(v.clone())
        };
        match args[i].as_str() {
            "--repo-root" => repo_root = PathBuf::from(take(&mut i, "--repo-root")?),
            "--revision" => revision = Some(take(&mut i, "--revision")?),
            "--definition-policy" => {
                def_policy_path = Some(PathBuf::from(take(&mut i, "--definition-policy")?))
            }
            "--gate-policy" => {
                gate_policy_path = Some(PathBuf::from(take(&mut i, "--gate-policy")?))
            }
            "--config" => config_path = Some(PathBuf::from(take(&mut i, "--config")?)),
            "--plan" => plan_inline = Some(take(&mut i, "--plan")?),
            "--plan-file" => plan_file = Some(PathBuf::from(take(&mut i, "--plan-file")?)),
            "--needs" => needs_inline = Some(take(&mut i, "--needs")?),
            "--needs-file" => needs_file = Some(PathBuf::from(take(&mut i, "--needs-file")?)),
            "--context-file" => context_file = Some(PathBuf::from(take(&mut i, "--context-file")?)),
            "--output" => output_path = Some(PathBuf::from(take(&mut i, "--output")?)),
            "--github-output" => {
                github_output_path = Some(PathBuf::from(take(&mut i, "--github-output")?))
            }
            "--receipt-file" => receipt_file = Some(PathBuf::from(take(&mut i, "--receipt-file")?)),
            "--run-file" => run_file = Some(PathBuf::from(take(&mut i, "--run-file")?)),
            "--jobs-file" => jobs_file = Some(PathBuf::from(take(&mut i, "--jobs-file")?)),
            "--workflows-file" => {
                workflows_file = Some(PathBuf::from(take(&mut i, "--workflows-file")?))
            }
            "--history-file" => history_file = Some(PathBuf::from(take(&mut i, "--history-file")?)),
            "--runs-file" => runs_file = Some(PathBuf::from(take(&mut i, "--runs-file")?)),
            "--observations-file" => {
                observations_file = Some(PathBuf::from(take(&mut i, "--observations-file")?))
            }
            "--control-failures-file" => {
                control_failures_file =
                    Some(PathBuf::from(take(&mut i, "--control-failures-file")?))
            }
            "--same-sha-observations-file" => {
                same_sha_obs_file =
                    Some(PathBuf::from(take(&mut i, "--same-sha-observations-file")?))
            }
            "--source" => source_sha = Some(take(&mut i, "--source")?),
            "--repository" => repository = Some(take(&mut i, "--repository")?),
            "--digest" => digest_arg = Some(take(&mut i, "--digest")?),
            "--now" => now_iso = Some(take(&mut i, "--now")?),
            "--workflow-id" => {
                workflow_id = Some(
                    take(&mut i, "--workflow-id")?
                        .parse()
                        .map_err(|_| "invalid integer --workflow-id".to_string())?,
                );
            }
            "--freshness-seconds" => {
                freshness_secs = take(&mut i, "--freshness-seconds")?
                    .parse()
                    .map_err(|_| "invalid integer --freshness-seconds".to_string())?;
            }
            "--start-gap-seconds" => {
                start_gap_secs = take(&mut i, "--start-gap-seconds")?
                    .parse()
                    .map_err(|_| "invalid integer --start-gap-seconds".to_string())?;
            }
            "--run-budget-seconds" => {
                run_budget_secs = take(&mut i, "--run-budget-seconds")?
                    .parse()
                    .map_err(|_| "invalid integer --run-budget-seconds".to_string())?;
            }
            "--base" => base_sha = Some(take(&mut i, "--base")?),
            "--head" => head_sha = Some(take(&mut i, "--head")?),
            "--json" => {
                json_out = true;
                i += 1;
            }
            other => return Err(format!("unknown argument '{other}' for full-result {sub}")),
        }
    }

    let load_dp = |p_opt: Option<PathBuf>| -> Result<FullResultDefinitionPolicy, String> {
        let p = p_opt.ok_or("--definition-policy <path> is required")?;
        let raw = read_non_symlink_string(&p, "definition policy")?;
        FullResultDefinitionPolicy::from_json(&parse_json_strict(&raw)?)
    };
    let load_gp = |p_opt: Option<PathBuf>| -> Result<GatePolicy, String> {
        let p = p_opt.ok_or("--gate-policy <path> is required")?;
        let raw = read_non_symlink_string(&p, "gate policy")?;
        GatePolicy::from_json(&parse_json_strict(&raw)?)
    };

    match sub {
        "definition-digest" => {
            let rev = revision.ok_or("--revision <40hex> is required")?;
            let dp = load_dp(def_policy_path)?;
            let digest = compute_definition_digest(&repo_root, &rev, &dp)?;
            if json_out {
                let mut m = BTreeMap::new();
                jput_str(&mut m, "revision", rev);
                jput_str(&mut m, "definition_sha256", digest);
                println!("{}", JsonValue::Object(m).to_compact_json());
            } else {
                println!("{digest}");
            }
            Ok(())
        }
        "produce" => {
            if plan_inline.is_some() && plan_file.is_some() {
                return Err("--plan and --plan-file are mutually exclusive".to_string());
            }
            if needs_inline.is_some() && needs_file.is_some() {
                return Err("--needs and --needs-file are mutually exclusive".to_string());
            }
            let plan_raw = match (&plan_inline, &plan_file) {
                (Some(s), None) => s.clone(),
                (None, Some(p)) => read_non_symlink_string(p, "plan file")?,
                _ => return Err("one of --plan or --plan-file is required".to_string()),
            };
            let needs_raw = match (&needs_inline, &needs_file) {
                (Some(s), None) => s.clone(),
                (None, Some(p)) => read_non_symlink_string(p, "needs file")?,
                _ => return Err("one of --needs or --needs-file is required".to_string()),
            };
            let cfg_p = config_path.ok_or("--config <path> is required")?;
            let out_p = output_path.ok_or("--output <path> is required")?;
            let dp = load_dp(def_policy_path)?;
            let gp = load_gp(gate_policy_path)?;
            let plan_val = parse_json_strict(&plan_raw)?;
            let needs_val = parse_json_strict(&needs_raw)?;
            let cfg_val = parse_json_strict(&read_non_symlink_string(&cfg_p, "scope config")?)?;
            let cfg_obj = cfg_val
                .as_object()
                .ok_or("scope config must be a JSON object")?;
            let ctx_val = match context_file {
                Some(cp) => parse_json_strict(&read_non_symlink_string(&cp, "context file")?)?,
                None => load_context_from_env()?,
            };
            let receipt = make_full_receipt(
                &repo_root, &plan_val, &needs_val, cfg_obj, &ctx_val, &gp, &dp,
            )?;
            if let Some(parent) = out_p.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&out_p, format!("{}\n", receipt.to_pretty_json()))
                .map_err(|e| format!("cannot write receipt '{}': {e}", out_p.display()))?;
            let src = plan_val
                .as_object()
                .and_then(|o| o.get("source_sha"))
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            println!("Complete CI result recorded for {src}.");
            Ok(())
        }
        "verify-receipt" => {
            let rec_p = receipt_file.ok_or("--receipt-file <path> is required")?;
            let run_p = run_file.ok_or("--run-file <path> is required")?;
            let jobs_p = jobs_file.ok_or("--jobs-file <path> is required")?;
            let wf_p = workflows_file.ok_or("--workflows-file <path> is required")?;
            let cfg_p = config_path.ok_or("--config <path> is required")?;
            let src = source_sha.ok_or("--source <40hex> is required")?;
            let repo = repository.ok_or("--repository <owner/repo> is required")?;
            let dp = load_dp(def_policy_path)?;
            let gp = load_gp(gate_policy_path)?;

            let receipt_val = parse_json_strict(&read_non_symlink_string(&rec_p, "receipt file")?)?;
            let run_val = parse_json_strict(&read_non_symlink_string(&run_p, "run file")?)?;
            let jobs_val = parse_json_strict(&read_non_symlink_string(&jobs_p, "jobs file")?)?;
            let wf_val = parse_json_strict(&read_non_symlink_string(&wf_p, "workflows file")?)?;
            let wf_obj = wf_val
                .as_object()
                .ok_or("workflows file must be a JSON object")?;
            let mut valid_workflows = BTreeMap::new();
            for (k, v) in wf_obj {
                let wid = v
                    .as_int()
                    .filter(|&id| id >= 1)
                    .ok_or("workflow ID must be a positive integer")?;
                valid_workflows.insert(k.clone(), wid);
            }
            let cfg_val = parse_json_strict(&read_non_symlink_string(&cfg_p, "scope config")?)?;
            let cfg_obj = cfg_val
                .as_object()
                .ok_or("scope config must be a JSON object")?;

            let expected_digest = match digest_arg {
                Some(d) => d,
                None => {
                    let pol_sha = run_val
                        .as_object()
                        .and_then(|r| r.get("head_sha"))
                        .and_then(JsonValue::as_str)
                        .ok_or("run missing head_sha")?;
                    compute_definition_digest(&repo_root, pol_sha, &dp)?
                }
            };

            verify_full_receipt(&VerifyReceiptRequest {
                receipt: &receipt_val,
                run: &run_val,
                jobs: &jobs_val,
                source_sha: &src,
                repository: &repo,
                valid_workflows: &valid_workflows,
                config_obj: cfg_obj,
                expected_digest: &expected_digest,
                gp: &gp,
                dp: &dp,
            })?;
            if json_out {
                println!("{{\"verified\":true,\"source_sha\":\"{src}\"}}");
            } else {
                println!("ok: verified full result receipt for {src}");
            }
            Ok(())
        }
        "periodic-decision" => {
            let hist_p = history_file.ok_or("--history-file <path> is required")?;
            let ctx_p = context_file.ok_or("--context-file <path> is required")?;
            let now = now_iso.ok_or("--now <iso8601> is required")?;
            let dp = load_dp(def_policy_path)?;
            if let Some(ref d) = digest_arg
                && !is_hex64(d)
            {
                return Err("--digest must be a 64-character lowercase hex SHA-256".to_string());
            }
            let hist_val = parse_json_strict(&read_non_symlink_string(&hist_p, "history file")?)?;
            let ctx_val = parse_json_strict(&read_non_symlink_string(&ctx_p, "context file")?)?;
            let decision = evaluate_periodic_decision(
                &hist_val,
                &ctx_val,
                &PeriodicDecisionParams {
                    admission_schema: &dp.periodic_admission_schema,
                    receipt_schema: &dp.receipt_schema,
                    now_iso: &now,
                    digest: digest_arg.as_deref(),
                    workflow_id,
                    freshness_seconds: freshness_secs,
                },
            )?;
            if let Some(out_p) = output_path {
                fs::write(&out_p, format!("{}\n", decision.to_pretty_json()))
                    .map_err(|e| e.to_string())?;
            }
            if let Some(gh_out) = github_output_path {
                let dobj = decision.as_object().unwrap();
                let rf = dobj
                    .get("run_full")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                let rsn = dobj.get("reason").and_then(JsonValue::as_str).unwrap_or("");
                let mut existing = fs::read_to_string(&gh_out).unwrap_or_default();
                let _ = writeln!(existing, "run_full={rf}");
                let _ = writeln!(existing, "reason={rsn}");
                fs::write(&gh_out, existing).map_err(|e| e.to_string())?;
            }
            println!("{}", decision.to_compact_json());
            Ok(())
        }
        "periodic-health" => {
            let runs_p = runs_file.ok_or("--runs-file <path> is required")?;
            let now = now_iso.ok_or("--now <iso8601> is required")?;
            let runs_val = parse_json_strict(&read_non_symlink_string(&runs_p, "runs file")?)?;
            let obs_val = match observations_file {
                Some(p) => Some(parse_json_strict(&read_non_symlink_string(
                    &p,
                    "observations file",
                )?)?),
                None => None,
            };
            let cf_val = match control_failures_file {
                Some(p) => Some(parse_json_strict(&read_non_symlink_string(
                    &p,
                    "control failures file",
                )?)?),
                None => None,
            };
            let sso_val = match same_sha_obs_file {
                Some(p) => Some(parse_json_strict(&read_non_symlink_string(
                    &p,
                    "same-sha observations file",
                )?)?),
                None => None,
            };
            let report = evaluate_periodic_health(
                &runs_val,
                &PeriodicHealthParams {
                    now_iso: &now,
                    start_gap_secs,
                    run_budget_secs,
                    freshness_secs,
                    observations_val: obs_val.as_ref(),
                    control_failures_val: cf_val.as_ref(),
                    same_sha_obs_val: sso_val.as_ref(),
                },
            )?;
            println!("{}", report.to_compact_json());
            Ok(())
        }
        "main-fast-rotation" => {
            let base = base_sha.ok_or("--base <40hex> is required")?;
            let head = head_sha.ok_or("--head <40hex> is required")?;
            let dp = load_dp(def_policy_path)?;
            let files = classify_main_fast_rotation_files(&repo_root, &base, &head, &dp);
            let arr = JsonValue::Array(files.into_iter().map(JsonValue::Str).collect());
            println!("{}", arr.to_compact_json());
            Ok(())
        }
        other => Err(format!("unknown full-result subcommand '{other}'")),
    }
}
