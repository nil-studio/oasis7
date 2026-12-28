//! Synthetic original-byte fixtures exercise durable/RPC contracts, not platform or S6 acceptance.
use super::*;
use crate::controlled_authority::formal::native_environment::*;
pub(super) fn attach(material: &mut ClosedRecord, descriptor: &NativeExecutionEnvironmentV1) {
    let bytes = descriptor.encode().unwrap();
    let id = descriptor.digest().unwrap();
    material
        .roots
        .insert(ArtifactRole::NativeExecutionEnvironment, id.clone());
    material.objects.push(ArtifactObject {
        content_hash: id,
        bytes,
        references: vec![],
    });
    material
        .objects
        .sort_by(|a, b| a.content_hash.cmp(&b.content_hash));
}
fn native() -> (
    NativeExecutionEnvironmentV1,
    Vec<NativeEnvironmentChunkBytesV1>,
) {
    let bytes = vec![73; 32 * 1024];
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let descriptor = NativeExecutionEnvironmentV1 {
        schema_version: 1,
        target: "fixture-linux".into(),
        os: "linux".into(),
        arch: "fixture".into(),
        components: [
            NativeEnvironmentRole::Executable,
            NativeEnvironmentRole::BuildMetadata,
        ]
        .into_iter()
        .enumerate()
        .map(|(n, role)| NativeEnvironmentComponentV1 {
            role,
            name: format!("original-{n}"),
            byte_len: bytes.len() as u64,
            content_digest: digest.clone(),
            chunks: vec![NativeEnvironmentChunkV1 {
                digest: digest.clone(),
                byte_len: bytes.len() as u32,
            }],
        })
        .collect(),
    };
    (
        descriptor,
        vec![NativeEnvironmentChunkBytesV1 { digest, bytes }],
    )
}
#[test]
fn native_c0_staging_qualification_and_reopen_preserve_external_original_bytes() {
    let (descriptor, chunks) = native();
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let mut coordinator = fixture.coordinator();
    let (primary, replica) = coordinator.endpoints_mut();
    for endpoint in [primary, replica] {
        assert_native_env_endpoint_err(
            endpoint.prepare(fixture.initial.clone()),
            "endpoint.prepare(fixture.initial.clone())",
        );
        endpoint
            .stage_native_environment(&descriptor, &chunks)
            .unwrap();
        assert!(
            endpoint
                .advance_native_environment_verification(&descriptor)
                .unwrap()
                .complete
        );
    }
    let proof = coordinator.submit(fixture.initial.clone()).unwrap();
    assert_eq!(proof.decision.record.schema_version, 5);
    drop(coordinator);
    let mut reopened = fixture.endpoint(EndpointRole::Primary);
    assert_eq!(reopened.head().unwrap().position, 1);
    assert!(matches!(
        reopened
            .query(&fixture.initial.candidate.record.request_digest)
            .unwrap(),
        FormalQueryOutcomeV1::Recorded(_)
    ));
    assert!(reopened.native_environment_jobs.is_empty());
    assert!(
        reopened
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
}
#[test]
fn native_authenticated_rpc_stages_and_verifies_original_chunks() {
    use crate::controlled_authority::formal::transport::{
        FormalEndpointServer, RemoteFormalEndpoint,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::{
        net::{TcpListener, TcpStream},
        time::Duration,
    };
    let (descriptor, chunks) = native();
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let (endpoint, _oracle) = super::protected_tests::native_rpc_endpoint(&fixture);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    let server = std::thread::spawn(move || {
        let mut server = FormalEndpointServer::new(endpoint, Duration::from_secs(15)).unwrap();
        while !done.load(Ordering::Acquire) {
            let result = server.serve_one(&listener);
            if done.load(Ordering::Acquire) {
                break;
            }
            result.unwrap();
        }
    });
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut client = RemoteFormalEndpoint::new(
            address,
            Duration::from_secs(15),
            fixture.authority.clone(),
            EndpointRole::Primary,
            key(4),
            fixture.authority.definition().world.genesis_head().unwrap(),
        )
        .unwrap();
        client
            .stage_native_environment(&descriptor, &chunks)
            .unwrap();
        let progress = client
            .advance_native_environment_verification(&descriptor)
            .unwrap();
        assert!(progress.complete);
        assert_eq!(progress.descriptor_digest, descriptor.digest().unwrap());
        assert_eq!(progress.verified_chunks, 2);
        let id = descriptor.digest().unwrap();
        assert_native_env_endpoint_err(
            client.release_native_environment_verification("bad-digest"),
            "client .release_native_environment_verification(\"bad-digest\")",
        );
        client.release_native_environment_verification(&id).unwrap();
        client.release_native_environment_verification(&id).unwrap();
        let renewed = client
            .advance_native_environment_verification(&descriptor)
            .unwrap();
        assert!(renewed.complete);
        assert_eq!(renewed.descriptor_digest, id);
        client.release_native_environment_verification(&id).unwrap();
    }));
    stop.store(true, Ordering::Release);
    let _wake = TcpStream::connect(address);
    server.join().unwrap();
    outcome.unwrap();
}

