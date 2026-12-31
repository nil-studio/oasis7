//! ClaimAgent admission. The host binds each continuation to the same request,
//! charges reads in order and propagates read failures before the next step.
//! Authentication, canonical account validation, occupancy scans and ledger
//! writes stay on the host. Only the quoted slot can continue to funding.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Claimer {
        exists: bool,
    },
    Target {
        exists: bool,
    },
    Supplier {
        reserved: bool,
    },
    Claim {
        present: bool,
    },
    ClaimerOrigin {
        manufactured: bool,
    },
    Binding {
        bound: bool,
    },
    Owned {
        count: u64,
    },
    TargetOrigin {
        bound: bool,
        manufactured: bool,
    },
    Occupancy {
        primary_present: bool,
        source_available: bool,
    },
    BoundQuote {
        reputation: i64,
        quote_count: u64,
        capacity_count: u64,
        creates_identity: bool,
    },
    Quote {
        reputation: i64,
        owned: u64,
    },
    Owner {
        explicit: bool,
        bound: bool,
        same_account: bool,
    },
    Funding {
        slot_index: u8,
        liquid: String,
        restricted: String,
        liveops: String,
        active_grant: bool,
        preview: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingClaimer,
    ReadTarget,
    MissingTarget,
    ReadSupplier,
    Fixed {
        reason: &'static str,
    },
    ReadClaim,
    AlreadyClaimed,
    ReadClaimerOrigin,
    ReadBinding,
    ReadOwned,
    ReadTargetOrigin,
    ReadOccupancy,
    Industrial {
        reason: &'static str,
    },
    ReadReputation,
    QuoteDenied {
        reason: String,
    },
    ReadBoundOwner {
        reputation_tier: u8,
        claim_cap: u8,
        slot_index: u8,
        activation_fee_amount: String,
        activation_fee_burn_amount: String,
        activation_fee_treasury_amount: String,
        claim_bond_amount: String,
        upkeep_per_epoch: String,
        release_cooldown_epochs: u64,
        grace_epochs: u64,
        idle_warning_epochs: u64,
        forced_idle_reclaim_epochs: u64,
        forced_reclaim_penalty_bps: u16,
    },
    ReadFunding {
        source: &'static str,
    },
    InvalidAmount,
    InvalidSlot,
    Preview {
        total_upfront: String,
        auto_restricted: String,
        eligible: String,
    },
    FundingDenied {
        reason: String,
    },
    Funded {
        auto_restricted: String,
        upfront_restricted: String,
        upfront_liquid: String,
        bond_restricted: String,
        bond_liquid: String,
        bond_from_liveops: bool,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Claimer { exists: false } => MissingClaimer,
        Input::Claimer { exists: true } => ReadTarget,
        Input::Target { exists: false } => MissingTarget,
        Input::Target { exists: true } => ReadSupplier,
        Input::Supplier { reserved: true } => Fixed {
            reason: "ordinary_starter_supplier_reserved",
        },
        Input::Supplier { reserved: false } => ReadClaim,
        Input::Claim { present: true } => AlreadyClaimed,
        Input::Claim { present: false } => ReadClaimerOrigin,
        Input::ClaimerOrigin { manufactured: true } => Fixed {
            reason: "manufactured_actor_cannot_acquire_agent",
        },
        Input::ClaimerOrigin { manufactured: false } => ReadBinding,
        Input::Binding { bound: true } => ReadTargetOrigin,
        Input::Binding { bound: false } => ReadOwned,
        Input::Owned { count: 0 } => ReadReputation,
        Input::Owned { .. } => ReadTargetOrigin,
        Input::TargetOrigin {
            manufactured: false, ..
        } => Fixed {
            reason: "additional_agent_requires_industrial_delivery",
        },
        Input::TargetOrigin { bound: true, .. } => ReadOccupancy,
        Input::TargetOrigin { bound: false, .. } => ReadReputation,
        Input::Occupancy {
            primary_present: false,
            ..
        } => Industrial {
            reason: "primary_bound_agent_required",
        },
        Input::Occupancy {
            source_available: false,
            ..
        } => Industrial {
            reason: "primary_owner_source_unavailable",
        },
        Input::Occupancy { .. } => ReadReputation,
        Input::BoundQuote {
            reputation,
            quote_count,
            capacity_count,
            creates_identity,
        } => quote(
            reputation,
            quote_count,
            creates_identity.then_some(capacity_count),
        ),
        Input::Quote { reputation, owned } => quote(reputation, owned, None),
        Input::Owner {
            explicit: true,
            bound: true,
            same_account: false,
        } => Fixed {
            reason: "agent_claim_owner_account_mismatch",
        },
        Input::Owner { explicit: true, .. } => ReadFunding { source: "explicit" },
        Input::Owner { bound: true, .. } => ReadFunding { source: "bound" },
        Input::Owner { .. } => ReadFunding { source: "claimer" },
        Input::Funding {
            slot_index,
            liquid,
            restricted,
            liveops,
            active_grant,
            preview,
        } => {
            let Some(cost) = cost(slot_index) else {
                return InvalidSlot;
            };
            let (Some(liquid), Some(restricted), Some(pool)) =
                (amount(&liquid), amount(&restricted), amount(&liveops))
            else {
                return InvalidAmount;
            };
            cost.fund(liquid, restricted, pool, active_grant, preview)
        }
    }
}

