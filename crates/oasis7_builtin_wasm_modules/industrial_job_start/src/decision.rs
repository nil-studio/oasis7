//! StartRoot. Keys preserve exact typed values, including every field of
//! a reference. Use one current snapshot and root. The host obtains signed
//! facts, verifies input then output ledger access, invokes the existing
//! recipe/stage checks, checks products before byproducts, then requests
//! industrial.output_capacity with no excluded job. Consume one slot after
//! checking all its parents, retaining earlier writes privately. Bind the
//! event to the current action ID and discard all edits on any failure.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    reference: Key,
    owner: Key,
    first_sink: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Factory {
    builder: Key,
    durability: i64,
    retired: bool,
    paused: bool,
    ledger: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    material: Key,
    quantity: u64,
    consumed: bool,
    parents: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lot {
    reference: Key,
    ledger: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    binding: Key,
    expires: u64,
    profile: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Root {
        reference: Key,
        actor: Key,
        world: Key,
        reference_world: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Root>,
    },
    Profile { present: bool, pinned: Key, expected: Key },
    Digest { pinned: Key, current: Key },
    Factory {
        actor: Key,
        destination: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Factory>,
    },
    Inputs { effective: u64, slots: u64 },
    Owner { binding: Key, current: Key },
    Slot {
        material: Key,
        amount: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
    Parent {
        reference: Key,
        input_ledger: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Lot>,
    },
    Authority {
        binding: Key,
        profile: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Authority>,
    },
    TemporaryCredit { balance: i64, amount: i64 },
    Start { now: u64, duration: u32 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    RootUnavailable,
    ReadProfile,
    MissingProfile,
    StaleProfile,
    HashProfile,
    ReadFactory,
    FactoryUnavailable,
    DestinationDrift,
    CheckLedgers,
    InputsDrifted,
    ReadOwner,
    StaleOwner,
    ReadSlots,
    IncompleteInputs,
    ReadParents { count: u64 },
    NotArrived,
    ReadAuthority,
    MissingAuthority,
    StaleAuthority,
    NextParent,
    QuantityOverflow,
    Credit { temporary: i64 },
    TimeOverflow,
    PrepareStart { ready_at: u64, role: &'static str },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Root { reference, actor, world, reference_world, row } => match row {
            Some(r) if r.reference == reference && r.owner == actor
                && world == reference_world && !r.first_sink => ReadProfile,
            _ => RootUnavailable,
        },
        Input::Profile { present: false, .. } => MissingProfile,
        Input::Profile { pinned, expected, .. } => {
            if pinned == expected { HashProfile } else { StaleProfile }
        }
        Input::Digest { pinned, current } => {
            if pinned == current { ReadFactory } else { StaleProfile }
        }
        Input::Factory { actor, destination, row } => {
            let Some(f) = row else { return FactoryUnavailable };
            if f.builder != actor || f.durability <= 0 || f.retired || f.paused {
                FactoryUnavailable
            } else if destination != f.ledger {
                DestinationDrift
            } else {
                CheckLedgers
            }
        }
        Input::Inputs { effective, slots } => {
            if effective == slots { ReadOwner } else { InputsDrifted }
        }
        Input::Owner { binding, current } => {
            if binding == current { ReadSlots } else { StaleOwner }
        }
        Input::Slot { material, amount, row } => match row {
            Some(slot) if slot.material == material && i64::try_from(slot.quantity).ok() == Some(amount)
                && !slot.consumed && slot.parents > 0 => ReadParents { count: slot.parents },
            _ => IncompleteInputs,
        },
        Input::Parent { reference, input_ledger, row } => match row {
            Some(lot) if lot.reference == reference && lot.ledger == input_ledger => ReadAuthority,
            _ => NotArrived,
        },
        Input::Authority { binding, profile, now, row } => match row {
            None => MissingAuthority,
            Some(a) if a.binding != binding || a.expires < now || a.profile != profile => StaleAuthority,
            Some(_) => NextParent,
        },
        Input::TemporaryCredit { balance, amount } => match balance.checked_add(amount) {
            Some(temporary) => Credit { temporary },
            None => QuantityOverflow,
        },
        Input::Start { now, duration } => match now.checked_add(u64::from(duration)) {
            Some(ready_at) => PrepareStart { ready_at, role: "production_start" },
            None => TimeOverflow,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Authority, Decision::*, Factory, Input, Lot, Root, Slot, decide};

    #[test]
    fn root_then_profile_then_live_digest() {
        let root = |reference, first_sink| decide(Input::Root {
            reference: 3, actor: 1, world: 2, reference_world: 2,
            row: Some(Root { owner: 1, reference, first_sink }),
        });
        assert_eq!(root(3, false), ReadProfile);
        assert_eq!(root(2, false), RootUnavailable);
        assert_eq!(root(3, true), RootUnavailable);
        let check = |present, expected| decide(Input::Profile { present, expected, pinned: 3 });
        assert_eq!(check(false, 4), MissingProfile);
        assert_eq!(check(true, 4), StaleProfile);
        assert_eq!(check(true, 3), HashProfile);
        assert_eq!(decide(Input::Digest { pinned: 3, current: 4 }), StaleProfile);
        assert_eq!(decide(Input::Digest { pinned: 3, current: 3 }), ReadFactory);
    }

    #[test]
    fn current_factory_before_destination_and_ledger_access() {
        let check = |durability, paused, ledger| decide(Input::Factory {
            actor: 1, destination: 2,
            row: Some(Factory { builder: 1, durability, paused, retired: false, ledger }),
        });
        assert_eq!(check(0, false, 3), FactoryUnavailable);
        assert_eq!(check(1, true, 3), FactoryUnavailable);
        assert_eq!(check(1, false, 3), DestinationDrift);
        assert_eq!(check(1, false, 2), CheckLedgers);
    }

    #[test]
    fn owner_and_slot_requalified_including_signed_quantity() {
        assert_eq!(decide(Input::Inputs { effective: 2, slots: 1 }), InputsDrifted);
        assert_eq!(decide(Input::Owner { binding: 1, current: 2 }), StaleOwner);
        let check = |amount, quantity, consumed, parents| decide(Input::Slot {
            material: 1, amount,
            row: Some(Slot { material: 1, quantity, consumed, parents }),
        });
        assert_eq!(check(-1, u64::MAX, false, 1), IncompleteInputs);
        assert_eq!(check(1, 2, false, 1), IncompleteInputs);
        assert_eq!(check(2, 2, false, 0), IncompleteInputs);
        assert_eq!(check(2, 2, true, 1), IncompleteInputs);
        assert_eq!(check(2, 2, false, 3), ReadParents { count: 3 });
    }

    #[test]
    fn exact_parent_ledger_and_authority_at_expiry() {
        let parent = |reference, ledger| decide(Input::Parent {
            reference: 1, input_ledger: 2, row: Some(Lot { reference, ledger }),
        });
        assert_eq!(parent(2, 2), NotArrived);
        assert_eq!(parent(1, 3), NotArrived);
        assert_eq!(parent(1, 2), ReadAuthority);
        let check = |row| decide(Input::Authority { binding: 2, profile: 3, now: 9, row });
        assert_eq!(check(None), MissingAuthority);
        let auth = |binding, profile, expires| Some(Authority { binding, profile, expires });
        assert_eq!(check(auth(2, 3, 9)), NextParent);
        assert_eq!(check(auth(2, 3, 8)), StaleAuthority);
        assert_eq!(check(auth(2, 4, 9)), StaleAuthority);
        assert_eq!(check(auth(1, 3, 9)), StaleAuthority);
    }

    #[test]
    fn private_credit_and_completion_time_are_checked() {
        let credit = |balance| decide(Input::TemporaryCredit { balance, amount: 1 });
        assert_eq!(credit(-1), Credit { temporary: 0 });
        assert_eq!(credit(i64::MAX), QuantityOverflow);
        assert_eq!(decide(Input::Start { now: u64::MAX, duration: 1 }), TimeOverflow);
        assert_eq!(decide(Input::Start { now: 9, duration: 2 }), PrepareStart {
            ready_at: 11, role: "production_start",
        });
    }
}
