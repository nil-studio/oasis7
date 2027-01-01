//! Private ledger decisions. Use one paid snapshot and exact BTree keys.
//! Bind every step to its operation, arguments and prior output. Abort on
//! transport, budget, evidence or encoding failure. The host owns identity,
//! original receipts, fingerprint serialization, ledger reads, conservation,
//! current time, fee/stock invariants, transfers and atomic publication.
//!
//! Journal runs after the native account and receipt lookups. Open resolves
//! funding even on retry. Only Open reads saved_tick. For Settle and Refund
//! pass zero on a contains_key hit and null on a miss, without reading the
//! receipt. Settle rejects system accounts first. A retry uses
//! the host's saved receipt alias check, never a fresh proof scan. On a miss
//! authenticate the original evidence before Start. DeliverySource uses only
//! the host's verified direct, persisted and journal facts after the native
//! reads, including both persisted maps and the journal. Preserve the exact
//! prefixes, IDs and proof. A new refund looks up the poster before Start.
//!
//! After Start use the original semantic_fp JSON. Only Open includes the
//! opening tick and expiry. No operation includes the available balances.
//! Look up storm claims, storm settlements and then the shared escrow receipt
//! in order. Compare the complete fingerprint. Replay returns the untouched
//! receipt with no transfer or save. Trim only when testing blankness.
//!
//! After ReadFunding send the entire Funding output as the action of
//! gameplay.storm_mutual_aid 0.1.0. Pass its entire decision back here.
//! Bind both calls to the original five amounts and require exact locked
//! amount on success. Never accept an external verdict or recompute coverage.
//!
//! Predicate handles are injective over the original untrimmed strings.
//! Payment uses the locked balance, then validates the receipt subject.
//! Commit builds an outcome_bounty receipt with no resource or fee deltas.
//! Open stores empty fulfillment fields. On payout also store claimant and
//! verified receipt, then mark the world receipt consumed. Refund retains
//! the poster. Save the shared request receipt last in every ledger path.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Oc(u128);

impl<'de> Deserialize<'de> for Oc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() > 39
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(serde::de::Error::custom("noncanonical OC"));
        }
        s.parse().map(Oc).map_err(serde::de::Error::custom)
    }
}

