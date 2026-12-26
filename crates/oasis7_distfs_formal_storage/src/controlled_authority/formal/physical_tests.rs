use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
pub(super) struct Fixture(pub(super) PathBuf);
impl Fixture {
    pub(super) fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "oasis7-physical-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        fs::write(p.join("formal-checkpoint-v1.cbor"), b"checkpoint").unwrap();
        let objects = p.join("formal-objects-v1");
        fs::create_dir(&objects).unwrap();
        initialize(&objects).unwrap();
        Self(objects)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}
pub(super) fn object(bytes: Vec<u8>) -> (String, Vec<u8>) {
    (blake3::hash(&bytes).to_hex().to_string(), bytes)
}
#[test]
fn physical_lease_conflict_identifies_guard_and_preserves_exclusion() {
    let fixture = Fixture::new();
    let writer = pin(&fixture.0, true).unwrap().unwrap();
    let error = pin(&fixture.0, false).unwrap_err();
    let FormalError::Conflict(message) = error else {
        panic!("lock contention must remain Conflict: {error:?}");
    };
    assert!(
        message.contains(&format!("root={:?}", fixture.0)),
        "{message}"
    );
    assert!(message.contains("mode=shared"), "{message}");
    assert!(message.contains("WouldBlock"), "{message}");
    assert!(
        message.contains(&format!("pid={}", std::process::id())),
        "{message}"
    );
    #[cfg(unix)]
    {
        let metadata = writer.0.metadata().unwrap();
        assert!(
            message.contains(&format!("dev={} inode={}", metadata.dev(), metadata.ino())),
            "{message}"
        );
    }
    drop(writer);
    let reader = pin(&fixture.0, false).unwrap().unwrap();
    assert!(matches!(
        pin(&fixture.0, true),
        Err(FormalError::Conflict(_))
    ));
    drop(reader);
    assert!(pin(&fixture.0, true).is_ok());
}
#[test]
#[cfg(unix)]
fn physical_publication_readback_decodes_each_shared_frame_once() {
    let fixture = Fixture::new();
    let mut objects = (0..256)
        .map(|index| object(format!("{index:05}{}", "shared-node".repeat(100)).into_bytes()))
        .collect::<Vec<_>>();
    objects.sort_by(|left, right| left.0.cmp(&right.0));
    FRAME_DECODES.with(|count| count.set(0));
    assert!(persist(&fixture.0, &objects).unwrap());
    let (_, recipe) = selector(&fixture.0.join(&objects[0].0), &objects[0].0)
        .unwrap()
        .unwrap();
    assert!(recipe.frames.len() < objects.len());
    FRAME_DECODES.with(|count| {
        assert_eq!(
            count.get(),
            recipe.frames.len(),
            "publication must independently decode shared frames once, then hash each logical object"
        );
    });
    FRAME_DECODES.with(|count| count.set(0));
    assert!(persist(&fixture.0, &objects).unwrap());
    FRAME_DECODES.with(|count| {
        assert_eq!(
            count.get(),
            recipe.frames.len(),
            "an existing batch also reads fresh once"
        );
    });
    for (id, bytes) in &objects {
        assert_eq!(
            read_object(&fixture.0.join(id), id, true).unwrap().as_ref(),
            Some(bytes)
        );
    }
}
#[test]
fn exact_bytes_and_cross_frame_range_survive_restart() {
    let f = Fixture::new();
    let o = object((0..200000).map(|n| (n % 251) as u8).collect());
    assert!(persist(&f.0, std::slice::from_ref(&o)).unwrap());
    assert_eq!(
        read_object(&f.0.join(&o.0), &o.0, true).unwrap().unwrap(),
        o.1
    );
    for (offset, limit) in [(0, 1), (65520, 120), (180000, 65536), (200000, 1)] {
        let (len, range) = read_range(&f.0.join(&o.0), &o.0, offset, limit)
            .unwrap()
            .unwrap();
        assert_eq!(len, 200000);
        assert_eq!(
            range,
            o.1[offset as usize..(offset as usize + limit as usize).min(o.1.len())]
        );
    }
    assert_eq!(
        read_range(&f.0.join(&o.0), &o.0, 200001, 1).unwrap_err(),
        FormalError::Invalid("physical logical range offset".into())
    );
}
#[test]
fn pack_aliases_share_recipe_and_frames_and_corruption_never_falls_back() {
    let f = Fixture::new();
    let mut objects = (0..128)
        .map(|i| object(format!("{i:05}{}", "x".repeat(1024)).into_bytes()))
        .collect::<Vec<_>>();
    objects.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(persist(&f.0, &objects).unwrap());
    for (id, bytes) in &objects {
        assert_eq!(
            super::super::business_pack::read_object(&f.0.join(id), id)
                .unwrap()
                .as_ref(),
            Some(bytes)
        );
    }
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(f.0.join(SELECTORS).join(&objects[0].0))
            .unwrap()
            .ino(),
        fs::metadata(f.0.join(SELECTORS).join(&objects[1].0))
            .unwrap()
            .ino()
    );
    let (_, recipe) = selector(&f.0.join(&objects[0].0), &objects[0].0)
        .unwrap()
        .unwrap();
    fs::write(f.0.join(FRAMES).join(&recipe.frames[0].stored), b"broken").unwrap();
    assert_eq!(
        read_object(&f.0.join(&objects[0].0), &objects[0].0, false).unwrap_err(),
        FormalError::Invalid("physical stored checksum".into())
    );
}
#[test]
fn explicit_selector_avoids_raw_magic_ambiguity_and_rejects_alias_substitution() {
    let f = Fixture::new();
    let raw = object(b"oasis7.formal.physical.v1\nnot metadata".to_vec());
    fs::write(f.0.join(&raw.0), &raw.1).unwrap();
    assert_eq!(
        super::super::business_pack::read_object(&f.0.join(&raw.0), &raw.0)
            .unwrap()
            .unwrap(),
        raw.1
    );
    let o = object(vec![2; 100000]);
    assert!(persist(&f.0, std::slice::from_ref(&o)).unwrap());
    assert!(!f.0.join(&o.0).exists());
    fs::write(f.0.join(&o.0), &o.1).unwrap();
    assert_eq!(
        read_object(&f.0.join(&o.0), &o.0, false).unwrap_err(),
        FormalError::Invalid("physical ambiguous canonical alias changed".into())
    );
}
#[test]
fn small_raw_and_duplicate_frames_do_not_grow_redundant_payload() {
    let f = Fixture::new();
    let small = object(vec![4; 100]);
    assert!(!persist(&f.0, &[small]).unwrap());
    let a = object(vec![7; 200000]);
    assert!(persist(&f.0, &[a]).unwrap());
    let before = fs::read_dir(f.0.join(FRAMES)).unwrap().count();
    let mut b = vec![7; 200000];
    b.extend_from_slice(b"tail");
    let b = object(b);
    assert!(persist(&f.0, std::slice::from_ref(&b)).unwrap());
    assert!(fs::read_dir(f.0.join(FRAMES)).unwrap().count() <= before + 1);
    assert_eq!(
        read_object(&f.0.join(&b.0), &b.0, false).unwrap().unwrap(),
        b.1
    );
}

