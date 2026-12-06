//! Shared finalized-authority World/artifact and provider-invocation fixtures.

use super::super::*;
use super::capability_grant_v2::*;
use super::pos;
use crate::CapabilityInvocationContext;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{
    CapabilityCatalogSnapshot, CapabilityGrantV2, CapabilityPresenter, ModuleCommandDeclaration,
    ModuleSchemaDeclarations,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Authority and finality are installed before the command grant; the
/// host-bound invocation is persisted so a strict provider caller can
/// discover a subject/session without fabricating grant fields.
pub(super) fn fixture_world_with_provider_invocation() -> (
    World,
    CapabilityGrantV2,
    CapabilityCatalogSnapshot,
    CapabilityInvocationContext,
) {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({
        "grant_nonce": "provider-fixture-command",
    })));
    world
        .register_capability_grant_v2(grant.clone())
        .expect("register finalized provider command grant");
    let presenter = CapabilityPresenter {
        presenter_id: PRESENTER_ID.to_string(),
        presenter_kind: "provider".to_string(),
        session_id: Some("provider-session-fixture".to_string()),
        attestation_ref: None,
    };
    let (catalog, invocation) = world
        .capability_context_for_agent(SUBJECT_ID, presenter, "provider-fixture-response")
        .expect("derive provider capability context from finalized World");
    world
        .install_capability_invocation_context(invocation.clone())
        .expect("persist provider invocation context");
    (world, grant, catalog, invocation)
}

fn activate_module_for_test(world: &mut World, manifest: ModuleManifest) {
    let changes = ModuleChangeSet {
        register: vec![manifest.clone()],
        activate: vec![ModuleActivation {
            module_id: manifest.module_id.clone(),
            version: manifest.version.clone(),
        }],
        ..ModuleChangeSet::default()
    };
    let mut content = serde_json::Map::new();
    content.insert(
        "module_changes".to_string(),
        serde_json::to_value(changes).expect("serialize module activation"),
    );
    let proposal = world
        .propose_manifest_update(
            Manifest {
                version: world.manifest().version.saturating_add(1),
                content: Value::Object(content),
            },
            "tester",
        )
        .expect("propose module activation");
    world
        .shadow_proposal(proposal)
        .expect("shadow module activation");
    world
        .approve_proposal(proposal, "tester", ProposalDecision::Approve)
        .expect("approve module activation");
    world
        .apply_proposal(proposal)
        .expect("apply module activation");
}

fn install_test_capability_authority(world: &mut World, revoked_grant_ids: BTreeSet<String>) {
    install_test_capability_authority_with_metadata(
        world,
        revoked_grant_ids,
        "finality-9",
        BRANCH_ID,
        "block-hash-4",
        3,
        9,
        false,
    )
    .expect("register governed capability issuer");
}

pub(super) fn fixture_world_with_artifact(
    revoked_grant_ids: BTreeSet<String>,
    budget_units: i64,
    effect_grant: CapabilityGrantV2,
    wasm_bytes: &[u8],
) -> World {
    let mut world = World::new();
    world.set_policy(PolicySet::allow_all());
    world.submit_action(Action::RegisterAgent {
        agent_id: SUBJECT_ID.to_string(),
        pos: pos(0, 0),
    });
    world
        .step()
        .expect("register trusted capability subject agent");
    world
        .install_capability_agent_identity(SUBJECT_ID, "owner-7", 1)
        .expect("bind trusted capability subject identity");
    let wasm_hash = util::sha256_hex(wasm_bytes);
    world
        .register_module_artifact(wasm_hash.clone(), wasm_bytes)
        .expect("register active test module artifact");
    install_test_capability_authority(&mut world, revoked_grant_ids);
    world
        .register_capability_grant_v2(effect_grant.clone())
        .expect("register durable signed effect grant");
    let manifest = ModuleManifest {
        module_id: MODULE_ID.to_string(),
        name: "CapabilityGrantV2 module".to_string(),
        version: MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::AgentInternal,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        exports: vec!["reduce".to_string()],
        subscriptions: Vec::new(),
        required_caps: vec![effect_grant.grant_id.clone()],
        abi_contract: ModuleAbiContract {
            declarations: ModuleSchemaDeclarations {
                commands: vec![ModuleCommandDeclaration {
                    namespace: "weather".to_string(),
                    name: "observe".to_string(),
                    schema_version: 1,
                    schema_hash: SCHEMA_HASH.to_string(),
                    max_payload_bytes: 128,
                }],
            },
            ..ModuleAbiContract::default()
        },
        artifact_identity: Some(super::signed_test_artifact_identity(&wasm_hash)),
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 100_000,
            max_call_rate: 100,
            max_output_bytes: 4 * 1024,
            max_effects: 4,
            max_emits: 4,
        },
    };
    activate_module_for_test(&mut world, manifest.clone());
    world
        .set_agent_resource_balance(SUBJECT_ID, ResourceKind::Electricity, 128)
        .expect("seed module installer electricity");
    world.submit_action(Action::InstallModuleFromArtifact {
        installer_agent_id: SUBJECT_ID.to_string(),
        manifest: manifest.clone(),
        activate: true,
    });
    world.step().expect("install live trusted module instance");
    let grant = signed_grant(grant_json(json!({})));
    world
        .install_capability_budget_account(CapabilityBudgetAccount {
            subject: grant.subject,
            grant_id: grant.grant_id,
            remaining_units: budget_units,
            reserved_units: 0,
            spent_units: 0,
        })
        .expect("install durable capability budget");
    world
}