fn amount(value: &str) -> Option<u128> {
    if value.len() > 39 || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

struct Cost {
    slot: u8,
    activation: u128,
    bond: u128,
    upkeep: u128,
}

// The three fixed tariffs are in whole OC. Round each separately before
// converting to atomic units (notably, slot two costs 38 OC in upkeep).
fn cost(slot: u8) -> Option<Cost> {
    let numerator: u128 = match slot {
        1 => 10,
        2 => 15,
        3 => 20,
        _ => return None,
    };
    let scale = |base: u128| (base * numerator).div_ceil(10) * 1_000_000_000;
    Some(Cost {
        slot,
        activation: scale(100),
        bond: scale(200),
        upkeep: scale(25),
    })
}

fn quote(reputation: i64, owned: u64, new_capacity: Option<u64>) -> Decision {
    use self::Decision::*;
    let tier: u8 = match reputation {
        25.. => 2,
        10.. => 1,
        _ => 0,
    };
    let cap = tier + 1;
    if new_capacity.is_some_and(|count| count > u64::from(cap)) {
        return Industrial {
            reason: "manufacturing_acquisition_cap",
        };
    }
    // Host counts are 64-bit, independent of the wasm32 pointer width.
    let Some(next) = owned.checked_add(1) else {
        return QuoteDenied {
            reason: "agent claim slot overflow".into(),
        };
    };
    if next > u64::from(cap) {
        return QuoteDenied {
            reason: format!("agent claim cap exceeded: owned={owned} cap={cap}"),
        };
    }
    let Some(cost) = u8::try_from(next).ok().and_then(cost) else {
        return InvalidSlot;
    };
    let burn = cost.activation * 5_000 / 10_000;
    ReadBoundOwner {
        reputation_tier: tier,
        claim_cap: cap,
        slot_index: cost.slot,
        activation_fee_amount: cost.activation.to_string(),
        activation_fee_burn_amount: burn.to_string(),
        activation_fee_treasury_amount: (cost.activation - burn).to_string(),
        claim_bond_amount: cost.bond.to_string(),
        upkeep_per_epoch: cost.upkeep.to_string(),
        release_cooldown_epochs: 3,
        grace_epochs: 2,
        idle_warning_epochs: 7,
        forced_idle_reclaim_epochs: 10,
        forced_reclaim_penalty_bps: 2_000,
    }
}

impl Cost {
    fn fund(
        self,
        liquid: u128,
        restricted: u128,
        pool: u128,
        active: bool,
        preview: bool,
    ) -> Decision {
        use self::Decision::*;
        let slot = self.slot;
        let total = self.activation + self.bond + self.upkeep;
        let auto = if slot == 1 && !active && restricted == 0 {
            pool.min(total.saturating_sub(liquid))
        } else {
            0
        };
        let restricted = restricted.saturating_add(auto);
        let eligible = if slot == 1 {
            liquid.saturating_add(restricted)
        } else {
            liquid
        };
        if preview {
            return Preview {
                total_upfront: total.to_string(),
                auto_restricted: auto.to_string(),
                eligible: eligible.to_string(),
            };
        }
        if eligible < total {
            return FundingDenied {
                reason: if slot == 1 {
                    format!(
                        "slot-1 eligible claim balance insufficient: eligible={eligible} liquid={liquid} restricted={restricted} amount={total}"
                    )
                } else {
                    format!(
                        "slot-{slot} liquid claim balance insufficient: liquid={liquid} amount={total}"
                    )
                },
            };
        }
        let upfront = if slot == 1 { restricted.min(total) } else { 0 };
        let bond = upfront.saturating_sub(self.activation).min(self.bond);
        Funded {
            auto_restricted: auto.to_string(),
            upfront_restricted: upfront.to_string(),
            upfront_liquid: (total - upfront).to_string(),
            bond_restricted: bond.to_string(),
            bond_liquid: (self.bond - bond).to_string(),
            bond_from_liveops: auto > 0 && bond > 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, decide};

    #[test]
    fn paid_checks_stop_at_the_first_rejection() {
        assert_eq!(decide(I::Claimer { exists: false }), MissingClaimer);
        assert_eq!(decide(I::Claimer { exists: true }), ReadTarget);
        assert_eq!(decide(I::Target { exists: false }), MissingTarget);
        assert_eq!(decide(I::Target { exists: true }), ReadSupplier);
        assert_eq!(
            decide(I::Supplier { reserved: true }),
            Fixed {
                reason: "ordinary_starter_supplier_reserved"
            }
        );
        assert_eq!(decide(I::Supplier { reserved: false }), ReadClaim);
        assert_eq!(decide(I::Claim { present: true }), AlreadyClaimed);
        assert_eq!(decide(I::Claim { present: false }), ReadClaimerOrigin);
        assert_eq!(
            decide(I::ClaimerOrigin { manufactured: true }),
            Fixed {
                reason: "manufactured_actor_cannot_acquire_agent"
            }
        );
        assert_eq!(decide(I::ClaimerOrigin { manufactured: false }), ReadBinding);
    }

    #[test]
    fn first_unbound_claim_skips_target_origin_and_bound_claim_skips_owned() {
        assert_eq!(decide(I::Binding { bound: false }), ReadOwned);
        assert_eq!(decide(I::Owned { count: 0 }), ReadReputation);
        assert_eq!(decide(I::Owned { count: 1 }), ReadTargetOrigin);
        assert_eq!(decide(I::Binding { bound: true }), ReadTargetOrigin);
        for bound in [false, true] {
            let target = |manufactured| decide(I::TargetOrigin { bound, manufactured });
            assert_eq!(
                target(false),
                Fixed {
                    reason: "additional_agent_requires_industrial_delivery"
                }
            );
            assert_eq!(target(true), if bound { ReadOccupancy } else { ReadReputation });
        }
    }

    #[test]
    fn bound_identity_capacity_precedes_slot_cap() {
        let occupancy = |primary_present, source_available| {
            decide(I::Occupancy {
                primary_present,
                source_available,
            })
        };
        assert_eq!(
            occupancy(false, false),
            Industrial {
                reason: "primary_bound_agent_required"
            }
        );
        assert_eq!(
            occupancy(true, false),
            Industrial {
                reason: "primary_owner_source_unavailable"
            }
        );
        assert_eq!(occupancy(true, true), ReadReputation);
        let bound = |quote_count, capacity_count, creates_identity| {
            decide(I::BoundQuote {
                reputation: 10,
                quote_count,
                capacity_count,
                creates_identity,
            })
        };
        assert_eq!(
            bound(2, 3, true),
            Industrial {
                reason: "manufacturing_acquisition_cap"
            }
        );
        assert_eq!(
            bound(3, 3, false),
            QuoteDenied {
                reason: "agent claim cap exceeded: owned=3 cap=2".into()
            }
        );
        assert!(matches!(bound(1, 2, true), ReadBoundOwner { slot_index: 2, .. }));
    }

    #[test]
    fn slot_caps_and_rounding_use_host_width() {
        let quote = |reputation, owned| decide(I::Quote { reputation, owned });
        for (score, tier) in [(i64::MIN, 0u8), (9, 0), (10, 1), (24, 1), (25, 2), (i64::MAX, 2)] {
            let cap = tier + 1;
            assert!(matches!(
                quote(score, u64::from(tier)),
                ReadBoundOwner { reputation_tier, claim_cap, slot_index, .. }
                    if reputation_tier == tier && claim_cap == cap && slot_index == cap
            ));
            assert!(matches!(quote(score, u64::from(cap)), QuoteDenied { .. }));
        }
        assert_eq!(
            quote(10, 1),
            ReadBoundOwner {
                reputation_tier: 1,
                claim_cap: 2,
                slot_index: 2,
                activation_fee_amount: "150000000000".into(),
                activation_fee_burn_amount: "75000000000".into(),
                activation_fee_treasury_amount: "75000000000".into(),
                claim_bond_amount: "300000000000".into(),
                upkeep_per_epoch: "38000000000".into(),
                release_cooldown_epochs: 3,
                grace_epochs: 2,
                idle_warning_epochs: 7,
                forced_idle_reclaim_epochs: 10,
                forced_reclaim_penalty_bps: 2000,
            }
        );
        assert_eq!(
            quote(25, u64::MAX),
            QuoteDenied {
                reason: "agent claim slot overflow".into()
            }
        );
    }

    #[test]
    fn canonical_owner_precedes_actor_fallback() {
        let owner = |explicit, bound, same_account| {
            decide(I::Owner {
                explicit,
                bound,
                same_account,
            })
        };
        assert_eq!(
            owner(true, true, false),
            Fixed {
                reason: "agent_claim_owner_account_mismatch"
            }
        );
        assert_eq!(owner(true, true, true), ReadFunding { source: "explicit" });
        assert_eq!(owner(true, false, false), ReadFunding { source: "explicit" });
        assert_eq!(owner(false, true, false), ReadFunding { source: "bound" });
        assert_eq!(owner(false, false, false), ReadFunding { source: "claimer" });
    }

    fn funding(
        slot_index: u8,
        liquid: &str,
        restricted: &str,
        liveops: &str,
        active_grant: bool,
        preview: bool,
    ) -> super::Decision {
        decide(I::Funding {
            slot_index,
            liquid: liquid.into(),
            restricted: restricted.into(),
            liveops: liveops.into(),
            active_grant,
            preview,
        })
    }

    #[test]
    fn grant_fills_only_the_shortfall_and_pays_activation_before_bond() {
        let first = |liquid| funding(1, liquid, "0", "900000000000", false, false);
        assert_eq!(
            first("25000000000"),
            Funded {
                auto_restricted: "300000000000".into(),
                upfront_restricted: "300000000000".into(),
                upfront_liquid: "25000000000".into(),
                bond_restricted: "200000000000".into(),
                bond_liquid: "0".into(),
                bond_from_liveops: true,
            }
        );
        assert!(matches!(
            first("225000000000"),
            Funded { bond_from_liveops: false, bond_liquid, .. } if bond_liquid == "200000000000"
        ));
        assert!(matches!(
            funding(1, "200000000000", "125000000000", "1", false, false),
            Funded { bond_from_liveops: false, bond_restricted, .. } if bond_restricted == "25000000000"
        ));
    }

    #[test]
    fn preview_preserves_partial_grant_but_admission_rejects_underfunding() {
        assert_eq!(
            funding(1, "0", "0", "9", false, true),
            Preview {
                total_upfront: "325000000000".into(),
                auto_restricted: "9".into(),
                eligible: "9".into(),
            }
        );
        assert_eq!(
            funding(1, "0", "0", "9", false, false),
            FundingDenied {
                reason: "slot-1 eligible claim balance insufficient: eligible=9 liquid=0 restricted=9 amount=325000000000".into()
            }
        );
        for (restricted, active) in [("0", true), ("1", false)] {
            assert!(matches!(
                funding(1, "0", restricted, "325000000000", active, false),
                FundingDenied { .. }
            ));
        }
    }

    #[test]
    fn later_slots_charge_only_liquid() {
        assert_eq!(
            funding(2, "487999999999", "1", "100", false, false),
            FundingDenied {
                reason: "slot-2 liquid claim balance insufficient: liquid=487999999999 amount=488000000000".into()
            }
        );
        assert_eq!(
            funding(3, "650000000000", "650000000000", "1", false, false),
            Funded {
                auto_restricted: "0".into(),
                upfront_restricted: "0".into(),
                upfront_liquid: "650000000000".into(),
                bond_restricted: "0".into(),
                bond_liquid: "400000000000".into(),
                bond_from_liveops: false,
            }
        );
    }

    #[test]
    fn amounts_are_canonical_decimal_and_eligibility_saturates() {
        let max = u128::MAX.to_string();
        assert_eq!(
            funding(1, &max, &max, &max, false, true),
            Preview {
                total_upfront: "325000000000".into(),
                auto_restricted: "0".into(),
                eligible: max,
            }
        );
        for bad in ["", "00", "+1", "-1", " 1", "340282366920938463463374607431768211456"] {
            assert_eq!(funding(1, bad, "0", "0", false, true), InvalidAmount);
            assert_eq!(funding(1, "0", bad, "0", false, true), InvalidAmount);
            assert_eq!(funding(1, "0", "0", bad, false, true), InvalidAmount);
        }
        assert_eq!(funding(4, "0", "0", "0", false, false), InvalidSlot);
    }
}
