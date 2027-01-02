//! Private admission after host binding, schema and digest checks, rebinding
//! verification and canonical scheduling by agent.wake_conditions. Pass the
//! original optional tick and the final Scheduled output separately. Freeze one
//! paid transaction, world time, proposal and all previous outputs throughout.
//!
//! Materialize all typed continuations before visiting journal events. Keys
//! are agent, session, turn and decision request in that order. Intern strings
//! injectively by exact bytes. Missing or non-string event fields become null
//! (empty string for event_kind, sourced from the native "kind" field).
//! Digests are request then origin request. TurnRegistered starts ProposalId
//! for admission. A dispatch caller uses only Turn and returns the result
//! to agent.provider_dispatch without visiting continuations.
//! A null row is certified exhaustion. Stop each lookup on its first match.
//! Oversized inputs and failed reads abort admission. Do not truncate keys.
//!
//! Restart the frozen list for each of ProposalId, Chain and Sequence. Only
//! authorized replans skip Chain. Derive both IDs from one host allocation on
//! AllocateIds. Start Sequence at zero and visit every row, even terminal ones.
//! Host builds Scheduled, refreshes its digest and validates before loading
//! and advancing the scheduler. Prepare builds the original wake for commit.
//!
//! Run try_enqueue on a wake clone. Abort on scheduler rejection. Use
//! its actual disposition with agent.continuation_budget Enqueued to map
//! the continuation status. Host owns authentication and evidence,
//! ordered metering and atomic commit of context, continuation, original wake
//! and scheduler. Discard all work on any failure.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fields {
    world_id: String,
    branch_id: String,
    finality_status: String,
    runtime_manifest_hash: String,
    agent_id: String,
    agent_session_id: String,
    agent_turn_id: String,
    decision_request_id: String,
    origin_turn_id: String,
    origin_request_digest: String,
    continuation_proposal_id: String,
    proposal_digest: String,
    precondition_digest: String,
}

