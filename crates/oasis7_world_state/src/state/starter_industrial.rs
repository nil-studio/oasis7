use super::super::events::{IndustryStage, MaterialMarketQuote};
use super::super::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
use super::*;

/// Lightweight observability state for industry progression and market
/// snapshots. The durable starter milestone lives alongside the progression
/// counters, while its receipt/history backing remains bounded independently.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct IndustryProgressState {
    #[serde(default)]
    pub stage: IndustryStage,
    #[serde(default)]
    pub stage_updated_at: WorldTime,
    #[serde(default)]
    pub completed_recipe_jobs: u64,
    #[serde(default)]
    pub completed_material_transits: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starter_industrial_milestone: Option<StarterIndustrialMilestoneV1>,
    #[serde(default)]
    pub latest_market_quotes: BTreeMap<String, MaterialMarketQuote>,
}

/// Canonical product profile for the first industrial capability transition.
/// The profile identity/revision is shared by runtime and Viewer readiness;
/// it is not a second progression tree or a persisted task type.
pub const STARTER_INDUSTRIAL_PROFILE_ID: &str = "starter-industrial-smelter-to-assembler-v1";
pub const STARTER_INDUSTRIAL_PROFILE_REVISION: u64 = 1;
pub const STARTER_SMELTER_FACTORY_ID: &str = "factory.smelter.mk1";
pub const STARTER_SMELTER_RECIPE_ID: &str = "recipe.smelter.iron_ingot";
pub const STARTER_ASSEMBLER_FACTORY_ID: &str = "factory.assembler.mk1";
pub const STARTER_INDUSTRIAL_COMPLETION_BOUNDARY: &str =
    "starter Smelter first settled iron_ingot production";

/// Fixed shape for the digest, feasibility fields and the formatted rule
/// note. All interpolated unbounded world data contributes through the
/// streaming digest rather than becoming live diagnostic storage.
pub const STARTER_FEASIBILITY_SCRATCH_V1: usize = 2048;

pub use oasis7_agent_api::world_industry::StarterIndustrialSettlementSummaryV1;

