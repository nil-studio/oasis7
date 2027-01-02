//! Private HarvestUnpackHeaderV1 projection over already verified receipts.
//! Pin every step to one audience, snapshot, dispatch slice and cursor.
//! The host enforces owner access before Audience. Never disclose an owner
//! summary on denial. Safety mirrors the separate pure helper's defensive
//! ordering for lost control and cannot grant access or issue rewards.
//!
//! Use the original optional acknowledgment, not the inbox's zero default.
//! Keep the existing recipe, subsurface and relief selection upstream. Feed
//! dispatches_since_ack, never lifetime totals. For each dispatch in order:
//! Stack per row, read the exact untrimmed kind only on ReadTotal, then Add.
//! Store even a zero subtotal. Append raw receipt references, then Dispatch
//! with the primary pivot and numeric credit (no localized summary).
//!
//! After ReadTotals visit the host's map in raw string order through Total.
//! Then trim each reference separately via contiguous UTF-8 pieces starting
//! at a null cursor. Retain exactly the returned half-open byte range. Visit
//! retained strings in lexical order through Reference, starting with null
//! previous and zero count. Keys are injective byte-identity handles, never
//! sort keys. No dispatch, amount, relief or credit is deduplicated by ID.
//!
//! Only after aggregation run Safety. First takes the first row selected by
//! agent.dilemma_selection after the host's fleet pass. Use its ordinal to
//! read the original trigger only on ReadTrigger. Bind Finish to this order,
//! the final state and the kept rows. Host retains localization, storage,
//! metering and ordering. Abort on InvalidStep or any read or call failure.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    CompleteSinceAck,
    SnapshotFallbackWithGap,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pivot {
    SubsurfacePocketRevealed,
    CrisisWindowWeathered,
    BeaconReliefFulfilled,
    GuardrailSavedAsset,
    BackpressureOrDurabilityPivot,
    SteadyBatchCompleted,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credit {
    preserved_electricity_units: u64,
    avoided_durability_loss_ppm: u32,
    avoided_transit_loss_units: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fold {
    ack: u64,
    window: Window,
    relief: u64,
    dispatches: u64,
    remaining: u64,
    revealed: u64,
    electricity: u64,
    durability: u32,
    transit: u64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    offset: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    start: Option<u64>,
    end: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    PriorOutcomeUnknown,
    GrantOrControlRisk,
    GuardrailEscalated,
    OutputContainerOrDurabilityBlocked,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    priority: Priority,
    #[serde(rename = "target")]
    _target: Key,
    #[serde(rename = "cut", deserialize_with = "Option::deserialize")]
    _cut: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    ordinal: u64,
    card: Card,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    TopHarvestFirst,
    DeferredBehindSafetyReconciliation,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OrderingResult {
    Order {
        display_priority: Placement,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Audience {
        authorized_owner: bool,
    },
    Begin {
        #[serde(deserialize_with = "Option::deserialize")]
        ack: Option<u64>,
        window: Window,
        dispatches: u64,
        relief: u64,
    },
    Stack {
        key: Key,
        amount: i64,
    },
    Add {
        key: Key,
        prior: i64,
        amount: i64,
    },
    Dispatch {
        state: Fold,
        pivot: Pivot,
        #[serde(deserialize_with = "Option::deserialize")]
        credit: Option<Credit>,
    },
    Total {
        key: Key,
        amount: i64,
    },
    Trim {
        #[serde(deserialize_with = "Option::deserialize")]
        cursor: Option<Cursor>,
        part: String,
        last: bool,
    },
    Reference {
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<Key>,
        count: u64,
        key: Key,
    },
    Safety {
        authorized_owner: bool,
    },
    First {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Row>,
    },
    Trigger {
        trigger: Key,
        unknown_trigger: Key,
    },
    Finish {
        state: Fold,
        receipt_count: u64,
        result: OrderingResult,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Hidden,
    ReadWindow,
    ReadDispatch {
        state: Fold,
    },
    ReadTotals {
        state: Fold,
    },
    SkipStack,
    ReadTotal {
        key: Key,
        amount: i64,
    },
    Store {
        key: Key,
        amount: i64,
    },
    KeepStack {
        key: Key,
        amount: i64,
    },
    ContinueTrim {
        cursor: Cursor,
    },
    DropReference,
    RetainRange {
        start: u64,
        end: u64,
    },
    ReferenceStep {
        previous: Key,
        count: u64,
        keep: bool,
    },
    ReadFirst,
    ReadTrigger {
        ordinal: u64,
    },
    Order {
        display_priority: Placement,
    },
    Header {
        display_priority: Placement,
        yielded_to_safety_reconciliation: bool,
        window_completeness: Window,
        last_acknowledged_seq: u64,
        revealed_subsurface_count: u64,
        relief_beacon_ack_count: u64,
        total_preserved_electricity_units: u64,
        total_avoided_durability_loss_ppm: u32,
        total_avoided_transit_loss_units: u64,
        receipt_count: u64,
        headline: &'static str,
        issues_ledger_reward: bool,
    },
    InvalidStep,
}

impl Fold {
    fn valid(&self) -> bool {
        if self.dispatches == 0 {
            return self.remaining == 0
                && matches!(self.window, Window::CompleteSinceAck)
                && self.relief != 0
                && self.revealed == 0
                && self.electricity == 0
                && self.durability == 0
                && self.transit == 0;
        }
        self.remaining <= self.dispatches && self.revealed <= self.dispatches - self.remaining
    }
}

fn advance(state: Fold) -> Decision {
    if state.remaining == 0 {
        Decision::ReadTotals { state }
    } else {
        Decision::ReadDispatch { state }
    }
}

fn trim(cursor: Option<Cursor>, part: &str, last: bool) -> Decision {
    use self::Decision::*;
    let mut cursor = cursor.unwrap_or_default();
    let valid = match cursor.start {
        None => cursor.end == 0,
        Some(start) => start < cursor.end && cursor.end <= cursor.offset,
    };
    if !valid || part.len() > 4096 || (!last && part.is_empty()) {
        return InvalidStep;
    }
    let Some(next) = cursor.offset.checked_add(part.len() as u64) else {
        return InvalidStep;
    };
    let leading = part.len() - part.trim_start().len();
    if leading < part.len() {
        cursor.start.get_or_insert(cursor.offset + leading as u64);
        cursor.end = cursor.offset + part.trim_end().len() as u64;
    }
    cursor.offset = next;
    if !last {
        return ContinueTrim { cursor };
    }
    match cursor.start {
        None => DropReference,
        Some(start) => RetainRange {
            start,
            end: cursor.end,
        },
    }
}

fn order(defer: bool) -> Decision {
    Decision::Order {
        display_priority: if defer {
            Placement::DeferredBehindSafetyReconciliation
        } else {
            Placement::TopHarvestFirst
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;

    match input {
        I::Audience {
            authorized_owner: false,
        } => Hidden,
        I::Audience {
            authorized_owner: true,
        } => ReadWindow,
        I::Begin { ack: None, .. } => Hidden,
        I::Begin {
            ack: Some(ack),
            window,
            dispatches,
            relief,
        } => {
            let gap = matches!(window, Window::SnapshotFallbackWithGap);
            if dispatches == 0 && (gap || relief == 0) {
                return Hidden;
            }
            advance(Fold {
                ack,
                window,
                relief,
                dispatches,
                remaining: dispatches,
                revealed: 0,
                electricity: 0,
                durability: 0,
                transit: 0,
            })
        }
        I::Stack { amount: 0, .. } | I::Total { amount: 0, .. } => SkipStack,
        I::Stack { key, amount } => ReadTotal { key, amount },
        I::Add { amount: 0, .. } => InvalidStep,
        I::Add { key, prior, amount } => Store {
            key,
            amount: prior.saturating_add(amount),
        },
        I::Dispatch {
            mut state,
            pivot,
            credit,
        } => {
            if !state.valid() || state.remaining == 0 {
                return InvalidStep;
            }
            if matches!(pivot, Pivot::SubsurfacePocketRevealed) {
                state.revealed = state.revealed.saturating_add(1);
            }
            if let Some(c) = credit {
                state.electricity = state.electricity.saturating_add(c.preserved_electricity_units);
                state.durability = state.durability.saturating_add(c.avoided_durability_loss_ppm);
                state.transit = state.transit.saturating_add(c.avoided_transit_loss_units);
            }
            state.remaining -= 1;
            advance(state)
        }
        I::Total { key, amount } => KeepStack { key, amount },
        I::Trim { cursor, part, last } => trim(cursor, &part, last),
        I::Reference {
            previous,
            count,
            key,
        } => {
            if previous.is_none() != (count == 0) {
                return InvalidStep;
            }
            let keep = previous != Some(key);
            let Some(count) = count.checked_add(u64::from(keep)) else {
                return InvalidStep;
            };
            ReferenceStep {
                previous: key,
                count,
                keep,
            }
        }
        I::Safety {
            authorized_owner: false,
        } => order(true),
        I::Safety {
            authorized_owner: true,
        } => ReadFirst,
        I::First { row: None } => order(false),
        I::First { row: Some(row) } => match row.card.priority {
            Priority::PriorOutcomeUnknown | Priority::GrantOrControlRisk => order(true),
            _ => ReadTrigger { ordinal: row.ordinal },
        },
        I::Trigger {
            trigger,
            unknown_trigger,
        } => order(trigger == unknown_trigger),
        I::Finish {
            state,
            receipt_count,
            result,
        } => {
            if !state.valid()
                || state.remaining != 0
                || (state.dispatches == 0 && receipt_count != 0)
            {
                return InvalidStep;
            }
            let OrderingResult::Order { display_priority } = result;
            let deferred = matches!(
                display_priority,
                Placement::DeferredBehindSafetyReconciliation
            );
            let headline = match (deferred, state.window) {
                (true, _) => "deferred",
                (false, Window::SnapshotFallbackWithGap) => "partial",
                (false, Window::CompleteSinceAck) => "complete",
            };
            Header {
                display_priority,
                yielded_to_safety_reconciliation: deferred,
                window_completeness: state.window,
                last_acknowledged_seq: state.ack,
                revealed_subsurface_count: state.revealed,
                relief_beacon_ack_count: state.relief,
                total_preserved_electricity_units: state.electricity,
                total_avoided_durability_loss_ppm: state.durability,
                total_avoided_transit_loss_units: state.transit,
                receipt_count,
                headline,
                issues_ledger_reward: false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    const GAP: &str = "snapshot_fallback_with_gap";
    const FULL: &str = "complete_since_ack";
    const DEFERRED: &str = "deferred_behind_safety_reconciliation";

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let input: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(input)).unwrap()
    }

    fn begin(window: &str, n: u64, relief: u64) -> Value {
        run(json!({"kind":"begin","ack":0,"window":window,"dispatches":n,"relief":relief}))
    }

    fn finish(step: &Value, order: &Value) -> Value {
        run(json!({"kind":"finish","state":step["state"],"receipt_count":0,"result":order}))
    }

    #[test]
    fn owner_denial_hides_the_view_but_the_pure_safety_guard_only_defers() {
        let denied = run(json!({"kind":"audience","authorized_owner":false}));
        assert_eq!(denied, json!({"kind":"hidden"}));
        let lost = run(json!({"kind":"safety","authorized_owner":false}));
        assert_eq!(lost["display_priority"], DEFERRED);
        let allowed = run(json!({"kind":"safety","authorized_owner":true}));
        assert_eq!(allowed["kind"], "read_first");
    }

    #[test]
    fn missing_cursor_never_defaults_to_zero() {
        let cold = run(json!({
            "kind":"begin","ack":null,"window":FULL,"dispatches":1,"relief":2
        }));
        assert_eq!(cold["kind"], "hidden");
        assert_eq!(begin(FULL, 1, 2)["state"]["ack"], 0);
    }

    #[test]
    fn relief_can_stand_alone_only_in_a_complete_window() {
        assert_eq!(begin(FULL, 0, 0)["kind"], "hidden");
        assert_eq!(begin(GAP, 0, 1)["kind"], "hidden");
        assert_eq!(begin(GAP, 1, 0)["kind"], "read_dispatch");
        let order = run(json!({"kind":"first","row":null}));
        let header = finish(&begin(FULL, 0, 1), &order);
        assert_eq!(header["headline"], "complete");
        assert_eq!(header["relief_beacon_ack_count"], 1);
        assert_eq!(header["issues_ledger_reward"], false);
    }

    #[test]
    fn stack_saturation_is_per_addition_in_encounter_order() {
        let add = |prior: i64, amount: i64| {
            run(json!({"kind":"add","key":8,"prior":prior,"amount":amount}))["amount"]
                .as_i64()
                .unwrap()
        };
        assert_eq!(add(add(i64::MAX, 1), -1), i64::MAX - 1);
        assert_eq!(add(add(i64::MIN, -1), 1), i64::MIN + 1);
        assert_eq!(add(4, -4), 0);
        for kind in ["stack", "total"] {
            let zero = run(json!({"kind":kind,"key":8,"amount":0}));
            assert_eq!(zero["kind"], "skip_stack");
        }
        let debt = run(json!({"kind":"total","key":8,"amount":-2}));
        assert_eq!(debt, json!({"kind":"keep_stack","key":8,"amount":-2}));
    }

    #[test]
    fn credits_saturate_independently_and_only_the_primary_reveal_counts() {
        let mut step = begin(GAP, 2, 0);
        for pivot in ["subsurface_pocket_revealed", "beacon_relief_fulfilled"] {
            step = run(json!({
                "kind":"dispatch","state":step["state"],"pivot":pivot,
                "credit":{"preserved_electricity_units":u64::MAX,
                    "avoided_durability_loss_ppm":u32::MAX,"avoided_transit_loss_units":3}
            }));
        }
        let top = run(json!({"kind":"first","row":null}));
        let header = finish(&step, &top);
        assert_eq!(header["total_preserved_electricity_units"], u64::MAX);
        assert_eq!(header["total_avoided_durability_loss_ppm"], u32::MAX);
        assert_eq!(header["total_avoided_transit_loss_units"], 6);
        assert_eq!(header["revealed_subsurface_count"], 1);
        assert_eq!(header["headline"], "partial");
        let lost = run(json!({"kind":"safety","authorized_owner":false}));
        assert_eq!(finish(&step, &lost)["headline"], "deferred");
    }

    #[test]
    fn unicode_trim_retains_interior_spaces_across_pages_in_bytes() {
        let a = run(json!({"kind":"trim","cursor":null,"part":"　甲 ","last":false}));
        let b = run(json!({"kind":"trim","cursor":a["cursor"],"part":" ","last":false}));
        let c = run(json!({"kind":"trim","cursor":b["cursor"],"part":"乙　","last":true}));
        assert_eq!(c, json!({"kind":"retain_range","start":3,"end":11}));
        let blank = run(json!({"kind":"trim","cursor":null,"part":"　 ","last":true}));
        assert_eq!(blank["kind"], "drop_reference");
    }

    #[test]
    fn sorted_references_dedup_by_identity_not_handle_order() {
        let mut step = json!({"previous":null,"count":0});
        for (key, keep) in [(9, true), (9, false), (1, true)] {
            step = run(json!({
                "kind":"reference","previous":step["previous"],"count":step["count"],"key":key
            }));
            assert_eq!(step["keep"], keep);
        }
        assert_eq!(step["count"], 2);
    }

    #[test]
    fn first_risk_short_circuits_and_other_priorities_lookup_exact_trigger() {
        let first = |priority: &str| {
            run(json!({"kind":"first","row":{"ordinal":7,
                "card":{"priority":priority,"cut":null,"target":3}}}))
        };
        for risk in ["prior_outcome_unknown", "grant_or_control_risk"] {
            assert_eq!(first(risk)["display_priority"], DEFERRED);
        }
        assert_eq!(first("guardrail_escalated")["ordinal"], 7);
        let trigger = |key: u64| run(json!({"kind":"trigger","trigger":key,"unknown_trigger":2}));
        assert_eq!(trigger(2)["display_priority"], DEFERRED);
        assert_eq!(trigger(1)["display_priority"], "top_harvest_first");
    }

    #[test]
    fn unfinished_or_overrun_dispatch_is_invalid() {
        let top = run(json!({"kind":"first","row":null}));
        assert_eq!(finish(&begin(FULL, 1, 0), &top)["kind"], "invalid_step");
        let row = run(json!({
            "kind":"dispatch","state":begin(FULL,0,1)["state"],
            "pivot":"steady_batch_completed","credit":null
        }));
        assert_eq!(row["kind"], "invalid_step");
    }

    #[test]
    fn missing_nulls_authority_injection_and_unbounded_parts_fail_closed() {
        for bad in [
            json!({"kind":"begin","window":FULL,"dispatches":1,"relief":0}),
            json!({"kind":"first","row":null,"issue_reward":true}),
        ] {
            assert!(serde_json::from_value::<Input>(bad).is_err());
        }
        let part = "a".repeat(4097);
        let trim = run(json!({"kind":"trim","cursor":null,"part":part,"last":true}));
        assert_eq!(trim["kind"], "invalid_step");
    }
}
