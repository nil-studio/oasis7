use super::*;

#[test]
fn pre_upgrade_floor_with_none_max_expiry_survives_conflict_with_earlier_expiry() {
    let fixture = fixture();
    let remote_key = Keypair::generate_ed25519();
    let peer_id = remote_key.public().to_peer_id().to_string();

    // Primary record has a long expiry (10_000_000 + 3_600_000 = 13_600_000)
    let mut rec_primary = record_body(&remote_key, "peer-primary");
    rec_primary.published_at_ms = 10_000_000;
    rec_primary.ttl_ms = 3_600_000;
    let signed_primary = super::super::super::peer_record::sign_peer_record_v2(
        &rec_primary,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 5,
            state: PeerRecordPublicationStateV2::Live,
        },
        &remote_key,
    )
    .unwrap();
    let publication = signed_primary.publication.as_ref().unwrap();
    let identity = record_identity(&signed_primary, publication).unwrap();

    // Create a pre-upgrade floor with max_expiry_ms: None
    let mut floors = BTreeMap::new();
    floors.insert(
        peer_id.clone(),
        PeerFloorV2 {
            sequence: 5,
            signing_payload_digest_hex: encode_digest(&identity),
            primary_signed_record_cbor: canonical_record_bytes(&signed_primary).unwrap(),
            conflict_signed_record_cbor: None,
            isolated: false,
            max_expiry_ms: None,
            admitted_at_ms: None,
        },
    );
    let ledger = ReceiverLedgerV2 {
        schema_version: RECEIVER_SCHEMA_VERSION,
        binding: receiver_binding(&fixture.template, &fixture.local_key).unwrap(),
        mode: fixture.config.mode,
        floors,
        pruned_trusted_time_watermark_ms: None,
        trusted_time_floor_ms: None,
        pre_migration_v1_expiries: BTreeMap::new(),
    };
    write_state(&fixture, &state_bytes(&ledger));

    let receiver = open(&fixture);
    assert_eq!(receiver.floor_count().unwrap(), 1);

    // Now present a conflicting record with same sequence (5) but earlier publication and short TTL
    // (published_at_ms = 8_000_000, ttl = 60_000, expiry = 8_060_000 < 13_600_000)
    let mut rec_conflict = record_body(&remote_key, "peer-conflict");
    rec_conflict.published_at_ms = 8_000_000;
    rec_conflict.ttl_ms = 60_000;
    let signed_conflict = super::super::super::peer_record::sign_peer_record_v2(
        &rec_conflict,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 5,
            state: PeerRecordPublicationStateV2::Live,
        },
        &remote_key,
    )
    .unwrap();

    assert_eq!(
        receiver.admit_serialized(&signed_conflict).unwrap(),
        ReceiverAdmission::Conflict
    );
    drop(receiver);

    // Reopening receiver from disk MUST succeed and not fail validation
    let reopened = open(&fixture);
    assert_eq!(reopened.floor_count().unwrap(), 1);
    let floor = reopened
        .durable_lock()
        .unwrap()
        .unwrap()
        .ledger
        .floors
        .get(&peer_id)
        .cloned()
        .unwrap();
    assert!(floor.isolated);
    assert_eq!(floor.max_expiry_ms, Some(13_600_000));
}

