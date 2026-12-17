use super::*;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinFactoryStartPreview {
    pub consume_ledger: MaterialLedgerId,
    pub consume: Vec<MaterialStack>,
    pub duration_ticks: u32,
    pub site_authority_revision: u64,
    pub site_location_id: String,
    pub location_anchor_revision: u64,
    pub construction_power_obligation: FactoryBuildPowerObligationV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeBuiltinFactoryQuote {
    pub action: Action,
    pub quoted_at_tick: u64,
    pub authorization: AgentDelegationAuthorizationV1,
    pub electricity_before: i64,
    pub electricity_after: Option<i64>,
    pub rejection: Option<RejectReason>,
    pub preview: Option<BuiltinFactoryStartPreview>,
}

impl NativeBuiltinFactoryQuote {
    pub fn validate_selection(
        &self,
        agent: &str,
        site: &str,
        kind: &str,
        factory: &str,
    ) -> Result<(), String> {
        let spec =
            builtin_factory_spec(kind, factory).ok_or("unsupported builtin factory selection")?;
        self.validate_spec_selection(agent, site, factory, &spec)
    }

    // dark: #9837
    /// Validates a native factory build quote against either the starter built-in
    /// catalog or the post-first-product mining & power progression catalog.
    pub fn validate_builtin_or_progression_selection(
        &self,
        agent: &str,
        site: &str,
        kind: &str,
        factory: &str,
    ) -> Result<(), String> {
        let spec = builtin_or_progression_factory_spec(kind, factory)
            .ok_or("unsupported builtin factory selection")?;
        self.validate_spec_selection(agent, site, factory, &spec)
    }

    fn validate_spec_selection(
        &self,
        agent: &str,
        site: &str,
        factory: &str,
        spec: &oasis7_wasm_abi::FactoryModuleSpec,
    ) -> Result<(), String> {
        let expected = Action::BuildFactory {
            builder_agent_id: agent.into(),
            site_id: site.into(),
            spec: spec.clone(),
        };
        let a = &self.authorization;
        if self.action != expected
            || a.grant.agent_id != agent
            || a.grant.object_id != factory
            || !a.grant.action_kinds.iter().any(|v| v == "BuildFactory")
            || a.grant.revoked
            || self.quoted_at_tick < a.grant.valid_from_tick
            || self.quoted_at_tick > a.grant.valid_until_tick
            || a.spent_units.checked_add(a.remaining_units) != Some(a.grant.limit_units)
            || a.remaining_units < a.cost_units
            || self.electricity_before < 0
        {
            return Err("native factory quote selection or authority mismatch".into());
        }
        match (&self.rejection, &self.preview, self.electricity_after) {
            (Some(_), None, None) => Ok(()),
            (None, Some(p), Some(after)) => {
                let power = &p.construction_power_obligation;
                let amount =
                    i64::try_from(a.cost_units).map_err(|_| "invalid construction cost")?;
                if after < 0
                    || self.electricity_before.checked_sub(amount) != Some(after)
                    || p.consume_ledger != MaterialLedgerId::agent(agent)
                    || p.consume != spec.build_cost
                    || p.duration_ticks != spec.build_time_ticks.max(1)
                    || p.site_authority_revision == 0
                    || p.location_anchor_revision == 0
                    || p.site_location_id.trim().is_empty()
                    || power.payer_agent_id != agent
                    || power.profile_key != factory
                    || power.profile_revision == 0
                    || power.electricity_amount != amount
                    || power.electricity_before != Some(self.electricity_before)
                    || power.electricity_after != Some(after)
                    || power.material_ledger.as_ref() != Some(&p.consume_ledger)
                {
                    return Err("native factory quote projection mismatch".into());
                }
                let before = power
                    .material_balances_before
                    .as_ref()
                    .ok_or("missing construction material facts")?;
                let after = power
                    .material_balances_after
                    .as_ref()
                    .ok_or("missing construction material facts")?;
                if before.len() != spec.build_cost.len() || after.len() != spec.build_cost.len() {
                    return Err("construction material facts scope mismatch".into());
                }
                for material in &spec.build_cost {
                    let available = before
                        .get(&material.kind)
                        .ok_or("missing required construction material")?;
                    if *available < material.amount
                        || available.checked_sub(material.amount)
                            != after.get(&material.kind).copied()
                    {
                        return Err("construction material facts mismatch".into());
                    }
                }
                Ok(())
            }
            _ => Err("native factory quote projection mismatch".into()),
        }
    }
}

#[cfg(test)]
mod progression_quote_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn progression_radiation_power_quote_validates_zero_electricity_bootstrap_build() {
        let spec =
            progression_factory_spec(FACTORY_KIND_RADIATION_POWER_MK1, "power.alpha").unwrap();
        let quote = NativeBuiltinFactoryQuote {
            action: Action::BuildFactory {
                builder_agent_id: "agent-a".into(),
                site_id: "site-power".into(),
                spec: spec.clone(),
            },
            quoted_at_tick: 10,
            authorization: AgentDelegationAuthorizationV1 {
                grant: AgentDelegationGrantV1 {
                    grant_id: "g-1".into(),
                    source_id: "src".into(),
                    issuer_id: "p-1".into(),
                    owner_id: "p-1".into(),
                    organization_id: None,
                    agent_id: "agent-a".into(),
                    object_id: "power.alpha".into(),
                    action_kinds: vec!["BuildFactory".into()],
                    revision: 1,
                    period_id: "epoch-0".into(),
                    valid_from_tick: 0,
                    valid_until_tick: 100,
                    limit_units: 50,
                    resource_kind: "electricity".into(),
                    revoked: false,
                },
                cost_units: 0,
                spent_units: 0,
                remaining_units: 50,
            },
            electricity_before: 0,
            electricity_after: Some(0),
            rejection: None,
            preview: Some(BuiltinFactoryStartPreview {
                consume_ledger: MaterialLedgerId::agent("agent-a"),
                consume: spec.build_cost.clone(),
                duration_ticks: 1,
                site_authority_revision: 1,
                site_location_id: "loc-1".into(),
                location_anchor_revision: 1,
                construction_power_obligation: FactoryBuildPowerObligationV1 {
                    payer_agent_id: "agent-a".into(),
                    profile_key: "power.alpha".into(),
                    profile_revision: 1,
                    mode: oasis7_agent_api_types_mode(),
                    electricity_amount: 0,
                    electricity_before: Some(0),
                    electricity_after: Some(0),
                    material_ledger: Some(MaterialLedgerId::agent("agent-a")),
                    material_balances_before: Some(BTreeMap::from([("iron_ingot".into(), 6)])),
                    material_balances_after: Some(BTreeMap::from([("iron_ingot".into(), 0)])),
                },
            }),
        };
        assert_eq!(
            quote.validate_builtin_or_progression_selection(
                "agent-a",
                "site-power",
                FACTORY_KIND_RADIATION_POWER_MK1,
                "power.alpha"
            ),
            Ok(())
        );
        assert!(
            quote
                .validate_selection(
                    "agent-a",
                    "site-power",
                    FACTORY_KIND_RADIATION_POWER_MK1,
                    "power.alpha"
                )
                .is_err()
        );
    }

    fn oasis7_agent_api_types_mode() -> crate::world_industry::FactoryConstructionPowerMode {
        crate::world_industry::FactoryConstructionPowerMode::StartOnlySink
    }
}
