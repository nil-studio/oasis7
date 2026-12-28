//! Governance state readers, test fault-injection toggles, and runtime memory limiters on `World`.
use super::*;

impl World {
    pub fn governance_execution_policy(&self) -> &GovernanceExecutionPolicy {
        &self.governance_execution_policy
    }

    pub fn governance_finality_epoch_snapshots(
        &self,
    ) -> &BTreeMap<u64, GovernanceFinalityEpochSnapshot> {
        &self.governance_finality_epoch_snapshots
    }

    pub fn governance_finality_signer_registry(&self) -> Option<&GovernanceFinalitySignerRegistry> {
        self.state.governance_finality_signer_registry.as_ref()
    }

    pub fn governance_validator_admissions(
        &self,
    ) -> &BTreeMap<String, GovernanceValidatorAdmissionRecord> {
        &self.state.governance_validator_admissions
    }

    pub fn governance_main_token_controller_registry(
        &self,
    ) -> Option<&GovernanceMainTokenControllerRegistry> {
        self.state
            .governance_main_token_controller_registry
            .as_ref()
    }

    pub fn governance_emergency_brake_until_tick(&self) -> Option<WorldTime> {
        self.governance_emergency_brake_until_tick
    }

    pub fn governance_identity_penalties(&self) -> &BTreeMap<u64, GovernanceIdentityPenaltyRecord> {
        &self.governance_identity_penalties
    }

    pub fn governance_identity_penalty_monitor_stats(
        &self,
        high_risk_threshold: i64,
    ) -> GovernanceIdentityPenaltyMonitorStats {
        let mut stats = GovernanceIdentityPenaltyMonitorStats::default();
        for record in self.governance_identity_penalties.values() {
            stats.total_penalties = stats.total_penalties.saturating_add(1);
            if record.status != crate::GovernanceIdentityPenaltyStatus::Applied {
                stats.appealed_penalties = stats.appealed_penalties.saturating_add(1);
            }
            if record.status == crate::GovernanceIdentityPenaltyStatus::Appealed
                || record.status == crate::GovernanceIdentityPenaltyStatus::AppealAccepted
                || record.status == crate::GovernanceIdentityPenaltyStatus::AppealRejected
            {
                stats.resolved_appeals = stats.resolved_appeals.saturating_add(u64::from(
                    record.status != crate::GovernanceIdentityPenaltyStatus::Appealed,
                ));
                if record.status == crate::GovernanceIdentityPenaltyStatus::AppealAccepted {
                    stats.appeal_accepted_penalties =
                        stats.appeal_accepted_penalties.saturating_add(1);
                }
            }
            if record.status == crate::GovernanceIdentityPenaltyStatus::Applied
                && record.detection_risk_score >= high_risk_threshold
            {
                stats.high_risk_open_penalties = stats.high_risk_open_penalties.saturating_add(1);
            }
        }
        if stats.resolved_appeals > 0 {
            stats.false_positive_rate_bps = (stats
                .appeal_accepted_penalties
                .saturating_mul(10_000)
                .checked_div(stats.resolved_appeals)
                .unwrap_or_default())
            .min(10_000) as u16;
        }
        stats
    }

    pub fn release_security_policy(&self) -> &ReleaseSecurityPolicy {
        &self.release_security_policy
    }

    pub fn set_release_security_policy(&mut self, policy: ReleaseSecurityPolicy) {
        self.release_security_policy = policy;
    }

    pub fn enable_production_release_policy(&mut self) {
        self.release_security_policy = ReleaseSecurityPolicy::production_hardened();
    }

    #[cfg(test)]
    pub(crate) fn fail_next_append_after_reducer_for_test(&mut self) {
        self.fail_next_append_after_reducer = true;
    }

    #[cfg(test)]
    pub(super) fn take_fail_next_append_after_reducer_for_test(&mut self) -> bool {
        std::mem::take(&mut self.fail_next_append_after_reducer)
    }

    #[cfg(not(test))]
    pub(super) fn take_fail_next_append_after_reducer_for_test(&mut self) -> bool {
        false
    }

