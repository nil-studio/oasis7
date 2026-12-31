//! Freeze recipe terms after the Hot/Paged gate, before spatial scaling and
//! resource checks. Bind the tag cursor, raw catalog plan and origins to the
//! same paid snapshot. Replay uses persisted terms. No action is authorized here.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Tags {
    #[serde(deserialize_with = "Option::deserialize")]
    quantum: Option<u32>,
    #[serde(deserialize_with = "Option::deserialize")]
    surcharge_bps: Option<u32>,
    ladder: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    recipe: String,
    batches: u32,
    durability_ppm: i64,
    tags: Tags,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    power: i64,
    ticks: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    base: Terms,
    // Equality of every submitted plan field except power and duration.
    same_shape: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Start with null, null, false. Carry the result through every page:
    // bottleneck, preferred factory, factory profile, then factory spec.
    Tags {
        before: Tags,
        rows: Vec<String>,
    },
    Quote {
        context: Context,
        base: Terms,
        preset: bool,
    },
    Schedule {
        context: Context,
        plan: Terms,
        #[serde(deserialize_with = "Option::deserialize")]
        catalog: Option<Catalog>,
        from_module_resolution: bool,
        is_emergency_power: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Scanned { tags: Tags },
    Priced { terms: Terms },
    Unavailable,
    Invalid,
}

fn scan(mut tags: Tags, rows: Vec<String>) -> Decision {
    if rows.is_empty() || rows.len() > 32 || tags.quantum == Some(0) {
        return Decision::Invalid;
    }
    for row in rows {
        let tag = row.trim();
        if tags.quantum.is_none() {
            tags.quantum = tag
                .strip_prefix("pacing:throughput_quantum_k:")
                .and_then(|raw| raw.parse().ok())
                .filter(|&n| n > 0);
        }
        if tags.surcharge_bps.is_none() {
            tags.surcharge_bps = tag
                .strip_prefix("durability:surcharge_bps:")
                .and_then(|raw| raw.parse().ok());
        }
        tags.ladder |= tag.eq_ignore_ascii_case("pacing:batch_ladder:v1");
    }
    Decision::Scanned { tags }
}

struct Presets {
    quantum: u32,
    counts: [u32; 3],
    mining: bool,
}

fn presets(recipe: &str) -> Option<Presets> {
    let (quantum, counts, mining) = match recipe {
        "recipe.smelter.iron_ingot" | "recipe.smelter.copper_wire" => (2, [2, 6, 12], false),
        "recipe.smelter.polymer_resin" | "recipe.smelter.alloy_plate"
        | "recipe.assembler.gear" | "recipe.assembler.control_chip"
        | "recipe.assembler.motor_mk1" | "recipe.assembler.sensor_pack" => (1, [1, 2, 4], false),
        "recipe.assembler.logistics_drone" | "recipe.assembler.module_rack"
        | "recipe.assembler.factory_core" => (1, [1, 2, 3], false),
        "recipe.miner.extract_iron_ore" | "recipe.miner.extract_copper_ore"
        | "recipe.miner.extract_carbon_fuel" => (2, [1, 2, 4], true),
        _ => return None,
    };
    Some(Presets {
        quantum,
        counts,
        mining,
    })
}

impl Context {
    fn invalid(&self) -> bool {
        self.batches == 0 || self.tags.quantum == Some(0)
    }

    fn quantum(&self) -> Option<u32> {
        self.tags.quantum.or_else(|| {
            let spec = presets(&self.recipe)?;
            (self.tags.ladder && !spec.mining).then_some(spec.quantum)
        })
    }

    fn power(&self, base: i64) -> Option<i64> {
        if base < 0 {
            return None;
        }
        if self.durability_ppm >= 500_000 {
            return Some(base);
        }
        let factor = 10_000 + i128::from(self.tags.surcharge_bps.unwrap_or(2500));
        i64::try_from((i128::from(base) * factor + 9999) / 10_000).ok()
    }

