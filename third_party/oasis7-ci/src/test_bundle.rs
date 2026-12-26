//! Domain-neutral `oasis7-ci test-bundle` subcommand (`merge`, `delivery-layout`,
//! `pack-delivery`, `unpack-delivery`, `filter-entries`, and `run-shard`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::cargo_target_fs::parallel_map_try;
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::sha256::{Sha256, digest_to_hex, json_escape, sha256_hex, sha256_regular_file_fast};
use crate::test_bundle_delivery::{cmd_delivery_layout, cmd_pack_delivery, cmd_unpack_delivery};
use crate::test_bundle_partition::ParsedBundle;
use crate::test_bundle_runner::{cmd_filter_entries, cmd_run_shard};

pub const MAX_BUNDLE_JSON_BYTES: usize = 64 * 1024 * 1024;

const DEFAULT_IDENTITY_KEYS: &[&str] = &[
    "schema_version",
    "tested_sha",
    "source_sha",
    "producer_run_id",
    "checkout",
    "config_sha256",
    "formal_authority_sha256",
    "rust_toolchain",
    "rustc_version",
    "target_triple",
    "runner_image",
    "execution_plan",
    "image",
];

pub fn cmd_test_bundle(args: &[String]) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        eprintln!("{}", test_bundle_usage());
        return 2;
    };
    match sub {
        "--help" | "-h" | "help" => {
            println!("{}", test_bundle_usage());
            0
        }
        "merge" => cmd_merge(&args[1..]),
        "delivery-layout" => cmd_delivery_layout(&args[1..]),
        "pack-delivery" => cmd_pack_delivery(&args[1..]),
        "unpack-delivery" => cmd_unpack_delivery(&args[1..]),
        "filter-entries" => cmd_filter_entries(&args[1..]),
        "run-shard" => cmd_run_shard(&args[1..]),
        other => {
            eprintln!("error: unknown test-bundle subcommand '{other}'\n\n{}", test_bundle_usage());
            2
        }
    }
}

pub(crate) fn test_bundle_usage() -> &'static str {
    "Usage:
  oasis7-ci test-bundle merge --sources <dir>... --bundle <out_dir> --output-scope <scope> [--plan-file <json>] [--policy-file <json>]
  oasis7-ci test-bundle delivery-layout (--manifest <json>|--bundle <dir>) [--plan-file <json>] [--policy-file <json>] [--diagnostic]
  oasis7-ci test-bundle pack-delivery --bundle <dir> --out-dir <dir> [--plan-file <json>] [--policy-file <json>] [--codec <gzip|zstd|tar>] [--jobs <n>] [--diagnostic]
  oasis7-ci test-bundle unpack-delivery --common <archive> --payload <archive> --bundle <out_dir> --partition <name> [--plan-file <json>] [--policy-file <json>] [--diagnostic]
  oasis7-ci test-bundle filter-entries (--manifest <json>|--bundle <dir>) [--plan-file <json>] [--policy-file <json>] [--partition <name>] [--shard <name>] [--suite <name>]
  oasis7-ci test-bundle run-shard (--entries-file <json>|--bundle <dir>) --results <results.jsonl> [--manifest <json>] [--plan-file <json>] [--policy-file <json>] [--partition <name>] [--shard <name>] [--suite <name>] [--repo-root <dir>] [--jobs <n>] [--timeout-seconds <sec>] [--forbid-over-60s|--allow-over-60s] [--over-60s-allowlist-file <json>] [--fail-fast] [--capture-only]"
}

#[derive(Default)]
pub(crate) struct BundleCliArgs {
    pub help: bool,
    pub sources: Vec<String>,
    pub manifest: Option<PathBuf>,
    pub bundle: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub output_scope: Option<String>,
    pub plan_file: Option<PathBuf>,
    pub policy_file: Option<PathBuf>,
    pub current_attempt: Option<String>,
    pub common: Option<PathBuf>,
    pub payload: Option<PathBuf>,
    pub partition: Option<String>,
    pub shard: Option<String>,
    pub suite: Option<String>,
    pub codec: Option<String>,
    pub diagnostic: bool,
    pub entries_file: Option<PathBuf>,
    pub results: Option<PathBuf>,
    pub repo_root: Option<PathBuf>,
    pub log_dir: Option<PathBuf>,
    pub jobs: Option<usize>,
    pub timeout_seconds: Option<u64>,
    pub passthrough: Option<bool>,
    pub fail_fast: bool,
    pub forbid_over_60s: Option<bool>,
    pub over_60s_allowlist_file: Option<PathBuf>,
}

