//! Actual JSON -> paid preparation -> original matcher composition.
//! No regex worker is needed here; these banks do not certify all Actions,
//! invocation selection, a full Rule phase, Linux provider success, or #8021.
use super::commands::authorization::json::action_envelope_json;
use super::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use super::{PagedActionError, PagedActionWorld};
use crate::world::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, RawCommandWorker,
};
use crate::world::module_runtime_labels::action_kind_label;
use crate::world::paid_rule_preparation::PaidRulePreparation;
use crate::{Action, ActionEnvelope, CommittedRecipeOrigin};
use oasis7_agent_api::world_action::GovernanceAuthorizationV1;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::{ModuleSubscription, ModuleSubscriptionStage};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_wasm_router::{
    PrepareFailure, prepare_subscriptions, prepare_subscriptions_with_hooks,
    prepared_module_subscribes_to_action, prepared_module_subscribes_to_action_with_hooks,
};
use oasis7_world_state::GameplaySubmissionOrigin;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde_json::{Value, json};
use std::{cell::Cell, collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

fn owner(pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(World::new(), pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        // Success below also proves this non-regex path does not enter a provider.
        executable: WorkerExecutableV1::FixturePath(Path::new("not-an-authorized-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2 << 20,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: 2 << 20,
    }
}
fn envelope(metadata: bool) -> ActionEnvelope {
    ActionEnvelope {
        id: 47,
        action: Action::WorldServiceIntent {
            request: json!({
                "a/b": {"~name":"界🦀"}, "number":7, "nil":null
            }),
        },
        governance_authorization: metadata.then(|| GovernanceAuthorizationV1 {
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
            signatures: BTreeMap::from([("signer-a".into(), "signature-a".into())]),
        }),
        committed_recipe_origin: metadata.then(|| CommittedRecipeOrigin {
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
        }),
    }
}
fn subscription(kind: &str, filters: Option<Value>) -> ModuleSubscription {
    ModuleSubscription {
        stage: Some(ModuleSubscriptionStage::PreAction),
        event_kinds: vec![],
        action_kinds: vec![kind.into()],
        filters,
    }
}

#[test]
fn complete_action_json_and_paid_matching_preserve_metadata_pointer_and_empty_filters() {
    for metadata in [false, true] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let world = owner(&pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(world.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20)
                .unwrap();
        let source = envelope(metadata);
        let kind = action_kind_label(&source.action);
        let expected = serde_json::to_value(&source).unwrap();
        // This entire producer loan ends before hooks can call an external worker.
        let paid = control
            .with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        action_envelope_json(&source, 8 << 20, ctx)
                            .map_err(|error| error.into_fatal())
                    })
                })
            })
            .unwrap();
        assert_eq!(paid.value(), &expected);
        assert_eq!(
            paid.value().get("governance_authorization").is_some(),
            metadata
        );
        assert_eq!(
            paid.value().get("committed_recipe_origin").is_some(),
            metadata
        );
        if metadata {
            assert_eq!(
                paid.value()["governance_authorization"]["signatures"]["signer-a"],
                "signature-a"
            );
            assert_eq!(
                paid.value()["committed_recipe_origin"]["submission"]["verified_player_id"],
                "player-δ"
            );
        }
        let cancellation = AtomicBool::new(false);
        let worker = worker(&cancellation);
        let mut hooks = PaidRulePreparation::new(&control, &worker);
        let cases = [
            (None, true),
            (Some(Value::Null), true),
            (Some(json!({})), true),
            (Some(json!({"action":[]})), true),
            (Some(json!({"action":{"all":[],"any":[]}})), true),
            (
                Some(json!({"action":[
                    {"path":"/id","eq":47},
                    {"path":"/action/data/request/a~1b/~0name","eq":"界🦀"},
                    {"path":"/action/data/request/nil","eq":null},
                    {"path":"/action/data/request/number","ne":8}
                ]})),
                true,
            ),
            (
                Some(json!({"action":[{"path":"/action/data/request/missing","ne":null}]})),
                false,
            ),
            (Some(json!({"action":[{"path":"/id","eq":48}]})), false),
            (
                Some(
                    json!({"action":[{"path":"/governance_authorization/world_id","eq":"world-β"}]}),
                ),
                metadata,
            ),
            (
                Some(
                    json!({"action":[{"path":"/committed_recipe_origin/submission/verified_player_id","eq":"player-δ"}]}),
                ),
                metadata,
            ),
        ];
        for (index, (filters, expected_match)) in cases.into_iter().enumerate() {
            let subscriptions = [subscription(kind, filters)];
            let hot = prepare_subscriptions(&subscriptions, "m.action").unwrap();
            let before = memory.used();
            let prepared =
                prepare_subscriptions_with_hooks(&subscriptions, "m.action", &mut hooks).unwrap();
            let retained = memory.used();
            assert!(
                retained > before,
                "case {index} has no actual preparation fee"
            );
            for (stage, candidate, should_match) in [
                (ModuleSubscriptionStage::PreAction, kind, expected_match),
                (ModuleSubscriptionStage::PostAction, kind, false),
                (ModuleSubscriptionStage::PreAction, "different-kind", false),
            ] {
                let hot_result =
                    prepared_module_subscribes_to_action(&hot, stage, candidate, &expected);
                let paid_result = prepared_module_subscribes_to_action_with_hooks(
                    &prepared,
                    stage,
                    candidate,
                    paid.value(),
                    &mut hooks,
                )
                .unwrap();
                assert_eq!(hot_result, should_match, "Hot oracle case {index}");
                assert_eq!(paid_result, hot_result, "paid oracle case {index}");
                assert_eq!(
                    memory.used(),
                    retained,
                    "temporary matching fee leaked in case {index}"
                );
            }
            drop(prepared);
            assert_eq!(memory.used(), before, "prepared fee leaked in case {index}");
        }
        // Retain a real prepared graph after all original inputs/control die.
        let subscriptions = [subscription(
            kind,
            Some(json!({"action":[{"path":"/id","eq":47}]})),
        )];
        let prepared =
            prepare_subscriptions_with_hooks(&subscriptions, "m.retained", &mut hooks).unwrap();
        drop(subscriptions);
        drop(source);
        drop(hooks);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(world);
        drop(sink);
        drop(pages);
        assert_eq!(paid.value(), &expected);
        assert_eq!(prepared.len(), 1);
        assert!(memory.used() > 0);
        drop(prepared);
        assert!(memory.used() > 0, "JSON lost its independent fee");
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn actual_composed_prepare_keeps_cancellation_cause_after_json_has_been_built() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let world = owner(&pages);
    let cancelled = Cell::new(false);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancelled.get()).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(world.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let source = envelope(true);
    let paid = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    action_envelope_json(&source, 8 << 20, ctx).map_err(|error| error.into_fatal())
                })
            })
        })
        .unwrap();
    let baseline = memory.used();
    cancelled.set(true);
    let provider_cancelled = AtomicBool::new(false);
    let worker = worker(&provider_cancelled);
    let mut hooks = PaidRulePreparation::new(&control, &worker);
    let subscriptions = [subscription(
        action_kind_label(&source.action),
        Some(json!({"action":[{"path":"/id","eq":47}]})),
    )];
    let result = prepare_subscriptions_with_hooks(&subscriptions, "m.cancel", &mut hooks);
    assert!(matches!(
        result,
        Err(PrepareFailure::Control(PagedActionError::Page(
            ControlPageError::Value(ValueTreeError::Cancelled)
        )))
    ));
    assert_eq!(
        memory.used(),
        baseline,
        "failed prepare retained a partial allocation"
    );
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(paid.value()["id"], 47);
    drop(hooks);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(world);
    drop(sink);
    drop(pages);
    drop(paid);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actual_stage_and_kind_short_circuit_avoid_pointer_allocation_at_zero_free_memory() {
    const LIMIT: usize = 128 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let world = owner(&pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(world.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let source = envelope(false);
    let kind = action_kind_label(&source.action);
    let paid = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    action_envelope_json(&source, 8 << 20, ctx).map_err(|error| error.into_fatal())
                })
            })
        })
        .unwrap();
    let provider_cancelled = AtomicBool::new(false);
    let worker = worker(&provider_cancelled);
    let mut hooks = PaidRulePreparation::new(&control, &worker);
    let subscriptions = [subscription(
        kind,
        Some(json!({"action":[{"path":"/id","eq":47}]})),
    )];
    let hot = prepare_subscriptions(&subscriptions, "m.limit").unwrap();
    let prepared = prepare_subscriptions_with_hooks(&subscriptions, "m.limit", &mut hooks).unwrap();
    let filler = memory
        .reserve(LIMIT - memory.used(), MemoryClass::Ordinary)
        .unwrap();
    for (stage, candidate) in [
        (ModuleSubscriptionStage::PostAction, kind),
        (ModuleSubscriptionStage::PreAction, "different-kind"),
    ] {
        assert!(!prepared_module_subscribes_to_action(
            &hot,
            stage,
            candidate,
            paid.value()
        ));
        assert!(
            !prepared_module_subscribes_to_action_with_hooks(
                &prepared,
                stage,
                candidate,
                paid.value(),
                &mut hooks
            )
            .unwrap()
        );
    }
    let result = prepared_module_subscribes_to_action_with_hooks(
        &prepared,
        ModuleSubscriptionStage::PreAction,
        kind,
        paid.value(),
        &mut hooks,
    );
    assert!(matches!(
        result,
        Err(PagedActionError::Execution(
            oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
        ))
    ));
    assert_eq!(memory.used(), LIMIT);
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(filler);
    drop(prepared);
    drop(paid);
    drop(hooks);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(world);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
