//! Pure-`std` ISO-8601 timestamp arithmetic and periodic scheduling / health decision engines
//! for `oasis7-ci full-result` (`R1` domain-neutral).

use std::collections::{BTreeMap, BTreeSet};

use crate::arch_feature_policy::is_hex40;
use crate::json_lite::{JsonValue, jput, jput_str};

pub const CADENCE_SECONDS: i64 = 4 * 3600;
pub const SAME_SHA_FRESHNESS_SECONDS: i64 = 24 * 3600;

/// Parse an ISO-8601 / RFC 3339 timestamp with explicit timezone (`Z` or `[+-]HH:MM`)
/// into integer microseconds since the Unix epoch (`1970-01-01T00:00:00Z`).
pub fn parse_iso8601_micros(raw: &str) -> Result<i64, String> {
    let s = raw.trim();
    let Some((date_part, time_tz_part)) = s.split_once(['T', 't', ' ']) else {
        return Err(format!("invalid Actions timestamp '{raw}'"));
    };
    let dparts: Vec<&str> = date_part.split('-').collect();
    if dparts.len() != 3 || dparts[0].len() != 4 || dparts[1].len() != 2 || dparts[2].len() != 2 {
        return Err(format!("invalid Actions timestamp date '{raw}'"));
    }
    let year: i64 = dparts[0]
        .parse()
        .map_err(|_| format!("invalid year in '{raw}'"))?;
    let month: u32 = dparts[1]
        .parse()
        .map_err(|_| format!("invalid month in '{raw}'"))?;
    let day: u32 = dparts[2]
        .parse()
        .map_err(|_| format!("invalid day in '{raw}'"))?;

    let (time_part, tz_offset_secs) = if let Some(t) = time_tz_part.strip_suffix(['Z', 'z']) {
        (t, 0i64)
    } else if let Some(idx) = time_tz_part.rfind(['+', '-']) {
        let sign = if time_tz_part.as_bytes()[idx] == b'+' {
            1i64
        } else {
            -1i64
        };
        let tz_str = &time_tz_part[idx + 1..];
        let (hh_s, mm_s) = tz_str
            .split_once(':')
            .ok_or_else(|| format!("Actions timestamp has invalid timezone '{raw}'"))?;
        if hh_s.len() != 2 || mm_s.len() != 2 {
            return Err(format!("Actions timestamp has invalid timezone '{raw}'"));
        }
        let tz_h: i64 = hh_s
            .parse()
            .map_err(|_| format!("invalid tz hour in '{raw}'"))?;
        let tz_m: i64 = mm_s
            .parse()
            .map_err(|_| format!("invalid tz minute in '{raw}'"))?;
        if tz_h > 23 || tz_m > 59 {
            return Err(format!("out-of-range timezone in '{raw}'"));
        }
        (&time_tz_part[..idx], sign * (tz_h * 3600 + tz_m * 60))
    } else {
        return Err("Actions timestamp has no timezone".to_string());
    };

    let tparts: Vec<&str> = time_part.split(':').collect();
    if tparts.len() != 3 || tparts[0].len() != 2 || tparts[1].len() != 2 {
        return Err(format!("invalid time in '{raw}'"));
    }
    let hour: i64 = tparts[0]
        .parse()
        .map_err(|_| format!("invalid hour in '{raw}'"))?;
    let minute: i64 = tparts[1]
        .parse()
        .map_err(|_| format!("invalid minute in '{raw}'"))?;
    let (sec_s, frac_micros) = if let Some((ss, ff)) = tparts[2].split_once('.') {
        if ss.len() != 2 || ff.is_empty() || !ff.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid fractional seconds in '{raw}'"));
        }
        let mut padded = ff[..ff.len().min(6)].to_string();
        while padded.len() < 6 {
            padded.push('0');
        }
        let us: i64 = padded.parse().unwrap_or(0);
        (ss, us)
    } else {
        if tparts[2].len() != 2 {
            return Err(format!("invalid seconds in '{raw}'"));
        }
        (tparts[2], 0i64)
    };
    let second: i64 = sec_s
        .parse()
        .map_err(|_| format!("invalid second in '{raw}'"))?;
    if hour > 23 || minute > 59 || second > 59 {
        return Err(format!("out-of-range time in '{raw}'"));
    }
    let days = days_from_civil(year, month, day)
        .ok_or_else(|| format!("out-of-range calendar date in '{raw}'"))?;
    let utc_secs = days * 86_400 + hour * 3600 + minute * 60 + second - tz_offset_secs;
    Ok(utc_secs * 1_000_000 + frac_micros)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let max_d = days_in_month(year, month)?;
    if day < 1 || day > max_d {
        return None;
    }
    let m = i64::from(month);
    let d = i64::from(day);
    let y = year - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn opt_timestamp_field<'a>(
    obj: &'a BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<Option<&'a str>, String> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(Some)
            .ok_or_else(|| format!("invalid timestamp field '{key}'")),
    }
}

