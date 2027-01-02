use super::*;
use crate::{
    Action, DomainEvent, Manifest, ModuleAbiContract, ModuleActivation, ModuleArtifactIdentity,
    ModuleChangeSet, ModuleKind, ModuleManifest, ModuleRole, ModuleSubscription, ProposalDecision,
    RejectReason, RuleVerdict, World, WorldEventBody,
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleLimits, ModuleOutput,
};
use std::collections::BTreeMap;

fn origin_pos(x_cm: i64) -> GeoPos {
    GeoPos {
        x_cm,
        y_cm: 0,
        z_cm: 0,
    }
}

fn signed_test_artifact_identity(wasm_hash: &str) -> ModuleArtifactIdentity {
    const SIGNER_NODE_ID: &str = "test.module.release.signer";
    let source_hash = crate::util::sha256_hex(format!("test-src:{wasm_hash}").as_bytes());
    let build_manifest_hash = crate::util::sha256_hex(b"test-build-manifest-v1");
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        wasm_hash,
        source_hash.as_str(),
        build_manifest_hash.as_str(),
        SIGNER_NODE_ID,
    );
    let seed = crate::util::sha256_hex(b"oasis7-test-module-artifact-signer-v1");
    let seed_bytes = hex::decode(seed).expect("decode test module signing seed");
    let private_key_bytes: [u8; 32] = seed_bytes
        .as_slice()
        .try_into()
        .expect("test module signing seed is 32 bytes");
    let signature = SigningKey::from_bytes(&private_key_bytes).sign(payload.as_slice());
    ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: SIGNER_NODE_ID.to_string(),
        signature_scheme: ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519.to_string(),
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(signature.to_bytes())
        ),
    }
}

#[derive(Clone, Default)]
struct RecordingRuleSandbox {
    outputs: BTreeMap<String, ModuleOutput>,
    calls: Vec<String>,
}

impl ModuleSandbox for RecordingRuleSandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        self.calls.push(request.module_id.clone());
        self.outputs
            .get(&request.module_id)
            .cloned()
            .ok_or_else(|| ModuleCallFailure {
                module_id: request.module_id.clone(),
                trace_id: request.trace_id.clone(),
                code: ModuleCallErrorCode::SandboxUnavailable,
                detail: "module output missing".to_string(),
            })
    }
}

fn assert_worlds_identical(candidate: &World, legacy: &World) {
    assert_eq!(candidate.state(), legacy.state(), "world state parity");
    assert_eq!(
        candidate.journal().events,
        legacy.journal().events,
        "world journal event parity"
    );
    assert_eq!(
        candidate.pending_actions_len(),
        legacy.pending_actions_len(),
        "pending action queue parity"
    );
}

fn seed_collector_world() -> (World, String, String) {
    let private_key = [83_u8; 32];
    let public_key = hex::encode(
        SigningKey::from_bytes(&private_key)
            .verifying_key()
            .to_bytes(),
    );
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "collector".to_string(),
        pos: origin_pos(0),
    });
    world.step().expect("register collector");
    world
        .set_agent_resource_balance("collector", ResourceKind::Electricity, 30)
        .expect("seed electricity");
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "collector".to_string(),
        player_id: "player-1".to_string(),
        public_key: Some(public_key.clone()),
        sybil_attestation: None,
    });
    world.step().expect("claim starter OC");
    (world, hex::encode(private_key), public_key)
}

