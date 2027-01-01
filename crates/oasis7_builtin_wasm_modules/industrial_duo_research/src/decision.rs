//! Private lifecycle steps. Bind one metered snapshot, operation, raw IDs,
//! input and prior verdicts. Never publish a fee, deadline or hold separately.
//! Pairs are [Data, Electricity]. Keep authentication, evidence, original
//! fingerprints, escrow transfers, conservation and atomic writes on host.
//! Abort on failed reads. No dispute, co-sign or closure-bucket spending here.
//!
//! The journal wrapper queries activation receipts first. A hit goes to Start
//! without funding or another save. A miss requires the payer agent first,
//! then Funding with absent balance [0,0]. Stock starts with electricity null.
//! StageFunding creates the ledger entry even for zero gaps. Only on success
//! register escrow if needed, transfer positive gaps in pair order and save.
//!
//! Start gates all five ledger entries. Verify the full input fingerprint
//! at the raw charter key. Pass 27 preset bytes, all zero for other lengths.
//! Fields 0..3 are charter, lineage, terms and payer in order. Use trim
//! only for lengths.
//! For each principal check lengths then insert the raw name in paid scratch.
//! Finish ALL rows before Weights, even past three. Supply exact counts and
//! right-pad the first three weights with zero. Check acceptance in roster
//! order. Charters retain raw terms, roster, template, activation and deadline.
//! Activate initializes unexecuted slots, work open, no dispute or notices.
//!
//! Member uses injective raw handles, null at exhaustion. Unit takes the
//! indexed slot for Begin or Record. Close scans in order to null. Apply only
//! after Spend. Bind original principal and start, retain the exact result
//! digest and source_verified even if false. Stop preserves shares and work.
//! OpenNotice hashes the stored charter ID and full ordered units, then sets
//! notice N and the derived C. No charge or state change on rejection.
use serde::{Deserialize, Serialize};

