use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::capability_authorization_command_stage::module_charge::{
    OrdinaryRuntimeCharge, RuntimeChargeSources,
};
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_domain_types::rule_settlement::RuleActionDisposition;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::{MemoryBudget, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::collections::BTreeMap;

fn world(data: Option<i64>, electricity: Option<i64>) -> World {
    let mut world = World::new();
    if let Some(value) = data {
        world.state.resources.insert(ResourceKind::Data, value);
    }
    if let Some(value) = electricity {
        world
            .state
            .resources
            .insert(ResourceKind::Electricity, value);
    }
    world
}

fn world_with_payer() -> World {
    let mut world = world(Some(30), Some(10));
    let mut cell = crate::agent_cell::AgentCell::new(
        crate::agent_state::AgentState::new("payer", GeoPos::new(0, 0, 0)),
        0,
    );
    cell.state.resources.amounts.insert(ResourceKind::Data, 10);
    cell.state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, 10);
    world.state.agents.insert("payer".into(), cell);
    world
        .state
        .module_artifact_owners
        .insert("hash".into(), "payer".into());
    world
}

fn manifest() -> crate::ModuleManifest {
    crate::ModuleManifest {
        module_id: "manifest-id".into(),
        name: "module".into(),
        version: "1".into(),
        kind: crate::ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: "hash".into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    }
}

fn empty_output() -> oasis7_wasm_abi::ModuleOutput {
    oasis7_wasm_abi::ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    }
}

fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 100_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

macro_rules! fixture {
    ($world:expr; $memory:ident,$pages:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$backend:ident,$stage:ident; $cancel:expr) => {
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $pages = pages(&$memory);
        let $owner = owner($world, &$pages);
        let mut page_quota = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut page_quota, work(), 1_000_000, $cancel).unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$pages,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $pages.clone();
        let $backend =
            IndexedCommandControl::new(&mut $tx, &$pages, &mut $sink, &mut $ctx, 8192, 1 << 20)
                .unwrap();
        let mut $stage = TrustedCommandStage::new_indexed(owner_world(&$owner), &$backend).unwrap();
    };
}

macro_rules! finish {
    ($memory:ident,$pages:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$backend:ident,$stage:ident) => {
        drop($stage);
        drop($backend);
        drop($tx);
        drop($ctx);
        drop($owner);
        drop($sink);
        drop($pages);
        assert_eq!($memory.used(), 0);
    };
}

fn settlement<'a>(
    general: &'a crate::ResourceDelta,
    with_distance: &'a crate::ResourceDelta,
    disposition: RuleActionDisposition,
) -> StagedRuleFeeSettlement<'a> {
    StagedRuleFeeSettlement {
        general,
        with_distance,
        disposition,
    }
}

fn delta(entries: impl IntoIterator<Item = (ResourceKind, i64)>) -> crate::ResourceDelta {
    crate::ResourceDelta {
        entries: entries.into_iter().collect(),
    }
}

