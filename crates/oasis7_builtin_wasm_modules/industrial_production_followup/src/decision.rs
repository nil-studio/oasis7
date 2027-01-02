//! Private scheduling follow-ups. Pin the original envelope and factory
//! before the selected action. A missing factory is not a failed read.
//! Use only the result selected by the native route. Never replace it with
//! the latest event appended by a subscriber. Preserve the special ordering
//! of an economy prologue denial. Leave other rejection routes unchanged.
//!
//! Paged checks event identity, cause and funding in the host. At Classify
//! keep reserve_classification, including all note and deficit charges.
//! Pass material IDs as exact handles. The host materializes the original
//! detail from the returned prefix and raw key or all notes joined by " | ".
//! Stream that same joined text as consecutive scalar-aligned parts. Carry
//! the returned cursor only within this result, even after a match.
//!
//! Block uses the original requester, factory and recipe. Resume uses the
//! original requester and the started event's factory and recipe. Restore
//! all three history fields from the original factory, captured on Hot and
//! reopened at the native read point on Paged. Host owns event construction,
//! cause, PostEvent and PostAction order, accounting, replay and publication.
use serde::{Deserialize, Serialize};

const FULL: &str = "output_container_full:v1:";
const FAILURE: &str = "economy module evaluation failed";
const GATES: [&str; 5] = [
    "stage gate denied",
    "unlock_stage denied",
    "preferred_factory_tags mismatch",
    "recipe module denied",
    "recipe plan rejected",
];

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Original {
    ScheduleRecipe,
    ScheduleRecipeWithModule,
    Other,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Hot,
    Paged,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    Running,
    Blocked,
    Paused,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    active_jobs: u16,
    status: Status,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    ActionRejected { action_id: u64 },
    RecipeStarted { job_id: u64 },
    Other {},
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Electricity,
    Data,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reason {
    InsufficientMaterial {
        material: u64,
        requested: i64,
        available: i64,
    },
    InsufficientResource {
        resource: Resource,
        requested: i64,
        available: i64,
    },
    InsufficientResources {
        #[serde(deserialize_with = "Option::deserialize")]
        electricity: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        data: Option<i64>,
    },
    RuleDenied {},
    Other {},
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Best {
    None,
    GovernanceGate,
    ModuleFailure,
    OutputContainerFull,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    best: Best,
    suffix: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Original {
        action: Original,
    },
    Result {
        lane: Lane,
        original_id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        before: Option<Context>,
        event: Event,
    },
    Classify {
        reason: Reason,
    },
    Text {
        cursor: Cursor,
        part: String,
        last: bool,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Detail {
    Material { prefix: &'static str, key: u64 },
    Literal { text: &'static str },
    JoinedNotes,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum History {
    Captured,
    ReadOriginalFactory,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadFactory,
    Skip,
    InvalidStep,
    Classify,
    ReadText {
        cursor: Cursor,
    },
    Block {
        blocker_kind: &'static str,
        detail: Detail,
    },
    Resume {
        job_id: u64,
        history: History,
    },
}

fn classify(reason: Reason) -> Decision {
    use self::Decision::*;
    match reason {
        Reason::InsufficientMaterial { material, .. } => Block {
            blocker_kind: "material_shortage",
            detail: Detail::Material {
                prefix: "material_shortage:",
                key: material,
            },
        },
        Reason::InsufficientResource {
            resource: Resource::Electricity,
            ..
        }
        | Reason::InsufficientResources {
            electricity: Some(_),
            ..
        } => Block {
            blocker_kind: "power_shortage",
            detail: Detail::Literal {
                text: "power_shortage:electricity",
            },
        },
        Reason::RuleDenied {} => ReadText {
            cursor: Cursor {
                best: Best::None,
                suffix: String::new(),
            },
        },
        _ => Skip,
    }
}

// All needles are ASCII. No match can cross a non-ASCII scalar, and the
// longest needle needs at most its length minus one byte from the prior part.
fn scan(cursor: Cursor, part: String, last: bool) -> Decision {
    use self::Decision::*;
    let Cursor {
        mut best,
        mut suffix,
    } = cursor;
    if !suffix.is_ascii()
        || suffix.len() >= FAILURE.len()
        || part.len() > 4096
        || (!last && part.is_empty())
    {
        return InvalidStep;
    }
    suffix.push_str(&part);
    if suffix.contains(FULL) {
        best = Best::OutputContainerFull;
    } else if !matches!(best, Best::OutputContainerFull) {
        let lower = suffix.to_ascii_lowercase();
        if lower.contains(FAILURE) {
            best = Best::ModuleFailure;
        } else if matches!(best, Best::None) && GATES.iter().any(|&gate| lower.contains(gate)) {
            best = Best::GovernanceGate;
        }
    }
    if !last {
        let tail = suffix
            .rsplit(|c: char| !c.is_ascii())
            .next()
            .unwrap_or_default();
        let start = tail.len().saturating_sub(FAILURE.len() - 1);
        return ReadText {
            cursor: Cursor {
                best,
                suffix: tail[start..].to_owned(),
            },
        };
    }
    let blocker_kind = match best {
        Best::OutputContainerFull => "output_container_full",
        Best::ModuleFailure => "module_failure",
        Best::GovernanceGate => "governance_gate",
        Best::None => return Skip,
    };
    Block {
        blocker_kind,
        detail: Detail::JoinedNotes,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Original {
            action: Original::Other,
        } => Skip,
        I::Original { .. } => ReadFactory,
        I::Result { before: None, .. } => Skip,
        I::Result {
            lane,
            original_id,
            before: Some(before),
            event,
        } => match event {
            Event::ActionRejected { action_id } => {
                if matches!(lane, Lane::Paged) && action_id != original_id {
                    InvalidStep
                } else if before.active_jobs != 0 {
                    Skip
                } else {
                    Classify
                }
            }
            Event::RecipeStarted { job_id } => {
                if matches!(lane, Lane::Paged) && job_id != original_id {
                    InvalidStep
                } else if matches!(before.status, Status::Blocked | Status::Paused) {
                    Resume {
                        job_id,
                        history: match lane {
                            Lane::Hot => History::Captured,
                            Lane::Paged => History::ReadOriginalFactory,
                        },
                    }
                } else {
                    Skip
                }
            }
            Event::Other {} => Skip,
        },
        I::Classify { reason } => classify(reason),
        I::Text { cursor, part, last } => scan(cursor, part, last),
    }
}

#[cfg(test)]
mod tests {
    use super::{FAILURE, FULL, GATES, Input, decide};
    use serde_json::{Value, json};

    fn run(input: Value) -> Value {
        let bytes = serde_cbor::to_vec(&input).unwrap();
        let request: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(request)).unwrap()
    }

    fn result(lane: &str, jobs: u16, status: &str, event: Value) -> Value {
        run(json!({
            "kind":"result","lane":lane,"original_id":3,
            "before":{"active_jobs":jobs,"status":status},"event":event
        }))
    }

    fn reason(row: Value) -> Value {
        run(json!({"kind":"classify","reason":row}))
    }

    fn notes(parts: &[&str]) -> Value {
        let mut out = reason(json!({"kind":"rule_denied"}));
        for (i, part) in parts.iter().enumerate() {
            assert_eq!(out["kind"], "read_text");
            out = run(json!({
                "kind":"text","cursor":out["cursor"],"part":part,"last":i + 1 == parts.len()
            }));
        }
        out
    }

    #[test]
    fn only_original_scheduling_enters_factory_read() {
        for action in ["schedule_recipe", "schedule_recipe_with_module", "other"] {
            let out = run(json!({"kind":"original","action":action}));
            let expected = if action == "other" {
                "skip"
            } else {
                "read_factory"
            };
            assert_eq!(out["kind"], expected);
        }
        let absent = run(json!({
            "kind":"result","lane":"paged","original_id":3,"before":null,
            "event":{"kind":"action_rejected","action_id":4}
        }));
        assert_eq!(absent["kind"], "skip");
    }

    #[test]
    fn active_factory_rejection_never_reads_notes() {
        let event = json!({"kind":"action_rejected","action_id":3});
        for lane in ["hot", "paged"] {
            assert_eq!(result(lane, 1, "idle", event.clone())["kind"], "skip");
            assert_eq!(result(lane, 0, "blocked", event.clone())["kind"], "classify");
            assert_eq!(result(lane, 0, "idle", json!({"kind":"other"}))["kind"], "skip");
        }
    }

    #[test]
    fn paged_checks_result_ids_before_status_and_activity() {
        let rejected = json!({"kind":"action_rejected","action_id":4});
        let started = json!({"kind":"recipe_started","job_id":4});
        assert_eq!(result("paged", 1, "idle", rejected.clone())["kind"], "invalid_step");
        assert_eq!(result("paged", 0, "idle", started.clone())["kind"], "invalid_step");
        assert_eq!(result("hot", 0, "idle", rejected)["kind"], "classify");
        assert_eq!(result("hot", 0, "paused", started)["job_id"], 4);
    }

    #[test]
    fn resume_binds_history_to_the_original_factory() {
        let start = json!({"kind":"recipe_started","job_id":3});
        for (lane, history) in [("hot", "captured"), ("paged", "read_original_factory")] {
            for status in ["idle", "running"] {
                assert_eq!(result(lane, 0, status, start.clone())["kind"], "skip");
            }
            for status in ["blocked", "paused"] {
                let out = result(lane, 1, status, start.clone());
                assert_eq!(out, json!({"kind":"resume","job_id":3,"history":history}));
            }
        }
    }

    #[test]
    fn shortage_preserves_raw_material_handle_without_repricing() {
        let out = reason(json!({
            "kind":"insufficient_material","material":u64::MAX,"requested":2,"available":-1
        }));
        assert_eq!(out["blocker_kind"], "material_shortage");
        assert_eq!(out["detail"]["prefix"], "material_shortage:");
        assert_eq!(out["detail"]["key"], u64::MAX);
    }

    #[test]
    fn electricity_depends_on_presence_not_positive_amount() {
        let deficits = |electricity: Option<i64>| {
            reason(json!({"kind":"insufficient_resources","electricity":electricity,"data":9}))
        };
        assert_eq!(deficits(None)["kind"], "skip");
        let single = |resource: &str| {
            reason(json!({
                "kind":"insufficient_resource","resource":resource,"requested":1,"available":0
            }))
        };
        assert_eq!(single("data")["kind"], "skip");
        assert_eq!(single("electricity"), deficits(Some(0)));
        assert_eq!(deficits(Some(-1))["detail"]["text"], "power_shortage:electricity");
    }

    #[test]
    fn each_ascii_split_finds_the_same_class() {
        for (needle, expected) in [(FAILURE, "module_failure"), (FULL, "output_container_full")] {
            for i in 1..needle.len() {
                let out = notes(&[&needle[..i], &needle[i..]]);
                assert_eq!(out["blocker_kind"], expected);
            }
        }
        for gate in GATES {
            let upper = gate.to_ascii_uppercase();
            assert_eq!(notes(&[&upper])["blocker_kind"], "governance_gate");
        }
    }

    #[test]
    fn higher_priority_can_arrive_last_or_first() {
        for parts in [[GATES[0], FAILURE, FULL], [FULL, FAILURE, GATES[0]]] {
            let out = notes(&parts);
            assert_eq!(out["blocker_kind"], "output_container_full");
            assert_eq!(out["detail"]["kind"], "joined_notes");
        }
        let out = notes(&["STAGE GATE DENIED | EcOnOmY ", "module evaluation failed"]);
        assert_eq!(out["blocker_kind"], "module_failure");
        assert_eq!(notes(&[FAILURE, GATES[0]])["blocker_kind"], "module_failure");
    }

    #[test]
    fn raw_prefix_is_case_sensitive_and_separators_are_not_erased() {
        for text in ["OUTPUT_CONTAINER_FULL:v1:", "stage gate | denied", ""] {
            assert_eq!(notes(&[text])["kind"], "skip");
        }
        let padding = "界".repeat(1300);
        let out = notes(&[&padding, "recipe ", "plan rej", "ected"]);
        assert_eq!(out["blocker_kind"], "governance_gate");
        assert_eq!(notes(&["recipe plan re", "界", "jected"])["kind"], "skip");
    }

    #[test]
    fn invalid_chunks_do_not_advance_the_cursor() {
        for (suffix, part) in [
            ("".to_owned(), "".to_owned()),
            (FAILURE.to_owned(), "x".to_owned()),
            (String::new(), "x".repeat(4097)),
        ] {
            let out = run(json!({
                "kind":"text","part":part,"last":false,"cursor":{"best":"none","suffix":suffix}
            }));
            assert_eq!(out["kind"], "invalid_step");
        }
    }

    #[test]
    fn no_implicit_absence_or_injected_verdict() {
        for row in [
            json!({"kind":"result","lane":"hot","original_id":3,"event":{"kind":"other"}}),
            json!({"kind":"classify","reason":{"kind":"insufficient_resources","data":5}}),
            json!({"kind":"original","action":"other","emit":true}),
        ] {
            assert!(serde_json::from_value::<Input>(row).is_err());
        }
    }
}
