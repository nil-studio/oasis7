use super::super::super::{
    build_factory::tests::with_frame,
    organization_deposit_action::tests::{envelope, setup},
};
use super::*;
use crate::world::paged_actions::tests::{quota, work};
use crate::{WorldEventBody, WorldState};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_world_state::state::{TickMaterialCellEdit, WorldStateProjection};
use std::{cell::Cell, collections::BTreeMap};

const MAX: usize = 1 << 20;

fn native_submit(world: &mut World, name: &str, amount: i64) {
    world.submit_action(envelope("owner", name, 0, amount).action);
}

#[test]
fn native_direct_deposit_retains_raw_zero_and_replay_mailbox_order() {
    let mut source = setup(WorldState::default(), "owner", 7);
    native_submit(&mut source, "first", 3);
    native_submit(&mut source, "second", 4);
    native_submit(&mut source, "first", 3);
    native_submit(&mut source, "rejected", 1);
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            let mut committed = 0;
            for expected_effects in [1, 2, 2, 2] {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let accepted = frame
                    .contribute_direct_estate_deposit(&front, None, &[], MAX, |body, ctx| {
                        ctx.charge_work(1, 0)?;
                        assert_eq!(expected, WorldEventBody::Domain(body.value().clone()));
                        committed += 1;
                        Ok(true)
                    })
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(accepted.value().clone()));
                let next = hot.next_event_id;
                assert_eq!(hot.append_event(expected, None).unwrap(), next);
                assert_eq!(frame.organization.entries.len(), expected_effects);
            }
            assert_eq!(committed, 4);
            frame
                .contribute(|ctx| {
                    let first = frame.agents.read("owner", ctx)?.unwrap();
                    let native = &hot.state.agents["owner"];
                    assert_eq!(first.last_active(), native.last_active);
                    assert_eq!(first.mailbox().len(ctx)?, native.mailbox.len());
                    assert_eq!(native.mailbox.len(), 3);
                    for (index, event) in native.mailbox.iter().enumerate() {
                        assert_eq!(first.mailbox().get(index, ctx)?, Some(event));
                    }
                    let fields = frame.transit.projection(&frame.materials, ctx)?;
                    let material =
                        fields.material_balances[&MaterialLedgerId::agent("owner")]["ore"];
                    assert_eq!(material, TickMaterialCellEdit::Set(0));
                    let paid = serde_json::to_value(
                        WorldStateProjection::borrowed(&frame.organization.base.state)
                            .with_tick_material_replay(fields),
                    )
                    .unwrap();
                    let expected = serde_json::to_value(&hot.state).unwrap();
                    assert_eq!(paid["material_ledgers"], expected["material_ledgers"]);
                    assert_eq!(paid["materials"], expected["materials"]);

                    let views = frame
                        .organization
                        .views(Some(&frame.agents), &[], MAX, ctx)?;
                    let native = hot.state.world_rules.as_ref().unwrap();
                    let deposits: Vec<_> = views
                        .activity
                        .iter()
                        .filter_map(|stage| match stage {
                            OrganizationActivityStage::Deposit(row) => Some(*row),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(deposits.len(), 2);
                    for row in &deposits {
                        assert_eq!(row.deposit, native.organization_estate[&row.asset_key]);
                        assert_eq!(
                            row.asset,
                            native.organization_continuity.assets[&row.asset_key]
                        );
                        assert_eq!(row.receipt.1, native.requests[&row.receipt.0]);
                    }
                    let last = deposits.last().unwrap();
                    let registration = &native.organization_continuity.registrations["estates"];
                    assert_eq!(last.manifest_root, registration.manifest_root);
                    assert_eq!(last.manifest_asset_refs, registration.manifest_asset_refs);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn latest_normalized_removal_cannot_fall_back_to_retained_positive_material() {
    let mut source = setup(WorldState::default(), "owner", 7);
    native_submit(&mut source, "removed", 1);
    let mut hot = source.clone();
    let owner = MaterialLedgerId::agent("owner");
    hot.state
        .material_ledgers
        .get_mut(&owner)
        .unwrap()
        .remove("ore");
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let removal = frame
                .contribute(|ctx| {
                    frame.materials.prepare_ledger_writes(
                        &owner,
                        || [("ore", 0)].into_iter(),
                        true,
                        MAX,
                        ctx,
                    )
                })
                .unwrap();
            removal.apply(&mut frame.materials);
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            assert!(format!("{expected:?}").contains("insufficient_material:ore"));
            let actual = frame
                .contribute_direct_estate_deposit(&front, None, &[], MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(WorldEventBody::Domain(actual.value().clone()), expected);
            assert!(frame.organization.entries.is_empty());
            frame
                .contribute(|ctx| {
                    let fields = frame.transit.projection(&frame.materials, ctx)?;
                    assert_eq!(
                        fields.material_balances[&owner]["ore"],
                        TickMaterialCellEdit::Remove
                    );
                    assert_eq!(
                        frame
                            .agents
                            .read("owner", ctx)?
                            .unwrap()
                            .mailbox()
                            .len(ctx)?,
                        0
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn refused_or_cancelled_event_drops_the_entire_deposit_plan() {
    for cancel in [false, true] {
        let mut source = setup(WorldState::default(), "owner", 7);
        native_submit(&mut source, "uncommitted", 7);
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let before = memory.used();
                let result =
                    frame.contribute_direct_estate_deposit(&front, None, &[], MAX, |event, ctx| {
                        assert!(matches!(
                            event.value(),
                            DomainEvent::WorldRuleCommitted { .. }
                        ));
                        assert!(ctx.memory_budget().used() > before);
                        cancelled.set(cancel);
                        Ok(cancel)
                    });
                if cancel {
                    assert!(result.is_err());
                } else {
                    assert!(result.unwrap().is_none());
                }
                assert_eq!(memory.used(), before);
                assert!(frame.organization.entries.is_empty());
                let mut quota = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut quota, work(), 1 << 20, || false).unwrap();
                let owner = MaterialLedgerId::agent("owner");
                assert_eq!(
                    frame
                        .materials
                        .raw_balance(&owner, "ore", &mut ctx)
                        .unwrap(),
                    7
                );
                assert_eq!(
                    frame
                        .agents
                        .read("owner", &mut ctx)
                        .unwrap()
                        .unwrap()
                        .mailbox()
                        .len(&mut ctx)
                        .unwrap(),
                    0
                );
            },
        );
    }
}

#[test]
fn sealed_deposit_installs_only_its_funded_organization_rows() {
    use oasis7_formal_protocol::incremental_execution::AuthorityBinding;

    let mut source = setup(WorldState::default(), "owner", 3);
    let mut hot = source.clone();
    let body = hot
        .action_to_event(&envelope("owner", "sealed", 9, 3))
        .unwrap();
    let WorldEventBody::Domain(event) = &body else {
        panic!("expected native deposit body");
    };
    let pool = MemoryBudget::new(MAX, 0).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), MAX as u64, || false).unwrap();
    let fence = ExecutionFence {
        parent_commit: [5; 32],
        parent_roots: [6; 32],
        authority: AuthorityBinding {
            token: [7; 32],
            epoch: 8,
        },
    };
    let read = OrganizationAvailabilityRead::from_world(&source.state);
    let delta = ctx
        .prepare_organization_deposit(read, event, source.state.time, MAX)
        .unwrap()
        .unwrap();
    let mut rows = OrganizationRows::new(&source, fence, &mut ctx).unwrap();
    rows.prepare_deposit_entry(delta, MAX, &mut ctx)
        .unwrap()
        .apply(&mut rows);
    let sealed = rows.seal(MAX, &mut ctx).unwrap();
    let mut paid = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    sealed.install(&mut source, fence, &mut paid).unwrap();
    hot.append_event(body, None).unwrap();

    assert_eq!(
        serde_json::to_vec(&source.state.world_rules).unwrap(),
        serde_json::to_vec(&hot.state.world_rules).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&source.state.world_rules).unwrap(),
        serde_cbor::to_vec(&hot.state.world_rules).unwrap()
    );
    // The common material and Actor banks own these two parts of the action.
    assert_eq!(
        source.state.material_ledgers[&MaterialLedgerId::agent("owner")]["ore"],
        3
    );
    assert!(source.state.agents["owner"].mailbox.is_empty());
    assert_eq!(hot.state.agents["owner"].mailbox.len(), 1);
}

#[test]
fn unchanged_material_bank_preserves_the_earlier_ordered_source() {
    let mut source = setup(WorldState::default(), "owner", 0);
    native_submit(&mut source, "staged-credit", 4);
    let mut hot = source.clone();
    let ledger = MaterialLedgerId::agent("owner");
    let balances = BTreeMap::from([("ore".into(), 4)]);
    hot.state
        .material_ledgers
        .insert(ledger.clone(), balances.clone());
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let position = frame.organization.input_position();
            let loan = frame
                .contribute(|ctx| {
                    OrganizationInputLoan::activity(
                        position,
                        OrganizationActivityStage::Material {
                            ledger: &ledger,
                            balances: &balances,
                        },
                        ctx,
                    )
                })
                .unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            assert!(matches!(
                &expected,
                WorldEventBody::Domain(DomainEvent::WorldRuleCommitted { .. })
            ));
            let produced = frame
                .contribute_direct_estate_deposit(&front, None, &[loan], MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(WorldEventBody::Domain(produced.value().clone()), expected);
            assert_eq!(frame.organization.entries.len(), 1);
        },
    );
}
