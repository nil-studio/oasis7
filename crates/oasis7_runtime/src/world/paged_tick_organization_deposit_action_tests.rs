use super::*;
use crate::world::paged_actions::tests::{quota, work};
use crate::world_rules::tests::industrial_fixture;
use crate::{AgentCell, AllianceState, WorldEventBody, WorldState};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::AgentState;
use oasis7_world_state::world_rules::{
    ORGANIZATION_CONTINUITY_POLICY_VERSION_V1, OrganizationActivityStage,
    OrganizationRegistrationV1,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

const CAP: usize = 1 << 24;
const LIMITS: DepositActionLimits = DepositActionLimits {
    event_bytes: CAP,
    delta_bytes: CAP,
};
const ORG: &str = "estates";

pub(in super::super) fn setup(state: WorldState, actor: &str, amount: i64) -> World {
    let mut world = World::new_with_state(state);
    world.state.time = 37;
    world.governance_execution_policy.epoch_length_ticks = 6;
    world.chain_resource_manifest.world_id = "native-deposit-world".into();
    world.chain_resource_manifest.chain_id = "native-deposit-chain".into();
    world.chain_resource_manifest.genesis_ref = Some("fixture-genesis".into());
    let binding = world.world_rule_binding().unwrap();
    world
        .state
        .agents
        .entry(actor.into())
        .or_insert_with(|| AgentCell::new(AgentState::new(actor, GeoPos::new(0, 0, 0)), 1));
    world.state.alliances.insert(
        ORG.into(),
        AllianceState {
            alliance_id: ORG.into(),
            members: vec![actor.into()],
            charter: String::new(),
            formed_by_agent_id: actor.into(),
            formed_at: 1,
        },
    );
    world.state.material_ledgers.insert(
        MaterialLedgerId::agent(actor),
        BTreeMap::from([("ore".into(), amount)]),
    );
    let rules = world.state.world_rules.get_or_insert_with(Default::default);
    for order in rules.agent_orders.values_mut() {
        if order.target_agent_id == actor {
            order.quote.world_binding = Some(binding.clone());
        }
    }
    rules.organization_continuity.registrations.insert(
        ORG.into(),
        OrganizationRegistrationV1 {
            organization_id: ORG.into(),
            founder_id: actor.into(),
            policy_version: ORGANIZATION_CONTINUITY_POLICY_VERSION_V1,
            enabled_at_world_tick: 1,
            last_accounted_world_tick: 1,
            activity_evidence_complete_through_world_tick: 0,
            activity_evidence_paused_reason: None,
            availability_paused_reason: None,
            world_binding: binding,
            charter_hash: "fixture-charter".into(),
            registration_receipt: "fixture-registration".into(),
            manifest_root: crate::util::hash_json(&Vec::<String>::new()).unwrap(),
            manifest_asset_refs: BTreeSet::new(),
            designated_successors: Vec::new(),
            neutral_maintainers: Vec::new(),
            appointment_authorities: BTreeSet::new(),
            remedy_adjudicators: BTreeSet::new(),
            residual_share_bps: BTreeMap::new(),
            controller_bindings: BTreeMap::new(),
            membership_controller_bindings: BTreeMap::new(),
            activity_sources: BTreeMap::new(),
            activity_observation_started_at_world_tick: None,
            activity_close_cursor_world_tick: 0,
            activity_close_hash: None,
            activity_last_closed_event_id: None,
            activity_last_closed_event_hash: None,
        },
    );
    world
}

pub(in super::super) fn envelope(
    actor: &str,
    request: &str,
    id: u64,
    amount: i64,
) -> ActionEnvelope {
    ActionEnvelope {
        id,
        governance_authorization: None,
        committed_recipe_origin: None,
        action: Action::WorldRule {
            actor_id: actor.into(),
            request_id: request.into(),
            command: WorldRuleCommandV1::DepositOrganizationEstate {
                organization_id: ORG.into(),
                material: "ore".into(),
                amount,
                held_in_trust: true,
            },
        },
    }
}

fn read(world: &World) -> DepositActionRead<'_> {
    DepositActionRead {
        world,
        organization: OrganizationAvailabilityRead::from_world(&world.state),
    }
}

