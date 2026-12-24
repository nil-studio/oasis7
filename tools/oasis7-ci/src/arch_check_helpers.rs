//! Internal Cargo metadata, `cargo tree` depth-graph expansion, witness builder, and declarative
//! anchor/feature-unification rule helpers for `arch_check.rs` (`R1` zero business literals).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::arch_check::{MetaDep, MetaPackage, ResolvedEdge};
use crate::json_lite::{JsonValue, jput, jput_str};
use crate::rust_lexer::{
    TokenKind, extract_top_level_functions, json_str_vec, tokenize_rust_fragment,
    tokenize_rust_source, verify_upstream_anchor,
};

pub(crate) fn run_vec_cmd(cwd: &Path, argv: &[String]) -> Result<String, String> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .env("CARGO_TERM_COLOR", "never")
        .env_remove("RUSTC_WRAPPER");
    let out = cmd
        .output()
        .map_err(|e| format!("cannot execute {:?}: {e}", argv))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: String = stderr
            .chars()
            .rev()
            .take(8000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!("{:?}: {}", argv, tail.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("non-UTF-8 stdout from {:?}: {e}", argv))
}

pub(crate) fn str_slice_json(items: &[String]) -> JsonValue {
    JsonValue::Array(items.iter().cloned().map(JsonValue::Str).collect())
}

pub(crate) fn extract_metadata_packages(
    meta: &JsonValue,
) -> Result<(Vec<MetaPackage>, Vec<usize>), String> {
    let mobj = meta.as_object().ok_or("invalid cargo metadata")?;
    let ws_members: BTreeSet<String> = json_str_vec(mobj.get("workspace_members"))?
        .into_iter()
        .collect();
    let mut resolved_map: BTreeMap<String, Vec<ResolvedEdge>> = BTreeMap::new();
    if let Some(nodes) = mobj
        .get("resolve")
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("nodes"))
        .and_then(JsonValue::as_array)
    {
        for node_val in nodes {
            let Some(no) = node_val.as_object() else {
                continue;
            };
            let Some(nid) = no.get("id").and_then(JsonValue::as_str) else {
                continue;
            };
            let mut edges = Vec::new();
            if let Some(deps_arr) = no.get("deps").and_then(JsonValue::as_array) {
                for d_val in deps_arr {
                    let Some(do_map) = d_val.as_object() else {
                        continue;
                    };
                    let Some(dpkg) = do_map.get("pkg").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    let Some(dname) = do_map.get("name").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    let mut dks = Vec::new();
                    if let Some(dk_arr) = do_map.get("dep_kinds").and_then(JsonValue::as_array) {
                        for dk_val in dk_arr {
                            if let Some(dko) = dk_val.as_object() {
                                let k = match dko.get("kind") {
                                    None | Some(JsonValue::Null) => "normal".to_string(),
                                    Some(JsonValue::Str(s)) => s.clone(),
                                    _ => "normal".to_string(),
                                };
                                let t = dko
                                    .get("target")
                                    .and_then(JsonValue::as_str)
                                    .map(ToString::to_string);
                                dks.push((k, t));
                            }
                        }
                    }
                    edges.push(ResolvedEdge {
                        pkg: dpkg.to_string(),
                        name: dname.to_string(),
                        dep_kinds: dks,
                    });
                }
            }
            resolved_map.insert(nid.to_string(), edges);
        }
    }

    let pkg_arr = mobj
        .get("packages")
        .and_then(JsonValue::as_array)
        .ok_or("missing metadata packages")?;
    let mut packages = Vec::with_capacity(pkg_arr.len());
    let mut member_indices = Vec::new();

    for p_val in pkg_arr {
        let po = p_val.as_object().ok_or("invalid package entry")?;
        let id = po
            .get("id")
            .and_then(JsonValue::as_str)
            .ok_or("missing package id")?
            .to_string();
        let name = po
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or("missing package name")?
            .to_string();
        let version = po
            .get("version")
            .and_then(JsonValue::as_str)
            .ok_or("missing package version")?
            .to_string();
        let source = po
            .get("source")
            .and_then(JsonValue::as_str)
            .map(ToString::to_string);
        let manifest_path = po
            .get("manifest_path")
            .and_then(JsonValue::as_str)
            .ok_or("missing manifest_path")?
            .to_string();
        let features_obj = po.get("features").and_then(JsonValue::as_object);
        let features: BTreeSet<String> = features_obj.map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let default_feature_deps: BTreeSet<String> = features_obj
            .and_then(|m| m.get("default"))
            .and_then(JsonValue::as_array)
            .map(|a| a.iter().filter_map(JsonValue::as_str).map(ToString::to_string).collect())
            .unwrap_or_default();

        let mut has_lib_target = false;
        let mut has_bin_target = false;
        let mut is_proc_macro = false;
        if let Some(tgts) = po.get("targets").and_then(JsonValue::as_array) {
            for tv in tgts {
                if let Some(kinds) = tv
                    .as_object()
                    .and_then(|to| to.get("kind"))
                    .and_then(JsonValue::as_array)
                {
                    for kv in kinds {
                        if matches!(
                            kv.as_str(),
                            Some("lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro")
                        ) {
                            has_lib_target = true;
                        }
                        if kv.as_str() == Some("bin") {
                            has_bin_target = true;
                        }
                        if kv.as_str() == Some("proc-macro") {
                            is_proc_macro = true;
                        }
                    }
                }
            }
        }

        let mut deps = Vec::new();
        if let Some(d_arr) = po.get("dependencies").and_then(JsonValue::as_array) {
            for dv in d_arr {
                let Some(dmap) = dv.as_object() else {
                    continue;
                };
                let dname = dmap
                    .get("name")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string();
                let rename = dmap
                    .get("rename")
                    .and_then(JsonValue::as_str)
                    .map(ToString::to_string);
                let dsource = dmap
                    .get("source")
                    .and_then(JsonValue::as_str)
                    .map(ToString::to_string);
                let dpath = dmap
                    .get("path")
                    .and_then(JsonValue::as_str)
                    .map(ToString::to_string);
                let kind = match dmap.get("kind") {
                    None | Some(JsonValue::Null) => "normal".to_string(),
                    Some(JsonValue::Str(s)) => s.clone(),
                    _ => "normal".to_string(),
                };
                let target = dmap
                    .get("target")
                    .and_then(JsonValue::as_str)
                    .map(ToString::to_string);
                let optional = dmap
                    .get("optional")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                let uses_default_features = dmap
                    .get("uses_default_features")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(true);
                let dfeats = json_str_vec(dmap.get("features")).unwrap_or_default();
                deps.push(MetaDep {
                    name: dname,
                    rename,
                    source: dsource,
                    path: dpath,
                    kind,
                    target,
                    optional,
                    uses_default_features,
                    features: dfeats,
                });
            }
        }
        let resolved_deps = resolved_map.remove(&id).unwrap_or_default();
        let is_member = ws_members.contains(&id);
        let idx = packages.len();
        packages.push(MetaPackage {
            id,
            name,
            version,
            source,
            manifest_path,
            features,
            default_feature_deps,
            has_lib_target,
            has_bin_target,
            is_proc_macro,
            dependencies: deps,
            resolved_deps,
        });
        if is_member {
            member_indices.push(idx);
        }
    }
    Ok((packages, member_indices))
}

