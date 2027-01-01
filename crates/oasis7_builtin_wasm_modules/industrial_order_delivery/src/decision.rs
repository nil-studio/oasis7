//! Pin one order, actor, clock and staged view per walk. Keep Hot's outer
//! validation/binding/identity checks and Paged's provisional Advance job,
//! paid reconstruction and binding check. Both probes stop at the blocker.
//! Only a real Deliver starts at Lookup and continues past the blocker.
//! Authentication, hashes, control errors and atomic claim publication stay
//! with the host. Exact request-local IDs preserve arbitrary original keys.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Reserved,
    Producing,
    ProductionBlocked,
    AwaitingDelivery,
    Delivered,
    Cancelled,
    Disposed,
}

impl Phase {
    fn terminal(&self) -> bool {
        matches!(self, Self::Delivered | Self::Cancelled | Self::Disposed)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Schedule { phase: Phase, refund_pending: bool },
    Probe { blocked: bool },
    Lookup { found: bool },
    Binding { world_matches: bool },
    Actor { owner: u64, actor: u64 },
    // Enter after order.validate(). Retain its original debug error on failure.
    Validated { phase: Phase, refund_pending: bool },
    RefundSource { current: bool },
    Window {
        started: bool,
        completed_work_ticks: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        produced_at: Option<u64>,
        now: u64,
    },
    // Reuse industrial.order_eligibility including both host binding checks.
    Eligibility { valid: bool },
    CapacityRoot { valid: bool },
    // Seed the set with owner. Finish all claims before testing membership.
    Claim { owner: u64, claim_owner: u64 },
    Existing { contains_target: bool },
    Reservation { owner: u64, order_owner: u64, phase: Phase },
    // Union in the delivery target. Always read the current cap at state.time,
    // never the frozen quote's cap or the later publication check at now.
    Capacity {
        creates_identity: bool,
        unique_targets: u64,
        cap: u8,
        deliver_command: bool,
    },
    Target { exists: bool },
    // Ok(Some(_)) or Ok(None). Propagate resolution errors without fallback.
    OwnerAccount { resolved: bool },
    // Restore the reserved funds in the private funded view before checking
    // the original quote. ClaimAgent's live slot pricing must not run here.
    Funding {
        liquid: String,
        reserved: String,
        slot: u8,
        activation: String,
        bond: String,
        upkeep: String,
        epoch: u64,
    },
    Prepared { now: u64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    Advance,
    ProbeDelivery,
    Deliver,
    Denied { reason: &'static str },
    CheckBinding,
    CheckActor,
    ValidateOrder,
    ReadRefundSource,
    CheckWindow,
    CheckProduction,
    RestoreProductionAuthority,
    ReadCapacityRoot,
    RestoreAcquisitionCapacity,
    BeginClaims,
    IncludeTarget,
    SkipTarget,
    ReadReservations { creates_identity: bool },
    // Wrap the underlying invalid(reason) like every other capacity refusal.
    CapacityDenied { reason: &'static str },
    Clear,
    ReadTarget,
    ResolveOwnerAccount,
    ReadBalance { use_actor: bool },
    InvalidAmount,
    FundingDenied { reason: String },
    // All remaining quote fields come from the pinned order. Create an idle
    // target at the actor position with empty resources, preserving activity.
    PrepareManufactured {
        contract_version: u8,
        slot: u8,
        funded_liquid: String,
        upfront_liquid: String,
        bond_liquid: String,
        auto_restricted: String,
        upfront_restricted: String,
        bond_restricted: String,
        claimed_at_epoch: u64,
        upkeep_paid_through_epoch: u64,
    },
    MarkDelivered { delivered_at: u64 },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn amount(s: &str) -> Option<u128> {
    if s.len() > 39 || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn blocker(phase: Phase, refund_pending: bool) -> Decision {
    if refund_pending {
        return Decision::ReadRefundSource;
    }
    match phase {
        Phase::Delivered => deny("order_terminal:Delivered"),
        Phase::Cancelled => deny("order_terminal:Cancelled"),
        Phase::Disposed => deny("order_terminal:Disposed"),
        Phase::Reserved => deny("production_phase:Reserved"),
        Phase::Producing => deny("production_phase:Producing"),
        Phase::ProductionBlocked => deny("production_phase:ProductionBlocked"),
        Phase::AwaitingDelivery => Decision::CheckWindow,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Schedule { phase, refund_pending } => {
            if phase.terminal() && !refund_pending {
                Skip
            } else if matches!(phase, Phase::AwaitingDelivery) {
                ProbeDelivery
            } else {
                Advance
            }
        }
        I::Probe { blocked: true } => Advance,
        I::Probe { blocked: false } => Deliver,
        I::Lookup { found: false } => deny("order_not_found"),
        I::Lookup { found: true } => CheckBinding,
        I::Binding { world_matches: false } => deny("manufacturing_world_binding_mismatch"),
        I::Binding { world_matches: true } => CheckActor,
        I::Actor { owner, actor } if owner == actor => ValidateOrder,
        I::Actor { .. } => deny("order_owner_required"),
        I::Validated { phase, refund_pending } => blocker(phase, refund_pending),
        I::RefundSource { current: true } => deny("refund_pending_authoritative_release"),
        I::RefundSource { current: false } => {
            deny("restore_original_owner_source_for_frozen_refund")
        }
        I::Window {
            started,
            completed_work_ticks,
            produced_at,
            now,
        } => {
            let Some(produced_at) = produced_at else {
                return deny("manufacturing_state_inconsistent");
            };
            if completed_work_ticks != 12 || !started {
                deny("manufacturing_state_inconsistent")
            } else if now >= produced_at.saturating_add(24) {
                deny("delivery_expired")
            } else {
                CheckProduction
            }
        }
        I::Eligibility { valid: false } => RestoreProductionAuthority,
        I::Eligibility { valid: true } => ReadCapacityRoot,
        I::CapacityRoot { valid: false } => RestoreAcquisitionCapacity,
        I::CapacityRoot { valid: true } => BeginClaims,
        I::Claim { owner, claim_owner } if owner == claim_owner => IncludeTarget,
        I::Claim { .. } => SkipTarget,
        I::Existing { contains_target } => ReadReservations {
            creates_identity: !contains_target,
        },
        I::Reservation {
            owner,
            order_owner,
            phase,
        } => {
            if owner == order_owner && !phase.terminal() {
                IncludeTarget
            } else {
                SkipTarget
            }
        }
        I::Capacity {
            creates_identity,
            unique_targets,
            cap,
            deliver_command,
        } => {
            if creates_identity && unique_targets > u64::from(cap) {
                CapacityDenied {
                    reason: "manufacturing_acquisition_cap",
                }
            } else if deliver_command {
                ReadTarget
            } else {
                Clear
            }
        }
        I::Target { exists: true } => deny("target_identity_conflict"),
        I::Target { exists: false } => ResolveOwnerAccount,
        I::OwnerAccount { resolved } => ReadBalance { use_actor: !resolved },
        I::Funding {
            liquid,
            reserved,
            slot,
            activation,
            bond,
            upkeep,
            epoch,
        } => {
            let (Some(liquid), Some(reserved)) = (amount(&liquid), amount(&reserved)) else {
                return InvalidAmount;
            };
            let Some(liquid) = liquid.checked_add(reserved) else {
                return deny("funding_overflow");
            };
            let (Some(activation), Some(bond), Some(upkeep)) =
                (amount(&activation), amount(&bond), amount(&upkeep))
            else {
                return InvalidAmount;
            };
            let Some(total) = activation
                .checked_add(bond)
                .and_then(|v| v.checked_add(upkeep))
            else {
                return FundingDenied {
                    reason: format!(
                        "agent claim upfront overflow: slot={slot} activation={activation} \
                         bond={bond} upkeep={upkeep}"
                    ),
                };
            };
            // Order validation requires slot >= 2. Zero spend precedes the
            // unsupported-slot branch in checked_claim_spend.
            if total != 0 && !matches!(slot, 2 | 3) {
                return FundingDenied {
                    reason: format!("unsupported agent claim slot index: {slot}"),
                };
            }
            if liquid < total {
                return FundingDenied {
                    reason: format!(
                        "slot-{slot} liquid claim balance insufficient: \
                         liquid={liquid} amount={total}"
                    ),
                };
            }
            PrepareManufactured {
                contract_version: 1,
                slot,
                funded_liquid: liquid.to_string(),
                upfront_liquid: total.to_string(),
                bond_liquid: bond.to_string(),
                auto_restricted: "0".into(),
                upfront_restricted: "0".into(),
                bond_restricted: "0".into(),
                claimed_at_epoch: epoch,
                upkeep_paid_through_epoch: epoch,
            }
        }
        // Only after successful prepare_with_manufactured and event routing.
        I::Prepared { now } => MarkDelivered { delivered_at: now },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Phase, decide, deny};
    use serde_json::json;

    #[test]
    fn terminal_refunds_are_advanced_but_not_delivered() {
        let run = |refund_pending| decide(I::Schedule { phase: Phase::Cancelled, refund_pending });
        assert_eq!(run(false), Skip);
        assert_eq!(run(true), Advance);
        assert_eq!(super::blocker(Phase::Cancelled, true), ReadRefundSource);
    }

    #[test]
    fn direct_binding_then_actor_before_validation() {
        assert_eq!(decide(I::Binding { world_matches: true }), CheckActor);
        assert_eq!(decide(I::Actor { owner: 1, actor: 1 }), ValidateOrder);
        assert_eq!(decide(I::Actor { owner: 1, actor: 2 }), deny("order_owner_required"));
    }

    #[test]
    fn expiry_before_production_and_capacity() {
        let run = |now| decide(I::Window {
            started: true,
            completed_work_ticks: 12,
            produced_at: Some(23),
            now,
        });
        assert_eq!(run(46), CheckProduction);
        assert_eq!(run(47), deny("delivery_expired"));
        assert_eq!(decide(I::Eligibility { valid: false }), RestoreProductionAuthority);
    }

    #[test]
    fn existing_identity_exempt_and_probe_never_checks_target() {
        let run = |creates_identity, deliver_command| decide(I::Capacity {
            creates_identity,
            unique_targets: 3,
            cap: 2,
            deliver_command,
        });
        assert_eq!(run(false, false), Clear);
        assert_eq!(run(false, true), ReadTarget);
        assert!(matches!(run(true, true), CapacityDenied { .. }));
    }

    #[test]
    fn reservation_cannot_turn_expansion_into_existing_ownership() {
        let step = I::Existing { contains_target: false };
        assert_eq!(decide(step), ReadReservations { creates_identity: true });
        let run = |phase| decide(I::Reservation { owner: 2, order_owner: 2, phase });
        assert_eq!(run(Phase::AwaitingDelivery), IncludeTarget);
        assert_eq!(run(Phase::Disposed), SkipTarget);
    }

    #[test]
    fn frozen_price_survives_other_claim_release_without_subsidy() {
        let step = json!({
            "kind":"funding","liquid":"1","reserved":"650000000000","slot":3,
            "activation":"200000000000","bond":"400000000000","upkeep":"50000000000","epoch":5
        });
        let result = serde_json::to_value(decide(serde_json::from_value(step).unwrap())).unwrap();
        assert_eq!(result["funded_liquid"], "650000000001");
        assert_eq!(result["upfront_liquid"], "650000000000");
        assert_eq!(result["bond_liquid"], "400000000000");
        assert_eq!(result["auto_restricted"], "0");
        assert_eq!(result["upkeep_paid_through_epoch"], 5);
    }

    #[test]
    fn slot_check_only_for_nonzero_spend() {
        let run = |fee: &str| decide(I::Funding {
            liquid: "0".into(),
            reserved: "0".into(),
            slot: 4,
            activation: fee.into(),
            bond: "0".into(),
            upkeep: "0".into(),
            epoch: 2,
        });
        assert!(matches!(run("0"), PrepareManufactured { .. }));
        assert!(matches!(run("1"), FundingDenied { reason } if reason.contains("slot index")));
    }

    #[test]
    fn restoration_before_quote_overflow_before_slot() {
        let run = |liquid: u128| decide(I::Funding {
            liquid: liquid.to_string(),
            reserved: "1".into(),
            slot: 4,
            activation: u128::MAX.to_string(),
            bond: "1".into(),
            upkeep: "0".into(),
            epoch: 1,
        });
        assert_eq!(run(u128::MAX), deny("funding_overflow"));
        assert!(matches!(run(0), FundingDenied { reason } if reason.contains("overflow")));
        assert_eq!(super::amount("01"), None);
    }
}
