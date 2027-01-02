//! Site output scaling. Pin product, recipe, site and the environment to
//! the same paid view. Reuse industrial.subsurface_reveal Product and
//! Recipe on the original strings, NOT its first-match completion scan.
//! A positive ore product outranks an extraction recipe on the same row.
//!
//! For Hot keep the registry presence test before decoding. A failed
//! Hot registry decode or absent site supplies null. For Paged load the
//! paid spatial projection at the first scalable row and reuse that view.
//! A failed Paged decode, failed read or cancellation aborts the operation.
//! Never turn such an error into an absent site. Only Lookup requests a
//! site. Pass the exact selected string to Scale, not a normalized stack.
//!
//! Admission uses Amount even for a nonpositive result. For the later
//! production list, keep original rows when the native scaling pass was
//! skipped. Otherwise run the full pass again, retain only keep=true
//! and preserve order. Quote checks use that same transformed list before
//! the host validates the rest of the nominal preview.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Product {
    ReadSite,
    Next,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Recipe {
    ReadSite,
    ReadProducts,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fragment {
    Metal,
    Silicate,
    Ice,
    Carbon,
    Composite,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Product,
    Recipe,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Choose {
        nominal: i64,
        product: Product,
        recipe: Recipe,
    },
    Scale {
        nominal: i64,
        key: String,
        #[serde(deserialize_with = "Option::deserialize")]
        fragment: Option<Fragment>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Lookup { basis: Basis },
    Amount { amount: i64, keep: bool },
}

// Same column order as canonical_extraction_yield_key. Alias trimming
// happens here only, not during the raw Product and Recipe checks.
fn yield_bps(fragment: Fragment, key: &str) -> i128 {
    let rates = match fragment {
        Fragment::Metal => [15_000, 14_000, 6_000, 4_000, 2_500, 3_000],
        Fragment::Silicate => [7_000, 6_500, 12_500, 4_000, 4_500, 3_500],
        Fragment::Ice => [4_500, 4_000, 5_500, 12_500, 15_000, 9_500],
        Fragment::Carbon => [5_500, 5_500, 6_000, 15_000, 10_500, 14_500],
        Fragment::Composite => [11_500, 11_000, 10_000, 11_000, 9_000, 12_000],
    };
    let column = match key.trim() {
        "iron_ore" | "fragment_iron_vein" | "recipe.miner.extract_iron_ore" => 0,
        "copper_ore" | "fragment_copper_vein" | "recipe.miner.extract_copper_ore" => 1,
        "silicate_ore" | "fragment_silicate_vein" | "recipe.miner.extract_silicate_ore" => 2,
        "carbon_fuel" | "fragment_carbon_vein" | "recipe.miner.extract_carbon_fuel" => 3,
        "water_ice_fuel" | "ice_fuel" | "coolant_precursor" => 4,
        "resin_precursor" | "polymer_resin" | "organic_precursor" => 5,
        _ => return 10_000,
    };
    rates[column]
}

fn amount(value: i64) -> Decision {
    Decision::Amount {
        amount: value,
        keep: value > 0,
    }
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Choose {
            nominal,
            product,
            recipe,
        } => {
            if nominal <= 0 {
                return amount(nominal);
            }
            match (product, recipe) {
                (Product::ReadSite, _) => Decision::Lookup {
                    basis: Basis::Product,
                },
                (_, Recipe::ReadSite) => Decision::Lookup {
                    basis: Basis::Recipe,
                },
                _ => amount(nominal),
            }
        }
        Input::Scale {
            nominal,
            key,
            fragment,
        } => match fragment {
            Some(site) if nominal > 0 => {
                // Native conversion narrows after division, even above i64::MAX.
                amount((i128::from(nominal) * yield_bps(site, &key) / 10_000) as i64)
            }
            _ => amount(nominal),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Basis, Decision::*, Fragment::*, Input::*, Product, Recipe, amount, decide, yield_bps,
    };

    #[test]
    fn product_precedence_and_recipe_only_lookup() {
        let choose = |product, recipe| {
            decide(Choose {
                nominal: 3,
                product,
                recipe,
            })
        };
        for r in [Recipe::ReadProducts, Recipe::ReadSite] {
            assert_eq!(
                choose(Product::ReadSite, r),
                Lookup {
                    basis: Basis::Product
                }
            );
        }
        assert_eq!(
            choose(Product::Next, Recipe::ReadSite),
            Lookup {
                basis: Basis::Recipe
            }
        );
        assert_eq!(choose(Product::Next, Recipe::ReadProducts), amount(3));
    }

    #[test]
    fn no_nonpositive_lookup_even_for_mining_recipes() {
        for nominal in [i64::MIN, -1, 0] {
            let out = decide(Choose {
                nominal,
                product: Product::Next,
                recipe: Recipe::ReadSite,
            });
            assert_eq!(
                out,
                Amount {
                    amount: nominal,
                    keep: false
                }
            );
        }
    }

    #[test]
    fn all_site_material_columns() {
        for (key, expected) in [
            ("iron_ore", [30, 14, 9, 11, 23]),
            ("copper_ore", [28, 13, 8, 11, 22]),
            ("silicate_ore", [12, 25, 11, 12, 20]),
            ("carbon_fuel", [8, 8, 25, 30, 22]),
            ("water_ice_fuel", [5, 9, 30, 21, 18]),
            ("resin_precursor", [6, 7, 19, 29, 24]),
        ] {
            for (site, value) in [Metal, Silicate, Ice, Carbon, Composite]
                .into_iter()
                .zip(expected)
            {
                let scaled = decide(Scale {
                    key: key.into(),
                    nominal: 20,
                    fragment: Some(site),
                });
                assert_eq!(scaled, amount(value));
            }
        }
    }

    #[test]
    fn aliases_are_exact_and_not_every_extraction_name_is_known() {
        for (name, expected) in [
            (" fragment_iron_vein ", 15_000),
            ("recipe.miner.extract_copper_ore", 14_000),
            ("fragment_silicate_vein", 6_000),
            ("recipe.miner.extract_carbon_fuel", 4_000),
            ("coolant_precursor", 2_500),
            ("ice_fuel", 2_500),
            ("organic_precursor", 3_000),
            ("polymer_resin", 3_000),
            ("recipe.miner.extract_water_ice_fuel", 10_000),
            ("IRON_ORE", 10_000),
        ] {
            assert_eq!(yield_bps(Metal, name), expected);
        }
    }

    #[test]
    fn floor_and_missing_site() {
        let scale = |nominal, fragment| {
            decide(Scale {
                nominal,
                key: "water_ice_fuel".into(),
                fragment,
            })
        };
        assert_eq!(
            scale(3, Some(Metal)),
            Amount {
                amount: 0,
                keep: false
            }
        );
        assert_eq!(scale(4, Some(Metal)), amount(1));
        assert_eq!(scale(3, None), amount(3));
    }

    #[test]
    fn wide_product_then_native_narrowing() {
        let scaled = decide(Scale {
            nominal: i64::MAX,
            key: "iron_ore".into(),
            fragment: Some(Metal),
        });
        assert_eq!(
            scaled,
            Amount {
                amount: -4_611_686_018_427_387_906,
                keep: false
            }
        );
    }

    #[test]
    fn missing_projection_is_not_an_empty_site() {
        use serde_json::{from_value, json};
        for invalid in [
            json!({"kind":"scale","nominal":9,"key":"iron_ore"}),
            json!({"kind":"scale","nominal":9,"key":"iron_ore","fragment":"invalid"}),
            json!({"kind":"choose","nominal":9,"product":{"kind":"read_site"}}),
        ] {
            assert!(from_value::<super::Input>(invalid).is_err());
        }
    }
}