impl BundleCliArgs {
    pub fn parse(args: &[String], sub: &str) -> Result<Self, String> {
        let mut out = Self::default();
        let mut i = 0;
        let next_v = |i: &mut usize, flag: &str| -> Result<String, String> {
            let v = args.get(*i + 1).ok_or_else(|| format!("{flag} requires an argument"))?;
            *i += 2;
            Ok(v.clone())
        };
        while i < args.len() {
            match args[i].as_str() {
                "--help" | "-h" => {
                    out.help = true;
                    return Ok(out);
                }
                "--sources" if sub == "merge" => {
                    i += 1;
                    let start = out.sources.len();
                    while i < args.len() && !args[i].starts_with("--") {
                        out.sources.push(args[i].clone());
                        i += 1;
                    }
                    if out.sources.len() == start {
                        return Err("--sources requires at least one directory".to_string());
                    }
                }
                "--manifest" => out.manifest = Some(PathBuf::from(next_v(&mut i, "--manifest")?)),
                "--bundle" => out.bundle = Some(PathBuf::from(next_v(&mut i, "--bundle")?)),
                "--out-dir" => out.out_dir = Some(PathBuf::from(next_v(&mut i, "--out-dir")?)),
                "--output-scope" => out.output_scope = Some(next_v(&mut i, "--output-scope")?),
                "--plan-file" => out.plan_file = Some(PathBuf::from(next_v(&mut i, "--plan-file")?)),
                "--policy-file" => out.policy_file = Some(PathBuf::from(next_v(&mut i, "--policy-file")?)),
                "--current-attempt" => out.current_attempt = Some(next_v(&mut i, "--current-attempt")?),
                "--common" => out.common = Some(PathBuf::from(next_v(&mut i, "--common")?)),
                "--payload" => out.payload = Some(PathBuf::from(next_v(&mut i, "--payload")?)),
                "--partition" => out.partition = Some(next_v(&mut i, "--partition")?),
                "--shard" => out.shard = Some(next_v(&mut i, "--shard")?),
                "--suite" => out.suite = Some(next_v(&mut i, "--suite")?),
                "--codec" => out.codec = Some(next_v(&mut i, "--codec")?),
                "--entries-file" => out.entries_file = Some(PathBuf::from(next_v(&mut i, "--entries-file")?)),
                "--results" => out.results = Some(PathBuf::from(next_v(&mut i, "--results")?)),
                "--repo-root" => out.repo_root = Some(PathBuf::from(next_v(&mut i, "--repo-root")?)),
                "--log-dir" => out.log_dir = Some(PathBuf::from(next_v(&mut i, "--log-dir")?)),
                "--jobs" => {
                    let v = next_v(&mut i, "--jobs")?;
                    out.jobs = Some(v.parse::<usize>().map_err(|_| format!("invalid --jobs '{v}'"))?);
                }
                "--timeout-seconds" => {
                    let v = next_v(&mut i, "--timeout-seconds")?;
                    let n = v.parse::<u64>().ok().filter(|&n| n >= 1).ok_or_else(|| format!("invalid --timeout-seconds '{v}'"))?;
                    out.timeout_seconds = Some(n);
                }
                "--diagnostic" => {
                    out.diagnostic = true;
                    i += 1;
                }
                "--passthrough" => {
                    out.passthrough = Some(true);
                    i += 1;
                }
                "--capture-only" | "--quiet" => {
                    out.passthrough = Some(false);
                    i += 1;
                }
                "--fail-fast" => {
                    out.fail_fast = true;
                    i += 1;
                }
                "--forbid-over-60s" if sub == "run-shard" => {
                    out.forbid_over_60s = Some(true);
                    i += 1;
                }
                "--allow-over-60s" if sub == "run-shard" => {
                    out.forbid_over_60s = Some(false);
                    i += 1;
                }
                "--over-60s-allowlist-file" if sub == "run-shard" => {
                    out.over_60s_allowlist_file = Some(PathBuf::from(next_v(&mut i, "--over-60s-allowlist-file")?));
                }
                flag => return Err(format!("unknown argument '{flag}' for test-bundle {sub}")),
            }
        }
        Ok(out)
    }
}

