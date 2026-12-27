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
    let metadata = descriptor
        .components
        .iter()
        .find(|entry| entry.name == "build/metadata")
        .unwrap();
    assert_eq!(metadata.role, NativeEnvironmentRole::BuildMetadata);
    assert_eq!(
        metadata.content_digest,
        blake3::hash(BUILD_METADATA).to_hex().to_string()
    );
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

const BUILD_METADATA: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/native-build-metadata.txt"));

#[test]
fn native_build_inputs_are_versioned_sorted_and_bound_to_the_target() {
    fn field(data: &str) -> (&str, &str) {
        let (length, body) = data.split_once(':').unwrap();
        body.split_at(length.parse().unwrap())
    }

    let mut remaining = std::str::from_utf8(BUILD_METADATA)
        .unwrap()
        .strip_prefix("oasis7.native-build.v2\n")
        .unwrap();
    let mut fields = std::collections::BTreeMap::new();
    let mut previous = "";
    while !remaining.is_empty() {
        let (key, rest) = field(remaining);
        let (value, rest) = field(rest);
        assert!(key > previous, "duplicate or unsorted input");
        previous = key;
        fields.insert(key, value);
        remaining = rest.strip_prefix('\n').unwrap();
    }
    assert_eq!(fields["TARGET"], env!("NATIVE_BUILD_TARGET"));
    assert_eq!(
        fields["CARGO_CFG_TARGET_OS"],
        env!("NATIVE_BUILD_CARGO_CFG_TARGET_OS")
    );
    assert_eq!(
        fields["CARGO_CFG_TARGET_ARCH"],
        env!("NATIVE_BUILD_CARGO_CFG_TARGET_ARCH")
    );
    assert!(fields.contains_key("CARGO_ENCODED_RUSTFLAGS"));
    match fields["BUILDER"] {
        "cargo" => assert!(!fields.contains_key("OASIS7_BAZEL_TARGET_FLAGS")),
        "bazel" => {
            let _: Vec<String> = serde_json::from_str(fields["OASIS7_BAZEL_TARGET_FLAGS"]).unwrap();
            assert!(fields["CARGO_ENCODED_RUSTFLAGS"].starts_with("--sysroot=${execroot}/"));
        }
        _ => panic!("unknown native build adapter"),
    }
}

#[test]
fn native_descriptor_preserves_legacy_and_versioned_build_bytes_without_substitution() {
    let legacy = b"PROFILE=release\nTARGET=x86_64-unknown-linux-gnu\n";
    for (mut original, replacement) in [
        (legacy.as_slice(), BUILD_METADATA),
        (BUILD_METADATA, legacy.as_slice()),
    ] {
        let mut chunks = std::collections::BTreeMap::new();
        let mut save = |digest: &str, bytes: &[u8]| {
            chunks.insert(digest.to_string(), bytes.to_vec());
            Ok(())
        };
        let executable = component(
            NativeEnvironmentRole::Executable,
            "loaded-executable",
            &mut b"image".as_slice(),
            &mut save,
        )
        .unwrap();
        let metadata = component(
            NativeEnvironmentRole::BuildMetadata,
            "build/metadata",
            &mut original,
            &mut save,
        )
        .unwrap();
        let digest = metadata.chunks[0].digest.clone();
        let descriptor = NativeExecutionEnvironmentV1 {
            schema_version: 1,
            target: "x86_64-unknown-linux-gnu".into(),
            arch: "x86_64".into(),
            os: "linux".into(),
            components: vec![executable, metadata],
        };
        let recovered =
            NativeExecutionEnvironmentV1::decode(&descriptor.encode().unwrap()).unwrap();
        assert_eq!(recovered.digest().unwrap(), descriptor.digest().unwrap());
        recovered.verify(|key| Ok(chunks[key].clone())).unwrap();
        chunks.insert(digest, replacement.to_vec());
        assert_eq!(
            recovered.verify(|key| Ok(chunks[key].clone())).unwrap_err(),
            "native chunk bytes/hash"
        );
    }
}
