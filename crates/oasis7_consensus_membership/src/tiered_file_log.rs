use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Cursor, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use oasis7_cas::{BlobStore as _, LocalCasStore, blake3_hex};
use serde::{Deserialize, Serialize};

use crate::error::WorldError;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TieredJsonlColdRef {
    content_hash: String,
    line_count: usize,
}

pub(crate) fn append_jsonl_line_with_cas_offload(
    hot_path: &Path,
    cold_refs_path: &Path,
    cas_store: &LocalCasStore,
    max_hot_lines: usize,
    cold_segment_max_lines: usize,
    line: &str,
) -> Result<(), WorldError> {
    append_jsonl_line(hot_path, line)?;
    compact_jsonl_with_cas_offload(
        hot_path,
        cold_refs_path,
        cas_store,
        max_hot_lines,
        cold_segment_max_lines,
    )
}

pub(crate) fn compact_jsonl_with_cas_offload(
    hot_path: &Path,
    cold_refs_path: &Path,
    cas_store: &LocalCasStore,
    max_hot_lines: usize,
    cold_segment_max_lines: usize,
) -> Result<(), WorldError> {
    if !hot_path.exists() {
        return Ok(());
    }

    let max_hot_lines = max_hot_lines.max(1);
    let cold_segment_max_lines = cold_segment_max_lines.max(1);
    let file = OpenOptions::new().read(true).open(hot_path)?;
    let reader = BufReader::new(file);

    let mut retained = VecDeque::with_capacity(max_hot_lines);
    let mut overflowed = false;
    let mut segment_lines = Vec::with_capacity(cold_segment_max_lines);
    let mut staged_cold_refs = Vec::new();

    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        retained.push_back(line);
        if retained.len() <= max_hot_lines {
            continue;
        }
        overflowed = true;
        let dropped = retained.pop_front().ok_or_else(|| {
            WorldError::Io("tiered jsonl compaction underflow while draining overflow".to_string())
        })?;
        segment_lines.push(dropped);
        if segment_lines.len() >= cold_segment_max_lines {
            stage_cold_segment(cas_store, &mut segment_lines, &mut staged_cold_refs)?;
        }
    }

    if !overflowed {
        return Ok(());
    }
    if !segment_lines.is_empty() {
        stage_cold_segment(cas_store, &mut segment_lines, &mut staged_cold_refs)?;
    }

    let prior_cold_len = inspect_existing_regular_file_len(cold_refs_path)?;
    if let Err(err) = append_jsonl_lines(cold_refs_path, staged_cold_refs.as_slice()) {
        rollback_cold_refs(cold_refs_path, prior_cold_len);
        return Err(err);
    }

    let retained = retained.into_iter().collect::<Vec<_>>();
    if let Err(err) = write_jsonl_lines(hot_path, retained.as_slice()) {
        rollback_cold_refs(cold_refs_path, prior_cold_len);
        return Err(err);
    }
    Ok(())
}

pub(crate) fn collect_jsonl_lines_with_cas_refs(
    hot_path: &Path,
    cold_refs_path: &Path,
    cas_store: &LocalCasStore,
) -> Result<Vec<String>, WorldError> {
    let mut lines = collect_cold_jsonl_lines(cold_refs_path, cas_store)?;
    let mut hot_lines = read_jsonl_lines(hot_path)?;
    lines.append(&mut hot_lines);
    Ok(lines)
}