#[test]
fn native_incomplete_readback_pin_allows_registered_append_and_blocks_reclamation() {
    let bytes = vec![61; MAX_NATIVE_CHUNK_BYTES];
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let mut complete_bytes = blake3::Hasher::new();
    for _ in 0..9 {
        complete_bytes.update(&bytes);
    }
    let descriptor = NativeExecutionEnvironmentV1 {
        schema_version: 1,
        target: "fixture-linux".into(),
        os: "linux".into(),
        arch: "fixture".into(),
        components: vec![
            NativeEnvironmentComponentV1 {
                role: NativeEnvironmentRole::Executable,
                name: "original-exe".into(),
                byte_len: (9 * MAX_NATIVE_CHUNK_BYTES) as u64,
                content_digest: complete_bytes.finalize().to_hex().to_string(),
                chunks: vec![
                    NativeEnvironmentChunkV1 {
                        digest: digest.clone(),
                        byte_len: MAX_NATIVE_CHUNK_BYTES as u32
                    };
                    9
                ],
            },
            NativeEnvironmentComponentV1 {
                role: NativeEnvironmentRole::BuildMetadata,
                name: "original-build".into(),
                byte_len: bytes.len() as u64,
                content_digest: digest.clone(),
                chunks: vec![NativeEnvironmentChunkV1 {
                    digest: digest.clone(),
                    byte_len: MAX_NATIVE_CHUNK_BYTES as u32,
                }],
            },
        ],
    };
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let mut endpoint = fixture.endpoint(EndpointRole::Primary);
    endpoint
        .stage_native_environment(
            &descriptor,
            &[NativeEnvironmentChunkBytesV1 { digest, bytes }],
        )
        .unwrap();
    assert!(
        !endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    // This is the registered Store path, while the original native readback is live.
    let id = endpoint
        .store
        .put(&("new typed publication during native verification", 7u64))
        .unwrap();
    assert_eq!(endpoint.store.get::<(String, u64)>(&id).unwrap().1, 7);
    let directory = fixture.pdir.join("formal-objects-v1");
    assert_native_env_endpoint_err(
        crate::controlled_authority::formal::physical::pin(&directory, true),
        "crate::controlled_authority::formal::physical::pin(&directory, true)",
    );
    assert_native_env_endpoint_err(
        endpoint.collect_physical_orphans(),
        "endpoint.collect_physical_orphans()",
    );
    assert!(
        endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    drop(
        endpoint
            .take_native_environment(&fixture.initial.material)
            .unwrap(),
    );
    assert!(
        crate::controlled_authority::formal::physical::pin(&directory, true)
            .unwrap()
            .is_some()
    );
}

#[test]
fn releasing_completed_native_verification_is_idempotent_and_prepare_requires_fresh_readback() {
    let (descriptor, chunks) = native();
    let id = descriptor.digest().unwrap();
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let mut endpoint = fixture.endpoint(EndpointRole::Primary);
    endpoint
        .stage_native_environment(&descriptor, &chunks)
        .unwrap();
    assert!(
        endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    let directory = fixture.pdir.join("formal-objects-v1");
    assert_native_env_endpoint_err(
        crate::controlled_authority::formal::physical::pin(&directory, true),
        "crate::controlled_authority::formal::physical::pin(&directory, true)",
    );
    assert_native_env_endpoint_err(
        endpoint.release_native_environment_verification("invalid-descriptor-digest"),
        "endpoint .release_native_environment_verification(\"invalid-descriptor-di",
    );
    assert!(endpoint.native_environment_jobs.contains_key(&id));
    let unrelated = h(240);
    assert_ne!(unrelated, id);
    endpoint
        .release_native_environment_verification(&unrelated)
        .unwrap();
    assert!(
        endpoint.native_environment_jobs.contains_key(&id),
        "another digest must not release this descriptor's job"
    );
    endpoint
        .release_native_environment_verification(&id)
        .unwrap();
    endpoint
        .release_native_environment_verification(&id)
        .unwrap();
    assert!(endpoint.native_environment_jobs.is_empty());
    drop(
        crate::controlled_authority::formal::physical::pin(&directory, true)
            .unwrap()
            .unwrap(),
    );
    let error = endpoint.prepare(fixture.initial.clone()).unwrap_err();
    assert!(
        format!("{error:?}").contains("native environment local durable verification incomplete")
    );
    for chunk in &chunks {
        assert_eq!(
            super::super::super::business_pack::read_object(
                &directory.join(&chunk.digest),
                &chunk.digest
            )
            .unwrap()
            .unwrap(),
            chunk.bytes
        );
    }
    assert!(
        endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    assert!(endpoint.native_environment_jobs.contains_key(&id));
    endpoint.prepare(fixture.initial.clone()).unwrap();
    assert!(
        endpoint.native_environment_jobs.is_empty(),
        "Prepare must consume only the new verification job"
    );
    for chunk in &chunks {
        assert_eq!(
            super::super::super::business_pack::read_object(
                &directory.join(&chunk.digest),
                &chunk.digest
            )
            .unwrap()
            .unwrap(),
            chunk.bytes
        );
    }
}
#[test]
fn already_qualified_native_submit_releases_unused_verification_pins_without_changing_original_proof()
 {
    let (descriptor, chunks) = native();
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let mut coordinator = fixture.coordinator();
    let (primary, replica) = coordinator.endpoints_mut();
    for endpoint in [primary, replica] {
        endpoint
            .stage_native_environment(&descriptor, &chunks)
            .unwrap();
        assert!(
            endpoint
                .advance_native_environment_verification(&descriptor)
                .unwrap()
                .complete
        );
    }
    let original = coordinator.submit(fixture.initial.clone()).unwrap();
    let (primary, replica) = coordinator.endpoints_mut();
    for endpoint in [primary, replica] {
        assert!(
            endpoint
                .advance_native_environment_verification(&descriptor)
                .unwrap()
                .complete
        );
        assert!(!endpoint.native_environment_jobs.is_empty());
        let directory = endpoint.store.path.join("formal-objects-v1");
        assert_native_env_endpoint_err(
            crate::controlled_authority::formal::physical::pin(&directory, true),
            "crate::controlled_authority::formal::physical::pin(&directory, true)",
        );
    }
    let replayed = coordinator.submit(fixture.initial.clone()).unwrap();
    assert_eq!(
        original, replayed,
        "replay must retain the exact original qualified proof"
    );
    let (primary, replica) = coordinator.endpoints_mut();
    for endpoint in [primary, replica] {
        assert!(endpoint.native_environment_jobs.is_empty());
        let directory = endpoint.store.path.join("formal-objects-v1");
        drop(
            crate::controlled_authority::formal::physical::pin(&directory, true)
                .unwrap()
                .unwrap(),
        );
        for chunk in &chunks {
            assert_eq!(
                super::super::super::business_pack::read_object(
                    &directory.join(&chunk.digest),
                    &chunk.digest
                )
                .unwrap()
                .unwrap(),
                chunk.bytes
            );
        }
    }
}

#[test]
fn native_completed_idle_expiry_precedes_scheduler_early_returns_and_requires_fresh_prepare() {
    use std::time::{Duration, Instant};
    let (descriptor, chunks) = native();
    let id = descriptor.digest().unwrap();
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let mut endpoint = fixture.endpoint(EndpointRole::Primary);
    endpoint
        .stage_native_environment(&descriptor, &chunks)
        .unwrap();
    assert!(
        endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    let now = Instant::now();
    let directory = fixture.pdir.join("formal-objects-v1");
    assert_eq!(endpoint.reap_idle_native_environment_verifications(now), 0);
    assert_native_env_endpoint_err(
        crate::controlled_authority::formal::physical::pin(&directory, true),
        "crate::controlled_authority::formal::physical::pin(&directory, true)",
    );
    // Completed proof renewals are active calls too, while the other endpoint
    // can still be progressing through its independently registered bytes.
    endpoint
        .native_environment_jobs
        .get_mut(&id)
        .unwrap()
        .last_activity = now - Duration::from_secs(299);
    let before_renewal = Instant::now();
    assert!(
        endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    assert!(endpoint.native_environment_jobs[&id].last_activity >= before_renewal);
    endpoint.maintenance_tick(now).unwrap();
    // Make only this job old; less than 1s passes in the scheduler clock, so
    // the next page throttle must not prevent O(2) idle-cache reclamation.
    endpoint
        .native_environment_jobs
        .get_mut(&id)
        .unwrap()
        .last_activity = now - Duration::from_secs(300);
    endpoint
        .maintenance_tick(now + Duration::from_nanos(1))
        .unwrap();
    assert!(endpoint.native_environment_jobs.is_empty());
    drop(
        crate::controlled_authority::formal::physical::pin(&directory, true)
            .unwrap()
            .unwrap(),
    );
    let error = endpoint.prepare(fixture.initial.clone()).unwrap_err();
    assert!(
        format!("{error:?}").contains("native environment local durable verification incomplete")
    );
    for chunk in &chunks {
        assert_eq!(
            super::super::super::business_pack::read_object(
                &directory.join(&chunk.digest),
                &chunk.digest
            )
            .unwrap()
            .unwrap(),
            chunk.bytes
        );
    }
    assert!(
        endpoint
            .advance_native_environment_verification(&descriptor)
            .unwrap()
            .complete
    );
    endpoint.prepare(fixture.initial.clone()).unwrap();
}
#[test]
fn native_incomplete_idle_expiry_discards_progress_but_active_advance_renews_its_pin() {
    use std::time::{Duration, Instant};
    let (mut descriptor, mut chunks) = native();
    let bytes = vec![61; MAX_NATIVE_CHUNK_BYTES];
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let mut original = blake3::Hasher::new();
    for _ in 0..17 {
        original.update(&bytes);
    }
    descriptor.components[0].byte_len = 17 * bytes.len() as u64;
    descriptor.components[0].content_digest = original.finalize().to_hex().to_string();
    descriptor.components[0].chunks = vec![
        NativeEnvironmentChunkV1 {
            digest: digest.clone(),
            byte_len: bytes.len() as u32
        };
        17
    ];
    chunks.push(NativeEnvironmentChunkBytesV1 { digest, bytes });
    let id = descriptor.digest().unwrap();
    let fixture = Fixture::new_with_native(Some(&descriptor));
    let mut endpoint = fixture.endpoint(EndpointRole::Primary);
    endpoint
        .stage_native_environment(&descriptor, &chunks)
        .unwrap();
    let first = endpoint
        .advance_native_environment_verification(&descriptor)
        .unwrap();
    assert!(!first.complete);
    let now = Instant::now();
    endpoint
        .native_environment_jobs
        .get_mut(&id)
        .unwrap()
        .last_activity = now - Duration::from_secs(299);
    let before_advance = Instant::now();
    let active = endpoint
        .advance_native_environment_verification(&descriptor)
        .unwrap();
    assert!(!active.complete);
    assert!(active.verified_chunks > first.verified_chunks);
    let renewed = endpoint.native_environment_jobs[&id].last_activity;
    assert!(renewed >= before_advance);
    assert_eq!(
        endpoint.reap_idle_native_environment_verifications(renewed + Duration::from_secs(299)),
        0
    );
    let directory = fixture.pdir.join("formal-objects-v1");
    assert_native_env_endpoint_err(
        crate::controlled_authority::formal::physical::pin(&directory, true),
        "crate::controlled_authority::formal::physical::pin(&directory, true)",
    );
    assert_eq!(
        endpoint.reap_idle_native_environment_verifications(renewed + Duration::from_secs(300)),
        1
    );
    assert!(endpoint.native_environment_jobs.is_empty());
    drop(
        crate::controlled_authority::formal::physical::pin(&directory, true)
            .unwrap()
            .unwrap(),
    );
    assert_native_env_endpoint_err(
        endpoint.prepare(fixture.initial.clone()),
        "endpoint.prepare(fixture.initial.clone())",
    );
    let restarted = endpoint
        .advance_native_environment_verification(&descriptor)
        .unwrap();
    assert!(!restarted.complete);
    assert_eq!(
        restarted.verified_chunks, first.verified_chunks,
        "expiry must discard the old partial hasher/progress rather than reuse it"
    );
    for chunk in &chunks {
        assert_eq!(
            super::super::super::business_pack::read_object(
                &directory.join(&chunk.digest),
                &chunk.digest
            )
            .unwrap()
            .unwrap(),
            chunk.bytes
        );
    }
}

fn assert_native_env_endpoint_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected native environment endpoint rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
