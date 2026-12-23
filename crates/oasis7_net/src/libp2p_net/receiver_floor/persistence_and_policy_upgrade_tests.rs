use super::*;

#[test]
fn missing_corrupt_future_and_unknown_temp_receiver_state_is_preserved_and_rejected() {
    let missing = fixture();
    let missing_state = state_path(&missing);
    fs::remove_file(&missing_state).expect("remove receiver state");
    assert_protocol_err(
        PeerRecordReceiver::open(&missing.config, &missing.local_key, Some(&missing.template)),
        "inspect publication file failed",
    );
    assert!(
        !missing_state.exists(),
        "open must not recreate missing state"
    );

    let future_schema_fixture = fixture();
    let mut future_schema = empty_ledger(&future_schema_fixture, future_schema_fixture.config.mode);
    future_schema.schema_version = RECEIVER_SCHEMA_VERSION + 1;
    let future_schema_bytes = state_bytes(&future_schema);
    write_state(&future_schema_fixture, &future_schema_bytes);
    assert_open_rejects_and_preserves(
        &future_schema_fixture,
        &state_path(&future_schema_fixture),
        &future_schema_bytes,
        "receiver state schema, identity, scope, or mode mismatch",
    );

    let unknown_field_fixture = fixture();
    let ledger = empty_ledger(&unknown_field_fixture, unknown_field_fixture.config.mode);
    let unknown_field_bytes = super::super::super::durable_peer_record_publisher::canonical_cbor(
        &FutureLedgerWithUnknownField {
            schema_version: ledger.schema_version,
            binding: ledger.binding,
            mode: ledger.mode,
            floors: ledger.floors,
            future_required_field: true,
        },
    )
    .expect("encode future state field");
    write_state(&unknown_field_fixture, &unknown_field_bytes);
    assert_open_rejects_and_preserves(
        &unknown_field_fixture,
        &state_path(&unknown_field_fixture),
        &unknown_field_bytes,
        "receiver state decode failed",
    );

    let corrupt_fixture = fixture();
    let corrupt_bytes = b"\x9f\xff";
    write_state(&corrupt_fixture, corrupt_bytes);
    assert_open_rejects_and_preserves(
        &corrupt_fixture,
        &state_path(&corrupt_fixture),
        corrupt_bytes,
        "receiver state decode failed",
    );

    let temp_fixture = fixture();
    let temp_path = temp_fixture.directory.join(STATE_TEMP_FILE);
    let temp_bytes = b"future or interrupted receiver temp";
    fs::write(&temp_path, temp_bytes).expect("write unknown state temp");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600))
        .expect("make unknown state temp private");
    assert_open_rejects_and_preserves(
        &temp_fixture,
        &temp_path,
        temp_bytes,
        "receiver has incomplete initialization material",
    );
}

#[test]
fn persistence_failure_before_rename_poisons_receiver_without_exposing_new_lease() {
    let fixture = fixture();
    let receiver = open(&fixture);
    let remote_key = Keypair::generate_ed25519();
    let first = signed(&remote_key, 1, "before-rename-one");
    let next = signed(&remote_key, 2, "before-rename-two");
    assert_eq!(
        receiver
            .admit_serialized(&first)
            .expect("accept initial floor"),
        ReceiverAdmission::Accepted
    );
    let previous_bytes = fs::read(state_path(&fixture)).expect("old state");
    let stale_temp = fixture.directory.join(STATE_TEMP_FILE);
    let stale_temp_bytes = b"unknown temp must not be overwritten";
    fs::write(&stale_temp, stale_temp_bytes).expect("create blocking temp");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&stale_temp, fs::Permissions::from_mode(0o600))
        .expect("make blocking temp private");

    assert_protocol_err(
        receiver.admit_serialized(&next),
        "receiver state temp file remains; refusing to overwrite evidence",
    );
    assert_protocol_err(
        receiver.lease_guard(&first),
        "peer-record receiver is fail-closed after a persistence error",
    );
    assert_protocol_err(
        receiver.lease_guard(&next),
        "peer-record receiver is fail-closed after a persistence error",
    );
    assert_eq!(
        fs::read(state_path(&fixture)).expect("unchanged floor"),
        previous_bytes
    );
    assert_eq!(
        fs::read(&stale_temp).expect("preserved temp"),
        stale_temp_bytes
    );
}

