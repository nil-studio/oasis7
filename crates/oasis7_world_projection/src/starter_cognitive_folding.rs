//! Shared starter progressive cognitive folding, `attention_elevation` evaluation,
//! and 7-bucket M4 -> 4-state pipeline summary projection (`Viewer §8.5` item 2).
// dark: #9838

use oasis7_agent_api::dilemma_projection::{
    DilemmaInboxView, FoldedResourceReadoutV1, FourStatePipelineSummaryV1,
    M4LifecycleBucketEntryV1, M4LifecycleBucketKindV1, SecondaryMetricKindV1,
    SecondaryMetricReadoutV1, StarterCognitiveFoldingViewV1,
};
use oasis7_agent_api::standing_policy::{
    StandingPolicyLifecycleEventV1, StandingPolicyStatusV1, StandingPolicyV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_world_state::{
    FactoryProductionFailureDispositionV1, FactoryProductionStatus, MaterialLedgerId, WorldState,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

// dark: #9838
#[derive(Debug, Clone)]
pub struct StarterCognitiveFoldingInputV1<'a> {
    pub state: &'a WorldState,
    /// Optional authoritative live owner resolution from `World::current_agent_owner`.
    pub authoritative_live_owner_id: Option<Option<&'a str>>,
    pub caller_owner_id: Option<&'a str>,
    pub controlled_agent_id: Option<&'a str>,
    pub is_starter_session: bool,
    pub selected_candidate_consumes: &'a [SecondaryMetricKindV1],
    pub delegation_authorizations: &'a [AgentDelegationAuthorizationV1],
    pub standing_policies: &'a [StandingPolicyV1],
}

/// Unified shared read-model bundle injected identically into Viewer and pure-API
/// `player_gameplay` / `player_summary` responses.
// dark: #9838
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PlayerFlywheelReadProjectionV1 {
    #[serde(default)]
    pub standing_policies: Vec<StandingPolicyV1>,
    #[serde(default)]
    pub standing_policy_events: Vec<StandingPolicyLifecycleEventV1>,
    pub dilemma_inbox: DilemmaInboxView,
    pub starter_cognitive_folding: StarterCognitiveFoldingViewV1,
}

impl PlayerFlywheelReadProjectionV1 {
    /// Attaches `standing_policies`, `standing_policy_events`, `dilemma_inbox`, and
    /// `starter_cognitive_folding` onto a serialized `player_gameplay` JSON object.
    // dark: #9838
    pub fn inject_into_player_gameplay_json(&self, player_gameplay: &mut Value) {
        let Some(obj) = player_gameplay.as_object_mut() else {
            return;
        };
        obj.insert(
            "standing_policies".to_string(),
            json!(self.standing_policies),
        );
        obj.insert(
            "standing_policy_events".to_string(),
            json!(self.standing_policy_events),
        );
        obj.insert("dilemma_inbox".to_string(), json!(self.dilemma_inbox));
        obj.insert(
            "starter_cognitive_folding".to_string(),
            json!(self.starter_cognitive_folding),
        );
    }
}

fn resolve_live_owner_id(
    state: &WorldState,
    agent_id: &str,
    authoritative_live_owner_id: Option<Option<&str>>,
) -> Option<String> {
    match authoritative_live_owner_id {
        Some(Some(owner)) if !owner.is_empty() => Some(owner.to_string()),
        Some(_) => None,
        None => state
            .resolved_agent_owner(agent_id)
            .map(|resolved| resolved.player_id),
    }
}

fn humanize_material_label(kind: &str) -> String {
    kind.split(['_', '.', '-'])
        .filter(|seg| !seg.is_empty())
        .map(|seg| {
            let mut chars = seg.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_byproduct_material(state: &WorldState, kind: &str) -> bool {
    let lower = kind.to_ascii_lowercase();
    if lower.contains("slag")
        || lower.contains("byproduct")
        || lower.contains("tailing")
        || lower.contains("scrap")
        || lower.contains("ash")
    {
        return true;
    }
    state.recipe_profiles.values().any(|profile| {
        profile
            .bottleneck_tags
            .iter()
            .any(|tag| tag == &format!("byproduct:{kind}"))
    })
}

fn collect_foreground_materials(
    state: &WorldState,
    agent_id: &str,
) -> Vec<FoldedResourceReadoutV1> {
    let mut ledgers = vec![MaterialLedgerId::agent(agent_id)];
    for factory in state.factories.values() {
        if factory.builder_agent_id == agent_id {
            if !ledgers.contains(&factory.input_ledger) {
                ledgers.push(factory.input_ledger.clone());
            }
            if !ledgers.contains(&factory.output_ledger) {
                ledgers.push(factory.output_ledger.clone());
            }
        }
    }
    for site_auth in state.factory_site_authorities.values() {
        if site_auth.owner_agent_id == agent_id {
            let site_ledger = MaterialLedgerId::Site(site_auth.site_id.clone());
            if !ledgers.contains(&site_ledger) {
                ledgers.push(site_ledger);
            }
        }
    }

    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    for ledger in &ledgers {
        if let Some(balances) = state.material_ledgers.get(ledger) {
            for (kind, amount) in balances {
                if *amount > 0 {
                    let entry = totals.entry(kind.clone()).or_insert(0);
                    *entry = entry.saturating_add(u64::try_from(*amount).unwrap_or(0));
                }
            }
        }
    }

    totals
        .into_iter()
        .map(|(kind, amount)| {
            let is_byproduct = is_byproduct_material(state, &kind);
            FoldedResourceReadoutV1 {
                label: humanize_material_label(&kind),
                kind,
                amount,
                capacity: None,
                is_byproduct,
            }
        })
        .collect()
}

fn build_secondary_metrics(
    input: &StarterCognitiveFoldingInputV1<'_>,
    owner_id: Option<&str>,
    agent_id: Option<&str>,
) -> Vec<SecondaryMetricReadoutV1> {
    let account_balance = owner_id
        .and_then(|oid| input.state.main_token_balances.get(oid))
        .or_else(|| agent_id.and_then(|aid| input.state.main_token_balances.get(aid)));

    let restricted_claim_balance = account_balance
        .map(|b| b.restricted_starter_claim_balance)
        .or_else(|| {
            agent_id
                .and_then(|aid| input.state.starter_oc_claims.get(aid))
                .map(|claim| claim.amount)
        })
        .unwrap_or(0);
    let liquid_oc_balance = account_balance.map_or(0, |b| b.liquid_balance);

    // 1. Restricted slot-1 claim
    let consumes_claim = input
        .selected_candidate_consumes
        .contains(&SecondaryMetricKindV1::RestrictedSlot1Claim);
    let claim_unclaimed_deficit =
        owner_id.is_some() && agent_id.is_none() && restricted_claim_balance == 0;
    let claim_elevated = consumes_claim || claim_unclaimed_deficit;
    let claim_reason = if consumes_claim {
        Some("Selected action consumes restricted slot-1 starter claim.".to_string())
    } else if claim_unclaimed_deficit {
        Some("No restricted slot-1 starter claim balance available for first claim.".to_string())
    } else {
        None
    };

    // 2. Liquid OC
    let consumes_liquid_oc = input
        .selected_candidate_consumes
        .contains(&SecondaryMetricKindV1::LiquidOc);
    let claim_in_grace = agent_id
        .and_then(|aid| input.state.agent_claims.get(aid))
        .is_some_and(|claim| {
            (claim.delinquent_since_epoch.is_some() || claim.grace_deadline_epoch.is_some())
                && liquid_oc_balance == 0
        });
    let liquid_elevated = consumes_liquid_oc || claim_in_grace;
    let liquid_reason = if consumes_liquid_oc {
        Some("Selected action consumes liquid OC.".to_string())
    } else if claim_in_grace {
        Some("Agent claim entered upkeep delinquency grace period with 0 liquid OC.".to_string())
    } else {
        None
    };

    // 3. CapabilityGrantV2 / native delegation cumulative budget
    let consumes_grant = input
        .selected_candidate_consumes
        .contains(&SecondaryMetricKindV1::CapabilityGrantBudget);
    let scoped_auths: Vec<_> = input
        .delegation_authorizations
        .iter()
        .filter(|auth| {
            owner_id.is_some_and(|oid| auth.grant.owner_id == oid)
                && agent_id.is_some_and(|aid| auth.grant.agent_id == aid)
        })
        .collect();
    let active_auths: Vec<_> = scoped_auths
        .iter()
        .filter(|auth| {
            !auth.grant.revoked
                && input.state.time >= auth.grant.valid_from_tick
                && input.state.time <= auth.grant.valid_until_tick
        })
        .copied()
        .collect();
    let grant_remaining: u64 = active_auths
        .iter()
        .fold(0_u64, |acc, auth| acc.saturating_add(auth.remaining_units));
    let grant_limit: u64 = active_auths.iter().fold(0_u64, |acc, auth| {
        acc.saturating_add(auth.grant.limit_units)
    });
    let has_policy_grant_risk = input.standing_policies.iter().any(|policy| {
        owner_id.is_some_and(|oid| policy.owner_id == oid)
            && agent_id.is_some_and(|aid| policy.agent_id == aid)
            && matches!(
                policy.status,
                StandingPolicyStatusV1::Active | StandingPolicyStatusV1::Escalated(_)
            )
            && scoped_auths
                .iter()
                .find(|auth| auth.grant.grant_id == policy.bound_grant_id)
                .is_none_or(|auth| {
                    auth.grant.revoked
                        || input.state.time < auth.grant.valid_from_tick
                        || input.state.time > auth.grant.valid_until_tick
                        || auth.remaining_units == 0
                        || auth.remaining_units.saturating_mul(5) <= auth.grant.limit_units
                })
    });
    let low_active_grant = grant_limit > 0 && grant_remaining.saturating_mul(5) <= grant_limit;
    let grant_elevated = consumes_grant || has_policy_grant_risk || low_active_grant;
    let grant_reason = if has_policy_grant_risk {
        Some("Standing policy bound grant is revoked, expired, or <= 20% budget.".to_string())
    } else if low_active_grant {
        Some("Delegation grant remaining budget is <= 20% of limit.".to_string())
    } else if consumes_grant {
        Some("Selected action consumes delegation grant execution budget.".to_string())
    } else {
        None
    };

    // 4. Data resource
    let data_amount = agent_id
        .and_then(|aid| input.state.agents.get(aid))
        .map(|cell| u64::try_from(cell.state.resources.get(ResourceKind::Data).max(0)).unwrap_or(0))
        .unwrap_or(0);
    let consumes_data = input
        .selected_candidate_consumes
        .contains(&SecondaryMetricKindV1::DataResource);
    let data_elevated = consumes_data;
    let data_reason = consumes_data.then(|| {
        if data_amount == 0 {
            "Selected action requires Data resource (current balance: 0).".to_string()
        } else {
            "Selected action consumes Data resource.".to_string()
        }
    });

    vec![
        SecondaryMetricReadoutV1 {
            kind: SecondaryMetricKindV1::RestrictedSlot1Claim,
            metric_id: "restricted_slot_1_claim".to_string(),
            label: "Restricted Slot-1 Claim".to_string(),
            current_value: restricted_claim_balance,
            limit_or_cap: None,
            attention_elevation: claim_elevated,
            elevation_reason: claim_reason,
        },
        SecondaryMetricReadoutV1 {
            kind: SecondaryMetricKindV1::LiquidOc,
            metric_id: "liquid_oc".to_string(),
            label: "Liquid OC".to_string(),
            current_value: liquid_oc_balance,
            limit_or_cap: None,
            attention_elevation: liquid_elevated,
            elevation_reason: liquid_reason,
        },
        SecondaryMetricReadoutV1 {
            kind: SecondaryMetricKindV1::CapabilityGrantBudget,
            metric_id: "capability_grant_budget".to_string(),
            label: "Delegation Grant Budget".to_string(),
            current_value: grant_remaining,
            limit_or_cap: (grant_limit > 0).then_some(grant_limit),
            attention_elevation: grant_elevated,
            elevation_reason: grant_reason,
        },
        SecondaryMetricReadoutV1 {
            kind: SecondaryMetricKindV1::DataResource,
            metric_id: "data_resource".to_string(),
            label: "Data".to_string(),
            current_value: data_amount,
            limit_or_cap: None,
            attention_elevation: data_elevated,
            elevation_reason: data_reason,
        },
    ]
}

fn is_fresh_factory_production_failure_disposition(
    state: &WorldState,
    disposition: &FactoryProductionFailureDispositionV1,
) -> bool {
    let Some(factory) = state.factories.get(&disposition.factory_id) else {
        return false;
    };
    let production = &factory.production;
    production.current_job_id.is_none()
        && production.current_recipe_id.is_none()
        && production
            .current_blocker_action_id
            .is_none_or(|action_id| action_id == disposition.action_id)
        && production.current_blocker_kind.as_deref() == Some(disposition.blocker_kind.as_str())
        && production.current_blocker_detail.as_deref() == Some(disposition.blocker_detail.as_str())
        && !state
            .pending_recipe_jobs
            .contains_key(&disposition.action_id)
}

fn collect_m4_lifecycle_bucket_entries(
    state: &WorldState,
    agent_id: &str,
    owner_id: Option<&str>,
    standing_policies: &[StandingPolicyV1],
) -> Vec<M4LifecycleBucketEntryV1> {
    let mut entries = Vec::new();

    // 1. QueuedIndustrialAdmission: accepted industrial root or queued player instruction before pending job.
    let active_root_ids: BTreeSet<&str> = state
        .pending_recipe_jobs
        .values()
        .filter_map(|job| job.industrial_root_ref.as_ref().map(|r| r.id.as_str()))
        .collect();
    if let Some(rules) = &state.world_rules {
        for (root_id, root) in &rules.industrial_work.roots {
            let owned_by_actor =
                root.owner_id == agent_id || owner_id.is_some_and(|oid| root.owner_id == oid);
            if owned_by_actor
                && root.started_job_id.is_none()
                && !active_root_ids.contains(root_id.as_str())
            {
                entries.push(M4LifecycleBucketEntryV1 {
                    bucket: M4LifecycleBucketKindV1::QueuedIndustrialAdmission,
                    entry_id: format!("industrial_root:{root_id}"),
                    target_id: root.factory_id.clone(),
                    lineage_ref: Some(format!("industrial_root:{root_id}")),
                    receipt_id: None,
                    blocker_code: None,
                    summary: format!(
                        "Queued {} ({} batches) on {}",
                        root.pinned_recipe_id, root.accepted_batches, root.factory_id
                    ),
                });
            }
        }
    }
    if let Some(intent) = state
        .agents
        .get(agent_id)
        .and_then(|cell| cell.intent.as_ref())
        && owner_id.is_some_and(|oid| intent.actor_id == oid)
        && intent.status == "accepted"
        && state
            .pending_factory_builds
            .values()
            .all(|j| j.builder_agent_id != agent_id)
        && state
            .pending_recipe_jobs
            .values()
            .all(|j| j.requester_agent_id != agent_id)
        && state
            .pending_material_transits
            .values()
            .all(|j| j.requester_agent_id != agent_id)
    {
        entries.push(M4LifecycleBucketEntryV1 {
            bucket: M4LifecycleBucketKindV1::QueuedIndustrialAdmission,
            entry_id: format!("intent:{}", intent.intent_id),
            target_id: intent
                .target_id
                .clone()
                .unwrap_or_else(|| agent_id.to_string()),
            lineage_ref: Some(intent.intent_id.clone()),
            receipt_id: None,
            blocker_code: None,
            summary: format!("Queued instruction: {}", intent.summary),
        });
    }

    // 2. PendingFactoryBuild
    for job in state.pending_factory_builds.values() {
        if job.builder_agent_id == agent_id {
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::PendingFactoryBuild,
                entry_id: format!("factory_build:{}", job.job_id),
                target_id: job.spec.factory_id.clone(),
                lineage_ref: Some(format!("action:{}", job.job_id)),
                receipt_id: None,
                blocker_code: None,
                summary: format!(
                    "Building {} at {} (ready at tick {})",
                    job.spec.factory_id, job.site_id, job.ready_at
                ),
            });
        }
    }

    // 3. PendingRecipeExecution
    for job in state.pending_recipe_jobs.values() {
        if job.requester_agent_id == agent_id {
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::PendingRecipeExecution,
                entry_id: format!("recipe_job:{}", job.job_id),
                target_id: job.factory_id.clone(),
                lineage_ref: job
                    .industrial_root_ref
                    .as_ref()
                    .map(|r| format!("industrial_root:{}", r.id))
                    .or_else(|| Some(format!("action:{}", job.job_id))),
                receipt_id: None,
                blocker_code: None,
                summary: format!(
                    "Running {} ({} batches) on {} (ready at tick {})",
                    job.recipe_id, job.accepted_batches, job.factory_id, job.ready_at
                ),
            });
        }
    }

    // 4. PendingMaterialTransit
    for job in state.pending_material_transits.values() {
        if job.requester_agent_id == agent_id {
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::PendingMaterialTransit,
                entry_id: format!("material_transit:{}", job.job_id),
                target_id: job.to_ledger.to_string(),
                lineage_ref: job
                    .path_id
                    .clone()
                    .or_else(|| job.route_id.clone())
                    .or_else(|| Some(format!("action:{}", job.job_id))),
                receipt_id: None,
                blocker_code: None,
                summary: format!(
                    "In transit: {} {} -> {} (ready at tick {})",
                    job.amount, job.kind, job.to_ledger, job.ready_at
                ),
            });
        }
    }

    // 5. SettledRecipeOutput
    for receipt in state.recipe_completion_receipts.values() {
        if receipt.requester_agent_id == agent_id {
            let output_desc = receipt
                .produce
                .iter()
                .map(|s| format!("{} {}", s.amount, s.kind))
                .collect::<Vec<_>>()
                .join(", ");
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::SettledRecipeOutput,
                entry_id: format!("settled_recipe:{}", receipt.job_id),
                target_id: receipt.factory_id.clone(),
                lineage_ref: Some(format!("output_ledger:{}", receipt.output_ledger)),
                receipt_id: Some(format!("recipe_receipt:{}", receipt.job_id)),
                blocker_code: None,
                summary: format!(
                    "Output ready on {}: {}",
                    receipt.factory_id,
                    if output_desc.is_empty() {
                        receipt.recipe_id.as_str()
                    } else {
                        output_desc.as_str()
                    }
                ),
            });
        }
    }

    // 6. SettledLogisticsTransfer
    for receipt in state.direct_material_transfer_receipts.values() {
        if receipt.requester_agent_id == agent_id {
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::SettledLogisticsTransfer,
                entry_id: format!("direct_transfer:{}", receipt.transfer_id),
                target_id: receipt.to_ledger.to_string(),
                lineage_ref: receipt
                    .route_id
                    .clone()
                    .or_else(|| Some(format!("from:{}", receipt.from_ledger))),
                receipt_id: Some(format!("direct_transfer_receipt:{}", receipt.transfer_id)),
                blocker_code: None,
                summary: format!(
                    "Delivered {} {} to {}",
                    receipt.amount, receipt.kind, receipt.to_ledger
                ),
            });
        }
    }
    for receipt in state.logistics_settlement_receipts.values() {
        if receipt.owner_payouts.contains_key(agent_id) {
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::SettledLogisticsTransfer,
                entry_id: format!("logistics_settlement:{}", receipt.job_id),
                target_id: agent_id.to_string(),
                lineage_ref: receipt.path_id.clone(),
                receipt_id: Some(format!("logistics_receipt:{}", receipt.job_id)),
                blocker_code: None,
                summary: format!("Settled logistics transit job {}", receipt.job_id),
            });
        }
    }

    // 7. BlockedProductionOrLifecycle (filtered by live blocker freshness)
    let mut fresh_failure_factory_ids = BTreeSet::new();
    for disposition in state.factory_production_failure_dispositions.values() {
        if disposition.requester_agent_id == agent_id
            && is_fresh_factory_production_failure_disposition(state, disposition)
        {
            fresh_failure_factory_ids.insert(disposition.factory_id.as_str());
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::BlockedProductionOrLifecycle,
                entry_id: format!("failure_disposition:{}", disposition.action_id),
                target_id: disposition.factory_id.clone(),
                lineage_ref: Some(format!("action:{}", disposition.action_id)),
                receipt_id: Some(format!("failure_disposition:{}", disposition.action_id)),
                blocker_code: Some(disposition.blocker_kind.clone()),
                summary: disposition.blocker_detail.clone(),
            });
        }
    }
    for factory in state.factories.values() {
        if factory.builder_agent_id != agent_id {
            continue;
        }
        if fresh_failure_factory_ids.contains(factory.factory_id.as_str())
            && factory.durability_ppm > 0
        {
            continue;
        }
        if factory.production.status == FactoryProductionStatus::Blocked
            || factory.durability_ppm <= 0
        {
            let blocker_code = factory
                .production
                .current_blocker_kind
                .clone()
                .unwrap_or_else(|| "durability_exhausted".to_string());
            entries.push(M4LifecycleBucketEntryV1 {
                bucket: M4LifecycleBucketKindV1::BlockedProductionOrLifecycle,
                entry_id: format!("blocked_factory:{}", factory.factory_id),
                target_id: factory.factory_id.clone(),
                lineage_ref: factory
                    .production
                    .current_job_id
                    .map(|id| format!("action:{id}")),
                receipt_id: None,
                blocker_code: Some(blocker_code.clone()),
                summary: factory
                    .production
                    .current_blocker_detail
                    .clone()
                    .unwrap_or_else(|| {
                        format!("Factory {} blocked ({blocker_code})", factory.factory_id)
                    }),
            });
        }
    }
    if let Some(oid) = owner_id {
        for policy in standing_policies {
            if policy.owner_id == oid
                && policy.agent_id == agent_id
                && let StandingPolicyStatusV1::Escalated(rec) = &policy.status
            {
                entries.push(M4LifecycleBucketEntryV1 {
                    bucket: M4LifecycleBucketKindV1::BlockedProductionOrLifecycle,
                    entry_id: format!("escalated_policy:{}", policy.policy_id),
                    target_id: policy.target_scope.object_id.clone(),
                    lineage_ref: Some(format!("policy:{}", policy.policy_id)),
                    receipt_id: rec.blocking_request_id.clone(),
                    blocker_code: Some(rec.trigger_kind.as_str().to_string()),
                    summary: rec.detail.clone(),
                });
            }
        }
    }

    entries
}

