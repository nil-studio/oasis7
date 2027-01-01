//! Pin the factory, event, owner and input ledger to one paid snapshot.
//! Hot reads the owner before Profile. Paged probes its latest status first,
//! then Profile, then the staged or latest owner. Read the requested fuel
//! before Plan, even on a skipped boundary. Plan uses the factory's own
//! production status. A read error aborts. Null owner means a paid miss.
//! Only resume Attenuate with power.site_attenuation's result and the same
//! pending values. Only Credited permits an atomic fuel and stock update.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Plant {
    Radiation,
    Thermal,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    Running,
    Blocked,
    Paused,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Gross,
    Spatial,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    before: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    fuel_after: Option<i64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Paged {
        status: Status,
    },
    Profile {
        factory_id: String,
        tags: Vec<String>,
    },
    Plan {
        plant: Plant,
        path: Path,
        reason: String,
        current_ppm: i64,
        previous_ppm: i64,
        next_ppm: i64,
        status: Status,
        fuel_available: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        owner_electricity: Option<i64>,
    },
    SpatialOutput {
        pending: Pending,
        amount: i64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadProfile,
    NotPowerPlant,
    Profile {
        plant: Plant,
        fuel_kind: Option<&'static str>,
    },
    SkippedNonSettlementBoundary,
    SkippedReplayOrNonDecrement,
    StalledPaused,
    StalledInsufficientFuel {
        required: i64,
        available: i64,
    },
    StalledOwnerMissing,
    Attenuate {
        gross: i64,
        pending: Pending,
    },
    StalledElectricityOverflow {
        before: i64,
        attempted_credit: i64,
    },
    Credited {
        before: i64,
        amount: i64,
        after: i64,
        fuel_after: Option<i64>,
    },
}

fn profile(id: &str, tags: &[String]) -> Decision {
    let plant = match id {
        "factory.power.radiation.mk1" => Plant::Radiation,
        "factory.power.thermal.mk1" => Plant::Thermal,
        _ => {
            let set: BTreeSet<_> = tags
                .iter()
                .map(|tag| tag.trim().to_ascii_lowercase())
                .filter(|tag| !tag.is_empty())
                .collect();
            if set.len() != 2 || !set.contains("power") {
                return Decision::NotPowerPlant;
            }
            if set.contains("radiation") {
                Plant::Radiation
            } else if set.contains("carbon_generator") {
                Plant::Thermal
            } else {
                return Decision::NotPowerPlant;
            }
        }
    };
    Decision::Profile {
        plant,
        fuel_kind: (plant == Plant::Thermal).then_some("carbon_fuel"),
    }
}

