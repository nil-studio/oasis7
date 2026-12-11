//! `R2` single paired cache-family registry and `oasis7-ci cache-identity` command.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::compile_dedup::{Phase3bRolloutFlags, digest_to_hex, hash_field, hash_u64};
use crate::plan_schema::{
    apply_flag_overrides, check_keys, emit_cli_err, opt_bool_field, opt_ident, read_regular_file,
    req_ascii_str, req_ident, try_collect_flag_override, usage_err,
};
use crate::policy_pins::{
    is_printable_ascii, is_safe_identifier, is_valid_version_token, validate_pinned_image_ref,
};
use crate::sha256::{Sha256, json_escape};
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionPlane {
    Container,
    HostDocker,
    InlineContainerGated,
}

impl ExecutionPlane {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "container" => Ok(Self::Container),
            "host-docker" => Ok(Self::HostDocker),
            "inline-container-gated" => Ok(Self::InlineContainerGated),
            other => Err(format!(
                "invalid execution_plane '{other}' (expected 'container', 'host-docker', or 'inline-container-gated')"
            )),
        }
    }

    #[must_use]
    pub fn effective_plane_str(self, flags: Phase3bRolloutFlags) -> &'static str {
        match self {
            Self::Container => "container",
            Self::HostDocker => "host-docker",
            Self::InlineContainerGated => {
                if flags.enable_inline_container_cache {
                    "container"
                } else {
                    "host-inline"
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheRole {
    Writer,
    Reader,
}

impl CacheRole {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "writer" => Ok(Self::Writer),
            "reader" => Ok(Self::Reader),
            other => Err(format!(
                "invalid cache role '{other}' (expected 'writer' or 'reader')"
            )),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Writer => "writer",
            Self::Reader => "reader",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheJobSpec {
    pub job_id: String,
    pub execution_plane: ExecutionPlane,
    pub container_image_role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheFamilySpec {
    pub family_name: String,
    pub version_epoch: String,
    pub writer_job: String,
    pub allowed_reader_jobs: BTreeSet<String>,
    pub execution_plane: ExecutionPlane,
    pub container_image_role: Option<String>,
    pub abi_env_keys: BTreeSet<String>,
    pub retired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachePolicy {
    pub flags: Phase3bRolloutFlags,
    pub images: BTreeMap<String, String>,
    pub jobs: BTreeMap<String, CacheJobSpec>,
    pub families: BTreeMap<String, CacheFamilySpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedCacheIdentity {
    pub family_name: String,
    pub version_epoch: String,
    pub role: CacheRole,
    pub job: String,
    pub execution_plane: String,
    pub container_image_role: Option<String>,
    pub container_image_digest: String,
    pub cache_key: String,
    pub restore_prefix: String,
    pub identity_sha256: String,
    pub save_allowed: bool,
    pub cold_cache_safe: bool,
}

impl DerivedCacheIdentity {
    #[must_use]
    pub fn to_json_object(&self) -> String {
        let role_img = match &self.container_image_role {
            Some(r) => format!("\"{}\"", json_escape(r)),
            None => "null".to_string(),
        };
        format!(
            "{{\"cache_key\": \"{}\", \"cold_cache_safe\": {}, \"container_image_digest\": \"{}\", \"container_image_role\": {}, \"execution_plane\": \"{}\", \"family_name\": \"{}\", \"identity_sha256\": \"{}\", \"job\": \"{}\", \"restore_prefix\": \"{}\", \"role\": \"{}\", \"save_allowed\": {}, \"version_epoch\": \"{}\"}}",
            json_escape(&self.cache_key),
            self.cold_cache_safe,
            json_escape(&self.container_image_digest),
            role_img,
            json_escape(&self.execution_plane),
            json_escape(&self.family_name),
            json_escape(&self.identity_sha256),
            json_escape(&self.job),
            json_escape(&self.restore_prefix),
            self.role.as_str(),
            self.save_allowed,
            json_escape(&self.version_epoch),
        )
    }
}

pub fn load_cache_policy_from_path(path: &Path) -> Result<CachePolicy, String> {
    parse_cache_policy(&read_regular_file(path, "cache policy")?)
}

pub fn parse_cache_policy(raw_toml: &str) -> Result<CachePolicy, String> {
    let root = parse_toml(raw_toml).map_err(|e| e.to_string())?;
    check_keys(
        &root,
        &[
            "ci_version",
            "carrier_kind",
            "images",
            "static_topology_projection",
            "routing",
            "feature_flags",
            "transition_flags",
            "package_overrides",
            "phase3b_flags",
            "jobs",
            "cache_families",
        ],
        "cache policy top-level",
    )?;
    parse_cache_policy_from_table(&root)
}

pub(crate) fn parse_cache_policy_from_table(root: &TomlTable) -> Result<CachePolicy, String> {
    let flags = Phase3bRolloutFlags::from_optional_toml(root.get("phase3b_flags"))?;
    let mut images = BTreeMap::new();
    if let Some(img_val) = root.get("images") {
        let img_tbl = img_val.as_table().ok_or("[images] must be a table")?;
        for (role, val) in img_tbl {
            if !is_safe_identifier(role) {
                return Err(format!("invalid image role '{role}' in [images]"));
            }
            let r = val
                .as_str()
                .ok_or_else(|| format!("image '{role}' must be a string"))?;
            validate_pinned_image_ref(role, r)?;
            images.insert(role.clone(), r.to_string());
        }
    }

    let mut jobs = BTreeMap::new();
    if let Some(proj) = root
        .get("static_topology_projection")
        .and_then(TomlValue::as_table)
    {
        harvest_static_topology_jobs(proj, &mut jobs);
    }
    if let Some(jobs_val) = root.get("jobs") {
        let arr = jobs_val
            .as_array()
            .ok_or("[[jobs]] must be an array of tables")?;
        for (idx, item) in arr.iter().enumerate() {
            let scope = format!("[[jobs]][{idx}]");
            let tbl = item
                .as_table()
                .ok_or_else(|| format!("{scope} must be a table"))?;
            check_keys(
                tbl,
                &["job_id", "execution_plane", "container_image_role"],
                &scope,
            )?;
            let job_id = req_ident(tbl, "job_id", &scope)?;
            let plane = ExecutionPlane::parse(&req_ascii_str(tbl, "execution_plane", &scope)?)?;
            let image_role = opt_ident(tbl, "container_image_role", &scope)?;
            if matches!(
                plane,
                ExecutionPlane::Container | ExecutionPlane::InlineContainerGated
            ) {
                let Some(ref role) = image_role else {
                    return Err(format!("{scope} requires container_image_role"));
                };
                if !images.contains_key(role) {
                    return Err(format!(
                        "{scope}.container_image_role '{role}' missing from [images]"
                    ));
                }
            }
            jobs.insert(
                job_id.clone(),
                CacheJobSpec {
                    job_id,
                    execution_plane: plane,
                    container_image_role: image_role,
                },
            );
        }
    }

    let mut families = BTreeMap::new();
    if let Some(fam_val) = root.get("cache_families") {
        let arr = fam_val
            .as_array()
            .ok_or("[[cache_families]] must be an array of tables")?;
        for (idx, item) in arr.iter().enumerate() {
            let scope = format!("[[cache_families]][{idx}]");
            let tbl = item
                .as_table()
                .ok_or_else(|| format!("{scope} must be a table"))?;
            check_keys(
                tbl,
                &[
                    "family_name",
                    "version_epoch",
                    "writer_job",
                    "allowed_reader_jobs",
                    "execution_plane",
                    "container_image_role",
                    "abi_env_keys",
                    "retired",
                ],
                &scope,
            )?;
            let family_name = req_ident(tbl, "family_name", &scope)?;
            let version_epoch = parse_epoch(tbl, &scope)?;
            let writer_job = req_ident(tbl, "writer_job", &scope)?;
            let allowed_reader_jobs =
                req_str_set(tbl, "allowed_reader_jobs", &scope, is_safe_identifier)?;
            let execution_plane =
                ExecutionPlane::parse(&req_ascii_str(tbl, "execution_plane", &scope)?)?;
            let container_image_role = opt_ident(tbl, "container_image_role", &scope)?;
            match execution_plane {
                ExecutionPlane::Container => {
                    let Some(ref role) = container_image_role else {
                        return Err(format!(
                            "{scope} on 'container' plane requires container_image_role"
                        ));
                    };
                    if !images.contains_key(role) {
                        return Err(format!(
                            "{scope}.container_image_role '{role}' not found in [images]"
                        ));
                    }
                }
                ExecutionPlane::HostDocker => {
                    if container_image_role.is_some() {
                        return Err(format!(
                            "{scope} on 'host-docker' plane must not set container_image_role"
                        ));
                    }
                }
                ExecutionPlane::InlineContainerGated => {
                    return Err(format!(
                        "{scope}.execution_plane must be concrete ('container' or 'host-docker')"
                    ));
                }
            }
            let abi_env_keys = req_str_set(tbl, "abi_env_keys", &scope, is_env_key)?;
            let retired = opt_bool_field(tbl, "retired", false, &scope)?;
            if families
                .insert(
                    family_name.clone(),
                    CacheFamilySpec {
                        family_name: family_name.clone(),
                        version_epoch,
                        writer_job,
                        allowed_reader_jobs,
                        execution_plane,
                        container_image_role,
                        abi_env_keys,
                        retired,
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate cache family '{family_name}'"));
            }
        }
    }

    Ok(CachePolicy {
        flags,
        images,
        jobs,
        families,
    })
}

fn harvest_static_topology_jobs(proj: &TomlTable, jobs: &mut BTreeMap<String, CacheJobSpec>) {
    for (k, def_id) in [
        ("select", Some("select")),
        ("preflight", None),
        ("cache_maintenance", Some("cache-maintenance")),
    ] {
        if let Some(tbl) = proj.get(k).and_then(TomlValue::as_table)
            && let Some(jid) = tbl.get("job_id").and_then(TomlValue::as_str).or(def_id)
        {
            jobs.insert(
                jid.to_string(),
                CacheJobSpec {
                    job_id: jid.to_string(),
                    execution_plane: ExecutionPlane::Container,
                    container_image_role: tbl
                        .get("image_role")
                        .and_then(TomlValue::as_str)
                        .map(str::to_string),
                },
            );
        }
    }
    for arr_key in ["targeted_lanes", "heavy_full_lanes"] {
        if let Some(arr) = proj.get(arr_key).and_then(TomlValue::as_array) {
            for tbl in arr.iter().filter_map(TomlValue::as_table) {
                if let Some(jid) = tbl.get("job_id").and_then(TomlValue::as_str) {
                    jobs.insert(
                        jid.to_string(),
                        CacheJobSpec {
                            job_id: jid.to_string(),
                            execution_plane: ExecutionPlane::Container,
                            container_image_role: tbl
                                .get("image_role")
                                .and_then(TomlValue::as_str)
                                .map(str::to_string),
                        },
                    );
                }
            }
        }
    }
}

/// Single pure paired cache-key derivation function (`R2`): hashes ONLY
/// `(family_name, version_epoch, execution_plane, container_image_digest, sorted_abi_env_values)`.
pub fn derive_cache_identity(
    family: &CacheFamilySpec,
    container_image_digest: &str,
    abi_env: &BTreeMap<String, String>,
) -> Result<(String, String, String), String> {
    let plane_str = family
        .execution_plane
        .effective_plane_str(Phase3bRolloutFlags::default());
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, "cache-identity-v1");
    hash_field(&mut hasher, &family.family_name);
    hash_field(&mut hasher, &family.version_epoch);
    hash_field(&mut hasher, plane_str);
    hash_field(&mut hasher, container_image_digest);
    hash_u64(&mut hasher, family.abi_env_keys.len() as u64);
    for key in &family.abi_env_keys {
        let val = abi_env.get(key).ok_or_else(|| {
            format!(
                "missing required ABI env key '{key}' for cache family '{}'",
                family.family_name
            )
        })?;
        if val.is_empty() || !is_printable_ascii(val) {
            return Err(format!(
                "ABI env key '{key}' must have a non-empty printable ASCII value"
            ));
        }
        hash_field(&mut hasher, key);
        hash_field(&mut hasher, val);
    }
    let identity_sha256 = digest_to_hex(hasher.finalize());
    let restore_prefix = if container_image_digest.len() >= 16
        && family.execution_plane == ExecutionPlane::Container
    {
        format!(
            "{}--{}--{}--{}--",
            family.family_name,
            family.version_epoch,
            plane_str,
            &container_image_digest[..16]
        )
    } else {
        format!(
            "{}--{}--{}--",
            family.family_name, family.version_epoch, plane_str
        )
    };
    let cache_key = format!("{}{}", restore_prefix, &identity_sha256[..32]);
    Ok((cache_key, restore_prefix, identity_sha256))
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_cache_identity(
    policy: &CachePolicy,
    family_name: &str,
    role: CacheRole,
    job_name: &str,
    cli_job_plane: Option<ExecutionPlane>,
    cli_job_image_role: Option<&str>,
    abi_env: &BTreeMap<String, String>,
    override_flags: Option<Phase3bRolloutFlags>,
) -> Result<DerivedCacheIdentity, String> {
    let flags = override_flags.unwrap_or(policy.flags);
    let family = policy
        .families
        .get(family_name)
        .ok_or_else(|| format!("unknown cache family '{family_name}'"))?;
    if family.retired {
        return Err(format!(
            "R2 violation: cache family '{family_name}' is retired and forbidden"
        ));
    }

    match role {
        CacheRole::Writer if job_name != family.writer_job => {
            return Err(format!(
                "R2 pairing violation: job '{job_name}' is not the authorized writer '{}' for family '{family_name}'",
                family.writer_job
            ));
        }
        CacheRole::Reader if !family.allowed_reader_jobs.contains(job_name) => {
            return Err(format!(
                "R2 pairing violation: job '{job_name}' is not in allowed_reader_jobs for family '{family_name}'"
            ));
        }
        _ => {}
    }

    let spec = policy.jobs.get(job_name).ok_or_else(|| {
        format!(
            "R2 placement violation: job '{job_name}' is not declared in policy [[jobs]] or [static_topology_projection]"
        )
    })?;
    if let Some(cp) = cli_job_plane
        && cp != spec.execution_plane
    {
        return Err(format!(
            "R2 job-plane conflict for '{job_name}': CLI passed '{}', policy declares '{}'",
            cp.effective_plane_str(flags),
            spec.execution_plane.effective_plane_str(flags)
        ));
    }
    if let Some(cr) = cli_job_image_role
        && spec.container_image_role.as_deref() != Some(cr)
    {
        return Err(format!(
            "R2 image-role conflict for '{job_name}': CLI passed '{cr}', policy declares {:?}",
            spec.container_image_role
        ));
    }
    let (job_plane, job_image_role) = (spec.execution_plane, spec.container_image_role.clone());

    let eff_job_plane = job_plane.effective_plane_str(flags);
    let fam_plane = family.execution_plane.effective_plane_str(flags);
    if eff_job_plane != fam_plane {
        return Err(format!(
            "R2 cross-plane placement violation: job '{job_name}' running on '{eff_job_plane}' cannot access '{fam_plane}' cache family '{family_name}'"
        ));
    }

    let container_image_digest = match family.execution_plane {
        ExecutionPlane::Container => {
            let fam_role = family
                .container_image_role
                .as_deref()
                .ok_or("container cache family missing container_image_role")?;
            if job_image_role.as_deref() != Some(fam_role) {
                return Err(format!(
                    "R2 image-role mismatch: job '{job_name}' uses {:?} but cache family '{family_name}' requires '{fam_role}'",
                    job_image_role
                ));
            }
            let pinned = policy
                .images
                .get(fam_role)
                .ok_or_else(|| format!("image role '{fam_role}' missing from [images]"))?;
            pinned
                .split_once("@sha256:")
                .map(|(_, d)| d.to_string())
                .ok_or_else(|| format!("image '{fam_role}' missing @sha256 digest"))?
        }
        ExecutionPlane::HostDocker => "host-no-container".to_string(),
        ExecutionPlane::InlineContainerGated => {
            return Err(format!(
                "R2 violation: cache family '{family_name}' must declare a concrete execution_plane ('container' or 'host-docker')"
            ));
        }
    };

    let (cache_key, restore_prefix, identity_sha256) =
        derive_cache_identity(family, &container_image_digest, abi_env)?;

    Ok(DerivedCacheIdentity {
        family_name: family.family_name.clone(),
        version_epoch: family.version_epoch.clone(),
        role,
        job: job_name.to_string(),
        execution_plane: fam_plane.to_string(),
        container_image_role: family.container_image_role.clone(),
        container_image_digest,
        cache_key,
        restore_prefix,
        identity_sha256,
        save_allowed: role == CacheRole::Writer,
        cold_cache_safe: true,
    })
}

pub fn cmd_cache_identity(args: &[String]) -> i32 {
    let mut policy_path: Option<PathBuf> = None;
    let mut family_name: Option<String> = None;
    let mut role_raw: Option<String> = None;
    let mut job_name: Option<String> = None;
    let mut cli_job_plane: Option<String> = None;
    let mut cli_job_image_role: Option<String> = None;
    let mut abi_env = BTreeMap::new();
    let mut cli_flag_overrides: Vec<(String, bool)> = Vec::new();
    let mut json_out = false;
    let mut i = 0;

    while i < args.len() {
        if let Some(code) = try_collect_flag_override(args, &mut i, &mut cli_flag_overrides) {
            if code != 0 {
                return code;
            }
            continue;
        }
        match args[i].as_str() {
            "--policy" => match args.get(i + 1) {
                Some(v) => {
                    policy_path = Some(PathBuf::from(v));
                    i += 2;
                }
                None => return usage_err("--policy requires <path>"),
            },
            "--family" => match args.get(i + 1) {
                Some(v) => {
                    family_name = Some(v.clone());
                    i += 2;
                }
                None => return usage_err("--family requires <name>"),
            },
            "--role" => match args.get(i + 1) {
                Some(v) => {
                    role_raw = Some(v.clone());
                    i += 2;
                }
                None => return usage_err("--role requires <writer|reader>"),
            },
            "--job" => match args.get(i + 1) {
                Some(v) => {
                    job_name = Some(v.clone());
                    i += 2;
                }
                None => return usage_err("--job requires <job_name>"),
            },
            "--job-plane" => match args.get(i + 1) {
                Some(v) => {
                    cli_job_plane = Some(v.clone());
                    i += 2;
                }
                None => return usage_err("--job-plane requires <plane>"),
            },
            "--job-image-role" => match args.get(i + 1) {
                Some(v) => {
                    cli_job_image_role = Some(v.clone());
                    i += 2;
                }
                None => return usage_err("--job-image-role requires <role>"),
            },
            "--abi-env" => match args.get(i + 1).and_then(|kv| kv.split_once('=')) {
                Some((k, v)) => {
                    abi_env.insert(k.to_string(), v.to_string());
                    i += 2;
                }
                None => return usage_err("--abi-env requires KEY=VAL"),
            },
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci cache-identity --policy <path> --family <name> --role <writer|reader> --job <job_name> [--abi-env KEY=VAL ...] [--json]"
                );
                return 0;
            }
            other => return usage_err(&format!("unknown argument '{other}' for cache-identity")),
        }
    }

    let (Some(p_path), Some(fam), Some(r_str), Some(job)) =
        (policy_path, family_name, role_raw, job_name)
    else {
        return usage_err("cache-identity requires --policy, --family, --role, and --job");
    };
    let Ok(role) = CacheRole::parse(&r_str).map_err(|e| eprintln!("error: {e}")) else {
        return 2;
    };
    let parsed_cli_plane = match cli_job_plane.as_deref().map(ExecutionPlane::parse) {
        Some(Ok(p)) => Some(p),
        Some(Err(e)) => return usage_err(&e),
        None => None,
    };

    let policy = match load_cache_policy_from_path(&p_path) {
        Ok(p) => p,
        Err(e) => {
            emit_cli_err(&e, json_out);
            return 1;
        }
    };
    let mut eff_flags = policy.flags;
    apply_flag_overrides(&mut eff_flags, &cli_flag_overrides);

    match resolve_cache_identity(
        &policy,
        &fam,
        role,
        &job,
        parsed_cli_plane,
        cli_job_image_role.as_deref(),
        &abi_env,
        Some(eff_flags),
    ) {
        Ok(derived) => {
            if json_out {
                println!("{}", derived.to_json_object());
            } else {
                println!(
                    "cache_key={} restore_prefix={} save_allowed={}",
                    derived.cache_key, derived.restore_prefix, derived.save_allowed
                );
            }
            0
        }
        Err(e) => {
            emit_cli_err(&e, json_out);
            1
        }
    }
}

fn req_str_set(
    tbl: &TomlTable,
    key: &str,
    scope: &str,
    pred: fn(&str) -> bool,
) -> Result<BTreeSet<String>, String> {
    let arr = tbl
        .get(key)
        .ok_or_else(|| format!("missing required array '{key}' in {scope}"))?
        .as_array()
        .ok_or_else(|| format!("{scope}.{key} must be an array"))?;
    let mut set = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let s = item
            .as_str()
            .ok_or_else(|| format!("{scope}.{key}[{idx}] must be a string"))?;
        if !pred(s) {
            return Err(format!("invalid token '{s}' in {scope}.{key}[{idx}]"));
        }
        set.insert(s.to_string());
    }
    Ok(set)
}

fn is_env_key(s: &str) -> bool {
    !s.is_empty()
        && (s.as_bytes()[0].is_ascii_alphabetic() || s.as_bytes()[0] == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn parse_epoch(tbl: &TomlTable, scope: &str) -> Result<String, String> {
    let v = tbl
        .get("version_epoch")
        .ok_or_else(|| format!("missing 'version_epoch' in {scope}"))?;
    if let Some(n) = v.as_int() {
        if n <= 0 {
            return Err(format!("{scope}.version_epoch must be > 0, got {n}"));
        }
        Ok(format!("v{n}"))
    } else if let Some(s) = v.as_str() {
        if !is_valid_version_token(s) {
            return Err(format!("invalid version_epoch '{s}' in {scope}"));
        }
        Ok(s.to_string())
    } else {
        Err(format!(
            "{scope}.version_epoch must be a positive integer or version string"
        ))
    }
}
