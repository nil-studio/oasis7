//! Owner-bound 4-state capability & runtime-resource budget quote contract (`SC32-budgetread`).

pub use oasis7_wasm_abi::CapabilitySubject;
use serde::{Deserialize, Serialize};

pub const OWNER_BUDGET_QUOTE_SCHEMA_V1: &str = "owner-budget-quote.v1";

/// Four-state deterministic affordability classification (`DES-WR-SC32-V1` §5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetAffordabilityV1 {
    Affordable,
    Insufficient,
    Unknown,
    Degraded,
}

/// Canonical read-only owner-bound budget & runtime-fee quote view (`DES-WR-SC32-V1` §6).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerBudgetQuoteViewV1 {
    pub schema_version: String,
    pub world_id: String,
    pub branch_id: String,
    pub finality_epoch: u64,
    pub logical_tick: u64,
    pub catalog_snapshot_id: String,
    pub state_root: String,
    pub subject: CapabilitySubject,
    pub owner_binding: String,
    pub budget_payer: CapabilitySubject,
    pub resource_payer: Option<String>,
    pub grant_id: String,
    pub module_id: String,
    pub module_version: String,
    pub instance_id: Option<String>,
    pub namespace: String,
    pub command: String,
    pub quoted_budget_units: i64,
    pub remaining_budget_units: Option<i64>,
    pub budget_shortfall_units: i64,
    pub quoted_electricity: i64,
    pub remaining_electricity: Option<i64>,
    pub electricity_shortfall: i64,
    pub quoted_data: i64,
    pub remaining_data: Option<i64>,
    pub data_shortfall: i64,
    pub affordability: BudgetAffordabilityV1,
    pub reason_code: String,
    pub valid_until_tick: u64,
    pub next_action: String,
    pub degraded_detail: Option<String>,
}

impl OwnerBudgetQuoteViewV1 {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != OWNER_BUDGET_QUOTE_SCHEMA_V1 {
            return Err(format!(
                "unsupported owner budget quote schema_version: {}",
                self.schema_version
            ));
        }
        for (label, value) in [
            ("world_id", self.world_id.as_str()),
            ("branch_id", self.branch_id.as_str()),
            ("catalog_snapshot_id", self.catalog_snapshot_id.as_str()),
            ("state_root", self.state_root.as_str()),
            ("owner_binding", self.owner_binding.as_str()),
            ("grant_id", self.grant_id.as_str()),
            ("module_id", self.module_id.as_str()),
            ("module_version", self.module_version.as_str()),
            ("namespace", self.namespace.as_str()),
            ("command", self.command.as_str()),
            ("reason_code", self.reason_code.as_str()),
            ("next_action", self.next_action.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(format!("owner budget quote {label} must not be empty"));
            }
        }
        self.subject
            .validate()
            .map_err(|err| format!("owner budget quote subject: {err}"))?;
        self.budget_payer
            .validate()
            .map_err(|err| format!("owner budget quote budget_payer: {err}"))?;
        if let Some(ref instance_id) = self.instance_id
            && instance_id.trim().is_empty()
        {
            return Err("owner budget quote instance_id must not be blank".to_string());
        }
        if let Some(ref resource_payer) = self.resource_payer
            && resource_payer.trim().is_empty()
        {
            return Err("owner budget quote resource_payer must not be blank".to_string());
        }
        for (label, amount) in [
            ("quoted_budget_units", self.quoted_budget_units),
            ("budget_shortfall_units", self.budget_shortfall_units),
            ("quoted_electricity", self.quoted_electricity),
            ("electricity_shortfall", self.electricity_shortfall),
            ("quoted_data", self.quoted_data),
            ("data_shortfall", self.data_shortfall),
        ] {
            if amount < 0 {
                return Err(format!("owner budget quote {label} must be >= 0"));
            }
        }
        for (label, remaining) in [
            ("remaining_budget_units", self.remaining_budget_units),
            ("remaining_electricity", self.remaining_electricity),
            ("remaining_data", self.remaining_data),
        ] {
            if remaining.is_some_and(|v| v < 0) {
                return Err(format!("owner budget quote {label} must be >= 0"));
            }
        }

