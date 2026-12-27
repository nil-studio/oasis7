use super::*;
use std::ffi::OsStr;
use std::path::PathBuf;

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

    // The assembled ECS bundle owns web-dist beside bin. Do not let a
    // directory named "web" in the launcher's working directory shadow it.
    #[cfg(oasis7_ecs_packaged)]
    if raw == DEFAULT_VIEWER_STATIC_DIR {
        return env::current_exe()
            .ok()
            .as_deref()
            .and_then(packaged_viewer_dir)
            .filter(|path| path.join("index.html").is_file())
            .ok_or_else(|| {
                "missing packaged web-dist/index.html; provide --viewer-static-dir <path>"
                    .to_string()
            });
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

#[cfg(any(oasis7_ecs_packaged, all(test, unix)))]
fn packaged_viewer_dir(executable: &std::path::Path) -> Option<PathBuf> {
    let bin = executable.parent()?;
    let bundle = bin.parent()?;
    (executable.is_absolute() && bin.ends_with("bin") && bundle.parent().is_some())
        .then(|| bundle.join("web-dist"))
}

#[cfg(all(test, unix))]
#[test]
fn packaged_viewer_requires_the_bin_layout() {
    use std::path::Path;
    assert_eq!(
        packaged_viewer_dir(Path::new("/app/bin/oasis7_game_launcher")),
        Some(PathBuf::from("/app/web-dist"))
    );
    for path in ["bin/launcher", "/tmp/launcher", "/bin/launcher"] {
        assert_eq!(packaged_viewer_dir(Path::new(path)), None);
    }
}

#[cfg(oasis7_ecs_packaged)]
pub(super) fn viewer_dev_dist_candidates() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(not(oasis7_ecs_packaged))]
pub(super) fn viewer_dev_dist_candidates() -> Vec<PathBuf> {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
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
pub(super) fn resolve_session_worker_binary() -> Result<PathBuf, String> {
    const OVERRIDE: &str = "OASIS7_SESSION_WORKER_BIN";
    let candidate = if let Some((path, _)) = resolve_non_empty_env_override(OVERRIDE) {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(format!("{OVERRIDE} must be an absolute path"));
        }
        path
    } else {
        env::current_exe()
            .map_err(|e| format!("resolve launcher executable: {e}"))?
            .with_file_name(binary_name("oasis7_session_worker"))
    };
    validate_worker_binary(candidate)
}

pub(super) fn validate_worker_binary(candidate: PathBuf) -> Result<PathBuf, String> {
    if !candidate
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file())
    {
        return Err(format!(
            "missing or unsafe session worker at {}. Install a bundle built with --with-session-worker or set OASIS7_SESSION_WORKER_BIN",
            candidate.display()
        ));
    }
    Ok(candidate)
}