fn full_anchor_micros(item: &BTreeMap<String, JsonValue>) -> Result<i64, String> {
    let run = item
        .get("run")
        .and_then(JsonValue::as_object)
        .ok_or("periodic history item missing run object")?;
    let ts_str = if let Some(fs) = opt_timestamp_field(item, "full_started_at")? {
        fs
    } else if let Some(rs) = opt_timestamp_field(item, "reserved_at")? {
        rs
    } else {
        opt_timestamp_field(run, "created_at")?
            .ok_or("periodic history item missing anchor timestamp")?
    };
    parse_iso8601_micros(ts_str)
}

fn attempt_clock_micros(run: &BTreeMap<String, JsonValue>) -> Result<i64, String> {
    let mut best: Option<i64> = None;
    for key in ["created_at", "run_started_at", "updated_at"] {
        if let Some(s) = opt_timestamp_field(run, key)? {
            let us = parse_iso8601_micros(s)?;
            best = Some(best.map_or(us, |cur| cur.max(us)));
        }
    }
    best.ok_or_else(|| "run record missing created_at/updated_at timestamp".to_string())
}

fn receipt_matches_identity(
    receipt_opt: Option<&JsonValue>,
    expected_schema: &str,
    source_sha: &str,
    policy_sha: &str,
    digest: &str,
) -> bool {
    let Some(robj) = receipt_opt.and_then(JsonValue::as_object) else {
        return false;
    };
    if robj.get("schema").and_then(JsonValue::as_str) != Some(expected_schema)
        || robj.get("coverage_version").and_then(JsonValue::as_int) != Some(1)
        || robj.get("definition_sha256").and_then(JsonValue::as_str) != Some(digest)
    {
        return false;
    }
    let Some(plan) = robj.get("plan").and_then(JsonValue::as_object) else {
        return false;
    };
    let Some(ctx) = robj.get("context").and_then(JsonValue::as_object) else {
        return false;
    };
    match plan.get("bootstrap_full") {
        None | Some(JsonValue::Bool(false)) => {}
        _ => return false,
    }
    if plan.get("scope").and_then(JsonValue::as_str) != Some("explicit-full") {
        return false;
    }
    plan.get("source_sha").and_then(JsonValue::as_str) == Some(source_sha)
        && plan.get("tested_sha").and_then(JsonValue::as_str) == Some(source_sha)
        && plan.get("policy_sha").and_then(JsonValue::as_str) == Some(policy_sha)
        && ctx.get("workflow_sha").and_then(JsonValue::as_str) == Some(policy_sha)
}

pub struct PeriodicDecisionParams<'a> {
    pub admission_schema: &'a str,
    pub receipt_schema: &'a str,
    pub now_iso: &'a str,
    pub digest: Option<&'a str>,
    pub workflow_id: Option<i64>,
    pub freshness_seconds: i64,
}

