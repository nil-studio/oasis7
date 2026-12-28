use oasis7_agent_api::phase4_peacetime_escrow_and_season::PeacetimeMilestoneDomainV1;

use super::*;

fn liquid_only(avail: u128, req: u128) -> EscrowFundingCheckInputV1 {
    EscrowFundingCheckInputV1 {
        available_liquid_oc: avail,
        restricted_starter_claim_oc: 0,
        held_oc: 0,
        requested_escrow_oc: req,
        attempted_restricted_or_held_oc: 0,
    }
}

#[test]
fn restricted_oc_blocked_and_three_escrows_conserve_u128_with_zero_resource_side_effects() {
    const OC: u128 = 1_000_000_000;
    let default_state = WorldState::default();
    assert_eq!(
        world_phase4_wave3_peacetime_mode(&default_state),
        Phase4Wave3RuleModeV1::LegacyDisabled
    );

    let mut led = PeacetimeCoordinationAndSeasonLedgerV1::new_active();

    // 1. Restricted balance attempt is unconditionally rejected.
    let bad_funding = EscrowFundingCheckInputV1 {
        available_liquid_oc: 10 * OC,
        restricted_starter_claim_oc: 100 * OC,
        held_oc: 0,
        requested_escrow_oc: 50 * OC,
        attempted_restricted_or_held_oc: 0,
    };
    let err = led
        .open_outcome_bounty_v1(OpenOutcomeBountyInputV1 {
            request_id: "req-b-bad".into(),
            bounty_id: "bounty-1".into(),
            poster_principal_id: "agent-a".into(),
            funding: bad_funding,
            predicate: OutcomeBountyPredicateV1::PioneerWindowCompliantTransfer {
                window_id: "win-1".into(),
                expected_recipient_id: "agent-a".into(),
            },
            opened_at_tick: 10,
            expires_at_tick: 100,
        })
        .unwrap_err();
    assert_eq!(
        err,
        Phase4Wave3ContractErrorV1::RestrictedBalanceNotEligibleForEscrow
    );

    // 2. Valid liquid OC outcome bounty lock + predicate settlement + cross-tick idempotent retry.
    let lock_rec = led
        .open_outcome_bounty_v1(OpenOutcomeBountyInputV1 {
            request_id: "req-b-open".into(),
            bounty_id: "bounty-1".into(),
            poster_principal_id: "agent-a".into(),
            funding: liquid_only(100 * OC, 40 * OC),
            predicate: OutcomeBountyPredicateV1::PioneerWindowCompliantTransfer {
                window_id: "win-1".into(),
                expected_recipient_id: "agent-a".into(),
            },
            opened_at_tick: 10,
            expires_at_tick: 100,
        })
        .unwrap();
    assert_eq!(lock_rec.liquid_oc_escrow_delta.locked_in_oc, 40 * OC);
    assert!(lock_rec.world_resource_stock_delta.is_empty());
    assert_eq!(lock_rec.acquisition_work_units_credit(), 0);
    assert_eq!(lock_rec.merit_track_credit(), 0);
    assert_eq!(lock_rec.governance_voting_weight_bonus_bps(), 0);

    let pay_rec = led
        .settle_outcome_bounty_v1(SettleOutcomeBountyInputV1 {
            request_id: "req-b-settle".into(),
            bounty_id: "bounty-1".into(),
            claimer_principal_id: "scout-b".into(),
            verified_world_receipt_id: "world-ev-77".into(),
            proof: OutcomeBountyProofFactsV1::PioneerWindowCompliantTransfer {
                window_id: "win-1".into(),
                actual_recipient_id: "agent-a".into(),
            },
            settled_at_tick: 55,
        })
        .unwrap();
    assert_eq!(pay_rec.liquid_oc_escrow_delta.payout_out_oc, 40 * OC);
    // Cross-tick retry with identical request_id returns exact stored receipt.
    let retry_pay = led
        .settle_outcome_bounty_v1(SettleOutcomeBountyInputV1 {
            request_id: "req-b-settle".into(),
            bounty_id: "bounty-1".into(),
            claimer_principal_id: "scout-b".into(),
            verified_world_receipt_id: "world-ev-77".into(),
            proof: OutcomeBountyProofFactsV1::PioneerWindowCompliantTransfer {
                window_id: "win-1".into(),
                actual_recipient_id: "agent-a".into(),
            },
            settled_at_tick: 150,
        })
        .unwrap();
    assert_eq!(retry_pay, pay_rec);

    // 3. Storm mutual-aid pool: over-pool claims settle pro-rata floor + remainder with zero deficit.
    for (req_id, who, amt) in [
        ("sm-c1", "member-1", 60_u128),
        ("sm-c2", "member-2", 40_u128),
    ] {
        led.open_or_contribute_storm_mutual_aid_v1(ContributeStormMutualAidInputV1 {
            request_id: req_id.into(),
            pool_id: "pool-s1".into(),
            sector_region_id: "sector-alpha".into(),
            opens_at_tick: 10,
            closes_at_tick: 50,
            contributor_principal_id: who.into(),
            funding: liquid_only(200, amt),
            current_tick: 20,
        })
        .unwrap();
    }
    for (req_id, who, lin, loss) in [
        ("cl-1", "victim-a", "storm-lin-1", 100_u128),
        ("cl-2", "victim-b", "storm-lin-2", 100_u128),
        ("cl-3", "victim-c", "storm-lin-3", 100_u128),
    ] {
        led.register_verified_storm_claim_v1(RegisterStormClaimInputV1 {
            request_id: req_id.into(),
            pool_id: "pool-s1".into(),
            claimant_principal_id: who.into(),
            storm_receipt_lineage_id: lin.into(),
            verified_loss_oc: loss,
        })
        .unwrap();
    }
    // Duplicate storm lineage across pools is blocked.
    assert_eq!(
        led.register_verified_storm_claim_v1(RegisterStormClaimInputV1 {
            request_id: "cl-dup".into(),
            pool_id: "pool-s1".into(),
            claimant_principal_id: "victim-a".into(),
            storm_receipt_lineage_id: "storm-lin-1".into(),
            verified_loss_oc: 50,
        })
        .unwrap_err(),
        Phase4Wave3ContractErrorV1::DuplicateStormReceiptLineage
    );
    let settled = led
        .settle_storm_mutual_aid_pool_v1("sm-settle-1", "pool-s1", 50)
        .unwrap();
    assert_eq!(settled.pool_total_oc, 100);
    assert_eq!(
        settled
            .claim_payouts_by_principal
            .values()
            .copied()
            .sum::<u128>(),
        100
    );
    assert_eq!(settled.claim_payouts_by_principal["victim-a"], 34);
    assert_eq!(settled.claim_payouts_by_principal["victim-b"], 33);
    assert_eq!(settled.claim_payouts_by_principal["victim-c"], 33);

    // 4. Commemorative sponsorship yields zero tariff/priority/vote/merit bonus.
    let sp_rec = led
        .record_commemorative_sponsorship_v1(RecordCommemorativeSponsorshipInputV1 {
            request_id: "sp-req-1".into(),
            sponsorship_id: "sp-1".into(),
            sponsor_principal_id: "patron-x".into(),
            target: SponsorshipTargetKindV1::PublicMicroDepotMaintenance {
                depot_id: "depot-north".into(),
            },
            funding: liquid_only(50 * OC, 5 * OC),
            display_attribution_tag: "Supported by North Belt Guild".into(),
            sponsored_at_tick: 60,
        })
        .unwrap();
    assert!(sp_rec.world_resource_stock_delta.is_empty());
    let sp = &led.commemorative_sponsorships["sp-1"];
    assert_eq!(sp.tariff_discount_bps(), 0);
    assert_eq!(sp.queue_priority_boost(), 0);
    assert_eq!(sp.governance_voting_weight_bonus_bps(), 0);
}