#[test]
fn private_frame_selector_and_alias_interruptions_recover_exact_batch_on_reopen_retry() {
    for stage in 1..=3 {
        let fixture = Fixture::new();
        let _surviving_reader = pin(&fixture.0, false).unwrap();
        let mut objects = vec![object(vec![31; 100000]), object(vec![32; 100000])];
        objects.sort_by(|a, b| a.0.cmp(&b.0));
        publication::fail_at(stage);
        assert!(matches!(
            persist(&fixture.0, &objects),
            Err(FormalError::Io(_) | FormalError::Invalid(_))
        ));
        initialize(&fixture.0).unwrap();
        // Retry can be a strict subset of the interrupted batch.
        assert!(persist(&fixture.0, &objects[..1]).unwrap());
        if stage == 1 {
            assert!(persist(&fixture.0, &objects[1..]).unwrap());
        }
        for (id, bytes) in &objects {
            assert_eq!(
                super::super::business_pack::read_object(&fixture.0.join(id), id)
                    .unwrap()
                    .as_ref(),
                Some(bytes)
            );
        }
    }
}

#[test]
fn physical_recipe_descriptor_bitrot_rejects_range_without_full_logical_decode() {
    let f = Fixture::new();
    let value = object(vec![73; 200000]);
    assert!(persist(&f.0, std::slice::from_ref(&value)).unwrap());
    let selected = f.0.join(SELECTORS).join(&value.0);
    let mut bytes = fs::read(&selected).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&selected, bytes).unwrap();
    assert!(matches!(
        read_range(&f.0.join(&value.0), &value.0, 0, 1),
        Err(FormalError::Invalid(reason)) if reason.contains("physical recipe")
    ));
    assert!(matches!(
        read_object(&f.0.join(&value.0), &value.0, false),
        Err(FormalError::Invalid(reason)) if reason.contains("physical recipe")
    ));
}

