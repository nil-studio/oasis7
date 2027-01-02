//! Private ledger continuations. Bind one paid snapshot, operation, exact raw
//! keys, inputs and every preceding decision. Abort on failed reads or invalid
//! continuations. The host owns identity, signatures, fingerprints, escrow,
//! conservation and atomic publication. No decision here enables the mode.
//!
//! Handles are injective over original bytes, not truncated hashes. Use Start
//! first. A dispute receipt uses the full input fingerprint at the case key.
//! On a miss pass trimmed byte lengths. Keep its quote through Notice and
//! Lock. Debit the escalation payer only, save both case and receipt, then
//! enter DisputeEscalated. Do not charge either charter bucket.
//!
//! Use the admitted charter from industrial.duo_research. Pad the original
//! roster and signed set with null. Include stopped members. ReplayInitial
//! reads the optional immutable initial allocation, never current rights.
//! Sign inserts the nonfinal signer only on Signed. After ReadLineage bind
//! the original template and eight ordered work slots (null for padding,
//! unexecuted or in progress, otherwise the stored source_verified bit).
//!
//! ReadPayer is provisional. Only Closed releases both holds, credits the
//! charter payer and archives the split at the supplied tick (missing catalog
//! becomes empty). Record the final signer for co-sign, or save the neutral
//! receipt for expiry. Blocked outcomes close without allocation. Otherwise
//! reserve the lineage and persist both allocation copies with the original
//! charter, lineage, preset, terms, catalog and N. Share index is slot index,
//! with that roster member as both initial principal and current holder.
use serde::{Deserialize, Serialize};

