use super::*;
use crate::{CausedBy, WorldEventBody};
use activity_close::tests::{continuity, continuity_mut, registered, setup, start_source};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{approve, hot_install, io, register, work};

const LIMIT: usize = 1 << 24;

fn journal_event(id: u64) -> WorldEvent {
    WorldEvent {
        id,
        time: 6,
        caused_by: Some(CausedBy::Action(2)),
        body: WorldEventBody::Domain(DomainEvent::AgentRegistered {
            agent_id: "existing".into(),
            pos: GeoPos::new(1, 1, 0),
            registration_contract_version: 0,
        }),
    }
}

fn native_body(
    registration: &OrganizationRegistrationV1,
    actor: &str,
    now: u64,
    previous: &WorldEvent,
) -> DomainEvent {
    let through_event_hash = crate::util::hash_json(previous).unwrap();
    let catalog_root = activity_catalog_root(registration).unwrap();
    let close_hash = activity_close_commitment(
        registration,
        now,
        registration.activity_close_hash.as_deref(),
        &catalog_root,
        previous.id,
        &through_event_hash,
    )
    .unwrap();
    DomainEvent::WorldRuleCommitted {
        action_id: 0,
        actor_id: actor.into(),
        request_id: format!(
            "organization-activity-close:{}:{now}",
            short_id(&registration.organization_id),
        ),
        command: WorldRuleCommandV1::OrganizationContinuity {
            command: Command::CloseActivityTick {
                organization_id: registration.organization_id.clone(),
                through_world_tick: now,
                previous_close_hash: registration.activity_close_hash.clone(),
                source_catalog_root: catalog_root,
                through_event_id: previous.id,
                through_event_hash,
                close_hash,
            },
        },
        governance_epoch: 0,
        world_binding: Some(registration.world_binding.clone()),
    }
}

#[test]
fn close_census_uses_native_order_and_the_immediately_previous_journal_event() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let mut other = registered(&base).clone();
    other.organization_id = "a-embedded".into();
    continuity_mut(&mut base)
        .registrations
        .insert("z-outer".into(), other);
    let now = 6;
    let first_anchor = journal_event(20);
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let targets = ctx
        .prepare_organization_activity_close_census(
            read,
            now,
            Some("world"),
            Some(&first_anchor),
            LIMIT,
        )
        .unwrap();
    assert_eq!(targets.len(), 2);
    let first = ctx
        .prepare_organization_activity_close_event(&targets, 0, &first_anchor, LIMIT)
        .unwrap();
    assert_eq!(
        &*first,
        &native_body(registered(&base), "owner", now, &first_anchor)
    );
    let changed_anchor = WorldEvent {
        caused_by: None,
        ..first_anchor.clone()
    };
    let changed = ctx
        .prepare_organization_activity_close_event(&targets, 0, &changed_anchor, LIMIT)
        .unwrap();
    assert_eq!(
        &*changed,
        &native_body(registered(&base), "owner", now, &changed_anchor)
    );
    assert_ne!(&*changed, &*first);
    let mut installed = base.clone();
    hot_install(&mut installed, &first, now);
    assert_eq!(
        registered(&installed).activity_last_closed_event_id,
        Some(20)
    );

    let next_anchor = WorldEvent {
        id: 21,
        time: now,
        caused_by: None,
        body: WorldEventBody::Domain((*first).clone()),
    };
    let second = ctx
        .prepare_organization_activity_close_event(&targets, 1, &next_anchor, LIMIT)
        .unwrap();
    assert_eq!(
        &*second,
        &native_body(
            &continuity(&base).registrations["z-outer"],
            "owner",
            now,
            &next_anchor
        ),
    );
    assert!(
        ctx.prepare_organization_activity_close_census(read, now, Some("world"), None, LIMIT)
            .unwrap()
            .is_empty()
    );
    assert!(
        ctx.prepare_organization_activity_close_census(
            read,
            now,
            Some("different"),
            Some(&first_anchor),
            LIMIT
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        ctx.prepare_organization_activity_close_census(
            OrganizationAvailabilityRead::from_world(&installed),
            now,
            Some("world"),
            Some(&first_anchor),
            LIMIT,
        )
        .unwrap()
        .iter()
        .all(|target| target.organization_id != "org")
    );
}

#[test]
fn close_census_borrows_registered_sources_and_current_actor_fallback() {
    let mut base = setup();
    let row = continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap();
    row.controller_bindings
        .insert("member".into(), row.controller_bindings["owner"].clone());
    let source = register(&base, "contract-a");
    approve(&mut base, &source);
    let now = 6;
    let anchor = journal_event(20);
    let mut native = base.clone();
    hot_install(&mut native, &source, 5);
    native.agents.remove("owner");
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    assert!(
        ctx.prepare_organization_activity_close_census(
            read,
            now,
            Some("world"),
            Some(&anchor),
            LIMIT
        )
        .unwrap()
        .is_empty()
    );
    let source = ctx
        .prepare_organization_registration(read, &source, 5, LIMIT)
        .unwrap()
        .unwrap();
    let stages = [
        OrganizationActivityStage::Registration(source.change()),
        OrganizationActivityStage::Actor {
            key: "owner",
            row: None,
        },
    ];
    let read = read.with_staged_activity(&stages);
    let targets = ctx
        .prepare_organization_activity_close_census(read, now, Some("world"), Some(&anchor), LIMIT)
        .unwrap();
    assert_eq!(targets.len(), 1);
    let produced = ctx
        .prepare_organization_activity_close_event(&targets, 0, &anchor, LIMIT)
        .unwrap();
    let native_registration = registered(&native);
    let fallback = native_registration
        .controller_bindings
        .keys()
        .find(|actor| native.agents.contains_key(actor.as_str()))
        .unwrap();
    assert_eq!(
        &*produced,
        &native_body(native_registration, fallback, now, &anchor)
    );
    drop(produced);
    let baseline = memory.used();
    assert!(matches!(
        ctx.prepare_organization_activity_close_event(&targets, 0, &anchor, 1),
        Err(OrganizationAvailabilityError::Control(_))
    ));
    assert_eq!(memory.used(), baseline);
    let mut cancelled_io = io();
    let mut cancelled =
        ControlPageContext::new(&memory, &mut cancelled_io, work(), 1 << 20, || true).unwrap();
    assert!(matches!(
        cancelled.prepare_organization_activity_close_census(
            read,
            now,
            Some("world"),
            Some(&anchor),
            LIMIT
        ),
        Err(OrganizationAvailabilityError::Control(_))
    ));
    drop(cancelled);
    assert_eq!(memory.used(), baseline);
    let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut foreign_io = io();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut foreign_io, work(), 1 << 20, || false).unwrap();
    assert!(matches!(
        foreign_ctx.prepare_organization_activity_close_event(&targets, 0, &anchor, LIMIT),
        Err(OrganizationAvailabilityError::Control(
            ControlPageError::Invalid("organization activity close census pool")
        ))
    ));
}