#[test]
fn pre_migration_v1_record_expiry_bounds_subsequent_v2_floor_reclamation_and_prevents_v1_resurrection()
 {
    let fixture = fixture();
    let receiver = open(&fixture);
    let key = Keypair::generate_ed25519();
    let peer_id = PeerId::from(key.public()).to_string();

    // 1. Admit a V1 live record published at T with 3,600,000 ms TTL
    let base_t = 5_000_000;
    let ttl_ms = 3_600_000;
    let mut v1_rec = record_body(&key, "peer-v1-migration");
    v1_rec.published_at_ms = base_t;
    v1_rec.ttl_ms = ttl_ms;
    let signed_v1 = super::super::super::peer_record::sign_peer_record(&v1_rec, &key).unwrap();

    assert_eq!(
        receiver.admit_serialized(&signed_v1).unwrap(),
        ReceiverAdmission::LegacyV1
    );

    // 2. Admit a V2 tombstone published at T - 3,599,000 with 3,600,000 ms TTL (expiry = T + 1,000 ms)
    let mut tombstone_rec = record_body(&key, "peer-v1-migration");
    tombstone_rec.direct_addrs.clear();
    tombstone_rec.published_at_ms = base_t - 3_599_000;
    tombstone_rec.ttl_ms = ttl_ms;
    let signed_tombstone = super::super::super::peer_record::sign_peer_record_v2(
        &tombstone_rec,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Tombstone,
        },
        &key,
    )
    .unwrap();

    assert_eq!(
        receiver.admit_serialized(&signed_tombstone).unwrap(),
        ReceiverAdmission::Accepted
    );
    assert_eq!(receiver.floor_count().unwrap(), 1);

    // Verify floor max_expiry_ms incorporated the pre-migration V1 expiry (base_t + ttl_ms = 8_600_000)
    let floor = receiver
        .durable_lock()
        .unwrap()
        .unwrap()
        .ledger
        .floors
        .get(&peer_id)
        .cloned()
        .unwrap();
    assert_eq!(floor.max_expiry_ms, Some(base_t + ttl_ms));

    // 3. Pruning at T + 31,000 ms MUST NOT delete the floor because V1 expiry has not passed
    let pruned = receiver
        .prune_floors(base_t + 31_000, &BTreeSet::new())
        .unwrap();
    assert_eq!(pruned, 0);
    assert!(receiver.contains_floor(&peer_id).unwrap());

    // 4. Replaying the V1 record while floor is retained is rejected due to migration
    let replay_err = receiver.admit_serialized(&signed_v1).unwrap_err();
    assert!(
        format!("{replay_err:?}").contains("legacy peer record rejected after V2 floor migration"),
        "expected migration rejection, got {replay_err:?}"
    );

    // 5. Reopen receiver to ensure max_expiry_ms persisted across restart
    drop(receiver);
    let reopened = open(&fixture);
    assert!(reopened.contains_floor(&peer_id).unwrap());
    let reopened_floor = reopened
        .durable_lock()
        .unwrap()
        .unwrap()
        .ledger
        .floors
        .get(&peer_id)
        .cloned()
        .unwrap();
    assert_eq!(reopened_floor.max_expiry_ms, Some(base_t + ttl_ms));

    // Prune attempt at T + 31,000 ms on reopened receiver still retains floor
    assert_eq!(
        reopened
            .prune_floors(base_t + 31_000, &BTreeSet::new())
            .unwrap(),
        0
    );

    // 6. When trusted time advances past V1 record max possible expiry:
    let final_trusted_time = base_t + ttl_ms + 30_000 + 1000;
    let pruned = reopened
        .prune_floors(final_trusted_time, &BTreeSet::new())
        .unwrap();
    assert_eq!(pruned, 1);
    assert!(!reopened.contains_floor(&peer_id).unwrap());

    // 7. Replaying the V1 record after floor pruning is rejected by pruning watermark
    let replay_watermark_err = reopened.admit_serialized(&signed_v1).unwrap_err();
    assert!(
        format!("{replay_watermark_err:?}")
            .contains("legacy peer record expired before receiver pruning watermark"),
        "expected watermark rejection, got {replay_watermark_err:?}"
    );
}