/// Builds `StarterCognitiveFoldingViewV1` (`Viewer §8.5` item 2) shared across
/// Viewer HUD and pure-API `player_summary`.
// dark: #9838
pub fn build_starter_cognitive_folding_view(
    input: &StarterCognitiveFoldingInputV1<'_>,
) -> StarterCognitiveFoldingViewV1 {
    let authorized_owner = match (input.caller_owner_id, input.controlled_agent_id) {
        (Some(caller), Some(agent)) => {
            resolve_live_owner_id(input.state, agent, input.authoritative_live_owner_id)
                .filter(|live| live == caller)
        }
        _ => None,
    };

    let Some(agent_id) = input
        .controlled_agent_id
        .filter(|_| authorized_owner.is_some())
    else {
        let unclaimed_owner = input
            .caller_owner_id
            .filter(|_| input.controlled_agent_id.is_none());
        let secondary_metrics = build_secondary_metrics(input, unclaimed_owner, None);
        let elevated_metric_ids: Vec<String> = secondary_metrics
            .iter()
            .filter(|m| m.attention_elevation)
            .map(|m| m.metric_id.clone())
            .collect();
        return StarterCognitiveFoldingViewV1 {
            starter_folding_active: input.is_starter_session,
            owner_electricity: 0,
            foreground_materials: Vec::new(),
            secondary_drawer_default_collapsed: input.is_starter_session
                && elevated_metric_ids.is_empty(),
            secondary_metrics,
            elevated_metric_ids,
            pipeline_summary: FourStatePipelineSummaryV1::from_bucket_entries(Vec::new()),
        };
    };

    let electricity_raw = input
        .state
        .agents
        .get(agent_id)
        .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
        .unwrap_or(0);
    let owner_electricity = u64::try_from(electricity_raw.max(0)).unwrap_or(0);
    let foreground_materials = collect_foreground_materials(input.state, agent_id);
    let secondary_metrics =
        build_secondary_metrics(input, authorized_owner.as_deref(), Some(agent_id));
    let elevated_metric_ids: Vec<String> = secondary_metrics
        .iter()
        .filter(|m| m.attention_elevation)
        .map(|m| m.metric_id.clone())
        .collect();
    let bucket_entries = collect_m4_lifecycle_bucket_entries(
        input.state,
        agent_id,
        authorized_owner.as_deref(),
        input.standing_policies,
    );
    let pipeline_summary = FourStatePipelineSummaryV1::from_bucket_entries(bucket_entries);

    StarterCognitiveFoldingViewV1 {
        starter_folding_active: input.is_starter_session,
        owner_electricity,
        foreground_materials,
        secondary_drawer_default_collapsed: input.is_starter_session
            && elevated_metric_ids.is_empty(),
        secondary_metrics,
        elevated_metric_ids,
        pipeline_summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::dilemma_projection::PipelineFourStateKindV1;
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::StarterOcClaimState;
    use oasis7_world_state::{
        AgentCell, AgentState, DomainEvent, FactoryBuildJobState, FactoryModuleSpec, MaterialStack,
        MaterialTransferReceiptV1, MaterialTransitJobState, RecipeCompletionReceiptV1,
        RecipeJobState,
    };

    fn sample_cell(agent_id: &str) -> AgentCell {
        AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 0)
    }

    #[test]
    fn starter_folding_foregrounds_materials_and_elevates_consumed_secondary_metrics() {
        let mut state = WorldState::default();
        state.starter_oc_claims.insert(
            "agent-1".into(),
            StarterOcClaimState {
                agent_id: "agent-1".into(),
                player_id: "player-1".into(),
                public_key: None,
                amount: 1,
                claimed_at: 0,
                source_treasury_bucket_id: None,
            },
        );
        let mut cell = sample_cell("agent-1");
        cell.state.resources.set(ResourceKind::Electricity, 34);
        cell.state.resources.set(ResourceKind::Data, 0);
        state.agents.insert("agent-1".into(), cell);
        let mut ledger_map = BTreeMap::new();
        ledger_map.insert("iron_ore".to_string(), 12);
        ledger_map.insert("smelter_slag".to_string(), 3);
        state
            .material_ledgers
            .insert(MaterialLedgerId::agent("agent-1"), ledger_map);

        // Default starter session with no secondary-consuming candidate collapses drawer.
        let collapsed = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
            state: &state,
            authoritative_live_owner_id: None,
            caller_owner_id: Some("player-1"),
            controlled_agent_id: Some("agent-1"),
            is_starter_session: true,
            selected_candidate_consumes: &[],
            delegation_authorizations: &[],
            standing_policies: &[],
        });
        assert!(collapsed.starter_folding_active);
        assert_eq!(collapsed.owner_electricity, 34);
        assert_eq!(collapsed.foreground_materials.len(), 2);
        assert!(
            collapsed
                .foreground_materials
                .iter()
                .any(|m| m.kind == "smelter_slag" && m.is_byproduct)
        );
        assert!(collapsed.secondary_drawer_default_collapsed);
        assert!(collapsed.elevated_metric_ids.is_empty());

        // Candidate consuming DataResource elevates `data_resource` and opens drawer.
        let elevated = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
            state: &state,
            authoritative_live_owner_id: None,
            caller_owner_id: Some("player-1"),
            controlled_agent_id: Some("agent-1"),
            is_starter_session: true,
            selected_candidate_consumes: &[SecondaryMetricKindV1::DataResource],
            delegation_authorizations: &[],
            standing_policies: &[],
        });
        assert!(!elevated.secondary_drawer_default_collapsed);
        assert_eq!(elevated.elevated_metric_ids, vec!["data_resource"]);

        // Non-owner / spectator must not leak restricted claim deficit or agent balances.
        let unauthorized = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
            state: &state,
            authoritative_live_owner_id: None,
            caller_owner_id: Some("player-2"),
            controlled_agent_id: Some("agent-1"),
            is_starter_session: true,
            selected_candidate_consumes: &[],
            delegation_authorizations: &[],
            standing_policies: &[],
        });
        assert_eq!(unauthorized.owner_electricity, 0);
        assert!(unauthorized.foreground_materials.is_empty());
        assert!(unauthorized.elevated_metric_ids.is_empty());
    }

    #[test]
    fn pipeline_summary_projects_real_world_state_entries_and_filters_resumed_failure_dispositions()
    {
        let mut state = WorldState::default();
        state.starter_oc_claims.insert(
            "agent-1".into(),
            StarterOcClaimState {
                agent_id: "agent-1".into(),
                player_id: "player-1".into(),
                public_key: None,
                amount: 1,
                claimed_at: 0,
                source_treasury_bucket_id: None,
            },
        );
        state
            .agents
            .insert("agent-1".into(), sample_cell("agent-1"));
        let spec = FactoryModuleSpec {
            factory_id: "fac-1".into(),
            display_name: "Smelter".into(),
            tier: 1,
            tags: vec![],
            build_cost: vec![],
            build_time_ticks: 2,
            base_power_draw: 1,
            recipe_slots: 1,
            throughput_bps: 10_000,
            maintenance_per_tick: 0,
        };
        state
            .apply_domain_event(
                &DomainEvent::FactoryBuilt {
                    job_id: 90,
                    builder_agent_id: "agent-1".into(),
                    site_id: "site-1".into(),
                    spec: spec.clone(),
                },
                1,
            )
            .unwrap();
        state.pending_factory_builds.insert(
            1,
            FactoryBuildJobState {
                job_id: 1,
                builder_agent_id: "agent-1".into(),
                site_id: "site-1".into(),
                spec,
                consume_ledger: MaterialLedgerId::agent("agent-1"),
                ready_at: 10,
                contract_version: 1,
                site_authority_revision: None,
                site_location_id: None,
                location_anchor_revision: None,
                construction_power_obligation: None,
            },
        );
        state.pending_recipe_jobs.insert(
            2,
            RecipeJobState {
                industrial_root_ref: None,
                emergency_power_world_binding: None,
                committed_recipe_origin: None,
                job_id: 2,
                requester_agent_id: "agent-1".into(),
                factory_id: "fac-1".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                accepted_batches: 1,
                consume: vec![],
                produce: vec![MaterialStack {
                    kind: "iron_ingot".into(),
                    amount: 2,
                }],
                byproducts: vec![],
                power_required: 4,
                power_owner_agent_id: Some("agent-1".into()),
                duration_ticks: 3,
                consume_ledger: MaterialLedgerId::agent("agent-1"),
                output_ledger: MaterialLedgerId::agent("agent-1"),
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
                ready_at: 12,
            },
        );
        state.pending_material_transits.insert(
            3,
            MaterialTransitJobState {
                job_id: 3,
                requester_agent_id: "agent-1".into(),
                from_ledger: MaterialLedgerId::agent("agent-1"),
                to_ledger: MaterialLedgerId::Factory("fac-1".into()),
                kind: "iron_ore".into(),
                amount: 4,
                distance_km: 1,
                loss_bps: 0,
                priority: Default::default(),
                route_id: None,
                path_id: None,
                route_ids: vec![],
                tariff_electricity_total: 1,
                reroute_count: 0,
                ready_at: 11,
            },
        );
        state.recipe_completion_receipts.insert(
            4,
            RecipeCompletionReceiptV1 {
                committed_recipe_origin: None,
                job_id: 4,
                requester_agent_id: "agent-1".into(),
                factory_id: "fac-1".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                accepted_batches: 1,
                produce: vec![MaterialStack {
                    kind: "iron_ingot".into(),
                    amount: 2,
                }],
                byproducts: vec![],
                output_ledger: MaterialLedgerId::agent("agent-1"),
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
        );
        state.direct_material_transfer_receipts.insert(
            5,
            MaterialTransferReceiptV1 {
                transfer_id: 5,
                requester_agent_id: "agent-1".into(),
                from_ledger: MaterialLedgerId::agent("agent-1"),
                to_ledger: MaterialLedgerId::Factory("fac-1".into()),
                kind: "iron_ore".into(),
                amount: 4,
                distance_km: 0,
                priority: Default::default(),
                route_id: None,
            },
        );

        // Insert a historical failure disposition while factory has already resumed (`current_blocker_kind == None`).
        state.factory_production_failure_dispositions.insert(
            88,
            FactoryProductionFailureDispositionV1 {
                action_id: 88,
                requester_agent_id: "agent-1".into(),
                factory_id: "fac-1".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                blocker_kind: "product_validation_rejected".into(),
                blocker_detail: "Stale historical validation failure".into(),
                disposition_kind: "sunk".into(),
                consumed_inputs: vec![],
                lost_inputs: vec![],
                consumed_power: 0,
                lost_power: 0,
                next_action: "inspect".into(),
                next_recheck: None,
            },
        );

        let view = build_starter_cognitive_folding_view(&StarterCognitiveFoldingInputV1 {
            state: &state,
            authoritative_live_owner_id: None,
            caller_owner_id: Some("player-1"),
            controlled_agent_id: Some("agent-1"),
            is_starter_session: true,
            selected_candidate_consumes: &[],
            delegation_authorizations: &[],
            standing_policies: &[],
        });
        assert_eq!(view.pipeline_summary.total_entries, 5);
        let executing = view
            .pipeline_summary
            .stages
            .iter()
            .find(|s| s.stage == PipelineFourStateKindV1::Executing)
            .unwrap();
        assert_eq!(executing.count, 3);
        let output_ready = view
            .pipeline_summary
            .stages
            .iter()
            .find(|s| s.stage == PipelineFourStateKindV1::OutputReady)
            .unwrap();
        assert_eq!(output_ready.count, 2);
        assert!(output_ready.entries.iter().all(|e| e.receipt_id.is_some()));
        let blocked = view
            .pipeline_summary
            .stages
            .iter()
            .find(|s| s.stage == PipelineFourStateKindV1::BlockedNeedsDecision)
            .unwrap();
        assert_eq!(blocked.count, 0);
    }
}
