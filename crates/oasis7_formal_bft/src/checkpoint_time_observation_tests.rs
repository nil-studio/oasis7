//! Signed protocol fixtures only: no protected clock or production authority.
use super::*;
use crate::checkpoint_issuer_status::{
    AuthenticatedBftCheckpointIssuerStatusV1, BftCheckpointIssuerRevocationV1,
    BftCheckpointIssuerStatusBodyV1,
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;

fn h(byte: u8) -> String {
    hex::encode([byte; 32])
}
fn key(byte: u8) -> SigningKey {
    SigningKey::from_bytes(&[byte; 32])
}
fn public(byte: u8) -> String {
    hex::encode(key(byte).verifying_key().to_bytes())
}
fn digest(suffix: &str, value: &impl Serialize) -> String {
    domain_digest(
        &format!("oasis7.bft.checkpoint-renewal.v1.{suffix}"),
        &canonical_bytes(value, 65_536, "fixture").unwrap(),
    )
}
fn signed(suffix: &str, body: &impl Serialize, seed: u8) -> Vec<u8> {
    let message = hex::decode(digest(suffix, body)).unwrap();
    canonical_bytes(
        &json!({"body": body, "signature_hex": hex::encode(key(seed).sign(&message).to_bytes())}),
        65_536,
        "fixture",
    )
    .unwrap()
}
fn policy() -> BftCheckpointTrustPolicyV1 {
    let origin = json!({
        "formal_world":{"world_id":"w","chain_id":"c","genesis_digest":h(1)},
        "bft_scope":{"world_id":"w","chain_id":"c","genesis_hash":h(2)},
        "original_c0_checkpoint_digest":h(3),"initial_activation_digest":h(4),
        "handoff_head":{"position":7,"record_id":h(5)},
        "handoff_target_digest":h(6),"handoff_activation_digest":h(7),
        "handoff_raw_snapshot_root":h(8),
    });
    let security = json!({
        "schema_version":1,"profile":"independent-absolute-bound-v1",
        "origin_digest":digest("origin",&origin),
        "old_key_constraints_digest":blake3::hash(b"old").to_hex().to_string(),
        "stake_constraints_digest":blake3::hash(b"stake").to_hex().to_string(),
        "security_not_before_unix_ms":10,"absolute_safe_until_unix_ms":90,
    });
    let clock = json!({
        "schema_version":1,"profile":"bounded-utc-observation-v1",
        "time_source_id":"clock","time_key_id":"clock-key","time_public_key":public(119),
        "time_key_not_before_unix_ms":10,"time_key_expires_at_unix_ms":100,
        "max_clock_uncertainty_ms":5,"max_observation_elapsed_ms":5,
        "elapsed_profile":"protected-elapsed-upper-bound-v1",
    });
    serde_json::from_value(json!({
        "schema_version":1,"profile":"bft","profile_version":1,"wire_version":3,
        "origin":origin,"policy_id":"fixture","policy_version":1,"authorization_ref":"fixture",
        "renewal_root_public_key":public(118),"root_authorization_generation":1,
        "root_authorized_at_unix_ms":10,"root_not_before_unix_ms":10,
        "root_expires_at_unix_ms":100,"max_root_revocation_staleness_ms":90,
        "policy_not_before_unix_ms":10,"policy_expires_at_unix_ms":100,
        "purpose":"bft-checkpoint-renewal-v1",
        "issuer_keys":[{"issuer_id":"issuer","key_id":"issuer-key","public_key":public(117),
            "issuer_generation":1,"not_before_unix_ms":10,"expires_at_unix_ms":100}],
        "threshold":1,"security_policy":security,
        "security_assumptions_digest":digest("security-policy",&security),
        "max_checkpoint_validity_ms":50,"max_status_age_ms":5,
        "minimum_ledger_id":"fixture","max_head_observation_age_ms":5,
        "clock_profile":clock,"clock_profile_digest":digest("clock-profile",&clock),
        "max_issuer_keys":1,"max_status_bytes":65536,"max_time_evidence_bytes":65536,
        "max_update_proof_bytes":65536,"max_safety_evidence_bytes":65536,
        "max_update_decisions":16,"max_decision_archive_bytes":1048576,
    }))
    .unwrap()
}
fn body(policy: &BftCheckpointTrustPolicyV1) -> BftCheckpointTimeObservationBodyV1 {
    BftCheckpointTimeObservationBodyV1 {
        schema_version: 1,
        origin_digest: policy.origin.digest().unwrap(),
        policy_digest: policy.digest().unwrap(),
        clock_profile_digest: policy.clock_profile_digest.clone(),
        consumer_binding_digest: h(51),
        observation_nonce: h(52),
        clock_epoch: h(53),
        time_generation: 7,
        utc_earliest_unix_ms: 40,
        utc_latest_unix_ms: 42,
        time_source_id: "clock".into(),
        time_key_id: "clock-key".into(),
    }
}
fn challenge() -> BftCheckpointTimeChallengeV1 {
    BftCheckpointTimeChallengeV1 {
        consumer_binding_digest: h(51),
        observation_nonce: h(52),
        clock_epoch: h(53),
    }
}
fn status(policy: &BftCheckpointTrustPolicyV1) -> BftCheckpointIssuerStatusBodyV1 {
    BftCheckpointIssuerStatusBodyV1 {
        schema_version: 1,
        origin_digest: policy.origin.digest().unwrap(),
        policy_digest: policy.digest().unwrap(),
        root_authorization_generation: 1,
        status_sequence: 2,
        issued_at_unix_ms: 40,
        not_before_unix_ms: 40,
        expires_at_unix_ms: 46,
        policy_revoked: false,
        issuer_keys: vec![BftCheckpointIssuerRevocationV1 {
            key_id: "issuer-key".into(),
            issuer_generation: 1,
            revoked_at_unix_ms: None,
        }],
    }
}

#[test]
fn signed_clock_exact_retry_and_refusals() {
    let policy = policy();
    let pin = policy.digest().unwrap();
    let original = body(&policy);
    let bytes = signed("time-observation", &original, 119);
    let read = |bytes: &[u8]| {
        AuthenticatedBftCheckpointTimeObservationV1::decode(bytes, &policy, &pin, &challenge())
    };
    let observed = read(&bytes).unwrap();
    assert_eq!(observed.body(), &original);
    assert_eq!(
        observed.candidate_interval(None).unwrap_err(),
        "checkpoint protected elapsed continuity unavailable"
    );
    let mut sample = BftCheckpointTimeContinuityV1 {
        challenge: challenge(),
        elapsed_upper_ms: 3,
        utc_lower_floor_unix_ms: 41,
        previous_observation: Some(BftCheckpointPreviousObservationV1 {
            time_generation: 7,
            clock_epoch: h(53),
            observation_nonce: h(52),
            observation_digest: observed.digest().to_owned(),
        }),
    };
    let interval = observed.candidate_interval(Some(&sample)).unwrap();
    assert_eq!(
        (interval.earliest_unix_ms(), interval.latest_unix_ms()),
        (41, 45)
    );
    assert!(interval.within_window(41, 46));
    assert!(!interval.within_window(41, 45));
    sample.elapsed_upper_ms = 4;
    assert_eq!(
        observed.candidate_interval(Some(&sample)).unwrap_err(),
        "checkpoint UTC uncertainty or protected floor rejected"
    );
    sample.elapsed_upper_ms = 6;
    assert_eq!(
        observed.candidate_interval(Some(&sample)).unwrap_err(),
        "checkpoint time observation elapsed bound exceeded"
    );
    sample.elapsed_upper_ms = 3;
    sample.utc_lower_floor_unix_ms = 46;
    assert_eq!(
        observed.candidate_interval(Some(&sample)).unwrap_err(),
        "checkpoint UTC uncertainty or protected floor rejected"
    );
    sample.utc_lower_floor_unix_ms = 41;
    let previous = sample.previous_observation.as_mut().unwrap();
    previous.time_generation = 8;
    assert_eq!(
        observed.candidate_interval(Some(&sample)).unwrap_err(),
        "checkpoint time observation conflicts with protected history"
    );
    sample
        .previous_observation
        .as_mut()
        .unwrap()
        .time_generation = 7;
    sample
        .previous_observation
        .as_mut()
        .unwrap()
        .observation_digest = h(99);
    assert_eq!(
        observed.candidate_interval(Some(&sample)).unwrap_err(),
        "checkpoint time observation conflicts with protected history"
    );
    sample
        .previous_observation
        .as_mut()
        .unwrap()
        .observation_digest = observed.digest().to_owned();
    assert_eq!(
        observed.candidate_interval(Some(&sample)).unwrap(),
        interval
    );
    for (field, value) in [
        ("schema_version", json!(2)),
        ("origin_digest", json!(h(99))),
        ("policy_digest", json!(h(99))),
        ("clock_profile_digest", json!(h(99))),
        ("consumer_binding_digest", json!(h(99))),
        ("observation_nonce", json!(h(99))),
        ("clock_epoch", json!(h(99))),
        ("time_source_id", json!("other")),
        ("time_key_id", json!("other")),
        ("utc_earliest_unix_ms", json!(43)),
        ("utc_latest_unix_ms", json!(46)),
        ("utc_latest_unix_ms", json!(100)),
    ] {
        let mut changed = serde_json::to_value(&original).unwrap();
        changed[field] = value;
        let expected_err = if field.starts_with("utc_") {
            "checkpoint time observation exceeds source interval bounds"
        } else {
            "checkpoint time observation identity or challenge mismatch"
        };
        assert_eq!(
            read(&signed("time-observation", &changed, 119)).unwrap_err(),
            expected_err,
            "{field}"
        );
    }
    assert_eq!(
        read(&signed("time-observation", &original, 118)).unwrap_err(),
        "checkpoint time observation signature rejected"
    );
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(
        read(&trailing).unwrap_err(),
        "trailing checkpoint time observation bytes"
    );
    assert_eq!(
        read(&vec![0; 65_537]).unwrap_err(),
        "invalid bounded checkpoint time observation framing"
    );
    assert_eq!(read(&bytes).unwrap().digest(), observed.digest());
}

#[test]
fn issuer_status_elapsed_and_irreversible_revocation() {
    let policy = policy();
    let pin = policy.digest().unwrap();
    let observation = AuthenticatedBftCheckpointTimeObservationV1::decode(
        &signed("time-observation", &body(&policy), 119),
        &policy,
        &pin,
        &challenge(),
    )
    .unwrap();
    let read = |body: &BftCheckpointIssuerStatusBodyV1| {
        AuthenticatedBftCheckpointIssuerStatusV1::decode(
            &signed("issuer-status", body, 118),
            &policy,
            &pin,
        )
        .unwrap()
    };
    let original = status(&policy);
    let previous = read(&original);
    let sample = BftCheckpointTimeContinuityV1 {
        challenge: challenge(),
        elapsed_upper_ms: 3,
        utc_lower_floor_unix_ms: 41,
        previous_observation: None,
    };
    previous.check_predecessor(&read(&original)).unwrap();
    previous
        .check_candidate_window(&policy, &observation, Some(&sample))
        .unwrap();
    assert_eq!(
        previous
            .check_candidate_window(&policy, &observation, None)
            .unwrap_err(),
        "checkpoint protected elapsed continuity unavailable"
    );
    for (issued, expiry, expected_window_err) in [
        (
            40,
            45,
            "checkpoint signed observation outside issuer status window",
        ),
        (39, 46, "checkpoint issuer status exceeds maximum age"),
    ] {
        let mut altered = original.clone();
        altered.issued_at_unix_ms = issued;
        altered.expires_at_unix_ms = expiry;
        let changed = read(&altered);
        changed
            .check_signed_observation_window(&policy, &observation)
            .unwrap();
        assert_eq!(
            changed
                .check_candidate_window(&policy, &observation, Some(&sample))
                .unwrap_err(),
            expected_window_err
        );
        assert_eq!(
            changed.check_predecessor(&previous).unwrap_err(),
            "checkpoint issuer status sequence rollback or conflict"
        );
    }
    let mut successor = original.clone();
    successor.status_sequence = 3;
    successor.policy_revoked = true;
    successor.issuer_keys[0].revoked_at_unix_ms = Some(40);
    let revoked = read(&successor);
    revoked.check_predecessor(&previous).unwrap();
    assert_eq!(
        revoked
            .check_signed_observation_window(&policy, &observation)
            .unwrap_err(),
        "checkpoint issuer status policy revoked"
    );
    assert_eq!(
        previous.check_predecessor(&revoked).unwrap_err(),
        "checkpoint issuer status sequence rollback or conflict"
    );
    successor.status_sequence = 4;
    successor.policy_revoked = false;
    assert_eq!(
        read(&successor).check_predecessor(&revoked).unwrap_err(),
        "checkpoint issuer status cannot revive revoked policy"
    );
    successor.policy_revoked = true;
    successor.issuer_keys[0].revoked_at_unix_ms = None;
    assert_eq!(
        read(&successor).check_predecessor(&revoked).unwrap_err(),
        "checkpoint issuer status cannot revise a revoked key"
    );
    successor.issuer_keys[0].revoked_at_unix_ms = Some(39);
    assert_eq!(
        read(&successor).check_predecessor(&revoked).unwrap_err(),
        "checkpoint issuer status cannot revise a revoked key"
    );
    read(&original).check_predecessor(&previous).unwrap();
    read(&original)
        .check_candidate_window(&policy, &observation, Some(&sample))
        .unwrap();
}

#[test]
fn exact_safety_originals_and_capacity() {
    let policy = policy();
    let pin = policy.digest().unwrap();
    let check = |pin: &str, old: &[u8], stake: &[u8]| {
        policy.check_safety_constraint_originals(pin, old, stake)
    };
    check(&pin, b"old", b"stake").unwrap();
    for (old, stake, expected_sub) in [
        (b"".as_slice(), b"stake".as_slice(), "checkpoint safety"),
        (
            b"bad".as_slice(),
            b"stake".as_slice(),
            "checkpoint old key constraint original digest mismatch",
        ),
        (
            b"old".as_slice(),
            b"bad".as_slice(),
            "checkpoint stake constraint original digest mismatch",
        ),
        (
            b"old".as_slice(),
            vec![1; 65_536].as_slice(),
            "checkpoint safety",
        ),
    ] {
        let err = check(&pin, old, stake).unwrap_err();
        assert!(err.contains(expected_sub), "{err}");
    }
    assert_eq!(
        check(&h(99), b"old", b"stake").unwrap_err(),
        "checkpoint safety constraints policy differs from independent pin"
    );
    check(&pin, b"old", b"stake").unwrap();
}

#[test]
fn renewal_read_pins_original_predecessor_clock_and_safety_then_recovers() {
    use crate::checkpoint_renewal_read::PreparedBftCheckpointRenewalReadV1;

    let policy = policy();
    let pin = policy.digest().unwrap();
    let mut predecessor = status(&policy);
    predecessor.status_sequence = 1;
    predecessor.issued_at_unix_ms = 39;
    predecessor.not_before_unix_ms = 39;
    let previous_bytes = signed("issuer-status", &predecessor, 118);
    let previous_digest =
        AuthenticatedBftCheckpointIssuerStatusV1::decode(&previous_bytes, &policy, &pin)
            .unwrap()
            .digest()
            .to_owned();
    let mut current = status(&policy);
    current.status_sequence = 3;
    let current_bytes = signed("issuer-status", &current, 118);
    let time_bytes = signed("time-observation", &body(&policy), 119);
    let authenticated_time = AuthenticatedBftCheckpointTimeObservationV1::decode(
        &time_bytes,
        &policy,
        &pin,
        &challenge(),
    )
    .unwrap();
    let continuity = BftCheckpointTimeContinuityV1 {
        challenge: challenge(),
        elapsed_upper_ms: 3,
        utc_lower_floor_unix_ms: 41,
        previous_observation: Some(BftCheckpointPreviousObservationV1 {
            time_generation: 7,
            clock_epoch: h(53),
            observation_nonce: h(52),
            observation_digest: authenticated_time.digest().to_owned(),
        }),
    };
    let check = |old_bytes: &[u8],
                 old_digest: &str,
                 next_bytes: &[u8],
                 time: &[u8],
                 challenge: &BftCheckpointTimeChallengeV1,
                 continuation: Option<&BftCheckpointTimeContinuityV1>,
                 old_constraints: &[u8]| {
        PreparedBftCheckpointRenewalReadV1::verify(
            &policy,
            &pin,
            old_bytes,
            old_digest,
            next_bytes,
            time,
            challenge,
            continuation,
            old_constraints,
            b"stake",
        )
    };
    let prepared = check(
        &previous_bytes,
        &previous_digest,
        &current_bytes,
        &time_bytes,
        &challenge(),
        Some(&continuity),
        b"old",
    )
    .unwrap();
    assert_eq!(prepared.previous_status_digest(), previous_digest);
    assert_eq!(prepared.interval().earliest_unix_ms(), 41);
    assert_eq!(prepared.interval().latest_unix_ms(), 45);
    assert_eq!(prepared.time_digest(), authenticated_time.digest());
    // Idempotent cold re-read under the *same* independently pinned originals.
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &current_bytes,
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"old",
        )
        .unwrap()
        .status_digest(),
        prepared.status_digest()
    );

    assert_eq!(
        check(
            &previous_bytes,
            &h(99),
            &current_bytes,
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"old",
        )
        .unwrap_err(),
        "checkpoint predecessor differs from independent floor"
    );
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &current_bytes,
            &time_bytes,
            &challenge(),
            None,
            b"old",
        )
        .unwrap_err(),
        "checkpoint protected continuity is required"
    );
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &current_bytes,
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"modified",
        )
        .unwrap_err(),
        "checkpoint old key constraint original digest mismatch"
    );
    let mut wrong_challenge = challenge();
    wrong_challenge.observation_nonce = h(100);
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &current_bytes,
            &time_bytes,
            &wrong_challenge,
            Some(&continuity),
            b"old",
        )
        .unwrap_err(),
        "checkpoint time observation identity or challenge mismatch"
    );

    let mut rollback = current.clone();
    rollback.status_sequence = 0;
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &signed("issuer-status", &rollback, 118),
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"old",
        )
        .unwrap_err(),
        "checkpoint issuer status sequence rollback or conflict"
    );
    let mut revoked = current.clone();
    revoked.issuer_keys[0].revoked_at_unix_ms = Some(40);
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &signed("issuer-status", &revoked, 118),
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"old",
        )
        .unwrap_err(),
        "checkpoint issuer status has insufficient eligible keys"
    );
    let mut expired = current.clone();
    expired.expires_at_unix_ms = 45;
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &signed("issuer-status", &expired, 118),
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"old",
        )
        .unwrap_err(),
        "checkpoint signed observation outside issuer status window"
    );
    let mut missing_history = continuity.clone();
    missing_history.previous_observation = None;
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &current_bytes,
            &time_bytes,
            &challenge(),
            Some(&missing_history),
            b"old",
        )
        .unwrap_err(),
        "checkpoint renewal requires protected time history"
    );
    // A failed candidate is not retained as an authority: the original read
    // still works after a valid signed original and continuation are restored.
    assert_eq!(
        check(
            &previous_bytes,
            &previous_digest,
            &current_bytes,
            &time_bytes,
            &challenge(),
            Some(&continuity),
            b"old",
        )
        .unwrap()
        .status_digest(),
        prepared.status_digest()
    );
}