    #[cfg(test)]
    pub(crate) fn fail_next_append_after_publication_prepare_for_test(&mut self) {
        self.fail_next_append_after_publication_prepare = true;
    }

    #[cfg(test)]
    pub(crate) fn fail_append_after_publication_prepare_on_nth_for_test(&mut self, nth: usize) {
        assert!(nth > 0);
        self.fail_append_after_publication_prepare_countdown = Some(nth);
    }

    #[cfg(test)]
    pub(crate) fn append_event_for_test(
        &mut self,
        body: crate::WorldEventBody,
        caused_by: Option<crate::CausedBy>,
    ) -> Result<WorldEventId, WorldError> {
        self.append_event(body, caused_by)
    }

    #[cfg(test)]
    pub(crate) fn seed_capability_grant_for_test(&mut self, grant_id: String, encoded: JsonValue) {
        self.capability_grants_v2.insert(grant_id, encoded);
    }

    #[cfg(test)]
    pub(crate) fn seed_capability_budget_account_for_test(
        &mut self,
        key: String,
        account: crate::CapabilityBudgetAccount,
    ) {
        self.capability_budget_accounts.insert(key, account);
    }

    #[cfg(test)]
    pub(crate) fn remove_module_release_mapping_for_test(&mut self, request_id: u64) {
        self.state
            .module_release_manifest_mappings
            .remove(&request_id);
    }

    #[cfg(test)]
    pub(crate) fn take_fail_next_append_after_publication_prepare_for_test(&mut self) -> bool {
        if std::mem::take(&mut self.fail_next_append_after_publication_prepare) {
            return true;
        }
        match self.fail_append_after_publication_prepare_countdown {
            Some(1) => {
                self.fail_append_after_publication_prepare_countdown = None;
                true
            }
            Some(remaining) => {
                self.fail_append_after_publication_prepare_countdown = Some(remaining - 1);
                false
            }
            None => false,
        }
    }

    #[cfg(not(test))]
    pub(crate) fn take_fail_next_append_after_publication_prepare_for_test(&mut self) -> bool {
        false
    }

    pub fn with_runtime_memory_limits(mut self, limits: WorldRuntimeMemoryLimits) -> Self {
        self.runtime_memory_limits = limits;
        self.enforce_runtime_memory_limits();
        self
    }

    pub(crate) fn enforce_pending_action_limit(&mut self) {
        self.bound_control_actions_hot();
    }

    pub(crate) fn push_pending_effect_bounded(
        &mut self,
        intent: EffectIntent,
    ) -> Result<(), WorldError> {
        self.push_control_effect_hot(intent)
    }

    pub(crate) fn enforce_pending_effect_limit(&mut self) {
        self.bound_control_effects_hot();
    }

    pub(crate) fn inflight_effect_capacity_reached(&self) -> bool {
        self.inflight_effects.len() >= self.runtime_memory_limits.max_inflight_effects.max(1)
    }

    pub(crate) fn record_inflight_effect_dispatch_blocked(&mut self) {
        self.runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = self
            .runtime_backpressure_stats
            .inflight_effect_dispatch_blocked
            .saturating_add(1);
    }

    pub(crate) fn enforce_inflight_effect_limit(&mut self) {
        self.bound_control_inflight_hot();
    }

    pub(crate) fn enforce_journal_event_limit(&mut self) {
        let max_len = self.runtime_memory_limits.max_journal_events.max(1);
        let overflow = self.journal.events.len().saturating_sub(max_len);
        if overflow > 0 {
            self.journal.events.drain(0..overflow);
            self.runtime_backpressure_stats.journal_events_evicted = self
                .runtime_backpressure_stats
                .journal_events_evicted
                .saturating_add(overflow as u64);
        }
    }

    pub(crate) fn enforce_runtime_memory_limits(&mut self) {
        self.enforce_pending_action_limit();
        self.enforce_pending_effect_limit();
        self.enforce_inflight_effect_limit();
        self.enforce_journal_event_limit();
    }
}
