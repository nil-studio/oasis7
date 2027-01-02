//! Hot event path only. Preserve Paged refusals. The direct WorldState
//! credit helper has different blank-key and balance semantics. Bind every
//! step to one paid transaction, original keys, iterator position and previous
//! result. Null rows signal exhaustion. A failed read or call aborts. Host
//! retains authorization, metering, scratch, transfer IDs, conservation,
//! event installation and registry encoding. Use injective typed handles.
//!
//! Before installing a completion, run industrial.output_container with
//! Complete and the job's produce then byproducts. Feed Capacity the exact
//! terminal result. Installed compares next_event_id around installation.
//! Read only the retained tail on ReadTail. Filter the entire combined list
//! before aggregating retained rows in Park mode. Publish held state even
//! on existing job ID. Then check configured spec even if parking skipped.
//!
//! Trigger uses the installed action's domain event after followups. Probe
//! walks held values until first matching output. Restart on CollectFactories
//! with a second registry read, deduplicating selected factories in raw
//! string order. Scope each drain to ALL jobs of that factory, regardless
//! of target ledger. Jobs reads a fresh registry per factory, directly too
//! after container updates and byproduct clearance (including replay). Mount,
//! depot and backfill use Probe per native ledger, preserving duplicate drains.
//! Failed registry decode in Probe or Configured means absent. Propagate
//! errors reading the registry for actual collection, parking or release.
//!
//! Collect job map keys in ascending order. Only then derive the buffer and
//! resolve builder. Null builder means factory missing. Next advances that
//! frozen list, starting released=false. For Release run output_container
//! anew on each candidate's raw stacks, with all held rows excluded. Use
//! current balances including prior transfers. Never cache a capacity result
//! between jobs or apply the container's u64 saturation to transfer amounts.
//!
//! Stack.blank means raw kind is blank after trim. Keep untrimmed keys. Use
//! a fresh ordered map per batch, prior zero on miss. Preflight all release
//! keys before restarting in the same raw key order for Transfer. Read the
//! buffer first, then the candidate output ledger, using explicit balances
//! only (zero on miss). Parking uses the job requester and output to buffer,
//! release uses the chosen requester and buffer to held destination. Preserve
//! causes and the native zero-distance standard transfer shape. ReadHold
//! checks the job only after parking transfers. Remove updates local registry
//! and sets released even for an empty batch. Publish once per changed factory.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    Complete { job: u64 },
    Release {},
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Capacity {
    Fits {},
    Full {
        blocking_kind: u64,
        current_output: u64,
        in_flight_reserved_output: u64,
        planned_output: u64,
        capacity_limit: u64,
        shortfall_capacity: u64,
        distinct_slots_used: u8,
        max_distinct_slots: u8,
        slot_limit_exceeded: bool,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    MaterialTransferred { from: u64 },
    MaterialTransitStarted { from: u64 },
    RecipeStarted { consume: u64 },
    FactoryMaintained { consume: u64 },
    FactoryBuildStarted { consume: u64 },
    Other {},
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tail {
    RecipeCompleted,
    Other,
    Missing,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Batch {
    Park,
    Release,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    key: u64,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Complete {
        job: u64,
    },
    Capacity {
        mode: Mode,
        result: Capacity,
    },
    Installed {
        park: bool,
        before: u64,
        after: u64,
    },
    Tail {
        park: bool,
        event: Tail,
    },
    Filter {
        amount: i64,
        blank: bool,
    },
    Hold {
        existing: bool,
    },
    Configured {
        present: bool,
    },
    Trigger {
        event: Event,
    },
    Probe {
        ledger: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        output: Option<u64>,
    },
    Collect {
        ledger: u64,
        // [output ledger, factory]
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<[u64; 2]>,
    },
    Jobs {
        factory: u64,
        any: bool,
        // [job map key, factory]
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<[u64; 2]>,
    },
    Builder {
        #[serde(deserialize_with = "Option::deserialize")]
        builder: Option<u64>,
    },
    Next {
        released: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        job: Option<u64>,
    },
    Stack {
        batch: Batch,
        row: Delta,
        blank: bool,
    },
    Add {
        batch: Batch,
        row: Delta,
        prior: i64,
    },
    End {
        batch: Batch,
        empty: bool,
    },
    Check {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Delta>,
    },
    Buffer {
        row: Delta,
        available: i64,
    },
    Destination {
        row: Delta,
        before: i64,
    },
    Transfer {
        batch: Batch,
        job: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Delta>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Done,
    Container {
        job: u64,
        mode: Mode,
    },
    Install {
        park: bool,
    },
    ReadTail {
        park: bool,
    },
    FilterProducts,
    Retain,
    Skip,
    ReadHold,
    ReuseHeld,
    InsertHeld {
        reason: &'static str,
    },
    ReadSpec,
    ScanJobs,
    ProbeLedger {
        ledger: u64,
    },
    NextProbe,
    CollectFactories,
    IncludeFactory {
        factory: u64,
    },
    DrainFactories,
    IncludeJob {
        job: u64,
    },
    ReadBuilder,
    UseBuilder {
        agent: u64,
    },
    UseSystem,
    AggregateHeld,
    ReadTotal {
        row: Delta,
    },
    Store {
        row: Delta,
    },
    Preflight,
    ReadBuffer {
        row: Delta,
    },
    ReadDestination {
        row: Delta,
    },
    NextKey,
    StartTransfers,
    Move {
        tag: Batch,
        job: u64,
        row: Delta,
    },
    Remove {
        job: u64,
    },
    NextJob,
    PublishRegistry,
    InvalidStep,
}

pub fn decide(input: Input) -> Decision {
    use self::Batch::*;
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Complete { job } => Container {
            job,
            mode: Mode::Complete { job },
        },
        I::Capacity { mode, result } => match mode {
            Mode::Complete { .. } => Install {
                park: matches!(result, Capacity::Full { .. }),
            },
            Mode::Release {} => match result {
                Capacity::Full { .. } => NextJob,
                Capacity::Fits {} => AggregateHeld,
            },
        },
        I::Installed {
            park,
            before,
            after,
        } if after > before => ReadTail { park },
        I::Installed { .. } => Done,
        I::Tail {
            park,
            event: Tail::RecipeCompleted,
        } => {
            if park {
                FilterProducts
            } else {
                ReadSpec
            }
        }
        I::Tail { .. } => Done,
        I::Filter { amount, blank } if amount > 0 && !blank => Retain,
        I::Filter { .. } => Skip,
        I::Hold { existing: true } => ReuseHeld,
        I::Hold { existing: false } => InsertHeld {
            reason: "container_shrunk_mid_flight",
        },
        I::Configured { present: true } => ScanJobs,
        I::Configured { present: false } => Done,
        I::Trigger { event } => {
            use self::Event::*;
            let ledger = match event {
                MaterialTransferred { from } | MaterialTransitStarted { from } => from,
                RecipeStarted { consume }
                | FactoryMaintained { consume }
                | FactoryBuildStarted { consume } => consume,
                Other {} => return Done,
            };
            ProbeLedger { ledger }
        }
        I::Probe { ledger, output } => match output {
            Some(key) if key == ledger => CollectFactories,
            Some(_) => NextProbe,
            None => Done,
        },
        I::Collect { ledger, row } => match row {
            Some([key, factory]) if key == ledger => IncludeFactory { factory },
            Some(_) => Skip,
            None => DrainFactories,
        },
        I::Jobs { factory, any, row } => match row {
            Some([job, key]) if key == factory => IncludeJob { job },
            Some(_) => Skip,
            None if any => ReadBuilder,
            None => Done,
        },
        I::Builder { builder } => match builder {
            Some(agent) => UseBuilder { agent },
            None => UseSystem,
        },
        I::Next { released, job } => match job {
            Some(job) => Container {
                job,
                mode: Mode::Release {},
            },
            None if released => PublishRegistry,
            None => Done,
        },
        I::Stack { batch, row, blank } => {
            if row.amount < 0 && batch == Release {
                NextJob
            } else if row.amount <= 0 || blank {
                Skip
            } else {
                ReadTotal { row }
            }
        }
        I::Add { batch, row, prior } => {
            if row.amount <= 0 || prior < 0 {
                return InvalidStep;
            }
            let key = row.key;
            match prior.checked_add(row.amount) {
                Some(amount) => Store {
                    row: Delta { key, amount },
                },
                None if batch == Park => ReadSpec,
                None => NextJob,
            }
        }
        I::End { batch, empty } => match batch {
            Park if empty => ReadSpec,
            Park => StartTransfers,
            Release => Preflight,
        },
        I::Check { row } => match row {
            Some(row) if row.amount > 0 => ReadBuffer { row },
            Some(_) => InvalidStep,
            None => StartTransfers,
        },
        I::Buffer { row, available } => {
            if row.amount <= 0 {
                InvalidStep
            } else if available < row.amount {
                NextJob
            } else {
                ReadDestination { row }
            }
        }
        I::Destination { row, before } => {
            if row.amount <= 0 {
                InvalidStep
            } else if before.checked_add(row.amount).is_some() {
                NextKey
            } else {
                NextJob
            }
        }
        I::Transfer { batch, job, row } => match row {
            Some(row) if row.amount > 0 => Move {
                tag: batch,
                job,
                row,
            },
            Some(_) => InvalidStep,
            None if batch == Park => ReadHold,
            None => Remove { job },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Batch::*;
    use super::Decision::*;
    use super::{Capacity, Decision, Delta, Event, Input as I, Mode, Tail, decide};
    use serde_json::{Value, json};

    fn wire(action: Value) -> Decision {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(result, decide(serde_json::from_value(action).unwrap()));
        result
    }

    fn full(mode: Value) -> Decision {
        wire(json!({
            "kind":"capacity","mode":mode,"result":{
                "kind":"full","blocking_kind":9,"current_output":5,
                "in_flight_reserved_output":0,"planned_output":3,"capacity_limit":7,
                "shortfall_capacity":1,"distinct_slots_used":1,"max_distinct_slots":2,
                "slot_limit_exceeded":false
            }
        }))
    }

    #[test]
    fn full_parks_only_after_an_actual_completion() {
        let job = 12;
        let mode = Mode::Complete { job };
        assert_eq!(decide(I::Complete { job }), Container { job, mode });
        let park = true;
        let complete = json!({"kind":"complete","job":12});
        assert_eq!(full(complete), Install { park });
        let step = |before, after| {
            decide(I::Installed {
                park,
                before,
                after,
            })
        };
        assert_eq!(step(1, 2), ReadTail { park });
        assert_eq!(step(2, 2), Done);
        assert_eq!(step(u64::MAX, 1), Done);
        let tail = |event| decide(I::Tail { park, event });
        assert_eq!(tail(Tail::Missing), Done);
        assert_eq!(tail(Tail::Other), Done);
        assert_eq!(tail(Tail::RecipeCompleted), FilterProducts);
    }

    #[test]
    fn fitting_completion_still_checks_configured_drain() {
        let event = Tail::RecipeCompleted;
        assert_eq!(decide(I::Tail { park: false, event }), ReadSpec);
        assert_eq!(decide(I::Configured { present: true }), ScanJobs);
        assert_eq!(decide(I::Configured { present: false }), Done);
    }

    #[test]
    fn trigger_and_first_hit_restart_the_full_factory_scan() {
        let event = Event::RecipeStarted { consume: 7 };
        let ledger = 7;
        assert_eq!(decide(I::Trigger { event }), ProbeLedger { ledger });
        let event = Event::Other {};
        assert_eq!(decide(I::Trigger { event }), Done);
        let probe = |output| decide(I::Probe { ledger, output });
        assert_eq!(probe(Some(6)), NextProbe);
        assert_eq!(probe(Some(7)), CollectFactories);
        assert_eq!(probe(None), Done);
        let collect = |row| decide(I::Collect { ledger, row });
        assert_eq!(collect(Some([7, 3])), IncludeFactory { factory: 3 });
        assert_eq!(collect(Some([6, 3])), Skip);
        assert_eq!(collect(None), DrainFactories);
    }

    #[test]
    fn jobs_follow_map_keys_and_builder_is_lazy() {
        let factory = 3;
        let scan = |any, row| decide(I::Jobs { factory, any, row });
        assert_eq!(scan(false, Some([9, 4])), Skip);
        assert_eq!(scan(false, None), Done);
        assert_eq!(scan(false, Some([4, 3])), IncludeJob { job: 4 });
        assert_eq!(scan(true, None), ReadBuilder);
        assert_eq!(decide(I::Builder { builder: None }), UseSystem);
    }

    #[test]
    fn full_job_does_not_block_the_next_release() {
        assert_eq!(full(json!({"kind":"release"})), NextJob);
        let mode = Mode::Release {};
        let step = json!({"kind":"next","released":false,"job":8});
        assert_eq!(wire(step), Container { job: 8, mode });
        let result = Capacity::Fits {};
        assert_eq!(decide(I::Capacity { mode, result }), AggregateHeld);
    }

    #[test]
    fn negative_is_filtered_for_park_but_rejects_release_even_if_blank() {
        let filter = |amount, blank| decide(I::Filter { amount, blank });
        assert_eq!(filter(-1, false), Skip);
        assert_eq!(filter(0, false), Skip);
        assert_eq!(filter(1, true), Skip);
        assert_eq!(filter(1, false), Retain);
        let batch = Release;
        let blank = true;
        let row = Delta { key: 6, amount: -1 };
        assert_eq!(decide(I::Stack { batch, row, blank }), NextJob);
        let row = Delta { key: 7, amount: 3 };
        assert_eq!(decide(I::Stack { batch, row, blank }), Skip);
    }

    #[test]
    fn aggregate_keeps_raw_keys_and_overflow_discards_only_this_batch() {
        let row = Delta { key: 9, amount: 3 };
        let add = |batch, prior| decide(I::Add { batch, row, prior });
        let row = Delta { key: 9, amount: 5 };
        assert_eq!(add(Park, 2), Store { row });
        assert_eq!(add(Park, i64::MAX), ReadSpec);
        assert_eq!(add(Release, i64::MAX), NextJob);
        assert_eq!(add(Release, -1), InvalidStep);
    }

    #[test]
    fn insufficient_buffer_never_requests_destination() {
        let row = Delta { key: 9, amount: 3 };
        let check = I::Check { row: Some(row) };
        assert_eq!(decide(check), ReadBuffer { row });
        let action = json!({"kind":"buffer","row":{"key":9,"amount":3},"available":3});
        assert_eq!(wire(action), ReadDestination { row });
        let available = 2;
        assert_eq!(decide(I::Buffer { row, available }), NextJob);
    }

    #[test]
    fn reject_last_destination_overflow_before_any_transfer() {
        let row = Delta { key: 9, amount: 3 };
        let probe = |before| decide(I::Destination { row, before });
        assert_eq!(probe(i64::MAX - 3), NextKey);
        assert_eq!(probe(i64::MAX - 2), NextJob);
        assert_eq!(decide(I::Check { row: None }), StartTransfers);
    }

    #[test]
    fn release_removes_empty_batches_while_parking_skips_them() {
        let empty = true;
        let end = |batch| decide(I::End { batch, empty });
        assert_eq!(end(Park), ReadSpec);
        assert_eq!(end(Release), Preflight);
        let job = 4;
        let row = None;
        let done = |batch| decide(I::Transfer { batch, job, row });
        assert_eq!(done(Release), Remove { job });
        assert_eq!(done(Park), ReadHold);
        assert_eq!(decide(I::Hold { existing: true }), ReuseHeld);
    }

    #[test]
    fn transfers_preserve_phase_job_and_key_then_publish_only_on_change() {
        let job = 4;
        let row = Delta { key: 8, amount: 2 };
        for tag in [Park, Release] {
            let input = I::Transfer {
                batch: tag,
                job,
                row: Some(row),
            };
            assert_eq!(decide(input), Move { tag, job, row });
        }
        let job = None;
        let finish = |released| decide(I::Next { released, job });
        assert_eq!(finish(false), Done);
        assert_eq!(finish(true), PublishRegistry);
    }

    #[test]
    fn missing_row_or_early_capacity_result_is_not_a_terminal() {
        let action = json!({"kind":"check"});
        assert!(serde_json::from_value::<I>(action).is_err());
        let action = json!({
            "kind":"capacity","mode":{"kind":"release"},"result":{"kind":"scan_tracked"}
        });
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