#[test]
fn enabled_store_never_recreates_missing_fixed_fence_or_retention_head() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.0.join(GUARD)).unwrap();
    assert_eq!(
        initialize(&fixture.0).unwrap_err(),
        FormalError::Invalid("enabled physical store lost its fixed fence".into())
    );
    assert!(!fixture.0.join(GUARD).exists());
    let fixture = Fixture::new();
    fs::remove_file(fixture.0.join(PUBLICATION_GUARD)).unwrap();
    assert_eq!(
        initialize(&fixture.0).unwrap_err(),
        FormalError::Invalid("enabled physical store lost its fixed fence".into())
    );
    assert!(!fixture.0.join(PUBLICATION_GUARD).exists());
    let fixture = Fixture::new();
    fs::remove_file(fixture.0.join(".retained-logical-v1").join("head.cbor")).unwrap();
    assert!(matches!(
        initialize(&fixture.0),
        Err(FormalError::Io(_) | FormalError::Invalid(_))
    ));
    assert!(
        !fixture
            .0
            .join(".retained-logical-v1")
            .join("head.cbor")
            .exists()
    );
}

#[test]
fn independent_readback_amortizes_recipe_sync_but_never_caches_logical_verification() {
    let fixture = Fixture::new();
    let mut values = vec![object(vec![91; 100000]), object(vec![92; 100000])];
    values.sort_by(|a, b| a.0.cmp(&b.0));
    publication::reset_recipe_syncs();
    persist(&fixture.0, &values).unwrap();
    assert_eq!(
        publication::recipe_syncs(),
        1,
        "persist syncs the shared recipe once while reading every object"
    );
    let markers = fixture.0.parent().unwrap().join("sync-markers");
    fs::create_dir(&markers).unwrap();
    for (id, bytes) in &values {
        assert_eq!(
            super::super::business_pack::read_object_durable_once(
                &fixture.0.join(id),
                id,
                &markers
            )
            .unwrap()
            .as_ref(),
            Some(bytes)
        );
    }
    assert_eq!(fs::read_dir(&markers).unwrap().count(), 1);
    let (_, recipe) = selector(&fixture.0.join(&values[0].0), &values[0].0)
        .unwrap()
        .unwrap();
    fs::write(
        fixture.0.join(FRAMES).join(&recipe.frames[0].stored),
        b"corrupt",
    )
    .unwrap();
    assert!(matches!(
        super::super::business_pack::read_object_durable_once(
            &fixture.0.join(&values[0].0),
            &values[0].0,
            &markers
        ),
        Err(FormalError::Invalid(reason)) if reason.contains("physical") || reason.contains("checksum")
    ));
    assert!(
        matches!(
            persist(&fixture.0, &values),
            Err(FormalError::Invalid(reason)) if reason.contains("physical") || reason.contains("checksum")
        ),
        "new publication cannot reuse prior readback evidence after corruption"
    );
}

#[test]
fn long_reader_allows_serialized_immutable_append_but_fences_retirement() {
    let fixture = Fixture::new();
    let reader = pin(&fixture.0, false).unwrap();
    let value = object(vec![101; 100000]);
    let writer = publication_guard(&fixture.0).unwrap();
    assert!(
        matches!(
            publication_guard(&fixture.0),
            Err(FormalError::Conflict(reason)) if reason == "physical publication busy"
        ),
        "two publishers must not overlap"
    );
    assert!(matches!(
        pin(&fixture.0, true),
        Err(FormalError::Conflict(reason)) if reason.contains("physical reader/writer lease busy")
    ));
    assert!(persist_guarded(&fixture.0, std::slice::from_ref(&value), &writer).unwrap());
    drop(writer);
    // The legacy/raw fallback and retention ledger use the SAME writer fence.
    let raw = object(vec![102; 100]);
    super::super::business_pack::persist(
        &fixture.0,
        &[super::super::business_index::BusinessIndexNodeWriteV1 {
            digest: raw.0.clone(),
            bytes: raw.1.clone(),
        }],
    )
    .unwrap();
    assert_eq!(
        super::super::business_pack::read_object(&fixture.0.join(&raw.0), &raw.0).unwrap(),
        Some(raw.1)
    );
    initialize(&fixture.0).unwrap();
    assert!(matches!(
        pin(&fixture.0, true),
        Err(FormalError::Conflict(reason)) if reason.contains("physical reader/writer lease busy")
    ));
    drop(reader);
    assert!(pin(&fixture.0, true).is_ok());
}