pub(crate) fn emit_cli_json_result(res: Result<JsonValue, String>) -> i32 {
    match res {
        Ok(val) => {
            println!("{}", val.to_pretty_json());
            0
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

pub(crate) fn jarr_strs<I, S>(items: I) -> JsonValue
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    JsonValue::Array(items.into_iter().map(|s| JsonValue::Str(s.into())).collect())
}

pub(crate) fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn is_safe_token(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub(crate) fn parse_positive_attempt(s: &str) -> Result<u64, String> {
    if s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid producer attempt '{s}'"));
    }
    s.parse::<u64>().map_err(|_| format!("producer attempt overflow '{s}'"))
}

pub(crate) fn validate_rel_bundle_path(rel: &str) -> Result<(), String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains('\0') {
        return Err(format!("unsafe bundle relative path: '{rel}'"));
    }
    if rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(format!("unsafe bundle relative path: '{rel}'"));
    }
    if Path::new(rel).components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("unsafe bundle relative path: '{rel}'"));
    }
    Ok(())
}

pub(crate) fn ensure_real_directory(dir: &Path, label: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(dir).map_err(|e| format!("cannot stat {label} '{}': {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(format!("{label} '{}' must be a regular non-symlink directory", dir.display()));
    }
    Ok(())
}

pub(crate) fn resolve_checked_existing_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_rel_bundle_path(rel)?;
    ensure_real_directory(root, "bundle directory")?;
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        let meta = fs::symlink_metadata(&cur).map_err(|e| format!("missing bundle entry '{}': {e}", cur.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("symlink forbidden inside bundle: '{}'", cur.display()));
        }
        let ok = if idx + 1 == parts.len() { meta.file_type().is_file() } else { meta.file_type().is_dir() };
        if !ok {
            return Err(format!("unexpected file type for bundle entry '{}'", cur.display()));
        }
    }
    Ok(cur)
}

pub(crate) fn prepare_checked_output_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_rel_bundle_path(rel)?;
    ensure_real_directory(root, "output bundle directory")?;
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        if idx + 1 == parts.len() {
            if fs::symlink_metadata(&cur).is_ok() {
                return Err(format!("refusing to overwrite existing bundle file '{}'", cur.display()));
            }
        } else {
            match fs::symlink_metadata(&cur) {
                Ok(m) if !m.file_type().is_symlink() && m.file_type().is_dir() => {}
                Ok(_) => return Err(format!("unsafe output parent directory '{}'", cur.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&cur).map_err(|err| format!("cannot create '{}': {err}", cur.display()))?;
                }
                Err(e) => return Err(format!("cannot inspect '{}': {e}", cur.display())),
            }
        }
    }
    Ok(cur)
}

pub(crate) fn read_checked_json_value(path: &Path, label: &str) -> Result<(Vec<u8>, JsonValue), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("missing {label} '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!("{label} '{}' must be a regular non-symlink file", path.display()));
    }
    if meta.len() > MAX_BUNDLE_JSON_BYTES as u64 {
        return Err(format!("{label} '{}' exceeds 64 MiB limit", path.display()));
    }
    let raw = fs::read(path).map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))?;
    let text = std::str::from_utf8(&raw).map_err(|_| format!("{label} '{}' must be valid UTF-8", path.display()))?;
    let val = parse_json_strict(text).map_err(|e| format!("invalid JSON in {label} '{}': {e}", path.display()))?;
    Ok((raw, val))
}

pub(crate) fn read_checked_json_object(
    path: &Path,
    label: &str,
) -> Result<(Vec<u8>, BTreeMap<String, JsonValue>), String> {
    let (raw, val) = read_checked_json_value(path, label)?;
    let obj = val.as_object().ok_or_else(|| format!("{label} '{}' must be a JSON object", path.display()))?.clone();
    Ok((raw, obj))
}

pub(crate) fn finalize_sha256_hex(hasher: Sha256) -> String {
    digest_to_hex(&hasher.finalize())
}

pub(crate) fn stat_regular_file_size_and_mode(path: &Path) -> Result<(u64, u32), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!("artifact '{}' must be a regular non-symlink file", path.display()));
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::MetadataExt as _;
        meta.mode() & 0o777
    };
    #[cfg(not(unix))]
    let mode = 0o755u32;
    Ok((meta.len(), mode))
}

pub(crate) fn sha256_file_and_size(path: &Path) -> Result<(String, u64, u32), String> {
    let (expected_len, mode) = stat_regular_file_size_and_mode(path)?;
    if let Some(digest) = sha256_regular_file_fast(path, Some(expected_len)) {
        return Ok((digest, expected_len, mode));
    }
    let mut file = File::open(path).map_err(|e| format!("cannot open '{}': {e}", path.display()))?;
    let (mut hasher, mut buf, mut total) = (Sha256::new(), [0u8; 64 * 1024], 0u64);
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("read error on '{}': {e}", path.display())),
        }
    }
    if total != expected_len {
        return Err(format!("artifact '{}' changed size during hashing", path.display()));
    }
    Ok((finalize_sha256_hex(hasher), total, mode))
}

