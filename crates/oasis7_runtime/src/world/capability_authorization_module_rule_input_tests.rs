use super::*;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{Action, CommittedRecipeOrigin, GameplaySubmissionOrigin, World, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, GovernanceAuthorizationV1};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleContext, ModuleLimits, ModuleRole,
    ModuleStateUpdate,
};
use oasis7_world_state::util::{hash_json, to_canonical_cbor};
use std::collections::BTreeMap;

fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "rule-module".into(),
        name: "rule-module".into(),
        version: "rule-version".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "missing-rule-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    }
}

fn envelope() -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: Some(GovernanceAuthorizationV1 {
            schema_version: 1,
            world_id: "world-原始".into(),
            chain_id: "chain-原始".into(),
            genesis_digest: "genesis".into(),
            parent_position: 9,
            parent_record_id: "record".into(),
            parent_state_root: "state-root".into(),
            policy_digest: "policy".into(),
            controller_account_id: "controller".into(),
            nonce: 3,
            valid_from_position: 8,
            valid_through_position: 10,
            signatures: BTreeMap::from([("signer-原始".into(), "signature-原始".into())]),
        }),
        committed_recipe_origin: Some(CommittedRecipeOrigin {
            submission: GameplaySubmissionOrigin {
                verified_player_id: "player-原始".into(),
                public_key: "a".repeat(64),
                auth_nonce: 11,
                hosted_registration_nonce: Some("registration-原始".into()),
                requester_agent_id: "agent-原始".into(),
                factory_id: "factory-原始".into(),
                recipe_id: "recipe-原始".into(),
            },
            consensus_action_id: 12,
            consensus_submitter_player_id: "submitter-原始".into(),
            action_payload_hash: "b".repeat(64),
            committed_height: 13,
            action_root: "c".repeat(64),
        }),
        id: 42,
        action: Action::MoveAgent {
            agent_id: "builder-原始".into(),
            to: GeoPos::new(20, -3, 7),
        },
    }
}

fn owner(world: World, pages: &Pages) -> crate::world::paged_actions::PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

struct ExpectedHotMetadata<'a> {
    stage: ModuleSubscriptionStage,
    event: Option<&'a WorldEvent>,
    time: u64,
    journal_height: u64,
}

fn expected_hot_input(
    world: &World,
    manifest: &ModuleManifest,
    envelope: &ActionEnvelope,
    instance_id: &str,
    state: Option<Vec<u8>>,
    metadata: ExpectedHotMetadata<'_>,
) -> Vec<u8> {
    let ExpectedHotMetadata {
        stage,
        event,
        time,
        journal_height,
    } = metadata;
    let module_kind = match &manifest.kind {
        ModuleKind::Reducer => "reducer",
        ModuleKind::Pure => "pure",
    };
    let module_role = match manifest.role {
        ModuleRole::Rule => "rule",
        ModuleRole::Domain => "domain",
        ModuleRole::Gameplay => "gameplay",
        ModuleRole::Body => "body",
        ModuleRole::AgentInternal => "agent_internal",
    };
    let stage_label = match stage {
        ModuleSubscriptionStage::PreAction => "pre_action",
        ModuleSubscriptionStage::PostAction => "post_action",
        ModuleSubscriptionStage::PostEvent => "post_event",
        ModuleSubscriptionStage::Tick => "tick",
    };
    let trace_id = format!("action-{}-{instance_id}", envelope.id);
    let expected = ModuleCallInput {
        ctx: ModuleContext {
            v: "wasm-1".into(),
            module_id: manifest.module_id.clone(),
            trace_id,
            time,
            origin: ModuleCallOrigin {
                kind: "action".into(),
                id: envelope.id.to_string(),
            },
            caller: ModuleCallCaller::LegacyUnspecified,
            limits: manifest.limits.clone(),
            stage: Some(stage_label.into()),
            world_config_hash: Some(hash_json(&world.manifest).unwrap()),
            manifest_hash: Some(hash_json(manifest).unwrap()),
            journal_height: Some(journal_height),
            module_version: Some(manifest.version.clone()),
            module_kind: Some(module_kind.into()),
            module_role: Some(module_role.into()),
        },
        event: event.map(to_canonical_cbor).transpose().unwrap(),
        action: Some(to_canonical_cbor(envelope).unwrap()),
        state,
    };
    to_canonical_cbor(&expected).unwrap()
}