fn credit(pending: Pending, amount: i64) -> Decision {
    let Pending { before, fuel_after } = pending;
    match before.checked_add(amount) {
        Some(after) if amount >= 0 && after >= 0 => Decision::Credited {
            before,
            amount,
            after,
            fuel_after,
        },
        _ => Decision::StalledElectricityOverflow {
            before,
            attempted_credit: amount,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Paged {
            status: Status::Paused,
        } => StalledPaused,
        Input::Paged { .. } => ReadProfile,
        Input::Profile { factory_id, tags } => profile(&factory_id, &tags),
        Input::Plan {
            plant,
            path,
            reason,
            current_ppm,
            previous_ppm,
            next_ppm,
            status,
            fuel_available,
            owner_electricity,
        } => {
            if reason != "depreciation_tick" {
                return SkippedNonSettlementBoundary;
            }
            let current = current_ppm.clamp(0, 1_000_000);
            let previous = previous_ppm.clamp(0, 1_000_000);
            let next = next_ppm.clamp(0, 1_000_000);
            if current <= 0 || current != previous || next >= previous {
                return SkippedReplayOrNonDecrement;
            }
            if matches!(status, Status::Paused) {
                return StalledPaused;
            }
            let (gross, fuel_after) = match plant {
                Plant::Radiation => (12, None),
                Plant::Thermal if fuel_available < 1 => {
                    return StalledInsufficientFuel {
                        required: 1,
                        available: fuel_available,
                    };
                }
                Plant::Thermal => (24, Some(fuel_available - 1)),
            };
            let Some(before) = owner_electricity else {
                return StalledOwnerMissing;
            };
            let pending = Pending { before, fuel_after };
            match path {
                Path::Gross => credit(pending, gross),
                Path::Spatial => Attenuate { gross, pending },
            }
        }
        Input::SpatialOutput { pending, amount } => credit(pending, amount),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Pending, Plant, decide};
    use serde_json::{Value, json};

    fn run(value: Value) -> Decision {
        decide(serde_json::from_value(value).unwrap())
    }

    fn plan() -> Value {
        json!({
            "kind": "plan", "plant": "thermal", "path": "gross",
            "reason": "depreciation_tick", "current_ppm": 10,
            "previous_ppm": 10, "next_ppm": 9, "status": "idle",
            "fuel_available": 1, "owner_electricity": 4
        })
    }

    #[test]
    fn canonical_ids_win_and_custom_pairs_are_exact_sets() {
        let probe = |factory_id: &str, tags: &[&str]| {
            run(json!({"kind":"profile", "factory_id":factory_id, "tags":tags}))
        };
        assert_eq!(
            probe("factory.power.radiation.mk1", &["power", "carbon_generator"]),
            Profile {
                plant: Plant::Radiation,
                fuel_kind: None
            }
        );
        let thermal = Profile {
            plant: Plant::Thermal,
            fuel_kind: Some("carbon_fuel"),
        };
        assert_eq!(probe("factory.power.thermal.mk1", &[]), thermal);
        let tags = [" POWER ", "carbon_generator", "", "power"];
        assert_eq!(probe("local", &tags), thermal);
        let extra = ["power", "radiation", "other"];
        assert_eq!(probe("local", &extra), NotPowerPlant);
    }

    #[test]
    fn paged_pause_gates_profile_but_plan_checks_reason_first() {
        assert_eq!(run(json!({"kind":"paged","status":"paused"})), StalledPaused);
        assert_eq!(run(json!({"kind":"paged","status":"running"})), ReadProfile);
        let mut p = plan();
        p["status"] = json!("paused");
        p["fuel_available"] = json!(0);
        assert_eq!(run(p.clone()), StalledPaused);
        p["previous_ppm"] = json!(9);
        assert_eq!(run(p.clone()), SkippedReplayOrNonDecrement);
        p["reason"] = json!("repair");
        assert_eq!(run(p), SkippedNonSettlementBoundary);
    }

    #[test]
    fn only_a_first_decrement_after_clamping_counts() {
        let probe = |current: i64, previous: i64, next: i64| {
            let mut p = plan();
            p["current_ppm"] = json!(current);
            p["previous_ppm"] = json!(previous);
            p["next_ppm"] = json!(next);
            run(p)
        };
        let skip = SkippedReplayOrNonDecrement;
        assert_eq!(probe(0, 0, -1), skip);
        assert_eq!(probe(9, 10, 9), skip);
        assert_eq!(probe(10, 10, 11), skip);
        assert_eq!(probe(i64::MAX, 1_000_001, 1_000_000), skip);
        assert!(matches!(probe(i64::MAX, 1_000_000, -1), Credited { .. }));
    }

    #[test]
    fn missing_owner_follows_fuel_shortage() {
        let mut p = plan();
        p["owner_electricity"] = Value::Null;
        assert_eq!(run(p.clone()), StalledOwnerMissing);
        p["fuel_available"] = json!(-1);
        assert_eq!(
            run(p),
            StalledInsufficientFuel {
                required: 1,
                available: -1
            }
        );
    }

    #[test]
    fn gross_uses_real_balance_and_radiation_has_no_debit() {
        let mut p = plan();
        assert_eq!(
            run(p.clone()),
            Credited {
                before: 4,
                amount: 24,
                after: 28,
                fuel_after: Some(0)
            }
        );
        p["plant"] = json!("radiation");
        p["status"] = json!("blocked");
        p["fuel_available"] = json!(0);
        assert_eq!(
            run(p),
            Credited {
                before: 4,
                amount: 12,
                after: 16,
                fuel_after: None
            }
        );
    }

    #[test]
    fn only_attenuated_credit_checks_actual_spatial_balance() {
        let before = i64::MAX - 12;
        let mut p = plan();
        p["owner_electricity"] = json!(before);
        assert_eq!(
            run(p.clone()),
            StalledElectricityOverflow {
                before,
                attempted_credit: 24
            }
        );
        p["path"] = json!("spatial");
        let pending = Pending {
            before,
            fuel_after: Some(0),
        };
        let resume = json!({"kind":"spatial_output","pending":pending,"amount":12});
        assert_eq!(run(p), Attenuate { gross: 24, pending });
        assert_eq!(
            run(resume),
            Credited {
                before,
                amount: 12,
                after: i64::MAX,
                fuel_after: Some(0)
            }
        );
    }

    #[test]
    fn zero_output_preserves_debit_and_negative_stock_must_recover() {
        let finish = |before, amount| {
            decide(Input::SpatialOutput {
                pending: Pending {
                    before,
                    fuel_after: Some(2),
                },
                amount,
            })
        };
        assert_eq!(
            finish(3, 0),
            Credited {
                before: 3,
                amount: 0,
                after: 3,
                fuel_after: Some(2)
            }
        );
        assert!(matches!(finish(-5, 5), Credited { .. }));
        let overflow = finish(-5, 4);
        assert!(matches!(overflow, StalledElectricityOverflow { .. }));
        let negative = finish(9, -1);
        assert!(matches!(negative, StalledElectricityOverflow { .. }));
    }

    #[test]
    fn malformed_inputs_are_not_paid_misses() {
        let mut p = plan();
        p.as_object_mut().unwrap().remove("owner_electricity");
        assert!(serde_json::from_value::<Input>(p).is_err());
        let mut p = plan();
        p["authorized"] = json!(true);
        assert!(serde_json::from_value::<Input>(p).is_err());
    }
}
