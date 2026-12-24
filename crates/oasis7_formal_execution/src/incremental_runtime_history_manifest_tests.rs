use super::*;

// Frozen from the WorldState writer on decfb4a6, using its four real history
// indexes with 2/3/4/5 original rows and a nonzero start in every lane.
const GEN: &[u8; 492] = FROZEN_GEN_RUNTIME_HISTORY_V1;
const ZERO: &[u8; 492] = include_bytes!("../tests/fixtures/runtime_history/some-zero.bin");

#[test]
fn runtime_history_wire_preserves_frozen_source_bytes_and_content_ids() {
    for (bytes, parent, id) in [
        (
            GEN,
            None,
            "ffc0e98cb457c19c444bb7077776e4ed0dc114fe234f79dba454e55615f37cfe",
        ),
        (
            ZERO,
            Some([0; 32]),
            "4fe2995b15af2471692df5bed1804e87138f82c0338219994c4166f1718783f6",
        ),
    ] {
        assert_eq!(blake3::hash(bytes).to_hex().as_str(), id);
        let manifest = RuntimeHistoryManifestV1::from_canonical_bytes(bytes).unwrap();
        assert_eq!(manifest.canonical_bytes().unwrap(), *bytes);
        assert_eq!(manifest.previous_view, parent);
        assert_eq!(manifest.roots, [7; 32]);
        for lane in RuntimeHistoryLaneV1::ALL {
            let window = &manifest.lanes[lane.index()];
            assert_eq!(window.total, 2 + lane.index() as u64);
            assert_eq!((window.start, window.count), (1, window.total - 1));
        }
    }
    for original in [&GEN[..GEN.len() - 1], &[GEN.as_slice(), &[0]].concat()] {
        assert_history_manifest_err(
            &RuntimeHistoryManifestV1::from_canonical_bytes(original),
            "RuntimeHistoryManifestV1::from_canonical_bytes(original)",
        );
    }
    // The legacy golden fixes the four lane/state roots and trailing counters.
    // Exercise each semantic bound against genuine writer output.
    let mut wrong_archive = *GEN;
    wrong_archive[GEN.len() - 8..].copy_from_slice(&u64::MAX.to_be_bytes());
    assert_history_manifest_err(
        &RuntimeHistoryManifestV1::from_canonical_bytes(&wrong_archive),
        "RuntimeHistoryManifestV1::from_canonical_bytes(&wrong_archive)",
    );
    let mut wrong_snapshot = *GEN;
    wrong_snapshot[GEN.len() - 16..GEN.len() - 8].fill(0);
    assert_history_manifest_err(
        &RuntimeHistoryManifestV1::from_canonical_bytes(&wrong_snapshot),
        "RuntimeHistoryManifestV1::from_canonical_bytes(&wrong_snapshot)",
    );
    let mut forged = *GEN;
    forged[RUNTIME_HISTORY_MAGIC_V1.len() + 33] = 1;
    assert_history_manifest_err(
        &RuntimeHistoryManifestV1::from_canonical_bytes(&forged),
        "RuntimeHistoryManifestV1::from_canonical_bytes(&forged)",
    );
}

fn assert_history_manifest_err<T, E: std::fmt::Debug>(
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
