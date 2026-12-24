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
    TAR_BLOCKSIZE, TAR_RECORDSIZE, build_ustar_entry_header, read_checked_tar_padding,
    read_exact_or_truncated, read_next_ustar_member, validate_zstd_single_frame, write_tar_padding,
    write_tar_record_termination,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::sha256::sha256_hex;
use crate::cargo_target_fs::{
    batch_sha256_regular_files, file_stat_snapshot, next_staging_nonce, now_epoch_ns,
    parallel_map_try,
};
use crate::test_bundle::{
    BundleCliArgs, MAX_BUNDLE_JSON_BYTES, apply_file_mode, emit_cli_json_result,
    ensure_real_directory, is_executable_mode, is_hex64, is_safe_token,
    jarr_strs, prepare_checked_output_path, resolve_checked_existing_path,
    stat_regular_file_size_and_mode, test_bundle_usage, validate_rel_bundle_path,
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
            other => Err(format!("unsupported archive codec '{other}' (expected gzip|zstd|tar)")),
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
        jput(&mut out, "diagnostic_only", JsonValue::Bool(self.diagnostic_only));
        jput(&mut out, "partitions", jarr_strs(self.partitions.iter().cloned()));
        jput(
            &mut out,
            "layout",
            JsonValue::Object(self.layout.iter().map(|(r, b)| (r.clone(), jarr_strs(b.iter().cloned()))).collect()),
        );
        jput(
            &mut out,
            "files",
            JsonValue::Object(
                self.files
                    .iter()
                    .map(|(r, fm)| (r.clone(), JsonValue::Object(fm.iter().map(|(p, s)| (p.clone(), JsonValue::Str(s.clone()))).collect())))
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
    if bundle.raw.get("ordinary_partition").is_some_and(|v| !v.is_null()) {
        return Err("delivery layout requires a complete non-partitioned parent bundle".to_string());
    }
    let assignment = compute_ordinary_partition_assignment(bundle, plan_override, policy)?;
    if diagnostic && assignment.version != 1 {
        return Err("diagnostic delivery layout requires partition version 1".to_string());
    }

    let included: BTreeSet<String> = bundle.included_binaries.iter().cloned().collect();
    let mut per_owner_bins: BTreeMap<String, BTreeSet<String>> =
        assignment.owners.iter().map(|o| (o.clone(), BTreeSet::new())).collect();
    let mut ownership: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut harness_ownership: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for owner in &assignment.owners {
        let mut owned: BTreeSet<String> = assignment.buckets[owner].iter().map(|it| it.binary.clone()).collect();
        for bname in &owned {
            if !included.contains(bname) {
                return Err(format!("partition '{owner}' requires binary '{bname}' missing from included_binaries"));
            }
            harness_ownership.entry(bname.clone()).or_default().insert(owner.clone());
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
                return Err(format!("partition '{owner}' requires binary '{bname}' missing from included_binaries"));
            }
            ownership.entry(bname.clone()).or_default().insert(owner.clone());
        }
        per_owner_bins.insert(owner.clone(), owned);
    }

    let shared: BTreeSet<String> = ownership.iter().filter(|(_, p)| p.len() > 1).map(|(n, _)| n.clone()).collect();
    let shared_harnesses: BTreeSet<String> = harness_ownership.iter().filter(|(_, p)| p.len() > 1).map(|(n, _)| n.clone()).collect();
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
                    return Err(format!("ordinary delivery binary '{bname}' violates authorized environment lanes"));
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
            return Err("universal ordinary delivery must share exactly the multi-lane split batch targets".to_string());
        }
        for (n, el) in &assignment.split_lanes {
            if harness_ownership.get(n) != Some(el) {
                return Err(format!("universal ordinary delivery split binary '{n}' ownership mismatch"));
            }
        }
        if shared_harnesses.iter().any(|n| !bundle.binaries[n].ordinary) {
            return Err("universal ordinary delivery shared binary must be an ordinary test target".to_string());
        }
    } else if policy.primary_runtime_target.is_some() {
        let runtime: BTreeSet<String> = included
            .iter()
            .filter(|n| policy.matches_primary_runtime(&bundle.binaries[*n]))
            .cloned()
            .collect();
        let owners_set: BTreeSet<String> = assignment.owners.iter().cloned().collect();
        if runtime.len() != 1 || shared_harnesses != runtime || shared_harnesses.iter().any(|n| harness_ownership.get(n) != Some(&owners_set)) {
            return Err("ordinary delivery may share only the complete required primary runtime across all owners".to_string());
        }
    }

    let unowned: Vec<String> = included.iter().filter(|n| !ownership.contains_key(*n)).cloned().collect();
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
                let consumers: BTreeSet<String> = if let Some(ref explicit_bins) = policy.worker_consumer_binaries {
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
                        .filter(|o| per_owner_bins[*o].iter().any(|b| policy.worker_consumer_packages.contains(&bundle.binaries[b].package)))
                        .cloned()
                        .collect()
                };
                if consumers.len() == 1 {
                    let target = consumers.into_iter().next().unwrap();
                    per_owner_bins.get_mut(&target).unwrap().insert(name);
                } else {
                    common_companions.insert(name);
                }
            } else if !policy.companion_prefix.is_empty() && name.starts_with(&policy.companion_prefix) {
                let mut consumers = BTreeSet::new();
                for owner in &assignment.owners {
                    for b in &per_owner_bins[owner] {
                        let br = &bundle.binaries[b];
                        if br.package == bin.package && br.target_kind == ["test"] && br.cargo_bin_exe_deps.as_ref().is_none_or(|d| d.contains(&bin.target)) {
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
                        .min_by_key(|o| (per_owner_bins[*o].iter().map(|b| bundle.binaries[b].bytes).sum::<u64>(), (*o).as_str()))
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
    layout.insert("common".to_string(), common_companions.union(&shared).cloned().collect());
    for owner in &assignment.owners {
        layout.insert(owner.clone(), per_owner_bins[owner].difference(&shared).cloned().collect());
    }

    let reserved = ["manifest.json", policy.receipt_names.0.as_str(), policy.receipt_names.1.as_str()];
    let mut files: BTreeMap<String, BTreeMap<String, String>> = layout.keys().map(|k| (k.clone(), BTreeMap::new())).collect();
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
                return Err(format!("delivery binary path '{}' assigned to multiple roles", bin.path));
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
            return Err(format!("delivery resource path '{res_path}' overlaps a binary path"));
        }
        if common_files.get(res_path).is_some_and(|prev| prev != res_sha) {
            return Err(format!("conflicting delivery resource digest for '{res_path}'"));
        }
        common_files.insert(res_path.clone(), res_sha.clone());
    }

    let exec_items = base_ordinary_items(bundle, resolve_effective_plan(bundle, plan_override)?)?.len();
    Ok(DeliveryLayout {
        partitions: assignment.owners,
        diagnostic_only: diagnostic,
        execution_items_count: exec_items,
        layout,
        files,
    })
}

fn build_delivery_receipt(parent_sha: &str, owner: &str, included: &[String], diagnostic: bool) -> JsonValue {
    let mut m = BTreeMap::new();
    jput(&mut m, "schema_version", JsonValue::Int(1));
    jput(&mut m, "diagnostic_only", JsonValue::Bool(diagnostic));
    jput_str(&mut m, "partition", owner);
    jput_str(&mut m, "parent_manifest_sha256", parent_sha);
    jput(&mut m, "included_binaries", jarr_strs(included.iter().cloned()));
    JsonValue::Object(m)
}

fn verify_delivery_receipt(
    receipt_bytes: &[u8],
    parent_sha: &str,
    owner: &str,
    included: &[String],
    diagnostic: bool,
) -> Result<(), String> {
    let text = std::str::from_utf8(receipt_bytes).map_err(|_| "delivery receipt must be UTF-8".to_string())?;
    let actual = parse_json_strict(text).map_err(|e| format!("invalid receipt JSON for '{owner}': {e}"))?;
    if actual != build_delivery_receipt(parent_sha, owner, included, diagnostic) {
        return Err(format!("delivery receipt identity or closure mismatch for '{owner}'"));
    }
    Ok(())
}

struct VerifiedPayloadSource {
    rel_path: String,
    sha256: String,
    disk_path: PathBuf,
    bytes: u64,
    mode: u32,
}

fn pigz_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        Command::new("pigz")
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn stream_ustar_archive<W: Write>(
    writer: &mut W,
    metadata_files: &[(&str, &[u8])],
    payload_files: &[VerifiedPayloadSource],
) -> Result<u64, String> {
    let payload_paths: Vec<PathBuf> = payload_files.iter().map(|p| p.disk_path.clone()).collect();
    let verified = batch_sha256_regular_files(&payload_paths)?;
    for (item, (actual_sha, snap)) in payload_files.iter().zip(verified.iter()) {
        if snap.bytes != item.bytes || actual_sha != &item.sha256 {
            return Err(format!("bundle file '{}' failed sha256 or size check while packing", item.rel_path));
        }
    }

    let (mut consumed, mut raw_bytes) = (0u64, 0u64);
    for (mname, mbytes) in metadata_files {
        let size = mbytes.len() as u64;
        let hdr = build_ustar_entry_header(mname, size, 0o644, None)?;
        writer.write_all(&hdr).and_then(|()| writer.write_all(mbytes)).map_err(|e| format!("tar write error: {e}"))?;
        consumed += (TAR_BLOCKSIZE as u64) + size + write_tar_padding(writer, size)?;
        raw_bytes += size;
    }

    let mut seen_identities: BTreeMap<(String, u32), String> = BTreeMap::new();
    let mut buf = vec![0u8; 256 * 1024];
    for (item, (_, pre_stat)) in payload_files.iter().zip(verified.iter()) {
        raw_bytes += item.bytes;
        let ident = (item.sha256.clone(), item.mode);
        if let Some(canon_name) = seen_identities.get(&ident)
            && canon_name.len() <= 100
        {
            let cur_meta = fs::symlink_metadata(&item.disk_path)
                .map_err(|e| format!("cannot stat '{}': {e}", item.disk_path.display()))?;
            if cur_meta.file_type().is_symlink() || !cur_meta.is_file() || file_stat_snapshot(&cur_meta) != *pre_stat {
                return Err(format!("bundle file '{}' failed sha256 check while packing", item.rel_path));
            }
            let hdr = build_ustar_entry_header(&item.rel_path, 0, item.mode, Some(canon_name))?;
            writer.write_all(&hdr).map_err(|e| format!("tar write error: {e}"))?;
            consumed += TAR_BLOCKSIZE as u64;
            continue;
        }
        let hdr = build_ustar_entry_header(&item.rel_path, item.bytes, item.mode, None)?;
        writer.write_all(&hdr).map_err(|e| format!("tar write error: {e}"))?;
        let mut f = File::open(&item.disk_path).map_err(|e| format!("cannot open '{}': {e}", item.disk_path.display()))?;
        let open_meta = f.metadata().map_err(|e| format!("cannot stat '{}': {e}", item.disk_path.display()))?;
        if file_stat_snapshot(&open_meta) != *pre_stat {
            return Err(format!("bundle file '{}' failed sha256 or size check while packing", item.rel_path));
        }
        let mut copied = 0u64;
        while copied < item.bytes {
            let want = usize::try_from((item.bytes - copied).min(buf.len() as u64)).unwrap_or(buf.len());
            match f.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => {
                    writer.write_all(&buf[..n]).map_err(|e| format!("tar write error: {e}"))?;
                    copied += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("read error on '{}': {e}", item.disk_path.display())),
            }
        }
        let mut extra = [0u8; 1];
        let grew = f.read(&mut extra).map_err(|e| format!("read error on '{}': {e}", item.disk_path.display()))? > 0;
        let post_meta = f.metadata().map_err(|e| format!("cannot stat '{}': {e}", item.disk_path.display()))?;
        if grew || copied != item.bytes || file_stat_snapshot(&post_meta) != *pre_stat {
            return Err(format!("bundle file '{}' failed sha256 or size check while packing", item.rel_path));
        }
        if item.rel_path.len() <= 100 {
            seen_identities.insert(ident, item.rel_path.clone());
        }
        consumed += (TAR_BLOCKSIZE as u64) + item.bytes + write_tar_padding(writer, item.bytes)?;
    }
    write_tar_record_termination(writer, consumed)?;
    Ok(raw_bytes)
}

