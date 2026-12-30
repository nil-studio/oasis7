use super::*;

fn sample(status: EconomicContractStatus, stake: i64) -> EconomicContractState {
    EconomicContractState {
        contract_id: "deal".into(),
        creator_agent_id: "creator".into(),
        counterparty_agent_id: "partner".into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Data,
        settlement_amount: 5,
        reputation_stake: stake,
        expires_at: 10,
        description: "sample".into(),
        status,
        accepted_at: (status == EconomicContractStatus::Accepted).then_some(3),
        settled_at: None,
        settlement_success: None,
        transfer_amount: 0,
        tax_amount: 0,
        settlement_notes: None,
    }
}

#[test]
fn expiry_selection_rejects_service_and_terminal_rows_and_includes_deadline() {
    use EconomicContractStatus::*;
    for status in [Open, Accepted, Settled, Expired] {
        let mut row = sample(status, 5);
        let outstanding = matches!(status, Open | Accepted);
        assert!(AtomicContractExpiry::due_at(&row, 9).is_none());
        for now in [10, 11] {
            assert_eq!(
                AtomicContractExpiry::due_at(&row, now).is_some(),
                outstanding
            );
        }
        assert_eq!(
            AtomicContractExpiry::for_publication(&row).is_some(),
            outstanding
        );
        row.fulfillment_kind = EconomicContractFulfillmentKind::Service;
        assert!(AtomicContractExpiry::due_at(&row, 10).is_none());
        assert!(AtomicContractExpiry::for_publication(&row).is_none());
    }
}

#[test]
fn expiry_penalties_respect_status_floor_and_integer_rounding() {
    use EconomicContractStatus::*;
    for (status, stake, creator, partner) in [
        (Open, 5, -5, 0),
        (Accepted, 5, -5, -2),
        (Accepted, 1, -1, -1),
        (Accepted, i64::MIN, -1, -1),
        (Accepted, i64::MAX, -i64::MAX, -(i64::MAX / 2)),
    ] {
        let row = sample(status, stake);
        let due = AtomicContractExpiry::due_at(&row, 10).unwrap();
        assert_eq!(due.contract_id(), "deal");
        assert_eq!(
            due.event(),
            DomainEvent::EconomicContractExpired {
                contract_id: "deal".into(),
                creator_agent_id: "creator".into(),
                counterparty_agent_id: "partner".into(),
                creator_reputation_delta: creator,
                counterparty_reputation_delta: partner,
            }
        );
    }
}

#[test]
fn expiry_replay_preserves_recorded_deltas_and_rejects_a_second_publication() {
    let mut state = WorldState::default();
    let mut row = sample(EconomicContractStatus::Accepted, 5);
    row.settlement_notes = Some("previous".into());
    row.transfer_amount = 7;
    row.tax_amount = 2;
    state
        .economic_contracts
        .insert(row.contract_id.clone(), row.clone());
    // Replaying a journal event must never recalculate its deltas or due time.
    let event = DomainEvent::EconomicContractExpired {
        contract_id: "deal".into(),
        creator_agent_id: "creator".into(),
        counterparty_agent_id: "partner".into(),
        creator_reputation_delta: -9,
        counterparty_reputation_delta: -3,
    };
    let prepared = PreparedEconomicContractEvent::prepare(&state, &event, 8).unwrap();
    assert_eq!(state.economic_contracts["deal"], row);
    prepared.install_infallible(&mut state);
    assert_eq!(state.reputation_scores["creator"], -9);
    assert_eq!(state.reputation_scores["partner"], -3);
    assert_eq!(
        state.economic_contracts["deal"],
        EconomicContractState {
            status: EconomicContractStatus::Expired,
            settled_at: Some(8),
            settlement_success: Some(false),
            transfer_amount: 0,
            tax_amount: 0,
            settlement_notes: Some("auto expired by gameplay lifecycle".into()),
            ..row
        }
    );
    assert!(PreparedEconomicContractEvent::prepare(&state, &event, 10).is_err());
}
