use super::*;
use std::sync::Mutex;

fn request_local_record_from_handler(
    template: &PeerRecord,
    keypair: &Keypair,
    local_publisher: &Arc<Mutex<super::super::LocalPeerRecordPublisher>>,
) -> Result<Vec<u8>, crate::error::WorldError> {
    let listening_addrs = Arc::new(Mutex::new(Vec::new()));
    let reachability = Arc::new(Mutex::new(
        super::super::super::super::reachability::Libp2pReachabilitySnapshot::default(),
    ));
    let cache = super::super::super::super::peer_record_cache::PeerRecordCache::default();
    super::super::super::super::discovery::handle_request_response_request_with_publisher(
        &oasis7_proto::distributed_net::NetworkRequest {
            protocol: "/aw/rr/1.0.0/get_local_peer_record".into(),
            payload: Vec::new(),
        },
        &std::collections::HashMap::new(),
        Some(template),
        keypair,
        &listening_addrs,
        &reachability,
        false,
        &cache,
        local_publisher,
    )
}

#[test]
fn remote_local_record_request_without_a_persisted_publication_is_unavailable() {
    let (directory, keypair, template) = initialized_fixture();
    let publisher =
        super::super::LocalPeerRecordPublisher::open(Some(&directory.0), &keypair, Some(&template))
            .expect("open initialized publisher");
    let local_publisher = Arc::new(Mutex::new(publisher));
    let state_path = directory.0.join(super::super::STATE_FILE_NAME);
    let before = std::fs::read(&state_path).expect("read initial state");

    assert_protocol_err(
        request_local_record_from_handler(&template, &keypair, &local_publisher),
        "local peer record unavailable until a fresh local publication",
    );
    assert_eq!(
        std::fs::read(state_path).expect("read state after query"),
        before
    );
}

#[test]
fn remote_local_record_request_does_not_replace_an_expired_publication() {
    let directory = TestDirectory::new();
    let keypair = Keypair::generate_ed25519();
    let mut template = sample_record(&keypair, 0);
    template.ttl_ms = 1_000;
    directory.initialize(&keypair, &template);
    let mut publisher =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
    let mut initial = template.clone();
    initial.published_at_ms = crate::util::unix_now_ms_i64();
    let signed = publisher
        .publish_materialized(&initial)
        .expect("publish record before expiry");
    assert_eq!(signed.publication.expect("V2 metadata").sequence, 1);
    let local_publisher = Arc::new(Mutex::new(super::super::LocalPeerRecordPublisher::Durable(
        Box::new(publisher),
    )));
    let state_path = directory.0.join(super::super::STATE_FILE_NAME);
    let before = std::fs::read(&state_path).expect("read signed state");
    std::thread::sleep(std::time::Duration::from_millis(1_100));

    assert_protocol_err(
        request_local_record_from_handler(&template, &keypair, &local_publisher),
        "record expired",
    );
    assert_eq!(
        std::fs::read(state_path).expect("read state after query"),
        before
    );
}

#[test]
fn remote_local_record_request_rejects_persisted_addresses_that_are_no_longer_current() {
    let (directory, keypair, template) = initialized_fixture();
    let mut publisher =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
    let mut previously_published = template.clone();
    previously_published.direct_addrs = vec!["/ip4/8.8.8.8/tcp/4001".into()];
    previously_published.published_at_ms = crate::util::unix_now_ms_i64();
    publisher
        .publish_materialized(&previously_published)
        .expect("persist previous address declaration");
    let local_publisher = Arc::new(Mutex::new(super::super::LocalPeerRecordPublisher::Durable(
        Box::new(publisher),
    )));
    let state_path = directory.0.join(super::super::STATE_FILE_NAME);
    let before = std::fs::read(&state_path).expect("read persisted declaration");

    assert_protocol_err(
        request_local_record_from_handler(&template, &keypair, &local_publisher),
        "local peer record unavailable until a fresh local publication",
    );
    assert_eq!(
        std::fs::read(state_path).expect("state after address mismatch"),
        before,
        "address mismatch must not mutate publisher state"
    );
}

#[test]
fn durable_publication_sequence_increments_after_restart_or_unfinished_reservation() {
    for reserve_only in [false, true] {
        let (directory, keypair, template) = initialized_fixture();
        {
            let mut publisher =
                DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
            if reserve_only {
                publisher
                    .reserve_materialized_record(&sample_record(&keypair, 100))
                    .expect("persist reservation");
            } else {
                let first = publisher
                    .publish_materialized(&sample_record(&keypair, 100))
                    .expect("first publication");
                assert_eq!(first.publication.expect("V2 metadata").sequence, 1);
            }
        }
        let mut publisher =
            DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("reopen");
        let next = publisher
            .publish_materialized(&sample_record(&keypair, 101))
            .expect("publication after reopen");
        assert_eq!(next.publication.expect("V2 metadata").sequence, 2);
    }
}