impl Fields {
    fn blank(&self) -> bool {
        [
            &self.world_id,
            &self.branch_id,
            &self.finality_status,
            &self.runtime_manifest_hash,
            &self.agent_id,
            &self.agent_session_id,
            &self.agent_turn_id,
            &self.decision_request_id,
            &self.origin_turn_id,
            &self.origin_request_digest,
            &self.continuation_proposal_id,
            &self.proposal_digest,
            &self.precondition_digest,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    event_kind: String,
    key: [Option<u64>; 4],
    digests: [Option<u64>; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceRow {
    agent: u64,
    wake_seq: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Proposal {
        fields: Box<Fields>,
        now: u64,
        remaining: u64,
        unit: String,
        #[serde(deserialize_with = "Option::deserialize")]
        next_wake_tick: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        derived: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        valid_until_tick: Option<u64>,
    },
    Turn {
        key: [u64; 4],
        digest: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Event>,
    },
    ProposalId {
        id: u64,
        allow_existing_budget_chain: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<u64>,
    },
    Chain {
        key: [u64; 4],
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<[u64; 4]>,
    },
    Sequence {
        agent: u64,
        maximum: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<SequenceRow>,
    },
    Prepare {
        now: u64,
        wake_seq: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        next_wake_tick: Option<u64>,
        max_starvation_ticks: u64,
        initial_priority: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ContinuationProposalInvalid,
    ReadContinuations {
        next_wake_tick: Option<u64>,
        remaining: u64,
    },
    ReadTurn,
    ContinuationTurnUnregistered,
    TurnRegistered,
    ScanProposalIds,
    ContinuationProposalConflict,
    ScanChains,
    ContinuationBudgetChainConflict,
    AllocateIds,
    NextSequence {
        maximum: u64,
    },
    BuildScheduled {
        wake_seq: u64,
    },
    Enqueue {
        next_wake_tick: u64,
        eligible_since_tick: u64,
        starvation_deadline_tick: u64,
        initial_priority: i64,
        wake_seq: u64,
        retry_seq: u64,
        status: &'static str,
        pending_reason: &'static str,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Proposal {
            fields,
            now,
            remaining,
            unit,
            next_wake_tick,
            derived,
            valid_until_tick,
        } => {
            let next_wake_tick = next_wake_tick.or(derived);
            if fields.blank()
                || remaining == 0
                || !matches!(unit.as_str(), "steps" | "ticks")
                || next_wake_tick != derived
                || valid_until_tick.is_some_and(|end| end < now)
            {
                return ContinuationProposalInvalid;
            }
            ReadContinuations {
                next_wake_tick,
                remaining,
            }
        }
        I::Turn { key, digest, row } => {
            let Some(event) = row else {
                return ContinuationTurnUnregistered;
            };
            if matches!(
                event.event_kind.as_str(),
                "TurnStarted" | "ContextCaptured" | "RequestDispatched" | "DecisionValidated"
            ) && event.key == key.map(Some)
                && event.digests.contains(&Some(digest))
            {
                TurnRegistered
            } else {
                ReadTurn
            }
        }
        I::ProposalId {
            id,
            allow_existing_budget_chain,
            row,
        } => match row {
            Some(old) if old == id => ContinuationProposalConflict,
            Some(_) => ScanProposalIds,
            None if allow_existing_budget_chain => AllocateIds,
            None => ScanChains,
        },
        I::Chain { key, row } => match row {
            Some(old) if old == key => ContinuationBudgetChainConflict,
            Some(_) => ScanChains,
            None => AllocateIds,
        },
        I::Sequence {
            agent,
            maximum,
            row,
        } => match row {
            Some(old) if old.agent == agent => NextSequence {
                maximum: maximum.max(old.wake_seq),
            },
            Some(_) => NextSequence { maximum },
            None => BuildScheduled {
                wake_seq: maximum.saturating_add(1),
            },
        },
        I::Prepare {
            now,
            wake_seq,
            next_wake_tick,
            max_starvation_ticks,
            initial_priority,
        } => Enqueue {
            next_wake_tick: next_wake_tick.unwrap_or(u64::MAX),
            eligible_since_tick: now,
            starvation_deadline_tick: now.saturating_add(max_starvation_ticks),
            initial_priority,
            wake_seq,
            retry_seq: 0,
            status: "pending",
            pending_reason: "capacity_available",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Input as I, SequenceRow, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> super::Decision {
        let wire = serde_cbor::to_vec(&action).unwrap();
        let decision = decide(serde_cbor::from_slice(&wire).unwrap());
        assert_eq!(decision, decide(serde_json::from_value(action).unwrap()));
        decision
    }

    fn proposal() -> Value {
        json!({
            "kind":"proposal","now":9,"remaining":5,"unit":"steps",
            "next_wake_tick":null,"derived":12,"valid_until_tick":9,
            "fields":{
                "world_id":"w","branch_id":"main","finality_status":"pending",
                "runtime_manifest_hash":"h","agent_id":"a","agent_session_id":"s",
                "agent_turn_id":"t","decision_request_id":"r","origin_turn_id":"o",
                "origin_request_digest":"d","continuation_proposal_id":"p",
                "proposal_digest":"pd","precondition_digest":"pc"
            }
        })
    }

    #[test]
    fn derived_tick_defaults_at_inclusive_expiry() {
        let mut p = proposal();
        let expected = ReadContinuations {
            next_wake_tick: Some(12),
            remaining: 5,
        };
        assert_eq!(run(p.clone()), expected);
        p["next_wake_tick"] = json!(12);
        p["unit"] = json!("ticks");
        assert_eq!(run(p.clone()), expected);
        p["valid_until_tick"] = json!(8);
        assert_eq!(run(p), ContinuationProposalInvalid);
    }

    #[test]
    fn explicit_time_must_match_even_for_an_untimed_condition() {
        let mut p = proposal();
        p["next_wake_tick"] = json!(11);
        assert_eq!(run(p.clone()), ContinuationProposalInvalid);
        p["derived"] = Value::Null;
        assert_eq!(run(p.clone()), ContinuationProposalInvalid);
        p["next_wake_tick"] = Value::Null;
        let expected = ReadContinuations {
            next_wake_tick: None,
            remaining: 5,
        };
        assert_eq!(run(p), expected);
    }

    #[test]
    fn blank_fields_or_invalid_budget_stop_before_materialization() {
        let mut p = proposal();
        p["fields"]["branch_id"] = json!("\u{3000}");
        assert_eq!(run(p), ContinuationProposalInvalid);
        let mut p = proposal();
        p["unit"] = json!("ticks ");
        assert_eq!(run(p), ContinuationProposalInvalid);
        let mut p = proposal();
        p["remaining"] = json!(0);
        assert_eq!(run(p), ContinuationProposalInvalid);
    }

    fn turn(row: Value) -> super::Decision {
        run(json!({"kind":"turn","key":[1,2,3,4],"digest":5,"row":row}))
    }

    #[test]
    fn either_digest_can_register_the_exact_turn() {
        let mut row = json!({"event_kind":"TurnStarted","key":[1,2,3,4],"digests":[9,5]});
        assert_eq!(turn(row.clone()), TurnRegistered);
        row["event_kind"] = json!("DecisionValidated");
        row["digests"] = json!([5,null]);
        assert_eq!(turn(row), TurnRegistered);
    }

    #[test]
    fn wrong_kind_incomplete_key_and_foreign_digests_do_not_register() {
        let mut row = json!({"event_kind":"Other","key":[1,2,3,4],"digests":[5,5]});
        assert_eq!(turn(row.clone()), ReadTurn);
        row["event_kind"] = json!("ContextCaptured");
        row["key"][2] = Value::Null;
        assert_eq!(turn(row.clone()), ReadTurn);
        row["key"][2] = json!(3);
        row["digests"] = json!([8,9]);
        assert_eq!(turn(row), ReadTurn);
        assert_eq!(turn(Value::Null), ContinuationTurnUnregistered);
    }

    #[test]
    fn proposal_ids_always_precede_chains_even_on_replan() {
        let probe = |allow_existing_budget_chain, row| {
            decide(I::ProposalId {
                id: 8,
                allow_existing_budget_chain,
                row,
            })
        };
        for allow in [false, true] {
            assert_eq!(probe(allow, Some(7)), ScanProposalIds);
            assert_eq!(probe(allow, Some(8)), ContinuationProposalConflict);
        }
        assert_eq!(probe(false, None), ScanChains);
        assert_eq!(probe(true, None), AllocateIds);
    }

    #[test]
    fn chain_needs_all_four_keys_but_no_digest() {
        let key = [1, 2, 3, 4];
        let probe = |row| decide(I::Chain { key, row });
        assert_eq!(probe(Some([1, 2, 3, 5])), ScanChains);
        assert_eq!(probe(Some(key)), ContinuationBudgetChainConflict);
        assert_eq!(probe(None), AllocateIds);
    }

    fn sequence(maximum: u64, row: Option<SequenceRow>) -> super::Decision {
        decide(I::Sequence {
            agent: 1,
            maximum,
            row,
        })
    }

    #[test]
    fn sequence_tracks_only_the_same_agent_across_all_sessions() {
        let step = |agent, wake_seq| sequence(4, Some(SequenceRow { agent, wake_seq }));
        assert_eq!(step(2, u64::MAX), NextSequence { maximum: 4 });
        assert_eq!(step(1, 3), NextSequence { maximum: 4 });
        assert_eq!(step(1, 7), NextSequence { maximum: 7 });
        assert_eq!(sequence(7, None), BuildScheduled { wake_seq: 8 });
    }

    #[test]
    fn empty_and_saturated_sequences() {
        let wake_seq = u64::MAX;
        assert_eq!(sequence(0, None), BuildScheduled { wake_seq: 1 });
        assert_eq!(sequence(wake_seq, None), BuildScheduled { wake_seq });
    }

    #[test]
    fn untimed_wake_and_deadline_saturate_without_changing_world_time() {
        let now = u64::MAX - 1;
        let wake = run(json!({
            "kind":"prepare","now":now,"wake_seq":8,"next_wake_tick":null,
            "max_starvation_ticks":3,"initial_priority":0
        }));
        let expected = json!({
            "kind":"enqueue","next_wake_tick":u64::MAX,"eligible_since_tick":now,
            "starvation_deadline_tick":u64::MAX,"initial_priority":0,"wake_seq":8,
            "retry_seq":0,"status":"pending","pending_reason":"capacity_available"
        });
        assert_eq!(serde_json::to_value(wake).unwrap(), expected);
    }

    #[test]
    fn reject_omitted_cursor_and_untrusted_extras() {
        let mut p = proposal();
        p["fields"]["allow_existing_budget_chain"] = json!(true);
        assert!(serde_json::from_value::<I>(p).is_err());
        let action = json!({"kind":"sequence","agent":1,"maximum":0});
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
