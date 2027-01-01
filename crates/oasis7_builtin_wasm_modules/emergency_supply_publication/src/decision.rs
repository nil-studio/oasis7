//! Private steps after world binding and governance, never publication rights.
//! Bind every step to one command, actor, clock and paid view. Preserve Paged
//! prior overlays and pay_source_checks before entering the rule. Propagate
//! owner read and hash failures immediately. Use exact untrimmed string
//! equality classes with inverse lookups, never hashes as substitute keys.
//! Walk sets and maps in native order, including asymmetric tails. Only a
//! double null ends comparison. Keep writes and receipts atomic in the host.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    obligation: Key,
    beneficiary: Key,
    controller: Key,
    region: Key,
    location: Key,
    registered_at: u64,
    electricity_per_interval: i64,
    public_critical: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Set {
    Recipes,
    Obligations,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prior {
    #[serde(deserialize_with = "Option::deserialize")]
    delivery_target: Option<Key>,
    #[serde(deserialize_with = "Option::deserialize")]
    starter_key: Option<Key>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    active: bool,
    agent: Key,
    location: Key,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    active: bool,
    location: Key,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Read minimum_services by the proposed obligation ID.
    Contract {
        proposed: Registration,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Registration>,
    },
    Set {
        field: Set,
        #[serde(deserialize_with = "Option::deserialize")]
        proposed: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Key>,
    },
    // Compare source_ref after recipe IDs. Age uses the outer contract time.
    Terms {
        proposed_source: Key,
        stored_source: Key,
        owner_source: Key,
        contract_time: u64,
        now: u64,
        actor: Key,
        operator: Key,
        beneficiary: Key,
    },
    // Host independently verifies beneficiary owner, controller, current
    // source ID and primary operator using the native Hot or Paged resolver.
    Owner {
        current: bool,
    },
    Prior {
        agent: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Prior>,
    },
    Location {
        agent: Key,
        location: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Authority>,
    },
    Anchor {
        location: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Anchor>,
    },
    Lineage {
        proposed: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Key>,
    },
    // Host hashes the complete original observation vector. For a huge
    // source_ref send a UTF-8 prefix longer than the expected reference
    // and complete=false. A truncated prefix can never match.
    Reference {
        digest: String,
        supplied: String,
        complete: bool,
    },
    // Only after emergency.supply_evidence returns Valid, either recovery
    // outcome. Keep the original errors for stale, invalid or overflow.
    Valid {},
    // Compare (window_start, world_root) at snapshot_key(region, start).
    Snapshot {
        proposed: (u64, Key),
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<(u64, Key)>,
    },
    Coverage {
        index: u8,
        #[serde(deserialize_with = "Option::deserialize")]
        proposed: Option<(Key, i64)>,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<(Key, i64)>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NeedSourceUnverifiable,
    CompareRecipes,
    CheckTerms,
    VerifyOwner,
    PreviousRecovery,
    UseDelivery,
    UseStarter,
    ReadBaseLocation,
    ReadAnchor,
    // Upsert the exact submitted registration and return its obligation ID.
    StoreService,
    InvalidEvidence,
    HashObservations,
    ValidateObservations { require_shortage: bool },
    ReadSnapshot { index: u8 },
    CompareObligations,
    CompareCoverage,
    // Upsert the unchanged evidence under the command key and return it.
    StoreEvidence,
    InvalidStep,
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};

    match input {
        I::Contract { proposed, stored } if stored == Some(proposed) => CompareRecipes,
        I::Contract { .. } => NeedSourceUnverifiable,
        I::Set {
            field,
            proposed,
            stored,
        } => match (field, proposed == stored, proposed.is_none()) {
            (Set::Recipes, false, _) => NeedSourceUnverifiable,
            (Set::Obligations, false, _) => InvalidEvidence,
            (Set::Recipes, true, false) => CompareRecipes,
            (Set::Recipes, true, true) => CheckTerms,
            (Set::Obligations, true, false) => CompareObligations,
            (Set::Obligations, true, true) => CompareCoverage,
        },
        I::Terms {
            proposed_source,
            stored_source,
            owner_source,
            contract_time,
            now,
            actor,
            operator,
            beneficiary,
        } => {
            if proposed_source != stored_source
                || contract_time.checked_add(600).is_none_or(|t| t > now)
                || (actor != operator && actor != beneficiary)
                || stored_source != owner_source
            {
                NeedSourceUnverifiable
            } else {
                VerifyOwner
            }
        }
        I::Owner { current: false } => NeedSourceUnverifiable,
        I::Owner { current: true } => PreviousRecovery,
        I::Prior { row: None, .. } => ReadBaseLocation,
        I::Prior {
            agent,
            row: Some(row),
        } => {
            if row.delivery_target == Some(agent) {
                UseDelivery
            } else if row.starter_key == Some(agent) {
                UseStarter
            } else {
                PreviousRecovery
            }
        }
        // The first matching record wins even if its authority is invalid.
        I::Location {
            agent,
            location,
            now,
            row: Some(a),
        } if a.active && a.agent == agent && a.location == location && a.effective_at <= now => {
            ReadAnchor
        }
        I::Location { .. } => NeedSourceUnverifiable,
        I::Anchor {
            location,
            now,
            row: Some(a),
        } if a.active && a.location == location && a.effective_at <= now => StoreService,
        I::Anchor { .. } => NeedSourceUnverifiable,
        I::Lineage { proposed, stored } if stored == Some(proposed) => HashObservations,
        I::Lineage { .. } => InvalidEvidence,
        I::Reference {
            digest,
            supplied,
            complete,
        } if complete && supplied.strip_prefix("observations:") == Some(digest.as_str()) => {
            ValidateObservations {
                require_shortage: false,
            }
        }
        I::Reference { .. } => InvalidEvidence,
        I::Valid {} => ReadSnapshot { index: 0 },
        I::Snapshot { proposed, stored } if stored == Some(proposed) => CompareObligations,
        I::Snapshot { .. } => InvalidEvidence,
        I::Coverage {
            index,
            proposed,
            stored,
        } => {
            if index >= 3 {
                InvalidStep
            } else if proposed != stored {
                InvalidEvidence
            } else if proposed.is_some() {
                CompareCoverage
            } else if index == 2 {
                StoreEvidence
            } else {
                ReadSnapshot { index: index + 1 }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Anchor, Authority, Decision::*, Input as I, Prior, Registration, Set, decide};

    #[test]
    fn every_registration_field_and_recipe_tail_matters() {
        let proposed = Registration {
            obligation: 1,
            beneficiary: 2,
            controller: 3,
            region: 4,
            location: 5,
            registered_at: 10,
            electricity_per_interval: 9,
            public_critical: true,
        };
        let check = |stored| decide(I::Contract { proposed, stored });
        assert_eq!(check(None), NeedSourceUnverifiable);
        assert_eq!(check(Some(proposed)), CompareRecipes);
        let mut changed = proposed;
        changed.public_critical = false;
        assert_eq!(check(Some(changed)), NeedSourceUnverifiable);
        let tail = |stored| {
            decide(I::Set {
                field: Set::Recipes,
                proposed: None,
                stored,
            })
        };
        assert_eq!(tail(Some(1)), NeedSourceUnverifiable);
        assert_eq!(tail(None), CheckTerms);
    }

    #[test]
    fn contract_maturity_roles_and_source_precede_owner() {
        let check = |contract_time, actor, owner_source| {
            decide(I::Terms {
                proposed_source: 1,
                stored_source: 1,
                owner_source,
                contract_time,
                now: 700,
                actor,
                operator: 2,
                beneficiary: 3,
            })
        };
        assert_eq!(check(100, 2, 1), VerifyOwner);
        assert_eq!(check(100, 3, 1), VerifyOwner);
        assert_eq!(check(101, 2, 1), NeedSourceUnverifiable);
        assert_eq!(check(u64::MAX, 2, 1), NeedSourceUnverifiable);
        assert_eq!(check(100, 4, 1), NeedSourceUnverifiable);
        assert_eq!(check(100, 2, 5), NeedSourceUnverifiable);
        assert_eq!(decide(I::Owner { current: false }), NeedSourceUnverifiable);
    }

    #[test]
    fn newest_recovery_prefers_delivery_over_starter() {
        let check = |delivery_target, starter_key| {
            decide(I::Prior {
                agent: 7,
                row: Some(Prior {
                    delivery_target,
                    starter_key,
                }),
            })
        };
        assert_eq!(check(Some(7), Some(7)), UseDelivery);
        assert_eq!(check(Some(8), Some(7)), UseStarter);
        assert_eq!(check(None, Some(8)), PreviousRecovery);
        assert_eq!(decide(I::Prior { agent: 7, row: None }), ReadBaseLocation);
    }

    #[test]
    fn invalid_latest_authority_never_falls_back() {
        let check = |agent, effective_at| {
            decide(I::Location {
                agent: 7,
                location: 3,
                now: 9,
                row: Some(Authority {
                    active: true,
                    agent,
                    location: 3,
                    effective_at,
                }),
            })
        };
        assert_eq!(check(7, 10), NeedSourceUnverifiable);
        assert_eq!(check(8, 9), NeedSourceUnverifiable);
        assert_eq!(check(7, 9), ReadAnchor);
        let anchor = |active| {
            decide(I::Anchor {
                location: 3,
                now: 9,
                row: Some(Anchor {
                    active,
                    location: 3,
                    effective_at: 9,
                }),
            })
        };
        assert_eq!(anchor(false), NeedSourceUnverifiable);
        assert_eq!(anchor(true), StoreService);
    }

    #[test]
    fn exact_reference_then_observation_validation_without_shortage() {
        let lineage = |stored| decide(I::Lineage { proposed: 2, stored });
        assert_eq!(lineage(None), InvalidEvidence);
        assert_eq!(lineage(Some(2)), HashObservations);
        let check = |text: &str, complete| {
            decide(I::Reference {
                digest: "abc".into(),
                supplied: text.into(),
                complete,
            })
        };
        assert_eq!(check("observations:abc", false), InvalidEvidence);
        assert_eq!(check("observations:ABC", true), InvalidEvidence);
        assert_eq!(
            check("observations:abc", true),
            ValidateObservations {
                require_shortage: false,
            }
        );
    }

    #[test]
    fn stored_window_root_and_obligation_keys_must_match() {
        let point = |stored| {
            decide(I::Snapshot {
                proposed: (120, 3),
                stored,
            })
        };
        assert_eq!(decide(I::Valid {}), ReadSnapshot { index: 0 });
        assert_eq!(point(None), InvalidEvidence);
        assert_eq!(point(Some((60, 3))), InvalidEvidence);
        assert_eq!(point(Some((120, 4))), InvalidEvidence);
        assert_eq!(point(Some((120, 3))), CompareObligations);
        let tail = |proposed| {
            decide(I::Set {
                field: Set::Obligations,
                proposed,
                stored: None,
            })
        };
        assert_eq!(tail(Some(1)), InvalidEvidence);
        assert_eq!(tail(None), CompareCoverage);
    }

    #[test]
    fn coverage_compares_values_and_waits_for_the_third_end() {
        let step = |index, proposed, stored| {
            decide(I::Coverage {
                index,
                proposed,
                stored,
            })
        };
        let entry = Some((2, 4));
        assert_eq!(step(2, entry, Some((2, 3))), InvalidEvidence);
        assert_eq!(step(2, entry, Some((1, 4))), InvalidEvidence);
        assert_eq!(step(2, entry, None), InvalidEvidence);
        assert_eq!(step(2, entry, entry), CompareCoverage);
        assert_eq!(step(0, None, None), ReadSnapshot { index: 1 });
        assert_eq!(step(1, None, None), ReadSnapshot { index: 2 });
        assert_eq!(step(2, None, None), StoreEvidence);
        assert_eq!(step(3, None, None), InvalidStep);
    }
}