#[test]
fn directory_sync_failure_after_rename_poisons_memory_and_reopen_follows_disk_floor() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture();
    let receiver = open(&fixture);
    let remote_key = Keypair::generate_ed25519();
    let old = signed(&remote_key, 1, "post-rename-one");
    let next = signed(&remote_key, 2, "post-rename-two");
    assert_eq!(
        receiver
            .admit_serialized(&old)
            .expect("accept initial floor"),
        ReceiverAdmission::Accepted
    );
    let old_lease = receiver.lease_guard(&old).expect("old durable lease");

    fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o300))
        .expect("allow rename but deny opening directory for sync");
    let error = receiver
        .admit_serialized(&next)
        .expect_err("directory fsync must fail after atomic rename");
    fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o700))
        .expect("restore receiver directory permissions");
    assert!(format!("{error:?}").contains("open publication directory"));
    assert_protocol_err(
        receiver.lease_guard(&old),
        "peer-record receiver is fail-closed after a persistence error",
    );
    assert_protocol_err(
        receiver.lease_guard(&next),
        "peer-record receiver is fail-closed after a persistence error",
    );
    drop(old_lease);
    drop(receiver);

    let bytes = fs::read(state_path(&fixture)).expect("renamed receiver state");
    let ledger: ReceiverLedgerV2 = serde_cbor::from_slice(&bytes).expect("decode renamed state");
    assert_eq!(ledger.floors[&next.record.peer_id].sequence, 2);
    let reopened = open(&fixture);
    reopened
        .lease_guard(&next)
        .expect("reopened receiver follows renamed disk floor");
    assert_protocol_err(
        reopened.lease_guard(&old),
        "peer record does not match the current receiver floor",
    );
}

#[test]
fn explicit_policy_upgrade_preserves_floors_and_acceptance_matrix() {
    for phase in [
        "uninterrupted",
        "intent-prefix",
        "intent",
        "state-prefix",
        "state-complete",
        "renamed",
    ] {
        let fixture = fixture();
        let receiver = open(&fixture);
        let remote = Keypair::generate_ed25519();
        let withdrawn = Keypair::generate_ed25519();
        let conflicted = Keypair::generate_ed25519();
        let legacy_key = Keypair::generate_ed25519();
        let legacy = super::super::super::peer_record::sign_peer_record(
            &record_body(&legacy_key, "legacy"),
            &legacy_key,
        )
        .expect("legacy signature");
        assert_eq!(
            receiver.admit_serialized(&legacy).unwrap(),
            ReceiverAdmission::LegacyV1
        );
        receiver
            .admit_serialized(&signed(&remote, 7, "live"))
            .unwrap();
        let mut withdrawn_body = record_body(&withdrawn, "withdrawn");
        withdrawn_body.direct_addrs.clear();
        let tombstone = super::super::super::peer_record::sign_peer_record_v2(
            &withdrawn_body,
            PeerRecordPublicationV2 {
                schema_version: 2,
                sequence: 3,
                state: PeerRecordPublicationStateV2::Tombstone,
            },
            &withdrawn,
        )
        .unwrap();
        receiver.admit_serialized(&tombstone).unwrap();
        receiver
            .admit_serialized(&signed(&conflicted, 4, "first"))
            .unwrap();
        receiver
            .admit_serialized(&signed(&conflicted, 4, "fork"))
            .unwrap();
        let before: ReceiverLedgerV2 =
            serde_cbor::from_slice(&fs::read(state_path(&fixture)).unwrap()).unwrap();
        let mut target = fixture.config.clone();
        target.mode = PeerRecordReceiverMode::V2Only;
        assert_protocol_err(
            PeerRecordReceiver::upgrade_to_v2_only(&target, &fixture.local_key, &fixture.template),
            "receiver directory is already in use",
        );
        drop(receiver);
        let mut target_ledger = before.clone();
        target_ledger.mode = PeerRecordReceiverMode::V2Only;
        let target_bytes = state_bytes(&target_ledger);
        if phase != "uninterrupted" {
            use std::os::unix::fs::PermissionsExt;
            #[derive(Serialize)]
            struct Intent {
                schema_version: u16,
                binding: ReceiverBindingV2,
                source_blake3: String,
                target_blake3: String,
            }
            let intent =
                super::super::super::durable_peer_record_publisher::canonical_cbor(&Intent {
                    schema_version: 3,
                    binding: before.binding.clone(),
                    source_blake3: blake3::hash(&state_bytes(&before)).to_hex().to_string(),
                    target_blake3: blake3::hash(&target_bytes).to_hex().to_string(),
                })
                .unwrap();
            let intent_path = fixture
                .directory
                .join("peer-record-receiver-v2.initializing.cbor");
            let write_private = |path: &Path, bytes: &[u8]| {
                fs::write(path, bytes).unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            };
            if phase == "intent-prefix" {
                write_private(
                    &fixture
                        .directory
                        .join("peer-record-receiver-v2.initializing.cbor.tmp"),
                    &intent[..intent.len() / 2],
                );
            } else {
                write_private(&intent_path, &intent);
            }
            match phase {
                "state-prefix" => write_private(
                    &fixture.directory.join(STATE_TEMP_FILE),
                    &target_bytes[..target_bytes.len() / 2],
                ),
                "state-complete" => {
                    write_private(&fixture.directory.join(STATE_TEMP_FILE), &target_bytes)
                }
                "renamed" => write_state(&fixture, &target_bytes),
                _ => {}
            }
            assert_protocol_err(
                PeerRecordReceiver::open(
                    &fixture.config,
                    &fixture.local_key,
                    Some(&fixture.template),
                ),
                "receiver has incomplete initialization material",
            );
            assert_protocol_err(
                PeerRecordReceiver::open(&target, &fixture.local_key, Some(&fixture.template)),
                "receiver has incomplete initialization material",
            );
        }
        PeerRecordReceiver::upgrade_to_v2_only(&target, &fixture.local_key, &fixture.template)
            .unwrap();
        PeerRecordReceiver::upgrade_to_v2_only(&target, &fixture.local_key, &fixture.template)
            .unwrap();
        let recovered_bytes = fs::read(state_path(&fixture)).unwrap();
        assert_eq!(recovered_bytes, target_bytes, "exact target after {phase}");
        assert!(!fixture.directory.join(STATE_TEMP_FILE).exists());
        for pending in [
            "peer-record-receiver-v2.initializing.cbor",
            "peer-record-receiver-v2.initializing.cbor.tmp",
        ] {
            assert!(
                !fixture.directory.join(pending).exists(),
                "{phase}: {pending}"
            );
        }
        let after: ReceiverLedgerV2 = serde_cbor::from_slice(&recovered_bytes).unwrap();
        assert_eq!(before.binding, after.binding);
        assert_eq!(
            before.floors, after.floors,
            "signed bytes and isolation remain exact"
        );
        assert_eq!(after.mode, PeerRecordReceiverMode::V2Only);
        assert_protocol_err(
            PeerRecordReceiver::open(&fixture.config, &fixture.local_key, Some(&fixture.template)),
            "receiver state schema, identity, scope, or mode mismatch",
        );
        let receiver =
            PeerRecordReceiver::open(&target, &fixture.local_key, Some(&fixture.template)).unwrap();
        assert_protocol_err(
            receiver.admit_serialized(&legacy),
            "V2-only receiver rejects legacy peer records",
        );
        assert_protocol_err(
            receiver.admit_serialized(&signed(&remote, 6, "regressed")),
            "peer-record V2 sequence regressed",
        );
        assert_protocol_err(
            receiver.admit_serialized(&signed(&withdrawn, 2, "stale-live")),
            "peer-record V2 sequence regressed",
        );
        assert_protocol_err(
            receiver.admit_serialized(&signed(&conflicted, 5, "higher")),
            "peer is isolated after a V2 sequence conflict",
        );
        assert_eq!(
            receiver
                .admit_serialized(&signed(&remote, 8, "higher"))
                .unwrap(),
            ReceiverAdmission::Accepted
        );
    }
}

