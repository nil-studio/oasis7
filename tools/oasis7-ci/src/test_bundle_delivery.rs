//! Deterministic artifact delivery layout (`delivery-layout`), USTAR/gzip/zstd packer
//! (`pack-delivery`), and fail-closed verified unpacker (`unpack-delivery`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::Instant;

use crate::cache_archive_tar::{
    MAX_PAX_PATH_BYTES, TAR_BLOCKSIZE, TAR_RECORDSIZE, read_checked_tar_padding,
    read_exact_or_truncated, read_next_ustar_member, validate_zstd_single_frame,
    write_delivery_entry_headers, write_tar_padding, write_tar_record_termination,
};
use crate::cargo_target_fs::{
    batch_sha256_regular_files, file_stat_snapshot, next_staging_nonce, now_epoch_ns,
    parallel_map_try,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::sha256::sha256_hex;
use crate::test_bundle::{
    BundleCliArgs, MAX_BUNDLE_JSON_BYTES, apply_file_mode, emit_cli_json_result,
    ensure_real_directory, is_executable_mode, is_hex64, is_safe_token, jarr_strs,
    prepare_checked_output_path, resolve_checked_existing_path, stat_regular_file_size_and_mode,
    test_bundle_usage, validate_rel_bundle_path,
};
use crate::test_bundle_partition::{
    BinaryRecord, ParsedBundle, TestBundlePolicy, base_ordinary_items, load_manifest_plan_policy,
    load_plan_and_policy, resolve_effective_plan,
};
use crate::test_bundle_planner::compute_ordinary_partition_assignment;

const MAX_DELIVERY_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveCodec {
    Gzip,
    Zstd,
    Tar,
}

impl ArchiveCodec {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "gzip" | "gz" => Ok(Self::Gzip),
            "zstd" | "zst" => Ok(Self::Zstd),
            "tar" | "none" => Ok(Self::Tar),
            other => Err(format!(
                "unsupported archive codec '{other}' (expected gzip|zstd|tar)"
            )),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Gzip => "tar.gz",
            Self::Zstd => "tar.zst",
            Self::Tar => "tar",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::Zstd => "zstd",
            Self::Tar => "tar",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeliveryLayout {
    pub partitions: Vec<String>,
    pub diagnostic_only: bool,
    pub execution_items_count: usize,
    pub layout: BTreeMap<String, Vec<String>>,
    pub files: BTreeMap<String, BTreeMap<String, String>>,
}

impl DeliveryLayout {
    pub fn to_json_value(&self) -> JsonValue {
        let mut out = BTreeMap::new();
        jput(&mut out, "schema_version", JsonValue::Int(1));
        jput(
            &mut out,
            "diagnostic_only",
            JsonValue::Bool(self.diagnostic_only),
        );
        jput(
            &mut out,
            "partitions",
            jarr_strs(self.partitions.iter().cloned()),
        );
        jput(
            &mut out,
            "layout",
            JsonValue::Object(
                self.layout
                    .iter()
                    .map(|(r, b)| (r.clone(), jarr_strs(b.iter().cloned())))
                    .collect(),
            ),
        );
        jput(
            &mut out,
            "files",
            JsonValue::Object(
                self.files
                    .iter()
                    .map(|(r, fm)| {
                        (
                            r.clone(),
                            JsonValue::Object(
                                fm.iter()
                                    .map(|(p, s)| (p.clone(), JsonValue::Str(s.clone())))
                                    .collect(),
                            ),
                        )
                    })
                    .collect(),
            ),
        );
        JsonValue::Object(out)
    }
}

pub fn compute_delivery_layout(
    bundle: &ParsedBundle,
    plan_override: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
    diagnostic: bool,
) -> Result<DeliveryLayout, String> {
    if bundle
        .raw
        .get("ordinary_partition")
        .is_some_and(|v| !v.is_null())
    {
        return Err(
            "delivery layout requires a complete non-partitioned parent bundle".to_string(),
        );
    }
    let assignment = compute_ordinary_partition_assignment(bundle, plan_override, policy)?;
    if diagnostic && assignment.version != 1 {
        return Err("diagnostic delivery layout requires partition version 1".to_string());
    }

    let included: BTreeSet<String> = bundle.included_binaries.iter().cloned().collect();
    let mut per_owner_bins: BTreeMap<String, BTreeSet<String>> = assignment
        .owners
        .iter()
        .map(|o| (o.clone(), BTreeSet::new()))
        .collect();
    let mut ownership: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut harness_ownership: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for owner in &assignment.owners {
        let mut owned: BTreeSet<String> = assignment.buckets[owner]
            .iter()
            .map(|it| it.binary.clone())
            .collect();
        for bname in &owned {
            if !included.contains(bname) {
                return Err(format!(
                    "partition '{owner}' requires binary '{bname}' missing from included_binaries"
                ));
            }
            harness_ownership
                .entry(bname.clone())
                .or_default()
                .insert(owner.clone());
        }
        let mut queue: Vec<String> = owned.iter().cloned().collect();
        while let Some(cur) = queue.pop() {
            if let Some(deps) = policy.binary_dependencies.get(&cur) {
                for dep in deps.iter().filter(|d| owned.insert((*d).clone())) {
                    queue.push(dep.clone());
                }
            }
        }
        for bname in &owned {
            if !included.contains(bname) {
                return Err(format!(
                    "partition '{owner}' requires binary '{bname}' missing from included_binaries"
                ));
            }
            ownership
                .entry(bname.clone())
                .or_default()
                .insert(owner.clone());
        }
        per_owner_bins.insert(owner.clone(), owned);
    }

    let shared: BTreeSet<String> = ownership
        .iter()
        .filter(|(_, p)| p.len() > 1)
        .map(|(n, _)| n.clone())
        .collect();
    let shared_harnesses: BTreeSet<String> = harness_ownership
        .iter()
        .filter(|(_, p)| p.len() > 1)
        .map(|(n, _)| n.clone())
        .collect();
    if assignment.version == 1 {
        if !shared.is_empty() {
            return Err("v1 delivery layout forbids duplicate harness owners".to_string());
        }
    } else if assignment.universal {
        if assignment.env_requirements.is_some() {
            for (bname, assigned) in &harness_ownership {
                if let Some(allowed) = assignment.env_lanes.get(bname)
                    && !assigned.is_subset(allowed)
                {
                    return Err(format!(
                        "ordinary delivery binary '{bname}' violates authorized environment lanes"
                    ));
                }
            }
        }
        let expected_shared: BTreeSet<String> = assignment
            .split_lanes
            .iter()
            .filter(|(_, lanes)| lanes.len() > 1)
            .map(|(n, _)| n.clone())
            .collect();
        if shared_harnesses != expected_shared {
            return Err(
                "universal ordinary delivery must share exactly the multi-lane split batch targets"
                    .to_string(),
            );
        }
        for (n, el) in &assignment.split_lanes {
            if harness_ownership.get(n) != Some(el) {
                return Err(format!(
                    "universal ordinary delivery split binary '{n}' ownership mismatch"
                ));
            }
        }
        if shared_harnesses
            .iter()
            .any(|n| !bundle.binaries[n].ordinary)
        {
            return Err(
                "universal ordinary delivery shared binary must be an ordinary test target"
                    .to_string(),
            );
        }
    } else if policy.primary_runtime_target.is_some() {
        let runtime: BTreeSet<String> = included
            .iter()
            .filter(|n| policy.matches_primary_runtime(&bundle.binaries[*n]))
            .cloned()
            .collect();
        let owners_set: BTreeSet<String> = assignment.owners.iter().cloned().collect();
        if runtime.len() != 1
            || shared_harnesses != runtime
            || shared_harnesses
                .iter()
                .any(|n| harness_ownership.get(n) != Some(&owners_set))
        {
            return Err("ordinary delivery may share only the complete required primary runtime across all owners".to_string());
        }
    }

    let unowned: Vec<String> = included
        .iter()
        .filter(|n| !ownership.contains_key(*n))
        .cloned()
        .collect();
    let mut common_companions = BTreeSet::new();
    if assignment.version == 1 {
        common_companions.extend(unowned);
    } else {
        for name in unowned {
            let bin = &bundle.binaries[&name];
            if bin.unused_companion_executable {
                continue;
            }
            if policy.worker_companion_binary.as_deref() == Some(name.as_str()) {
                let consumers: BTreeSet<String> = if let Some(ref explicit_bins) =
                    policy.worker_consumer_binaries
                {
                    assignment
                        .owners
                        .iter()
                        .filter(|o| per_owner_bins[*o].iter().any(|b| explicit_bins.contains(b)))
                        .cloned()
                        .collect()
                } else if policy.worker_consumer_packages.is_empty() {
                    assignment.owners.iter().cloned().collect()
                } else {
                    assignment
                        .owners
                        .iter()
                        .filter(|o| {
                            per_owner_bins[*o].iter().any(|b| {
                                policy
                                    .worker_consumer_packages
                                    .contains(&bundle.binaries[b].package)
                            })
                        })
                        .cloned()
                        .collect()
                };
                if consumers.len() == 1 {
                    let target = consumers.into_iter().next().unwrap();
                    per_owner_bins.get_mut(&target).unwrap().insert(name);
                } else {
                    common_companions.insert(name);
                }
            } else if !policy.companion_prefix.is_empty()
                && name.starts_with(&policy.companion_prefix)
            {
                let mut consumers = BTreeSet::new();
                for owner in &assignment.owners {
                    for b in &per_owner_bins[owner] {
                        let br = &bundle.binaries[b];
                        if br.package == bin.package
                            && br.target_kind == ["test"]
                            && br
                                .cargo_bin_exe_deps
                                .as_ref()
                                .is_none_or(|d| d.contains(&bin.target))
                        {
                            consumers.insert(owner.clone());
                        }
                    }
                }
                if consumers.len() == 1 {
                    let target = consumers.into_iter().next().unwrap();
                    per_owner_bins.get_mut(&target).unwrap().insert(name);
                } else if consumers.is_empty() {
                    let lightest = assignment
                        .owners
                        .iter()
                        .min_by_key(|o| {
                            (
                                per_owner_bins[*o]
                                    .iter()
                                    .map(|b| bundle.binaries[b].bytes)
                                    .sum::<u64>(),
                                (*o).as_str(),
                            )
                        })
                        .unwrap()
                        .clone();
                    per_owner_bins.get_mut(&lightest).unwrap().insert(name);
                } else {
                    common_companions.insert(name);
                }
            } else {
                common_companions.insert(name);
            }
        }
    }

    let mut layout = BTreeMap::new();
    layout.insert(
        "common".to_string(),
        common_companions.union(&shared).cloned().collect(),
    );
    for owner in &assignment.owners {
        layout.insert(
            owner.clone(),
            per_owner_bins[owner].difference(&shared).cloned().collect(),
        );
    }

    let reserved = [
        "manifest.json",
        policy.receipt_names.0.as_str(),
        policy.receipt_names.1.as_str(),
    ];
    let mut files: BTreeMap<String, BTreeMap<String, String>> = layout
        .keys()
        .map(|k| (k.clone(), BTreeMap::new()))
        .collect();
    let mut seen_bin_paths = BTreeSet::new();

    for (role, bin_names) in &layout {
        let role_files = files.get_mut(role).unwrap();
        for bname in bin_names {
            let bin = &bundle.binaries[bname];
            validate_rel_bundle_path(&bin.path)?;
            if reserved.contains(&bin.path.as_str()) || !is_hex64(&bin.sha256) {
                return Err(format!("invalid delivery binary identity '{}'", bin.path));
            }
            if !seen_bin_paths.insert(bin.path.clone()) {
                return Err(format!(
                    "delivery binary path '{}' assigned to multiple roles",
                    bin.path
                ));
            }
            role_files.insert(bin.path.clone(), bin.sha256.clone());
        }
    }

    let common_files = files.get_mut("common").unwrap();
    for (res_path, res_sha) in bundle.libraries.iter().chain(bundle.extra_resources.iter()) {
        validate_rel_bundle_path(res_path)?;
        if reserved.contains(&res_path.as_str()) || !is_hex64(res_sha) {
            return Err(format!("invalid delivery resource identity '{res_path}'"));
        }
        if seen_bin_paths.contains(res_path) {
            return Err(format!(
                "delivery resource path '{res_path}' overlaps a binary path"
            ));
        }
        if common_files
            .get(res_path)
            .is_some_and(|prev| prev != res_sha)
        {
            return Err(format!(
                "conflicting delivery resource digest for '{res_path}'"
            ));
        }
        common_files.insert(res_path.clone(), res_sha.clone());
    }

    let exec_items = base_ordinary_items(
        bundle,
        resolve_effective_plan(bundle, plan_override)?,
        policy,
    )?
    .len();
    Ok(DeliveryLayout {
        partitions: assignment.owners,
        diagnostic_only: diagnostic,
        execution_items_count: exec_items,
        layout,
        files,
    })
}

#[path = "test_bundle_delivery_archive.rs"]
mod archive;
pub use archive::unpack_delivery_archives;
use archive::*;
pub(crate) use archive::{cmd_delivery_layout, cmd_pack_delivery, cmd_unpack_delivery};

pub fn pack_delivery_archives(
    bundle_dir: &Path,
    out_dir: &Path,
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
    codec: ArchiveCodec,
    diagnostic: bool,
) -> Result<JsonValue, String> {
    pack_delivery_archives_with_jobs(
        bundle_dir,
        out_dir,
        plan_file,
        policy_file,
        codec,
        diagnostic,
        None,
    )
}

pub fn pack_delivery_archives_with_jobs(
    bundle_dir: &Path,
    out_dir: &Path,
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
    codec: ArchiveCodec,
    diagnostic: bool,
    requested_jobs: Option<usize>,
) -> Result<JsonValue, String> {
    let ctx = load_manifest_plan_policy(
        None,
        Some(bundle_dir),
        plan_file,
        policy_file,
        "pack-delivery",
    )?;
    let (parsed_bundle, plan_obj, policy) = (ctx.bundle, ctx.plan, ctx.policy);
    let deliv = compute_delivery_layout(&parsed_bundle, plan_obj.as_ref(), &policy, diagnostic)?;
    let bin_by_path: BTreeMap<&str, &BinaryRecord> = parsed_bundle
        .binaries
        .values()
        .map(|b| (b.path.as_str(), b))
        .collect();

    let mut verified_by_role: BTreeMap<String, Vec<VerifiedPayloadSource>> = BTreeMap::new();
    for (role, fmap) in &deliv.files {
        let mut list = Vec::with_capacity(fmap.len());
        for (rel_path, expected_sha) in fmap {
            let disk_p = resolve_checked_existing_path(bundle_dir, rel_path)?;
            let (actual_bytes, actual_mode) = stat_regular_file_size_and_mode(&disk_p)?;
            if let Some(bin_rec) = bin_by_path.get(rel_path.as_str())
                && ((bin_rec.bytes > 0 && actual_bytes != bin_rec.bytes)
                    || !is_executable_mode(actual_mode))
            {
                return Err(format!(
                    "bundle binary '{rel_path}' failed size or executable check before packing"
                ));
            }
            list.push(VerifiedPayloadSource {
                rel_path: rel_path.clone(),
                sha256: expected_sha.clone(),
                disk_path: disk_p,
                bytes: actual_bytes,
                mode: actual_mode,
            });
        }
        verified_by_role.insert(role.clone(), list);
    }

    let mut parent_text = JsonValue::Object(parsed_bundle.raw.clone()).to_pretty_json();
    parent_text.push('\n');
    let parent_bytes = parent_text.into_bytes();
    let parent_sha = sha256_hex(&parent_bytes);

    fs::create_dir_all(out_dir)
        .map_err(|e| format!("cannot create '{}': {e}", out_dir.display()))?;
    ensure_real_directory(out_dir, "delivery output directory")?;

    let mut roles = vec!["common".to_string()];
    roles.extend(deliv.partitions.iter().cloned());
    let delivery_json_final = out_dir.join("delivery.json");
    if fs::symlink_metadata(&delivery_json_final).is_ok() {
        return Err(format!(
            "refusing to overwrite existing delivery manifest '{}'",
            delivery_json_final.display()
        ));
    }
    for role in &roles {
        let archive_file = out_dir.join(format!("{role}.{}", codec.extension()));
        if fs::symlink_metadata(&archive_file).is_ok() {
            return Err(format!(
                "refusing to overwrite existing archive '{}'",
                archive_file.display()
            ));
        }
    }

    struct RolePackTask {
        role: String,
        archive_file: PathBuf,
        receipt_val: JsonValue,
        receipt_bytes: Vec<u8>,
        receipt_name: String,
        raw_bytes: u64,
    }
    let mut tasks: Vec<RolePackTask> = roles
        .iter()
        .map(|role| {
            let receipt_val =
                build_delivery_receipt(&parent_sha, role, &deliv.layout[role], diagnostic);
            let mut receipt_text = receipt_val.to_pretty_json();
            receipt_text.push('\n');
            let receipt_name = if role == "common" {
                policy.receipt_names.0.clone()
            } else {
                policy.receipt_names.1.clone()
            };
            let raw_bytes = verified_by_role[role].iter().map(|p| p.bytes).sum();
            RolePackTask {
                role: role.clone(),
                archive_file: out_dir.join(format!("{role}.{}", codec.extension())),
                receipt_val,
                receipt_bytes: receipt_text.into_bytes(),
                receipt_name,
                raw_bytes,
            }
        })
        .collect();
    tasks.sort_by(|a, b| {
        b.raw_bytes
            .cmp(&a.raw_bytes)
            .then_with(|| a.role.cmp(&b.role))
    });

    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .max(1);
    let use_pigz = codec == ArchiveCodec::Gzip && pigz_available();
    let effective_jobs = if use_pigz {
        let cap = requested_jobs.unwrap_or(cpus).max(1);
        let max_concurrent = if cpus >= 4 && tasks.len() >= 2 { 2 } else { 1 };
        Some(cap.min(max_concurrent).min(tasks.len().max(1)))
    } else {
        requested_jobs
    };
    let pigz_threads = if use_pigz {
        Some((cpus / effective_jobs.unwrap_or(1).max(1)).max(1))
    } else {
        None
    };

    let staged_paths = std::sync::Mutex::new(Vec::<PathBuf>::new());
    let packed_roles = match parallel_map_try(&tasks, effective_jobs, |task| {
        let meta_entries: Vec<(&str, &[u8])> = if task.role == "common" {
            vec![
                ("manifest.json", parent_bytes.as_slice()),
                (task.receipt_name.as_str(), task.receipt_bytes.as_slice()),
            ]
        } else {
            vec![(task.receipt_name.as_str(), task.receipt_bytes.as_slice())]
        };
        let (pending, raw_b, comp_b, elapsed) = stage_compressed_delivery_archive(
            &task.archive_file,
            codec,
            &meta_entries,
            &verified_by_role[&task.role],
            pigz_threads,
        )?;
        if let Ok(mut guard) = staged_paths.lock() {
            guard.push(pending.clone());
        }
        let mut row = task.receipt_val.as_object().unwrap().clone();
        jput_str(&mut row, "codec", codec.as_str());
        jput(
            &mut row,
            "raw_bytes",
            JsonValue::Int(i64::try_from(raw_b).unwrap_or(i64::MAX)),
        );
        jput(
            &mut row,
            "compressed_bytes",
            JsonValue::Int(i64::try_from(comp_b).unwrap_or(i64::MAX)),
        );
        jput(
            &mut row,
            "files",
            JsonValue::Int(i64::try_from(verified_by_role[&task.role].len()).unwrap_or(0)),
        );
        jput(
            &mut row,
            "elapsed_seconds",
            JsonValue::NumberRaw(format!("{elapsed:.3}")),
        );
        Ok((
            task.role.clone(),
            pending,
            task.archive_file.clone(),
            comp_b,
            JsonValue::Object(row),
        ))
    }) {
        Ok(v) => v,
        Err(err) => {
            if let Ok(paths) = staged_paths.into_inner() {
                for p in paths {
                    let _ = fs::remove_file(p);
                }
            }
            return Err(err);
        }
    };

    let (mut archives_rep, mut producer_compressed) = (BTreeMap::new(), 0u64);
    let mut renames: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(packed_roles.len() + 1);
    for (role, pending, final_p, comp_b, row_val) in packed_roles {
        producer_compressed = producer_compressed.saturating_add(comp_b);
        archives_rep.insert(role, row_val);
        renames.push((pending, final_p));
    }

    let common_comp = archives_rep["common"]
        .as_object()
        .and_then(|o| o.get("compressed_bytes"))
        .and_then(JsonValue::as_int)
        .unwrap_or(0);
    let consumer_compressed: i64 = deliv
        .partitions
        .iter()
        .map(|p| {
            common_comp
                + archives_rep[p]
                    .as_object()
                    .and_then(|o| o.get("compressed_bytes"))
                    .and_then(JsonValue::as_int)
                    .unwrap_or(0)
        })
        .sum();

    let mut report = BTreeMap::new();
    jput(&mut report, "schema_version", JsonValue::Int(1));
    jput(&mut report, "diagnostic_only", JsonValue::Bool(diagnostic));
    jput_str(&mut report, "codec", codec.as_str());
    jput_str(&mut report, "parent_manifest_sha256", &parent_sha);
    for key in [
        "source_sha",
        "tested_sha",
        "producer_run_id",
        "producer_attempt",
    ] {
        if let Some(v) = parsed_bundle.raw.get(key) {
            report.insert(key.to_string(), v.clone());
        }
    }
    jput(
        &mut report,
        "parent_binaries",
        JsonValue::Int(i64::try_from(parsed_bundle.included_binaries.len()).unwrap_or(0)),
    );
    jput(
        &mut report,
        "execution_items",
        JsonValue::Int(i64::try_from(deliv.execution_items_count).unwrap_or(0)),
    );
    jput(&mut report, "archives", JsonValue::Object(archives_rep));
    jput(
        &mut report,
        "producer_compressed_bytes",
        JsonValue::Int(i64::try_from(producer_compressed).unwrap_or(i64::MAX)),
    );
    jput(
        &mut report,
        "consumer_compressed_bytes",
        JsonValue::Int(consumer_compressed),
    );

    let rep_val = JsonValue::Object(report);
    let mut rep_text = rep_val.to_pretty_json();
    rep_text.push('\n');
    let json_pending = out_dir.join(format!(
        ".delivery.json.{}.{}.{}.pending",
        std::process::id(),
        now_epoch_ns(),
        next_staging_nonce()
    ));
    if let Err(e) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&json_pending)
        .and_then(|mut f| f.write_all(rep_text.as_bytes()).and_then(|()| f.flush()))
    {
        let _ = fs::remove_file(&json_pending);
        for (p, _) in &renames {
            let _ = fs::remove_file(p);
        }
        return Err(format!("failed to stage delivery.json: {e}"));
    }
    renames.push((json_pending, delivery_json_final));
    let mut committed: Vec<PathBuf> = Vec::with_capacity(renames.len());
    for (pending, final_p) in &renames {
        if let Err(e) = fs::rename(pending, final_p) {
            for c in &committed {
                let _ = fs::remove_file(c);
            }
            for (rem, _) in &renames {
                let _ = fs::remove_file(rem);
            }
            return Err(format!(
                "failed to finalize delivery artifact '{}': {e}",
                final_p.display()
            ));
        }
        committed.push(final_p.clone());
    }
    Ok(rep_val)
}
