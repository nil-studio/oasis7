#![cfg(any(
    feature = "test-support",
    feature = "test_tier_required",
    feature = "test_tier_full"
))]

#[path = "../common/mod.rs"]
mod common;

use oasis7_agent_api::world_action::GeoPos;
use oasis7_runtime::{
    Action, CapabilityGrant, Manifest, ModuleAbiContract, ModuleActivation, ModuleChangeSet,
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSubscription, PolicySet,
    ProposalDecision, World, WorldEventBody,
};
use oasis7_wasm_abi::{ModuleEmit, ModuleOutput};
use oasis7_wasm_executor::FixedSandbox;
use serde_json::json;
use sha2::{Digest, Sha256};

#[cfg(feature = "test_tier_full")]
use oasis7_runtime::{ModuleSubscriptionStage, WorldError};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn build_filter_world_and_changes(
    wasm_bytes: &[u8],
    module_id: &str,
    name: &str,
    subscription: ModuleSubscription,
) -> (World, ModuleChangeSet) {
    let mut world = World::new();
    world.set_policy(PolicySet::allow_all());
    world.add_capability(CapabilityGrant::allow_all("cap.module"));

    let wasm_hash = sha256_hex(wasm_bytes);
    world
        .register_module_artifact(wasm_hash.clone(), wasm_bytes)
        .unwrap();

    let module_manifest = ModuleManifest {
        module_id: module_id.to_string(),
        name: name.to_string(),
        version: "0.1.0".to_string(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["call".to_string()],
        subscriptions: vec![subscription],
        required_caps: Vec::new(),
        artifact_identity: Some(common::signed_test_artifact_identity(wasm_hash.as_str())),
        limits: ModuleLimits {
            max_mem_bytes: 1024,
            max_gas: 10_000,
            max_call_rate: 1,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 1,
        },
    };

    let changes = ModuleChangeSet {
        register: vec![module_manifest.clone()],
        activate: vec![ModuleActivation {
            module_id: module_manifest.module_id,
            version: module_manifest.version,
        }],
        ..ModuleChangeSet::default()
    };
    (world, changes)
}

fn propose_module_changes(world: &mut World, changes: &ModuleChangeSet) -> u64 {
    let mut content = serde_json::Map::new();
    content.insert(
        "module_changes".to_string(),
        serde_json::to_value(changes).unwrap(),
    );
    let manifest = Manifest {
        version: 2,
        content: serde_json::Value::Object(content),
    };
    world.propose_manifest_update(manifest, "alice").unwrap()
}

fn apply_module_changes(world: &mut World, changes: ModuleChangeSet) {
    let proposal_id = propose_module_changes(world, &changes);
    world.shadow_proposal(proposal_id).unwrap();
    world
        .approve_proposal(proposal_id, "bob", ProposalDecision::Approve)
        .unwrap();
    world.apply_proposal(proposal_id).unwrap();
}

fn pos(x: i64, y: i64) -> GeoPos {
    GeoPos {
        x_cm: x,
        y_cm: y,
        z_cm: 0,
    }
}

fn assert_single_filtered_emit(
    wasm_bytes: &[u8],
    module_id: &str,
    name: &str,
    subscription: ModuleSubscription,
    keep_agent: (&str, GeoPos),
    skip_agent: (&str, GeoPos),
    emit_kind: &str,
) {
    let (mut world, changes) =
        build_filter_world_and_changes(wasm_bytes, module_id, name, subscription);
    apply_module_changes(&mut world, changes);

    world.submit_action(Action::RegisterAgent {
        agent_id: keep_agent.0.to_string(),
        pos: keep_agent.1,
    });
    world.submit_action(Action::RegisterAgent {
        agent_id: skip_agent.0.to_string(),
        pos: skip_agent.1,
    });

    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: emit_kind.to_string(),
            payload: json!({"agent": keep_agent.0}),
        }],
        tick_lifecycle: None,
        output_bytes: 64,
    };
    let mut sandbox = FixedSandbox::succeed(output);
    world.step_with_modules(&mut sandbox).unwrap();

    let emit_count = world
        .journal()
        .events
        .iter()
        .filter(|event| matches!(event.body, WorldEventBody::ModuleEmitted(_)))
        .count();
    assert_eq!(emit_count, 1, "expected exactly 1 emit for {module_id}");
}

