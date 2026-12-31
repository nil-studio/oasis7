use super::*;

use super::super::distributed::ActionEnvelope;
use super::super::distributed_dht::InMemoryDht;
use super::super::pos::PosValidator;
use super::super::signature::{
    ED25519_SIGNATURE_V1_PREFIX, Ed25519SignatureSigner, HmacSha256Signer,
};
use oasis7_proto::distributed_dht::DistributedDht as _;

fn action(id: &str, ts: i64) -> ActionEnvelope {
    ActionEnvelope {
        world_id: "w1".to_string(),
        action_id: id.to_string(),
        actor_id: "agent-1".to_string(),
        action_kind: "move".to_string(),
        payload_cbor: vec![1, 2, 3],
        payload_hash: format!("payload-{id}"),
        nonce: 1,
        timestamp_ms: ts,
        intent_batch_hash: String::new(),
        idempotency_key: String::new(),
        zone_id: String::new(),
        signature: String::new(),
    }
}

fn test_pos_config() -> PosConsensusConfig {
    PosConsensusConfig::ethereum_like(vec![PosValidator {
        validator_id: "sequencer-1".to_string(),
        stake: 100,
    }])
}

fn signer() -> HmacSha256Signer {
    HmacSha256Signer::new(b"sequencer-test-key".to_vec()).expect("signer")
}

fn ed25519_signer() -> Ed25519SignatureSigner {
    let private_key_hex = hex::encode([11_u8; 32]);
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&[11_u8; 32]);
    let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
    Ed25519SignatureSigner::new(private_key_hex.as_str(), public_key_hex.as_str())
        .expect("ed25519 signer")
}

#[test]
fn sequencer_tick_commits_batch_and_publishes_head() {
    let mut loop_state =
        SequencerMainloop::new(SequencerMainloopConfig::default(), test_pos_config())
            .expect("create loop");
    let dht = InMemoryDht::new();

    assert!(loop_state.submit_action(action("a-1", 10)));

    let report = loop_state.tick(&dht, 100).expect("tick");
    assert_eq!(report.world_id, "w1");
    assert_eq!(report.node_id, "sequencer-1");
    assert_eq!(report.state, SequencerTickState::Committed);
    assert!(report.lease_granted);
    assert_eq!(report.height, Some(1));
    assert_eq!(report.slot, Some(0));
    assert!(report.batch_id.is_some());
    assert!(report.block_hash.is_some());
    assert_eq!(report.status, Some(PosConsensusStatus::Committed));

    let head = dht
        .get_world_head("w1")
        .expect("head query")
        .expect("head exists");
    assert_eq!(head.height, 1);
    assert_eq!(loop_state.next_height(), 2);
    assert_eq!(loop_state.next_slot(), 1);
}

#[test]
fn sequencer_tick_is_idle_without_actions() {
    let mut loop_state =
        SequencerMainloop::new(SequencerMainloopConfig::default(), test_pos_config())
            .expect("create loop");
    let dht = InMemoryDht::new();

    let report = loop_state.tick(&dht, 100).expect("tick");
    assert_eq!(report.state, SequencerTickState::Idle);
    assert_eq!(report.height, None);
    assert_eq!(loop_state.next_height(), 1);
    assert_eq!(loop_state.next_slot(), 0);
}

#[test]
fn sequencer_tick_rejects_slot_overflow_without_partial_state() {
    let mut loop_state =
        SequencerMainloop::new(SequencerMainloopConfig::default(), test_pos_config())
            .expect("create loop");
    let dht = InMemoryDht::new();
    loop_state.next_slot = u64::MAX;
    assert!(loop_state.submit_action(action("a-slot-overflow", 20)));

    let err = loop_state
        .tick(&dht, 100)
        .expect_err("slot overflow must fail");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { reason }
            if reason.contains("next_slot overflow")
    ));
    assert_eq!(loop_state.next_slot(), u64::MAX);
    assert_eq!(loop_state.next_height(), 1);
    assert_eq!(
        dht.get_world_head("w1").expect("head query"),
        None,
        "slot overflow should fail before proposal publish"
    );
}

