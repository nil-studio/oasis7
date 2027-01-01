//! Bind every step to the same due job, latest state and ordered cursor.
//! Keys are request-local, lossless equality classes for typed values, never
//! just display names. Include the full root reference, ledger variant and
//! entire stack. Compare only values in the same namespace. The host checks
//! ownership and ledger access, propagates their original errors, and runs
//! industrial.output_capacity with this job excluded at the final step.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    reference: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    started: Option<u64>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    batches: u64,
    owner: Key,
    factory: Key,
    recipe: Key,
    ledger: Key,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Products,
    Byproducts,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Begin { linked: bool, graph: bool },
    // Lookup by root ID. Equality must cover all reference fields.
    Root {
        reference: Key,
        job: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Link>,
    },
    // Scan root values, including the selected root. Null row means exhaustion.
    Scan {
        job: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        reference: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Link>,
    },
    Sink { first: bool, slots: u64 },
    Slot { consumed: bool, last: bool },
    Terms { root: Terms, job: Terms },
    Binding { expected: Key, current: Key },
    Disposition { present: bool },
    // Reached only after a successful ledger access check at the current time.
    Factory {
        owner: Key,
        ledger: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        builder_and_output: Option<[Key; 2]>,
    },
    Retired { present: bool },
    Recipe { available: bool },
    // Pair in original order, never sort or aggregate. Read through both ends.
    Stack {
        stream: Stream,
        #[serde(deserialize_with = "Option::deserialize")]
        planned: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<Key>,
        job: u64,
    },
    // Hot publication deduplicates only the same industrial_terminal detail.
    Blocked {
        terminal: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<Key>,
        detail: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingLink,
    MissingGraph,
    MissingRoot,
    ConflictingIdentity,
    AuthorityUnavailable,
    MissingFactory,
    DestinationChanged,
    RecipeUnavailable,
    PlanConflict,
    ReadRoot,
    NextRoot,
    ReadyUnlinked,
    ReadSink,
    NextSlot,
    ReadTerms,
    VerifyOwner,
    ReadDisposition,
    CheckLedgerAccess,
    ReadRetirement,
    ReadRecipe,
    NextStack { stream: Stream },
    CheckCapacity { exclude_job: u64 },
    EmitBlocker,
    KeepBlocker,
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Begin { linked, graph } => match (linked, graph) {
            (false, false) => ReadyUnlinked,
            (false, true) => NextRoot,
            (true, false) => MissingGraph,
            (true, true) => ReadRoot,
        },
        I::Root { reference, job, row } => match row {
            Some(r) if r.reference == reference && r.started == Some(job) => NextRoot,
            _ => MissingRoot,
        },
        I::Scan { job, reference, row } => match row {
            None if reference.is_some() => ReadSink,
            None => ReadyUnlinked,
            Some(r) if r.started != Some(job) => NextRoot,
            Some(_) if reference.is_none() => MissingLink,
            Some(r) if reference != Some(r.reference) => ConflictingIdentity,
            _ => NextRoot,
        },
        I::Sink { first: true, slots: 1.. } => NextSlot,
        I::Slot { consumed: true, last } => {
            if last { ReadTerms } else { NextSlot }
        }
        I::Terms { root, job } if root == job => VerifyOwner,
        I::Binding { expected, current } if expected == current => ReadDisposition,
        I::Disposition { present: false } => CheckLedgerAccess,
        I::Sink { .. } | I::Slot { .. } | I::Terms { .. } | I::Binding { .. }
        | I::Disposition { .. } => AuthorityUnavailable,
        I::Factory { owner, ledger, builder_and_output } => match builder_and_output {
            None => MissingFactory,
            Some([builder, output]) if builder == owner && output == ledger => ReadRetirement,
            _ => DestinationChanged,
        },
        I::Retired { present: true } => DestinationChanged,
        I::Retired { present: false } => ReadRecipe,
        I::Recipe { available: false } => RecipeUnavailable,
        I::Recipe { available: true } => NextStack { stream: Stream::Products },
        I::Stack { stream, planned, actual, job } => match (planned, actual) {
            (Some(a), Some(b)) if a == b => NextStack { stream },
            (None, None) => match stream {
                Stream::Products => NextStack { stream: Stream::Byproducts },
                Stream::Byproducts => CheckCapacity { exclude_job: job },
            },
            _ => PlanConflict,
        },
        I::Blocked { terminal: true, prior, detail } if prior == Some(detail) => KeepBlocker,
        I::Blocked { .. } => EmitBlocker,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Link, Stream::*, Terms, decide};

    #[test]
    fn unlinked_jobs_cannot_skip_a_matching_root() {
        assert_eq!(decide(I::Begin { linked: false, graph: false }), ReadyUnlinked);
        assert_eq!(decide(I::Begin { linked: false, graph: true }), NextRoot);
        let row = Some(Link { reference: 2, started: Some(5) });
        let scan = |reference| decide(I::Scan { job: 5, reference, row });
        assert_eq!(scan(None), MissingLink);
        assert_eq!(scan(Some(2)), NextRoot);
        assert_eq!(scan(Some(3)), ConflictingIdentity);
    }

    #[test]
    fn graph_reference_and_started_job_are_separate_guards() {
        assert_eq!(decide(I::Begin { linked: true, graph: false }), MissingGraph);
        let root = |reference, started| decide(I::Root {
            reference: 2, job: 5, row: Some(Link { reference, started }),
        });
        assert_eq!(root(1, Some(5)), MissingRoot);
        assert_eq!(root(2, None), MissingRoot);
        assert_eq!(root(2, Some(5)), NextRoot);
        assert_eq!(decide(I::Scan { job: 5, reference: Some(2), row: None }), ReadSink);
    }

    #[test]
    fn all_slots_must_be_consumed_before_owner_access() {
        assert_eq!(decide(I::Sink { first: true, slots: 0 }), AuthorityUnavailable);
        assert_eq!(decide(I::Slot { consumed: false, last: true }), AuthorityUnavailable);
        let terms = |ledger| Terms { batches: 3, owner: 4, factory: 5, recipe: 6, ledger };
        let check = |ledger| decide(I::Terms { root: terms(1), job: terms(ledger) });
        assert_eq!(check(2), AuthorityUnavailable);
        assert_eq!(check(1), VerifyOwner);
        assert_eq!(decide(I::Disposition { present: true }), AuthorityUnavailable);
    }

    #[test]
    fn missing_factory_precedes_retirement_and_recipe() {
        let read = |builder_and_output| decide(I::Factory { owner: 1, ledger: 7, builder_and_output });
        assert_eq!(read(None), MissingFactory);
        assert_eq!(read(Some([1, 8])), DestinationChanged);
        assert_eq!(read(Some([1, 7])), ReadRetirement);
        assert_eq!(decide(I::Retired { present: true }), DestinationChanged);
    }

    #[test]
    fn exclude_self_only_after_both_ordered_outputs_match() {
        let step = |stream, planned, actual| decide(I::Stack { stream, planned, actual, job: 8 });
        assert_eq!(step(Products, Some(1), Some(2)), PlanConflict);
        assert_eq!(step(Products, None, None), NextStack { stream: Byproducts });
        assert_eq!(step(Byproducts, None, Some(0)), PlanConflict);
        assert_eq!(step(Byproducts, None, None), CheckCapacity { exclude_job: 8 });
    }

    #[test]
    fn repeat_blockers_require_both_kind_and_detail() {
        let check = |terminal, prior| decide(I::Blocked { terminal, prior, detail: 7 });
        assert_eq!(check(false, Some(7)), EmitBlocker);
        assert_eq!(check(true, None), EmitBlocker);
        assert_eq!(check(true, Some(7)), KeepBlocker);
    }
}
