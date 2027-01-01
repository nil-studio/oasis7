//! The host binds one offer and the ordered, paid cursors. Layout returns
//! rings in outer key order. For both passes look up each embedded slot ID
//! in that layout, passing null on a miss. Access uses the outer key.
//! A null scan row means exhaustion, never a read error. Use merged claims
//! for acquisition and stored claims for public offers. Supply checks follow
//! unlock and do not participate in the structural count.
use serde::{Deserialize, Serialize};

const MAX: usize = 128;
const WIDTH: usize = 32;
const THRESHOLD: usize = 4;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    factory: String,
    site: String,
}

impl Place {
    fn occupies(&self, slot: &Place) -> bool {
        self.factory == slot.factory || self.site == slot.site
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    place: Place,
    reclaimed: bool,
}

impl Claim {
    fn active_at(&self, slot: &Place) -> bool {
        !self.reclaimed && (self.place.site == slot.site || self.place.factory == slot.factory)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Layout {
        keys: Vec<String>,
    },
    Retired {
        found: bool,
    },
    Build {
        slot: Place,
        pending: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Place>,
    },
    Claim {
        slot: Place,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Claim>,
    },
    History {
        rings: Vec<Option<u32>>,
        built: Vec<bool>,
        claimed: Vec<bool>,
    },
    // One entry per requested index. A failed validate_slot gives null.
    // Only success reads claims again and supplies the resulting boolean.
    Count {
        rings: Vec<Option<u32>>,
        unlocked: u32,
        claims: Vec<Option<bool>>,
    },
    Access {
        #[serde(deserialize_with = "Option::deserialize")]
        ring: Option<u32>,
        unlocked: u32,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    Layout { total: u32, rings: Vec<u32> },
    ReadFactory,
    ReadPending,
    ReadClaims { built: bool },
    NextClaim,
    Claimed { claimed: bool },
    ReadReady { unlocked: u32, indices: Vec<usize> },
    Finish { unlocked: u32 },
    Open,
    Locked,
}

fn key(id: &str) -> (u8, u64, &str) {
    if let Some((_, suffix)) = id.rsplit_once('-')
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && let Ok(index) = suffix.parse::<u64>()
    {
        return (0, index, id);
    }
    (1, 0, id)
}

fn total(n: usize) -> u32 {
    n.div_ceil(WIDTH).max(1) as u32
}

fn layout(keys: &[String]) -> Decision {
    if keys.len() > MAX || keys.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Decision::InvalidPrefix;
    }
    let mut order: Vec<_> = (0..keys.len()).collect();
    order.sort_by_key(|&i| key(&keys[i]));
    let mut rings = vec![1; keys.len()];
    for (rank, i) in order.into_iter().enumerate() {
        rings[i] = (rank / WIDTH + 1) as u32;
    }
    Decision::Layout {
        total: total(keys.len()),
        rings,
    }
}

fn valid(rings: &[Option<u32>]) -> bool {
    if rings.len() > MAX {
        return false;
    }
    let range = 1..=total(rings.len());
    rings.iter().flatten().all(|r| range.contains(r))
}

fn eligible(rings: &[Option<u32>], unlocked: u32) -> impl Iterator<Item = usize> {
    rings
        .iter()
        .enumerate()
        .filter_map(move |(i, r)| (r.unwrap_or(1) <= unlocked).then_some(i))
}

fn advance(rings: &[Option<u32>], unlocked: u32) -> Decision {
    if unlocked == total(rings.len()) {
        Decision::Finish { unlocked }
    } else {
        Decision::ReadReady {
            unlocked,
            indices: eligible(rings, unlocked).collect(),
        }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Layout { keys } => layout(&keys),
        Input::Retired { found: true } => ReadClaims { built: true },
        Input::Retired { found: false } => ReadFactory,
        Input::Build { slot, pending, row } => match row {
            Some(f) if f.occupies(&slot) => ReadClaims { built: true },
            None if pending => ReadClaims { built: false },
            Some(_) if !pending => ReadFactory,
            _ => ReadPending,
        },
        Input::Claim { slot, row } => match row {
            None => Claimed { claimed: false },
            Some(c) if c.active_at(&slot) => Claimed { claimed: true },
            Some(_) => NextClaim,
        },
        Input::History {
            rings,
            built,
            claimed,
        } => {
            if !valid(&rings) || built.len() != rings.len() || claimed.len() != rings.len() {
                return InvalidPrefix;
            }
            let mut unlocked = 1;
            for (i, ring) in rings.iter().enumerate() {
                if claimed[i] || built[i] {
                    unlocked = unlocked.max(ring.unwrap_or(1));
                }
            }
            advance(&rings, unlocked)
        }
        Input::Count {
            rings,
            unlocked,
            claims,
        } => {
            if !valid(&rings) || !(1..total(rings.len())).contains(&unlocked) {
                return InvalidPrefix;
            }
            if claims.len() != eligible(&rings, unlocked).count() {
                return InvalidPrefix;
            }
            if claims.iter().filter(|c| **c == Some(false)).count() < THRESHOLD {
                advance(&rings, unlocked + 1)
            } else {
                Finish { unlocked }
            }
        }
        Input::Access { ring, unlocked } => {
            let ring = ring.unwrap_or(1);
            if !(1..=total(MAX)).contains(&ring) || !(1..=total(MAX)).contains(&unlocked) {
                InvalidPrefix
            } else if ring > unlocked {
                Locked
            } else {
                Open
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, Decision::*, Input, Place, decide, key};

    #[test]
    fn only_a_final_ascii_decimal_u64_ranks_numerically() {
        assert!(key("x-a-2") < key("a-10"));
        assert!(key("a-02") < key("a-2"));
        let max = key("z-18446744073709551615");
        for other in ["2", "a-", "a-+1", "a-５", "a-18446744073709551616"] {
            assert!(max < key(other));
        }
        assert!(key("a") < key("b"));
    }

    #[test]
    fn numeric_rank_returns_to_map_order_after_sorting() {
        let mut keys: Vec<_> = (0..128).map(|i| format!("slot-{i}")).collect();
        keys.sort();
        let expected = keys
            .iter()
            .map(|id| id[5..].parse::<u32>().unwrap() / 32 + 1)
            .collect();
        let layout = Layout {
            total: 4,
            rings: expected,
        };
        assert_eq!(decide(Input::Layout { keys }), layout);
        let keys = (0..129).map(|i| format!("s-{i:03}")).collect();
        assert_eq!(decide(Input::Layout { keys }), InvalidPrefix);
    }

    fn place(factory: &str, site: &str) -> Place {
        Place {
            factory: factory.into(),
            site: site.into(),
        }
    }

    #[test]
    fn history_checks_claims_even_after_retirement_or_a_build_hit() {
        let hit = ReadClaims { built: true };
        let retired = |found| decide(Input::Retired { found });
        assert_eq!(retired(true), hit);
        assert_eq!(retired(false), ReadFactory);
        let probe = |pending, row| {
            decide(Input::Build {
                slot: place("F", "S"),
                pending,
                row,
            })
        };
        assert_eq!(probe(false, Some(place("F", "x"))), hit);
        assert_eq!(probe(false, Some(place("x", "S"))), hit);
        assert_eq!(probe(false, Some(place("x", "y"))), ReadFactory);
        assert_eq!(probe(false, None), ReadPending);
        assert_eq!(probe(true, Some(place("x", "S"))), hit);
        assert_eq!(probe(true, None), ReadClaims { built: false });
    }

    #[test]
    fn only_active_claims_match_by_either_identity() {
        let probe = |candidate, reclaimed| {
            let row = Some(Claim {
                place: candidate,
                reclaimed,
            });
            decide(Input::Claim {
                slot: place("F", "S"),
                row,
            })
        };
        let hit = Claimed { claimed: true };
        assert_eq!(probe(place("F", "S"), true), NextClaim);
        assert_eq!(probe(place("F", "x"), false), hit);
        assert_eq!(probe(place("x", "S"), false), hit);
        assert_eq!(probe(place("x", "y"), false), NextClaim);
    }

    fn rings(n: usize) -> Vec<Option<u32>> {
        (0..n).map(|i| Some(i as u32 / 32 + 1)).collect()
    }

    #[test]
    fn the_highest_occupied_ring_is_a_floor_before_any_count() {
        let mut built = vec![false; 97];
        let mut claimed = vec![false; 97];
        built[64] = true;
        claimed[32] = true;
        let scan = |claimed| {
            decide(Input::History {
                rings: rings(97),
                built: built.clone(),
                claimed,
            })
        };
        let ready = ReadReady {
            unlocked: 3,
            indices: (0..96).collect(),
        };
        assert_eq!(scan(claimed.clone()), ready);
        claimed[96] = true;
        assert_eq!(scan(claimed), Finish { unlocked: 4 });
    }

    #[test]
    fn count_every_inner_slot_and_rescan_after_each_expansion() {
        let scan = |unlocked, claims| {
            decide(Input::Count {
                rings: rings(65),
                unlocked,
                claims,
            })
        };
        let mut checks = vec![None; 32];
        checks[..4].fill(Some(false));
        assert_eq!(scan(1, checks.clone()), Finish { unlocked: 1 });
        checks[3] = Some(true);
        let next = ReadReady {
            unlocked: 2,
            indices: (0..64).collect(),
        };
        assert_eq!(scan(1, checks.clone()), next);
        assert_eq!(scan(2, checks.clone()), InvalidPrefix);
        checks.resize(64, None);
        assert_eq!(scan(2, checks.clone()), Finish { unlocked: 3 });
        checks[63] = Some(false);
        assert_eq!(scan(2, checks), Finish { unlocked: 2 });
    }

    #[test]
    fn missing_ids_default_to_one_and_access_uses_the_final_ring() {
        let access = |ring| decide(Input::Access { ring, unlocked: 1 });
        assert_eq!(access(None), Open);
        assert_eq!(access(Some(2)), Locked);
        let mut mapped = rings(33);
        mapped[32] = None;
        let result = decide(Input::History {
            rings: mapped,
            built: vec![true; 33],
            claimed: vec![false; 33],
        });
        let expected = ReadReady {
            unlocked: 1,
            indices: (0..33).collect(),
        };
        assert_eq!(result, expected);
    }
}