        let fail = |msg: &str| Err(msg.to_string());
        match self.affordability {
            BudgetAffordabilityV1::Affordable => {
                if self.degraded_detail.is_some() {
                    return fail("affordable quote must not carry degraded_detail");
                }
                if self.budget_shortfall_units != 0
                    || self.electricity_shortfall != 0
                    || self.data_shortfall != 0
                {
                    return fail("affordable quote must have zero shortfalls");
                }
                let Some(rem_budget) = self.remaining_budget_units else {
                    return fail("affordable quote requires proven remaining_budget_units");
                };
                if rem_budget < self.quoted_budget_units {
                    return fail("affordable quote remaining_budget_units below quoted bound");
                }
                if self.resource_payer.is_some() {
                    let (Some(rem_elec), Some(rem_data)) =
                        (self.remaining_electricity, self.remaining_data)
                    else {
                        return fail("affordable quote requires proven resource_payer balances");
                    };
                    if rem_elec < self.quoted_electricity || rem_data < self.quoted_data {
                        return fail("affordable quote resource balance below quoted runtime fee");
                    }
                }
            }
            BudgetAffordabilityV1::Insufficient => {
                if self.budget_shortfall_units == 0
                    && self.electricity_shortfall == 0
                    && self.data_shortfall == 0
                {
                    return fail("insufficient quote requires a positive ledger shortfall");
                }
            }
            BudgetAffordabilityV1::Unknown => {
                if self.valid_until_tick < self.logical_tick && self.valid_until_tick != 0 {
                    return fail("unknown quote valid_until_tick must be 0 or >= logical_tick");
                }
            }
            BudgetAffordabilityV1::Degraded => {
                if self
                    .degraded_detail
                    .as_deref()
                    .is_none_or(|d| d.trim().is_empty())
                {
                    return fail("degraded quote requires non-empty degraded_detail disclosure");
                }
                if self.budget_shortfall_units != 0
                    || self.electricity_shortfall != 0
                    || self.data_shortfall != 0
                {
                    return fail("degraded quote with shortfall must classify as insufficient");
                }
            }
        }
        Ok(())
    }
}

/// Pure, ledger-separated inputs for deterministic 4-state `OwnerBudgetQuoteViewV1` derivation.
#[derive(Clone, Debug)]
pub struct OwnerBudgetQuoteDerivationInputV1 {
    pub world_id: String,
    pub branch_id: String,
    pub finality_epoch: u64,
    pub logical_tick: u64,
    pub catalog_snapshot_id: String,
    pub state_root: String,
    pub subject: CapabilitySubject,
    pub owner_binding: String,
    pub budget_payer: CapabilitySubject,
    pub resource_payer: Option<String>,
    pub grant_id: String,
    pub module_id: String,
    pub module_version: String,
    pub instance_id: Option<String>,
    pub namespace: String,
    pub command: String,
    pub quoted_budget_units: i64,
    pub remaining_budget_units: Option<i64>,
    pub quoted_electricity: i64,
    pub remaining_electricity: Option<i64>,
    pub quoted_data: i64,
    pub remaining_data: Option<i64>,
    pub valid_until_tick: u64,
    /// Set to `Some((reason_code, next_action))` whenever governance activation,
    /// authority anchor, subject generation, or budget/resource payer proof is unavailable.
    pub unknown_reason: Option<(String, String)>,
    /// Set to `Some(detail)` when authoritative ledgers are verified, but local
    /// observation or recommendation context is degraded.
    pub degraded_detail: Option<String>,
}

struct QuoteOutcomeV1 {
    affordability: BudgetAffordabilityV1,
    reason_code: String,
    valid_until_tick: u64,
    next_action: String,
    degraded_detail: Option<String>,
    shortfalls: (i64, i64, i64),
}

