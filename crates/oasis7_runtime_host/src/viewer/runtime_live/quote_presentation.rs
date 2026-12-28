//! Map already authorized projections to the existing Viewer responses.
//! No session access, World lookup, or submission capability is needed.
use crate::runtime::{MarketQuoteDecisionPreview, WarDeclarationQuote};
use crate::viewer::protocol::{
    MarketQuoteDecisionPreflight, MarketQuoteMaterialContribution, WarDeclarationQuotePreflight,
};
use oasis7_agent_api::conflict_logistics::ConflictLogisticsQuoteExtensionV1;

fn player_material_name(material: &str) -> String {
    let label = material
        .split('_')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut characters = label.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
        None => String::new(),
    }
}

pub(super) fn market(
    agent_id: &str,
    preview: &MarketQuoteDecisionPreview,
) -> MarketQuoteDecisionPreflight {
    let contributions = preview
        .market_quotes
        .iter()
        .zip(preview.local_vs_world_delta.iter())
        .map(|(quote, delta)| MarketQuoteMaterialContribution {
            material: player_material_name(quote.kind.as_str()),
            requested_amount: quote.requested_amount,
            local_available_amount: quote.local_available_amount,
            world_available_amount: quote.world_available_amount,
            world_cover_amount: delta.world_cover_amount,
            shortfall_amount: delta.unsatisfied_shortfall_amount,
            transit_loss_bps: quote.transit_loss_bps,
            governance_tax_bps: quote.governance_tax_bps,
            effective_cost_index_ppm: quote.effective_cost_index_ppm,
        })
        .collect();
    let submission_allowed = preview.total_unsatisfied_shortfall == 0;
    MarketQuoteDecisionPreflight {
        consuming_agent_id: agent_id.to_string(),
        contributions,
        total_shortfall_amount: preview.total_unsatisfied_shortfall,
        submission_allowed,
        conditional_notice: "This is a conditional preview. Inventory, tax, transit, and price may change before submission."
            .to_string(),
        recommendation: match preview.recommendation.as_str() {
            "submit_with_local_supply" => "Submit with local materials".to_string(),
            "submit_with_world_supply" => "Submit using available world supply".to_string(),
            _ => "Reduce the request or obtain more materials".to_string(),
        },
        rationale: match preview.recommendation.as_str() {
            "submit_with_local_supply" => {
                "Your local inventory covers the requested materials.".to_string()
            }
            "submit_with_world_supply" => {
                "World supply can cover the local gap, subject to transit and tax at submission."
                    .to_string()
            }
            _ => "Available local and world materials do not cover this request.".to_string(),
        },
        next_action: match preview.next_reduction_action.as_str() {
            "submit_recipe" => "Submit the recipe when ready".to_string(),
            "use_local_materials" => "Use local materials to reduce market exposure".to_string(),
            _ => "Reduce requested amounts or source the missing materials".to_string(),
        },
    }
}

pub(super) fn war(
    quote: WarDeclarationQuote,
) -> (
    WarDeclarationQuotePreflight,
    Option<ConflictLogisticsQuoteExtensionV1>,
) {
    let preflight = WarDeclarationQuotePreflight {
        actor_alliance_id: quote.actor_alliance_id,
        target_alliance_id: quote.target_alliance_id,
        action_kind: quote.action_kind,
        intensity: quote.intensity,
        settlement_path: quote.settlement_path,
        conflict_status: quote.conflict_status,
        minimum_winning_intensity: quote.minimum_winning_intensity,
        war_duration_ticks: quote.war_duration_ticks,
        aggressor_score_estimate: quote.aggressor_score_estimate,
        defender_score_estimate: quote.defender_score_estimate,
        likely_winner_before_action: quote.likely_winner_before_action,
        projected_outcome: quote.projected_outcome,
        victory_margin_estimate: quote.victory_margin_estimate,
        conflict_window_blocked_until: quote.conflict_window_blocked_until,
        reentry_cooldown_or_active_conflict_blocker: quote
            .reentry_cooldown_or_active_conflict_blocker,
        expected_narrative_or_module_reward: quote.expected_narrative_or_module_reward,
        settlement_risk: quote.settlement_risk,
        settlement_risk_code: quote.settlement_risk_code,
        alternative_action: quote.alternative_action,
        recommended_war_action: quote.recommended_war_action,
        why_this_war_is_worth_or_risky: quote.why_this_war_is_worth_or_risky,
        mobilization_electricity_required: quote.mobilization_electricity_required,
        mobilization_electricity_current: quote.mobilization_electricity_current,
        mobilization_electricity_after: quote.mobilization_electricity_after,
        mobilization_data_required: quote.mobilization_data_required,
        mobilization_data_current: quote.mobilization_data_current,
        mobilization_data_after: quote.mobilization_data_after,
        mobilization_affordable: quote.mobilization_affordable,
        quoted_at_tick: quote.quoted_at_tick,
        state_fingerprint: quote.state_fingerprint,
    };
    (preflight, quote.conflict_logistics_preview)
}
