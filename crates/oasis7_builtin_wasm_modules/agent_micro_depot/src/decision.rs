//! One private command and snapshot. Keys are request-local exact equality
//! classes of untrimmed bytes (include ledger variant). Keep inverse lookups
//! for diagnostics, receipts and writes. Never derive a key from a digest.
//! Hot checks the actor and preloads replay status before entering deployment.
//! Only readiness treats a registry decode error as zero mounted slots.
//! Authority, cursor integrity, metering, transfers and publication stay outside.
use serde::{Deserialize, Serialize};

const DEFAULT_COST: i64 = 6;
type Key = u64;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    facility: Key,
    operator: Key,
    site: Key,
    ledger: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    identity: Identity,
    paid: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    outer_key: Key,
    item: Item,
    active: bool,
    units: u32,
    // Null for every non-site target.
    #[serde(deserialize_with = "Option::deserialize")]
    target_site: Option<Key>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Pass {
    Count { seen: u64 },
    Select {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Scan request ID then facility ID in bounded UTF-8 chunks until nonblank.
    Identifier {
        facility: bool,
        chunk: String,
        last: bool,
    },
    Receipt {
        identity: Identity,
        #[serde(deserialize_with = "Option::deserialize")]
        override_cost: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<Receipt>,
    },
    Quote {
        cost: i64,
    },
    Slot {
        site: Key,
        pass: Pass,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
    Operator {
        found: bool,
    },
    // Both scope resolutions run, ledger first. Null means a scope rejection,
    // never an interrupted read. Retain each original error for translation.
    Scopes {
        deploy: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        ledger_location: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        site_location: Option<Key>,
        mounted: u64,
        cores: i64,
        data: i64,
        cost: i64,
    },
    Viewer {
        mounted: u64,
    },
    Total {
        cores: i64,
    },
    // After preparing any required transfer and the operator Data debit.
    Treasury {
        before: i64,
        cost: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NextChunk,
    CheckFacility,
    EmptyIdentifier,
    ReadReceipt,
    Conflict,
    // Reuse the receipt. Hot still publishes registry state and drains held outputs.
    Replay,
    CostWaived,
    ReadStocks {
        cost: i64,
        cores: i64,
        upkeep_exempt: bool,
    },
    NextCount { seen: u64 },
    CheckOperator { mounted: u64 },
    OperatorMissing,
    ResolveBoth,
    LedgerDenied,
    SiteDenied,
    NotColocated,
    CoreMissing,
    DataMissing,
    Ready,
    RecheckSite,
    NextSlot,
    // Both source decisions are provisional until Commit.
    Retire {
        outer_key: Key,
        units: u32,
    },
    TransferCore { amount: i64 },
    ReadTotal,
    Show,
    Hide,
    TreasuryOverflow,
    Commit {
        treasury: i64,
        upkeep_required: bool,
    },
    InvalidStep,
}

// Read the operator's Data, then the ledger's factory_core balance, then
// count all matching slots. Only then check operator existence again.
fn stocks(cost: i64) -> Decision {
    Decision::ReadStocks {
        cost,
        cores: 1,
        upkeep_exempt: false,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Identifier {
            facility,
            chunk,
            last,
        } => match (chunk.trim().is_empty(), last, facility) {
            (true, false, _) => NextChunk,
            (true, true, _) => EmptyIdentifier,
            (false, _, false) => CheckFacility,
            (false, _, true) => ReadReceipt,
        },
        I::Receipt {
            identity,
            override_cost,
            existing,
        } => {
            let cost = override_cost.unwrap_or(DEFAULT_COST);
            match existing {
                Some(r) if r.identity == identity && r.paid == cost => Replay,
                Some(_) => Conflict,
                None if cost <= 0 => CostWaived,
                None => stocks(cost),
            }
        }
        I::Quote { cost } => stocks(if cost <= 0 { DEFAULT_COST } else { cost }),
        I::Slot { site, pass, row } => {
            let Some(slot) = row else {
                return match pass {
                    Pass::Count { seen } => CheckOperator { mounted: seen },
                    Pass::Select {} => TransferCore { amount: 1 },
                };
            };
            let eligible = matches!(slot.item, Item::FactoryCore)
                && slot.active
                && slot.units > 0
                && slot.target_site == Some(site);
            match pass {
                Pass::Count { seen } => match seen.checked_add(eligible as u64) {
                    Some(seen) => NextCount { seen },
                    None => InvalidStep,
                },
                Pass::Select {} if eligible => Retire {
                    outer_key: slot.outer_key,
                    units: 0,
                },
                Pass::Select {} => NextSlot,
            }
        }
        I::Operator { found: false } => OperatorMissing,
        I::Operator { found: true } => ResolveBoth,
        I::Scopes {
            deploy,
            ledger_location,
            site_location,
            mounted,
            cores,
            data,
            cost,
        } => {
            // Retain the site location on every result after both scopes succeed.
            if ledger_location.is_none() {
                LedgerDenied
            } else if site_location.is_none() {
                SiteDenied
            } else if ledger_location != site_location {
                NotColocated
            } else if cost <= 0 {
                InvalidStep
            } else if mounted == 0 && cores < 1 {
                CoreMissing
            } else if data < cost {
                DataMissing
            } else if deploy {
                // On success rescan the original registry in outer key order.
                RecheckSite
            } else {
                Ready
            }
        }
        I::Viewer { mounted: 0 } => ReadTotal,
        I::Viewer { .. } => Show,
        I::Total { cores } if cores > 0 => Show,
        I::Total { .. } => Hide,
        I::Treasury { cost, .. } if cost <= 0 => InvalidStep,
        I::Treasury { before, cost } => match before.checked_add(cost) {
            Some(treasury) => Commit {
                treasury,
                upkeep_required: true,
            },
            None => TreasuryOverflow,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Identity, Input as I, Item, Pass, Receipt, Slot, decide, stocks};

    const ID: Identity = Identity {
        facility: 1,
        operator: 2,
        site: 3,
        ledger: 4,
    };

    #[test]
    fn blank_chunks_do_not_discard_a_later_identifier() {
        let step = |facility, chunk: &str, last| {
            decide(I::Identifier {
                facility,
                chunk: chunk.into(),
                last,
            })
        };
        assert_eq!(step(false, "　", false), NextChunk);
        assert_eq!(step(false, " x ", false), CheckFacility);
        assert_eq!(step(true, "\n", true), EmptyIdentifier);
        assert_eq!(step(true, "f", true), ReadReceipt);
    }

    #[test]
    fn receipt_identity_and_paid_cost_precede_waiver_check() {
        let step = |identity, override_cost, paid| {
            decide(I::Receipt {
                identity: ID,
                override_cost,
                existing: Some(Receipt { identity, paid }),
            })
        };
        assert_eq!(step(ID, None, 6), Replay);
        assert_eq!(step(ID, Some(0), 0), Replay);
        assert_eq!(step(ID, Some(0), 6), Conflict);
        let other = Identity { ledger: 5, ..ID };
        assert_eq!(step(other, None, 6), Conflict);
    }

    #[test]
    fn only_quotes_default_nonpositive_costs() {
        let start = |override_cost| {
            decide(I::Receipt {
                identity: ID,
                override_cost,
                existing: None,
            })
        };
        assert_eq!(decide(I::Quote { cost: -1 }), stocks(6));
        assert_eq!(start(None), stocks(6));
        assert_eq!(start(Some(7)), stocks(7));
        assert_eq!(start(Some(0)), CostWaived);
    }

    #[test]
    fn count_all_but_select_only_the_first_matching_outer_key() {
        let slot = |item, active, units, target_site| {
            Some(Slot {
                outer_key: 7,
                item,
                active,
                units,
                target_site,
            })
        };
        let step = |pass, row| decide(I::Slot { site: 3, pass, row });
        let core = || slot(Item::FactoryCore, true, 2, Some(3));
        let count = Pass::Count { seen: 1 };
        assert_eq!(step(count, core()), NextCount { seen: 2 });
        let end = step(Pass::Count { seen: 2 }, None);
        assert_eq!(end, CheckOperator { mounted: 2 });
        let select = |row| step(Pass::Select {}, row);
        assert_eq!(select(slot(Item::SensorPack, true, 2, Some(3))), NextSlot);
        assert_eq!(select(slot(Item::FactoryCore, false, 2, Some(3))), NextSlot);
        assert_eq!(select(slot(Item::FactoryCore, true, 0, Some(3))), NextSlot);
        assert_eq!(select(slot(Item::FactoryCore, true, 2, Some(4))), NextSlot);
        assert_eq!(select(slot(Item::FactoryCore, true, 2, None)), NextSlot);
        assert_eq!(
            select(core()),
            Retire {
                outer_key: 7,
                units: 0
            }
        );
        assert_eq!(select(None), TransferCore { amount: 1 });
    }

    #[test]
    fn scope_failures_then_location_then_core_then_data() {
        let check = |ledger_location, site_location, mounted, cores, data, deploy| {
            decide(I::Scopes {
                deploy,
                ledger_location,
                site_location,
                mounted,
                cores,
                data,
                cost: 6,
            })
        };
        let a = Some(9);
        assert_eq!(decide(I::Operator { found: false }), OperatorMissing);
        assert_eq!(decide(I::Operator { found: true }), ResolveBoth);
        assert_eq!(check(None, None, 0, 0, 0, false), LedgerDenied);
        assert_eq!(check(a, None, 0, 0, 0, false), SiteDenied);
        assert_eq!(check(a, Some(8), 0, 0, 0, false), NotColocated);
        assert_eq!(check(a, a, 0, 0, 0, false), CoreMissing);
        assert_eq!(check(a, a, 1, 0, 5, false), DataMissing);
        assert_eq!(check(a, a, 1, 0, 6, false), Ready);
        assert_eq!(check(a, a, 0, 1, 6, true), RecheckSite);
    }

    #[test]
    fn viewer_checks_total_only_without_a_mounted_core() {
        assert_eq!(decide(I::Viewer { mounted: 1 }), Show);
        assert_eq!(decide(I::Viewer { mounted: 0 }), ReadTotal);
        assert_eq!(decide(I::Total { cores: 0 }), Hide);
        assert_eq!(decide(I::Total { cores: 1 }), Show);
    }

    #[test]
    fn treasury_overflow_prevents_commit_and_upkeep_is_never_waived() {
        let end = |before| decide(I::Treasury { before, cost: 6 });
        assert_eq!(end(i64::MAX - 5), TreasuryOverflow);
        assert_eq!(
            end(i64::MAX - 6),
            Commit {
                treasury: i64::MAX,
                upkeep_required: true
            }
        );
    }
}
