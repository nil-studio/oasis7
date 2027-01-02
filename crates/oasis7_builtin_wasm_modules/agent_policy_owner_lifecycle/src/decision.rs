//! Private owner lifecycle. Never accept control requests or grant proofs
//! from this wire. The host authenticates the signed command, validates its
//! schema (including paired grant updates and resume acknowledgement), binds
//! owner/source, checks replay and reads the canonical policy. Reconciliation
//! goes to agent.policy_reconciliation instead, before any grant lookup.
//!
//! Runtime Lookup uses the existing grant id or null for no policy. ReadGrant
//! requests the actual ledger read, even on pause, revoke and stale revisions.
//! Preserve a missing grant as a lookup miss; it is not yet a validation
//! failure. Reduce skips that read. Abort on storage or metering failure.
//!
//! Apply is also the direct reducer entry after native operation validation.
//! For non-create commands the host checks exact policy/world/owner/agent
//! binding on an existing row before Apply. Do not precheck the existing
//! identity on create. ValidateGrant requires original key validation for
//! creation, then the native bound-grant check using the pinned lookup,
//! requested or existing scope, owner source, time and next.grant. Preserve
//! native failures. Only after success pass next intact to AfterGrant.
//!
//! Use one frozen context throughout, including tick and next event sequence.
//! Intern exact grant and source strings injectively. Policy is a projection:
//! retain the full last request and untouched fields on updates. Create uses
//! schema v1, the authenticated key and original target and stop condition.
//! Complete each event with that key (including agent and owner for creation)
//! and policy.revision, seq and updated. The host validates the result and
//! publishes policy, event and replay record atomically under existing fences.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    id: u64,
    revision: u64,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Guardrails {
    electricity_floor: u64,
    max_batch_per_job: u32,
    max_transit_loss_bps: u32,
    min_durability_ppm: u32,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Pending,
    OutcomeUnknown,
    Applied,
    RejectedNoEffect,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    PausedByOwner,
    Escalated,
    Completed,
    Revoked,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    revision: u64,
    status: Status,
    grant: Grant,
    source: u64,
    guardrails: Guardrails,
    settled: u64,
    reserved: u64,
    cap: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    last: Option<Disposition>,
    created: u64,
    updated: u64,
    seq: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Create {
        grant: Grant,
        guardrails: Guardrails,
        cap: u64,
    },
    Pause {
        expected: u64,
    },
    Resume {
        expected: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        grant: Option<Grant>,
        #[serde(deserialize_with = "Option::deserialize")]
        guardrails: Option<Guardrails>,
    },
    Revoke {
        expected: u64,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        guardrails: Guardrails,
        cap: u64,
    },
    Resume {
        current: Policy,
        #[serde(deserialize_with = "Option::deserialize")]
        guardrails: Option<Guardrails>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    grant: Grant,
    change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup {
        command: Command,
        #[serde(deserialize_with = "Option::deserialize")]
        current_grant: Option<u64>,
    },
    Apply {
        command: Command,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Policy>,
        tick: u64,
        seq: u64,
    },
    AfterGrant {
        next: Activation,
        source: u64,
        tick: u64,
        seq: u64,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Created {
        grant_id: u64,
    },
    Paused,
    Resumed {
        grant_id: u64,
        guardrails: Guardrails,
    },
    Revoked,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadGrant { id: u64 },
    Reduce,
    Reject { reason: &'static str },
    ValidateGrant { next: Activation },
    Changed { policy: Policy, event: Event },
}

fn update(mut policy: Policy, status: Status, tick: u64, seq: u64, event: Event) -> Decision {
    policy.revision = policy.revision.saturating_add(1);
    policy.status = status;
    policy.updated = tick;
    policy.seq = seq;
    Decision::Changed { policy, event }
}

fn apply(
    command: Command,
    current: Option<Policy>,
    tick: u64,
    seq: u64,
) -> Result<Decision, &'static str> {
    use self::Command::*;
    use self::Status::*;
    let exists = current.is_some();
    let at_revision = |expected: u64| match current {
        None => Err("standing_policy_not_found"),
        Some(row) if row.revision != expected => Err("standing_policy_revision_stale"),
        Some(row) => Ok(row),
    };
    Ok(match command {
        Create {
            grant,
            guardrails,
            cap,
        } => {
            if exists {
                return Err("standing_policy_already_exists");
            }
            let change = Change::Create { guardrails, cap };
            Decision::ValidateGrant {
                next: Activation { grant, change },
            }
        }
        Pause { expected } => {
            let row = at_revision(expected)?;
            if matches!(row.status, Completed | Revoked) {
                return Err("standing_policy_terminal");
            }
            update(row, PausedByOwner, tick, seq, Event::Paused)
        }
        Resume {
            expected,
            grant,
            guardrails,
        } => {
            let row = at_revision(expected)?;
            if !matches!(row.status, PausedByOwner | Escalated) {
                return Err("standing_policy_not_resumable");
            }
            if matches!(
                row.last,
                Some(Disposition::Pending | Disposition::OutcomeUnknown)
            ) {
                return Err("standing_policy_prior_request_unresolved");
            }
            if row.settled.saturating_add(row.reserved) >= row.cap {
                return Err("standing_policy_stop_condition_already_reached");
            }
            let grant = grant.unwrap_or(row.grant);
            let change = Change::Resume {
                current: row,
                guardrails,
            };
            Decision::ValidateGrant {
                next: Activation { grant, change },
            }
        }
        Revoke { expected } => {
            let row = at_revision(expected)?;
            if matches!(row.status, Revoked) {
                return Err("standing_policy_already_revoked");
            }
            update(row, Revoked, tick, seq, Event::Revoked)
        }
    })
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Lookup {
            command,
            current_grant,
        } => {
            let id = match command {
                Command::Create { grant, .. } => Some(grant.id),
                Command::Resume { grant, .. } => grant.map(|g| g.id).or(current_grant),
                _ => current_grant,
            };
            match id {
                Some(id) => ReadGrant { id },
                None => Reduce,
            }
        }
        I::Apply {
            command,
            current,
            tick,
            seq,
        } => apply(command, current, tick, seq).unwrap_or_else(|reason| Reject { reason }),
        I::AfterGrant {
            next,
            source,
            tick,
            seq,
        } => {
            let grant = next.grant;
            let grant_id = grant.id;
            match next.change {
                Change::Create { guardrails, cap } => Changed {
                    policy: Policy {
                        revision: 1,
                        status: Status::Active,
                        grant,
                        source,
                        guardrails,
                        settled: 0,
                        reserved: 0,
                        cap,
                        last: None,
                        created: tick,
                        updated: tick,
                        seq,
                    },
                    event: Event::Created { grant_id },
                },
                Change::Resume {
                    mut current,
                    guardrails,
                } => {
                    current.grant = grant;
                    current.source = source;
                    current.guardrails = guardrails.unwrap_or(current.guardrails);
                    let event = Event::Resumed {
                        grant_id,
                        guardrails: current.guardrails,
                    };
                    update(current, Status::Active, tick, seq, event)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let request: Input = serde_cbor::from_slice(&bytes).unwrap();
        let result = serde_json::to_value(decide(request)).unwrap();
        let direct = decide(serde_json::from_value(action).unwrap());
        assert_eq!(result, serde_json::to_value(direct).unwrap());
        result
    }

    fn rails(floor: u64) -> Value {
        json!({
            "electricity_floor":floor,"max_batch_per_job":2,
            "max_transit_loss_bps":50,"min_durability_ppm":100
        })
    }

    fn create() -> Value {
        json!({
            "kind":"create","grant":{"id":4,"revision":2},
            "guardrails":rails(3),"cap":12
        })
    }

    fn resume() -> Value {
        json!({"kind":"resume","expected":7,"grant":null,"guardrails":null})
    }

    fn policy(status: &str) -> Value {
        json!({
            "revision":7,"status":status,"grant":{"id":4,"revision":2},
            "source":6,"guardrails":rails(3),"settled":5,"reserved":2,
            "cap":12,"last":"applied","created":1,"updated":3,"seq":4
        })
    }

    fn apply(command: Value, current: Value) -> Value {
        run(json!({
            "kind":"apply","command":command,"current":current,"tick":8,"seq":9
        }))
    }

    fn activate(result: &Value) -> Value {
        assert_eq!(result["kind"], "validate_grant");
        run(json!({
            "kind":"after_grant","next":result["next"],"source":10,"tick":8,"seq":9
        }))
    }

    fn reject(command: Value, row: Value, reason: &str) {
        let expected = json!({"kind":"reject","reason":reason});
        assert_eq!(apply(command, row), expected);
    }

    #[test]
    fn runtime_lookup_precedes_existence_revision_and_status() {
        let lookup = |command: Value, current_grant: Option<u64>| {
            run(json!({
                "kind":"lookup","command":command,"current_grant":current_grant
            }))
        };
        let prior = Some(11);
        let read = |id| json!({"kind":"read_grant","id":id});
        assert_eq!(lookup(create(), prior), read(4));
        for kind in ["pause", "revoke"] {
            let command = json!({"kind":kind,"expected":1});
            assert_eq!(lookup(command, prior), read(11));
        }
        assert_eq!(lookup(resume(), prior), read(11));
        assert_eq!(lookup(resume(), None), json!({"kind":"reduce"}));
        let mut command = resume();
        command["grant"] = json!({"id":2,"revision":5});
        assert_eq!(lookup(command, None), read(2));
    }

    #[test]
    fn creation_uses_initial_revision_and_empty_progress() {
        let prior = policy("revoked");
        reject(create(), prior, "standing_policy_already_exists");
        let result = activate(&apply(create(), Value::Null));
        let expected = json!({
            "kind":"changed","event":{"kind":"created","grant_id":4},
            "policy":{
                "revision":1,"status":"active","grant":{"id":4,"revision":2},
                "source":10,"guardrails":rails(3),"settled":0,"reserved":0,
                "cap":12,"last":null,"created":8,"updated":8,"seq":9
            }
        });
        assert_eq!(result, expected);
    }

    #[test]
    fn missing_and_stale_precede_terminal_rejections() {
        for kind in ["pause", "resume", "revoke"] {
            let mut command = if kind == "resume" {
                resume()
            } else {
                json!({"kind":kind})
            };
            command["expected"] = json!(6);
            let absent = "standing_policy_not_found";
            reject(command.clone(), Value::Null, absent);
            reject(command, policy("revoked"), "standing_policy_revision_stale");
        }
    }

    #[test]
    fn repeated_pause_is_a_new_revision_and_preserves_pending_progress() {
        for status in ["active", "escalated", "paused_by_owner"] {
            let mut row = policy(status);
            row["last"] = json!("pending");
            let pause = json!({"kind":"pause","expected":7});
            let output = apply(pause, row.clone());
            row["status"] = json!("paused_by_owner");
            row["revision"] = json!(8);
            row["updated"] = json!(8);
            row["seq"] = json!(9);
            assert_eq!(output["policy"], row);
            assert_eq!(output["event"]["kind"], "paused");
        }
    }

    #[test]
    fn completed_can_be_revoked_but_neither_terminal_state_can_pause() {
        for status in ["completed", "revoked"] {
            let pause = json!({"kind":"pause","expected":7});
            reject(pause, policy(status), "standing_policy_terminal");
        }
        let mut row = policy("completed");
        row["revision"] = json!(u64::MAX);
        let revoke = json!({"kind":"revoke","expected":u64::MAX});
        let output = apply(revoke.clone(), row);
        assert_eq!(output["policy"]["status"], "revoked");
        assert_eq!(output["policy"]["revision"], u64::MAX);
        assert_eq!(output["event"]["kind"], "revoked");
        let repeated = output["policy"].clone();
        reject(revoke, repeated, "standing_policy_already_revoked");
    }

    #[test]
    fn status_then_unresolved_then_stop_before_grant_validation() {
        for status in ["active", "completed", "revoked"] {
            let mut row = policy(status);
            row["last"] = json!("pending");
            reject(resume(), row, "standing_policy_not_resumable");
        }
        for last in ["pending", "outcome_unknown"] {
            let mut row = policy("escalated");
            row["last"] = json!(last);
            row["settled"] = json!(12);
            reject(resume(), row, "standing_policy_prior_request_unresolved");
        }
    }

    #[test]
    fn reserved_progress_counts_toward_the_cap_even_on_overflow() {
        for (settled, cap) in [(10, 12), (u64::MAX - 1, u64::MAX)] {
            let mut row = policy("paused_by_owner");
            row["settled"] = json!(settled);
            row["cap"] = json!(cap);
            let reason = "standing_policy_stop_condition_already_reached";
            reject(resume(), row, reason);
        }
    }

    #[test]
    fn acknowledged_resume_refreshes_source_without_replacing_terms() {
        let mut row = policy("paused_by_owner");
        row["last"] = Value::Null;
        let pending = apply(resume(), row.clone());
        assert_eq!(pending["next"]["grant"], row["grant"]);
        let result = activate(&pending);
        row["status"] = json!("active");
        row["source"] = json!(10);
        row["revision"] = json!(8);
        row["updated"] = json!(8);
        row["seq"] = json!(9);
        assert_eq!(result["policy"], row);
        assert_eq!(result["event"]["guardrails"], rails(3));
    }

    #[test]
    fn grant_and_guardrail_changes_are_independent() {
        for (replace, update) in [(true, true), (false, true), (true, false)] {
            let mut row = policy("escalated");
            row["last"] = json!("rejected_no_effect");
            let mut command = resume();
            if replace {
                command["grant"] = json!({"id":22,"revision":3});
            }
            if update {
                command["guardrails"] = rails(15);
            }
            let grant = if replace { 22 } else { 4 };
            let rail = rails(if update { 15 } else { 3 });
            let result = activate(&apply(command, row));
            assert_eq!(result["policy"]["grant"]["id"], grant);
            assert_eq!(result["policy"]["guardrails"], rail);
            assert_eq!(result["event"]["kind"], "resumed");
            assert_eq!(result["event"]["grant_id"], grant);
            assert_eq!(result["event"]["guardrails"], rail);
        }
    }

    #[test]
    fn truncated_or_caller_authorized_commands_do_not_decode() {
        let mut command = resume();
        assert!(command.as_object_mut().unwrap().remove("grant").is_some());
        let input = |command| {
            json!({
                "kind":"apply","command":command,"current":null,"seq":1,"tick":2
            })
        };
        assert!(serde_json::from_value::<Input>(input(command)).is_err());
        let mut fake = input(create());
        fake["approved"] = json!(true);
        assert!(serde_json::from_value::<Input>(fake).is_err());
    }
}