pub(crate) fn is_executable_mode(mode: u32) -> bool {
    #[cfg(unix)]
    {
        (mode & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        true
    }
}

pub(crate) fn apply_file_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777))
            .map_err(|e| format!("chmod failed on '{}': {e}", path.display()))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

pub(crate) fn python_json_string_array_sha256(items: &[String]) -> String {
    let mut s = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            s.push_str(", ");
        }
        s.push('"');
        s.push_str(&json_escape(item));
        s.push('"');
    }
    s.push(']');
    sha256_hex(s.as_bytes())
}

pub(crate) fn parse_sorted_unique_strings(val: Option<&JsonValue>, label: &str) -> Result<Vec<String>, String> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or_else(|| format!("invalid {label}: expected array"))?;
    let mut out: Vec<String> = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .filter(|s| !s.is_empty() && !s.contains(['\0', '\n', '\r']))
            .ok_or_else(|| format!("invalid {label}: expected non-empty string"))?;
        if out.last().is_some_and(|prev| s <= prev.as_str()) {
            return Err(format!("invalid {label}: must be strictly sorted and unique"));
        }
        out.push(s.to_string());
    }
    Ok(out)
}

fn link_or_copy_preverified(
    src: &Path,
    dst: &Path,
    expected_sha: &str,
    pre_bytes: u64,
    pre_mode: u32,
    require_exec: bool,
) -> Result<(), String> {
    if fs::hard_link(src, dst).is_ok() {
        let (post_bytes, post_mode) = stat_regular_file_size_and_mode(dst)?;
        if post_bytes != pre_bytes || (require_exec && !is_executable_mode(post_mode)) {
            return Err(format!("transferred artifact '{}' failed post-transfer check", dst.display()));
        }
        return Ok(());
    }
    fs::copy(src, dst).map_err(|e| format!("copy '{}' -> '{}' failed: {e}", src.display(), dst.display()))?;
    apply_file_mode(dst, pre_mode)?;
    let (post_sha, post_bytes, post_mode) = sha256_file_and_size(dst)?;
    if post_sha != expected_sha || post_bytes != pre_bytes || (require_exec && !is_executable_mode(post_mode)) {
        return Err(format!("transferred artifact '{}' failed post-transfer check", dst.display()));
    }
    Ok(())
}

struct VerifiedInputArtifact {
    src_path: PathBuf,
    sha256: String,
    bytes: u64,
    mode: u32,
    require_exec: bool,
}

