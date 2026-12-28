use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    EscrowFundingCheckInputV1, OrgContinuityPhaseV1, OutcomeBountyPredicateV1,
    PeacetimeInstitutionExemplarIdV1, PeacetimeMilestoneDomainV1, PeacetimeMilestoneEntryV1,
    SponsorshipTargetKindV1,
};
use oasis7_world_state::peacetime_coordination_and_season::{
    ContributeStormMutualAidInputV1, OpenOutcomeBountyInputV1, OrgCollaborativeEvidenceSampleV1,
    OrgMilestoneEvidenceKindV1, PeacetimeCoordinationAndSeasonLedgerV1,
    RecordCommemorativeSponsorshipInputV1,
};

use super::*;

#[test]
fn legacy_disabled_returns_none_and_active_surface_stays_under_716_bytes_without_private_keys() {
    let disabled = PeacetimeCoordinationAndSeasonLedgerV1::default();
    assert_eq!(
        project_peacetime_chapter_surface_v1(&disabled, Some("org-1"), 50).unwrap(),
        None
    );

    let mut led = PeacetimeCoordinationAndSeasonLedgerV1::new_active();
    let funding = EscrowFundingCheckInputV1 {
        available_liquid_oc: 1_000_000_000_000,
        restricted_starter_claim_oc: 500_000_000_000,
        held_oc: 250_000_000_000,
        requested_escrow_oc: 100_000_000_000,
        attempted_restricted_or_held_oc: 0,
    };

    led.open_outcome_bounty_v1(OpenOutcomeBountyInputV1 {
        request_id: "b-req-1".into(),
        bounty_id: "bounty-1".into(),
        poster_principal_id: "poster-1".into(),
        funding,
        predicate: OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
            facility_id: "fac-core".into(),
            material_kind: "alloy_plate".into(),
            min_arrived_units: 25,
        },
        opened_at_tick: 10,
        expires_at_tick: 200,
    })
    .unwrap();

    led.open_or_contribute_storm_mutual_aid_v1(ContributeStormMutualAidInputV1 {
        request_id: "p-req-1".into(),
        pool_id: "pool-north".into(),
        sector_region_id: "sector-north".into(),
        opens_at_tick: 10,
        closes_at_tick: 300,
        contributor_principal_id: "member-a".into(),
        funding,
        current_tick: 25,
    })
    .unwrap();

    for i in 0..4 {
        led.record_commemorative_sponsorship_v1(RecordCommemorativeSponsorshipInputV1 {
            request_id: format!("sp-req-{i}"),
            sponsorship_id: format!("sp-{i}"),
            sponsor_principal_id: format!("patron-long-identifier-{i}"),
            target: SponsorshipTargetKindV1::ChronicleMonumentPlaque {
                season_or_epoch_id: "chapter-1".into(),
            },
            funding,
            display_attribution_tag: format!("Sponsored Belt Monument Plaque #{i}"),
            sponsored_at_tick: 30,
        })
        .unwrap();
    }

    for (rid, kind) in [
        (
            "o1",
            OrgMilestoneEvidenceKindV1::ExternalContractFulfillment,
        ),
        (
            "o2",
            OrgMilestoneEvidenceKindV1::ExternalContractFulfillment,
        ),
    ] {
        led.record_org_collaborative_evidence_v1(OrgCollaborativeEvidenceSampleV1 {
            world_receipt_id: rid.into(),
            org_id: "org-1".into(),
            counterparty_or_public_anchor_id: "ext-peer".into(),
            kind,
            is_verified_external_world_receipt: true,
            settled_at_tick: 35,
        })
        .unwrap();
    }
    led.set_org_continuity_phase_v1("org-retired", OrgContinuityPhaseV1::Dissolving, 40)
        .unwrap();

    led.open_peacetime_chapter_window_v1("chapter-1", "solar_rebuild", 10, 80)
        .unwrap();
    led.record_peacetime_chapter_milestone_v1(
        "chapter-1",
        PeacetimeMilestoneEntryV1 {
            domain: PeacetimeMilestoneDomainV1::GovernedMegaprojectStage,
            origin_receipt_id: "mega-stage-1".into(),
            contributor_display_id: "org-1".into(),
            fact_tag: "completed_beacon_ring_stage_1".into(),
            recorded_at_tick: 45,
        },
    )
    .unwrap();
    led.finalize_peacetime_chapter_to_monument_v1("chapter-1", 80)
        .unwrap();

    led.open_peacetime_chapter_window_v1("chapter-2", "corridor_unity", 80, 500)
        .unwrap();
    led.activate_sc32_peacetime_pilot_v1(
        true,
        PeacetimeInstitutionExemplarIdV1::StormInsurancePoolV1,
    )
    .unwrap();

    let view = project_peacetime_chapter_surface_v1(&led, Some("org-1"), 120)
        .unwrap()
        .expect("active ledger must project surface");
    let wire = serde_json::to_value(&view).unwrap();
    let validated = validate_peacetime_surface_wire_value_v1(&wire).unwrap();
    assert_eq!(validated.active_season_id.as_deref(), Some("chapter-2"));
    assert_eq!(validated.chapter_remaining_ticks, Some(380));
    assert_eq!(validated.archived_monument_count, 1);
    assert_eq!(validated.active_bounty_count, 1);
    assert_eq!(validated.active_storm_pool_count, 1);
    assert_eq!(
        validated.viewer_org_tier,
        OrgCollaborativeMilestoneTierV1::T1CovenantWorkshop
    );
    assert_eq!(
        validated.active_sc32_pilot,
        Some(PeacetimeInstitutionExemplarIdV1::StormInsurancePoolV1)
    );
}
