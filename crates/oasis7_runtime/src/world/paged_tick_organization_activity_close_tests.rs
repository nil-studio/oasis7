use super::super::super::build_factory::tests::with_frame;
use super::super::tests::custody_fixture;
use super::*;
use crate::{WorldEvent, WorldEventBody};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::world_rules::OrganizationActivityContractSourceV1;
use std::cell::Cell;

const MAX: usize = 1 << 20;

fn fixture() -> World {
    let (mut world, _, _) = custody_fixture();
    let rules = world.state.world_rules.as_mut().unwrap();
    let continuity = &mut rules.organization_continuity;
    let row = continuity.registrations.get_mut("org").unwrap();
    let binding = row.controller_bindings["owner"].clone();
    let source_tick = row.enabled_at_world_tick;
    row.activity_observation_started_at_world_tick = Some(source_tick);
    row.activity_sources.insert(
        "contract-gap".into(),
        OrganizationActivityContractSourceV1 {
            contract_id: "contract-gap".into(),
            terms_hash: "retained-catalogue-terms".into(),
            creator_binding: binding.clone(),
            counterparty_binding: binding,
            registered_at_world_tick: source_tick,
            registration_receipt: "retained-catalogue-receipt".into(),
            world_binding: row.world_binding.clone(),
        },
    );
    let mut next = row.clone();
    next.organization_id = "z-second".into();
    continuity.registrations.insert("z-second".into(), next);
    world.state.time = source_tick;
    world
}

fn module_failure(detail: &str) -> WorldEventBody {
    WorldEventBody::ModuleCallFailed(ModuleCallFailure {
        module_id: "fixture-module".into(),
        trace_id: "fixture-stage".into(),
        code: ModuleCallErrorCode::Trap,
        detail: detail.into(),
    })
}

#[test]
fn native_close_tail_rebinds_second_close_to_first_admitted_original() {
    let mut source = fixture();
    source
        .append_event(module_failure("retained prefix"), None)
        .unwrap();
    let mut native = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            native.state.time = frame.clock.time();
            native
                .append_event(module_failure("current private tick"), None)
                .unwrap();
            let prefix = native.journal.events.last().unwrap().clone();
            frame.ensure_tick_journal_stage().unwrap();
            let stage = frame.commands.stage.as_ref().unwrap();
            let meta = stage.module_event_metadata();
            let event = WorldEvent {
                id: meta.id,
                time: meta.time,
                caused_by: None,
                body: module_failure("current private tick"),
            };
            assert_eq!(event, prefix);
            let paid = frame
                .contribute(|ctx| Ok(ctx.clone_tick_event_graph(&event, MAX)?))
                .unwrap();
            frame
                .commands
                .stage
                .as_mut()
                .unwrap()
                .append_indexed_module_event(frame.control, paid)
                .unwrap();

            let expected = native.process_organization_activity_tick_close().unwrap();
            assert_eq!(expected.len(), 2);
            assert_eq!(
                frame
                    .contribute_organization_activity_closes(&[], MAX)
                    .unwrap(),
                2
            );
            let stage = frame.commands.stage.as_ref().unwrap();
            let journal: Vec<_> = stage.retained_event_prefix().unwrap().collect();
            let actual = &journal[journal.len() - 2..];
            let expected_events: Vec<_> = expected.iter().collect();
            assert_eq!(actual, expected_events.as_slice());
            for (event, prior) in actual.iter().zip([&prefix, &expected[0]]) {
                let WorldEventBody::Domain(DomainEvent::WorldRuleCommitted {
                    action_id: 0,
                    governance_epoch: 0,
                    command:
                        WorldRuleCommandV1::OrganizationContinuity {
                            command:
                                Command::CloseActivityTick {
                                    through_event_id,
                                    through_event_hash,
                                    ..
                                },
                        },
                    ..
                }) = &event.body
                else {
                    panic!("native activity close");
                };
                assert!(event.caused_by.is_none());
                assert_eq!(*through_event_id, prior.id);
                assert_eq!(*through_event_hash, crate::util::hash_json(prior).unwrap());
            }
            let registrations = &native
                .state
                .world_rules
                .as_ref()
                .unwrap()
                .organization_continuity
                .registrations;
            assert_eq!(frame.organization.entries.len(), 2);
            for (i, key) in ["org", "z-second"].into_iter().enumerate() {
                let Entry::Effect(paid, _) = &frame.organization.entries[i] else {
                    panic!("funded close effect");
                };
                let OrganizationEffect::Close(delta) = &paid.delta else {
                    panic!("activity close delta");
                };
                let actual = &delta.watermark;
                let native = &registrations[key];
                assert_eq!(delta.organization_id, key);
                assert_eq!(actual.close_cursor, native.activity_close_cursor_world_tick);
                assert_eq!(
                    Some(&actual.close_hash),
                    native.activity_close_hash.as_ref()
                );
                assert_eq!(
                    Some(actual.last_event_id),
                    native.activity_last_closed_event_id
                );
                assert_eq!(
                    Some(&actual.last_event_hash),
                    native.activity_last_closed_event_hash.as_ref()
                );
                assert_eq!(actual.paused_reason, native.activity_evidence_paused_reason);
            }
            assert_eq!(
                frame
                    .contribute_organization_activity_closes(&[], MAX)
                    .unwrap(),
                0
            );
            assert_eq!(frame.organization.entries.len(), 2);
        },
    );
}

#[test]
fn missing_anchor_and_cancelled_closes_do_not_append_or_publish_rows() {
    let mut source = fixture();
    source.journal.events.clear();
    with_frame(
        source.clone(),
        || false,
        |frame, _| {
            assert_eq!(
                frame
                    .contribute_organization_activity_closes(&[], MAX)
                    .unwrap(),
                0
            );
            assert!(frame.organization.entries.is_empty());
            assert!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .retained_event_prefix()
                    .unwrap()
                    .next()
                    .is_none()
            );
        },
    );
    source
        .append_event(module_failure("retained prefix"), None)
        .unwrap();
    let cancelled = Cell::new(false);
    with_frame(
        source,
        || cancelled.get(),
        |frame, _| {
            frame.ensure_tick_journal_stage().unwrap();
            let expected = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .retained_event_prefix()
                .unwrap()
                .count();
            cancelled.set(true);
            assert!(matches!(
                frame.contribute_organization_activity_closes(&[], MAX),
                Err(OrganizationActivityCloseFailure::Runtime(_)),
            ));
            assert!(frame.organization.entries.is_empty());
            assert_eq!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .retained_event_prefix()
                    .unwrap()
                    .count(),
                expected,
            );
        },
    );
}
