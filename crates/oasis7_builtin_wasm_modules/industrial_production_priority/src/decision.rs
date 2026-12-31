//! Due production queue policy. The host supplies the frozen job and an
//! ordered prefix of paid reads. It retains ordering by ready_at and job_id
//! within each rank, and never charges a completed read a second time.
use serde::{Deserialize, Serialize};

const SURVIVAL: u8 = 0;
const ENERGY: u8 = 1;
const SCALE: u8 = 2;
const EXPANSION: u8 = 3;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Balances {
    pub electricity: i64,
    pub hardware: i64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Factory {
        factory_id: String,
        display_name: String,
        tags: Vec<String>,
        electricity: i64,
        hardware: i64,
    },
    Recipe {
        recipe_id: String,
        /// Product kinds in produce order followed by byproduct order.
        /// Repeated kinds are distinct reads, even after reaching rank zero.
        outputs: Vec<String>,
        bottleneck_tags: Vec<String>,
        /// One entry per completed output lookup. None means absent profile.
        roles: Vec<Option<String>>,
        /// One entry per completed bottleneck lookup.
        stocks: Vec<i64>,
        balances: Option<Balances>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadRole { index: usize },
    ReadStock { index: usize },
    ReadBalances,
    Rank { priority: u8 },
    InvalidPrefix,
}

fn keyword_rank<'a>(
    tokens: impl Iterator<Item = &'a str> + Clone,
    balances: Balances,
    fallback: u8,
) -> u8 {
    let has = |keywords: &[&str]| {
        tokens.clone().any(|token| {
            keywords.iter().any(|word| {
                token
                    .as_bytes()
                    .windows(word.len())
                    .any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
            })
        })
    };
    // Repair is unconditionally a survival keyword in the current version,
    // including when hardware is above its critical floor.
    if (balances.hardware <= 3 && has(&["repair"]))
        || has(&[
            "survival",
            "lifeline",
            "life",
            "repair",
            "maintenance",
            "critical",
            "bootstrap",
            "food",
            "oxygen",
            "water",
        ])
    {
        SURVIVAL
    } else if has(&["power", "energy", "electricity", "battery", "grid"]) {
        if balances.electricity <= 5 {
            SURVIVAL
        } else {
            ENERGY
        }
    } else if has(&[
        "throughput",
        "automation",
        "industry",
        "production",
        "factory",
    ]) {
        SCALE
    } else if has(&["expand", "outpost", "colony", "colonize", "frontier"]) {
        EXPANSION
    } else {
        fallback
    }
}

