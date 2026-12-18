//! Internal Cargo metadata, `cargo tree` depth-graph expansion, witness builder, and declarative
//! anchor/feature-unification rule helpers for `arch_check.rs` (`R1` zero business literals).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::process::Command;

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
        let features = po
            .get("features")
            .and_then(JsonValue::as_object)
            .map(|m| m.keys().cloned().collect())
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

pub(crate) fn evaluate_feature_unification_rule(
    repo_root: &Path,
    host: &str,
    packages: &[MetaPackage],
    member_indices: &[usize],
    rule_obj: &BTreeMap<String, JsonValue>,
) -> Result<Vec<JsonValue>, String> {
    let allowed_keys = [
        "key",
        "level",
        "upstream",
        "anchor_package",
        "min_normal_crates",
        "min_build_crates",
        "required_members",
        "representative_roots",
        "wasm_forbidden_crates",
    ];
    if rule_obj.keys().any(|k| !allowed_keys.contains(&k.as_str())) {
        return Err("invalid feature_unification_rules fields".to_string());
    }
    let key = rule_obj
        .get("key")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("invalid feature_unification_rules key")?;
    let upstream = rule_obj
        .get("upstream")
        .and_then(JsonValue::as_str)
        .ok_or("invalid feature_unification_rules upstream")?;
    verify_upstream_anchor(repo_root, upstream)?;
    let level = match rule_obj.get("level") {
        None => "error",
        Some(lv) => {
            let ls = lv
                .as_str()
                .ok_or("invalid feature_unification_rules level")?;
            if !matches!(ls, "error" | "warning") {
                return Err("invalid feature_unification_rules level".to_string());
            }
            ls
        }
    };
    let finding_status = if level == "warning" {
        "warning"
    } else {
        "violation"
    };
    let anchor_pkg = rule_obj
        .get("anchor_package")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or("missing anchor_package")?;
    let min_normal = match rule_obj.get("min_normal_crates") {
        None => 1,
        Some(v) => {
            let n = v.as_int().ok_or("invalid min_normal_crates")?;
            if n < 0 {
                return Err("invalid min_normal_crates".to_string());
            }
            n
        }
    };
    let min_build = match rule_obj.get("min_build_crates") {
        None => 0,
        Some(v) => {
            let n = v.as_int().ok_or("invalid min_build_crates")?;
            if n < 0 {
                return Err("invalid min_build_crates".to_string());
            }
            n
        }
    };
    let req_members = json_str_vec(rule_obj.get("required_members"))?;
    let wasm_forbidden: BTreeSet<String> = json_str_vec(rule_obj.get("wasm_forbidden_crates"))?
        .into_iter()
        .collect();
    let roots_arr = rule_obj
        .get("representative_roots")
        .and_then(JsonValue::as_array)
        .filter(|a| a.len() >= 2)
        .ok_or("feature_unification_rules requires at least two representative_roots")?;
    let mut rep_roots: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen_labels: BTreeSet<String> = BTreeSet::new();
    let allowed_root_keys = ["label", "cargo_args"];
    for rv in roots_arr {
        let ro = rv.as_object().ok_or("invalid representative_roots entry")?;
        if ro.keys().any(|k| !allowed_root_keys.contains(&k.as_str())) {
            return Err("invalid representative_roots entry fields".to_string());
        }
        let label = ro
            .get("label")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("missing representative_roots.label")?
            .to_string();
        if !seen_labels.insert(label.clone()) {
            return Err(format!("duplicate representative_roots.label: {label}"));
        }
        let args = json_str_vec(Some(
            ro.get("cargo_args")
                .ok_or("missing representative_roots.cargo_args")?,
        ))?;
        if args.is_empty() || args.iter().any(|a| a.trim().is_empty()) {
            return Err(
                "representative_roots.cargo_args must contain non-empty arguments".to_string(),
            );
        }
        rep_roots.push((label, args));
    }

    let member_names: BTreeSet<&str> = member_indices
        .iter()
        .map(|&idx| packages[idx].name.as_str())
        .collect();
    if req_members
        .iter()
        .any(|m| !member_names.contains(m.as_str()))
    {
        return Ok(Vec::new());
    }

    let make_ctx = || {
        let mut m = BTreeMap::new();
        jput(&mut m, "rule", JsonValue::Str(key.to_string()));
        jput_str(&mut m, "view", "source_rule");
        jput(&mut m, "level", JsonValue::Str(level.to_string()));
        jput(&mut m, "upstream", JsonValue::Str(upstream.to_string()));
        m
    };

    let query_tree = |extra_args: &[String], edges: &str, target: &str| {
        let mut cmd = vec![
            "cargo".to_string(),
            "tree".to_string(),
            "--locked".to_string(),
            "--offline".to_string(),
            "--target".to_string(),
            target.to_string(),
            "-e".to_string(),
            edges.to_string(),
            "--prefix".to_string(),
            "none".to_string(),
            "-f".to_string(),
            "{p}|{f}".to_string(),
        ];
        cmd.extend(extra_args.iter().cloned());
        let raw = run_vec_cmd(repo_root, &cmd)?;
        let mut resolved: BTreeMap<String, BTreeSet<Vec<String>>> = BTreeMap::new();
        for line in raw.lines() {
            let mut trimmed = line.trim();
            if let Some(stripped) = trimmed.strip_suffix(" (*)") {
                trimmed = stripped.trim();
            }
            let Some((pkg_part, feats_part)) = trimmed.rsplit_once('|') else {
                continue;
            };
            let pkg_clean = pkg_part.replace(" (proc-macro)", "");
            let pkg_clean = pkg_clean.trim();
            if pkg_clean.is_empty() {
                continue;
            }
            let mut fset: Vec<String> = feats_part
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            fset.sort();
            resolved
                .entry(pkg_clean.to_string())
                .or_default()
                .insert(fset);
        }
        Ok::<_, String>(resolved)
    };

    let anchor_args = vec!["-p".to_string(), anchor_pkg.to_string()];
    let anchor_normal = match query_tree(&anchor_args, "normal", host) {
        Ok(m) => m,
        Err(err) => {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput(&mut m, "reason", JsonValue::Str(err));
            return Ok(vec![JsonValue::Object(m)]);
        }
    };
    let anchor_nb = match query_tree(&anchor_args, "normal,build", host) {
        Ok(m) => m,
        Err(err) => {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput(&mut m, "reason", JsonValue::Str(err));
            return Ok(vec![JsonValue::Object(m)]);
        }
    };
    let normal_set: BTreeSet<String> = anchor_normal.keys().cloned().collect();
    let build_set: BTreeSet<String> = anchor_nb
        .keys()
        .filter(|k| !normal_set.contains(*k))
        .cloned()
        .collect();

    let mut root_normal = BTreeMap::new();
    let mut root_build = BTreeMap::new();
    for (lbl, rargs) in &rep_roots {
        root_normal.insert(lbl.clone(), query_tree(rargs, "normal", host)?);
        root_build.insert(lbl.clone(), query_tree(rargs, "normal,build", host)?);
    }
    let wasm_map = query_tree(&anchor_args, "normal", "wasm32-unknown-unknown")?;

    let mut findings = Vec::new();
    let baseline_lbl = &rep_roots[0].0;
    let mut compared_normal = 0i64;
    let mut compared_build = 0i64;

    for (edge_kind, closure, by_root, counter, min_req) in [
        (
            "normal",
            &normal_set,
            &root_normal,
            &mut compared_normal,
            min_normal,
        ),
        (
            "build",
            &build_set,
            &root_build,
            &mut compared_build,
            min_build,
        ),
    ] {
        if i64::try_from(closure.len()).unwrap_or(0) < min_req {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput_str(&mut m, "edge_kind", edge_kind.to_string());
            jput_str(
                &mut m,
                "reason",
                format!("empty {anchor_pkg} {edge_kind} transitive closure"),
            );
            findings.push(JsonValue::Object(m));
            continue;
        }
        let base_map = &by_root[baseline_lbl];
        for pkg_spec in closure {
            let Some(base_feats) = base_map.get(pkg_spec) else {
                let mut m = make_ctx();
                jput_str(&mut m, "status", "inspection_error");
                jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
                jput_str(
                    &mut m,
                    "reason",
                    format!(
                        "expected {edge_kind} crate `{pkg_spec}` missing from `{baseline_lbl}`"
                    ),
                );
                findings.push(JsonValue::Object(m));
                continue;
            };
            let mut pkg_compared = false;
            for (other_lbl, _) in &rep_roots[1..] {
                let obs_map = &by_root[other_lbl];
                let Some(obs_feats) = obs_map.get(pkg_spec) else {
                    let mut m = make_ctx();
                    jput_str(&mut m, "status", "inspection_error");
                    jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
                    jput_str(
                        &mut m,
                        "reason",
                        format!(
                            "expected {edge_kind} crate `{pkg_spec}` missing from `{other_lbl}`"
                        ),
                    );
                    findings.push(JsonValue::Object(m));
                    continue;
                };
                pkg_compared = true;
                if base_feats != obs_feats {
                    let mut m = make_ctx();
                    jput_str(&mut m, "status", finding_status);
                    jput_str(&mut m, "edge_kind", edge_kind.to_string());
                    jput_str(&mut m, "root_variant", other_lbl.clone());
                    jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
                    jput_str(
                        &mut m,
                        "reason",
                        format!(
                            "{edge_kind} transitive dependency `{pkg_spec}` resolved to different feature sets between `{baseline_lbl}` and `{other_lbl}`"
                        ),
                    );
                    findings.push(JsonValue::Object(m));
                }
            }
            if pkg_compared {
                *counter += 1;
            }
        }
    }

    for pkg_spec in wasm_map.keys() {
        let crate_name = pkg_spec.split(' ').next().unwrap_or(pkg_spec);
        if wasm_forbidden.contains(crate_name) {
            let mut m = make_ctx();
            jput_str(&mut m, "status", finding_status);
            jput_str(&mut m, "edge_kind", "wasm32-normal");
            jput(&mut m, "package", JsonValue::Str(pkg_spec.clone()));
            jput_str(
                &mut m,
                "reason",
                format!(
                    "forbidden native/heavy crate `{crate_name}` leaked into {anchor_pkg} wasm32-unknown-unknown closure"
                ),
            );
            findings.push(JsonValue::Object(m));
        }
    }

    if findings.is_empty() {
        let mut m = make_ctx();
        jput(&mut m, "status", JsonValue::Str("pass".to_string()));
        jput(
            &mut m,
            "checked_normal_crates",
            JsonValue::Int(compared_normal),
        );
        jput(
            &mut m,
            "checked_build_crates",
            JsonValue::Int(compared_build),
        );
        jput(
            &mut m,
            "checked_roots",
            JsonValue::Int(i64::try_from(rep_roots.len()).unwrap_or(0)),
        );
        Ok(vec![JsonValue::Object(m)])
    } else {
        Ok(findings)
    }
}