#[test]
fn checkpoint_trust_policy_rejects_whitespace_padded_control_char_and_weak_keys() {
    let weak_identity_hex = "01".to_string() + &"00".repeat(31);
    let mut weak_root_policy = policy();
    weak_root_policy.renewal_root_public_key = weak_identity_hex.clone();
    assert_eq!(
        weak_root_policy.validate_configuration().unwrap_err(),
        "weak renewal public key"
    );

    let mut weak_clock_policy = policy();
    weak_clock_policy.clock_profile.time_public_key = weak_identity_hex;
    assert_eq!(
        weak_clock_policy.validate_configuration().unwrap_err(),
        "weak renewal public key"
    );

    let mut blank_id = policy();
    blank_id.policy_id = "   ".into();
    assert_eq!(
        blank_id.validate_configuration().unwrap_err(),
        "renewal ID must not be empty"
    );

    for bad in [
        " fixture",
        "fixture ",
        "fix\0ture",
        "fix\nture",
        "fix\x1bture",
    ] {
        let bad = bad
            .replace("\\0", "\0")
            .replace("\\n", "\n")
            .replace("\\x1b", "\x1b");
        let mut bad_policy = policy();
        bad_policy.policy_id = bad.clone();
        assert_eq!(
            bad_policy.validate_configuration().unwrap_err(),
            "renewal ID must not contain leading/trailing whitespace or control characters"
        );

        let mut bad_clock = policy();
        bad_clock.clock_profile.time_source_id = bad;
        assert_eq!(
            bad_clock.validate_configuration().unwrap_err(),
            "renewal ID must not contain leading/trailing whitespace or control characters"
        );
    }
}
