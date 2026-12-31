//! MinimumService registration, before any emergency supply allocation.
//! The host first checks world scope, caller, owner, controller and source.
//! Bind every step to one registration, snapshot and cursor. Lookups use the
//! exact stored keys. Only the host meters, verifies evidence and commits.
//! Continue never grants authority. A bad probe count aborts the protocol.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    location_id: String,
    region_id: String,
}

impl Place {
    fn conflicts(&self, prior: &Self) -> bool {
        self.location_id == prior.location_id && self.region_id != prior.region_id
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    active: bool,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Terms {
        now: u64,
        registered_at: u64,
        electricity_per_interval: i64,
        // Cardinality of the actual BTreeSet, not a raw input list.
        recipe_count: u64,
    },
    // Hot checks the obligation key before these fields. Paged checks
    // them first, then the base key and each pending registration.
    Identifiers {
        obligation_id: String,
        region_id: String,
        location_id: String,
        controller_id: String,
        beneficiary_id: String,
        region_budget_lineage: String,
        source_ref: String,
    },
    ObligationLookup {
        exists: bool,
    },
    PriorObligation {
        requested: String,
        stored: String,
    },
    // Hot completes the entire scope pass before testing intersections.
    HotScope {
        requested: Place,
        stored: Place,
    },
    HotBeneficiary {
        requested: String,
        stored: String,
    },
    HotRecipeLookup {
        present: bool,
    },
    // Paged visits base then pending rows. Start both flags at false.
    // Every matching beneficiary requires ALL metered set lookups, even
    // after a conflict. Only PagedComplete can reject this scan.
    PagedRow {
        requested: Place,
        stored: Place,
        beneficiary_id: String,
        stored_beneficiary_id: String,
        scope_conflict: bool,
    },
    PagedRecipes {
        overlap: bool,
        recipe_count: u64,
        present: Vec<bool>,
    },
    PagedComplete {
        scope_conflict: bool,
        overlap: bool,
    },
    LocationLookup {
        exists: bool,
    },
    Location {
        requested: String,
        location_id: String,
        active: bool,
        effective_at: u64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        anchor: Option<Anchor>,
    },
    // Only after the host checks the world binding, manifest and certificate.
    // Paged checks the base lookup and every same-region pending lineage.
    PriorRegion {
        requested: String,
        stored: String,
    },
    Lineage {
        requested: String,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NeedSourceUnverifiable,
    ScopeMismatch,
    Continue,
    ProbeRecipes,
    Scanned {
        scope_conflict: bool,
        probe_recipes: bool,
    },
    InvalidProbeCount,
    RecipesChecked {
        overlap: bool,
    },
    ReadLocation,
    ReadAnchor,
    VerifyWorldAndAuthority,
    ReadLineage,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Terms {
            now,
            registered_at,
            electricity_per_interval,
            recipe_count,
        } => {
            if registered_at != now
                || !(1..=1_000_000_000).contains(&electricity_per_interval)
                || !(1..=128).contains(&recipe_count)
            {
                NeedSourceUnverifiable
            } else {
                Continue
            }
        }
        Input::Identifiers {
            obligation_id,
            region_id,
            location_id,
            controller_id,
            beneficiary_id,
            region_budget_lineage,
            source_ref,
        } => {
            let ids = [
                obligation_id,
                region_id,
                location_id,
                controller_id,
                beneficiary_id,
                region_budget_lineage,
            ];
            if ids.iter().any(|id| id.is_empty() || id.len() > 128) || source_ref.len() > 256 {
                NeedSourceUnverifiable
            } else {
                Continue
            }
        }
        Input::ObligationLookup { exists: true } => NeedSourceUnverifiable,
        Input::PriorObligation { requested, stored } if requested == stored => {
            NeedSourceUnverifiable
        }
        Input::HotScope { requested, stored } if requested.conflicts(&stored) => ScopeMismatch,
        Input::HotBeneficiary { requested, stored } if requested == stored => ProbeRecipes,
        Input::HotRecipeLookup { present: true } => NeedSourceUnverifiable,
        Input::PagedRow {
            requested,
            stored,
            beneficiary_id,
            stored_beneficiary_id,
            scope_conflict,
        } => Scanned {
            scope_conflict: scope_conflict | requested.conflicts(&stored),
            probe_recipes: beneficiary_id == stored_beneficiary_id,
        },
        Input::PagedRecipes {
            overlap,
            recipe_count,
            present,
        } => {
            if !(1..=128).contains(&recipe_count) || present.len() as u64 != recipe_count {
                return InvalidProbeCount;
            }
            RecipesChecked {
                overlap: overlap || present.contains(&true),
            }
        }
        Input::PagedComplete {
            scope_conflict: true,
            ..
        } => ScopeMismatch,
        Input::PagedComplete { overlap: true, .. } => NeedSourceUnverifiable,
        Input::PagedComplete { .. } => ReadLocation,
        Input::LocationLookup { exists: false } => NeedSourceUnverifiable,
        Input::LocationLookup { exists: true } => ReadAnchor,
        Input::Location {
            requested,
            location_id,
            active,
            effective_at,
            now,
            anchor,
        } => {
            let Some(anchor) = anchor else {
                return NeedSourceUnverifiable;
            };
            if !active
                || !anchor.active
                || location_id != requested
                || effective_at > now
                || anchor.effective_at > now
            {
                NeedSourceUnverifiable
            } else {
                VerifyWorldAndAuthority
            }
        }
        Input::PriorRegion { requested, stored } if requested == stored => ReadLineage,
        Input::Lineage {
            requested,
            stored: Some(stored),
        } if requested != stored => ScopeMismatch,
        Input::ObligationLookup { .. }
        | Input::PriorObligation { .. }
        | Input::HotScope { .. }
        | Input::HotBeneficiary { .. }
        | Input::HotRecipeLookup { .. }
        | Input::PriorRegion { .. }
        | Input::Lineage { .. } => Continue,
    }
}

#[cfg(test)]
mod tests {
    use super::{Anchor, Decision::*, Input::*, Place, decide};