#[test]
fn combined_v1_and_v2_capacity_limits_admission_and_allows_v1_migration_at_capacity() {
    let fixture = fixture();
    let mut pre_migration_v1_expiries = BTreeMap::new();
    let mut tracked_key = None;
    for i in 0..MAX_RECEIVER_FLOORS {
        let key = Keypair::generate_ed25519();
        let peer_id = PeerId::from(key.public()).to_string();
        pre_migration_v1_expiries.insert(peer_id, 10_000_000);
        if i == 0 {
            tracked_key = Some(key);
        }
    }
    let ledger = ReceiverLedgerV2 {
        schema_version: RECEIVER_SCHEMA_VERSION,
        binding: receiver_binding(&fixture.template, &fixture.local_key).unwrap(),
        mode: fixture.config.mode,
        floors: BTreeMap::new(),
        pruned_trusted_time_watermark_ms: None,
        trusted_time_floor_ms: None,
        pre_migration_v1_expiries,
    };
    write_state(&fixture, &state_bytes(&ledger));

    let receiver = open(&fixture);

    // 1. New untracked V1 peer is rejected
    let untracked_v1_key = Keypair::generate_ed25519();
    let v1_rec = record_body(&untracked_v1_key, "untracked-v1");
    let signed_untracked_v1 =
        super::super::super::peer_record::sign_peer_record(&v1_rec, &untracked_v1_key).unwrap();
    let err = receiver.admit_serialized(&signed_untracked_v1).unwrap_err();
    assert!(format!("{err:?}").contains("capacity"));

    // 2. New untracked V2 peer is rejected
    let untracked_v2_key = Keypair::generate_ed25519();
    let signed_untracked_v2 = signed(&untracked_v2_key, 1, "untracked-v2");
    let err = receiver.admit_serialized(&signed_untracked_v2).unwrap_err();
    assert!(format!("{err:?}").contains("capacity"));

    // 3. Already tracked V1 peer migrating to V2 SUCCEEDS because total count does not increase
    let tracked_key = tracked_key.unwrap();
    let tracked_v2 = signed(&tracked_key, 1, "tracked-v1-migrating");
    assert_eq!(
        receiver.admit_serialized(&tracked_v2).unwrap(),
        ReceiverAdmission::Accepted
    );
    assert_eq!(receiver.floor_count().unwrap(), 1);

    // 4. Dropping and reopening passes validation cleanly
    drop(receiver);
    let reopened = open(&fixture);
    assert_eq!(reopened.floor_count().unwrap(), 1);
}

