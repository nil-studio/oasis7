//! Manifest DATA publication composed with actual latest root and input producers.
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::module_runtime::prepare_legacy_policy_hook_input;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use crate::{Action, ActionEnvelope, CausedBy, World, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallInput, ModuleEffectIntent, ModuleKind, ModuleLimits, ModuleManifest, ModuleRole,
    ModuleSubscriptionStage,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, ManifestUpdateParts, ModuleStateUpdateParts,
    OwnedTickEvent, TickEventMeta, WorldEventBodyParts,
};
use oasis7_world_state::manifest::{Manifest, ManifestUpdate};
use oasis7_world_state::util::{hash_json, to_canonical_cbor};

fn module_manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "policy".into(),
        name: "Policy".into(),
        version: "v1".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Rule,
        wasm_hash: "hash".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    }
}
macro_rules! fixture {
    ($memory:ident,$p:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$control:ident,$frame:ident) => {
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $p = pages(&$memory);
        let $owner = bootstrap(World::new(), &$p);
        let mut q = quota();
        let mut initial =
            ControlPageContext::new(&$memory, &mut q, work(), 1_000_000, || false).unwrap();
        let $owner = $owner
            .bootstrap_effects(&mut $p.clone(), &mut initial)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(initial);
        let mut q = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$p,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $p.clone();
        let $control =
            IndexedCommandControl::new(&mut $tx, &$p, &mut $sink, &mut $ctx, 8192, 8 << 20)
                .unwrap();
        let mut $frame = TickFrame::begin(&$owner, &$control).unwrap_or_else(|_| panic!("begin"));
    };
}
#[test]
fn two_manifest_publications_feed_the_same_latest_root_rule_and_policy_inputs() {
    fixture!(memory, p, owner, ctx, tx, sink, control, frame);
    let original = to_canonical_cbor(&owner.state().world.state).unwrap();
    let roots = owner.roots().clone();
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    let hot_state = to_canonical_cbor(&hot.state).unwrap();
    let manifest = module_manifest();
    let envelope = ActionEnvelope {
        id: 42,
        action: Action::MoveAgent {
            agent_id: "actor".into(),
            to: GeoPos::new(3, 4, 5),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let effect = ModuleEffectIntent {
        kind: "effect".into(),
        params: serde_json::json!({"actual":"payload"}),
        cap_ref: "original".into(),
        cap_slot: None,
    };
    let mut prior_hash = hash_json(&hot.manifest).unwrap();
    for version in [11, 12] {
        let next = Manifest {
            version,
            content: serde_json::json!({"version":version,"unicode":"原始\n","nested":[true,{"key":"value"}]}),
        };
        let update = ManifestUpdate {
            manifest_hash: hash_json(&next).unwrap(),
            manifest: next,
        };
        let stage = frame.commands.stage.as_ref().unwrap();
        let event = control
            .with_io(|_, _, _, ctx| {
                ctx.construct_tick_event_parts(
                    stage.current_event_metadata(None),
                    WorldEventBodyParts::ManifestUpdated(ManifestUpdateParts::borrow_fields(
                        &update,
                    )),
                    8 << 20,
                )
            })
            .unwrap();
        let expected = hot
            .append_event(WorldEventBody::ManifestUpdated(update.clone()), None)
            .unwrap();
        assert_eq!(
            frame.publish_manifest_update_event(event, 8 << 20).unwrap(),
            expected
        );
        let stage = frame.commands.stage.as_ref().expect("Stage restored");
        assert_eq!(
            stage.indexed_events_for_test(),
            hot.journal.events.as_slice()
        );
        assert_eq!(to_canonical_cbor(&hot.state).unwrap(), hot_state);
        let root = super::super::state_root::prefix_state_root(
            &owner.state().world,
            stage,
            super::super::state_root::TickRootRows {
                agents: &frame.agents,
                materials: &frame.materials,
                factories: &frame.factories,
                modules: &frame.modules,
                governance: &frame.governance,
                maximum_projection: 8 << 20,
            },
            frame.clock,
            &control,
        )
        .unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
        let latest = control
            .with_io(|_, _, _, ctx| frame.governance.manifest(ctx))
            .unwrap();
        assert_eq!(latest, &hot.manifest);
        let expected_hash = hash_json(&hot.manifest).unwrap();
        assert_ne!(expected_hash, prior_hash);
        let (_trace, input) = super::super::rule_input::prepare_action_rule_input(
            stage,
            &control,
            latest,
            super::super::rule_input::RuleActionInputRequest {
                module_id: "policy",
                instance_id: "instance",
                manifest: &manifest,
                envelope: &envelope,
                stage: ModuleSubscriptionStage::PreAction,
                result_event: None,
            },
            8 << 20,
        )
        .unwrap();
        let decoded: ModuleCallInput = serde_cbor::from_slice(input.as_slice()).unwrap();
        assert_eq!(
            decoded.ctx.world_config_hash.as_deref(),
            Some(expected_hash.as_str())
        );
        let expected_policy = prepare_legacy_policy_hook_input(
            hot.as_mut(),
            "source",
            "trace",
            "policy",
            &manifest,
            &effect,
            "resolved",
        )
        .unwrap_or_else(|_| panic!("Hot policy input"));
        let paid_policy = control
            .with_io(|_, _, _, ctx| {
                super::super::policy_input::prepare_policy_hook_input(
                    super::super::policy_input::PolicyInputContext {
                        world_manifest: latest,
                        time: hot.state.time,
                        journal_height: hot.journal.events.len() as u64,
                    },
                    super::super::policy_input::PolicyHookInput {
                        module_id: "source",
                        trace_id: "trace",
                        policy_module_id: "policy",
                        manifest: &manifest,
                        effect: &effect,
                        resolved_cap_ref: "resolved",
                    },
                    8 << 20,
                    ctx,
                )
            })
            .unwrap_or_else(|_| panic!("paid policy input"));
        assert_eq!(paid_policy.trace.text(), expected_policy.trace.text());
        assert_eq!(
            paid_policy.input.as_slice(),
            expected_policy.input.as_slice()
        );
        let decoded: ModuleCallInput =
            serde_cbor::from_slice(paid_policy.input.as_slice()).unwrap();
        assert_eq!(
            decoded.ctx.world_config_hash.as_deref(),
            Some(expected_hash.as_str())
        );
        assert_eq!(owner.roots(), &roots);
        assert_eq!(
            to_canonical_cbor(&owner.state().world.state).unwrap(),
            original
        );
        prior_hash = expected_hash;
    }
    drop(frame);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn manifest_publication_rejects_wrong_cause_domain_and_foreign_owner_without_install() {
    for mode in 0..3 {
        fixture!(memory, p, owner, ctx, tx, sink, control, frame);
        let original = to_canonical_cbor(&owner.state().world.state).unwrap();
        let roots = owner.roots().clone();
        let stage = frame.commands.stage.as_ref().unwrap();
        let id = stage.current_event_metadata(None).id;
        let cause = CausedBy::Action(7);
        let update = ManifestUpdate {
            manifest: Manifest {
                version: 9,
                content: serde_json::json!({"changed":true}),
            },
            manifest_hash: "DATA hash".into(),
        };
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut fq = quota();
        let mut fctx =
            ControlPageContext::new(&foreign, &mut fq, work(), 1_000_000, || false).unwrap();
        let meta = stage.current_event_metadata(if mode == 0 { Some(&cause) } else { None });
        let event = if mode == 2 {
            negative_event(&mut fctx, meta, &update, mode).unwrap()
        } else {
            control
                .with_io(|_, _, _, ctx| negative_event(ctx, meta, &update, mode))
                .unwrap()
        };
        let error = frame
            .publish_manifest_update_event(event, 8 << 20)
            .unwrap_err();
        let stage = frame
            .commands
            .stage
            .as_ref()
            .expect("failed manifest restores Stage");
        assert_eq!(stage.current_event_metadata(None).id, id);
        assert!(stage.indexed_events_for_test().is_empty());
        control.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
        });
        assert_eq!(owner.roots(), &roots);
        assert_eq!(
            to_canonical_cbor(&owner.state().world.state).unwrap(),
            original
        );
        drop(error);
        drop(frame);
        drop(control);
        drop(tx);
        drop(ctx);
        drop(owner);
        drop(sink);
        drop(p);
        drop(fctx);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}

fn negative_event<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    meta: TickEventMeta<'_>,
    update: &ManifestUpdate,
    mode: usize,
) -> Result<OwnedTickEvent, ControlPageError> {
    ctx.construct_tick_event_parts(
        meta,
        if mode == 1 {
            WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                module_id: "module",
                state: &[],
                trace_id: "trace",
            })
        } else {
            WorldEventBodyParts::ManifestUpdated(ManifestUpdateParts::borrow_fields(update))
        },
        8 << 20,
    )
}
