//! Declarative architecture configuration schema validator (`R1` domain-neutral).

use super::*;

pub fn validate_architecture_config(config: &JsonValue) -> Result<(), String> {
    let obj = config.as_object().ok_or("invalid rule document")?;
    let allowed = [
        "revision",
        "rules",
        "feature_policy",
        "source_rules",
        "anchor_reference_rules",
        "feature_unification_rules",
    ];
    if !obj.contains_key("revision")
        || !obj.contains_key("rules")
        || obj.keys().any(|k| !allowed.contains(&k.as_str()))
        || obj.get("revision").and_then(JsonValue::as_int) != Some(ARCH_TOOL_VERSION)
    {
        return Err("invalid rule document".to_string());
    }
    let rules = obj
        .get("rules")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("invalid rule document")?;
    if let Some(fp) = obj.get("feature_policy") {
        let _ = parse_feature_policy_entries(fp)?;
    }

    let mut seen_keys = BTreeSet::new();
    if let Some(sr_val) = obj.get("source_rules") {
        let sr_arr = sr_val.as_array().ok_or("source_rules must be a list")?;
        let req = ["file", "key", "level", "owner", "upstream"];
        let opt = [
            "allowed_entries",
            "allowed_macros",
            "exceptions",
            "forbidden_calls",
            "forbidden_macros",
            "forbidden_methods",
            "forbidden_paths",
            "function_prefixes",
            "functions",
        ];
        for srule in sr_arr {
            let so = srule.as_object().ok_or("invalid source rule fields")?;
            if req.iter().any(|k| !so.contains_key(*k))
                || so
                    .keys()
                    .any(|k| !req.contains(&k.as_str()) && !opt.contains(&k.as_str()))
            {
                return Err("invalid source rule fields".to_string());
            }
            let k = so
                .get("key")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("duplicate or invalid source rule key")?;
            if !seen_keys.insert(k.to_string()) {
                return Err("duplicate or invalid source rule key".to_string());
            }
            let up = so
                .get("upstream")
                .and_then(JsonValue::as_str)
                .ok_or("source rule upstream must include path#anchor")?;
            if up.matches('#').count() != 1 {
                return Err("source rule upstream must include path#anchor".to_string());
            }
            let lvl = so
                .get("level")
                .and_then(JsonValue::as_str)
                .ok_or("invalid source rule level")?;
            if !matches!(lvl, "error" | "warning") {
                return Err("invalid source rule level".to_string());
            }
            let _ = so
                .get("file")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("invalid source rule file")?;
            let has_fns = so
                .get("functions")
                .and_then(JsonValue::as_array)
                .is_some_and(|a| !a.is_empty());
            let has_pfxs = so
                .get("function_prefixes")
                .and_then(JsonValue::as_array)
                .is_some_and(|a| !a.is_empty());
            if !has_fns && !has_pfxs {
                return Err("source rule must register functions or function_prefixes".to_string());
            }
            for lf in opt {
                if let Some(v) = so.get(lf)
                    && v.as_array().is_none()
                {
                    return Err(format!("source rule field must be a list: {lf}"));
                }
            }
        }
    }

    let rule_req = [
        "allows",
        "declaration_kinds",
        "exceptions",
        "forbidden",
        "key",
        "kinds",
        "profiles",
        "required_profiles",
        "roots",
        "upstream",
    ];
    let rule_opt = [
        "empty_default",
        "forbidden_feature_tokens",
        "test_edges",
        "test_kinds",
    ];
    for r_val in rules {
        let ro = r_val.as_object().ok_or("invalid rule fields")?;
        if rule_req.iter().any(|k| !ro.contains_key(*k))
            || ro
                .keys()
                .any(|k| !rule_req.contains(&k.as_str()) && !rule_opt.contains(&k.as_str()))
        {
            return Err("invalid rule fields".to_string());
        }
        let k = ro
            .get("key")
            .and_then(JsonValue::as_str)
            .ok_or("duplicate key or missing roots")?;
        let roots = ro
            .get("roots")
            .and_then(JsonValue::as_array)
            .filter(|a| !a.is_empty())
            .ok_or("duplicate key or missing roots")?;
        if !seen_keys.insert(k.to_string()) {
            return Err("duplicate key or missing roots".to_string());
        }
        let up = ro
            .get("upstream")
            .and_then(JsonValue::as_str)
            .ok_or("upstream must include path#anchor")?;
        if up.matches('#').count() != 1 {
            return Err("upstream must include path#anchor".to_string());
        }
        let forbidden = ro
            .get("forbidden")
            .and_then(JsonValue::as_array)
            .ok_or("invalid package identity")?;
        for ident in roots.iter().chain(forbidden.iter()) {
            let io = ident.as_object().ok_or("invalid package identity")?;
            if !io.contains_key("name")
                || io
                    .keys()
                    .any(|ik| !matches!(ik.as_str(), "name" | "version" | "source"))
            {
                return Err("invalid package identity".to_string());
            }
        }
        let kinds = json_str_vec(ro.get("kinds"))?;
        let decl_kinds = json_str_vec(ro.get("declaration_kinds"))?;
        for kl in [&kinds, &decl_kinds] {
            if kl
                .iter()
                .any(|x| !matches!(x.as_str(), "normal" | "build" | "dev"))
            {
                return Err("invalid edge kinds".to_string());
            }
        }
        let kinds_set: BTreeSet<&str> = kinds.iter().map(String::as_str).collect();
        if kinds_set != BTreeSet::from(["normal", "build"]) {
            return Err("production graph must contain exactly normal/build kinds".to_string());
        }
        if let Some(tk) = ro.get("test_kinds") {
            let tk_vec = json_str_vec(Some(tk))?;
            let tk_set: BTreeSet<&str> = tk_vec.iter().map(String::as_str).collect();
            if tk_set != BTreeSet::from(["normal", "build"])
                && tk_set != BTreeSet::from(["normal", "build", "dev"])
            {
                return Err("invalid test closure kinds".to_string());
            }
        }
        let req_profs = json_str_vec(ro.get("required_profiles"))?;
        let req_prof_set: BTreeSet<&str> = req_profs.iter().map(String::as_str).collect();
        if req_profs.is_empty() || req_prof_set.len() != req_profs.len() {
            return Err("invalid required profile registry".to_string());
        }
        if ro
            .get("exceptions")
            .and_then(JsonValue::as_array)
            .is_none_or(|a| !a.is_empty())
        {
            return Err("migration exceptions are not supported in revision 1".to_string());
        }
        let profiles = ro
            .get("profiles")
            .and_then(JsonValue::as_array)
            .ok_or("invalid profile fields")?;
        let mut prof_ids = BTreeSet::new();
        for p_val in profiles {
            let po = p_val.as_object().ok_or("invalid profile fields")?;
            let p_keys = ["default_features", "features", "id", "mode", "target"];
            if po.len() != 5 || p_keys.iter().any(|pk| !po.contains_key(*pk)) {
                return Err("invalid profile fields".to_string());
            }
            let pid = po
                .get("id")
                .and_then(JsonValue::as_str)
                .ok_or("invalid or duplicate profile")?;
            let ptgt = po
                .get("target")
                .and_then(JsonValue::as_str)
                .ok_or("invalid or duplicate profile")?;
            let pmode = po
                .get("mode")
                .and_then(JsonValue::as_str)
                .ok_or("invalid or duplicate profile")?;
            if !prof_ids.insert(pid.to_string())
                || ptgt == "all"
                || !matches!(pmode, "production" | "test")
            {
                return Err("invalid or duplicate profile".to_string());
            }
            if po
                .get("default_features")
                .and_then(JsonValue::as_bool)
                .is_none()
                || po.get("features").and_then(JsonValue::as_array).is_none()
            {
                return Err("invalid feature selection".to_string());
            }
        }
        if let Some(te_val) = ro.get("test_edges") {
            let te_arr = te_val.as_array().ok_or("invalid test edge allowance")?;
            let te_keys = [
                "cfg",
                "default_features",
                "dependency",
                "features",
                "kind",
                "profiles",
                "purpose",
                "root",
                "target",
                "upstream",
            ];
            for allow_val in te_arr {
                let ao = allow_val.as_object().ok_or("invalid test edge allowance")?;
                if ao.len() != te_keys.len() || te_keys.iter().any(|ak| !ao.contains_key(*ak)) {
                    return Err("invalid test edge allowance".to_string());
                }
                let purpose = ao.get("purpose").and_then(JsonValue::as_str).unwrap_or("");
                let aup = ao.get("upstream").and_then(JsonValue::as_str).unwrap_or("");
                if purpose.is_empty()
                    || !aup.contains('#')
                    || ao
                        .get("default_features")
                        .and_then(JsonValue::as_bool)
                        .is_none()
                    || ao.get("features").and_then(JsonValue::as_array).is_none()
                {
                    return Err("imprecise test edge allowance".to_string());
                }
                let akind = ao.get("kind").and_then(JsonValue::as_str).unwrap_or("");
                let atgt = ao.get("target").and_then(JsonValue::as_str).unwrap_or("");
                let aprofs = json_str_vec(ao.get("profiles"))?;
                if akind != "dev"
                    || atgt.is_empty()
                    || atgt == "all"
                    || aprofs.is_empty()
                    || aprofs.iter().any(|ap| !prof_ids.contains(ap))
                {
                    return Err(
                        "test edge allowance requires exact dev kind/target/profiles".to_string(),
                    );
                }
                for side in ["root", "dependency"] {
                    let so = ao
                        .get(side)
                        .and_then(JsonValue::as_object)
                        .ok_or("test allowance requires precise package source identity")?;
                    if !so.contains_key("name")
                        || !so.contains_key("source")
                        || so
                            .keys()
                            .any(|sk| !matches!(sk.as_str(), "name" | "source" | "version"))
                    {
                        return Err(
                            "test allowance requires precise package source identity".to_string()
                        );
                    }
                }
            }
        }
    }
    Ok(())
}
