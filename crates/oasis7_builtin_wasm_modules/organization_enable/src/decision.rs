//! Enable only. Run after receipt replay, world binding and controller
//! preflight. Bind one request, latest alliance, admitted prefix and clock.
//! The host owns the pinned typed JSON decoder, raw hashes, identity,
//! governance, all work and reservations, and atomic installation.
//! Abort on any read or budget failure. Never use null to signal an error.
//!
//! Keys are request-local exact byte equality classes with inverse mappings.
//! Keep all native iteration orders, never sort by interned key. For a vector
//! limited to N, send at most its first N+1 rows. A string tested against a
//! short constant or a 128-byte limit can stop at the first UTF-8 boundary
//! past 128 bytes. Never truncate a string before interning or hashing.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Key = u64;
const POLICY: &str = "registered_atomic_exchange_v1";
const CONFLICT: &str = "organization_continuity_already_enabled_or_legacy_case_open";
const SHAPE: &str = "organization_charter_authority_or_residual_rule_invalid";
const INVALID_ASSET: &str = "organization_manifest_asset_source_invalid";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyPhase {
    Active,
    Notice,
    Protected,
    Limited,
    Resolved,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Legacy {
    organization: Key,
    phase: LegacyPhase,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Charter {
    schema: String,
    policy: String,
    successors: Vec<String>,
    maintainers: Vec<String>,
    // Counts after typed set and map decoding.
    appointers: u64,
    adjudicators: u64,
    shares: u64,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Roles {
    // Preserve vector order for the first two fields (limit 64). Use native
    // sorted sets and map entries for the others (limit 128). Do not
    // normalize submitted IDs. The same limits apply to Charter.
    successors: Vec<Key>,
    maintainers: Vec<Key>,
    appointers: Vec<Key>,
    adjudicators: Vec<Key>,
    shares: Vec<(Key, u16)>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Adjudicator,
    Successor,
    Maintainer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    primary_bytes: u64,
    player_bytes: u64,
    formatted_source_bytes: u64,
    generation: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Validate,
    Order,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    organization: Key,
    material: Key,
    amount: i64,
    held_in_trust: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    result_id: Key,
    // Null for any command other than DepositOrganizationEstate.
    #[serde(deserialize_with = "Option::deserialize")]
    deposit: Option<Terms>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Alliance {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        founder: Option<Key>,
    },
    Registration {
        exists: bool,
    },
    Legacy {
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Legacy>,
    },
    // Null only for failure to decode OrganizationContinuityCharterV1.
    Parsed {
        #[serde(deserialize_with = "Option::deserialize")]
        charter: Option<Charter>,
    },
    Binding {
        actual_hash: Key,
        expected_hash: Key,
        parsed: Roles,
        submitted: Roles,
    },
    // After reserving both shape sets and charging the entire shape scan.
    Shape {
        members: u64,
        distinct_members: u64,
        appointers: u64,
        adjudicators: u64,
        policy: String,
    },
    // Null ends the current stream, false is a failed membership or actor
    // lookup. Actor reads follow adjudicators, successors, maintainers.
    Appointer {
        #[serde(deserialize_with = "Option::deserialize")]
        member: Option<bool>,
    },
    Actor {
        role: Role,
        #[serde(deserialize_with = "Option::deserialize")]
        present: Option<bool>,
    },
    // Sorted unique raw member IDs (at most 129 needed) and sorted shares.
    Shares {
        members: Vec<Key>,
        shares: Vec<(Key, u16)>,
    },
    // Resolve each owner of the sorted distinct founder, members and
    // charter IDs. Null here is a missing owner, never the end of roster.
    Owner {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Owner>,
    },
    OwnersComplete {},
    Approved {},
    // Walk BOTH complete deposit scans. Null is end. Include disposed rows.
    Deposit {
        pass: Pass,
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row_organization: Option<Key>,
    },
    // Bind id to the embedded deposit ID and empty to the empty string.
    Receipt {
        id: Key,
        empty: Key,
        terms: Terms,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Receipt>,
    },
    Contributor {
        present: bool,
    },
    // Count after the second pass and its paid sorted map scan.
    Manifest {
        count: u64,
    },
    // Following the native manifest hash and funding, retain original
    // fields, including disposed and any effect. The host binds each effect
    // to the embedded ID and appends membership intervals in roster order.
    Asset {
        id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        effect: Option<Key>,
    },
    Finish {
        now: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    ReadRegistration,
    NextLegacy,
    DecodeCharter,
    HashRawCharter,
    PrepareShape,
    NextAppointer,
    ReadActor { role: Role },
    CheckShares,
    BuildRoster,
    NextOwner,
    CheckApproval,
    NextDeposit { pass: Pass },
    NextReceipt,
    ReadContributor,
    // Increment scratch row count and resume the validation pass.
    CountValidated,
    ReserveOrderedMap,
    // Order by embedded ID, then the original outer key, retaining ties.
    InsertByIdAndOuterKey,
    ScanOrderedMap,
    HashManifest,
    Import {
        asset_ref: Key,
        source_receipt: Key,
        version: u64,
        effect: Option<Key>,
    },
    // No activity sources, observation start, close hash or prior event.
    PrepareRegistration {
        policy_version: u32,
        enabled_at: u64,
        last_accounted: u64,
        evidence_complete_through: u64,
        close_cursor: u64,
        evidence_pause: &'static str,
        availability_pause: &'static str,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn unique(ids: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    ids.iter().all(|id| {
        !id.is_empty()
            && id.trim() == id.as_str()
            && id.len() <= 128
            && seen.insert(id.as_str())
    })
}

fn parse(c: Charter) -> Decision {
    if c.schema != "organization-continuity-v1"
        || c.policy != POLICY
        || c.successors.len() > 64
        || c.maintainers.len() > 64
        || c.appointers > 128
        || c.adjudicators > 128
        || c.shares > 128
    {
        deny("organization_charter_invalid")
    } else if !unique(&c.successors) || !unique(&c.maintainers) {
        deny("organization_charter_ids_invalid_or_duplicate")
    } else {
        Decision::HashRawCharter
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Pass::*};

    match input {
        I::Alliance { founder: None, .. } => deny("organization_missing"),
        I::Alliance {
            actor,
            founder: Some(founder),
        } if actor != founder => deny("organization_founder_confirmation_required"),
        I::Alliance { .. } => ReadRegistration,
        I::Registration { exists: true } => deny(CONFLICT),
        I::Registration { exists: false } => NextLegacy,
        I::Legacy { row: None, .. } => DecodeCharter,
        I::Legacy {
            organization,
            row: Some(row),
        } => {
            if row.organization == organization && !matches!(row.phase, LegacyPhase::Resolved) {
                deny(CONFLICT)
            } else {
                NextLegacy
            }
        }
        I::Parsed { charter: None } => deny("organization_charter_adapter_unavailable"),
        I::Parsed { charter: Some(c) } => parse(c),
        I::Binding {
            actual_hash,
            expected_hash,
            parsed,
            submitted,
        } => {
            if actual_hash != expected_hash || parsed != submitted {
                deny("organization_charter_binding_mismatch")
            } else {
                PrepareShape
            }
        }
        I::Shape {
            members,
            distinct_members,
            appointers,
            adjudicators,
            policy,
        } => {
            if members == 0
                || distinct_members != members
                || appointers == 0
                || adjudicators == 0
                || policy != POLICY
            {
                deny(SHAPE)
            } else {
                NextAppointer
            }
        }
        I::Appointer { member: Some(false) } => deny(SHAPE),
        I::Appointer { member: Some(true) } => NextAppointer,
        I::Appointer { member: None } => ReadActor {
            role: Role::Adjudicator,
        },
        I::Actor {
            present: Some(false),
            ..
        } => deny(SHAPE),
        I::Actor {
            role,
            present: Some(true),
        } => ReadActor { role },
        I::Actor {
            role,
            present: None,
        } => match role {
            Role::Adjudicator => ReadActor {
                role: Role::Successor,
            },
            Role::Successor => ReadActor {
                role: Role::Maintainer,
            },
            Role::Maintainer => CheckShares,
        },
        I::Shares { members, shares } => {
            if shares.len() > 128
                || !members.iter().eq(shares.iter().map(|(id, _)| id))
                || shares.iter().map(|(_, bps)| u32::from(*bps)).sum::<u32>() != 10_000
            {
                deny(SHAPE)
            } else {
                BuildRoster
            }
        }
        I::Owner { row: None } => deny("organization_controller_binding_unavailable"),
        I::Owner { row: Some(owner) } => {
            if owner.primary_bytes == 0
                || owner.player_bytes == 0
                || owner.formatted_source_bytes == 0
                || owner.generation == 0
            {
                deny("organization_controller_binding_incomplete")
            } else {
                NextOwner
            }
        }
        I::OwnersComplete {} => CheckApproval,
        I::Approved {} => NextDeposit { pass: Validate },
        I::Deposit {
            pass,
            organization,
            row_organization,
        } => match (pass, row_organization) {
            (Validate, None) => ReserveOrderedMap,
            (Order, None) => ScanOrderedMap,
            (_, Some(id)) if id != organization => NextDeposit { pass },
            (Validate, _) => NextReceipt,
            (Order, _) => InsertByIdAndOuterKey,
        },
        I::Receipt { row: None, .. } => deny("organization_manifest_source_receipt_missing"),
        I::Receipt {
            id,
            empty,
            terms,
            row: Some(receipt),
        } => {
            if receipt.result_id != id || receipt.deposit.as_ref() != Some(&terms) {
                NextReceipt
            } else if id == empty || terms.material == empty || terms.amount <= 0 {
                deny(INVALID_ASSET)
            } else {
                ReadContributor
            }
        }
        I::Contributor { present: false } => deny(INVALID_ASSET),
        I::Contributor { present: true } => CountValidated,
        I::Manifest { count } if count > 65_536 => deny("organization_manifest_over_limit"),
        I::Manifest { .. } => HashManifest,
        I::Asset { id, effect } => Import {
            asset_ref: id,
            source_receipt: id,
            version: 1,
            effect,
        },
        I::Finish { now } => PrepareRegistration {
            policy_version: 1,
            enabled_at: now,
            last_accounted: now,
            evidence_complete_through: now,
            close_cursor: now,
            evidence_pause: "activity_evidence_unavailable",
            availability_pause: "availability_unknown",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONFLICT, Charter, Decision::*, INVALID_ASSET, Input as I, Legacy, LegacyPhase as L,
        Owner, POLICY, Pass::*, Receipt, Role::*, Roles, SHAPE, Terms, decide, deny,
    };

    #[test]
    fn founder_before_registration_then_unresolved_legacy() {
        let alliance = |founder| decide(I::Alliance { actor: 3, founder });
        assert_eq!(alliance(None), deny("organization_missing"));
        assert_eq!(
            alliance(Some(4)),
            deny("organization_founder_confirmation_required")
        );
        assert_eq!(alliance(Some(3)), ReadRegistration);
        assert_eq!(decide(I::Registration { exists: true }), deny(CONFLICT));
        let legacy = |organization, phase| {
            decide(I::Legacy {
                organization: 5,
                row: Some(Legacy { organization, phase }),
            })
        };
        assert_eq!(legacy(6, L::Notice), NextLegacy);
        assert_eq!(legacy(5, L::Resolved), NextLegacy);
        assert_eq!(legacy(5, L::Active), deny(CONFLICT));
    }

    fn charter() -> Charter {
        Charter {
            schema: "organization-continuity-v1".into(),
            policy: POLICY.into(),
            successors: vec!["one".into()],
            maintainers: vec!["one".into()],
            appointers: 1,
            adjudicators: 1,
            shares: 2,
        }
    }

    #[test]
    fn typed_parse_failure_and_limits_precede_bad_ids() {
        assert_eq!(
            decide(I::Parsed { charter: None }),
            deny("organization_charter_adapter_unavailable")
        );
        let parsed = |c| decide(I::Parsed { charter: Some(c) });
        assert_eq!(parsed(charter()), HashRawCharter);
        let mut c = charter();
        c.successors = vec!["x".into(); 65];
        assert_eq!(parsed(c), deny("organization_charter_invalid"));
        let mut c = charter();
        c.shares = 129;
        c.maintainers = vec!["".into()];
        assert_eq!(parsed(c), deny("organization_charter_invalid"));
    }

    #[test]
    fn name_uniqueness_is_per_vector_and_limits_measure_bytes() {
        let names = |successors| {
            decide(I::Parsed {
                charter: Some(Charter {
                    successors,
                    ..charter()
                }),
            })
        };
        let bad = deny("organization_charter_ids_invalid_or_duplicate");
        assert_eq!(names(vec!["one".into(), "one".into()]), bad);
        assert_eq!(names(vec!["one ".into()]), bad);
        assert_eq!(names(vec!["é".repeat(65)]), bad);
        assert_eq!(names(vec!["é".repeat(64)]), HashRawCharter);
    }

    #[test]
    fn raw_hash_vector_order_and_exact_share_binding() {
        let roles = |successors, bps| Roles {
            successors,
            maintainers: vec![],
            appointers: vec![3],
            adjudicators: vec![4],
            shares: vec![(3, bps)],
        };
        let check = |expected_hash, submitted| {
            decide(I::Binding {
                actual_hash: 2,
                expected_hash,
                parsed: roles(vec![3, 4], 10_000),
                submitted,
            })
        };
        let bad = deny("organization_charter_binding_mismatch");
        assert_eq!(check(1, roles(vec![3, 4], 10_000)), bad);
        assert_eq!(check(2, roles(vec![4, 3], 10_000)), bad);
        assert_eq!(check(2, roles(vec![3, 4], 9_999)), bad);
        assert_eq!(check(2, roles(vec![3, 4], 10_000)), PrepareShape);
    }

    #[test]
    fn member_shape_and_actor_reads_precede_residual_checks() {
        let shape = |distinct_members| {
            decide(I::Shape {
                members: 2,
                distinct_members,
                appointers: 1,
                adjudicators: 1,
                policy: POLICY.into(),
            })
        };
        assert_eq!(shape(1), deny(SHAPE));
        assert_eq!(shape(2), NextAppointer);
        let appointer = |member| decide(I::Appointer { member });
        assert_eq!(appointer(Some(false)), deny(SHAPE));
        assert_eq!(appointer(None), ReadActor { role: Adjudicator });
        let actor = |role, present| decide(I::Actor { role, present });
        assert_eq!(actor(Adjudicator, Some(false)), deny(SHAPE));
        assert_eq!(actor(Adjudicator, None), ReadActor { role: Successor });
        assert_eq!(actor(Successor, None), ReadActor { role: Maintainer });
        assert_eq!(actor(Maintainer, None), CheckShares);
    }

    #[test]
    fn shares_require_the_exact_member_set_and_ten_thousand_bps() {
        // Interned keys are intentionally not in numeric order.
        let check = |shares| {
            decide(I::Shares {
                members: vec![8, 1],
                shares,
            })
        };
        assert_eq!(check(vec![(8, 10_000)]), deny(SHAPE));
        assert_eq!(check(vec![(8, 6000), (2, 4000)]), deny(SHAPE));
        assert_eq!(check(vec![(8, 6000), (1, 3999)]), deny(SHAPE));
        assert_eq!(check(vec![(8, 10_000), (1, 0)]), BuildRoster);
    }

    #[test]
    fn complete_owners_then_proposal_before_manifest() {
        let check = |generation| {
            decide(I::Owner {
                row: Some(Owner {
                    primary_bytes: 1,
                    player_bytes: 1,
                    formatted_source_bytes: 4,
                    generation,
                }),
            })
        };
        assert_eq!(
            decide(I::Owner { row: None }),
            deny("organization_controller_binding_unavailable")
        );
        assert_eq!(check(0), deny("organization_controller_binding_incomplete"));
        assert_eq!(check(1), NextOwner);
        assert_eq!(decide(I::OwnersComplete {}), CheckApproval);
        assert_eq!(decide(I::Approved {}), NextDeposit { pass: Validate });
    }

    #[test]
    fn receipt_is_required_even_for_an_invalid_deposit() {
        let terms = |amount| Terms {
            organization: 7,
            material: 2,
            amount,
            held_in_trust: true,
        };
        let receipt = |result_id, amount| {
            Some(Receipt {
                result_id,
                deposit: Some(terms(amount)),
            })
        };
        let check = |amount, row| {
            decide(I::Receipt {
                id: 3,
                empty: 0,
                terms: terms(amount),
                row,
            })
        };
        assert_eq!(check(0, receipt(4, 0)), NextReceipt);
        assert_eq!(check(0, receipt(3, 1)), NextReceipt);
        assert_eq!(
            check(0, None),
            deny("organization_manifest_source_receipt_missing")
        );
        assert_eq!(check(0, receipt(3, 0)), deny(INVALID_ASSET));
        assert_eq!(check(1, receipt(3, 1)), ReadContributor);
        assert_eq!(decide(I::Contributor { present: false }), deny(INVALID_ASSET));
    }

    #[test]
    fn both_manifest_passes_precede_the_limit() {
        let step = |pass, row_organization| {
            decide(I::Deposit {
                pass,
                organization: 7,
                row_organization,
            })
        };
        assert_eq!(step(Validate, Some(8)), NextDeposit { pass: Validate });
        assert_eq!(step(Validate, Some(7)), NextReceipt);
        assert_eq!(step(Validate, None), ReserveOrderedMap);
        assert_eq!(step(Order, Some(7)), InsertByIdAndOuterKey);
        assert_eq!(step(Order, None), ScanOrderedMap);
        assert_eq!(decide(I::Manifest { count: 65_536 }), HashManifest);
        assert_eq!(
            decide(I::Manifest { count: 65_537 }),
            deny("organization_manifest_over_limit")
        );
    }

    #[test]
    fn import_binds_receipt_and_initializes_all_clocks_at_enablement() {
        assert_eq!(
            decide(I::Asset {
                id: 9,
                effect: Some(3),
            }),
            Import {
                asset_ref: 9,
                source_receipt: 9,
                version: 1,
                effect: Some(3),
            }
        );
        assert_eq!(
            decide(I::Finish { now: 42 }),
            PrepareRegistration {
                policy_version: 1,
                enabled_at: 42,
                last_accounted: 42,
                evidence_complete_through: 42,
                close_cursor: 42,
                evidence_pause: "activity_evidence_unavailable",
                availability_pause: "availability_unknown",
            }
        );
    }
}