fn native_body(world: &World, envelope: &ActionEnvelope) -> DomainEvent {
    let WorldEventBody::Domain(body) = world.action_to_event(envelope).unwrap() else {
        panic!("expected native domain selection");
    };
    body
}

fn assert_body(body: &OwnedTickDomainEvent, expected: &DomainEvent) {
    assert_eq!(
        serde_json::to_vec(body.value()).unwrap(),
        serde_json::to_vec(expected).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(body.value()).unwrap(),
        serde_cbor::to_vec(expected).unwrap()
    );
}

fn rejected(plan: DepositActionPlan) -> OwnedTickDomainEvent {
    assert!(plan.delta.is_none());
    assert!(matches!(
        plan.body.value(),
        DomainEvent::ActionRejected { .. }
    ));
    plan.body
}

fn reason(error: &WorldError) -> &str {
    match error {
        WorldError::ResourceBalanceInvalid { reason } => reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn native_deposit_body_and_exact_replay_follow_accepted_material_and_receipts() {
    let world = setup(WorldState::default(), "owner", 7);
    let first = envelope("owner", "one", 10, 3);
    let second = envelope("owner", "two", 12, 4);
    let first_hot = native_body(&world, &first);
    assert!(matches!(
        &first_hot,
        DomainEvent::WorldRuleCommitted {
            governance_epoch: 6,
            ..
        }
    ));
    let mut native = world.clone();
    native
        .append_event(WorldEventBody::Domain(first_hot.clone()), None)
        .unwrap();

    let memory = MemoryBudget::new(CAP, 0).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let base = read(&world);
    let DepositActionPlan {
        body,
        delta: Some(first_delta),
    } = base
        .prepare_action(&first, world.state.time, LIMITS, &mut ctx)
        .unwrap()
    else {
        panic!("expected first paid effect");
    };
    assert_body(&body, &first_hot);
    let stages = [first_delta.change().stage()];
    let staged = DepositActionRead {
        organization: base.organization.with_staged_activity(&stages),
        ..base
    };
    let DepositActionPlan {
        body,
        delta: Some(second_delta),
    } = staged
        .prepare_action(&second, world.state.time, LIMITS, &mut ctx)
        .unwrap()
    else {
        panic!("expected second paid effect");
    };
    assert_body(&body, &native_body(&native, &second));
    assert_eq!(second_delta.change().debit.balance, 0);

    let DepositActionPlan { body, delta: None } = staged
        .prepare_action(&first, world.state.time, LIMITS, &mut ctx)
        .unwrap()
    else {
        panic!("expected replay body without a second debit");
    };
    assert_body(&body, &native_body(&native, &first));
    let (key, receipt) = &first_delta.change().receipt;
    assert!(matches!(
        staged
            .prepare_recorded(
                body.value(),
                Some((key, receipt)),
                world.state.time,
                CAP,
                &mut ctx
            )
            .unwrap(),
        Ok(None)
    ));
    let mut wrong_binding = body.value().clone();
    let DomainEvent::WorldRuleCommitted { world_binding, .. } = &mut wrong_binding else {
        unreachable!();
    };
    *world_binding = Some("other-binding".into());
    let expected = native
        .append_event(WorldEventBody::Domain(wrong_binding.clone()), None)
        .unwrap_err();
    let Err(error) = staged
        .prepare_recorded(
            &wrong_binding,
            Some((key, receipt)),
            world.state.time,
            CAP,
            &mut ctx,
        )
        .unwrap()
    else {
        panic!("recorded replay still needs matching world binding");
    };
    assert_eq!(reason(&error), BINDING_MISMATCH);
    assert_eq!(reason(&error), reason(&expected));
}

#[test]
fn action_and_recorded_preflight_keep_their_distinct_rejection_order() {
    let (state, actor) = industrial_fixture::delivered();
    let mut native = setup(state, &actor, 2);
    let invalid_material = envelope(&actor, "zero", 10, 0);
    let valid_material = envelope(&actor, "positive", 11, 1);
    let expected_business = native_body(&native, &invalid_material);
    let expected_authority = native_body(&native, &valid_material);
    assert!(format!("{expected_business:?}").contains("estate_deposit_invalid"));
    assert!(format!("{expected_authority:?}").contains(CURRENT_ACTOR_REQUIRED));
    let Action::WorldRule {
        actor_id,
        request_id,
        command,
    } = &invalid_material.action
    else {
        unreachable!();
    };
    let recorded = DomainEvent::WorldRuleCommitted {
        action_id: invalid_material.id,
        actor_id: actor_id.clone(),
        request_id: request_id.clone(),
        command: command.clone(),
        governance_epoch: native.current_governance_epoch(),
        world_binding: native.world_rule_binding(),
    };
    let hot_error = native
        .append_event(WorldEventBody::Domain(recorded.clone()), None)
        .unwrap_err();
    assert_eq!(reason(&hot_error), CURRENT_ACTOR_REQUIRED);

    let mut world = native.clone();
    let orders = &mut world.state.world_rules.as_mut().unwrap().agent_orders;
    let key = orders
        .iter()
        .find(|(_, row)| row.target_agent_id == actor)
        .unwrap()
        .0
        .clone();
    let order = orders.remove(&key).unwrap();
    let stages = [OrganizationActivityStage::IndustrialOrder {
        key: &key,
        row: &order,
    }];
    let paid = DepositActionRead {
        world: &world,
        organization: OrganizationAvailabilityRead::from_world(&world.state)
            .with_staged_activity(&stages),
    };

    let memory = MemoryBudget::new(CAP, 0).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let actual = rejected(
        paid.prepare_action(&invalid_material, world.state.time, LIMITS, &mut ctx)
            .unwrap(),
    );
    assert_body(&actual, &expected_business);
    let actual = rejected(
        paid.prepare_action(&valid_material, world.state.time, LIMITS, &mut ctx)
            .unwrap(),
    );
    assert_body(&actual, &expected_authority);
    let Err(error) = paid
        .prepare_recorded(&recorded, None, world.state.time, CAP, &mut ctx)
        .unwrap()
    else {
        panic!("recorded authority denial precedes estate content");
    };
    assert_eq!(reason(&error), reason(&hot_error));
}

#[test]
fn short_or_cancelled_deposit_plan_releases_all_owned_graphs() {
    let world = setup(WorldState::default(), "owner", 1);
    let action = envelope("owner", "one", 3, 1);
    let memory = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || false).unwrap();
    let baseline = memory.used();
    let DepositActionPlan {
        body,
        delta: Some(delta),
    } = read(&world)
        .prepare_action(&action, world.state.time, LIMITS, &mut ctx)
        .unwrap()
    else {
        panic!("expected owned deposit");
    };
    let exact = delta.reserved_owned_bytes();
    drop(body);
    drop(delta);
    assert_eq!(memory.used(), baseline);
    let limits = DepositActionLimits {
        delta_bytes: exact - 1,
        ..LIMITS
    };
    assert_org_deposit_action_err(
        &read(&world).prepare_action(&action, world.state.time, limits, &mut ctx),
        "read(&world) .prepare_action(&action, world.state.time, limits, &mut ...",
    );
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);

    let mut io = quota();
    let cancel = Cell::new(false);
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(), 1 << 20, || cancel.get()).unwrap();
    let baseline = memory.used();
    cancel.set(true);
    assert_org_deposit_action_err(
        &read(&world).prepare_action(&action, world.state.time, LIMITS, &mut ctx),
        "read(&world) .prepare_action(&action, world.state.time, LIMITS, &mut ...",
    );
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert!(
        world
            .state
            .world_rules
            .as_ref()
            .unwrap()
            .organization_estate
            .is_empty()
    );
}

fn assert_org_deposit_action_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
