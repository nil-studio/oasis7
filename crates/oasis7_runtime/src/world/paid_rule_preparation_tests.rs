//! Actual router hooks and one continuing indexed control; no fake worker success.
use super::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use super::{PagedActionError, PagedActionWorld};
use crate::world::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, RawCommandWorker,
};
use crate::world::paid_rule_preparation::PaidRulePreparation;
use crate::{Action, ActionEnvelope, DomainEvent, WorldEvent, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSubscription,
    ModuleSubscriptionStage,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_wasm_router::{
    PreparationHooks, PrepareFailure, prepare_subscriptions, prepare_subscriptions_with_hooks,
    prepared_module_subscribes_to_action, prepared_module_subscribes_to_action_with_hooks,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde_json::{Value, json};
use std::{cell::Cell, path::Path, sync::atomic::AtomicBool};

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
        executable: WorkerExecutableV1::FixturePath(Path::new("must-not-run-without-regex")),
        limits: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 4 << 20,
            max_output_bytes: 4 << 20,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: 4 << 20,
    }
}
fn subscription(filters: Option<Value>) -> ModuleSubscription {
    ModuleSubscription {
        event_kinds: vec![],
        action_kinds: vec!["agent.*".into()],
        stage: Some(ModuleSubscriptionStage::PreAction),
        filters,
    }
}

