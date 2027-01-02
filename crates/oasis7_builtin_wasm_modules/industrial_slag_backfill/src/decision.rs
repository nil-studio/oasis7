//! Hot BodyAction, direct WorldState and read-only quote. Bind each step to one paid
//! view, request, target, raw keys, row and prior output. Host owns authorization,
//! digests, diagnostics, conservation and publication. Keep Paged refusals. Abort
//! on failed reads or calls. Null receipt is absence, not a receipt with no job.
//!
//! Runtime captures decode before checking operator, then handles decode error and
//! reads registry before Outer. Keep its replay flag. Preview and direct execution
//! start at Request. Visit ordered UTF-8 chunks until nonblank or exhausted.
//! Digest the full target and read the registry with the original untrimmed
//! request ID only after DigestThenRegistry. Direct execution uses the
//! supplied optional job. Intern exact strings, typed ledgers and digests injectively.
//! Replay returns stored receipt, no transfers. BuildFactory still adjusts its spec.
//!
//! Quote paths derive site and sink, sum BuildFactory cost or take RoutePrep base,
//! then read BOTH balances (slag, frame) before Quote. Sum from zero in native order,
//! aborting on overflow in checked builds as for i64 sum. Only literal frame
//! probes may substitute "" for strings over 16 bytes. QuoteAgent compares
//! consume ledger to agent(operator). Read ALL three scopes in order even on
//! error. Locations are slag, consume, site. Null means a native scope error.
//! Use the first failing scope's original diagnostic. A blocked quote retains
//! both balances. Do not turn an execution error into a blocked quote.
//!
//! After Quoted only execution resolves site again before Execute. ScanSpec repeats
//! Sum then Recheck. Adjust each raw stack in order, dropping null amounts. Finish
//! uses pinned mode and final remainder. Prepare slag first. RoutePrep tests frames
//! on that preview before installing either. Preview fresh construction after slag.
//! Build denial publishes only acceptance and rejection. Otherwise publish acceptance,
//! fresh transfers and any fresh build, registry even on replay, then drain slag and
//! consume ledgers in order, including retries, before finalization.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    BuildFactory,
    RoutePrep,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    Replay {},
    Fresh { slag: i64 },
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    operator: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    job: Option<u64>,
    site: u64,
    slag_ledger: u64,
    consume_ledger: u64,
    offset: i64,
    target_digest: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prior {
    #[serde(deserialize_with = "Option::deserialize")]
    job: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    material: String,
    amount: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    base: i64,
    offset: i64,
    slag: i64,
    net: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Outer {
        target: Target,
        action: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<Prior>,
    },
    Request {
        chunk: String,
        last: bool,
    },
    Receipt {
        target: Target,
        expected: Identity,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Identity>,
    },
    Operator {
        present: bool,
    },
    Sum {
        base: i64,
        row: Stack,
    },
    Quote {
        base: i64,
        requested: i64,
    },
    QuoteAgent {
        cost: Cost,
        present: bool,
        target: Target,
        consume: u64,
        agent_ledger: u64,
    },
    Scopes {
        cost: Cost,
        locations: [Option<u64>; 3],
        available: [i64; 2],
    },
    Execute {
        target: Target,
        cost: Cost,
    },
    Recheck {
        base: i64,
        offset: i64,
    },
    Adjust {
        remaining: i64,
        row: Stack,
    },
    Finish {
        mode: Mode,
        remaining: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Block {
    OffsetNotPositive,
    BaseTooSmall,
    AboveCap,
    OperatorMissing,
    WrongConsumeLedger,
    SlagScope,
    ConsumeScope,
    SiteScope,
    SlagLocation,
    ConsumeLocation,
    InsufficientSlag,
    InsufficientFrames,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Preview {
        replay: bool,
        job: Option<u64>,
    },
    MoreRequest,
    EmptyRequest,
    DigestThenRegistry,
    Conflict,
    ReadOperator,
    AgentNotFound,
    ReadQuote,
    NextSum {
        base: i64,
        overflow: bool,
    },
    Blocked {
        cost: Cost,
        reason: Block,
    },
    ReadQuoteAgent {
        cost: Cost,
    },
    ReadScopes,
    Quoted {
        cost: Cost,
    },
    ScanSpec {
        mode: Mode,
        offset: i64,
    },
    InvalidSpec {
        reason: Block,
    },
    StartAdjustment {
        remaining: i64,
    },
    Adjusted {
        remaining: i64,
        amount: Option<i64>,
    },
    AdjustmentFailed,
    Replay,
    PrepareTransfers {
        slag: i64,
        frames: Option<i64>,
    },
}

fn bounded(base: i64, offset: i64) -> Result<Cost, Block> {
    if offset <= 0 {
        return Err(Block::OffsetNotPositive);
    }
    if base <= 1 {
        return Err(Block::BaseTooSmall);
    }
    if offset > 2_i64.min(base - 1) {
        return Err(Block::AboveCap);
    }
    Ok(Cost {
        base,
        offset,
        slag: offset * 4,
        net: base.saturating_sub(offset),
    })
}

pub fn decide(input: Input) -> Decision {
    use self::Block::*;
    use self::Decision::*;
    use self::Input as I;
    use self::Target::*;
    match input {
        I::Outer {
            target,
            action,
            prior,
        } => Preview {
            replay: prior.is_some(),
            job: match prior {
                Some(old) => old.job,
                None => (target == BuildFactory).then_some(action),
            },
        },
        I::Request { chunk, last } => {
            if !chunk.trim().is_empty() {
                DigestThenRegistry
            } else if last {
                EmptyRequest
            } else {
                MoreRequest
            }
        }
        I::Receipt {
            target,
            expected,
            row,
        } => match row {
            None => ReadOperator,
            Some(old) if old != expected => Conflict,
            Some(old) if target == BuildFactory => ScanSpec {
                mode: Mode::Replay {},
                offset: old.offset,
            },
            Some(_) => Replay,
        },
        I::Operator { present: false } => AgentNotFound,
        I::Operator { present: true } => ReadQuote,
        I::Sum { base, row } => {
            let (base, overflow) = if row.material == "structural_frame" {
                base.overflowing_add(row.amount)
            } else {
                (base, false)
            };
            NextSum { base, overflow }
        }
        I::Quote { base, requested } => match bounded(base, requested) {
            Ok(cost) => ReadQuoteAgent { cost },
            Err(reason) => Blocked {
                cost: Cost {
                    base,
                    offset: 0,
                    slag: 0,
                    net: base,
                },
                reason,
            },
        },
        I::QuoteAgent {
            cost,
            present,
            target,
            consume,
            agent_ledger,
        } => {
            let reason = if !present {
                OperatorMissing
            } else if target == BuildFactory && consume != agent_ledger {
                WrongConsumeLedger
            } else {
                return ReadScopes;
            };
            Blocked { cost, reason }
        }
        I::Scopes {
            cost,
            locations,
            available: [slag, frames],
        } => {
            let reason = match locations {
                [None, _, _] => SlagScope,
                [_, None, _] => ConsumeScope,
                [_, _, None] => SiteScope,
                [a, _, site] if a != site => SlagLocation,
                [_, b, site] if b != site => ConsumeLocation,
                _ if slag < cost.slag => InsufficientSlag,
                _ if frames < cost.net => InsufficientFrames,
                _ => return Quoted { cost },
            };
            Blocked { cost, reason }
        }
        I::Execute { target, cost } => match target {
            BuildFactory => ScanSpec {
                mode: Mode::Fresh { slag: cost.slag },
                offset: cost.offset,
            },
            RoutePrep => PrepareTransfers {
                slag: cost.slag,
                frames: Some(cost.net),
            },
        },
        I::Recheck { base, offset } => match bounded(base, offset) {
            Ok(_) => StartAdjustment { remaining: offset },
            Err(reason) => InvalidSpec { reason },
        },
        I::Adjust { mut remaining, row } => {
            let mut amount = Some(row.amount);
            if row.material == "structural_frame" && remaining > 0 {
                let reduce = remaining.min(row.amount.saturating_sub(1).max(0));
                let next = row.amount - reduce;
                remaining -= reduce;
                amount = (next > 0).then_some(next);
            }
            Adjusted { remaining, amount }
        }
        I::Finish { mode, remaining } => {
            if remaining != 0 {
                return AdjustmentFailed;
            }
            match mode {
                Mode::Replay {} => Replay,
                Mode::Fresh { slag } => PrepareTransfers { slag, frames: None },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Block::*;
    use super::Decision::*;
    use super::Target::*;
    use super::{Cost, Decision, Input as I, Mode, Prior, Stack, decide};
    use serde_json::{Value, json};

    const COST: Cost = Cost {
        base: 5,
        offset: 2,
        slag: 8,
        net: 3,
    };

    fn wire(input: Value) -> Decision {
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(result, decide(serde_json::from_value(input).unwrap()));
        result
    }

    #[test]
    fn request_uses_the_first_nonblank_chunk() {
        let part = |chunk: &str, last| wire(json!({"kind":"request","chunk":chunk,"last":last}));
        assert_eq!(part("\u{3000}\t", false), MoreRequest);
        assert_eq!(part("  id", false), DigestThenRegistry);
        assert_eq!(part("", true), EmptyRequest);
    }

    #[test]
    fn stored_null_job_overrides_action_before_preview() {
        let preview = |prior| {
            decide(I::Outer {
                target: BuildFactory,
                action: 7,
                prior,
            })
        };
        let job = Some(7);
        assert_eq!(preview(None), Preview { replay: false, job });
        let job = None;
        assert_eq!(preview(Some(Prior { job })), Preview { replay: true, job });
        let blank = json!({"kind":"request","chunk":" \t","last":true});
        assert_eq!(wire(blank), EmptyRequest);
    }

    #[test]
    fn replay_uses_all_fields_and_only_builds_rescan() {
        let id = json!({
            "operator":1,"job":null,"site":2,"slag_ledger":3,"consume_ledger":4,
            "offset":2,"target_digest":5
        });
        let probe = |target: &str, row: Value| {
            wire(json!({"kind":"receipt","target":target,"expected":id,"row":row}))
        };
        assert_eq!(probe("route_prep", Value::Null), ReadOperator);
        assert_eq!(probe("route_prep", id.clone()), Replay);
        let mode = Mode::Replay {};
        let expected = ScanSpec { mode, offset: 2 };
        assert_eq!(probe("build_factory", id.clone()), expected);
        for key in id.as_object().unwrap().keys() {
            let mut other = id.clone();
            other[key.as_str()] = json!(9);
            assert_eq!(probe("route_prep", other), Conflict);
        }
    }

    #[test]
    fn bounds_precede_agent_and_preserve_rejected_quote_shape() {
        let cost = Cost {
            base: 1,
            offset: 0,
            slag: 0,
            net: 1,
        };
        for (requested, reason) in [(0, OffsetNotPositive), (1, BaseTooSmall)] {
            let input = I::Quote { base: 1, requested };
            assert_eq!(decide(input), Blocked { cost, reason });
        }
        let action = json!({"kind":"quote","base":5,"requested":2});
        assert_eq!(wire(action), ReadQuoteAgent { cost: COST });
    }

    #[test]
    fn recheck_applies_both_absolute_and_relative_caps() {
        for (base, offset) in [(2, 2), (9, 3)] {
            let expected = InvalidSpec { reason: AboveCap };
            assert_eq!(decide(I::Recheck { base, offset }), expected);
        }
    }

    #[test]
    fn only_factory_requires_the_agent_ledger() {
        let probe = |target, present| {
            decide(I::QuoteAgent {
                cost: COST,
                present,
                target,
                consume: 4,
                agent_ledger: 5,
            })
        };
        let cost = COST;
        let reason = OperatorMissing;
        assert_eq!(probe(BuildFactory, false), Blocked { cost, reason });
        let reason = WrongConsumeLedger;
        assert_eq!(probe(BuildFactory, true), Blocked { cost, reason });
        assert_eq!(probe(RoutePrep, true), ReadScopes);
    }

    #[test]
    fn tuple_errors_precede_locations_then_slag_precedes_frames() {
        let cost = COST;
        let check = |locations, available| {
            decide(I::Scopes {
                cost,
                locations,
                available,
            })
        };
        let a = Some(1);
        let b = Some(2);
        for (row, reason) in [
            ([None, None, None], SlagScope),
            ([a, None, b], ConsumeScope),
            ([a, b, None], SiteScope),
            ([a, a, b], SlagLocation),
            ([a, b, a], ConsumeLocation),
            ([a, a, a], InsufficientSlag),
        ] {
            assert_eq!(check(row, [0, 0]), Blocked { cost, reason });
        }
        let reason = InsufficientFrames;
        assert_eq!(check([a; 3], [8, 2]), Blocked { cost, reason });
        assert_eq!(check([a; 3], [8, 3]), Quoted { cost });
    }

    #[test]
    fn route_transfers_both_materials() {
        let target = RoutePrep;
        let frames = Some(3);
        let expected = PrepareTransfers { slag: 8, frames };
        assert_eq!(decide(I::Execute { target, cost: COST }), expected);
    }

    fn frame(amount: i64) -> Stack {
        let material = "structural_frame".into();
        Stack { material, amount }
    }

    #[test]
    fn frame_sum_tracks_exact_keys_and_native_overflow() {
        let base = i64::MAX;
        let mut row = frame(1);
        row.material.push(' ');
        let overflow = false;
        assert_eq!(decide(I::Sum { base, row }), NextSum { base, overflow });
        let row = frame(1);
        let result = decide(I::Sum { base, row });
        let base = i64::MIN;
        let overflow = true;
        assert_eq!(result, NextSum { base, overflow });
    }

    #[test]
    fn two_single_frames_pass_bounds_but_cannot_absorb_one_offset() {
        let remaining = 1;
        let start = I::Recheck { base: 2, offset: 1 };
        assert_eq!(decide(start), StartAdjustment { remaining });
        for row in [frame(1), frame(1)] {
            let amount = Some(1);
            let step = I::Adjust { remaining, row };
            assert_eq!(decide(step), Adjusted { remaining, amount });
        }
        for mode in [Mode::Fresh { slag: 4 }, Mode::Replay {}] {
            assert_eq!(decide(I::Finish { mode, remaining }), AdjustmentFailed);
        }
    }

    #[test]
    fn adjust_drops_nonpositive_rows_only_while_offset_remains() {
        for (start, n, remaining, amount) in [
            (2, 0, 2, None),
            (2, 2, 1, Some(1)),
            (1, 3, 0, Some(2)),
            (0, 0, 0, Some(0)),
        ] {
            let row = frame(n);
            let result = decide(I::Adjust {
                remaining: start,
                row,
            });
            assert_eq!(result, Adjusted { remaining, amount });
        }
        let finish = |mode| decide(I::Finish { mode, remaining: 0 });
        let frames = None;
        let expected = PrepareTransfers { slag: 8, frames };
        assert_eq!(finish(Mode::Fresh { slag: 8 }), expected);
        assert_eq!(finish(Mode::Replay {}), Replay);
    }
}