type Pair = [u64; 2];
const FEE: Pair = [1030, 8];
const TOTAL: Pair = [57 * FEE[0], 57 * FEE[1]];

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Activate,
    Begin,
    Record,
    Stop,
    Close,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Charter {
    open: bool,
    activated: u64,
    deadline: u64,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Slot {
    Unexecuted {},
    InProgress { started: u64 },
    Completed {},
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    transitions: u64,
    balance: Pair,
}

fn bucket(transitions: u64) -> Hold {
    Hold {
        transitions,
        balance: [transitions * FEE[0], transitions * FEE[1]],
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Funding {
        balance: Pair,
    },
    Stock {
        gaps: Pair,
        data: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        electricity: Option<i64>,
    },
    Start {
        active: bool,
        op: Op,
    },
    Receipt {
        fingerprint: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
    },
    Preset {
        bytes: [u8; 27],
    },
    Field {
        index: u8,
        trimmed: u64,
    },
    Bounds {
        epoch: u32,
        units: u32,
        window: u64,
        body: u64,
    },
    Principal {
        bytes: u64,
        trimmed: u64,
    },
    Unique {
        inserted: bool,
    },
    Weights {
        principals: u64,
        count: u64,
        bps: [u32; 3],
    },
    Quote {
        quoted: u64,
        activated: u64,
    },
    Acceptance {
        present: bool,
        last: bool,
    },
    Lineage {
        allocated: bool,
        activated: u64,
        window: u64,
    },
    Payer {
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<Pair>,
    },
    Digest {
        trimmed: u64,
    },
    Notice {
        now: u64,
    },
    Fees {
        op: Op,
        spent: Pair,
    },
    Charter {
        op: Op,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Charter>,
    },
    Member {
        principal: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate: Option<u64>,
    },
    Stopped {
        op: Op,
        stopped: bool,
    },
    Unit {
        op: Op,
        completed: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        slot: Option<Slot>,
    },
    Spend {
        op: Op,
        operational: Hold,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Update {
    InProgress,
    Completed,
    StopFutureWork,
    OpenNotice,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidContinuation,
    ReadData {
        gaps: Pair,
    },
    ReadElectricity,
    SkipFunding,
    StageFunding {
        gaps: Pair,
    },
    LegacyRuleModeDisabled,
    ReadReceipt,
    Replay,
    SemanticConflict,
    ReadPreset,
    InvalidPresetIdentifier,
    ReadField {
        index: u8,
    },
    ReadBounds,
    InvalidEpochOrEnvelopeBounds,
    ReadPrincipal,
    InsertPrincipal,
    InvalidPrincipalRoster,
    UnsupportedWeightTemplate,
    ReadQuote {
        template: &'static str,
    },
    ReadAcceptance,
    AcceptanceIncompleteOrExpired,
    ReadLineage,
    LineageAllocationAlreadyExists,
    ActivationFees {
        deadline: u64,
    },
    ArithmeticOverflow,
    ReadPayer {
        spent: Pair,
    },
    InsufficientPayerHoldBalance,
    Activated {
        balance: Pair,
        locked_operational: Pair,
        operational: Hold,
        closure: Hold,
    },
    ReadDigest,
    ReadNoticeTick,
    CloseFees {
        deadline: u64,
    },
    ReadFees,
    ReadCharter {
        spent: Pair,
    },
    InvalidCharterLifecycleState,
    ReadMember,
    ReadStopped,
    ReadUnit,
    InvalidWorkUnitTransition,
    ReadOperational,
    OperationalHoldExhausted,
    Apply {
        update: Update,
        operational: Hold,
    },
}

fn debit([data, power]: Pair, [d, e]: Pair) -> Option<Pair> {
    Some([data.checked_sub(d)?, power.checked_sub(e)?])
}

fn spend(op: Op, hold: Hold) -> Decision {
    use self::Decision::*;
    let update = match op {
        Op::Activate => return InvalidContinuation,
        Op::Begin => Update::InProgress,
        Op::Record => Update::Completed,
        Op::Stop => Update::StopFutureWork,
        Op::Close => Update::OpenNotice,
    };
    if hold.transitions == 0 {
        return OperationalHoldExhausted;
    }
    let Some(balance) = debit(hold.balance, FEE) else {
        return OperationalHoldExhausted;
    };
    Apply {
        update,
        operational: Hold {
            transitions: hold.transitions - 1,
            balance,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Op::*;
    match input {
        I::Funding { balance: [d, e] } => ReadData {
            gaps: [TOTAL[0].saturating_sub(d), TOTAL[1].saturating_sub(e)],
        },
        I::Stock {
            gaps,
            data,
            electricity,
        } => {
            if gaps[0] > TOTAL[0] || gaps[1] > TOTAL[1] {
                return InvalidContinuation;
            }
            if data < gaps[0] as i64 {
                return if electricity.is_none() {
                    SkipFunding
                } else {
                    InvalidContinuation
                };
            }
            match electricity {
                None => ReadElectricity,
                Some(e) if e < gaps[1] as i64 => SkipFunding,
                Some(_) => StageFunding { gaps },
            }
        }
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { op, .. } => match op {
            Activate => ReadReceipt,
            Begin | Stop => ReadFees,
            Record => ReadDigest,
            Close => ReadNoticeTick,
        },
        I::Receipt { fingerprint, saved } => match saved {
            Some(key) if key == fingerprint => Replay,
            Some(_) => SemanticConflict,
            None => ReadPreset,
        },
        I::Preset { bytes } if bytes != *b"duo-expedition-rd-preset-v1" => InvalidPresetIdentifier,
        I::Preset { .. } => ReadField { index: 0 },
        I::Field { trimmed: 0, .. } => InvalidEpochOrEnvelopeBounds,
        I::Field { index, .. } => match index {
            0..=2 => ReadField { index: index + 1 },
            3 => ReadBounds,
            _ => InvalidContinuation,
        },
        I::Bounds {
            epoch,
            units,
            window,
            body,
        } => {
            if epoch != 1
                || !(1..=8).contains(&units)
                || !(1..=300).contains(&window)
                || body > 16_384
            {
                return InvalidEpochOrEnvelopeBounds;
            }
            ReadPrincipal
        }
        I::Principal { bytes, trimmed } if trimmed > 0 && trimmed == bytes => InsertPrincipal,
        I::Unique { inserted: true } => ReadPrincipal,
        I::Principal { .. } | I::Unique { .. } => InvalidPrincipalRoster,
        I::Weights {
            principals,
            count,
            bps,
        } => {
            let template = match (count, bps) {
                (2, [5000, 5000, 0]) => "duo_equal5000_5000",
                (2, [7000, 3000, 0]) => "duo_lead_support7000_3000",
                (3, [3400, 3300, 3300]) => "trio_balanced3400_3300_3300",
                _ => return UnsupportedWeightTemplate,
            };
            if principals != count {
                return UnsupportedWeightTemplate;
            }
            ReadQuote { template }
        }
        I::Quote { quoted, activated } => {
            let Some(end) = quoted.checked_add(60) else {
                return ArithmeticOverflow;
            };
            if activated < quoted || activated >= end {
                AcceptanceIncompleteOrExpired
            } else {
                ReadAcceptance
            }
        }
        I::Acceptance {
            present: false, ..
        } => AcceptanceIncompleteOrExpired,
        I::Acceptance { last: false, .. } => ReadAcceptance,
        I::Acceptance { .. } => ReadLineage,
        I::Lineage {
            allocated: true, ..
        } => LineageAllocationAlreadyExists,
        I::Lineage {
            activated, window, ..
        } => match activated.checked_add(window) {
            Some(deadline) => ActivationFees { deadline },
            None => ArithmeticOverflow,
        },
        I::Payer { balance } => match balance.and_then(|b| debit(b, TOTAL)) {
            None => InsufficientPayerHoldBalance,
            Some(balance) => Activated {
                balance,
                locked_operational: bucket(25).balance,
                operational: bucket(24),
                closure: bucket(32),
            },
        },
        I::Digest { trimmed: 0 } => InvalidWorkUnitTransition,
        I::Digest { .. } => ReadFees,
        I::Notice { now } => match now.checked_add(120) {
            Some(deadline) => CloseFees { deadline },
            None => ArithmeticOverflow,
        },
        I::Fees { op, spent: [d, e] } => {
            let Some(data) = d.checked_add(FEE[0]) else {
                return ArithmeticOverflow;
            };
            let Some(power) = e.checked_add(FEE[1]) else {
                return ArithmeticOverflow;
            };
            let spent = [data, power];
            match op {
                Activate => ReadPayer { spent },
                _ => ReadCharter { spent },
            }
        }
        I::Charter { op, now, row } => {
            let Some(row) = row.filter(|c| c.open) else {
                return InvalidCharterLifecycleState;
            };
            match op {
                Begin if now < row.activated || now >= row.deadline => InvalidCharterLifecycleState,
                Close if now < row.activated => InvalidCharterLifecycleState,
                Begin | Stop => ReadMember,
                Record | Close => ReadUnit,
                Activate => InvalidContinuation,
            }
        }
        I::Member {
            principal,
            candidate,
        } => match candidate {
            None => InvalidPrincipalRoster,
            Some(key) if key == principal => ReadStopped,
            Some(_) => ReadMember,
        },
        I::Stopped { stopped: true, .. } => InvalidPrincipalRoster,
        I::Stopped { op, .. } => match op {
            Begin => ReadUnit,
            Stop => ReadOperational,
            _ => InvalidContinuation,
        },
        I::Unit {
            op,
            completed,
            slot,
        } => match (op, slot) {
            (Begin, Some(Slot::Unexecuted {})) => ReadOperational,
            (Record, Some(Slot::InProgress { started })) if completed >= started => ReadOperational,
            (Close, Some(Slot::InProgress { .. })) => InvalidWorkUnitTransition,
            (Close, Some(_)) => ReadUnit,
            (Close, None) => ReadOperational,
            _ => InvalidWorkUnitTransition,
        },
        I::Spend { op, operational } => spend(op, operational),
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Op::*;
    use super::Slot::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn wrapper_funds_both_gaps_or_neither() {
        let balance = [58_708, 450];
        let gaps = [2, 6];
        assert_eq!(decide(I::Funding { balance }), ReadData { gaps });
        let stock = |data, electricity| {
            decide(I::Stock {
                gaps,
                data,
                electricity,
            })
        };
        assert_eq!(stock(1, None), SkipFunding);
        assert_eq!(stock(2, None), ReadElectricity);
        assert_eq!(stock(2, Some(5)), SkipFunding);
        assert_eq!(stock(2, Some(6)), StageFunding { gaps });
    }

    #[test]
    fn mode_and_semantic_receipt_precede_terms() {
        let op = Activate;
        let start = |active| decide(I::Start { active, op });
        assert_eq!(start(false), LegacyRuleModeDisabled);
        assert_eq!(start(true), ReadReceipt);
        let fingerprint = 3;
        let hit = |saved| decide(I::Receipt { fingerprint, saved });
        assert_eq!(hit(Some(3)), Replay);
        assert_eq!(hit(Some(4)), SemanticConflict);
        assert_eq!(hit(None), ReadPreset);
        let bytes = *b"duo-expedition-rd-preset-v1";
        assert_eq!(decide(I::Preset { bytes }), ReadField { index: 0 });
    }

    #[test]
    fn envelope_and_roster_errors_precede_weight_count() {
        let bounds = |body| {
            decide(I::Bounds {
                epoch: 1,
                units: 8,
                window: 300,
                body,
            })
        };
        assert_eq!(bounds(16384), ReadPrincipal);
        assert_eq!(bounds(16385), InvalidEpochOrEnvelopeBounds);
        let bytes = 4;
        let name = |trimmed| decide(I::Principal { bytes, trimmed });
        assert_eq!(name(3), InvalidPrincipalRoster);
        assert_eq!(name(4), InsertPrincipal);
        let duplicate = I::Unique { inserted: false };
        assert_eq!(decide(duplicate), InvalidPrincipalRoster);
    }

    #[test]
    fn templates_are_ordered_and_require_exact_lengths() {
        let weights = |principals, count, bps| {
            decide(I::Weights {
                principals,
                count,
                bps,
            })
        };
        let bad = UnsupportedWeightTemplate;
        assert_eq!(weights(2, 2, [3000, 7000, 0]), bad);
        assert_eq!(weights(2, 3, [3400, 3300, 3300]), bad);
        assert_eq!(weights(4, 4, [3400, 3300, 3300]), bad);
        let duo = weights(2, 2, [7000, 3000, 0]);
        let trio = weights(3, 3, [3400, 3300, 3300]);
        assert!(matches!(duo, ReadQuote { .. }));
        assert!(matches!(trio, ReadQuote { .. }));
    }

    #[test]
    fn quote_excludes_end_and_lineage_precedes_deadline_overflow() {
        let quote = |quoted, activated| decide(I::Quote { quoted, activated });
        assert_eq!(quote(10, 9), AcceptanceIncompleteOrExpired);
        assert_eq!(quote(10, 69), ReadAcceptance);
        assert_eq!(quote(10, 70), AcceptanceIncompleteOrExpired);
        assert_eq!(quote(u64::MAX, 0), ArithmeticOverflow);
        let lineage = |allocated| {
            decide(I::Lineage {
                allocated,
                activated: u64::MAX,
                window: 1,
            })
        };
        assert_eq!(lineage(true), LineageAllocationAlreadyExists);
        assert_eq!(lineage(false), ArithmeticOverflow);
    }

    #[test]
    fn checked_fees_before_payer_or_charter() {
        let fees = |op, spent| decide(I::Fees { op, spent });
        assert_eq!(fees(Activate, [u64::MAX, 0]), ArithmeticOverflow);
        assert_eq!(fees(Stop, [0, u64::MAX]), ArithmeticOverflow);
        let spent = [1030, 8];
        assert_eq!(fees(Activate, [0, 0]), ReadPayer { spent });
        assert_eq!(fees(Begin, [0, 0]), ReadCharter { spent });
        let notice = I::Notice { now: u64::MAX };
        assert_eq!(decide(notice), ArithmeticOverflow);
    }

    #[test]
    fn activation_debits_one_operational_fee_and_preserves_closure() {
        for balance in [None, Some([58709, 456]), Some([58710, 455])] {
            let payer = I::Payer { balance };
            assert_eq!(decide(payer), InsufficientPayerHoldBalance);
        }
        let mut input = json!({"kind":"payer","balance":[58710,456]});
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let output = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(
            serde_json::to_value(output).unwrap(),
            json!({
                "kind":"activated","balance":[0,0],"locked_operational":[25750,200],
                "operational":{"transitions":24,"balance":[24720,192]},
                "closure":{"transitions":32,"balance":[32960,256]}
            })
        );
        input["authorized"] = json!(true);
        assert!(serde_json::from_value::<I>(input).is_err());
    }

    #[test]
    fn only_begin_enforces_the_work_deadline() {
        let read = |op, now| {
            let row = Some(Charter {
                open: true,
                activated: 3,
                deadline: 9,
            });
            decide(I::Charter { op, row, now })
        };
        assert_eq!(read(Begin, 3), ReadMember);
        assert_eq!(read(Begin, 9), InvalidCharterLifecycleState);
        assert_eq!(read(Close, 2), InvalidCharterLifecycleState);
        assert_eq!(read(Close, 9), ReadUnit);
        assert_eq!(read(Record, 10), ReadUnit);
        assert_eq!(read(Stop, 10), ReadMember);
    }

    #[test]
    fn active_members_only_and_stop_never_opens_a_unit() {
        let member = |candidate| {
            decide(I::Member {
                principal: 4,
                candidate,
            })
        };
        assert_eq!(member(Some(3)), ReadMember);
        assert_eq!(member(None), InvalidPrincipalRoster);
        assert_eq!(member(Some(4)), ReadStopped);
        let check = |op, stopped| decide(I::Stopped { op, stopped });
        assert_eq!(check(Begin, true), InvalidPrincipalRoster);
        assert_eq!(check(Begin, false), ReadUnit);
        assert_eq!(check(Stop, false), ReadOperational);
    }

    #[test]
    fn result_accepts_equality_and_close_stops_at_first_live_slot() {
        let live = || Some(InProgress { started: 8 });
        let test = |op, completed, slot| {
            decide(I::Unit {
                op,
                completed,
                slot,
            })
        };
        let bad = InvalidWorkUnitTransition;
        assert_eq!(decide(I::Digest { trimmed: 0 }), bad);
        assert_eq!(test(Begin, 0, None), bad);
        assert_eq!(test(Begin, 0, Some(Unexecuted {})), ReadOperational);
        assert_eq!(test(Record, 7, live()), bad);
        assert_eq!(test(Record, 8, live()), ReadOperational);
        assert_eq!(test(Close, 0, Some(Completed {})), ReadUnit);
        assert_eq!(test(Close, 0, live()), bad);
        assert_eq!(test(Close, 0, None), ReadOperational);
    }

    #[test]
    fn close_charges_only_the_remaining_operational_bucket() {
        for (transitions, balance) in [(0, FEE), (1, [1029, 8]), (1, [1030, 7])] {
            let hold = Hold {
                transitions,
                balance,
            };
            assert_eq!(spend(Close, hold), OperationalHoldExhausted);
        }
        assert_eq!(
            spend(Close, bucket(1)),
            Apply {
                update: Update::OpenNotice,
                operational: bucket(0),
            }
        );
    }
}
