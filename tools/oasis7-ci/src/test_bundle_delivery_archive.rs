//! Delivery receipt, USTAR streaming, and zstd/gzip staging helpers for test bundles.
use super::*;

pub(super) fn build_delivery_receipt(
    parent_sha: &str,
    owner: &str,
    included: &[String],
    diagnostic: bool,
) -> JsonValue {
    let mut m = BTreeMap::new();
    jput(&mut m, "schema_version", JsonValue::Int(1));
    jput(&mut m, "diagnostic_only", JsonValue::Bool(diagnostic));
    jput_str(&mut m, "partition", owner);
    jput_str(&mut m, "parent_manifest_sha256", parent_sha);
    jput(
        &mut m,
        "included_binaries",
        jarr_strs(included.iter().cloned()),
    );
    JsonValue::Object(m)
}

pub(super) fn verify_delivery_receipt(
    receipt_bytes: &[u8],
    parent_sha: &str,
    owner: &str,
    included: &[String],
    diagnostic: bool,
) -> Result<(), String> {
    let text = std::str::from_utf8(receipt_bytes)
        .map_err(|_| "delivery receipt must be UTF-8".to_string())?;
    let actual =
        parse_json_strict(text).map_err(|e| format!("invalid receipt JSON for '{owner}': {e}"))?;
    if actual != build_delivery_receipt(parent_sha, owner, included, diagnostic) {
        return Err(format!(
            "delivery receipt identity or closure mismatch for '{owner}'"
        ));
    }
    Ok(())
}

pub(super) struct VerifiedPayloadSource {
    pub(super) rel_path: String,
    pub(super) sha256: String,
    pub(super) disk_path: PathBuf,
    pub(super) bytes: u64,
    pub(super) mode: u32,
}

pub(super) fn pigz_available() -> bool {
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

pub(super) fn stream_ustar_archive<W: Write>(
    writer: &mut W,
    metadata_files: &[(&str, &[u8])],
    payload_files: &[VerifiedPayloadSource],
) -> Result<u64, String> {
    let payload_paths: Vec<PathBuf> = payload_files.iter().map(|p| p.disk_path.clone()).collect();
    let verified = batch_sha256_regular_files(&payload_paths)?;
    for (item, (actual_sha, snap)) in payload_files.iter().zip(verified.iter()) {
        if snap.bytes != item.bytes || actual_sha != &item.sha256 {
            return Err(format!(
                "bundle file '{}' failed sha256 or size check while packing",
                item.rel_path
            ));
        }
    }

    let (mut consumed, mut raw_bytes) = (0u64, 0u64);
    for (mname, mbytes) in metadata_files {
        let size = mbytes.len() as u64;
        let hdr_bytes = write_delivery_entry_headers(writer, mname, size, 0o644, None)?;
        writer
            .write_all(mbytes)
            .map_err(|e| format!("tar write error: {e}"))?;
        consumed += hdr_bytes + size + write_tar_padding(writer, size)?;
        raw_bytes += size;
    }

    let mut seen_identities: BTreeMap<(String, u32), String> = BTreeMap::new();
    let mut buf = vec![0u8; 256 * 1024];
    for (item, (_, pre_stat)) in payload_files.iter().zip(verified.iter()) {
        raw_bytes += item.bytes;
        let ident = (item.sha256.clone(), item.mode);
        if let Some(canon_name) = seen_identities.get(&ident) {
            let cur_meta = fs::symlink_metadata(&item.disk_path)
                .map_err(|e| format!("cannot stat '{}': {e}", item.disk_path.display()))?;
            if cur_meta.file_type().is_symlink()
                || !cur_meta.is_file()
                || file_stat_snapshot(&cur_meta) != *pre_stat
            {
                return Err(format!(
                    "bundle file '{}' failed sha256 check while packing",
                    item.rel_path
                ));
            }
            consumed += write_delivery_entry_headers(
                writer,
                &item.rel_path,
                0,
                item.mode,
                Some(canon_name),
            )?;
            continue;
        }
        let hdr_bytes =
            write_delivery_entry_headers(writer, &item.rel_path, item.bytes, item.mode, None)?;
        let mut f = File::open(&item.disk_path)
            .map_err(|e| format!("cannot open '{}': {e}", item.disk_path.display()))?;
        let open_meta = f
            .metadata()
            .map_err(|e| format!("cannot stat '{}': {e}", item.disk_path.display()))?;
        if file_stat_snapshot(&open_meta) != *pre_stat {
            return Err(format!(
                "bundle file '{}' failed sha256 or size check while packing",
                item.rel_path
            ));
        }
        let mut copied = 0u64;
        while copied < item.bytes {
            let want =
                usize::try_from((item.bytes - copied).min(buf.len() as u64)).unwrap_or(buf.len());
            match f.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => {
                    writer
                        .write_all(&buf[..n])
                        .map_err(|e| format!("tar write error: {e}"))?;
                    copied += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("read error on '{}': {e}", item.disk_path.display())),
            }
        }
        let mut extra = [0u8; 1];
        let grew = f
            .read(&mut extra)
            .map_err(|e| format!("read error on '{}': {e}", item.disk_path.display()))?
            > 0;
        let post_meta = f
            .metadata()
            .map_err(|e| format!("cannot stat '{}': {e}", item.disk_path.display()))?;
        if grew || copied != item.bytes || file_stat_snapshot(&post_meta) != *pre_stat {
            return Err(format!(
                "bundle file '{}' failed sha256 or size check while packing",
                item.rel_path
            ));
        }
        if item.rel_path.len() <= MAX_PAX_PATH_BYTES {
            seen_identities.insert(ident, item.rel_path.clone());
        }
        consumed += hdr_bytes + item.bytes + write_tar_padding(writer, item.bytes)?;
    }
    write_tar_record_termination(writer, consumed)?;
    Ok(raw_bytes)
}