#[test]
fn unobserved_lower_sequence_record_cannot_resurrect_withdrawn_peer_after_pruning() {
    let fixture = fixture();
    let receiver = open(&fixture);
    let key = Keypair::generate_ed25519();
    let peer_id = PeerId::from(key.public()).to_string();

    let t = 10_000_000i64;
    // Receiver observes trusted time T before sequence 2 arrives
    receiver.observe_trusted_time(t).unwrap();

    // Sequence 1: published at T with 3,600,000 ms TTL (expires at T + 3,600,000 ms),
    // but WITHHELD from receiver (receiver has never observed it).
    let mut rec1 = record_body(&key, "peer-unobserved-seq1");
    rec1.published_at_ms = t;
    rec1.ttl_ms = 3_600_000;
    let signed1 = super::super::super::peer_record::sign_peer_record_v2(
        &rec1,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Live,
        },
        &key,
    )
    .unwrap();

    // Sequence 2: tombstone published at T - 3,599,000 ms with 3,600,000 ms TTL
    // (expires at T + 1,000 ms). Delivered to receiver at T.
    let mut tombstone_rec = record_body(&key, "peer-unobserved-seq2-tombstone");
    tombstone_rec.direct_addrs.clear();
    tombstone_rec.hole_punch_addrs.clear();
    tombstone_rec.relay_addrs.clear();
    tombstone_rec.published_at_ms = t - 3_599_000;
    tombstone_rec.ttl_ms = 3_600_000;
    let signed2 = super::super::super::peer_record::sign_peer_record_v2(
        &tombstone_rec,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 2,
            state: PeerRecordPublicationStateV2::Tombstone,
        },
        &key,
    )
    .unwrap();

    assert_eq!(
        receiver.admit_serialized(&signed2).unwrap(),
        ReceiverAdmission::Accepted
    );
    assert_eq!(receiver.floor_count().unwrap(), 1);

    // Floor records admitted_at_ms = T = 10_000_000
    let floor = receiver
        .durable_lock()
        .unwrap()
        .unwrap()
        .ledger
        .floors
        .get(&peer_id)
        .cloned()
        .unwrap();
    assert_eq!(floor.admitted_at_ms, Some(t));

    // Pruning attempt at T + 31,000 ms MUST be rejected because unobserved lower-sequence
    // records published prior to admission could still be valid until:
    // T + MAX_RECORD_TTL_MS + MAX_FUTURE_SKEW_MS = T + 3_630_000 ms.
    let pruned = receiver.prune_floors(t + 31_000, &BTreeSet::new()).unwrap();
    assert_eq!(pruned, 0);
    assert!(receiver.contains_floor(&peer_id).unwrap());

    // Delivering withheld sequence 1 while floor is retained is rejected due to sequence regression
    let regressed_err = receiver.admit_serialized(&signed1).unwrap_err();
    assert!(
        format!("{regressed_err:?}").contains("peer-record V2 sequence regressed"),
        "expected sequence regressed error, got {regressed_err:?}"
    );

    // Reopening receiver from disk preserves admitted_at_ms and retains floor at T + 31,000 ms
    drop(receiver);
    let reopened = open(&fixture);
    assert!(reopened.contains_floor(&peer_id).unwrap());
    let reopened_floor = reopened
        .durable_lock()
        .unwrap()
        .unwrap()
        .ledger
        .floors
        .get(&peer_id)
        .cloned()
        .unwrap();
    assert_eq!(reopened_floor.admitted_at_ms, Some(t));
    assert_eq!(
        reopened.prune_floors(t + 31_000, &BTreeSet::new()).unwrap(),
        0
    );

    // When trusted time advances past the unobserved retention bound (T + 3_600_000 + 30_000 + 1000):
    let safe_prune_time = t + 3_600_000 + MAX_FUTURE_SKEW_MS + 1000;
    let pruned = reopened
        .prune_floors(safe_prune_time, &BTreeSet::new())
        .unwrap();
    assert_eq!(pruned, 1);
    assert!(!reopened.contains_floor(&peer_id).unwrap());

    // Delivering sequence 1 after floor pruning is rejected by receiver pruning watermark
    let replay_watermark_err = reopened.admit_serialized(&signed1).unwrap_err();
    assert!(
        format!("{replay_watermark_err:?}")
            .contains("peer record expired before receiver pruning watermark"),
        "expected watermark rejection, got {replay_watermark_err:?}"
    );
}

#[test]
fn stale_trusted_bound_must_not_allow_unobserved_sequence_resurrection() {
    let fixture = fixture();
    let receiver = open(&fixture);
    let key = Keypair::generate_ed25519();
    let peer_id = PeerId::from(key.public()).to_string();

    let t = 10_000_000i64;
    // Receiver observes a stale trusted time bound (T - 3,600,000)
    receiver.observe_trusted_time(t - 3_600_000).unwrap();

    // Sequence 1: published at T with 3,600,000 ms TTL (expires at T + 3,600,000 ms), withheld
    let mut rec1 = record_body(&key, "peer-stale-bound-seq1");
    rec1.published_at_ms = t;
    rec1.ttl_ms = 3_600_000;
    let signed1 = super::super::super::peer_record::sign_peer_record_v2(
        &rec1,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 1,
            state: PeerRecordPublicationStateV2::Live,
        },
        &key,
    )
    .unwrap();

    // Sequence 2: tombstone published at T - 3,599,000 ms with 3,600,000 ms TTL
    let mut tombstone_rec = record_body(&key, "peer-stale-bound-seq2-tombstone");
    tombstone_rec.direct_addrs.clear();
    tombstone_rec.hole_punch_addrs.clear();
    tombstone_rec.relay_addrs.clear();
    tombstone_rec.published_at_ms = t - 3_599_000;
    tombstone_rec.ttl_ms = 3_600_000;
    let signed2 = super::super::super::peer_record::sign_peer_record_v2(
        &tombstone_rec,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 2,
            state: PeerRecordPublicationStateV2::Tombstone,
        },
        &key,
    )
    .unwrap();

    assert_eq!(
        receiver.admit_serialized(&signed2).unwrap(),
        ReceiverAdmission::Accepted
    );
    assert_eq!(receiver.floor_count().unwrap(), 1);

    // Because the observed trusted time was stale (T - 3,600,000 < published_at_ms),
    // no fresh admission bound could be established. An early prune attempt at T + 31,000 ms
    // MUST NOT reclaim the floor.
    let pruned = receiver.prune_floors(t + 31_000, &BTreeSet::new()).unwrap();
    assert_eq!(
        pruned, 0,
        "stale trusted bound must not allow premature floor reclamation"
    );
    assert!(receiver.contains_floor(&peer_id).unwrap());

    // Delivering sequence 1 while floor is preserved is rejected
    let regressed_err = receiver.admit_serialized(&signed1).unwrap_err();
    assert!(
        format!("{regressed_err:?}").contains("peer-record V2 sequence regressed"),
        "expected sequence regressed error, got {regressed_err:?}"
    );
}