#[test]
fn policy_upgrade_rejects_wrong_identity_and_unknown_writes_without_mutation() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture();
    let mut target = fixture.config.clone();
    target.mode = PeerRecordReceiverMode::V2Only;
    let before = fs::read(state_path(&fixture)).unwrap();
    let wrong_key = Keypair::generate_ed25519();
    assert_protocol_err(
        PeerRecordReceiver::upgrade_to_v2_only(&target, &wrong_key, &fixture.template),
        "receiver template peer identity does not match configured key",
    );
    let mut wrong_domain = fixture.template.clone();
    wrong_domain.network_id = "another-network".into();
    assert_protocol_err(
        PeerRecordReceiver::upgrade_to_v2_only(&target, &fixture.local_key, &wrong_domain),
        "receiver upgrade source schema, identity, scope, or mode mismatch",
    );
    assert_protocol_err(
        PeerRecordReceiver::upgrade_to_v2_only(
            &fixture.config,
            &fixture.local_key,
            &fixture.template,
        ),
        "receiver upgrade requires V2Only target mode",
    );
    for (name, expected) in [
        (
            STATE_TEMP_FILE,
            "receiver has incomplete initialization material",
        ),
        (
            "peer-record-receiver-v2.initializing.cbor",
            "receiver upgrade intent is missing or invalid",
        ),
    ] {
        let unknown = fixture.directory.join(name);
        fs::write(&unknown, b"unknown-operation").unwrap();
        fs::set_permissions(&unknown, fs::Permissions::from_mode(0o600)).unwrap();
        assert_protocol_err(
            PeerRecordReceiver::upgrade_to_v2_only(&target, &fixture.local_key, &fixture.template),
            expected,
        );
        assert_eq!(fs::read(&unknown).unwrap(), b"unknown-operation");
        assert_eq!(fs::read(state_path(&fixture)).unwrap(), before);
        fs::remove_file(unknown).unwrap();
    }
    PeerRecordReceiver::upgrade_to_v2_only(&target, &fixture.local_key, &fixture.template).unwrap();
}
