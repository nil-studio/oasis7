use super::*;
#[test]
fn native_component_streams_bounded_original_chunks_and_propagates_failure() {
    let bytes = vec![73; MAX_NATIVE_CHUNK_BYTES * 2 + 17];
    let mut stored = std::collections::BTreeMap::new();
    let result = component(
        NativeEnvironmentRole::Executable,
        "test-original",
        &mut &bytes[..],
        &mut |digest, value| {
            stored.insert(digest.to_string(), value.to_vec());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(result.byte_len, bytes.len() as u64);
    assert_eq!(
        result.content_digest,
        blake3::hash(&bytes).to_hex().to_string()
    );
    assert_eq!(
        result
            .chunks
            .iter()
            .map(|chunk| chunk.byte_len)
            .collect::<Vec<_>>(),
        vec![
            MAX_NATIVE_CHUNK_BYTES as u32,
            MAX_NATIVE_CHUNK_BYTES as u32,
            17
        ]
    );
    for chunk in result.chunks {
        assert_eq!(stored[&chunk.digest].len(), chunk.byte_len as usize);
    }
    assert!(
        component(
            NativeEnvironmentRole::Executable,
            "failure",
            &mut &bytes[..],
            &mut |_, _| Err("sink rejected".into())
        )
        .unwrap_err()
        .contains("sink rejected")
    );
}
#[test]
#[cfg(not(target_os = "linux"))]
fn native_environment_never_claims_incomplete_platform_closure() {
    assert!(capture(|_, _| Ok(())).unwrap_err().contains("Unavailable"));
}
#[test]
#[cfg(target_os = "linux")]
fn native_environment_original_loaded_bytes_verify() {
    let descriptor = capture_and_verify_original();
    assert!(
        descriptor
            .components
            .iter()
            .any(|entry| entry.name == "build/Cargo.lock")
    );
    assert!(
        descriptor
            .components
            .iter()
            .any(|entry| entry.role == NativeEnvironmentRole::LoadedLibrary)
    );
}

#[cfg(target_os = "linux")]
fn capture_and_verify_original() -> NativeExecutionEnvironmentV1 {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let root = std::env::temp_dir().join(format!("oasis-native-capture-{}", hex::encode(random)));
    std::fs::create_dir(&root).unwrap();
    // Debug executable bytes can be large. The test preserves the production
    // streaming memory bound instead of retaining the whole binary in a map.
    let result = (|| {
        let descriptor = capture(|digest, bytes| {
            std::fs::write(root.join(digest), bytes).map_err(|error| error.to_string())
        })?;
        descriptor
            .verify(|digest| std::fs::read(root.join(digest)).map_err(|error| error.to_string()))?;
        Ok::<_, String>(descriptor)
    })();
    std::fs::remove_dir_all(root).unwrap();
    result.unwrap()
}
