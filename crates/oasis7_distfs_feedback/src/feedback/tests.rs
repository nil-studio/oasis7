use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};

use super::*;

fn temp_dir(prefix: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-feedback-{prefix}-{unique}"))
}

fn signing_key(seed: u8) -> SigningKey {
    let mut bytes = [0_u8; 32];
    bytes.fill(seed);
    SigningKey::from_bytes(&bytes)
}

fn public_key_hex(signing_key: &SigningKey) -> String {
    hex::encode(signing_key.verifying_key().to_bytes())
}

fn sign_signature_hex(payload: FeedbackSignedPayload<'_>, signing_key: &SigningKey) -> String {
    let bytes = to_canonical_cbor(&payload).expect("cbor");
    let signature = signing_key.sign(bytes.as_slice());
    hex::encode(signature.to_bytes())
}

fn now_plus(delta_ms: i64) -> i64 {
    now_unix_time_ms().saturating_add(delta_ms)
}

#[test]
fn feedback_create_append_tombstone_public_read_roundtrip() {
    let dir = temp_dir("roundtrip");
    let store = LocalCasStore::new(&dir);
    let feedback_store = FeedbackStore::new(store, FeedbackStoreConfig::default());
    let signing_key = signing_key(11);
    let actor_public_key_hex = public_key_hex(&signing_key);
    let created_at = now_plus(0);
    let expires_at = now_plus(60_000);

    let create_stub = FeedbackCreateRequest {
        feedback_id: "fb-001".to_string(),
        author_public_key_hex: actor_public_key_hex.clone(),
        submit_ip: "127.0.0.1".to_string(),
        category: "bug".to_string(),
        platform: "web".to_string(),
        game_version: "0.1.0".to_string(),
        content: "first feedback".to_string(),
        attachments: vec![],
        nonce: "n-001".to_string(),
        timestamp_ms: created_at,
        expires_at_ms: expires_at,
        signature_hex: String::new(),
    };
    let create_content_hash = feedback_create_content_hash(&create_stub).expect("content hash");
    let create_signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Create,
            create_stub.feedback_id.as_str(),
            create_stub.author_public_key_hex.as_str(),
            create_content_hash.as_str(),
            create_stub.nonce.as_str(),
            create_stub.timestamp_ms,
            create_stub.expires_at_ms,
        ),
        &signing_key,
    );
    let mut create_request = create_stub;
    create_request.signature_hex = create_signature;
    let create_receipt = feedback_store
        .submit_feedback(create_request)
        .expect("submit create");
    assert!(create_receipt.accepted);

    let append_content = "additional detail".to_string();
    let append_nonce = "n-002".to_string();
    let append_timestamp = now_plus(10);
    let append_expire = now_plus(60_000);
    let append_hash = blake3_hex(append_content.as_bytes());
    let append_signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Append,
            "fb-001",
            actor_public_key_hex.as_str(),
            append_hash.as_str(),
            append_nonce.as_str(),
            append_timestamp,
            append_expire,
        ),
        &signing_key,
    );
    let append_receipt = feedback_store
        .append_feedback(FeedbackAppendRequest {
            feedback_id: "fb-001".to_string(),
            actor_public_key_hex: actor_public_key_hex.clone(),
            submit_ip: "127.0.0.1".to_string(),
            content: append_content.clone(),
            nonce: append_nonce,
            timestamp_ms: append_timestamp,
            expires_at_ms: append_expire,
            signature_hex: append_signature,
        })
        .expect("append");
    assert_eq!(append_receipt.action, FeedbackActionKind::Append);

    let tombstone_reason = "duplicate report".to_string();
    let tombstone_nonce = "n-003".to_string();
    let tombstone_timestamp = now_plus(20);
    let tombstone_expire = now_plus(60_000);
    let tombstone_hash = blake3_hex(tombstone_reason.as_bytes());
    let tombstone_signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Tombstone,
            "fb-001",
            actor_public_key_hex.as_str(),
            tombstone_hash.as_str(),
            tombstone_nonce.as_str(),
            tombstone_timestamp,
            tombstone_expire,
        ),
        &signing_key,
    );
    let tombstone_receipt = feedback_store
        .tombstone_feedback(FeedbackTombstoneRequest {
            feedback_id: "fb-001".to_string(),
            actor_public_key_hex: actor_public_key_hex.clone(),
            submit_ip: "127.0.0.1".to_string(),
            reason: tombstone_reason.clone(),
            nonce: tombstone_nonce,
            timestamp_ms: tombstone_timestamp,
            expires_at_ms: tombstone_expire,
            signature_hex: tombstone_signature,
        })
        .expect("tombstone");
    assert_eq!(tombstone_receipt.action, FeedbackActionKind::Tombstone);

    let view = feedback_store
        .read_feedback_public("fb-001")
        .expect("read")
        .expect("exists");
    assert_eq!(view.feedback_id, "fb-001");
    assert_eq!(view.append_events.len(), 1);
    assert_eq!(view.append_events[0].content, append_content);
    assert!(view.tombstoned);
    assert_eq!(view.tombstone_reason, Some(tombstone_reason));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn feedback_author_control_rejects_non_author_append() {
    let dir = temp_dir("author-control");
    let store = LocalCasStore::new(&dir);
    let feedback_store = FeedbackStore::new(store, FeedbackStoreConfig::default());
    let author = signing_key(5);
    let attacker = signing_key(9);
    let author_pubkey = public_key_hex(&author);
    let attacker_pubkey = public_key_hex(&attacker);
    let create_timestamp = now_plus(0);
    let create_expire = now_plus(60_000);
    let create_stub = FeedbackCreateRequest {
        feedback_id: "fb-author".to_string(),
        author_public_key_hex: author_pubkey.clone(),
        submit_ip: "127.0.0.2".to_string(),
        category: "ux".to_string(),
        platform: "desktop".to_string(),
        game_version: "0.1.0".to_string(),
        content: "owner feedback".to_string(),
        attachments: vec![],
        nonce: "n-auth-1".to_string(),
        timestamp_ms: create_timestamp,
        expires_at_ms: create_expire,
        signature_hex: String::new(),
    };
    let create_hash = feedback_create_content_hash(&create_stub).expect("hash");
    let create_signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Create,
            create_stub.feedback_id.as_str(),
            create_stub.author_public_key_hex.as_str(),
            create_hash.as_str(),
            create_stub.nonce.as_str(),
            create_stub.timestamp_ms,
            create_stub.expires_at_ms,
        ),
        &author,
    );
    let mut create_request = create_stub;
    create_request.signature_hex = create_signature;
    feedback_store
        .submit_feedback(create_request)
        .expect("submit create");

    let append_content = "attacker append";
    let append_hash = blake3_hex(append_content.as_bytes());
    let append_signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Append,
            "fb-author",
            attacker_pubkey.as_str(),
            append_hash.as_str(),
            "n-attacker-1",
            now_plus(10),
            now_plus(60_000),
        ),
        &attacker,
    );
    let append_result = feedback_store.append_feedback(FeedbackAppendRequest {
        feedback_id: "fb-author".to_string(),
        actor_public_key_hex: attacker_pubkey,
        submit_ip: "127.0.0.3".to_string(),
        content: append_content.to_string(),
        nonce: "n-attacker-1".to_string(),
        timestamp_ms: now_plus(10),
        expires_at_ms: now_plus(60_000),
        signature_hex: append_signature,
    });
    assert!(matches!(
        append_result,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn feedback_replay_nonce_is_rejected() {
    let dir = temp_dir("replay");
    let store = LocalCasStore::new(&dir);
    let feedback_store = FeedbackStore::new(store, FeedbackStoreConfig::default());
    let author = signing_key(17);
    let author_pubkey = public_key_hex(&author);
    let timestamp = now_plus(0);
    let expires = now_plus(60_000);
    let nonce = "n-replay-1";

    let create_stub = FeedbackCreateRequest {
        feedback_id: "fb-replay".to_string(),
        author_public_key_hex: author_pubkey.clone(),
        submit_ip: "127.0.0.4".to_string(),
        category: "bug".to_string(),
        platform: "web".to_string(),
        game_version: "0.2.0".to_string(),
        content: "nonce replay test".to_string(),
        attachments: vec![],
        nonce: nonce.to_string(),
        timestamp_ms: timestamp,
        expires_at_ms: expires,
        signature_hex: String::new(),
    };
    let create_hash = feedback_create_content_hash(&create_stub).expect("hash");
    let create_signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Create,
            create_stub.feedback_id.as_str(),
            create_stub.author_public_key_hex.as_str(),
            create_hash.as_str(),
            create_stub.nonce.as_str(),
            create_stub.timestamp_ms,
            create_stub.expires_at_ms,
        ),
        &author,
    );
    let mut first_request = create_stub.clone();
    first_request.signature_hex = create_signature.clone();
    feedback_store
        .submit_feedback(first_request)
        .expect("first submit");

    let mut second_request = create_stub;
    second_request.feedback_id = "fb-replay-2".to_string();
    second_request.signature_hex = create_signature;
    let replay_result = feedback_store.submit_feedback(second_request);
    assert!(matches!(
        replay_result,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn feedback_rate_limit_blocks_excessive_submissions() {
    let dir = temp_dir("rate-limit");
    let store = LocalCasStore::new(&dir);
    let config = FeedbackStoreConfig {
        max_actions_per_ip_window: 1,
        max_actions_per_pubkey_window: 1,
        ..FeedbackStoreConfig::default()
    };
    let feedback_store = FeedbackStore::new(store, config);
    let author = signing_key(23);
    let author_pubkey = public_key_hex(&author);

    let make_request = |feedback_id: &str, nonce: &str| {
        let timestamp = now_plus(0);
        let expires = now_plus(60_000);
        let stub = FeedbackCreateRequest {
            feedback_id: feedback_id.to_string(),
            author_public_key_hex: author_pubkey.clone(),
            submit_ip: "127.0.0.5".to_string(),
            category: "bug".to_string(),
            platform: "web".to_string(),
            game_version: "0.2.1".to_string(),
            content: format!("feedback {feedback_id}"),
            attachments: vec![],
            nonce: nonce.to_string(),
            timestamp_ms: timestamp,
            expires_at_ms: expires,
            signature_hex: String::new(),
        };
        let content_hash = feedback_create_content_hash(&stub).expect("hash");
        let signature = sign_signature_hex(
            FeedbackSignedPayload::new(
                FeedbackActionKind::Create,
                stub.feedback_id.as_str(),
                stub.author_public_key_hex.as_str(),
                content_hash.as_str(),
                stub.nonce.as_str(),
                stub.timestamp_ms,
                stub.expires_at_ms,
            ),
            &author,
        );
        FeedbackCreateRequest {
            signature_hex: signature,
            ..stub
        }
    };

    feedback_store
        .submit_feedback(make_request("fb-rate-1", "n-rate-1"))
        .expect("first submit");
    let second = feedback_store.submit_feedback(make_request("fb-rate-2", "n-rate-2"));
    assert!(matches!(
        second,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn feedback_rate_limit_skips_stale_audit_paths_before_reading() {
    let dir = temp_dir("rate-limit-stale-skip");
    let store = LocalCasStore::new(&dir);
    let config = FeedbackStoreConfig {
        rate_limit_window_ms: 60_000,
        max_actions_per_ip_window: 1,
        max_actions_per_pubkey_window: 1,
        ..FeedbackStoreConfig::default()
    };
    let feedback_store = FeedbackStore::new(store, config);
    let author = signing_key(29);
    let author_pubkey = public_key_hex(&author);
    let stale_audit_path = feedback_audit_path(now_plus(-120_000), "stale-malformed");
    feedback_store
        .store
        .write_file(stale_audit_path.as_str(), b"not-json")
        .expect("write stale malformed audit");

    let timestamp = now_plus(0);
    let expires = now_plus(60_000);
    let stub = FeedbackCreateRequest {
        feedback_id: "fb-rate-stale-skip".to_string(),
        author_public_key_hex: author_pubkey.clone(),
        submit_ip: "127.0.0.6".to_string(),
        category: "bug".to_string(),
        platform: "web".to_string(),
        game_version: "0.2.2".to_string(),
        content: "stale audit should not be parsed".to_string(),
        attachments: vec![],
        nonce: "n-rate-stale-skip".to_string(),
        timestamp_ms: timestamp,
        expires_at_ms: expires,
        signature_hex: String::new(),
    };
    let content_hash = feedback_create_content_hash(&stub).expect("hash");
    let signature = sign_signature_hex(
        FeedbackSignedPayload::new(
            FeedbackActionKind::Create,
            stub.feedback_id.as_str(),
            stub.author_public_key_hex.as_str(),
            content_hash.as_str(),
            stub.nonce.as_str(),
            stub.timestamp_ms,
            stub.expires_at_ms,
        ),
        &author,
    );
    let receipt = feedback_store
        .submit_feedback(FeedbackCreateRequest {
            signature_hex: signature,
            ..stub
        })
        .expect("stale malformed audit is skipped before read");
    assert!(receipt.accepted);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn feedback_replicated_ingest_is_idempotent_for_root_and_event() {
    let source_dir = temp_dir("replicated-source");
    let target_dir = temp_dir("replicated-target");
    let source = FeedbackStore::new(
        LocalCasStore::new(&source_dir),
        FeedbackStoreConfig::default(),
    );
    let target = FeedbackStore::new(
        LocalCasStore::new(&target_dir),
        FeedbackStoreConfig::default(),
    );
    let author = signing_key(31);
    let author_pubkey = public_key_hex(&author);
    let create_ts = now_plus(0);
    let create_expire = now_plus(60_000);
    let mut create_request = FeedbackCreateRequest {
        feedback_id: "fb-repl-1".to_string(),
        author_public_key_hex: author_pubkey.clone(),
        submit_ip: "127.0.0.8".to_string(),
        category: "bug".to_string(),
        platform: "web".to_string(),
        game_version: "0.3.0".to_string(),
        content: "root payload".to_string(),
        attachments: vec![],
        nonce: "n-repl-root".to_string(),
        timestamp_ms: create_ts,
        expires_at_ms: create_expire,
        signature_hex: String::new(),
    };
    create_request.signature_hex =
        sign_feedback_create_request(&create_request, &hex::encode(author.to_bytes()))
            .expect("sign create");
    let create_receipt = source.submit_feedback(create_request).expect("submit");
    let root_blob = source
        .blob_ref_for_receipt(&create_receipt)
        .expect("root blob ref")
        .expect("root blob");
    let root_bytes = source
        .store
        .read_file(root_blob.path.as_str())
        .expect("read root blob");
    let root_record: FeedbackRootRecord = serde_json::from_slice(&root_bytes).expect("root record");
    target
        .ingest_replicated_root_record(root_record.clone())
        .expect("ingest root");
    target
        .ingest_replicated_root_record(root_record)
        .expect("ingest root idempotent");

    let append_ts = now_plus(20);
    let append_expire = now_plus(60_000);
    let mut append_request = FeedbackAppendRequest {
        feedback_id: "fb-repl-1".to_string(),
        actor_public_key_hex: author_pubkey,
        submit_ip: "127.0.0.8".to_string(),
        content: "append payload".to_string(),
        nonce: "n-repl-append".to_string(),
        timestamp_ms: append_ts,
        expires_at_ms: append_expire,
        signature_hex: String::new(),
    };
    append_request.signature_hex =
        sign_feedback_append_request(&append_request, &hex::encode(author.to_bytes()))
            .expect("sign append");
    let append_receipt = source.append_feedback(append_request).expect("append");
    let append_blob = source
        .blob_ref_for_receipt(&append_receipt)
        .expect("append blob ref")
        .expect("append blob");
    let append_bytes = source
        .store
        .read_file(append_blob.path.as_str())
        .expect("read append blob");
    let append_record: FeedbackEventRecord =
        serde_json::from_slice(&append_bytes).expect("append record");
    target
        .ingest_replicated_event_record(append_record.clone())
        .expect("ingest append");
    target
        .ingest_replicated_event_record(append_record.clone())
        .expect("ingest append idempotent");

    drop(target);
    let target = FeedbackStore::new(
        LocalCasStore::new(&target_dir),
        FeedbackStoreConfig::default(),
    );

    // These metadata fields affect event_id, but not the author's signature.
    // Changing either must not turn an exact retry into a second public append.
    for change_ip in [false, true] {
        let mut replay = append_record.clone();
        if change_ip {
            replay.submit_ip = "127.0.0.99".to_string();
        } else {
            replay.created_at_ms = replay.created_at_ms.saturating_add(1);
        }
        let payload = FeedbackEventHashPayload {
            version: FEEDBACK_SIGNATURE_PAYLOAD_VERSION,
            action: replay.action.as_str(),
            feedback_id: replay.feedback_id.as_str(),
            actor_public_key_hex: replay.actor_public_key_hex.as_str(),
            submit_ip: replay.submit_ip.as_str(),
            content: replay.content.as_deref(),
            reason: replay.reason.as_deref(),
            nonce: replay.nonce.as_str(),
            timestamp_ms: replay.timestamp_ms,
            expires_at_ms: replay.expires_at_ms,
            signature_hex: replay.signature_hex.as_str(),
            created_at_ms: replay.created_at_ms,
        };
        replay.event_id = blake3_hex(&to_canonical_cbor(&payload).expect("event hash"));
        assert_ne!(replay.event_id, append_record.event_id);
        assert_eq!(replay.signature_hex, append_record.signature_hex);
        assert!(
            matches!(
                target.ingest_replicated_event_record(replay),
                Err(WorldError::DistributedValidationFailed { reason })
                    if reason.starts_with("replicated event nonce conflict")
            ),
            "unsigned metadata must not bypass consumed append nonce"
        );
    }
    target
        .ingest_replicated_event_record(append_record)
        .expect("original exact retry remains idempotent after rejected replays");

    let view = target
        .read_feedback_public("fb-repl-1")
        .expect("read target")
        .expect("target view");
    assert_eq!(view.append_events.len(), 1);
    assert_eq!(view.append_events[0].content, "append payload");

    let mut fresh_request = FeedbackAppendRequest {
        feedback_id: "fb-repl-1".to_string(),
        actor_public_key_hex: public_key_hex(&author),
        submit_ip: "127.0.0.8".to_string(),
        content: "fresh append payload".to_string(),
        nonce: "n-repl-fresh-append".to_string(),
        timestamp_ms: now_plus(0),
        expires_at_ms: now_plus(60_000),
        signature_hex: String::new(),
    };
    fresh_request.signature_hex =
        sign_feedback_append_request(&fresh_request, &hex::encode(author.to_bytes()))
            .expect("sign fresh append");
    let fresh_receipt = source.append_feedback(fresh_request).expect("fresh append");
    let fresh_blob = source
        .blob_ref_for_receipt(&fresh_receipt)
        .expect("fresh blob ref")
        .expect("fresh blob");
    let fresh_bytes = source
        .store
        .read_file(&fresh_blob.path)
        .expect("fresh bytes");
    let fresh_record = serde_json::from_slice(&fresh_bytes).expect("fresh record");
    target
        .ingest_replicated_event_record(fresh_record)
        .expect("different signed nonce remains accepted");
    let fresh_view = target
        .read_feedback_public("fb-repl-1")
        .expect("read fresh target")
        .expect("fresh target view");
    assert_eq!(fresh_view.append_events.len(), 2);

    let _ = fs::remove_dir_all(source_dir);
    let _ = fs::remove_dir_all(target_dir);
}

#[test]
fn feedback_replicated_ingest_rejects_event_id_conflict() {
    let source_dir = temp_dir("replicated-conflict-source");
    let target_dir = temp_dir("replicated-conflict-target");
    let source = FeedbackStore::new(
        LocalCasStore::new(&source_dir),
        FeedbackStoreConfig::default(),
    );
    let target = FeedbackStore::new(
        LocalCasStore::new(&target_dir),
        FeedbackStoreConfig::default(),
    );
    let author = signing_key(33);
    let author_pubkey = public_key_hex(&author);

    let mut create_request = FeedbackCreateRequest {
        feedback_id: "fb-repl-2".to_string(),
        author_public_key_hex: author_pubkey.clone(),
        submit_ip: "127.0.0.9".to_string(),
        category: "bug".to_string(),
        platform: "web".to_string(),
        game_version: "0.3.1".to_string(),
        content: "root".to_string(),
        attachments: vec![],
        nonce: "n-repl2-root".to_string(),
        timestamp_ms: now_plus(0),
        expires_at_ms: now_plus(60_000),
        signature_hex: String::new(),
    };
    create_request.signature_hex =
        sign_feedback_create_request(&create_request, &hex::encode(author.to_bytes()))
            .expect("sign create");
    let create_receipt = source.submit_feedback(create_request).expect("submit");
    let root_blob = source
        .blob_ref_for_receipt(&create_receipt)
        .expect("root blob ref")
        .expect("root blob");
    let root_record: FeedbackRootRecord = serde_json::from_slice(
        source
            .store
            .read_file(root_blob.path.as_str())
            .expect("read root blob")
            .as_slice(),
    )
    .expect("root record");
    target
        .ingest_replicated_root_record(root_record)
        .expect("ingest root");

    let mut append_request = FeedbackAppendRequest {
        feedback_id: "fb-repl-2".to_string(),
        actor_public_key_hex: author_pubkey,
        submit_ip: "127.0.0.9".to_string(),
        content: "append one".to_string(),
        nonce: "n-repl2-append".to_string(),
        timestamp_ms: now_plus(10),
        expires_at_ms: now_plus(60_000),
        signature_hex: String::new(),
    };
    append_request.signature_hex =
        sign_feedback_append_request(&append_request, &hex::encode(author.to_bytes()))
            .expect("sign append");
    let append_receipt = source.append_feedback(append_request).expect("append");
    let append_blob = source
        .blob_ref_for_receipt(&append_receipt)
        .expect("append blob ref")
        .expect("append blob");
    let mut append_record: FeedbackEventRecord = serde_json::from_slice(
        source
            .store
            .read_file(append_blob.path.as_str())
            .expect("read append blob")
            .as_slice(),
    )
    .expect("append record");
    target
        .ingest_replicated_event_record(append_record.clone())
        .expect("ingest append");

    append_record.content = Some("tampered".to_string());
    let conflict = target.ingest_replicated_event_record(append_record);
    assert!(matches!(
        conflict,
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let _ = fs::remove_dir_all(source_dir);
    let _ = fs::remove_dir_all(target_dir);
}

#[test]
fn feedback_rate_limit_groups_equivalent_public_keys_after_reopen() {
    assert_feedback_rate_limit_identity_aliases(false);
}

#[test]
fn feedback_rate_limit_groups_equivalent_ip_addresses_after_reopen() {
    assert_feedback_rate_limit_identity_aliases(true);
}

fn assert_feedback_rate_limit_identity_aliases(check_ip: bool) {
    let dir = temp_dir("rate-limit-identity-aliases");
    let config = FeedbackStoreConfig {
        max_actions_per_ip_window: if check_ip { 1 } else { 100 },
        max_actions_per_pubkey_window: if check_ip { 100 } else { 1 },
        ..FeedbackStoreConfig::default()
    };
    let author = signing_key(23);
    let key = public_key_hex(&author);
    assert_ne!(key, key.to_uppercase());
    let make_request = |id: &str, public_key: String, ip: &str| {
        let mut request = FeedbackCreateRequest {
            feedback_id: id.to_string(),
            author_public_key_hex: public_key,
            submit_ip: ip.to_string(),
            category: "bug".to_string(),
            platform: "web".to_string(),
            game_version: "0.2.1".to_string(),
            content: "identity accounting regression".to_string(),
            attachments: vec![],
            nonce: id.to_string(),
            timestamp_ms: now_plus(0),
            expires_at_ms: now_plus(60_000),
            signature_hex: String::new(),
        };
        let hash = feedback_create_content_hash(&request).expect("hash");
        request.signature_hex = sign_signature_hex(
            FeedbackSignedPayload::new(
                FeedbackActionKind::Create,
                request.feedback_id.as_str(),
                request.author_public_key_hex.as_str(),
                hash.as_str(),
                request.nonce.as_str(),
                request.timestamp_ms,
                request.expires_at_ms,
            ),
            &author,
        );
        request
    };
    let first = make_request(
        "identity-first",
        key.to_uppercase(),
        " 2001:0db8:0:0:0:0:0:1 ",
    );
    let store = FeedbackStore::new(LocalCasStore::new(&dir), config.clone());
    store
        .submit_feedback(first.clone())
        .expect("first signed request");
    let root_before = store
        .store
        .read_file(&feedback_root_path("identity-first"))
        .expect("root");
    let audit_files = store.store.list_files().expect("files");
    let audit_before: Vec<_> = audit_files
        .iter()
        .filter(|file| file.path.starts_with(&feedback_audit_prefix()))
        .map(|file| {
            (
                file.path.clone(),
                store.store.read_file(&file.path).expect("audit"),
            )
        })
        .collect();
    assert_eq!(audit_before.len(), 1);
    drop(store);
    let reopened = FeedbackStore::new(LocalCasStore::new(&dir), config);
    let result = reopened.submit_feedback(make_request("identity-second", key, "2001:db8::1"));
    match result {
        Err(WorldError::DistributedValidationFailed { reason }) => {
            let expected = if check_ip {
                "rate limit exceeded for ip="
            } else {
                "rate limit exceeded for pubkey="
            };
            assert!(reason.starts_with(expected), "{reason}");
        }
        other => panic!("expected identity rate limit rejection, got {other:?}"),
    }
    assert_eq!(
        reopened
            .store
            .read_file(&feedback_root_path("identity-first"))
            .expect("root"),
        root_before
    );
    for (path, bytes) in audit_before {
        assert_eq!(
            reopened.store.read_file(&path).expect("unchanged audit"),
            bytes
        );
    }
    let root = reopened
        .read_feedback_root("identity-first")
        .expect("stored root");
    assert_eq!(root.author_public_key_hex, first.author_public_key_hex);
    assert_eq!(root.submit_ip, first.submit_ip);
    assert!(
        reopened
            .store
            .stat_file(&feedback_root_path("identity-second"))
            .expect("stat")
            .is_none()
    );
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn feedback_rate_limit_keeps_distinct_identities_separate() {
    assert_ne!(
        rate_limit::rate_limit_ip_identity("2001:db8::1").expect("ip"),
        rate_limit::rate_limit_ip_identity("2001:db8::2").expect("ip")
    );
    assert_ne!(
        rate_limit::rate_limit_public_key_identity(&public_key_hex(&signing_key(23))).expect("key"),
        rate_limit::rate_limit_public_key_identity(&public_key_hex(&signing_key(24))).expect("key")
    );
}

#[test]
fn feedback_root_path_and_token_validation_reject_short_overlap_and_traversal() {
    assert!(!is_feedback_root_path("feedback/records/root.json"));
    assert!(!is_feedback_root_path("feedback/records//root.json"));
    assert!(!is_feedback_root_path("feedback/records/./root.json"));
    assert!(!is_feedback_root_path("feedback/records/../root.json"));
    assert!(!is_feedback_root_path("feedback/records/a/b/root.json"));
    assert!(!is_feedback_root_path("feedback/records/ fb-1/root.json"));
    assert!(!is_feedback_root_path("feedback/records/fb-1 /root.json"));
    assert!(!is_feedback_root_path("feedback/records/fb\0id/root.json"));
    assert!(!is_feedback_root_path("feedback/records/fb\nid/root.json"));
    assert!(is_feedback_root_path("feedback/records/fb-123/root.json"));

    assert!(extract_feedback_id_from_root_path("feedback/records/root.json").is_err());
    assert!(extract_feedback_id_from_root_path("feedback/records//root.json").is_err());
    assert!(extract_feedback_id_from_root_path("feedback/records/./root.json").is_err());
    assert!(extract_feedback_id_from_root_path("feedback/records/../root.json").is_err());
    assert_eq!(
        extract_feedback_id_from_root_path("feedback/records/fb-123/root.json").expect("valid id"),
        "fb-123"
    );

    for bad in [".", "..", " fb-1", "fb-1 ", "fb\0id", "fb\nid"] {
        assert!(
            validate_token(bad, "feedback_id").is_err(),
            "expected invalid token {bad:?} to be rejected"
        );
    }
}

#[test]
fn validate_signed_request_timestamps_rejects_i64_min_drift_and_negative_skew_budget() {
    let extreme_err =
        validation::validate_signed_request_timestamps(i64::MAX, i64::MAX, -1, 60_000)
            .expect_err("extreme timestamp drift must not wrap or panic");
    assert!(matches!(
        extreme_err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason.contains("signed request clock skew too large")
    ));

    let neg_budget_err = validation::validate_signed_request_timestamps(1_000, 2_000, 1_000, -1)
        .expect_err("negative max_clock_skew_ms must fail closed");
    assert!(matches!(
        neg_budget_err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason == "invalid max_clock_skew_ms: -1"
    ));
}

#[test]
fn verify_signed_request_rejects_weak_ed25519_public_key() {
    let mut weak_key_bytes = [0_u8; 32];
    weak_key_bytes[0] = 1;
    let weak_key_hex = hex::encode(weak_key_bytes);
    let sig_hex = "00".repeat(64);
    let content_hash = "00".repeat(32);
    let payload = FeedbackSignedPayload {
        version: 1,
        action: "create",
        feedback_id: "fb-weak",
        actor_public_key_hex: weak_key_hex.as_str(),
        content_hash: content_hash.as_str(),
        nonce: "nonce-weak-1",
        timestamp_ms: 1_000,
        expires_at_ms: 61_000,
    };
    let err = validation::verify_signed_request(payload, sig_hex.as_str())
        .expect_err("weak feedback public key must fail closed");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason == "weak feedback Ed25519 public key"
    ));
}

#[test]
fn verify_signed_request_enforces_strict_ed25519_verification() {
    let signing_key = SigningKey::from_bytes(&[19_u8; 32]);
    let actor_pub = hex::encode(signing_key.verifying_key().to_bytes());
    let content_hash = "ab".repeat(32);
    let payload = FeedbackSignedPayload {
        version: 1,
        action: "create",
        feedback_id: "fb-strict-1",
        actor_public_key_hex: actor_pub.as_str(),
        content_hash: content_hash.as_str(),
        nonce: "nonce-strict-1",
        timestamp_ms: 1_000,
        expires_at_ms: 61_000,
    };
    let payload_bytes = to_canonical_cbor(&payload).expect("encode signed feedback payload");
    let valid_sig = signing_key.sign(payload_bytes.as_slice());
    let valid_sig_hex = hex::encode(valid_sig.to_bytes());
    validation::verify_signed_request(
        FeedbackSignedPayload {
            version: 1,
            action: "create",
            feedback_id: "fb-strict-1",
            actor_public_key_hex: actor_pub.as_str(),
            content_hash: content_hash.as_str(),
            nonce: "nonce-strict-1",
            timestamp_ms: 1_000,
            expires_at_ms: 61_000,
        },
        valid_sig_hex.as_str(),
    )
    .expect("canonical feedback signature must pass strict verification");

    let mut bad_sig = valid_sig.to_bytes();
    bad_sig[..32].fill(0);
    bad_sig[0] = 1;
    let bad_sig_hex = hex::encode(bad_sig);
    let err = validation::verify_signed_request(
        FeedbackSignedPayload {
            version: 1,
            action: "create",
            feedback_id: "fb-strict-1",
            actor_public_key_hex: actor_pub.as_str(),
            content_hash: content_hash.as_str(),
            nonce: "nonce-strict-1",
            timestamp_ms: 1_000,
            expires_at_ms: 61_000,
        },
        bad_sig_hex.as_str(),
    )
    .expect_err("small-order R feedback signature must fail strict verification");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason.starts_with("feedback signature verify failed: ")
    ));
}

#[path = "nonce_identity_tests.rs"]
mod nonce_identity;
