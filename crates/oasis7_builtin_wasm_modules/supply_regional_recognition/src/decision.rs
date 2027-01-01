//! One verified downstream use, pinned to one paid snapshot and the exact
//! prior step. Abort on any failed read. Fetch only the requested field's
//! str::trim().len(). Use raw keys everywhere else. Handles are injective
//! over the original strings. Never serialize a consumer ID in the ledger.
//!
//! ReadReceipt uses "reg-supply-use:{delivery}:{completion}" verbatim, even
//! with colons in either ID. Replay returns the stored receipt unchanged.
//! Do not compare its contents or consult the delivery index on a hit.
//! Preserve the journal wrapper's write on replay. On duplicate origin bind
//! the paid prior completion and raw delivery to the native diagnostic.
//!
//! The host verifies the native digests in distinct domains, first for
//! (region, epoch LE, supplier, consumer), then (site, supplier, consumer)
//! under "{site}:{supplier}". On insert_pair stage the digest and the native
//! supplier += credit before the assisted lookup. Otherwise skip that update
//! and balance access entirely. Always bind credit to the previous verdict.
//!
//! Record uses the pre-insert site cardinality. Resolve echo handles to the
//! original fields. Keep private receipt fields out of the public echo.
//! Stage the assisted insertion, origin and receipt in that order. Identity,
//! overflow policy, conservation, authorization and atomic writes stay local.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    LegacyDisabled,
    ActiveV1,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    SupplyDeliveryId,
    DownstreamCompletionId,
    SupplierOwnerId,
    ConsumerOwnerId,
    RegionId,
    SiteId,
    SuppliedMaterial,
    DownstreamProductKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Facts {
    settlement_id: u64,
    region_id: u64,
    site_id: u64,
    supplied_material: u64,
    consumed_qty: u64,
    downstream_product_kind: u64,
    settled_at_tick: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        mode: Mode,
    },
    Identifier {
        field: Field,
        trimmed_bytes: u64,
    },
    Quantity {
        consumed_qty: u64,
    },
    Owners {
        supplier: u64,
        consumer: u64,
    },
    Receipt {
        found: bool,
    },
    Origin {
        consumed: bool,
    },
    EpochPair {
        rewarded: bool,
        consumed_qty: u64,
    },
    Assisted {
        seen: bool,
        distinct: u64,
        credit: u32,
        facts: Facts,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Echo {
    settlement_id: u64,
    region_id: u64,
    site_id: u64,
    supplied_material: u64,
    consumed_qty: u64,
    downstream_product_kind: u64,
    cumulative_unique_assisted_count: u32,
    settled_at_tick: u64,
    issues_ledger_reward: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    LegacyDisabled,
    ReadIdentifier {
        field: Field,
    },
    EmptyIdentifier {
        field: Field,
    },
    ReadQuantity,
    ZeroConsumedQty,
    CompareOwners,
    SelfSupplyIneligible,
    ReadReceipt,
    Replay,
    ReadOrigin,
    DuplicateSupplyOriginConsumed,
    ReadEpochPair,
    ReadAssisted {
        insert_pair: bool,
        credit: u32,
    },
    Record {
        insert_assisted: bool,
        recognition_credit_awarded: u32,
        recognition_domain: &'static str,
        redacted_echo: Echo,
    },
    InvalidContinuation,
}

fn award(qty: u64) -> u32 {
    (qty.min(12) * 2) as u32
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Field::*;
    use self::Input as I;

    match input {
        I::Start { mode } => match mode {
            Mode::LegacyDisabled => LegacyDisabled,
            Mode::ActiveV1 => ReadIdentifier {
                field: SupplyDeliveryId,
            },
        },
        I::Identifier {
            field,
            trimmed_bytes: 0,
        } => EmptyIdentifier { field },
        I::Identifier { field, .. } => ReadIdentifier {
            field: match field {
                SupplyDeliveryId => DownstreamCompletionId,
                DownstreamCompletionId => SupplierOwnerId,
                SupplierOwnerId => ConsumerOwnerId,
                ConsumerOwnerId => RegionId,
                RegionId => SiteId,
                SiteId => SuppliedMaterial,
                SuppliedMaterial => DownstreamProductKind,
                DownstreamProductKind => return ReadQuantity,
            },
        },
        I::Quantity { consumed_qty: 0 } => ZeroConsumedQty,
        I::Quantity { .. } => CompareOwners,
        I::Owners { supplier, consumer } if supplier == consumer => SelfSupplyIneligible,
        I::Owners { .. } => ReadReceipt,
        I::Receipt { found: true } => Replay,
        I::Receipt { found: false } => ReadOrigin,
        I::Origin { consumed: true } => DuplicateSupplyOriginConsumed,
        I::Origin { consumed: false } => ReadEpochPair,
        I::EpochPair {
            rewarded,
            consumed_qty,
        } => {
            if consumed_qty == 0 {
                return InvalidContinuation;
            }
            ReadAssisted {
                insert_pair: !rewarded,
                credit: if rewarded { 0 } else { award(consumed_qty) },
            }
        }
        I::Assisted {
            seen,
            distinct,
            credit,
            facts,
        } => {
            if facts.consumed_qty == 0
                || (credit != 0 && credit != award(facts.consumed_qty))
                || (seen && distinct == 0)
            {
                return InvalidContinuation;
            }
            let count = distinct.saturating_add(u64::from(!seen));
            Record {
                insert_assisted: !seen,
                recognition_credit_awarded: credit,
                recognition_domain: "regional_supply_utility",
                redacted_echo: Echo {
                    settlement_id: facts.settlement_id,
                    region_id: facts.region_id,
                    site_id: facts.site_id,
                    supplied_material: facts.supplied_material,
                    consumed_qty: facts.consumed_qty,
                    downstream_product_kind: facts.downstream_product_kind,
                    cumulative_unique_assisted_count: u32::try_from(count).unwrap_or(u32::MAX),
                    settled_at_tick: facts.settled_at_tick,
                    issues_ledger_reward: false,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Field::*;
    use super::{Decision, Facts, Input, Mode, decide};
    use serde_json::json;

    fn epoch(rewarded: bool, consumed_qty: u64) -> Decision {
        decide(Input::EpochPair {
            rewarded,
            consumed_qty,
        })
    }

    fn site(seen: bool, distinct: u64, credit: u32) -> Decision {
        decide(Input::Assisted {
            seen,
            distinct,
            credit,
            facts: Facts {
                settlement_id: 7,
                region_id: 8,
                site_id: 9,
                supplied_material: 10,
                consumed_qty: 20,
                downstream_product_kind: 11,
                settled_at_tick: 140,
            },
        })
    }

    #[test]
    fn disabled_precedes_all_eight_ordered_blank_checks() {
        let start = |mode| decide(Input::Start { mode });
        assert_eq!(start(Mode::LegacyDisabled), LegacyDisabled);
        let mut next = start(Mode::ActiveV1);
        for field in [
            SupplyDeliveryId,
            DownstreamCompletionId,
            SupplierOwnerId,
            ConsumerOwnerId,
            RegionId,
            SiteId,
            SuppliedMaterial,
            DownstreamProductKind,
        ] {
            assert_eq!(next, ReadIdentifier { field });
            let read = |trimmed_bytes| {
                decide(Input::Identifier {
                    field,
                    trimmed_bytes,
                })
            };
            assert_eq!(read(0), EmptyIdentifier { field });
            next = read(1);
        }
        assert_eq!(next, ReadQuantity);
    }

    #[test]
    fn quantity_and_raw_owner_equality_precede_replay() {
        let quantity = |consumed_qty| decide(Input::Quantity { consumed_qty });
        assert_eq!(quantity(0), ZeroConsumedQty);
        assert_eq!(quantity(1), CompareOwners);
        let owners = |consumer| {
            decide(Input::Owners {
                supplier: 1,
                consumer,
            })
        };
        assert_eq!(owners(1), SelfSupplyIneligible);
        assert_eq!(owners(2), ReadReceipt);
    }

    #[test]
    fn exact_receipt_hit_never_reopens_a_consumed_origin() {
        assert_eq!(decide(Input::Receipt { found: true }), Replay);
        assert_eq!(decide(Input::Receipt { found: false }), ReadOrigin);
        let origin = |consumed| decide(Input::Origin { consumed });
        assert_eq!(origin(true), DuplicateSupplyOriginConsumed);
        assert_eq!(origin(false), ReadEpochPair);
    }

    #[test]
    fn cap_before_multiplication_even_for_maximum_quantity() {
        for (qty, credit) in [(1, 2), (2, 4), (11, 22), (12, 24), (u64::MAX, 24)] {
            assert_eq!(
                epoch(false, qty),
                ReadAssisted {
                    insert_pair: true,
                    credit,
                }
            );
        }
    }

    #[test]
    fn same_epoch_pair_can_still_assist_a_new_site() {
        assert_eq!(
            epoch(true, 20),
            ReadAssisted {
                insert_pair: false,
                credit: 0,
            }
        );
        let Record {
            insert_assisted,
            redacted_echo,
            ..
        } = site(false, 0, 0)
        else {
            panic!()
        };
        assert!(insert_assisted);
        assert_eq!(redacted_echo.cumulative_unique_assisted_count, 1);
    }

    #[test]
    fn fresh_epoch_can_credit_a_previously_assisted_consumer() {
        let Record {
            insert_assisted,
            recognition_credit_awarded,
            redacted_echo,
            ..
        } = site(true, 3, 24)
        else {
            panic!()
        };
        assert!(!insert_assisted);
        assert_eq!(recognition_credit_awarded, 24);
        assert_eq!(redacted_echo.cumulative_unique_assisted_count, 3);
    }

    #[test]
    fn counts_narrow_only_after_the_distinct_insert() {
        let prior = u64::from(u32::MAX);
        for n in [prior - 1, prior, u64::MAX] {
            let Record { redacted_echo, .. } = site(false, n, 24) else {
                panic!()
            };
            let count = redacted_echo.cumulative_unique_assisted_count;
            assert_eq!(count, u32::MAX);
        }
    }

    #[test]
    fn inconsistent_facts_cannot_create_a_receipt() {
        assert_eq!(epoch(false, 0), InvalidContinuation);
        assert_eq!(site(true, 0, 0), InvalidContinuation);
        assert_eq!(site(false, 1, 22), InvalidContinuation);
    }

    #[test]
    fn wire_caps_credit_but_echoes_full_consumption_without_owner_fields() {
        let mut action = json!({
            "kind":"assisted","seen":false,"distinct":1,"credit":24,
            "facts":{"settlement_id":7,"region_id":8,"site_id":9,"supplied_material":10,
                     "consumed_qty":20,"downstream_product_kind":11,"settled_at_tick":140}
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({
                "kind":"record","insert_assisted":true,"recognition_credit_awarded":24,
                "recognition_domain":"regional_supply_utility",
                "redacted_echo":{
                    "settlement_id":7,"region_id":8,"site_id":9,"supplied_material":10,
                    "consumed_qty":20,"downstream_product_kind":11,
                    "cumulative_unique_assisted_count":2,"settled_at_tick":140,
                    "issues_ledger_reward":false
                }
            })
        );
        action["facts"]["consumer_owner_id"] = json!("private");
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