fn cmd_merge(args: &[String]) -> i32 {
    let cli = match BundleCliArgs::parse(args, "merge") {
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
    let (Some(bundle_dir), Some(scope)) = (cli.bundle, cli.output_scope) else {
        eprintln!("error: test-bundle merge requires --sources, --bundle, and --output-scope");
        return 2;
    };
    if cli.sources.is_empty() {
        eprintln!("error: test-bundle merge requires at least one --sources directory");
        return 2;
    }
    emit_cli_json_result(merge_test_bundles(
        &cli.sources,
        &bundle_dir,
        &scope,
        cli.plan_file.as_deref(),
        cli.policy_file.as_deref(),
        cli.current_attempt.as_deref(),
    ))
}

pub fn merge_test_bundles(
    raw_sources: &[String],
    bundle_dir: &Path,
    output_scope: &str,
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
    current_attempt_override: Option<&str>,
) -> Result<JsonValue, String> {
    if !is_safe_token(output_scope) {
        return Err(format!("invalid --output-scope '{output_scope}'"));
    }
    if fs::symlink_metadata(bundle_dir).is_ok() {
        return Err(format!("output bundle directory '{}' must not already exist", bundle_dir.display()));
    }
    let plan_val = match plan_file {
        Some(p) => Some(read_checked_json_value(p, "plan file")?.1),
        None => None,
    };
    let policy_obj = match policy_file {
        Some(p) => read_checked_json_object(p, "merge policy file")?.1,
        None => BTreeMap::new(),
    };
    let current_attempt_str = match current_attempt_override {
        Some(s) => s.to_string(),
        None => policy_obj
            .get("current_attempt")
            .and_then(JsonValue::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| std::env::var("GITHUB_RUN_ATTEMPT").unwrap_or_else(|_| "1".to_string())),
    };
    let current_attempt = parse_positive_attempt(&current_attempt_str)?;

    let expected_scopes: Option<BTreeSet<String>> = match policy_obj.get("expected_scopes") {
        Some(v) => {
            let arr = v.as_array().filter(|a| !a.is_empty()).ok_or("expected_scopes must be non-empty array")?;
            Some(
                arr.iter()
                    .map(|x| x.as_str().filter(|s| is_safe_token(s)).map(str::to_string).ok_or_else(|| "invalid expected_scopes item".to_string()))
                    .collect::<Result<BTreeSet<_>, _>>()?,
            )
        }
        None => None,
    };
    let identity_keys: Vec<String> = match policy_obj.get("required_identity_keys") {
        Some(v) => v
            .as_array()
            .ok_or("required_identity_keys must be an array")?
            .iter()
            .map(|x| x.as_str().filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| "invalid identity key".to_string()))
            .collect::<Result<Vec<_>, _>>()?,
        None => DEFAULT_IDENTITY_KEYS.iter().map(|s| (*s).to_string()).collect(),
    };

    let comp_ver_key = policy_obj.get("component_version_key").and_then(JsonValue::as_str);
    let mut strip_keys: BTreeSet<String> = ["formal_component_version", "storage_component_version", "ordinary_candidate_shard_version"]
        .into_iter()
        .map(str::to_string)
        .collect();
    if let Some(cv) = comp_ver_key {
        strip_keys.insert(cv.to_string());
    }
    if let Some(arr) = policy_obj.get("strip_source_keys").and_then(JsonValue::as_array) {
        strip_keys.extend(arr.iter().filter_map(JsonValue::as_str).map(str::to_string));
    }

    let mut anchor_manifest: Option<BTreeMap<String, JsonValue>> = None;
    let (mut seen_scopes, mut seen_timing_variants) = (BTreeSet::new(), BTreeSet::new());
    let (mut merged_binaries, mut merged_suites, mut components_meta) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let (mut merged_libraries, mut merged_resources, mut merged_all_res) = (BTreeMap::<String, String>::new(), BTreeMap::<String, String>::new(), BTreeMap::<String, String>::new());
    let (mut merged_nested_meta, mut merged_timings) = (BTreeMap::<String, JsonValue>::new(), Vec::new());
    let mut verified_inputs: BTreeMap<String, VerifiedInputArtifact> = BTreeMap::new();

    for raw_spec in raw_sources {
        let (role_override, src_dir) = match raw_spec.split_once('=') {
            Some((r, p)) if is_safe_token(r) && !p.is_empty() && !Path::new(raw_spec).exists() => (Some(r.to_string()), PathBuf::from(p)),
            _ => (None, PathBuf::from(raw_spec)),
        };
        let mf_path = resolve_checked_existing_path(&src_dir, "manifest.json")?;
        let (mf_bytes, mf_obj) = read_checked_json_object(&mf_path, "source manifest.json")?;
        let mf_sha = sha256_hex(&mf_bytes);
        if mf_obj.get("schema_version").and_then(JsonValue::as_int).unwrap_or(0) < 1 {
            return Err(format!("invalid schema_version in '{}'", mf_path.display()));
        }
        let src_scope = mf_obj.get("scope").and_then(JsonValue::as_str).filter(|s| is_safe_token(s)).ok_or("missing or invalid source scope")?.to_string();
        if role_override.as_deref().is_some_and(|r| r != src_scope) || !seen_scopes.insert(src_scope.clone()) {
            return Err(format!("duplicate or mismatched merge source scope '{src_scope}'"));
        }
        if comp_ver_key.is_some_and(|cv| mf_obj.get(cv).and_then(JsonValue::as_int) != Some(1)) {
            return Err(format!("source '{src_scope}' missing required component_version_key=1"));
        }
        if mf_obj.get("selection").is_some_and(|v| !v.is_null()) || !mf_obj.contains_key("libraries") {
            return Err(format!("source '{src_scope}' must be an unselected component with libraries map"));
        }
        let attempt_str = mf_obj.get("producer_attempt").and_then(JsonValue::as_str).unwrap_or("1").to_string();
        if parse_positive_attempt(&attempt_str)? > current_attempt {
            return Err(format!("source '{src_scope}' has future producer_attempt '{attempt_str}'"));
        }
        if let (Some(exp_plan), Some(act_plan)) = (&plan_val, mf_obj.get("execution_plan"))
            && !act_plan.is_null()
            && act_plan != exp_plan
        {
            return Err(format!("source '{src_scope}' execution_plan differs from --plan-file"));
        }
        if let Some(ref anchor) = anchor_manifest {
            if let Some(k) = identity_keys.iter().find(|k| anchor.get(*k) != mf_obj.get(*k)) {
                return Err(format!("source component identity mismatch on key '{k}' in '{src_scope}'"));
            }
        } else {
            anchor_manifest = Some(mf_obj.clone());
        }

        let parsed = ParsedBundle::from_manifest(mf_obj)?;
        let expected_inc: Vec<String> = parsed.binaries.keys().cloned().collect();
        if parsed.included_binaries != expected_inc {
            return Err(format!("included_binaries mismatch in '{src_scope}'"));
        }

        let lib_entries: Vec<(&String, &String)> = parsed.libraries.iter().collect();
        let checked_libs = parallel_map_try(&lib_entries, None, |(lib_rel, lib_sha)| {
            if !lib_rel.starts_with("lib/") || lib_rel.split('/').count() != 2 {
                return Err(format!("invalid library path '{lib_rel}' in '{src_scope}'"));
            }
            let disk_lib = resolve_checked_existing_path(&src_dir, lib_rel)?;
            let (act_sha, act_bytes, act_mode) = sha256_file_and_size(&disk_lib)?;
            if act_sha != **lib_sha {
                return Err(format!("library digest mismatch for '{lib_rel}' in '{src_scope}'"));
            }
            Ok(((*lib_rel).clone(), (*lib_sha).clone(), disk_lib, act_bytes, act_mode))
        })?;
        for (lib_rel, lib_sha, disk_lib, act_bytes, act_mode) in checked_libs {
            if let Some(prev) = merged_libraries.get(&lib_rel) {
                if prev != &lib_sha {
                    return Err(format!("conflicting library digest for '{lib_rel}' across sources"));
                }
            } else {
                merged_libraries.insert(lib_rel.clone(), lib_sha.clone());
                verified_inputs.insert(lib_rel, VerifiedInputArtifact { src_path: disk_lib, sha256: lib_sha, bytes: act_bytes, mode: act_mode, require_exec: false });
            }
        }

        let raw_bins = parsed.raw.get("binaries").and_then(JsonValue::as_object).unwrap();
        let bin_entries: Vec<(&String, &crate::test_bundle_partition::BinaryRecord)> = parsed.binaries.iter().collect();
        for (logical, bin) in &bin_entries {
            if merged_binaries.contains_key(*logical) || verified_inputs.contains_key(&bin.path) {
                return Err(format!("duplicate binary entry '{logical}' across merge sources"));
            }
            if bin.path != format!("bin/{logical}") {
                return Err(format!("binary '{logical}' path '{}' must equal 'bin/{logical}'", bin.path));
            }
            let raw_entry = raw_bins[*logical].as_object().unwrap();
            let has_bytes_field = raw_entry.get("bytes").and_then(JsonValue::as_int).is_some_and(|n| n >= 0);
            let has_test_field = raw_entry.get("test").and_then(JsonValue::as_bool).is_some();
            if !has_bytes_field || !has_test_field {
                return Err(format!("binary '{logical}' missing required bytes or test metadata"));
            }
            if raw_entry.get("profile").and_then(JsonValue::as_object).and_then(|p| p.get("test")).and_then(JsonValue::as_bool).is_some_and(|pt| pt != bin.test) {
                return Err(format!("binary '{logical}' profile.test contradicts entry.test"));
            }
            if bin.test
                && let Some(lsha) = raw_entry.get("test_list_sha256")
                && lsha.as_str() != Some(python_json_string_array_sha256(&bin.tests).as_str())
            {
                return Err(format!("binary '{logical}' test_list_sha256 mismatch"));
            }
            if let Some(miss_lib) = bin.libraries.iter().find(|l| !parsed.libraries.contains_key(*l)) {
                return Err(format!("binary '{logical}' references undeclared library '{miss_lib}'"));
            }
        }
        let checked_bins = parallel_map_try(&bin_entries, None, |(logical, bin)| {
            let disk_bin = resolve_checked_existing_path(&src_dir, &bin.path)?;
            let (act_sha, act_bytes, act_mode) = sha256_file_and_size(&disk_bin)?;
            if act_sha != bin.sha256 || act_bytes != bin.bytes || !is_executable_mode(act_mode) {
                return Err(format!("binary '{logical}' failed sha256, byte-size, or executable verification"));
            }
            Ok(((*logical).clone(), disk_bin, act_bytes, act_mode))
        })?;
        for (logical, disk_bin, act_bytes, act_mode) in checked_bins {
            let bin = &parsed.binaries[&logical];
            merged_binaries.insert(logical.clone(), raw_bins[&logical].clone());
            verified_inputs.insert(bin.path.clone(), VerifiedInputArtifact { src_path: disk_bin, sha256: bin.sha256.clone(), bytes: act_bytes, mode: act_mode, require_exec: true });
        }

        let top_res_keys: BTreeSet<&String> = parsed.raw.get("resources").and_then(JsonValue::as_object).map(|m| m.keys().collect()).unwrap_or_default();
        for (res_rel, res_sha) in &parsed.extra_resources {
            if res_rel == "manifest.json" || res_rel.starts_with("bin/") || res_rel.starts_with("lib/") {
                return Err(format!("invalid resource path '{res_rel}'"));
            }
            let disk_res = resolve_checked_existing_path(&src_dir, res_rel)?;
            let (act_sha, act_bytes, act_mode) = sha256_file_and_size(&disk_res)?;
            if &act_sha != res_sha { return Err(format!("resource '{res_rel}' digest mismatch")); }
            if merged_all_res.get(res_rel).is_some_and(|prev| prev != res_sha) {
                return Err(format!("conflicting resource digest for '{res_rel}' across sources"));
            }
            if top_res_keys.contains(res_rel) { merged_resources.insert(res_rel.clone(), res_sha.clone()); }
            if merged_all_res.insert(res_rel.clone(), res_sha.clone()).is_none() {
                verified_inputs.insert(res_rel.clone(), VerifiedInputArtifact { src_path: disk_res, sha256: res_sha.clone(), bytes: act_bytes, mode: act_mode, require_exec: false });
            }
        }
        for nkey in ["preview_provider", "builtin_test_resources", "deferred_host_docker_wasm_fixtures"] {
            if !strip_keys.contains(nkey) && let Some(nval) = parsed.raw.get(nkey) {
                match (merged_nested_meta.get_mut(nkey), nval) {
                    (None, _) => { merged_nested_meta.insert(nkey.to_string(), nval.clone()); }
                    (Some(ex), val) if ex == val => {}
                    (Some(JsonValue::Object(dst)), JsonValue::Object(src)) => {
                        for (ck, cv) in src {
                            if dst.get(ck).is_some_and(|prev| prev != cv) { return Err(format!("conflicting '{nkey}.{ck}' metadata across merge sources")); }
                            dst.insert(ck.clone(), cv.clone());
                        }
                    }
                    _ => return Err(format!("conflicting '{nkey}' metadata across merge sources")),
                }
            }
        }

        if let Some(suites_obj) = parsed.raw.get("suites").and_then(JsonValue::as_object) {
            for (sname, sval) in suites_obj {
                if merged_suites.get(sname).is_some_and(|ex| ex != sval) {
                    return Err(format!("conflicting suite '{sname}' across merge sources"));
                }
                merged_suites.insert(sname.clone(), sval.clone());
            }
        }
        if let Some(timings_arr) = parsed.raw.get("build_timings").and_then(JsonValue::as_array) {
            for t_item in timings_arr {
                let vname = t_item.as_object().and_then(|o| o.get("variant")).and_then(JsonValue::as_str).filter(|s| !s.is_empty()).ok_or("invalid build_timings entry")?;
                if !seen_timing_variants.insert(vname.to_string()) {
                    return Err(format!("duplicate build_timings variant '{vname}' across sources"));
                }
                merged_timings.push(t_item.clone());
            }
        }
        let mut comp_rec = BTreeMap::new();
        jput_str(&mut comp_rec, "producer_attempt", &attempt_str);
        jput_str(&mut comp_rec, "manifest_sha256", mf_sha);
        jput(&mut comp_rec, "binaries", JsonValue::Int(i64::try_from(parsed.binaries.len()).unwrap_or(0)));
        components_meta.insert(src_scope, JsonValue::Object(comp_rec));
    }

    if expected_scopes.as_ref().is_some_and(|exp| &seen_scopes != exp) {
        return Err("merge source scopes do not match policy expected_scopes".to_string());
    }
    if let Some(pol_suites) = policy_obj.get("suites").and_then(JsonValue::as_object) {
        for (sname, sval) in pol_suites {
            merged_suites.insert(sname.clone(), sval.clone());
        }
    }
    validate_suites_against_binaries(&merged_suites, &merged_binaries)?;

    let mut merged_mf = anchor_manifest.ok_or("no merge sources provided")?;
    for k in &strip_keys {
        merged_mf.remove(k);
    }
    let (binary_count, library_count) = (merged_binaries.len(), merged_libraries.len());
    let included_vec = jarr_strs(merged_binaries.keys().cloned());
    jput_str(&mut merged_mf, "scope", output_scope);
    jput_str(&mut merged_mf, "producer_attempt", &current_attempt_str);
    jput(&mut merged_mf, "components", JsonValue::Object(components_meta.clone()));
    jput(&mut merged_mf, "binaries", JsonValue::Object(merged_binaries));
    jput(&mut merged_mf, "libraries", JsonValue::Object(merged_libraries.into_iter().map(|(k, v)| (k, JsonValue::Str(v))).collect()));
    if !merged_resources.is_empty() {
        jput(&mut merged_mf, "resources", JsonValue::Object(merged_resources.into_iter().map(|(k, v)| (k, JsonValue::Str(v))).collect()));
    }
    for (nk, nv) in merged_nested_meta { merged_mf.insert(nk, nv); }
    jput(&mut merged_mf, "included_binaries", included_vec);
    jput(&mut merged_mf, "suites", JsonValue::Object(merged_suites));
    jput(&mut merged_mf, "selection", JsonValue::Null);
    if !merged_timings.is_empty() || merged_mf.contains_key("build_timings") {
        jput(&mut merged_mf, "build_timings", JsonValue::Array(merged_timings));
    }
    if let Some(set_fields) = policy_obj.get("set_fields").and_then(JsonValue::as_object) {
        for (k, v) in set_fields {
            merged_mf.insert(k.clone(), v.clone());
        }
    }

    if let Some(parent) = bundle_dir.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create '{}': {e}", parent.display()))?;
    }
    fs::create_dir(bundle_dir).map_err(|e| format!("cannot create '{}': {e}", bundle_dir.display()))?;

    let materialize_res = (|| -> Result<String, String> {
        fs::create_dir(bundle_dir.join("bin")).map_err(|e| format!("cannot create bin: {e}"))?;
        fs::create_dir(bundle_dir.join("lib")).map_err(|e| format!("cannot create lib: {e}"))?;
        for (rel_path, item) in &verified_inputs {
            let dst = prepare_checked_output_path(bundle_dir, rel_path)?;
            link_or_copy_preverified(&item.src_path, &dst, &item.sha256, item.bytes, item.mode, item.require_exec)?;
        }
        let mut mf_text = JsonValue::Object(merged_mf).to_pretty_json();
        mf_text.push('\n');
        let mf_sha = sha256_hex(mf_text.as_bytes());
        fs::write(prepare_checked_output_path(bundle_dir, "manifest.json")?, mf_text.as_bytes())
            .map_err(|e| format!("failed to write manifest.json: {e}"))?;
        Ok(mf_sha)
    })();

    let merged_mf_sha = match materialize_res {
        Ok(sha) => sha,
        Err(err) => {
            let _ = fs::remove_dir_all(bundle_dir);
            return Err(err);
        }
    };

    let mut rep = BTreeMap::new();
    jput_str(&mut rep, "scope", output_scope);
    jput_str(&mut rep, "manifest_sha256", merged_mf_sha);
    jput(&mut rep, "binaries", JsonValue::Int(i64::try_from(binary_count).unwrap_or(0)));
    jput(&mut rep, "libraries", JsonValue::Int(i64::try_from(library_count).unwrap_or(0)));
    jput(&mut rep, "components", JsonValue::Object(components_meta));
    Ok(JsonValue::Object(rep))
}

fn validate_suites_against_binaries(
    suites: &BTreeMap<String, JsonValue>,
    binaries: &BTreeMap<String, JsonValue>,
) -> Result<(), String> {
    for (suite_name, sval) in suites {
        let arr = sval.as_array().ok_or_else(|| format!("suite '{suite_name}' must be an array"))?;
        for item in arr {
            let obj = item.as_object().ok_or_else(|| format!("suite '{suite_name}' entry must be an object"))?;
            if let Some(bin_name) = obj.get("binary").and_then(JsonValue::as_str) {
                let bin_obj = binaries.get(bin_name).and_then(JsonValue::as_object).ok_or_else(|| format!("suite '{suite_name}' references missing binary '{bin_name}'"))?;
                if let Some(case_name) = obj.get("name").and_then(JsonValue::as_str)
                    && !obj.get("batch").and_then(JsonValue::as_bool).unwrap_or(false)
                {
                    let has_case = bin_obj.get("tests").and_then(JsonValue::as_array).is_some_and(|t| t.iter().any(|v| v.as_str() == Some(case_name)));
                    if !has_case {
                        return Err(format!("suite '{suite_name}' references missing case '{case_name}' in '{bin_name}'"));
                    }
                }
            }
        }
    }
    Ok(())
}
