use crate::{DomainEvent, MaterialLedgerId, WorldError, WorldTime};
use oasis7_agent_api::FactoryModuleSpec;
use oasis7_agent_api::world_action::ResourceKind;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::factory_build_admission::*;

struct HotAdmission<'a>(&'a super::World);

impl<'a> AdmissionRead<'a> for HotAdmission<'a> {
    type Hold = ();

    fn charge(&mut self, _: u64, _: usize) -> PaidResult<()> {
        Ok(())
    }
    fn hold(&mut self, _: usize) -> PaidResult<()> {
        Ok(())
    }

    fn builder_exists(&mut self, builder: &str) -> PaidResult<bool> {
        Ok(self.0.state.agents.contains_key(builder))
    }

    fn factory_retired(&mut self, factory_id: &str) -> PaidResult<bool> {
        Ok(self.0.state.retired_factory_ids.contains(factory_id))
    }

    fn factory_occupied(&mut self, factory_id: &str) -> PaidResult<bool> {
        Ok(self.0.state.factories.contains_key(factory_id)
            || self
                .0
                .state
                .pending_factory_builds
                .values()
                .any(|job| job.spec.factory_id == factory_id))
    }

    fn factory_tenure_confirmed(&mut self, factory_id: &str) -> PaidResult<bool> {
        Ok(self.0.state.factories.contains_key(factory_id)
            || self.0.state.retired_factory_ids.contains(factory_id))
    }

    fn active_pioneer_claim(
        &mut self,
        builder: &str,
    ) -> PaidResult<Option<&'a oasis7_agent_api::world_action::OrdinaryStarterClaimV1>> {
        let Some(rules) = self.0.state.world_rules.as_ref() else {
            return Ok(None);
        };
        Ok(rules.ordinary_starter.claims.values().find(|claim| {
            claim.reclaimed_at.is_none()
                && claim.lease_until_tick.is_some()
                && claim.agent_id == builder
        }))
    }

    fn staged_site_authority(
        &mut self,
        _: &str,
    ) -> PaidResult<Option<&'a crate::FactorySiteAuthorityV1>> {
        Ok(None)
    }

    fn staged_location_authority(
        &mut self,
        _: &str,
    ) -> PaidResult<Option<&'a crate::AgentLocationAuthorityV1>> {
        Ok(None)
    }

    fn starter_blocker(&mut self, _: WorldTime) -> PaidResult<Option<RuleNote<()>>> {
        Ok(self
            .0
            .state
            .starter_industrial_feasibility()
            .disabled_reason()
            .map(|text| RuleNote { text, _fee: () }))
    }

    fn progression_blocker(
        &mut self,
        builder: &str,
        spec: &FactoryModuleSpec,
        has_starter_chain: bool,
        now: WorldTime,
    ) -> PaidResult<Option<RuleNote<()>>> {
        let reason = match self
            .0
            .state
            .progression_factory_build_blocker_for_builder_with_chain_and_work(
                builder,
                spec,
                has_starter_chain,
                now,
                &mut |_, _| Ok::<_, std::convert::Infallible>(()),
            ) {
            Ok(value) => value,
            Err(never) => match never {},
        };
        Ok(reason.map(|text| RuleNote { text, _fee: () }))
    }

    fn electricity(&mut self, builder: &str) -> PaidResult<i64> {
        Ok(self.0.state.agents.get(builder).map_or(0, |agent| {
            agent.state.resources.get(ResourceKind::Electricity)
        }))
    }

    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> PaidResult<i64> {
        Ok(self.0.ledger_material_balance(ledger, kind))
    }
}

pub(crate) fn build_admission_hot(
    world: &super::World,
    request: BuildRequest<'_>,
    validate_materials: bool,
) -> Result<DomainEvent, WorldError> {
    let result = decide(
        &world.state,
        world.state.time,
        request,
        validate_materials,
        None,
        &mut HotAdmission(world),
    )
    .map_err(|error| WorldError::ResourceBalanceInvalid {
        reason: format!("{error:?}"),
    })?;
    let BuildRequest {
        action_id,
        builder,
        site,
        spec,
    } = request;
    Ok(match result {
        Err(rejected) => DomainEvent::ActionRejected {
            action_id,
            reason: rejected.into_hot(),
        },
        Ok(accepted) => DomainEvent::FactoryBuildStarted {
            job_id: action_id,
            builder_agent_id: builder.to_owned(),
            site_id: site.to_owned(),
            spec: spec.clone(),
            consume_ledger: accepted.ledger,
            ready_at: accepted.ready_at,
            contract_version: Some(crate::FACTORY_BUILD_STARTED_MODERN_VERSION),
            site_authority_revision: accepted.site_revision,
            site_location_id: Some(accepted.site_location.to_owned()),
            location_anchor_revision: accepted.anchor_revision,
            construction_power_obligation: accepted.obligation,
        },
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
use crate::RejectReason;
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_world_state::control_page_cbor::ControlPageContext;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "factory_build_admission_tests.rs"]
mod tests;
