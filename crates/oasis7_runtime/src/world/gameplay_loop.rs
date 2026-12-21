use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleEmitEvent, ModuleSandbox, ModuleSubscriptionStage,
};
use serde::Deserialize;

use super::super::{
    CrisisStatus, DomainEvent, EconomicContractFulfillmentKind, EconomicContractStatus,
    GovernanceProposalStatus, ModuleRole, WarParticipantOutcome, WorldError, WorldEvent,
    WorldEventBody,
};
use super::{
    World,
    war_settlement::{self, Summary, WarScores, WarSpoils},
};
use oasis7_agent_api::world_action::ResourceKind;

pub(super) fn expires(contract: &crate::EconomicContractState, now: u64) -> bool {
    matches!(
        contract.status,
        EconomicContractStatus::Open | EconomicContractStatus::Accepted
    ) && contract.fulfillment_kind == EconomicContractFulfillmentKind::AtomicExchange
        && contract.expires_at <= now
}
pub(super) fn expiry_event(contract: &crate::EconomicContractState) -> DomainEvent {
    let contract_id = contract.contract_id.clone();
    let creator_agent_id = contract.creator_agent_id.clone();
    let counterparty_agent_id = contract.counterparty_agent_id.clone();
    let status = contract.status;
    let reputation_stake = contract.reputation_stake.max(1);
    let (creator_reputation_delta, counterparty_reputation_delta) = match status {
        EconomicContractStatus::Open => (-reputation_stake, 0),
        EconomicContractStatus::Accepted => (
            -reputation_stake,
            -reputation_stake
                .saturating_div(CONTRACT_EXPIRY_COUNTERPARTY_PENALTY_DIVISOR)
                .max(1),
        ),
        EconomicContractStatus::Settled | EconomicContractStatus::Expired => (0, 0),
    };
    DomainEvent::EconomicContractExpired {
        contract_id,
        creator_agent_id,
        counterparty_agent_id,
        creator_reputation_delta,
        counterparty_reputation_delta,
    }
}
const CRISIS_AUTO_INTERVAL_TICKS: u64 = 8;
const CRISIS_DEFAULT_DURATION_TICKS: u64 = 6;
const CRISIS_TIMEOUT_PENALTY_PER_SEVERITY: i64 = 10;
const CONTRACT_EXPIRY_COUNTERPARTY_PENALTY_DIVISOR: i64 = 2;
const GAMEPLAY_LIFECYCLE_EMIT_KIND: &str = "gameplay.lifecycle.directives";

