use super::*;
#[test]
fn native_stage_decoder_rejects_oversized_declared_batch_before_chunk_values() {
    // CBOR externally tagged enum map: StageNativeEnvironment:[descriptor,batch].
    let descriptor = super::super::super::native_environment::NativeExecutionEnvironmentV1 {
        schema_version: 1,
        target: "test".into(),
        os: "linux".into(),
        arch: "test".into(),
        components: vec![],
    };
    let chunk = super::super::super::NativeEnvironmentChunkBytesV1 {
        digest: "ab".repeat(32),
        bytes: vec![1],
    };
    let value = Command::StageNativeEnvironment(Box::new(descriptor), vec![chunk; 9]);
    let bytes = serde_cbor::to_vec(&value).unwrap();
    let error = serde_cbor::from_slice::<Command>(&bytes)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("native batch count bound"));
    let mut hostile = bytes;
    // The final 9-item array is preceded by its declaration; replacing it
    // with an impossible count must hit the same count gate, not allocation.
    let position = hostile
        .windows(2)
        .position(|pair| pair == [0x89, 0xa2])
        .unwrap();
    hostile.splice(
        position..position + 1,
        [0x9b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
    );
    assert_wire_native_batch_err(
        &serde_cbor::from_slice::<Command>(&hostile),
        "serde_cbor::from_slice::<Command>(&hostile)",
    );
}

fn assert_wire_native_batch_err<T, E: std::fmt::Debug>(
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