#[test]
fn ordinary_open_requires_explicit_initialization_and_initializer_is_one_shot() {
    let (directory, keypair, template) = blank_fixture();
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "open publication lock failed",
    );
    assert_eq!(
        std::fs::read_dir(&directory.0)
            .expect("list untouched directory")
            .count(),
        0,
        "ordinary open must not create a lock, marker, or zero-sequence state"
    );

    directory.initialize(&keypair, &template);
    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "peer publication initialization refuses existing material",
    );
}

#[test]
fn loss_of_the_entire_publication_directory_must_not_reset_sequence() {
    let (directory, keypair, template) = initialized_fixture();
    {
        let mut publisher =
            DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
        let first = publisher
            .publish_materialized(&sample_record(&keypair, 100))
            .expect("publish before simulated data loss");
        assert_eq!(first.publication.expect("V2 metadata").sequence, 1);
    }

    std::fs::remove_dir_all(&directory.0).expect("simulate loss of all local publication state");
    let error = match DurablePeerRecordPublisher::open(&directory.0, &keypair, &template) {
        Ok(_) => panic!("ordinary open must not recreate publisher identity at sequence zero"),
        Err(error) => error,
    };
    assert!(
        format!("{error:?}").contains("restore the original publication state"),
        "missing-state error should direct operators to restore the original publisher"
    );
    assert!(
        !directory.0.exists(),
        "ordinary open must leave a lost publication directory absent"
    );
}

#[test]
fn durable_publication_reservation_survives_crash_before_signing() {
    let (directory, keypair, template) = initialized_fixture();
    let materialized = sample_record(&keypair, 100);
    {
        let mut publisher =
            DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
        assert_eq!(
            publisher
                .reserve_materialized_record(&materialized)
                .expect("persist reservation"),
            1
        );
    }

    let mut publisher =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("reopen");
    let recovered = publisher
        .publish_materialized(&materialized)
        .expect("sign exact reserved record after restart");
    assert_eq!(recovered.record, materialized);
    assert_eq!(recovered.publication.expect("V2 metadata").sequence, 1);
}

#[test]
fn durable_signed_result_survives_crash_before_network_send() {
    let (directory, keypair, template) = initialized_fixture();
    let materialized = sample_record(&keypair, 100);
    let original = {
        let mut publisher =
            DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
        publisher
            .publish_materialized(&materialized)
            .expect("persist signed result")
    };

    let mut publisher =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("reopen");
    let recovered = publisher
        .publish_materialized(&materialized)
        .expect("reuse persisted signed result");
    assert_eq!(
        crate::util::to_canonical_cbor(&recovered).expect("recovered bytes"),
        crate::util::to_canonical_cbor(&original).expect("original bytes")
    );

    let next = publisher
        .publish_materialized(&sample_record(&keypair, 101))
        .expect("new publication supersedes uncertain old send");
    assert_eq!(next.publication.expect("V2 metadata").sequence, 2);
}

#[test]
fn durable_publication_lock_refuses_a_second_owner_and_releases_on_drop() {
    let (directory, keypair, template) = initialized_fixture();
    let first =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("first owner");
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "publication directory is already in use",
    );
    drop(first);
    DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
        .expect("reopen after releasing lock");
}

#[test]
fn durable_publication_rejects_identity_scope_changes_and_missing_state() {
    let (directory, keypair, template) = initialized_fixture();
    {
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
            .expect("initialize publisher");
    }

    let mut changed_template = template.clone();
    changed_template.world_id = "different-world".to_string();
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &changed_template),
        "durable publication state schema or identity binding mismatch",
    );

    let mut changed_network = template.clone();
    changed_network.network_id = "different-network".to_string();
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &changed_network),
        "durable publication state schema or identity binding mismatch",
    );

    let other_keypair = Keypair::generate_ed25519();
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &other_keypair, &template),
        "durable peer template identity does not match configured keypair",
    );

    std::fs::remove_file(directory.0.join(super::super::STATE_FILE_NAME)).expect("remove state");
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "initialized publication state is missing; refusing sequence reset",
    );

    let marker_directory = TestDirectory::new();
    marker_directory.initialize(&keypair, &template);
    std::fs::write(marker_directory.0.join(super::super::LOCK_FILE_NAME), b"")
        .expect("remove initialized marker");
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&marker_directory.0, &keypair, &template),
        "publication lock marker is missing or corrupt",
    );
}

#[test]
fn expired_pending_record_is_not_replayed_but_fresh_intent_gets_a_new_sequence() {
    let directory = TestDirectory::new();
    let keypair = Keypair::generate_ed25519();
    let mut template = sample_record(&keypair, 0);
    template.ttl_ms = 1_000;
    directory.initialize(&keypair, &template);
    let expiring = template.clone();
    let original = {
        let mut publisher =
            DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("open");
        publisher
            .publish_materialized(&expiring)
            .expect("persist expiring signed result")
    };
    assert_eq!(original.publication.expect("V2 metadata").sequence, 1);

    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let mut publisher =
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template).expect("reopen");
    assert_protocol_err(publisher.publish_materialized(&expiring), "record expired");
    let mut fresh_record = template;
    fresh_record.published_at_ms = crate::util::unix_now_ms_i64();
    let fresh = publisher
        .publish_materialized(&fresh_record)
        .expect("fresh intent supersedes expired pending state");
    assert_eq!(fresh.publication.expect("V2 metadata").sequence, 2);
}