#[test]
fn paid_rule_post_action_preserves_event_and_pure_inputs_omit_reducer_state() {
    let mut world = World::new();
    world.state.time = 5;
    world
        .state
        .module_states
        .insert("pure-instance".into(), vec![4, 5]);
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(world, &pages);
    let base = owner_world(&owner);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let stage = TrustedCommandStage::new_indexed_at(base, 6, &backend).unwrap();
    let manifest = ModuleManifest {
        kind: ModuleKind::Pure,
        ..manifest()
    };
    let envelope = envelope();
    let event = WorldEvent {
        id: 88,
        time: 6,
        caused_by: None,
        body: WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "prior".into(),
            trace_id: "prior-trace".into(),
            state: vec![6, 7],
        }),
    };
    let (trace, input) = prepare_action_rule_input(
        &stage,
        &backend,
        RuleInputPrefix {
            world_manifest: &base.manifest,
            journal_height: 91,
        },
        RuleActionInputRequest {
            module_id: "rule-module",
            instance_id: "pure-instance",
            manifest: &manifest,
            envelope: &envelope,
            stage: ModuleSubscriptionStage::PostAction,
            result_event: Some(&event),
        },
        |_, _| panic!("pure rule must skip prior state"),
        1 << 20,
    )
    .unwrap();
    assert_eq!(trace.text(), "action-42-pure-instance");
    let decoded: ModuleCallInput = serde_cbor::from_slice(input.as_slice()).unwrap();
    let expected = expected_hot_input(
        base,
        &manifest,
        &envelope,
        "pure-instance",
        None,
        ExpectedHotMetadata {
            stage: ModuleSubscriptionStage::PostAction,
            event: Some(&event),
            time: 6,
            journal_height: 91,
        },
    );
    assert_eq!(input.as_slice(), expected);
    let expected_event = to_canonical_cbor(&event).unwrap();
    assert_eq!(decoded.event.as_deref(), Some(expected_event.as_slice()));
    assert!(decoded.state.is_none());
    backend.with_io(|_, _, _, ctx| assert!(!ctx.is_poisoned()));
    drop(input);
    drop(trace);
    drop(stage);
    backend.finish(1, 0).unwrap();
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_pre_action_prefers_the_current_reducer_stage_over_the_prior_prefix() {
    let mut world = World::new();
    world.state.time = 5;
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(world, &pages);
    let base = owner_world(&owner);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed_at(base, 6, &backend).unwrap();
    let manifest = manifest();
    let envelope = envelope();
    let key = "instance-缓冲";
    for expected_state in [vec![4, 5], vec![9, 8]] {
        if expected_state[0] == 9 {
            stage
                .append_event(WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                    module_id: key.into(),
                    trace_id: "earlier-stage".into(),
                    state: expected_state.clone(),
                }))
                .unwrap();
        }
        let prior_reads = std::cell::Cell::new(0);
        let (trace, input) = prepare_action_rule_input(
            &stage,
            &backend,
            RuleInputPrefix {
                world_manifest: &base.manifest,
                journal_height: 91,
            },
            RuleActionInputRequest {
                module_id: &manifest.module_id,
                instance_id: key,
                manifest: &manifest,
                envelope: &envelope,
                stage: ModuleSubscriptionStage::PreAction,
                result_event: None,
            },
            |id, ctx| {
                assert_eq!(id, key);
                prior_reads.set(prior_reads.get() + 1);
                ctx.charge_work(24, id.len() as u64)?;
                Ok(Some(&[4, 5]))
            },
            1 << 20,
        )
        .unwrap();
        assert_eq!(trace.text(), "action-42-instance-缓冲");
        assert_eq!(prior_reads.get(), usize::from(expected_state[0] == 4));
        assert_eq!(
            input.as_slice(),
            expected_hot_input(
                base,
                &manifest,
                &envelope,
                key,
                Some(expected_state),
                ExpectedHotMetadata {
                    stage: ModuleSubscriptionStage::PreAction,
                    event: None,
                    time: 6,
                    journal_height: 91,
                },
            ),
        );
    }
}
