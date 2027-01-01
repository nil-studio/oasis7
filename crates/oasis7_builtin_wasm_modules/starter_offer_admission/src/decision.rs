//! Shared validate_offer path after the caller's construction or publication
//! checks. Bind each step to the same offer, clock and ordered map cursors.
//! Reuse starter.package_quote and the host digest, then starter.slot_admission
//! with exact revisions. A refusal or failed read stops the sequence.
//! Site/factory sets are private to this offer. Only insert on request.
//! Null supplier or stock means a paid miss, never a read failure.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    materials: BTreeMap<String, i64>,
    electricity: i64,
    digest: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Header {
        offer_id: String,
        supplier_id: String,
        revision: u64,
        world_binding: String,
        slots: u64,
        profile_id: String,
        profile_revision: u64,
        factory_kind: String,
        recipe_id: String,
        input_batches: u32,
        published_at: u64,
        now: u64,
    },
    Manufactured {
        found: bool,
    },
    StarterClaim {
        found: bool,
    },
    AgentClaim {
        found: bool,
    },
    Obligation {
        pinned: Package,
        current: Package,
    },
    // Exhaustion after the last successful power step leads to Supplier.
    Slot {
        key: String,
        slot_id: String,
    },
    Site {
        inserted: bool,
    },
    Factory {
        inserted: bool,
    },
    Power {
        total: i64,
        construction: i64,
        recipe: i64,
    },
    Supplier {
        total: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        electricity: Option<i64>,
    },
    // Bind slots to the count checked at Header. Visit materials in key order.
    Material {
        slots: u64,
        amount: i64,
    },
    Stock {
        material: String,
        required: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<i64>,
    },
    MaterialsExhausted {},
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadManufactured,
    ReadStarterClaim,
    ReadAgentClaim,
    ReadPackage,
    NextSlot { total: i64 },
    InsertSite,
    InsertFactory,
    ValidateExactSlot,
    // Read the supplier ledger once, even for an empty materials map.
    OpenLedger,
    NextMaterial,
    ReadStock { required: i64 },
    Admit,
    InvalidIdentity,
    OfferInvalid,
    RecipeObligationChanged,
    DuplicateSlot,
    PowerOverflow,
    SupplierMissing,
    SupplierPowerInsufficient,
    MaterialOverflow,
    SupplierMaterialInsufficient { material: String },
}

