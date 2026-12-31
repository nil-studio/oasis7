//! The host binds the spec, builder, snapshot and paid cursors. Use staged
//! profiles only for the chain probes. Keep the preview's earlier probes
//! and the admission path's scratch reservation and second spec check.
//! Pin Target to the first active matching claim or to the legacy singleton.
//! Use full ledger IDs including their variant. Scan only produce stacks.
//! Bind Chain.configured to ReadFrontier.chain. On a repeated spec check
//! reuse the profile probes. Read errors abort without advancing any cursor.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const PROFILE: &str = "starter-industrial-smelter-to-assembler-v1";
const SMELTER: &str = "factory.smelter.mk1";
const RECIPE: &str = "recipe.smelter.iron_ingot";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Legacy,
    Builder {
        factory_id: String,
        recipe_id: String,
    },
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
    Facility {
        factory_id: String,
        tags: Vec<String>,
    },
    Profiles {
        smelter: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        assembler: Option<bool>,
    },
    Frontier {
        offers: u64,
    },
    LegacyId {
        factory_id: String,
    },
    Chain {
        configured: bool,
    },
    Claim {
        builder: String,
        agent_id: String,
        reclaimed: bool,
    },
    ClaimsExhausted {},
    FirstProduction {
        present: bool,
    },
    Milestone {
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Milestone>,
    },
    Factory {
        target: Target,
        found: bool,
    },
    Receipt {
        target: Target,
        ledger: String,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Receipt>,
    },
    History {
        target: Target,
        #[serde(deserialize_with = "Option::deserialize")]
        last_recipe: Option<String>,
        completed_jobs: u64,
        has_snapshot: bool,
    },
    Snapshot {
        target: Target,
        ledger: String,
        recipe_id: String,
        output_ledger: String,
    },
    // A null target selects the receipt stream. A null stack ends the
    // current stream. Only snapshot exhaustion ends the entire search.
    Produce {
        #[serde(deserialize_with = "Option::deserialize")]
        snapshot_target: Option<Target>,
        #[serde(deserialize_with = "Option::deserialize")]
        stack: Option<Stack>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Allow,
    BlockBuilder,
    BlockLegacy,
    InvalidPrefix,
    ReadProfiles,
    ReadAssembler,
    ReadFrontier { chain: bool },
    CheckLegacyId,
    CheckChain,
    ReadClaim,
    ReadFirstProduction,
    ReadMilestone,
    ReadClaimFactory,
    ReadLegacyFactory,
    ReadReceipt,
    ReadHistory,
    ReadSnapshot,
    ReadProduce,
}

impl Target {
    fn ids(&self) -> (&str, &str) {
        match self {
            Self::Legacy => (SMELTER, RECIPE),
            Self::Builder {
                factory_id,
                recipe_id,
            } => (factory_id, recipe_id),
        }
    }

    fn blocked(&self) -> Decision {
        match self {
            Self::Legacy => Decision::BlockLegacy,
            Self::Builder { .. } => Decision::BlockBuilder,
        }
    }
}

fn canonical(id: &str) -> bool {
    matches!(
        id,
        "factory.miner.mk1" | "factory.power.radiation.mk1" | "factory.power.thermal.mk1"
    )
}