fn stage_compressed_delivery_archive(
    archive_path: &Path,
    codec: ArchiveCodec,
    metadata_files: &[(&str, &[u8])],
    payload_files: &[VerifiedPayloadSource],
    pigz_threads: Option<usize>,
) -> Result<(PathBuf, u64, u64, f64), String> {
    let meta_names: BTreeSet<&str> = metadata_files.iter().map(|(n, _)| *n).collect();
    if payload_files.iter().any(|p| meta_names.contains(p.rel_path.as_str())) {
        return Err("delivery payload overlaps archive metadata".to_string());
    }
    let pending = archive_path.with_file_name(format!(
        ".{}.{}.{}.{}.pending",
        archive_path.file_name().and_then(|s| s.to_str()).unwrap_or("delivery"),
        std::process::id(),
        now_epoch_ns(),
        next_staging_nonce()
    ));
    let started = Instant::now();

    let res = (|| -> Result<u64, String> {
        let out_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)
            .map_err(|e| format!("cannot create pending archive '{}': {e}", pending.display()))?;

        let raw_bytes = match codec {
            ArchiveCodec::Tar => {
                let mut f = BufWriter::with_capacity(256 * 1024, out_file);
                let rb = stream_ustar_archive(&mut f, metadata_files, payload_files)?;
                f.flush().map_err(|e| format!("flush error: {e}"))?;
                rb
            }
            ArchiveCodec::Gzip | ArchiveCodec::Zstd => {
                let mut cmd = if codec == ArchiveCodec::Zstd {
                    let mut c = Command::new("zstd");
                    c.args(["-q", "-1", "-T1", "--check", "-c"]).env_remove("ZSTD_CLEVEL").env_remove("ZSTD_NBTHREADS");
                    c
                } else if pigz_available() {
                    let mut c = Command::new("pigz");
                    c.args(["-n", "-1", "-c"]).env_remove("GZIP").env_remove("PIGZ");
                    if let Some(threads) = pigz_threads.filter(|&n| n >= 1) {
                        c.args(["-p", &threads.to_string()]);
                    }
                    c
                } else {
                    let mut c = Command::new("gzip");
                    c.args(["-n", "-1", "-c"]).env_remove("GZIP");
                    c
                };
                let mut child = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::from(out_file))
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("failed to spawn {}: {e}", codec.as_str()))?;
                let stream_res = (|| -> Result<u64, String> {
                    let raw_stdin = child.stdin.take().ok_or("compressor stdin unavailable")?;
                    let mut stdin = BufWriter::with_capacity(256 * 1024, raw_stdin);
                    let rb = stream_ustar_archive(&mut stdin, metadata_files, payload_files)?;
                    stdin.flush().map_err(|e| format!("compressor flush error: {e}"))?;
                    Ok(rb)
                })();
                if let Err(err) = stream_res {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
                if !child.wait().map_err(|e| format!("compressor wait failed: {e}"))?.success() {
                    return Err(format!("{} compression exited non-zero", codec.as_str()));
                }
                let rb = stream_res?;
                if codec == ArchiveCodec::Zstd {
                    validate_zstd_single_frame(
                        &pending,
                        rb.saturating_add(MAX_BUNDLE_JSON_BYTES as u64).saturating_add((TAR_RECORDSIZE * 4) as u64),
                    )?;
                }
                rb
            }
        };
        Ok(raw_bytes)
    })();

    let raw_bytes = match res {
        Ok(rb) => rb,
        Err(err) => {
            let _ = fs::remove_file(&pending);
            return Err(err);
        }
    };
    let compressed_bytes = match fs::metadata(&pending) {
        Ok(m) => m.len(),
        Err(e) => {
            let _ = fs::remove_file(&pending);
            return Err(format!("cannot stat staged archive: {e}"));
        }
    };
    Ok((pending, raw_bytes, compressed_bytes, started.elapsed().as_secs_f64()))
}

