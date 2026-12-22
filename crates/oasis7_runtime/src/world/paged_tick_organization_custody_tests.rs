use super::super::super::{
    build_factory::tests::with_frame, organization_deposit_action::tests::envelope,
};
use super::super::tests::custody_fixture;
use super::*;
use crate::WorldEventBody;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_formal_protocol::incremental_execution::AuthorityBinding;
use oasis7_world_state::state::TickMaterialCellEdit;
use std::{cell::Cell, collections::BTreeMap};

const MAX: usize = 1 << 20;
const OWNER: &str = "owner";
const ASSET: &str = "outer-asset";

fn add_other_organization(world: &mut World) {
    let mut alliance = world.state.alliances["org"].clone();
    alliance.alliance_id = "estates".into();
    world.state.alliances.insert("estates".into(), alliance);
    let registrations = &mut world
        .state
        .world_rules
        .as_mut()
        .unwrap()
        .organization_continuity
        .registrations;
    let mut registration = registrations["org"].clone();
    registration.organization_id = "estates".into();
    registration.manifest_root = crate::util::hash_json(&Vec::<String>::new()).unwrap();
    registration.manifest_asset_refs.clear();
    registrations.insert("estates".into(), registration);
}

fn assert_estate(effect: &OrganizationEffect, expected: &WorldState) {
    let OrganizationEffect::Case(case) = effect else {
        panic!("custody case")
    };
    let OrganizationCaseChange::Custody(change) = &case.change else {
        panic!("custody return")
    };
    let rules = expected.world_rules.as_ref().unwrap();
    assert_eq!(change.asset_key, ASSET);
    assert!(change.update_deposit);
    assert_eq!(change.asset, rules.organization_continuity.assets[ASSET]);
    assert!(rules.organization_estate[ASSET].disposed);
    assert_eq!(case.receipt.1, rules.requests[&case.receipt.0]);
}

