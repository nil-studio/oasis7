//! Hot CommissionCapability only. The host dispatches the recognized body
//! action, binds all steps to the original command and preview, and keeps
//! metering, permissions, receipt IDs, ledger integrity and atomic writes.
//! Do not enable this command for Paged FIFO. Key is a collision-free
//! equality class of an exact typed value, including the ledger variant.
//!
//! Capture the decode result before checking the operator. The initial
//! registry lookup (AlreadyCommissioned) precedes even the blank-ID test.
//! Its error aborts the outer command. A second lookup in the preview
//! follows the blank-ID test. Preserve preview failures as native denials.
//! ReuseReceipt skips all remaining preview checks. Reconstruct the transfer
//! from the stored receipt, but suppress its publication on retry. Both
//! success paths still append the registry event, attempt the held-output
//! drain and finalize against the last event. Read/charge failures never
//! stand in for missing rows.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

impl Item {
    fn material(self) -> &'static str {
        match self {
            Self::LogisticsDrone => "logistics_drone",
            Self::SensorPack => "sensor_pack",
            Self::ModuleRack => "module_rack",
            Self::FactoryCore => "factory_core",
        }
    }

    fn units(self, requested: Option<u32>) -> u32 {
        requested.unwrap_or(match self {
            Self::LogisticsDrone => 3,
            Self::SensorPack | Self::ModuleRack | Self::FactoryCore => u32::MAX,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Site,
    LogisticsRoute,
    Agent,
    Factory,
}

impl Class {
    fn accepts(self, item: Item) -> bool {
        match item {
            Item::LogisticsDrone => matches!(self, Self::Site | Self::LogisticsRoute | Self::Agent),
            Item::SensorPack => matches!(self, Self::Agent | Self::Site | Self::Factory),
            Item::ModuleRack => self == Self::Factory,
            Item::FactoryCore => self == Self::Site,
        }
    }

    fn limit(self, item: Item) -> u64 {
        if self == Self::Factory && item == Item::ModuleRack {
            1
        } else {
            2
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    class: Class,
    id: Key,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    operator: Key,
    ledger: Key,
    target: Target,
    item: Item,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    mount: Mount,
    remaining_service_units: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Retired,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    status: Status,
    remaining_service_units: u32,
    item: Item,
    target: Target,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decoded {
    Invalid,
    Commission,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Dispatch {
        operator_exists: bool,
        decoded: Decoded,
    },
    // Iterate contiguous UTF-8 chunks until the first nonblank character.
    // Both receipt lookups and every generated ID use the entire raw ID.
    Request {
        chunk: String,
        last: bool,
    },
    Receipt {
        mount: Mount,
        #[serde(deserialize_with = "Option::deserialize")]
        requested: Option<u32>,
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<Receipt>,
    },
    Operator {
        exists: bool,
        target: Class,
        item: Item,
    },
    // Called after the consume ledger's write authority was resolved.
    Target {
        class: Class,
    },
    TargetAgent {
        exists: bool,
    },
    Retirement {
        retired: bool,
    },
    TargetFactory {
        exists: bool,
    },
    Route {
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<bool>,
    },
    // Host resolves site/agent/factory ledger or route origin, including
    // the route owner check for each authorized route origin.
    // Use the resolved owner even if it differs from the operator.
    // Compare location IDs, not site or owner IDs.
    Locations {
        consume: Key,
        target: Key,
    },
    // One mounted_slots row in map order. Start at zero, carry the exact
    // count to the next row. Null means the whole registry was exhausted.
    Slot {
        target: Target,
        item: Item,
        active: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
    Service {
        item: Item,
        units: u32,
    },
    // Preserve native ledger_balance's World fallback for an absent or
    // empty World ledger. Missing material in the selected row is zero.
    Material {
        item: Item,
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<i64>,
    },
    // Only after successful prepare of the actual material transfer.
    Prepared {
        ordinal: u64,
        target_owner: Key,
        target_location: Key,
        units: u32,
    },
    // Pass the initial contains_key result on both successful paths.
    Publish {
        already_commissioned: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingOperator,
    RejectPayload,
    OtherCommand,
    ReadAlreadyCommissioned,
    ContinueRequest,
    EmptyRequest,
    ReadPreviewReceipt,
    Conflict,
    ReuseReceipt,
    ReadOperator { units: u32 },
    PreviewAgentNotFound,
    UnsupportedTarget,
    ResolveConsumeLedger,
    ResolveSiteLedger,
    ReadTargetAgent,
    MissingTargetAgent,
    ResolveAgentLedger,
    ReadRetirement,
    RetiredFactory,
    ReadTargetFactory,
    MissingTargetFactory,
    ResolveFactoryLedger,
    ReadRoute,
    MissingRoute,
    UnavailableRoute,
    ResolveRouteOrigin,
    NotColocated,
    ReadSlot { active: u64 },
    InvalidCount,
    SlotCap { active: u64, maximum: u64 },
    CheckService,
    ZeroServiceUnits,
    ReadMaterial { material: &'static str },
    InsufficientMaterial { material: &'static str, available: i64 },
    PrepareTransfer {
        material: &'static str,
        sink_site: &'static str,
        amount: i64,
        distance_km: u64,
        priority: &'static str,
    },
    StageActiveSlotAndReceipt {
        next_ordinal: u64,
        owner: Key,
        location: Key,
        remaining_service_units: u32,
    },
    Publish {
        transfer: bool,
        registry: bool,
        drain_held_outputs: bool,
    },
}

fn count(target: Target, item: Item, active: u64, row: Option<Slot>) -> Decision {
    use self::Decision::*;

    if let Some(slot) = row {
        let matches = matches!(slot.status, Status::Active)
            && slot.remaining_service_units > 0
            && slot.item == item
            && slot.target == target;
        return match active.checked_add(if matches { 1 } else { 0 }) {
            Some(active) => ReadSlot { active },
            None => InvalidCount,
        };
    }
    let maximum = target.class.limit(item);
    if active >= maximum {
        SlotCap { active, maximum }
    } else {
        CheckService
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Dispatch { operator_exists: false, .. } => MissingOperator,
        Input::Dispatch { decoded, .. } => match decoded {
            Decoded::Invalid => RejectPayload,
            Decoded::Commission => ReadAlreadyCommissioned,
            Decoded::Other => OtherCommand,
        },
        Input::Request { chunk, last } => {
            if !chunk.trim().is_empty() {
                ReadPreviewReceipt
            } else if last {
                EmptyRequest
            } else {
                ContinueRequest
            }
        }
        Input::Receipt { mount, requested, existing } => {
            let units = mount.item.units(requested);
            match existing {
                Some(r) if r.mount == mount && r.remaining_service_units == units => ReuseReceipt,
                Some(_) => Conflict,
                None => ReadOperator { units },
            }
        }
        Input::Operator { exists, target, item } => {
            if !exists {
                PreviewAgentNotFound
            } else if !target.accepts(item) {
                UnsupportedTarget
            } else {
                ResolveConsumeLedger
            }
        }
        Input::Target { class } => match class {
            Class::Site => ResolveSiteLedger,
            Class::Agent => ReadTargetAgent,
            Class::Factory => ReadRetirement,
            Class::LogisticsRoute => ReadRoute,
        },
        Input::TargetAgent { exists: false } => MissingTargetAgent,
        Input::TargetAgent { exists: true } => ResolveAgentLedger,
        Input::Retirement { retired: true } => RetiredFactory,
        Input::Retirement { retired: false } => ReadTargetFactory,
        Input::TargetFactory { exists: false } => MissingTargetFactory,
        Input::TargetFactory { exists: true } => ResolveFactoryLedger,
        Input::Route { available: None } => MissingRoute,
        Input::Route { available: Some(false) } => UnavailableRoute,
        Input::Route { available: Some(true) } => ResolveRouteOrigin,
        Input::Locations { consume, target } => {
            if consume != target {
                NotColocated
            } else {
                ReadSlot { active: 0 }
            }
        }
        Input::Slot { target, item, active, row } => count(target, item, active, row),
        Input::Service { item, units } => {
            if units == 0 {
                ZeroServiceUnits
            } else {
                ReadMaterial { material: item.material() }
            }
        }
        Input::Material { item, balance } => {
            let available = balance.unwrap_or(0);
            let material = item.material();
            if available < 1 {
                InsufficientMaterial { material, available }
            } else {
                // Host derives transfer_id with salt 0xC011_CA90 and no route.
                PrepareTransfer {
                    material,
                    sink_site: "__m4_commissioned_capability_sink__",
                    amount: 1,
                    distance_km: 0,
                    priority: "standard",
                }
            }
        }
        Input::Prepared { ordinal, target_owner, target_location, units } => {
            StageActiveSlotAndReceipt {
                next_ordinal: ordinal.saturating_add(1),
                owner: target_owner,
                location: target_location,
                remaining_service_units: units,
            }
        }
        Input::Publish { already_commissioned } => Publish {
            transfer: !already_commissioned,
            registry: true,
            drain_held_outputs: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Class::{Agent, Factory, LogisticsRoute, Site};
    use super::Decision::*;
    use super::Item::{FactoryCore, LogisticsDrone, ModuleRack, SensorPack};
    use super::{Class, Decoded, Input, Item, Mount, Receipt, Slot, Status, Target, decide};

    fn mount() -> Mount {
        Mount {
            operator: 1,
            ledger: 2,
            target: Target { class: Site, id: 3 },
            item: LogisticsDrone,
        }
    }

    #[test]
    fn outer_operator_check_precedes_decode_error_and_request_validation() {
        let dispatch = |operator_exists, decoded| {
            decide(Input::Dispatch { operator_exists, decoded })
        };
        assert_eq!(dispatch(false, Decoded::Invalid), MissingOperator);
        assert_eq!(dispatch(true, Decoded::Invalid), RejectPayload);
        assert_eq!(dispatch(true, Decoded::Commission), ReadAlreadyCommissioned);
        assert_eq!(dispatch(true, Decoded::Other), OtherCommand);
        let request = |s: &str, last| decide(Input::Request { chunk: s.into(), last });
        assert_eq!(request("\u{3000} ", false), ContinueRequest);
        assert_eq!(request("\n", true), EmptyRequest);
        assert_eq!(request(" id ", true), ReadPreviewReceipt);
    }

    #[test]
    fn replay_matches_all_five_dimensions_and_uses_receipt_not_worn_slot() {
        let run = |stored, units| {
            decide(Input::Receipt {
                mount: mount(),
                requested: None,
                existing: Some(Receipt { mount: stored, remaining_service_units: units }),
            })
        };
        assert_eq!(run(mount(), 3), ReuseReceipt);
        assert_eq!(run(mount(), 2), Conflict);
        assert_eq!(run(Mount { operator: 9, ..mount() }, 3), Conflict);
        assert_eq!(run(Mount { ledger: 9, ..mount() }, 3), Conflict);
        assert_eq!(run(Mount { item: SensorPack, ..mount() }, 3), Conflict);
        let target = Target { class: Agent, id: 3 };
        assert_eq!(run(Mount { target, ..mount() }, 3), Conflict);
        let target = Target { class: Site, id: 4 };
        assert_eq!(run(Mount { target, ..mount() }, 3), Conflict);
    }

    #[test]
    fn defaults_and_zero_override_are_resolved_before_actor_lookup() {
        let fresh = |item, requested| {
            decide(Input::Receipt {
                mount: Mount { item, ..mount() },
                requested,
                existing: None,
            })
        };
        assert_eq!(fresh(LogisticsDrone, None), ReadOperator { units: 3 });
        for item in [SensorPack, FactoryCore, ModuleRack] {
            assert_eq!(fresh(item, None), ReadOperator { units: u32::MAX });
        }
        assert_eq!(fresh(SensorPack, Some(0)), ReadOperator { units: 0 });
        assert_eq!(fresh(LogisticsDrone, Some(5)), ReadOperator { units: 5 });
    }

    #[test]
    fn target_compatibility_precedes_consume_ledger_resolution() {
        let check = |exists, target, item| decide(Input::Operator { exists, target, item });
        assert_eq!(check(false, Factory, LogisticsDrone), PreviewAgentNotFound);
        for (item, allowed) in [
            (LogisticsDrone, [true, true, true, false]),
            (SensorPack, [true, false, true, true]),
            (ModuleRack, [false, false, false, true]),
            (FactoryCore, [true, false, false, false]),
        ] {
            for (class, ok) in [Site, LogisticsRoute, Agent, Factory].into_iter().zip(allowed) {
                let expected = if ok { ResolveConsumeLedger } else { UnsupportedTarget };
                assert_eq!(check(true, class, item), expected);
            }
        }
    }

    #[test]
    fn target_scope_checks_are_ordered_and_location_is_exact() {
        assert_eq!(decide(Input::Target { class: Agent }), ReadTargetAgent);
        assert_eq!(decide(Input::TargetAgent { exists: false }), MissingTargetAgent);
        assert_eq!(decide(Input::Target { class: Factory }), ReadRetirement);
        assert_eq!(decide(Input::Retirement { retired: true }), RetiredFactory);
        assert_eq!(decide(Input::Retirement { retired: false }), ReadTargetFactory);
        assert_eq!(decide(Input::TargetFactory { exists: false }), MissingTargetFactory);
        let route = |available| decide(Input::Route { available });
        assert_eq!(route(None), MissingRoute);
        assert_eq!(route(Some(false)), UnavailableRoute);
        assert_eq!(route(Some(true)), ResolveRouteOrigin);
        let locations = |target| decide(Input::Locations { consume: 7, target });
        assert_eq!(locations(8), NotColocated);
        assert_eq!(locations(7), ReadSlot { active: 0 });
    }

    #[test]
    fn full_count_does_not_stop_at_limit_or_count_retired_or_exhausted_slots() {
        let row = |status, remaining_service_units, item, target| {
            decide(Input::Slot {
                target: mount().target,
                item: LogisticsDrone,
                active: 2,
                row: Some(Slot { status, remaining_service_units, item, target }),
            })
        };
        let target = mount().target;
        let unchanged = ReadSlot { active: 2 };
        assert_eq!(row(Status::Active, 1, LogisticsDrone, target), ReadSlot { active: 3 });
        assert_eq!(row(Status::Retired, 1, LogisticsDrone, target), unchanged);
        assert_eq!(row(Status::Active, 0, LogisticsDrone, target), unchanged);
        assert_eq!(row(Status::Active, 3, SensorPack, target), unchanged);
        let other = Target { class: Agent, id: target.id };
        assert_eq!(row(Status::Active, 3, LogisticsDrone, other), unchanged);
    }

    #[test]
    fn only_factory_racks_have_limit_one_and_cap_precedes_zero_service() {
        let end = |class: Class, item: Item, active| {
            decide(Input::Slot { target: Target { class, id: 2 }, item, active, row: None })
        };
        assert_eq!(end(Factory, ModuleRack, 1), SlotCap { active: 1, maximum: 1 });
        assert_eq!(end(Factory, SensorPack, 1), CheckService);
        assert_eq!(end(Site, FactoryCore, 2), SlotCap { active: 2, maximum: 2 });
        assert_eq!(end(Agent, LogisticsDrone, 3), SlotCap { active: 3, maximum: 2 });
        let service = |units| decide(Input::Service { item: ModuleRack, units });
        assert_eq!(service(0), ZeroServiceUnits);
        assert_eq!(service(1), ReadMaterial { material: "module_rack" });
    }

    #[test]
    fn consume_one_matching_physical_item_only() {
        let run = |balance| decide(Input::Material { item: FactoryCore, balance });
        assert_eq!(run(None), InsufficientMaterial { material: "factory_core", available: 0 });
        assert_eq!(run(Some(-1)), InsufficientMaterial { material: "factory_core", available: -1 });
        let transfer = PrepareTransfer {
            material: "factory_core",
            sink_site: "__m4_commissioned_capability_sink__",
            amount: 1,
            distance_km: 0,
            priority: "standard",
        };
        assert_eq!(run(Some(1)), transfer);
        assert_eq!(run(Some(i64::MAX)), transfer);
    }

    #[test]
    fn ordinal_saturates_and_owner_comes_from_target() {
        let run = |ordinal| {
            decide(Input::Prepared { ordinal, target_owner: 7, target_location: 4, units: 3 })
        };
        let expected = |next_ordinal| StageActiveSlotAndReceipt {
            next_ordinal,
            owner: 7,
            location: 4,
            remaining_service_units: 3,
        };
        assert_eq!(run(0), expected(1));
        assert_eq!(run(u64::MAX), expected(u64::MAX));
    }

    #[test]
    fn retry_still_publishes_registry_and_attempts_drain() {
        let run = |already_commissioned| decide(Input::Publish { already_commissioned });
        let expected = |transfer| Publish { transfer, registry: true, drain_held_outputs: true };
        assert_eq!(run(true), expected(false));
        assert_eq!(run(false), expected(true));
    }
}