pub(super) fn stage_compressed_delivery_archive(
    archive_path: &Path,
    codec: ArchiveCodec,
    metadata_files: &[(&str, &[u8])],
    payload_files: &[VerifiedPayloadSource],
    pigz_threads: Option<usize>,
) -> Result<(PathBuf, u64, u64, f64), String> {
    let meta_names: BTreeSet<&str> = metadata_files.iter().map(|(n, _)| *n).collect();
    if payload_files
        .iter()
        .any(|p| meta_names.contains(p.rel_path.as_str()))
    {
        return Err("delivery payload overlaps archive metadata".to_string());
    }
    let pending = archive_path.with_file_name(format!(
        ".{}.{}.{}.{}.pending",
        archive_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("delivery"),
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
                    c.args(["-q", "-1", "-T1", "--check", "-c"])
                        .env_remove("ZSTD_CLEVEL")
                        .env_remove("ZSTD_NBTHREADS");
                    c
                } else if pigz_available() {
                    let mut c = Command::new("pigz");
                    c.args(["-n", "-1", "-c"])
                        .env_remove("GZIP")
                        .env_remove("PIGZ");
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
                    stdin
                        .flush()
                        .map_err(|e| format!("compressor flush error: {e}"))?;
                    Ok(rb)
                })();
                if let Err(err) = stream_res {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
                if !child
                    .wait()
                    .map_err(|e| format!("compressor wait failed: {e}"))?
                    .success()
                {
                    return Err(format!("{} compression exited non-zero", codec.as_str()));
                }
                let rb = stream_res?;
                if codec == ArchiveCodec::Zstd {
                    validate_zstd_single_frame(
                        &pending,
                        rb.saturating_add(MAX_BUNDLE_JSON_BYTES as u64)
                            .saturating_add((TAR_RECORDSIZE * 4) as u64),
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
    Ok((
        pending,
        raw_bytes,
        compressed_bytes,
        started.elapsed().as_secs_f64(),
    ))
}

enum ArchiveReader {
    Raw(File),
    Decompressor {
        child: Child,
        stdout: std::process::ChildStdout,
    },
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
        let meta = fs::symlink_metadata(archive).map_err(|e| {
            format!(
                "missing or unreadable delivery archive '{}': {e}",
                archive.display()
            )
        })?;
        if meta.file_type().is_symlink()
            || !meta.file_type().is_file()
            || meta.len() == 0
            || meta.len() > MAX_DELIVERY_ARCHIVE_BYTES
        {
            return Err(format!(
                "delivery archive '{}' is missing, a symlink, empty, or oversized",
                archive.display()
            ));
        }
        let mut probe = [0u8; TAR_BLOCKSIZE];
        let n = File::open(archive)
            .and_then(|mut f| f.read(&mut probe))
            .map_err(|e| format!("cannot read '{}': {e}", archive.display()))?;

        if n >= 4 && probe[..4] == [0x28, 0xb5, 0x2f, 0xfd] {
            validate_zstd_single_frame(archive, MAX_DELIVERY_ARCHIVE_BYTES)?;
            let src = File::open(archive)
                .map_err(|e| format!("cannot open '{}': {e}", archive.display()))?;
            let mut cmd = Command::new("zstd");
            cmd.args(["-q", "-d", "-c", "-M64MiB", "--check", "--no-pass-through"])
                .env_remove("ZSTD_CLEVEL")
                .env_remove("ZSTD_NBTHREADS");
            let mut child = cmd
                .stdin(Stdio::from(src))
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("failed to spawn zstd: {e}"))?;
            let stdout = child.stdout.take().ok_or("zstd stdout unavailable")?;
            Ok(Self::Decompressor { child, stdout })
        } else if n >= 2 && probe[..2] == [0x1f, 0x8b] {
            let src = File::open(archive)
                .map_err(|e| format!("cannot open '{}': {e}", archive.display()))?;
            let mut cmd = if pigz_available() {
                let mut c = Command::new("pigz");
                c.args(["-d", "-c"]).env_remove("GZIP").env_remove("PIGZ");
                c
            } else {
                let mut c = Command::new("gzip");
                c.args(["-d", "-c"]).env_remove("GZIP");
                c
            };
            let mut child = cmd
                .stdin(Stdio::from(src))
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("failed to spawn gzip: {e}"))?;
            let stdout = child.stdout.take().ok_or("gzip stdout unavailable")?;
            Ok(Self::Decompressor { child, stdout })
        } else if n == TAR_BLOCKSIZE && &probe[257..262] == b"ustar" {
            File::open(archive)
                .map(Self::Raw)
                .map_err(|e| format!("cannot open '{}': {e}", archive.display()))
        } else {
            Err(format!(
                "unsupported delivery archive format in '{}'",
                archive.display()
            ))
        }
    }

    fn finish(self) -> Result<(), String> {
        match self {
            Self::Raw(_) => Ok(()),
            Self::Decompressor { mut child, stdout } => {
                drop(stdout);
                if !child
                    .wait()
                    .map_err(|e| format!("decompressor wait failed: {e}"))?
                    .success()
                {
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

pub(super) fn read_expected_metadata_member<R: Read>(
    reader: &mut R,
    expected_name: &str,
) -> Result<Vec<u8>, String> {
    let hdr = read_next_ustar_member(reader)?
        .ok_or_else(|| format!("missing required delivery metadata member '{expected_name}'"))?;
    if hdr.name != expected_name
        || hdr.typeflag != b'0'
        || hdr.size == 0
        || hdr.size > MAX_BUNDLE_JSON_BYTES as u64
    {
        return Err(format!(
            "invalid delivery metadata member '{}' (expected '{expected_name}')",
            hdr.name
        ));
    }
    let mut data = vec![0u8; usize::try_from(hdr.size).unwrap_or(0)];
    read_exact_or_truncated(reader, &mut data)?;
    read_checked_tar_padding(reader, hdr.size)?;
    Ok(data)
}

pub(super) fn extract_expected_payload_members<R: Read>(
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
            let &canon_mode = seen_modes.get(&hdr.linkname).ok_or_else(|| {
                format!(
                    "hardlink '{}' references unseen target '{}'",
                    hdr.name, hdr.linkname
                )
            })?;
            if expected_files.get(&hdr.linkname) != Some(expected_sha) || hdr.mode != canon_mode {
                return Err(format!(
                    "hardlink '{}' metadata differs from target '{}'",
                    hdr.name, hdr.linkname
                ));
            }
            let canon_dst = resolve_checked_existing_path(bundle_out, &hdr.linkname)?;
            if fs::hard_link(&canon_dst, &dst).is_err() {
                fs::copy(&canon_dst, &dst)
                    .map_err(|e| format!("failed to copy hardlink '{}': {e}", hdr.name))?;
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
                    out_f
                        .write_all(&buf[..chunk])
                        .map_err(|e| format!("write error: {e}"))?;
                    rem -= chunk as u64;
                }
                out_f.flush().map_err(|e| format!("flush error: {e}"))?;
            }
            read_checked_tar_padding(reader, hdr.size)?;
            if executable_paths.contains(&hdr.name) && (hdr.mode & 0o111) == 0 {
                return Err(format!(
                    "delivery executable '{}' has non-executable mode {:o}",
                    hdr.name, hdr.mode
                ));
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
        return Err(format!(
            "output bundle directory '{}' must not already exist",
            bundle_out.display()
        ));
    }
    let (plan_obj, policy) = load_plan_and_policy(plan_file, policy_file)?;

    let started = Instant::now();
    if let Some(parent) = bundle_out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create '{}': {e}", parent.display()))?;
    }
    fs::create_dir(bundle_out)
        .map_err(|e| format!("cannot create '{}': {e}", bundle_out.display()))?;

    let unpack_res = (|| -> Result<JsonValue, String> {
        let mut common_reader = ArchiveReader::open_checked(common_archive)?;
        let common_step = (|| -> Result<(String, ParsedBundle, DeliveryLayout), String> {
            let mf_raw = read_expected_metadata_member(&mut common_reader, "manifest.json")?;
            let mf_sha = sha256_hex(&mf_raw);
            let mf_text = std::str::from_utf8(&mf_raw)
                .map_err(|_| "manifest.json must be UTF-8".to_string())?;
            let mf_obj = parse_json_strict(mf_text)
                .map_err(|e| format!("invalid manifest.json in common archive: {e}"))?
                .as_object()
                .ok_or("manifest.json must be a JSON object")?
                .clone();
            let parsed = ParsedBundle::from_manifest(mf_obj)?;
            let deliv = compute_delivery_layout(&parsed, plan_obj.as_ref(), &policy, diagnostic)?;
            if !deliv.partitions.iter().any(|p| p == partition) {
                return Err(format!(
                    "unknown delivery partition '{partition}' for parent manifest"
                ));
            }
            let common_rcpt =
                read_expected_metadata_member(&mut common_reader, &policy.receipt_names.0)?;
            verify_delivery_receipt(
                &common_rcpt,
                &mf_sha,
                "common",
                &deliv.layout["common"],
                diagnostic,
            )?;

            fs::write(
                prepare_checked_output_path(bundle_out, "manifest.json")?,
                &mf_raw,
            )
            .map_err(|e| format!("write error: {e}"))?;
            fs::write(
                prepare_checked_output_path(bundle_out, &policy.receipt_names.0)?,
                &common_rcpt,
            )
            .map_err(|e| format!("write error: {e}"))?;

            let common_exec: BTreeSet<String> = deliv.layout["common"]
                .iter()
                .map(|b| parsed.binaries[b].path.clone())
                .collect();
            extract_expected_payload_members(
                &mut common_reader,
                bundle_out,
                &deliv.files["common"],
                &common_exec,
            )?;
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
            let part_rcpt =
                read_expected_metadata_member(&mut payload_reader, &policy.receipt_names.1)?;
            verify_delivery_receipt(
                &part_rcpt,
                &mf_sha,
                partition,
                &deliv.layout[partition],
                diagnostic,
            )?;
            fs::write(
                prepare_checked_output_path(bundle_out, &policy.receipt_names.1)?,
                &part_rcpt,
            )
            .map_err(|e| format!("write error: {e}"))?;
            let part_exec: BTreeSet<String> = deliv.layout[partition]
                .iter()
                .map(|b| parsed.binaries[b].path.clone())
                .collect();
            extract_expected_payload_members(
                &mut payload_reader,
                bundle_out,
                &deliv.files[partition],
                &part_exec,
            )?;
            Ok(())
        })();

        match payload_step {
            Ok(()) => payload_reader.finish()?,
            Err(err) => {
                payload_reader.abort();
                return Err(err);
            }
        }

        let mut active_bins: Vec<String> = deliv.layout["common"]
            .iter()
            .chain(deliv.layout[partition].iter())
            .cloned()
            .collect();
        active_bins.sort();
        for bname in &active_bins {
            let b = &parsed.binaries[bname];
            let verified_sha = deliv.files["common"]
                .get(&b.path)
                .or_else(|| deliv.files[partition].get(&b.path));
            if verified_sha.map(String::as_str) != Some(b.sha256.as_str()) {
                return Err(format!(
                    "unpacked binary '{}' missing verified extraction digest",
                    b.path
                ));
            }
            let (size, mode) = stat_regular_file_size_and_mode(&resolve_checked_existing_path(
                bundle_out, &b.path,
            )?)?;
            if (b.bytes > 0 && size != b.bytes) || !is_executable_mode(mode) {
                return Err(format!(
                    "unpacked binary '{}' failed final size or executable mode check",
                    b.path
                ));
            }
        }

        let extracted_files = deliv.files["common"].len() + deliv.files[partition].len();
        let mut rep = BTreeMap::new();
        jput_str(&mut rep, "partition", partition);
        jput(&mut rep, "diagnostic_only", JsonValue::Bool(diagnostic));
        jput_str(&mut rep, "parent_manifest_sha256", &mf_sha);
        jput(&mut rep, "included_binaries", jarr_strs(active_bins));
        jput(
            &mut rep,
            "extracted_files",
            JsonValue::Int(i64::try_from(extracted_files).unwrap_or(0)),
        );
        jput(
            &mut rep,
            "elapsed_seconds",
            JsonValue::NumberRaw(format!("{:.3}", started.elapsed().as_secs_f64())),
        );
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
        Ok(
            compute_delivery_layout(&ctx.bundle, ctx.plan.as_ref(), &ctx.policy, cli.diagnostic)?
                .to_json_value(),
        )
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
    let codec = match cli
        .codec
        .as_deref()
        .map_or(Ok(ArchiveCodec::Gzip), ArchiveCodec::parse)
    {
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
    emit_cli_json_result(pack_delivery_archives_with_jobs(
        &bdir,
        &odir,
        cli.plan_file.as_deref(),
        cli.policy_file.as_deref(),
        codec,
        cli.diagnostic,
        cli.jobs,
    ))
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
    let (Some(c_arch), Some(p_arch), Some(b_out), Some(part)) =
        (cli.common, cli.payload, cli.bundle, cli.partition)
    else {
        eprintln!("error: unpack-delivery requires --common, --payload, --bundle, and --partition");
        return 2;
    };
    emit_cli_json_result(unpack_delivery_archives(
        &c_arch,
        &p_arch,
        &b_out,
        &part,
        cli.plan_file.as_deref(),
        cli.policy_file.as_deref(),
        cli.diagnostic,
    ))
}
