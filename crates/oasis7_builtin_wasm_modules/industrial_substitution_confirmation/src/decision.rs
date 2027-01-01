//! Preview, Confirm and PublishAuthority. The host binds one read prefix,
//! actor, clock, signed intent and full typed rows. Keys intern equality of
//! exact values, including full refs and previews, never digest equality
//! alone. Follow native BTree order, preserving blockers and raw receipts.
//! Qualification, finality, canonical hashes, original byte charges, record
//! funding, limits on the wire and atomic publication stay with the owner.
//! Propagate control failures. Only candidate domain errors become blockers.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Key = u64;
const LIMIT: &str = "substitution_confirmation_limit";
const STALE: &str = "stale_candidate";
const SET: &str = "substitution_incomplete_authority_set";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    reference: Key,
    owner: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Candidate {
    Ready { key: Key, recheck: u64 },
    Blocked { diagnostic: Key },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Record {
    Authority,
    Decision,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Preview and historical reconstruction after reference qualification.
    Root {
        actor: Key,
        requested: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Root>,
    },
    Binding {
        frozen: Key,
        current: Key,
    },
    Slot {
        present: bool,
    },
    Authority {
        actor: Key,
        root: Key,
        slot: Key,
        row_owner: Key,
        row_root: Key,
        row_slot: Key,
    },
    // Carry every selected reference once in the original Ord order.
    // Oversized sets use the first 33 unique expected or 33 raw supplied.
    References {
        expected: Vec<Key>,
        supplied: Vec<Key>,
    },
    // One industrial.substitution_candidate outcome per ordered reference.
    // Keep the last error even when some candidates were available.
    Outcomes {
        count: u64,
        rows: Vec<Candidate>,
    },
    // Read the pinned profile even when candidates exist. If rules are
    // empty, hash failure in this particular native probe counts as false.
    Profile {
        empty_rules: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        computed: Option<Key>,
        pinned: Key,
        available: bool,
    },
    Lot {
        owner: Key,
        actor: Key,
        remaining: u64,
        material: Key,
        slot_material: Key,
    },
    OtherRecipe {
        root: Key,
        other: Key,
        owner: Key,
        actor: Key,
        factory: Key,
        other_factory: Key,
        work: u64,
        first_sink: bool,
    },
    Unavailable {
        no_rules: bool,
        count: u64,
        source: bool,
        recipe: bool,
        now: u64,
    },
    // Digest the preview while its digest is empty, then measure with it.
    Encoded {
        bytes: u64,
    },
    Historical {
        supplied: Key,
        reconstructed: Key,
        evaluated_at: u64,
        now: u64,
    },
    Select {
        requested_digest: Key,
        // Pairs of (candidate digest, authority ref) in successful order.
        candidates: Vec<(Key, Key)>,
    },
    // Re-evaluate only the selected row at now. Its errors propagate.
    Current {
        selected: Key,
        reevaluated: Key,
        until: u64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        planned: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        native: Option<u64>,
        maximum_source: u64,
        power: u64,
        maximum_power: u64,
    },
    // One lookup per cost in key order; None means absent limit.
    Cost {
        amount: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        maximum: Option<u64>,
    },
    Cutover {
        #[serde(deserialize_with = "Option::deserialize")]
        intent: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate: Option<Key>,
        equivalent: bool,
        exact_conversion: bool,
    },
    // Only after finality verification and substitution_candidate's
    // risk_header, risk and risk_end sequence returns risk_valid.
    Publish {
        owner: Key,
        actor: Key,
        until: u64,
        now: u64,
        cost_count: u64,
    },
    Existing {
        record: Record,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<Key>,
        next: Key,
        count: u64,
    },
    // Reader projection uses storage IDs for settlements and terminal use,
    // and plan domain keys from retained decisions for conversion domains.
    Owner {
        owner: Key,
        reader: Key,
    },
    Related {
        outer: Key,
        retained: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidCursor,
    Denied { reason: &'static str },
    ReadBinding,
    ReadSlot,
    ScanAuthorities,
    Include,
    Skip,
    Evaluate { references: Vec<Key> },
    ReadProfile {
        candidates: Vec<Key>,
        blocker: Option<Key>,
        missing_authority: bool,
        next_recheck: Option<u64>,
    },
    Available { next_action: &'static str },
    ScanLots { no_rules: bool },
    Possible,
    Unavailable {
        status: &'static str,
        clear_blocker: bool,
        next_action: &'static str,
        next_recheck: u64,
    },
    Preview,
    SelectDigest,
    EvaluateCurrent { reference: Key },
    ReadCosts,
    NextCost,
    DeriveDecision,
    ReadAuthority,
    Replay,
    InsertAuthority,
    RecordReceiptThenInsert,
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn references(expected: Vec<Key>, supplied: Vec<Key>) -> Decision {
    if expected.len() > 32 || supplied.len() > 32 {
        return deny(SET);
    }
    let keys: BTreeSet<_> = expected.iter().copied().collect();
    if keys.len() != expected.len() {
        return Decision::InvalidCursor;
    }
    if !supplied.is_empty()
        && (supplied.len() != keys.len() || supplied.into_iter().collect::<BTreeSet<_>>() != keys)
    {
        return deny(SET);
    }
    Decision::Evaluate { references: expected }
}

fn outcomes(count: u64, rows: Vec<Candidate>) -> Decision {
    if count > 32 || count != rows.len() as u64 {
        return Decision::InvalidCursor;
    }
    let mut candidates = Vec::new();
    let mut blocker = None;
    let mut next_recheck = None;
    for row in rows {
        match row {
            Candidate::Ready { key, recheck } => {
                candidates.push(key);
                next_recheck = Some(next_recheck.map_or(recheck, |old: u64| old.min(recheck)));
            }
            Candidate::Blocked { diagnostic } => blocker = Some(diagnostic),
        }
    }
    Decision::ReadProfile {
        candidates,
        blocker,
        missing_authority: count == 0,
        next_recheck,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Root { actor, requested, row } => {
            if row.is_some_and(|r| r.reference == requested && r.owner == actor) {
                ReadBinding
            } else {
                deny("substitution_root_missing_or_unauthorized")
            }
        }
        I::Binding { frozen, current } if frozen == current => ReadSlot,
        I::Binding { .. } => deny("substitution_root_owner_stale"),
        I::Slot { present: false } => deny("substitution_slot_missing"),
        I::Slot { present: true } => ScanAuthorities,
        I::Authority { actor, root, slot, row_owner, row_root, row_slot } => {
            if root == row_root && slot == row_slot && actor == row_owner { Include } else { Skip }
        }
        I::References { expected, supplied } => references(expected, supplied),
        I::Outcomes { count, rows } => outcomes(count, rows),
        I::Profile { empty_rules, computed, pinned, available } => {
            if available {
                Available { next_action: "explicit_confirmation" }
            } else {
                ScanLots { no_rules: empty_rules && computed == Some(pinned) }
            }
        }
        I::Lot { owner, actor, remaining, material, slot_material } => {
            if owner == actor && remaining > 0 && material == slot_material { Possible } else { Skip }
        }
        I::OtherRecipe { root, other, owner, actor, factory, other_factory, work, first_sink } => {
            if root != other && actor == owner && factory == other_factory && work == 0 && !first_sink {
                Possible
            } else {
                Skip
            }
        }
        I::Unavailable { no_rules, count, source, recipe, now } => {
            let absent = no_rules && count == 0 && !source && !recipe;
            Unavailable {
                status: if absent { "no_legal_substitute" } else { "unknown" },
                clear_blocker: absent,
                next_action: "resolve_blocker",
                next_recheck: now,
            }
        }
        I::Encoded { bytes } if bytes > 48 * 1024 => deny("substitution_preview_capacity_exceeded"),
        I::Encoded { .. } => Preview,
        I::Historical { supplied, reconstructed, evaluated_at, now } => {
            if supplied == reconstructed && evaluated_at <= now { SelectDigest } else { deny(STALE) }
        }
        I::Select { requested_digest, candidates } => {
            if candidates.len() > 32 {
                return InvalidCursor;
            }
            candidates.into_iter()
                .find(|(digest, _)| *digest == requested_digest)
                .map_or_else(|| deny(STALE), |(_, reference)| EvaluateCurrent { reference })
        }
        I::Current {
            selected, reevaluated, until, now, planned, native, maximum_source, power, maximum_power,
        } => {
            if selected != reevaluated {
                deny(STALE)
            } else if until < now || planned.or(native).unwrap_or(0) > maximum_source || power > maximum_power {
                deny(LIMIT)
            } else {
                ReadCosts
            }
        }
        I::Cost { amount, maximum } => {
            if maximum.is_some_and(|cap| amount <= cap) { NextCost } else { deny(LIMIT) }
        }
        I::Cutover { intent, candidate, equivalent, exact_conversion } => {
            if intent.is_some() && intent != candidate {
                deny("substitution_cutover_plan_stale")
            } else if !equivalent && exact_conversion && (candidate.is_none() || intent != candidate) {
                deny("causal_change_requires_cutover")
            } else {
                DeriveDecision
            }
        }
        I::Publish { owner, actor, until, now, cost_count } => {
            if owner != actor || until < now || cost_count > 32 {
                deny("substitution_authority_invalid")
            } else {
                ReadAuthority
            }
        }
        I::Existing { record, prior, next, count } => {
            match (record, prior) {
                (_, Some(old)) if old == next => Replay,
                (Record::Authority, Some(_)) => deny("substitution_authority_conflict"),
                (Record::Decision, Some(_)) => deny("idempotency_conflict"),
                (Record::Authority, None) if count >= 4096 => deny("substitution_authority_capacity_exceeded"),
                (Record::Decision, None) if count >= 16384 => deny("substitution_decision_capacity_exceeded"),
                (Record::Authority, None) => InsertAuthority,
                (Record::Decision, None) => RecordReceiptThenInsert,
            }
        }
        I::Owner { owner, reader } if owner == reader => Include,
        I::Related { outer, retained } if outer == retained => Include,
        I::Owner { .. } | I::Related { .. } => Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, *};

    #[test]
    fn authority_set_must_be_complete_without_duplicates_when_specified() {
        for supplied in [vec![], vec![1, 3]] {
            assert_eq!(references(vec![3, 1], supplied), Evaluate { references: vec![3, 1] });
        }
        for supplied in [vec![3], vec![3, 3], vec![1, 2], vec![3, 1, 1]] {
            assert_eq!(references(vec![3, 1], supplied), deny(SET));
        }
        assert_eq!(references((0..33).collect(), vec![]), deny(SET));
    }

    #[test]
    fn retain_order_minimum_recheck_and_last_blocker_even_on_success() {
        let rows = vec![
            Candidate::Blocked { diagnostic: 3 },
            Candidate::Ready { key: 9, recheck: 8 },
            Candidate::Ready { key: 1, recheck: 5 },
            Candidate::Blocked { diagnostic: 7 },
        ];
        assert_eq!(outcomes(3, vec![]), InvalidCursor);
        assert_eq!(outcomes(4, rows), ReadProfile {
            candidates: vec![9, 1],
            blocker: Some(7),
            missing_authority: false,
            next_recheck: Some(5),
        });
    }

    #[test]
    fn only_conclusive_absence_clears_the_blocker() {
        for flags in 0..16 {
            let d = decide(I::Unavailable {
                no_rules: flags & 1 != 0,
                count: (flags & 2) as u64,
                source: flags & 4 != 0,
                recipe: flags & 8 != 0,
                now: 7,
            });
            assert_eq!(d, Unavailable {
                status: if flags == 1 { "no_legal_substitute" } else { "unknown" },
                clear_blocker: flags == 1,
                next_action: "resolve_blocker",
                next_recheck: 7,
            });
        }
        assert_eq!(decide(I::Encoded { bytes: 49152 }), Preview);
        assert!(matches!(decide(I::Encoded { bytes: 49153 }), Denied { .. }));
    }

    #[test]
    fn recheck_at_evaluation_tick_then_first_matching_candidate_at_now() {
        let past = |reconstructed, evaluated_at| decide(I::Historical {
            supplied: 1, reconstructed, evaluated_at, now: 7,
        });
        assert_eq!(past(2, 6), deny(STALE));
        assert_eq!(past(1, 8), deny(STALE));
        assert_eq!(past(1, 7), SelectDigest);
        assert_eq!(decide(I::Select {
            requested_digest: 3, candidates: vec![(3, 8), (3, 4)]
        }), EvaluateCurrent { reference: 8 });
    }

    #[test]
    fn stale_precedes_limits_and_planned_source_wins() {
        let check = |reevaluated, planned| decide(I::Current {
            selected: 5, reevaluated, until: 4, now: 4, planned, native: Some(6),
            maximum_source: 5, power: 9, maximum_power: 9,
        });
        assert_eq!(check(6, None), deny(STALE));
        assert_eq!(check(5, None), deny(LIMIT));
        assert_eq!(check(5, Some(5)), ReadCosts);
        assert_eq!(decide(I::Cost { amount: 1, maximum: None }), deny(LIMIT));
        assert_eq!(decide(I::Cost { amount: 1, maximum: Some(1) }), NextCost);
    }

    #[test]
    fn stale_plan_precedes_causal_change() {
        let cut = |intent, candidate, exact_conversion| decide(I::Cutover {
            intent, candidate, equivalent: false, exact_conversion,
        });
        assert_eq!(cut(Some(1), Some(2), true), deny("substitution_cutover_plan_stale"));
        assert_eq!(cut(None, None, true), deny("causal_change_requires_cutover"));
        assert_eq!(cut(None, Some(1), false), DeriveDecision);
        assert_eq!(cut(Some(1), Some(1), true), DeriveDecision);
    }

    #[test]
    fn idempotency_precedes_storage_limits() {
        let save = |record, prior, count| decide(I::Existing { record, prior, next: 1, count });
        assert_eq!(save(Record::Decision, Some(1), 16384), Replay);
        assert_eq!(save(Record::Decision, Some(2), 16384), deny("idempotency_conflict"));
        assert_eq!(save(Record::Decision, None, 16383), RecordReceiptThenInsert);
        assert_eq!(save(Record::Authority, None, 4095), InsertAuthority);
        assert!(matches!(save(Record::Authority, None, 4096), Denied { .. }));
    }

    #[test]
    fn projections_check_retained_outer_keys_after_owner_filter() {
        assert_eq!(decide(I::Owner { owner: 1, reader: 2 }), Skip);
        assert_eq!(decide(I::Related { outer: 3, retained: 3 }), Include);
        assert_eq!(decide(I::Related { outer: 1, retained: 3 }), Skip);
    }
}
