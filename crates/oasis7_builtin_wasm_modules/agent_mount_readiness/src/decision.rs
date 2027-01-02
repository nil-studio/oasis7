//! Viewer shortcuts only. Keep raw commands, world-service exclusion, identity,
//! request IDs, permissions and all writes in the host. Keys are injective
//! handles for original IDs. Pin the same operator and snapshot throughout.
//! The two assembler probes are independent: site authority vs factory.
//!
//! For the menu use native registry-or-default. Start Totals at zero and
//! pair every map row with agent.capability_mount Slot on that same row,
//! target, item and active count. At End read Stock only if requested, with
//! raw balances (missing is zero). ReadLimit uses Slot with a null row.
//! Render canonical target keys and labels in the host. Commands skip the
//! entire menu scan and start target resolution immediately after Selected.
//!
//! For both paths reuse agent.capability_mount Target, TargetAgent or
//! Retirement then TargetFactory as requested. Pass its terminal probe to
//! Target. The host resolves each active owner-or-authorized endpoint before
//! returning its location, or null for ineligible endpoints. Never convert a
//! read failure to absence. Only ReadBalance opens a candidate's material.
//! A chosen ledger still needs the complete Hot commission checks.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Agent,
    Site,
    Factory,
    LogisticsRoute,
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    class: Class,
    id: Key,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Menu,
    Command,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ledger {
    Agent,
    Assembler,
    Smelter,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    total: u64,
    active: u64,
    remaining: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    item: Item,
    target: Target,
    remaining_service_units: u32,
    // Status is interpreted once by the paired Slot decision.
    #[serde(rename = "status")]
    _status: Status,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Active,
    Retired,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Count {
    ReadSlot { active: u64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Limit {
    CheckService,
    SlotCap { active: u64, maximum: u64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    ResolveSiteLedger,
    ResolveAgentLedger,
    ResolveFactoryLedger,
    MissingTargetAgent,
    MissingTargetFactory,
    RetiredFactory,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    CommissionCapabilityLogisticsDrone {
        agent: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        assembler_site: Option<Key>,
    },
    CommissionCapabilitySensorPack {
        agent: Key,
    },
    CommissionCapabilityModuleRack {
        #[serde(deserialize_with = "Option::deserialize")]
        assembler_factory: Option<Key>,
        smelter_factory: Key,
    },
    Slot {
        item: Item,
        target: Target,
        totals: Totals,
        row: Row,
        counted: Count,
    },
    End {
        totals: Totals,
    },
    Stock {
        assembler: i64,
        smelter: i64,
        agent: i64,
    },
    Limit {
        item: Item,
        totals: Totals,
        result: Limit,
    },
    Target {
        path: Path,
        result: Probe,
    },
    Endpoint {
        path: Path,
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<Key>,
    },
    Candidate {
        path: Path,
        ledger: Ledger,
        target_location: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<Key>,
    },
    Balance {
        path: Path,
        ledger: Ledger,
        balance: i64,
    },
}

#[derive(Serialize)]
pub struct Life {
    remaining_service_units: u32,
    retired: u64,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Selected { item: Item, target: Target },
    NextSlot { totals: Totals },
    ReadStock,
    Hidden,
    ReadLimit { active: u64 },
    Label {
        active: u64,
        maximum: u64,
        life: Option<Life>,
        disabled_by_cap: bool,
    },
    ReadEndpoint,
    ReadCandidate { ledger: Ledger },
    ReadBalance { ledger: Ledger },
    RequiresColocatedMaterial,
    Enabled,
    UseLedger { ledger: Ledger, fallback: bool },
    InvalidStep,
}

fn selected(item: Item, class: Class, id: Key) -> Decision {
    Decision::Selected {
        item,
        target: Target { class, id },
    }
}

fn unavailable(path: Path) -> Decision {
    match path {
        Path::Menu => Decision::RequiresColocatedMaterial,
        Path::Command => Decision::UseLedger {
            ledger: Ledger::Agent,
            fallback: true,
        },
    }
}

fn advance(path: Path, ledger: Ledger) -> Decision {
    let ledger = match ledger {
        Ledger::Agent => Ledger::Assembler,
        Ledger::Assembler => Ledger::Smelter,
        Ledger::Smelter => return unavailable(path),
    };
    Decision::ReadCandidate { ledger }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::CommissionCapabilityLogisticsDrone {
            agent,
            assembler_site,
        } => match assembler_site {
            Some(id) => selected(Item::LogisticsDrone, Class::Site, id),
            None => selected(Item::LogisticsDrone, Class::Agent, agent),
        },
        I::CommissionCapabilitySensorPack { agent } => {
            selected(Item::SensorPack, Class::Agent, agent)
        }
        I::CommissionCapabilityModuleRack {
            assembler_factory,
            smelter_factory,
        } => selected(
            Item::ModuleRack,
            Class::Factory,
            assembler_factory.unwrap_or(smelter_factory),
        ),
        I::Slot {
            item,
            target,
            mut totals,
            row,
            counted: Count::ReadSlot { active },
        } => {
            if item == row.item && target == row.target {
                let Some(total) = totals.total.checked_add(1) else {
                    return InvalidStep;
                };
                totals.total = total;
                if active != totals.active {
                    let units = row.remaining_service_units;
                    if totals.active.checked_add(1) != Some(active) || units == 0 {
                        return InvalidStep;
                    }
                    totals.active = active;
                    if units != u32::MAX {
                        // Match the release host's ordinary u32 addition.
                        totals.remaining = totals.remaining.wrapping_add(units);
                    }
                }
            } else if active != totals.active {
                return InvalidStep;
            }
            NextSlot { totals }
        }
        I::End { totals } if totals.total == 0 => ReadStock,
        I::End { totals } => ReadLimit {
            active: totals.active,
        },
        I::Stock {
            assembler,
            smelter,
            agent,
        } => {
            if assembler.wrapping_add(smelter).wrapping_add(agent) == 0 {
                Hidden
            } else {
                ReadLimit { active: 0 }
            }
        }
        I::Limit {
            item,
            totals,
            result,
        } => {
            let active = totals.active;
            let Some(retired) = totals.total.checked_sub(active) else {
                return InvalidStep;
            };
            let maximum = match item {
                Item::ModuleRack => 1,
                Item::LogisticsDrone | Item::SensorPack => 2,
                Item::FactoryCore => return InvalidStep,
            };
            let disabled_by_cap = match result {
                Limit::CheckService => false,
                Limit::SlotCap { active: n, maximum: m } if n == active && m == maximum => true,
                _ => return InvalidStep,
            };
            let remaining = totals.remaining;
            let show = item == Item::LogisticsDrone
                || (item == Item::SensorPack && remaining > 0 && remaining < u32::MAX);
            Label {
                active,
                maximum,
                life: show.then_some(Life {
                    remaining_service_units: remaining,
                    retired,
                }),
                disabled_by_cap,
            }
        }
        I::Target { path, result } => match result {
            Probe::ResolveAgentLedger | Probe::ResolveSiteLedger | Probe::ResolveFactoryLedger => {
                ReadEndpoint
            }
            _ => unavailable(path),
        },
        I::Endpoint { path, location } => match location {
            Some(_) => ReadCandidate {
                ledger: Ledger::Agent,
            },
            None => unavailable(path),
        },
        I::Candidate {
            path,
            ledger,
            target_location,
            location,
        } => {
            if location == Some(target_location) {
                ReadBalance { ledger }
            } else {
                advance(path, ledger)
            }
        }
        I::Balance {
            path,
            ledger,
            balance,
        } => match path {
            _ if balance <= 0 => advance(path, ledger),
            Path::Menu => Enabled,
            Path::Command => UseLedger {
                ledger,
                fallback: false,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        serde_json::to_value(result).unwrap()
    }

    #[test]
    fn authority_and_factory_presence_are_independent() {
        for (site, class, id) in [(None, "agent", 1), (Some(2), "site", 2)] {
            let out = run(json!({
                "kind":"commission_capability_logistics_drone","agent":1,"assembler_site":site
            }));
            assert_eq!(out["target"], json!({"class":class,"id":id}));
        }
        for (assembler, id) in [(None, 3), (Some(4), 4)] {
            let out = run(json!({
                "kind":"commission_capability_module_rack","smelter_factory":3,
                "assembler_factory":assembler
            }));
            assert_eq!(out["target"], json!({"class":"factory","id":id}));
        }
        let sensor = run(json!({"kind":"commission_capability_sensor_pack","agent":1}));
        assert_eq!(sensor["target"], json!({"class":"agent","id":1}));
    }

    #[test]
    fn only_matching_rows_affect_life_and_retired_counts() {
        let mut totals = json!({"total":0,"active":0,"remaining":0});
        let rows = [(7, 3, 0), (1, 0, 0), (1, u32::MAX, 1), (1, 4, 2)];
        for (id, units, active) in rows {
            let out = run(json!({
                "kind":"slot","item":"sensor_pack","target":{"class":"agent","id":1},
                "totals":totals,"counted":{"kind":"read_slot","active":active},
                "row":{"item":"sensor_pack","target":{"class":"agent","id":id},
                       "status":"active","remaining_service_units":units}
            }));
            totals = out["totals"].clone();
        }
        assert_eq!(totals, json!({"total":3,"active":2,"remaining":4}));
        let next = run(json!({"kind":"end","totals":totals}));
        assert_eq!(next, json!({"kind":"read_limit","active":2}));
        let label = run(json!({
            "kind":"limit","item":"sensor_pack","totals":totals,
            "result":{"kind":"slot_cap","active":2,"maximum":2}
        }));
        assert_eq!(label["disabled_by_cap"], true);
        assert_eq!(label["life"], json!({"remaining_service_units":4,"retired":1}));
    }

    #[test]
    fn drone_always_shows_life_even_when_all_retired() {
        let totals = json!({"total":2,"active":0,"remaining":0});
        assert_eq!(run(json!({"kind":"end","totals":totals}))["kind"], "read_limit");
        for item in ["logistics_drone", "sensor_pack", "module_rack"] {
            let label = run(json!({
                "kind":"limit","item":item,"totals":totals,"result":{"kind":"check_service"}
            }));
            assert_eq!(label["life"].is_object(), item == "logistics_drone");
            assert_eq!(label["maximum"], if item == "module_rack" { 1 } else { 2 });
        }
    }

    #[test]
    fn visibility_uses_raw_total_before_spatial_checks() {
        let totals = json!({"total":0,"active":0,"remaining":0});
        assert_eq!(run(json!({"kind":"end","totals":totals}))["kind"], "read_stock");
        let stock = |n: i64| run(json!({"kind":"stock","assembler":1,"smelter":2,"agent":n}));
        assert_eq!(stock(-3)["kind"], "hidden");
        assert_eq!(stock(-4)["kind"], "read_limit");
        assert_eq!(stock(0)["kind"], "read_limit");
    }

    #[test]
    fn no_target_or_no_authorized_endpoint_disables_only_the_menu() {
        for path in ["menu", "command"] {
            let a = run(json!({"kind":"target","path":path,"result":{"kind":"retired_factory"}}));
            assert_eq!(a, run(json!({"kind":"endpoint","path":path,"location":null})));
            if path == "menu" {
                assert_eq!(a["kind"], "requires_colocated_material");
            } else {
                assert_eq!(a, json!({"kind":"use_ledger","ledger":"agent","fallback":true}));
            }
        }
    }

    #[test]
    fn probe_in_order_and_read_only_colocated_material() {
        let next = |ledger: &str, loc: Option<u64>| {
            run(json!({"kind":"candidate","path":"menu","ledger":ledger,
                       "target_location":8,"location":loc}))
        };
        assert_eq!(next("agent", None)["ledger"], "assembler");
        assert_eq!(next("assembler", Some(9))["ledger"], "smelter");
        assert_eq!(next("smelter", Some(8))["kind"], "read_balance");
        assert_eq!(next("smelter", None)["kind"], "requires_colocated_material");
    }

    #[test]
    fn only_positive_balances_stop_the_search() {
        for n in [-1, 0, 1] {
            let step = run(json!({"kind":"balance","path":"menu","ledger":"agent","balance":n}));
            if n > 0 {
                assert_eq!(step["kind"], "enabled");
            } else {
                assert_eq!(step["ledger"], "assembler");
            }
        }
    }

    #[test]
    fn missing_location_and_forged_permissions_are_not_endpoint_facts() {
        let mut action = json!({"kind":"endpoint","path":"menu"});
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["location"] = Value::Null;
        action["authorized"] = json!(true);
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