#[test]
fn parsed_recipe_cache_rechecks_current_bytes_and_touched_frames_after_same_inode_mutation() {
    let fixture = Fixture::new();
    let mut values = vec![object(vec![71; 100000]), object(vec![72; 100000])];
    values.sort_by(|a, b| a.0.cmp(&b.0));
    persist(&fixture.0, &values).unwrap();
    for (id, bytes) in &values {
        assert_eq!(
            read_object(&fixture.0.join(id), id, false)
                .unwrap()
                .as_ref(),
            Some(bytes)
        );
    }
    let selected = fixture.0.join(SELECTORS).join(&values[0].0);
    let mut encoded = read(&selected, META_LIMIT).unwrap();
    let original = encoded.clone();
    let index = encoded.len() - 1;
    encoded[index] ^= 1;
    let mut file = OpenOptions::new().write(true).open(&selected).unwrap();
    file.write_all(&encoded).unwrap();
    file.sync_all().unwrap();
    assert!(matches!(
        read_object(&fixture.0.join(&values[0].0), &values[0].0, false),
        Err(FormalError::Invalid(reason)) if reason.contains("physical recipe")
    ));
    drop(file);
    fs::write(&selected, &original).unwrap();
    let (_, parsed) = selector(&fixture.0.join(&values[0].0), &values[0].0)
        .unwrap()
        .unwrap();
    let frame = fixture.0.join(FRAMES).join(&parsed.frames[0].stored);
    let mut bytes = fs::read(&frame).unwrap();
    bytes[0] ^= 1;
    fs::write(frame, bytes).unwrap();
    assert_eq!(
        read_object(&fixture.0.join(&values[0].0), &values[0].0, false).unwrap_err(),
        FormalError::Invalid("physical stored checksum".into())
    );
}

#[test]
fn legacy_zstd_0133_recipe_frame_and_hash_checks_survive_reads() {
    let fixture = Fixture::new();
    let raw: Vec<u8> = (0..65536)
        .map(|i| ((i % 251) ^ ((i / 4096) % 17)) as u8)
        .collect();
    let id = "0f227458a96cb2b18610d9624d5750390613bf9e84107e46ff48902b5b31be88";
    let stored = "7436b6db87568eb99f55de4c9aa7eb79af33f6825126299f096a992850dbe65c";
    let frame = include_bytes!("../../../tests/fixtures/zstd-0.13.3-level3-bulk.zst");
    let descriptor = include_bytes!("../../../tests/fixtures/zstd-0.13.3-recipe-v1.cbor");
    assert_eq!(blake3::hash(&raw).to_hex().as_str(), id);
    assert_eq!(blake3::hash(frame).to_hex().as_str(), stored);
    let frame_path = fixture.0.join(FRAMES).join(stored);
    let selector_path = fixture.0.join(SELECTORS).join(id);
    fs::write(&frame_path, frame).unwrap();
    fs::write(&selector_path, descriptor).unwrap();
    let path = fixture.0.join(id);
    assert_eq!(read_object(&path, id, true).unwrap().unwrap(), raw);
    for (offset, limit) in [(0, 1), (4090, 64), (65520, 64), (65536, 1)] {
        let (total, bytes) = read_range(&path, id, offset as u64, limit as u32)
            .unwrap()
            .unwrap();
        assert_eq!(total, raw.len() as u64);
        assert_eq!(bytes, raw[offset..raw.len().min(offset + limit)]);
    }
    let mut corrupt = frame.to_vec();
    corrupt[10] ^= 1;
    fs::write(&frame_path, corrupt).unwrap();
    let error = read_object(&path, id, true).unwrap_err();
    assert!(format!("{error:?}").contains("physical stored checksum"));
    fs::write(&frame_path, frame).unwrap();
    let mut recipe = decode_recipe(descriptor).unwrap();
    recipe.frames[0].original = "0".repeat(64);
    fs::write(&selector_path, encode_recipe(&recipe).unwrap()).unwrap();
    let error = read_object(&path, id, true).unwrap_err();
    assert!(format!("{error:?}").contains("physical decoded length/checksum"));
}

#[test]
fn create_with_writer_removes_newly_opened_file_on_write_error_without_touching_existing() {
    let dir = super::tests_temp_dir_for_roots();
    let target = dir.join("partial.bin");
    let err = super::create_with_writer(&target, |file| {
        file.write_all(b"partial").map_err(super::io)?;
        Err(super::io(std::io::Error::other("injected sync error")))
    });
    assert!(err.is_err());
    assert!(!target.exists(), "failed create must unlink partial file");

    fs::write(&target, b"committed").unwrap();
    let collision = super::create_with_writer(&target, |_| Ok(()));
    assert!(collision.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"committed");
    let _ = fs::remove_dir_all(dir);
}
