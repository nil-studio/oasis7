//! ReleaseLot. Keys represent verbatim, typed values in the current request.
//! Reference equality covers the entire reference, not only the lookup ID.
//! Preserve the current ledger authorization and the ordered root/slot/parent
//! cursor. Process the staged prefix first, then every retained root until a
//! match. Only end-of-scan permits Quantity. The host binds Balance to that
//! amount, source ledger and material and commits the credit, zero remaining
//! and receipt together. The import expiry is deliberately not a release gate.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lot {
    reference: Key,
    owner: Key,
    ledger: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    binding: Key,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Hold,
    Terminate,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup {
        actor: Key,
        world: Key,
        reference: Key,
        reference_world: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        lot: Option<Lot>,
    },
    Escrow {
        binding: Key,
        remaining: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        authority: Option<Authority>,
    },
    Prefix { bound: bool },
    Root {
        #[serde(deserialize_with = "Option::deserialize")]
        disposition: Option<Disposition>,
    },
    Slot { consumed: bool },
    Parent { reference: Key, parent_reference: Key },
    Quantity { remaining: u64 },
    Balance { current: i64, amount: i64, capacity: u64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidLot,
    CheckLedger { ledger: Key },
    MissingAuthority,
    Unavailable,
    CheckPrefix,
    ReadRoots,
    NextRoot,
    ReadSlots,
    NextSlot,
    ReadParents,
    NextParent,
    BoundLot,
    QuantityOverflow,
    ReadBalance { amount: i64 },
    BalanceOverflow,
    CapacityExceeded,
    PrepareRelease { balance: i64, remaining: u64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Lookup { actor, world, reference, reference_world, lot } => match lot {
            Some(row) if row.reference == reference && row.owner == actor
                && reference_world == world => CheckLedger { ledger: row.ledger },
            _ => InvalidLot,
        },
        Input::Escrow { binding, remaining, authority } => match authority {
            None => MissingAuthority,
            Some(row) if row.binding != binding || remaining == 0 => Unavailable,
            Some(_) => CheckPrefix,
        },
        Input::Prefix { bound: true } => BoundLot,
        Input::Prefix { bound: false } => ReadRoots,
        Input::Root { disposition: Some(Disposition::Terminate) } => NextRoot,
        Input::Root { .. } => ReadSlots,
        Input::Slot { consumed: true } => NextSlot,
        Input::Slot { consumed: false } => ReadParents,
        Input::Parent { reference, parent_reference } => {
            if reference == parent_reference { BoundLot } else { NextParent }
        }
        Input::Quantity { remaining: 0 } => Unavailable,
        Input::Quantity { remaining } => match i64::try_from(remaining) {
            Ok(amount) => ReadBalance { amount },
            Err(_) => QuantityOverflow,
        },
        Input::Balance { current, amount, capacity } => {
            if amount <= 0 {
                return Unavailable;
            }
            let Some(balance) = current.checked_add(amount) else {
                return BalanceOverflow;
            };
            if u64::try_from(balance).ok().is_none_or(|n| n > capacity) {
                CapacityExceeded
            } else {
                PrepareRelease { balance, remaining: 0 }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Authority, Decision::*, Disposition::*, Input::*, Lot, decide};

    #[test]
    fn check_full_reference_and_owner_before_ledger() {
        let lookup = |reference_world, actor, reference| decide(Lookup {
            world: 1, actor, reference, reference_world,
            lot: Some(Lot { reference: 2, owner: 3, ledger: 4 }),
        });
        assert_eq!(lookup(1, 3, 2), CheckLedger { ledger: 4 });
        assert_eq!(lookup(1, 3, 1), InvalidLot);
        assert_eq!(lookup(1, 4, 2), InvalidLot);
        assert_eq!(lookup(2, 3, 2), InvalidLot);
        let missing = Lookup { world: 1, actor: 3, reference: 2, reference_world: 1, lot: None };
        assert_eq!(decide(missing), InvalidLot);
    }

    #[test]
    fn authority_precedes_repeated_release() {
        let escrow = |remaining, authority| decide(Escrow { binding: 7, remaining, authority });
        assert_eq!(escrow(0, None), MissingAuthority);
        assert_eq!(escrow(0, Some(Authority { binding: 7 })), Unavailable);
        assert_eq!(escrow(1, Some(Authority { binding: 8 })), Unavailable);
        assert_eq!(escrow(1, Some(Authority { binding: 7 })), CheckPrefix);
    }

    #[test]
    fn skip_terminated_roots_and_consumed_slots_only() {
        assert_eq!(decide(Prefix { bound: true }), BoundLot);
        assert_eq!(decide(Prefix { bound: false }), ReadRoots);
        assert_eq!(decide(Root { disposition: Some(Terminate) }), NextRoot);
        assert_eq!(decide(Root { disposition: Some(Hold) }), ReadSlots);
        assert_eq!(decide(Root { disposition: None }), ReadSlots);
        assert_eq!(decide(Slot { consumed: true }), NextSlot);
        assert_eq!(decide(Slot { consumed: false }), ReadParents);
        assert_eq!(decide(Parent { reference: 2, parent_reference: 3 }), NextParent);
        assert_eq!(decide(Parent { reference: 2, parent_reference: 2 }), BoundLot);
    }

    #[test]
    fn checked_quantity_after_scan() {
        assert_eq!(decide(Quantity { remaining: 0 }), Unavailable);
        assert_eq!(decide(Quantity { remaining: 1 }), ReadBalance { amount: 1 });
        assert_eq!(decide(Quantity { remaining: u64::MAX }), QuantityOverflow);
    }

    #[test]
    fn credit_checks_post_balance_then_prepares_both_writes() {
        let credit = |current, amount| decide(Balance { current, amount, capacity: 10 });
        assert_eq!(credit(i64::MAX, 1), BalanceOverflow);
        assert_eq!(credit(-2, 1), CapacityExceeded);
        assert_eq!(credit(-1, 1), PrepareRelease { balance: 0, remaining: 0 });
        assert_eq!(credit(8, 2), PrepareRelease { balance: 10, remaining: 0 });
        assert_eq!(credit(8, 3), CapacityExceeded);
        assert_eq!(credit(8, -1), Unavailable);
    }
}
