//! Upload-bound measurement and CLI dispatch for `oasis7-ci cache-archive` (`R1` domain-neutral).

use super::*;

#[cfg(unix)]
type UploadIdentity = (u64, u64, u64, i64, i64, u32, u64);

#[cfg(unix)]
fn upload_file_identity(archive: &Path) -> Result<UploadIdentity, String> {
    use std::os::unix::fs::MetadataExt as _;
    let m = fs::symlink_metadata(archive)
        .map_err(|_| "workspace cache upload requires one nonempty regular file".to_string())?;
    if m.file_type().is_symlink() || !m.is_file() || m.nlink() != 1 || m.len() == 0 {
        return Err("workspace cache upload requires one nonempty regular file".to_string());
    }
    let mtime_ns = m
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.mtime_nsec());
    let ctime_ns = m
        .ctime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.ctime_nsec());
    Ok((
        m.dev(),
        m.ino(),
        m.len(),
        mtime_ns,
        ctime_ns,
        m.mode(),
        m.nlink(),
    ))
}

#[cfg(not(unix))]
fn upload_file_identity(archive: &Path) -> Result<u64, String> {
    let m = fs::symlink_metadata(archive)
        .map_err(|_| "workspace cache upload requires one nonempty regular file".to_string())?;
    if m.file_type().is_symlink() || !m.is_file() || m.len() == 0 {
        return Err("workspace cache upload requires one nonempty regular file".to_string());
    }
    Ok(m.len())
}

