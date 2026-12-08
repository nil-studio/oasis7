//! Original whole-event JSON and real retained ownership for post-event routing.
use super::*;
use crate::{Action, CausedBy, DomainEvent, WorldEventBody};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure, ModuleEmitEvent};
use serde_json::json;
use std::collections::BTreeMap;

fn event(body: WorldEventBody, caused_by: Option<CausedBy>) -> WorldEvent {
    WorldEvent {
        id: u64::MAX,
        time: 19,
        caused_by,
        body,
    }
}
fn sources() -> Vec<WorldEvent> {
    vec![
        event(
            WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
                factory_id: "factory-界".into(),
                previous_durability_ppm: 700_000,
                durability_ppm: 699_000,
                reason: "depreciation_tick".into(),
            }),
            None,
        ),
        event(
            WorldEventBody::ActionOverridden(oasis7_world_state::rules::ActionOverrideRecord {
                action_id: 47,
                original_action: Action::WorldServiceIntent {
                    request: json!({"nested":[null, true, {"utf8":"🦀"}]}),
                },
                override_action: Action::MoveAgent {
                    agent_id: "actor".into(),
                    to: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
                },
            }),
            Some(CausedBy::Action(47)),
        ),
        event(
            WorldEventBody::ModuleEmitted(ModuleEmitEvent {
                module_id: "module".into(),
                trace_id: "trace".into(),
                kind: "note".into(),
                payload: json!({"numbers":[1,-7,3.25],"parts":[{"large":"x".repeat(1024)}]}),
            }),
            Some(CausedBy::Effect {
                intent_id: "effect-7".into(),
            }),
        ),
        event(
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id: 47,
                reason: crate::RejectReason::InsufficientResources {
                    deficits: BTreeMap::from([
                        (oasis7_agent_api::world_action::ResourceKind::Data, 3),
                        (oasis7_agent_api::world_action::ResourceKind::Electricity, 7),
                    ]),
                },
            }),
            Some(CausedBy::Action(47)),
        ),
        event(
            WorldEventBody::Domain(DomainEvent::MaterialTransferred {
                transfer_id: Some(47),
                requester_agent_id: "actor".into(),
                from_ledger: crate::MaterialLedgerId::world(),
                to_ledger: crate::MaterialLedgerId::agent("界-actor"),
                kind: "ore".into(),
                amount: 3,
                distance_km: 1,
                priority: Default::default(),
                route_id: None,
            }),
            Some(CausedBy::Action(47)),
        ),
        event(
            WorldEventBody::ModuleCallFailed(ModuleCallFailure {
                module_id: "module".into(),
                trace_id: "event-MAX-instance".into(),
                code: ModuleCallErrorCode::Interrupted,
                detail: "original failure".into(),
            }),
            None,
        ),
    ]
}
#[test]
fn complete_event_json_matches_original_and_retains_fee_after_sources_and_context_drop() {
    for source in sources() {
        let expected = serde_json::to_value(&source).unwrap();
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut q = crate::world::paged_actions::tests::quota();
        let mut ctx = ControlPageContext::new(
            &memory,
            &mut q,
            crate::world::paged_actions::tests::work(),
            1_000_000,
            || false,
        )
        .unwrap();
        let paid = world_event_json(&source, 8 << 20, &mut ctx).unwrap();
        assert_eq!(paid.value(), &expected);
        let retained = paid._fee.bytes();
        drop(source);
        drop(ctx);
        assert_eq!(memory.used(), retained);
        assert_eq!(paid.value(), &expected);
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn event_json_admission_limits_and_cancellation_never_escape_a_value_or_its_fee() {
    let mut cases = sources();
    let source = cases.pop().unwrap();
    for mode in 0..4 {
        const LIMIT: usize = 16 << 20;
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut q = crate::world::paged_actions::tests::quota();
        let mut work = crate::world::paged_actions::tests::work();
        if mode == 2 {
            work.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work, 1_000_000, || mode == 3).unwrap();
        let filler = (mode == 1).then(|| {
            memory
                .reserve(LIMIT - memory.used(), MemoryClass::Ordinary)
                .unwrap()
        });
        let maximum = if mode == 0 { 0 } else { 8 << 20 };
        let result = ctx.contribute(|ctx| {
            world_event_json(&source, maximum, ctx).map_err(PaidRouteJsonError::into_fatal)
        });
        assert!(result.is_err());
        assert!(ctx.is_poisoned());
        drop(result);
        drop(ctx);
        drop(filler);
        assert_eq!(memory.used(), 0);
    }
}