    fn site(region: &str) -> Place {
        Place {
            location_id: "plant".into(),
            region_id: region.into(),
        }
    }

    #[test]
    fn exact_tick_bounded_power_and_recipe_set_size() {
        let terms = |registered_at, electricity_per_interval, recipe_count| {
            decide(Terms {
                now: 4,
                registered_at,
                electricity_per_interval,
                recipe_count,
            })
        };
        assert_eq!(terms(4, 1, 1), Continue);
        assert_eq!(terms(4, 1_000_000_000, 128), Continue);
        assert_eq!(terms(3, 1, 1), NeedSourceUnverifiable);
        assert_eq!(terms(4, 0, 1), NeedSourceUnverifiable);
        assert_eq!(terms(4, 1_000_000_001, 1), NeedSourceUnverifiable);
        assert_eq!(terms(4, 1, 0), NeedSourceUnverifiable);
        assert_eq!(terms(4, 1, 129), NeedSourceUnverifiable);
    }

    #[test]
    fn identifier_limits_use_bytes_without_trimming_and_both_key_sources_count() {
        let ids = |location_id, source_ref| {
            decide(Identifiers {
                obligation_id: " ".into(),
                region_id: "r".into(),
                location_id,
                controller_id: "c".into(),
                beneficiary_id: "b".into(),
                region_budget_lineage: "l".into(),
                source_ref,
            })
        };
        assert_eq!(ids("é".repeat(64), "s".repeat(256)), Continue);
        assert_eq!(ids("é".repeat(65), "".into()), NeedSourceUnverifiable);
        assert_eq!(ids("".into(), "s".into()), NeedSourceUnverifiable);
        assert_eq!(ids("l".into(), "s".repeat(257)), NeedSourceUnverifiable);
        assert_eq!(decide(ObligationLookup { exists: true }), NeedSourceUnverifiable);
        let prior = |stored: &str| {
            decide(PriorObligation {
                requested: "x".into(),
                stored: stored.into(),
            })
        };
        assert_eq!(prior(" x"), Continue);
        assert_eq!(prior("x"), NeedSourceUnverifiable);
    }

