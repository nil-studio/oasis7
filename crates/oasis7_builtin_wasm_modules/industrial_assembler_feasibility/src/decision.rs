//! The host funds the original factory, site, stock, profile and power lookups,
//! recipe lookup, streaming authority digest, scratch and tag/site comparisons
//! before Authority. Array order is smelter, assembler. Keep original ledger
//! variants, receipt order and clock. Pay each receipt, eligible snapshot and
//! produce stack before dispatch (stack work is always (1, 10)). Read failures
//! abort. The host attaches the original profile, digest and completion boundary
//! and funds the action-facing diagnostic even when there is no blocker.
use serde::{Deserialize, Serialize};

const SMELTER: &str = "factory.smelter.mk1";
const ASSEMBLER: &str = "factory.assembler.mk1";
const RECIPE: &str = "recipe.smelter.iron_ingot";
const PROFILE: &str = "starter-industrial-smelter-to-assembler-v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    factory_id: String,
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Power {
    factory_id: String,
    active: bool,
    authority_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    site_id: String,
    location_id: String,
    active: bool,
    chunk_ready: bool,
    authority_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Milestone {
    profile_id: String,
    profile_revision: u64,
    factory_id: String,
    recipe_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    factory_id: String,
    recipe_id: String,
    output_ledger: String,
    accepted_batches: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    kind: String,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Authority {
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        milestone: Option<Milestone>,
        // Null only when the canonical smelter factory is absent.
        #[serde(deserialize_with = "Option::deserialize")]
        factory_site: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        site: Option<Site>,
        profiles: [Option<Profile>; 2],
        power: [Option<Power>; 2],
    },
    Receipt {
        ledger: String,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Receipt>,
    },
    History {
        now: u64,
        receipt: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        last_recipe: Option<String>,
        completed_jobs: u64,
        has_snapshot: bool,
    },
    Snapshot {
        now: u64,
        receipt: bool,
        ledger: String,
        recipe_id: String,
        output_ledger: String,
    },
    Produce {
        now: u64,
        // Null for a receipt. For a snapshot carry the prior receipt result.
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<bool>,
        #[serde(deserialize_with = "Option::deserialize")]
        stack: Option<Stack>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadReceipt,
    ReadHistory {
        receipt: bool,
    },
    ReadSnapshot {
        receipt: bool,
    },
    ReadProduce {
        prior: Option<bool>,
    },
    Finish {
        status: &'static str,
        evidence_class: &'static str,
        blocker: Option<String>,
        next_action: &'static str,
        next_recheck: u64,
        progression_effect: &'static str,
    },
}

fn finish(now: u64, evidence: &'static str, failure: Option<(String, &'static str)>) -> Decision {
    let (status, blocker, next_action, progression_effect) = match failure {
        Some((reason, action)) => ("no_safe_starter_chain", Some(reason), action, "none"),
        None => (
            "candidate_available",
            None,
            "build_factory_assembler_mk1",
            "open_assembler_candidate_only",
        ),
    };
    Decision::Finish {
        status,
        evidence_class: evidence,
        blocker,
        next_action,
        next_recheck: now.saturating_add(1),
        progression_effect,
    }
}

fn blocked(now: u64, reason: String, action: &'static str) -> Decision {
    finish(now, "unknown/not_tracked", Some((reason, action)))
}

fn evidence(now: u64, found: bool) -> Decision {
    if found {
        finish(now, "current-evidence-backed", None)
    } else {
        blocked(
            now,
            format!(
                "starter assembler requires a completed starter Smelter production receipt: \
                 complete {RECIPE} on {SMELTER} before building {ASSEMBLER}"
            ),
            "schedule_recipe_smelter_iron_ingot_and_wait_for_settlement",
        )
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Authority {
            now,
            milestone,
            factory_site,
            site,
            profiles,
            power,
        } => {
            let profile = |i: usize, id: &str, tag: &str| {
                profiles[i]
                    .as_ref()
                    .is_some_and(|p| p.factory_id == id && p.tags.iter().any(|t| t == tag))
            };
            let powered = |i: usize, id: &str| {
                power[i]
                    .as_ref()
                    .is_some_and(|p| p.factory_id == id && p.active && p.authority_revision > 0)
            };
            if milestone.is_some_and(|m| {
                m.profile_id == PROFILE
                    && m.profile_revision == 1
                    && m.factory_id == SMELTER
                    && m.recipe_id == RECIPE
            }) {
                let a = profile(1, ASSEMBLER, "assembler");
                let ap = powered(1, ASSEMBLER);
                if !a || !ap {
                    return blocked(
                        now,
                        format!(
                            "starter assembler authority is incomplete after milestone settlement: \
                             assembler_profile={a} assembler_power_profile={ap}"
                        ),
                        "refresh_starter_assembler_authority",
                    );
                }
                return finish(now, "durable-milestone-backed", None);
            }
            let Some(factory_site) = factory_site else {
                return blocked(
                    now,
                    format!(
                        "starter industrial profile requires {SMELTER} before building {ASSEMBLER}"
                    ),
                    "build_factory_smelter_mk1",
                );
            };
            let s = profile(0, SMELTER, "smelter");
            let a = profile(1, ASSEMBLER, "assembler");
            let valid_site = site.is_some_and(|v| {
                v.site_id == factory_site
                    && v.active
                    && v.chunk_ready
                    && v.authority_revision > 0
                    && !v.location_id.trim().is_empty()
            });
            let sp = powered(0, SMELTER);
            let ap = powered(1, ASSEMBLER);
            if !s || !a || !valid_site || !sp || !ap {
                return blocked(
                    now,
                    format!(
                        "starter industrial profile authority is incomplete: smelter_profile={s} \
                         assembler_profile={a} site_authority={valid_site} \
                         smelter_power_profile={sp} assembler_power_profile={ap}"
                    ),
                    "refresh_starter_industrial_authority",
                );
            }
            ReadReceipt
        }
        Input::Receipt { row: None, .. } => ReadHistory { receipt: false },
        Input::Receipt {
            ledger,
            row: Some(row),
        } => {
            if row.factory_id == SMELTER
                && row.recipe_id == RECIPE
                && row.output_ledger == ledger
                && row.accepted_batches > 0
            {
                ReadProduce { prior: None }
            } else {
                ReadReceipt
            }
        }
        Input::History {
            now,
            receipt,
            last_recipe,
            completed_jobs,
            has_snapshot,
        } => {
            if last_recipe.as_deref() == Some(RECIPE) && completed_jobs > 0 && has_snapshot {
                ReadSnapshot { receipt }
            } else {
                evidence(now, receipt)
            }
        }
        Input::Snapshot {
            now,
            receipt,
            ledger,
            recipe_id,
            output_ledger,
        } => {
            if recipe_id == RECIPE && output_ledger == ledger {
                ReadProduce {
                    prior: Some(receipt),
                }
            } else {
                evidence(now, receipt)
            }
        }
        Input::Produce { now, prior, stack } => match stack {
            Some(s) if s.kind == "iron_ingot" && s.amount > 0 => match prior {
                None => ReadHistory { receipt: true },
                Some(_) => evidence(now, true),
            },
            Some(_) => ReadProduce { prior },
            None => prior.map_or(ReadReceipt, |receipt| evidence(now, receipt)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, decide, evidence};
    use serde_json::{Value, json};

    fn run(value: Value) -> Decision {
        decide(serde_json::from_value(value).unwrap())
    }

    fn authority() -> Value {
        json!({
            "kind": "authority",
            "now": 9,
            "milestone": null,
            "factory_site": "s",
            "site": {
                "site_id": "s",
                "location_id": "l",
                "active": true,
                "chunk_ready": true,
                "authority_revision": 1
            },
            "profiles": [
                {"factory_id": super::SMELTER, "tags": ["smelter"]},
                {"factory_id": super::ASSEMBLER, "tags": ["assembler"]}
            ],
            "power": [
                {"factory_id": super::SMELTER, "active": true, "authority_revision": 1},
                {"factory_id": super::ASSEMBLER, "active": true, "authority_revision": 1}
            ]
        })
    }

    #[test]
    fn durable_milestone_still_requires_assembler_authority() {
        let mut a = authority();
        a["milestone"] = json!({
            "profile_id": super::PROFILE,
            "profile_revision": 1,
            "factory_id": super::SMELTER,
            "recipe_id": super::RECIPE
        });
        a["factory_site"] = Value::Null;
        a["site"] = Value::Null;
        a["profiles"][0] = Value::Null;
        a["power"][0] = Value::Null;
        assert_eq!(
            run(a.clone()),
            super::finish(9, "durable-milestone-backed", None)
        );
        a["power"][1]["authority_revision"] = json!(0);
        assert!(matches!(
            run(a.clone()),
            Finish {
                next_action: "refresh_starter_assembler_authority",
                ..
            }
        ));
        a["milestone"]["profile_revision"] = json!(2);
        assert!(matches!(
            run(a),
            Finish {
                next_action: "build_factory_smelter_mk1",
                ..
            }
        ));
    }

    #[test]
    fn current_authority_requires_exact_tags_and_nonblank_location() {
        let mut a = authority();
        assert_eq!(run(a.clone()), ReadReceipt);
        a["profiles"][0]["tags"] = json!(["Smelter"]);
        assert!(matches!(
            run(a),
            Finish {
                blocker: Some(_),
                ..
            }
        ));
        let mut a = authority();
        a["site"]["location_id"] = json!(" ");
        assert!(matches!(
            run(a),
            Finish {
                blocker: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn receipt_matching_precedes_produce_reads() {
        let mut r = json!({
            "kind": "receipt",
            "ledger": "site:a",
            "row": {
                "factory_id": super::SMELTER,
                "recipe_id": super::RECIPE,
                "output_ledger": "agent:a",
                "accepted_batches": 1
            }
        });
        assert_eq!(run(r.clone()), ReadReceipt);
        r["row"]["output_ledger"] = json!("site:a");
        r["row"]["accepted_batches"] = json!(0);
        assert_eq!(run(r.clone()), ReadReceipt);
        r["row"]["accepted_batches"] = json!(1);
        assert_eq!(run(r.clone()), ReadProduce { prior: None });
        r["row"] = Value::Null;
        assert_eq!(run(r), ReadHistory { receipt: false });
    }

    #[test]
    fn receipt_hit_still_requires_eligible_snapshot_lookup() {
        let history = |completed_jobs| {
            decide(Input::History {
                now: 19,
                receipt: true,
                last_recipe: Some(super::RECIPE.into()),
                completed_jobs,
                has_snapshot: true,
            })
        };
        assert_eq!(history(1), ReadSnapshot { receipt: true });
        assert_eq!(history(0), evidence(19, true));
    }

    #[test]
    fn snapshot_mismatch_preserves_prior_receipt() {
        let snapshot = |receipt, ledger: &str| {
            decide(Input::Snapshot {
                now: 9,
                receipt,
                ledger: ledger.into(),
                recipe_id: super::RECIPE.into(),
                output_ledger: "site:a".into(),
            })
        };
        assert_eq!(snapshot(true, "agent:a"), evidence(9, true));
        assert_eq!(snapshot(false, "agent:a"), evidence(9, false));
        assert_eq!(
            snapshot(false, "site:a"),
            ReadProduce { prior: Some(false) }
        );
    }

    #[test]
    fn stack_exhaustion_and_positive_iron_use_the_correct_cursor() {
        let step = |prior: Option<bool>, stack: Value| {
            run(json!({"kind": "produce", "now": 9, "prior": prior, "stack": stack}))
        };
        let iron = json!({"kind": "iron_ingot", "amount": 1});
        assert_eq!(step(None, Value::Null), ReadReceipt);
        assert_eq!(step(None, iron.clone()), ReadHistory { receipt: true });
        assert_eq!(step(Some(false), iron), evidence(9, true));
        assert_eq!(step(Some(true), Value::Null), evidence(9, true));
        assert_eq!(step(Some(false), Value::Null), evidence(9, false));
        let zero = json!({"kind": "iron_ingot", "amount": 0});
        assert_eq!(step(None, zero), ReadProduce { prior: None });
    }
}