impl Serialize for Oc {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Open,
    Settle,
    Refund,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Request,
    Bounty,
    Poster,
    Window,
    Recipient,
    Facility,
    Material,
    Claimer,
    WorldReceipt,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Direct,
    Transit,
    Unspecified,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Facts {
    Pioneer {
        window: u64,
        recipient: u64,
    },
    Delivery {
        facility: u64,
        material: u64,
        units: u64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Journal {
        op: Op,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved_tick: Option<u64>,
    },
    DeliverySource {
        source: Source,
        direct: bool,
        persisted: bool,
        journal: bool,
    },
    Poster {
        found: bool,
    },
    Start {
        active: bool,
    },
    StormClaim {
        found: bool,
    },
    StormSettlement {
        found: bool,
    },
    Saved {
        #[serde(deserialize_with = "Option::deserialize")]
        same: Option<bool>,
    },
    Identifier {
        op: Op,
        field: Field,
        blank: bool,
    },
    Window {
        opened: u64,
        expires: u64,
    },
    Predicate {
        pioneer: bool,
    },
    Minimum {
        units: u64,
    },
    Lookup {
        op: Op,
        found: bool,
    },
    PrepareFunding {
        attempted: Oc,
        requested: Oc,
        liquid: Oc,
        restricted: Oc,
        held: Oc,
    },
    Eligible {
        locked: Oc,
    },
    RestrictedBalanceNotEligibleForEscrow {},
    InvalidEscrowAmount {},
    InsufficientLiquidOc {},
    Consumed {
        used: bool,
    },
    Lifecycle {
        op: Op,
        active_locked: bool,
    },
    Interval {
        now: u64,
        opened: u64,
        expires: u64,
    },
    Proof {
        required: Facts,
        actual: Facts,
    },
    Expiry {
        now: u64,
        expires: u64,
    },
    Payment {
        op: Op,
        locked: Oc,
        bounty_blank: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    ActiveLocked,
    SettledPayout,
    RefundedExpired,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    OpenAt {
        tick: u64,
    },
    ReadSavedAlias,
    VerifyEvidence,
    UseDirect,
    UseTransit,
    ReadPoster,
    StartLedger,
    LegacyRuleModeDisabled,
    Fingerprint,
    ReadStormSettlements,
    ReadReceipt,
    Replay,
    SemanticConflict,
    ReadId {
        field: Field,
    },
    InvalidIdentifier,
    ReadWindow,
    InvalidTimeWindow,
    ReadPredicate,
    ReadMinimum,
    ReadBounty,
    EscrowAlreadyExists,
    ReadFunding,
    Funding {
        attempted: Oc,
        requested: Oc,
        liquid: Oc,
        restricted: Oc,
        held: Oc,
    },
    RestrictedBalanceNotEligibleForEscrow,
    InvalidEscrowAmount,
    InsufficientLiquidOc,
    ReadConsumed,
    PredicateVerificationFailed,
    EscrowNotFound,
    ReadLifecycle,
    EscrowNotOpen,
    ReadInterval,
    ReadProof,
    ReadExpiry,
    EscrowNotExpired,
    ReadLocked,
    Commit {
        lifecycle: Lifecycle,
        locked_in_oc: Oc,
        payout_out_oc: Oc,
        refunded_out_oc: Oc,
        consume_world_receipt: bool,
    },
    InvalidStep,
}

fn matches_proof(required: Facts, actual: Facts) -> bool {
    use self::Facts::*;
    match (required, actual) {
        (
            Pioneer { window, recipient },
            Pioneer {
                window: site,
                recipient: owner,
            },
        ) => window == site && recipient == owner,
        (
            Delivery {
                facility,
                material,
                units,
            },
            Delivery {
                facility: site,
                material: item,
                units: arrived,
            },
        ) => facility == site && material == item && arrived >= units,
        _ => false,
    }
}

fn commit(op: Op, amount: Oc) -> Decision {
    use self::Lifecycle::*;
    let zero = Oc(0);
    let (lifecycle, locked_in_oc, payout_out_oc, refunded_out_oc) = match op {
        Op::Open => (ActiveLocked, amount, zero, zero),
        Op::Settle => (SettledPayout, zero, amount, zero),
        Op::Refund => (RefundedExpired, zero, zero, amount),
    };
    Decision::Commit {
        lifecycle,
        locked_in_oc,
        payout_out_oc,
        refunded_out_oc,
        consume_world_receipt: lifecycle == SettledPayout,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Field::*;
    use self::Input as I;
    use self::Op::*;
    match input {
        I::Journal {
            op,
            now,
            saved_tick,
        } => match op {
            Open => OpenAt {
                tick: saved_tick.unwrap_or(now),
            },
            Settle if saved_tick.is_some() => ReadSavedAlias,
            Settle => VerifyEvidence,
            Refund if saved_tick.is_some() => StartLedger,
            Refund => ReadPoster,
        },
        I::DeliverySource {
            source,
            direct,
            persisted,
            journal,
        } => {
            let direct = source != Source::Transit && direct;
            let transit = source != Source::Direct && (persisted || journal);
            match (direct, transit) {
                (true, false) => UseDirect,
                (false, true) => UseTransit,
                _ => PredicateVerificationFailed,
            }
        }
        I::Poster { found: false } => EscrowNotFound,
        I::Poster { found: true } => StartLedger,
        I::Start { active: false } => LegacyRuleModeDisabled,
        I::Start { active: true } => Fingerprint,
        I::StormClaim { found: true } | I::StormSettlement { found: true } => SemanticConflict,
        I::StormClaim { found: false } => ReadStormSettlements,
        I::StormSettlement { found: false } => ReadReceipt,
        I::Saved { same } => match same {
            Some(true) => Replay,
            Some(false) => SemanticConflict,
            None => ReadId { field: Request },
        },
        I::Identifier { blank: true, .. } => InvalidIdentifier,
        I::Identifier { op, field, .. } => match (op, field) {
            (Open, Request) => ReadId { field: Bounty },
            (Open, Bounty) => ReadId { field: Poster },
            (Open, Poster) => ReadWindow,
            (Open, Window) => ReadId { field: Recipient },
            (Open, Recipient) => ReadBounty,
            (Open, Facility) => ReadId { field: Material },
            (Open, Material) => ReadMinimum,
            (Settle, Request) => ReadId { field: Claimer },
            (Settle, Claimer) => ReadId { field: WorldReceipt },
            (Settle, WorldReceipt) => ReadConsumed,
            (Refund, Request) => ReadBounty,
            _ => InvalidStep,
        },
        I::Window { opened, expires } if expires <= opened => InvalidTimeWindow,
        I::Window { .. } => ReadPredicate,
        I::Predicate { pioneer: true } => ReadId { field: Window },
        I::Predicate { pioneer: false } => ReadId { field: Facility },
        I::Minimum { units: 0 } => InvalidIdentifier,
        I::Minimum { .. } => ReadBounty,
        I::Lookup { op, found } => match (op, found) {
            (Open, true) => EscrowAlreadyExists,
            (Open, false) => ReadFunding,
            (_, true) => ReadLifecycle,
            (_, false) => EscrowNotFound,
        },
        I::PrepareFunding {
            attempted,
            requested,
            liquid,
            restricted,
            held,
        } => Funding {
            attempted,
            requested,
            liquid,
            restricted,
            held,
        },
        I::Eligible { locked } => commit(Open, locked),
        I::RestrictedBalanceNotEligibleForEscrow {} => RestrictedBalanceNotEligibleForEscrow,
        I::InvalidEscrowAmount {} => InvalidEscrowAmount,
        I::InsufficientLiquidOc {} => InsufficientLiquidOc,
        I::Consumed { used: true } => PredicateVerificationFailed,
        I::Consumed { used: false } => ReadBounty,
        I::Lifecycle {
            active_locked: false,
            ..
        } => EscrowNotOpen,
        I::Lifecycle { op, .. } => match op {
            Settle => ReadInterval,
            Refund => ReadExpiry,
            Open => InvalidStep,
        },
        I::Interval {
            now,
            opened,
            expires,
        } if now < opened || now >= expires => EscrowNotOpen,
        I::Interval { .. } => ReadProof,
        I::Proof { required, actual } if matches_proof(required, actual) => ReadLocked,
        I::Proof { .. } => PredicateVerificationFailed,
        I::Expiry { now, expires } if now < expires => EscrowNotExpired,
        I::Expiry { .. } => ReadLocked,
        I::Payment {
            bounty_blank: true, ..
        } => InvalidIdentifier,
        I::Payment { op: Open, .. } => InvalidStep,
        I::Payment { op, locked, .. } => commit(op, locked),
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Field::*;
    use super::Input as I;
    use super::Op::*;
    use super::*;
    use serde_json::json;

    fn wire(action: serde_json::Value) -> serde_json::Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        serde_json::to_value(result).unwrap()
    }

    #[test]
    fn adapter_preserves_each_retry_path() {
        let journal = |op, saved_tick| {
            decide(I::Journal {
                op,
                now: 17,
                saved_tick,
            })
        };
        assert_eq!(journal(Open, Some(0)), OpenAt { tick: 0 });
        assert_eq!(journal(Open, None), OpenAt { tick: 17 });
        assert_eq!(journal(Settle, Some(0)), ReadSavedAlias);
        assert_eq!(journal(Settle, None), VerifyEvidence);
        assert_eq!(journal(Refund, Some(0)), StartLedger);
        assert_eq!(journal(Refund, None), ReadPoster);
        assert_eq!(decide(I::Poster { found: false }), EscrowNotFound);
    }

    #[test]
    fn ambiguous_numeric_evidence_needs_an_explicit_source() {
        let pick = |source, persisted, journal| {
            decide(I::DeliverySource {
                source,
                direct: true,
                persisted,
                journal,
            })
        };
        let both = pick(Source::Unspecified, false, true);
        assert_eq!(both, PredicateVerificationFailed);
        assert_eq!(pick(Source::Direct, true, true), UseDirect);
        assert_eq!(pick(Source::Transit, true, false), UseTransit);
        assert_eq!(pick(Source::Transit, false, true), UseTransit);
    }

    #[test]
    fn storm_conflicts_precede_semantic_replay_and_validation() {
        assert_eq!(decide(I::Start { active: false }), LegacyRuleModeDisabled);
        let claim = |found| decide(I::StormClaim { found });
        let settlement = |found| decide(I::StormSettlement { found });
        assert_eq!(claim(true), SemanticConflict);
        assert_eq!(claim(false), ReadStormSettlements);
        assert_eq!(settlement(true), SemanticConflict);
        assert_eq!(settlement(false), ReadReceipt);
        let saved = |same| decide(I::Saved { same });
        assert_eq!(saved(Some(false)), SemanticConflict);
        assert_eq!(saved(Some(true)), Replay);
        assert_eq!(saved(None), ReadId { field: Request });
    }

    #[test]
    fn open_terms_and_duplicate_precede_funding() {
        let field = |op, field| {
            decide(I::Identifier {
                op,
                field,
                blank: false,
            })
        };
        assert_eq!(field(Open, Request), ReadId { field: Bounty });
        assert_eq!(field(Settle, Request), ReadId { field: Claimer });
        assert_eq!(field(Refund, Request), ReadBounty);
        let opened = 9;
        let expires = 9;
        assert_eq!(decide(I::Window { opened, expires }), InvalidTimeWindow);
        assert_eq!(field(Open, Material), ReadMinimum);
        assert_eq!(decide(I::Minimum { units: 0 }), InvalidIdentifier);
        let lookup = |found| decide(I::Lookup { op: Open, found });
        assert_eq!(lookup(true), EscrowAlreadyExists);
        assert_eq!(lookup(false), ReadFunding);
    }

    #[test]
    fn whole_funding_request_and_result_cross_the_private_wire() {
        let mut action = json!({
            "kind":"prepare_funding","attempted":"0","requested":"7",
            "liquid":"7","restricted":"10","held":"2"
        });
        let request = wire(action.clone());
        action["kind"] = json!("funding");
        assert_eq!(request, action);
        let result = wire(json!({"kind":"eligible","locked":"7"}));
        assert_eq!(
            result,
            json!({
                "kind":"commit","lifecycle":"active_locked","locked_in_oc":"7",
                "payout_out_oc":"0","refunded_out_oc":"0","consume_world_receipt":false
            })
        );
        for reason in [
            "restricted_balance_not_eligible_for_escrow",
            "invalid_escrow_amount",
            "insufficient_liquid_oc",
        ] {
            let denied = json!({"kind":reason});
            assert_eq!(wire(denied.clone()), denied);
        }
    }

    #[test]
    fn no_implicit_money_coercion_or_extra_authority() {
        for locked in [json!(7), json!("07"), json!("+7"), json!("")] {
            let action = json!({"kind":"eligible","locked":locked});
            assert!(serde_json::from_value::<I>(action).is_err());
        }
        let extra = json!({"kind":"eligible","locked":"7","approved":true});
        assert!(serde_json::from_value::<I>(extra).is_err());
        let max = u128::MAX.to_string();
        let full = wire(json!({"kind":"eligible","locked":max}));
        assert_eq!(full["locked_in_oc"], max);
    }

    #[test]
    fn consumed_world_receipt_stops_before_time_and_lookup() {
        assert_eq!(decide(I::Consumed { used: true }), PredicateVerificationFailed);
        assert_eq!(decide(I::Consumed { used: false }), ReadBounty);
        let opened = 4;
        let expires = 6;
        let interval = |now| {
            decide(I::Interval {
                now,
                opened,
                expires,
            })
        };
        assert_eq!(interval(3), EscrowNotOpen);
        assert_eq!(interval(4), ReadProof);
        assert_eq!(interval(6), EscrowNotOpen);
    }

    #[test]
    fn proof_needs_exact_variant_keys_and_inclusive_minimum() {
        let check = |required, actual| decide(I::Proof { required, actual });
        let window = 1;
        let pioneer = |recipient| Facts::Pioneer { window, recipient };
        let delivery = |material, units| Facts::Delivery {
            facility: 3,
            material,
            units,
        };
        let bad = PredicateVerificationFailed;
        assert_eq!(check(pioneer(2), pioneer(2)), ReadLocked);
        assert_eq!(check(pioneer(2), pioneer(3)), bad);
        assert_eq!(check(pioneer(2), delivery(2, 5)), bad);
        assert_eq!(check(delivery(2, 5), delivery(2, 4)), bad);
        assert_eq!(check(delivery(2, 5), delivery(1, 6)), bad);
        assert_eq!(check(delivery(2, 5), delivery(2, 5)), ReadLocked);
    }

    #[test]
    fn refund_starts_at_expiry_and_checks_subject_only_at_receipt() {
        let row = |active_locked| {
            decide(I::Lifecycle {
                op: Refund,
                active_locked,
            })
        };
        assert_eq!(row(false), EscrowNotOpen);
        assert_eq!(row(true), ReadExpiry);
        let expiry = |now| decide(I::Expiry { now, expires: 6 });
        assert_eq!(expiry(5), EscrowNotExpired);
        assert_eq!(expiry(6), ReadLocked);
        let pay = |op, bounty_blank| {
            decide(I::Payment {
                op,
                locked: Oc(8),
                bounty_blank,
            })
        };
        assert_eq!(pay(Refund, true), InvalidIdentifier);
        let output = |op| serde_json::to_value(pay(op, false)).unwrap();
        assert_eq!(output(Refund)["refunded_out_oc"], "8");
        assert_eq!(output(Refund)["consume_world_receipt"], false);
        assert_eq!(output(Settle)["payout_out_oc"], "8");
        assert_eq!(output(Settle)["consume_world_receipt"], true);
    }
}
