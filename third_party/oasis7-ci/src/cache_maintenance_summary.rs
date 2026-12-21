//! Dormant dependency lineage helper and Markdown summary renderer for `cache-maintenance`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::cache_maintenance::{
    CacheEntry, MaintenancePolicy, format_with_commas, html_escape_cell, json_int_list_repr,
    parse_rust_key,
};
use crate::json_lite::JsonValue;

pub(crate) fn dormant_dependency_env_successors(
    recoveries: &[CacheEntry],
    policy: &MaintenancePolicy,
) -> BTreeMap<i64, CacheEntry> {
    let mut groups: BTreeMap<(String, String, String, String), Vec<&CacheEntry>> = BTreeMap::new();
    for entry in recoveries {
        if entry.ref_name != policy.main_ref || entry.size_in_bytes <= 0 {
            continue;
        }
        let Some(parts) = parse_rust_key(&entry.key) else {
            continue;
        };
        if !policy.dependency_platforms.contains_key(&parts.family) {
            continue;
        }
        groups
            .entry((
                parts.family,
                parts.platform,
                parts.arch,
                entry.version.clone(),
            ))
            .or_default()
            .push(entry);
    }
    let mut result = BTreeMap::new();
    for group in groups.values() {
        if group.len() < 2 {
            continue;
        }
        let unique_ts: BTreeSet<_> = group.iter().map(|e| e.created_ts).collect();
        if unique_ts.len() != group.len() {
            continue;
        }
        let successor = group
            .iter()
            .copied()
            .max_by_key(|e| e.created_ts)
            .expect("group has >= 2 entries");
        for entry in group {
            if entry.id == successor.id {
                continue;
            }
            let diff_secs = successor.created_ts.utc_seconds - entry.last_accessed_ts.utc_seconds;
            let grace = policy.dormant_dependency_env_grace_seconds;
            let meets_grace = if diff_secs > grace {
                true
            } else if diff_secs < grace {
                false
            } else {
                successor.created_ts.nanos >= entry.last_accessed_ts.nanos
            };
            if meets_grace {
                result.insert(entry.id, successor.clone());
            }
        }
    }
    result
}

fn get_i64(map: &BTreeMap<String, JsonValue>, key: &str) -> i64 {
    map.get(key).and_then(JsonValue::as_int).unwrap_or(0)
}

fn get_str<'a>(map: &'a BTreeMap<String, JsonValue>, key: &str) -> &'a str {
    map.get(key).and_then(JsonValue::as_str).unwrap_or("")
}

fn get_list_cell(map: &BTreeMap<String, JsonValue>, key: &str) -> String {
    match map.get(key) {
        Some(JsonValue::Array(arr)) => html_escape_cell(&json_int_list_repr(arr)),
        _ => "[]".to_string(),
    }
}

fn list_len(map: &BTreeMap<String, JsonValue>, key: &str) -> usize {
    map.get(key)
        .and_then(JsonValue::as_array)
        .map_or(0, <[JsonValue]>::len)
}

