//! AcceptRoot. Bind calls and paid reads to one command, factory wire and
//! snapshot. Keys are lossless, typed equality classes. After Factory, use
//! industrial.recipe_compatibility and the builtin plan in their original
//! order. Check all nine impact references before certificate verification,
//! then derive effective inputs. Read each distinct output (including
//! byproducts) once, in order. The host authenticates every digest, retains
//! identity, verifies the finality certificate and atomically installs slots.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Factory {
    builder: Key,
    retired: bool,
    durability: i64,
    base_paused: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    staged: Option<Overlay>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overlay {
    paused: bool,
    started: bool,
    blocked: bool,
    resumed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Hold,
    Terminate,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    id: String,
    version: String,
    digest: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Factory {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Factory>,
    },
    Quote {
        world: Key,
        binding: Key,
        expected_world: Key,
        expected_binding: Key,
        now: u64,
        quoted: u64,
        expires: u64,
    },
    State {
        expected: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        digest: Option<Key>,
    },
    ProfileDigest { expected: Key, digest: Key },
    PlanDigest { expected: Key, digest: Key },
    Dispositions { allowed: Vec<Disposition> },
    Impact { profile: Profile },
    Count { roots: u64, inputs: u64, baselines: u64 },
    Slot {
        #[serde(deserialize_with = "Option::deserialize")]
        profile: Option<Profile>,
        metadata: [String; 4],
        amount: i64,
        duplicate: bool,
    },
    TerminalCount { kinds: u64, capacities: u64 },
    Terminal {
        #[serde(deserialize_with = "Option::deserialize")]
        capacity: Option<u64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    FactoryMissing,
    FactoryUnavailable,
    ReadRecipe,
    Stale,
    ReadStateDigest,
    RequestPrefixDigest,
    ReadProfileDigest,
    ReadPlanDigest,
    ReadDispositions,
    UnsupportedDisposition,
    ReadImpacts,
    InvalidMetadata,
    InvalidProfileDigest,
    NextImpact,
    BaselineIncomplete,
    ReadInputs,
    MissingBaseline,
    InvalidQuantity,
    DuplicateInput,
    PrepareSlot { quantity: u64, binding_revision: u64 },
    TerminalIncomplete,
    ReadTerminals,
    NextTerminal,
}

fn valid(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && text.trim() == text
}

fn error(profile: &Profile) -> Option<Decision> {
    if !valid(&profile.id) || !valid(&profile.version) {
        Some(Decision::InvalidMetadata)
    } else if profile.digest.len() != 64
        || !profile.digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Some(Decision::InvalidProfileDigest)
    } else {
        None
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Factory { actor, row } => {
            let Some(f) = row else { return FactoryMissing };
            let paused = match f.staged {
                None => f.base_paused,
                Some(s) => s.paused || (!s.started && !s.blocked && !s.resumed && f.base_paused),
            };
            if actor != f.builder || f.retired || f.durability <= 0 || paused {
                FactoryUnavailable
            } else {
                ReadRecipe
            }
        }
        Input::Quote { world, binding, expected_world, expected_binding, now, quoted, expires } => {
            if world != expected_world || binding != expected_binding || quoted != now || expires < now {
                Stale
            } else {
                ReadStateDigest
            }
        }
        Input::State { expected, digest } => match digest {
            None => RequestPrefixDigest,
            Some(actual) if actual == expected => ReadProfileDigest,
            Some(_) => Stale,
        },
        Input::ProfileDigest { expected, digest } => {
            if digest == expected { ReadPlanDigest } else { Stale }
        }
        Input::PlanDigest { expected, digest } => {
            if digest == expected { ReadDispositions } else { Stale }
        }
        Input::Dispositions { allowed } => match allowed.as_slice() {
            [] | [Disposition::Terminate] => ReadImpacts,
            _ => UnsupportedDisposition,
        },
        Input::Impact { profile } => error(&profile).unwrap_or(NextImpact),
        Input::Count { roots, inputs, baselines } => {
            if roots >= 4096 || inputs != baselines { BaselineIncomplete } else { ReadInputs }
        }
        Input::Slot { profile, metadata, amount, duplicate } => {
            let Some(profile) = profile else { return MissingBaseline };
            if let Some(reason) = error(&profile) {
                return reason;
            }
            if metadata.iter().any(|value| !valid(value)) {
                return InvalidMetadata;
            }
            let Ok(quantity) = u64::try_from(amount) else { return InvalidQuantity };
            if duplicate {
                DuplicateInput
            } else {
                PrepareSlot { quantity, binding_revision: 1 }
            }
        }
        Input::TerminalCount { kinds, capacities } => {
            if kinds == capacities { ReadTerminals } else { TerminalIncomplete }
        }
        Input::Terminal { capacity } => match capacity {
            None | Some(0) => TerminalIncomplete,
            Some(_) => NextTerminal,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Disposition::*, Factory, Input, Overlay, Profile, decide};

    #[test]
    fn staged_pause_overrides_retained_status() {
        let check = |staged| decide(Input::Factory {
            actor: 1,
            row: Some(Factory {
                builder: 1, retired: false, durability: 1, base_paused: true, staged,
            }),
        });
        assert_eq!(check(None), FactoryUnavailable);
        let overlay = |paused, started, blocked, resumed| Some(Overlay {
            paused, started, blocked, resumed,
        });
        assert_eq!(check(overlay(false, false, false, false)), FactoryUnavailable);
        assert_eq!(check(overlay(true, true, true, true)), FactoryUnavailable);
        assert_eq!(check(overlay(false, true, false, false)), ReadRecipe);
        assert_eq!(check(overlay(false, false, true, false)), ReadRecipe);
        assert_eq!(check(overlay(false, false, false, true)), ReadRecipe);
    }

    #[test]
    fn authority_time_before_digest_request() {
        let quote = |quoted, expires| decide(Input::Quote {
            world: 1, binding: 2, expected_world: 1, expected_binding: 2,
            now: 8, quoted, expires,
        });
        assert_eq!(quote(8, 8), ReadStateDigest);
        assert_eq!(quote(7, 9), Stale);
        assert_eq!(quote(8, 7), Stale);
        assert_eq!(decide(Input::State { expected: 1, digest: None }), RequestPrefixDigest);
        assert_eq!(decide(Input::State { expected: 1, digest: Some(2) }), Stale);
        assert_eq!(decide(Input::State { expected: 1, digest: Some(1) }), ReadProfileDigest);
        assert_eq!(decide(Input::ProfileDigest { expected: 1, digest: 1 }), ReadPlanDigest);
        assert_eq!(decide(Input::PlanDigest { expected: 1, digest: 2 }), Stale);
    }

    #[test]
    fn at_most_one_termination_and_no_hold() {
        let check = |allowed| decide(Input::Dispositions { allowed });
        assert_eq!(check(vec![]), ReadImpacts);
        assert_eq!(check(vec![Terminate]), ReadImpacts);
        assert_eq!(check(vec![Terminate, Terminate]), UnsupportedDisposition);
        assert_eq!(check(vec![Hold]), UnsupportedDisposition);
    }

    #[test]
    fn profile_and_slot_validation_precede_duplicates() {
        let profile = |digest: &str| Profile {
            id: "p".into(), version: "1".into(), digest: digest.repeat(64),
        };
        let check = |profile, amount, duplicate| decide(Input::Slot {
            profile, amount, duplicate, metadata: std::array::from_fn(|_| "q".into()),
        });
        assert_eq!(check(None, -1, true), MissingBaseline);
        assert_eq!(check(Some(profile("A")), -1, true), InvalidProfileDigest);
        assert_eq!(check(Some(profile("f")), -1, true), InvalidQuantity);
        assert_eq!(check(Some(profile("0")), 1, true), DuplicateInput);
        assert_eq!(check(Some(profile("a")), 0, false), PrepareSlot { quantity: 0, binding_revision: 1 });
        let impact = Input::Impact { profile: Profile { id: " bad".into(), ..profile("f") } };
        assert_eq!(decide(impact), InvalidMetadata);
    }

    #[test]
    fn global_record_limit_and_exact_output_key_set() {
        let count = |roots, inputs| decide(Input::Count { roots, inputs, baselines: 1 });
        assert_eq!(count(4096, 1), BaselineIncomplete);
        assert_eq!(count(4095, 2), BaselineIncomplete);
        assert_eq!(count(4095, 1), ReadInputs);
        assert_eq!(decide(Input::TerminalCount { kinds: 1, capacities: 2 }), TerminalIncomplete);
        assert_eq!(decide(Input::Terminal { capacity: None }), TerminalIncomplete);
        assert_eq!(decide(Input::Terminal { capacity: Some(0) }), TerminalIncomplete);
        assert_eq!(decide(Input::Terminal { capacity: Some(1) }), NextTerminal);
    }
}