#[test]
fn module_subscription_event_filters_by_agent_id() {
    assert_single_filtered_emit(
        b"module-filter-event",
        "m.filter.event",
        "FilterEvent",
        ModuleSubscription {
            event_kinds: vec!["domain.agent_registered".to_string()],
            action_kinds: Vec::new(),
            stage: None,
            filters: Some(json!({
                "event": [
                    {"path": "/body/payload/data/agent_id", "eq": "agent-keep"}
                ]
            })),
        },
        ("agent-keep", pos(0, 0)),
        ("agent-skip", pos(1, 1)),
        "Hit",
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn module_subscription_action_any_range_and_regex_filters_match() {
    let cases = [
        (
            b"module-filter-action".as_slice(),
            "m.filter.action",
            "FilterAction",
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.register_agent".to_string()],
                stage: None,
                filters: Some(json!({
                    "action": [
                        {"path": "/action/data/agent_id", "eq": "agent-keep"}
                    ]
                })),
            },
            ("agent-keep", pos(0, 0)),
            ("agent-skip", pos(1, 1)),
            "ActionSeen",
        ),
        (
            b"module-filter-any".as_slice(),
            "m.filter.any",
            "FilterAny",
            ModuleSubscription {
                event_kinds: vec!["domain.agent_registered".to_string()],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: Some(json!({
                    "event": {
                        "any": [
                            {"path": "/body/payload/data/agent_id", "eq": "agent-keep"}
                        ]
                    }
                })),
            },
            ("agent-keep", pos(0, 0)),
            ("agent-skip", pos(1, 1)),
            "Hit",
        ),
        (
            b"module-filter-range".as_slice(),
            "m.filter.range",
            "FilterRange",
            ModuleSubscription {
                event_kinds: vec!["domain.agent_registered".to_string()],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: Some(json!({
                    "event": {
                        "all": [
                            {"path": "/body/payload/data/pos/x_cm", "gte": 0},
                            {"path": "/body/payload/data/pos/x_cm", "lt": 10}
                        ]
                    }
                })),
            },
            ("agent-in", pos(5, 0)),
            ("agent-out", pos(-5, 0)),
            "Hit",
        ),
        (
            b"module-filter-regex".as_slice(),
            "m.filter.regex",
            "FilterRegex",
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.register_agent".to_string()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: Some(json!({
                    "action": {
                        "all": [
                            {"path": "/action/data/agent_id", "re": "^agent-[0-9]+$"}
                        ]
                    }
                })),
            },
            ("agent-123", pos(0, 0)),
            ("agent-x", pos(1, 1)),
            "ActionSeen",
        ),
    ];

    for (wasm_bytes, module_id, name, subscription, keep_agent, skip_agent, emit_kind) in cases {
        assert_single_filtered_emit(
            wasm_bytes,
            module_id,
            name,
            subscription,
            keep_agent,
            skip_agent,
            emit_kind,
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn module_subscription_rejects_invalid_filter_and_stage_combinations() {
    let cases = [
        (
            b"module-filter-invalid".as_slice(),
            "m.filter.invalid",
            "FilterInvalid",
            ModuleSubscription {
                event_kinds: vec!["domain.agent_registered".to_string()],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: Some(json!({
                    "event": [
                        {"path": "body/payload/data/agent_id", "eq": "agent-1"}
                    ]
                })),
            },
        ),
        (
            b"module-filter-mixed".as_slice(),
            "m.filter.mixed",
            "FilterMixed",
            ModuleSubscription {
                event_kinds: vec!["domain.agent_registered".to_string()],
                action_kinds: vec!["action.register_agent".to_string()],
                stage: None,
                filters: None,
            },
        ),
        (
            b"module-filter-action-post-event".as_slice(),
            "m.filter.action.post",
            "FilterActionPost",
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.register_agent".to_string()],
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
        ),
    ];

    for (wasm_bytes, module_id, name, subscription) in cases {
        let (mut world, changes) =
            build_filter_world_and_changes(wasm_bytes, module_id, name, subscription);
        let proposal_id = propose_module_changes(&mut world, &changes);
        let err = world.shadow_proposal(proposal_id).unwrap_err();
        assert!(
            matches!(err, WorldError::ModuleChangeInvalid { .. }),
            "expected ModuleChangeInvalid for {module_id}, got {err:?}"
        );
    }
}