#[test]
fn native_material_custody_and_deposit_share_the_last_accepted_raw_cell() {
    let ledger = MaterialLedgerId::agent(OWNER);
    for removal_first in [true, false] {
        let (mut source, settle, _) = custody_fixture();
        add_other_organization(&mut source);
        let debit = if removal_first { 7 } else { 12 };
        source.submit_action(envelope(OWNER, "direct", 0, debit).action);
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let run_deposit = |frame: &mut TickFrame<'_, '_, '_, '_, _, _, _>,
                                   hot: &mut World| {
                    let expected = hot.action_to_event(&front.original).unwrap();
                    let paid = frame
                        .contribute_direct_estate_deposit(&front, None, &[], MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap();
                    assert_eq!(WorldEventBody::Domain(paid.value().clone()), expected);
                    hot.append_event(expected, None).unwrap();
                };
                if removal_first {
                    let removal = frame
                        .contribute(|ctx| {
                            frame.materials.prepare_ledger_writes(
                                &ledger,
                                || [("ore", 0)].into_iter(),
                                true,
                                MAX,
                                ctx,
                            )
                        })
                        .unwrap();
                    removal.apply(&mut frame.materials);
                    hot.state
                        .material_ledgers
                        .get_mut(&ledger)
                        .unwrap()
                        .remove("ore");
                } else {
                    run_deposit(frame, &mut hot);
                }
                for _ in 0..2 {
                    let published = frame
                        .contribute_recorded_organization_custody(&settle, &[], MAX, |body, _| {
                            assert_eq!(body.value(), &settle);
                            Ok(true)
                        })
                        .unwrap()
                        .expect("recorded custody")
                        .unwrap();
                    assert_eq!(published.value(), &settle);
                    hot.append_event(WorldEventBody::Domain(settle.clone()), None)
                        .unwrap();
                }
                let mut stale = settle.clone();
                let DomainEvent::WorldRuleCommitted {
                    request_id,
                    command:
                        WorldRuleCommandV1::OrganizationContinuity {
                            command: Command::SettleEstateAsset { effect_ref, .. },
                        },
                    ..
                } = &mut stale
                else {
                    unreachable!("custody fixture");
                };
                *request_id = "stale-refund".into();
                *effect_ref = oasis7_world_state::world_rules::request_key(OWNER, request_id);
                let expected_error = hot
                    .append_event(WorldEventBody::Domain(stale.clone()), None)
                    .unwrap_err();
                let Some(Err(paid_error)) = frame
                    .contribute_recorded_organization_custody(&stale, &[], MAX, |_, _| {
                        panic!("stale custody must never reach event admission")
                    })
                    .unwrap()
                else {
                    panic!("expected the native stale custody rejection");
                };
                assert_eq!(format!("{:?}", &*paid_error), format!("{expected_error:?}"));

                if removal_first {
                    run_deposit(frame, &mut hot);
                }
                let expected = if removal_first { 0 } else { 7 };
                assert_eq!(hot.state.material_ledgers[&ledger]["ore"], expected);
                frame
                    .contribute(|ctx| {
                        let edits = frame.materials.organization_material_edits(ctx)?;
                        assert_eq!(edits[&ledger]["ore"], TickMaterialCellEdit::Set(expected));
                        assert_eq!(frame.organization.entries.len(), 2);
                        let custody = if removal_first { 0 } else { 1 };
                        let Entry::Effect(paid, _) = &frame.organization.entries[custody] else {
                            panic!("accepted custody row");
                        };
                        assert!(paid.shared_custody);
                        assert_estate(&paid.delta, &hot.state);
                        let read = frame.agents.read(OWNER, ctx)?.unwrap();
                        assert_eq!(read.last_active(), hot.state.agents[OWNER].last_active);
                        let native = &hot.state.agents[OWNER].mailbox;
                        assert_eq!(read.mailbox().len(ctx)?, native.len());
                        for (i, event) in native.iter().enumerate() {
                            assert_eq!(read.mailbox().get(i, ctx)?, Some(event));
                        }
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }
}

#[test]
fn exact_custody_replay_with_a_missing_actor_rejects_without_refunding_again() {
    let (mut source, event, _) = custody_fixture();
    let ledger = MaterialLedgerId::agent(OWNER);
    source
        .append_event(WorldEventBody::Domain(event.clone()), None)
        .unwrap();
    source.state.agents.remove(OWNER);
    let expected = source.state.material_ledgers[&ledger]["ore"];
    let mut native = source.clone();
    let native_error = native
        .append_event(WorldEventBody::Domain(event.clone()), None)
        .unwrap_err();
    assert!(
        matches!(&native_error, WorldError::ResourceBalanceInvalid { reason } if reason == "actor_not_found")
    );
    assert_eq!(native.state.material_ledgers[&ledger]["ore"], expected);

    with_frame(
        source,
        || false,
        |frame, _| {
            let Some(Err(result)) = frame
                .contribute_recorded_organization_custody(&event, &[], MAX, |_, _| {
                    panic!("native actor rejection precedes event admission")
                })
                .unwrap()
            else {
                panic!("expected actor rejection");
            };
            assert_eq!(format!("{:?}", &*result), format!("{native_error:?}"));
            frame
                .contribute(|ctx| {
                    assert!(frame.organization.entries.is_empty());
                    assert!(frame.materials.organization_material_edits(ctx)?.is_empty());
                    assert!(frame.agents.read(OWNER, ctx)?.is_none());
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn custody_can_install_its_estate_at_raw_zero_without_a_second_credit() {
    let (mut source, event, _) = custody_fixture();
    let mailbox_before = source.state.agents[OWNER].mailbox.clone();
    let owner = MaterialLedgerId::agent(OWNER);
    let mut native = source.clone();
    let hot_rows = native.state.material_ledgers.get_mut(&owner).unwrap();
    hot_rows.insert("ore".into(), -7);
    native
        .append_event(WorldEventBody::Domain(event.clone()), None)
        .unwrap();
    assert_eq!(native.state.material_ledgers[&owner].get("ore"), Some(&0));

    let memory = MemoryBudget::new(MAX, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), MAX as u64, || false).unwrap();
    let fence = ExecutionFence {
        parent_commit: [9; 32],
        parent_roots: [8; 32],
        authority: AuthorityBinding {
            token: [7; 32],
            epoch: 6,
        },
    };
    let edits = BTreeMap::from([(
        owner.clone(),
        BTreeMap::from([("ore".into(), TickMaterialCellEdit::Set(-7))]),
    )]);
    let mut candidate = OrganizationRows::new(&source, fence, &mut ctx).unwrap();
    let OrganizationPreparation::Changed(prepared) = candidate
        .prepare_with_material_sources(
            &event,
            source.state.time,
            OrganizationPrepareSources {
                actors: None,
                loans: &[],
                material_edits: Some(&edits),
            },
            MAX,
            &mut ctx,
        )
        .unwrap()
    else {
        panic!("paid custody");
    };
    let OrganizationEffect::Case(case) = &prepared.delta else {
        panic!("custody case")
    };
    let OrganizationCaseChange::Custody(change) = &case.change else {
        panic!("custody credit")
    };
    assert_eq!(change.credit.balance, 0);
    candidate
        .prepare_shared_material_entry(prepared.delta, prepared.fee, true, MAX, &mut ctx)
        .unwrap()
        .apply(&mut candidate);
    let installed = candidate.seal(MAX, &mut ctx).unwrap();
    let mut published = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    installed
        .install(&mut source, fence, &mut published)
        .unwrap();

    let expected = serde_cbor::to_vec(&native.state.world_rules).unwrap();
    assert_eq!(
        serde_cbor::to_vec(&source.state.world_rules).unwrap(),
        expected
    );
    assert_eq!(source.state.material_ledgers[&owner]["ore"], 12);
    assert_eq!(source.state.agents[OWNER].mailbox, mailbox_before);
}

#[test]
fn late_custody_cancellation_leaves_no_credit_receipt_or_mailbox() {
    let (source, event, _) = custody_fixture();
    let mailbox_before = source.state.agents[OWNER].mailbox.clone();
    let cancel = Cell::new(false);
    with_frame(
        source,
        || cancel.get(),
        |frame, memory| {
            let before = memory.used();
            let result =
                frame.contribute_recorded_organization_custody(&event, &[], MAX, |_, _| {
                    cancel.set(true);
                    Ok(true)
                });
            assert!(result.is_err());
            assert!(frame.organization.entries.is_empty());
            assert_eq!(memory.used(), before);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), MAX as u64, || false).unwrap();
            assert!(
                frame
                    .materials
                    .organization_material_edits(&mut ctx)
                    .unwrap()
                    .is_empty()
            );
            let actor = frame.agents.read(OWNER, &mut ctx).unwrap().unwrap();
            let mailbox = actor.mailbox();
            assert_eq!(mailbox.len(&mut ctx).unwrap(), mailbox_before.len());
            for (index, event) in mailbox_before.iter().enumerate() {
                assert_eq!(mailbox.get(index, &mut ctx).unwrap(), Some(event));
            }
        },
    );
}
