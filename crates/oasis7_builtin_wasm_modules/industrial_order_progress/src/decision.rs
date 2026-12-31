//! One bounded order step, after request deduplication and outer identity gates.
//! Pin the command, validated row, original principal, clock and staged view.
//! IDs denote exact bytes within this request. The host owns lookup charges,
//! authentication, atomic credits, receipts and publication. Never turn a
//! control failure into a business refusal or a blocked production tick.
use serde::{Deserialize, Serialize};

const WORK: u32 = 12;
const RECOVERY: &str = "manufacturing_recovery_incomplete";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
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

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Advance,
    Cancel,
    Dispose,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    player: u64,
    source: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Terminate,
    Retry,
    Release,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup {
        found: bool,
    },
    // Only after AgentIndustrialOrderV1::validate succeeds.
    Validated {
        world_matches: bool,
        actor_matches: bool,
        phase: Phase,
        refund_pending: bool,
        command: Command,
    },
    Root {
        command: Command,
        phase: Phase,
        frozen: Principal,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Principal>,
    },
    Reserved {
        confirmed_at: u64,
        now: u64,
    },
    AwaitingDelivery {
        produced_at: u64,
        now: u64,
    },
    Production {
        started_at: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        blocked_at: Option<u64>,
        now: u64,
    },
    // Drive industrial.order_eligibility in Order mode including host owner
    // checks and final VerifyOrderBinding. Retain the original business error.
    StartEligibility {
        eligible: bool,
        now: u64,
    },
    ProgressEligibility {
        eligible: bool,
        completed_work_ticks: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        blocked_at: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        last_progress_tick: Option<u64>,
        now: u64,
    },
    // Each pass starts a fresh short-circuit traversal of blocked_agents.
    BlockedAgent {
        pass: Pass,
        owner: u64,
        id: u64,
    },
    BlockedEnd {},
    RefundOwner {
        pass: Pass,
        phase: Phase,
        frozen: Principal,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Principal>,
        nonempty_key: bool,
    },
    ReleaseGuard {
        phase: Phase,
        refund_pending: bool,
        refunded: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied {
        reason: &'static str,
    },
    ValidateOrder,
    ReadRoot,
    ReadTiming,
    CheckEligibility {
        starting: bool,
    },
    RejectEligibility,
    Start {
        started_at: u64,
        ready_at: u64,
        last_progress_tick: u64,
    },
    // Keep the original blocked_at on recovery. Block stores the exact
    // production_blocked:{error:?} reason; Work clears only that reason.
    Block {
        blocked_at: u64,
    },
    Work {
        phase: Phase,
        completed_work_ticks: u32,
        last_progress_tick: u64,
        ready_at: u64,
        produced_at: Option<u64>,
    },
    // Stage the terminal phase, reason and pending flag before the first scan.
    Terminate {
        phase: Phase,
        reason: &'static str,
        pass: Pass,
    },
    ReadBlockedAgent {
        pass: Pass,
    },
    ReadRefundOwner,
    KeepPending,
    CheckRelease,
    // Credit the original upfront liquid last in both cases.
    Release {
        inputs_and_electricity: bool,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn terminate(phase: Phase, reason: &'static str) -> Decision {
    Decision::Terminate {
        phase,
        reason,
        pass: Pass::Terminate,
    }
}

fn unavailable(pass: Pass) -> Decision {
    match pass {
        Pass::Terminate => Decision::KeepPending,
        Pass::Retry | Pass::Release => deny("refund_original_source_recovery_required"),
    }
}

fn progress(
    eligible: bool,
    completed: u32,
    blocked_at: Option<u64>,
    last: Option<u64>,
    now: u64,
) -> Decision {
    if completed >= WORK {
        return deny(RECOVERY);
    }
    if !eligible {
        return Decision::Block {
            blocked_at: blocked_at.unwrap_or(now),
        };
    }
    if last.is_some_and(|tick| tick >= now) {
        return deny("production_tick_already_counted");
    }
    let completed_work_ticks = completed + 1;
    let done = completed_work_ticks == WORK;
    Decision::Work {
        phase: if done {
            Phase::AwaitingDelivery
        } else {
            Phase::Producing
        },
        completed_work_ticks,
        last_progress_tick: now,
        ready_at: now.saturating_add(u64::from(WORK - completed_work_ticks)),
        produced_at: done.then_some(now),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Command as C, Decision::*, Input as I, Phase as P};
    match input {
        I::Lookup { found: false } => deny("order_not_found"),
        I::Lookup { found: true } => ValidateOrder,
        I::Validated { world_matches: false, .. } => deny("manufacturing_world_binding_mismatch"),
        I::Validated { actor_matches: false, .. } => deny("order_owner_required"),
        I::Validated {
            phase,
            refund_pending,
            command,
            ..
        } => {
            if matches!(phase, P::Delivered | P::Cancelled | P::Disposed) {
                if refund_pending && matches!(command, C::Advance) {
                    ReadBlockedAgent { pass: Pass::Retry }
                } else {
                    deny("order_already_terminal")
                }
            } else if matches!(command, C::Advance) {
                ReadTiming
            } else {
                ReadRoot
            }
        }
        I::Root { command, phase, frozen, current } => {
            if current.as_ref() != Some(&frozen) {
                return deny("manufacturing_root_owner_changed");
            }
            match (command, phase) {
                (C::Cancel, P::Reserved) => terminate(P::Cancelled, "owner_cancelled"),
                (C::Dispose, P::Reserved) => deny("cancel_reserved_order"),
                (C::Cancel, _) => deny("production_already_started"),
                (C::Dispose, P::Producing | P::ProductionBlocked | P::AwaitingDelivery) => {
                    terminate(P::Disposed, "owner_disposed")
                }
                _ => deny(RECOVERY),
            }
        }
        I::Reserved { confirmed_at, now } => {
            if now >= confirmed_at.saturating_add(10) {
                terminate(P::Cancelled, "start_expired")
            } else {
                CheckEligibility { starting: true }
            }
        }
        I::AwaitingDelivery { produced_at, now } => {
            if now < produced_at.saturating_add(24) {
                deny("delivery_pending")
            } else {
                terminate(P::Disposed, "delivery_expired")
            }
        }
        I::Production { started_at, blocked_at, now } => {
            let deadline = started_at
                .saturating_add(36)
                .min(blocked_at.map_or(u64::MAX, |at| at.saturating_add(24)));
            if now >= deadline {
                terminate(P::Disposed, "production_expired")
            } else {
                CheckEligibility { starting: false }
            }
        }
        I::StartEligibility { eligible: false, .. } => RejectEligibility,
        I::StartEligibility { now, .. } => Start {
            started_at: now,
            ready_at: now.saturating_add(u64::from(WORK)),
            last_progress_tick: now,
        },
        I::ProgressEligibility {
            eligible,
            completed_work_ticks,
            blocked_at,
            last_progress_tick,
            now,
        } => progress(
            eligible,
            completed_work_ticks,
            blocked_at,
            last_progress_tick,
            now,
        ),
        I::BlockedAgent { pass, owner, id } if owner == id => unavailable(pass),
        I::BlockedAgent { pass, .. } => ReadBlockedAgent { pass },
        I::BlockedEnd {} => ReadRefundOwner,
        I::RefundOwner {
            pass,
            phase,
            frozen,
            current,
            nonempty_key,
        } => {
            if current.as_ref() != Some(&frozen) || !nonempty_key {
                return unavailable(pass);
            }
            match pass {
                Pass::Terminate | Pass::Retry => CheckRelease,
                Pass::Release if matches!(phase, P::Cancelled | P::Disposed) => Release {
                    inputs_and_electricity: phase == P::Cancelled,
                },
                Pass::Release => deny("manufacturing_refund_already_released_or_invalid"),
            }
        }
        I::ReleaseGuard { phase, refund_pending, refunded } => {
            if refund_pending && matches!(phase, P::Cancelled | P::Disposed) && !refunded {
                ReadBlockedAgent {
                    pass: Pass::Release,
                }
            } else {
                deny("manufacturing_refund_already_released_or_invalid")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Pass, Phase as P, decide, deny, progress, terminate};

    #[test]
    fn root_change_precedes_invalid_disposal_phase() {
        let step = I::Root {
            command: super::Command::Dispose,
            phase: P::Reserved,
            frozen: super::Principal { player: 1, source: 2 },
            current: Some(super::Principal { player: 1, source: 3 }),
        };
        assert_eq!(decide(step), deny("manufacturing_root_owner_changed"));
    }

    #[test]
    fn exact_start_and_delivery_deadlines() {
        let start = I::Reserved { confirmed_at: 10, now: 20 };
        assert_eq!(decide(start), terminate(P::Cancelled, "start_expired"));
        let wait = I::AwaitingDelivery { produced_at: 9, now: 33 };
        assert_eq!(decide(wait), terminate(P::Disposed, "delivery_expired"));
    }

    #[test]
    fn earlier_deadline_survives_repair() {
        let run = |blocked_at, now| decide(I::Production { started_at: 11, blocked_at, now });
        let expired = terminate(P::Disposed, "production_expired");
        assert_eq!(run(Some(13), 36), CheckEligibility { starting: false });
        assert_eq!(run(Some(13), 37), expired);
        assert_eq!(run(Some(40), 47), expired);
    }

    #[test]
    fn blocked_before_duplicate_preserves_first_tick() {
        let run = |ok| progress(ok, 1, Some(13), Some(19), 19);
        assert_eq!(run(false), Block { blocked_at: 13 });
        assert_eq!(run(true), deny("production_tick_already_counted"));
    }

    #[test]
    fn one_step_after_gap_and_final_tick() {
        let run = |done| progress(true, done, None, Some(8), 30);
        assert!(matches!(run(1), Work { ready_at: 40, .. }));
        assert!(matches!(run(11), Work { produced_at: Some(30), .. }));
    }

    #[test]
    fn blocked_source_freezes_only_on_termination() {
        let run = |pass| decide(I::BlockedAgent { pass, owner: 1, id: 1 });
        let denied = deny("refund_original_source_recovery_required");
        assert_eq!(run(Pass::Terminate), KeepPending);
        assert_eq!(run(Pass::Retry), denied);
        assert_eq!(run(Pass::Release), denied);
    }

    #[test]
    fn release_requires_another_source_scan() {
        let run = |refunded| decide(I::ReleaseGuard {
            phase: P::Disposed,
            refund_pending: true,
            refunded,
        });
        assert_eq!(run(false), ReadBlockedAgent { pass: Pass::Release });
        assert!(matches!(run(true), Denied { .. }));
    }
}