fn role_rank(tag: &str) -> Option<u8> {
    [
        ("survival", SURVIVAL),
        ("energy", ENERGY),
        ("scale", SCALE),
        ("explore", EXPANSION),
        ("governance", EXPANSION),
    ]
    .into_iter()
    .find_map(|(name, rank)| tag.trim().eq_ignore_ascii_case(name).then_some(rank))
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::{InvalidPrefix, Rank, ReadBalances, ReadRole, ReadStock};
    match input {
        Input::Factory {
            factory_id,
            display_name,
            tags,
            electricity,
            hardware,
        } => {
            let tokens = [factory_id.as_str(), display_name.as_str()]
                .into_iter()
                .chain(tags.iter().map(String::as_str));
            let balances = Balances {
                electricity,
                hardware,
            };
            Rank {
                priority: keyword_rank(tokens, balances, EXPANSION),
            }
        }
        Input::Recipe {
            recipe_id,
            outputs,
            bottleneck_tags,
            roles,
            stocks,
            balances,
        } => {
            if roles.len() > outputs.len() || stocks.len() > bottleneck_tags.len() {
                return InvalidPrefix;
            }
            if roles.len() < outputs.len() {
                return if stocks.is_empty() && balances.is_none() {
                    ReadRole { index: roles.len() }
                } else {
                    InvalidPrefix
                };
            }
            let mut pressure = false;
            for (index, tag) in bottleneck_tags.iter().enumerate() {
                let Some(&stock) = stocks.get(index) else {
                    return if balances.is_none() {
                        ReadStock { index }
                    } else {
                        InvalidPrefix
                    };
                };
                let floor = match tag.as_str() {
                    "iron_ingot" | "copper_wire" => 8,
                    _ => 4,
                };
                if stock <= floor {
                    if index + 1 != stocks.len() {
                        return InvalidPrefix;
                    }
                    pressure = true;
                    break;
                }
            }
            let Some(balances) = balances else {
                return ReadBalances;
            };
            let baseline = roles
                .iter()
                .flatten()
                .filter_map(|tag| role_rank(tag))
                .min()
                .unwrap_or_else(|| {
                    let tokens = std::iter::once(recipe_id.as_str())
                        .chain(outputs.iter().map(String::as_str));
                    keyword_rank(tokens, balances, SCALE)
                });
            Rank {
                priority: baseline.saturating_sub(u8::from(pressure)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Balances, Decision::*, Input, decide};

    const NORMAL: Balances = Balances {
        electricity: 6,
        hardware: 4,
    };

    fn recipe(roles: &[Option<&str>], stocks: &[i64], balances: Option<Balances>) -> Input {
        Input::Recipe {
            recipe_id: "outpost".into(),
            outputs: vec!["x".into(), "x".into()],
            bottleneck_tags: vec!["iron_ingot".into(), "custom".into()],
            roles: roles.iter().map(|r| r.map(String::from)).collect(),
            stocks: stocks.into(),
            balances,
        }
    }

    #[test]
    fn read_order_matches_native_short_circuit_and_rejects_extra_reads() {
        let one = [Some("survival")];
        let both = [one[0], None];
        assert_eq!(decide(recipe(&[], &[], None)), ReadRole { index: 0 });
        assert_eq!(decide(recipe(&one, &[], None)), ReadRole { index: 1 });
        assert_eq!(decide(recipe(&both, &[], None)), ReadStock { index: 0 });
        assert_eq!(decide(recipe(&both, &[9], None)), ReadStock { index: 1 });
        assert_eq!(decide(recipe(&both, &[8], None)), ReadBalances);
        let low = recipe(&both, &[8], Some(NORMAL));
        assert_eq!(decide(low), Rank { priority: 0 });
        for invalid in [
            recipe(&one, &[8], None),
            recipe(&one, &[], Some(NORMAL)),
            recipe(&[None; 3], &[], None),
            recipe(&both, &[9], Some(NORMAL)),
            recipe(&both, &[8, 4], None),
            recipe(&both, &[9, 5, 9], Some(NORMAL)),
        ] {
            assert_eq!(decide(invalid), InvalidPrefix);
        }
    }

    #[test]
    fn known_roles_override_keywords_and_pressure_only_promotes_one_rank() {
        for (roles, expected) in [
            ([None, Some("other")], 3),
            ([Some("governance"), Some("explore")], 3),
            ([Some("scale"), Some("explore")], 2),
            ([Some("scale"), Some(" Energy ")], 1),
            ([Some("survival"), Some("scale")], 0),
        ] {
            let rank = |stocks: &[i64]| decide(recipe(&roles, stocks, Some(NORMAL)));
            assert_eq!(rank(&[9, 5]), Rank { priority: expected });
            let priority = expected.saturating_sub(1);
            for stocks in [&[8][..], &[9, 4], &[-1]] {
                assert_eq!(rank(stocks), Rank { priority });
            }
        }
    }

    #[test]
    fn factories_use_all_tokens_and_energy_boundary() {
        for (id, name, tag, power, priority) in [
            ("other", "plant", "", 0, 3),
            ("factory", "colony", "explore", 5, 2),
            ("factory", "GRID", "frontier", 6, 1),
            ("factory", "GRID", "frontier", 5, 0),
            ("battery", "factory", "auto-REPAIR", 6, 0),
        ] {
            assert_eq!(
                decide(Input::Factory {
                    factory_id: id.into(),
                    display_name: name.into(),
                    tags: vec![tag.into()],
                    electricity: power,
                    hardware: 4,
                }),
                Rank { priority }
            );
        }
    }
}