enum ArchiveReader {
    Raw(File),
    Decompressor { child: Child, stdout: std::process::ChildStdout },
}

impl Read for ArchiveReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Raw(f) => f.read(buf),
            Self::Decompressor { stdout, .. } => stdout.read(buf),
        }
    }
}

impl ArchiveReader {
    fn open_checked(archive: &Path) -> Result<Self, String> {
        let meta = fs::symlink_metadata(archive)
            .map_err(|e| format!("missing or unreadable delivery archive '{}': {e}", archive.display()))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.len() == 0 || meta.len() > MAX_DELIVERY_ARCHIVE_BYTES {
            return Err(format!("delivery archive '{}' is missing, a symlink, empty, or oversized", archive.display()));
        }
        let mut probe = [0u8; TAR_BLOCKSIZE];
        let n = File::open(archive)
            .and_then(|mut f| f.read(&mut probe))
            .map_err(|e| format!("cannot read '{}': {e}", archive.display()))?;

        if n >= 4 && probe[..4] == [0x28, 0xb5, 0x2f, 0xfd] {
            validate_zstd_single_frame(archive, MAX_DELIVERY_ARCHIVE_BYTES)?;
            let src = File::open(archive).map_err(|e| format!("cannot open '{}': {e}", archive.display()))?;
            let mut cmd = Command::new("zstd");
            cmd.args(["-q", "-d", "-c", "-M64MiB", "--check", "--no-pass-through"])
                .env_remove("ZSTD_CLEVEL")
                .env_remove("ZSTD_NBTHREADS");
            let mut child = cmd.stdin(Stdio::from(src)).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("failed to spawn zstd: {e}"))?;
            let stdout = child.stdout.take().ok_or("zstd stdout unavailable")?;
            Ok(Self::Decompressor { child, stdout })
        } else if n >= 2 && probe[..2] == [0x1f, 0x8b] {
            let src = File::open(archive).map_err(|e| format!("cannot open '{}': {e}", archive.display()))?;
            let mut cmd = if pigz_available() {
                let mut c = Command::new("pigz");
                c.args(["-d", "-c"]).env_remove("GZIP").env_remove("PIGZ");
                c
            } else {
                let mut c = Command::new("gzip");
                c.args(["-d", "-c"]).env_remove("GZIP");
                c
            };
            let mut child = cmd.stdin(Stdio::from(src)).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("failed to spawn gzip: {e}"))?;
            let stdout = child.stdout.take().ok_or("gzip stdout unavailable")?;
            Ok(Self::Decompressor { child, stdout })
        } else if n == TAR_BLOCKSIZE && &probe[257..262] == b"ustar" {
            File::open(archive).map(Self::Raw).map_err(|e| format!("cannot open '{}': {e}", archive.display()))
        } else {
            Err(format!("unsupported delivery archive format in '{}'", archive.display()))
        }
    }

    fn finish(self) -> Result<(), String> {
        match self {
            Self::Raw(_) => Ok(()),
            Self::Decompressor { mut child, stdout } => {
                drop(stdout);
                if !child.wait().map_err(|e| format!("decompressor wait failed: {e}"))?.success() {
                    return Err("delivery archive decompression or checksum failed".to_string());
                }
                Ok(())
            }
        }
    }

    fn abort(self) {
        if let Self::Decompressor { mut child, stdout } = self {
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn read_expected_metadata_member<R: Read>(reader: &mut R, expected_name: &str) -> Result<Vec<u8>, String> {
    let hdr = read_next_ustar_member(reader)?
        .ok_or_else(|| format!("missing required delivery metadata member '{expected_name}'"))?;
    if hdr.name != expected_name || hdr.typeflag != b'0' || hdr.size == 0 || hdr.size > MAX_BUNDLE_JSON_BYTES as u64 {
        return Err(format!("invalid delivery metadata member '{}' (expected '{expected_name}')", hdr.name));
    }
    let mut data = vec![0u8; usize::try_from(hdr.size).unwrap_or(0)];
    read_exact_or_truncated(reader, &mut data)?;
    read_checked_tar_padding(reader, hdr.size)?;
    Ok(data)
}

fn extract_expected_payload_members<R: Read>(
    reader: &mut R,
    bundle_out: &Path,
    expected_files: &BTreeMap<String, String>,
    executable_paths: &BTreeSet<String>,
) -> Result<(), String> {
    let mut seen_modes: BTreeMap<String, u32> = BTreeMap::new();
    let mut pending_verify: Vec<(String, PathBuf, String)> = Vec::new();
    let mut buf = vec![0u8; 256 * 1024];

    while let Some(hdr) = read_next_ustar_member(reader)? {
        validate_rel_bundle_path(&hdr.name)?;
        let expected_sha = expected_files
            .get(&hdr.name)
            .ok_or_else(|| format!("unexpected file '{}' in delivery archive", hdr.name))?;
        if seen_modes.contains_key(&hdr.name) {
            return Err(format!("duplicate file '{}' in delivery archive", hdr.name));
        }
        let dst = prepare_checked_output_path(bundle_out, &hdr.name)?;
        if hdr.typeflag == b'1' {
            let &canon_mode = seen_modes
                .get(&hdr.linkname)
                .ok_or_else(|| format!("hardlink '{}' references unseen target '{}'", hdr.name, hdr.linkname))?;
            if expected_files.get(&hdr.linkname) != Some(expected_sha) || hdr.mode != canon_mode {
                return Err(format!("hardlink '{}' metadata differs from target '{}'", hdr.name, hdr.linkname));
            }
            let canon_dst = resolve_checked_existing_path(bundle_out, &hdr.linkname)?;
            if fs::hard_link(&canon_dst, &dst).is_err() {
                fs::copy(&canon_dst, &dst).map_err(|e| format!("failed to copy hardlink '{}': {e}", hdr.name))?;
                apply_file_mode(&dst, hdr.mode)?;
            }
        } else {
            {
                let mut out_f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dst)
                    .map_err(|e| format!("cannot create '{}': {e}", dst.display()))?;
                let mut rem = hdr.size;
                while rem > 0 {
                    let chunk = usize::try_from(rem.min(buf.len() as u64)).unwrap_or(buf.len());
                    read_exact_or_truncated(reader, &mut buf[..chunk])?;
                    out_f.write_all(&buf[..chunk]).map_err(|e| format!("write error: {e}"))?;
                    rem -= chunk as u64;
                }
                out_f.flush().map_err(|e| format!("flush error: {e}"))?;
            }
            read_checked_tar_padding(reader, hdr.size)?;
            if executable_paths.contains(&hdr.name) && (hdr.mode & 0o111) == 0 {
                return Err(format!("delivery executable '{}' has non-executable mode {:o}", hdr.name, hdr.mode));
            }
            apply_file_mode(&dst, hdr.mode)?;
            pending_verify.push((hdr.name.clone(), dst, expected_sha.clone()));
        }
        seen_modes.insert(hdr.name, hdr.mode);
    }

    if seen_modes.len() != expected_files.len() {
        return Err("delivery archive is missing required payload files".to_string());
    }
    let verify_paths: Vec<PathBuf> = pending_verify.iter().map(|(_, p, _)| p.clone()).collect();
    let hashed = batch_sha256_regular_files(&verify_paths)?;
    for ((name, _, expected), (actual, _)) in pending_verify.iter().zip(hashed.iter()) {
        if actual != expected {
            return Err(format!("delivery payload sha256 mismatch on '{name}'"));
        }
    }
    Ok(())
}

pub fn pack_delivery_archives(
    bundle_dir: &Path,
    out_dir: &Path,
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
    codec: ArchiveCodec,
    diagnostic: bool,
) -> Result<JsonValue, String> {
    pack_delivery_archives_with_jobs(bundle_dir, out_dir, plan_file, policy_file, codec, diagnostic, None)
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
    let ctx = load_manifest_plan_policy(None, Some(bundle_dir), plan_file, policy_file, "pack-delivery")?;
    let (parsed_bundle, plan_obj, policy) = (ctx.bundle, ctx.plan, ctx.policy);
    let deliv = compute_delivery_layout(&parsed_bundle, plan_obj.as_ref(), &policy, diagnostic)?;
    let bin_by_path: BTreeMap<&str, &BinaryRecord> =
        parsed_bundle.binaries.values().map(|b| (b.path.as_str(), b)).collect();

    let mut verified_by_role: BTreeMap<String, Vec<VerifiedPayloadSource>> = BTreeMap::new();
    for (role, fmap) in &deliv.files {
        let mut list = Vec::with_capacity(fmap.len());
        for (rel_path, expected_sha) in fmap {
            let disk_p = resolve_checked_existing_path(bundle_dir, rel_path)?;
            let (actual_bytes, actual_mode) = stat_regular_file_size_and_mode(&disk_p)?;
            if let Some(bin_rec) = bin_by_path.get(rel_path.as_str())
                && ((bin_rec.bytes > 0 && actual_bytes != bin_rec.bytes) || !is_executable_mode(actual_mode))
            {
                return Err(format!("bundle binary '{rel_path}' failed size or executable check before packing"));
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

    fs::create_dir_all(out_dir).map_err(|e| format!("cannot create '{}': {e}", out_dir.display()))?;
    ensure_real_directory(out_dir, "delivery output directory")?;

    let mut roles = vec!["common".to_string()];
    roles.extend(deliv.partitions.iter().cloned());
    let delivery_json_final = out_dir.join("delivery.json");
    if fs::symlink_metadata(&delivery_json_final).is_ok() {
        return Err(format!("refusing to overwrite existing delivery manifest '{}'", delivery_json_final.display()));
    }
    for role in &roles {
        let archive_file = out_dir.join(format!("{role}.{}", codec.extension()));
        if fs::symlink_metadata(&archive_file).is_ok() {
            return Err(format!("refusing to overwrite existing archive '{}'", archive_file.display()));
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
            let receipt_val = build_delivery_receipt(&parent_sha, role, &deliv.layout[role], diagnostic);
            let mut receipt_text = receipt_val.to_pretty_json();
            receipt_text.push('\n');
            let receipt_name = if role == "common" { policy.receipt_names.0.clone() } else { policy.receipt_names.1.clone() };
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
    tasks.sort_by(|a, b| b.raw_bytes.cmp(&a.raw_bytes).then_with(|| a.role.cmp(&b.role)));

    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).max(1);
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
            vec![("manifest.json", parent_bytes.as_slice()), (task.receipt_name.as_str(), task.receipt_bytes.as_slice())]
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
        jput(&mut row, "raw_bytes", JsonValue::Int(i64::try_from(raw_b).unwrap_or(i64::MAX)));
        jput(&mut row, "compressed_bytes", JsonValue::Int(i64::try_from(comp_b).unwrap_or(i64::MAX)));
        jput(&mut row, "files", JsonValue::Int(i64::try_from(verified_by_role[&task.role].len()).unwrap_or(0)));
        jput(&mut row, "elapsed_seconds", JsonValue::NumberRaw(format!("{elapsed:.3}")));
        Ok((task.role.clone(), pending, task.archive_file.clone(), comp_b, JsonValue::Object(row)))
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

    let common_comp = archives_rep["common"].as_object().and_then(|o| o.get("compressed_bytes")).and_then(JsonValue::as_int).unwrap_or(0);
    let consumer_compressed: i64 = deliv
        .partitions
        .iter()
        .map(|p| common_comp + archives_rep[p].as_object().and_then(|o| o.get("compressed_bytes")).and_then(JsonValue::as_int).unwrap_or(0))
        .sum();

    let mut report = BTreeMap::new();
    jput(&mut report, "schema_version", JsonValue::Int(1));
    jput(&mut report, "diagnostic_only", JsonValue::Bool(diagnostic));
    jput_str(&mut report, "codec", codec.as_str());
    jput_str(&mut report, "parent_manifest_sha256", &parent_sha);
    for key in ["source_sha", "tested_sha", "producer_run_id", "producer_attempt"] {
        if let Some(v) = parsed_bundle.raw.get(key) {
            report.insert(key.to_string(), v.clone());
        }
    }
    jput(&mut report, "parent_binaries", JsonValue::Int(i64::try_from(parsed_bundle.included_binaries.len()).unwrap_or(0)));
    jput(&mut report, "execution_items", JsonValue::Int(i64::try_from(deliv.execution_items_count).unwrap_or(0)));
    jput(&mut report, "archives", JsonValue::Object(archives_rep));
    jput(&mut report, "producer_compressed_bytes", JsonValue::Int(i64::try_from(producer_compressed).unwrap_or(i64::MAX)));
    jput(&mut report, "consumer_compressed_bytes", JsonValue::Int(consumer_compressed));

    let rep_val = JsonValue::Object(report);
    let mut rep_text = rep_val.to_pretty_json();
    rep_text.push('\n');
    let json_pending = out_dir.join(format!(".delivery.json.{}.{}.{}.pending", std::process::id(), now_epoch_ns(), next_staging_nonce()));
    if let Err(e) = OpenOptions::new().write(true).create_new(true).open(&json_pending).and_then(|mut f| f.write_all(rep_text.as_bytes()).and_then(|()| f.flush())) {
        let _ = fs::remove_file(&json_pending);
        for (p, _) in &renames { let _ = fs::remove_file(p); }
        return Err(format!("failed to stage delivery.json: {e}"));
    }
    renames.push((json_pending, delivery_json_final));
    let mut committed: Vec<PathBuf> = Vec::with_capacity(renames.len());
    for (pending, final_p) in &renames {
        if let Err(e) = fs::rename(pending, final_p) {
            for c in &committed { let _ = fs::remove_file(c); }
            for (rem, _) in &renames { let _ = fs::remove_file(rem); }
            return Err(format!("failed to finalize delivery artifact '{}': {e}", final_p.display()));
        }
        committed.push(final_p.clone());
    }
    Ok(rep_val)
}

pub fn unpack_delivery_archives(
    common_archive: &Path,
    payload_archive: &Path,
    bundle_out: &Path,
    partition: &str,
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
    diagnostic: bool,
) -> Result<JsonValue, String> {
    if !is_safe_token(partition) || partition == "common" {
        return Err(format!("invalid delivery --partition '{partition}'"));
    }
    if fs::symlink_metadata(bundle_out).is_ok() {
        return Err(format!("output bundle directory '{}' must not already exist", bundle_out.display()));
    }
    let (plan_obj, policy) = load_plan_and_policy(plan_file, policy_file)?;

    let started = Instant::now();
    if let Some(parent) = bundle_out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create '{}': {e}", parent.display()))?;
    }
    fs::create_dir(bundle_out).map_err(|e| format!("cannot create '{}': {e}", bundle_out.display()))?;

    let unpack_res = (|| -> Result<JsonValue, String> {
        let mut common_reader = ArchiveReader::open_checked(common_archive)?;
        let common_step = (|| -> Result<(String, ParsedBundle, DeliveryLayout), String> {
            let mf_raw = read_expected_metadata_member(&mut common_reader, "manifest.json")?;
            let mf_sha = sha256_hex(&mf_raw);
            let mf_text = std::str::from_utf8(&mf_raw).map_err(|_| "manifest.json must be UTF-8".to_string())?;
            let mf_obj = parse_json_strict(mf_text)
                .map_err(|e| format!("invalid manifest.json in common archive: {e}"))?
                .as_object()
                .ok_or("manifest.json must be a JSON object")?
                .clone();
            let parsed = ParsedBundle::from_manifest(mf_obj)?;
            let deliv = compute_delivery_layout(&parsed, plan_obj.as_ref(), &policy, diagnostic)?;
            if !deliv.partitions.iter().any(|p| p == partition) {
                return Err(format!("unknown delivery partition '{partition}' for parent manifest"));
            }
            let common_rcpt = read_expected_metadata_member(&mut common_reader, &policy.receipt_names.0)?;
            verify_delivery_receipt(&common_rcpt, &mf_sha, "common", &deliv.layout["common"], diagnostic)?;

            fs::write(prepare_checked_output_path(bundle_out, "manifest.json")?, &mf_raw)
                .map_err(|e| format!("write error: {e}"))?;
            fs::write(prepare_checked_output_path(bundle_out, &policy.receipt_names.0)?, &common_rcpt)
                .map_err(|e| format!("write error: {e}"))?;

            let common_exec: BTreeSet<String> = deliv.layout["common"].iter().map(|b| parsed.binaries[b].path.clone()).collect();
            extract_expected_payload_members(&mut common_reader, bundle_out, &deliv.files["common"], &common_exec)?;
            Ok((mf_sha, parsed, deliv))
        })();

        let (mf_sha, parsed, deliv) = match common_step {
            Ok(v) => {
                common_reader.finish()?;
                v
            }
            Err(err) => {
                common_reader.abort();
                return Err(err);
            }
        };

        let mut payload_reader = ArchiveReader::open_checked(payload_archive)?;
        let payload_step = (|| -> Result<(), String> {
            let part_rcpt = read_expected_metadata_member(&mut payload_reader, &policy.receipt_names.1)?;
            verify_delivery_receipt(&part_rcpt, &mf_sha, partition, &deliv.layout[partition], diagnostic)?;
            fs::write(prepare_checked_output_path(bundle_out, &policy.receipt_names.1)?, &part_rcpt)
                .map_err(|e| format!("write error: {e}"))?;
            let part_exec: BTreeSet<String> = deliv.layout[partition].iter().map(|b| parsed.binaries[b].path.clone()).collect();
            extract_expected_payload_members(&mut payload_reader, bundle_out, &deliv.files[partition], &part_exec)?;
            Ok(())
        })();

        match payload_step {
            Ok(()) => payload_reader.finish()?,
            Err(err) => {
                payload_reader.abort();
                return Err(err);
            }
        }

        let mut active_bins: Vec<String> = deliv.layout["common"].iter().chain(deliv.layout[partition].iter()).cloned().collect();
        active_bins.sort();
        for bname in &active_bins {
            let b = &parsed.binaries[bname];
            let verified_sha = deliv.files["common"]
                .get(&b.path)
                .or_else(|| deliv.files[partition].get(&b.path));
            if verified_sha.map(String::as_str) != Some(b.sha256.as_str()) {
                return Err(format!("unpacked binary '{}' missing verified extraction digest", b.path));
            }
            let (size, mode) = stat_regular_file_size_and_mode(&resolve_checked_existing_path(bundle_out, &b.path)?)?;
            if (b.bytes > 0 && size != b.bytes) || !is_executable_mode(mode) {
                return Err(format!("unpacked binary '{}' failed final size or executable mode check", b.path));
            }
        }

        let extracted_files = deliv.files["common"].len() + deliv.files[partition].len();
        let mut rep = BTreeMap::new();
        jput_str(&mut rep, "partition", partition);
        jput(&mut rep, "diagnostic_only", JsonValue::Bool(diagnostic));
        jput_str(&mut rep, "parent_manifest_sha256", &mf_sha);
        jput(&mut rep, "included_binaries", jarr_strs(active_bins));
        jput(&mut rep, "extracted_files", JsonValue::Int(i64::try_from(extracted_files).unwrap_or(0)));
        jput(&mut rep, "elapsed_seconds", JsonValue::NumberRaw(format!("{:.3}", started.elapsed().as_secs_f64())));
        Ok(JsonValue::Object(rep))
    })();

    if unpack_res.is_err() {
        let _ = fs::remove_dir_all(bundle_out);
    }
    unpack_res
}

pub(crate) fn cmd_delivery_layout(args: &[String]) -> i32 {
    let cli = match BundleCliArgs::parse(args, "delivery-layout") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if cli.help {
        println!("{}", test_bundle_usage());
        return 0;
    }
    emit_cli_json_result((|| {
        let ctx = load_manifest_plan_policy(
            cli.manifest.as_deref(),
            cli.bundle.as_deref(),
            cli.plan_file.as_deref(),
            cli.policy_file.as_deref(),
            "delivery-layout",
        )?;
        Ok(compute_delivery_layout(&ctx.bundle, ctx.plan.as_ref(), &ctx.policy, cli.diagnostic)?.to_json_value())
    })())
}

pub(crate) fn cmd_pack_delivery(args: &[String]) -> i32 {
    let cli = match BundleCliArgs::parse(args, "pack-delivery") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if cli.help {
        println!("{}", test_bundle_usage());
        return 0;
    }
    let codec = match cli.codec.as_deref().map_or(Ok(ArchiveCodec::Gzip), ArchiveCodec::parse) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    let (Some(bdir), Some(odir)) = (cli.bundle, cli.out_dir) else {
        eprintln!("error: pack-delivery requires --bundle and --out-dir");
        return 2;
    };
    emit_cli_json_result(pack_delivery_archives_with_jobs(&bdir, &odir, cli.plan_file.as_deref(), cli.policy_file.as_deref(), codec, cli.diagnostic, cli.jobs))
}

pub(crate) fn cmd_unpack_delivery(args: &[String]) -> i32 {
    let cli = match BundleCliArgs::parse(args, "unpack-delivery") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    if cli.help {
        println!("{}", test_bundle_usage());
        return 0;
    }
    let (Some(c_arch), Some(p_arch), Some(b_out), Some(part)) = (cli.common, cli.payload, cli.bundle, cli.partition) else {
        eprintln!("error: unpack-delivery requires --common, --payload, --bundle, and --partition");
        return 2;
    };
    emit_cli_json_result(unpack_delivery_archives(&c_arch, &p_arch, &b_out, &part, cli.plan_file.as_deref(), cli.policy_file.as_deref(), cli.diagnostic))
}