fn finish_quote(
    input: OwnerBudgetQuoteDerivationInputV1,
    quoted: (i64, i64, i64),
    outcome: QuoteOutcomeV1,
) -> OwnerBudgetQuoteViewV1 {
    OwnerBudgetQuoteViewV1 {
        schema_version: OWNER_BUDGET_QUOTE_SCHEMA_V1.to_string(),
        world_id: input.world_id,
        branch_id: input.branch_id,
        finality_epoch: input.finality_epoch,
        logical_tick: input.logical_tick,
        catalog_snapshot_id: input.catalog_snapshot_id,
        state_root: input.state_root,
        subject: input.subject,
        owner_binding: input.owner_binding,
        budget_payer: input.budget_payer,
        resource_payer: input.resource_payer,
        grant_id: input.grant_id,
        module_id: input.module_id,
        module_version: input.module_version,
        instance_id: input.instance_id,
        namespace: input.namespace,
        command: input.command,
        quoted_budget_units: quoted.0,
        remaining_budget_units: input.remaining_budget_units.map(|v| v.max(0)),
        budget_shortfall_units: outcome.shortfalls.0,
        quoted_electricity: quoted.1,
        remaining_electricity: input.remaining_electricity.map(|v| v.max(0)),
        electricity_shortfall: outcome.shortfalls.1,
        quoted_data: quoted.2,
        remaining_data: input.remaining_data.map(|v| v.max(0)),
        data_shortfall: outcome.shortfalls.2,
        affordability: outcome.affordability,
        reason_code: outcome.reason_code,
        valid_until_tick: outcome.valid_until_tick,
        next_action: outcome.next_action,
        degraded_detail: outcome.degraded_detail,
    }
}

fn build_unknown_quote(
    input: OwnerBudgetQuoteDerivationInputV1,
    quoted: (i64, i64, i64),
    reason_code: &str,
    next_action: &str,
) -> OwnerBudgetQuoteViewV1 {
    let valid_until_tick = if input.valid_until_tick >= input.logical_tick {
        input.valid_until_tick
    } else {
        0
    };
    finish_quote(
        input,
        quoted,
        QuoteOutcomeV1 {
            affordability: BudgetAffordabilityV1::Unknown,
            reason_code: reason_code.to_string(),
            valid_until_tick,
            next_action: next_action.to_string(),
            degraded_detail: None,
            shortfalls: (0, 0, 0),
        },
    )
}

