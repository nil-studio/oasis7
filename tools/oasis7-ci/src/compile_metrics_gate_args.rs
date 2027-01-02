//! CLI argument parsing, Git OID validation, and output serialization for `compile-metrics-gate`.
use super::*;

pub(super) fn metric_label(metric: &str) -> &'static str {
    match metric {
        "package_count" => "package closure count",
        "cargo_check_seconds" => "cold cargo check time",
        "cargo_build_release_seconds" => "cold cargo build --release time",
        "release_binary_bytes" => "release binary size",
        "cargo_check_warm_seconds" => "warm cargo check time",
        _ => "metric",
    }
}

pub(super) fn json_to_f64(value: &JsonValue) -> Option<f64> {
    match value {
        JsonValue::Int(n) => Some(*n as f64),
        JsonValue::NumberRaw(raw) => raw.parse::<f64>().ok(),
        _ => None,
    }
}

pub(super) fn is_finite_number(value: &JsonValue) -> bool {
    json_to_f64(value).is_some_and(f64::is_finite)
}

pub(super) fn is_finite_non_negative_number(value: &JsonValue) -> bool {
    json_to_f64(value).is_some_and(|v| v.is_finite() && v >= 0.0)
}

pub(super) fn is_close(a: f64, b: f64) -> bool {
    if !a.is_finite() || !b.is_finite() {
        return false;
    }
    let diff = (a - b).abs();
    diff <= (1e-9 * a.abs().max(b.abs())).max(1e-9)
}

pub(super) fn is_lower_hex_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn json_values_numerically_equal(a: &JsonValue, b: &JsonValue) -> bool {
    match (a, b) {
        (JsonValue::Int(x), JsonValue::Int(y)) => x == y,
        (JsonValue::Int(_), JsonValue::NumberRaw(_))
        | (JsonValue::NumberRaw(_), JsonValue::Int(_))
        | (JsonValue::NumberRaw(_), JsonValue::NumberRaw(_)) => {
            if let (Some(fa), Some(fb)) = (json_to_f64(a), json_to_f64(b)) {
                fa == fb
            } else {
                false
            }
        }
        _ => a == b,
    }
}

pub(super) fn parse_threshold_arg(flag: &str, raw: &str) -> Result<f64, String> {
    let val = raw
        .parse::<f64>()
        .map_err(|_| format!("argument {flag}: must be a number"))?;
    if !val.is_finite() || val < 0.0 {
        return Err(format!("argument {flag}: must be finite and non-negative"));
    }
    Ok(val)
}

pub(super) struct GateArgs {
    pub(super) comparison_path: PathBuf,
    pub(super) repo_root: PathBuf,
    pub(super) skip_git_check: bool,
    pub(super) json_out: Option<PathBuf>,
    pub(super) summary_out: Option<PathBuf>,
    pub(super) require_wasmtime_absent: bool,
    pub(super) max_package_count_pct: Option<f64>,
    pub(super) max_cargo_check_pct: Option<f64>,
    pub(super) max_cargo_build_release_pct: Option<f64>,
    pub(super) max_release_binary_bytes_pct: Option<f64>,
    pub(super) max_cargo_check_warm_pct: Option<f64>,
}

impl GateArgs {
    pub(super) fn threshold_for(&self, metric: &str) -> Option<f64> {
        match metric {
            "package_count" => self.max_package_count_pct,
            "cargo_check_seconds" => self.max_cargo_check_pct,
            "cargo_build_release_seconds" => self.max_cargo_build_release_pct,
            "release_binary_bytes" => self.max_release_binary_bytes_pct,
            "cargo_check_warm_seconds" => self.max_cargo_check_warm_pct,
            _ => None,
        }
    }
}

pub(super) fn parse_args(args: &[String]) -> Result<Option<GateArgs>, (i32, String)> {
    let mut comparison_path: Option<PathBuf> = None;
    let mut repo_root = PathBuf::from(".");
    let mut skip_git_check = false;
    let mut json_out: Option<PathBuf> = None;
    let mut summary_out: Option<PathBuf> = None;
    let mut require_wasmtime_absent = false;
    let mut max_package_count_pct = None;
    let mut max_cargo_check_pct = None;
    let mut max_cargo_build_release_pct = None;
    let mut max_release_binary_bytes_pct = None;
    let mut max_cargo_check_warm_pct = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, (i32, String)> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| (2, format!("error: missing value for {name}")))
        };
        match flag {
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci compile-metrics-gate --comparison <path> [--repo-root <dir>] [--skip-git-check] [--json-out <path>] [--summary-out <path>] [--require-wasmtime-absent] [--max-package-count-regression-pct <n>] [--max-cargo-check-regression-pct <n>] [--max-cargo-build-release-regression-pct <n>] [--max-release-binary-bytes-regression-pct <n>] [--max-cargo-check-warm-regression-pct <n>]"
                );
                return Ok(None);
            }
            "--comparison" => comparison_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--repo-root" => repo_root = PathBuf::from(next_val(&mut i, flag)?),
            "--skip-git-check" => skip_git_check = true,
            "--json-out" => json_out = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--summary-out" => summary_out = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--require-wasmtime-absent" => require_wasmtime_absent = true,
            "--max-package-count-regression-pct" => {
                let raw = next_val(&mut i, flag)?;
                max_package_count_pct = Some(parse_threshold_arg(flag, &raw).map_err(|e| (2, e))?);
            }
            "--max-cargo-check-regression-pct" => {
                let raw = next_val(&mut i, flag)?;
                max_cargo_check_pct = Some(parse_threshold_arg(flag, &raw).map_err(|e| (2, e))?);
            }
            "--max-cargo-build-release-regression-pct" => {
                let raw = next_val(&mut i, flag)?;
                max_cargo_build_release_pct =
                    Some(parse_threshold_arg(flag, &raw).map_err(|e| (2, e))?);
            }
            "--max-release-binary-bytes-regression-pct" => {
                let raw = next_val(&mut i, flag)?;
                max_release_binary_bytes_pct =
                    Some(parse_threshold_arg(flag, &raw).map_err(|e| (2, e))?);
            }
            "--max-cargo-check-warm-regression-pct" => {
                let raw = next_val(&mut i, flag)?;
                max_cargo_check_warm_pct =
                    Some(parse_threshold_arg(flag, &raw).map_err(|e| (2, e))?);
            }
            other => {
                return Err((
                    2,
                    format!("error: unknown argument '{other}' for compile-metrics-gate"),
                ));
            }
        }
        i += 1;
    }

    let comp =
        comparison_path.ok_or_else(|| (2, "error: --comparison <path> is required".to_string()))?;
    Ok(Some(GateArgs {
        comparison_path: comp,
        repo_root,
        skip_git_check,
        json_out,
        summary_out,
        require_wasmtime_absent,
        max_package_count_pct,
        max_cargo_check_pct,
        max_cargo_build_release_pct,
        max_release_binary_bytes_pct,
        max_cargo_check_warm_pct,
    }))
}