pub fn render_summary(report: &BTreeMap<String, JsonValue>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let recover = report
        .get("recover")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let bootstrap = report
        .get("bootstrap")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);

    lines.push("## CI cache storage".to_string());
    lines.push(String::new());
    lines.push(format!(
        "Mode: **{}**; status: **{}**.",
        get_str(report, "mode"),
        get_str(report, "status")
    ));
    lines.push(String::new());

    if recover {
        lines.push("Recovery uses existing complete main workspace anchors even when this run saved no new cache.".to_string());
        lines.push("Current-format groups target two generations; pressure may retire extra inactive copies or verified source ancestors while retaining a complete permanent successor.".to_string());
        lines.push("Current exact keys, ambiguous groups, incomplete uploads and observed activity remain protected.".to_string());
    } else if bootstrap {
        lines.push("Bootstrap prunes enumerated retired workspace formats and redundant compatible dependency snapshots.".to_string());
        lines.push("Every full compatibility prefix and cache version retains its newest complete recovery snapshot.".to_string());
        lines.push("Current workspace schemas and other dependency environments are preserved; ambiguous, concurrent and actively accessed entries are protected.".to_string());
    } else {
        lines.push(
            "Each anchored main workspace family targets two current-compatible generations."
                .to_string(),
        );
        lines.push("Current, previous compatible, concurrent and actively accessed caches take priority over these limits.".to_string());
        lines.push("Retired Rust namespaces require a complete main replacement with the same identity in both inventories.".to_string());
    }
    lines.push(String::new());
    lines.push("Allowlisted dependency namespaces retain one complete recovery per existing restore prefix and cache version.".to_string());
    lines.push("A later dependency snapshot is a fallback candidate, not a promise to contain all older dependencies.".to_string());
    lines.push(String::new());

    for (label, title) in [("before", "Before"), ("after", "After")] {
        match report.get(label).and_then(JsonValue::as_object) {
            None => {
                lines.push(format!("{title} inventory: unknown / not queried."));
                lines.push(String::new());
            }
            Some(inv) => {
                lines.push(format!("### {title} inventory"));
                lines.push(String::new());
                lines.push(format!(
                    "{} caches; **{} compressed bytes**.",
                    format_with_commas(get_i64(inv, "total_count")),
                    format_with_commas(get_i64(inv, "total_bytes"))
                ));
                lines.push(String::new());
                lines.push("| Family | Ref | Entries | Compressed bytes |".to_string());
                lines.push("| --- | --- | ---: | ---: |".to_string());
                if let Some(groups) = inv.get("groups").and_then(JsonValue::as_array) {
                    for g in groups.iter().filter_map(JsonValue::as_object) {
                        let mut row = String::new();
                        let _ = write!(
                            row,
                            "| {} | {} | {} | {} |",
                            html_escape_cell(get_str(g, "family")),
                            html_escape_cell(get_str(g, "ref")),
                            get_i64(g, "count"),
                            format_with_commas(get_i64(g, "bytes"))
                        );
                        lines.push(row);
                    }
                }
                lines.push(String::new());
            }
        }
    }

    if let Some(plan) = report.get("plan").and_then(JsonValue::as_object) {
        let empty = BTreeMap::new();
        let retired = plan
            .get("retired_namespaces")
            .and_then(JsonValue::as_object)
            .unwrap_or(&empty);
        let deps = plan
            .get("dependencies")
            .and_then(JsonValue::as_object)
            .unwrap_or(&empty);
        if recover {
            let rot = plan
                .get("rotation")
                .and_then(JsonValue::as_object)
                .unwrap_or(&empty);
            let ws = plan
                .get("workspace_recovery")
                .and_then(JsonValue::as_object)
                .unwrap_or(&empty);
            let anc_def = report
                .get("ancestry_deferred")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            lines.push(format!(
                "Dependency rotation headroom target: {} bytes; repository resident target: {} bytes.",
                format_with_commas(get_i64(rot, "dependency_headroom_target_bytes")),
                format_with_commas(get_i64(rot, "resident_target_bytes"))
            ));
            lines.push(String::new());
            lines.push(format!(
                "Planned remaining repository bytes: {}; planned headroom deficit: {} bytes.",
                format_with_commas(get_i64(rot, "projected_repository_bytes")),
                format_with_commas(get_i64(rot, "projected_headroom_deficit_bytes"))
            ));
            lines.push(String::new());
            lines.push(format!(
                "Explicit current keys: {}; workspace recovery IDs: {}; stable in both inventories: {}.",
                get_list_cell(plan, "current_keys"),
                get_list_cell(ws, "recovery_ids"),
                get_list_cell(report, "stable_workspace_recovery_ids")
            ));
            lines.push(String::new());
            lines.push(format!(
                "Ambiguous or incomplete workspace groups deferred: {}.",
                list_len(ws, "blocked_groups")
            ));
            lines.push(String::new());
            lines.push(format!(
                "Verified source-lineage retirements: {}; immutable-source requests: {}; unproven comparisons deferred: {}.",
                list_len(ws, "source_lineage"),
                get_i64(report, "ancestry_requests"),
                if anc_def { "True" } else { "False" }
            ));
            lines.push(String::new());
            lines.push("| Workspace family | Resident target | Planned remaining bytes | Protected excess |".to_string());
            lines.push("| --- | ---: | ---: | ---: |".to_string());
            if let Some(fams) = plan.get("families").and_then(JsonValue::as_object) {
                for (name, val) in fams {
                    if let Some(fv) = val.as_object() {
                        lines.push(format!(
                            "| {} | {} | {} | {} |",
                            html_escape_cell(name),
                            format_with_commas(get_i64(fv, "max_bytes")),
                            format_with_commas(get_i64(fv, "projected_bytes")),
                            format_with_commas(get_i64(fv, "protected_over_budget_bytes"))
                        ));
                    }
                }
            }
            lines.push(String::new());
            if let Some(obs) = report.get("rotation_after").and_then(JsonValue::as_object) {
                lines.push(format!(
                    "Observed remaining headroom: {} bytes; remaining target deficit: {} bytes.",
                    format_with_commas(get_i64(obs, "available_repository_bytes")),
                    format_with_commas(get_i64(obs, "headroom_deficit_bytes"))
                ));
                lines.push(String::new());
            }
        } else if bootstrap {
            let schemas = plan
                .get("retired_schemas")
                .and_then(JsonValue::as_object)
                .unwrap_or(&empty);
            lines.push(format!(
                "Retired workspace entries: {}; compressed bytes: {}; protected bytes: {}.",
                format_with_commas(get_i64(schemas, "managed_count")),
                format_with_commas(get_i64(schemas, "managed_bytes")),
                format_with_commas(get_i64(schemas, "protected_bytes"))
            ));
            lines.push(String::new());
            lines.push(format!(
                "Recovery snapshot IDs: {}; stable in both inventories: {}.",
                get_list_cell(schemas, "recovery_ids"),
                get_list_cell(report, "stable_recovery_ids")
            ));
            lines.push(String::new());
            lines.push(format!(
                "Ambiguous or incomplete retired groups deferred: {}.",
                list_len(schemas, "blocked_groups")
            ));
            lines.push(String::new());
        } else {
            lines.push(format!(
                "Explicit current keys: {}.",
                get_list_cell(plan, "current_keys")
            ));
            lines.push(String::new());
            lines.push(format!(
                "Unanchored families (no workspace deletions): {}.",
                get_list_cell(plan, "unanchored_families")
            ));
            lines.push(String::new());
            lines.push("| Anchored family | Resident byte target | Managed bytes | Protected bytes | Protected excess |".to_string());
            lines.push("| --- | ---: | ---: | ---: | ---: |".to_string());
            if let Some(fams) = plan.get("families").and_then(JsonValue::as_object) {
                for (name, val) in fams {
                    if let Some(fv) = val.as_object() {
                        lines.push(format!(
                            "| {} | {} | {} | {} | {} |",
                            html_escape_cell(name),
                            format_with_commas(get_i64(fv, "max_bytes")),
                            format_with_commas(get_i64(fv, "managed_bytes")),
                            format_with_commas(get_i64(fv, "protected_bytes")),
                            format_with_commas(get_i64(fv, "protected_over_budget_bytes"))
                        ));
                    }
                }
            }
            lines.push(String::new());
            lines.push(format!(
                "Anchored workspace bytes at planning: {}; protected: {}; protected excess: {}.",
                format_with_commas(get_i64(plan, "managed_bytes")),
                format_with_commas(get_i64(plan, "protected_bytes")),
                format_with_commas(get_i64(plan, "protected_over_budget_bytes"))
            ));
            lines.push(String::new());
        }

        lines.push(format!(
            "Activity protection starts at {}; unfinished repository runs: {}.",
            html_escape_cell(get_str(plan, "protection_started_at")),
            get_list_cell(plan, "active_run_ids")
        ));
        lines.push(String::new());
        lines.push(format!(
            "Dependency snapshots: {} entries, {} compressed bytes; protected bytes: {}; planned remaining bytes: {}.",
            format_with_commas(get_i64(deps, "managed_count")),
            format_with_commas(get_i64(deps, "managed_bytes")),
            format_with_commas(get_i64(deps, "protected_bytes")),
            format_with_commas(get_i64(deps, "projected_bytes"))
        ));
        lines.push(String::new());
        lines.push(format!(
            "Dependency recovery IDs: {}; stable in both inventories: {}; ambiguous or incomplete groups deferred: {}.",
            get_list_cell(deps, "recovery_ids"),
            get_list_cell(report, "stable_dependency_recovery_ids"),
            list_len(deps, "blocked_groups")
        ));
        lines.push(String::new());
        lines.push(format!(
            "Retired namespaces: {} entries, {} compressed bytes; protected IDs: {}; missing complete replacement families: {}.",
            format_with_commas(get_i64(retired, "managed_count")),
            format_with_commas(get_i64(retired, "managed_bytes")),
            get_list_cell(retired, "protected_ids"),
            get_list_cell(retired, "missing_replacements")
        ));
        lines.push(String::new());
        lines.push(format!(
            "Stable replacement IDs: {}.",
            get_list_cell(report, "stable_replacement_ids")
        ));
        lines.push(String::new());
        lines.push(format!(
            "Verified DELETE candidates: {}; confirmed deleted IDs: {}; already absent IDs: {}.",
            list_len(report, "delete_candidates"),
            get_list_cell(report, "deleted_ids"),
            get_list_cell(report, "already_absent_ids")
        ));
        lines.push(String::new());
        lines.push(format!(
            "Confirmed deleted IDs by category \u{2014} dependency: {}; workspace: {}; retired namespaces: {}.",
            get_list_cell(report, "deleted_dependency_ids"),
            get_list_cell(report, "deleted_workspace_ids"),
            get_list_cell(report, "deleted_namespace_ids")
        ));
        lines.push(String::new());
        lines.push("The complete plan and per-ID results are in the step log. Planned bytes are not measured reclamation.".to_string());
        lines.push(String::new());
    }

    lines.push(format!(
        "Active-run complete-inventory retries: {}.",
        get_i64(report, "active_run_inventory_retries")
    ));
    lines.push(String::new());
    if let Some(warnings) = report.get("warnings").and_then(JsonValue::as_array) {
        for w in warnings.iter().filter_map(JsonValue::as_str) {
            lines.push(format!("Warning: {}", html_escape_cell(w)));
            lines.push(String::new());
        }
    }
    lines.join("\n")
}
