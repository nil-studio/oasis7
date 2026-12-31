//! Paid production checks shared by manufacturing quotes and existing orders.
//! Start after the host's primary owner check. The host binds one request,
//! canonical assembler spec and cursor. Stop on the first refusal. No step
//! authorizes a ledger change, identity, order transition or publication.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Quote,
    Order,
}

// One field from factory_module_spec_matches_with_work, in declaration
// order. Preserve separate length, iteration and per-item charges.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair<T> {
    actual: T,
    canonical: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Spec {
    FactoryId(Pair<String>),
    DisplayName(Pair<String>),
    Tier(Pair<u8>),
    TagCount(Pair<u64>),
    Tag {
        actual: String,
        canonical: String,
        last: bool,
    },
    CostCount(Pair<u64>),
    CostKind(Pair<String>),
    CostAmount {
        actual: i64,
        canonical: i64,
        last: bool,
    },
    BuildTime(Pair<u32>),
    Power(Pair<i64>),
    RecipeSlots(Pair<u16>),
    Throughput(Pair<u32>),
    Maintenance(Pair<i64>),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Retirement {
        retired: bool,
    },
    BlockedAgent {
        owner: String,
        id: String,
    },
    BlockedExhausted {},
    Factory {
        exists: bool,
    },
    Builder {
        owner: String,
        builder: String,
    },
    Specification {
        field: Spec,
    },
    Slots {
        recipe_slots: u16,
    },
    // Paged reads the latest row here, Hot supplies the base durability.
    Durability {
        #[serde(deserialize_with = "Option::deserialize")]
        ppm: Option<i64>,
    },
    Site {
        exists: bool,
    },
    Anchor {
        exists: bool,
    },
    SiteActive {
        active: bool,
    },
    Chunk {
        ready: bool,
    },
    SiteLocation {
        site: String,
        location: String,
    },
    AnchorActive {
        active: bool,
    },
    FactoryLocation {
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<String>,
        location: String,
    },
    SiteOwner {
        purpose: Purpose,
        owner: String,
        site_owner: String,
    },
    AuthorizedAgent {
        purpose: Purpose,
        owner: String,
        id: String,
    },
    AuthorizedExhausted {},
    OrderFactory {
        exists: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    FactoryRetired,
    ReadBlockedAgent,
    ProductionAuthorityBlocked,
    ReadFactory,
    FactoryMissing,
    ReadAssembler { factory_kind: &'static str },
    OwnedWorkingAssemblerRequired,
    ReadFactoryId,
    ReadDisplayName,
    ReadTier,
    ReadTagCount,
    ReadTag,
    ReadCostCount,
    ReadCostKind,
    ReadCostAmount,
    ReadBuildTime,
    ReadPower,
    ReadRecipeSlots,
    ReadThroughput,
    ReadMaintenance,
    CheckSlots,
    ReadDurability,
    ReadSite,
    FactorySiteAuthorityUnavailable,
    ReadAnchor,
    FactoryLocationUnavailable,
    ReadSiteActive,
    ReadChunk,
    ReadSiteLocation,
    ReadAnchorActive,
    ReadFactoryLocation,
    ReadSiteOwner,
    ReadAuthorizedAgent,
    FactoryAuthorityChanged,
    ContinueQuote,
    ReadOrderFactory,
    VerifyOrderBinding,
}

fn specification(field: Spec) -> Decision {
    use self::Decision::*;
    match field {
        Spec::FactoryId(p) if p.actual == p.canonical => ReadDisplayName,
        Spec::DisplayName(p) if p.actual == p.canonical => ReadTier,
        Spec::Tier(p) if p.actual == p.canonical => ReadTagCount,
        Spec::TagCount(p) if p.actual == p.canonical => {
            if p.actual == 0 {
                ReadCostCount
            } else {
                ReadTag
            }
        }
        Spec::Tag {
            actual,
            canonical,
            last,
        } if actual == canonical => {
            if last { ReadCostCount } else { ReadTag }
        }
        Spec::CostCount(p) if p.actual == p.canonical => {
            if p.actual == 0 {
                ReadBuildTime
            } else {
                ReadCostKind
            }
        }
        Spec::CostKind(p) if p.actual == p.canonical => ReadCostAmount,
        Spec::CostAmount {
            actual,
            canonical,
            last,
        } if actual == canonical => {
            if last { ReadBuildTime } else { ReadCostKind }
        }
        Spec::BuildTime(p) if p.actual == p.canonical => ReadPower,
        Spec::Power(p) if p.actual == p.canonical => ReadRecipeSlots,
        Spec::RecipeSlots(p) if p.actual == p.canonical => ReadThroughput,
        Spec::Throughput(p) if p.actual == p.canonical => ReadMaintenance,
        Spec::Maintenance(p) if p.actual == p.canonical => CheckSlots,
        _ => OwnedWorkingAssemblerRequired,
    }
}

fn production_ready(purpose: Purpose) -> Decision {
    match purpose {
        Purpose::Quote => Decision::ContinueQuote,
        Purpose::Order => Decision::ReadOrderFactory,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Retirement { retired: true } => FactoryRetired,
        Input::Retirement { retired: false } => ReadBlockedAgent,
        Input::BlockedAgent { owner, id } if owner == id => ProductionAuthorityBlocked,
        Input::BlockedAgent { .. } => ReadBlockedAgent,
        Input::BlockedExhausted {} => ReadFactory,
        Input::Factory { exists: false } | Input::OrderFactory { exists: false } => FactoryMissing,
        Input::Factory { exists: true } => ReadAssembler {
            factory_kind: "factory.assembler.mk1",
        },
        Input::Builder { owner, builder } if owner == builder => ReadFactoryId,
        Input::Specification { field } => specification(field),
        Input::Slots { recipe_slots } if recipe_slots >= 2 => ReadDurability,
        Input::Durability { ppm: Some(ppm) } if ppm > 0 => ReadSite,
        Input::Builder { .. } | Input::Slots { .. } | Input::Durability { .. } => {
            OwnedWorkingAssemblerRequired
        }
        // A missing anchor precedes even an inactive or unready site.
        Input::Site { exists: false } => FactorySiteAuthorityUnavailable,
        Input::Site { exists: true } => ReadAnchor,
        Input::Anchor { exists: false } => FactoryLocationUnavailable,
        Input::Anchor { exists: true } => ReadSiteActive,
        Input::SiteActive { active: true } => ReadChunk,
        Input::Chunk { ready: true } => ReadSiteLocation,
        Input::SiteLocation { site, location } if site == location => ReadAnchorActive,
        Input::AnchorActive { active: true } => ReadFactoryLocation,
        Input::FactoryLocation {
            stored: Some(stored),
            location,
        } if stored == location => ReadSiteOwner,
        Input::SiteActive { .. }
        | Input::Chunk { .. }
        | Input::SiteLocation { .. }
        | Input::AnchorActive { .. }
        | Input::FactoryLocation { .. }
        | Input::AuthorizedExhausted {} => FactoryAuthorityChanged,
        Input::SiteOwner {
            purpose,
            owner,
            site_owner,
        } if owner == site_owner => production_ready(purpose),
        Input::AuthorizedAgent { purpose, owner, id } if owner == id => production_ready(purpose),
        Input::SiteOwner { .. } | Input::AuthorizedAgent { .. } => ReadAuthorizedAgent,
        // Orders repeat the factory lookup. The host then checks the input
        // ledger before resolving the root player, source and public key.
        Input::OrderFactory { exists: true } => VerifyOrderBinding,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, Pair, Purpose, decide};

    #[test]
    fn retired_then_exact_block_list_before_factory_or_builder() {
        assert_eq!(decide(Retirement { retired: true }), FactoryRetired);
        assert_eq!(decide(Retirement { retired: false }), ReadBlockedAgent);
        let blocked = |id: &str| {
            decide(BlockedAgent {
                owner: "A".into(),
                id: id.into(),
            })
        };
        assert_eq!(blocked(" A"), ReadBlockedAgent);
        assert_eq!(blocked("A"), ProductionAuthorityBlocked);
        assert_eq!(decide(BlockedExhausted {}), ReadFactory);
        assert_eq!(decide(Factory { exists: false }), FactoryMissing);
        let factory_kind = "factory.assembler.mk1";
        let expected = ReadAssembler { factory_kind };
        assert_eq!(decide(Factory { exists: true }), expected);
        let builder = |id: &str| {
            decide(Builder {
                owner: "A".into(),
                builder: id.into(),
            })
        };
        assert_eq!(builder("a"), OwnedWorkingAssemblerRequired);
        assert_eq!(builder("A"), ReadFactoryId);
    }

    fn same<T: Clone>(canonical: T) -> Pair<T> {
        Pair {
            actual: canonical.clone(),
            canonical,
        }
    }

    #[test]
    fn compare_each_ordered_assembler_field_before_the_slot_guard() {
        use super::Spec::*;
        let check = |field| decide(Specification { field });
        assert_eq!(check(FactoryId(same("F".into()))), ReadDisplayName);
        assert_eq!(check(DisplayName(same("Assembler MK1".into()))), ReadTier);
        assert_eq!(check(Tier(same(3))), ReadTagCount);
        assert_eq!(check(TagCount(same(2))), ReadTag);
        let tag = |actual: &str, canonical: &str, last| {
            check(Tag {
                actual: actual.into(),
                canonical: canonical.into(),
                last,
            })
        };
        let swapped = tag("precision", "assembler", false);
        assert_eq!(swapped, OwnedWorkingAssemblerRequired);
        assert_eq!(tag("assembler", "assembler", false), ReadTag);
        assert_eq!(tag("precision", "precision", true), ReadCostCount);
        assert_eq!(check(CostCount(same(3))), ReadCostKind);
        assert_eq!(check(CostKind(same("iron_ingot".into()))), ReadCostAmount);
        let amount = |actual, last| {
            check(CostAmount {
                actual,
                canonical: 8,
                last,
            })
        };
        assert_eq!(amount(-1, true), OwnedWorkingAssemblerRequired);
        assert_eq!(amount(8, false), ReadCostKind);
        assert_eq!(amount(8, true), ReadBuildTime);
        assert_eq!(check(BuildTime(same(1))), ReadPower);
        assert_eq!(check(Power(same(20))), ReadRecipeSlots);
        assert_eq!(check(RecipeSlots(same(2))), ReadThroughput);
        assert_eq!(check(Throughput(same(10_000))), ReadMaintenance);
        assert_eq!(check(Maintenance(same(1))), CheckSlots);
    }

    #[test]
    fn slots_precede_the_latest_durability_even_if_the_row_disappeared() {
        let slots = |recipe_slots| decide(Slots { recipe_slots });
        assert_eq!(slots(1), OwnedWorkingAssemblerRequired);
        assert_eq!(slots(2), ReadDurability);
        let check = |ppm| decide(Durability { ppm });
        for ppm in [None, Some(i64::MIN), Some(0)] {
            assert_eq!(check(ppm), OwnedWorkingAssemblerRequired);
        }
        assert_eq!(check(Some(1)), ReadSite);
    }

    #[test]
    fn a_paid_step_cannot_supply_later_fields_or_omit_latest_row_evidence() {
        use serde_json::{from_value, json};
        let field = json!({"recipe_slots": {"actual": 3, "canonical": 2}});
        let step = json!({"kind": "specification", "field": field});
        assert_eq!(decide(from_value(step).unwrap()), OwnedWorkingAssemblerRequired);
        let early = json!({"kind": "slots", "recipe_slots": 2, "ppm": 3});
        assert!(from_value::<super::Input>(early).is_err());
        for kind in ["blocked_exhausted", "authorized_exhausted"] {
            let extra = json!({"kind": kind, "owner": "late"});
            assert!(from_value::<super::Input>(extra).is_err());
            let end = json!({"kind": kind});
            assert!(from_value::<super::Input>(end).is_ok());
        }
        let missing = json!({"kind": "durability"});
        assert!(from_value::<super::Input>(missing).is_err());
        let absent = json!({"kind": "durability", "ppm": null});
        let result = decide(from_value(absent).unwrap());
        assert_eq!(result, OwnedWorkingAssemblerRequired);
    }

    #[test]
    fn site_and_anchor_lookups_before_activity_and_raw_location_checks() {
        assert_eq!(decide(Site { exists: false }), FactorySiteAuthorityUnavailable);
        assert_eq!(decide(Site { exists: true }), ReadAnchor);
        assert_eq!(decide(Anchor { exists: false }), FactoryLocationUnavailable);
        assert_eq!(decide(Anchor { exists: true }), ReadSiteActive);
        assert_eq!(decide(SiteActive { active: false }), FactoryAuthorityChanged);
        assert_eq!(decide(SiteActive { active: true }), ReadChunk);
        assert_eq!(decide(Chunk { ready: false }), FactoryAuthorityChanged);
        assert_eq!(decide(Chunk { ready: true }), ReadSiteLocation);
        let site = |id: &str| {
            decide(SiteLocation {
                site: id.into(),
                location: "L".into(),
            })
        };
        assert_eq!(site("L "), FactoryAuthorityChanged);
        assert_eq!(site("L"), ReadAnchorActive);
        assert_eq!(decide(AnchorActive { active: false }), FactoryAuthorityChanged);
        assert_eq!(decide(AnchorActive { active: true }), ReadFactoryLocation);
        let factory = |stored| {
            decide(FactoryLocation {
                stored,
                location: "L".into(),
            })
        };
        assert_eq!(factory(None), FactoryAuthorityChanged);
        assert_eq!(factory(Some("l".into())), FactoryAuthorityChanged);
        assert_eq!(factory(Some("L".into())), ReadSiteOwner);
    }

    #[test]
    fn only_nonowners_scan_and_only_orders_repeat_the_factory_lookup() {
        let direct = |purpose, id: &str| {
            decide(SiteOwner {
                purpose,
                owner: "A".into(),
                site_owner: id.into(),
            })
        };
        assert_eq!(direct(Purpose::Quote, "A"), ContinueQuote);
        assert_eq!(direct(Purpose::Order, "A"), ReadOrderFactory);
        assert_eq!(direct(Purpose::Order, "a"), ReadAuthorizedAgent);
        let allowed = |purpose, id: &str| {
            decide(AuthorizedAgent {
                purpose,
                owner: "A".into(),
                id: id.into(),
            })
        };
        assert_eq!(allowed(Purpose::Order, "A "), ReadAuthorizedAgent);
        assert_eq!(decide(AuthorizedExhausted {}), FactoryAuthorityChanged);
        assert_eq!(allowed(Purpose::Quote, "A"), ContinueQuote);
        assert_eq!(allowed(Purpose::Order, "A"), ReadOrderFactory);
        assert_eq!(decide(OrderFactory { exists: false }), FactoryMissing);
        assert_eq!(decide(OrderFactory { exists: true }), VerifyOrderBinding);
    }
}