pub fn evaluate_periodic_decision(
    history_val: &JsonValue,
    context_val: &JsonValue,
    params: &PeriodicDecisionParams<'_>,
) -> Result<JsonValue, String> {
    if params.freshness_seconds < 0 {
        return Err("freshness_seconds must be non-negative".to_string());
    }
    let now_us = parse_iso8601_micros(params.now_iso)?;
    let history_arr = history_val
        .as_array()
        .ok_or("periodic history must be a JSON array")?;
    let context_obj = context_val
        .as_object()
        .ok_or("periodic admission context must be a JSON object")?;

    let mut full_items: Vec<(&BTreeMap<String, JsonValue>, i64)> = Vec::new();
    let mut active_ids: BTreeSet<i64> = BTreeSet::new();
    let mut control_failure_ids: BTreeSet<i64> = BTreeSet::new();

    for item_val in history_arr {
        let item = item_val
            .as_object()
            .ok_or("periodic history entry must be an object")?;
        let kind = item
            .get("kind")
            .and_then(JsonValue::as_str)
            .ok_or("periodic history entry missing kind")?;
        let run = item
            .get("run")
            .and_then(JsonValue::as_object)
            .ok_or("periodic history entry missing run")?;
        let run_id = run
            .get("id")
            .and_then(JsonValue::as_int)
            .filter(|&id| id >= 1)
            .ok_or("periodic history run missing positive id")?;
        match kind {
            "control_failure" => {
                control_failure_ids.insert(run_id);
            }
            "full" => {
                let anchor_us = full_anchor_micros(item)?;
                let status = run
                    .get("status")
                    .and_then(JsonValue::as_str)
                    .ok_or("periodic history run missing status")?;
                if status != "completed" {
                    active_ids.insert(run_id);
                }
                full_items.push((item, anchor_us));
            }
            "observation" => {}
            other => return Err(format!("unknown periodic history kind '{other}'")),
        }
    }

    full_items.sort_by_key(|(_, us)| *us);
    let previous = full_items.last().copied();
    let gap_secs: Option<i64> = match previous {
        None => None,
        Some((_, prev_us)) => {
            let delta_us = now_us - prev_us;
            if delta_us < 0 {
                return Err("periodic full start is in the future".to_string());
            }
            Some(delta_us / 1_000_000)
        }
    };

    let due = gap_secs.is_none_or(|g| g >= CADENCE_SECONDS);
    let mut run_full = due && active_ids.is_empty();
    let mut reason = if !active_ids.is_empty() {
        "full_active"
    } else if due {
        "due"
    } else {
        "not_due"
    };

    let mut extra_identity: Option<JsonValue> = None;
    let mut emit_freshness = false;

    let source_sha = context_obj.get("source_sha").and_then(JsonValue::as_str);
    let policy_sha = context_obj.get("workflow_sha").and_then(JsonValue::as_str);

    if run_full
        && let (Some(digest), Some((prev_item, _)), Some(src_sha), Some(pol_sha)) =
            (params.digest, previous, source_sha, policy_sha)
    {
        if !is_hex40(src_sha) || !is_hex40(pol_sha) {
            return Err("invalid source_sha or workflow_sha in periodic context".to_string());
        }
        let prev_run = prev_item.get("run").and_then(JsonValue::as_object).unwrap();
        let prev_wf_id = prev_run.get("workflow_id").and_then(JsonValue::as_int);
        let wf_matches = params.workflow_id.is_none_or(|wid| prev_wf_id == Some(wid));
        if prev_run.get("head_sha").and_then(JsonValue::as_str) == Some(src_sha) && wf_matches {
            let eff_wf_id = params.workflow_id.or(prev_wf_id);
            let mut id_map = BTreeMap::new();
            jput_str(&mut id_map, "source_sha", src_sha.to_string());
            jput_str(&mut id_map, "policy_sha", pol_sha.to_string());
            jput_str(&mut id_map, "definition_sha256", digest.to_string());
            jput(
                &mut id_map,
                "workflow_id",
                eff_wf_id.map_or(JsonValue::Null, JsonValue::Int),
            );
            let identity_obj = JsonValue::Object(id_map);

            let prev_ok = match prev_item.get("successful") {
                None | Some(JsonValue::Null) => false,
                Some(v) => v
                    .as_bool()
                    .ok_or("periodic history 'successful' must be a boolean")?,
            };
            if prev_ok
                && gap_secs.is_some_and(|g| g <= params.freshness_seconds)
                && receipt_matches_identity(
                    prev_item.get("receipt"),
                    params.receipt_schema,
                    src_sha,
                    pol_sha,
                    digest,
                )
            {
                run_full = false;
                reason = "same_sha_verified";
                extra_identity = Some(identity_obj);
                emit_freshness = true;
            } else if prev_run.get("status").and_then(JsonValue::as_str) == Some("completed")
                && !prev_ok
            {
                let mut consecutive_failures = 0usize;
                for (cand_item, _) in full_items.iter().rev() {
                    let crun = cand_item.get("run").and_then(JsonValue::as_object).unwrap();
                    let cok = cand_item
                        .get("successful")
                        .and_then(JsonValue::as_bool)
                        .unwrap_or(false);
                    if crun.get("status").and_then(JsonValue::as_str) != Some("completed") || cok {
                        break;
                    }
                    if crun.get("head_sha").and_then(JsonValue::as_str) != Some(src_sha)
                        || (eff_wf_id.is_some()
                            && crun.get("workflow_id").and_then(JsonValue::as_int) != eff_wf_id)
                    {
                        break;
                    }
                    consecutive_failures += 1;
                }
                let fkind = match prev_item.get("failure_kind") {
                    None | Some(JsonValue::Null) => "deterministic",
                    Some(v) => v
                        .as_str()
                        .ok_or("periodic history failure_kind must be a string")?,
                };
                if fkind == "deterministic" {
                    run_full = false;
                    reason = "deterministic_failure_circuit_break";
                    extra_identity = Some(identity_obj);
                } else if fkind == "transient" {
                    if consecutive_failures >= 2 {
                        run_full = false;
                        reason = "transient_failure_circuit_break";
                        extra_identity = Some(identity_obj);
                    }
                } else {
                    return Err(format!("unknown periodic failure_kind '{fkind}'"));
                }
            }
        }
    }

    let prev_record = match previous {
        None => JsonValue::Null,
        Some((prev_item, _)) => {
            let pr = prev_item.get("run").and_then(JsonValue::as_object).unwrap();
            let mut rec = BTreeMap::new();
            for k in [
                "id",
                "run_attempt",
                "head_sha",
                "created_at",
                "status",
                "conclusion",
            ] {
                jput(&mut rec, k, pr.get(k).cloned().unwrap_or(JsonValue::Null));
            }
            jput(
                &mut rec,
                "full_started_at",
                prev_item
                    .get("full_started_at")
                    .cloned()
                    .unwrap_or(JsonValue::Null),
            );
            jput(
                &mut rec,
                "reserved_at",
                prev_item
                    .get("reserved_at")
                    .cloned()
                    .unwrap_or(JsonValue::Null),
            );
            JsonValue::Object(rec)
        }
    };

    let missed = match gap_secs {
        None => 0,
        Some(g) => (g / CADENCE_SECONDS - 1).max(0),
    };

    let mut out = BTreeMap::new();
    jput_str(&mut out, "schema", params.admission_schema.to_string());
    jput(&mut out, "context", context_val.clone());
    jput_str(&mut out, "observed_at", params.now_iso.to_string());
    jput(&mut out, "run_full", JsonValue::Bool(run_full));
    jput_str(&mut out, "reason", reason.to_string());
    jput(&mut out, "cadence_seconds", JsonValue::Int(CADENCE_SECONDS));
    jput(&mut out, "previous_full", prev_record);
    jput(
        &mut out,
        "active_full_run_ids",
        JsonValue::Array(active_ids.into_iter().map(JsonValue::Int).collect()),
    );
    jput(
        &mut out,
        "start_gap_seconds",
        gap_secs.map_or(JsonValue::Null, JsonValue::Int),
    );
    jput(&mut out, "missed_intervals", JsonValue::Int(missed));
    jput(
        &mut out,
        "control_failure_run_ids",
        JsonValue::Array(
            control_failure_ids
                .into_iter()
                .map(JsonValue::Int)
                .collect(),
        ),
    );
    if let Some(id_val) = extra_identity {
        jput(&mut out, "verification_identity", id_val);
    }
    if emit_freshness {
        jput(
            &mut out,
            "freshness_seconds",
            JsonValue::Int(params.freshness_seconds),
        );
    }
    Ok(JsonValue::Object(out))
}

