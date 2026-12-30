use super::*;
use crate::agent_state::AgentState;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_resource::ResourceStock;

#[test]
fn collection_balances_match_ordered_stock_operations() {
    use ResourceKind::{Data, Electricity};
    for electricity in [i64::MIN, -1, 0, 1, i64::MAX] {
        for data in [i64::MIN, -2, -1, 0, 1, i64::MAX] {
            for (cost, amount) in [(1, 1), (1, i64::MAX), (i64::MAX, 2)] {
                // Decoded legacy stock can contain negative balances.
                let mut original = ResourceStock::new();
                original.amounts.insert(Electricity, electricity);
                original.amounts.insert(Data, data);
                let expected = original
                    .remove(Electricity, cost)
                    .map_err(CollectionBalanceError::ElectricityDebit)
                    .and_then(|()| {
                        original
                            .add(Data, amount)
                            .map_err(CollectionBalanceError::DataCredit)
                    })
                    .map(|()| CollectionBalances {
                        electricity: original.get(Electricity),
                        data: original.get(Data),
                    });
                assert_eq!(
                    CollectionBalances { electricity, data }.settle(cost, amount),
                    expected,
                    "electricity={electricity}, data={data}, cost={cost}, amount={amount}"
                );
            }
        }
    }
}

fn collector_state(electricity: i64, data: i64) -> WorldState {
    let mut state = WorldState::default();
    let mut actor = AgentState::new("collector", GeoPos::new(0, 0, 0));
    actor
        .resources
        .amounts
        .insert(ResourceKind::Electricity, electricity);
    actor.resources.amounts.insert(ResourceKind::Data, data);
    state
        .agents
        .insert("collector".into(), AgentCell::new(actor, 1));
    state
}

fn collection() -> DomainEvent {
    DomainEvent::DataCollected {
        collector_agent_id: "collector".into(),
        electricity_cost: 2,
        data_amount: 3,
    }
}

#[test]
fn collection_replay_preserves_debit_precedence_and_credit_diagnostics() {
    for (electricity, expected) in [
        (1, "data collection electricity debit failed: Insufficient { kind: Electricity, requested: 2, available: 1 }".to_string()),
        (2, format!("data collection data credit failed: Overflow {{ kind: Data, current: {}, delta: 3 }}", i64::MAX)),
    ] {
        let state = collector_state(electricity, i64::MAX);
        let result = PreparedEconomyDataEvent::prepare(&state, &collection(), 4);
        let WorldError::ResourceBalanceInvalid { reason } = result.unwrap_err() else {
            panic!("expected a balance error");
        };
        assert_eq!(reason, expected);
        let actor = &state.agents["collector"];
        assert_eq!(actor.state.resources.get(ResourceKind::Electricity), electricity);
        assert_eq!(actor.state.resources.get(ResourceKind::Data), i64::MAX);
        assert_eq!(actor.last_active, 1);
    }
}

#[test]
fn collection_replay_removes_zero_entries_only_on_install() {
    let mut state = collector_state(2, -3);
    let prepared = PreparedEconomyDataEvent::prepare(&state, &collection(), 4).unwrap();
    assert_eq!(state.agents["collector"].state.resources.amounts.len(), 2);
    prepared.install_infallible(&mut state);
    let actor = &state.agents["collector"];
    assert!(actor.state.resources.amounts.is_empty());
    assert_eq!(actor.last_active, 4);
}
