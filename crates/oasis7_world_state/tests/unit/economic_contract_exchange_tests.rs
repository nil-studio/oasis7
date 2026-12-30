use super::super::{
    AgentCell, DomainEvent, EconomicContractFulfillmentKind, PreparedEconomicContractEvent,
    WorldError, WorldState,
};
use super::*;
use crate::agent_state::AgentState;
use oasis7_agent_api::world_action::GeoPos;

fn terms(partner: &str) -> EconomicContractState {
    EconomicContractState {
        contract_id: "deal".into(),
        creator_agent_id: "creator".into(),
        counterparty_agent_id: partner.into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Data,
        settlement_amount: 5,
        reputation_stake: 5,
        expires_at: 10,
        description: "sample".into(),
        status: EconomicContractStatus::Accepted,
        accepted_at: Some(3),
        settled_at: None,
        settlement_success: None,
        transfer_amount: 0,
        tax_amount: 0,
        settlement_notes: None,
    }
}

#[test]
fn exchange_checks_amounts_before_access_and_stops_at_first_unpaid_read() {
    use SettlementError::*;
    use SettlementFailure::*;
    let row = terms("partner");
    let check = |transfer, tax, funds, paid: bool| {
        prepare_exchange(
            &row,
            transfer,
            tax,
            &mut (),
            |_, id, _| {
                assert_eq!(id, "creator");
                Ok(funds)
            },
            |_, bytes| {
                assert_eq!(bytes, "creator".len());
                assert!(!paid);
                Err("budget")
            },
            |_, _| panic!("unpaid treasury read"),
        )
    };
    assert!(matches!(
        check(0, -1, None, true),
        Err(Invalid(Transfer(0)))
    ));
    assert!(matches!(check(1, -1, None, true), Err(Invalid(Tax(-1)))));
    assert!(matches!(
        check(i64::MAX, 1, None, true),
        Err(Invalid(DebitOverflow(i64::MAX, 1)))
    ));
    assert!(matches!(
        check(5, 1, None, true),
        Err(MissingAgent("creator"))
    ));
    assert!(matches!(
        check(5, 1, Some(5), true),
        Err(Invalid(Debit("creator", ResourceKind::Data, 6, 5)))
    ));
    assert!(matches!(check(5, 1, Some(6), false), Err(Source("budget"))));
}

#[test]
fn exchange_self_payment_reads_once_and_distinct_credit_preserves_legacy_stock() {
    for (partner, creator, credit, reads) in [
        ("creator", 9, None, vec!["creator", "compare", "treasury"]),
        (
            "partner",
            4,
            Some(-3),
            vec!["creator", "compare", "partner", "treasury"],
        ),
    ] {
        let row = terms(partner);
        let mut visited = Vec::new();
        let result = prepare_exchange(
            &row,
            5,
            1,
            &mut visited,
            |log, id, kind| {
                assert_eq!(kind, ResourceKind::Data);
                log.push(id);
                Ok::<_, ()>(Some(if id == "creator" { 10 } else { -8 }))
            },
            |log, bytes| {
                assert_eq!(bytes, "creator".len());
                log.push("compare");
                Ok(())
            },
            |log, _| {
                log.push("treasury");
                Ok(2)
            },
        )
        .unwrap();
        assert_eq!(
            result,
            ExchangeBalances {
                creator,
                counterparty: credit,
                treasury: 3
            }
        );
        assert_eq!(visited, reads);
    }
}

#[test]
fn exchange_replay_rejects_credit_then_treasury_overflow_before_publication() {
    let mut state = WorldState::default();
    let row = terms("partner");
    state
        .economic_contracts
        .insert(row.contract_id.clone(), row);
    let kind = ResourceKind::Data;
    for (id, amount) in [("creator", 10), ("partner", i64::MAX)] {
        let mut agent = AgentState::new(id, GeoPos::new(0, 0, 0));
        agent.resources.set(kind, amount).unwrap();
        state.agents.insert(id.into(), AgentCell::new(agent, 1));
    }
    state.resources.insert(kind, i64::MAX);
    let event = DomainEvent::EconomicContractSettled {
        contract_id: "deal".into(),
        operator_agent_id: "creator".into(),
        world_binding: None,
        success: true,
        transfer_amount: 4,
        tax_amount: 1,
        notes: "archived amount".into(),
        creator_reputation_delta: 0,
        counterparty_reputation_delta: 0,
    };
    for expected in [
        "economic contract settlement credit failed agent=partner kind=Data amount=4 overflow"
            .to_string(),
        format!(
            "economic contract settlement treasury overflow kind=Data current={} delta=1",
            i64::MAX
        ),
    ] {
        let error = PreparedEconomicContractEvent::prepare(&state, &event, 4).unwrap_err();
        assert!(
            matches!(error, WorldError::ResourceBalanceInvalid { reason } if reason == expected)
        );
        assert_eq!(state.agents["creator"].state.resources.get(kind), 10);
        assert_eq!(state.agents["creator"].last_active, 1);
        assert_eq!(
            state.economic_contracts["deal"].status,
            EconomicContractStatus::Accepted
        );
        state
            .agents
            .get_mut("partner")
            .unwrap()
            .state
            .resources
            .set(kind, 0)
            .unwrap();
    }
    state.resources.insert(kind, 2);
    let prepared = PreparedEconomicContractEvent::prepare(&state, &event, 4).unwrap();
    prepared.install_infallible(&mut state);
    assert_eq!(state.agents["creator"].state.resources.get(kind), 5);
    assert_eq!(state.agents["partner"].state.resources.get(kind), 4);
    assert_eq!(state.resources[&kind], 3);
    assert_eq!(state.economic_contracts["deal"].transfer_amount, 4);
}
