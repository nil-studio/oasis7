use super::*;

#[test]
fn restricted_and_held_balances_rejected_while_liquid_oc_passes() {
    let blocked_explicit = EscrowFundingCheckInputV1 {
        available_liquid_oc: 1_000_000_000_000,
        restricted_starter_claim_oc: 500_000_000_000,
        held_oc: 0,
        requested_escrow_oc: 100_000_000_000,
        attempted_restricted_or_held_oc: 1,
    };
    assert_eq!(
        validate_liquid_oc_escrow_funding_v1(&blocked_explicit),
        Err(Phase4Wave3ContractErrorV1::RestrictedBalanceNotEligibleForEscrow)
    );

    let blocked_implicit_spill = EscrowFundingCheckInputV1 {
        available_liquid_oc: 50_000_000_000,
        restricted_starter_claim_oc: 200_000_000_000,
        held_oc: 0,
        requested_escrow_oc: 100_000_000_000,
        attempted_restricted_or_held_oc: 0,
    };
    assert_eq!(
        validate_liquid_oc_escrow_funding_v1(&blocked_implicit_spill),
        Err(Phase4Wave3ContractErrorV1::RestrictedBalanceNotEligibleForEscrow)
    );

    let ok_liquid = EscrowFundingCheckInputV1 {
        available_liquid_oc: 500_000_000_000,
        restricted_starter_claim_oc: 200_000_000_000,
        held_oc: 100_000_000_000,
        requested_escrow_oc: 500_000_000_000,
        attempted_restricted_or_held_oc: 0,
    };
    assert_eq!(
        validate_liquid_oc_escrow_funding_v1(&ok_liquid),
        Ok(500_000_000_000)
    );
}

#[test]
fn oversubscribed_storm_pool_and_corridor_dividend_conserve_every_smallest_u128_unit() {
    // Oversubscribed storm pool: 100 units across 3 equal claims of 60 -> 34, 33, 33 (sum == 100, unspent == 0)
    let mut claims = BTreeMap::new();
    claims.insert("ag-b".to_string(), 60);
    claims.insert("ag-a".to_string(), 60);
    claims.insert("ag-c".to_string(), 60);
    let (payouts, unspent) = distribute_storm_pool_claims_pro_rata_v1(100, &claims).unwrap();
    assert_eq!(unspent, 0);
    assert_eq!(payouts["ag-a"], 34);
    assert_eq!(payouts["ag-b"], 33);
    assert_eq!(payouts["ag-c"], 33);
    assert_eq!(payouts.values().copied().sum::<u128>(), 100);

    // High-magnitude u128 values (> u128::MAX intermediate product) succeed without overflow
    let huge_pool = 10_000_000_000_000_000_000_000_000_000u128;
    let mut huge_claims = BTreeMap::new();
    huge_claims.insert("ag-1".into(), huge_pool);
    huge_claims.insert("ag-2".into(), huge_pool * 2);
    let (huge_out, huge_rem) =
        distribute_storm_pool_claims_pro_rata_v1(huge_pool, &huge_claims).unwrap();
    assert_eq!(huge_rem, 0);
    assert_eq!(huge_out.values().copied().sum::<u128>(), huge_pool);

    // Voluntary corridor dividend rejects coercive public passage toll and conserves dust
    let mut shares = BTreeMap::new();
    shares.insert("p-1".into(), 3_334);
    shares.insert("p-2".into(), 3_333);
    shares.insert("p-3".into(), 3_333);
    assert_eq!(
        distribute_voluntary_corridor_dividend_v1(10, &shares, true),
        Err(Phase4Wave3ContractErrorV1::CoercivePublicPassageTollForbidden)
    );
    let div = distribute_voluntary_corridor_dividend_v1(10, &shares, false).unwrap();
    assert_eq!(div.values().copied().sum::<u128>(), 10);
}

#[test]
fn non_p2w_receipt_and_sc32_serial_pilot_exclusivity_enforced() {
    let mut bad_stock = BTreeMap::new();
    bad_stock.insert("iron_ingot".into(), 1);
    let bad_receipt = CoordinationEscrowReceiptV1 {
        receipt_id: "r-1".into(),
        escrow_kind: CoordinationEscrowKindV1::OutcomeBounty,
        subject_id: "b-1".into(),
        liquid_oc_escrow_delta: LiquidOcEscrowDeltaV1 {
            locked_in_oc: 0,
            payout_out_oc: 100,
            refunded_out_oc: 0,
        },
        world_resource_stock_delta: bad_stock,
        execution_and_chain_fee_delta: ExecutionAndChainFeeDeltaV1::default(),
        settled_at_tick: 50,
    };
    assert_eq!(
        bad_receipt.validate_non_p2w_split_invariants(),
        Err(Phase4Wave3ContractErrorV1::ForbiddenResourceMintInOcEscrow)
    );
    assert_eq!(bad_receipt.acquisition_work_units_credit(), 0);
    assert_eq!(bad_receipt.merit_track_credit(), 0);
    assert_eq!(bad_receipt.governance_voting_weight_bonus_bps(), 0);

    assert_eq!(
        validate_sc32_peacetime_pilot_activation_v1(
            false,
            None,
            PeacetimeInstitutionExemplarIdV1::StormInsurancePoolV1
        ),
        Err(Phase4Wave3ContractErrorV1::PilotNotActivated)
    );
    assert_eq!(
        validate_sc32_peacetime_pilot_activation_v1(
            true,
            Some(PeacetimeInstitutionExemplarIdV1::StormInsurancePoolV1),
            PeacetimeInstitutionExemplarIdV1::CorridorDividendCharterV1
        ),
        Err(Phase4Wave3ContractErrorV1::PilotExclusivityViolation)
    );
}