pub(crate) fn collect_cold_jsonl_lines(
    cold_refs_path: &Path,
    cas_store: &LocalCasStore,
) -> Result<Vec<String>, WorldError> {
    if !cold_refs_path.exists() {
        return Ok(Vec::new());
    }
    let refs_file = OpenOptions::new().read(true).open(cold_refs_path)?;
    let refs_reader = BufReader::new(refs_file);
    let mut lines = Vec::new();
    for ref_line in refs_reader.lines() {
        let ref_line = ref_line?;
        if ref_line.trim().is_empty() {
            continue;
        }
        let cold_ref: TieredJsonlColdRef = serde_json::from_str(ref_line.as_str())?;
        if cold_ref.content_hash.trim().is_empty() || cold_ref.line_count == 0 {
            return Err(WorldError::Io(
                "tiered jsonl cold ref is missing content_hash or line_count".to_string(),
            ));
        }
        let bytes = cas_store.get_verified(cold_ref.content_hash.as_str())?;
        let before = lines.len();
        lines.extend(parse_jsonl_lines_from_bytes(bytes.as_slice())?);
        let appended = lines.len().saturating_sub(before);
        if appended != cold_ref.line_count {
            return Err(WorldError::Io(format!(
                "tiered jsonl cold ref line_count mismatch for hash {}: expected={} actual={}",
                cold_ref.content_hash, cold_ref.line_count, appended
            )));
        }
    }
    Ok(lines)
}

pub(crate) fn append_jsonl_record<T: Serialize>(path: &Path, record: &T) -> Result<(), WorldError> {
    let line = serde_json::to_string(record)?;
    append_jsonl_line(path, line.as_str())
}

pub(crate) fn read_jsonl_records<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<Vec<T>, WorldError> {
    read_jsonl_lines(path)?
        .into_iter()
        .map(|line| Ok(serde_json::from_str(line.as_str())?))
        .collect()
}

pub(crate) fn write_jsonl_records<T: Serialize>(
    path: &Path,
    records: &[T],
) -> Result<(), WorldError> {
    let lines = records
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()?;
    write_jsonl_lines(path, lines.as_slice())
}

pub(crate) fn read_jsonl_lines(path: &Path) -> Result<Vec<String>, WorldError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = OpenOptions::new().read(true).open(path)?;
    let reader = BufReader::new(file);
    let mut lines = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        lines.push(line);
    }
    Ok(lines)
}

pub(crate) fn replace_jsonl_with_cas_offload(
    hot_path: &Path,
    cold_refs_path: &Path,
    cas_store: &LocalCasStore,
    max_hot_lines: usize,
    cold_segment_max_lines: usize,
    lines: &[String],
) -> Result<(), WorldError> {
    if lines.is_empty() {
        if hot_path.exists() {
            fs::remove_file(hot_path)?;
        }
        if cold_refs_path.exists() {
            fs::remove_file(cold_refs_path)?;
        }
        return Ok(());
    }
    if hot_path.is_dir() {
        return Err(WorldError::Io(format!(
            "tiered jsonl hot target is a directory: {}",
            hot_path.display()
        )));
    }
    if cold_refs_path.is_dir() {
        return Err(WorldError::Io(format!(
            "tiered jsonl cold refs target is a directory: {}",
            cold_refs_path.display()
        )));
    }

    let staged_hot = write_jsonl_temp_file(hot_path, lines)?;
    let cold_parent = match cold_refs_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            fs::create_dir_all(parent)?;
            parent
        }
        _ => Path::new("."),
    };
    let cold_name = cold_refs_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tiered.archive.refs.jsonl");
    let pid = std::process::id();
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let staged_cold = cold_parent.join(format!(".{cold_name}.tmp.{pid}.{seq}"));

    if let Err(err) = compact_jsonl_with_cas_offload(
        staged_hot.as_path(),
        staged_cold.as_path(),
        cas_store,
        max_hot_lines,
        cold_segment_max_lines,
    ) {
        cleanup_temp_file(Some(staged_hot.as_path()));
        cleanup_temp_file(Some(staged_cold.as_path()));
        return Err(err);
    }

    if let Err(err) = fs::rename(&staged_hot, hot_path) {
        cleanup_temp_file(Some(staged_hot.as_path()));
        cleanup_temp_file(Some(staged_cold.as_path()));
        return Err(err.into());
    }
    sync_parent_dir_best_effort(hot_path);
    if staged_cold.exists() {
        if let Err(err) = fs::rename(&staged_cold, cold_refs_path) {
            cleanup_temp_file(Some(staged_cold.as_path()));
            return Err(err.into());
        }
        sync_parent_dir_best_effort(cold_refs_path);
    } else if cold_refs_path.exists() {
        fs::remove_file(cold_refs_path)?;
        sync_parent_dir_best_effort(cold_refs_path);
    }
    Ok(())
}

