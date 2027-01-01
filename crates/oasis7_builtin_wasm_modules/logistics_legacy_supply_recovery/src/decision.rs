//! Legacy transferable material only. This does not implement emergency
//! electricity. Keep identity, replay, actor checks, frozen schedules,
//! request keys, paid reads and atomic publication in the host. All steps
//! use the same admitted prefix. Null scan rows mean end, never read failure.
//! IDs are exact untrimmed string equality classes with inverse lookups.
//! Keep native order and supply::lineage (byte lengths of crisis and
//! material, then beneficiary). Never concatenate arbitrary IDs directly.
use serde::{Deserialize, Serialize};

type Key = u64;
const WAIT: &str = "await_logistics_receipt_or_already_settled";
const REVOKE: &str = "revocation_not_authorized";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Hot,
    Paged,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disabled {
    Request,
    Freeze,
    Allocate,
    Dispatch,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    Settlement,
    Closure,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Hot,
    PagedCount,
    PagedRelease,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    reserved: i64,
    fulfilled: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    authorization_id: Key,
    allocated: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Rejection-only commands. Allocate and Dispatch both read their batch
    // before looking up its authorization. No branch can open new supply.
    Authorize {
        // For long strings a raw UTF-8 prefix longer than Electricity suffices.
        material: String,
    },
    DisabledBatch {
        found: bool,
    },
    DisabledAuthorization {
        operation: Disabled,
        found: bool,
    },
    // Freeze all close tasks before shipment tasks. Use the effective
    // overlay rows. Lookup the provider only for selected settlement jobs.
    ScheduleClose {
        active: bool,
    },
    ScheduleShipment {
        settled: bool,
    },
    ScheduleReceipt {
        path: Path,
        found: bool,
    },
    StagedSettlement {
        found: bool,
    },
    // Actual command. Paged prepays both base receipt probes and the full
    // prior scan after finding the shipment, even if already settled.
    Shipment {
        path: Path,
        #[serde(deserialize_with = "Option::deserialize")]
        settled: Option<bool>,
    },
    // valid() is constant false. Neither path requires the actor to be
    // the provider. Paged prepays the prefix after finding the base row.
    Close {
        path: Path,
        #[serde(deserialize_with = "Option::deserialize")]
        active: Option<bool>,
    },
    // Visit prior Some(shipment) or Some(auth) entries in forward order.
    // Compare the outer job ID or requested authorization key, respectively.
    Prior {
        scan: Scan,
        expected: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate: Option<u64>,
    },
    Receipt {
        present: bool,
    },
    TransitId {
        present: bool,
    },
    // Use the shipment's recorded lineage and quantities. Paged pays
    // install traversal then reads prior lines newest first before base.
    Settle {
        input: i64,
        delivered: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        line: Option<Line>,
    },
    // Both Paged passes select from base by the embedded auth.id. Count
    // matching rows and cells before reserving. Only the second pass
    // looks up a selected batch's latest copy by its OUTER key.
    Batch {
        pass: Pass,
        authorization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Batch>,
    },
    // Every allocation cell including zero, in order. Use the in-progress
    // lineage first, then prior deltas in reverse, then base. Never group.
    Release {
        path: Path,
        amount: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        reserved: Option<i64>,
    },
    Escrow {
        remaining: i64,
    },
    Credit {
        remaining: i64,
        balance: i64,
    },
    // Reader filtering never grants action authority. For each auth
    // beneficiary add its exact lineage to a single shared set on Keep.
    // For requests, batch demands and allocations use the entry key as
    // participant. A missing batch authorization supplies provider=null.
    Participant {
        #[serde(deserialize_with = "Option::deserialize")]
        reader: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        provider: Option<Key>,
        participant: Key,
    },
    // Both frozen and global lineage maps consult the complete set.
    Lineage {
        visible: bool,
    },
    ShipmentReader {
        #[serde(deserialize_with = "Option::deserialize")]
        reader: Option<Key>,
        beneficiary: Key,
    },
    ShipmentProvider {
        #[serde(deserialize_with = "Option::deserialize")]
        reader: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        provider: Option<Key>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    ReadDisabledAuthorization,
    Skip,
    QueueClose,
    ReadSchedulingReceipt,
    ReadStagedSettlement,
    ReadSettlementProvider,
    NextPrior { scan: Scan },
    ReadReceipt,
    ReadTransitId,
    ReadShipmentLineage,
    StageSettlement {
        reserved: i64,
        fulfilled: i64,
        settled: bool,
    },
    NextBatch { pass: Pass },
    CountBatchAndCells,
    ReserveBatches,
    ReadLatestBatch,
    ScanAllocations,
    CheckEscrow,
    // Control/invariant outcomes are not ordinary business rejections.
    MissingHotLineage,
    PagedAllocationLimit,
    HotSubtractionOverflow { wrapped: i64 },
    StageRelease { reserved: i64, allocation: i64 },
    ReadProviderBalance,
    StageClose {
        balance: i64,
        active: bool,
        remaining_escrow: i64,
    },
    Keep,
    Hide,
    ReadShipmentProvider,
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn settle(input: i64, delivered: i64, line: Option<Line>) -> Decision {
    let Some(line) = line else {
        return deny("lineage_missing");
    };
    let Some(reserved) = line.reserved.checked_sub(input).filter(|v| *v >= 0) else {
        return deny("lineage_reservation_mismatch");
    };
    let Some(fulfilled) = line.fulfilled.checked_add(delivered) else {
        return deny("lineage_overflow");
    };
    Decision::StageSettlement {
        reserved,
        fulfilled,
        settled: true,
    }
}

fn release(path: Path, amount: i64, reserved: Option<i64>) -> Decision {
    use self::Decision::*;
    let Some(reserved) = reserved else {
        return match path {
            Path::Hot => MissingHotLineage,
            Path::Paged => deny("lineage_missing"),
        };
    };
    // Hot uses plain -=. Preserve its build's overflow mode: trap with
    // checks enabled, otherwise stage the wrapped value and clear the cell.
    // Paged redirects overflow to control failure. Neither filters negatives.
    match reserved.checked_sub(amount) {
        Some(value) => StageRelease {
            reserved: value,
            allocation: 0,
        },
        None => match path {
            Path::Hot => HotSubtractionOverflow {
                wrapped: reserved.wrapping_sub(amount),
            },
            Path::Paged => PagedAllocationLimit,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};

    match input {
        I::Authorize { material } => deny(if material == "Electricity" {
            "unsupported_resource_path"
        } else {
            "scope_mismatch"
        }),
        I::DisabledBatch { found: false } => deny("batch_missing"),
        I::DisabledBatch { found: true } => ReadDisabledAuthorization,
        I::DisabledAuthorization { found: false, .. } => deny("authorization_missing"),
        I::DisabledAuthorization { operation, .. } => deny(match operation {
            Disabled::Request => "authorization_or_collection_closed",
            Disabled::Freeze => "batch_not_ready_or_already_frozen",
            Disabled::Allocate => "batch_not_executable",
            Disabled::Dispatch => "allocation_or_dispatch_invalid",
        }),
        I::ScheduleClose { active: true } => QueueClose,
        I::ScheduleClose { active: false } | I::ScheduleShipment { settled: true } => Skip,
        I::ScheduleShipment { settled: false } => ReadSchedulingReceipt,
        I::ScheduleReceipt { found: true, .. } | I::StagedSettlement { found: true } => {
            ReadSettlementProvider
        }
        I::ScheduleReceipt {
            path: Path::Paged, ..
        } => ReadStagedSettlement,
        I::ScheduleReceipt { .. } | I::StagedSettlement { .. } => Skip,
        I::Shipment { settled: None, .. } => deny("shipment_missing"),
        I::Shipment {
            settled: Some(true),
            ..
        } => deny(WAIT),
        I::Shipment { path: Path::Hot, .. } => ReadReceipt,
        I::Shipment { .. } => NextPrior {
            scan: Scan::Settlement,
        },
        I::Close { active: None, .. } => deny("authorization_missing"),
        I::Close {
            active: Some(false),
            ..
        } => deny(REVOKE),
        I::Close { path: Path::Hot, .. } => NextBatch { pass: Pass::Hot },
        I::Close { .. } => NextPrior {
            scan: Scan::Closure,
        },
        I::Prior {
            scan,
            expected,
            candidate: Some(key),
        } => {
            if expected != key {
                NextPrior { scan }
            } else {
                match scan {
                    Scan::Settlement => deny(WAIT),
                    Scan::Closure => deny(REVOKE),
                }
            }
        }
        I::Prior {
            scan: Scan::Settlement,
            ..
        } => ReadReceipt,
        I::Prior { .. } => NextBatch {
            pass: Pass::PagedCount,
        },
        // Scheduling may see a staged settlement. Actual recovery uses
        // read.world's two collections, never the scheduler's union.
        I::Receipt { present: false } | I::TransitId { present: false } => deny(WAIT),
        I::Receipt { present: true } => ReadTransitId,
        I::TransitId { present: true } => ReadShipmentLineage,
        I::Settle {
            input,
            delivered,
            line,
        } => settle(input, delivered, line),
        I::Batch {
            pass,
            authorization,
            row,
        } => match row {
            None if pass == Pass::PagedCount => ReserveBatches,
            None => CheckEscrow,
            Some(b) if !b.allocated || b.authorization_id != authorization => NextBatch { pass },
            Some(_) => match pass {
                Pass::Hot => ScanAllocations,
                Pass::PagedCount => CountBatchAndCells,
                Pass::PagedRelease => ReadLatestBatch,
            },
        },
        I::Release {
            path,
            amount,
            reserved,
        } => release(path, amount, reserved),
        I::Escrow { remaining } if remaining < 0 => deny("negative_credit"),
        I::Escrow { .. } => ReadProviderBalance,
        I::Credit { remaining, .. } if remaining < 0 => deny("negative_credit"),
        I::Credit { remaining, balance } => match balance.checked_add(remaining) {
            Some(balance) => StageClose {
                balance,
                active: false,
                remaining_escrow: 0,
            },
            None => deny("material_overflow"),
        },
        I::Participant {
            reader,
            provider,
            participant,
        } => {
            if (provider.is_some() && reader == provider) || reader == Some(participant) {
                Keep
            } else {
                Hide
            }
        }
        I::Lineage { visible: true } => Keep,
        I::Lineage { visible: false } => Hide,
        I::ShipmentReader {
            reader,
            beneficiary,
        } if reader == Some(beneficiary) => Keep,
        I::ShipmentReader { .. } => ReadShipmentProvider,
        I::ShipmentProvider { reader, provider } if provider.is_some() && reader == provider => {
            Keep
        }
        I::ShipmentProvider { .. } => Hide,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Batch, Decision::*, Disabled, Input as I, Line, Pass, Path::*, REVOKE, Scan, WAIT,
        decide, deny,
    };

    #[test]
    fn all_five_retired_commands_stay_closed() {
        let auth = |material: &str| {
            decide(I::Authorize {
                material: material.into(),
            })
        };
        assert_eq!(auth("Electricity"), deny("unsupported_resource_path"));
        assert_eq!(auth(" Electricity"), deny("scope_mismatch"));
        let lookup = |operation, found| decide(I::DisabledAuthorization { operation, found });
        assert_eq!(decide(I::DisabledBatch { found: false }), deny("batch_missing"));
        assert_eq!(lookup(Disabled::Allocate, false), deny("authorization_missing"));
        assert_eq!(
            lookup(Disabled::Request, true),
            deny("authorization_or_collection_closed")
        );
        assert_eq!(
            lookup(Disabled::Freeze, true),
            deny("batch_not_ready_or_already_frozen")
        );
        assert_eq!(lookup(Disabled::Allocate, true), deny("batch_not_executable"));
        assert_eq!(lookup(Disabled::Dispatch, true), deny("allocation_or_dispatch_invalid"));
    }

    #[test]
    fn staged_task_is_not_a_settlement_receipt() {
        let lookup = |path| decide(I::ScheduleReceipt { path, found: false });
        assert_eq!(decide(I::ScheduleClose { active: true }), QueueClose);
        assert_eq!(decide(I::ScheduleShipment { settled: true }), Skip);
        assert_eq!(lookup(Hot), Skip);
        assert_eq!(lookup(Paged), ReadStagedSettlement);
        assert_eq!(decide(I::StagedSettlement { found: true }), ReadSettlementProvider);
        assert_eq!(decide(I::Receipt { present: false }), deny(WAIT));
    }

    #[test]
    fn shipment_replay_precedes_both_required_marks() {
        let shipment = |path, settled| decide(I::Shipment { path, settled });
        assert_eq!(shipment(Hot, None), deny("shipment_missing"));
        assert_eq!(shipment(Paged, Some(true)), deny(WAIT));
        assert_eq!(shipment(Hot, Some(false)), ReadReceipt);
        let scan = Scan::Settlement;
        assert_eq!(shipment(Paged, Some(false)), NextPrior { scan });
        let prior = |candidate| {
            decide(I::Prior {
                scan,
                expected: 5,
                candidate,
            })
        };
        assert_eq!(prior(Some(6)), NextPrior { scan });
        assert_eq!(prior(Some(5)), deny(WAIT));
        assert_eq!(prior(None), ReadReceipt);
        assert_eq!(decide(I::Receipt { present: true }), ReadTransitId);
        assert_eq!(decide(I::TransitId { present: false }), deny(WAIT));
        assert_eq!(decide(I::TransitId { present: true }), ReadShipmentLineage);
    }

    #[test]
    fn release_full_input_but_add_only_actual_delivery() {
        let check = |reserved, fulfilled| {
            decide(I::Settle {
                input: 9,
                delivered: 6,
                line: Some(Line { reserved, fulfilled }),
            })
        };
        assert_eq!(check(8, i64::MAX), deny("lineage_reservation_mismatch"));
        assert_eq!(check(i64::MIN, 0), deny("lineage_reservation_mismatch"));
        assert_eq!(check(9, i64::MAX), deny("lineage_overflow"));
        assert_eq!(
            check(9, 3),
            StageSettlement {
                reserved: 0,
                fulfilled: 9,
                settled: true,
            }
        );
    }

    #[test]
    fn closure_uses_activity_and_paged_prefix_without_a_provider_gate() {
        let close = |path, active| decide(I::Close { path, active });
        assert_eq!(close(Hot, None), deny("authorization_missing"));
        assert_eq!(close(Hot, Some(false)), deny(REVOKE));
        assert_eq!(close(Hot, Some(true)), NextBatch { pass: Pass::Hot });
        let scan = Scan::Closure;
        assert_eq!(close(Paged, Some(true)), NextPrior { scan });
        let prior = |candidate| {
            decide(I::Prior {
                scan,
                expected: 1,
                candidate,
            })
        };
        assert_eq!(prior(Some(1)), deny(REVOKE));
        assert_eq!(prior(None), NextBatch { pass: Pass::PagedCount });
    }

    #[test]
    fn paged_counts_before_reading_current_allocations() {
        let check = |pass, row| {
            decide(I::Batch {
                pass,
                authorization: 1,
                row,
            })
        };
        let row = |authorization_id, allocated| {
            Some(Batch {
                authorization_id,
                allocated,
            })
        };
        let pass = Pass::PagedCount;
        assert_eq!(check(pass, row(2, true)), NextBatch { pass });
        assert_eq!(check(pass, row(1, false)), NextBatch { pass });
        assert_eq!(check(pass, row(1, true)), CountBatchAndCells);
        assert_eq!(check(pass, None), ReserveBatches);
        assert_eq!(check(Pass::PagedRelease, row(1, true)), ReadLatestBatch);
        assert_eq!(check(Pass::Hot, row(1, true)), ScanAllocations);
        assert_eq!(check(Pass::PagedRelease, None), CheckEscrow);
    }

    #[test]
    fn closure_preserves_cell_order_and_distinct_invariant_failures() {
        let step = |path, reserved, amount| {
            decide(I::Release {
                path,
                amount,
                reserved,
            })
        };
        let expected = |reserved| StageRelease { reserved, allocation: 0 };
        assert_eq!(step(Paged, Some(5), 3), expected(2));
        assert_eq!(step(Paged, Some(2), 4), expected(-2));
        assert_eq!(step(Hot, Some(-2), 0), expected(-2));
        assert_eq!(step(Hot, None, 0), MissingHotLineage);
        assert_eq!(step(Paged, None, 0), deny("lineage_missing"));
        assert_eq!(step(Paged, Some(i64::MIN), 1), PagedAllocationLimit);
        assert_eq!(
            step(Hot, Some(i64::MIN), 1),
            HotSubtractionOverflow { wrapped: i64::MAX }
        );
    }

    #[test]
    fn zero_credit_still_reads_the_provider_before_closure() {
        let credit = |remaining, balance| decide(I::Credit { remaining, balance });
        assert_eq!(decide(I::Escrow { remaining: -1 }), deny("negative_credit"));
        assert_eq!(decide(I::Escrow { remaining: 0 }), ReadProviderBalance);
        assert_eq!(credit(1, i64::MAX), deny("material_overflow"));
        assert_eq!(
            credit(0, 8),
            StageClose {
                balance: 8,
                active: false,
                remaining_escrow: 0,
            }
        );
    }

    #[test]
    fn private_projection_respects_orphans_and_beneficiary_short_circuit() {
        let visible = |reader, provider| {
            decide(I::Participant {
                reader,
                provider,
                participant: 2,
            })
        };
        assert_eq!(visible(None, None), Hide);
        assert_eq!(visible(Some(2), None), Keep);
        assert_eq!(visible(Some(3), Some(3)), Keep);
        assert_eq!(visible(Some(3), Some(1)), Hide);
        assert_eq!(decide(I::Lineage { visible: false }), Hide);
        let shipment = |reader| decide(I::ShipmentReader { reader, beneficiary: 2 });
        assert_eq!(shipment(Some(2)), Keep);
        assert_eq!(shipment(None), ReadShipmentProvider);
        let provider = |reader, provider| decide(I::ShipmentProvider { reader, provider });
        assert_eq!(provider(None, None), Hide);
        assert_eq!(provider(Some(1), Some(1)), Keep);
    }
}
