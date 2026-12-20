//! CLI dispatcher and subcommand runner for `oasis7-ci execute-lane`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::execute_lane::{
    compute_required_arguments, compute_required_native_commands, load_distfs_clippy_commands,
    load_workspace_manifests, validate_ordinary_partition_selection,
};
use crate::execute_lane_formal::{
    ExecuteLanePolicy, append_formal_github_output, formal_plan_aggregate, formal_plan_selected,
    formal_shards,
};
use crate::execute_lane_validate::{
    resolve_ordinary_execution_contract, validate_fast_plan, validate_plan_identity,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};

fn load_json_obj(path: &Path, label: &str) -> Result<BTreeMap<String, JsonValue>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))?;
    parse_json_strict(&raw)?
        .as_object()
        .cloned()
        .ok_or_else(|| format!("{label} must be a JSON object"))
}

pub fn run_execute_lane_cli(args: &[String]) -> Result<String, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(
            "execute-lane requires a subcommand: formal-plan | shards | required-args".to_string(),
        );
    };
    let mut plan_file: Option<PathBuf> = None;
    let mut plan_inline: Option<String> = None;
    let mut scope_cfg_path: Option<PathBuf> = None;
    let mut lane_policy_path: Option<PathBuf> = None;
    let mut formal_cfg_path: Option<PathBuf> = None;
    let mut formal_auth_path: Option<PathBuf> = None;
    let mut github_output: Option<PathBuf> = None;
    let mut output_key = "run_formal_process".to_string();
    let mut needs_inline: Option<String> = None;
    let mut selected_flag: Option<bool> = None;
    let mut phase = "native".to_string();
    let mut ordinary_partition: Option<String> = None;
    let mut repo_root = PathBuf::from(".");
    let mut head_sha: Option<String> = None;
    let mut source_sha: Option<String> = None;
    let mut skip_identity_check = false;
    let mut json_out = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--plan-file" | "--plan" if sub != "formal-plan" || args[i] == "--plan-file" => {
                i += 1;
                plan_file = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --plan-file")?,
                ));
            }
            "--plan" => {
                i += 1;
                let v = args.get(i).ok_or("missing value for --plan")?;
                if v.trim_start().starts_with('{') {
                    plan_inline = Some(v.clone());
                } else {
                    plan_file = Some(PathBuf::from(v));
                }
            }
            "--plan-json" => {
                i += 1;
                plan_inline = Some(args.get(i).ok_or("missing JSON for --plan-json")?.clone());
            }
            "--config" => {
                i += 1;
                scope_cfg_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --config")?,
                ));
            }
            "--lane-policy" => {
                i += 1;
                lane_policy_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --lane-policy")?,
                ));
            }
            "--formal-config" => {
                i += 1;
                formal_cfg_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --formal-config")?,
                ));
            }
            "--formal-authority" => {
                i += 1;
                formal_auth_path = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --formal-authority")?,
                ));
            }
            "--github-output" => {
                i += 1;
                github_output = Some(PathBuf::from(
                    args.get(i).ok_or("missing path for --github-output")?,
                ));
            }
            "--output-key" => {
                i += 1;
                output_key = args.get(i).ok_or("missing value for --output-key")?.clone();
            }
            "--needs" => {
                i += 1;
                needs_inline = Some(args.get(i).ok_or("missing JSON for --needs")?.clone());
            }
            "--selected" => {
                i += 1;
                let s = args.get(i).ok_or("missing value for --selected")?;
                selected_flag = match s.as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => return Err("--selected must be 'true' or 'false'".to_string()),
                };
            }
            "--phase" => {
                i += 1;
                phase = args.get(i).ok_or("missing value for --phase")?.clone();
            }
            "--ordinary-partition" => {
                i += 1;
                ordinary_partition = Some(
                    args.get(i)
                        .ok_or("missing value for --ordinary-partition")?
                        .clone(),
                );
            }
            "--repo-root" => {
                i += 1;
                repo_root = PathBuf::from(args.get(i).ok_or("missing dir for --repo-root")?);
            }
            "--head-sha" => {
                i += 1;
                head_sha = Some(args.get(i).ok_or("missing value for --head-sha")?.clone());
            }
            "--source-sha" => {
                i += 1;
                source_sha = Some(args.get(i).ok_or("missing value for --source-sha")?.clone());
            }
            "--skip-identity-check" => skip_identity_check = true,
            "--json" => json_out = true,
            other => return Err(format!("unknown argument '{other}' for execute-lane {sub}")),
        }
        i += 1;
    }

    let policy = ExecuteLanePolicy::load(
        lane_policy_path
            .as_deref()
            .ok_or("--lane-policy <path> is required")?,
    )?;
    let plan_obj = if let Some(raw) = plan_inline {
        Some(
            parse_json_strict(&raw)?
                .as_object()
                .cloned()
                .ok_or("plan must be a JSON object")?,
        )
    } else if let Some(ref pf) = plan_file {
        Some(load_json_obj(pf, "plan")?)
    } else {
        None
    };

    if let Some(ref p) = plan_obj
        && sub != "formal-plan"
    {
        let scope_empty = BTreeMap::new();
        let sc = if let Some(ref sp) = scope_cfg_path {
            load_json_obj(sp, "scope config")?
        } else {
            scope_empty
        };
        let _ = resolve_ordinary_execution_contract(p, &policy)?;
        if validate_fast_plan(Some(p), &sc, &policy)?.is_none() {
            return Err("explicit execution plan must be versioned".to_string());
        }
    }

    match sub {
        "formal-plan" => {
            if let Some(raw_needs) = needs_inline {
                let sel = selected_flag.ok_or("missing --selected for formal-plan --needs")?;
                let needs_obj = parse_json_strict(&raw_needs)?
                    .as_object()
                    .cloned()
                    .ok_or("--needs must be a JSON object")?;
                let status = formal_plan_aggregate(sel, &needs_obj, &policy)?;
                if json_out {
                    let mut m = BTreeMap::new();
                    jput_str(&mut m, "status", status);
                    jput(&mut m, "selected", JsonValue::Bool(sel));
                    Ok(JsonValue::Object(m).to_pretty_json())
                } else {
                    Ok(status.to_string())
                }
            } else {
                let p = plan_obj
                    .as_ref()
                    .ok_or("formal-plan selection requires --plan or --plan-file")?;
                let sc = load_json_obj(
                    scope_cfg_path
                        .as_deref()
                        .ok_or("formal-plan selection requires --config")?,
                    "scope config",
                )?;
                let sel = formal_plan_selected(p, &sc, &policy)?;
                if let Some(ref go) = github_output {
                    append_formal_github_output(go, &output_key, sel)?;
                }
                if json_out {
                    let mut m = BTreeMap::new();
                    jput(&mut m, "selected", JsonValue::Bool(sel));
                    Ok(JsonValue::Object(m).to_pretty_json())
                } else {
                    Ok(format!(
                        "{output_key}={}",
                        if sel { "true" } else { "false" }
                    ))
                }
            }
        }
        "shards" => {
            let sc = match scope_cfg_path {
                Some(ref sp) => load_json_obj(sp, "scope config")?,
                None => BTreeMap::new(),
            };
            let validated = validate_fast_plan(plan_obj.as_ref(), &sc, &policy)?;
            let fc_path = formal_cfg_path
                .as_deref()
                .ok_or("shards requires --formal-config <suites.json>")?;
            let cand_fc = load_json_obj(fc_path, "Formal config")?;
            let trusted_fc = match formal_auth_path {
                Some(ref ap) => Some(load_json_obj(ap, "Formal authority")?),
                None => None,
            };
            let list = formal_shards(validated, &cand_fc, trusted_fc.as_ref(), &policy)?;
            let arr = JsonValue::Array(list.into_iter().map(JsonValue::Str).collect());
            Ok(arr.to_compact_json())
        }
        "required-args" => {
            let sc = load_json_obj(
                scope_cfg_path
                    .as_deref()
                    .ok_or("required-args requires --config <scope.json>")?,
                "scope config",
            )?;
            if !skip_identity_check {
                validate_plan_identity(
                    plan_obj.as_ref(),
                    &sc,
                    &policy,
                    &repo_root,
                    head_sha.as_deref(),
                    source_sha.as_deref(),
                )?;
            }
            match phase.as_str() {
                "partition" => {
                    let part = ordinary_partition
                        .as_deref()
                        .ok_or("partition validation requires --ordinary-partition")?;
                    validate_ordinary_partition_selection(plan_obj.as_ref(), part, &sc, &policy)?;
                    if json_out {
                        let mut m = BTreeMap::new();
                        jput(&mut m, "valid", JsonValue::Bool(true));
                        jput_str(&mut m, "ordinary_partition", part);
                        Ok(JsonValue::Object(m).to_pretty_json())
                    } else {
                        Ok(String::new())
                    }
                }
                "native-commands" => {
                    let cmds = compute_required_native_commands(
                        plan_obj.as_ref(),
                        &sc,
                        &policy,
                        &repo_root,
                    )?;
                    let j_cmds = JsonValue::Array(
                        cmds.into_iter()
                            .map(|c| JsonValue::Array(c.into_iter().map(JsonValue::Str).collect()))
                            .collect(),
                    );
                    Ok(j_cmds.to_compact_json())
                }
                "distfs-clippy-commands" => {
                    let manifests = load_workspace_manifests(&repo_root)?;
                    let cmds = load_distfs_clippy_commands(&sc, &policy, &repo_root, &manifests)?;
                    if json_out {
                        let j_cmds = JsonValue::Array(
                            cmds.into_iter()
                                .map(|c| {
                                    JsonValue::Array(c.into_iter().map(JsonValue::Str).collect())
                                })
                                .collect(),
                        );
                        Ok(j_cmds.to_compact_json())
                    } else {
                        Ok(cmds
                            .into_iter()
                            .map(|c| c.join(" "))
                            .collect::<Vec<_>>()
                            .join("\n"))
                    }
                }
                other => {
                    let args_out = compute_required_arguments(
                        other,
                        plan_obj.as_ref(),
                        &sc,
                        &policy,
                        &repo_root,
                    )?;
                    if json_out {
                        let mut m = BTreeMap::new();
                        jput(
                            &mut m,
                            "arguments",
                            JsonValue::Array(args_out.into_iter().map(JsonValue::Str).collect()),
                        );
                        Ok(JsonValue::Object(m).to_pretty_json())
                    } else {
                        Ok(args_out.join("\n"))
                    }
                }
            }
        }
        other => Err(format!("unknown execute-lane subcommand '{other}'")),
    }
}

pub fn cmd_execute_lane(args: &[String]) -> i32 {
    match run_execute_lane_cli(args) {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
            0
        }
        Err(err) => {
            eprintln!("ci-execute-lane: {err}");
            1
        }
    }
}