#[test]
fn org_milestones_freeze_on_dissolution_and_peacetime_chapter_deduplicates_and_archives_without_wipe()
 {
    let mut led = PeacetimeCoordinationAndSeasonLedgerV1::new_active();

    // Self-loop evidence is rejected.
    assert_eq!(
        led.record_org_collaborative_evidence_v1(OrgCollaborativeEvidenceSampleV1 {
            world_receipt_id: "self-1".into(),
            org_id: "org-alpha".into(),
            counterparty_or_public_anchor_id: "org-alpha".into(),
            kind: OrgMilestoneEvidenceKindV1::ExternalContractFulfillment,
            is_verified_external_world_receipt: true,
            settled_at_tick: 10,
        })
        .unwrap_err(),
        Phase4Wave3ContractErrorV1::InternalOrDeclarativeEvidenceRejected
    );

    let samples = [
        (
            "ev-1",
            OrgMilestoneEvidenceKindV1::ExternalContractFulfillment,
        ),
        (
            "ev-2",
            OrgMilestoneEvidenceKindV1::ExternalContractFulfillment,
        ),
        (
            "ev-3",
            OrgMilestoneEvidenceKindV1::CoAuthoredBlueprintOrCorridorDelivery,
        ),
        (
            "ev-4",
            OrgMilestoneEvidenceKindV1::CoAuthoredBlueprintOrCorridorDelivery,
        ),
        (
            "ev-5",
            OrgMilestoneEvidenceKindV1::StormRescueOrPublicDepotBuild,
        ),
        (
            "ev-6",
            OrgMilestoneEvidenceKindV1::StormRescueOrPublicDepotBuild,
        ),
    ];
    let mut last_tier = OrgCollaborativeMilestoneTierV1::None;
    for (rid, kind) in samples {
        last_tier = led
            .record_org_collaborative_evidence_v1(OrgCollaborativeEvidenceSampleV1 {
                world_receipt_id: rid.into(),
                org_id: "org-alpha".into(),
                counterparty_or_public_anchor_id: "external-partner".into(),
                kind,
                is_verified_external_world_receipt: true,
                settled_at_tick: 20,
            })
            .unwrap();
    }
    assert_eq!(last_tier, OrgCollaborativeMilestoneTierV1::T3SectorWatch);
    let monument = led
        .set_org_continuity_phase_v1("org-alpha", OrgContinuityPhaseV1::Dissolving, 99)
        .unwrap()
        .unwrap();
    assert_eq!(
        monument.frozen_tier,
        OrgCollaborativeMilestoneTierV1::T3SectorWatch
    );
    assert!(!monument.enters_distributable_estate());

    // Peacetime chapter deduplication & zero-wipe monument finalization.
    led.open_peacetime_chapter_window_v1("chapter-2027-01", "belt_harmony", 100, 500)
        .unwrap();
    let entry = PeacetimeMilestoneEntryV1 {
        domain: PeacetimeMilestoneDomainV1::StormDisasterRecovery,
        origin_receipt_id: "storm-aid-88".into(),
        contributor_display_id: "org-alpha".into(),
        fact_tag: "restored_relay_north".into(),
        recorded_at_tick: 150,
    };
    assert!(
        led.record_peacetime_chapter_milestone_v1("chapter-2027-01", entry.clone())
            .unwrap()
    );
    assert!(
        !led.record_peacetime_chapter_milestone_v1("chapter-2027-01", entry)
            .unwrap()
    );
    assert_eq!(
        led.finalize_peacetime_chapter_to_monument_v1("chapter-2027-01", 499)
            .unwrap_err(),
        Phase4Wave3ContractErrorV1::PeacetimeChapterEndNotReached
    );
    let archive = led
        .finalize_peacetime_chapter_to_monument_v1("chapter-2027-01", 500)
        .unwrap();
    assert_eq!(archive.completed_milestone_roots.len(), 1);
    assert_eq!(archive.minted_oc_reward(), 0);
    assert_eq!(archive.governance_voting_bonus_bps(), 0);

    // SC-32 serial pilot exclusivity gate.
    led.activate_sc32_peacetime_pilot_v1(
        true,
        PeacetimeInstitutionExemplarIdV1::StormInsurancePoolV1,
    )
    .unwrap();
    assert_eq!(
        led.activate_sc32_peacetime_pilot_v1(
            true,
            PeacetimeInstitutionExemplarIdV1::CorridorDividendCharterV1,
        )
        .unwrap_err(),
        Phase4Wave3ContractErrorV1::PilotExclusivityViolation
    );
}
