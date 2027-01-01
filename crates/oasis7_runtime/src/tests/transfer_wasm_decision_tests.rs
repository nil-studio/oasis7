//! #11605: compare the guest's event-derived positions and the host's current
//! state at each FIFO front. Direct Emit is an independent host check, even
//! for requests that the guest refuses before constructing an override.
use super::*;

// Historical binary from #8351 CI, run 47365657191, artifact 15857236234.
// Source HEAD 54ac407fbc27791bbf1ebce3bcb2615faaf86e68; tested tree
// 94c2157c5722f9c89103066b168e054dff654e73. Never rebuild this fixture.
// The original is checked in; ordinary native Wasmtime CI executes it.
pub(super) fn frozen_transfer_guest() -> (World, String, &'static [u8]) {
    let bytes: &[u8] =
        include_bytes!("../../tests/fixtures/action_legacy_guest_v1/m1.rule.transfer.wasm");
    assert_eq!(bytes.len(), 349_764);
    let hash = util::sha256_hex(bytes);
    assert_eq!(
        hash,
        "2d3a20151d9b8f7766ecc89a8353d0de10bb65c877e10bb898fbbec616cda316"
    );
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");

    let base_world = {
        let mut world = World::new();
        world.register_module_artifact(hash.clone(), bytes).unwrap();
        install_m1_transfer_rule_from_hash(&mut world, hash.clone());
        world
    };
    (base_world, hash, bytes)
}

#[test]
fn frozen_transfer_wasm_matches_native_fifo() {
    frozen_transfer_fifo();
}

type Prefix = (World, Vec<crate::WorldEvent>);

pub(crate) fn frozen_transfer_fifo() -> [Prefix; 2] {
    let (world, hash, bytes) = frozen_transfer_guest();
    compare_fifo(world, Some((&hash, bytes)))
}

// tier_full(wasm_fixture): Load the materialized M1 artifact in addition to the fast historical binary.
#[cfg(feature = "test_tier_full")]
#[test]
fn builtin_transfer_wasm_matches_native_fifo() {
    builtin_transfer_fifo();
}

// tier_full(wasm_fixture): load the current built guest instead of the historical bytes.
#[cfg(feature = "test_tier_full")]
pub(crate) fn builtin_transfer_fifo() -> [Prefix; 2] {
    compare_fifo(bootstrapped_m1_transfer_rule_world(), None)
}

struct Pair {
    id: ActionId,
    original: Action,
    effective: Action,
}

fn submit_pair(
    guest: &mut World,
    native: &mut World,
    to: &str,
    kind: ResourceKind,
    amount: i64,
) -> Pair {
    let original = Action::TransferResource {
        from_agent_id: "sender".into(),
        to_agent_id: to.into(),
        kind,
        amount,
    };
    let effective = Action::EmitResourceTransfer {
        from_agent_id: "sender".into(),
        to_agent_id: to.into(),
        kind,
        amount,
    };
    let id = guest.submit_action(original.clone());
    assert_eq!(native.submit_action(effective.clone()), id);
    Pair {
        id,
        original,
        effective,
    }
}

fn submit_both(guest: &mut World, native: &mut World, action: Action) {
    let id = guest.submit_action(action.clone());
    assert_eq!(native.submit_action(action), id);
}

fn terminal(world: &World, id: ActionId) -> &DomainEvent {
    let mut results = world.journal().events.iter().filter_map(|event| {
        if event.caused_by != Some(CausedBy::Action(id)) {
            return None;
        }
        match &event.body {
            WorldEventBody::Domain(
                result @ (DomainEvent::ResourceTransferred { .. }
                | DomainEvent::ActionRejected { .. }),
            ) => Some(result),
            _ => None,
        }
    });
    let result = results.next().expect("transfer terminal event");
    assert!(results.next().is_none(), "duplicate result for {id}");
    result
}

fn assert_pair<'a>(
    guest: &World,
    native: &'a World,
    pair: Pair,
    verdict: RuleVerdict,
) -> &'a DomainEvent {
    let id = pair.id;
    let mut trace = Vec::new();
    for event in &guest.journal().events {
        if event.caused_by != Some(CausedBy::Action(id)) {
            continue;
        }
        match &event.body {
            WorldEventBody::RuleDecisionRecorded(record) => {
                assert_eq!(record.action_id, id);
                assert_eq!(record.module_id, M1_TRANSFER_RULE_MODULE_ID);
                assert_eq!(record.stage, ModuleSubscriptionStage::PreAction);
                assert_eq!(record.verdict, verdict);
                assert_eq!(
                    record.override_action.as_ref(),
                    (verdict == RuleVerdict::Modify).then_some(&pair.effective)
                );
                trace.push("decision");
            }
            WorldEventBody::ActionOverridden(record) => {
                assert_eq!(record.action_id, id);
                assert_eq!(record.original_action, pair.original);
                assert_eq!(record.override_action, pair.effective);
                trace.push("override");
            }
            WorldEventBody::Domain(
                DomainEvent::ResourceTransferred { .. } | DomainEvent::ActionRejected { .. },
            ) => trace.push("result"),
            _ => {}
        }
    }
    let expected = terminal(native, id);
    if verdict == RuleVerdict::Modify {
        assert_eq!(trace, ["decision", "override", "result"]);
        assert_eq!(terminal(guest, id), expected);
    } else {
        assert_eq!(trace, ["decision", "result"]);
        assert!(matches!(
            terminal(guest, id),
            DomainEvent::ActionRejected {
                reason: RejectReason::RuleDenied { .. },
                ..
            }
        ));
    }
    expected
}

