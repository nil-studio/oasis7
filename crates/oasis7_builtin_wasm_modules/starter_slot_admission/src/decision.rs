//! One validate_slot step. Bind all paid reads to one offer, slot and time.
//! Null means a successful miss. ReadAnchor calls active_location_anchor_revision
//! and propagates its original error. ReadOccupancy uses starter.ring_unlock
//! Retired/Build through the built result only. Never follow it into claims.
//! Only the structural count and public view treat a refusal as unavailable.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    site_id: String,
    location_id: String,
    active: bool,
    chunk_ready: bool,
    authority_revision: u64,
    owner_agent_id: String,
    registered_at: u64,
    authorized_agent_ids: Vec<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    factory_id: String,
    tier: u8,
    recipe_slots: u16,
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Power {
    active: bool,
    authority_revision: u64,
    factory_id: String,
    factory_kind: String,
    electricity_amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Site {
        site_id: String,
        location_id: String,
        supplier: String,
        now: u64,
        revision: u64,
        exact: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Site>,
    },
    Anchor {
        revision: u64,
        expected: u64,
    },
    Occupancy {
        built: bool,
    },
    Factory {
        found: bool,
    },
    Profile {
        pinned: Profile,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Profile>,
    },
    // Project the four relevant fields from the already read built-in spec.
    Canonical {
        pinned: Profile,
        spec: Profile,
    },
    Power {
        factory_id: String,
        factory_kind: String,
        revision: u64,
        electricity: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Power>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    ReadAnchor,
    ReadOccupancy,
    ReadFactory,
    ReadProfile,
    CompareCanonical,
    ReadPower,
    Admit,
    // Native error suffixes following ordinary_starter_.
    SiteMissing,
    SiteAuthorityChanged,
    SlotOccupied,
    FactoryUnavailable,
    FactoryProfileChanged,
    ConstructionPowerMissing,
    ConstructionPowerChanged,
}

fn normalized(tags: &[String]) -> BTreeSet<String> {
    tags.iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Site { row: None, .. } => SiteMissing,
        Input::Site {
            site_id,
            location_id,
            supplier,
            now,
            revision,
            exact,
            row: Some(site),
        } => {
            let stale = if exact {
                site.authority_revision != revision
            } else {
                site.authority_revision < revision
            };
            if site.site_id != site_id
                || site.location_id != location_id
                || !site.active
                || !site.chunk_ready
                || stale
                || site.owner_agent_id != supplier
                || site.registered_at > now
                || site.authorized_agent_ids != [supplier]
            {
                SiteAuthorityChanged
            } else {
                ReadAnchor
            }
        }
        Input::Anchor { revision, expected } if revision == expected => ReadOccupancy,
        Input::Anchor { .. } => SiteAuthorityChanged,
        Input::Occupancy { built: true } => SlotOccupied,
        Input::Occupancy { built: false } => ReadFactory,
        Input::Factory { found: false } => FactoryUnavailable,
        Input::Factory { found: true } => ReadProfile,
        Input::Profile { pinned, stored } => {
            if stored.as_ref() == Some(&pinned) {
                CompareCanonical
            } else {
                FactoryProfileChanged
            }
        }
        Input::Canonical { pinned, spec } => {
            if pinned.factory_id != spec.factory_id
                || pinned.tier != spec.tier
                || pinned.recipe_slots != spec.recipe_slots
                || normalized(&pinned.tags) != normalized(&spec.tags)
            {
                FactoryProfileChanged
            } else {
                ReadPower
            }
        }
        Input::Power { row: None, .. } => ConstructionPowerMissing,
        Input::Power {
            factory_id,
            factory_kind,
            revision,
            electricity,
            row: Some(power),
        } => {
            if !power.active
                || power.authority_revision == 0
                || power.factory_id != factory_id
                || power.factory_kind != factory_kind
                || power.authority_revision != revision
                || power.electricity_amount != electricity
                || power.electricity_amount < 0
            {
                ConstructionPowerChanged
            } else {
                Admit
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Power, Profile, Site, decide};

    fn site(revision: u64, exact: bool, ids: &[&str]) -> Decision {
        let row = Site {
            site_id: "s".into(),
            location_id: "l".into(),
            active: true,
            chunk_ready: true,
            authority_revision: revision,
            owner_agent_id: "owner".into(),
            registered_at: 9,
            authorized_agent_ids: ids.iter().map(|id| id.to_string()).collect(),
        };
        decide(Input::Site {
            site_id: "s".into(),
            location_id: "l".into(),
            supplier: "owner".into(),
            now: 9,
            revision: 4,
            exact,
            row: Some(row),
        })
    }

    #[test]
    fn only_publication_requires_the_exact_site_revision() {
        let owner = &["owner"];
        assert_eq!(site(4, true, owner), ReadAnchor);
        assert_eq!(site(5, true, owner), SiteAuthorityChanged);
        assert_eq!(site(5, false, owner), ReadAnchor);
        assert_eq!(site(3, false, owner), SiteAuthorityChanged);
    }

    #[test]
    fn authorization_requires_the_single_supplier_before_anchor_access() {
        assert_eq!(site(4, false, &[]), SiteAuthorityChanged);
        assert_eq!(site(4, false, &["other"]), SiteAuthorityChanged);
        let extra = site(4, false, &["owner", "owner"]);
        assert_eq!(extra, SiteAuthorityChanged);
    }

    #[test]
    fn anchor_and_occupancy_stop_before_the_factory_lookup() {
        let anchor = |revision| {
            decide(Input::Anchor {
                revision,
                expected: 3,
            })
        };
        assert_eq!(anchor(4), SiteAuthorityChanged);
        assert_eq!(anchor(3), ReadOccupancy);
        assert_eq!(decide(Input::Occupancy { built: true }), SlotOccupied);
        assert_eq!(decide(Input::Occupancy { built: false }), ReadFactory);
        assert_eq!(decide(Input::Factory { found: false }), FactoryUnavailable);
        assert_eq!(decide(Input::Factory { found: true }), ReadProfile);
    }

    fn profile(tags: &[&str]) -> Profile {
        Profile {
            factory_id: "f".into(),
            tier: 2,
            recipe_slots: 1,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
        }
    }

    #[test]
    fn stored_tags_are_ordered_and_exact_before_canonical_comparison() {
        let compare = |stored| {
            decide(Input::Profile {
                pinned: profile(&["B", "a"]),
                stored,
            })
        };
        assert_eq!(compare(None), FactoryProfileChanged);
        let reordered = compare(Some(profile(&["a", "B"])));
        assert_eq!(reordered, FactoryProfileChanged);
        let folded = compare(Some(profile(&["b", "a"])));
        assert_eq!(folded, FactoryProfileChanged);
        assert_eq!(compare(Some(profile(&["B", "a"]))), CompareCanonical);
    }

    #[test]
    fn canonical_matching_checks_scalars_and_nonempty_ascii_folded_sets() {
        let compare = |spec| {
            decide(Input::Canonical {
                pinned: profile(&[" B ", "a", "", "b", "Ä"]),
                spec,
            })
        };
        let same = || profile(&["a", "Ä", "b"]);
        assert_eq!(compare(same()), ReadPower);
        let lower = compare(profile(&["a", "ä", "b"]));
        assert_eq!(lower, FactoryProfileChanged);
        let mut wrong = same();
        wrong.recipe_slots += 1;
        assert_eq!(compare(wrong), FactoryProfileChanged);
        let mut wrong = same();
        wrong.tier += 1;
        assert_eq!(compare(wrong), FactoryProfileChanged);
    }

    #[test]
    fn power_allows_zero_amount_but_never_zero_revision() {
        let check = |revision, electricity, present: bool| {
            decide(Input::Power {
                factory_id: "f".into(),
                factory_kind: "k".into(),
                revision,
                electricity,
                row: present.then(|| Power {
                    active: true,
                    authority_revision: revision,
                    factory_id: "f".into(),
                    factory_kind: "k".into(),
                    electricity_amount: electricity,
                }),
            })
        };
        assert_eq!(check(1, 0, false), ConstructionPowerMissing);
        assert_eq!(check(0, 1, true), ConstructionPowerChanged);
        assert_eq!(check(1, -1, true), ConstructionPowerChanged);
        assert_eq!(check(1, 0, true), Admit);
    }
}
