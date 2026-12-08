//! Compatibility exports for the single Runtime History capsule codec.
//! Decoding grants no qualification.
pub use oasis7_formal_protocol::incremental_runtime_history_manifest::{
    RUNTIME_HISTORY_MAGIC_V1, RUNTIME_HISTORY_MANIFEST_BYTES_V1, RuntimeHistoryLaneV1,
    RuntimeHistoryManifestV1, RuntimeHistoryWindowV1,
};

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_runtime_history_manifest as protocol;

    #[test]
    fn runtime_history_world_state_reexports_the_wire_codec_and_frozen_writer() {
        let original = oasis7_formal_fixture_support::FROZEN_GEN_RUNTIME_HISTORY_V1;
        let mut manifest: RuntimeHistoryManifestV1 =
            protocol::RuntimeHistoryManifestV1::from_canonical_bytes(original).unwrap();
        assert_eq!(manifest.canonical_bytes().unwrap(), *original);
        assert_eq!(
            blake3::hash(original).to_hex().as_str(),
            "ffc0e98cb457c19c444bb7077776e4ed0dc114fe234f79dba454e55615f37cfe"
        );
        let lane: protocol::RuntimeHistoryLaneV1 = RuntimeHistoryLaneV1::Journal;
        let window: &protocol::RuntimeHistoryWindowV1 = &manifest.lanes[lane.index()];
        assert_eq!((window.total, window.start, window.count), (3, 1, 2));
        manifest.previous_view = Some([0; 32]);
        let bytes = manifest.canonical_bytes().unwrap();
        assert_eq!(
            blake3::hash(&bytes).to_hex().as_str(),
            "4fe2995b15af2471692df5bed1804e87138f82c0338219994c4166f1718783f6"
        );
        assert_eq!(
            protocol::RuntimeHistoryManifestV1::from_canonical_bytes(&bytes).unwrap(),
            manifest
        );
    }
}
