//! Read-only DilemmaInboxView before the separate fleet pass. Bind one
//! verified audience and paid snapshot. The host resolves live ownership,
//! history completeness, scoped progress, receipts and exact string keys.
//! A failed read, guest call or InvalidStep aborts. Options grant no rights.
//!
//! After Audience keep native window, balance and owner authorization reads.
//! Visit scoped policies, then active_intent_unreplaced_bound_grants (already
//! bound and filtered by the host), then factories in original order. For
//! policy options read electricity (missing = 0), scan scoped grants to the
//! first live match, then reread agent presence. Reconcile bypasses all three.
//! Attach the original escalation record and scoped progress before Contract.
//! Use the exact prior_outcome_unknown string handle even for raw blockers.
//! Check coverage against ALL previously admitted cards, not just winners.
//!
//! After collection offer admitted cards in encounter order. Rows are their
//! zero-based ordinals. On CompareId provide consecutive 128-byte pages of
//! each original UTF-8 card ID at offset (last page may be shorter). Resume
//! only with this call's cursor. Never compare intern handles for ordering.
//! Retain count before truncation. Only the two winners enter fleet ranking.
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

type Key = u64;
const CRITICAL: i64 = 200_000;
const PAGE: usize = 128;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    PriorOutcomeUnknown,
    GrantOrControlRisk,
    GuardrailEscalated,
    OutputContainerOrDurabilityBlocked,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    PriorOutcomeUnknown,
    RemainingCapBelowMinQuantum,
    ElectricityFloorBreached,
    BatchPerJobExceeded,
    TransitLossExceeded,
    DurabilityBelowThreshold,
    GrantBudgetExhausted,
    GrantInvalidOrRevoked,
    InputBelowMinBatch,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Pending,
    OutcomeUnknown,
    Applied,
    RejectedNoEffect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Last {
    request: Key,
    disposition: Disposition,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Policy {
    Active {},
    PausedByOwner {},
    Completed {},
    Revoked {},
    Escalated {
        trigger: Trigger,
        cut: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        request: Option<Key>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    id: Key,
    revoked: bool,
    from: u64,
    until: u64,
    remaining: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Production {
    Idle,
    Running,
    Blocked,
    Paused,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Blocker {
    Existing { key: Key },
    DurabilityExhausted,
    FactoryProductionBlocked,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    ReconcileOriginalRequest,
    RenewOrExpandGrant,
    AdjustGuardrailOnce,
    SwitchToPowerOrMaintenancePrep,
    ClearOutputOrRepairFactory,
    HoldAndKeepSettledOutput,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    kind: OptionKind,
    creates_new_request_identity: bool,
    allowed: bool,
    recommended: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    priority: Priority,
    target: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    cut: Option<u64>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    ordinal: u64,
    card: Card,
}

impl Row {
    fn rank(self) -> (Priority, u64) {
        (self.card.priority, self.card.cut.unwrap_or(u64::MAX))
    }
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    total: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    first: Option<Row>,
    #[serde(deserialize_with = "Option::deserialize")]
    second: Option<Row>,
}

impl Selection {
    fn valid(self) -> bool {
        match (self.first, self.second) {
            (None, None) => self.total == 0,
            (Some(first), None) => self.total == 1 && first.ordinal == 0,
            (Some(a), Some(b)) => {
                a.ordinal != b.ordinal
                    && a.ordinal < self.total
                    && b.ordinal < self.total
                    && a.rank() <= b.rank()
            }
            _ => false,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    state: Selection,
    incoming: Card,
    second: bool,
    offset: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    bytes: Vec<u8>,
    last: bool,
}

impl Page {
    fn valid(&self) -> bool {
        self.bytes.len() == PAGE || (self.last && self.bytes.len() < PAGE)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Audience {
        #[serde(deserialize_with = "Option::deserialize")]
        caller: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        live_owner: Option<Key>,
    },
    Policy {
        policy: Policy,
        seq: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<Last>,
    },
    BoundGrant {
        bound: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Grant>,
    },
    PolicyOptions {
        priority: Priority,
        electricity: i64,
        remaining: u64,
        agent_present: bool,
    },
    GrantRisk {
        revoked: bool,
        now: u64,
        until: u64,
        remaining: u64,
    },
    Coverage {
        target: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Card>,
    },
    Factory {
        agent: Key,
        builder: Key,
        status: Production,
        durability: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        blocker: Option<Key>,
    },
    FactoryOptions {
        agent_present: bool,
    },
    Contract {
        card: Card,
        trigger: Key,
        unknown_trigger: Key,
        count: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        first: Option<Choice>,
        gap: bool,
        has_outputs: bool,
    },
    Start {},
    Offer {
        state: Selection,
        incoming: Card,
    },
    Id {
        cursor: Cursor,
        incoming: Page,
        incumbent: Page,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Empty,
    ReadWindow,
    Skip,
    Reconcile {
        priority: Priority,
        cut: u64,
        request: Option<Key>,
        derived: bool,
        options: [Choice; 1],
    },
    ReadElectricity {
        priority: Priority,
        trigger: Trigger,
        cut: u64,
    },
    NextGrant,
    ReadAgent {
        remaining: u64,
    },
    Options {
        options: Vec<Choice>,
    },
    CheckCoverage {
        priority: Priority,
        trigger: &'static str,
    },
    NextCard,
    ReadGrantProgress {
        options: [Choice; 2],
    },
    ReadFactoryProgress {
        priority: Priority,
        trigger: Blocker,
        observed: u64,
        threshold: u64,
    },
    Admit {
        card: Card,
    },
    Selected {
        state: Selection,
    },
    CompareId {
        cursor: Cursor,
        incumbent: u64,
    },
    InvalidStep,
}

fn choice(kind: OptionKind, creates: bool, allowed: bool, recommended: bool) -> Choice {
    Choice {
        kind,
        creates_new_request_identity: creates,
        allowed,
        recommended,
    }
}

fn hold(recommended: bool) -> Choice {
    choice(OptionKind::HoldAndKeepSettledOutput, false, true, recommended)
}

fn policy(policy: Policy, seq: u64, last: Option<Last>) -> Decision {
    use self::Decision::*;
    let reconcile = |cut, request, derived| Reconcile {
        priority: Priority::PriorOutcomeUnknown,
        cut,
        // A missing option key uses the native "unknown_request" literal.
        // Do not overwrite the original card's blocking_request_id with it.
        request,
        derived,
        options: [choice(OptionKind::ReconcileOriginalRequest, false, true, true)],
    };
    match policy {
        Policy::Escalated {
            trigger,
            cut,
            request,
        } => {
            let priority = match trigger {
                Trigger::PriorOutcomeUnknown => {
                    return reconcile(cut, request.or_else(|| last.map(|r| r.request)), false);
                }
                Trigger::GrantBudgetExhausted | Trigger::GrantInvalidOrRevoked => {
                    Priority::GrantOrControlRisk
                }
                Trigger::RemainingCapBelowMinQuantum
                | Trigger::ElectricityFloorBreached
                | Trigger::BatchPerJobExceeded
                | Trigger::TransitLossExceeded
                | Trigger::DurabilityBelowThreshold
                | Trigger::InputBelowMinBatch => Priority::GuardrailEscalated,
            };
            ReadElectricity {
                priority,
                trigger,
                cut,
            }
        }
        Policy::Active {} | Policy::PausedByOwner {} => match last {
            Some(Last {
                request,
                disposition: Disposition::OutcomeUnknown,
            }) => reconcile(seq, Some(request), true),
            _ => Skip,
        },
        _ => Skip,
    }
}

fn options(priority: Priority, electricity: i64, remaining: u64, present: bool) -> Decision {
    use self::OptionKind::*;
    let choices = match priority {
        Priority::GrantOrControlRisk => vec![
            choice(RenewOrExpandGrant, true, present, electricity > 0),
            hold(electricity <= 0),
        ],
        Priority::GuardrailEscalated => {
            let adjust = electricity > 0 && remaining > 0;
            vec![
                choice(AdjustGuardrailOnce, true, adjust, adjust),
                choice(SwitchToPowerOrMaintenancePrep, true, present, !adjust),
                hold(false),
            ]
        }
        _ => return Decision::InvalidStep,
    };
    Decision::Options { options: choices }
}

fn offer(
    mut state: Selection,
    incoming: Card,
    mut second: bool,
    mut resolved: Option<Ordering>,
) -> Decision {
    if !state.valid() || state.total == u64::MAX {
        return Decision::InvalidStep;
    }
    let row = Row {
        ordinal: state.total,
        card: incoming,
    };
    loop {
        let prior = if second { state.second } else { state.first };
        let before = match prior {
            None => true,
            Some(prior) => match resolved.take() {
                Some(order) => order == Ordering::Less,
                None => match row.rank().cmp(&prior.rank()) {
                    Ordering::Less => true,
                    Ordering::Greater => false,
                    Ordering::Equal => {
                        return Decision::CompareId {
                            cursor: Cursor {
                                state,
                                incoming,
                                second,
                                offset: 0,
                            },
                            incumbent: prior.ordinal,
                        };
                    }
                },
            },
        };
        if before {
            if second {
                state.second = Some(row);
            } else {
                state.second = state.first;
                state.first = Some(row);
            }
            break;
        }
        if second {
            break;
        }
        second = true;
    }
    state.total += 1;
    Decision::Selected { state }
}

fn compare(mut cursor: Cursor, incoming: Page, incumbent: Page) -> Decision {
    use self::Decision::*;
    let Cursor { state, second, .. } = cursor;
    let selected = if second { state.second } else { state.first };
    let Some(prior) = selected else {
        return InvalidStep;
    };
    let row = Row {
        ordinal: state.total,
        card: cursor.incoming,
    };
    if !state.valid()
        || state.total == u64::MAX
        || prior.rank() != row.rank()
        || !cursor.offset.is_multiple_of(PAGE as u64)
        || !incoming.valid()
        || !incumbent.valid()
    {
        return InvalidStep;
    }
    let order = incoming
        .bytes
        .cmp(&incumbent.bytes)
        .then_with(|| incumbent.last.cmp(&incoming.last));
    if order == Ordering::Equal && !incoming.last {
        let Some(offset) = cursor.offset.checked_add(PAGE as u64) else {
            return InvalidStep;
        };
        cursor.offset = offset;
        return CompareId {
            cursor,
            incumbent: prior.ordinal,
        };
    }
    offer(state, cursor.incoming, second, Some(order))
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;

    match input {
        I::Audience {
            caller: Some(caller),
            agent: Some(_),
            live_owner: Some(owner),
        } if caller == owner => ReadWindow,
        I::Audience { .. } => Empty,
        I::Policy {
            policy: row,
            seq,
            last,
        } => policy(row, seq, last),
        I::BoundGrant { bound, now, row } => match row {
            Some(g) if g.id == bound && !g.revoked && g.from <= now && now <= g.until => {
                ReadAgent {
                    remaining: g.remaining,
                }
            }
            Some(_) => NextGrant,
            None => ReadAgent { remaining: 0 },
        },
        I::PolicyOptions {
            priority,
            electricity,
            remaining,
            agent_present,
        } => options(priority, electricity, remaining, agent_present),
        I::GrantRisk {
            revoked,
            now,
            until,
            remaining,
        } => CheckCoverage {
            priority: Priority::GrantOrControlRisk,
            trigger: if revoked {
                "delegation_grant_revoked"
            } else if now > until {
                "delegation_grant_expired"
            } else if remaining == 0 {
                "delegation_grant_budget_exhausted"
            } else {
                return Skip;
            },
        },
        I::Coverage { target, row } => match row {
            Some(card)
                if card.priority == Priority::GrantOrControlRisk && card.target == target =>
            {
                Skip
            }
            Some(_) => NextCard,
            None => ReadGrantProgress {
                options: [
                    choice(OptionKind::RenewOrExpandGrant, true, true, true),
                    hold(false),
                ],
            },
        },
        I::Factory {
            agent,
            builder,
            status,
            durability,
            blocker,
        } => {
            let critical = durability <= CRITICAL;
            if agent != builder || (!matches!(status, Production::Blocked) && !critical) {
                return Skip;
            }
            let trigger = match blocker {
                Some(key) => Blocker::Existing { key },
                None if critical => Blocker::DurabilityExhausted,
                None => Blocker::FactoryProductionBlocked,
            };
            ReadFactoryProgress {
                priority: Priority::OutputContainerOrDurabilityBlocked,
                trigger,
                observed: durability.max(0) as u64,
                threshold: CRITICAL as u64,
            }
        }
        I::FactoryOptions { agent_present } => Options {
            options: vec![
                choice(
                    OptionKind::ClearOutputOrRepairFactory,
                    true,
                    agent_present,
                    true,
                ),
                hold(false),
            ],
        },
        I::Contract {
            card,
            trigger,
            unknown_trigger,
            count,
            first,
            gap,
            has_outputs,
        } => {
            let Some(first) = first else { return Skip };
            if !(1..=3).contains(&count) {
                return Skip;
            }
            if (card.priority == Priority::PriorOutcomeUnknown || trigger == unknown_trigger)
                && (count != 1
                    || !matches!(first.kind, OptionKind::ReconcileOriginalRequest)
                    || first.creates_new_request_identity)
            {
                return Skip;
            }
            if gap && has_outputs {
                return Skip;
            }
            Admit { card }
        }
        I::Start {} => Selected {
            state: Selection::default(),
        },
        I::Offer { state, incoming } => offer(state, incoming, false, None),
        I::Id {
            cursor,
            incoming,
            incumbent,
        } => compare(cursor, incoming, incumbent),
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, PAGE, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let input: Input = serde_cbor::from_slice(&bytes).unwrap();
        serde_json::to_value(decide(input)).unwrap()
    }

    #[test]
    fn empty_or_unverified_audience_cannot_open_the_window() {
        let check = |caller: Option<u64>, agent: Option<u64>, owner: Option<u64>| {
            run(json!({"kind":"audience","caller":caller,"agent":agent,"live_owner":owner}))
        };
        assert_eq!(check(None, Some(1), None)["kind"], "empty");
        assert_eq!(check(Some(1), None, Some(1))["kind"], "empty");
        assert_eq!(check(Some(1), Some(2), Some(2))["kind"], "empty");
        assert_eq!(check(Some(1), Some(2), Some(1))["kind"], "read_window");
    }

    #[test]
    fn only_active_or_paused_policies_derive_unknown_without_an_escalation() {
        let inspect = |policy: Value| {
            run(json!({"kind":"policy","policy":policy,"seq":7,
                "last":{"request":3,"disposition":"outcome_unknown"}}))
        };
        for status in ["revoked", "completed"] {
            assert_eq!(inspect(json!({"status":status}))["kind"], "skip");
        }
        for status in ["active", "paused_by_owner"] {
            let result = inspect(json!({"status":status}));
            assert_eq!(result["derived"], true);
            assert_eq!(result["request"], 3);
            assert_eq!(result["cut"], 7);
        }
        let record = inspect(json!({"status":"escalated","trigger":"prior_outcome_unknown",
            "cut":6,"request":4}));
        assert_eq!(record["cut"], 6);
        assert_eq!(record["request"], 4);
        assert_eq!(record["options"][0]["creates_new_request_identity"], false);
    }

    #[test]
    fn explicit_escalation_precedes_request_and_grant_options_need_agent_presence() {
        let inspect = |trigger: &str| {
            run(json!({"kind":"policy","seq":9,
                "last":{"request":3,"disposition":"outcome_unknown"},
                "policy":{"status":"escalated","trigger":trigger,"cut":8,"request":null}}))
        };
        assert_eq!(inspect("input_below_min_batch")["priority"], "guardrail_escalated");
        let risk = inspect("grant_invalid_or_revoked");
        assert_eq!(risk["priority"], "grant_or_control_risk");
        let result = run(json!({"kind":"policy_options","priority":risk["priority"],
            "agent_present":false,"electricity":0,"remaining":9}));
        assert_eq!(result["options"][0]["allowed"], false);
        assert_eq!(result["options"][1]["recommended"], true);
    }

    #[test]
    fn inclusive_live_bound_stops_even_when_budget_is_empty() {
        let lookup = |now: u64, id: u64, revoked: bool| {
            run(json!({"kind":"bound_grant","bound":4,"now":now,
                "row":{"id":id,"from":4,"until":9,"revoked":revoked,"remaining":0}}))
        };
        assert_eq!(lookup(3, 4, false)["kind"], "next_grant");
        assert_eq!(lookup(9, 5, false)["kind"], "next_grant");
        assert_eq!(lookup(4, 4, true)["kind"], "next_grant");
        assert_eq!(lookup(9, 4, false)["remaining"], 0);
        let adjust = |electricity: i64, remaining: u64| {
            run(json!({"kind":"policy_options","priority":"guardrail_escalated",
                "electricity":electricity,"remaining":remaining,"agent_present":true}))
        };
        assert_eq!(adjust(1, 0)["options"][1]["recommended"], true);
        assert_eq!(adjust(0, 1)["options"][0]["allowed"], false);
        assert_eq!(adjust(1, 1)["options"][0]["allowed"], true);
    }

    #[test]
    fn grant_revocation_precedes_expiry_then_exhaustion() {
        let risk = |revoked: bool, now: u64, remaining: u64| {
            run(json!({"kind":"grant_risk","revoked":revoked,"now":now,
                "until":4,"remaining":remaining}))
        };
        assert_eq!(risk(true, 5, 0)["trigger"], "delegation_grant_revoked");
        assert_eq!(risk(false, 5, 0)["trigger"], "delegation_grant_expired");
        assert_eq!(risk(false, 4, 0)["trigger"], "delegation_grant_budget_exhausted");
        assert_eq!(risk(false, 4, 1)["kind"], "skip");
    }

    #[test]
    fn only_prior_risk_cards_for_this_object_suppress_a_grant() {
        let seen = |target: u64, priority: &str| {
            run(json!({"kind":"coverage","target":5,
                "row":{"priority":priority,"target":target,"cut":null}}))
        };
        assert_eq!(seen(5, "guardrail_escalated")["kind"], "next_card");
        assert_eq!(seen(6, "grant_or_control_risk")["kind"], "next_card");
        assert_eq!(seen(5, "grant_or_control_risk")["kind"], "skip");
    }

    #[test]
    fn builder_and_status_gate_even_a_saved_blocker() {
        let check = |builder: u64, status: &str, durability: i64, blocker: Option<u64>| {
            run(json!({"kind":"factory","agent":1,"builder":builder,
                "status":status,"durability":durability,"blocker":blocker}))
        };
        assert_eq!(check(2, "blocked", 0, Some(1))["kind"], "skip");
        assert_eq!(check(1, "paused", 200001, Some(1))["kind"], "skip");
        let critical = check(1, "running", 200000, None);
        assert_eq!(critical["trigger"]["kind"], "durability_exhausted");
        let blocked = check(1, "blocked", 200001, None);
        assert_eq!(blocked["trigger"]["kind"], "factory_production_blocked");
        let raw = check(1, "blocked", -1, Some(0));
        assert_eq!(raw["trigger"]["key"], 0);
        assert_eq!(raw["observed"], 0);
    }

    #[test]
    fn contract_applies_to_raw_trigger_and_rejects_gap_yields() {
        let mut action = json!({"kind":"contract","card":{
            "target":2,"priority":"output_container_or_durability_blocked","cut":null},
            "trigger":4,"unknown_trigger":4,"gap":false,"has_outputs":false,"count":1,
            "first":{"kind":"reconcile_original_request","recommended":true,
                "allowed":true,"creates_new_request_identity":false}});
        assert_eq!(run(action.clone())["kind"], "admit");
        action["first"]["creates_new_request_identity"] = json!(true);
        assert_eq!(run(action.clone())["kind"], "skip");
        action["trigger"] = json!(5);
        for count in [0, 4] {
            action["count"] = json!(count);
            assert_eq!(run(action.clone())["kind"], "skip");
        }
        action["count"] = json!(2);
        action["gap"] = json!(true);
        assert_eq!(run(action.clone())["kind"], "admit");
        action["has_outputs"] = json!(true);
        assert_eq!(run(action)["kind"], "skip");
    }

    fn offer(selected: &Value, cut: Option<u64>) -> Value {
        run(json!({"kind":"offer","state":selected["state"],
            "incoming":{"priority":"guardrail_escalated","cut":cut,"target":1}}))
    }

    fn compare(result: &Value, incoming: &[u8], incumbent: &[u8], last: bool) -> Value {
        run(json!({"kind":"id","cursor":result["cursor"],
            "incoming":{"bytes":incoming,"last":last},
            "incumbent":{"bytes":incumbent,"last":last}}))
    }

    #[test]
    fn equal_ids_stay_in_encounter_order_and_all_ties_count() {
        let first = offer(&run(json!({"kind":"start"})), None);
        let collision = offer(&first, Some(u64::MAX));
        let two = compare(&collision, b"a", b"a", true);
        let again = offer(&two, None);
        let last = compare(&again, b"a", b"a", true);
        assert_eq!(last["incumbent"], 1);
        let end = compare(&last, b"a", b"a", true);
        assert_eq!(end["state"]["total"], 3);
        assert_eq!(end["state"]["first"]["ordinal"], 0);
        assert_eq!(end["state"]["second"]["ordinal"], 1);
    }

    #[test]
    fn raw_ids_continue_across_byte_pages_and_earlier_cut_preempts_both() {
        let first = offer(&run(json!({"kind":"start"})), Some(2));
        let tied = offer(&first, Some(2));
        let prefix = [b'x'; PAGE];
        let more = compare(&tied, &prefix, &prefix, false);
        assert_eq!(more["cursor"]["offset"], PAGE);
        let two = compare(&more, b"a", b"z", true);
        assert_eq!(two["state"]["first"]["ordinal"], 1);
        let three = offer(&two, Some(1));
        assert_eq!(three["state"]["first"]["ordinal"], 2);
        assert_eq!(three["state"]["second"]["ordinal"], 1);
    }

    #[test]
    fn malformed_pages_missing_nulls_and_extra_authority_are_rejected() {
        let first = offer(&run(json!({"kind":"start"})), Some(2));
        let tied = offer(&first, Some(2));
        assert_eq!(compare(&tied, b"x", b"x", false)["kind"], "invalid_step");
        for bad in [
            json!({"kind":"start","publish":true}),
            json!({"kind":"coverage","target":1}),
        ] {
            assert!(serde_json::from_value::<Input>(bad).is_err());
        }
    }
}
