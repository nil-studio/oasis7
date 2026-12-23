use super::*;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub(super) fn resolve_viewer_static_dir(raw: &str) -> Result<PathBuf, String> {
    let env_override = resolve_non_empty_env_override(GAME_STATIC_DIR_ENV);
    resolve_viewer_static_dir_with_override(
        raw,
        env_override
            .as_ref()
            .map(|(value, env_name)| (value.as_str(), *env_name)),
    )
}

pub(super) fn resolve_viewer_static_dir_with_override(
    raw: &str,
    env_override: Option<(&str, &str)>,
) -> Result<PathBuf, String> {
    if raw == DEFAULT_VIEWER_STATIC_DIR
        && let Some((override_path, env_name)) = env_override
    {
        if let Some(dir) = resolve_viewer_static_dir_candidate(override_path) {
            return Ok(dir);
        }
        return Err(format!(
            "{env_name} is set but viewer static dir not found: `{override_path}`"
        ));
    }

    if let Some(dir) = resolve_viewer_static_dir_candidate(raw) {
        return Ok(dir);
    }

    if raw == DEFAULT_VIEWER_STATIC_DIR
        && let Some(dev_fallback) = viewer_dev_dist_candidates()
            .into_iter()
            .find(|candidate| candidate.is_dir())
    {
        return Ok(dev_fallback);
    }

    Err(format!(
        "viewer static dir not found: `{raw}`; provide --viewer-static-dir <path> (expected trunk build output)"
    ))
}

pub(super) fn viewer_dev_dist_candidates() -> Vec<PathBuf> {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    vec![repo_root.join("oasis7_viewer").join("dist")]
}

fn resolve_binary_from_env_or_path(
    env_name: &'static str,
    base_name: &str,
    missing_message: &str,
) -> Result<PathBuf, String> {
    if let Some((path, resolved_env_name)) = resolve_non_empty_env_override(env_name) {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(format!(
            "{resolved_env_name} is set but file does not exist: {}",
            candidate.display()
        ));
    }

    let binary_name = binary_name(base_name);
    let mut candidates = Vec::new();
    if let Ok(current_exe) = env::current_exe()
        && let Some(dir) = current_exe.parent()
    {
        candidates.push(dir.join(&binary_name));
        candidates.push(dir.join("..").join(&binary_name).to_path_buf());
    }

    if let Some(path_entry) = find_on_path(OsStr::new(binary_name.as_str())) {
        candidates.push(path_entry);
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(format!("{missing_message} {env_name}"))
}

fn resolve_viewer_static_dir_candidate(raw: &str) -> Option<PathBuf> {
    let user_path = PathBuf::from(raw);
    if user_path.is_dir() {
        return Some(user_path);
    }

    if user_path.is_relative()
        && let Ok(current_exe) = env::current_exe()
        && let Some(bin_dir) = current_exe.parent()
    {
        let sibling_candidate = bin_dir.join("..").join(&user_path);
        if sibling_candidate.is_dir() {
            return Some(sibling_candidate);
        }
    }
    None
}

fn resolve_non_empty_env_override(env_name: &'static str) -> Option<(String, &'static str)> {
    if let Ok(value) = env::var(env_name) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some((trimmed.to_string(), env_name));
        }
    }
    None
}

fn binary_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

fn find_on_path(file_name: &OsStr) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn resolve_local_server_binary() -> Result<PathBuf, String> {
    resolve_binary_from_env_or_path(
        "OASIS7_LOCAL_SERVER_BIN",
        "oasis7_local_server",
        "failed to locate packaged oasis7_local_server; set",
    )
}

// This child receives service credentials. Do not search PATH or a different
// installation when the selected bundle lacks the optional gateway.
pub(super) fn resolve_service_gateway_binary() -> Result<PathBuf, String> {
    const OVERRIDE: &str = "OASIS7_SERVICE_GATEWAY_BIN";
    let candidate = if let Some((path, _)) = resolve_non_empty_env_override(OVERRIDE) {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(format!("{OVERRIDE} must be an absolute path"));
        }
        path
    } else {
        env::current_exe()
            .map_err(|e| format!("resolve launcher executable: {e}"))?
            .with_file_name(binary_name("oasis7_service_gateway"))
    };
    validate_gateway_binary(candidate)
}

pub(super) fn validate_gateway_binary(candidate: PathBuf) -> Result<PathBuf, String> {
    if !candidate
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file())
    {
        return Err(format!(
            "missing or unsafe service gateway at {}. Install a bundle built with --with-service-gateway or set OASIS7_SERVICE_GATEWAY_BIN",
            candidate.display()
        ));
    }
    Ok(candidate)
}
