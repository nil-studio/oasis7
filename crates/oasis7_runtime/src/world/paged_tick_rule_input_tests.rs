use super::*;
use crate::world::capability_authorization_command_stage::{
    ModuleCallFailureForTarget, ModuleCallTarget, ModuleTraceOwner, ModuleVmFailureView,
    RawCommandWorker, TrustedCommandStage, execute_module_call_for_target,
    module_target::{PaidModuleCallTarget, PaidModuleSources},
};
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{
    Action, ActionEnvelope, CommittedRecipeOrigin, GameplaySubmissionOrigin, World, WorldEvent,
    WorldEventBody,
};
use oasis7_agent_api::world_action::{GeoPos, GovernanceAuthorizationV1};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallFailure, ModuleCallInput, ModuleCallOrigin, ModuleContext,
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSandbox, ModuleStateUpdate,
    ModuleSubscriptionStage,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::util::{hash_json, to_canonical_cbor};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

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

fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(std::path::Path::new(
            "/not-invoked-rule-input-worker",
        )),
        limits: WorkerLimitsV1 {
            address_space_bytes: 1 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: 1 << 20,
    }
}

struct MustNotCall;
impl ModuleSandbox for MustNotCall {
    fn call(
        &mut self,
        _: &oasis7_wasm_abi::ModuleCallRequest,
    ) -> Result<oasis7_wasm_abi::ModuleOutput, ModuleCallFailure> {
        panic!("missing artifact must fail before provider invocation");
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
fn paid_rule_input_preserves_full_envelope_reads_latest_reducer_state_and_enters_target() {
    let mut world = World::new();
    world.state.time = 17;
    world
        .state
        .module_states
        .insert("instance-原始".into(), vec![1, 2]);
    let manifest = manifest();
    let envelope = envelope();
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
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
    let mut stage = TrustedCommandStage::new_indexed(base, &backend)
        .unwrap()
        .at_ordinary_tick(crate::world::step_staged_clock::TickClockDelta::ordinary_after(17));

    let read_stock = |_: &str| -> Result<
        Option<&oasis7_agent_api::world_resource::ResourceStock>,
        PagedActionError,
    > {
        panic!("missing artifact must precede runtime stock access");
    };
    // A genuine indexed Stage event changes the canonical latest state before
    // the Rule input reads it. The producer must see the overlay, not base.
    {
        let mut target = PaidModuleCallTarget::new(
            &mut stage,
            &backend,
            PaidModuleSources {
                registry: &base.module_registry,
                world_manifest: &base.manifest,
                artifacts: &base.module_artifact_bytes,
                artifact_owners: &base.state.module_artifact_owners,
                capabilities: base.capabilities(),
                policies: base.policies(),
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
            1 << 20,
        )
        .unwrap();
        target
            .append_module_state_for_call("instance-原始", "prior-call", &[9, 8, 7])
            .unwrap();
    }
    let prepared = prepare_action_rule_input(
        &stage,
        &backend,
        &base.manifest,
        RuleActionInputRequest {
            module_id: "rule-module",
            instance_id: "instance-原始",
            manifest: &manifest,
            envelope: &envelope,
            stage: ModuleSubscriptionStage::PreAction,
            result_event: None,
        },
        1 << 20,
    )
    .unwrap();
    assert_eq!(prepared.0.text(), "action-42-instance-原始");
    let decoded: ModuleCallInput = serde_cbor::from_slice(prepared.1.as_slice()).unwrap();
    let expected = expected_hot_input(
        base,
        &manifest,
        &envelope,
        "instance-原始",
        Some(vec![9, 8, 7]),
        ExpectedHotMetadata {
            stage: ModuleSubscriptionStage::PreAction,
            event: None,
            time: 18,
            journal_height: base.journal.events.len() as u64 + 1,
        },
    );
    assert_eq!(prepared.1.as_slice(), expected);
    assert!(
        decoded
            .action
            .as_ref()
            .unwrap()
            .starts_with(&[0xd9, 0xd9, 0xf7])
    );
    let decoded_envelope: ActionEnvelope =
        serde_cbor::from_slice(decoded.action.as_ref().unwrap()).unwrap();
    assert_eq!(decoded_envelope, envelope);
    assert_eq!(decoded.ctx.origin.id, "42");
    assert_eq!(decoded.ctx.origin.kind, "action");
    assert_eq!(decoded.state.as_deref(), Some(&[9, 8, 7][..]));

    // Pass these exact paid owners into the actual indexed target. The
    // missing-artifact VM outcome confirms the target consumes the producer's
    // trace and input without invoking a provider or turning it fatal.
    let mut hot = World::new();
    let expected_failure = match execute_module_call_for_target(
        &mut hot,
        "rule-module",
        "instance-原始",
        &manifest,
        ModuleTraceOwner::Legacy("action-42-instance-原始".into()),
        expected,
        &mut MustNotCall,
    ) {
        Err(ModuleCallFailureForTarget::Vm(failure)) => failure,
        _ => panic!("Hot source must classify missing artifact as VM data"),
    };
    let cancelled = AtomicBool::new(false);
    let actual_failure = {
        let mut target = PaidModuleCallTarget::new(
            &mut stage,
            &backend,
            PaidModuleSources {
                registry: &base.module_registry,
                world_manifest: &base.manifest,
                artifacts: &base.module_artifact_bytes,
                artifact_owners: &base.state.module_artifact_owners,
                capabilities: base.capabilities(),
                policies: base.policies(),
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
            1 << 20,
        )
        .unwrap();
        match execute_module_call_for_target(
            &mut target,
            "rule-module",
            "instance-原始",
            &manifest,
            prepared.0,
            prepared.1,
            &mut worker(&cancelled),
        ) {
            Err(ModuleCallFailureForTarget::Vm(failure)) => failure,
            Err(ModuleCallFailureForTarget::Fatal(error)) => {
                panic!("missing artifact became fatal: {error:?}")
            }
            Ok(_) => panic!("missing artifact unexpectedly succeeded"),
        }
    };
    assert_eq!(actual_failure.failure(), &expected_failure);
    assert_eq!(
        stage.borrowed_module_state("instance-原始").unwrap(),
        Some(&[9, 8, 7][..])
    );
    assert_eq!(
        stage.journal_height_for_route(),
        base.journal.events.len() as u64 + 2
    );
    backend.with_io(|_, _, _, ctx| assert!(!ctx.is_poisoned()));

    drop(actual_failure);
    drop(expected_failure);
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
    let stage = TrustedCommandStage::new_indexed(base, &backend)
        .unwrap()
        .at_ordinary_tick(crate::world::step_staged_clock::TickClockDelta::ordinary_after(5));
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
        &base.manifest,
        RuleActionInputRequest {
            module_id: "rule-module",
            instance_id: "pure-instance",
            manifest: &manifest,
            envelope: &envelope,
            stage: ModuleSubscriptionStage::PostAction,
            result_event: Some(&event),
        },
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
            journal_height: base.journal.events.len() as u64,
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
