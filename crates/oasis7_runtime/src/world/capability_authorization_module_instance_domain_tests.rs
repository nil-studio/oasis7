//! Narrow module-instance event DATA lane; not lifecycle eligibility.
use super::*;
use crate::{CausedBy, DomainEvent, WorldEvent};
use oasis7_agent_api::world_action::{ModuleInstallTarget, ResourceKind};
fn bodies() -> [DomainEvent; 3] {
    [
        DomainEvent::ModuleInstalled {
            installer_agent_id: "owner".into(),
            instance_id: "instance".into(),
            module_id: "module".into(),
            module_version: "v1".into(),
            wasm_hash: "hash1".into(),
            install_target: ModuleInstallTarget::SelfAgent,
            active: true,
            proposal_id: 11,
            manifest_hash: "manifest1".into(),
            fee_kind: ResourceKind::Data,
            fee_amount: 3,
        },
        DomainEvent::ModuleUpgraded {
            upgrader_agent_id: "owner".into(),
            instance_id: "instance".into(),
            module_id: "module".into(),
            from_module_version: "v1".into(),
            to_module_version: "v2".into(),
            wasm_hash: "hash2".into(),
            install_target: ModuleInstallTarget::LocationInfrastructure {
                location_id: "site".into(),
            },
            active: false,
            proposal_id: 12,
            manifest_hash: "manifest2".into(),
            fee_kind: ResourceKind::Electricity,
            fee_amount: 4,
        },
        DomainEvent::ModuleRollbackApplied {
            operator_agent_id: "owner".into(),
            instance_id: "instance".into(),
            module_id: "module".into(),
            from_module_version: "v2".into(),
            to_module_version: "v1".into(),
            wasm_hash: "hash1".into(),
            from_wasm_hash: Some("hash2".into()),
            from_release_request_id: Some(19),
            install_target: ModuleInstallTarget::SelfAgent,
            active: true,
            proposal_id: 13,
            manifest_hash: "manifest3".into(),
            fee_kind: ResourceKind::Data,
            fee_amount: 5,
        },
    ]
}
#[test]
fn instance_lane_accepts_only_three_literal_bodies_and_exact_action_cause() {
    for body in bodies() {
        let mut event = WorldEvent {
            id: 1,
            time: 2,
            caused_by: Some(CausedBy::Action(7)),
            body: WorldEventBody::Domain(body),
        };
        assert!(EventDomain::ModuleInstance(7).accepts(&event));
        assert!(!EventDomain::ModuleInstance(8).accepts(&event));
        assert!(!EventDomain::Module.accepts(&event));
        assert!(!EventDomain::BodyUpdate(7).accepts(&event));
        assert!(!EventDomain::CoreActor(7).accepts(&event));
        for cause in [
            None,
            Some(CausedBy::Effect {
                intent_id: "intent".into(),
            }),
        ] {
            event.caused_by = cause;
            assert!(!EventDomain::ModuleInstance(7).accepts(&event));
        }
    }
    let event = WorldEvent {
        id: 1,
        time: 2,
        caused_by: Some(CausedBy::Action(7)),
        body: WorldEventBody::Domain(DomainEvent::BodyInterfaceExpandRejected {
            agent_id: "owner".into(),
            consumed_item_id: "item".into(),
            reason: "no".into(),
        }),
    };
    assert!(!EventDomain::ModuleInstance(7).accepts(&event));
}

#[test]
fn actual_instance_append_gates_metadata_pool_domain_before_callbacks() {
    use crate::world::World;
    use crate::world::paged_actions::tests::{
        bootstrap, limits, owner_world, pages, parent, quota, work,
    };
    use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_world_state::control_page_cbor::ControlPageContext;
    use std::cell::Cell;
    for mode in 0..4 {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(World::new(), &p);
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &p,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = p.clone();
        let io =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &io).unwrap();
        let cause = CausedBy::Action(7);
        let meta = stage.current_event_metadata(Some(&cause));
        let mut source = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: Some(cause),
            body: WorldEventBody::Domain(bodies().into_iter().next().unwrap()),
        };
        if mode == 1 {
            source.id = source.id.wrapping_add(1);
        }
        if mode == 3 {
            source.caused_by = None;
        }
        let foreign = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut fq = quota();
        let mut fc = ControlPageContext::new(&foreign, &mut fq, work(), 1000000, || false).unwrap();
        let event = if mode == 2 {
            fc.clone_tick_event_graph(&source, 1 << 20).unwrap()
        } else {
            io.with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
                .unwrap()
        };
        let pre = Cell::new(0);
        let apply = Cell::new(0);
        let result = stage.append_indexed_module_instance_event_using(
            &io,
            7,
            event,
            |_, event| {
                assert_eq!(event, &source);
                pre.set(pre.get() + 1);
                Ok(())
            },
            |_, body| {
                assert_eq!(body, &source.body);
                apply.set(apply.get() + 1);
                Ok(())
            },
        );
        if mode == 0 {
            assert_eq!(result.unwrap(), source.id);
            assert_eq!(pre.get(), 1);
            assert_eq!(apply.get(), 1);
            assert!(!io.has_failure());
        } else {
            let error = result.unwrap_err();
            let expected = if mode == 2 {
                "ordinary module event memory pool mismatch"
            } else {
                "ordinary module event metadata or domain mismatch"
            };
            assert!(matches!(
                error,
                PagedActionError::Page(ControlPageError::Invalid(reason)) if reason == expected
            ));
            assert_eq!(pre.get(), 0);
            assert_eq!(apply.get(), 0);
            // The diagnostic slot transfers its first cause into the error;
            // poison remains sticky in both actual owners after that move.
            assert!(!io.has_failure());
            io.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
            });
        }
    }
}