    #[test]
    fn hot_checks_scope_before_recipe_intersection_for_the_same_beneficiary() {
        let check = |stored| {
            decide(HotScope {
                requested: site("a"),
                stored,
            })
        };
        assert_eq!(check(site("b")), ScopeMismatch);
        assert_eq!(check(site("a")), Continue);
        let mut other = site("b");
        other.location_id = "plant ".into();
        assert_eq!(check(other), Continue);
        let scan = |stored: &str| {
            decide(HotBeneficiary {
                requested: "b".into(),
                stored: stored.into(),
            })
        };
        assert_eq!(scan("B"), Continue);
        assert_eq!(scan("b"), ProbeRecipes);
        assert_eq!(decide(HotRecipeLookup { present: false }), Continue);
        assert_eq!(decide(HotRecipeLookup { present: true }), NeedSourceUnverifiable);
    }

    #[test]
    fn paged_defers_both_conflicts_and_preserves_scope_precedence() {
        let row = |region, stored: &str, scope_conflict| {
            decide(PagedRow {
                requested: site("a"),
                stored: site(region),
                beneficiary_id: "b".into(),
                stored_beneficiary_id: stored.into(),
                scope_conflict,
            })
        };
        let conflict = Scanned {
            scope_conflict: true,
            probe_recipes: true,
        };
        assert_eq!(row("z", "b", false), conflict);
        assert_eq!(row("a", "b", true), conflict);
        let unrelated = Scanned {
            scope_conflict: false,
            probe_recipes: false,
        };
        assert_eq!(row("a", "B", false), unrelated);
        let probes = |overlap, present| {
            decide(PagedRecipes {
                overlap,
                recipe_count: 2,
                present,
            })
        };
        assert_eq!(probes(true, vec![true]), InvalidProbeCount);
        let hit = RecipesChecked { overlap: true };
        assert_eq!(probes(false, vec![false, true]), hit);
        assert_eq!(probes(true, vec![false, false]), hit);
        let finish = |scope_conflict, overlap| {
            decide(PagedComplete {
                scope_conflict,
                overlap,
            })
        };
        assert_eq!(finish(true, true), ScopeMismatch);
        assert_eq!(finish(false, true), NeedSourceUnverifiable);
        assert_eq!(finish(false, false), ReadLocation);
    }

    #[test]
    fn both_active_location_records_must_be_effective_by_now() {
        assert_eq!(decide(LocationLookup { exists: false }), NeedSourceUnverifiable);
        assert_eq!(decide(LocationLookup { exists: true }), ReadAnchor);
        let location = |id: &str, active, effective_at, anchor| {
            decide(Location {
                requested: "plant".into(),
                location_id: id.into(),
                active,
                effective_at,
                now: 5,
                anchor,
            })
        };
        let at = |active, effective_at| {
            Some(Anchor {
                active,
                effective_at,
            })
        };
        assert_eq!(location("plant", true, 5, None), NeedSourceUnverifiable);
        let bad = NeedSourceUnverifiable;
        assert_eq!(location("other", true, 5, at(true, 5)), bad);
        assert_eq!(location("plant", false, 5, at(true, 5)), bad);
        assert_eq!(location("plant", true, 5, at(false, 5)), bad);
        assert_eq!(location("plant", true, 6, at(true, 5)), bad);
        assert_eq!(location("plant", true, 5, at(true, 6)), bad);
        let valid = location("plant", true, 5, at(true, 5));
        assert_eq!(valid, VerifyWorldAndAuthority);
    }

    #[test]
    fn after_authority_only_matching_regions_constrain_lineage() {
        let region = |stored: &str| {
            decide(PriorRegion {
                requested: "north".into(),
                stored: stored.into(),
            })
        };
        assert_eq!(region("south"), Continue);
        assert_eq!(region("north"), ReadLineage);
        let check = |stored| {
            decide(Lineage {
                requested: "line".into(),
                stored,
            })
        };
        assert_eq!(check(None), Continue);
        assert_eq!(check(Some("line".into())), Continue);
        assert_eq!(check(Some("line ".into())), ScopeMismatch);
    }
}