#[test]
fn action_routing_reuses_the_complete_input_across_manifests() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(&pages);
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
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 4 << 20).unwrap();
    let stopped = AtomicBool::new(false);
    let worker = worker(&stopped);
    let mut hooks = PaidRulePreparation::new(&control, &worker);
    let before = memory.used();
    let envelope = ActionEnvelope {
        id: 47,
        action: Action::MoveAgent {
            agent_id: "actor".into(),
            to: GeoPos::new(1, 2, 3),
        },
        committed_recipe_origin: None,
        governance_authorization: None,
    };
    let event = WorldEvent {
        id: 71,
        time: 19,
        caused_by: None,
        body: WorldEventBody::Domain(DomainEvent::AgentRegistered {
            agent_id: "actor".into(),
            pos: GeoPos::new(1, 2, 3),
            registration_contract_version: 0,
        }),
    };
    let mut manifest = ModuleManifest {
        module_id: "m.first".into(),
        name: "Fixture".into(),
        version: "0.1.0".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: "0".repeat(64),
        interface_version: "wasm-1".into(),
        abi_contract: Default::default(),
        exports: vec!["reduce".into()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        artifact_identity: None,
        limits: ModuleLimits::unbounded(),
    };
    let input = hooks.prepare_action(&envelope, 4 << 20).unwrap();
    let event_input = hooks.prepare_event(&event, 4 << 20).unwrap();
    let retained = memory.used();
    assert!(retained > before);
    for (module, id) in [("m.first", 47), ("m.second", 48)] {
        manifest.module_id = module.into();
        manifest.subscriptions = vec![ModuleSubscription {
            event_kinds: vec![],
            action_kinds: vec!["action.move_agent".into()],
            stage: Some(ModuleSubscriptionStage::PreAction),
            filters: Some(json!({"action": [{"path": "/id", "eq": id}]})),
        }];
        assert_eq!(
            hooks
                .matches_action(&input, &manifest, ModuleSubscriptionStage::PreAction)
                .unwrap()
                .unwrap(),
            id == 47,
        );
        assert_eq!(memory.used(), retained);
    }
    manifest.subscriptions = vec![ModuleSubscription {
        event_kinds: vec![
            super::super::module_runtime_labels::event_kind_label(&event.body).into(),
        ],
        action_kinds: vec![],
        stage: Some(ModuleSubscriptionStage::PostEvent),
        filters: Some(json!({"event": [{"path": "/id", "eq": 71}]})),
    }];
    assert!(
        hooks
            .matches_event(&event_input, &manifest)
            .unwrap()
            .unwrap()
    );
    drop(input);
    drop(event_input);
    assert_eq!(memory.used(), before);
}
#[test]
fn paid_rule_preparation_matches_original_eq_ne_pointer_and_releases_each_phase() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(&pages);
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
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 4 << 20).unwrap();
    let stopped = AtomicBool::new(false);
    let worker = worker(&stopped);
    let before = memory.used();
    let cases = [
        (None, json!({}), true),
        (
            Some(json!({"action":[{"path":"/a~1b/~0x/1","eq":true}]})),
            json!({"a/b":{"~x":[0,true]}}),
            true,
        ),
        (
            Some(json!({"action":[{"path":"/v","eq":{"nested":[0,null,true]}}]})),
            json!({"v":{"nested":[0,null,true]}}),
            true,
        ),
        (
            Some(
                json!({"action":{"all":[{"path":"/n","gte":3}],"any":[{"path":"/s","ne":"same"}]}}),
            ),
            json!({"n":4,"s":"different"}),
            true,
        ),
        (
            Some(json!({"action":[{"path":"/v/01","eq":0}]})),
            json!({"v":[0,1]}),
            false,
        ),
    ];
    for (filters, document, expected_match) in cases {
        let source = [subscription(filters)];
        let original = prepare_subscriptions(&source, "m.actual").unwrap();
        let mut hooks = PaidRulePreparation::new(&control, &worker);
        let prepared = prepare_subscriptions_with_hooks(&source, "m.actual", &mut hooks).unwrap();
        let expected = prepared_module_subscribes_to_action(
            &original,
            ModuleSubscriptionStage::PreAction,
            "agent.move",
            &document,
        );
        assert_eq!(expected, expected_match);
        let actual = prepared_module_subscribes_to_action_with_hooks(
            &prepared,
            ModuleSubscriptionStage::PreAction,
            "agent.move",
            &document,
            &mut hooks,
        )
        .unwrap();
        assert_eq!(actual, expected);
        assert!(memory.used() > before);
        drop(prepared);
        assert_eq!(memory.used(), before);
        assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    }
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
#[test]
fn paid_rule_preparation_domain_error_is_original_data_and_phase_outlives_context() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(&pages);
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
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 4 << 20).unwrap();
    let stopped = AtomicBool::new(false);
    let worker = worker(&stopped);
    let before = memory.used();
    let bad = [subscription(Some(json!({"unknown":"value"})))];
    let expected = prepare_subscriptions(&bad, "m.診断").unwrap_err();
    let diagnostic = {
        let mut hooks = PaidRulePreparation::new(&control, &worker);
        match prepare_subscriptions_with_hooks(&bad, "m.診断", &mut hooks) {
            Err(PrepareFailure::Domain(value)) => value,
            other => panic!("expected domain diagnostic: {other:?}"),
        }
    };
    assert_eq!(diagnostic.message(), expected);
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    let retained = memory.used() - before;
    let empty = {
        let mut hooks = PaidRulePreparation::new(&control, &worker);
        prepare_subscriptions_with_hooks(&[], "m.empty", &mut hooks).unwrap()
    };
    assert!(empty.is_empty());
    drop(empty);
    assert_eq!(memory.used() - before, retained);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), retained);
    assert_eq!(diagnostic.message(), expected);
    drop(diagnostic);
    assert_eq!(memory.used(), 0);
}
#[test]
fn paid_rule_preparation_control_failures_preserve_cause_without_target_or_worker() {
    for mode in 0..5 {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(&pages);
        let stop = Cell::new(false);
        let mut io = quota();
        let mut budget = work();
        if mode == 2 {
            budget.visits_remaining = 100_000;
        }
        if mode == 3 {
            budget.bytes_remaining = 1 << 20;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, budget, 1_000_000, || stop.get()).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 4 << 20)
                .unwrap();
        let stopped = AtomicBool::new(false);
        let worker = worker(&stopped);
        let pressure = if mode == 0 {
            Some(
                memory
                    .reserve((128 << 20) - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            None
        };
        let before = memory.used();
        let foreign = MemoryBudget::new(4096, 0).unwrap();
        let foreign_fee = foreign.reserve(1, MemoryClass::Ordinary).unwrap();
        if mode == 1 {
            stop.set(true);
        }
        let mut hooks = PaidRulePreparation::new(&control, &worker);
        if mode == 4 {
            assert!(matches!(
                hooks.check_prepared(&foreign_fee),
                Err(PagedActionError::Invalid("Rule preparation pool"))
            ));
        } else {
            let expected = match mode {
                2 => Value::Array(vec![Value::Null; 20_000]),
                3 => Value::String("x".repeat(2 << 20)),
                _ => json!(0),
            };
            let source = [subscription(Some(
                json!({"action":[{"path":"/v","eq":expected}]}),
            ))];
            let error = match prepare_subscriptions_with_hooks(&source, "m.actual", &mut hooks) {
                Err(PrepareFailure::Control(error)) => error,
                other => panic!("expected typed fatal: {other:?}"),
            };
            match mode {
                0 => assert!(matches!(
                    error,
                    PagedActionError::Execution(ExecutionError::Memory(_))
                )),
                1 => assert!(matches!(
                    error,
                    PagedActionError::Page(ControlPageError::Value(ValueTreeError::Cancelled))
                )),
                2 | 3 => assert!(matches!(
                    error,
                    PagedActionError::Page(ControlPageError::Value(
                        ValueTreeError::ResourceLimited(_)
                    ))
                )),
                _ => unreachable!(),
            }
        }
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        assert_eq!(memory.used(), before);
        drop(foreign_fee);
        assert_eq!(foreign.used(), 0);
        drop(pressure);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(pages);
        assert_eq!(memory.used(), 0);
    }
}