pub struct PeriodicHealthParams<'a> {
    pub now_iso: &'a str,
    pub start_gap_secs: i64,
    pub run_budget_secs: i64,
    pub freshness_secs: i64,
    pub observations_val: Option<&'a JsonValue>,
    pub control_failures_val: Option<&'a JsonValue>,
    pub same_sha_obs_val: Option<&'a JsonValue>,
}

pub fn evaluate_periodic_health(
    runs_val: &JsonValue,
    params: &PeriodicHealthParams<'_>,
) -> Result<JsonValue, String> {
    let now_us = parse_iso8601_micros(params.now_iso)?;
    let runs_arr = runs_val.as_array().ok_or("runs must be a JSON array")?;
    let mut scheduled: Vec<&BTreeMap<String, JsonValue>> = Vec::new();
    for rv in runs_arr {
        let ro = rv.as_object().ok_or("run entry must be an object")?;
        if ro.get("head_branch").and_then(JsonValue::as_str) != Some("main") {
            continue;
        }
        let ev = ro.get("event").and_then(JsonValue::as_str);
        let trusted_manual = ev == Some("workflow_dispatch")
            && ro.get("_trusted_main_full").and_then(JsonValue::as_bool) == Some(true);
        if ev == Some("schedule") || trusted_manual {
            scheduled.push(ro);
        }
    }

    let mut started_runs: Vec<(&BTreeMap<String, JsonValue>, i64)> = Vec::new();
    let mut reserved_ids: Vec<JsonValue> = Vec::new();
    for r in &scheduled {
        let rid = r
            .get("id")
            .and_then(JsonValue::as_int)
            .filter(|&id| id >= 1)
            .ok_or("scheduled run missing positive id")?;
        let started_opt = if r.contains_key("_full_started_at") {
            opt_timestamp_field(r, "_full_started_at")?
        } else {
            opt_timestamp_field(r, "created_at")?
        };
        if let Some(ts) = started_opt {
            started_runs.push((*r, parse_iso8601_micros(ts)?));
        } else {
            reserved_ids.push(JsonValue::Int(rid));
        }
    }
    if started_runs.is_empty() {
        return Err("no scheduled full run; health is unknown".to_string());
    }
    started_runs.sort_by_key(|(_, us)| *us);
    let (latest, latest_us) = *started_runs.last().unwrap();
    let age_secs = (now_us - latest_us) / 1_000_000;

    let is_full_ok = |r: &BTreeMap<String, JsonValue>| -> Result<bool, String> {
        let full_flag = match r.get("_full_success") {
            None | Some(JsonValue::Null) => true,
            Some(v) => v.as_bool().ok_or("_full_success must be a boolean")?,
        };
        Ok(r.get("conclusion").and_then(JsonValue::as_str) == Some("success") && full_flag)
    };

    let mut completed: Vec<(&BTreeMap<String, JsonValue>, i64)> = Vec::new();
    for r in &scheduled {
        if r.get("status").and_then(JsonValue::as_str) == Some("completed") {
            let ts = opt_timestamp_field(r, "updated_at")?
                .or(opt_timestamp_field(r, "created_at")?)
                .ok_or("completed run missing updated_at/created_at")?;
            completed.push((*r, parse_iso8601_micros(ts)?));
        }
    }
    completed.sort_by_key(|(_, us)| *us);
    let terminal = completed.last().map(|(r, _)| *r);
    let mut successful: Option<&BTreeMap<String, JsonValue>> = None;
    for (r, _) in completed.iter().rev() {
        if is_full_ok(r)? {
            successful = Some(*r);
            break;
        }
    }

    let mut same_sha_fresh = false;
    if (0..=params.freshness_secs).contains(&age_secs)
        && latest.get("status").and_then(JsonValue::as_str) == Some("completed")
        && is_full_ok(latest)?
        && let Some(obs_raw) = params.same_sha_obs_val
    {
        let obs_arr = obs_raw
            .as_array()
            .ok_or("same_sha_observations must be a JSON array")?;
        for obs in obs_arr {
            let oobj = obs
                .as_object()
                .ok_or("same_sha_observation entry must be an object")?;
            let obs_run = oobj
                .get("run")
                .and_then(JsonValue::as_object)
                .unwrap_or(oobj);
            let dec = oobj
                .get("decision")
                .or_else(|| obs_run.get("_decision"))
                .and_then(JsonValue::as_object);
            let Some(dec) = dec else {
                continue;
            };
            if dec.get("reason").and_then(JsonValue::as_str) != Some("same_sha_verified")
                || obs_run.get("head_sha") != latest.get("head_sha")
                || obs_run.get("workflow_id") != latest.get("workflow_id")
            {
                continue;
            }
            let prev_id = dec
                .get("previous_full")
                .and_then(JsonValue::as_object)
                .and_then(|p| p.get("id"));
            if prev_id != latest.get("id") {
                continue;
            }
            let obs_at = dec
                .get("observed_at")
                .and_then(JsonValue::as_str)
                .ok_or("same_sha_verified decision missing observed_at")?;
            let obs_us = parse_iso8601_micros(obs_at)?;
            let obs_age = (now_us - obs_us) / 1_000_000;
            if (0..=params.start_gap_secs).contains(&obs_age) {
                same_sha_fresh = true;
                break;
            }
        }
    }

    let mut overdue_ids = Vec::new();
    for r in &scheduled {
        if r.get("status").and_then(JsonValue::as_str) == Some("completed") {
            continue;
        }
        let eff_start_str = if r.contains_key("_full_started_at") {
            opt_timestamp_field(r, "_full_started_at")?
        } else {
            opt_timestamp_field(r, "created_at")?
        }
        .or(opt_timestamp_field(r, "_reserved_at")?)
        .or(opt_timestamp_field(r, "created_at")?)
        .ok_or("scheduled run missing _full_started_at/_reserved_at/created_at")?;
        let eff_start_us = parse_iso8601_micros(eff_start_str)?;
        if now_us - eff_start_us > params.run_budget_secs * 1_000_000 {
            overdue_ids.push(JsonValue::Int(
                r.get("id").and_then(JsonValue::as_int).unwrap_or(0),
            ));
        }
    }

    let mut ctrl_failures: Vec<&BTreeMap<String, JsonValue>> = Vec::new();
    if let Some(cf_raw) = params.control_failures_val {
        let cf_arr = cf_raw
            .as_array()
            .ok_or("control_failures must be a JSON array")?;
        for cf in cf_arr {
            let co = cf
                .as_object()
                .ok_or("control failure entry must be an object")?;
            ctrl_failures.push(co);
        }
    }

    let mut obs_pool: Vec<&BTreeMap<String, JsonValue>> = Vec::new();
    if let Some(obs_raw) = params.observations_val {
        let oa = obs_raw
            .as_array()
            .ok_or("observations must be a JSON array")?;
        for item in oa {
            obs_pool.push(
                item.as_object()
                    .ok_or("observation entry must be an object")?,
            );
        }
    }
    if obs_pool.is_empty() {
        obs_pool.clone_from(&scheduled);
    }
    let mut latest_obs = obs_pool[0];
    let mut best_clock = attempt_clock_micros(latest_obs)?;
    for r in &obs_pool[1..] {
        let clk = attempt_clock_micros(r)?;
        if clk >= best_clock {
            best_clock = clk;
            latest_obs = *r;
        }
    }

    let make_rec =
        |r_opt: Option<&BTreeMap<String, JsonValue>>, include_start: bool| -> JsonValue {
            let Some(r) = r_opt else {
                return JsonValue::Null;
            };
            let mut m = BTreeMap::new();
            jput(
                &mut m,
                "run_id",
                r.get("id").cloned().unwrap_or(JsonValue::Null),
            );
            jput(
                &mut m,
                "source_sha",
                r.get("head_sha").cloned().unwrap_or(JsonValue::Null),
            );
            jput(
                &mut m,
                "created_at",
                r.get("created_at").cloned().unwrap_or(JsonValue::Null),
            );
            jput(
                &mut m,
                "updated_at",
                r.get("updated_at").cloned().unwrap_or(JsonValue::Null),
            );
            if include_start {
                let fs_val = if r.contains_key("_full_started_at") {
                    r.get("_full_started_at")
                        .cloned()
                        .unwrap_or(JsonValue::Null)
                } else {
                    r.get("created_at").cloned().unwrap_or(JsonValue::Null)
                };
                jput(&mut m, "full_started_at", fs_val);
            }
            jput(
                &mut m,
                "status",
                r.get("status").cloned().unwrap_or(JsonValue::Null),
            );
            jput(
                &mut m,
                "conclusion",
                r.get("conclusion").cloned().unwrap_or(JsonValue::Null),
            );
            JsonValue::Object(m)
        };

    let mut report = BTreeMap::new();
    jput(&mut report, "run_id", latest.get("id").cloned().unwrap());
    jput(
        &mut report,
        "status",
        latest.get("status").cloned().unwrap_or(JsonValue::Null),
    );
    jput(
        &mut report,
        "source_sha",
        latest.get("head_sha").cloned().unwrap_or(JsonValue::Null),
    );
    jput(&mut report, "latest_start", make_rec(Some(latest), true));
    jput(&mut report, "latest_terminal", make_rec(terminal, true));
    jput(
        &mut report,
        "last_successful_run",
        make_rec(successful, true),
    );
    let last_ok_sha = successful
        .and_then(|s| s.get("head_sha"))
        .cloned()
        .unwrap_or(JsonValue::Null);
    jput(&mut report, "last_successful_sha", last_ok_sha.clone());
    let mut range = BTreeMap::new();
    jput(&mut range, "base", last_ok_sha);
    jput(
        &mut range,
        "head",
        latest.get("head_sha").cloned().unwrap_or(JsonValue::Null),
    );
    jput(&mut report, "commit_range", JsonValue::Object(range));
    jput(&mut report, "start_age_seconds", JsonValue::Int(age_secs));
    jput(
        &mut report,
        "start_gap_budget_seconds",
        JsonValue::Int(params.start_gap_secs),
    );
    jput(
        &mut report,
        "execution_budget_seconds",
        JsonValue::Int(params.run_budget_secs),
    );
    jput(
        &mut report,
        "same_sha_verified",
        JsonValue::Bool(same_sha_fresh),
    );
    jput(
        &mut report,
        "freshness_budget_seconds",
        JsonValue::Int(params.freshness_secs),
    );
    jput(
        &mut report,
        "latest_observation",
        make_rec(Some(latest_obs), false),
    );
    jput(
        &mut report,
        "control_failure_run_ids",
        JsonValue::Array(
            ctrl_failures
                .iter()
                .map(|c| c.get("id").cloned().unwrap_or(JsonValue::Null))
                .collect(),
        ),
    );
    jput(
        &mut report,
        "reserved_full_run_ids",
        JsonValue::Array(reserved_ids),
    );
    let has_overdue = !overdue_ids.is_empty();
    jput(
        &mut report,
        "overdue_run_ids",
        JsonValue::Array(overdue_ids),
    );

    let report_val = JsonValue::Object(report);
    let fail = |msg: &str| -> Result<JsonValue, String> {
        Err(format!(
            "{msg}; schedule facts: {}",
            report_val.to_compact_json()
        ))
    };

    if age_secs < 0 || (age_secs > params.start_gap_secs && !same_sha_fresh) {
        return fail("scheduled full start is missing or stale");
    }
    if has_overdue {
        return fail("scheduled full exceeded its execution budget");
    }
    if latest.get("status").and_then(JsonValue::as_str) == Some("completed") && !is_full_ok(latest)?
    {
        return fail("latest scheduled full did not succeed");
    }
    let Some(ok_run) = successful else {
        return fail("no successful scheduled run in the observation window; health is unknown");
    };
    if let Some(term) = terminal
        && !is_full_ok(term)?
    {
        return fail(
            "last completed scheduled full did not succeed; the next run has not restored health",
        );
    }
    let ok_clock = attempt_clock_micros(ok_run)?;
    for cf in ctrl_failures {
        if attempt_clock_micros(cf)? > ok_clock {
            return fail(
                "periodic admission failed; a later complete full has not restored health",
            );
        }
    }
    Ok(report_val)
}