#[test]
fn legacy_missing_admission_bound_must_retain_floor_after_reopen() {
    let fixture = fixture();
    let key = Keypair::generate_ed25519();
    let peer_id = PeerId::from(key.public()).to_string();

    let t = 10_000_000i64;
    // Sequence 2: tombstone published at T - 3,599,000 ms with 3,600,000 ms TTL
    let mut tombstone_rec = record_body(&key, "peer-legacy-bound-seq2-tombstone");
    tombstone_rec.direct_addrs.clear();
    tombstone_rec.hole_punch_addrs.clear();
    tombstone_rec.relay_addrs.clear();
    tombstone_rec.published_at_ms = t - 3_599_000;
    tombstone_rec.ttl_ms = 3_600_000;
    let signed2 = super::super::super::peer_record::sign_peer_record_v2(
        &tombstone_rec,
        PeerRecordPublicationV2 {
            schema_version: 2,
            sequence: 2,
            state: PeerRecordPublicationStateV2::Tombstone,
        },
        &key,
    )
    .unwrap();
    let publication = signed2.publication.as_ref().unwrap();
    let identity = record_identity(&signed2, publication).unwrap();

    let mut floors = BTreeMap::new();
    floors.insert(
        peer_id.clone(),
        PeerFloorV2 {
            sequence: 2,
            signing_payload_digest_hex: encode_digest(&identity),
            primary_signed_record_cbor: canonical_record_bytes(&signed2).unwrap(),
            conflict_signed_record_cbor: None,
            isolated: false,
            max_expiry_ms: Some(tombstone_rec.published_at_ms + tombstone_rec.ttl_ms),
            admitted_at_ms: None, // Pre-upgrade legacy floor without admission timestamp
        },
    );

    let ledger = ReceiverLedgerV2 {
        schema_version: RECEIVER_SCHEMA_VERSION,
        binding: receiver_binding(&fixture.template, &fixture.local_key).unwrap(),
        mode: fixture.config.mode,
        floors,
        pruned_trusted_time_watermark_ms: None,
        trusted_time_floor_ms: None,
        pre_migration_v1_expiries: BTreeMap::new(),
    };
    write_state(&fixture, &state_bytes(&ledger));

    let receiver = open(&fixture);
    assert_eq!(receiver.floor_count().unwrap(), 1);

    // Pruning attempt at T + 31,000 ms MUST NOT reclaim sequence 2 floor when admitted_at_ms is None
    let pruned = receiver.prune_floors(t + 31_000, &BTreeSet::new()).unwrap();
    assert_eq!(
        pruned, 0,
        "legacy floor without admitted_at_ms must be retained against lower sequence resurrection"
    );
    assert!(receiver.contains_floor(&peer_id).unwrap());
}
