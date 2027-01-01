//! Quote and ConfirmAgentOrder over one pinned owner, factory, world binding,
//! quoted tick and staged view. Exact byte keys are locally interned. Resume
//! only from the requested paid read, preserving Hot lookup order and Paged
//! reconstruction/prepayment. Propagate all read, authorization, digest and
//! guest failures before continuing. A quote never writes. Stage confirmation
//! privately and publish the entire reservation only after the target check.
use serde::{Deserialize, Serialize};

type Key = u64;
const POWER: i64 = 48;
const ORDER_CAPACITY: &str = "manufacturing_order_capacity";
// BTreeMap iteration order for both quote and debit.
const INPUTS: [(&str, i64); 5] = [
    ("alloy_plate", 8),
    ("control_chip", 4),
    ("module_rack", 1),
    ("motor_mk1", 4),
    ("sensor_pack", 2),
];

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Quote,
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Quote,
    Reserve,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Canonical,
    DevLocal,
    Actor,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Begin {
        purpose: Purpose,
        quoted_at: u64,
        now: u64,
    },
    Factory {
        found: bool,
    },
    Location {
        found: bool,
    },
    // Run industrial.order_eligibility in Quote mode with the initial
    // primary check. Only ContinueQuote reaches this step.
    Eligible {},
    // For each existing set, repeat the primary checks and seed the owner.
    // Fold industrial.order_delivery Claim and Reservation per row, using
    // exact target sets. Only the capacity pass takes their union.
    CapacityExisting {},
    CapacityUnion {
        unique: u64,
        quoted_at: u64,
    },
    // Effective acquisition reputation at quoted_at, then the current
    // claim cap. No slot quote until after materials and power.
    Capacity {
        required: u64,
        cap: u8,
    },
    Pending {
        count: u64,
        owner: Key,
        order_owner: Key,
        terminal: bool,
    },
    PendingEnd {
        count: u64,
    },
    FactoryOrder {
        factory: Key,
        order_factory: Key,
        terminal: bool,
    },
    FactoryOrdersEnd {},
    Job {
        count: u64,
        factory: Key,
        job_factory: Key,
    },
    JobsEnd {
        count: u64,
        active: u64,
    },
    // Keep the existing capability registry read for effective slots.
    Slots {
        jobs: u64,
        effective: u16,
    },
    InputLedger {
        owner: Key,
        // Null for any ledger other than an agent ledger.
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<Key>,
    },
    Ledger {
        found: bool,
    },
    Material {
        pass: Pass,
        index: u8,
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<i64>,
    },
    Electricity {
        available: i64,
    },
    // Repeat existing targets. Pending is the count of actual rows, not
    // distinct targets. Do not reuse the earlier capacity count.
    PriceExisting {
        existing: u64,
        pending: u64,
        quoted_at: u64,
    },
    Wave2 {
        owned: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        reputation: Option<i64>,
    },
    Fallback {
        owned: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        reputation: Option<i64>,
    },
    // agent.claim_admission Quote returns ReadBoundOwner. Preserve all
    // quoted fields. Never invoke ordinary claim funding or grant issuance.
    Price {
        slot_index: u8,
        activation_fee_amount: String,
        claim_bond_amount: String,
        upkeep_per_epoch: String,
    },
    // Host resolves the canonical owner account, propagating any error.
    // Only Ok(None) reaches dev-local fallback, on both passes.
    OwnerAccount {
        pass: Pass,
        found: bool,
    },
    DevVesting {
        pass: Pass,
        present: bool,
    },
    DevAccount {
        pass: Pass,
        found: bool,
    },
    Liquid {
        upfront_liquid: String,
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<String>,
    },
    // Freeze the factory authority/spec fields, jobs, site and anchor,
    // full ledger, electricity, account and starter claim. Exclude transient
    // wear and audit times. Preserve absent reputation distinctly from zero.
    Dependencies {
        #[serde(deserialize_with = "Option::deserialize")]
        wave2: Option<i64>,
    },
    DigestFallback {
        #[serde(deserialize_with = "Option::deserialize")]
        reputation: Option<i64>,
    },
    DigestExisting {},
    DigestReserved {},
    DependenciesHashed {},
    Principal {
        source_found: bool,
        quoted_at: u64,
    },
    QuoteHashed {
        purpose: Purpose,
        actual: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        supplied: Option<Key>,
    },
    // Scan all staged orders including terminal orders, stopping at a hit.
    Used {
        supplied: Key,
        stored: Key,
    },
    UsedEnd {},
    InputsStaged {},
    ElectricityStaged {},
    // Use the frozen quote's result, not a second deduction. Create missing
    // accounts with the resolved key and preserve all unrelated fields.
    ReserveAccount {
        liquid_after_reservation: String,
    },
    AccountStaged {},
    Target {
        exists: bool,
        now: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    InvalidAmount,
    Denied {
        reason: String,
    },
    ReadFactory,
    ReadLocation,
    CheckQuoteEligibility,
    ReadCapacityExisting,
    ReadCapacityReserved,
    ReadCapacity {
        required: u64,
        quoted_at: u64,
    },
    ReadPending {
        count: u64,
    },
    ReadFactoryOrder,
    ReadJob {
        count: u64,
    },
    ReadEffectiveSlots {
        jobs: u64,
    },
    CheckInputLedger,
    ReadLedger,
    ReadMaterial {
        pass: Pass,
        index: u8,
        material: &'static str,
        required: i64,
    },
    ReadElectricity,
    ReadPriceExisting {
        electricity_after_reservation: i64,
    },
    ReadWave2 {
        owned: u64,
        quoted_at: u64,
    },
    ReadFallback {
        owned: u64,
    },
    ClaimQuote {
        reputation: i64,
        owned: u64,
    },
    ResolveQuoteAccount {
        upfront_liquid: String,
    },
    ReadDevVesting {
        pass: Pass,
        bucket: &'static str,
    },
    ReadDevAccount {
        pass: Pass,
        prefix: &'static str,
    },
    ReadAccount {
        pass: Pass,
        source: Source,
    },
    ReadDependencies {
        liquid_after_reservation: String,
    },
    ReadDigestFallback,
    ReadDigestExisting {
        reputation: Option<i64>,
    },
    ReadDigestReserved,
    HashDependencies,
    ReadPrincipal,
    // Rebuild inputs as the original BTreeMap. Hash the full quote with
    // empty quote_digest, original optional world binding, starter player,
    // resolved source and pinned maintenance.
    HashQuote {
        policy_version: u32,
        recipe_id: &'static str,
        quoted_at: u64,
        expires_at: u64,
        inputs: [(&'static str, i64); 5],
        electricity: i64,
    },
    ReturnQuote,
    ReadUsed,
    StageInputs,
    StageElectricity {
        amount: i64,
    },
    ResolveReservationAccount,
    StageAccount {
        liquid_balance: String,
    },
    HashKeyAndCheckTarget {
        prefix: &'static str,
    },
    // All progress timestamps, delivery, terminal reason and refunded_at
    // start absent. Retain the quote, its inputs and the original order key.
    Reserve {
        phase: &'static str,
        policy_version: u32,
        confirmed_at: u64,
        ready_at: u64,
        completed_work_ticks: u32,
        refund_pending: bool,
    },
}

fn deny(reason: impl Into<String>) -> Decision {
    Decision::Denied {
        reason: reason.into(),
    }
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

fn material(pass: Pass, index: u8) -> Decision {
    match INPUTS.get(usize::from(index)) {
        Some(&(material, required)) => Decision::ReadMaterial {
            pass,
            index,
            material,
            required,
        },
        None => match pass {
            Pass::Quote => Decision::ReadElectricity,
            Pass::Reserve => Decision::StageInputs,
        },
    }
}

fn price(slot: u8, activation: &str, bond: &str, upkeep: &str) -> Decision {
    if slot < 2 {
        return deny("additional_slot_required");
    }
    let (Some(activation), Some(bond), Some(upkeep)) =
        (amount(activation), amount(bond), amount(upkeep))
    else {
        return Decision::InvalidAmount;
    };
    // The original fixed tariffs fit u128. Reject impossible continuations.
    let Some(upfront) = activation
        .checked_add(bond)
        .and_then(|v| v.checked_add(upkeep))
    else {
        return Decision::InvalidAmount;
    };
    Decision::ResolveQuoteAccount {
        upfront_liquid: upfront.to_string(),
    }
}

fn liquid(upfront: &str, balance: Option<&str>) -> Decision {
    let (Some(cost), Some(balance)) = (amount(upfront), amount(balance.unwrap_or("0"))) else {
        return Decision::InvalidAmount;
    };
    match balance.checked_sub(cost) {
        Some(after) => Decision::ReadDependencies {
            liquid_after_reservation: after.to_string(),
        },
        None => deny("insufficient_liquid_claim_reservation"),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Source as S};
    match input {
        I::Begin {
            purpose: Purpose::Confirm,
            quoted_at,
            now,
        } if quoted_at > now || now >= quoted_at.saturating_add(5) => {
            deny("manufacturing_quote_expired")
        }
        I::Begin { .. } => ReadFactory,
        I::Factory { found: false } => deny("factory_not_found"),
        I::Factory { found: true } => ReadLocation,
        I::Location { found: false } => deny("factory_location_unavailable"),
        I::Location { found: true } => CheckQuoteEligibility,
        I::Eligible {} => ReadCapacityExisting,
        I::CapacityExisting {} => ReadCapacityReserved,
        I::CapacityUnion { unique, quoted_at } => match unique.checked_add(1) {
            Some(required) => ReadCapacity { required, quoted_at },
            None => InvalidStep,
        },
        I::Capacity { required, cap } if required > u64::from(cap) => {
            deny("manufacturing_acquisition_cap")
        }
        I::Capacity { .. } => ReadPending { count: 0 },
        // Collect the whole owner list before checking its length.
        I::Pending {
            count,
            owner,
            order_owner,
            terminal,
        } => {
            let add = u64::from(owner == order_owner && !terminal);
            match count.checked_add(add) {
                Some(count) => ReadPending { count },
                None => InvalidStep,
            }
        }
        I::PendingEnd { count } if count >= 2 => deny(ORDER_CAPACITY),
        I::PendingEnd { .. } => ReadFactoryOrder,
        I::FactoryOrder {
            factory,
            order_factory,
            terminal,
        } => {
            if factory == order_factory && !terminal {
                deny(ORDER_CAPACITY)
            } else {
                ReadFactoryOrder
            }
        }
        I::FactoryOrdersEnd {} => ReadJob { count: 0 },
        I::Job { count, factory, job_factory } => {
            match count.checked_add(u64::from(factory == job_factory)) {
                Some(count) => ReadJob { count },
                None => InvalidStep,
            }
        }
        I::JobsEnd { count, active } => ReadEffectiveSlots { jobs: count.max(active) },
        I::Slots { jobs, effective } if jobs >= u64::from(effective) => {
            deny("factory_capacity_reserved")
        }
        I::Slots { .. } => CheckInputLedger,
        I::InputLedger { owner, agent } if agent == Some(owner) => ReadLedger,
        I::InputLedger { .. } => deny("unsupported_input_authority_scope"),
        I::Ledger { found: false } => deny("input_ledger_missing"),
        I::Ledger { found: true } => material(Pass::Quote, 0),
        I::Material { pass, index, available } => {
            let Some(&(kind, required)) = INPUTS.get(usize::from(index)) else {
                return InvalidStep;
            };
            if available.unwrap_or_default() < required {
                deny(format!("insufficient_material:{kind}"))
            } else {
                material(pass, index + 1)
            }
        }
        I::Electricity { available } if available < POWER => {
            deny("insufficient_manufacturing_electricity")
        }
        I::Electricity { available } => ReadPriceExisting {
            electricity_after_reservation: available - POWER,
        },
        I::PriceExisting {
            existing,
            pending,
            quoted_at,
        } => match existing.checked_add(pending) {
            Some(owned) => ReadWave2 { owned, quoted_at },
            None => InvalidStep,
        },
        I::Wave2 {
            owned,
            reputation: Some(reputation),
        } => ClaimQuote { reputation, owned },
        I::Wave2 { owned, reputation: None } => ReadFallback { owned },
        I::Fallback { owned, reputation } => ClaimQuote {
            reputation: reputation.unwrap_or_default(),
            owned,
        },
        I::Price {
            slot_index,
            activation_fee_amount,
            claim_bond_amount,
            upkeep_per_epoch,
        } => price(
            slot_index,
            &activation_fee_amount,
            &claim_bond_amount,
            &upkeep_per_epoch,
        ),
        I::OwnerAccount { pass, found: true } => ReadAccount { pass, source: S::Canonical },
        I::OwnerAccount { pass, found: false } => ReadDevVesting {
            pass,
            bucket: "dev_local_w3_starter_vesting",
        },
        // Append owner.trim() to the prefix. Actor fallback retains raw bytes.
        I::DevVesting { pass, present: true } => ReadDevAccount {
            pass,
            prefix: "protocol:devlocal.",
        },
        I::DevVesting { pass, present: false } | I::DevAccount { pass, found: false } => {
            ReadAccount { pass, source: S::Actor }
        }
        I::DevAccount { pass, found: true } => ReadAccount { pass, source: S::DevLocal },
        I::Liquid { upfront_liquid, balance } => liquid(&upfront_liquid, balance.as_deref()),
        I::Dependencies { wave2: None } => ReadDigestFallback,
        I::Dependencies { wave2: reputation } | I::DigestFallback { reputation } => {
            ReadDigestExisting { reputation }
        }
        I::DigestExisting {} => ReadDigestReserved,
        I::DigestReserved {} => HashDependencies,
        I::DependenciesHashed {} => ReadPrincipal,
        I::Principal { source_found: false, .. } => deny("manufacturing_root_owner_unavailable"),
        I::Principal { quoted_at, .. } => match quoted_at.checked_add(5) {
            None => deny("time_overflow"),
            Some(expires_at) => HashQuote {
                policy_version: 1,
                recipe_id: "recipe.assembler.agent_mk1",
                quoted_at,
                expires_at,
                inputs: INPUTS,
                electricity: POWER,
            },
        },
        I::QuoteHashed {
            purpose: Purpose::Quote,
            supplied: None,
            ..
        } => ReturnQuote,
        I::QuoteHashed {
            purpose: Purpose::Confirm,
            actual,
            supplied: Some(expected),
        } => {
            if actual == expected {
                ReadUsed
            } else {
                deny("manufacturing_quote_changed")
            }
        }
        I::QuoteHashed { .. } => InvalidStep,
        I::Used { supplied, stored } if supplied == stored => deny("manufacturing_quote_consumed"),
        I::Used { .. } => ReadUsed,
        // Repeat debit validation against the selected private ledger. Only
        // after all five succeed may the host subtract all five amounts.
        I::UsedEnd {} => material(Pass::Reserve, 0),
        I::InputsStaged {} => StageElectricity { amount: POWER },
        I::ElectricityStaged {} => ResolveReservationAccount,
        I::ReserveAccount { liquid_after_reservation } => {
            if amount(&liquid_after_reservation).is_none() {
                InvalidAmount
            } else {
                StageAccount {
                    liquid_balance: liquid_after_reservation,
                }
            }
        }
        I::AccountStaged {} => HashKeyAndCheckTarget { prefix: "industrial:" },
        I::Target { exists: true, .. } => deny("target_identity_conflict"),
        I::Target { now, .. } => Reserve {
            phase: "reserved",
            policy_version: 1,
            confirmed_at: now,
            ready_at: now.saturating_add(13),
            completed_work_ticks: 0,
            refund_pending: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Pass, Purpose, Source, decide, deny};

    #[test]
    fn confirm_window_precedes_reads_but_quote_overflow_follows_principal() {
        let run = |quoted_at, now| {
            decide(I::Begin {
                purpose: Purpose::Confirm,
                quoted_at,
                now,
            })
        };
        assert_eq!(run(10, 9), deny("manufacturing_quote_expired"));
        assert_eq!(run(10, 14), ReadFactory);
        assert_eq!(run(10, 15), deny("manufacturing_quote_expired"));
        assert_eq!(run(u64::MAX - 1, u64::MAX - 1), ReadFactory);
        assert_eq!(run(u64::MAX, u64::MAX), deny("manufacturing_quote_expired"));
        let end = |source_found| {
            decide(I::Principal {
                quoted_at: u64::MAX - 1,
                source_found,
            })
        };
        assert_eq!(end(false), deny("manufacturing_root_owner_unavailable"));
        assert_eq!(end(true), deny("time_overflow"));
    }

    #[test]
    fn capacity_union_precedes_pending_and_pricing_counts_real_rows() {
        let union = I::CapacityUnion { unique: 2, quoted_at: 7 };
        assert_eq!(decide(union), ReadCapacity { required: 3, quoted_at: 7 });
        assert_eq!(
            decide(I::Capacity { required: 3, cap: 2 }),
            deny("manufacturing_acquisition_cap")
        );
        assert_eq!(decide(I::Capacity { required: 3, cap: 3 }), ReadPending { count: 0 });
        let pricing = I::PriceExisting { existing: 2, pending: 1, quoted_at: 7 };
        assert_eq!(decide(pricing), ReadWave2 { owned: 3, quoted_at: 7 });
    }

    #[test]
    fn count_all_pending_but_stop_at_first_live_factory_order() {
        let item = |order_owner, terminal| {
            decide(I::Pending {
                count: 1,
                owner: 5,
                order_owner,
                terminal,
            })
        };
        assert_eq!(item(5, true), ReadPending { count: 1 });
        assert_eq!(item(6, false), ReadPending { count: 1 });
        assert_eq!(item(5, false), ReadPending { count: 2 });
        assert_eq!(decide(I::PendingEnd { count: 2 }), deny(super::ORDER_CAPACITY));
        assert_eq!(decide(I::PendingEnd { count: 1 }), ReadFactoryOrder);
        let factory = |terminal| {
            decide(I::FactoryOrder {
                factory: 9,
                order_factory: 9,
                terminal,
            })
        };
        assert_eq!(factory(true), ReadFactoryOrder);
        assert_eq!(factory(false), deny(super::ORDER_CAPACITY));
    }

    #[test]
    fn concurrent_load_is_the_maximum_not_the_sum() {
        let jobs = |count, active| decide(I::JobsEnd { count, active });
        assert_eq!(jobs(1, 1), ReadEffectiveSlots { jobs: 1 });
        assert_eq!(jobs(2, 1), ReadEffectiveSlots { jobs: 2 });
        assert_eq!(jobs(0, 2), ReadEffectiveSlots { jobs: 2 });
        let slots = |jobs| decide(I::Slots { jobs, effective: 2 });
        assert_eq!(slots(1), CheckInputLedger);
        assert_eq!(slots(2), deny("factory_capacity_reserved"));
        let wrong = I::InputLedger { owner: 2, agent: Some(1) };
        assert_eq!(decide(wrong), deny("unsupported_input_authority_scope"));
        assert_eq!(decide(I::Ledger { found: false }), deny("input_ledger_missing"));
    }

    #[test]
    fn quote_and_debit_walk_the_same_five_materials_before_power() {
        let expected = [
            ("alloy_plate", 8),
            ("control_chip", 4),
            ("module_rack", 1),
            ("motor_mk1", 4),
            ("sensor_pack", 2),
        ];
        for pass in [Pass::Quote, Pass::Reserve] {
            let mut next = match pass {
                Pass::Quote => decide(I::Ledger { found: true }),
                Pass::Reserve => decide(I::UsedEnd {}),
            };
            for (index, (material, required)) in expected.into_iter().enumerate() {
                let index = index as u8;
                assert_eq!(
                    next,
                    ReadMaterial {
                        pass,
                        index,
                        material,
                        required,
                    }
                );
                let run = |available| decide(I::Material { pass, index, available });
                let short = deny(format!("insufficient_material:{material}"));
                assert_eq!(run(None), short);
                assert_eq!(run(Some(required - 1)), short);
                next = run(Some(required));
            }
            match pass {
                Pass::Quote => assert_eq!(next, ReadElectricity),
                Pass::Reserve => assert_eq!(next, StageInputs),
            }
        }
        let power = |available| decide(I::Electricity { available });
        assert_eq!(power(47), deny("insufficient_manufacturing_electricity"));
        assert_eq!(power(48), ReadPriceExisting { electricity_after_reservation: 0 });
    }

    #[test]
    fn absent_reputation_defaults_only_for_price_and_not_for_hash() {
        let wave = |reputation| decide(I::Wave2 { owned: 1, reputation });
        assert_eq!(wave(None), ReadFallback { owned: 1 });
        assert_eq!(wave(Some(25)), ClaimQuote { reputation: 25, owned: 1 });
        let missing = I::Fallback { owned: 1, reputation: None };
        assert_eq!(decide(missing), ClaimQuote { reputation: 0, owned: 1 });
        assert_eq!(decide(I::Dependencies { wave2: None }), ReadDigestFallback);
        let digest = I::DigestFallback { reputation: None };
        assert_eq!(decide(digest), ReadDigestExisting { reputation: None });
    }

    #[test]
    fn slot_two_reserves_full_liquid_above_u64_without_grants() {
        let price = |slot_index| {
            decide(I::Price {
                slot_index,
                activation_fee_amount: "150000000000".into(),
                claim_bond_amount: "300000000000".into(),
                upkeep_per_epoch: "38000000000".into(),
            })
        };
        assert_eq!(price(1), deny("additional_slot_required"));
        let upfront_liquid = String::from("488000000000");
        assert_eq!(
            price(2),
            ResolveQuoteAccount {
                upfront_liquid: upfront_liquid.clone(),
            }
        );
        let run = |balance| {
            decide(I::Liquid {
                upfront_liquid: upfront_liquid.clone(),
                balance,
            })
        };
        let short = deny("insufficient_liquid_claim_reservation");
        assert_eq!(run(None), short);
        assert_eq!(run(Some("487999999999".into())), short);
        assert_eq!(run(Some("010".into())), InvalidAmount);
        let wide = u128::from(u64::MAX) + 1_000_000_000_000;
        assert_eq!(
            run(Some(wide.to_string())),
            ReadDependencies {
                liquid_after_reservation: (wide - 488_000_000_000).to_string(),
            }
        );
    }

    #[test]
    fn canonical_account_precedes_dev_local_on_each_pass() {
        for pass in [Pass::Quote, Pass::Reserve] {
            let run = |found| decide(I::OwnerAccount { pass, found });
            assert_eq!(run(true), ReadAccount { pass, source: Source::Canonical });
            assert!(matches!(run(false), ReadDevVesting { .. }));
            let lookup = decide(I::DevVesting { pass, present: true });
            assert!(matches!(lookup, ReadDevAccount { .. }));
            let fallback = decide(I::DevAccount { pass, found: false });
            assert_eq!(fallback, ReadAccount { pass, source: Source::Actor });
        }
    }

    #[test]
    fn only_a_matching_confirmation_scans_for_reuse() {
        let step = |purpose, supplied| decide(I::QuoteHashed { purpose, actual: 5, supplied });
        assert_eq!(step(Purpose::Quote, None), ReturnQuote);
        assert_eq!(step(Purpose::Confirm, Some(4)), deny("manufacturing_quote_changed"));
        assert_eq!(step(Purpose::Confirm, Some(5)), ReadUsed);
        let old = |stored| decide(I::Used { supplied: 5, stored });
        assert_eq!(old(4), ReadUsed);
        assert_eq!(old(5), deny("manufacturing_quote_consumed"));
    }

    #[test]
    fn reservation_is_private_until_target_is_free() {
        assert_eq!(decide(I::InputsStaged {}), StageElectricity { amount: 48 });
        assert_eq!(decide(I::ElectricityStaged {}), ResolveReservationAccount);
        let step = I::ReserveAccount { liquid_after_reservation: "9".into() };
        assert_eq!(decide(step), StageAccount { liquid_balance: "9".into() });
        let target = |exists, now| decide(I::Target { exists, now });
        assert_eq!(target(true, 11), deny("target_identity_conflict"));
        assert!(matches!(target(false, 11), Reserve { ready_at: 24, .. }));
        assert!(matches!(target(false, u64::MAX), Reserve { ready_at: u64::MAX, .. }));
    }
}