#[test]
fn sequencer_tick_rejects_height_overflow_without_partial_state() {
    let mut loop_state =
        SequencerMainloop::new(SequencerMainloopConfig::default(), test_pos_config())
            .expect("create loop");
    let dht = InMemoryDht::new();
    loop_state.next_height = u64::MAX;
    loop_state.next_slot = 7;
    loop_state.prev_block_hash = "prev-hash".to_string();
    assert!(loop_state.submit_action(action("a-height-overflow", 21)));

    let err = loop_state
        .tick(&dht, 100)
        .expect_err("height overflow must fail");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { reason }
            if reason.contains("next_height overflow")
    ));
    assert_eq!(loop_state.next_height(), u64::MAX);
    assert_eq!(loop_state.next_slot(), 7);
    assert_eq!(loop_state.prev_block_hash, "prev-hash");
}

#[test]
fn submit_action_rejects_world_mismatch() {
    let mut loop_state =
        SequencerMainloop::new(SequencerMainloopConfig::default(), test_pos_config())
            .expect("create loop");

    let mut invalid = action("a-x", 1);
    invalid.world_id = "w2".to_string();

    assert!(!loop_state.submit_action(invalid));
    assert_eq!(loop_state.pending_actions(), 0);
}

#[test]
fn config_rejects_non_positive_lease_ttl() {
    let config = SequencerMainloopConfig {
        lease_ttl_ms: 0,
        ..SequencerMainloopConfig::default()
    };
    let result = SequencerMainloop::new(config, test_pos_config());
    assert!(matches!(
        result,
        Err(WorldError::DistributedValidationFailed { .. })
    ));
}

#[test]
fn submit_action_rejects_unsigned_when_signature_required() {
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        hmac_signer: Some(signer()),
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");

    let unsigned = action("a-unsigned", 11);
    assert!(!loop_state.submit_action(unsigned));
    assert_eq!(loop_state.pending_actions(), 0);
}

#[test]
fn submit_action_accepts_signed_when_signature_required() {
    let signer = signer();
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        hmac_signer: Some(signer.clone()),
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");

    let mut signed = action("a-signed", 12);
    signed.signature = signer.sign_action(&signed).expect("sign action");
    assert!(loop_state.submit_action(signed));
    assert_eq!(loop_state.pending_actions(), 1);
}

#[test]
fn submit_action_accepts_ed25519_signed_when_signature_required() {
    let signer = ed25519_signer();
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        accepted_action_signer_public_keys: vec![signer.public_key_hex().to_string()],
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");

    let mut signed = action("a-signed-ed25519", 13);
    signed.signature = signer.sign_action(&signed).expect("sign action");
    assert!(loop_state.submit_action(signed));
    assert_eq!(loop_state.pending_actions(), 1);
}

#[test]
fn submit_action_rejects_ed25519_signed_when_signer_not_allowed() {
    let signer = ed25519_signer();
    let unaccepted_signer_public_key = hex::encode([0x77_u8; 32]);
    assert_ne!(unaccepted_signer_public_key, signer.public_key_hex());
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        accepted_action_signer_public_keys: vec![unaccepted_signer_public_key],
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");

    let mut signed = action("a-signed-ed25519", 14);
    signed.signature = signer.sign_action(&signed).expect("sign action");
    assert!(!loop_state.submit_action(signed));
    assert_eq!(loop_state.pending_actions(), 0);
}

#[test]
fn submit_action_accepts_ed25519_signed_when_allowlist_key_is_uppercase() {
    let signer = ed25519_signer();
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        accepted_action_signer_public_keys: vec![signer.public_key_hex().to_uppercase()],
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");

    let mut signed = action("a-signed-ed25519-upper-allowlist", 15);
    signed.signature = signer.sign_action(&signed).expect("sign action");
    assert!(loop_state.submit_action(signed));
    assert_eq!(loop_state.pending_actions(), 1);
}

#[test]
fn submit_action_accepts_ed25519_signed_when_signature_public_key_is_uppercase() {
    let signer = ed25519_signer();
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        accepted_action_signer_public_keys: vec![signer.public_key_hex().to_string()],
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");

    let mut signed = action("a-signed-ed25519-upper-signature", 16);
    signed.signature = signer.sign_action(&signed).expect("sign action");
    let encoded = signed
        .signature
        .strip_prefix(ED25519_SIGNATURE_V1_PREFIX)
        .expect("ed25519 signature prefix");
    let (public_key_hex, signature_hex) = encoded
        .split_once(':')
        .expect("ed25519 signer and signature hex");
    signed.signature = format!(
        "{ED25519_SIGNATURE_V1_PREFIX}{}:{signature_hex}",
        public_key_hex.to_uppercase()
    );

    assert!(loop_state.submit_action(signed));
    assert_eq!(loop_state.pending_actions(), 1);
}