pub(super) fn repository_oid_length(repo_root: &Path) -> Result<usize, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["rev-parse", "--show-object-format"])
        .output()
        .map_err(|_| "unable to resolve repository Git object format".to_string())?;
    let fmt = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() {
        return Err("unable to resolve repository Git object format".to_string());
    }
    match fmt.as_str() {
        "sha1" => Ok(40),
        "sha256" => Ok(64),
        _ => Err("unable to resolve repository Git object format".to_string()),
    }
}

pub(super) fn resolves_to_commit(repo_root: &Path, commit_oid: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["cat-file", "-e", &format!("{commit_oid}^{{commit}}")])
        .output()
        .is_ok_and(|o| o.status.success())
}

pub(super) fn repository_head_oid(repo_root: &Path, oid_length: usize) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .output()
        .map_err(|_| "unable to resolve repository HEAD commit OID".to_string())?;
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success()
        || !is_lower_hex_len(&head, oid_length)
        || !resolves_to_commit(repo_root, &head)
    {
        return Err("unable to resolve repository HEAD commit OID".to_string());
    }
    Ok(head)
}

pub(super) fn read_non_symlink(path: &Path) -> Result<String, String> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "comparison must be a regular non-symlink file: {}",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))
}

pub(super) struct RowSummary {
    pub(super) metric: String,
    pub(super) baseline: f64,
    pub(super) current: f64,
    pub(super) delta: f64,
    pub(super) percent: Option<f64>,
    pub(super) threshold: Option<f64>,
    pub(super) status: &'static str,
}

pub(super) fn write_outputs(
    args: &GateArgs,
    status: &str,
    message: &str,
    failures: &[String],
    rows: &[RowSummary],
) -> Result<(), String> {
    if let Some(ref json_path) = args.json_out {
        let mut out = String::new();
        out.push_str("{\n");
        let _ = writeln!(out, "  \"status\": \"{}\",", json_escape(status));
        let _ = writeln!(out, "  \"message\": \"{}\",", json_escape(message));
        out.push_str("  \"failures\": [");
        for (i, f) in failures.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "\"{}\"", json_escape(f));
        }
        out.push_str("]\n}\n");
        fs::write(json_path, out)
            .map_err(|e| format!("failed to write --json-out '{}': {e}", json_path.display()))?;
    }
    if let Some(ref sum_path) = args.summary_out {
        let mut md = String::new();
        md.push_str("## Compile metrics gate\n\n");
        let _ = writeln!(md, "Status: **{status}** — {message}\n");
        if !rows.is_empty() {
            md.push_str("| Metric | Baseline | Current | Delta | Percent | Threshold | Status |\n");
            md.push_str("| --- | ---: | ---: | ---: | ---: | ---: | --- |\n");
            for r in rows {
                let pct = r
                    .percent
                    .map_or_else(|| "n/a".to_string(), |p| format!("{p:+.2}%"));
                let thr = r
                    .threshold
                    .map_or_else(|| "n/a".to_string(), |t| format!("{t:+.2}%"));
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {:+} | {} | {} | {} |",
                    r.metric, r.baseline, r.current, r.delta, pct, thr, r.status
                );
            }
            md.push('\n');
        }
        if !failures.is_empty() {
            md.push_str("### Failures\n\n");
            for f in failures {
                let _ = writeln!(md, "- {f}");
            }
            md.push('\n');
        }
        fs::write(sum_path, md).map_err(|e| {
            format!(
                "failed to write --summary-out '{}': {e}",
                sum_path.display()
            )
        })?;
    }
    Ok(())
}

pub(super) fn validate_oid_field(
    val: Option<&JsonValue>,
    msg_prefix: &str,
    oid_length: usize,
    skip_git_check: bool,
    repo_root: &Path,
    failures: &mut Vec<String>,
) -> Option<String> {
    let Some(oid) = val.and_then(JsonValue::as_str).filter(|s| !s.is_empty()) else {
        failures.push(format!("{msg_prefix} must be a non-empty string"));
        return None;
    };
    if !is_lower_hex_len(oid, oid_length) {
        failures.push(format!("{msg_prefix} must be a canonical full Git OID"));
        return None;
    }
    if !skip_git_check && !resolves_to_commit(repo_root, oid) {
        failures.push(format!("{msg_prefix} does not resolve to a commit object"));
        return None;
    }
    Some(oid.to_string())
}