pub(crate) fn write_jsonl_lines(path: &Path, lines: &[String]) -> Result<(), WorldError> {
    if lines.is_empty() {
        if path.exists() {
            fs::remove_file(path)?;
            sync_parent_dir_best_effort(path);
        }
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    oasis7_cas::write_file_atomic(path, |file| {
        for line in lines {
            file.write_all(line.as_bytes())?;
            file.write_all(b"\n")?;
        }
        Ok(())
    })
}

fn write_jsonl_temp_file(path: &Path, lines: &[String]) -> Result<PathBuf, WorldError> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            fs::create_dir_all(parent)?;
            parent
        }
        _ => Path::new("."),
    };
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tiered.jsonl");
    let pid = std::process::id();
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{pid}.{seq}"));

    let write_result = (|| -> Result<(), WorldError> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        for line in lines {
            file.write_all(line.as_bytes())?;
            file.write_all(b"\n")?;
        }
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        cleanup_temp_file(Some(tmp_path.as_path()));
        return Err(err);
    }
    Ok(tmp_path)
}

fn sync_parent_dir_best_effort(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn rollback_appended_file(file: Option<fs::File>, path: &Path, prior_len: Option<u64>) {
    match prior_len {
        Some(len) => {
            if let Some(file) = file {
                let _ = file.set_len(len);
                let _ = file.sync_all();
            } else if let Ok(reopened) = OpenOptions::new().write(true).open(path) {
                let _ = reopened.set_len(len);
                let _ = reopened.sync_all();
            }
        }
        None => {
            drop(file);
            if path.is_file() {
                let _ = fs::remove_file(path);
                sync_parent_dir_best_effort(path);
            }
        }
    }
}

pub(crate) fn append_jsonl_line(path: &Path, line: &str) -> Result<(), WorldError> {
    append_jsonl_lines(path, &[line.to_string()])
}

fn append_jsonl_lines(path: &Path, lines: &[String]) -> Result<(), WorldError> {
    if lines.is_empty() {
        return Ok(());
    }
    let prior_existing_len = inspect_existing_regular_file_len(path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let prior_len = match file.seek(SeekFrom::End(0)) {
        Ok(len) => len,
        Err(err) => {
            rollback_appended_file(Some(file), path, prior_existing_len);
            return Err(err.into());
        }
    };
    let rollback_target = if prior_existing_len.is_some() {
        Some(prior_len)
    } else {
        None
    };
    let write_res = (|| -> Result<(), WorldError> {
        for line in lines {
            file.write_all(line.as_bytes())?;
            file.write_all(b"\n")?;
        }
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        rollback_appended_file(Some(file), path, rollback_target);
        return Err(err);
    }
    if prior_existing_len.is_none() {
        sync_parent_dir_best_effort(path);
    }
    Ok(())
}

fn stage_cold_segment(
    cas_store: &LocalCasStore,
    segment_lines: &mut Vec<String>,
    staged_cold_refs: &mut Vec<String>,
) -> Result<(), WorldError> {
    if segment_lines.is_empty() {
        return Ok(());
    }
    let mut payload = String::new();
    for line in segment_lines.iter() {
        payload.push_str(line);
        payload.push('\n');
    }
    let payload_bytes = payload.into_bytes();
    let content_hash = blake3_hex(payload_bytes.as_slice());
    cas_store.put(content_hash.as_str(), payload_bytes.as_slice())?;
    let cold_ref_line = serde_json::to_string(&TieredJsonlColdRef {
        content_hash,
        line_count: segment_lines.len(),
    })?;
    staged_cold_refs.push(cold_ref_line);
    segment_lines.clear();
    Ok(())
}

fn inspect_existing_regular_file_len(path: &Path) -> Result<Option<u64>, WorldError> {
    if !path.exists() {
        return Ok(None);
    }
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(WorldError::Io(format!(
            "tiered jsonl cold ref path is not a regular file: {}",
            path.display()
        )));
    }
    Ok(Some(metadata.len()))
}

fn rollback_cold_refs(cold_refs_path: &Path, prior_cold_len: Option<u64>) {
    rollback_appended_file(None, cold_refs_path, prior_cold_len);
}

fn cleanup_temp_file(path: Option<&Path>) {
    if let Some(path) = path
        && path.is_file()
    {
        let _ = fs::remove_file(path);
    }
}

fn parse_jsonl_lines_from_bytes(bytes: &[u8]) -> Result<Vec<String>, WorldError> {
    let cursor = Cursor::new(bytes);
    let reader = BufReader::new(cursor);
    let mut lines = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        lines.push(line);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oasis7-tiered-log-{label}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn compact_jsonl_offloads_multi_segment_overflow_without_duplication() {
        let root = unique_temp_dir("normal");
        let hot_path = root.join("events.jsonl");
        let cold_refs_path = root.join("events.cold.refs.jsonl");
        let cas_store = LocalCasStore::new(root.join("cas"));

        for idx in 0..7 {
            append_jsonl_line_with_cas_offload(
                &hot_path,
                &cold_refs_path,
                &cas_store,
                2,
                2,
                &format!("{{\"seq\":{idx}}}"),
            )
            .expect("append and compact");
        }

        let hot_lines = read_jsonl_lines(&hot_path).expect("read hot");
        assert_eq!(hot_lines, vec!["{\"seq\":5}", "{\"seq\":6}"]);

        let all_lines = collect_jsonl_lines_with_cas_refs(&hot_path, &cold_refs_path, &cas_store)
            .expect("collect all");
        let expected: Vec<String> = (0..7).map(|idx| format!("{{\"seq\":{idx}}}")).collect();
        assert_eq!(all_lines, expected);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compact_jsonl_rolls_back_cold_refs_when_cold_target_or_hot_commit_fails() {
        let root = unique_temp_dir("rollback");
        let hot_path = root.join("events.jsonl");
        let cas_store = LocalCasStore::new(root.join("cas"));

        let initial: Vec<String> = (0..5).map(|idx| format!("{{\"seq\":{idx}}}")).collect();
        write_jsonl_lines(&hot_path, initial.as_slice()).expect("seed hot");

        let dir_as_cold_refs = root.join("cold_refs_dir");
        fs::create_dir_all(&dir_as_cold_refs).expect("create dir obstacle");
        let err = compact_jsonl_with_cas_offload(&hot_path, &dir_as_cold_refs, &cas_store, 2, 2)
            .expect_err("directory cold_refs_path must fail");
        assert!(matches!(err, WorldError::Io(_)));
        assert_eq!(read_jsonl_lines(&hot_path).expect("hot intact"), initial);

        let cold_refs_path = root.join("events.cold.refs.jsonl");
        let prior_cold_len = Some(0u64);
        append_jsonl_line(
            &cold_refs_path,
            "{\"content_hash\":\"deadbeef\",\"line_count\":1}",
        )
        .expect("seed cold ref");
        rollback_cold_refs(&cold_refs_path, prior_cold_len);
        assert_eq!(
            fs::metadata(&cold_refs_path).expect("meta").len(),
            0,
            "rollback truncates newly appended cold refs back to prior length"
        );
        rollback_cold_refs(&cold_refs_path, None);
        assert!(
            !cold_refs_path.exists(),
            "rollback removes newly created cold refs file when prior_cold_len was None"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_jsonl_and_atomic_bytes_preserve_existing_files_on_failure() {
        let root = unique_temp_dir("replace_atomic");
        let hot_path = root.join("dead.jsonl");
        let cold_refs_path = root.join("dead.archive.refs.jsonl");
        let cas_store = LocalCasStore::new(root.join("cas"));

        for idx in 0..5 {
            append_jsonl_line_with_cas_offload(
                &hot_path,
                &cold_refs_path,
                &cas_store,
                2,
                2,
                &format!("{{\"seq\":{idx}}}"),
            )
            .expect("seed tiered stream");
        }
        assert!(cold_refs_path.exists());
        let expected_before: Vec<String> = (0..5).map(|i| format!("{{\"seq\":{i}}}")).collect();

        let obstacle_dir = root.join("hot_dir_obstacle");
        fs::create_dir_all(&obstacle_dir).expect("create obstacle");
        let err = replace_jsonl_with_cas_offload(
            &obstacle_dir,
            &cold_refs_path,
            &cas_store,
            2,
            2,
            &["{\"seq\":99}".to_string()],
        )
        .expect_err("directory hot target must fail before unlinking cold archive");
        assert!(matches!(err, WorldError::Io(_)));
        assert!(
            cold_refs_path.exists(),
            "existing cold archive must survive failed replace"
        );
        assert_eq!(
            collect_jsonl_lines_with_cas_refs(&hot_path, &cold_refs_path, &cas_store)
                .expect("collect after failed replace"),
            expected_before
        );

        replace_jsonl_with_cas_offload(
            &hot_path,
            &cold_refs_path,
            &cas_store,
            2,
            2,
            &["{\"seq\":100}".to_string()],
        )
        .expect("replace within hot budget");
        assert!(!cold_refs_path.exists());
        assert_eq!(
            collect_jsonl_lines_with_cas_refs(&hot_path, &cold_refs_path, &cas_store)
                .expect("collect replaced"),
            vec!["{\"seq\":100}".to_string()]
        );

        let state_path = root.join("cursor.json");
        crate::util::write_bytes_atomic(&state_path, b"{\"v\":1}").expect("initial atomic write");
        crate::util::write_bytes_atomic(&state_path, b"{\"v\":2}").expect("atomic overwrite");
        assert_eq!(fs::read(&state_path).expect("read state"), b"{\"v\":2}");
        assert!(
            crate::util::write_bytes_atomic(&obstacle_dir, b"{\"v\":3}").is_err(),
            "atomic write into directory path must fail cleanly"
        );
        let leaked_tmps: Vec<_> = fs::read_dir(&root)
            .expect("read root")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leaked_tmps.is_empty(), "must not leak sibling temp files");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn durable_append_jsonl_line_rolls_back_torn_tail_and_rejects_directory_targets() {
        let root = unique_temp_dir("durable_append_rollback");
        let log_path = root.join("audit.jsonl");
        append_jsonl_line(&log_path, "{\"seq\":1}").expect("append first");
        append_jsonl_line(&log_path, "{\"seq\":2}").expect("append second");
        let valid_len = fs::metadata(&log_path).expect("meta").len();

        {
            let mut torn = OpenOptions::new()
                .append(true)
                .open(&log_path)
                .expect("open torn");
            torn.write_all(b"{\"seq\":3_incomplete")
                .expect("write torn");
        }
        assert!(fs::metadata(&log_path).expect("meta").len() > valid_len);
        rollback_appended_file(None, &log_path, Some(valid_len));
        assert_eq!(fs::metadata(&log_path).expect("meta").len(), valid_len);
        assert_eq!(
            read_jsonl_lines(&log_path).expect("read after rollback"),
            vec!["{\"seq\":1}".to_string(), "{\"seq\":2}".to_string()]
        );

        let dir_obstacle = root.join("dir_as_jsonl");
        fs::create_dir_all(&dir_obstacle).expect("mkdir obstacle");
        assert!(append_jsonl_line(&dir_obstacle, "{\"seq\":9}").is_err());

        let fresh_path = root.join("fresh_aborted.jsonl");
        fs::write(&fresh_path, b"partial").expect("seed partial");
        rollback_appended_file(None, &fresh_path, None);
        assert!(!fresh_path.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
