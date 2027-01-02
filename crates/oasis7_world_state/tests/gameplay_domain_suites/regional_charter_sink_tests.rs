use oasis7_agent_api::phase3_midgame_economy::Phase3MidgameRuleModeV1;
use oasis7_world_state::regional_charter_sink::*;
use std::collections::BTreeMap;

fn sample_slot(target_qty: u64) -> RegionalCharterDemandSlotV1 {
    RegionalCharterDemandSlotV1 {
        charter_id: "charter:region-alpha:e1:v1".to_string(),
        region_id: "region-alpha".to_string(),
        charter_epoch: 1,
        demanded_material: "alloy_plate".to_string(),
        target_qty,
        matched_qty: 0,
        remaining_qty: target_qty,
        expires_at_tick: 100,
        reputation_credit_per_unit: REGIONAL_CHARTER_DEFAULT_REPUTATION_CREDIT_PER_UNIT,
    }
}

#[test]
fn derive_slot_is_deterministic_and_bounded() {
    let a = derive_regional_charter_slot_v1(b"seed-42", "region-alpha", 3, 50, 120, 1);
    let b = derive_regional_charter_slot_v1(b"seed-42", "region-alpha", 3, 50, 120, 1);
    assert_eq!(a, b);
    assert!(REGIONAL_CHARTER_DEMAND_MATERIALS.contains(&a.demanded_material.as_str()));
    assert!(
        (REGIONAL_CHARTER_MIN_TARGET_QTY..=REGIONAL_CHARTER_MAX_TARGET_QTY).contains(&a.target_qty)
    );
    assert_eq!(a.remaining_qty, a.target_qty);
    assert_eq!(a.matched_qty, 0);
    assert_eq!(a.expires_at_tick, 170);

    let next_epoch = derive_regional_charter_slot_v1(b"seed-42", "region-alpha", 4, 170, 120, 1);
    assert_ne!(a.charter_id, next_epoch.charter_id);
}

#[test]
fn production_alone_does_not_decrement_remaining_and_preview_is_read_only() {
    let mut ledger = RegionalCharterLedgerStateV1::new(Phase3MidgameRuleModeV1::ActiveV1);
    let slot = sample_slot(6);
    ledger.register_slot(slot.clone());

    let mut inventory = BTreeMap::new();
    inventory.insert("alloy_plate".to_string(), 10);

    let preview = ledger
        .preview_regional_charter_fulfillment(&slot.charter_id, 10)
        .expect("preview ok");
    assert_eq!(preview.target_qty, 6);
    assert_eq!(preview.remaining_qty, 6);
    assert_eq!(preview.caller_colocated_available_qty, 10);
    assert_eq!(preview.fillable_qty, 6);
    assert_eq!(preview.surplus_preserved_qty, 4);
    assert_eq!(preview.expires_at_tick, 100);
    // Still unmutated after inventory growth and preview.
    assert_eq!(ledger.slots[&slot.charter_id].remaining_qty, 6);
    assert_eq!(
        ledger.classify_charter_lane_progression_status("owner-a"),
        CHARTER_LANE_STATUS_UNVERIFIED
    );
}

#[test]
fn surplus_preserved_and_post_satisfaction_rejected_with_zero_debit() {
    let mut ledger = RegionalCharterLedgerStateV1::new(Phase3MidgameRuleModeV1::ActiveV1);
    let slot = sample_slot(6);
    ledger.register_slot(slot.clone());

    let mut inventory = BTreeMap::new();
    inventory.insert("alloy_plate".to_string(), 10);

    let receipt = ledger
        .fulfill_regional_charter_v1(
            "req-1",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inventory,
            true,
            10,
            20,
        )
        .expect("settlement ok");

    assert_eq!(receipt.accepted_qty, 6);
    assert_eq!(receipt.surplus_preserved_qty, 4);
    assert_eq!(receipt.remaining_qty_after, 0);
    assert_eq!(inventory["alloy_plate"], 4);
    assert_eq!(ledger.charter_consumption_sink_totals["alloy_plate"], 6);
    assert_eq!(
        ledger.classify_charter_lane_progression_status("owner-a"),
        CHARTER_LANE_STATUS_VERIFIED
    );

    let err = ledger
        .fulfill_regional_charter_v1(
            "req-2",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inventory,
            true,
            2,
            21,
        )
        .expect_err("must reject once satisfied");
    assert_eq!(
        err,
        RegionalCharterFulfillmentError::CharterAlreadySatisfied {
            charter_id: slot.charter_id.clone(),
        }
    );
    assert_eq!(inventory["alloy_plate"], 4);
    assert_eq!(ledger.charter_consumption_sink_totals["alloy_plate"], 6);
}