pub(crate) fn matches_identity(cond: &BTreeMap<String, JsonValue>, pkg: &MetaPackage) -> bool {
    for (k, v) in cond {
        match k.as_str() {
            "name" => {
                if v.as_str() != Some(pkg.name.as_str()) {
                    return false;
                }
            }
            "version" => {
                if v.as_str() != Some(pkg.version.as_str()) {
                    return false;
                }
            }
            "source" => match (v, &pkg.source) {
                (JsonValue::Null, None) => {}
                (JsonValue::Str(s1), Some(s2)) if s1 == s2 => {}
                _ => return false,
            },
            _ => return false,
        }
    }
    true
}

pub(crate) fn declared_identity<'a>(
    dep: &MetaDep,
    packages: &'a [MetaPackage],
) -> Vec<&'a MetaPackage> {
    packages
        .iter()
        .filter(|p| {
            if p.name != dep.name {
                return false;
            }
            if let Some(dp) = &dep.path {
                Path::new(&p.manifest_path).parent() == Some(Path::new(dp))
            } else if let Some(ds) = &dep.source {
                let lhs = ds.split('#').next().unwrap_or("");
                p.source
                    .as_deref()
                    .is_some_and(|ps| ps.split('#').next().unwrap_or("") == lhs)
            } else {
                true
            }
        })
        .collect()
}

pub(crate) fn resolved_declaration<'a>(
    parent: &MetaPackage,
    dep: &MetaDep,
    packages: &'a [MetaPackage],
) -> Vec<&'a MetaPackage> {
    let alias = dep.rename.as_deref().unwrap_or(&dep.name).replace('-', "_");
    let ids: BTreeSet<&str> = parent
        .resolved_deps
        .iter()
        .filter(|e| {
            e.name.replace('-', "_") == alias
                && e.dep_kinds
                    .iter()
                    .any(|(k, t)| k == &dep.kind && t == &dep.target)
        })
        .map(|e| e.pkg.as_str())
        .collect();
    declared_identity(dep, packages)
        .into_iter()
        .filter(|p| ids.contains(p.id.as_str()))
        .collect()
}