#[test]
fn sequencer_tick_signs_head_when_enabled() {
    let signer = signer();
    let config = SequencerMainloopConfig {
        sign_head: true,
        hmac_signer: Some(signer.clone()),
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");
    let dht = InMemoryDht::new();

    assert!(loop_state.submit_action(action("a-1", 10)));
    let report = loop_state.tick(&dht, 100).expect("tick");
    assert_eq!(report.state, SequencerTickState::Committed);

    let head = dht
        .get_world_head("w1")
        .expect("head query")
        .expect("head exists");
    assert!(!head.signature.is_empty());
    signer.verify_head(&head).expect("verify signed head");
}

#[test]
fn sequencer_tick_signs_head_with_ed25519_when_enabled() {
    let signer = ed25519_signer();
    let config = SequencerMainloopConfig {
        sign_head: true,
        ed25519_signer: Some(signer.clone()),
        ..SequencerMainloopConfig::default()
    };
    let mut loop_state = SequencerMainloop::new(config, test_pos_config()).expect("loop");
    let dht = InMemoryDht::new();

    assert!(loop_state.submit_action(action("a-1", 10)));
    let report = loop_state.tick(&dht, 100).expect("tick");
    assert_eq!(report.state, SequencerTickState::Committed);

    let head = dht
        .get_world_head("w1")
        .expect("head query")
        .expect("head exists");
    assert!(head.signature.starts_with(ED25519_SIGNATURE_V1_PREFIX));
    let signer_public_key = Ed25519SignatureSigner::verify_head(&head).expect("verify head");
    assert_eq!(signer_public_key, signer.public_key_hex());
}

#[test]
fn config_rejects_signature_requirements_without_signer() {
    let missing_action_signer = SequencerMainloopConfig {
        require_action_signature: true,
        hmac_signer: None,
        ..SequencerMainloopConfig::default()
    };
    assert!(matches!(
        SequencerMainloop::new(missing_action_signer, test_pos_config()),
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let missing_head_signer = SequencerMainloopConfig {
        sign_head: true,
        hmac_signer: None,
        ..SequencerMainloopConfig::default()
    };
    assert!(matches!(
        SequencerMainloop::new(missing_head_signer, test_pos_config()),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
}

#[test]
fn config_accepts_signature_requirements_with_ed25519_allowlist_only() {
    let signer = ed25519_signer();
    let config = SequencerMainloopConfig {
        require_action_signature: true,
        accepted_action_signer_public_keys: vec![signer.public_key_hex().to_string()],
        hmac_signer: None,
        ..SequencerMainloopConfig::default()
    };
    let loop_state = SequencerMainloop::new(config, test_pos_config());
    let _ = loop_state.expect("ed25519 allowlist config should initialize");
}

#[test]
fn config_rejects_invalid_action_signer_public_key_allowlist_entry() {
    let config = SequencerMainloopConfig {
        accepted_action_signer_public_keys: vec!["not-hex".to_string()],
        ..SequencerMainloopConfig::default()
    };
    let result = SequencerMainloop::new(config, test_pos_config());
    assert!(matches!(
        result,
        Err(WorldError::DistributedValidationFailed { reason })
            if reason.contains("accepted_action_signer_public_keys")
    ));
}

#[test]
fn config_rejects_duplicate_normalized_action_signer_public_keys() {
    let signer = ed25519_signer();
    let config = SequencerMainloopConfig {
        accepted_action_signer_public_keys: vec![
            signer.public_key_hex().to_string(),
            signer.public_key_hex().to_uppercase(),
        ],
        ..SequencerMainloopConfig::default()
    };
    let result = SequencerMainloop::new(config, test_pos_config());
    assert!(matches!(
        result,
        Err(WorldError::DistributedValidationFailed { reason })
            if reason.contains("duplicate signer public key")
    ));
}