type Pair = [u64; 2];
const FEE: Pair = [1030, 8];
const ZERO: Hold = Hold {
    transitions: 0,
    balance: [0, 0],
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    transitions: u64,
    balance: Pair,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    WorkOpen,
    NoticeWindowOpen,
    ClosedHandoffReady,
    ClosedHandoffBlocked,
    DisputeEscalated,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Template {
    DuoEqual5000_5000,
    DuoLeadSupport7000_3000,
    TrioBalanced3400_3300_3300,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Charter {
    phase: Phase,
    #[serde(deserialize_with = "Option::deserialize")]
    notice: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    deadline: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    catalog: Option<u64>,
    roster: [Option<u64>; 3],
    signed: [Option<u64>; 3],
    #[serde(deserialize_with = "Option::deserialize")]
    finalizer: Option<u64>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Cosign { actor: u64, expected: u64 },
    Expire {},
    Dispute { actor: u64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        active: bool,
        request: Request,
    },
    Tail {
        saved: bool,
    },
    Receipt {
        fingerprint: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
    },
    Quote {
        case_trimmed: u64,
        reason_trimmed: u64,
        transitions: u64,
    },
    Notice {
        request: Request,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Charter>,
    },
    Lock {
        hold: Hold,
        #[serde(deserialize_with = "Option::deserialize")]
        payer: Option<Pair>,
    },
    Sign {
        operational: Hold,
        spent: Pair,
    },
    Close {
        expired: bool,
        allocated: bool,
        completed: [Option<bool>; 8],
        template: Template,
        now: u64,
        operational: Hold,
        closure: Hold,
    },
    Settle {
        refund: Pair,
        operational_steps: u64,
        closure_steps: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        payer: Option<Pair>,
        spent: Pair,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Block {
    LineageAllocationAlreadyExists,
    UnverifiedOrEmptyContributionBaseline,
    OperationalHoldExhaustedForHandoff,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Allocation {
    shares_bps: &'static [u32],
    rights_revision: u64,
    handoff_ready_at_tick: u64,
    handoff_ready: bool,
    jury_panel_locked: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidContinuation,
    LegacyRuleModeDisabled,
    ReadTailReceipt,
    ReadCaseReceipt,
    Replay,
    SemanticConflict,
    ReadTerms,
    ReadDisputeCharter {
        hold: Hold,
    },
    ReadCharter,
    InvalidCharterLifecycleState,
    NoticeWindowClosedOrNotStarted,
    CatalogDigestMismatch,
    InvalidPrincipalRoster,
    ReadEscalationPayer,
    DisputeEscalationHoldInsufficient,
    DisputeEscalated {
        payer: Pair,
        locked: Pair,
        jury_panel_draw_pending: bool,
    },
    ReplayInitial,
    NoChange,
    ReadOperational,
    OperationalHoldExhausted,
    Signed {
        operational: Hold,
        spent: Pair,
    },
    ReadLineage {
        expired: bool,
    },
    LineageAllocationAlreadyExists,
    UnverifiedContributionSource,
    ClosureHoldExhausted,
    ArithmeticOverflow,
    ReadPayer {
        epoch: u32,
        operational_steps: u64,
        closure_steps: u64,
        operational_refund: Pair,
        closure_refund: Pair,
        refund: Pair,
        blocked: Option<Block>,
        allocation: Option<Allocation>,
    },
    InsufficientPayerHoldBalance,
    Closed {
        payer: Pair,
        spent: Pair,
        operational: Hold,
        closure: Hold,
    },
}

fn fee(steps: u64) -> Option<Pair> {
    Some([steps.checked_mul(FEE[0])?, steps.checked_mul(FEE[1])?])
}

fn add([a, b]: Pair, [c, d]: Pair) -> Option<Pair> {
    Some([a.checked_add(c)?, b.checked_add(d)?])
}

fn debit([a, b]: Pair, [c, d]: Pair) -> Option<Pair> {
    Some([a.checked_sub(c)?, b.checked_sub(d)?])
}

fn notice(request: Request, now: u64, row: Charter) -> Decision {
    use self::Decision::*;
    let open = matches!(row.phase, Phase::NoticeWindowOpen);
    let (Some(n), Some(c)) = (row.notice, row.deadline) else {
        return InvalidCharterLifecycleState;
    };
    let (actor, expected) = match request {
        Request::Expire {} if now < c => return NoticeWindowClosedOrNotStarted,
        Request::Expire {} if open => return ReadLineage { expired: true },
        Request::Expire {} => return InvalidCharterLifecycleState,
        Request::Dispute { .. } if !open => return InvalidCharterLifecycleState,
        Request::Dispute { actor } => (actor, None),
        Request::Cosign { .. } if row.catalog.is_none() => return InvalidCharterLifecycleState,
        Request::Cosign { actor, expected } => (actor, Some(expected)),
    };
    if now < n || now >= c {
        return NoticeWindowClosedOrNotStarted;
    }
    if expected.is_some() && expected != row.catalog {
        return CatalogDigestMismatch;
    }
    if !row.roster.contains(&Some(actor)) {
        return InvalidPrincipalRoster;
    }
    if expected.is_none() {
        return ReadEscalationPayer;
    }
    let signed = row.signed.contains(&Some(actor));
    if matches!(row.phase, Phase::ClosedHandoffReady) && signed {
        return if row.finalizer == Some(actor) {
            ReplayInitial
        } else {
            NoChange
        };
    }
    if !open {
        return InvalidCharterLifecycleState;
    }
    if signed {
        return NoChange;
    }
    if row.signed.iter().flatten().count() + 1 == row.roster.iter().flatten().count() {
        ReadLineage { expired: false }
    } else {
        ReadOperational
    }
}

fn close(
    expired: bool,
    allocated: bool,
    completed: [Option<bool>; 8],
    template: Template,
    now: u64,
    operational: Hold,
    closure: Hold,
) -> Decision {
    use self::Decision::*;
    if allocated && !expired {
        return LineageAllocationAlreadyExists;
    }
    let count = completed.iter().flatten().count() as u64;
    let verified = count > 0 && !completed.contains(&Some(false));
    if !expired && !verified {
        return UnverifiedContributionSource;
    }
    let (operational_steps, blocked) = if !expired {
        (2, None)
    } else if allocated {
        (0, Some(Block::LineageAllocationAlreadyExists))
    } else if !verified {
        (0, Some(Block::UnverifiedOrEmptyContributionBaseline))
    } else if operational.transitions == 0 {
        (0, Some(Block::OperationalHoldExhaustedForHandoff))
    } else {
        (1, None)
    };
    if operational.transitions < operational_steps {
        return OperationalHoldExhausted;
    }
    let shares: &'static [u32] = match template {
        Template::DuoEqual5000_5000 => &[5000, 5000],
        Template::DuoLeadSupport7000_3000 => &[7000, 3000],
        Template::TrioBalanced3400_3300_3300 => &[3400, 3300, 3300],
    };
    let closure_steps = (2 * count + 3 * shares.len() as u64 + 5).min(32);
    if closure.transitions < closure_steps {
        return ClosureHoldExhausted;
    }
    // A corrupt hold would underflow native subtraction. Fail closed.
    let refund = |hold: Hold, n| fee(n).and_then(|cost| debit(hold.balance, cost));
    let Some(operational_refund) = refund(operational, operational_steps) else {
        return InvalidContinuation;
    };
    let Some(closure_refund) = refund(closure, closure_steps) else {
        return InvalidContinuation;
    };
    let Some(refund) = add(operational_refund, closure_refund) else {
        return ArithmeticOverflow;
    };
    ReadPayer {
        epoch: 1,
        operational_steps,
        closure_steps,
        operational_refund,
        closure_refund,
        refund,
        allocation: blocked.is_none().then_some(Allocation {
            shares_bps: shares,
            rights_revision: 1,
            handoff_ready_at_tick: now,
            handoff_ready: true,
            jury_panel_locked: false,
        }),
        blocked,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { request, .. } => match request {
            Request::Cosign { .. } => ReadCharter,
            Request::Expire {} => ReadTailReceipt,
            Request::Dispute { .. } => ReadCaseReceipt,
        },
        I::Tail { saved: true } => Replay,
        I::Tail { saved: false } => ReadCharter,
        I::Receipt { fingerprint, saved } => match saved {
            Some(key) if key == fingerprint => Replay,
            Some(_) => SemanticConflict,
            None => ReadTerms,
        },
        I::Quote {
            case_trimmed,
            reason_trimmed,
            transitions,
        } => {
            if case_trimmed == 0 || reason_trimmed == 0 {
                return InvalidCharterLifecycleState;
            }
            if transitions < 64 {
                return DisputeEscalationHoldInsufficient;
            }
            let Some(balance) = fee(transitions) else {
                return ArithmeticOverflow;
            };
            ReadDisputeCharter {
                hold: Hold {
                    transitions,
                    balance,
                },
            }
        }
        I::Notice { request, now, row } => match row {
            Some(row) => notice(request, now, row),
            None => InvalidCharterLifecycleState,
        },
        I::Lock { hold, payer } => {
            if hold.transitions < 64 || fee(hold.transitions) != Some(hold.balance) {
                return InvalidContinuation;
            }
            let Some(payer) = payer.and_then(|p| debit(p, hold.balance)) else {
                return DisputeEscalationHoldInsufficient;
            };
            DisputeEscalated {
                payer,
                locked: hold.balance,
                jury_panel_draw_pending: true,
            }
        }
        I::Sign { operational, spent } => {
            if operational.transitions == 0 {
                return OperationalHoldExhausted;
            }
            let Some(spent) = add(spent, FEE) else {
                return ArithmeticOverflow;
            };
            let Some(balance) = debit(operational.balance, FEE) else {
                return OperationalHoldExhausted;
            };
            Signed {
                operational: Hold {
                    transitions: operational.transitions - 1,
                    balance,
                },
                spent,
            }
        }
        I::Close {
            expired,
            allocated,
            completed,
            template,
            now,
            operational,
            closure,
        } => close(
            expired,
            allocated,
            completed,
            template,
            now,
            operational,
            closure,
        ),
        I::Settle {
            refund,
            operational_steps,
            closure_steps,
            payer,
            spent,
        } => {
            if operational_steps > 2 || !(11..=32).contains(&closure_steps) {
                return InvalidContinuation;
            }
            let Some(payer) = payer else {
                return InsufficientPayerHoldBalance;
            };
            let Some(payer) = add(payer, refund) else {
                return ArithmeticOverflow;
            };
            let cost = fee(operational_steps + closure_steps);
            let Some(spent) = cost.and_then(|f| add(spent, f)) else {
                return ArithmeticOverflow;
            };
            Closed {
                payer,
                spent,
                operational: ZERO,
                closure: ZERO,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Request::*;
    use super::Template::*;
    use super::*;

    fn hold(transitions: u64) -> Hold {
        Hold {
            transitions,
            balance: fee(transitions).unwrap(),
        }
    }

    fn row() -> Charter {
        Charter {
            phase: Phase::NoticeWindowOpen,
            notice: Some(10),
            deadline: Some(20),
            catalog: Some(7),
            roster: [Some(6), Some(4), None],
            signed: [None; 3],
            finalizer: None,
        }
    }

    fn sign(actor: u64) -> Request {
        Cosign { actor, expected: 7 }
    }

    #[test]
    fn active_mode_and_saved_receipts_precede_charter() {
        let request = Expire {};
        let start = |active| decide(I::Start { active, request });
        assert_eq!(start(false), LegacyRuleModeDisabled);
        assert_eq!(start(true), ReadTailReceipt);
        assert_eq!(decide(I::Tail { saved: true }), Replay);
        let fingerprint = 2;
        let hit = |saved| decide(I::Receipt { fingerprint, saved });
        assert_eq!(hit(Some(2)), Replay);
        assert_eq!(hit(Some(3)), SemanticConflict);
        assert_eq!(hit(None), ReadTerms);
    }

    #[test]
    fn notice_edges_and_digest_precede_roster() {
        let bad = NoticeWindowClosedOrNotStarted;
        let mut r = row();
        assert_eq!(notice(sign(0), 9, r), bad);
        assert_eq!(notice(sign(6), 10, r), ReadOperational);
        assert_eq!(notice(sign(6), 20, r), bad);
        assert_eq!(notice(sign(0), 19, r), InvalidPrincipalRoster);
        r.catalog = Some(8);
        assert_eq!(notice(sign(0), 19, r), CatalogDigestMismatch);
        r.catalog = None;
        assert_eq!(notice(sign(6), 9, r), InvalidCharterLifecycleState);
        assert_eq!(notice(Expire {}, 20, r), ReadLineage { expired: true });
    }

    #[test]
    fn only_final_signer_replays_initial_allocation_in_window() {
        let mut r = row();
        r.signed[0] = Some(4);
        assert_eq!(notice(sign(4), 10, r), NoChange);
        assert_eq!(notice(sign(6), 10, r), ReadLineage { expired: false });
        r.phase = Phase::ClosedHandoffReady;
        r.signed[1] = Some(6);
        r.finalizer = Some(6);
        assert_eq!(notice(sign(4), 12, r), NoChange);
        assert_eq!(notice(sign(6), 12, r), ReplayInitial);
        assert_eq!(notice(sign(6), 20, r), NoticeWindowClosedOrNotStarted);
    }

    #[test]
    fn dispute_checks_phase_before_deadline_unlike_expiry() {
        let mut r = row();
        let request = Dispute { actor: 6 };
        assert_eq!(notice(request, 19, r), ReadEscalationPayer);
        r.phase = Phase::DisputeEscalated;
        assert_eq!(notice(request, 20, r), InvalidCharterLifecycleState);
        assert_eq!(notice(Expire {}, 19, r), NoticeWindowClosedOrNotStarted);
        assert_eq!(notice(Expire {}, 20, r), InvalidCharterLifecycleState);
    }

    #[test]
    fn dispute_has_a_separate_checked_minimum_and_payer() {
        let quote = |case_trimmed, transitions| {
            decide(I::Quote {
                case_trimmed,
                reason_trimmed: 1,
                transitions,
            })
        };
        let short = DisputeEscalationHoldInsufficient;
        assert_eq!(quote(0, 63), InvalidCharterLifecycleState);
        assert_eq!(quote(1, 63), short);
        assert_eq!(quote(1, u64::MAX), ArithmeticOverflow);
        let hold = hold(64);
        assert_eq!(quote(1, 64), ReadDisputeCharter { hold });
        let lock = |payer| decide(I::Lock { hold, payer });
        assert_eq!(lock(None), short);
        assert_eq!(lock(Some([65920, 511])), short);
        assert_eq!(
            lock(Some([65921, 512])),
            DisputeEscalated {
                payer: [1, 0],
                locked: [65920, 512],
                jury_panel_draw_pending: true,
            }
        );
    }

    #[test]
    fn partial_sign_checks_steps_then_fees_then_balance() {
        let check = |operational, spent| decide(I::Sign { operational, spent });
        let max = [u64::MAX, 0];
        let mut short = hold(1);
        short.balance[1] -= 1;
        assert_eq!(check(ZERO, max), OperationalHoldExhausted);
        assert_eq!(check(short, max), ArithmeticOverflow);
        assert_eq!(check(short, [0, 0]), OperationalHoldExhausted);
        assert_eq!(
            check(hold(1), [2, 3]),
            Signed {
                operational: ZERO,
                spent: [1032, 11],
            }
        );
    }

    #[test]
    fn final_sign_does_not_fall_back_to_blocked_closure() {
        let check = |taken, units, n, m| {
            let t = DuoEqual5000_5000;
            close(false, taken, units, t, 19, hold(n), hold(m))
        };
        let empty = [None; 8];
        let full = [Some(true); 8];
        assert_eq!(check(true, empty, 0, 0), LineageAllocationAlreadyExists);
        assert_eq!(check(false, empty, 0, 0), UnverifiedContributionSource);
        assert_eq!(check(false, full, 1, 0), OperationalHoldExhausted);
        assert_eq!(check(false, full, 2, 26), ClosureHoldExhausted);
    }

    #[test]
    fn expired_tail_prioritizes_reason_and_counts_unverified_work() {
        let inspect = |allocated, completed| {
            let t = DuoEqual5000_5000;
            let result = close(true, allocated, completed, t, 20, ZERO, hold(32));
            let ReadPayer {
                operational_steps,
                closure_steps,
                blocked,
                allocation,
                ..
            } = result
            else {
                panic!("blocked neutral tail must refund");
            };
            assert!(allocation.is_none());
            assert_eq!(operational_steps, 0);
            (blocked.unwrap(), closure_steps)
        };
        let conflict = Block::LineageAllocationAlreadyExists;
        let invalid = Block::UnverifiedOrEmptyContributionBaseline;
        let drained = Block::OperationalHoldExhaustedForHandoff;
        assert_eq!(inspect(true, [None; 8]), (conflict, 11));
        assert_eq!(inspect(false, [Some(false); 8]), (invalid, 27));
        assert_eq!(inspect(false, [Some(true); 8]), (drained, 27));
    }

    #[test]
    fn expired_trio_handoff_uses_one_operational_step() {
        let template = TrioBalanced3400_3300_3300;
        let units = [Some(true); 8];
        let plan = close(true, false, units, template, 20, hold(1), hold(30));
        let ReadPayer {
            allocation: Some(a),
            refund,
            ..
        } = plan
        else {
            panic!("expected verified handoff");
        };
        assert_eq!(refund, [0, 0]);
        assert_eq!(a.shares_bps, &[3400, 3300, 3300]);
    }

    #[test]
    fn unanimous_close_refunds_both_buckets_and_preserves_slot_order() {
        let mut completed = [None; 8];
        completed[0] = Some(true);
        completed[3] = Some(true);
        let t = DuoLeadSupport7000_3000;
        let plan = close(false, false, completed, t, 19, hold(18), hold(32));
        assert_eq!(
            plan,
            ReadPayer {
                epoch: 1,
                operational_steps: 2,
                closure_steps: 15,
                operational_refund: [16480, 128],
                closure_refund: [17510, 136],
                refund: [33990, 264],
                blocked: None,
                allocation: Some(Allocation {
                    shares_bps: &[7000, 3000],
                    rights_revision: 1,
                    handoff_ready_at_tick: 19,
                    handoff_ready: true,
                    jury_panel_locked: false,
                }),
            }
        );
    }

    #[test]
    fn credit_precedes_fee_overflow_and_clearing() {
        let pay = |payer, spent| {
            decide(I::Settle {
                refund: [33990, 264],
                operational_steps: 2,
                closure_steps: 15,
                payer,
                spent,
            })
        };
        let max = [0, u64::MAX];
        let zero = [0, 0];
        assert_eq!(pay(None, max), InsufficientPayerHoldBalance);
        assert_eq!(pay(Some(max), zero), ArithmeticOverflow);
        assert_eq!(pay(Some(zero), max), ArithmeticOverflow);
        assert_eq!(
            pay(Some(zero), [7210, 56]),
            Closed {
                payer: [33990, 264],
                spent: [24720, 192],
                operational: ZERO,
                closure: ZERO,
            }
        );
    }
}
