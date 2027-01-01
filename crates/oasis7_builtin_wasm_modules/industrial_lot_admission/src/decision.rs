//! ImportQualifiedLot. Keep one immutable request across all calls. Keys are
//! request-local equality classes of typed, verbatim values. The host checks
//! ledger access before Profile and verifies the certificate before Inventory.
//! Paged must first pay the full prepass (unshadowed base, then staged,
//! including provenance and ledger reads), even on overflow. Never supply
//! the native precomputed sum. Feed the same frozen rows, carrying only the
//! returned total between pages. Record count is global. Hot can stop on
//! overflow. Validate identity and provenance before Debit, then commit the
//! debit, lot, authority and receipt atomically. No output grants authority.
use serde::{Deserialize, Serialize};

type Key = u64;
const LIMIT: u64 = 4096;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lot {
    owner: Key,
    material: Key,
    unit: Key,
    remaining: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Authority {
        world: Key,
        actor: Key,
        binding: Key,
        expected_world: Key,
        owner: Key,
        owner_binding: Key,
        quantity: u64,
        capacity: u64,
        now: u64,
        expires: u64,
        height: u64,
    },
    Profile {
        id: String,
        version: String,
        digest: String,
        // material, unit, spec, quality, custody in that order
        metadata: [String; 5],
    },
    Inventory {
        actor: Key,
        material: Key,
        unit: Key,
        quantity: u64,
        capacity: u64,
        count: u64,
        cursor: u64,
        total: u64,
        rows: Vec<Lot>,
    },
    Debit { quantity: u64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidAuthority,
    CheckLedger,
    InvalidMetadata,
    InvalidProfileDigest,
    VerifyCertificate,
    RecordCapacity,
    InvalidPage,
    ReadLots { cursor: u64, total: u64 },
    EscrowOverflow,
    CapacityExceeded,
    CheckProvenance,
    QuantityOverflow,
    PrepareDebit { amount: i64 },
}

fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.trim() == s
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Authority {
            world, actor, binding, expected_world, owner, owner_binding,
            quantity, capacity, now, expires, height,
        } => {
            if expected_world != world || owner != actor || owner_binding != binding
                || quantity == 0 || quantity > capacity || expires < now || height == 0
            {
                InvalidAuthority
            } else {
                CheckLedger
            }
        }
        Input::Profile { id, version, digest, metadata } => {
            if !valid(&id) || !valid(&version) {
                InvalidMetadata
            } else if digest.len() != 64
                || !digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                InvalidProfileDigest
            } else if metadata.iter().any(|s| !valid(s)) {
                InvalidMetadata
            } else {
                VerifyCertificate
            }
        }
        Input::Inventory {
            actor, material, unit, quantity, capacity, count, cursor, mut total, rows,
        } => {
            if count >= LIMIT {
                return RecordCapacity;
            }
            if cursor > count || (cursor == 0 && total != 0) || rows.len() > 128
                || rows.len() as u64 > count - cursor || (count != 0 && rows.is_empty())
            {
                return InvalidPage;
            }
            let next = cursor + rows.len() as u64;
            for row in rows {
                if row.owner == actor && row.material == material && row.unit == unit {
                    let Some(sum) = total.checked_add(row.remaining) else {
                        return EscrowOverflow;
                    };
                    total = sum;
                }
            }
            if next < count {
                ReadLots { cursor: next, total }
            } else if total.checked_add(quantity).is_none_or(|q| q > capacity) {
                CapacityExceeded
            } else {
                CheckProvenance
            }
        }
        Input::Debit { quantity: 0 } => InvalidAuthority,
        Input::Debit { quantity } => match i64::try_from(quantity) {
            Ok(amount) => PrepareDebit { amount },
            Err(_) => QuantityOverflow,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, Lot, decide};

    const ROW: Lot = Lot { owner: 1, material: 2, unit: 3, remaining: 8 };

    #[test]
    fn equality_at_expiry_still_allows_ledger_check() {
        let action = |expires, height, quantity, owner_binding| Authority {
            world: 1, actor: 2, binding: 3, expected_world: 1, owner: 2,
            owner_binding, quantity, capacity: 7, now: 12, expires, height,
        };
        assert_eq!(decide(action(12, 1, 7, 3)), CheckLedger);
        for bad in [action(11, 1, 7, 3), action(12, 0, 7, 3), action(12, 1, 8, 3),
                    action(12, 1, 0, 3), action(12, 1, 7, 4)] {
            assert_eq!(decide(bad), InvalidAuthority);
        }
    }

    #[test]
    fn profile_id_then_digest_then_metadata() {
        let check = |id: &str, digest: &str, value: &str| decide(Profile {
            id: id.into(), version: "v".into(), digest: digest.repeat(64),
            metadata: std::array::from_fn(|_| value.into()),
        });
        assert_eq!(check(" ", "A", ""), InvalidMetadata);
        assert_eq!(check("p", "A", ""), InvalidProfileDigest);
        assert_eq!(check("p", "0", " a"), InvalidMetadata);
        assert_eq!(check("p", "f", &"é".repeat(129)), InvalidMetadata);
        assert_eq!(check("p", "a", &"é".repeat(128)), VerifyCertificate);
    }

    fn page(count: u64, cursor: u64, total: u64, rows: Vec<Lot>) -> super::Decision {
        decide(Inventory {
            actor: 1, material: 2, unit: 3, quantity: 2, capacity: 10,
            count, cursor, total, rows,
        })
    }

    #[test]
    fn global_limit_and_cursor_fail_closed() {
        assert_eq!(page(4096, 0, 0, vec![]), RecordCapacity);
        assert_eq!(page(0, 0, 0, vec![]), CheckProvenance);
        assert_eq!(page(1, 0, 1, vec![ROW]), InvalidPage);
        assert_eq!(page(1, 2, 0, vec![]), InvalidPage);
        assert_eq!(page(1, 0, 0, vec![]), InvalidPage);
        assert_eq!(page(1, 1, 1, vec![]), InvalidPage);
        assert_eq!(page(1, 0, 0, vec![ROW; 2]), InvalidPage);
        assert_eq!(page(129, 0, 0, vec![ROW; 129]), InvalidPage);
    }

    #[test]
    fn all_three_dimensions_and_cross_page_carry() {
        let rows = vec![ROW, Lot { owner: 2, ..ROW }, Lot { unit: 2, ..ROW }];
        assert_eq!(page(4, 0, 0, rows), ReadLots { cursor: 3, total: 8 });
        assert_eq!(page(4, 3, 8, vec![Lot { material: 3, ..ROW }]), CheckProvenance);
        assert_eq!(page(4, 3, 8, vec![ROW]), CapacityExceeded);
    }

    #[test]
    fn overflow_during_fold_differs_from_final_addition() {
        assert_eq!(page(2, 1, u64::MAX, vec![ROW]), EscrowOverflow);
        let huge = Lot { remaining: u64::MAX, ..ROW };
        assert_eq!(page(1, 0, 0, vec![huge]), CapacityExceeded);
        assert_eq!(page(3, 0, 0, vec![ROW, ROW, huge]), EscrowOverflow);
    }

    #[test]
    fn signed_conversion_only_after_provenance_check() {
        assert_eq!(decide(Debit { quantity: 0 }), InvalidAuthority);
        let quantity = i64::MAX as u64;
        assert_eq!(decide(Debit { quantity }), PrepareDebit { amount: i64::MAX });
        assert_eq!(decide(Debit { quantity: quantity + 1 }), QuantityOverflow);
    }
}