fn progression_tags(tags: &[String]) -> bool {
    let set: BTreeSet<_> = tags
        .iter()
        .map(|tag| tag.trim().to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect();
    if set.len() != 2 {
        return false;
    }
    let generator = set.contains("radiation") || set.contains("carbon_generator");
    (set.contains("miner") && set.contains("extraction")) || (set.contains("power") && generator)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Facility { factory_id, tags } => {
            if canonical(&factory_id) || progression_tags(&tags) {
                ReadProfiles
            } else {
                Allow
            }
        }
        Input::Profiles { smelter, assembler } => match (smelter, assembler) {
            (false, None) => ReadFrontier { chain: false },
            (true, None) => ReadAssembler,
            (true, Some(chain)) => ReadFrontier { chain },
            (false, Some(_)) => InvalidPrefix,
        },
        Input::Frontier { offers: 0 } => CheckLegacyId,
        Input::Frontier { .. } => ReadClaim,
        Input::LegacyId { factory_id } if canonical(&factory_id) => CheckChain,
        Input::LegacyId { .. } => Allow,
        Input::Chain { configured: false } => Allow,
        Input::Chain { configured: true } => ReadMilestone,
        Input::Claim {
            builder,
            agent_id,
            reclaimed,
        } if builder == agent_id && !reclaimed => ReadFirstProduction,
        Input::Claim { .. } => ReadClaim,
        Input::ClaimsExhausted {} => BlockBuilder,
        Input::FirstProduction { present: true } => Allow,
        Input::FirstProduction { present: false } => ReadClaimFactory,
        Input::Milestone { row } => {
            if row.is_some_and(|m| {
                m.profile_id == PROFILE
                    && m.profile_revision == 1
                    && m.factory_id == SMELTER
                    && m.recipe_id == RECIPE
            }) {
                Allow
            } else {
                ReadLegacyFactory
            }
        }
        Input::Factory { found: true, .. } => ReadReceipt,
        Input::Factory { target, .. } => target.blocked(),
        Input::Receipt { row: None, .. } => ReadHistory,
        Input::Receipt {
            target,
            ledger,
            row: Some(row),
        } => {
            let (factory, recipe) = target.ids();
            if row.factory_id == factory
                && row.recipe_id == recipe
                && row.output_ledger == ledger
                && row.accepted_batches > 0
            {
                ReadProduce
            } else {
                ReadReceipt
            }
        }
        Input::History {
            target,
            last_recipe,
            completed_jobs,
            has_snapshot,
        } => {
            if last_recipe.as_deref() == Some(target.ids().1)
                && completed_jobs > 0
                && has_snapshot
            {
                ReadSnapshot
            } else {
                target.blocked()
            }
        }
        Input::Snapshot {
            target,
            ledger,
            recipe_id,
            output_ledger,
        } => {
            if recipe_id == target.ids().1 && output_ledger == ledger {
                ReadProduce
            } else {
                target.blocked()
            }
        }
        Input::Produce { stack: Some(s), .. } => {
            if s.kind == "iron_ingot" && s.amount > 0 {
                Allow
            } else {
                ReadProduce
            }
        }
        Input::Produce {
            snapshot_target,
            stack: None,
        } => snapshot_target.map_or(ReadReceipt, |target| target.blocked()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Milestone, Receipt, Stack, Target, decide};

    fn builder() -> Target {
        Target::Builder {
            factory_id: "parcel".into(),
            recipe_id: "recipe".into(),
        }
    }

    #[test]
    fn canonical_ids_and_exact_tag_sets_enter_the_gate() {
        let facility = |id: &str, tags: &[&str]| {
            decide(Input::Facility {
                factory_id: id.into(),
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
            })
        };
        assert_eq!(facility("factory.miner.mk1", &[]), ReadProfiles);
        assert_eq!(facility(" factory.miner.mk1", &[]), Allow);
        for tags in [
            &[" Miner ", "extraction", "", "MINER"][..],
            &["Power", "radiation"],
            &["carbon_generator", "power"],
        ] {
            assert_eq!(facility("custom", tags), ReadProfiles);
        }
        assert_eq!(facility("custom", &["power", "radiation", "x"]), Allow);
    }

    #[test]
    fn chain_probes_short_circuit_and_only_legacy_rechecks_the_id() {
        let profiles = |smelter, assembler| decide(Input::Profiles { smelter, assembler });
        assert_eq!(profiles(false, None), ReadFrontier { chain: false });
        assert_eq!(profiles(false, Some(true)), InvalidPrefix);
        assert_eq!(profiles(true, None), ReadAssembler);
        assert_eq!(profiles(true, Some(true)), ReadFrontier { chain: true });
        assert_eq!(decide(Input::Frontier { offers: 1 }), ReadClaim);
        assert_eq!(decide(Input::Frontier { offers: 0 }), CheckLegacyId);
        let legacy = |id: &str| {
            decide(Input::LegacyId {
                factory_id: id.into(),
            })
        };
        assert_eq!(legacy("custom"), Allow);
        assert_eq!(legacy("factory.power.thermal.mk1"), CheckChain);
        assert_eq!(decide(Input::Chain { configured: false }), Allow);
        assert_eq!(decide(Input::Chain { configured: true }), ReadMilestone);
    }

    #[test]
    fn first_active_owner_claim_cannot_fall_back_to_world_evidence() {
        let claim = |id: &str, reclaimed| {
            decide(Input::Claim {
                builder: "me".into(),
                agent_id: id.into(),
                reclaimed,
            })
        };
        assert_eq!(claim("other", false), ReadClaim);
        assert_eq!(claim("me", true), ReadClaim);
        assert_eq!(claim("me", false), ReadFirstProduction);
        assert_eq!(decide(Input::ClaimsExhausted {}), BlockBuilder);
        let first = |present| decide(Input::FirstProduction { present });
        assert_eq!(first(true), Allow);
        assert_eq!(first(false), ReadClaimFactory);
        let missing = Input::Factory {
            target: builder(),
            found: false,
        };
        assert_eq!(decide(missing), BlockBuilder);
    }

    #[test]
    fn only_the_bound_legacy_milestone_skips_receipts() {
        let check = |revision| {
            let row = Milestone {
                profile_id: super::PROFILE.into(),
                profile_revision: revision,
                factory_id: super::SMELTER.into(),
                recipe_id: super::RECIPE.into(),
            };
            decide(Input::Milestone { row: Some(row) })
        };
        assert_eq!(check(1), Allow);
        assert_eq!(check(2), ReadLegacyFactory);
        assert_eq!(decide(Input::Milestone { row: None }), ReadLegacyFactory);
    }

    #[test]
    fn receipt_identity_ledger_and_batches_precede_stack_reads() {
        let check = |factory: &str, ledger: &str, accepted_batches| {
            let row = Receipt {
                factory_id: factory.into(),
                recipe_id: "recipe".into(),
                output_ledger: ledger.into(),
                accepted_batches,
            };
            decide(Input::Receipt {
                target: builder(),
                ledger: "site:a".into(),
                row: Some(row),
            })
        };
        assert_eq!(check("other", "site:a", 1), ReadReceipt);
        assert_eq!(check("parcel", "agent:a", 1), ReadReceipt);
        assert_eq!(check("parcel", "site:a", 0), ReadReceipt);
        assert_eq!(check("parcel", "site:a", 1), ReadProduce);
        let exhausted = Input::Receipt {
            target: builder(),
            ledger: "site:a".into(),
            row: None,
        };
        assert_eq!(decide(exhausted), ReadHistory);
    }

    #[test]
    fn snapshot_requires_matching_completion_but_no_batch_test() {
        let history = |completed_jobs| {
            decide(Input::History {
                target: builder(),
                last_recipe: Some("recipe".into()),
                completed_jobs,
                has_snapshot: true,
            })
        };
        assert_eq!(history(0), BlockBuilder);
        assert_eq!(history(1), ReadSnapshot);
        let snapshot = |recipe: &str| {
            decide(Input::Snapshot {
                target: builder(),
                ledger: "world".into(),
                recipe_id: recipe.into(),
                output_ledger: "world".into(),
            })
        };
        assert_eq!(snapshot(super::RECIPE), BlockBuilder);
        assert_eq!(snapshot("recipe"), ReadProduce);
    }

    #[test]
    fn stop_on_positive_exact_iron_or_resume_the_right_cursor() {
        let step = |snapshot_target, stack| {
            decide(Input::Produce {
                snapshot_target,
                stack,
            })
        };
        let row = |kind: &str, amount| {
            Some(Stack {
                kind: kind.into(),
                amount,
            })
        };
        assert_eq!(step(None, row("iron_ingot", 0)), ReadProduce);
        assert_eq!(step(None, row("Iron_ingot", 1)), ReadProduce);
        assert_eq!(step(None, row("iron_ingot", 1)), Allow);
        assert_eq!(step(None, None), ReadReceipt);
        assert_eq!(step(Some(builder()), None), BlockBuilder);
        assert_eq!(step(Some(Target::Legacy), None), BlockLegacy);
    }
}
