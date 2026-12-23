use super::super::super::tests::{Fixture, object};
use super::*;
fn memory() -> MemoryBudget {
    MemoryBudget::new(256 << 20, 0).unwrap()
}
fn work() -> GenerationSelectedReadWorkV1 {
    GenerationSelectedReadWorkV1 {
        remaining_steps: 1_000_000,
        remaining_read_bytes: 128 << 20,
    }
}
#[test]
fn opened_metadata_kernel_charges_retries_short_reads_and_rejects_length_changes() {
    struct Short {
        bytes: std::io::Cursor<Vec<u8>>,
        interrupted: bool,
    }
    impl Read for Short {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let count = out.len().min(2);
            self.bytes.read(&mut out[..count])
        }
    }
    let memory = memory();
    let mut w = work();
    let before = (w.remaining_steps, w.remaining_read_bytes);
    let out = read_opened_exact_bounded_v1(
        &mut Short {
            bytes: std::io::Cursor::new(vec![1, 2, 3, 4]),
            interrupted: false,
        },
        4,
        &memory,
        &mut w,
        &mut || false,
    )
    .unwrap();
    assert_eq!(out.as_slice(), &[1, 2, 3, 4]);
    assert_eq!(before.0 - w.remaining_steps, 4);
    assert_eq!(before.1 - w.remaining_read_bytes, 11);
    assert_eq!(memory.used(), out.reserved_bytes());
    drop(out);
    assert_eq!(memory.used(), 0);
    for (length, message) in [(3, "metadata grew"), (5, "truncated metadata")] {
        let error = read_opened_exact_bounded_v1(
            &mut std::io::Cursor::new([1, 2, 3, 4]),
            length,
            &memory,
            &mut w,
            &mut || false,
        )
        .unwrap_err();
        assert!(matches!(error, FormalError::Invalid(ref s) if s.contains(message)));
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn shared_reader_keeps_generation_write_mode_rejection() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let path = f.0.join("metadata");
    fs::write(&path, b"metadata").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
    let memory = memory();
    assert_selected_read_err(
        &read_metadata(&path, 1024, &memory, &mut work(), &mut || false),
        "read_metadata(&path, 1024, &memory, &mut work(), &mut || false)",
    );
    assert_eq!(memory.used(), 0);
}
fn finish(root: &Path) -> String {
    let mut session = GenerationSession::default();
    for _ in 0..100 {
        let p = advance_with_session(root, &mut session).unwrap();
        if !p.building {
            return p.selected.unwrap();
        }
    }
    panic!("generation did not finish")
}
fn consume(
    path: &Path,
    id: &str,
    memory: &MemoryBudget,
    w: &mut GenerationSelectedReadWorkV1,
    stop: &mut impl FnMut() -> bool,
) -> Result<Option<ReservedValue<Vec<u8>>>, FormalError> {
    let mut physical = super::super::PhysicalReadWorkV1 {
        remaining_steps: w.remaining_steps,
        remaining_read_bytes: w.remaining_read_bytes,
        remaining_metadata_bytes: w.remaining_read_bytes,
    };
    let result = super::super::read_unknown_length_durable_v1(
        path,
        id,
        1 << 20,
        memory,
        &mut physical,
        stop,
    );
    w.remaining_steps = physical.remaining_steps;
    w.remaining_read_bytes = physical.remaining_read_bytes;
    if let Some(out) = result? {
        return Ok(Some(out));
    }
    let mut legacy = super::super::super::super::business_pack::LegacyReadWorkV1 {
        remaining_steps: w.remaining_steps,
        remaining_read_bytes: w.remaining_read_bytes,
    };
    let result = super::super::super::super::business_pack::read_legacy_unknown_length_durable_v1(
        path,
        id,
        1 << 20,
        memory,
        &mut legacy,
        stop,
    );
    w.remaining_steps = legacy.remaining_steps;
    w.remaining_read_bytes = legacy.remaining_read_bytes;
    result
}
#[test]
fn actual_raw_pack_and_physical_overlay_consume_while_root_is_pinned() {
    for mode in 0..3 {
        let f = Fixture::new();
        let value = object(vec![43; 2000]);
        if mode == 0 {
            fs::write(f.0.join(&value.0), &value.1).unwrap();
        } else if mode == 1 {
            let legacy = f.0.join(".legacy-test");
            fs::create_dir(&legacy).unwrap();
            super::super::super::super::business_pack::persist(
                &legacy,
                &[
                    super::super::super::super::business_index::BusinessIndexNodeWriteV1 {
                        digest: value.0.clone(),
                        bytes: value.1.clone(),
                    },
                ],
            )
            .unwrap();
            fs::hard_link(legacy.join(&value.0), f.0.join(&value.0)).unwrap();
        } else {
            let padding = object(vec![91; 128 * 1024]);
            let mut batch = vec![value.clone(), padding];
            batch.sort_by(|left, right| left.0.cmp(&right.0));
            assert!(persist(&f.0, &batch).unwrap());
            assert!(f.0.join(SELECTORS).join(&value.0).is_file());
        }
        let memory = memory();
        let mut w = work();
        let out = with_selected_path_bounded_v1(
            &f.0.join(&value.0),
            &value.0,
            &memory,
            &mut w,
            &mut || false,
            |selected, w, stop| {
                assert_selected_read_err(
                    &pin(&f.0, true),
                    "actual shared pin must outlive callback",
                );
                consume(selected, &value.0, &memory, w, stop)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(&**out, &value.1);
        assert_eq!(memory.used(), out.reserved_bytes());
        drop(out);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn actual_generation_member_and_late_overlay_match_original_payload() {
    let f = Fixture::new();
    let selected = object(vec![54; 4000]);
    fs::write(f.0.join(&selected.0), &selected.1).unwrap();
    roots::retain(&f.0, std::slice::from_ref(&selected.0)).unwrap();
    let generation = finish(&f.0);
    let overlay = object(b"late overlay".to_vec());
    fs::write(f.0.join(&overlay.0), &overlay.1).unwrap();
    let memory = memory();
    let mut w = work();
    for (value, in_generation) in [(&selected, true), (&overlay, false)] {
        let out = with_selected_path_bounded_v1(
            &f.0.join(&value.0),
            &value.0,
            &memory,
            &mut w,
            &mut || false,
            |path, w, stop| {
                assert_eq!(
                    path.parent().unwrap(),
                    if in_generation {
                        f.0.join(GENERATIONS).join(&generation)
                    } else {
                        f.0.clone()
                    }
                );
                assert_selected_read_err(&pin(&f.0, true), "pin(&f.0, true)");
                consume(path, &value.0, &memory, w, stop)
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(&**out, &value.1);
        drop(out);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn selected_missing_never_falls_back_to_existing_stale_overlay() {
    let f = Fixture::new();
    let value = object(vec![62; 4000]);
    fs::write(f.0.join(&value.0), &value.1).unwrap();
    roots::retain(&f.0, std::slice::from_ref(&value.0)).unwrap();
    let generation = finish(&f.0);
    let dir = f.0.join(GENERATIONS).join(generation);
    for p in [dir.join(&value.0), dir.join(SELECTORS).join(&value.0)] {
        match fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("{e}"),
        }
    }
    fs::write(f.0.join(&value.0), &value.1).unwrap();
    let memory = memory();
    let mut called = false;
    let error = with_selected_path_bounded_v1(
        &f.0.join(&value.0),
        &value.0,
        &memory,
        &mut work(),
        &mut || false,
        |_, _, _| {
            called = true;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("selected generation object missing"),
        "{error}"
    );
    assert!(!called);
    assert_eq!(memory.used(), 0);
}
#[test]
fn fresh_current_manifest_and_catalog_corruption_are_errors_not_overlay() {
    for mode in 0..3 {
        let f = Fixture::new();
        let value = object(vec![63; 4000]);
        fs::write(f.0.join(&value.0), &value.1).unwrap();
        roots::retain(&f.0, std::slice::from_ref(&value.0)).unwrap();
        let generation = finish(&f.0);
        let memory = memory();
        with_selected_path_bounded_v1(
            &f.0.join(&value.0),
            &value.0,
            &memory,
            &mut work(),
            &mut || false,
            |_, _, _| Ok(()),
        )
        .unwrap();
        let dir = f.0.join(GENERATIONS).join(&generation);
        let path = match mode {
            0 => f.0.join(CURRENT),
            1 => dir.join(MANIFEST),
            _ => unique_catalog_corruption_target(
                fs::read_dir(dir.join(catalog::CATALOG))
                    .unwrap()
                    .map(Result::unwrap),
            ),
        };
        fs::write(path, b"corrupt metadata").unwrap();
        let mut called = false;
        assert_selected_read_err(
            &with_selected_path_bounded_v1(
                &f.0.join(&value.0),
                &value.0,
                &memory,
                &mut work(),
                &mut || false,
                |_, _, _| {
                    called = true;
                    Ok(())
                },
            ),
            "with_selected_path_bounded_v1( &f.0.join(&value.0), &value.0, &memory...",
        );
        assert!(!called);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn continuous_budget_cancel_and_memory_failure_never_enter_consumer() {
    let f = Fixture::new();
    let value = object(vec![64; 4000]);
    fs::write(f.0.join(&value.0), &value.1).unwrap();
    roots::retain(&f.0, std::slice::from_ref(&value.0)).unwrap();
    finish(&f.0);
    for mode in 0..4 {
        let memory = if mode == 2 {
            MemoryBudget::new(0, 0).unwrap()
        } else {
            memory()
        };
        let mut w = work();
        if mode == 0 {
            w.remaining_steps = 0;
        }
        if mode == 1 {
            w.remaining_read_bytes = 0;
        }
        let mut called = false;
        let mut observations = 0;
        assert_selected_read_err(
            &with_selected_path_bounded_v1(
                &f.0.join(&value.0),
                &value.0,
                &memory,
                &mut w,
                &mut || {
                    observations += 1;
                    mode == 3 && observations >= 4
                },
                |_, _, _| {
                    called = true;
                    Ok(())
                },
            ),
            "with_selected_path_bounded_v1( &f.0.join(&value.0), &value.0, &memory...",
        );
        assert!(!called);
        assert_eq!(memory.used(), 0);
    }
    let memory = memory();
    let mut w = work();
    let initial = w.remaining_read_bytes;
    with_selected_path_bounded_v1(
        &f.0.join(&value.0),
        &value.0,
        &memory,
        &mut w,
        &mut || false,
        |_, _, _| Ok(()),
    )
    .unwrap();
    let spent = initial - w.remaining_read_bytes;
    assert!(spent > 0);
    w.remaining_read_bytes = spent - 1;
    assert_selected_read_err(
        &with_selected_path_bounded_v1(
            &f.0.join(&value.0),
            &value.0,
            &memory,
            &mut w,
            &mut || false,
            |_, _, _| Ok(()),
        ),
        "with_selected_path_bounded_v1( &f.0.join(&value.0), &value.0, &memory...",
    );
    assert_eq!(w.remaining_read_bytes, 0);
    assert_eq!(memory.used(), 0);
}

fn unique_catalog_corruption_target(
    entries: impl Iterator<Item = fs::DirEntry>,
) -> std::path::PathBuf {
    let mut files = entries
        .filter(|entry| entry.file_type().unwrap().is_file())
        .collect::<Vec<_>>();
    assert_eq!(
        files.len(),
        1,
        "single-object fixture has exactly one catalog member"
    );
    files.pop().unwrap().path()
}
#[test]
fn catalog_corruption_target_ignores_staging_directory_regardless_of_order() {
    let f = Fixture::new();
    let dir = f.0.join("fixture-catalog");
    fs::create_dir_all(dir.join(".physical-staging-v1")).unwrap();
    let catalog = dir.join("0".repeat(64));
    fs::write(&catalog, b"catalog").unwrap();
    let mut entries = fs::read_dir(&dir)
        .unwrap()
        .map(Result::unwrap)
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| !entry.file_type().unwrap().is_dir());
    assert_eq!(
        unique_catalog_corruption_target(entries.into_iter()),
        catalog
    );
}

fn assert_selected_read_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