#[test]
fn durable_publisher_allows_template_updates_within_fixed_identity_scope() {
    let directory = TestDirectory::new();
    let keypair = Keypair::generate_ed25519();
    let original_template = sample_record(&keypair, 0);
    directory.initialize(&keypair, &original_template);
    let first = {
        let mut publisher =
            DurablePeerRecordPublisher::open(&directory.0, &keypair, &original_template)
                .expect("open original template");
        publisher
            .publish_materialized(&sample_record(&keypair, 10))
            .expect("publish with original template")
    };
    assert_eq!(first.publication.expect("V2 metadata").sequence, 1);

    let mut updated_template = original_template;
    updated_template.ttl_ms = 120_000;
    let mut updated_record = updated_template.clone();
    updated_record.published_at_ms = crate::util::unix_now_ms_i64().saturating_add(20);
    let mut publisher = DurablePeerRecordPublisher::open(&directory.0, &keypair, &updated_template)
        .expect("same identity scope may adopt an updated template");
    let updated = publisher
        .publish_materialized(&updated_record)
        .expect("updated template receives a new publication sequence");
    assert_eq!(updated.record.ttl_ms, 120_000);
    assert_eq!(updated.publication.expect("V2 metadata").sequence, 2);
}

#[test]
fn durable_publication_rejects_corrupt_state_and_sequence_overflow() {
    let (directory, keypair, template) = initialized_fixture();
    {
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
            .expect("initialize publisher");
    }
    std::fs::write(directory.0.join(super::super::STATE_FILE_NAME), b"not cbor")
        .expect("corrupt state");
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "publication state decode failed",
    );

    let overflow_directory = TestDirectory::new();
    overflow_directory.initialize(&keypair, &template);
    {
        let mut publisher =
            DurablePeerRecordPublisher::open(&overflow_directory.0, &keypair, &template)
                .expect("initialize overflow fixture");
        publisher
            .publish_materialized(&sample_record(&keypair, 100))
            .expect("initial publication");
    }
    let state_path = overflow_directory.0.join(super::super::STATE_FILE_NAME);
    let bytes = std::fs::read(&state_path).expect("read state");
    let mut state: super::super::PublisherStateV2 =
        serde_cbor::from_slice(&bytes).expect("decode state");
    let pending = state.pending.as_mut().expect("pending signed record");
    let materialized: PeerRecord =
        serde_cbor::from_slice(&pending.materialized_record_cbor).expect("decode record");
    let signed = super::super::super::super::peer_record::sign_peer_record_v2(
        &materialized,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: u64::MAX,
            state: PeerRecordPublicationStateV2::Live,
        },
        &keypair,
    )
    .expect("sign maximum sequence fixture");
    pending.sequence = u64::MAX;
    pending.signed_record_cbor =
        Some(crate::util::to_canonical_cbor(&signed).expect("encode signed fixture"));
    state.last_sequence = u64::MAX;
    std::fs::write(
        state_path,
        crate::util::to_canonical_cbor(&state).expect("encode overflow state"),
    )
    .expect("persist overflow state");

    let mut publisher =
        DurablePeerRecordPublisher::open(&overflow_directory.0, &keypair, &template)
            .expect("load valid maximum sequence");
    assert_protocol_err(
        publisher.publish_materialized(&sample_record(&keypair, 101)),
        "peer record publication sequence exhausted",
    );
}

#[cfg(unix)]
#[test]
fn durable_publication_rejects_symlinked_state_and_public_directory_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let (directory, keypair, template) = initialized_fixture();
    {
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template)
            .expect("initialize publisher");
    }
    let state = directory.0.join(super::super::STATE_FILE_NAME);
    let target = directory.0.join("elsewhere");
    std::fs::rename(&state, &target).expect("move state");
    symlink(&target, &state).expect("symlink state");
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "publication path must not be a symlink",
    );

    std::fs::remove_file(&state).expect("remove symlink");
    std::fs::rename(&target, &state).expect("restore state");
    std::fs::set_permissions(&directory.0, std::fs::Permissions::from_mode(0o755))
        .expect("make directory public");
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "permissions must not grant group or other access",
    );
}

#[cfg(not(unix))]
#[test]
fn durable_publication_v2_fails_closed_on_unsupported_platforms() {
    let (directory, keypair, template) = blank_fixture();
    assert_protocol_err(
        DurablePeerRecordPublisher::initialize(&directory.0, &keypair, &template),
        "durable peer publication V2 is unsupported on this platform",
    );
    assert_protocol_err(
        DurablePeerRecordPublisher::open(&directory.0, &keypair, &template),
        "durable peer publication V2 is unsupported on this platform",
    );
}