fn invalid(id: &str) -> bool {
    id.is_empty() || id.len() > 128 || id.trim() != id
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Header {
            offer_id,
            supplier_id,
            revision,
            world_binding,
            slots,
            profile_id,
            profile_revision,
            factory_kind,
            recipe_id,
            input_batches,
            published_at,
            now,
        } => {
            if invalid(&offer_id) || invalid(&supplier_id) {
                InvalidIdentity
            } else if revision != 1
                || world_binding.is_empty()
                || !(1..=128).contains(&slots)
                || profile_id != "ordinary-industrial-starter-v1"
                || profile_revision != 1
                || factory_kind != "factory.smelter.mk1"
                || recipe_id != "recipe.smelter.iron_ingot"
                || !(1..=16).contains(&input_batches)
                || published_at > now
            {
                OfferInvalid
            } else {
                ReadManufactured
            }
        }
        Input::Manufactured { found: false } => ReadStarterClaim,
        Input::StarterClaim { found: false } => ReadAgentClaim,
        Input::AgentClaim { found: false } => ReadPackage,
        Input::Manufactured { .. } | Input::StarterClaim { .. } | Input::AgentClaim { .. } => {
            OfferInvalid
        }
        Input::Obligation { pinned, current } => {
            if pinned == current {
                NextSlot { total: 0 }
            } else {
                RecipeObligationChanged
            }
        }
        Input::Slot { key, slot_id } => {
            if invalid(&key) {
                InvalidIdentity
            } else if key != slot_id {
                DuplicateSlot
            } else {
                InsertSite
            }
        }
        Input::Site { inserted: true } => InsertFactory,
        Input::Factory { inserted: true } => ValidateExactSlot,
        Input::Site { .. } | Input::Factory { .. } => DuplicateSlot,
        Input::Power {
            total,
            construction,
            recipe,
        } => total
            .checked_add(construction)
            .and_then(|value| value.checked_add(recipe))
            .map_or(PowerOverflow, |total| NextSlot { total }),
        Input::Supplier { total, electricity } => match electricity {
            None => SupplierMissing,
            Some(value) if value < total => SupplierPowerInsufficient,
            Some(_) => OpenLedger,
        },
        Input::Material { slots, amount } => {
            if !(1..=128).contains(&slots) {
                return OfferInvalid;
            }
            amount
                .checked_mul(slots as i64)
                .map_or(MaterialOverflow, |required| ReadStock { required })
        }
        Input::Stock {
            material,
            required,
            available,
        } => {
            if available.unwrap_or(0) < required {
                SupplierMaterialInsufficient { material }
            } else {
                NextMaterial
            }
        }
        Input::MaterialsExhausted {} => Admit,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, decide};
    use serde_json::{Value, json};

    fn run(value: Value) -> Decision {
        decide(serde_json::from_value(value).unwrap())
    }

    #[test]
    fn identity_precedes_header_and_counts_bytes() {
        let mut v = json!({
            "kind": "header", "offer_id": "é".repeat(64), "supplier_id": "a b",
            "revision": 1, "world_binding": " ", "slots": 128,
            "profile_id": "ordinary-industrial-starter-v1", "profile_revision": 1,
            "factory_kind": "factory.smelter.mk1", "recipe_id": "recipe.smelter.iron_ingot",
            "input_batches": 16, "published_at": 7, "now": 7
        });
        assert_eq!(run(v.clone()), ReadManufactured);
        for key in ["slots", "input_batches", "published_at"] {
            let mut bad = v.clone();
            bad[key] = json!(129);
            assert_eq!(run(bad), OfferInvalid);
        }
        v["slots"] = json!(0);
        v["offer_id"] = json!("é".repeat(65));
        assert_eq!(run(v), InvalidIdentity);
    }

    #[test]
    fn supplier_checks_stop_at_first_hit() {
        assert_eq!(decide(Input::Manufactured { found: false }), ReadStarterClaim);
        assert_eq!(decide(Input::StarterClaim { found: false }), ReadAgentClaim);
        assert_eq!(decide(Input::AgentClaim { found: false }), ReadPackage);
        for kind in ["manufactured", "starter_claim", "agent_claim"] {
            assert_eq!(run(json!({"kind": kind, "found": true})), OfferInvalid);
        }
    }

    #[test]
    fn any_package_drift_blocks_slots() {
        let p = json!({"materials": {"ore": 2}, "electricity": 3, "digest": "a"});
        let check = |current: Value| {
            run(json!({"kind": "obligation", "pinned": p, "current": current}))
        };
        assert_eq!(check(p.clone()), NextSlot { total: 0 });
        for field in ["digest", "electricity", "materials"] {
            let mut changed = p.clone();
            changed[field] = match field {
                "digest" => json!("b"),
                "electricity" => json!(4),
                _ => json!({"ore": 1}),
            };
            assert_eq!(check(changed), RecipeObligationChanged);
        }
    }

    #[test]
    fn unique_site_and_factory_precede_exact_slot_checks() {
        let key = |key| run(json!({"kind": "slot", "key": key, "slot_id": "s"}));
        assert_eq!(key(" s"), InvalidIdentity);
        assert_eq!(key("t"), DuplicateSlot);
        assert_eq!(key("s"), InsertSite);
        assert_eq!(decide(Input::Site { inserted: false }), DuplicateSlot);
        assert_eq!(decide(Input::Site { inserted: true }), InsertFactory);
        assert_eq!(decide(Input::Factory { inserted: false }), DuplicateSlot);
        assert_eq!(decide(Input::Factory { inserted: true }), ValidateExactSlot);
    }

    #[test]
    fn checked_adds_cannot_cancel_an_intermediate_overflow() {
        let power = |total, construction, recipe| {
            decide(Input::Power {
                total,
                construction,
                recipe,
            })
        };
        assert_eq!(power(i64::MAX, 1, -1), PowerOverflow);
        assert_eq!(power(i64::MAX - 1, 1, 1), PowerOverflow);
        assert_eq!(power(8, 4, 3), NextSlot { total: 15 });
    }

    #[test]
    fn power_then_materials_use_inclusive_balances_and_missing_stock_is_zero() {
        let power = |electricity| {
            decide(Input::Supplier {
                total: 3,
                electricity,
            })
        };
        assert_eq!(power(None), SupplierMissing);
        assert_eq!(power(Some(2)), SupplierPowerInsufficient);
        assert_eq!(power(Some(3)), OpenLedger);
        let cost = |amount| decide(Input::Material { slots: 128, amount });
        assert_eq!(cost(i64::MAX), MaterialOverflow);
        assert_eq!(cost(2), ReadStock { required: 256 });
        let material = "ore".to_owned();
        let stock = |available| {
            decide(Input::Stock {
                material: material.clone(),
                required: 256,
                available,
            })
        };
        assert_eq!(stock(Some(256)), NextMaterial);
        let short = SupplierMaterialInsufficient {
            material: material.clone(),
        };
        assert_eq!(stock(None), short);
        assert_eq!(stock(Some(255)), short);
        assert_eq!(decide(Input::MaterialsExhausted {}), Admit);
    }
}