fn compute_relpath_posix(target: &Path, base: &Path) -> Result<String, String> {
    let t_comps: Vec<Component<'_>> = target.components().collect();
    let b_comps: Vec<Component<'_>> = base.components().collect();
    if t_comps.first() != b_comps.first() {
        return Err("workspace cache path is outside the upload size contract".to_string());
    }
    let common = t_comps
        .iter()
        .zip(b_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..b_comps.len() {
        parts.push("..".to_string());
    }
    for comp in &t_comps[common..] {
        let s = comp.as_os_str().to_str().ok_or("non-UTF8 archive path")?;
        parts.push(s.to_string());
    }
    if parts.is_empty() {
        Ok(".".to_string())
    } else {
        Ok(parts.join("/"))
    }
}

pub fn measure_upload_bound(archive: &Path, root: &Path) -> Result<JsonValue, String> {
    if std::env::var_os("TAR_OPTIONS").is_some_and(|v| !v.is_empty())
        || std::env::var_os("GZIP").is_some_and(|v| !v.is_empty())
    {
        return Err(
            "custom tar/gzip options are outside the cache upload size contract".to_string(),
        );
    }
    let tar_ver_out = Command::new("tar")
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to run tar --version: {e}"))?;
    let tar_ver = String::from_utf8_lossy(&tar_ver_out.stdout);
    if !tar_ver.lines().next().unwrap_or("").contains("GNU tar") {
        return Err("workspace cache upload sizing requires GNU tar".to_string());
    }
    let gz_ver_out = Command::new("gzip")
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to run gzip --version: {e}"))?;
    let gz_ver = String::from_utf8_lossy(&gz_ver_out.stdout);
    let gz_first = gz_ver.lines().next().unwrap_or("");
    let gz_prefix_ok = gz_first
        .strip_prefix("gzip ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|ver| ver.split_once('.'))
        .is_some_and(|(maj, min)| {
            !maj.is_empty()
                && maj.bytes().all(|b| b.is_ascii_digit())
                && !min.is_empty()
                && min
                    .bytes()
                    .take_while(|b| *b != b'.')
                    .all(|b| b.is_ascii_digit())
        });
    if !gz_prefix_ok || !gz_ver.contains("Free Software Foundation") {
        return Err("workspace cache upload sizing requires GNU gzip".to_string());
    }

    let workspace = match std::env::var_os("GITHUB_WORKSPACE").filter(|v| !v.is_empty()) {
        Some(ws) => fs::canonicalize(ws).map_err(|e| format!("invalid GITHUB_WORKSPACE: {e}"))?,
        None => fs::canonicalize(root).map_err(|e| format!("invalid workspace root: {e}"))?,
    };
    let archive_abs = if archive.is_absolute() {
        archive.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(archive)
    };
    let relative = compute_relpath_posix(&archive_abs, &workspace)?;
    if relative.len() > 4096
        || relative.starts_with('-')
        || relative.chars().any(|c| (c as u32) < 32)
    {
        return Err("workspace cache path is outside the upload size contract".to_string());
    }
    let before = upload_file_identity(&archive_abs)?;

    let tmp_dir = std::env::temp_dir().join(format!(
        "oasis7-ci-wrapper-{}-{}",
        std::process::id(),
        now_epoch_ns()
    ));
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("cannot create temp dir: {e}"))?;
    let manifest_txt = tmp_dir.join("manifest.txt");
    let total_res = (|| -> Result<i64, String> {
        fs::write(&manifest_txt, format!("{relative}\n"))
            .map_err(|e| format!("cannot write wrapper manifest: {e}"))?;
        let mut child = Command::new("tar")
            .args([
                "--posix",
                "-cf",
                "-",
                "--exclude",
                "cache.tzst",
                "-P",
                "-C",
                workspace.to_str().ok_or("non-UTF8 workspace")?,
                "--files-from",
                manifest_txt.to_str().ok_or("non-UTF8 manifest")?,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn GNU tar: {e}"))?;
        let mut stdout = child.stdout.take().ok_or("tar stdout unavailable")?;
        let mut total: i64 = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = stdout
                .read(&mut buf)
                .map_err(|e| format!("tar read failed: {e}"))?;
            if n == 0 {
                break;
            }
            total += i64::try_from(n).unwrap_or(0);
        }
        let st = child.wait().map_err(|e| format!("tar wait failed: {e}"))?;
        if !st.success() {
            return Err("GNU tar cache wrapper sizing failed".to_string());
        }
        Ok(total)
    })();
    let _ = fs::remove_dir_all(&tmp_dir);
    let total = total_res?;

    if upload_file_identity(&archive_abs)? != before {
        return Err("workspace cache archive changed during upload sizing".to_string());
    }
    let bounded_tar = total + (TAR_RECORDSIZE as i64);
    let extra_small = (((128i64 << 10) - bounded_tar).max(0)) >> 11;
    let zstd = bounded_tar + (bounded_tar >> 8) + extra_small;
    let gzip_bound = bounded_tar + 5 * ((bounded_tar + 16_383) / 16_384 + 1) + 18;
    let upload_bound_bytes = zstd.max(gzip_bound);

    let mut out = BTreeMap::new();
    out.insert("outer_tar_bytes".to_string(), JsonValue::Int(total));
    out.insert(
        "outer_tar_bound_bytes".to_string(),
        JsonValue::Int(bounded_tar),
    );
    out.insert("outer_zstd_bound_bytes".to_string(), JsonValue::Int(zstd));
    out.insert(
        "outer_gzip_bound_bytes".to_string(),
        JsonValue::Int(gzip_bound),
    );
    out.insert(
        "upload_bound_bytes".to_string(),
        JsonValue::Int(upload_bound_bytes),
    );
    Ok(JsonValue::Object(out))
}

pub fn cmd_cache_archive(args: &[String]) -> i32 {
    let result = match args.first().map(String::as_str) {
        Some("target-record") => cargo_target_cache::run_target_record(&args[1..]),
        Some("target-stage") => crate::cargo_target_stage::run_target_stage(&args[1..]),
        Some("target-restore") => cargo_target_restore::run_target_restore(&args[1..]),
        Some("unpack-restore") => run_unpack_restore(&args[1..]),
        Some("scan-bin-deps") => cargo_build_observer::run_scan_bin_deps(&args[1..]),
        Some("parse-build-stream") => cargo_build_observer::run_parse_build_stream(&args[1..]),
        _ => run_cache_archive(args),
    };
    match result {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("ci-cache-archive: {msg}");
            1
        }
    }
}

fn run_cache_archive(args: &[String]) -> Result<(), String> {
    let Some(subcmd) = args.first().map(String::as_str) else {
        return Err(
            "missing subcommand (expected validate-manifest|validate-zstd-frame|pack|unpack|unpack-restore|upload-bound|target-record|target-stage|target-restore|scan-bin-deps|parse-build-stream)"
                .to_string(),
        );
    };
    let mut staged_dir: Option<PathBuf> = None;
    let mut archive_path: Option<PathBuf> = None;
    let mut dest_dir: Option<PathBuf> = None;
    let mut manifest_path: Option<PathBuf> = None;
    let mut root_dir = PathBuf::from(".");
    let mut max_bytes = DEFAULT_STAGING_BYTES;
    let mut max_expanded: Option<u64> = None;
    let mut compact = false;

    let mut i = 1;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag {
            "--staged" => staged_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--archive" => archive_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--destination" => dest_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--manifest" => manifest_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--root" => root_dir = PathBuf::from(next_val(&mut i, flag)?),
            "--max-bytes" => {
                max_bytes = next_val(&mut i, flag)?
                    .parse::<u64>()
                    .map_err(|_| "invalid --max-bytes integer".to_string())?;
            }
            "--max-expanded" => {
                max_expanded = Some(
                    next_val(&mut i, flag)?
                        .parse::<u64>()
                        .map_err(|_| "invalid --max-expanded integer".to_string())?,
                );
            }
            "--compact" => compact = true,
            other => {
                return Err(format!(
                    "unknown argument '{other}' for cache-archive {subcmd}"
                ));
            }
        }
        i += 1;
    }

    match subcmd {
        "validate-manifest" => {
            let mp = manifest_path.ok_or("--manifest <path> is required")?;
            let raw = fs::read(&mp).map_err(|e| format!("cannot read manifest: {e}"))?;
            let parsed = parse_archive_manifest(&raw, max_bytes)?;
            let stats = build_archive_stats(&parsed, compact || parsed.aliases.is_some());
            println!("{}", JsonValue::Object(stats).to_compact_json());
            Ok(())
        }
        "validate-zstd-frame" => {
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let me = max_expanded.unwrap_or_else(|| {
                max_bytes
                    .saturating_add(MANIFEST_BYTES as u64)
                    .saturating_add((MAX_FILES * 1024 + TAR_RECORDSIZE) as u64)
            });
            validate_zstd_single_frame(&ap, me)?;
            println!("{{\"valid\":true}}");
            Ok(())
        }
        "pack" => {
            let st = staged_dir.ok_or("--staged <dir> is required")?;
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let rep = pack_workspace_archive(&st, &ap, max_bytes, compact)?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "unpack" => {
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let dst = dest_dir.ok_or("--destination <dir> is required")?;
            let rep = unpack_workspace_archive(&ap, &dst, max_bytes)?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        "upload-bound" => {
            let ap = archive_path.ok_or("--archive <path> is required")?;
            let rep = measure_upload_bound(&ap, &root_dir)?;
            println!("{}", rep.to_compact_json());
            Ok(())
        }
        other => Err(format!("unknown cache-archive subcommand '{other}'")),
    }
}