pub(crate) fn dep_location_json(pkg: &MetaPackage, dep: &MetaDep) -> JsonValue {
    let base_tbl = match dep.kind.as_str() {
        "build" => "build-dependencies",
        "dev" => "dev-dependencies",
        _ => "dependencies",
    };
    let table = match &dep.target {
        Some(t) => format!("target.{t}.{base_tbl}"),
        None => base_tbl.to_string(),
    };
    let alias = dep.rename.clone().unwrap_or_else(|| dep.name.clone());
    let mut m = BTreeMap::new();
    jput_str(&mut m, "manifest", pkg.manifest_path.clone());
    jput(&mut m, "table", JsonValue::Str(table));
    jput(&mut m, "alias", JsonValue::Str(alias));
    jput(&mut m, "kind", JsonValue::Str(dep.kind.clone()));
    jput(
        &mut m,
        "cfg",
        match &dep.target {
            Some(t) => JsonValue::Str(t.clone()),
            None => JsonValue::Null,
        },
    );
    jput(&mut m, "optional", JsonValue::Bool(dep.optional));
    jput(
        &mut m,
        "default_features",
        JsonValue::Bool(dep.uses_default_features),
    );
    jput(&mut m, "features", str_slice_json(&dep.features));
    JsonValue::Object(m)
}

pub(crate) type TreeNodeRow = (usize, Vec<usize>, Vec<String>);

pub(crate) fn parse_tree_nodes(
    output: &str,
    packages: &[MetaPackage],
) -> Result<Vec<TreeNodeRow>, String> {
    let mut stack: Vec<usize> = Vec::new();
    let mut nodes: Vec<TreeNodeRow> = Vec::new();

    for line in output.lines() {
        let Some((lhs, raw_feats)) = line.split_once('|') else {
            return Err(format!("unrecognized cargo tree output: {line:?}"));
        };
        let digit_len = lhs.bytes().take_while(u8::is_ascii_digit).count();
        if digit_len == 0 {
            return Err(format!("unrecognized cargo tree output: {line:?}"));
        }
        let depth: usize = lhs[..digit_len]
            .parse()
            .map_err(|_| format!("invalid Cargo depth in {line:?}"))?;
        let rest = &lhs[digit_len..];
        let Some((name, after_name)) = rest.split_once(" v") else {
            return Err(format!("unrecognized cargo tree output: {line:?}"));
        };
        let ver_end = after_name.find(' ').unwrap_or(after_name.len());
        let version = &after_name[..ver_end];
        let suffix = &after_name[ver_end..];

        let mut cands: Vec<usize> = packages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.name == name && p.version == version)
            .map(|(idx, _)| idx)
            .collect();
        if let Some((_, after_paren)) = suffix.split_once(" (")
            && let Some((loc, _)) = after_paren.split_once(')')
        {
            if loc.starts_with('/') || (loc.len() > 2 && loc.as_bytes()[1] == b':') {
                cands.retain(|&idx| {
                    Path::new(&packages[idx].manifest_path)
                        .parent()
                        .and_then(|p| p.to_str())
                        == Some(loc)
                });
            } else if loc.starts_with("http") || loc.starts_with("git") {
                let clean_loc = loc.split('#').next().unwrap_or(loc);
                cands.retain(|&idx| {
                    packages[idx]
                        .source
                        .as_deref()
                        .is_some_and(|s| s.contains(clean_loc))
                });
            }
        } else if cands.len() > 1 {
            cands.retain(|&idx| {
                matches!(
                    packages[idx].source.as_deref(),
                    Some(
                        "registry+https://github.com/rust-lang/crates.io-index"
                            | "sparse+https://index.crates.io/"
                    )
                )
            });
        }
        if cands.len() != 1 {
            return Err(format!("ambiguous or absent Cargo identity: {line}"));
        }
        if depth > stack.len() {
            return Err("invalid Cargo depth".to_string());
        }
        let pkg_idx = cands[0];
        stack.truncate(depth);
        stack.push(pkg_idx);
        let clean_feats = raw_feats.replace(" (*)", "");
        let feats: Vec<String> = clean_feats.split(',').map(ToString::to_string).collect();
        nodes.push((pkg_idx, stack.clone(), feats));
    }
    if nodes.is_empty() {
        return Err("empty Cargo graph".to_string());
    }
    Ok(nodes)
}