#[derive(Debug, Deserialize)]
struct GameplayDirectiveEnvelope {
    #[serde(default)]
    directives: Vec<GameplayLifecycleDirective>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum GameplayLifecycleDirective {
    GovernanceFinalize {
        proposal_key: String,
        #[serde(default)]
        winning_option: Option<String>,
        winning_weight: u64,
        total_weight: u64,
        passed: bool,
    },
    CrisisSpawn {
        crisis_id: String,
        kind: String,
        severity: u32,
        expires_at: u64,
    },
    CrisisTimeout {
        crisis_id: String,
        penalty_impact: i64,
    },
    WarConclude {
        war_id: String,
        winner_alliance_id: String,
        #[serde(default)]
        loser_alliance_id: Option<String>,
        aggressor_score: i64,
        defender_score: i64,
        summary: String,
        #[serde(default)]
        participant_outcomes: Vec<WarParticipantOutcome>,
    },
    MetaGrant {
        operator_agent_id: String,
        target_agent_id: String,
        track: String,
        points: i64,
        #[serde(default)]
        achievement_id: Option<String>,
    },
}

impl World {
    pub(super) fn process_gameplay_cycles_with_modules(
        &mut self,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<Vec<WorldEvent>, WorldError> {
        let has_gameplay_tick_modules = self.has_active_gameplay_tick_modules()?;

        let journal_start_event_id = self
            .journal
            .events
            .last()
            .map(|event| event.id)
            .unwrap_or(0);
        let _ = self.route_tick_to_modules(sandbox)?;
        if !has_gameplay_tick_modules {
            return self.process_gameplay_cycles();
        }

        let mut emitted = Vec::new();
        self.process_spatial_beacon_tick_lifecycle(&mut emitted)?;
        let _ = self.try_conclude_due_governed_conflict_wars(&mut emitted)?;
        for module_emit in self.collect_gameplay_tick_emits(journal_start_event_id) {
            let directives = self.parse_gameplay_directives(&module_emit)?;
            for directive in directives {
                self.apply_gameplay_directive(directive, &mut emitted)?;
            }
        }

        Ok(emitted)
    }

    fn has_active_gameplay_tick_modules(&self) -> Result<bool, WorldError> {
        let invocations = self.collect_active_module_invocations()?;
        Ok(invocations.into_iter().any(|invocation| {
            invocation.manifest.role == ModuleRole::Gameplay
                && invocation
                    .manifest
                    .subscriptions
                    .iter()
                    .any(|subscription| {
                        subscription.resolved_stage() == ModuleSubscriptionStage::Tick
                    })
        }))
    }

    fn is_active_gameplay_module(&self, module_id: &str) -> bool {
        self.active_module_manifest(module_id)
            .map(|manifest| manifest.role == ModuleRole::Gameplay)
            .unwrap_or(false)
    }

    fn collect_gameplay_tick_emits(&self, journal_start_event_id: u64) -> Vec<ModuleEmitEvent> {
        self.journal
            .events
            .iter()
            .filter(|event| event.id > journal_start_event_id)
            .filter_map(|event| match &event.body {
                WorldEventBody::ModuleEmitted(module_emit)
                    if module_emit.trace_id.starts_with("tick-")
                        || module_emit.trace_id.starts_with("infra-tick-") =>
                {
                    if module_emit.kind == GAMEPLAY_LIFECYCLE_EMIT_KIND
                        && self.is_active_gameplay_module(module_emit.module_id.as_str())
                    {
                        Some(module_emit.clone())
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect()
    }

    fn parse_gameplay_directives(
        &mut self,
        module_emit: &ModuleEmitEvent,
    ) -> Result<Vec<GameplayLifecycleDirective>, WorldError> {
        match serde_json::from_value::<GameplayDirectiveEnvelope>(module_emit.payload.clone()) {
            Ok(payload) => Ok(payload.directives),
            Err(err) => self.gameplay_module_output_invalid(
                module_emit.module_id.as_str(),
                module_emit.trace_id.as_str(),
                format!(
                    "decode {} payload failed: {}",
                    GAMEPLAY_LIFECYCLE_EMIT_KIND, err
                ),
            ),
        }
    }

    fn apply_gameplay_directive(
        &mut self,
        directive: GameplayLifecycleDirective,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        if let Some(event) = self.prepare_gameplay_directive_event(directive) {
            self.append_gameplay_domain_event(event, emitted)?;
        }
        Ok(())
    }

    fn prepare_gameplay_directive_event(
        &self,
        directive: GameplayLifecycleDirective,
    ) -> Option<DomainEvent> {
        match directive {
            GameplayLifecycleDirective::GovernanceFinalize {
                proposal_key,
                winning_option,
                winning_weight,
                total_weight,
                passed,
            } => Some(DomainEvent::GovernanceProposalFinalized {
                proposal_key,
                winning_option,
                winning_weight,
                total_weight,
                passed,
            }),
            GameplayLifecycleDirective::CrisisSpawn {
                crisis_id,
                kind,
                severity,
                expires_at,
            } => Some(DomainEvent::CrisisSpawned {
                crisis_id,
                kind,
                severity,
                expires_at,
            }),
            GameplayLifecycleDirective::CrisisTimeout {
                crisis_id,
                penalty_impact,
            } => Some(DomainEvent::CrisisTimedOut {
                crisis_id,
                penalty_impact,
            }),
            GameplayLifecycleDirective::WarConclude { war_id, .. }
                if self.is_governed_conflict_war(&war_id) =>
            {
                None
            }
            GameplayLifecycleDirective::WarConclude {
                war_id,
                winner_alliance_id,
                loser_alliance_id,
                aggressor_score,
                defender_score,
                summary,
                participant_outcomes,
            } => Some(DomainEvent::WarConcluded {
                loser_alliance_id: loser_alliance_id.unwrap_or_else(|| {
                    self.state
                        .wars
                        .get(war_id.as_str())
                        .map(|war| {
                            if war.aggressor_alliance_id == winner_alliance_id {
                                war.defender_alliance_id.clone()
                            } else {
                                war.aggressor_alliance_id.clone()
                            }
                        })
                        .unwrap_or_default()
                }),
                war_id,
                winner_alliance_id,
                aggressor_score,
                defender_score,
                summary,
                participant_outcomes,
            }),
            GameplayLifecycleDirective::MetaGrant {
                operator_agent_id,
                target_agent_id,
                track,
                points,
                achievement_id,
            } => {
                if points == 0 {
                    None
                } else {
                    Some(DomainEvent::MetaProgressGranted {
                        operator_agent_id,
                        target_agent_id,
                        track,
                        points,
                        achievement_id,
                    })
                }
            }
        }
    }

    fn gameplay_module_output_invalid<T>(
        &mut self,
        module_id: &str,
        trace_id: &str,
        detail: impl Into<String>,
    ) -> Result<T, WorldError> {
        let failure = ModuleCallFailure {
            module_id: module_id.to_string(),
            trace_id: trace_id.to_string(),
            code: ModuleCallErrorCode::InvalidOutput,
            detail: detail.into(),
        };
        self.append_event(WorldEventBody::ModuleCallFailed(failure.clone()), None)?;
        Err(WorldError::ModuleCallFailed {
            module_id: failure.module_id,
            trace_id: failure.trace_id,
            code: failure.code,
            detail: failure.detail,
        })
    }

    pub(super) fn process_gameplay_cycles(&mut self) -> Result<Vec<WorldEvent>, WorldError> {
        let mut emitted = Vec::new();
        self.process_economic_contract_lifecycle(&mut emitted)?;
        self.finalize_due_governance_proposals(&mut emitted)?;
        self.process_crisis_lifecycle(&mut emitted)?;
        self.process_war_lifecycle(&mut emitted)?;
        Ok(emitted)
    }

    fn process_economic_contract_lifecycle(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        for event in self.prepare_economic_contract_expiry_events_at(self.state.time) {
            self.append_gameplay_domain_event(event, emitted)?;
        }
        Ok(())
    }

    fn prepare_economic_contract_expiry_events_at(&self, now: u64) -> Vec<DomainEvent> {
        let mut due = self
            .state
            .economic_contracts
            .values()
            .filter(|c| expires(c, now))
            .collect::<Vec<_>>();
        due.sort_by(|a, b| a.contract_id.cmp(&b.contract_id));
        due.into_iter().map(expiry_event).collect()
    }

    #[cfg(test)]
    pub(crate) fn prepared_economic_contract_expiry_events_for_test(
        &self,
        now: u64,
    ) -> Vec<DomainEvent> {
        self.prepare_economic_contract_expiry_events_at(now)
    }

    fn finalize_due_governance_proposals(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        for event in self.prepare_governance_finalization_events_at(self.state.time) {
            self.append_gameplay_domain_event(event, emitted)?;
        }
        Ok(())
    }

    fn prepare_governance_finalization_events_at(&self, now: u64) -> Vec<DomainEvent> {
        let mut due_keys: Vec<_> = self
            .state
            .governance_proposals
            .iter()
            .filter(|(_, proposal)| {
                proposal.status == GovernanceProposalStatus::Open && proposal.closes_at <= now
            })
            .map(|(key, _)| key.clone())
            .collect();
        due_keys.sort();

        due_keys
            .into_iter()
            .filter_map(|proposal_key| {
                let proposal = self
                    .state
                    .governance_proposals
                    .get(&proposal_key)
                    .cloned()?;
                let vote_state = self.state.governance_votes.get(&proposal_key);
                let total_weight = vote_state.map(|value| value.total_weight).unwrap_or(0);
                let (winning_option, winning_weight) = vote_state
                    .and_then(|value| {
                        value
                            .tallies
                            .iter()
                            .max_by(|(left_option, left_weight), (right_option, right_weight)| {
                                left_weight
                                    .cmp(right_weight)
                                    .then_with(|| right_option.cmp(left_option))
                            })
                            .map(|(option, weight)| (Some(option.clone()), *weight))
                    })
                    .unwrap_or((None, 0));
                let reached_quorum = total_weight >= proposal.quorum_weight;
                let reached_threshold = if total_weight == 0 {
                    false
                } else {
                    (u128::from(winning_weight) * 10_000_u128)
                        >= (u128::from(total_weight) * u128::from(proposal.pass_threshold_bps))
                };
                let passed = reached_quorum && reached_threshold && winning_option.is_some();
                Some(DomainEvent::GovernanceProposalFinalized {
                    proposal_key: proposal_key.clone(),
                    winning_option,
                    winning_weight,
                    total_weight,
                    passed,
                })
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn prepared_governance_finalization_events_for_test(
        &self,
        now: u64,
    ) -> Vec<DomainEvent> {
        self.prepare_governance_finalization_events_at(now)
    }

    fn process_crisis_lifecycle(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        if let Some(event) = self.prepare_crisis_auto_spawn_event_at(self.state.time) {
            self.append_gameplay_domain_event(event, emitted)?;
        }
        for event in self.prepare_crisis_timeout_events_at(self.state.time) {
            self.append_gameplay_domain_event(event, emitted)?;
        }
        self.process_spatial_beacon_tick_lifecycle(emitted)?;
        Ok(())
    }

    fn prepare_crisis_auto_spawn_event_at(&self, now: u64) -> Option<DomainEvent> {
        let has_active_crisis = self
            .state
            .crises
            .values()
            .any(|crisis| crisis.status == CrisisStatus::Active);
        if has_active_crisis {
            return None;
        }
        let (kind, severity, expires_at) = crisis_spawn_terms(now)?;
        Some(DomainEvent::CrisisSpawned {
            crisis_id: format!("crisis.auto.{now}"),
            kind: kind.into(),
            severity,
            expires_at,
        })
    }

    fn prepare_crisis_timeout_events_at(&self, now: u64) -> Vec<DomainEvent> {
        let mut due_timeouts: Vec<_> = self
            .state
            .crises
            .iter()
            .filter(|(_, crisis)| crisis.status == CrisisStatus::Active && crisis.expires_at <= now)
            .map(|(crisis_id, crisis)| (crisis_id.clone(), crisis.severity.max(1)))
            .collect();
        due_timeouts.sort_by(|left, right| left.0.cmp(&right.0));
        due_timeouts
            .into_iter()
            .map(|(crisis_id, severity)| {
                let penalty_impact = crisis_timeout_impact(severity);
                DomainEvent::CrisisTimedOut {
                    crisis_id,
                    penalty_impact,
                }
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn prepared_crisis_auto_spawn_event_for_test(
        &self,
        now: u64,
    ) -> Option<DomainEvent> {
        self.prepare_crisis_auto_spawn_event_at(now)
    }

    #[cfg(test)]
    pub(crate) fn prepared_crisis_timeout_events_for_test(&self, now: u64) -> Vec<DomainEvent> {
        self.prepare_crisis_timeout_events_at(now)
    }

    fn process_war_lifecycle(&mut self, emitted: &mut Vec<WorldEvent>) -> Result<(), WorldError> {
        loop {
            let now = self.state.time;
            let Some(wid) = self
                .state
                .wars
                .values()
                .filter(|war| war_settlement::due(war, now))
                .min_by(|a, b| a.war_id.cmp(&b.war_id))
                .map(|w| w.war_id.clone())
            else {
                break;
            };
            if self.try_conclude_due_governed_conflict_war(&wid, emitted)? {
                continue;
            }
            let Some(event) = self.prepare_next_due_war_event_at(now) else {
                break;
            };
            self.append_gameplay_domain_event(event, emitted)?;
        }
        Ok(())
    }

    fn prepare_next_due_war_event_at(&self, now: u64) -> Option<DomainEvent> {
        let war = self
            .state
            .wars
            .values()
            .filter(|war| war_settlement::due(war, now))
            .min_by(|left, right| left.war_id.cmp(&right.war_id))?;
        let strength = |id: &str| {
            (
                self.state
                    .alliances
                    .get(id)
                    .map_or(0, |alliance| alliance.members.len()),
                self.alliance_reputation_total(id),
            )
        };
        let scores = WarScores::new(
            strength(&war.aggressor_alliance_id),
            strength(&war.defender_alliance_id),
            war.intensity,
        );
        let (winner_alliance_id, loser_alliance_id) = if scores.aggressor_wins() {
            (&war.aggressor_alliance_id, &war.defender_alliance_id)
        } else {
            (&war.defender_alliance_id, &war.aggressor_alliance_id)
        };
        let participant_outcomes = self.build_war_participant_outcomes(
            winner_alliance_id,
            loser_alliance_id,
            war.intensity,
        );
        let summary = Summary(&scores, participant_outcomes.len()).to_string();
        Some(DomainEvent::WarConcluded {
            war_id: war.war_id.clone(),
            winner_alliance_id: winner_alliance_id.clone(),
            loser_alliance_id: loser_alliance_id.clone(),
            aggressor_score: scores.aggressor,
            defender_score: scores.defender,
            summary,
            participant_outcomes,
        })
    }

    #[cfg(test)]
    pub(crate) fn prepared_next_due_war_event_for_test(&self, now: u64) -> Option<DomainEvent> {
        self.prepare_next_due_war_event_at(now)
    }

    pub(super) fn alliance_reputation_total(&self, alliance_id: &str) -> i64 {
        self.state
            .alliances
            .get(alliance_id)
            .map(|alliance| {
                alliance
                    .members
                    .iter()
                    .map(|member| {
                        self.state
                            .reputation_scores
                            .get(member)
                            .copied()
                            .unwrap_or(0)
                    })
                    .sum()
            })
            .unwrap_or(0)
    }

    fn alliance_members_sorted(&self, alliance_id: &str) -> Vec<String> {
        let mut members = self
            .state
            .alliances
            .get(alliance_id)
            .map(|alliance| alliance.members.clone())
            .unwrap_or_default();
        members.sort();
        members
    }

    fn build_war_participant_outcomes(
        &self,
        winner_alliance_id: &str,
        loser_alliance_id: &str,
        intensity: u32,
    ) -> Vec<WarParticipantOutcome> {
        let loser_members = self.alliance_members_sorted(loser_alliance_id);
        let winner_members = self.alliance_members_sorted(winner_alliance_id);
        let mut outcomes = Vec::new();
        let mut spoils = WarSpoils::new(intensity);

        for member in loser_members {
            let stock = self
                .state
                .agents
                .get(member.as_str())
                .map(|cell| &cell.state.resources);
            let available = |kind| stock.map_or(0, |stock| stock.get(kind));
            let [electricity_delta, data_delta, reputation_delta] = spoils.record_loss(
                available(ResourceKind::Electricity),
                available(ResourceKind::Data),
            );
            outcomes.push(WarParticipantOutcome {
                agent_id: member,
                electricity_delta,
                data_delta,
                reputation_delta,
            });
        }

        spoils.split(winner_members.len());
        for member in winner_members {
            let [electricity_delta, data_delta, reputation_delta] = spoils.next_gain();
            outcomes.push(WarParticipantOutcome {
                agent_id: member,
                electricity_delta,
                data_delta,
                reputation_delta,
            });
        }

        outcomes.sort_by(|left, right| left.agent_id.cmp(&right.agent_id));
        outcomes
    }

    fn append_gameplay_domain_event(
        &mut self,
        event: DomainEvent,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        self.append_event(WorldEventBody::Domain(event), None)?;
        if let Some(event) = self.journal.events.last() {
            emitted.push(event.clone());
        }
        Ok(())
    }
}

/// Terms generated at the same clock by both ordinary Tick and Hot.
pub(super) fn crisis_spawn_terms(now: u64) -> Option<(&'static str, u32, u64)> {
    if now == 0 || !now.is_multiple_of(CRISIS_AUTO_INTERVAL_TICKS) {
        return None;
    }
    let severity = ((now / CRISIS_AUTO_INTERVAL_TICKS % 3) + 1) as u32;
    let kind = match severity {
        1 => "supply_shock",
        2 => "solar_storm",
        _ => "network_outage",
    };
    let expires_at = now
        .saturating_add(CRISIS_DEFAULT_DURATION_TICKS)
        .saturating_add(u64::from(severity));
    Some((kind, severity, expires_at))
}

pub(super) fn crisis_timeout_impact(severity: u32) -> i64 {
    -i64::from(severity.max(1)).saturating_mul(CRISIS_TIMEOUT_PENALTY_PER_SEVERITY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EconomicContractState, ModuleAbiContract, ModuleKind, ModuleLimits, ModuleManifest,
        ModuleRecord, ModuleRegistry, ModuleRole,
    };
    use serde_json::json;

    fn manifest(module_id: &str, role: ModuleRole) -> ModuleManifest {
        ModuleManifest {
            module_id: module_id.to_string(),
            name: module_id.to_string(),
            version: "0.1.0".to_string(),
            kind: ModuleKind::Reducer,
            role,
            wasm_hash: format!("sha256:{module_id}"),
            interface_version: "wasm-1".to_string(),
            exports: vec!["reduce".to_string()],
            subscriptions: Vec::new(),
            required_caps: Vec::new(),
            abi_contract: ModuleAbiContract::default(),
            artifact_identity: None,
            limits: ModuleLimits::unbounded(),
        }
    }

    fn activate_module(world: &mut World, manifest: ModuleManifest) {
        let key = ModuleRegistry::record_key(&manifest.module_id, &manifest.version);
        world
            .module_registry
            .active
            .insert(manifest.module_id.clone(), manifest.version.clone());
        world.module_registry.records.insert(
            key,
            ModuleRecord {
                manifest,
                registered_at: 0,
                registered_by: "test".to_string(),
                audit_event_id: None,
            },
        );
    }

    fn module_emit(module_id: &str, trace_id: &str, kind: &str) -> ModuleEmitEvent {
        ModuleEmitEvent {
            module_id: module_id.to_string(),
            trace_id: trace_id.to_string(),
            kind: kind.to_string(),
            payload: json!({"directives": []}),
        }
    }

    #[test]
    fn persisted_service_contract_is_quarantined_from_expiry_lifecycle() {
        let mut world = World::new();
        world.state.time = 10;
        world
            .state
            .reputation_scores
            .insert("creator".to_string(), 7);
        world.state.economic_contracts.insert(
            "contract.service".to_string(),
            EconomicContractState {
                contract_id: "contract.service".to_string(),
                creator_agent_id: "creator".to_string(),
                counterparty_agent_id: "counterparty".to_string(),
                fulfillment_kind: EconomicContractFulfillmentKind::Service,
                settlement_kind: ResourceKind::Data,
                settlement_amount: 5,
                reputation_stake: 4,
                expires_at: 9,
                description: "persisted unsupported service".to_string(),
                status: EconomicContractStatus::Accepted,
                accepted_at: Some(2),
                settled_at: None,
                settlement_success: None,
                transfer_amount: 0,
                tax_amount: 0,
                settlement_notes: None,
            },
        );
        let journal_len = world.journal.events.len();
        let mut emitted = Vec::new();

        world
            .process_economic_contract_lifecycle(&mut emitted)
            .expect("quarantine service contract");

        let contract = world
            .state
            .economic_contracts
            .get("contract.service")
            .expect("service contract retained");
        assert_eq!(contract.status, EconomicContractStatus::Accepted);
        assert_eq!(world.state.reputation_scores.get("creator"), Some(&7));
        assert!(emitted.is_empty());
        assert_eq!(world.journal.events.len(), journal_len);
    }

    #[test]
    fn collect_gameplay_tick_emits_filters_before_returning_events() {
        let mut world = World::new();
        activate_module(&mut world, manifest("m.gameplay", ModuleRole::Gameplay));
        activate_module(&mut world, manifest("m.domain", ModuleRole::Domain));

        world
            .append_event(
                WorldEventBody::ModuleEmitted(module_emit(
                    "m.gameplay",
                    "tick-1",
                    GAMEPLAY_LIFECYCLE_EMIT_KIND,
                )),
                None,
            )
            .expect("append gameplay lifecycle emit");
        world
            .append_event(
                WorldEventBody::ModuleEmitted(module_emit("m.gameplay", "tick-1", "telemetry")),
                None,
            )
            .expect("append non-lifecycle emit");
        world
            .append_event(
                WorldEventBody::ModuleEmitted(module_emit(
                    "m.domain",
                    "tick-1",
                    GAMEPLAY_LIFECYCLE_EMIT_KIND,
                )),
                None,
            )
            .expect("append domain lifecycle emit");
        world
            .append_event(
                WorldEventBody::ModuleEmitted(module_emit(
                    "m.gameplay",
                    "module-call-1",
                    GAMEPLAY_LIFECYCLE_EMIT_KIND,
                )),
                None,
            )
            .expect("append non-tick lifecycle emit");

        let emits = world.collect_gameplay_tick_emits(0);

        assert_eq!(emits.len(), 1);
        assert_eq!(emits[0].module_id, "m.gameplay");
        assert_eq!(emits[0].trace_id, "tick-1");
        assert_eq!(emits[0].kind, GAMEPLAY_LIFECYCLE_EMIT_KIND);
    }

    #[test]
    fn gameplay_directive_preparation_is_non_mutating_and_preserves_zero_meta_grant() {
        let world = World::new();
        let snapshot_before_prepare = world.snapshot();
        let journal_before_prepare = world.journal().clone();

        let prepared =
            world.prepare_gameplay_directive_event(GameplayLifecycleDirective::MetaGrant {
                operator_agent_id: "operator".to_string(),
                target_agent_id: "target".to_string(),
                track: "campaign".to_string(),
                points: 7,
                achievement_id: Some("achievement.first".to_string()),
            });
        let prepared_zero =
            world.prepare_gameplay_directive_event(GameplayLifecycleDirective::MetaGrant {
                operator_agent_id: "operator".to_string(),
                target_agent_id: "target".to_string(),
                track: "campaign".to_string(),
                points: 0,
                achievement_id: None,
            });

        assert_eq!(world.snapshot(), snapshot_before_prepare);
        assert_eq!(world.journal(), &journal_before_prepare);
        assert!(matches!(
            prepared,
            Some(DomainEvent::MetaProgressGranted {
                operator_agent_id,
                target_agent_id,
                track,
                points: 7,
                achievement_id,
            }) if operator_agent_id == "operator"
                && target_agent_id == "target"
                && track == "campaign"
                && achievement_id.as_deref() == Some("achievement.first")
        ));
        assert!(prepared_zero.is_none());
    }
}