fn install_pre_action_rule(world: &mut World, action_kind: &str, module_id: &str) {
    let wasm_bytes = format!("pipeline-rule-{module_id}").into_bytes();
    let wasm_hash = crate::util::sha256_hex(&wasm_bytes);
    world
        .register_module_artifact(wasm_hash.clone(), &wasm_bytes)
        .expect("register rule artifact");

    let manifest_entry = ModuleManifest {
        module_id: module_id.to_string(),
        name: format!("Rule-{module_id}"),
        version: "0.1.0".to_string(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Rule,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["call".to_string()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: Vec::new(),
            action_kinds: vec![action_kind.to_string()],
            stage: Some(ModuleSubscriptionStage::PreAction),
            filters: None,
        }],
        required_caps: Vec::new(),
        artifact_identity: Some(signed_test_artifact_identity(wasm_hash.as_str())),
        limits: ModuleLimits {
            max_mem_bytes: 1024,
            max_gas: 10_000,
            max_call_rate: 10,
            max_output_bytes: 2048,
            max_effects: 0,
            max_emits: 1,
        },
    };

    let changes = ModuleChangeSet {
        register: vec![manifest_entry.clone()],
        activate: vec![ModuleActivation {
            module_id: manifest_entry.module_id,
            version: manifest_entry.version,
        }],
        ..ModuleChangeSet::default()
    };
    let mut content = serde_json::Map::new();
    content.insert(
        "module_changes".to_string(),
        serde_json::to_value(&changes).expect("serialize module changes"),
    );
    let manifest = Manifest {
        version: 2,
        content: serde_json::Value::Object(content),
    };
    let proposal_id = world
        .propose_manifest_update(manifest, "alice")
        .expect("propose rule manifest");
    world.shadow_proposal(proposal_id).expect("shadow proposal");
    world
        .approve_proposal(proposal_id, "bob", ProposalDecision::Approve)
        .expect("approve proposal");
    world.apply_proposal(proposal_id).expect("apply proposal");
}

#[test]
fn ordinary_tick_pipeline_matches_step_inner_on_collect_data_exemplar_and_fifo() {
    let (mut legacy, private_key, public_key) = seed_collector_world();
    let valid_sig = oasis7_proto::collect_data_auth::sign_authorization(
        oasis7_proto::collect_data_auth::COLLECT_DATA_SUBMIT_OPERATION,
        5,
        9,
        "player-1",
        &public_key,
        1,
        &private_key,
    )
    .expect("sign collect_data");

    // Submit a FIFO batch mixing #8339 exemplar actions (valid unauthenticated,
    // valid authenticated, replay rejection, and move).
    for action in [
        Action::CollectData {
            collector_agent_id: "collector".to_string(),
            electricity_cost: 4,
            data_amount: 7,
        },
        Action::CollectDataAuthenticated {
            collector_agent_id: "collector".to_string(),
            electricity_cost: 5,
            data_amount: 9,
            player_id: "player-1".to_string(),
            public_key: public_key.clone(),
            nonce: 1,
            signature: valid_sig.clone(),
        },
        Action::CollectDataAuthenticated {
            collector_agent_id: "collector".to_string(),
            electricity_cost: 5,
            data_amount: 9,
            player_id: "player-1".to_string(),
            public_key,
            nonce: 1,
            signature: valid_sig,
        },
        Action::MoveAgent {
            agent_id: "collector".to_string(),
            to: origin_pos(100),
        },
    ] {
        legacy.submit_action(action);
    }

    let mut candidate = legacy.clone();
    legacy.step_inner().expect("legacy step_inner");
    candidate
        .run_ordinary_tick_pipeline()
        .expect("candidate ordinary pipeline");

    assert_worlds_identical(&candidate, &legacy);
    assert_eq!(
        candidate
            .agent_resource_balance("collector", ResourceKind::Data)
            .expect("data balance"),
        16
    );
}