    fn quote(&self, base: Terms, preset: bool) -> Option<Terms> {
        let spec = presets(&self.recipe)?;
        let quantum = if preset {
            if !spec.counts.contains(&self.batches) {
                return None;
            }
            Some(self.tags.quantum.unwrap_or(spec.quantum))
        } else {
            self.quantum()
        };
        Some(Terms {
            power: self.power(base.power)?,
            ticks: quantum.map_or(base.ticks, |k| self.batches.div_ceil(k)),
        })
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Tags { before, rows } => scan(before, rows),
        Input::Quote {
            context,
            base,
            preset,
        } => {
            if context.invalid() {
                return Invalid;
            }
            match context.quote(base, preset) {
                Some(terms) => Priced { terms },
                None => Unavailable,
            }
        }
        Input::Schedule {
            context,
            plan,
            catalog,
            from_module_resolution,
            is_emergency_power,
        } => {
            if context.invalid() {
                return Invalid;
            }
            let priced = !from_module_resolution
                && catalog.is_some_and(|row| {
                    row.same_shape
                        && (context.quote(row.base, false) == Some(plan)
                            || context.quote(row.base, true) == Some(plan))
                });
            // Negative power must reach the existing resource rejection in order.
            let power = if priced || is_emergency_power || plan.power < 0 {
                plan.power
            } else {
                context.power(plan.power).unwrap_or(i64::MAX)
            };
            let floor = context.quantum().map_or(1, |k| context.batches.div_ceil(k));
            let ticks = plan.ticks.max(floor);
            Priced {
                terms: Terms { power, ticks },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, Context, Decision, Input, Tags, Terms, decide};

    fn iron() -> Context {
        Context {
            recipe: "recipe.smelter.iron_ingot".into(),
            batches: 6,
            durability_ppm: 499_999,
            tags: Tags::default(),
        }
    }

    fn priced(power: i64, ticks: u32) -> Decision {
        Decision::Priced {
            terms: Terms { power, ticks },
        }
    }

    fn submit(context: Context, plan: Terms, same: bool, module: bool, sos: bool) -> Decision {
        decide(Input::Schedule {
            context,
            plan,
            catalog: Some(Catalog {
                base: Terms { power: 48, ticks: 1 },
                same_shape: same,
            }),
            from_module_resolution: module,
            is_emergency_power: sos,
        })
    }

    #[test]
    fn first_valid_tag_of_each_kind_survives_pages() {
        let page = |before, rows: &[&str]| {
            let rows = rows.iter().map(|s| s.to_string()).collect();
            let Decision::Scanned { tags } = decide(Input::Tags { before, rows }) else {
                panic!("valid page");
            };
            tags
        };
        let first = page(Tags::default(), &[
            "pacing:throughput_quantum_k:0", " PACING:BATCH_LADDER:V1 ",
            "durability:surcharge_bps:4294967296", "durability:surcharge_bps:0",
        ]);
        let tags = page(first, &[
            "pacing:throughput_quantum_k:3 ", "pacing:throughput_quantum_k:1",
            "durability:surcharge_bps:500",
        ]);
        assert_eq!(tags.quantum, Some(3));
        assert_eq!(tags.surcharge_bps, Some(0));
        assert!(tags.ladder);
        let mut c = iron();
        assert_eq!(c.power(1), Some(2));
        c.tags = tags;
        assert_eq!(c.power(1), Some(1));
    }

    #[test]
    fn canonical_direct_and_preset_preserve_frozen_cost_only_for_exact_plans() {
        for ticks in [1, 3] {
            let plan = Terms { power: 60, ticks };
            assert_eq!(submit(iron(), plan, true, false, false), priced(60, ticks));
            assert_eq!(submit(iron(), plan, false, false, false), priced(75, ticks));
            assert_eq!(submit(iron(), plan, true, true, false), priced(75, ticks));
            assert_eq!(submit(iron(), plan, true, true, true), priced(60, ticks));
        }
        let changed = Terms { power: 60, ticks: 2 };
        assert_eq!(submit(iron(), changed, true, false, false), priced(75, 2));
    }

    #[test]
    fn duration_floor_also_applies_to_emergency_and_negative_power() {
        for (power, ticks) in [(-1, 0), (17, 1), (19, 9)] {
            let mut c = iron();
            c.tags.ladder = true;
            let got = submit(c, Terms { power, ticks }, true, true, power > 0);
            assert_eq!(got, priced(power, ticks.max(3)));
        }
    }

    #[test]
    fn mining_ladder_is_preset_only_unless_explicitly_paced() {
        let mut c = iron();
        c.recipe = "recipe.miner.extract_iron_ore".into();
        c.batches = 4;
        c.tags.ladder = true;
        let base = Terms { power: 12, ticks: 1 };
        assert_eq!(c.quote(base, false), Some(Terms { power: 15, ticks: 1 }));
        assert_eq!(c.quote(base, true), Some(Terms { power: 15, ticks: 2 }));
        c.tags.quantum = Some(1);
        assert_eq!(c.quote(base, false), Some(Terms { power: 15, ticks: 4 }));
        c.batches = 3;
        assert_eq!(c.quote(base, true), None);
    }

    #[test]
    fn checked_quote_overflow_and_saturating_schedule_are_distinct() {
        let plan = Terms { power: i64::MAX, ticks: 1 };
        let quote = |context| decide(Input::Quote {
            context,
            base: plan,
            preset: false,
        });
        assert_eq!(quote(iron()), Decision::Unavailable);
        assert_eq!(submit(iron(), plan, false, true, false), priced(i64::MAX, 1));
        let mut c = iron();
        c.durability_ppm = 500_000;
        assert_eq!(quote(c), priced(i64::MAX, 1));
    }

    #[test]
    fn custom_plans_keep_explicit_pacing_without_a_catalog() {
        let mut context = iron();
        context.recipe = "custom".into();
        context.batches = u32::MAX;
        context.tags.quantum = Some(2);
        let plan = Terms { power: 3, ticks: 0 };
        assert_eq!(context.quote(plan, false), None);
        let got = decide(Input::Schedule {
            context,
            plan,
            catalog: None,
            from_module_resolution: false,
            is_emergency_power: false,
        });
        assert_eq!(got, priced(4, 2_147_483_648));
    }

    #[test]
    fn reject_invalid_pages_and_zero_quantum() {
        let mut c = iron();
        c.tags.quantum = Some(0);
        assert_eq!(submit(c, Terms { power: 1, ticks: 1 }, false, true, false), Decision::Invalid);
        let before = Tags::default();
        assert_eq!(decide(Input::Tags { before, rows: vec![] }), Decision::Invalid);
        let rows = vec![String::new(); 33];
        assert_eq!(decide(Input::Tags { before, rows }), Decision::Invalid);
    }
}