#[test]
fn request_id_replay_is_idempotent_and_reputation_is_capped_per_epoch() {
    let mut ledger = RegionalCharterLedgerStateV1::new(Phase3MidgameRuleModeV1::ActiveV1);
    let slot = sample_slot(8);
    ledger.register_slot(slot.clone());

    let mut inventory = BTreeMap::new();
    inventory.insert("alloy_plate".to_string(), 8);

    let r1 = ledger
        .fulfill_regional_charter_v1(
            "req-split-1",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inventory,
            true,
            3,
            10,
        )
        .expect("first split ok");
    assert_eq!(r1.reputation_credit_awarded, 6);

    // Replay same request_id -> exact same receipt, zero double debit or reputation.
    let r1_replay = ledger
        .fulfill_regional_charter_v1(
            "req-split-1",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inventory,
            true,
            3,
            11,
        )
        .expect("replay ok");
    assert_eq!(r1_replay, r1);
    assert_eq!(inventory["alloy_plate"], 5);
    assert_eq!(ledger.reputation_credit_by_owner["owner-a"], 6);

    // Second split by same owner in same charter epoch -> material accepted, zero extra reputation.
    let r2 = ledger
        .fulfill_regional_charter_v1(
            "req-split-2",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inventory,
            true,
            2,
            12,
        )
        .expect("second split ok");
    assert_eq!(r2.accepted_qty, 2);
    assert_eq!(r2.reputation_credit_awarded, 0);
    assert_eq!(inventory["alloy_plate"], 3);
    assert_eq!(ledger.reputation_credit_by_owner["owner-a"], 6);
}

#[test]
fn rejects_legacy_disabled_and_expired_charter_and_guards() {
    let mut legacy = RegionalCharterLedgerStateV1::new(Phase3MidgameRuleModeV1::LegacyDisabled);
    let slot = sample_slot(4);
    legacy.register_slot(slot.clone());
    let mut inv = BTreeMap::from([("alloy_plate".to_string(), 4)]);
    assert_eq!(
        legacy.fulfill_regional_charter_v1(
            "req-l",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inv,
            true,
            2,
            10,
        ),
        Err(RegionalCharterFulfillmentError::LegacyDisabled)
    );

    let mut active = RegionalCharterLedgerStateV1::new(Phase3MidgameRuleModeV1::ActiveV1);
    active.register_slot(slot.clone());
    assert_eq!(
        active.fulfill_regional_charter_v1(
            "req-z",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inv,
            true,
            0,
            10,
        ),
        Err(RegionalCharterFulfillmentError::ZeroDeliveryQty)
    );
    assert_eq!(
        active.fulfill_regional_charter_v1(
            "req-nc",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inv,
            false,
            1,
            10,
        ),
        Err(RegionalCharterFulfillmentError::NotColocated)
    );
    assert_eq!(
        active.fulfill_regional_charter_v1(
            "req-exp",
            &slot.charter_id,
            "owner-a",
            "site-1",
            &mut inv,
            true,
            1,
            100,
        ),
        Err(RegionalCharterFulfillmentError::CharterExpired {
            charter_id: slot.charter_id,
            current_tick: 100,
            expires_at_tick: 100,
        })
    );
}