#[test]
fn rejected_movement_uses_general_delta_and_keeps_exact_insufficient_data() {
    let original = world(Some(1), Some(50));
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    let general = delta([(ResourceKind::Data, -2)]);
    let with_distance = delta([(ResourceKind::Data, -2), (ResourceKind::Electricity, -40)]);

    let outcome = stage
        .prepare_indexed_rule_fee(
            &backend,
            &settlement(
                &general,
                &with_distance,
                RuleActionDisposition::RejectedMovement,
            ),
            &owner_world(&owner).state.resources,
        )
        .unwrap();
    let RuleFeeSettlementOutcome::Insufficient(paid) = outcome else {
        panic!("general rejected-movement fee should be insufficient");
    };
    let RejectReason::InsufficientResources { deficits } = &paid.reason else {
        panic!("insufficient result must preserve the original deficit map");
    };
    assert_eq!(deficits, &BTreeMap::from([(ResourceKind::Data, 1)]));
    assert!(stage.resource_updates.is_empty());
    assert_eq!(stage.next_event_id(), 1);
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(paid);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn accepted_delta_keeps_positive_credit_and_zero_entry_insert_semantics() {
    let original = world(None, None);
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    let general = delta([(ResourceKind::Data, -99)]);
    let with_distance = delta([(ResourceKind::Data, 5), (ResourceKind::Electricity, 0)]);

    let outcome = stage
        .prepare_indexed_rule_fee(
            &backend,
            &settlement(&general, &with_distance, RuleActionDisposition::Accepted),
            &owner_world(&owner).state.resources,
        )
        .unwrap();
    let RuleFeeSettlementOutcome::Ready(ready) = outcome else {
        panic!("positive credit and zero entry are affordable");
    };
    ready.install();
    assert_eq!(stage.resource_updates.get(&ResourceKind::Data), Some(&5));
    assert_eq!(
        stage.resource_updates.get(&ResourceKind::Electricity),
        Some(&0)
    );
    assert_eq!(stage.base.state.resources.get(&ResourceKind::Data), None);
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn checked_overflow_preserves_the_original_debug_diagnostic_as_paid_data() {
    let original = world(Some(i64::MAX), Some(7));
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    let general = delta([(ResourceKind::Data, 1)]);
    let no_distance = crate::ResourceDelta::default();

    let outcome = stage
        .prepare_indexed_rule_fee(
            &backend,
            &settlement(
                &general,
                &no_distance,
                RuleActionDisposition::RejectedMovement,
            ),
            &owner_world(&owner).state.resources,
        )
        .unwrap();
    let RuleFeeSettlementOutcome::ApplyRejected(paid) = outcome else {
        panic!("checked overflow must remain an apply-rejected DATA result");
    };
    assert_eq!(
        paid.reason,
        RejectReason::RuleDenied {
            notes: vec![
                "rule decision cost apply rejected: ResourceBalanceInvalid { reason: \"resource balance overflow: kind=Data current=9223372036854775807 delta=1\" }".into()
            ],
        }
    );
    assert!(stage.resource_updates.is_empty());
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(paid);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn later_rule_fee_reads_module_charge_overlay_and_preserves_aggregate_fee() {
    let original = world_with_payer();
    let treasury = original.state.resources.clone();
    let stock = original.state.agents["payer"].state.resources.clone();
    let module_manifest = manifest();
    let output = empty_output();
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);

    stage
        .try_charge_indexed_ordinary_module(
            &backend,
            OrdinaryRuntimeCharge {
                module_id: "instance",
                trace_id: "module-charge",
                manifest: &module_manifest,
                input_bytes: 0,
                output: &output,
            },
            RuntimeChargeSources {
                modules: crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView::base(owner_world(&owner)),
                treasury: &treasury,
            },
            |_| Ok(Some(&stock)),
            1 << 20,
        )
        .unwrap_or_else(|_| panic!("ordinary module charge should be accepted"));
    assert_eq!(
        stage.resource_updates.get(&ResourceKind::Electricity),
        Some(&11)
    );
    assert!(stage.agent_resource_updates.contains_key("payer"));
    assert!(
        stage.indexed_seed_fees.as_ref().unwrap().resources.bytes()
            >= requested_btree_bytes::<ResourceKind, i64>(2).unwrap()
    );

    let general = delta([(ResourceKind::Electricity, -2)]);
    let no_distance = crate::ResourceDelta::default();
    let outcome = stage
        .prepare_indexed_rule_fee(
            &backend,
            &settlement(
                &general,
                &no_distance,
                RuleActionDisposition::RejectedMovement,
            ),
            &owner_world(&owner).state.resources,
        )
        .unwrap();
    let RuleFeeSettlementOutcome::Ready(ready) = outcome else {
        panic!("latest module treasury credit makes the rule fee affordable");
    };
    ready.install();
    assert_eq!(
        stage.resource_updates.get(&ResourceKind::Electricity),
        Some(&9)
    );
    assert_eq!(
        stage.events.len(),
        1,
        "fee preparation does not append events"
    );
    assert!(stage.agent_resource_updates.contains_key("payer"));
    assert_eq!(
        stage.indexed_resource_patch_bytes,
        super::super::module_charge::resource_patch_bytes("payer").unwrap()
    );
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn cancelled_preparation_never_replaces_stage_fields() {
    let stop = std::cell::Cell::new(false);
    let original = world(Some(10), Some(10));
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||stop.get());
    let general = delta([(ResourceKind::Data, -1)]);
    let no_distance = crate::ResourceDelta::default();

    stop.set(true);
    let result = stage.prepare_indexed_rule_fee(
        &backend,
        &settlement(
            &general,
            &no_distance,
            RuleActionDisposition::RejectedMovement,
        ),
        &owner_world(&owner).state.resources,
    );
    assert!(
        matches!(
            result,
            Err(PagedActionError::Page(
                oasis7_world_state::control_page_cbor::ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                )
            ))
        ),
        "unexpected cancelled rule fee error: {:?}",
        result.as_ref().err()
    );
    drop(result);
    assert!(stage.resource_updates.is_empty());
    assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn late_memory_reserve_failure_keeps_the_stage_prefix_unchanged() {
    let original = world(Some(10), Some(10));
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    let general = delta([(ResourceKind::Data, -1)]);
    let no_distance = crate::ResourceDelta::default();
    let balance_bound = std::mem::size_of::<BTreeMap<ResourceKind, i64>>()
        + requested_btree_bytes::<ResourceKind, i64>(1).unwrap();
    let remaining = (256 << 20) - memory.used() - balance_bound;
    let filler = memory
        .reserve(
            remaining,
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .unwrap();
    let initial_next_event = stage.next_event_id();

    let result = stage.prepare_indexed_rule_fee(
        &backend,
        &settlement(
            &general,
            &no_distance,
            RuleActionDisposition::RejectedMovement,
        ),
        &owner_world(&owner).state.resources,
    );
    assert!(matches!(
        result,
        Err(PagedActionError::Execution(
            oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
        ))
    ));
    assert!(stage.resource_updates.is_empty());
    assert_eq!(stage.next_event_id(), initial_next_event);
    assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(filler);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}

#[test]
fn final_movement_and_cross_family_actions_use_their_original_fee_disposition() {
    let original = world(Some(100), None);
    fixture!(original; memory,pages,owner,ctx,tx,sink,backend,stage; ||false);
    let mut final_envelope = ActionEnvelope {
        id: 17,
        action: Action::MoveAgent {
            agent_id: "mover".into(),
            to: GeoPos::new(1, 0, 0),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let outcome = backend
        .with_io(|_, _, _, ctx| {
            let final_decision = crate::RuleDecision {
                action_id: final_envelope.id,
                verdict: RuleVerdict::Allow,
                override_action: None,
                cost: delta([(ResourceKind::Data, -6)]),
                notes: vec![],
            };
            let general = crate::RuleDecision {
                cost: delta([(ResourceKind::Data, -2)]),
                ..final_decision.clone()
            };
            PaidRuleOutcome::from_decision_for_test(&final_decision, 1 << 20, ctx)?
                .with_general_for_test(&general, 1 << 20, ctx)
        })
        .unwrap();
    let latest = BTreeMap::from([(ResourceKind::Data, 7)]);
    let refused_move = DomainEvent::ActionRejected {
        action_id: final_envelope.id,
        reason: RejectReason::InsufficientResources {
            deficits: BTreeMap::new(),
        },
    };
    assert!(
        stage
            .apply_final_rule_fee(
                &backend,
                &final_envelope,
                &outcome,
                Some((final_envelope.id, &refused_move)),
                &latest,
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(stage.resource_updates[&ResourceKind::Data], 5);
    final_envelope.action = Action::QueryObservation {
        agent_id: "mover".into(),
    };
    let rejection = stage
        .apply_final_rule_fee(&backend, &final_envelope, &outcome, None, &latest)
        .unwrap()
        .unwrap();
    assert_eq!(
        rejection.reason,
        RejectReason::InsufficientResources {
            deficits: BTreeMap::from([(ResourceKind::Data, 1)]),
        }
    );
    assert_eq!(stage.resource_updates[&ResourceKind::Data], 5);
    assert_eq!(stage.base.state.resources[&ResourceKind::Data], 100);
    assert!(stage.events.is_empty());
    drop(rejection);
    drop(outcome);
    finish!(memory, pages, owner, ctx, tx, sink, backend, stage);
}