/// Durable identity of the first starter-chain production settlement. The
/// profile and output-ledger bindings prevent a later recipe or a replacement
/// profile from inheriting this milestone accidentally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterIndustrialMilestoneV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settlement_summary: Option<StarterIndustrialSettlementSummaryV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_recipe_origin: Option<crate::CommittedRecipeOrigin>,
    pub profile_id: String,
    pub profile_revision: u64,
    pub factory_id: String,
    pub recipe_id: String,
    pub output_ledger: MaterialLedgerId,
    pub settlement_job_id: ActionId,
    pub settled_at: WorldTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarterIndustrialFeasibilityStatus {
    CandidateAvailable,
    NoSafeStarterChain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterIndustrialFeasibilityResult {
    pub profile_id: String,
    pub profile_revision: u64,
    /// Digest of the authority facts read for this evaluation. It is
    /// recomputed on every call so callers cannot carry a stale result across
    /// a world change.
    pub authority_snapshot: String,
    pub status: StarterIndustrialFeasibilityStatus,
    pub evidence_class: String,
    pub completion_boundary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    pub next_action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_recheck: Option<WorldTime>,
    pub progression_effect: String,
}

impl StarterIndustrialFeasibilityResult {
    pub fn candidate_available(&self) -> bool {
        self.status == StarterIndustrialFeasibilityStatus::CandidateAvailable
    }

    /// Translate the canonical result into the action-facing reason used by
    /// both runtime admission and the player gameplay snapshot.
    pub fn disabled_reason(&self) -> Option<String> {
        self.blocker.as_ref().map(|blocker| {
            format!(
                "{blocker} [profile={} revision={} authority_snapshot={} completion_boundary={} evidence={} progression_effect={} next_action={} next_recheck={}]",
                self.profile_id,
                self.profile_revision,
                self.authority_snapshot,
                self.completion_boundary,
                self.evidence_class,
                self.progression_effect,
                self.next_action,
                self.next_recheck
                    .map_or_else(|| "on_authority_change".to_string(), |tick| tick.to_string()),
            )
        })
    }
}

impl WorldState {
    /// Evaluate the canonical starter industrial profile from one fresh set
    /// of world-owned authority facts. This is intentionally a pure read: the
    /// result does not reserve resources, enqueue work, or mutate the durable
    /// milestone. Runtime admission and Viewer readiness both call this
    /// method so bounded receipt history cannot become a second progression
    /// authority.
    pub fn starter_industrial_feasibility(&self) -> StarterIndustrialFeasibilityResult {
        match self.starter_industrial_feasibility_at(self.time, &mut |_, _| {
            Ok::<_, std::convert::Infallible>(())
        }) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    /// Paid action admission uses the same original evidence and error text
    /// at the Tick's preview time. The caller funds the diagnostic scratch.
    pub fn starter_industrial_build_blocker_with_work<E>(
        &self,
        now: WorldTime,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<String>, E> {
        let result = self.starter_industrial_feasibility_at(now, work)?;
        work(1, STARTER_FEASIBILITY_SCRATCH_V1 as u64)?;
        Ok(result.disabled_reason())
    }

    fn starter_industrial_feasibility_at<E>(
        &self,
        now: WorldTime,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<StarterIndustrialFeasibilityResult, E> {
        fn charge_lookup<E>(
            count: usize,
            key_width: usize,
            work: &mut impl FnMut(u64, u64) -> Result<(), E>,
        ) -> Result<(), E> {
            let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
            let visits = height * 12;
            work(
                visits,
                visits.saturating_mul((key_width as u64).saturating_add(1)),
            )
        }

        fn ledger_width(ledger: &MaterialLedgerId) -> usize {
            match ledger {
                MaterialLedgerId::World => 0,
                MaterialLedgerId::Agent(id)
                | MaterialLedgerId::Site(id)
                | MaterialLedgerId::Factory(id) => id.len(),
            }
        }

        charge_lookup(self.factories.len(), STARTER_SMELTER_FACTORY_ID.len(), work)?;
        let smelter_factory = self.factories.get(STARTER_SMELTER_FACTORY_ID);
        let smelter_output_ledger = smelter_factory.map(|factory| &factory.output_ledger);
        let smelter_site = match smelter_factory {
            Some(factory) => {
                charge_lookup(
                    self.factory_site_authorities.len(),
                    factory.site_id.len(),
                    work,
                )?;
                self.factory_site_authorities.get(factory.site_id.as_str())
            }
            None => None,
        };
        let smelter_stock = match smelter_output_ledger {
            Some(ledger) => {
                charge_lookup(self.material_ledgers.len(), ledger_width(ledger), work)?;
                self.material_ledgers.get(ledger)
            }
            None => None,
        };
        let profiles = &self.factory_profiles;
        let power = &self.factory_construction_power_profiles;
        for id in [STARTER_SMELTER_FACTORY_ID, STARTER_ASSEMBLER_FACTORY_ID] {
            charge_lookup(profiles.len(), id.len(), work)?;
            charge_lookup(power.len(), id.len(), work)?;
        }
        charge_lookup(
            self.recipe_profiles.len(),
            STARTER_SMELTER_RECIPE_ID.len(),
            work,
        )?;
        let smelter_profile = profiles.get(STARTER_SMELTER_FACTORY_ID);
        let assembler_profile = profiles.get(STARTER_ASSEMBLER_FACTORY_ID);
        let smelter_power = power.get(STARTER_SMELTER_FACTORY_ID);
        let assembler_power = power.get(STARTER_ASSEMBLER_FACTORY_ID);
        let authority_snapshot = match hash_json_with_work_v1(
            &(
                &now,
                smelter_factory,
                smelter_profile,
                assembler_profile,
                self.recipe_profiles.get(STARTER_SMELTER_RECIPE_ID),
                smelter_site,
                smelter_power,
                assembler_power,
                smelter_stock,
                &self.industry_progress.starter_industrial_milestone,
            ),
            work,
        ) {
            Ok(hash) => hash,
            Err(JsonHashWorkErrorV1::Codec(_)) => format!("unavailable-at-{now}"),
            Err(JsonHashWorkErrorV1::Work(error)) => return Err(error),
        };
        work(1, STARTER_FEASIBILITY_SCRATCH_V1 as u64)?;

        let base = |status: StarterIndustrialFeasibilityStatus,
                    evidence_class: &str,
                    blocker: Option<String>,
                    next_action: &str,
                    progression_effect: &str|
         -> StarterIndustrialFeasibilityResult {
            StarterIndustrialFeasibilityResult {
                profile_id: STARTER_INDUSTRIAL_PROFILE_ID.to_string(),
                profile_revision: STARTER_INDUSTRIAL_PROFILE_REVISION,
                authority_snapshot: authority_snapshot.clone(),
                status,
                evidence_class: evidence_class.to_string(),
                completion_boundary: STARTER_INDUSTRIAL_COMPLETION_BOUNDARY.to_string(),
                blocker,
                next_action: next_action.to_string(),
                next_recheck: Some(now.saturating_add(1)),
                progression_effect: progression_effect.to_string(),
            }
        };

        // Every optional tag comparison uses one short fixed ASCII literal.
        // Fund that pass independently from serializing the same source.
        for profile in [smelter_profile, assembler_profile].into_iter().flatten() {
            work(
                profile.tags.len() as u64,
                (profile.tags.len() as u64).saturating_mul(9),
            )?;
        }
        if let (Some(site), Some(factory)) = (smelter_site, smelter_factory) {
            work(
                1,
                (site.site_id.len() as u64)
                    .saturating_add(factory.site_id.len() as u64)
                    .saturating_add(site.location_id.len() as u64),
            )?;
        }
        let milestone_matches = self
            .industry_progress
            .starter_industrial_milestone
            .as_ref()
            .is_some_and(|milestone| {
                milestone.profile_id == STARTER_INDUSTRIAL_PROFILE_ID
                    && milestone.profile_revision == STARTER_INDUSTRIAL_PROFILE_REVISION
                    && milestone.factory_id == STARTER_SMELTER_FACTORY_ID
                    && milestone.recipe_id == STARTER_SMELTER_RECIPE_ID
            });
        if milestone_matches {
            let assembler_profile_ready = assembler_profile.is_some_and(|profile| {
                profile.factory_id == STARTER_ASSEMBLER_FACTORY_ID
                    && profile.tags.iter().any(|tag| tag == "assembler")
            });
            let assembler_power_profile_ready = assembler_power.is_some_and(|profile| {
                profile.factory_id == STARTER_ASSEMBLER_FACTORY_ID
                    && profile.active
                    && profile.authority_revision > 0
            });
            if !assembler_profile_ready || !assembler_power_profile_ready {
                return Ok(base(
                    StarterIndustrialFeasibilityStatus::NoSafeStarterChain,
                    "unknown/not_tracked",
                    Some(format!(
                        "starter assembler authority is incomplete after milestone settlement: assembler_profile={assembler_profile_ready} assembler_power_profile={assembler_power_profile_ready}"
                    )),
                    "refresh_starter_assembler_authority",
                    "none",
                ));
            }
            return Ok(base(
                StarterIndustrialFeasibilityStatus::CandidateAvailable,
                "durable-milestone-backed",
                None,
                "build_factory_assembler_mk1",
                "open_assembler_candidate_only",
            ));
        }

        let Some(smelter_factory) = smelter_factory else {
            return Ok(base(
                StarterIndustrialFeasibilityStatus::NoSafeStarterChain,
                "unknown/not_tracked",
                Some(format!(
                    "starter industrial profile requires {STARTER_SMELTER_FACTORY_ID} before building {STARTER_ASSEMBLER_FACTORY_ID}"
                )),
                "build_factory_smelter_mk1",
                "none",
            ));
        };

        let smelter_profile_ready = smelter_profile.is_some_and(|profile| {
            profile.factory_id == STARTER_SMELTER_FACTORY_ID
                && profile.tags.iter().any(|tag| tag == "smelter")
        });
        let assembler_profile_ready = assembler_profile.is_some_and(|profile| {
            profile.factory_id == STARTER_ASSEMBLER_FACTORY_ID
                && profile.tags.iter().any(|tag| tag == "assembler")
        });
        let site_authority_ready = smelter_site.is_some_and(|authority| {
            authority.site_id == smelter_factory.site_id
                && authority.active
                && authority.chunk_ready
                && authority.authority_revision > 0
                && !authority.location_id.trim().is_empty()
        });
        let smelter_power_profile_ready = smelter_power.is_some_and(|profile| {
            profile.factory_id == STARTER_SMELTER_FACTORY_ID
                && profile.active
                && profile.authority_revision > 0
        });
        let assembler_power_profile_ready = assembler_power.is_some_and(|profile| {
            profile.factory_id == STARTER_ASSEMBLER_FACTORY_ID
                && profile.active
                && profile.authority_revision > 0
        });
        if !smelter_profile_ready
            || !assembler_profile_ready
            || !site_authority_ready
            || !smelter_power_profile_ready
            || !assembler_power_profile_ready
        {
            return Ok(base(
                StarterIndustrialFeasibilityStatus::NoSafeStarterChain,
                "unknown/not_tracked",
                Some(format!(
                    "starter industrial profile authority is incomplete: smelter_profile={smelter_profile_ready} assembler_profile={assembler_profile_ready} site_authority={site_authority_ready} smelter_power_profile={smelter_power_profile_ready} assembler_power_profile={assembler_power_profile_ready}"
                )),
                "refresh_starter_industrial_authority",
                "none",
            ));
        }

        fn positive_iron<E>(
            produce: &[MaterialStack],
            work: &mut impl FnMut(u64, u64) -> Result<(), E>,
        ) -> Result<bool, E> {
            for stack in produce {
                work(1, 10)?;
                if stack.kind == "iron_ingot" && stack.amount > 0 {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        let mut receipt_matches = false;
        for receipt in self.recipe_completion_receipts.values() {
            work(
                1,
                57u64.saturating_add(ledger_width(&receipt.output_ledger) as u64),
            )?;
            if receipt.factory_id == STARTER_SMELTER_FACTORY_ID
                && receipt.recipe_id == STARTER_SMELTER_RECIPE_ID
                && smelter_output_ledger == Some(&receipt.output_ledger)
                && receipt.accepted_batches > 0
                && positive_iron(&receipt.produce, work)?
            {
                receipt_matches = true;
                break;
            }
        }
        let production = &smelter_factory.production;
        let legacy_snapshot_matches = if production.last_completed_recipe_id.as_deref()
            == Some(STARTER_SMELTER_RECIPE_ID)
            && production.completed_jobs > 0
            && let Some(snapshot) = &production.last_completed_canonical_snapshot
        {
            work(
                1,
                32u64.saturating_add(ledger_width(&snapshot.output_ledger) as u64),
            )?;
            snapshot.recipe_id == STARTER_SMELTER_RECIPE_ID
                && smelter_output_ledger == Some(&snapshot.output_ledger)
                && positive_iron(&snapshot.produce, work)?
        } else {
            false
        };
        if !receipt_matches && !legacy_snapshot_matches {
            return Ok(base(
                StarterIndustrialFeasibilityStatus::NoSafeStarterChain,
                "unknown/not_tracked",
                Some(format!(
                    "starter assembler requires a completed starter Smelter production receipt: complete {STARTER_SMELTER_RECIPE_ID} on {STARTER_SMELTER_FACTORY_ID} before building {STARTER_ASSEMBLER_FACTORY_ID}"
                )),
                "schedule_recipe_smelter_iron_ingot_and_wait_for_settlement",
                "none",
            ));
        }

        Ok(base(
            StarterIndustrialFeasibilityStatus::CandidateAvailable,
            "current-evidence-backed",
            None,
            "build_factory_assembler_mk1",
            "open_assembler_candidate_only",
        ))
    }
}
