//! Delegated ScheduleEssentialRecipe and ScheduleRecipe electricity only.
//! Recheck on commit. Bind every continuation to the same action, factory,
//! recipe, accepted batches and paid snapshot. Keep the grant, remaining
//! allowance, quote expiry and all debits on the host. Never price a module
//! request from desired batches. A failed read or guest call aborts.
//!
//! Read the builtin/progression base first. Use industrial.recipe_pacing
//! Quote terms for world and eligible liquidity plans. Preserve canonical
//! counts before mining fallback. Only a successful domain miss is null.
//! ReadPreset resolves pacing then the optional preset before Compare,
//! even for an exact world match. Without ReadPreset pass null to Compare.
//! List handles are injective over exact ordered (raw kind, amount) rows
//! including repeats. Reason handles retain exact text. Share both tables
//! across the four plans. Never use normalized keys or a lossy digest.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    batches: u32,
    consume: u64,
    produce: u64,
    byproducts: u64,
    power: i64,
    ticks: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    reason: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Base {
        essential: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        power: Option<i64>,
    },
    World {
        #[serde(deserialize_with = "Option::deserialize")]
        power: Option<i64>,
    },
    Presets {
        batches: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        counts: Option<[u32; 3]>,
    },
    Compare {
        submitted: Plan,
        base: Plan,
        world: Plan,
        #[serde(deserialize_with = "Option::deserialize")]
        preset: Option<Plan>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadWorld,
    ReadPresets,
    ReadPreset,
    Compare,
    DomainQuoteUnsupported,
    DomainQuotePlanMismatch,
    DomainQuoteInvalid,
    Quote { units: u64 },
}

fn quote(power: i64) -> Decision {
    use self::Decision::*;
    match u64::try_from(power) {
        Ok(units) => Quote { units },
        Err(_) => DomainQuoteInvalid,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Base { power: None, .. } | Input::World { power: None } => DomainQuoteUnsupported,
        Input::Base {
            essential: true,
            power: Some(power),
        } => quote(power),
        Input::Base { .. } => ReadWorld,
        Input::World { .. } => ReadPresets,
        Input::Presets { batches, counts } => {
            if counts.is_some_and(|values| values.contains(&batches)) {
                ReadPreset
            } else {
                Compare
            }
        }
        Input::Compare {
            submitted,
            base,
            world,
            preset,
        } => {
            let legacy = world.power == base.power && submitted == base;
            if submitted != world && preset != Some(submitted) && !legacy {
                DomainQuotePlanMismatch
            } else {
                quote(world.power)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Input, Plan, decide};
    use serde_json::json;

    fn plan(power: i64, ticks: u32) -> Plan {
        Plan {
            batches: 6,
            consume: 11,
            produce: 12,
            byproducts: 13,
            power,
            ticks,
            reason: None,
        }
    }

    fn compare(submitted: Plan, world: Plan, preset: Option<Plan>) -> super::Decision {
        decide(Input::Compare {
            submitted,
            base: plan(48, 1),
            world,
            preset,
        })
    }

    #[test]
    fn only_essential_prices_the_base_immediately() {
        let base = |essential, power| decide(Input::Base { essential, power });
        assert_eq!(base(true, None), DomainQuoteUnsupported);
        assert_eq!(base(false, None), DomainQuoteUnsupported);
        assert_eq!(base(true, Some(-1)), DomainQuoteInvalid);
        assert_eq!(base(true, Some(0)), Quote { units: 0 });
        assert_eq!(base(false, Some(48)), ReadWorld);
    }

    #[test]
    fn world_is_required_even_when_a_preset_might_match() {
        let world = |power| decide(Input::World { power });
        assert_eq!(world(None), DomainQuoteUnsupported);
        assert_eq!(world(Some(48)), ReadPresets);
        let read = |batches, counts| decide(Input::Presets { batches, counts });
        assert_eq!(read(6, None), Compare);
        assert_eq!(read(6, Some([1, 2, 4])), Compare);
        assert_eq!(read(6, Some([2, 6, 12])), ReadPreset);
    }

    #[test]
    fn exact_world_and_preset_always_use_world_cost() {
        let world = plan(60, 1);
        let preset = plan(60, 3);
        let expected = Quote { units: 60 };
        assert_eq!(compare(world, world, None), expected);
        assert_eq!(compare(preset, world, None), DomainQuotePlanMismatch);
        assert_eq!(compare(preset, world, Some(preset)), expected);
        let different = plan(42, 3);
        assert_eq!(compare(different, world, Some(different)), expected);
    }

    #[test]
    fn legacy_can_differ_in_duration_but_never_waives_a_surcharge() {
        let legacy = plan(48, 1);
        let accept = compare(legacy, plan(48, 3), None);
        assert_eq!(accept, Quote { units: 48 });
        let reject = compare(legacy, plan(60, 3), None);
        assert_eq!(reject, DomainQuotePlanMismatch);
    }

    #[test]
    fn matching_terms_do_not_hide_other_plan_changes() {
        let p = plan(60, 3);
        for submitted in [
            Plan { batches: 2, ..p },
            Plan { consume: 8, ..p },
            Plan { produce: 9, ..p },
            Plan {
                byproducts: 10,
                ..p
            },
            Plan {
                reason: Some(1),
                ..p
            },
        ] {
            assert_eq!(compare(submitted, p, Some(p)), DomainQuotePlanMismatch);
        }
    }

    #[test]
    fn mismatch_precedes_unsigned_conversion() {
        let world = plan(-1, 3);
        let mismatch = compare(plan(60, 3), world, None);
        assert_eq!(mismatch, DomainQuotePlanMismatch);
        assert_eq!(compare(world, world, None), DomainQuoteInvalid);
    }

    #[test]
    fn explicit_absence_and_exact_preset_array_are_required() {
        let decode = serde_json::from_value::<Input>;
        assert!(decode(json!({"kind":"base","essential":true})).is_err());
        let mut item = json!({"kind":"presets","batches":6,"counts":[2,6]});
        assert!(decode(item.clone()).is_err());
        item["counts"] = json!([2, 6, 12]);
        let bytes = serde_cbor::to_vec(&item).unwrap();
        assert_eq!(decide(serde_cbor::from_slice(&bytes).unwrap()), ReadPreset);
        item["cost"] = json!(0);
        assert!(decode(item).is_err());
    }
}