fn compare_fifo(mut guest: World, prepared: Option<(&str, &[u8])>) -> [Prefix; 2] {
    use ResourceKind::{Data, Electricity};
    use RuleVerdict::{Deny, Modify};

    let (mut sandbox, metrics) = transfer_rule_test_executor(prepared);
    for id in ["sender", "buyer"] {
        guest.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: pos(0, 0),
        });
    }
    transfer_rule_bootstrap(&mut guest, &mut sandbox, &metrics, prepared.is_some());
    for kind in [Data, Electricity] {
        guest.set_agent_resource_balance("sender", kind, 5).unwrap();
    }
    let mut native = guest.clone();

    // Both start and end co-located. A stale start-of-tick (or end-of-tick)
    // position cache must not authorize the first transfer.
    let move_buyer = |x| Action::MoveAgent {
        agent_id: "buyer".into(),
        to: pos(x, 0),
    };
    submit_both(&mut guest, &mut native, move_buyer(10));
    let distant = submit_pair(&mut guest, &mut native, "buyer", Electricity, 1);
    submit_both(&mut guest, &mut native, move_buyer(0));
    let funded = submit_pair(&mut guest, &mut native, "buyer", Electricity, 3);
    let short = submit_pair(&mut guest, &mut native, "buyer", Electricity, 3);

    // Access and stock are host checks even after a successful guest Modify.
    submit_both(
        &mut guest,
        &mut native,
        Action::GrantDataAccess {
            owner_agent_id: "sender".into(),
            grantee_agent_id: "buyer".into(),
        },
    );
    let granted = submit_pair(&mut guest, &mut native, "buyer", Data, 4);
    submit_both(
        &mut guest,
        &mut native,
        Action::RevokeDataAccess {
            owner_agent_id: "sender".into(),
            grantee_agent_id: "buyer".into(),
        },
    );
    let revoked = submit_pair(&mut guest, &mut native, "buyer", Data, 2);
    let same = submit_pair(&mut guest, &mut native, "sender", Data, 1);
    let zero = submit_pair(&mut guest, &mut native, "buyer", Electricity, 0);
    let missing = submit_pair(&mut guest, &mut native, "missing", Electricity, 1);
    let source = guest.clone();
    let direct = native.clone();
    let last_id = missing.id;
    guest.step_with_modules(&mut sandbox).unwrap();
    native.step().unwrap();

    assert!(matches!(
        assert_pair(&guest, &native, distant, Deny),
        DomainEvent::ActionRejected {
            reason: RejectReason::AgentsNotCoLocated { .. },
            ..
        }
    ));
    for pair in [funded, granted, same] {
        assert!(matches!(
            assert_pair(&guest, &native, pair, Modify),
            DomainEvent::ResourceTransferred { .. }
        ));
    }
    assert!(matches!(
        assert_pair(&guest, &native, short, Modify),
        DomainEvent::ActionRejected {
            reason: RejectReason::InsufficientResource {
                requested: 3,
                available: 2,
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        assert_pair(&guest, &native, revoked, Modify),
        DomainEvent::ActionRejected {
            reason: RejectReason::RuleDenied { notes }, ..
        } if notes.iter().any(|note| note.contains("missing access grant"))
    ));
    assert!(matches!(
        assert_pair(&guest, &native, zero, Deny),
        DomainEvent::ActionRejected {
            reason: RejectReason::InvalidAmount { amount: 0 },
            ..
        }
    ));
    assert!(matches!(
        assert_pair(&guest, &native, missing, Deny),
        DomainEvent::ActionRejected {
            reason: RejectReason::AgentNotFound { agent_id }, ..
        } if agent_id == "missing"
    ));

    for world in [&guest, &native] {
        for (kind, from, to) in [(Electricity, 2, 3), (Data, 1, 4)] {
            assert_eq!(world.agent_resource_balance("sender", kind).unwrap(), from);
            assert_eq!(world.agent_resource_balance("buyer", kind).unwrap(), to);
        }
    }
    let ordinary = prefix(source, &guest, last_id);
    // Direct Emit still shares the movement subscription. Keep the
    // module-free native oracle for terminal outcomes only.
    let mut direct_hot = direct.clone();
    direct_hot.step_with_modules(&mut sandbox).unwrap();
    let independent = prefix(direct, &direct_hot, last_id);
    // Direct Emit is an input. No guest decision or rewrite authorizes it.
    for event in &independent.1 {
        if let (
            Some(CausedBy::Action(id)),
            WorldEventBody::Domain(
                DomainEvent::ResourceTransferred { .. } | DomainEvent::ActionRejected { .. },
            ),
        ) = (&event.caused_by, &event.body)
        {
            assert_eq!(terminal(&direct_hot, *id), terminal(&native, *id));
        }
        assert!(!matches!(
            &event.body,
            WorldEventBody::RuleDecisionRecorded(_) | WorldEventBody::ActionOverridden(_)
        ));
    }
    [ordinary, independent]
}

fn prefix(source: World, result: &World, last_id: ActionId) -> Prefix {
    let events = &result.journal().events[source.journal().events.len()..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(last_id)))
        .unwrap();
    assert!(matches!(
        &events[end].body,
        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
    ));
    (source, events[..=end].to_vec())
}