pub(crate) fn expanded_paths<F>(
    nodes: &[TreeNodeRow],
    skip_first: F,
) -> Vec<(usize, Vec<usize>, Vec<String>)>
where
    F: Fn(usize) -> bool,
{
    type NodeKey = (usize, Vec<String>);
    let mut stack: Vec<NodeKey> = Vec::new();
    let mut graph: BTreeMap<NodeKey, BTreeSet<NodeKey>> = BTreeMap::new();

    for (pkg_idx, path, feats) in nodes {
        let depth = path.len() - 1;
        let mut sorted_f = feats.clone();
        sorted_f.sort();
        let key = (*pkg_idx, sorted_f);
        if depth > 0 {
            graph
                .entry(stack[depth - 1].clone())
                .or_default()
                .insert(key.clone());
        }
        stack.truncate(depth);
        stack.push(key);
    }

    let mut start_f = nodes[0].2.clone();
    start_f.sort();
    let start: NodeKey = (nodes[0].0, start_f);
    let mut queue: VecDeque<(NodeKey, Vec<usize>)> = VecDeque::new();
    let mut seen: BTreeSet<NodeKey> = BTreeSet::new();
    seen.insert(start.clone());
    queue.push_back((start.clone(), vec![start.0]));

    let mut out = Vec::new();
    while let Some((node, path)) = queue.pop_front() {
        out.push((node.0, path.clone(), node.1.clone()));
        if let Some(children) = graph.get(&node) {
            for child in children {
                if node == start && skip_first(child.0) {
                    continue;
                }
                if seen.insert(child.clone()) {
                    let mut next_p = path.clone();
                    next_p.push(child.0);
                    queue.push_back((child.clone(), next_p));
                }
            }
        }
    }
    out
}