#[test]
fn module_tick_pipeline_matches_legacy_on_rule_deny_and_modify_override() {
    let (mut base, _, _) = seed_collector_world();
    install_pre_action_rule(&mut base, "action.economy.collect_data", "m.rule.collect");

    // Case 1: RuleVerdict::Deny
    let mut deny_legacy = base.clone();
    let deny_action_id = deny_legacy.submit_action(Action::CollectData {
        collector_agent_id: "collector".to_string(),
        electricity_cost: 3,
        data_amount: 6,
    });
    let mut deny_candidate = deny_legacy.clone();

    let deny_output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![oasis7_wasm_abi::ModuleEmit {
            kind: "rule.decision".to_string(),
            payload: serde_json::json!({
                "action_id": deny_action_id,
                "verdict": "deny",
                "cost": { "entries": {} },
                "notes": ["denied_by_rule_module"]
            }),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let mut legacy_sb = RecordingRuleSandbox {
        outputs: BTreeMap::from([("m.rule.collect".to_string(), deny_output.clone())]),
        calls: Vec::new(),
    };
    let mut cand_sb = RecordingRuleSandbox {
        outputs: BTreeMap::from([("m.rule.collect".to_string(), deny_output)]),
        calls: Vec::new(),
    };
    let mut no_cp_legacy = |_w: &World| Ok(());
    let mut no_cp_cand = |_w: &World| Ok(());

    deny_legacy
        .step_with_modules_inner(&mut legacy_sb, &mut no_cp_legacy)
        .expect("legacy deny tick");
    deny_candidate.state.time =
        super::super::step_staged_clock::TickClockDelta::ordinary_after(deny_candidate.state.time)
            .time();
    deny_candidate
        .run_module_tick_pipeline(&mut cand_sb, None, false, &mut no_cp_cand)
        .expect("candidate deny tick");

    assert_worlds_identical(&deny_candidate, &deny_legacy);
    assert_eq!(cand_sb.calls, legacy_sb.calls);
    assert!(matches!(
        deny_candidate.journal().events.last().map(|e| &e.body),
        Some(WorldEventBody::Domain(DomainEvent::ActionRejected {
            reason: RejectReason::RuleDenied { notes },
            ..
        })) if notes.iter().any(|n| n == "denied_by_rule_module")
    ));

    // Case 2: RuleVerdict::Modify overrides the action and strips privileged envelope authority.
    let mut modify_legacy = base;
    let modify_action_id = modify_legacy.submit_action(Action::CollectData {
        collector_agent_id: "collector".to_string(),
        electricity_cost: 3,
        data_amount: 6,
    });
    let mut modify_candidate = modify_legacy.clone();

    let override_action = Action::CollectData {
        collector_agent_id: "collector".to_string(),
        electricity_cost: 2,
        data_amount: 4,
    };
    let modify_output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![oasis7_wasm_abi::ModuleEmit {
            kind: "rule.decision".to_string(),
            payload: serde_json::json!({
                "action_id": modify_action_id,
                "verdict": RuleVerdict::Modify,
                "override_action": override_action,
                "cost": { "entries": {} },
                "notes": ["modified_by_rule_module"]
            }),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let mut legacy_sb = RecordingRuleSandbox {
        outputs: BTreeMap::from([("m.rule.collect".to_string(), modify_output.clone())]),
        calls: Vec::new(),
    };
    let mut cand_sb = RecordingRuleSandbox {
        outputs: BTreeMap::from([("m.rule.collect".to_string(), modify_output)]),
        calls: Vec::new(),
    };

    modify_legacy
        .step_with_modules_inner(&mut legacy_sb, &mut no_cp_legacy)
        .expect("legacy modify tick");
    modify_candidate.state.time = super::super::step_staged_clock::TickClockDelta::ordinary_after(
        modify_candidate.state.time,
    )
    .time();
    modify_candidate
        .run_module_tick_pipeline(&mut cand_sb, None, false, &mut no_cp_cand)
        .expect("candidate modify tick");

    assert_worlds_identical(&modify_candidate, &modify_legacy);
    assert_eq!(cand_sb.calls, legacy_sb.calls);
    assert_eq!(
        modify_candidate
            .agent_resource_balance("collector", ResourceKind::Data)
            .expect("modified data balance"),
        4
    );
}

#[test]
fn module_tick_pipeline_resume_mode_skips_prologue_identically() {
    let (mut legacy, _, _) = seed_collector_world();
    // Queue an action that must NOT be consumed when resuming after product validation intent.
    legacy.submit_action(Action::CollectData {
        collector_agent_id: "collector".to_string(),
        electricity_cost: 5,
        data_amount: 10,
    });
    let mut candidate = legacy.clone();
    let mut legacy_sb = RecordingRuleSandbox::default();
    let mut cand_sb = RecordingRuleSandbox::default();
    let mut no_cp_legacy = |_w: &World| Ok(());
    let mut no_cp_cand = |_w: &World| Ok(());

    let context = RuntimeCommittedTickContext {
        height: legacy.state().time,
        slot: legacy.state().time,
        epoch: 0,
        node_block_hash: "block-resume-test".to_string(),
        action_root: "action-root-resume-test".to_string(),
        authority_node_id: "node-resume-test".to_string(),
        committed_at_unix_ms: 1_700_000_000_000,
    };

    legacy
        .step_with_modules_for_committed_context_inner(
            &mut legacy_sb,
            &context,
            true,
            &mut no_cp_legacy,
        )
        .expect("legacy resume tick");
    candidate
        .run_module_tick_pipeline(&mut cand_sb, Some(&context), true, &mut no_cp_cand)
        .expect("candidate resume tick");
    candidate.complete_bft_execution_step(&context);

    assert_worlds_identical(&candidate, &legacy);
    assert_eq!(candidate.pending_actions_len(), 1);
}
