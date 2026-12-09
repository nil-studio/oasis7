use super::*;
use crate::{Action, ActionEnvelope, CommittedRecipeOrigin};
use oasis7_agent_api::world_action::GovernanceAuthorizationV1;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::GameplaySubmissionOrigin;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn envelope(include_metadata: bool) -> ActionEnvelope {
    let governance_authorization = include_metadata.then(|| GovernanceAuthorizationV1 {
        schema_version: 1,
        world_id: "world-β".into(),
        chain_id: "chain-7".into(),
        genesis_digest: "a".repeat(64),
        parent_position: 19,
        parent_record_id: "parent-record".into(),
        parent_state_root: "b".repeat(64),
        policy_digest: "c".repeat(64),
        controller_account_id: "controller".into(),
        nonce: 23,
        valid_from_position: 17,
        valid_through_position: 29,
        signatures: BTreeMap::from([
            ("signer-a".into(), "signature-a".into()),
            ("signer-b".into(), "signature-b".into()),
        ]),
    });
    let committed_recipe_origin = include_metadata.then(|| CommittedRecipeOrigin {
        submission: GameplaySubmissionOrigin {
            verified_player_id: "player-δ".into(),
            public_key: "d".repeat(64),
            auth_nonce: 31,
            hosted_registration_nonce: Some("registration-42".into()),
            requester_agent_id: "agent-1".into(),
            factory_id: "factory-2".into(),
            recipe_id: "recipe-3".into(),
        },
        consensus_action_id: 37,
        consensus_submitter_player_id: "player-δ".into(),
        action_payload_hash: "e".repeat(64),
        committed_height: 41,
        action_root: "f".repeat(64),
    });
    ActionEnvelope {
        governance_authorization,
        committed_recipe_origin,
        id: 47,
        action: Action::WorldServiceIntent {
            request: json!({
                "request": {"method": "query", "locale": "界🦀"},
                "items": [null, true, 7, {"nested": ["x", "y", "z"]}],
            }),
        },
    }
}

fn work() -> CanonicalCborWorkV1 {
    crate::world::paged_actions::tests::work()
}

#[test]
fn complete_action_envelope_json_keeps_optional_authorization_and_recipe_metadata() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let envelope = envelope(true);
    let expected = serde_json::to_value(&envelope).unwrap();
    let mut quota = crate::world::paged_actions::tests::quota();
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
    let baseline = memory.used();

    let paid = action_envelope_json(&envelope, 8 << 20, &mut ctx).unwrap();

    assert_eq!(paid.value(), &expected);
    assert_eq!(
        paid.value()["governance_authorization"]["signatures"]["signer-a"],
        "signature-a"
    );
    assert_eq!(
        paid.value()["committed_recipe_origin"]["submission"]["verified_player_id"],
        "player-δ"
    );
    assert_eq!(memory.used(), baseline + paid._fee.bytes());
    drop(paid);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn complete_action_envelope_json_preserves_omitted_optional_metadata() {
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let envelope = envelope(false);
    let expected: Value = serde_json::to_value(&envelope).unwrap();
    let mut quota = crate::world::paged_actions::tests::quota();
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
    let baseline = memory.used();

    let paid = action_envelope_json(&envelope, 2 << 20, &mut ctx).unwrap();

    assert_eq!(paid.value(), &expected);
    assert!(paid.value().get("governance_authorization").is_none());
    assert!(paid.value().get("committed_recipe_origin").is_none());
    drop(paid);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn action_envelope_json_limits_and_reserves_before_value_construction() {
    let envelope = envelope(true);
    for (memory, maximum) in [
        (MemoryBudget::new(16 << 20, 0).unwrap(), 1),
        (MemoryBudget::new(4096, 0).unwrap(), 8 << 20),
    ] {
        let mut quota = crate::world::paged_actions::tests::quota();
        let cancel: fn() -> bool = || false;
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
        let baseline = memory.used();

        assert!(action_envelope_json(&envelope, maximum, &mut ctx).is_err());
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn material_action_json_uses_the_original_borrowed_ledger_display() {
    for id in [
        "a".to_owned(),
        "abc".to_owned(),
        "界🦀".to_owned(),
        "x".repeat(4096),
    ] {
        let mut source = envelope(false);
        source.action = Action::TransferMaterial {
            requester_agent_id: "actor".into(),
            from_ledger: crate::MaterialLedgerId::world(),
            to_ledger: crate::MaterialLedgerId::agent(id),
            kind: "ore".into(),
            amount: 3,
            distance_km: 1,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        };
        let expected = serde_json::to_value(&source).unwrap();
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut q = crate::world::paged_actions::tests::quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let paid = action_envelope_json(&source, 8 << 20, &mut ctx).unwrap();
        assert_eq!(paid.value(), &expected);
        assert_eq!(memory.used(), baseline + paid._fee.bytes());
        drop(paid);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