pub(crate) fn allowed_test_path(
    rule: &BTreeMap<String, JsonValue>,
    profile: &BTreeMap<String, JsonValue>,
    root_pkg: &MetaPackage,
    child_pkg: &MetaPackage,
) -> bool {
    if profile.get("mode").and_then(JsonValue::as_str) != Some("test") {
        return false;
    }
    let Some(te_arr) = rule.get("test_edges").and_then(JsonValue::as_array) else {
        return false;
    };
    let pid = profile.get("id").and_then(JsonValue::as_str).unwrap_or("");
    let ptgt = profile
        .get("target")
        .and_then(JsonValue::as_str)
        .unwrap_or("");

    for allow_val in te_arr {
        let Some(allow) = allow_val.as_object() else {
            continue;
        };
        let aprofs = json_str_vec(allow.get("profiles")).unwrap_or_default();
        if !aprofs.iter().any(|p| p == pid)
            || allow.get("target").and_then(JsonValue::as_str) != Some(ptgt)
        {
            continue;
        }
        let Some(aroot) = allow.get("root").and_then(JsonValue::as_object) else {
            continue;
        };
        let Some(adep) = allow.get("dependency").and_then(JsonValue::as_object) else {
            continue;
        };
        if !matches_identity(aroot, root_pkg) || !matches_identity(adep, child_pkg) {
            continue;
        }
        let allow_cfg = allow.get("cfg").and_then(JsonValue::as_str);
        let allow_df = allow
            .get("default_features")
            .and_then(JsonValue::as_bool)
            .unwrap_or(true);
        let mut allow_feats = json_str_vec(allow.get("features")).unwrap_or_default();
        allow_feats.sort();

        for dep in &root_pkg.dependencies {
            if dep.name == child_pkg.name
                && dep.kind == "dev"
                && dep.target.as_deref() == allow_cfg
                && dep.uses_default_features == allow_df
            {
                let mut df = dep.features.clone();
                df.sort();
                if df == allow_feats {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn build_witness(
    path: &[usize],
    packages: &[MetaPackage],
    host: &str,
    target: &str,
) -> Result<JsonValue, String> {
    let mut result = Vec::new();
    let mut platform = target.to_string();
    for pair in path.windows(2) {
        let parent = &packages[pair[0]];
        let child = &packages[pair[1]];
        let matching_deps: Vec<&MetaDep> = parent
            .dependencies
            .iter()
            .filter(|d| {
                d.name == child.name
                    && !declared_identity(d, std::slice::from_ref(child)).is_empty()
            })
            .collect();
        if matching_deps.is_empty() {
            return Err(format!("cannot locate edge {} -> {}", parent.id, child.id));
        }
        let mut decls = Vec::new();
        let mut platforms = BTreeSet::new();
        for d in matching_deps {
            let JsonValue::Object(mut loc) = dep_location_json(parent, d) else {
                unreachable!()
            };
            let cp = if d.kind == "build" || child.is_proc_macro {
                host.to_string()
            } else {
                platform.clone()
            };
            platforms.insert(cp.clone());
            jput(&mut loc, "compile_platform", JsonValue::Str(cp));
            decls.push(JsonValue::Object(loc));
        }
        platform = if platforms.len() == 1 {
            platforms.into_iter().next().unwrap()
        } else {
            format!("host={host};target={target}")
        };
        let mut step = BTreeMap::new();
        jput(&mut step, "from", JsonValue::Str(parent.id.clone()));
        jput(&mut step, "to", JsonValue::Str(child.id.clone()));
        jput(&mut step, "declarations", JsonValue::Array(decls));
        jput(
            &mut step,
            "proc_macro",
            JsonValue::Bool(child.is_proc_macro),
        );
        result.push(JsonValue::Object(step));
    }
    Ok(JsonValue::Array(result))
}

pub(crate) fn evaluate_anchor_reference_rule(
    repo_root: &Path,
    rule_obj: &BTreeMap<String, JsonValue>,
) -> Result<Vec<JsonValue>, String> {
    let allowed_keys = [
        "key",
        "level",
        "upstream",
        "restricted_identifiers",
        "allowed_references",
    ];
    if rule_obj.keys().any(|k| !allowed_keys.contains(&k.as_str())) {
        return Err("invalid anchor_reference_rules fields".to_string());
    }
    let key = rule_obj
        .get("key")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("invalid anchor_reference_rules key")?;
    let upstream = rule_obj
        .get("upstream")
        .and_then(JsonValue::as_str)
        .ok_or("invalid anchor_reference_rules upstream")?;
    verify_upstream_anchor(repo_root, upstream)?;
    let level = match rule_obj.get("level") {
        None => "error",
        Some(lv) => {
            let ls = lv.as_str().ok_or("invalid anchor_reference_rules level")?;
            if !matches!(ls, "error" | "warning") {
                return Err("invalid anchor_reference_rules level".to_string());
            }
            ls
        }
    };
    let finding_status = if level == "warning" {
        "warning"
    } else {
        "violation"
    };
    let restricted_raw = rule_obj
        .get("restricted_identifiers")
        .ok_or("missing anchor_reference_rules restricted_identifiers")?;
    let restricted_vec = json_str_vec(Some(restricted_raw))?;
    if restricted_vec.is_empty() || restricted_vec.iter().any(|s| s.trim().is_empty()) {
        return Err("invalid anchor_reference_rules restricted_identifiers".to_string());
    }
    let restricted: BTreeSet<String> = restricted_vec.into_iter().collect();

    let mut allowed_by_file: BTreeMap<String, Vec<(Option<String>, String)>> = BTreeMap::new();
    let mut total_expected = 0usize;
    if let Some(ar_raw) = rule_obj.get("allowed_references") {
        let arr = ar_raw
            .as_array()
            .ok_or("allowed_references must be a list")?;
        let allowed_entry_keys = ["file", "function", "fragment"];
        for entry in arr {
            let eo = entry
                .as_object()
                .ok_or("invalid allowed_references entry")?;
            if eo.keys().any(|k| !allowed_entry_keys.contains(&k.as_str())) {
                return Err("invalid allowed_references entry fields".to_string());
            }
            let fpath = eo
                .get("file")
                .and_then(JsonValue::as_str)
                .filter(|s| {
                    !s.trim().is_empty()
                        && !s.starts_with('/')
                        && !s.contains('\\')
                        && !s.split('/').any(|p| p == "." || p == "..")
                })
                .ok_or("invalid allowed_references.file")?
                .to_string();
            let fn_opt = match eo.get("function") {
                None | Some(JsonValue::Null) => None,
                Some(fv) => Some(
                    fv.as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or("invalid allowed_references.function")?
                        .to_string(),
                ),
            };
            let frag = eo
                .get("fragment")
                .and_then(JsonValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or("missing allowed_references.fragment")?
                .to_string();
            allowed_by_file
                .entry(fpath)
                .or_default()
                .push((fn_opt, frag));
            total_expected += 1;
        }
    }

    let ls_out = run_vec_cmd(
        repo_root,
        &[
            "git".to_string(),
            "ls-files".to_string(),
            "-z".to_string(),
            "--cached".to_string(),
            "--others".to_string(),
            "--exclude-standard".to_string(),
            "--".to_string(),
            "*.rs".to_string(),
        ],
    )?;
    let rs_paths: BTreeSet<&str> = ls_out.split('\0').filter(|s| !s.is_empty()).collect();

    let make_ctx = || {
        let mut m = BTreeMap::new();
        jput(&mut m, "rule", JsonValue::Str(key.to_string()));
        jput_str(&mut m, "view", "source_rule");
        jput(&mut m, "level", JsonValue::Str(level.to_string()));
        jput(&mut m, "upstream", JsonValue::Str(upstream.to_string()));
        m
    };

    let mut findings = Vec::new();
    let mut active = false;
    let mut observed: BTreeSet<(String, usize)> = BTreeSet::new();

    for rel_path in rs_paths {
        let full = repo_root.join(rel_path);
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            return Err(format!("symlinked Rust source rejected: {rel_path}"));
        }
        if !meta.is_file() {
            continue;
        }
        let source = std::fs::read_to_string(&full)
            .map_err(|e| format!("cannot read Rust source '{rel_path}': {e}"))?;
        if !restricted.iter().any(|name| source.contains(name)) {
            continue;
        }
        let (tokens, closing) = tokenize_rust_source(&source)?;
        let values: Vec<&str> = tokens.iter().map(|t| t.normalized_ident()).collect();
        let refs: BTreeSet<usize> = tokens
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.kind == TokenKind::Identifier && restricted.contains(t.normalized_ident())
            })
            .map(|(idx, _)| idx)
            .collect();
        if refs.is_empty() {
            continue;
        }
        active = true;
        let mut permitted: BTreeSet<usize> = BTreeSet::new();
        if let Some(entries) = allowed_by_file.get(rel_path) {
            let fns = extract_top_level_functions(&tokens, &closing)?;
            for (index, (fn_opt, frag)) in entries.iter().enumerate() {
                let pat_toks = tokenize_rust_fragment(frag)?;
                let wanted: Vec<&str> = pat_toks.iter().map(|t| t.normalized_ident()).collect();
                let mut matches_pos = Vec::new();
                if !wanted.is_empty() && values.len() >= wanted.len() {
                    for i in 0..=(values.len() - wanted.len()) {
                        if values[i..i + wanted.len()] != wanted[..] {
                            continue;
                        }
                        if let Some(req_fn) = fn_opt
                            && !fns.iter().any(|f| {
                                &f.name == req_fn
                                    && f.brace_start < i
                                    && i + wanted.len() <= f.brace_end
                            })
                        {
                            continue;
                        }
                        matches_pos.push(i);
                    }
                }
                if matches_pos.len() != 1 {
                    let mut m = make_ctx();
                    jput_str(&mut m, "status", finding_status);
                    jput(&mut m, "file", JsonValue::Str(rel_path.to_string()));
                    jput_str(
                        &mut m,
                        "reason",
                        format!("expected exactly one reviewed reference: {}", frag.trim()),
                    );
                    findings.push(JsonValue::Object(m));
                    continue;
                }
                let start = matches_pos[0];
                for pos in start..(start + wanted.len()) {
                    if refs.contains(&pos) {
                        permitted.insert(pos);
                    }
                }
                observed.insert((rel_path.to_string(), index));
            }
        }
        for &unrev_idx in refs.difference(&permitted) {
            let mut m = make_ctx();
            jput_str(&mut m, "status", finding_status);
            jput(&mut m, "file", JsonValue::Str(rel_path.to_string()));
            jput(
                &mut m,
                "line",
                JsonValue::Int(i64::try_from(tokens[unrev_idx].line).unwrap_or(0)),
            );
            jput_str(&mut m, "construct", values[unrev_idx].to_string());
            jput_str(&mut m, "reason", "unreviewed trusted anchor reference");
            findings.push(JsonValue::Object(m));
        }
    }

    let any_target_exists = allowed_by_file.keys().any(|f| repo_root.join(f).exists());
    if !active && !any_target_exists {
        return Ok(Vec::new());
    }
    for (fpath, entries) in &allowed_by_file {
        for idx in 0..entries.len() {
            if !observed.contains(&(fpath.clone(), idx)) {
                let mut m = make_ctx();
                jput_str(&mut m, "status", finding_status);
                jput(&mut m, "file", JsonValue::Str(fpath.clone()));
                jput_str(&mut m, "reason", "missing reviewed anchor reference");
                findings.push(JsonValue::Object(m));
            }
        }
    }
    if findings.is_empty() {
        let mut m = make_ctx();
        jput(&mut m, "status", JsonValue::Str("pass".to_string()));
        jput(
            &mut m,
            "checked_references",
            JsonValue::Int(i64::try_from(total_expected).unwrap_or(0)),
        );
        Ok(vec![JsonValue::Object(m)])
    } else {
        Ok(findings)
    }
}

pub(crate) use crate::arch_check_feature_rules::evaluate_feature_unification_rule;

pub(crate) fn build_cargo_tree_command(
    pkg_name: &str,
    target: &str,
    def_feats: bool,
    pfeats: &[String],
    kinds: &[String],
    pmode: &str,
) -> Vec<String> {
    let mut cmd = vec![
        "cargo".to_string(),
        "tree".to_string(),
        "--offline".to_string(),
        "--locked".to_string(),
        "--package".to_string(),
        pkg_name.to_string(),
        "--target".to_string(),
        target.to_string(),
    ];
    if !def_feats {
        cmd.push("--no-default-features".to_string());
    }
    if !pfeats.is_empty() {
        cmd.push("--features".to_string());
        cmd.push(pfeats.join(","));
    }
    let mut edge_kinds = kinds.to_vec();
    if pmode == "test" && !edge_kinds.iter().any(|k| k == "dev") {
        edge_kinds.push("dev".to_string());
    }
    cmd.extend([
        "--edges".to_string(),
        edge_kinds.join(","),
        "--prefix".to_string(),
        "depth".to_string(),
        "--format".to_string(),
        "{p}|{f}".to_string(),
        "--charset".to_string(),
        "ascii".to_string(),
    ]);
    cmd
}

pub(crate) fn cargo_has_configured_build_target(repo_root: &Path) -> bool {
    if std::env::var_os("CARGO_BUILD_TARGET").is_some_and(|val| !val.is_empty()) {
        return true;
    }
    let mut candidates = Vec::new();
    let mut cur = Some(repo_root);
    while let Some(dir) = cur {
        candidates.push(dir.join(".cargo").join("config.toml"));
        candidates.push(dir.join(".cargo").join("config"));
        cur = dir.parent();
    }
    if let Some(cargo_home) = std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        let ch = std::path::PathBuf::from(cargo_home);
        candidates.push(ch.join("config.toml"));
        candidates.push(ch.join("config"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let ch = std::path::PathBuf::from(home).join(".cargo");
        candidates.push(ch.join("config.toml"));
        candidates.push(ch.join("config"));
    }
    for cfg_path in candidates {
        if !cfg_path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&cfg_path) else {
            return true; // fail-closed: unreadable config may set build.target
        };
        let Ok(parsed) = crate::toml_lite::parse_toml(&raw) else {
            return true; // fail-closed: unparseable config may set build.target
        };
        if parsed
            .get("build")
            .and_then(crate::toml_lite::TomlValue::as_table)
            .and_then(|tbl| tbl.get("target"))
            .is_some()
        {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_cargo_check_command(
    pkg_name: &str,
    target: &str,
    host: &str,
    def_feats: bool,
    pfeats: &[String],
    pmode: &str,
    has_lib_target: bool,
    has_bin_target: bool,
    cargo_build_target_set: bool,
) -> Vec<String> {
    let mut cmd = vec![
        "cargo".to_string(),
        "check".to_string(),
        "--offline".to_string(),
        "--locked".to_string(),
        "--package".to_string(),
        pkg_name.to_string(),
    ];
    // Omit redundant `--target <host>` when building for the host triple without an explicit
    // `CARGO_BUILD_TARGET` override so Cargo reuses the warm `target/debug/deps` cache instead
    // of recompiling all workspace and third-party dependencies into `target/<host>/debug/deps`.
    // Cross-target profiles (e.g. `wasm32-unknown-unknown`) always retain explicit `--target`.
    if target != host || cargo_build_target_set {
        cmd.push("--target".to_string());
        cmd.push(target.to_string());
    }
    if !def_feats {
        cmd.push("--no-default-features".to_string());
    }
    if !pfeats.is_empty() {
        cmd.push("--features".to_string());
        cmd.push(pfeats.join(","));
    }
    if pmode == "test" {
        cmd.push("--tests".to_string());
    } else if has_lib_target || !has_bin_target {
        cmd.push("--lib".to_string());
    } else {
        cmd.push("--bins".to_string());
    }
    cmd
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn canonical_build_dedup_key(
    pkg: &MetaPackage,
    target: &str,
    host: &str,
    def_feats: bool,
    pfeats: &[String],
    pmode: &str,
    cargo_build_target_set: bool,
) -> Vec<String> {
    let (eff_def, eff_feats): (bool, &[String]) = if !def_feats && !pkg.features.contains("default") {
        (true, pfeats)
    } else if !def_feats
        && !pkg.default_feature_deps.is_empty()
        && pfeats.iter().cloned().collect::<BTreeSet<_>>() == pkg.default_feature_deps
    {
        (true, &[])
    } else {
        (def_feats, pfeats)
    };
    build_cargo_check_command(
        &pkg.name, target, host, eff_def, eff_feats, pmode, pkg.has_lib_target, pkg.has_bin_target,
        cargo_build_target_set,
    )
}

pub(crate) fn prefetch_cargo_tree_commands(
    root: &Path,
    unique_cmds: BTreeSet<Vec<String>>,
) -> BTreeMap<Vec<String>, Result<String, String>> {
    let cmds: Vec<Vec<String>> = unique_cmds.into_iter().collect();
    if cmds.is_empty() {
        return BTreeMap::new();
    }
    let worker_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
        .min(cmds.len());
    if worker_count <= 1 {
        return cmds
            .into_iter()
            .map(|cmd| {
                let res = run_vec_cmd(root, &cmd);
                (cmd, res)
            })
            .collect();
    }
    let next_idx = AtomicUsize::new(0);
    let mut outputs: Vec<(Vec<String>, Result<String, String>)> = Vec::with_capacity(cmds.len());
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            handles.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= cmds.len() {
                        break;
                    }
                    let cmd = &cmds[idx];
                    let res = run_vec_cmd(root, cmd);
                    local.push((cmd.clone(), res));
                }
                local
            }));
        }
        for handle in handles {
            if let Ok(local) = handle.join() {
                outputs.extend(local);
            }
        }
    });
    outputs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::{
        MetaPackage, build_cargo_check_command, build_cargo_tree_command, canonical_build_dedup_key,
    };

    #[test]
    fn canonical_dedup_key_matches_default_equivalent_features() {
        let host = "x86_64-unknown-linux-gnu";
        let pkg = MetaPackage {
            id: "path+file:///tmp/pkg_a#0.1.0".into(),
            name: "pkg_a".into(),
            version: "0.1.0".into(),
            source: None,
            manifest_path: "/tmp/pkg_a/Cargo.toml".into(),
            features: ["default", "feat_a", "feat_b"].into_iter().map(Into::into).collect(),
            default_feature_deps: ["feat_a"].into_iter().map(Into::into).collect(),
            has_lib_target: true,
            has_bin_target: false,
            is_proc_macro: false,
            dependencies: Vec::new(),
            resolved_deps: Vec::new(),
        };
        let def = canonical_build_dedup_key(&pkg, host, host, true, &[], "production", false);
        let eq = canonical_build_dedup_key(&pkg, host, host, false, &["feat_a".into()], "production", false);
        let lw = canonical_build_dedup_key(&pkg, host, host, false, &[], "production", false);
        let ot = canonical_build_dedup_key(&pkg, host, host, false, &["feat_b".into()], "production", false);
        assert_eq!(def, eq);
        assert_ne!(def, lw);
        assert_ne!(def, ot);
    }

    #[test]
    fn cargo_check_omits_redundant_host_target_unless_override_set() {
        let host = "x86_64-unknown-linux-gnu";
        let feats = vec!["feat_a".to_string()];
        let host_cmd = build_cargo_check_command(
            "pkg_a",
            host,
            host,
            false,
            &feats,
            "production",
            true,
            false,
            false,
        );
        assert!(
            !host_cmd.iter().any(|a| a == "--target"),
            "host check should omit --target to reuse warm target/debug/deps: {host_cmd:?}"
        );
        assert_eq!(
            host_cmd,
            vec![
                "cargo",
                "check",
                "--offline",
                "--locked",
                "--package",
                "pkg_a",
                "--no-default-features",
                "--features",
                "feat_a",
                "--lib",
            ]
        );

        let override_cmd =
            build_cargo_check_command("pkg_a", host, host, true, &[], "test", true, false, true);
        assert!(
            override_cmd.windows(2).any(|w| w == ["--target", host]),
            "CARGO_BUILD_TARGET override must keep explicit --target: {override_cmd:?}"
        );
        assert_eq!(override_cmd.last().map(String::as_str), Some("--tests"));

        let wasm_cmd = build_cargo_check_command(
            "pkg_a",
            "wasm32-unknown-unknown",
            host,
            true,
            &[],
            "production",
            false,
            true,
            false,
        );
        assert!(
            wasm_cmd
                .windows(2)
                .any(|w| w == ["--target", "wasm32-unknown-unknown"]),
            "cross-target check must keep explicit --target: {wasm_cmd:?}"
        );
        assert_eq!(wasm_cmd.last().map(String::as_str), Some("--bins"));
    }

    #[test]
    fn cargo_tree_always_retains_explicit_target_and_dev_edges_for_test_mode() {
        let kinds = vec!["normal".to_string(), "build".to_string()];
        let cmd = build_cargo_tree_command(
            "pkg_a",
            "x86_64-unknown-linux-gnu",
            false,
            &[],
            &kinds,
            "test",
        );
        assert!(
            cmd.windows(2)
                .any(|w| w == ["--target", "x86_64-unknown-linux-gnu"])
        );
        assert!(cmd.windows(2).any(|w| w == ["--edges", "normal,build,dev"]));
    }

    #[test]
    fn configured_build_target_detects_workspace_cargo_config() {
        let tmp =
            std::env::temp_dir().join(format!("oasis7-ci-cargo-target-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join(".cargo")).expect("mkdir .cargo");
        std::fs::write(
            tmp.join(".cargo").join("config.toml"),
            "[build]\ntarget = \"aarch64-unknown-linux-gnu\"\n",
        )
        .expect("write config.toml");
        assert!(super::cargo_has_configured_build_target(&tmp));
        std::fs::write(
            tmp.join(".cargo").join("config.toml"),
            "[net]\noffline = true\n",
        )
        .expect("rewrite config.toml without build.target");
        assert!(!super::cargo_has_configured_build_target(&tmp));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