/// Deterministic 4-state affordability classifier shared by `oasis7_world_projection`,
/// `oasis7_runtime`, and `oasis7_world_service`.
pub fn derive_owner_budget_quote_v1(
    mut input: OwnerBudgetQuoteDerivationInputV1,
) -> OwnerBudgetQuoteViewV1 {
    let quoted = (
        input.quoted_budget_units.max(0),
        input.quoted_electricity.max(0),
        input.quoted_data.max(0),
    );
    if let Some((code, action)) = input.unknown_reason.take() {
        return build_unknown_quote(input, quoted, &code, &action);
    }
    let Some(raw_budget) = input.remaining_budget_units else {
        return build_unknown_quote(
            input,
            quoted,
            "capability_budget_account_unproven",
            "await_authoritative_budget_snapshot",
        );
    };
    if input.resource_payer.is_some()
        && (input.remaining_electricity.is_none() || input.remaining_data.is_none())
    {
        return build_unknown_quote(
            input,
            quoted,
            "resource_payer_stock_unproven",
            "await_authoritative_resource_payer_snapshot",
        );
    }

    let rem_budget = raw_budget.max(0);
    let budget_shortfall = (quoted.0 - rem_budget).max(0);
    let (elec_shortfall, data_shortfall) = if input.resource_payer.is_some() {
        (
            (quoted.1 - input.remaining_electricity.unwrap_or(0).max(0)).max(0),
            (quoted.2 - input.remaining_data.unwrap_or(0).max(0)).max(0),
        )
    } else {
        (0, 0)
    };
    let cleaned_degraded = input
        .degraded_detail
        .take()
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());

    let (affordability, reason_code, next_action, degraded_detail) = if budget_shortfall > 0
        || elec_shortfall > 0
        || data_shortfall > 0
    {
        let (reason, action) = match (budget_shortfall > 0, elec_shortfall > 0, data_shortfall > 0)
        {
            (true, false, false) => (
                "capability_budget_insufficient",
                "replenish_or_reissue_capability_budget",
            ),
            (false, true, false) => (
                "resource_electricity_insufficient",
                "top_up_resource_payer_electricity",
            ),
            (false, false, true) => ("resource_data_insufficient", "top_up_resource_payer_data"),
            (false, true, true) => (
                "resource_electricity_and_data_insufficient",
                "top_up_resource_payer_electricity_and_data",
            ),
            _ => (
                "capability_budget_and_resource_insufficient",
                "replenish_capability_budget_and_resource_payer_stock",
            ),
        };
        (
            BudgetAffordabilityV1::Insufficient,
            reason.to_string(),
            action.to_string(),
            cleaned_degraded,
        )
    } else if let Some(detail) = cleaned_degraded {
        (
            BudgetAffordabilityV1::Degraded,
            "auxiliary_observation_degraded".to_string(),
            "require_explicit_operator_confirmation".to_string(),
            Some(detail),
        )
    } else {
        (
            BudgetAffordabilityV1::Affordable,
            "budget_and_resources_sufficient".to_string(),
            "ready_to_preview_or_execute".to_string(),
            None,
        )
    };

    let valid_until_tick = input.valid_until_tick;
    finish_quote(
        input,
        quoted,
        QuoteOutcomeV1 {
            affordability,
            reason_code,
            valid_until_tick,
            next_action,
            degraded_detail,
            shortfalls: (budget_shortfall, elec_shortfall, data_shortfall),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_subject() -> CapabilitySubject {
        CapabilitySubject::Agent {
            agent_id: "agent-7".to_string(),
            owner_binding: "owner-7".to_string(),
            generation: 1,
        }
    }

    fn sample_affordable_quote() -> OwnerBudgetQuoteViewV1 {
        let subject = sample_subject();
        derive_owner_budget_quote_v1(OwnerBudgetQuoteDerivationInputV1 {
            world_id: "world-alpha".to_string(),
            branch_id: "main".to_string(),
            finality_epoch: 4,
            logical_tick: 10,
            catalog_snapshot_id: "a".repeat(64),
            state_root: "b".repeat(64),
            subject: subject.clone(),
            owner_binding: "owner-7".to_string(),
            budget_payer: subject,
            resource_payer: Some("agent-7".to_string()),
            grant_id: "grant-1".to_string(),
            module_id: "inst.escrow_exchange".to_string(),
            module_version: "1.0.0".to_string(),
            instance_id: Some("inst-escrow-a".to_string()),
            namespace: "escrow".to_string(),
            command: "open_offer".to_string(),
            quoted_budget_units: 17,
            remaining_budget_units: Some(64),
            quoted_electricity: 5,
            remaining_electricity: Some(50),
            quoted_data: 3,
            remaining_data: Some(40),
            valid_until_tick: 25,
            unknown_reason: None,
            degraded_detail: None,
        })
    }

    #[test]
    fn owner_budget_quote_enforces_four_state_invariants_and_roundtrips() {
        let affordable = sample_affordable_quote();
        affordable.validate().expect("affordable quote validates");
        let encoded = serde_json::to_vec(&affordable).expect("encode json");
        let decoded: OwnerBudgetQuoteViewV1 =
            serde_json::from_slice(&encoded).expect("decode json");
        assert_eq!(decoded, affordable);

        let mut unproved_affordable = sample_affordable_quote();
        unproved_affordable.remaining_budget_units = None;
        assert!(
            unproved_affordable.validate().is_err(),
            "unknown budget balance must never validate as affordable"
        );

        let mut silent_degraded = sample_affordable_quote();
        silent_degraded.affordability = BudgetAffordabilityV1::Degraded;
        assert!(
            silent_degraded.validate().is_err(),
            "degraded state must disclose degraded_detail"
        );
        silent_degraded.degraded_detail = Some("recommendation_cache_stale".to_string());
        silent_degraded
            .validate()
            .expect("degraded quote with detail validates");

        let mut insufficient = sample_affordable_quote();
        insufficient.affordability = BudgetAffordabilityV1::Insufficient;
        assert!(
            insufficient.validate().is_err(),
            "insufficient state requires positive shortfall"
        );
        insufficient.remaining_electricity = Some(2);
        insufficient.electricity_shortfall = 3;
        insufficient.reason_code = "resource_electricity_insufficient".to_string();
        insufficient.next_action = "top_up_resource_payer_electricity".to_string();
        insufficient
            .validate()
            .expect("insufficient electricity quote validates");
    }
}
